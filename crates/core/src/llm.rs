//! Minimal chat-model protocol for the in-process agent loop.
//!
//! One narrow trait keeps the loop independent of the vendor: the
//! OpenAI-compatible implementation reuses the provider transport in
//! [`crate::providers`], and an Anthropic implementation can be added without
//! touching the loop.

use crate::providers::{self, ApiKind};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Token accounting reported by the model, when available.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

/// One tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Who produced a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

/// One message in the conversation sent to the model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: Some(text.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: Some(text.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    pub fn assistant(text: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: text,
            tool_calls,
            tool_call_id: None,
        }
    }

    pub fn tool(call: &ToolCall, text: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: Some(text.into()),
            tool_calls: Vec::new(),
            tool_call_id: Some(call.id.clone()),
        }
    }
}

/// Tool description in the wire format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolDefinition {
    pub fn from_spec(spec: &crate::agent_api::ToolSpec) -> Self {
        Self {
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            parameters: spec.input_schema.clone(),
        }
    }
}

/// One model turn: conversation, tools and sampling options.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u64>,
}

/// One model answer: optional prose plus any requested tool calls.
#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
}

/// A model that answers one chat turn at a time.
pub trait ChatModel {
    fn chat(&self, request: &ChatRequest) -> Result<ChatResponse>;
}

/// OpenAI-compatible chat endpoint backed by the provider transport.
pub struct OpenAiModel {
    base_url: String,
    api_key_env: Option<String>,
    api_key: Option<String>,
    timeout_secs: u64,
}

impl OpenAiModel {
    pub fn new(
        base_url: impl Into<String>,
        api_key_env: Option<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key_env,
            api_key,
            timeout_secs: 120,
        }
    }

    pub fn with_timeout(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs;
        self
    }

    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }
}

impl ChatModel for OpenAiModel {
    fn chat(&self, request: &ChatRequest) -> Result<ChatResponse> {
        let token = providers::resolve_token(self.api_key_env.as_deref(), self.api_key.as_deref())?;
        let headers = providers::auth_headers(ApiKind::OpenAi, token.as_deref(), false);
        let body = request_body(request).to_string();
        let reply = providers::curl_request(
            &self.endpoint(),
            "POST",
            &headers,
            Some(&body),
            self.timeout_secs,
        )?;
        if !(200..300).contains(&reply.status) {
            bail!(
                "model endpoint returned HTTP {}{}",
                reply.status,
                providers::error_detail(&reply.body)
            );
        }
        parse_response(&reply.body)
    }
}

fn request_body(request: &ChatRequest) -> Value {
    let mut body = json!({
        "model": request.model,
        "messages": request.messages.iter().map(message_value).collect::<Vec<_>>(),
    });
    if !request.tools.is_empty() {
        body["tools"] = Value::Array(
            request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        }
                    })
                })
                .collect(),
        );
    }
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = request.max_tokens {
        body["max_tokens"] = json!(max_tokens);
    }
    body
}

fn message_value(message: &ChatMessage) -> Value {
    let mut value = json!({ "role": message.role.as_str() });
    if let Some(content) = &message.content {
        value["content"] = json!(content);
    }
    if !message.tool_calls.is_empty() {
        value["tool_calls"] = Value::Array(
            message
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments.to_string() }
                    })
                })
                .collect(),
        );
    }
    if let Some(id) = &message.tool_call_id {
        value["tool_call_id"] = json!(id);
    }
    value
}

/// Parse one OpenAI-compatible chat completion body.
pub fn parse_response(body: &str) -> Result<ChatResponse> {
    let value: Value =
        serde_json::from_str(body).context("model endpoint returned invalid JSON")?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string());
        bail!("model endpoint error: {message}");
    }
    let message = value
        .pointer("/choices/0/message")
        .context("model response has no choices[0].message")?;
    let text = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.is_empty());
    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in calls.iter().enumerate() {
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .context("tool call without a function name")?
                .to_string();
            let raw = call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let arguments = serde_json::from_str(raw)
                .with_context(|| format!("tool call '{name}' has invalid JSON arguments"))?;
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{index}"));
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
            });
        }
    }
    if text.is_none() && tool_calls.is_empty() {
        bail!("model response had neither text nor tool calls");
    }
    Ok(ChatResponse {
        text,
        tool_calls,
        usage: Usage {
            input: value
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output: value
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ChatRequest {
        ChatRequest {
            model: "test/model".into(),
            messages: vec![ChatMessage::system("sys"), ChatMessage::user("hi")],
            tools: vec![ToolDefinition {
                name: "scan".into(),
                description: "scan".into(),
                parameters: json!({"type": "object"}),
            }],
            temperature: None,
            max_tokens: Some(64),
        }
    }

    #[test]
    fn request_body_uses_openai_tool_shape() {
        let body = request_body(&request());
        assert_eq!(body["model"], "test/model");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "scan");
        assert_eq!(body["max_tokens"], 64);
    }

    #[test]
    fn tool_messages_round_trip() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "scan".into(),
            arguments: json!({"cwd": "/tmp"}),
        };
        let value = message_value(&ChatMessage::tool(&call, "{}"));
        assert_eq!(value["role"], "tool");
        assert_eq!(value["tool_call_id"], "call_1");
        let assistant = message_value(&ChatMessage::assistant(None, vec![call.clone()]));
        assert_eq!(assistant["tool_calls"][0]["function"]["name"], "scan");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            "{\"cwd\":\"/tmp\"}"
        );
    }

    #[test]
    fn parses_text_and_tool_calls() {
        let body = r#"{
          "choices": [{"message": {"role": "assistant", "content": "hello",
            "tool_calls": [{"id": "c1", "type": "function",
              "function": {"name": "scan", "arguments": "{\"cwd\": \"/tmp\"}"}}]}}],
          "usage": {"prompt_tokens": 10, "completion_tokens": 4}
        }"#;
        let response = parse_response(body).unwrap();
        assert_eq!(response.text.as_deref(), Some("hello"));
        assert_eq!(response.tool_calls[0].name, "scan");
        assert_eq!(response.tool_calls[0].arguments["cwd"], "/tmp");
        assert_eq!(
            response.usage,
            Usage {
                input: 10,
                output: 4
            }
        );
    }

    #[test]
    fn reports_endpoint_errors_without_echoing_secrets() {
        let error = parse_response(r#"{"error": {"message": "invalid api key"}}"#).unwrap_err();
        assert!(format!("{error:#}").contains("invalid api key"));
        let error = parse_response(r#"{"choices": []}"#).unwrap_err();
        assert!(format!("{error:#}").contains("choices"));
    }
}
