//! Managed skill and MCP onboarding.
//!
//! Items live under `~/.config/ocstudio/library` and are used by profiles
//! launched from OC Context Studio. The global OpenCode configuration is never
//! edited: default sessions stay untouched, and profiles opt in explicitly.

use crate::inventory::{home, studio_root};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_SKILL_BYTES: u64 = 5 * 1024 * 1024;
const MAX_SKILL_FILES: usize = 500;
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024;
const COPY_DEPTH: usize = 8;

pub fn skills_dir() -> PathBuf {
    studio_root().join("library/skills")
}

pub fn mcp_path() -> PathBuf {
    studio_root().join("library/mcp.json")
}

fn tmp_dir() -> PathBuf {
    studio_root().join("tmp")
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledSkill {
    pub id: String,
    pub path: PathBuf,
    pub source: String,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct McpLibrary {
    #[serde(default)]
    pub servers: BTreeMap<String, Value>,
}

pub fn mcp_library() -> McpLibrary {
    fs::read_to_string(mcp_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_mcp_library(lib: &McpLibrary) -> Result<()> {
    let path = mcp_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(lib)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn slug(value: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in value.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "skill".to_string()
    } else {
        out.chars().take(64).collect()
    }
}

fn expand(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// Run a command with a deadline; returns (success, stdout, stderr).
fn run(mut cmd: Command, timeout: Duration) -> Result<(bool, String, String)> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("spawn process")?;
    let mut out = child.stdout.take().context("stdout")?;
    let mut err = child.stderr.take().context("stderr")?;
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
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    Ok((
        success,
        out_reader.join().unwrap_or_default(),
        err_reader.join().unwrap_or_default(),
    ))
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    files: &mut usize,
    bytes: &mut u64,
    depth: usize,
) -> Result<()> {
    if depth > COPY_DEPTH {
        bail!("directory tree is too deep");
    }
    fs::create_dir_all(dst)?;
    let mut entries: Vec<_> = fs::read_dir(src)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" || name == ".git" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue; // never follow links out of the source tree
        }
        let target = dst.join(&name);
        if meta.is_dir() {
            copy_tree(&path, &target, files, bytes, depth + 1)?;
        } else if meta.is_file() {
            *files += 1;
            *bytes += meta.len();
            if *files > MAX_SKILL_FILES || *bytes > MAX_SKILL_BYTES {
                bail!("skill is larger than {MAX_SKILL_BYTES} bytes or {MAX_SKILL_FILES} files");
            }
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn has_description(skill_md: &Path) -> bool {
    let Ok(text) = fs::read_to_string(skill_md) else {
        return false;
    };
    let text = text.replace("\r\n", "\n");
    let Some(rest) = text.strip_prefix("---\n") else {
        return false;
    };
    let Some(end) = rest.find("\n---") else {
        return false;
    };
    let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&rest[..end]) else {
        return false;
    };
    value
        .get("description")
        .and_then(|d| d.as_str())
        .map(|d| !d.trim().is_empty())
        .unwrap_or(false)
}

fn source_id(source: &str, fallback: &str) -> String {
    if let Some(rest) = source.strip_prefix("github:") {
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            return parts.last().unwrap().to_string();
        }
    }
    if source.starts_with("http://") || source.starts_with("https://") {
        let tail = source
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        let tail = tail.split(['?', '#']).next().unwrap_or(tail);
        if let Some(stem) = tail.strip_suffix(".md") {
            return stem.to_string();
        }
        if !tail.is_empty() {
            return tail.to_string();
        }
    }
    if fallback.trim().is_empty() {
        "skill".to_string()
    } else {
        fallback.to_string()
    }
}

fn find_one_skill(root: &Path, depth: usize) -> Option<PathBuf> {
    if root.join("SKILL.md").is_file() {
        return Some(root.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(root).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if entry.path().is_dir() {
            if let Some(skill) = find_one_skill(&entry.path(), depth - 1) {
                found.push(skill);
            }
        }
    }
    if found.len() == 1 {
        found.pop()
    } else {
        None
    }
}

#[derive(Debug, Deserialize)]
struct Catalog {
    skills: Vec<CatalogSkill>,
}

#[derive(Debug, Deserialize)]
struct CatalogSkill {
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    version: Option<String>,
    files: Vec<String>,
}

fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn download(url: &str, max_bytes: u64) -> Result<String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--max-time",
        "30",
        "--max-filesize",
        &max_bytes.to_string(),
        url,
    ]);
    let (ok, body, err) = run(cmd, Duration::from_secs(40))?;
    if !ok {
        bail!("download failed: {}", err.trim());
    }
    if body.len() as u64 > max_bytes {
        bail!("download exceeds {max_bytes} bytes");
    }
    Ok(body)
}

/// Download and install every skill in an OpenCode HTTP catalog (`index.json`).
fn install_catalog(
    tmp: &Path,
    source: &str,
    catalog: Catalog,
    id: Option<&str>,
    force: bool,
) -> Result<Vec<InstalledSkill>> {
    if catalog.skills.is_empty() {
        bail!("catalog has no skills");
    }
    if id.is_some() && catalog.skills.len() > 1 {
        bail!("an explicit id is only allowed for a catalog with a single skill");
    }
    let base = source.trim_end_matches('/');
    let base = base.strip_suffix("index.json").unwrap_or(base);
    let base = base.trim_end_matches('/');

    let mut staged: Vec<(PathBuf, String)> = Vec::new();
    for entry in catalog.skills {
        let name = slug(&entry.name);
        if !valid_name(&name) {
            bail!("invalid skill name in catalog: {}", entry.name);
        }
        if entry.files.is_empty() {
            bail!("catalog entry {name} has no files");
        }
        let flat = format!("{}.md", entry.name);
        if !entry.files.iter().any(|f| f == "SKILL.md" || f == &flat) {
            bail!("catalog entry {name} must list SKILL.md or {flat}");
        }
        let stage = tmp.join("catalog").join(&name);
        fs::create_dir_all(&stage)?;
        let mut files = 0usize;
        let mut bytes = 0u64;
        for file in &entry.files {
            if !safe_relative(file) {
                bail!("unsafe path in catalog entry {name}: {file}");
            }
            let url = format!("{base}/{}/{}", entry.name, file);
            let body = download(&url, MAX_DOWNLOAD_BYTES)?;
            files += 1;
            bytes += body.len() as u64;
            if files > MAX_SKILL_FILES || bytes > MAX_SKILL_BYTES {
                bail!("skill {name} exceeds size limits");
            }
            let dest = stage.join(file);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(dest, body)?;
        }
        let skill_md = stage.join("SKILL.md");
        if !skill_md.is_file() {
            let flat_file = stage.join(&flat);
            if flat_file.is_file() {
                fs::copy(&flat_file, &skill_md)?;
            }
        }
        if !has_description(&skill_md) {
            bail!("catalog entry {name} has no description in SKILL.md/{flat} frontmatter");
        }
        let final_id = id.map(slug).unwrap_or_else(|| name.clone());
        staged.push((stage, final_id));
    }

    for (_, final_id) in &staged {
        let dest = skills_dir().join(final_id);
        if dest.exists() && !force {
            bail!("skill '{final_id}' already exists (use force to replace it)");
        }
    }

    fs::create_dir_all(skills_dir())?;
    let mut out = Vec::new();
    for (stage, final_id) in staged {
        let files = count_files(&stage);
        let bytes = count_bytes(&stage);
        let dest = skills_dir().join(&final_id);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        fs::rename(&stage, &dest)?;
        out.push(InstalledSkill {
            id: final_id,
            path: dest,
            source: source.to_string(),
            files,
            bytes,
        });
    }
    let _ = fs::remove_dir_all(tmp);
    Ok(out)
}

/// Install one or more skills from a local path, an HTTPS URL, a catalog URL
/// (`index.json`) or `github:owner/repo[/path]`.
pub fn add_skills(source: &str, id: Option<&str>, force: bool) -> Result<Vec<InstalledSkill>> {
    let source = source.trim();
    if source.is_empty() {
        bail!("source is empty");
    }
    let tmp = tmp_dir().join(format!(
        "skill-{}-{}",
        std::process::id(),
        crate::models::now_secs()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let stage = tmp.join("skill");
    fs::create_dir_all(&stage)?;

    let source_label;
    if let Some(rest) = source.strip_prefix("github:") {
        let mut parts = rest.split('/');
        let owner = parts.next().unwrap_or("");
        let repo = parts.next().unwrap_or("");
        let path = parts.collect::<Vec<_>>().join("/");
        if !valid_name(owner) || !valid_name(repo) {
            bail!("expected github:owner/repo[/path]");
        }
        let checkout = tmp.join("repo");
        let url = format!("https://github.com/{owner}/{repo}.git");
        let mut cmd = Command::new("git");
        cmd.args([
            "clone",
            "--depth",
            "1",
            "--single-branch",
            "--quiet",
            &url,
            &checkout.to_string_lossy(),
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
        let (ok, _, err) = run(cmd, Duration::from_secs(90))?;
        if !ok {
            bail!("git clone failed: {}", err.trim());
        }
        let base = if path.is_empty() {
            checkout.clone()
        } else {
            checkout.join(&path)
        };
        let skill_root = if base.join("SKILL.md").is_file() {
            base
        } else {
            find_one_skill(&base, 4)
                .with_context(|| format!("no SKILL.md under github:{owner}/{repo}/{path}"))?
        };
        let mut files = 0usize;
        let mut bytes = 0u64;
        copy_tree(&skill_root, &stage, &mut files, &mut bytes, 0)?;
        source_label = source.to_string();
    } else if source.starts_with("http://") || source.starts_with("https://") {
        let body = download(source, MAX_DOWNLOAD_BYTES)?;
        if let Ok(catalog) = serde_json::from_str::<Catalog>(&body) {
            if !catalog.skills.is_empty() {
                return install_catalog(&tmp, source, catalog, id, force);
            }
        }
        if !body.starts_with("---") {
            bail!("URL is neither a SKILL.md nor a JSON skill catalog");
        }
        fs::write(stage.join("SKILL.md"), body)?;
        source_label = source.to_string();
    } else {
        let path = expand(source);
        if path.is_dir() {
            if !path.join("SKILL.md").is_file() {
                bail!("{} has no SKILL.md", path.display());
            }
            let mut files = 0usize;
            let mut bytes = 0u64;
            copy_tree(&path, &stage, &mut files, &mut bytes, 0)?;
        } else if path.is_file() {
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                bail!("expected a .md file or a directory containing SKILL.md");
            }
            fs::copy(&path, stage.join("SKILL.md"))?;
        } else {
            bail!("source not found: {}", path.display());
        }
        source_label = path.to_string_lossy().to_string();
    }

    // Derive a stable id from the original source, never from the staging dir.
    let fallback = if source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("github:")
    {
        String::new()
    } else {
        let p = expand(source);
        p.file_stem()
            .or_else(|| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let id = id
        .map(slug)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slug(&source_id(source, &fallback)));
    if !valid_name(&id) {
        bail!("invalid skill id '{id}'");
    }
    if !has_description(&stage.join("SKILL.md")) {
        let _ = fs::remove_dir_all(&tmp);
        bail!("SKILL.md has no description in its frontmatter; OpenCode would not advertise it");
    }

    let files = count_files(&stage);
    let bytes = count_bytes(&stage);
    let dest = skills_dir().join(&id);
    if dest.exists() && !force {
        let _ = fs::remove_dir_all(&tmp);
        bail!("skill '{id}' already exists (use force to replace it)");
    }
    fs::create_dir_all(skills_dir())?;
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::rename(&stage, &dest)?;
    let _ = fs::remove_dir_all(&tmp);
    Ok(vec![InstalledSkill {
        id,
        path: dest,
        source: source_label,
        files,
        bytes,
    }])
}

fn skill_template(id: &str, description: &str) -> Result<String> {
    let description =
        serde_json::to_string(description.trim()).context("serialize skill description")?;
    Ok(format!(
        "---\nname: {id}\ndescription: {description}\n---\n\n# {id}\n\n## When to use\n\nDescribe the tasks that should trigger this skill.\n\n## Instructions\n\n1. Replace these steps with the exact workflow.\n2. Include commands, paths, and checks.\n3. State the expected verification.\n\n## Examples\n\nAdd one or two concrete examples.\n"
    ))
}

fn create_skill_in(
    root: &Path,
    id: &str,
    description: &str,
    force: bool,
) -> Result<InstalledSkill> {
    if !valid_name(id) {
        bail!("invalid skill id '{id}'");
    }
    let description = description.trim();
    if description.is_empty() {
        bail!("skill description must not be empty");
    }
    let dest = root.join(id);
    if dest.exists() && !force {
        bail!("skill '{id}' already exists (use force to replace it)");
    }
    fs::create_dir_all(root)?;
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::create_dir_all(&dest)?;
    let skill_md = dest.join("SKILL.md");
    fs::write(&skill_md, skill_template(id, description)?)?;
    if !has_description(&skill_md) {
        let _ = fs::remove_dir_all(&dest);
        bail!("created SKILL.md has no description");
    }
    let files = count_files(&dest);
    let bytes = count_bytes(&dest);
    Ok(InstalledSkill {
        id: id.to_string(),
        path: dest,
        source: "created".to_string(),
        files,
        bytes,
    })
}

/// Create and install a new skill scaffold in the managed library.
pub fn create_skill(id: &str, description: &str, force: bool) -> Result<InstalledSkill> {
    if id.trim().is_empty() {
        bail!("skill id is empty");
    }
    let id = slug(id);
    if !valid_name(&id) {
        bail!("invalid skill id '{id}'");
    }
    create_skill_in(&skills_dir(), &id, description, force)
}

fn count_files(dir: &Path) -> usize {
    let mut count = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.path().is_dir() {
                count += count_files(&e.path());
            } else {
                count += 1;
            }
        }
    }
    count
}

fn count_bytes(dir: &Path) -> u64 {
    let mut bytes = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if let Ok(meta) = e.metadata() {
                if meta.is_dir() {
                    bytes += count_bytes(&e.path());
                } else {
                    bytes += meta.len();
                }
            }
        }
    }
    bytes
}

pub fn list_skills() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(skills_dir()) {
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() && path.join("SKILL.md").is_file() {
                out.push((e.file_name().to_string_lossy().to_string(), path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn remove_skill(id: &str) -> Result<()> {
    if !valid_name(id) {
        bail!("invalid skill id");
    }
    let path = skills_dir().join(id);
    if !path.is_dir() {
        bail!("skill '{id}' is not in the managed library");
    }
    fs::remove_dir_all(path)?;
    Ok(())
}

pub fn remote_config(url: &str, headers: BTreeMap<String, String>) -> Result<Value> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("URL must start with http:// or https://");
    }
    let mut cfg = json!({ "type": "remote", "url": url, "disabled": false });
    if !headers.is_empty() {
        cfg["headers"] = json!(headers);
    }
    Ok(cfg)
}

pub fn local_config(
    command: Vec<String>,
    env: BTreeMap<String, String>,
    cwd: Option<String>,
) -> Result<Value> {
    if command.is_empty() {
        bail!("command is empty");
    }
    let mut cfg = json!({ "type": "local", "command": command, "disabled": false });
    if !env.is_empty() {
        cfg["environment"] = json!(env);
    }
    if let Some(cwd) = cwd.filter(|c| !c.trim().is_empty()) {
        cfg["cwd"] = json!(cwd);
    }
    Ok(cfg)
}

pub fn add_mcp(name: &str, config: Value, force: bool) -> Result<()> {
    let name = name.trim();
    if !valid_name(name) {
        bail!("invalid server name (letters, digits, '-', '_')");
    }
    if !config.is_object() {
        bail!("server configuration must be a JSON object");
    }
    if !config.get("url").is_some() && !config.get("command").is_some() {
        bail!("server configuration needs a url or a command");
    }
    let mut lib = mcp_library();
    if lib.servers.contains_key(name) && !force {
        bail!("MCP server '{name}' already exists (use force to replace it)");
    }
    lib.servers.insert(name.to_string(), config);
    save_mcp_library(&lib)
}

pub fn remove_mcp(name: &str) -> Result<bool> {
    let mut lib = mcp_library();
    let removed = lib.servers.remove(name).is_some();
    if removed {
        save_mcp_library(&lib)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_slugs() {
        assert!(valid_name("my-server_1"));
        assert!(!valid_name("../x"));
        assert!(!valid_name(""));
        assert_eq!(slug("My Skill!"), "my-skill");
        assert_eq!(slug("!!!"), "skill");
    }

    #[test]
    fn configs_are_shaped() {
        let r = remote_config("https://example.com/mcp", BTreeMap::new()).unwrap();
        assert_eq!(r["type"], "remote");
        let mut headers = BTreeMap::new();
        headers.insert("X-Test".to_string(), "{env:TOKEN}".to_string());
        let r = remote_config("https://example.com/mcp", headers).unwrap();
        assert_eq!(r["headers"]["X-Test"], "{env:TOKEN}");
        let l = local_config(vec!["cmd".into(), "--mcp".into()], BTreeMap::new(), None).unwrap();
        assert_eq!(l["command"][1], "--mcp");
    }

    #[test]
    fn source_ids() {
        assert_eq!(source_id("github:acme/skills/review", ""), "review");
        assert_eq!(
            source_id("https://example.com/skills/deploy.md", ""),
            "deploy"
        );
        assert_eq!(source_id("/tmp/my-skill", "my-skill"), "my-skill");
    }

    fn temp_skill_root() -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("ocstudio-test-skills-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn create_skill_scaffolds_and_refuses_overwrite() {
        let root = temp_skill_root();
        let created = create_skill_in(&root, "review", "Review code for correctness", false)
            .expect("create skill");
        let skill_md = created.path.join("SKILL.md");
        assert_eq!(created.id, "review");
        assert_eq!(created.files, 1);
        assert!(skill_md.is_file());
        assert!(has_description(&skill_md));
        let text = fs::read_to_string(&skill_md).unwrap();
        assert!(text.contains("name: review"));
        assert!(text.contains("description: \"Review code for correctness\""));
        assert!(create_skill_in(&root, "review", "Other", false).is_err());
        assert!(create_skill_in(&root, "review", "Other", true).is_ok());
        assert!(fs::read_to_string(&skill_md).unwrap().contains("Other"));
        assert!(create_skill_in(&root, "empty", "   ", false).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn create_skill_escapes_frontmatter_description() {
        let root = temp_skill_root();
        let description = "Use when: \"quoted\"\nand multi-line";
        let created = create_skill_in(&root, "escaped", description, false).unwrap();
        assert!(has_description(&created.path.join("SKILL.md")));
        let text = fs::read_to_string(created.path.join("SKILL.md")).unwrap();
        assert!(text.contains("description: \"Use when: \\\"quoted\\\"\\nand multi-line\""));
        let _ = fs::remove_dir_all(root);
    }
}
