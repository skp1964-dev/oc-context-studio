//! OpenCode project and session API client.
//!
//! Calls the installed OpenCode CLI rather than HTTP directly so service
//! authentication and the user's OPENCODE_BIN override are respected.

use crate::apply;
use crate::inventory::{NativeModel, NativeSkill, NativeTool, Policy};
use crate::profile::Rule;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const API_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectRef {
    pub id: String,
    pub canonical: PathBuf,
    pub name: Option<String>,
    pub vcs: Option<String>,
    pub active: u64,
    pub updated: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRef {
    pub id: String,
    #[serde(rename = "projectID", alias = "project_id")]
    pub project_id: String,
    #[serde(rename = "parentID", alias = "parent_id")]
    pub parent_id: Option<String>,
    pub title: String,
    pub directory: PathBuf,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub created: u64,
    pub updated: u64,
    pub busy: bool,
    pub archived: bool,
    #[serde(default, alias = "permission", deserialize_with = "deserialize_rules")]
    pub permissions: Vec<Rule>,
    #[serde(default = "empty_metadata")]
    pub metadata: Value,
}

/// Native per-step context occupancy and bucket breakdown for a session
/// (`/api/experimental/session/:id/context/usage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextUsage {
    #[serde(rename = "sessionID", alias = "sessionId")]
    pub session_id: String,
    pub through_seq: u64,
    pub compacted: bool,
    pub compaction_count: usize,
    pub estimated_total: usize,
    pub window: ContextWindow,
    pub cache: ContextCache,
    pub prompt: ContextPrompt,
    pub buckets: Vec<ContextBucket>,
    pub steps: Vec<ContextStep>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextWindow {
    pub measured: usize,
    pub limit: usize,
    pub compaction_trigger: Option<usize>,
    pub reserve: Option<usize>,
    pub last_output: usize,
    pub last_reasoning: usize,
    pub model: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextCache {
    pub last: ContextCacheTotals,
    pub session: ContextCacheTotals,
    pub misses: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextCacheTotals {
    pub input: usize,
    pub cache_read: usize,
    pub cache_write: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextPrompt {
    pub source: String,
    pub system: Vec<ContextPromptPart>,
    pub tools: Vec<ContextPromptPart>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextPromptPart {
    pub label: String,
    pub source: String,
    pub chars: usize,
    pub tokens: usize,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextBucket {
    pub id: String,
    pub tokens: usize,
    pub count: usize,
    pub in_tok: Option<usize>,
    pub out_tok: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextStep {
    pub seq: u64,
    #[serde(rename = "messageID", alias = "messageId")]
    pub message_id: String,
    pub prompt: usize,
    pub input: usize,
    pub output: usize,
    pub reasoning: usize,
    pub cache_read: usize,
    pub cache_write: usize,
    pub delta: i64,
    pub primary: Option<String>,
    pub label: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ProjectTime {
    active: u64,
    updated: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ProjectPayload {
    id: String,
    canonical: PathBuf,
    name: Option<String>,
    vcs: Option<String>,
    time: ProjectTime,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SessionTime {
    created: u64,
    updated: u64,
    busy: Option<Value>,
    idle: Option<Value>,
    archived: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SessionLocation {
    directory: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SessionPayload {
    id: String,
    #[serde(rename = "projectID", alias = "project_id")]
    project_id: String,
    #[serde(rename = "parentID", alias = "parent_id")]
    parent_id: Option<String>,
    title: String,
    location: SessionLocation,
    agent: Option<String>,
    model: Option<Value>,
    time: SessionTime,
    archived: Option<Value>,
    #[serde(default, alias = "permission", deserialize_with = "deserialize_rules")]
    permissions: Vec<Rule>,
    #[serde(default = "empty_metadata")]
    metadata: Value,
}

fn empty_metadata() -> Value {
    Value::Object(Default::default())
}

fn deserialize_rules<'de, D>(deserializer: D) -> std::result::Result<Vec<Rule>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<Rule>>::deserialize(deserializer)?.unwrap_or_default())
}

fn opencode_bin() -> PathBuf {
    std::env::var_os("OPENCODE_BIN")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("opencode"))
}

/// List OpenCode projects. Archived filtering is opt-in.
pub fn list_projects(include_archived: bool) -> Result<Vec<ProjectRef>> {
    let endpoint = if include_archived {
        "/api/project".to_string()
    } else {
        "/api/project?archived=false".to_string()
    };
    list_data(api("GET", &endpoint, None, API_TIMEOUT)?)?
        .into_iter()
        .map(|value| {
            let payload: ProjectPayload = serde_json::from_value(value)
                .context("parse project from OpenCode API response")?;
            Ok(ProjectRef {
                id: payload.id,
                canonical: payload.canonical,
                name: payload.name,
                vcs: payload.vcs,
                active: payload.time.active,
                updated: payload.time.updated,
            })
        })
        .collect()
}

/// List sessions, optionally scoped by project or directory.
pub fn list_sessions(
    project: Option<&str>,
    directory: Option<&Path>,
    limit: usize,
    root_only: bool,
    include_archived: bool,
    search: Option<&str>,
) -> Result<Vec<SessionRef>> {
    let mut query = vec![format!("limit={limit}"), "order=desc".to_string()];
    if let Some(project) = project {
        query.push(format!("project={}", encode_query_value(project)));
    }
    if let Some(directory) = directory {
        query.push(format!(
            "directory={}",
            encode_query_value(&directory.to_string_lossy())
        ));
    }
    if root_only {
        query.push("parentID=null".to_string());
    }
    if !include_archived {
        query.push("archived=false".to_string());
    }
    if let Some(search) = search {
        query.push(format!("search={}", encode_query_value(search)));
    }
    let endpoint = format!("/api/session?{}", query.join("&"));
    list_data(api("GET", &endpoint, None, API_TIMEOUT)?)?
        .into_iter()
        .map(parse_session)
        .collect()
}

/// Read one session, validating its ID before placing it in an API path.
pub fn get_session(id: &str) -> Result<SessionRef> {
    if !apply::validate_session_id(id) {
        bail!("invalid session id format: {id}");
    }
    parse_session(data(api(
        "GET",
        &format!("/api/session/{id}"),
        None,
        API_TIMEOUT,
    )?))
}

/// Create a session in `directory`, optionally with an agent and model.
pub fn create_session(
    directory: &Path,
    agent: Option<&str>,
    model: Option<&str>,
    permissions: &[Rule],
    metadata: Value,
    title: Option<&str>,
) -> Result<SessionRef> {
    anyhow::ensure!(
        directory.is_dir(),
        "session directory does not exist: {}",
        directory.display()
    );
    let mut body = json!({
        "location": { "directory": directory },
        "permissions": permissions,
        "metadata": metadata,
    });
    if let Some(agent) = agent {
        body["agent"] = json!(agent);
    }
    if let Some(model) = model {
        body["model"] = parse_model_ref(model)?;
    }
    if let Some(title) = title {
        body["title"] = json!(title);
    }
    parse_session(data(api("POST", "/api/session", Some(&body), API_TIMEOUT)?))
}

/// PATCH session permissions and/or metadata; omitted values remain unchanged.
pub fn patch_session(
    id: &str,
    permissions: Option<&[Rule]>,
    metadata: Option<Value>,
) -> Result<()> {
    if !apply::validate_session_id(id) {
        bail!("invalid session id format: {id}");
    }
    let mut body = serde_json::Map::new();
    if let Some(permissions) = permissions {
        body.insert("permissions".to_string(), json!(permissions));
    }
    if let Some(metadata) = metadata {
        body.insert("metadata".to_string(), metadata);
    }
    api(
        "PATCH",
        &format!("/api/session/{id}"),
        Some(&Value::Object(body)),
        API_TIMEOUT,
    )?;
    Ok(())
}

/// Set the agent on a session through the dedicated API endpoint.
pub fn set_session_agent(id: &str, agent: &str) -> Result<()> {
    if !apply::validate_session_id(id) {
        bail!("invalid session id format: {id}");
    }
    api(
        "POST",
        &format!("/api/session/{id}/agent"),
        Some(&json!({ "agent": agent })),
        API_TIMEOUT,
    )?;
    Ok(())
}

/// Fork a session and return the new child session.
pub fn fork_session(id: &str) -> Result<SessionRef> {
    if !apply::validate_session_id(id) {
        bail!("invalid session id format: {id}");
    }
    parse_session(data(api(
        "POST",
        &format!("/api/session/{id}/fork"),
        None,
        API_TIMEOUT,
    )?))
}

/// Native context usage, window and step breakdown for a session. The endpoint
/// is experimental; callers should surface its availability rather than assume
/// it exists on every channel.
pub fn context_usage(session_id: &str) -> Result<ContextUsage> {
    if !apply::validate_session_id(session_id) {
        bail!("invalid session id format: {session_id}");
    }
    let response = api(
        "GET",
        &format!("/api/experimental/session/{session_id}/context/usage"),
        None,
        API_TIMEOUT,
    )?;
    serde_json::from_value(data(response)).context("parse native context usage")
}

/// Return whether the OpenCode service answers within the normal API timeout.
pub fn service_reachable() -> bool {
    api("GET", "/api/project", None, API_TIMEOUT).is_ok()
}

/// Effective model-visible tools reported by the live ocstudio plugin RPC.
/// Requires the plugin package to be loaded in the running OpenCode server.
pub fn effective_tools() -> Result<Vec<NativeTool>> {
    let response = api(
        "POST",
        "/api/rpc/ocstudio/tools",
        Some(&json!({"input": {}})),
        Duration::from_secs(5),
    )?;
    parse_tool_snapshot(&response)
}

/// Effective native skills (roots, explicit sources, catalogs, MCP and embedded
/// skills) reported by the live ocstudio plugin RPC.
pub fn effective_skills() -> Result<Vec<NativeSkill>> {
    let response = api(
        "POST",
        "/api/rpc/ocstudio/skills",
        Some(&json!({"input": {}})),
        Duration::from_secs(5),
    )?;
    parse_skill_snapshot(&response)
}

/// Effective tools, skills and model metadata in one RPC round-trip, as used by
/// `scan --native` to refresh the cached snapshot.
pub fn effective_snapshot() -> Result<(Vec<NativeTool>, Vec<NativeSkill>, Vec<NativeModel>)> {
    let response = api(
        "POST",
        "/api/rpc/ocstudio/snapshot",
        Some(&json!({"input": {}})),
        Duration::from_secs(5),
    )?;
    let text = response
        .get("output")
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .context("plugin RPC returned no native snapshot")?;
    let value: Value = serde_json::from_str(text).context("parse native snapshot")?;
    let tools = value
        .get("tools")
        .and_then(Value::as_array)
        .context("native snapshot has no tools array")?;
    let skills = value
        .get("skills")
        .and_then(Value::as_array)
        .context("native snapshot has no skills array")?;
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .map(|items| parse_model_array(items))
        .unwrap_or_default();
    Ok((parse_tool_array(tools), parse_skill_array(skills), models))
}

/// Effective policy statements from the native `/api/config` entries, in
/// precedence order (includes managed/Console-derived documents when exposed).
pub fn effective_policies() -> Result<Vec<Policy>> {
    let response = api("GET", "/api/config", None, Duration::from_secs(5))?;
    parse_config_policies(&response)
}

fn parse_config_policies(response: &Value) -> Result<Vec<Policy>> {
    let entries = response
        .as_array()
        .context("effective config response is not an array")?;
    let mut policies = Vec::new();
    for entry in entries {
        if entry.get("type").and_then(Value::as_str) != Some("document") {
            continue;
        }
        if let Some(info) = entry.get("info") {
            crate::inventory::collect_policies(info, &mut policies);
        }
    }
    Ok(policies)
}

fn parse_skill_snapshot(response: &Value) -> Result<Vec<NativeSkill>> {
    let text = response
        .get("output")
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .context("plugin RPC returned no skill snapshot")?;
    let value: Value = serde_json::from_str(text).context("parse native skill snapshot")?;
    let items = value
        .as_array()
        .or_else(|| value.get("data").and_then(Value::as_array))
        .context("native skill snapshot is not an array")?;
    Ok(parse_skill_array(items))
}

fn parse_skill_array(items: &[Value]) -> Vec<NativeSkill> {
    items
        .iter()
        .filter_map(|item| {
            Some(NativeSkill {
                id: item.get("id")?.as_str()?.to_string(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                autoinvoke: item
                    .get("autoinvoke")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                path: item
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                content_chars: item
                    .get("content_chars")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
            })
        })
        .collect()
}

fn parse_tool_snapshot(response: &Value) -> Result<Vec<NativeTool>> {
    let text = response
        .get("output")
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .context("plugin RPC returned no tool snapshot")?;
    let value: Value = serde_json::from_str(text).context("parse native tool snapshot")?;
    let items = value
        .as_array()
        .context("native tool snapshot is not an array")?;
    Ok(parse_tool_array(items))
}

fn parse_tool_array(items: &[Value]) -> Vec<NativeTool> {
    items
        .iter()
        .filter_map(|item| {
            Some(NativeTool {
                id: item.get("id")?.as_str()?.to_string(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                namespace: item
                    .get("namespace")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                description_chars: item
                    .get("description_chars")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
                input_chars: item.get("input_chars").and_then(Value::as_u64).unwrap_or(0) as usize,
            })
        })
        .collect()
}

fn parse_model_array(items: &[Value]) -> Vec<NativeModel> {
    items
        .iter()
        .filter_map(|item| {
            let provider = item
                .get("provider")
                .or_else(|| item.get("providerID"))?
                .as_str()?
                .to_string();
            let id = item
                .get("id")
                .or_else(|| item.get("modelID"))?
                .as_str()?
                .to_string();
            let limit = item.get("limit");
            let number = |key: &str| {
                item.get(key)
                    .or_else(|| limit.and_then(|limit| limit.get(key)))
                    .and_then(Value::as_u64)
            };
            Some(NativeModel {
                provider,
                id,
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                context: number("context").unwrap_or(0) as usize,
                input: number("input").map(|value| value as usize),
                output: number("output").unwrap_or(0) as usize,
            })
        })
        .collect()
}

fn parse_model_ref(model: &str) -> Result<Value> {
    let (provider, model_and_variant) = model
        .split_once('/')
        .context("model must use provider/id or provider/id#variant")?;
    let (id, variant) = match model_and_variant.split_once('#') {
        Some((id, variant)) if !variant.is_empty() => (id, Some(variant)),
        Some(_) => bail!("model variant cannot be empty"),
        None => (model_and_variant, None),
    };
    if provider.is_empty()
        || id.is_empty()
        || provider.contains('#')
        || id.contains('#')
        || variant.is_some_and(|variant| variant.contains('#'))
    {
        bail!("model must use provider/id or provider/id#variant");
    }
    let mut reference = json!({ "providerID": provider, "id": id });
    if let Some(variant) = variant {
        reference["variant"] = json!(variant);
    }
    Ok(reference)
}

fn parse_session(value: Value) -> Result<SessionRef> {
    let payload: SessionPayload =
        serde_json::from_value(data(value)).context("parse session from OpenCode API response")?;
    Ok(SessionRef {
        id: payload.id,
        project_id: payload.project_id,
        parent_id: payload.parent_id,
        title: payload.title,
        directory: payload.location.directory,
        agent: payload.agent,
        model: payload.model.as_ref().and_then(model_label),
        created: payload.time.created,
        updated: payload.time.updated,
        busy: session_is_busy(&payload.time),
        archived: payload
            .archived
            .as_ref()
            .or(payload.time.archived.as_ref())
            .is_some_and(value_is_true),
        permissions: payload.permissions,
        metadata: payload.metadata,
    })
}

fn value_is_true(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_u64().is_some_and(|value| value > 0),
        _ => false,
    }
}

fn session_is_busy(time: &SessionTime) -> bool {
    match time.busy.as_ref() {
        Some(Value::Bool(busy)) => *busy,
        Some(Value::Number(busy)) => {
            let Some(busy) = busy.as_u64() else {
                return false;
            };
            match time.idle.as_ref().and_then(Value::as_u64) {
                Some(idle) => busy > idle,
                None => busy > 0,
            }
        }
        _ => false,
    }
}

fn model_label(model: &Value) -> Option<String> {
    if let Some(model) = model.as_str() {
        return Some(model.to_string());
    }
    let provider = model.get("providerID")?.as_str()?;
    let id = model.get("id")?.as_str()?;
    let variant = model.get("variant").and_then(Value::as_str);
    Some(match variant {
        Some(variant) => format!("{provider}/{id}#{variant}"),
        None => format!("{provider}/{id}"),
    })
}

fn list_data(value: Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(values) => Ok(values),
        Value::Object(mut object) => object
            .remove("data")
            .and_then(|data| data.as_array().cloned())
            .context("OpenCode API response has no data array"),
        _ => bail!("OpenCode API response is not a list"),
    }
}

fn data(value: Value) -> Value {
    value
        .get("data")
        .filter(|data| data.is_object())
        .cloned()
        .unwrap_or(value)
}

fn encode_query_value(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn api(method: &str, endpoint: &str, body: Option<&Value>, timeout: Duration) -> Result<Value> {
    let binary = opencode_bin();
    let mut command = Command::new(&binary);
    command
        .arg("api")
        .arg(method)
        .arg(endpoint)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(body) = body {
        command.arg("--data").arg(serde_json::to_string(body)?);
    }

    let mut child = command
        .spawn()
        .with_context(|| format!("start OpenCode API client ({})", binary.display()))?;
    let stdout = child.stdout.take().context("capture OpenCode API stdout")?;
    let stderr = child.stderr.take().context("capture OpenCode API stderr")?;
    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = stdout_tx.send(read_pipe(stdout));
    });
    thread::spawn(move || {
        let _ = stderr_tx.send(read_pipe(stderr));
    });
    let started = Instant::now();

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "OpenCode API request timed out after {} seconds",
                    timeout.as_secs_f64()
                );
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error).context("wait for OpenCode API client");
            }
        }
    };

    let remaining = || timeout.saturating_sub(started.elapsed());
    let stdout = stdout_rx
        .recv_timeout(remaining())
        .context("timed out reading OpenCode API stdout")??;
    let stderr = stderr_rx
        .recv_timeout(remaining())
        .context("timed out reading OpenCode API stderr")??;

    if !status.success() {
        bail!(api_error_message(&stdout, &stderr));
    }
    if stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&stdout).context("parse OpenCode API JSON response")
}

fn read_pipe(mut pipe: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    pipe.read_to_end(&mut output)?;
    Ok(output)
}

fn api_error_message(stdout: &[u8], stderr: &[u8]) -> String {
    for output in [stdout, stderr] {
        if let Ok(value) = serde_json::from_slice::<Value>(output) {
            if let Some(message) = value
                .get("error")
                .and_then(|error| error.get("message").or(Some(error)))
                .and_then(Value::as_str)
            {
                return format!("OpenCode API error: {message}");
            }
        }
    }
    let stderr_detail = String::from_utf8_lossy(stderr).trim().to_string();
    let detail = if stderr_detail.is_empty() {
        String::from_utf8_lossy(stdout).trim().to_string()
    } else {
        stderr_detail
    };
    let lower = detail.to_ascii_lowercase();
    if lower.contains("connection refused")
        || lower.contains("fetch failed")
        || lower.contains("timed out")
        || lower.contains("econnrefused")
    {
        return "OpenCode service not responding. Start it with 'opencode serve --service' or run 'opencode restart'.".to_string();
    }
    if detail.is_empty() {
        "OpenCode API request failed".to_string()
    } else {
        format!("OpenCode API request failed: {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{SystemTime, UNIX_EPOCH};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct TestEnv {
        _lock: MutexGuard<'static, ()>,
        old_bin: Option<OsString>,
    }

    impl TestEnv {
        fn new() -> Self {
            let lock = ENV_LOCK.lock().unwrap();
            Self {
                _lock: lock,
                old_bin: std::env::var_os("OPENCODE_BIN"),
            }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            match self.old_bin.take() {
                Some(value) => std::env::set_var("OPENCODE_BIN", value),
                None => std::env::remove_var("OPENCODE_BIN"),
            }
        }
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("ocstudio-api-{}-{nonce}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn executable(&self, script: &str) -> PathBuf {
            let path = self.0.join("opencode-fixture");
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture_env(script: &str) -> (TestEnv, TestDir, PathBuf) {
        let env = TestEnv::new();
        let dir = TestDir::new();
        let binary = dir.executable(script);
        std::env::set_var("OPENCODE_BIN", &binary);
        (env, dir, binary)
    }

    #[test]
    fn decodes_project_and_session_api_shapes() {
        let projects = list_data(json!([{
            "id": "project-hash",
            "canonical": "/work/project",
            "vcs": "git",
            "time": { "active": 12, "updated": 10 },
            "futureField": true
        }]))
        .unwrap();
        let raw: ProjectPayload = serde_json::from_value(projects[0].clone()).unwrap();
        assert_eq!(raw.id, "project-hash");
        assert_eq!(raw.time.active, 12);

        let session = parse_session(json!({
            "data": {
                "id": "ses_123",
                "projectID": "project-hash",
                "parentID": null,
                "title": "Fixture",
                "location": { "directory": "/work/project" },
                "agent": "build",
                "model": { "providerID": "test", "id": "model", "variant": "high" },
                "time": { "created": 2, "updated": 3, "busy": true },
                "permissions": [{ "action": "skill", "resource": "*", "effect": "deny" }],
                "metadata": { "other": true },
                "unknown": "ignored"
            }
        }))
        .unwrap();
        assert_eq!(session.id, "ses_123");
        assert_eq!(session.project_id, "project-hash");
        assert_eq!(session.directory, PathBuf::from("/work/project"));
        assert_eq!(session.model.as_deref(), Some("test/model#high"));
        assert!(session.busy);
        assert_eq!(session.permissions.len(), 1);
        assert_eq!(session.metadata["other"], true);
    }

    #[test]
    fn determines_busy_state_from_api_timestamps() {
        let busy = SessionTime {
            busy: Some(json!(20)),
            idle: Some(json!(10)),
            ..SessionTime::default()
        };
        let idle = SessionTime {
            busy: Some(json!(10)),
            idle: Some(json!(20)),
            ..SessionTime::default()
        };
        assert!(session_is_busy(&busy));
        assert!(!session_is_busy(&idle));
    }
    #[test]
    fn encodes_query_values_and_parses_model_variants() {
        assert_eq!(encode_query_value("/work/a b"), "%2Fwork%2Fa%20b");
        assert_eq!(
            parse_model_ref("provider/model#high").unwrap(),
            json!({ "providerID": "provider", "id": "model", "variant": "high" })
        );
        assert!(parse_model_ref("broken").is_err());
        assert!(parse_model_ref("provider/model#").is_err());
        assert!(parse_model_ref("provider/model#high#other").is_err());
    }

    #[test]
    fn sends_api_args_and_parses_data_envelope() {
        let capture =
            std::env::temp_dir().join(format!("ocstudio-api-args-{}", std::process::id()));
        let script = format!(
            r##"#!/bin/sh
printf '%s\n' "$@" > '{}'
printf '%s\n' '{{"data":{{"ok":true}}}}'
"##,
            capture.display()
        );
        let (_env, _dir, _) = fixture_env(&script);
        let output = api(
            "PATCH",
            "/api/session/ses_1",
            Some(&json!({"title":"x"})),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(data(output)["ok"], true);
        let args = fs::read_to_string(&capture).unwrap();
        assert!(args.contains("api\nPATCH\n/api/session/ses_1\n--data\n{\"title\":\"x\"}"));
        let _ = fs::remove_file(capture);
    }

    #[test]
    fn creates_session_with_model_and_overlay_in_api_body() {
        let env = TestEnv::new();
        let dir = TestDir::new();
        let capture = dir.0.join("args.txt");
        let response = dir.0.join("response.json");
        let directory = std::env::temp_dir();
        let rule = Rule::new("skill", "*", "deny");
        let marker = json!({ "ocstudio": { "profile": "lean" } });
        fs::write(
            &response,
            serde_json::to_vec(&json!({
                "data": {
                    "id": "ses_created",
                    "projectID": "project",
                    "title": "fixture",
                    "location": { "directory": directory },
                    "model": { "providerID": "provider", "id": "model", "variant": "high" },
                    "time": {},
                    "permissions": [rule],
                    "metadata": marker,
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let script = format!(
            r##"#!/bin/sh
printf '%s\n' "$@" > '{}'
cat '{}'
"##,
            capture.display(),
            response.display()
        );
        let binary = dir.executable(&script);
        std::env::set_var("OPENCODE_BIN", binary);

        let session = create_session(
            &directory,
            Some("ocstudio-lean"),
            Some("provider/model#high"),
            std::slice::from_ref(&rule),
            marker.clone(),
            Some("fixture"),
        )
        .unwrap();
        assert_eq!(session.id, "ses_created");
        assert_eq!(session.model.as_deref(), Some("provider/model#high"));

        let args = fs::read_to_string(capture).unwrap();
        let body_arg = args.lines().nth(4).unwrap();
        let body: Value = serde_json::from_str(body_arg).unwrap();
        assert_eq!(
            body["location"]["directory"],
            directory.to_string_lossy().as_ref()
        );
        assert_eq!(body["agent"], "ocstudio-lean");
        assert_eq!(body["model"]["variant"], "high");
        assert_eq!(body["permissions"][0]["effect"], "deny");
        assert_eq!(body["metadata"], marker);
        drop(env);
    }
    #[test]
    fn rejects_malformed_api_json() {
        let script = "#!/bin/sh\nprintf '{'\n";
        let (_env, _dir, _) = fixture_env(script);
        let error = api("GET", "/api/project", None, Duration::from_secs(1)).unwrap_err();
        assert!(error
            .to_string()
            .contains("parse OpenCode API JSON response"));
    }
    #[test]
    fn reports_api_error_message_and_timeout() {
        let script = r##"#!/bin/sh
printf '%s' '{"error":{"message":"fixture failed"}}' >&2
exit 7
"##;
        let (_env, _dir, _) = fixture_env(script);
        let error = api("GET", "/api/project", None, Duration::from_secs(1)).unwrap_err();
        assert!(error.to_string().contains("fixture failed"));
        drop(_env);
        drop(_dir);

        let script = "#!/bin/sh\nexec sleep 2\n";
        let (_env, _dir, _) = fixture_env(script);
        let error = api("GET", "/api/project", None, Duration::from_millis(30)).unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }

    #[test]
    fn parses_plugin_tool_snapshot() {
        let response = json!({
            "output": {
                "text": "[{\"id\":\"opencode_console_run\",\"name\":\"run\",\"namespace\":\"opencode_console\"},{\"id\":\"read\",\"name\":\"read\",\"namespace\":null}]"
            }
        });
        let tools = parse_tool_snapshot(&response).unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].id, "opencode_console_run");
        assert_eq!(tools[0].namespace.as_deref(), Some("opencode_console"));
        assert_eq!(tools[1].namespace, None);

        assert!(parse_tool_snapshot(&json!({"output": {}})).is_err());
    }

    #[test]
    fn parses_plugin_skill_snapshot() {
        let response = json!({
            "output": {
                "text": "[{\"id\":\"opencode\",\"name\":\"OpenCode\",\"description\":\"built in\",\"autoinvoke\":true,\"path\":\"skill://opencode/SKILL.md\",\"content_chars\":12}]"
            }
        });
        let skills = parse_skill_snapshot(&response).unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].id, "opencode");
        assert_eq!(skills[0].path, "skill://opencode/SKILL.md");
        assert!(skills[0].autoinvoke);

        // Tolerate the raw `{location, data}` wrapper as well.
        let response = json!({
            "output": {
                "text": "{\"data\":[{\"id\":\"team:deploy\",\"path\":\"skill://team:deploy/SKILL.md\"}]}"
            }
        });
        let skills = parse_skill_snapshot(&response).unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].id, "team:deploy");
        assert_eq!(skills[0].name, "");
        assert!(skills[0].autoinvoke);
        assert!(parse_skill_snapshot(&json!({"output": {}})).is_err());
    }

    #[test]
    fn parses_effective_config_policies_in_order() {
        let response = json!([
            {
                "type": "document",
                "path": "/p/config",
                "info": {
                    "policies": [
                        {"action": "skill.use", "resource": "team:*", "effect": "deny"},
                        {"action": "skill.use", "resource": "team:deploy", "effect": "allow"}
                    ]
                }
            },
            {"type": "directory", "path": "/p"},
            {
                "type": "document",
                "info": {
                    "experimental": {
                        "policies": [
                            {"action": "mcp.use", "resource": "*", "effect": "deny"}
                        ]
                    }
                }
            }
        ]);
        let policies = parse_config_policies(&response).unwrap();
        assert_eq!(policies.len(), 3);
        assert_eq!(policies[0].resource, "team:*");
        assert_eq!(policies[1].resource, "team:deploy");
        assert_eq!(policies[2].action, "mcp.use");
        assert_eq!(policies[2].resource, "*");
        assert!(parse_config_policies(&json!({})).is_err());
    }
}
