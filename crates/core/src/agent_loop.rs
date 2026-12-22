//! Bounded in-process agent loop over the ocstudio tool catalog.
//!
//! The loop is deliberately small and vendor-neutral: it asks a
//! [`ChatModel`] for the next turn, executes at most one round of tool calls
//! through [`crate::agent_api`], and stops on a final answer or the step
//! budget. Mutating tools are gated by the read-only switch and an approval
//! callback, and every run can be traced as JSONL for evaluation and
//! fine-tuning.

use crate::agent_api::{self, ToolError, ToolSpec};
use crate::llm::{ChatMessage, ChatModel, ChatRequest, ToolCall, ToolDefinition, Usage};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Tool output longer than this is truncated before it goes back to the model.
pub const MAX_TOOL_OUTPUT: usize = 20_000;

/// Default step budget for one request.
pub const DEFAULT_MAX_STEPS: usize = 8;

/// System prompt: identity, tool discipline and the answer contract.
pub const SYSTEM_PROMPT: &str = "You are the OC Context Studio assistant running inside ocstudio, \
a Rust tool that manages OpenCode profiles, skills, MCP servers, model providers and context \
budgets. Use the provided tools to inspect and, when permitted, change the local configuration. \
Tools return JSON. Prefer a read-only inspection before any change, never invent tool output, \
and when a tool fails report its error. When the task is done, answer in plain text; do not \
describe internal reasoning.";

/// One executed tool call, kept for the outcome and the trace.
#[derive(Debug, Clone, Serialize)]
pub struct ToolRecord {
    pub name: String,
    pub arguments: Value,
    pub allowed: bool,
    pub ok: bool,
    pub output: String,
}

/// Final result of one agent run.
#[derive(Debug, Clone, Serialize)]
pub struct AgentOutcome {
    pub text: String,
    pub steps: usize,
    pub usage: Usage,
    pub tool_calls: Vec<ToolRecord>,
}

/// Progress emitted while a run executes, for consoles and logs.
#[derive(Debug, Clone, Serialize)]
pub enum AgentEvent {
    /// A tool call finished (allowed or not).
    Tool(ToolRecord),
}

/// Executes a tool by name. Injectable so the loop can be tested without
/// touching the machine.
pub type ToolRunner<'a> = &'a dyn Fn(&str, Value) -> Result<Value, String>;

/// Decides whether a mutating tool may run. Never called for read-only tools.
pub type Approver<'a> = &'a dyn Fn(&ToolSpec, &Value) -> bool;

/// Append-only JSONL trace of one run.
pub struct TraceWriter {
    path: PathBuf,
}

impl TraceWriter {
    /// Create a fresh 0600 trace file in `directory`.
    pub fn create(directory: &Path) -> Result<Self> {
        std::fs::create_dir_all(directory)
            .with_context(|| format!("create trace directory {}", directory.display()))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("read system clock")?
            .as_secs();
        let path = directory.join(format!("agent-{stamp}-{}.jsonl", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)
            .with_context(|| format!("create trace file {}", path.display()))?;
        Ok(Self { path })
    }

    /// Use an existing path (the file is created on first append).
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one JSON line.
    pub fn append(&self, value: &Value) -> Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&self.path)
            .with_context(|| format!("open trace file {}", self.path.display()))?;
        writeln!(file, "{}", serde_json::to_string(value)?)?;
        Ok(())
    }
}

/// One exported fine-tuning sample: the prompt, the tool sequence and the
/// final answer of a traced run.
#[derive(Debug, Clone, Serialize)]
pub struct TrainingSample {
    pub prompt: String,
    pub tools: Vec<ToolTrace>,
    pub answer: String,
    pub usage: Usage,
}

/// One tool call inside an exported sample.
#[derive(Debug, Clone, Serialize)]
pub struct ToolTrace {
    pub name: String,
    pub arguments: Value,
    pub allowed: bool,
    pub ok: bool,
    pub output: String,
}

/// Read every `*.jsonl` trace in `directory` and turn complete runs into
/// training samples. Runs without a final answer are skipped.
pub fn export_samples(directory: &Path) -> Result<Vec<TrainingSample>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
        .with_context(|| format!("read trace directory {}", directory.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect();
    files.sort();
    let mut samples = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("read trace {}", file.display()))?;
        let mut tools = Vec::new();
        let mut result: Option<(String, String, Usage)> = None;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match value.get("type").and_then(Value::as_str) {
                Some("tool") => tools.push(ToolTrace {
                    name: value
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    arguments: value.get("arguments").cloned().unwrap_or(Value::Null),
                    allowed: value
                        .get("allowed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
                    output: value
                        .get("output")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                }),
                Some("result") => {
                    let prompt = value
                        .get("prompt")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let answer = value
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let usage = value
                        .get("usage")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()?
                        .unwrap_or_default();
                    result = Some((prompt, answer, usage));
                }
                _ => {}
            }
        }
        if let Some((prompt, answer, usage)) = result {
            samples.push(TrainingSample {
                prompt,
                tools,
                answer,
                usage,
            });
        }
    }
    Ok(samples)
}

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Drop values of key/token/secret/password fields before anything is logged.
pub fn redact(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let lowered = key.to_ascii_lowercase();
                    let sensitive = ["key", "token", "secret", "password"]
                        .iter()
                        .any(|needle| lowered.contains(needle));
                    let value = if sensitive {
                        Value::String("<redacted>".to_string())
                    } else {
                        redact(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        other => other.clone(),
    }
}

fn truncate(mut text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    text = text.chars().take(limit).collect();
    text.push_str("\\n… truncated");
    text
}

fn describe_tool_error(error: ToolError) -> String {
    match error {
        ToolError::InvalidParams(message) => format!("invalid arguments: {message}"),
        ToolError::Execution(error) => format!("{error:#}"),
    }
}

/// One agent run: model, limits, gates and optional trace.
pub struct Agent<'a> {
    model: &'a dyn ChatModel,
    model_name: String,
    /// Expose and allow only tools marked read-only.
    pub read_only: bool,
    pub max_steps: usize,
    pub max_tokens: Option<u64>,
    /// Tool executor; `None` dispatches through [`agent_api::call_tool`].
    pub runner: Option<ToolRunner<'a>>,
    /// Approval for mutating tools; `None` denies them.
    pub approve: Option<Approver<'a>>,
    /// Optional progress sink (tool calls as they finish).
    pub events: Option<&'a dyn Fn(AgentEvent)>,
    pub trace: Option<&'a TraceWriter>,
}

impl<'a> Agent<'a> {
    pub fn new(model: &'a dyn ChatModel, model_name: impl Into<String>) -> Self {
        Self {
            model,
            model_name: model_name.into(),
            read_only: true,
            max_steps: DEFAULT_MAX_STEPS,
            max_tokens: None,
            runner: None,
            approve: None,
            events: None,
            trace: None,
        }
    }

    /// Run one prompt to a final answer.
    pub fn run(&self, prompt: &str) -> Result<AgentOutcome> {
        let tools: Vec<ToolDefinition> = agent_api::tool_specs()
            .iter()
            .filter(|spec| !self.read_only || spec.read_only)
            .map(ToolDefinition::from_spec)
            .collect();
        let mut messages = vec![
            ChatMessage::system(SYSTEM_PROMPT),
            ChatMessage::user(prompt),
        ];
        let mut records = Vec::new();
        let mut usage = Usage::default();
        for step in 1..=self.max_steps.max(1) {
            let response = self.model.chat(&ChatRequest {
                model: self.model_name.clone(),
                messages: messages.clone(),
                tools: tools.clone(),
                temperature: None,
                max_tokens: self.max_tokens,
            })?;
            usage.input += response.usage.input;
            usage.output += response.usage.output;
            messages.push(ChatMessage::assistant(
                response.text.clone(),
                response.tool_calls.clone(),
            ));
            if response.tool_calls.is_empty() {
                let text = response.text.unwrap_or_default();
                if let Some(trace) = self.trace {
                    trace.append(&json!({
                        "ts": now_ts(),
                        "type": "result",
                        "model": self.model_name,
                        "step": step,
                        "prompt": prompt,
                        "text": text,
                        "usage": usage,
                    }))?;
                }
                return Ok(AgentOutcome {
                    text,
                    steps: step,
                    usage,
                    tool_calls: records,
                });
            }
            for call in &response.tool_calls {
                let record = self.execute(call, step)?;
                messages.push(ChatMessage::tool(call, record.output.clone()));
                records.push(record);
            }
        }
        bail!(
            "agent stopped after {} step(s) without a final answer",
            self.max_steps
        )
    }

    fn execute(&self, call: &ToolCall, step: usize) -> Result<ToolRecord> {
        let spec = agent_api::tool_spec(&call.name)
            .with_context(|| format!("model requested unknown tool '{}'", call.name))?;
        let allowed = if spec.read_only {
            true
        } else if self.read_only {
            false
        } else {
            self.approve
                .map(|approve| approve(&spec, &call.arguments))
                .unwrap_or(false)
        };
        let (ok, output) = if !allowed {
            let reason = if self.read_only && !spec.read_only {
                format!("tool '{}' is not available in read-only mode", call.name)
            } else {
                format!(
                    "tool '{}' requires approval that was not granted",
                    call.name
                )
            };
            (false, reason)
        } else {
            let result = match self.runner {
                Some(runner) => runner(&call.name, call.arguments.clone()),
                None => agent_api::call_tool(&call.name, call.arguments.clone())
                    .map_err(describe_tool_error),
            };
            match result {
                Ok(value) => {
                    let text =
                        serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
                    (true, truncate(text, MAX_TOOL_OUTPUT))
                }
                Err(error) => (false, truncate(error, MAX_TOOL_OUTPUT)),
            }
        };
        let record = ToolRecord {
            name: call.name.clone(),
            arguments: redact(&call.arguments),
            allowed,
            ok,
            output,
        };
        if let Some(events) = self.events {
            events(AgentEvent::Tool(record.clone()));
        }
        if let Some(trace) = self.trace {
            trace.append(&json!({
                "ts": now_ts(),
                "type": "tool",
                "model": self.model_name,
                "step": step,
                "tool": record.name,
                "arguments": record.arguments,
                "allowed": record.allowed,
                "ok": record.ok,
                "output": record.output,
            }))?;
        }
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ChatResponse, ToolCall};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct ScriptedModel {
        responses: Mutex<VecDeque<ChatResponse>>,
    }

    impl ScriptedModel {
        fn new(responses: Vec<ChatResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
            }
        }
    }

    impl ChatModel for ScriptedModel {
        fn chat(&self, _request: &ChatRequest) -> Result<ChatResponse> {
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .context("script exhausted")
        }
    }

    fn tool_call(name: &str, arguments: Value) -> ChatResponse {
        ChatResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_1".to_string(),
                name: name.to_string(),
                arguments,
            }],
            usage: Usage::default(),
        }
    }

    fn final_text(text: &str) -> ChatResponse {
        ChatResponse {
            text: Some(text.to_string()),
            tool_calls: Vec::new(),
            usage: Usage {
                input: 3,
                output: 2,
            },
        }
    }

    static TRACE_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn trace_writer() -> (TraceWriter, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "ocstudio-agent-test-{}-{}",
            std::process::id(),
            TRACE_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let writer = TraceWriter::create(&dir).unwrap();
        let path = writer.path().to_path_buf();
        (writer, path)
    }

    #[test]
    fn runs_a_read_only_tool_and_returns_the_final_answer() {
        let model = ScriptedModel::new(vec![
            tool_call("scan", json!({"cwd": "/tmp"})),
            final_text("done"),
        ]);
        let calls = Mutex::new(Vec::new());
        let runner = |name: &str, args: Value| {
            calls.lock().unwrap().push((name.to_string(), args));
            Ok(json!({"ok": true}))
        };
        let (trace, path) = trace_writer();
        let mut agent = Agent::new(&model, "test/model");
        agent.runner = Some(&runner);
        agent.trace = Some(&trace);
        let outcome = agent.run("inspect").unwrap();
        assert_eq!(outcome.text, "done");
        assert_eq!(outcome.steps, 2);
        assert_eq!(outcome.tool_calls.len(), 1);
        assert!(outcome.tool_calls[0].allowed);
        assert_eq!(calls.lock().unwrap()[0].0, "scan");
        let trace_text = std::fs::read_to_string(&path).unwrap();
        assert!(trace_text.contains("\"type\":\"tool\""));
        assert!(trace_text.contains("\"type\":\"result\""));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn read_only_mode_blocks_mutating_tools_without_calling_the_runner() {
        let model = ScriptedModel::new(vec![
            tool_call("profile_delete", json!({"name": "x"})),
            final_text("stopped"),
        ]);
        let called = AtomicUsize::new(0);
        let runner = |_name: &str, _args: Value| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        };
        let mut agent = Agent::new(&model, "test/model");
        agent.runner = Some(&runner);
        let outcome = agent.run("delete").unwrap();
        assert_eq!(called.load(Ordering::SeqCst), 0);
        assert!(!outcome.tool_calls[0].allowed);
        assert!(outcome.tool_calls[0].output.contains("read-only mode"));
    }

    #[test]
    fn mutations_require_approval_even_when_not_read_only() {
        let model = ScriptedModel::new(vec![
            tool_call("profile_delete", json!({"name": "x"})),
            final_text("stopped"),
        ]);
        let called = AtomicUsize::new(0);
        let runner = |_name: &str, _args: Value| {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        };
        let mut agent = Agent::new(&model, "test/model");
        agent.read_only = false;
        agent.runner = Some(&runner);
        let outcome = agent.run("delete").unwrap();
        assert_eq!(called.load(Ordering::SeqCst), 0);
        assert!(outcome.tool_calls[0].output.contains("not granted"));
    }

    #[test]
    fn stops_at_the_step_budget() {
        let model = ScriptedModel::new(vec![
            tool_call("scan", json!({})),
            tool_call("scan", json!({})),
        ]);
        let runner = |_name: &str, _args: Value| Ok(json!({}));
        let mut agent = Agent::new(&model, "test/model");
        agent.max_steps = 2;
        agent.runner = Some(&runner);
        let error = agent.run("loop").unwrap_err();
        assert!(format!("{error:#}").contains("without a final answer"));
    }

    #[test]
    fn exports_traces_as_training_samples() {
        let dir = std::env::temp_dir().join(format!(
            "ocstudio-export-test-{}-{}",
            std::process::id(),
            TRACE_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent-1.jsonl");
        let lines = [
            json!({"type": "tool", "tool": "scan", "arguments": {"cwd": "/tmp"}, "allowed": true, "ok": true, "output": "{}"}),
            json!({"type": "result", "prompt": "inspect", "text": "done", "usage": {"input": 5, "output": 2}}),
        ];
        std::fs::write(
            &path,
            lines
                .iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        )
        .unwrap();
        // A run without a result line is not a complete sample.
        std::fs::write(dir.join("agent-2.jsonl"), "{\"type\":\"tool\"}\n").unwrap();
        let samples = export_samples(&dir).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].prompt, "inspect");
        assert_eq!(samples[0].answer, "done");
        assert_eq!(samples[0].tools.len(), 1);
        assert_eq!(samples[0].tools[0].name, "scan");
        assert_eq!(
            samples[0].usage,
            Usage {
                input: 5,
                output: 2
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn redacts_sensitive_argument_fields() {
        let value = json!({"api_key": "sekret", "nested": {"token": "x"}, "keep": "me"});
        let redacted = redact(&value);
        assert_eq!(redacted["api_key"], "<redacted>");
        assert_eq!(redacted["nested"]["token"], "<redacted>");
        assert_eq!(redacted["keep"], "me");
        assert!(!redacted.to_string().contains("sekret"));
    }
}
