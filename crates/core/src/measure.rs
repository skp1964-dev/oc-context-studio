use crate::inventory::{approx_tokens, studio_root, Server};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Extra text OpenCode adds around a server's instructions in Code Mode.
const WRAPPER_TOKENS: usize = 25;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Measurement {
    pub tokens: usize,
    pub chars: usize,
    pub measured_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Measurements {
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub servers: BTreeMap<String, Measurement>,
}

fn one() -> u32 {
    1
}

pub fn path() -> std::path::PathBuf {
    studio_root().join("measurements.json")
}

pub fn load() -> Measurements {
    fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(m: &Measurements) -> Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(p, serde_json::to_string_pretty(m)?)?;
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolve `{env:NAME}` in a config string. Other text is left alone.
fn env_value(s: &str) -> String {
    let Some(rest) = s.strip_prefix("{env:") else {
        return s.to_string();
    };
    let Some(name) = rest.strip_suffix('}') else {
        return s.to_string();
    };
    std::env::var(name).unwrap_or_default()
}

fn request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "ocstudio", "version": env!("CARGO_PKG_VERSION") }
        }
    })
}

/// Pick a JSON-RPC response with id 1 out of a plain JSON or SSE line.
fn response(line: &str) -> Option<Value> {
    let line = line.trim();
    let body = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
    if !body.starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("id") == Some(&json!(1)) {
        Some(v)
    } else {
        None
    }
}

fn from_response(v: &Value) -> Measurement {
    if let Some(err) = v.get("error") {
        return Measurement {
            error: Some(format!("JSON-RPC error: {err}")),
            measured_at: now(),
            ..Default::default()
        };
    }
    let text = v
        .pointer("/result/instructions")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let chars: usize = text.chars().count();
    Measurement {
        tokens: if chars == 0 {
            WRAPPER_TOKENS
        } else {
            approx_tokens(text) + WRAPPER_TOKENS
        },
        chars,
        measured_at: now(),
        error: None,
    }
}

fn measure_stdio(server: &Server, timeout: Duration) -> Measurement {
    let cfg = &server.config;
    let Some(cmd) = cfg.get("command").and_then(|v| v.as_array()) else {
        return Measurement {
            error: Some("no command".into()),
            measured_at: now(),
            ..Default::default()
        };
    };
    let argv: Vec<String> = cmd
        .iter()
        .filter_map(|x| x.as_str())
        .map(env_value)
        .collect();
    if argv.is_empty() {
        return Measurement {
            error: Some("empty command".into()),
            measured_at: now(),
            ..Default::default()
        };
    }

    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(cwd) = cfg.get("cwd").and_then(|x| x.as_str()) {
        command.current_dir(env_value(cwd));
    }
    if let Some(env) = cfg.get("environment").and_then(|x| x.as_object()) {
        for (k, v) in env {
            if let Some(s) = v.as_str() {
                command.env(k, env_value(s));
            }
        }
    }

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Measurement {
                error: Some(format!("spawn failed: {e}")),
                measured_at: now(),
                ..Default::default()
            }
        }
    };

    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            return Measurement {
                error: Some("no stdin".into()),
                measured_at: now(),
                ..Default::default()
            };
        }
    };
    let line = serde_json::to_string(&request()).unwrap();
    if let Err(e) = stdin
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|_| stdin.flush())
    {
        let _ = child.kill();
        return Measurement {
            error: Some(format!("write failed: {e}")),
            measured_at: now(),
            ..Default::default()
        };
    }

    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut out = None;
    loop {
        let remain = deadline.saturating_duration_since(Instant::now());
        if remain.is_zero() {
            break;
        }
        match rx.recv_timeout(remain) {
            Ok(line) => {
                if let Some(v) = response(&line) {
                    out = Some(from_response(&v));
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let _ = child.kill();
    let _ = child.wait();

    out.unwrap_or_else(|| Measurement {
        error: Some("no initialize response before timeout".into()),
        measured_at: now(),
        ..Default::default()
    })
}

fn measure_remote(server: &Server, timeout: Duration) -> Measurement {
    let cfg = &server.config;
    let Some(url) = cfg.get("url").and_then(|x| x.as_str()) else {
        return Measurement {
            error: Some("no url".into()),
            measured_at: now(),
            ..Default::default()
        };
    };
    let secs = timeout.as_secs().max(1).to_string();
    let body = serde_json::to_string(&request()).unwrap();

    let mut cmd = Command::new("curl");
    cmd.arg("-sS")
        .arg("-m")
        .arg(&secs)
        .arg("-X")
        .arg("POST")
        .arg(url)
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("-H")
        .arg("Accept: application/json, text/event-stream")
        .arg("-w")
        .arg("\n__STATUS__%{http_code}")
        .arg("--data-binary")
        .arg("@-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(headers) = cfg.get("headers").and_then(|x| x.as_object()) {
        for (k, v) in headers {
            if let Some(s) = v.as_str() {
                cmd.arg("-H").arg(format!("{k}: {}", env_value(s)));
            }
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Measurement {
                error: Some(format!("curl spawn failed: {e}")),
                measured_at: now(),
                ..Default::default()
            }
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    let mut text = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut text);
    }
    let _ = child.wait();

    let (status, payload) = match text.rsplit_once("__STATUS__") {
        Some((p, s)) => (s.trim().to_string(), p.trim().to_string()),
        None => ("000".into(), text.clone()),
    };
    if status != "200" {
        return Measurement {
            error: Some(format!(
                "HTTP {status}{}",
                if status == "401" || status == "403" {
                    " (needs OAuth/headers)"
                } else {
                    ""
                }
            )),
            measured_at: now(),
            ..Default::default()
        };
    }
    for line in payload.lines() {
        if let Some(v) = response(line) {
            return from_response(&v);
        }
    }
    // Some servers answer with a JSON array (batch).
    if let Ok(v) = serde_json::from_str::<Value>(&payload) {
        if let Some(first) = v.as_array().and_then(|a| a.first()) {
            if first.get("id") == Some(&json!(1)) {
                return from_response(first);
            }
        }
    }
    Measurement {
        error: Some("no initialize response in HTTP body".into()),
        measured_at: now(),
        ..Default::default()
    }
}

pub fn measure_server(server: &Server, timeout: Duration) -> Measurement {
    if server.kind == "remote" {
        measure_remote(server, timeout)
    } else {
        measure_stdio(server, timeout)
    }
}

/// Measure servers and merge into the cache. Returns the updated cache.
pub fn measure_and_store(
    servers: &[&Server],
    timeout: Duration,
) -> (Measurements, Vec<(String, Measurement)>) {
    let mut cache = load();
    let mut fresh = Vec::new();
    for s in servers {
        let m = measure_server(s, timeout);
        cache.servers.insert(s.name.clone(), m.clone());
        fresh.push((s.name.clone(), m));
    }
    let _ = save(&cache);
    (cache, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_response() {
        let line = r#"data: {"jsonrpc":"2.0","id":1,"result":{"instructions":"hi"}}"#;
        let v = response(line).unwrap();
        assert_eq!(from_response(&v).tokens, WRAPPER_TOKENS + 1);
    }

    #[test]
    fn ignores_other_ids() {
        let line = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
        assert!(response(line).is_none());
    }

    #[test]
    fn env_placeholders() {
        std::env::set_var("OCSTUDIO_TEST_ENV", "abc");
        assert_eq!(env_value("{env:OCSTUDIO_TEST_ENV}"), "abc");
        assert_eq!(env_value("plain"), "plain");
    }
}
