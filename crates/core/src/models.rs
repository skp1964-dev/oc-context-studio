//! Model discovery and the "recent models" list used by the GUI picker.
//!
//! Detection shells out to `opencode models` (respecting `OPENCODE_BIN`) so the
//! list reflects the providers and credentials the running OpenCode install can
//! actually reach. The result is cached so the GUI can render immediately and
//! refresh in the background.

use crate::inventory::{opencode_config_dir, parse_config, studio_root};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How many recently used models to keep on disk. The picker shows the first
/// three, the rest are kept for a little history.
pub const MAX_RECENT: usize = 8;
/// Timeout for `opencode models`.
pub const DETECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Cache {
    #[serde(default)]
    pub updated: u64,
    #[serde(default)]
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Recent {
    #[serde(default)]
    pub models: Vec<String>,
}

fn cache_path() -> std::path::PathBuf {
    studio_root().join("models.json")
}

fn recent_path() -> std::path::PathBuf {
    studio_root().join("recent_models.json")
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Human-readable age for a cached timestamp.
pub fn human_age(ts: u64) -> String {
    let now = now_secs();
    if ts == 0 || now <= ts {
        return "just now".to_string();
    }
    let d = now - ts;
    if d < 60 {
        "just now".to_string()
    } else if d < 3_600 {
        format!("{}m ago", d / 60)
    } else if d < 86_400 {
        format!("{}h ago", d / 3_600)
    } else {
        format!("{}d ago", d / 86_400)
    }
}

pub fn load_cache() -> Cache {
    fs::read_to_string(cache_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_cache(models: &[String]) -> Result<()> {
    let p = cache_path();
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
    }
    let cache = Cache {
        updated: now_secs(),
        models: models.to_vec(),
    };
    fs::write(p, serde_json::to_string_pretty(&cache)?)?;
    Ok(())
}

pub fn load_recent() -> Recent {
    fs::read_to_string(recent_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_recent(models: &[String]) -> Result<()> {
    let p = recent_path();
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
    }
    let recent = Recent {
        models: models.to_vec(),
    };
    fs::write(p, serde_json::to_string_pretty(&recent)?)?;
    Ok(())
}

/// Pure helper so the ordering rule is testable without touching disk.
pub fn push_recent(mut models: Vec<String>, model: &str, cap: usize) -> Vec<String> {
    let model = model.trim();
    if model.is_empty() {
        return models;
    }
    models.retain(|m| m != model);
    models.insert(0, model.to_string());
    models.truncate(cap);
    models
}

/// Remember a model and persist the list. Returns the new list.
pub fn remember(model: &str) -> Vec<String> {
    let models = push_recent(load_recent().models, model, MAX_RECENT);
    let _ = save_recent(&models);
    models
}

/// One `provider/model` per line, ignoring blanks and comments.
pub fn parse_models(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || !line.contains('/') {
            continue;
        }
        if !out.iter().any(|m| m == line) {
            out.push(line.to_string());
        }
    }
    out
}

fn opencode_bin() -> String {
    crate::apply::opencode_bin()
}

/// Run a command with a deadline and capture stdout.
fn run(bin: &str, args: &[&str], timeout: Duration) -> Result<String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("spawn {bin}"))?;

    let mut stdout = child.stdout.take().context("stdout")?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(e).context("wait for process");
            }
        }
    }
    let text = reader.join().unwrap_or_default();
    Ok(text)
}

/// A `provider/model` with both halves non-empty and no whitespace. Variants
/// (`#high`) are allowed.
pub fn valid_model(model: &str) -> bool {
    let model = model.trim();
    if model.is_empty() || model.chars().any(char::is_whitespace) {
        return false;
    }
    matches!(model.split_once('/'), Some((p, m)) if !p.is_empty() && !m.is_empty())
}

/// Outcome of a live connection test.
#[derive(Debug, Clone, Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub model: String,
    pub elapsed_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: f64,
    pub text: String,
    pub error: String,
}

struct Captured {
    status: Option<ExitStatus>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn capture(mut cmd: Command, timeout: Duration) -> Captured {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Captured {
                status: None,
                stdout: String::new(),
                stderr: format!("spawn failed: {e}"),
                timed_out: false,
            }
        }
    };
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_reader = thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err_reader = thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    Captured {
        status,
        stdout: out_reader.join().unwrap_or_default(),
        stderr: err_reader.join().unwrap_or_default(),
        timed_out,
    }
}

fn error_detail(value: &serde_json::Value) -> String {
    if let Some(message) = value.get("message").and_then(|x| x.as_str()) {
        return message.to_string();
    }
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    value.to_string()
}

fn tail(text: &str, limit: usize) -> String {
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

/// Provider declarations from the user's global config. The probe runs with an
/// isolated `OPENCODE_CONFIG_DIR`, so a provider defined only there (a local
/// OpenAI-compatible server, for example) would otherwise be unknown to
/// OpenCode and the test would report "Model unavailable".
fn global_providers() -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let mut legacy = serde_json::Map::new();
    let mut current = serde_json::Map::new();
    for path in global_config_paths() {
        let Some(value) = parse_config(&path) else {
            continue;
        };
        if let Some(map) = value.get("provider").and_then(|x| x.as_object()) {
            for (id, cfg) in map {
                legacy.insert(id.clone(), cfg.clone());
            }
        }
        if let Some(map) = value.get("providers").and_then(|x| x.as_object()) {
            for (id, cfg) in map {
                current.insert(id.clone(), cfg.clone());
            }
        }
    }
    let legacy = (!legacy.is_empty()).then_some(serde_json::Value::Object(legacy));
    let current = (!current.is_empty()).then_some(serde_json::Value::Object(current));
    (legacy, current)
}

fn global_config_paths() -> Vec<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("OPENCODE_CONFIG") {
        return vec![std::path::PathBuf::from(path)];
    }
    let dir = opencode_config_dir();
    ["opencode.json", "opencode.jsonc"]
        .iter()
        .map(|name| dir.join(name))
        .collect()
}

/// Send a tiny prompt to `model` with a minimal isolated config: no skills, no
/// MCP servers, no project instructions. This proves the credential, provider
/// and model id work without paying for the real catalog.
pub fn test_connection(model: &str) -> TestResult {
    let model = model.trim().to_string();
    if !valid_model(&model) {
        return TestResult {
            ok: false,
            model,
            elapsed_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost: 0.0,
            text: String::new(),
            error: "expected provider/model".to_string(),
        };
    }

    let dir =
        studio_root()
            .join("run")
            .join(format!("probe-{}-{}", std::process::id(), now_secs()));
    let _ = fs::create_dir_all(&dir);
    // Deny every tool: the probe is a pure model call, so the prompt stays
    // tiny (~650 tokens) and no tool can run during the test.
    let mut config = serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "permissions": [
            { "action": "*", "resource": "*", "effect": "deny" }
        ],
        "mcp": { "servers": {} }
    });
    let (provider, providers) = global_providers();
    if let Some(provider) = provider {
        config["provider"] = provider;
    }
    if let Some(providers) = providers {
        config["providers"] = providers;
    }
    // Never persist literal credentials in the temporary probe config.
    crate::apply::strip_provider_credentials(&mut config);
    if let Err(e) = fs::write(
        dir.join("opencode.jsonc"),
        serde_json::to_string_pretty(&config).unwrap_or_default(),
    ) {
        let _ = fs::remove_dir_all(&dir);
        return TestResult {
            ok: false,
            model,
            elapsed_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost: 0.0,
            text: String::new(),
            error: format!("cannot write probe config: {e}"),
        };
    }

    let bin = opencode_bin();
    let mut cmd = Command::new(&bin);
    cmd.current_dir(&dir)
        .env("OPENCODE_CONFIG_DIR", &dir)
        .args([
            "run",
            "--standalone",
            "--model",
            &model,
            "--archived",
            "--format",
            "json",
            "--auto",
            "Reply with exactly: OK",
        ]);

    let start = Instant::now();
    let captured = capture(cmd, Duration::from_secs(90));
    let elapsed_ms = start.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let mut text = String::new();
    let mut error = String::new();
    let mut session: Option<String> = None;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cost = 0.0f64;
    let mut finished = 0usize;

    for line in captured.stdout.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(id) = v.get("sessionID").and_then(|x| x.as_str()) {
            session = Some(id.to_string());
        }
        match v.get("type").and_then(|x| x.as_str()) {
            Some("text") => {
                if let Some(t) = v.pointer("/part/text").and_then(|x| x.as_str()) {
                    if !t.is_empty() {
                        text = t.to_string();
                    }
                }
            }
            Some("step_finish") => {
                finished += 1;
                if let Some(t) = v.pointer("/part/tokens") {
                    input_tokens = t
                        .get("input")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(input_tokens);
                    output_tokens = t
                        .get("output")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(output_tokens);
                }
                if let Some(c) = v.pointer("/part/cost").and_then(|x| x.as_f64()) {
                    cost = c;
                }
            }
            Some("error") => {
                error = v
                    .get("error")
                    .map(error_detail)
                    .or_else(|| v.pointer("/part/error").map(error_detail))
                    .unwrap_or_else(|| line.to_string());
            }
            _ => {}
        }
        if error.is_empty() {
            if let Some(e) = v.get("error") {
                error = error_detail(e);
            }
        }
    }

    if captured.timed_out {
        error = "timed out after 90 s".to_string();
    } else if error.is_empty() && !captured.status.map(|s| s.success()).unwrap_or(false) {
        let code = captured
            .status
            .map(|s| s.code().map(|c| c.to_string()).unwrap_or_default())
            .unwrap_or_default();
        let detail = tail(&captured.stderr, 600);
        error = if detail.is_empty() {
            format!("opencode exited with status {code}")
        } else {
            format!("opencode exited with status {code}: {detail}")
        };
    }

    let ok =
        error.is_empty() && captured.status.map(|s| s.success()).unwrap_or(false) && finished > 0;
    if ok && text.is_empty() {
        text = "(model responded without text)".to_string();
    }

    if let Some(id) = session {
        let _ = run(&bin, &["session", "delete", &id], Duration::from_secs(10));
    }
    let _ = fs::remove_dir_all(&dir);

    TestResult {
        ok,
        model,
        elapsed_ms,
        input_tokens,
        output_tokens,
        cost,
        text: tail(&text, 800),
        error: tail(&error, 1200),
    }
}

/// Ask the installed OpenCode which models it can reach.
pub fn detect() -> Option<Vec<String>> {
    detect_with(&opencode_bin()).ok().filter(|m| !m.is_empty())
}

pub fn detect_with(bin: &str) -> Result<Vec<String>> {
    let text = run(bin, &["models"], DETECT_TIMEOUT)?;
    Ok(parse_models(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_dedupes() {
        let text = "a/b\n# comment\n\nc/d\n a/b \nnot-a-model\n";
        assert_eq!(parse_models(text), vec!["a/b", "c/d"]);
    }

    #[test]
    fn model_names_are_validated() {
        assert!(valid_model("provider/model"));
        assert!(valid_model("console-openrouter/aion-labs/aion-3.5"));
        assert!(valid_model("provider/model#high"));
        assert!(!valid_model("model-only"));
        assert!(!valid_model("/model"));
        assert!(!valid_model("provider/"));
        assert!(!valid_model("provider/model extra"));
        assert!(!valid_model("  "));
    }

    #[test]
    fn recent_is_lifo_and_capped() {
        let list = push_recent(Vec::new(), "a/b", 3);
        let list = push_recent(list, "c/d", 3);
        let list = push_recent(list, "a/b", 3);
        assert_eq!(list, vec!["a/b", "c/d"]);
        let list = push_recent(list, "e/f", 2);
        assert_eq!(list, vec!["e/f", "a/b"]);
        let list = push_recent(list, "   ", 2);
        assert_eq!(list, vec!["e/f", "a/b"]);
    }
}
