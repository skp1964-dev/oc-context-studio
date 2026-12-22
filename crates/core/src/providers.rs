//! Probe and onboard arbitrary OpenAI- or Anthropic-compatible model providers.
//!
//! A provider is probed through its model list endpoint (using `curl`, like
//! remote MCP measurement), optionally tested with a tiny generation, then
//! written into the active native OpenCode config as a V2 `providers.<id>`
//! entry through the validated, backed-up, atomic editor. Declared endpoints
//! are surfaced in the inventory and their models are offered in profiles.
//! Literal API keys are never stored: `--api-key-env VAR` becomes a
//! `{env:VAR}` reference; a transient token is accepted only for probing and
//! connection tests.

use crate::config_edit;
use crate::library::valid_name;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

/// Package used for generic OpenAI-compatible providers in V2 config.
pub const OPENAI_COMPAT_PACKAGE: &str = "@opencode/ai/providers/openai-compatible";
/// Package used for generic Anthropic-compatible providers in V2 config.
pub const ANTHROPIC_COMPAT_PACKAGE: &str = "@opencode/ai/providers/anthropic-compatible";
/// Anthropic Messages API version header sent while probing/testing.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Wire protocol of a custom provider endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiKind {
    #[default]
    OpenAi,
    Anthropic,
}

impl ApiKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI-compatible",
            Self::Anthropic => "Anthropic-compatible",
        }
    }

    pub fn package(self) -> &'static str {
        match self {
            Self::OpenAi => OPENAI_COMPAT_PACKAGE,
            Self::Anthropic => ANTHROPIC_COMPAT_PACKAGE,
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let value = raw.trim().to_ascii_lowercase();
        match value.as_str() {
            "openai" | "openai-compatible" | "openai_compatible" | "oa" => Ok(Self::OpenAi),
            "anthropic" | "anthropic-compatible" | "anthropic_compatible" | "claude" => {
                Ok(Self::Anthropic)
            }
            _ => bail!("unknown API kind '{raw}' (expected openai or anthropic)"),
        }
    }
}

impl std::str::FromStr for ApiKind {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// A common local model server preset offered by the GUI and CLI.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct LocalPreset {
    pub label: &'static str,
    pub url: &'static str,
    pub kind: ApiKind,
}

/// Local endpoints probed by `provider discover` and the GUI's localhost scan.
pub const LOCAL_PRESETS: &[LocalPreset] = &[
    LocalPreset {
        label: "Basalt",
        url: "http://127.0.0.1:8080/v1",
        kind: ApiKind::OpenAi,
    },
    LocalPreset {
        label: "Ollama",
        url: "http://127.0.0.1:11434/v1",
        kind: ApiKind::OpenAi,
    },
    LocalPreset {
        label: "LM Studio",
        url: "http://127.0.0.1:1234/v1",
        kind: ApiKind::OpenAi,
    },
    LocalPreset {
        label: "vLLM",
        url: "http://127.0.0.1:8000/v1",
        kind: ApiKind::OpenAi,
    },
];

/// Model metadata discovered from an endpoint's model list.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_modalities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_modalities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
}

/// Result of probing an OpenAI- or Anthropic-compatible endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    #[serde(default)]
    pub kind: ApiKind,
    pub source_url: String,
    pub base_url: String,
    pub models_url: String,
    pub models: Vec<ModelInfo>,
    /// Optional tiny-generation test attached by `probe --test`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<EndpointTest>,
}

/// Outcome of a tiny connection/completion request against an endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointTest {
    pub ok: bool,
    #[serde(default)]
    pub kind: ApiKind,
    pub model: String,
    pub url: String,
    pub status: u16,
    pub elapsed_ms: u64,
    pub text: String,
    pub error: String,
}

/// Options for the high-level `onboard` flow.
pub struct OnboardOptions<'a> {
    pub id: &'a str,
    pub name: Option<&'a str>,
    pub url: &'a str,
    pub kind: ApiKind,
    pub api_key_env: Option<&'a str>,
    /// Transient token for probing/testing only; never written to disk.
    pub api_key: Option<&'a str>,
    pub model_filter: &'a [String],
    pub no_probe: bool,
    pub force: bool,
    /// Run a tiny generation test against the first selected model first.
    pub test: bool,
}

/// Summary of a provider written to the native config.
#[derive(Debug, Clone, Serialize)]
pub struct OnboardResult {
    pub id: String,
    pub name: String,
    pub path: std::path::PathBuf,
    pub kind: ApiKind,
    pub base_url: String,
    pub models: Vec<String>,
    pub api_key_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe: Option<ProbeResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<EndpointTest>,
}

/// Configured provider summary for `provider list`, the GUI and inventory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSummary {
    pub id: String,
    pub block: String,
    #[serde(default)]
    pub kind: ApiKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    /// Declared context windows for models that carry `limit.context`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_contexts: BTreeMap<String, usize>,
    /// True when listed in `disabled_providers`, or excluded by an
    /// `enabled_providers` allowlist.
    #[serde(default)]
    pub disabled: bool,
}

fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn number_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().filter(|n| *n > 0).map(|n| n as u64))
        .or_else(|| {
            value
                .as_f64()
                .filter(|n| *n > 0.0 && n.is_finite())
                .map(|n| n as u64)
        })
        .filter(|n| *n > 0)
}

fn first_u64(value: &Value, paths: &[&str]) -> Option<u64> {
    paths
        .iter()
        .find_map(|path| lookup(value, path).and_then(number_u64))
}

fn string_list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn first_strings(value: &Value, paths: &[&str]) -> Vec<String> {
    for path in paths {
        if let Some(found) = lookup(value, path) {
            let list = string_list(found);
            if !list.is_empty() {
                return list;
            }
        }
    }
    Vec::new()
}

fn normalize_modalities(list: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in list {
        let item = item.trim().to_ascii_lowercase();
        if item.is_empty() || out.contains(&item) {
            continue;
        }
        out.push(item);
    }
    out
}

fn first_bool(value: &Value, paths: &[&str]) -> Option<bool> {
    paths
        .iter()
        .find_map(|path| lookup(value, path).and_then(Value::as_bool))
}

fn supported_parameters(value: &Value) -> Option<Vec<String>> {
    lookup(value, "supported_parameters")
        .or_else(|| lookup(value, "supportedParameters"))
        .map(string_list)
        .filter(|v| !v.is_empty())
}

fn parse_reasoning(value: &Value) -> (Option<bool>, Vec<String>) {
    let mut supported: Option<bool> = None;
    let mut efforts: Vec<String> = Vec::new();
    for path in ["reasoning", "capabilities.reasoning"] {
        let Some(found) = lookup(value, path) else {
            continue;
        };
        match found {
            Value::Bool(flag) => {
                if supported.is_none() {
                    supported = Some(*flag);
                }
            }
            Value::Object(object) => {
                if let Some(flag) = object.get("supported").and_then(Value::as_bool) {
                    supported = Some(flag);
                }
                for key in ["supported_efforts", "effort", "efforts"] {
                    if let Some(raw) = object.get(key) {
                        let list = string_list(raw);
                        if !list.is_empty() {
                            efforts = list;
                        }
                    }
                }
                if supported.is_none()
                    && (object.contains_key("supported_efforts")
                        || object.contains_key("effort")
                        || object.contains_key("efforts"))
                {
                    supported = Some(true);
                }
            }
            _ => {}
        }
    }
    if supported.is_none() {
        if let Some(params) = supported_parameters(value) {
            if params.iter().any(|p| {
                p.eq_ignore_ascii_case("reasoning") || p.eq_ignore_ascii_case("include_reasoning")
            }) {
                supported = Some(true);
            }
        }
    }
    let mut clean = Vec::new();
    for effort in efforts {
        let effort = effort.trim().to_string();
        if effort.is_empty() || effort.eq_ignore_ascii_case("none") || clean.contains(&effort) {
            continue;
        }
        clean.push(effort);
    }
    if supported.is_none() && !clean.is_empty() {
        supported = Some(true);
    }
    (supported, clean)
}

fn parse_model(value: &Value) -> Option<ModelInfo> {
    let object = value.as_object()?;
    let id = ["id", "model", "name"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    if id.chars().any(char::is_control) {
        return None;
    }
    let name = ["name", "display_name", "displayName"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let owned_by = ["owned_by", "ownedBy"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let context = first_u64(
        value,
        &[
            "context_length",
            "context_window",
            "context_window_tokens",
            "max_context",
            "max_context_length",
            "max_context_tokens",
            "max_model_len",
            "max_sequence_length",
            "n_ctx",
            "limit.context",
            "top_provider.context_length",
            "meta.n_ctx",
            "meta.n_ctx_train",
        ],
    );
    let output = first_u64(
        value,
        &[
            "max_output_tokens",
            "max_completion_tokens",
            "max_response_tokens",
            "output_length",
            "limit.output",
            "top_provider.max_completion_tokens",
        ],
    );
    let input_modalities = normalize_modalities(&first_strings(
        value,
        &[
            "architecture.input_modalities",
            "modalities.input",
            "input_modalities",
            "capabilities.input",
        ],
    ));
    let output_modalities = normalize_modalities(&first_strings(
        value,
        &[
            "architecture.output_modalities",
            "modalities.output",
            "output_modalities",
            "capabilities.output",
        ],
    ));
    let tools = first_bool(
        value,
        &[
            "capabilities.tools",
            "supports_tools",
            "tool_call",
            "tool_calling",
            "function_calling",
            "supports_function_calling",
        ],
    )
    .or_else(|| {
        supported_parameters(value).map(|params| {
            params.iter().any(|p| {
                matches!(
                    p.as_str(),
                    "tools" | "tool_choice" | "function_calling" | "functions"
                )
            })
        })
    });
    let (reasoning_supported, reasoning_efforts) = parse_reasoning(value);
    Some(ModelInfo {
        id,
        name,
        owned_by,
        context,
        output,
        input_modalities,
        output_modalities,
        reasoning_supported,
        reasoning_efforts,
        tools,
    })
}

/// Parse an OpenAI-style model list body. Accepts `{"data": [...]}`,
/// `{"models": [...]}` (deduplicating when both are present), or a bare
/// JSON array.
pub fn parse_models_payload(body: &str) -> Result<Vec<ModelInfo>> {
    let value: Value = serde_json::from_str(body).context("models response is not valid JSON")?;
    let mut items: Vec<&Value> = Vec::new();
    match &value {
        Value::Array(array) => items.extend(array.iter()),
        Value::Object(_) => {
            for key in ["data", "models"] {
                if let Some(array) = value.get(key).and_then(Value::as_array) {
                    items.extend(array.iter());
                }
            }
        }
        _ => bail!("models response is not a JSON object or array"),
    }
    let mut out: Vec<ModelInfo> = Vec::new();
    for item in items {
        if let Some(info) = parse_model(item) {
            if !out.iter().any(|known| known.id == info.id) {
                out.push(info);
            }
        }
    }
    Ok(out)
}

/// Normalize an endpoint base URL (trim whitespace/trailing slash, require
/// http/https and no whitespace/control characters).
pub fn normalize_base_url(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        bail!("base URL is empty");
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        bail!("base URL must start with http:// or https:// (got '{trimmed}')");
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("base URL contains whitespace or control characters");
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn url_path(url: &str) -> &str {
    let after = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    match after.find('/') {
        Some(index) => &after[index..],
        None => "",
    }
}

/// Candidate (models_url, config_base_url) pairs for a user-supplied base
/// URL. A root URL tries /v1/models first; a path base tries its /models
/// child first; a URL ending in /models is used as-is.
pub fn candidate_endpoints(base: &str) -> Vec<(String, String)> {
    let base = base.trim_end_matches('/');
    if let Some(prefix) = base.strip_suffix("/models") {
        return vec![(base.to_string(), prefix.to_string())];
    }
    let path = url_path(base);
    let root = path.is_empty() || path == "/";
    if root {
        vec![
            (format!("{base}/v1/models"), format!("{base}/v1")),
            (format!("{base}/models"), base.to_string()),
        ]
    } else if path.ends_with("/v1") || path.ends_with("/v2") {
        vec![(format!("{base}/models"), base.to_string())]
    } else {
        vec![
            (format!("{base}/models"), base.to_string()),
            (format!("{base}/v1/models"), format!("{base}/v1")),
        ]
    }
}

/// Normalize an API key environment argument (VAR, $VAR, or {env:VAR}).
/// Returns the variable name; literal keys are not accepted.
pub fn normalize_api_key_env(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let name = if let Some(rest) = raw.strip_prefix("{env:") {
        rest.strip_suffix('}')
            .with_context(|| format!("malformed environment reference '{raw}'"))?
    } else if let Some(rest) = raw.strip_prefix('$') {
        rest
    } else {
        raw
    };
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!(
            "API key environment variable must use letters, digits or '_' (got '{raw}'); literal keys are never stored"
        );
    }
    Ok(Some(name.to_string()))
}

fn validate_token(raw: &str) -> Result<String> {
    let token = raw.trim();
    if token.is_empty() {
        bail!("API token is empty");
    }
    if token
        .chars()
        .any(|c| c == '\r' || c == '\n' || c.is_control())
    {
        bail!("API token contains control characters or newlines");
    }
    Ok(token.to_string())
}

/// Resolve the request token: an explicit transient token wins, otherwise the
/// named environment variable. The token is never logged or stored.
pub(crate) fn resolve_token(
    api_key_env: Option<&str>,
    api_key: Option<&str>,
) -> Result<Option<String>> {
    if let Some(raw) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(Some(validate_token(raw)?));
    }
    let Some(name) = normalize_api_key_env(api_key_env)? else {
        return Ok(None);
    };
    let value = std::env::var(&name)
        .with_context(|| format!("environment variable {name} is not set for probing/testing"))?;
    if value.trim().is_empty() {
        bail!("environment variable {name} is empty");
    }
    Ok(Some(validate_token(&value)?))
}

pub(crate) struct HttpReply {
    pub(crate) status: u16,
    pub(crate) body: String,
}

fn escape_curl_config(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

/// Run curl with headers supplied through stdin config, keeping tokens out of
/// the process argument list.
pub(crate) fn curl_request(
    url: &str,
    method: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout_secs: u64,
) -> Result<HttpReply> {
    let mut command = Command::new("curl");
    command
        .arg("-sS")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("-X")
        .arg(method)
        .arg("-w")
        .arg("\n__STATUS__%{http_code}")
        .arg("--config")
        .arg("-");
    if let Some(body) = body {
        command.arg("--data-binary").arg(body);
    }
    command
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .context("run curl to contact the endpoint (is curl installed?)")?;
    if let Some(mut stdin) = child.stdin.take() {
        let mut config = String::new();
        for (name, value) in headers {
            config.push_str(&format!(
                "header = \"{}: {}\"\n",
                escape_curl_config(name),
                escape_curl_config(value)
            ));
        }
        let _ = stdin.write_all(config.as_bytes());
    }
    let output = child
        .wait_with_output()
        .context("wait for curl endpoint request")?;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let (body, status) = match text.rsplit_once("__STATUS__") {
        Some((body, status)) => (
            body.trim_end_matches(['\r', '\n']).to_string(),
            status.trim().parse::<u16>().unwrap_or(0),
        ),
        None => (text.trim().to_string(), 0),
    };
    if status == 0 {
        let detail = if stderr.is_empty() {
            "no HTTP response".to_string()
        } else {
            tail_text(&stderr, 300)
        };
        bail!("request to {url} failed: {detail}");
    }
    Ok(HttpReply { status, body })
}

fn tail_text(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let tail: String = text
        .chars()
        .rev()
        .take(limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

pub(crate) fn error_detail(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(message) = value
            .pointer("/error/message")
            .or_else(|| value.get("message"))
            .or_else(|| value.get("error"))
            .and_then(Value::as_str)
        {
            return tail_text(message, 240);
        }
    }
    let body = body.trim();
    if body.is_empty() {
        String::new()
    } else {
        format!(": {}", tail_text(body, 240))
    }
}

pub(crate) fn auth_headers(
    kind: ApiKind,
    token: Option<&str>,
    bearer: bool,
) -> Vec<(String, String)> {
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    match kind {
        ApiKind::OpenAi => {
            if let Some(token) = token {
                headers.push(("Authorization".to_string(), format!("Bearer {token}")));
            }
        }
        ApiKind::Anthropic => {
            headers.push((
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            ));
            if let Some(token) = token {
                if bearer {
                    headers.push(("Authorization".to_string(), format!("Bearer {token}")));
                } else {
                    headers.push(("x-api-key".to_string(), token.to_string()));
                }
            }
        }
    }
    headers
}

fn probe_header_variants(kind: ApiKind, token: Option<&str>) -> Vec<Vec<(String, String)>> {
    let primary = auth_headers(kind, token, false);
    if kind == ApiKind::Anthropic && token.is_some() {
        vec![primary, auth_headers(kind, token, true)]
    } else {
        vec![primary]
    }
}

/// Probe an OpenAI-compatible endpoint (backward-compatible wrapper).
pub fn probe_endpoint(input: &str, api_key_env: Option<&str>) -> Result<ProbeResult> {
    probe_endpoint_with(input, ApiKind::OpenAi, api_key_env, None)
}

/// Probe an OpenAI- or Anthropic-compatible endpoint and enumerate its models.
/// api_key is a transient token (for example read from stdin) used only for
/// the request; api_key_env names the environment variable to store.
pub fn probe_endpoint_with(
    input: &str,
    kind: ApiKind,
    api_key_env: Option<&str>,
    api_key: Option<&str>,
) -> Result<ProbeResult> {
    probe_endpoint_with_timeout(input, kind, api_key_env, api_key, 15)
}

fn probe_endpoint_with_timeout(
    input: &str,
    kind: ApiKind,
    api_key_env: Option<&str>,
    api_key: Option<&str>,
    timeout_secs: u64,
) -> Result<ProbeResult> {
    let token = resolve_token(api_key_env, api_key)?;
    let base = normalize_base_url(input)?;
    let candidates = candidate_endpoints(&base);
    let mut errors = Vec::new();
    for (models_url, config_base) in candidates {
        let variants = probe_header_variants(kind, token.as_deref());
        let mut unauthorized: Option<u16> = None;
        for (index, headers) in variants.iter().enumerate() {
            match curl_request(&models_url, "GET", headers, None, timeout_secs) {
                Ok(reply) if reply.status == 200 => match parse_models_payload(&reply.body) {
                    Ok(models) if !models.is_empty() => {
                        return Ok(ProbeResult {
                            kind,
                            source_url: input.trim().to_string(),
                            base_url: config_base,
                            models_url,
                            models,
                            test: None,
                        });
                    }
                    Ok(_) => errors.push(format!("{models_url}: returned no models")),
                    Err(error) => errors.push(format!("{models_url}: {error:#}")),
                },
                Ok(reply) if reply.status == 401 || reply.status == 403 => {
                    unauthorized = Some(reply.status);
                    if index + 1 < variants.len() {
                        continue;
                    }
                }
                Ok(reply) => {
                    errors.push(format!(
                        "{models_url}: HTTP {}{}",
                        reply.status,
                        error_detail(&reply.body)
                    ));
                }
                Err(error) => errors.push(format!("{models_url}: {error:#}")),
            }
            if unauthorized.is_none() {
                break;
            }
        }
        if let Some(status) = unauthorized {
            bail!(
                "{models_url} rejected the request with HTTP {status}; pass --api-key-env VAR or supply a token (or omit it for a no-auth endpoint)"
            );
        }
    }
    bail!(
        "could not probe an {}-compatible /models endpoint: {}",
        kind.label(),
        errors.join("; ")
    )
}

/// Probe the common localhost model servers concurrently and return the ones
/// that answered with at least one model. Used by `provider discover` and the
/// GUI's localhost scan; failures are expected when a server is not running.
pub fn discover_local() -> Vec<ProbeResult> {
    let handles: Vec<_> = LOCAL_PRESETS
        .iter()
        .map(|preset| {
            std::thread::spawn(move || {
                probe_endpoint_with_timeout(preset.url, preset.kind, None, None, 4).ok()
            })
        })
        .collect();
    let mut found: Vec<ProbeResult> = handles
        .into_iter()
        .filter_map(|handle| handle.join().ok().flatten())
        .collect();
    found.sort_by(|a, b| a.base_url.cmp(&b.base_url));
    found.dedup_by(|a, b| a.base_url == b.base_url);
    found
}

fn extract_completion_text(kind: ApiKind, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        match kind {
            ApiKind::OpenAi => {
                if let Some(content) = value.pointer("/choices/0/message/content") {
                    if let Some(text) = content.as_str() {
                        if !text.trim().is_empty() {
                            return text.trim().to_string();
                        }
                    }
                    if let Some(parts) = content.as_array() {
                        let joined = parts
                            .iter()
                            .filter_map(|p| p.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("");
                        if !joined.trim().is_empty() {
                            return joined.trim().to_string();
                        }
                    }
                }
                if let Some(text) = value.pointer("/choices/0/text").and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        return text.trim().to_string();
                    }
                }
                // Reasoning models may spend a tiny max_tokens budget on hidden
                // reasoning before emitting content; still show that they replied.
                if let Some(reasoning) = value
                    .pointer("/choices/0/message/reasoning_content")
                    .and_then(Value::as_str)
                {
                    if !reasoning.trim().is_empty() {
                        return format!("(reasoning only) {}", tail_text(reasoning.trim(), 240));
                    }
                }
            }
            ApiKind::Anthropic => {
                if let Some(parts) = value.get("content").and_then(Value::as_array) {
                    let joined = parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("");
                    if !joined.trim().is_empty() {
                        return joined.trim().to_string();
                    }
                }
            }
        }
    }
    tail_text(body, 240)
}

fn test_endpoint_with_token(
    kind: ApiKind,
    base_url: &str,
    model: &str,
    token: Option<&str>,
) -> Result<EndpointTest> {
    let model = clean_model_id(model)?;
    let base = normalize_base_url(base_url)?;
    let path = url_path(&base);
    let root = path.is_empty() || path == "/";
    let url = match kind {
        ApiKind::OpenAi => {
            if root {
                format!("{base}/v1/chat/completions")
            } else {
                format!("{base}/chat/completions")
            }
        }
        ApiKind::Anthropic => {
            if root {
                format!("{base}/v1/messages")
            } else {
                format!("{base}/messages")
            }
        }
    };
    let body = match kind {
        ApiKind::OpenAi => json!({
            "model": model,
            "messages": [{ "role": "user", "content": "Reply with exactly: OK" }],
            "max_tokens": 16,
            "stream": false,
        }),
        ApiKind::Anthropic => json!({
            "model": model,
            "max_tokens": 16,
            "messages": [{ "role": "user", "content": "Reply with exactly: OK" }],
        }),
    }
    .to_string();
    let mut headers = auth_headers(kind, token, false);
    headers.push(("Content-Type".to_string(), "application/json".to_string()));
    let start = Instant::now();
    // Local models may cold-start before answering; keep the test bounded but
    // generous enough for a first load, like the 90 s OpenCode model probe.
    let reply = curl_request(&url, "POST", &headers, Some(&body), 90)?;
    let elapsed_ms = start.elapsed().as_millis().min(u64::MAX as u128) as u64;
    if (200..300).contains(&reply.status) {
        Ok(EndpointTest {
            ok: true,
            kind,
            model,
            url,
            status: reply.status,
            elapsed_ms,
            text: extract_completion_text(kind, &reply.body),
            error: String::new(),
        })
    } else {
        Ok(EndpointTest {
            ok: false,
            kind,
            model,
            url,
            status: reply.status,
            elapsed_ms,
            text: String::new(),
            error: format!("HTTP {}{}", reply.status, error_detail(&reply.body)),
        })
    }
}

/// Send a tiny completion/message request to verify endpoint details, the
/// model id and optional credentials.
pub fn test_endpoint(
    kind: ApiKind,
    base_url: &str,
    model: &str,
    api_key_env: Option<&str>,
    api_key: Option<&str>,
) -> Result<EndpointTest> {
    let token = resolve_token(api_key_env, api_key)?;
    test_endpoint_with_token(kind, base_url, model, token.as_deref())
}

fn clean_model_id(raw: &str) -> Result<String> {
    let id = raw.trim();
    if id.is_empty() {
        bail!("model id is empty");
    }
    if id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("model id '{raw}' contains whitespace or control characters");
    }
    Ok(id.to_string())
}

/// A model entry with only an id (used by `--no-probe --model ID`).
pub fn bare_model(raw: &str) -> Result<ModelInfo> {
    Ok(ModelInfo {
        id: clean_model_id(raw)?,
        ..Default::default()
    })
}

/// Build the V2 providers.<id> value for the given models.
pub fn build_provider_config(
    display_name: &str,
    base_url: &str,
    kind: ApiKind,
    api_key_env: Option<&str>,
    models: &[ModelInfo],
) -> Value {
    let mut settings = Map::new();
    settings.insert(
        "baseURL".to_string(),
        Value::String(base_url.trim_end_matches('/').to_string()),
    );
    if let Ok(Some(name)) = normalize_api_key_env(api_key_env) {
        settings.insert(
            "apiKey".to_string(),
            Value::String(format!("{{env:{name}}}")),
        );
    }
    let mut model_map = Map::new();
    for model in models {
        let mut entry = Map::new();
        let name = model
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&model.id);
        entry.insert("name".to_string(), Value::String(name.to_string()));
        if model.context.is_some() || model.output.is_some() {
            let mut limit = Map::new();
            if let Some(context) = model.context {
                limit.insert("context".to_string(), json!(context));
            }
            if let Some(output) = model.output {
                limit.insert("output".to_string(), json!(output));
            }
            entry.insert("limit".to_string(), Value::Object(limit));
        }
        let mut capabilities = Map::new();
        if let Some(tools) = model.tools {
            capabilities.insert("tools".to_string(), json!(tools));
        }
        if !model.input_modalities.is_empty() {
            capabilities.insert("input".to_string(), json!(model.input_modalities));
        }
        if !model.output_modalities.is_empty() {
            capabilities.insert("output".to_string(), json!(model.output_modalities));
        }
        let reasoning_supported = model
            .reasoning_supported
            .or_else(|| (!model.reasoning_efforts.is_empty()).then_some(true));
        if let Some(supported) = reasoning_supported {
            let mut reasoning = Map::new();
            reasoning.insert("supported".to_string(), json!(supported));
            if supported && !model.reasoning_efforts.is_empty() {
                reasoning.insert("effort".to_string(), json!(model.reasoning_efforts));
            }
            capabilities.insert("reasoning".to_string(), Value::Object(reasoning));
        }
        if !capabilities.is_empty() {
            entry.insert("capabilities".to_string(), Value::Object(capabilities));
        }
        model_map.insert(model.id.clone(), Value::Object(entry));
    }
    json!({
        "name": display_name.trim(),
        "package": kind.package(),
        "settings": Value::Object(settings),
        "models": Value::Object(model_map),
    })
}

/// Everything needed to write one provider entry.
#[derive(Debug, Clone, Copy)]
pub struct ProviderDraft<'a> {
    pub id: &'a str,
    pub name: Option<&'a str>,
    pub base_url: &'a str,
    pub kind: ApiKind,
    pub api_key_env: Option<&'a str>,
    pub api_key: Option<&'a str>,
    pub models: &'a [ModelInfo],
    pub force: bool,
}

/// Write an already-probed provider entry into the active native config.
/// A transient api_key is accepted for probing/testing, but storing a provider
/// with a literal token and no environment reference is refused.
pub fn write_provider(draft: &ProviderDraft<'_>) -> Result<OnboardResult> {
    let ProviderDraft {
        id,
        name: display_name,
        base_url,
        kind,
        api_key_env,
        api_key,
        models,
        force,
    } = *draft;
    if !valid_name(id) {
        bail!("provider id must use letters, digits, '-' or '_'");
    }
    if models.is_empty() {
        bail!("no models to write; probe the endpoint or pass --model ID");
    }
    let api_env = normalize_api_key_env(api_key_env)?;
    if api_key.map(str::trim).is_some_and(|s| !s.is_empty()) && api_env.is_none() {
        bail!(
            "a literal API token cannot be stored; pass --api-key-env VAR so the config references {{env:VAR}}"
        );
    }
    let base_url = normalize_base_url(base_url)?;
    let name = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
        .to_string();
    let mut seen = Vec::new();
    for model in models {
        let clean = clean_model_id(&model.id)?;
        if seen.contains(&clean) {
            bail!("model '{clean}' is listed twice");
        }
        seen.push(clean);
    }
    let config = build_provider_config(&name, &base_url, kind, api_env.as_deref(), models);
    let path = config_edit::upsert_native_provider(id, &config, force)?;
    Ok(OnboardResult {
        id: id.to_string(),
        name,
        path,
        kind,
        base_url,
        models: models.iter().map(|m| m.id.clone()).collect(),
        api_key_env: api_env,
        probe: None,
        test: None,
    })
}

/// Probe (unless no_probe), optionally test, then write a provider.
pub fn onboard(options: &OnboardOptions<'_>) -> Result<OnboardResult> {
    let api_env = normalize_api_key_env(options.api_key_env)?;
    if options
        .api_key
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        && api_env.is_none()
    {
        bail!(
            "a literal API token cannot be stored; pass --api-key-env VAR so the config references {{env:VAR}}"
        );
    }
    let (base_url, models, probe) = if options.no_probe {
        if options.model_filter.is_empty() {
            bail!("--no-probe needs at least one --model ID");
        }
        let base_url = normalize_base_url(options.url)?;
        let mut models = Vec::new();
        for raw in options.model_filter {
            let model = bare_model(raw)?;
            if !models.iter().any(|m: &ModelInfo| m.id == model.id) {
                models.push(model);
            }
        }
        (base_url, models, None)
    } else {
        let probe = probe_endpoint_with(
            options.url,
            options.kind,
            options.api_key_env,
            options.api_key,
        )?;
        let models: Vec<ModelInfo> = if options.model_filter.is_empty() {
            probe.models.clone()
        } else {
            let mut chosen = Vec::new();
            for wanted in options.model_filter {
                let wanted = wanted.trim();
                let found = probe
                    .models
                    .iter()
                    .find(|m| m.id == wanted)
                    .with_context(|| {
                        format!(
                            "model '{wanted}' was not reported by {} (available: {})",
                            probe.models_url,
                            probe
                                .models
                                .iter()
                                .map(|m| m.id.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })?;
                if !chosen.iter().any(|m: &ModelInfo| m.id == found.id) {
                    chosen.push(found.clone());
                }
            }
            chosen
        };
        (probe.base_url.clone(), models, Some(probe))
    };
    let test = if options.test {
        let first = models
            .first()
            .with_context(|| format!("no models selected to test for provider {}", options.id))?;
        let result = test_endpoint(
            options.kind,
            &base_url,
            &first.id,
            options.api_key_env,
            options.api_key,
        )?;
        if !result.ok {
            bail!(
                "connection test failed for {}/{}: {}",
                options.id,
                first.id,
                result.error
            );
        }
        Some(result)
    } else {
        None
    };
    let mut result = write_provider(&ProviderDraft {
        id: options.id,
        name: options.name,
        base_url: &base_url,
        kind: options.kind,
        api_key_env: api_env.as_deref(),
        api_key: options.api_key,
        models: &models,
        force: options.force,
    })?;
    result.probe = probe;
    result.test = test;
    Ok(result)
}

fn env_reference(raw: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix("{env:") {
        rest.strip_suffix('}').map(str::to_string)
    } else {
        raw.strip_prefix('$').map(str::to_string)
    }
}

fn summary_from_entry(block: &str, id: &str, config: &Value) -> ProviderSummary {
    let name = config
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let package = config
        .get("package")
        .or_else(|| config.get("npm"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let kind = match package.as_deref() {
        Some(value) if value.to_ascii_lowercase().contains("anthropic") => ApiKind::Anthropic,
        _ => ApiKind::OpenAi,
    };
    let base_url = config
        .pointer("/settings/baseURL")
        .or_else(|| config.pointer("/settings/baseUrl"))
        .or_else(|| config.pointer("/options/baseURL"))
        .or_else(|| config.pointer("/options/baseUrl"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let api_key_env = config
        .pointer("/settings/apiKey")
        .or_else(|| config.pointer("/options/apiKey"))
        .and_then(Value::as_str)
        .and_then(env_reference);
    let mut models = Vec::new();
    let mut model_contexts = BTreeMap::new();
    if let Some(map) = config.get("models").and_then(Value::as_object) {
        for (model_id, model) in map {
            models.push(model_id.clone());
            if let Some(context) = model
                .pointer("/limit/context")
                .or_else(|| model.pointer("/limit/input"))
                .and_then(number_u64)
                .map(|value| value as usize)
            {
                if context > 0 {
                    model_contexts.insert(model_id.clone(), context);
                }
            }
        }
    }
    models.sort();
    ProviderSummary {
        id: id.to_string(),
        block: block.to_string(),
        kind,
        package,
        name,
        base_url,
        api_key_env,
        models,
        model_contexts,
        disabled: false,
    }
}

fn provider_disabled_in(document: &Value, id: &str) -> bool {
    if let Some(items) = document.get("disabled_providers").and_then(Value::as_array) {
        if items.iter().any(|item| item.as_str() == Some(id)) {
            return true;
        }
    }
    if let Some(items) = document.get("enabled_providers").and_then(Value::as_array) {
        return !items.iter().any(|item| item.as_str() == Some(id));
    }
    false
}

/// Extract provider summaries from a parsed config document.
pub fn summaries_from_config(document: &Value) -> Vec<ProviderSummary> {
    let mut out = Vec::new();
    for (block, key) in [("providers", "providers"), ("provider", "provider")] {
        let Some(map) = document.get(key).and_then(Value::as_object) else {
            continue;
        };
        for (id, config) in map {
            let mut summary = summary_from_entry(block, id, config);
            summary.disabled = provider_disabled_in(document, id);
            out.push(summary);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id).then(a.block.cmp(&b.block)));
    out
}

/// List providers defined in the active native config.
pub fn list_providers() -> Result<Vec<ProviderSummary>> {
    let Some((_, document)) = config_edit::read_native_config()? else {
        return Ok(Vec::new());
    };
    Ok(summaries_from_config(&document))
}

struct ProviderDetails {
    kind: ApiKind,
    base_url: String,
    api_key_env: Option<String>,
    models: Vec<String>,
}

fn provider_details(document: &Value, id: &str) -> Option<ProviderDetails> {
    for (block, key) in [("providers", "providers"), ("provider", "provider")] {
        let Some(map) = document.get(key).and_then(Value::as_object) else {
            continue;
        };
        let Some(config) = map.get(id) else {
            continue;
        };
        let summary = summary_from_entry(block, id, config);
        if let Some(base_url) = summary.base_url {
            return Some(ProviderDetails {
                kind: summary.kind,
                base_url,
                api_key_env: summary.api_key_env,
                models: summary.models,
            });
        }
    }
    None
}

/// Test a configured provider with a tiny completion/message request.
/// model defaults to the first declared model; api_key_env and api_key can
/// override the stored environment reference for this test only.
pub fn test_configured(
    id: &str,
    model: Option<&str>,
    api_key_env: Option<&str>,
    api_key: Option<&str>,
) -> Result<EndpointTest> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    let Some((_, document)) = config_edit::read_native_config()? else {
        bail!(
            "no native config at {}",
            config_edit::native_config_path().display()
        );
    };
    let details = provider_details(&document, id)
        .with_context(|| format!("provider '{id}' is not configured or has no base URL"))?;
    let model = model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| details.models.first().cloned())
        .with_context(|| format!("provider '{id}' has no declared models; pass --model ID"))?;
    let env = api_key_env
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(details.api_key_env);
    test_endpoint(
        details.kind,
        &details.base_url,
        &model,
        env.as_deref(),
        api_key,
    )
}

/// One declared model that the endpoint lists but did not answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCheck {
    pub model: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Outcome of `provider sanitize`: which declared models the endpoint still
/// serves, which ones it dropped, and whether the entry was rewritten.
#[derive(Debug, Clone, Serialize)]
pub struct SanitizeReport {
    pub id: String,
    pub kind: ApiKind,
    pub base_url: String,
    pub models_url: String,
    pub declared: Vec<String>,
    pub live: Vec<String>,
    /// Declared ids that the endpoint no longer lists.
    pub missing: Vec<String>,
    /// Declared ids that are listed but failed a tiny request (`--test`).
    pub failing: Vec<ModelCheck>,
    /// Models kept in the (possibly rewritten) provider entry.
    pub kept: Vec<String>,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<std::path::PathBuf>,
}

/// Options for validating one configured provider's model list.
#[derive(Debug, Clone)]
pub struct SanitizeOptions<'a> {
    pub id: &'a str,
    pub api_key_env: Option<&'a str>,
    pub api_key: Option<&'a str>,
    pub test: bool,
    pub apply: bool,
}

/// Split declared models into missing (absent from the live list), failing
/// (listed but failed a request) and kept. Pure so it can be tested offline.
fn classify_models(
    declared: &[String],
    live: &[String],
    failed: &[ModelCheck],
) -> (Vec<String>, Vec<ModelCheck>, Vec<String>) {
    let mut missing = Vec::new();
    let mut failing = Vec::new();
    let mut kept = Vec::new();
    for model in declared {
        if !live.iter().any(|id| id == model) {
            missing.push(model.clone());
        } else if let Some(check) = failed.iter().find(|check| &check.model == model) {
            failing.push(check.clone());
        } else {
            kept.push(model.clone());
        }
    }
    (missing, failing, kept)
}

/// Validate a configured provider's declared model list against the live
/// endpoint. With `test`, each listed model also gets a tiny request; with
/// `apply`, the provider entry is rewritten (through the validated editor) to
/// keep only the models that passed.
pub fn sanitize_provider(options: &SanitizeOptions<'_>) -> Result<SanitizeReport> {
    if !valid_name(options.id) {
        bail!("invalid provider id");
    }
    let Some((_, document)) = config_edit::read_native_config()? else {
        bail!(
            "no native config at {}",
            config_edit::native_config_path().display()
        );
    };
    let details = provider_details(&document, options.id).with_context(|| {
        format!(
            "provider '{}' is not configured or has no base URL",
            options.id
        )
    })?;
    let env = options
        .api_key_env
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| details.api_key_env.clone());
    let probe = probe_endpoint_with(
        &details.base_url,
        details.kind,
        env.as_deref(),
        options.api_key,
    )?;
    let live: Vec<String> = probe.models.iter().map(|model| model.id.clone()).collect();

    let mut failed = Vec::new();
    if options.test {
        for model in &details.models {
            if !live.iter().any(|id| id == model) {
                continue;
            }
            let check = match test_endpoint(
                details.kind,
                &probe.base_url,
                model,
                env.as_deref(),
                options.api_key,
            ) {
                Ok(result) if result.ok => continue,
                Ok(result) => ModelCheck {
                    model: model.clone(),
                    ok: false,
                    error: Some(result.error),
                },
                Err(error) => ModelCheck {
                    model: model.clone(),
                    ok: false,
                    error: Some(format!("{error:#}")),
                },
            };
            failed.push(check);
        }
    }

    let (missing, failing, kept) = classify_models(&details.models, &live, &failed);
    let mut applied = false;
    let mut path = None;
    if options.apply && kept.len() != details.models.len() {
        let entry = document
            .pointer(&format!("/providers/{}", options.id))
            .or_else(|| document.pointer(&format!("/provider/{}", options.id)))
            .cloned()
            .with_context(|| format!("provider '{}' disappeared from the config", options.id))?;
        let mut updated = entry;
        let original = updated
            .get("models")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut models = Map::new();
        for model in &kept {
            let value = original
                .get(model)
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            models.insert(model.clone(), value);
        }
        updated["models"] = Value::Object(models);
        path = Some(config_edit::upsert_native_provider(
            options.id, &updated, true,
        )?);
        applied = true;
    }

    Ok(SanitizeReport {
        id: options.id.to_string(),
        kind: details.kind,
        base_url: probe.base_url,
        models_url: probe.models_url,
        declared: details.models,
        live,
        missing,
        failing,
        kept,
        applied,
        path,
    })
}

/// Remove a provider from the active native config.
pub fn remove_provider(id: &str) -> Result<bool> {
    config_edit::remove_native_provider(id)
}

/// Result of enabling or disabling a declared provider.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderToggleResult {
    pub id: String,
    pub enabled: bool,
    pub changed: bool,
    pub path: std::path::PathBuf,
}

/// Enable or disable a declared provider without removing its definition.
/// Disabling adds the id to `disabled_providers`; enabling removes it (and,
/// when an `enabled_providers` allowlist exists, ensures the id is listed).
pub fn set_enabled(id: &str, enabled: bool) -> Result<ProviderToggleResult> {
    let (path, changed) = config_edit::set_native_provider_disabled(id, !enabled)?;
    Ok(ProviderToggleResult {
        id: id.to_string(),
        enabled,
        changed,
        path,
    })
}

/// A configured provider/model resolved to its endpoint details.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelEndpoint {
    pub provider: String,
    pub model: String,
    pub kind: ApiKind,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
}

/// Resolve a `provider/model` reference against the active native config.
pub fn resolve_model_endpoint(model_ref: &str) -> Result<ModelEndpoint> {
    let (provider_id, model_id) = model_ref
        .split_once('/')
        .with_context(|| format!("model '{model_ref}' must be provider/model"))?;
    if provider_id.trim().is_empty() || model_id.trim().is_empty() {
        bail!("model '{model_ref}' must be provider/model");
    }
    let Some((_, document)) = config_edit::read_native_config()? else {
        bail!(
            "no native config at {}",
            config_edit::native_config_path().display()
        );
    };
    let details = provider_details(&document, provider_id).with_context(|| {
        format!(
            "provider '{provider_id}' is not configured in {}; see 'ocstudio-cli provider list'",
            config_edit::native_config_path().display()
        )
    })?;
    Ok(ModelEndpoint {
        provider: provider_id.to_string(),
        model: model_id.to_string(),
        kind: details.kind,
        base_url: details.base_url,
        api_key_env: details.api_key_env,
    })
}

/// Providers grouped as id -> models for callers that only need names.
/// Disabled providers and their models are omitted.
pub fn configured_models() -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    if let Ok(providers) = list_providers() {
        for provider in providers {
            if provider.disabled {
                continue;
            }
            out.entry(provider.id).or_insert(provider.models);
        }
    }
    out
}

/// Flattened provider/model references declared in the native config.
pub fn configured_model_refs() -> Vec<String> {
    let mut out = Vec::new();
    for (id, models) in configured_models() {
        for model in models {
            let reference = format!("{id}/{model}");
            if !out.contains(&reference) {
                out.push(reference);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Declared context window for provider/model (ignoring #variant), if any.
pub fn configured_model_context(model_ref: &str) -> Option<usize> {
    let base = model_ref
        .split_once('#')
        .map(|(base, _)| base)
        .unwrap_or(model_ref);
    let (provider_id, model_id) = base.split_once('/')?;
    let providers = list_providers().ok()?;
    providers
        .into_iter()
        .filter(|provider| !provider.disabled)
        .find_map(|provider| {
            if provider.id == provider_id {
                provider.model_contexts.get(model_id).copied()
            } else {
                None
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_mark_disabled_and_allowlist_excluded_providers() {
        let document = serde_json::json!({
            "disabled_providers": ["off"],
            "providers": {
                "on": { "name": "On", "models": { "m1": { "limit": { "context": 1000 } } } },
                "off": { "name": "Off" }
            },
            "provider": {
                "off": { "name": "Legacy Off" }
            }
        });
        let summaries = summaries_from_config(&document);
        assert_eq!(summaries.len(), 3);
        let on = summaries.iter().find(|p| p.id == "on").unwrap();
        assert!(!on.disabled);
        assert!(summaries
            .iter()
            .filter(|p| p.id == "off")
            .all(|p| p.disabled));

        let allowlist = serde_json::json!({
            "enabled_providers": ["on"],
            "providers": {
                "on": { "name": "On" },
                "off": { "name": "Off" }
            }
        });
        let summaries = summaries_from_config(&allowlist);
        assert!(!summaries.iter().find(|p| p.id == "on").unwrap().disabled);
        assert!(summaries.iter().find(|p| p.id == "off").unwrap().disabled);
    }

    #[test]
    fn local_presets_are_unique_and_loopback() {
        let mut urls = std::collections::BTreeSet::new();
        for preset in LOCAL_PRESETS {
            assert!(preset.url.starts_with("http://127.0.0.1:"));
            assert!(urls.insert(preset.url));
            assert!(!preset.label.trim().is_empty());
        }
    }

    #[test]
    fn candidate_endpoints_cover_common_base_urls() {
        assert_eq!(
            candidate_endpoints("http://127.0.0.1:8080"),
            vec![
                (
                    "http://127.0.0.1:8080/v1/models".to_string(),
                    "http://127.0.0.1:8080/v1".to_string()
                ),
                (
                    "http://127.0.0.1:8080/models".to_string(),
                    "http://127.0.0.1:8080".to_string()
                ),
            ]
        );
        assert_eq!(
            candidate_endpoints("http://127.0.0.1:8080/v1/"),
            vec![(
                "http://127.0.0.1:8080/v1/models".to_string(),
                "http://127.0.0.1:8080/v1".to_string()
            )]
        );
        assert_eq!(
            candidate_endpoints("https://gateway.example/api"),
            vec![
                (
                    "https://gateway.example/api/models".to_string(),
                    "https://gateway.example/api".to_string()
                ),
                (
                    "https://gateway.example/api/v1/models".to_string(),
                    "https://gateway.example/api/v1".to_string()
                ),
            ]
        );
        assert_eq!(
            candidate_endpoints("https://gateway.example/v1/models"),
            vec![(
                "https://gateway.example/v1/models".to_string(),
                "https://gateway.example/v1".to_string()
            )]
        );
    }

    #[test]
    fn normalizes_and_rejects_bad_urls() {
        assert_eq!(
            normalize_base_url(" http://127.0.0.1:8080/v1/ ").unwrap(),
            "http://127.0.0.1:8080/v1"
        );
        assert!(normalize_base_url("127.0.0.1:8080").is_err());
        assert!(normalize_base_url("ftp://example.com").is_err());
        assert!(normalize_base_url("").is_err());
    }

    #[test]
    fn parses_basalt_style_model_list() {
        let body = r#"{
          "object": "list",
          "data": [{
            "id": "qwen4",
            "object": "model",
            "owned_by": "basalt",
            "architecture": {
              "input_modalities": ["text", "image", "video"],
              "output_modalities": ["text"]
            },
            "reasoning": { "supported_efforts": ["max", "high", "medium", "low", "none"] },
            "meta": { "n_ctx": 131072 },
            "context_length": 131072
          }],
          "models": [{ "id": "qwen4" }]
        }"#;
        let models = parse_models_payload(body).unwrap();
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.id, "qwen4");
        assert_eq!(m.owned_by.as_deref(), Some("basalt"));
        assert_eq!(m.context, Some(131_072));
        assert_eq!(m.output, None);
        assert_eq!(m.input_modalities, ["text", "image", "video"]);
        assert_eq!(m.output_modalities, ["text"]);
        assert_eq!(m.reasoning_supported, Some(true));
        assert_eq!(m.reasoning_efforts, ["max", "high", "medium", "low"]);
    }

    #[test]
    fn parses_openrouter_style_metadata() {
        let body = r#"[
          {
            "id": "vendor/model-a",
            "name": "Model A",
            "context_length": 200000,
            "top_provider": { "context_length": 190000, "max_completion_tokens": 8192 },
            "architecture": { "input_modalities": ["text", "image"] },
            "supported_parameters": ["tools", "reasoning", "temperature"]
          }
        ]"#;
        let models = parse_models_payload(body).unwrap();
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.name.as_deref(), Some("Model A"));
        assert_eq!(m.context, Some(200_000));
        assert_eq!(m.output, Some(8192));
        assert_eq!(m.tools, Some(true));
        assert_eq!(m.reasoning_supported, Some(true));
    }

    #[test]
    fn api_key_env_is_reference_only() {
        assert_eq!(
            normalize_api_key_env(Some("BASALT_KEY")).unwrap(),
            Some("BASALT_KEY".to_string())
        );
        assert_eq!(
            normalize_api_key_env(Some("{env:MY_KEY}")).unwrap(),
            Some("MY_KEY".to_string())
        );
        assert_eq!(
            normalize_api_key_env(Some("$MY_KEY")).unwrap(),
            Some("MY_KEY".to_string())
        );
        assert_eq!(normalize_api_key_env(Some("  ")).unwrap(), None);
        assert!(normalize_api_key_env(Some("sk-literal-key")).is_err());
        assert!(normalize_api_key_env(Some("bad name")).is_err());
    }

    #[test]
    fn builds_v2_provider_config_without_literal_secrets() {
        let model = ModelInfo {
            id: "qwen4".to_string(),
            owned_by: Some("basalt".to_string()),
            context: Some(131_072),
            input_modalities: vec!["text".into(), "image".into()],
            output_modalities: vec!["text".into()],
            reasoning_supported: Some(true),
            reasoning_efforts: vec!["low".into(), "high".into()],
            ..Default::default()
        };
        let cfg = build_provider_config(
            "Basalt",
            "http://127.0.0.1:8080/v1/",
            ApiKind::OpenAi,
            Some("BASALT_KEY"),
            &[model],
        );
        assert_eq!(cfg["name"], "Basalt");
        assert_eq!(cfg["package"], OPENAI_COMPAT_PACKAGE);
        assert_eq!(cfg["settings"]["baseURL"], "http://127.0.0.1:8080/v1");
        assert_eq!(cfg["settings"]["apiKey"], "{env:BASALT_KEY}");
        assert_eq!(cfg["models"]["qwen4"]["name"], "qwen4");
        assert_eq!(cfg["models"]["qwen4"]["limit"]["context"], 131_072);
        assert!(cfg["models"]["qwen4"]["limit"].get("output").is_none());
        assert!(cfg["models"]["qwen4"]["capabilities"]
            .get("tools")
            .is_none());
        assert_eq!(
            cfg["models"]["qwen4"]["capabilities"]["input"],
            json!(["text", "image"])
        );
        assert_eq!(
            cfg["models"]["qwen4"]["capabilities"]["reasoning"]["supported"],
            true
        );
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(!text.contains("sk-"));
    }

    #[test]
    fn bare_model_validates_ids() {
        assert_eq!(bare_model("qwen4").unwrap().id, "qwen4");
        assert_eq!(bare_model("meta/llama").unwrap().id, "meta/llama");
        assert!(bare_model("").is_err());
        assert!(bare_model("two words").is_err());
    }

    #[test]
    fn api_kind_maps_to_v2_packages_and_parses_aliases() {
        assert_eq!(ApiKind::OpenAi.package(), OPENAI_COMPAT_PACKAGE);
        assert_eq!(ApiKind::Anthropic.package(), ANTHROPIC_COMPAT_PACKAGE);
        assert_eq!(
            ApiKind::parse("openai-compatible").unwrap(),
            ApiKind::OpenAi
        );
        assert_eq!(
            ApiKind::parse("Anthropic-Compatible").unwrap(),
            ApiKind::Anthropic
        );
        assert!(ApiKind::parse("grpc").is_err());
    }

    #[test]
    fn parses_anthropic_model_list_and_builds_anthropic_config() {
        let body = r#"{
          "data": [
            { "id": "claude-local", "display_name": "Claude Local", "type": "model" }
          ],
          "has_more": false
        }"#;
        let models = parse_models_payload(body).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-local");
        assert_eq!(models[0].name.as_deref(), Some("Claude Local"));
        let cfg = build_provider_config(
            "Local Anthropic",
            "http://192.168.1.104:8090",
            ApiKind::Anthropic,
            Some("ANTHROPIC_LOCAL_KEY"),
            &models,
        );
        assert_eq!(cfg["package"], ANTHROPIC_COMPAT_PACKAGE);
        assert_eq!(cfg["settings"]["baseURL"], "http://192.168.1.104:8090");
        assert_eq!(cfg["settings"]["apiKey"], "{env:ANTHROPIC_LOCAL_KEY}");
        assert!(cfg["models"].get("claude-local").is_some());
    }

    #[test]
    fn tokens_are_validated_and_never_emitted() {
        assert_eq!(validate_token("  secret-token  ").unwrap(), "secret-token");
        assert!(validate_token("").is_err());
        assert!(validate_token("line\nbreak").is_err());
        assert_eq!(
            resolve_token(None, Some("transient")).unwrap().as_deref(),
            Some("transient")
        );
        // A literal key is never accepted as an environment-reference name.
        assert!(normalize_api_key_env(Some("sk-live-123")).is_err());
    }

    #[test]
    fn completion_text_extraction_covers_both_wire_protocols() {
        let openai = r#"{"choices":[{"message":{"role":"assistant","content":"OK"}}]}"#;
        assert_eq!(extract_completion_text(ApiKind::OpenAi, openai), "OK");
        let reasoning = r#"{"choices":[{"message":{"role":"assistant","content":null,"reasoning_content":"thinking"}}]}"#;
        assert_eq!(
            extract_completion_text(ApiKind::OpenAi, reasoning),
            "(reasoning only) thinking"
        );
        let anthropic = r#"{"content":[{"type":"text","text":"OK"}],"stop_reason":"end_turn"}"#;
        assert_eq!(extract_completion_text(ApiKind::Anthropic, anthropic), "OK");
    }

    #[test]
    fn summaries_recognize_v2_and_legacy_providers() {
        let document: Value = serde_json::from_str(
            r#"{
              "providers": {
                "basalt": {
                  "name": "Basalt",
                  "package": "@opencode/ai/providers/openai-compatible",
                  "settings": { "baseURL": "http://127.0.0.1:8080/v1" },
                  "models": {
                    "qwen4": { "name": "Qwen 4", "limit": { "context": 131072 } }
                  }
                },
                "claude-local": {
                  "package": "@opencode/ai/providers/anthropic-compatible",
                  "settings": {
                    "baseURL": "http://127.0.0.1:9000",
                    "apiKey": "{env:LOCAL_ANTHROPIC_KEY}"
                  },
                  "models": { "claude-local": { "name": "Claude" } }
                }
              },
              "provider": {
                "legacy": {
                  "npm": "@ai-sdk/anthropic",
                  "options": {
                    "baseURL": "http://legacy.example/v1",
                    "apiKey": "{env:LEGACY_KEY}"
                  },
                  "models": { "m1": {} }
                }
              }
            }"#,
        )
        .unwrap();
        let list = summaries_from_config(&document);
        assert_eq!(list.len(), 3);
        let basalt = list.iter().find(|p| p.id == "basalt").unwrap();
        assert_eq!(basalt.kind, ApiKind::OpenAi);
        assert_eq!(basalt.models, ["qwen4"]);
        assert_eq!(basalt.model_contexts.get("qwen4"), Some(&131_072));
        let claude = list.iter().find(|p| p.id == "claude-local").unwrap();
        assert_eq!(claude.kind, ApiKind::Anthropic);
        assert_eq!(claude.api_key_env.as_deref(), Some("LOCAL_ANTHROPIC_KEY"));
        let legacy = list.iter().find(|p| p.id == "legacy").unwrap();
        assert_eq!(legacy.block, "provider");
        assert_eq!(legacy.kind, ApiKind::Anthropic);
        assert_eq!(legacy.base_url.as_deref(), Some("http://legacy.example/v1"));
    }

    #[test]
    fn write_provider_refuses_literal_token_without_env_reference() {
        let model = bare_model("qwen4").unwrap();
        let result = write_provider(&ProviderDraft {
            id: "basalt",
            name: None,
            base_url: "http://127.0.0.1:8080/v1",
            kind: ApiKind::OpenAi,
            api_key_env: None,
            api_key: Some("sk-transient-secret"),
            models: &[model],
            force: true,
        });
        assert!(result.is_err());
        let message = format!("{:#}", result.err().unwrap());
        assert!(message.contains("literal API token cannot be stored"));
        assert!(!message.contains("sk-transient-secret"));
    }
    fn mock_http_once(response_body: &str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = response_body.to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 2048];
            loop {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&buf);
                if let Some(pos) = text.find("\r\n\r\n") {
                    let headers = &text[..pos];
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        break;
                    }
                }
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
            String::from_utf8_lossy(&buf).to_string()
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    #[test]
    fn anthropic_probe_and_message_test_use_anthropic_headers() {
        let (base, handle) = mock_http_once(
            r#"{"data":[{"id":"claude-local","display_name":"Claude Local","type":"model"}],"has_more":false}"#,
        );
        let probe = probe_endpoint_with(
            &format!("{base}/v1"),
            ApiKind::Anthropic,
            None,
            Some("probe-token"),
        )
        .unwrap();
        let request = handle.join().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(request.starts_with("GET /v1/models HTTP/1.1"));
        assert!(lower.contains("x-api-key: probe-token"));
        assert!(lower.contains("anthropic-version: 2023-06-01"));
        assert_eq!(probe.kind, ApiKind::Anthropic);
        assert_eq!(probe.models[0].id, "claude-local");
        assert_eq!(probe.models[0].name.as_deref(), Some("Claude Local"));

        let (base, handle) =
            mock_http_once(r#"{"content":[{"type":"text","text":"OK"}],"stop_reason":"end_turn"}"#);
        let result = test_endpoint(
            ApiKind::Anthropic,
            &format!("{base}/v1"),
            "claude-local",
            None,
            Some("message-token"),
        )
        .unwrap();
        let request = handle.join().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(result.ok);
        assert_eq!(result.status, 200);
        assert_eq!(result.text, "OK");
        assert!(request.starts_with("POST /v1/messages HTTP/1.1"));
        assert!(lower.contains("x-api-key: message-token"));
        assert!(lower.contains("anthropic-version: 2023-06-01"));
        assert!(request.contains("\"model\":\"claude-local\""));
        let debug = format!("{result:?}");
        assert!(!debug.contains("message-token"));
    }

    #[test]
    fn openai_test_uses_root_v1_path_and_bearer_header() {
        let (base, handle) =
            mock_http_once(r#"{"choices":[{"message":{"role":"assistant","content":"OK"}}]}"#);
        let result =
            test_endpoint(ApiKind::OpenAi, &base, "qwen4", None, Some("sk-test-token")).unwrap();
        let request = handle.join().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(result.ok);
        assert_eq!(result.text, "OK");
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(lower.contains("authorization: bearer sk-test-token"));
        assert!(request.contains("\"model\":\"qwen4\""));
    }

    #[test]
    fn classify_models_splits_missing_failing_and_kept() {
        let declared: Vec<String> = ["a", "b", "c", "d"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let live: Vec<String> = ["a", "b", "c"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let failed = vec![ModelCheck {
            model: "c".to_string(),
            ok: false,
            error: Some("HTTP 404".to_string()),
        }];
        let (missing, failing, kept) = classify_models(&declared, &live, &failed);
        assert_eq!(missing, ["d"]);
        assert_eq!(failing.len(), 1);
        assert_eq!(failing[0].model, "c");
        assert_eq!(kept, ["a", "b"]);
    }
}
