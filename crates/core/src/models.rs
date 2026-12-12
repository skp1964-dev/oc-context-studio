//! Model discovery and the "recent models" list used by the GUI picker.
//!
//! Detection shells out to `opencode models` (respecting `OPENCODE_BIN`) so the
//! list reflects the providers and credentials the running OpenCode install can
//! actually reach. The result is cached so the GUI can render immediately and
//! refresh in the background.

use crate::inventory::studio_root;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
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
