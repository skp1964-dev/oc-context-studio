use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Fixed part of the prompt that we always pay for: harness text, tool
/// signatures, deferred-catalog headers and the built-in skill/tool docs.
pub const BASE_TOKENS: usize = 2500;
/// Fallback estimate for one enabled MCP server's instruction block.
pub const DEFAULT_MCP_TOKENS: usize = 120;
/// Name of the legacy self-managed MCP server (the 22-tool management surface).
/// It is deprecated in favour of the plugin and must not be selected by presets.
pub const LEGACY_SELF_MCP: &str = "ocstudio";

pub fn approx_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Native hard-boundary statement (policies are not permissions and cannot be
/// lifted by a profile).
#[derive(Debug, Clone, Serialize)]
pub struct Policy {
    pub action: String,
    pub resource: String,
    pub effect: String,
}

/// One model-visible tool reported by the live ocstudio plugin RPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeTool {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub source: String,
    pub tokens: usize,
    pub autoinvoke: bool,
    /// The global config currently denies this skill via a permission rule.
    pub globally_denied: bool,
    /// A native policy hard-denies this skill (`skill.use`).
    pub policy_denied: bool,
    /// How many earlier definitions of the same ID this one shadowed.
    pub shadowed: usize,
}

impl Skill {
    /// Whether the model's available-skills list advertises this skill.
    pub fn advertised(&self) -> bool {
        self.autoinvoke && !self.description.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Server {
    pub name: String,
    pub kind: String,
    pub target: String,
    pub disabled: bool,
    pub legacy: bool,
    /// A native policy hard-denies this server (`mcp.use`).
    pub policy_denied: bool,
    /// "config" for OpenCode configuration, "managed" for the studio library.
    pub source: String,
    pub tokens: usize,
    /// True when `tokens` came from a real `initialize` probe.
    pub measured: bool,
    #[serde(skip)]
    pub config: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Inventory {
    pub skills: Vec<Skill>,
    pub servers: Vec<Server>,
    pub policies: Vec<Policy>,
    /// Effective tool snapshot from the plugin RPC, when requested. Empty for
    /// the pure offline scan.
    pub native_tools: Vec<NativeTool>,
    pub instruction_files: Vec<PathBuf>,
    pub instruction_tokens: usize,
    pub roots: Vec<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub warnings: Vec<String>,
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

pub fn opencode_config_dir() -> PathBuf {
    std::env::var_os("OPENCODE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config/opencode"))
}

pub fn studio_root() -> PathBuf {
    std::env::var_os("OCSTUDIO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config/ocstudio"))
}

/// Skill roots in discovery order (later sources win on ID).
fn skill_roots(cwd: &Path) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let h = home();
    let push =
        |label: &str, p: PathBuf, roots: &mut Vec<(String, PathBuf)>, seen: &mut Vec<PathBuf>| {
            if !p.is_dir() {
                return;
            }
            let key = p.canonicalize().unwrap_or_else(|_| p.clone());
            if seen.contains(&key) {
                return;
            }
            seen.push(key);
            roots.push((label.to_string(), p));
        };
    for (label, p) in [
        ("claude", h.join(".claude/skills")),
        ("agents", h.join(".agents/skills")),
        ("opencode", opencode_config_dir().join("skills")),
        ("managed", crate::library::skills_dir()),
    ] {
        push(label, p, &mut roots, &mut seen);
    }
    // Project roots, farthest ancestor first.
    let mut ancestors: Vec<&Path> = cwd.ancestors().collect();
    ancestors.reverse();
    for a in ancestors {
        for (label, p) in [
            ("project", a.join(".opencode/skills")),
            ("project", a.join(".claude/skills")),
            ("project", a.join(".agents/skills")),
        ] {
            push(label, p, &mut roots, &mut seen);
        }
    }
    roots
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|t| t.replace("\r\n", "\n"))
}

fn frontmatter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

fn parse_skill(path: &Path, id: &str, source: &str) -> Skill {
    let text = read(path).unwrap_or_default();
    let mut name = id.to_string();
    let mut description = String::new();
    let mut autoinvoke = true;
    if let Some(fm) = frontmatter(&text) {
        if let Ok(v) = serde_yaml::from_str::<serde_yaml::Value>(fm) {
            if let Some(s) = v.get("name").and_then(|x| x.as_str()) {
                name = s.to_string();
            }
            if let Some(s) = v.get("description").and_then(|x| x.as_str()) {
                description = s.to_string();
            }
            if let Some(b) = v
                .get("metadata")
                .and_then(|m| m.get("opencode/autoinvoke"))
                .and_then(|x| x.as_bool())
            {
                autoinvoke = b;
            }
            if let Some(b) = v.get("disable-model-invocation").and_then(|x| x.as_bool()) {
                if b {
                    autoinvoke = false;
                }
            }
        }
    }
    let tokens = if description.is_empty() {
        0
    } else {
        approx_tokens(&format!("{id} {name} {description}"))
    };
    Skill {
        id: id.to_string(),
        name,
        description,
        path: path.to_path_buf(),
        source: source.to_string(),
        tokens,
        autoinvoke,
        globally_denied: false,
        policy_denied: false,
        shadowed: 0,
    }
}

/// Whole-value glob: `*` matches any run, `?` one character.
fn glob_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let v: Vec<char> = value.chars().collect();
    fn go(p: &[char], v: &[char]) -> bool {
        match p.first() {
            None => v.is_empty(),
            Some('*') => go(&p[1..], v) || (!v.is_empty() && go(p, &v[1..])),
            Some('?') => !v.is_empty() && go(&p[1..], &v[1..]),
            Some(c) => v.first() == Some(c) && go(&p[1..], &v[1..]),
        }
    }
    go(&p, &v)
}

/// Skill permission rules from the global config, in order. Returns
/// (pattern, allowed) pairs; last match wins.
fn global_skill_rules() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for name in ["opencode.jsonc", "opencode.json"] {
        let p = opencode_config_dir().join(name);
        let Some(v) = parse_config(&p) else { continue };
        let Some(rules) = v.get("permissions").and_then(|x| x.as_array()) else {
            continue;
        };
        for r in rules {
            let action = r.get("action").and_then(|x| x.as_str()).unwrap_or("");
            let resource = r.get("resource").and_then(|x| x.as_str()).unwrap_or("");
            let effect = r.get("effect").and_then(|x| x.as_str()).unwrap_or("");
            if action == "skill" && !resource.is_empty() {
                out.push((resource.to_string(), effect == "allow"));
            }
        }
        break;
    }
    out
}

fn globally_allowed(id: &str, rules: &[(String, bool)]) -> bool {
    let mut allowed = true;
    for (pattern, allow) in rules {
        if glob_match(pattern, id) {
            allowed = *allow;
        }
    }
    allowed
}

fn walk_root(
    dir: &Path,
    depth: usize,
    source: &str,
    out: &mut BTreeMap<String, Skill>,
    warnings: &mut Vec<String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());

    let skill_file = dir.join("SKILL.md");
    if skill_file.is_file() {
        let id = dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if !id.is_empty() {
            insert_skill(parse_skill(&skill_file, &id, source), out);
        }
        return; // a directory holding SKILL.md is one skill
    }

    for e in &entries {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let p = e.path();
        // metadata() follows symlinks, like OpenCode's scanner.
        let Ok(meta) = fs::metadata(&p) else { continue };
        if meta.is_file() {
            if depth == 0 && name.ends_with(".md") {
                let id = name.trim_end_matches(".md").to_string();
                insert_skill(parse_skill(&p, &id, source), out);
            }
        } else if meta.is_dir() {
            if depth >= 6 {
                warnings.push(format!("skill scan depth limit reached at {}", p.display()));
                continue;
            }
            walk_root(&p, depth + 1, source, out, warnings);
        }
    }
}

fn insert_skill(skill: Skill, out: &mut BTreeMap<String, Skill>) {
    let shadowed = out.get(&skill.id).map(|s| s.shadowed + 1).unwrap_or(0);
    out.insert(skill.id.clone(), Skill { shadowed, ..skill });
}

/// Effective config documents for a directory: global first, then project
/// files from the farthest ancestor down (`.opencode` forms win over direct).
fn config_paths(cwd: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let g = opencode_config_dir();
    for f in ["opencode.json", "opencode.jsonc"] {
        let p = g.join(f);
        if p.is_file() {
            paths.push(p);
        }
    }
    let mut ancestors: Vec<&Path> = cwd.ancestors().collect();
    ancestors.reverse();
    let mut direct = Vec::new();
    let mut dot = Vec::new();
    for a in ancestors {
        for f in ["opencode.json", "opencode.jsonc"] {
            let p = a.join(f);
            if p.is_file() {
                direct.push(p);
            }
            let p = a.join(".opencode").join(f);
            if p.is_file() {
                dot.push(p);
            }
        }
    }
    paths.extend(direct);
    paths.extend(dot);
    paths.dedup();
    paths
}

pub(crate) fn parse_config(path: &Path) -> Option<serde_json::Value> {
    let text = read(path)?;
    json5::from_str::<serde_json::Value>(&text).ok()
}

/// `skills` config entries from one document: array form or `{paths, urls}`.
fn config_skill_sources(value: &serde_json::Value) -> Vec<String> {
    let Some(skills) = value.get("skills") else {
        return Vec::new();
    };
    let items: Vec<&serde_json::Value> = match skills {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(obj) => obj
            .get("paths")
            .and_then(|v| v.as_array())
            .map(|items| items.iter().collect())
            .unwrap_or_default(),
        _ => return Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn collect_policies(value: &serde_json::Value, out: &mut Vec<Policy>) {
    let push = |items: &[serde_json::Value], out: &mut Vec<Policy>| {
        for item in items {
            let action = item.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let resource = item
                .get("resource")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let effect = item.get("effect").and_then(|v| v.as_str()).unwrap_or("");
            if !action.is_empty() {
                out.push(Policy {
                    action: action.to_string(),
                    resource: resource.to_string(),
                    effect: effect.to_string(),
                });
            }
        }
    };
    if let Some(items) = value.get("policies").and_then(|v| v.as_array()) {
        push(items, out);
    }
    if let Some(items) = value
        .get("experimental")
        .and_then(|v| v.get("policies"))
        .and_then(|v| v.as_array())
    {
        push(items, out);
    }
}

/// Policies are binary and last-match-wins; a matching deny removes the
/// resource regardless of what permissions say.
fn policy_allows(policies: &[Policy], action: &str, resource: &str) -> bool {
    let mut denied = false;
    for policy in policies {
        if policy.action == action && glob_match(&policy.resource, resource) {
            denied = policy.effect == "deny";
        }
    }
    !denied
}

fn collect_servers(value: &serde_json::Value, servers: &mut BTreeMap<String, Server>) {
    let Some(mcp) = value.get("mcp").and_then(|m| m.as_object()) else {
        return;
    };
    let mut consider = |name: &str, cfg: &serde_json::Value, legacy: bool| {
        if let Some(server) = server_from_value(name, cfg, "config", legacy) {
            servers.insert(name.to_string(), server);
        }
    };

    if let Some(list) = mcp.get("servers").and_then(|s| s.as_object()) {
        for (name, cfg) in list {
            consider(name, cfg, false);
        }
    }
    for (name, cfg) in mcp {
        if name == "servers" || name == "timeout" {
            continue;
        }
        consider(name, cfg, true);
    }
}

fn server_from_value(
    name: &str,
    cfg: &serde_json::Value,
    source: &str,
    legacy: bool,
) -> Option<Server> {
    let obj = cfg.as_object()?;
    let kind = obj
        .get("type")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if obj.contains_key("url") {
                "remote".into()
            } else {
                "local".into()
            }
        });
    let target = obj
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            obj.get("command").and_then(|v| v.as_array()).map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .unwrap_or_default();
    let disabled = obj
        .get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || obj.get("enabled").and_then(|v| v.as_bool()) == Some(false);
    Some(Server {
        name: name.to_string(),
        kind,
        target,
        disabled,
        legacy,
        policy_denied: false,
        source: source.to_string(),
        tokens: DEFAULT_MCP_TOKENS,
        measured: false,
        config: cfg.clone(),
    })
}

fn instruction_files(cwd: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let global = opencode_config_dir().join("AGENTS.md");
    if global.is_file() {
        files.push(global);
    }
    let mut ancestors: Vec<&Path> = cwd.ancestors().collect();
    ancestors.reverse();
    for a in ancestors {
        let p = a.join("AGENTS.md");
        if p.is_file() && !files.contains(&p) {
            files.push(p);
        }
    }
    files
}

pub fn scan(cwd: &Path) -> Inventory {
    let mut warnings = Vec::new();
    let paths = config_paths(cwd);
    let global_dir = opencode_config_dir();
    let mut roots = skill_roots(cwd);

    // Explicit `skills` sources from every config document. Relative paths
    // resolve from the active working directory (V2 semantics), not the config
    // file. URLs are catalogs and are not scanned locally.
    for path in &paths {
        let Some(value) = parse_config(path) else {
            continue;
        };
        for raw in config_skill_sources(&value) {
            if raw.starts_with("http://") || raw.starts_with("https://") {
                warnings.push(format!("skill catalog URL not scanned locally: {raw}"));
                continue;
            }
            let expanded = crate::profile::expand_tilde(raw.trim());
            let dir = if expanded.is_absolute() {
                expanded
            } else {
                cwd.join(expanded)
            };
            if dir.is_dir() {
                if !roots.iter().any(|(_, root)| root == &dir) {
                    roots.push(("config".into(), dir));
                }
            } else if !raw.trim().is_empty() {
                warnings.push(format!(
                    "configured skills path is missing: {}",
                    dir.display()
                ));
            }
        }
    }

    let mut skills: BTreeMap<String, Skill> = BTreeMap::new();
    for (label, root) in &roots {
        walk_root(root, 0, label, &mut skills, &mut warnings);
    }

    let mut servers: BTreeMap<String, Server> = BTreeMap::new();
    for p in &paths {
        if let Some(v) = parse_config(p) {
            collect_servers(&v, &mut servers);
        } else if p.is_file() {
            warnings.push(format!("could not parse config {}", p.display()));
        }
    }

    // Policies: project statements first, global statements last (global and
    // Console-managed policies override project configuration).
    let mut policy_order: Vec<&PathBuf> = paths
        .iter()
        .filter(|p| !p.starts_with(&global_dir))
        .collect();
    policy_order.extend(paths.iter().filter(|p| p.starts_with(&global_dir)));
    let mut policies = Vec::new();
    for p in policy_order {
        if let Some(v) = parse_config(p) {
            collect_policies(&v, &mut policies);
        }
    }

    // Managed servers from the onboarding library override same-named config
    // entries for profile launches.
    for (name, cfg) in crate::library::mcp_library().servers {
        if let Some(server) = server_from_value(&name, &cfg, "managed", false) {
            servers.insert(name, server);
        }
    }

    let instructions = instruction_files(cwd);
    let mut instruction_tokens = 0;
    for f in &instructions {
        if let Some(t) = read(f) {
            instruction_tokens += approx_tokens(&t);
        }
    }

    let rules = global_skill_rules();
    let mut skills: Vec<Skill> = skills.into_values().collect();
    for s in &mut skills {
        s.globally_denied = !globally_allowed(&s.id, &rules);
        s.policy_denied = !policy_allows(&policies, "skill.use", &s.id);
    }

    let cache = crate::measure::load();
    for s in servers.values_mut() {
        s.policy_denied = !policy_allows(&policies, "mcp.use", &s.name);
        if let Some(m) = cache.servers.get(&s.name) {
            if m.error.is_none() && m.tokens > 0 {
                s.tokens = m.tokens;
                s.measured = true;
            }
        }
    }

    Inventory {
        skills,
        servers: servers.into_values().collect(),
        policies,
        native_tools: Vec::new(),
        instruction_files: instructions,
        instruction_tokens,
        roots: roots.into_iter().map(|(_, p)| p).collect(),
        config_path: paths.last().cloned(),
        warnings,
    }
}

/// Merge an effective native tool snapshot (from the running plugin RPC) into
/// the offline inventory. Unknown MCP namespaces become servers so profile
/// rules can cover app/client-provided servers that never appear in config.
/// The built-in `opencode` namespace is not an MCP server and is skipped.
pub fn augment_with_native_tools(inv: &mut Inventory, tools: Vec<NativeTool>) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for tool in &tools {
        if let Some(namespace) = &tool.namespace {
            if namespace.is_empty() || namespace == "opencode" {
                continue;
            }
            *counts.entry(namespace.clone()).or_default() += 1;
        }
    }
    for (name, count) in counts {
        if inv.servers.iter().any(|server| server.name == name) {
            continue;
        }
        inv.servers.push(Server {
            name,
            kind: "native".into(),
            target: format!("{count} tool(s) advertised at runtime"),
            disabled: false,
            legacy: false,
            policy_denied: false,
            source: "native".into(),
            tokens: DEFAULT_MCP_TOKENS,
            measured: false,
            config: serde_json::Value::Null,
        });
    }
    inv.native_tools = tools;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_up() {
        assert_eq!(approx_tokens("abcd"), 1);
        assert_eq!(approx_tokens("abcde"), 2);
    }

    #[test]
    fn frontmatter_splits() {
        let text = "---\nname: X\ndescription: Y\n---\nbody";
        assert_eq!(frontmatter(text), Some("name: X\ndescription: Y"));
    }

    #[test]
    fn native_tools_augment_unknown_namespaces_only() {
        let mut inv = Inventory {
            skills: vec![],
            servers: vec![],
            policies: vec![],
            native_tools: vec![],
            instruction_files: vec![],
            instruction_tokens: 0,
            roots: vec![],
            config_path: None,
            warnings: vec![],
        };
        let tools = vec![
            NativeTool {
                id: "opencode_console_list".into(),
                name: "list".into(),
                namespace: Some("opencode_console".into()),
            },
            NativeTool {
                id: "opencode_console_run".into(),
                name: "run".into(),
                namespace: Some("opencode_console".into()),
            },
            NativeTool {
                id: "opencode_list_mcp_resources".into(),
                name: "list_mcp_resources".into(),
                namespace: Some("opencode".into()),
            },
            NativeTool {
                id: "read".into(),
                name: "read".into(),
                namespace: None,
            },
        ];
        augment_with_native_tools(&mut inv, tools);
        assert!(inv
            .servers
            .iter()
            .any(|s| s.name == "opencode_console" && s.source == "native"));
        assert!(!inv.servers.iter().any(|s| s.name == "opencode"));
        assert_eq!(inv.native_tools.len(), 4);
    }
}
