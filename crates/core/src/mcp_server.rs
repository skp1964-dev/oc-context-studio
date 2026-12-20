//! MCP stdio server for OC Context Studio capabilities.
//!
//! The transport is newline-delimited JSON-RPC 2.0 over stdin/stdout. All
//! operations come from `agent_api`; this module only implements discovery
//! (`tools/list`), invocation (`tools/call`), initialization and response
//! framing.

use crate::agent_api::{self, ToolError};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const SERVER_NAME: &str = "ocstudio";
const LATEST_PROTOCOL_VERSION: &str = "2026-07-28";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

const INSTRUCTIONS: &str = "OC Context Studio manages OpenCode profiles, skills, MCP servers and context budgets. Start with scan, profile_list and profile_show. Use profile_set then apply to change what an agent sees, and skill_new/skill_add plus profile_set to make a skill available. All tools return JSON. Mutating tools write user configuration; prefer targeted changes. Interactive launch, project/session browsing and plugin management remain CLI-only.";

const READ_ONLY_INSTRUCTIONS: &str = "OC Context Studio is running in read-only MCP mode. Only discovery and inspection tools are exposed. Mutating management tools require starting the server with --allow-mutations.";

const RPC_PARSE_ERROR: i64 = -32700;
const RPC_INVALID_REQUEST: i64 = -32600;
const RPC_METHOD_NOT_FOUND: i64 = -32601;
const RPC_INVALID_PARAMS: i64 = -32602;

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: RPC_INVALID_PARAMS,
            message: message.into(),
        }
    }

    fn method_not_found(method: &str) -> Self {
        Self {
            code: RPC_METHOD_NOT_FOUND,
            message: format!("method not found: {method}"),
        }
    }
}

fn response_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn response_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn initialize(params: &Value, read_only: bool) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        LATEST_PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
        "instructions": if read_only { READ_ONLY_INSTRUCTIONS } else { INSTRUCTIONS },
    })
}

fn tools_list(read_only: bool) -> Value {
    let tools: Vec<Value> = agent_api::tool_specs()
        .into_iter()
        .filter(|tool| !read_only || tool.read_only)
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.input_schema,
                "annotations": {
                    "readOnlyHint": tool.read_only,
                    "destructiveHint": tool.destructive,
                    "openWorldHint": tool.open_world,
                },
            })
        })
        .collect();
    json!({ "tools": tools })
}

fn tools_call(params: &Value, read_only: bool) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("tools/call requires a string `name`"))?;
    let spec = agent_api::tool_specs()
        .into_iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| RpcError::invalid_params(format!("unknown tool: {name}")))?;
    if read_only && !spec.read_only {
        return Err(RpcError::invalid_params(format!(
            "tool `{name}` is not available in read-only mode"
        )));
    }
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => {
            return Err(RpcError::invalid_params(
                "tools/call `arguments` must be an object",
            ))
        }
    };

    match agent_api::call_tool(name, arguments) {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false,
            }))
        }
        Err(ToolError::InvalidParams(message)) => Err(RpcError::invalid_params(message)),
        Err(ToolError::Execution(error)) => Ok(json!({
            "content": [{ "type": "text", "text": format!("{error:#}") }],
            "isError": true,
        })),
    }
}

fn process_message(message: Value, read_only: bool) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(response_error(
            Value::Null,
            RPC_INVALID_REQUEST,
            "invalid request: expected a JSON object",
        ));
    };
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return id.map(|id| response_error(id, RPC_INVALID_REQUEST, "method missing"));
    };
    // Notifications have no id and never receive a response.
    let id = id?;
    let params = object.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(initialize(&params, read_only)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_list(read_only)),
        "tools/call" => tools_call(&params, read_only),
        _ => Err(RpcError::method_not_found(method)),
    };
    Some(match result {
        Ok(result) => response_ok(id, result),
        Err(error) => response_error(id, error.code, error.message),
    })
}

/// Run the MCP server on stdin/stdout.
pub fn serve(read_only: bool) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_io(stdin.lock(), stdout.lock(), read_only)
}

/// Run the MCP server over arbitrary buffered streams (used by tests).
pub fn serve_io<R: BufRead, W: Write>(reader: R, mut writer: W, read_only: bool) -> Result<()> {
    for line in reader.lines() {
        let line = line.context("read MCP input")?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(message) => process_message(message, read_only),
            Err(error) => Some(response_error(
                Value::Null,
                RPC_PARSE_ERROR,
                format!("parse error: {error}"),
            )),
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut writer, &response).context("write MCP response")?;
            writer.write_all(b"\n").context("write MCP newline")?;
            writer.flush().context("flush MCP response")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str, read_only: bool) -> Vec<Value> {
        let mut output = Vec::new();
        serve_io(
            std::io::Cursor::new(input.as_bytes()),
            &mut output,
            read_only,
        )
        .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn initializes_and_lists_tools() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
        );
        let responses = run(input, false);
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["result"]["serverInfo"]["name"], "ocstudio");
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
        let tools = responses[1]["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "scan"));
        assert!(tools.iter().any(|tool| tool["name"] == "profile_set"));
        assert!(tools
            .iter()
            .any(|tool| tool["annotations"]["readOnlyHint"] == true));
    }

    #[test]
    fn negotiates_the_latest_protocol() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2026-07-28\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n"
        );
        let responses = run(input, false);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2026-07-28");
    }

    #[test]
    fn read_only_mode_filters_mutations() {
        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n",
            true,
        );
        let tools = responses[0]["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "scan"));
        assert!(!tools.iter().any(|tool| tool["name"] == "profile_set"));
        assert!(tools
            .iter()
            .all(|tool| tool["annotations"]["readOnlyHint"] == true));

        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"profile_set\",\"arguments\":{\"name\":\"work\"}}}\n",
            true,
        );
        assert_eq!(responses[0]["error"]["code"], RPC_INVALID_PARAMS);
    }

    #[test]
    fn reports_invalid_tools_and_arguments() {
        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"no_such_tool\",\"arguments\":{}}}\n",
            false,
        );
        assert_eq!(responses[0]["error"]["code"], RPC_INVALID_PARAMS);

        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"profile_show\",\"arguments\":{}}}\n",
            false,
        );
        assert_eq!(responses[0]["error"]["code"], RPC_INVALID_PARAMS);

        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"profile_show\",\"arguments\":{\"name\":\"__ocstudio_mcp_missing_profile__\"}}}\n",
            false,
        );
        assert_eq!(responses[0]["result"]["isError"], true);
    }

    #[test]
    fn invokes_a_read_only_tool() {
        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"profile_list\",\"arguments\":{}}}\n",
            true,
        );
        assert_eq!(responses[0]["result"]["isError"], false);
        let text = responses[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("text content");
        let value: Value = serde_json::from_str(text).expect("tool JSON");
        assert!(value.is_array());
    }

    #[test]
    fn ignores_notifications_and_handles_parse_errors() {
        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            false,
        );
        assert!(responses.is_empty());

        let responses = run("not-json\n", false);
        assert_eq!(responses[0]["error"]["code"], RPC_PARSE_ERROR);
        assert!(responses[0]["id"].is_null());
    }

    #[test]
    fn ping_and_unknown_methods() {
        let responses = run(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"nope\"}\n",
            false,
        );
        assert_eq!(responses[0]["result"], json!({}));
        assert_eq!(responses[1]["error"]["code"], RPC_METHOD_NOT_FOUND);
    }
}
