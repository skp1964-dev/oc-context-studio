use crate::inventory::{approx_tokens, studio_root, Inventory, Server, Skill, LEGACY_SELF_MCP};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub action: String,
    pub resource: String,
    pub effect: String,
}

impl Rule {
    pub fn new(action: &str, resource: &str, effect: &str) -> Self {
        Self {
            action: action.into(),
            resource: resource.into(),
            effect: effect.into(),
        }
    }
}

fn default_window() -> usize {
    128_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default = "default_window")]
    pub model_context: usize,
    /// Skill IDs allowed by this profile. Everything else is denied.
    #[serde(default)]
    pub skills: Vec<String>,
    /// MCP servers allowed by this profile (tools visible, instructions kept).
    #[serde(default)]
    pub servers: Vec<String>,
    /// Servers that must not even connect when this profile is launched.
    #[serde(default)]
    pub hard_off: Vec<String>,
    /// Subagents this profile may launch. `None` keeps the pre-policy legacy
    /// behavior (no subagent rules); `Some([])` denies every subagent and
    /// `Some(ids)` allows only those IDs. New profiles deny by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<Vec<String>>,
    #[serde(default)]
    pub extra_instructions: Vec<String>,
    /// Working directory used when this profile is launched. `None` means the
    /// launcher's current directory. Persisted so the choice survives launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_cwd: Option<String>,
}

/// MCP skill IDs are `<server>:<skill>`, with `/` and `\` in server names
/// percent-encoded by the native resolver.
fn server_label(name: &str) -> String {
    name.replace('/', "%2F").replace('\\', "%5C")
}

fn mcp_skill_server(id: &str) -> Option<&str> {
    let (server, _) = id.split_once(':')?;
    (!server.is_empty()).then_some(server)
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            model: None,
            model_context: default_window(),
            skills: Vec::new(),
            servers: Vec::new(),
            hard_off: Vec::new(),
            subagents: Some(Vec::new()),
            extra_instructions: Vec::new(),
            launch_cwd: None,
        }
    }

    /// A sensible full profile: the user's curated global skills and the
    /// servers that are enabled globally. Compatibility imports stay out
    /// unless explicitly selected.
    pub fn full(inv: &Inventory) -> Self {
        let servers: Vec<String> = inv
            .servers
            .iter()
            .filter(|s| !s.disabled && !s.policy_denied && s.name != LEGACY_SELF_MCP)
            .map(|s| s.name.clone())
            .collect();
        let skills = inv
            .skills
            .iter()
            .filter(|s| {
                let curated = matches!(
                    s.source.as_str(),
                    "opencode" | "project" | "managed" | "config" | "embedded" | "native"
                );
                let mcp_available = s.source == "mcp"
                    && mcp_skill_server(&s.id).is_some_and(|server| {
                        servers.iter().any(|name| server_label(name) == server)
                    });
                (curated || mcp_available)
                    && !s.globally_denied
                    && !s.policy_denied
                    && s.advertised()
            })
            .map(|s| s.id.clone())
            .collect();
        Self {
            skills,
            servers,
            ..Self::new("full")
        }
    }

    pub fn lean(inv: &Inventory) -> Self {
        let want = ["opencode", "report", "find-skills"];
        let skills = inv
            .skills
            .iter()
            .filter(|s| {
                want.contains(&s.id.as_str())
                    && !s.globally_denied
                    && !s.policy_denied
                    && s.advertised()
            })
            .map(|s| s.id.clone())
            .collect();
        Self {
            skills,
            hard_off: inv.servers.iter().map(|s| s.name.clone()).collect(),
            model_context: 32_000,
            ..Self::new("lean")
        }
    }

    pub fn selected_skills<'a>(&self, inv: &'a Inventory) -> Vec<&'a Skill> {
        self.skills
            .iter()
            .filter_map(|id| inv.skills.iter().find(|s| &s.id == id))
            .collect()
    }

    pub fn selected_servers<'a>(&self, inv: &'a Inventory) -> Vec<&'a Server> {
        self.servers
            .iter()
            .filter(|n| !self.hard_off.contains(n))
            .filter_map(|n| inv.servers.iter().find(|s| &s.name == n))
            .collect()
    }

    pub fn budget(&self, inv: &Inventory) -> Budget {
        // Only advertised, policy-allowed skills contribute to the fixed prompt.
        let skills: usize = self
            .selected_skills(inv)
            .iter()
            .filter(|s| s.advertised() && !s.policy_denied)
            .map(|s| s.tokens)
            .sum();
        let mcp: usize = self
            .selected_servers(inv)
            .iter()
            .filter(|s| !s.policy_denied)
            .map(|s| s.tokens)
            .sum();
        let mut instructions = inv.instruction_tokens;
        for p in &self.extra_instructions {
            if let Ok(t) = fs::read_to_string(expand_tilde(p)) {
                instructions += approx_tokens(&t);
            }
        }
        let base = crate::inventory::BASE_TOKENS;
        let total = base + skills + mcp + instructions;
        Budget {
            base,
            skills,
            mcp,
            instructions,
            total,
            window: self.model_context.max(1),
            percent: total as f32 / self.model_context.max(1) as f32,
        }
    }

    /// Warning when the estimated fixed prompt cannot fit the configured
    /// window. Callers decide whether to warn or refuse a launch.
    pub fn window_warning(&self, inv: &Inventory) -> Option<String> {
        let budget = self.budget(inv);
        if budget.total <= budget.window {
            return None;
        }
        Some(format!(
            "profile '{}' fixed prompt is ~{} tokens but the window is {}; reduce skills/servers or raise the window (native metadata can be adopted with `ocstudio-cli profile set {} --window auto`)",
            self.name, budget.total, budget.window, self.name
        ))
    }

    /// Rules used by generated agents and strict runtime configs.
    pub fn rules(&self, inv: &Inventory) -> Vec<Rule> {
        let known_servers: Vec<String> = inv
            .servers
            .iter()
            .map(|server| server.name.clone())
            .collect();
        self.overlay_rules(&known_servers)
    }

    /// Rules that express this profile as a session-scoped permission overlay.
    /// All known but unselected servers are denied before selected servers are allowed.
    pub fn overlay_rules(&self, known_servers: &[String]) -> Vec<Rule> {
        let mut rules = vec![Rule::new("skill", "*", "deny")];
        rules.extend(self.skills.iter().map(|id| Rule::new("skill", id, "allow")));
        if let Some(allowed) = &self.subagents {
            rules.push(Rule::new("subagent", "*", "deny"));
            rules.extend(allowed.iter().map(|id| Rule::new("subagent", id, "allow")));
        }
        for server in known_servers {
            if self.servers.contains(server) && !self.hard_off.contains(server) {
                continue;
            }
            rules.push(Rule::new(&format!("{server}_*"), "*", "deny"));
        }
        for server in &self.servers {
            if !self.hard_off.contains(server) {
                rules.push(Rule::new(&format!("{server}_*"), "*", "allow"));
            }
        }
        rules
    }

    pub fn slug(&self) -> String {
        slug(&self.name)
    }

    pub fn agent_id(&self) -> String {
        format!("ocstudio-{}", self.slug())
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            bail!("profile name is empty");
        }
        if self.name.len() > 60
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ')
        {
            bail!("profile name may only contain letters, digits, '-', '_' and spaces");
        }
        Ok(())
    }
}

pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        crate::inventory::home().join(rest)
    } else {
        PathBuf::from(p)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Budget {
    pub base: usize,
    pub skills: usize,
    pub mcp: usize,
    pub instructions: usize,
    pub total: usize,
    pub window: usize,
    pub percent: f32,
}

pub fn profile_path(name: &str) -> PathBuf {
    studio_root().join("profiles").join(format!("{name}.json"))
}

pub fn runtime_dir(name: &str) -> PathBuf {
    studio_root().join("runtime").join(name)
}

pub fn list_profiles() -> Result<Vec<Profile>> {
    let dir = studio_root().join("profiles");
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(&dir).context("read profiles dir")? {
        let entry = entry?;
        let p = entry.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(profile) = serde_json::from_str::<Profile>(&text) {
                out.push(profile);
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

pub fn load(name: &str) -> Result<Profile> {
    let p = profile_path(name);
    let text = fs::read_to_string(&p)
        .with_context(|| format!("profile '{name}' not found at {}", p.display()))?;
    Ok(serde_json::from_str(&text)?)
}

pub fn save(profile: &Profile) -> Result<PathBuf> {
    profile.validate()?;
    let dir = studio_root().join("profiles");
    fs::create_dir_all(&dir)?;
    let p = profile_path(&profile.name);
    let text = serde_json::to_string_pretty(profile)?;
    fs::write(&p, text)?;
    Ok(p)
}

pub fn delete(name: &str) -> Result<()> {
    let p = profile_path(name);
    if p.is_file() {
        fs::remove_file(&p)?;
    }
    let rt = runtime_dir(name);
    if rt.is_dir() {
        fs::remove_dir_all(rt)?;
    }
    Ok(())
}

pub fn find<'a>(profiles: &'a [Profile], name: &str) -> Option<&'a Profile> {
    profiles
        .iter()
        .find(|p| p.name == name || p.slug() == slug(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("BIM & CAD"), "bim-cad");
        assert_eq!(slug("  x  "), "x");
    }

    #[test]
    fn overlay_rules_deny_all_unselected_known_servers() {
        let mut profile = Profile::new("x");
        profile.skills.push("skill-a".into());
        profile.servers.push("context7".into());
        let rules = profile.overlay_rules(&["context7".into(), "other".into()]);

        assert!(!rules.iter().any(|rule| rule.action == "*_*"));
        assert!(rules
            .iter()
            .any(|rule| rule.action == "other_*" && rule.effect == "deny"));
        assert!(rules
            .iter()
            .any(|rule| rule.action == "context7_*" && rule.effect == "allow"));
        assert_eq!(rules.last().unwrap().action, "context7_*");
    }
    #[test]
    fn rules_order() {
        use crate::inventory::{Inventory, Server};
        let mut p = Profile::new("x");
        p.skills = vec!["a".into()];
        p.servers = vec!["context7".into(), "other".into()];
        p.hard_off = vec!["other".into()];
        // Create a mock inventory with one server "context7" and one other "other"
        let inv = Inventory {
            skills: vec![],
            servers: vec![
                Server {
                    name: "context7".into(),
                    kind: "local".into(),
                    target: "cmd".into(),
                    disabled: false,
                    legacy: false,
                    policy_denied: false,
                    source: "config".into(),
                    tokens: 100,
                    measured: false,
                    config: serde_json::json!({}),
                },
                Server {
                    name: "other".into(),
                    kind: "local".into(),
                    target: "cmd".into(),
                    disabled: false,
                    legacy: false,
                    policy_denied: false,
                    source: "config".into(),
                    tokens: 100,
                    measured: false,
                    config: serde_json::json!({}),
                },
            ],
            providers: Vec::new(),
            policies: vec![],
            native_tools: vec![],
            native_models: vec![],
            instruction_files: vec![],
            instruction_tokens: 0,
            roots: vec![],
            config_path: None,
            warnings: vec![],
        };
        let r = p.rules(&inv);
        assert_eq!(r[0].effect, "deny");
        assert_eq!(r[0].action, "skill");
        assert_eq!(r[0].resource, "*");
        assert_eq!(r[1].resource, "a");
        assert_eq!(r[1].action, "skill");
        assert_eq!(r[1].effect, "allow");
        // A hard-off server remains explicitly denied.
        let deny_other = r
            .iter()
            .find(|rule| rule.action == "other_*" && rule.effect == "deny");
        assert!(deny_other.is_some(), "expected deny rule for other_*");
        assert!(!r
            .iter()
            .any(|rule| rule.action == "other_*" && rule.effect == "allow"));
        // Last rule should be allow for selected server context7_*
        assert_eq!(r.last().unwrap().action, "context7_*");
        assert_eq!(r.last().unwrap().effect, "allow");
    }

    fn skill(
        id: &str,
        description: &str,
        autoinvoke: bool,
        policy_denied: bool,
        tokens: usize,
    ) -> crate::inventory::Skill {
        crate::inventory::Skill {
            id: id.into(),
            name: id.into(),
            description: description.into(),
            path: PathBuf::from("/tmp/skill"),
            source: "opencode".into(),
            tokens,
            autoinvoke,
            globally_denied: false,
            policy_denied,
            shadowed: 0,
        }
    }

    fn empty_inventory(skills: Vec<crate::inventory::Skill>) -> Inventory {
        Inventory {
            skills,
            servers: vec![],
            providers: Vec::new(),
            policies: vec![],
            native_tools: vec![],
            native_models: vec![],
            instruction_files: vec![],
            instruction_tokens: 0,
            roots: vec![],
            config_path: None,
            warnings: vec![],
        }
    }

    fn server(name: &str, disabled: bool) -> crate::inventory::Server {
        crate::inventory::Server {
            name: name.into(),
            kind: "remote".into(),
            target: "https://example.invalid".into(),
            disabled,
            legacy: false,
            policy_denied: false,
            source: "config".into(),
            tokens: 0,
            measured: false,
            config: serde_json::Value::Null,
        }
    }

    #[test]
    fn subagent_rules_deny_by_default_and_allowlist() {
        let mut p = Profile::new("x");
        let rules = p.overlay_rules(&[]);
        assert!(rules
            .iter()
            .any(|r| r.action == "subagent" && r.resource == "*" && r.effect == "deny"));

        p.subagents = Some(vec!["explore".into()]);
        let rules = p.overlay_rules(&[]);
        let subagents: Vec<_> = rules.iter().filter(|r| r.action == "subagent").collect();
        assert_eq!(subagents.len(), 2);
        assert_eq!(subagents[0].resource, "*");
        assert_eq!(subagents[0].effect, "deny");
        assert_eq!(subagents[1].resource, "explore");
        assert_eq!(subagents[1].effect, "allow");

        let mut legacy = Profile::new("legacy");
        legacy.subagents = None;
        assert!(!legacy
            .overlay_rules(&[])
            .iter()
            .any(|r| r.action == "subagent"));
    }

    #[test]
    fn budget_counts_only_advertised_policy_allowed_skills() {
        let skills = vec![
            skill("a", "advertised", true, false, 40),
            skill("hidden", "hidden", false, false, 50),
            skill("blocked", "blocked", true, true, 60),
        ];
        let inv = empty_inventory(skills);
        let mut p = Profile::new("x");
        p.skills = vec!["a".into(), "hidden".into(), "blocked".into()];
        let budget = p.budget(&inv);
        assert_eq!(budget.skills, 40);
    }

    #[test]
    fn window_warning_triggers_when_estimate_exceeds_window() {
        let inv = empty_inventory(vec![]);
        let mut p = Profile::new("x");
        p.model_context = 1_000;
        assert!(p.window_warning(&inv).is_some());
        p.model_context = 10_000_000;
        assert!(p.window_warning(&inv).is_none());
    }

    #[test]
    fn full_preset_skips_hidden_and_policy_blocked_skills() {
        let skills = vec![
            skill("a", "advertised", true, false, 40),
            skill("hidden", "hidden", false, false, 50),
            skill("blocked", "blocked", true, true, 60),
        ];
        let inv = empty_inventory(skills);
        let p = Profile::full(&inv);
        assert_eq!(p.skills, vec!["a".to_string()]);
    }

    #[test]
    fn full_preset_includes_embedded_and_selected_mcp_skills() {
        let mut embedded = skill("opencode", "built-in", true, false, 10);
        embedded.source = "embedded".into();
        let mut mcp = skill("team:deploy", "mcp skill", true, false, 10);
        mcp.source = "mcp".into();
        let mut other = skill("other:deploy", "mcp skill", true, false, 10);
        other.source = "mcp".into();
        let inv = Inventory {
            skills: vec![embedded, mcp, other],
            servers: vec![server("team", false), server("other", true)],
            providers: Vec::new(),
            policies: vec![],
            native_tools: vec![],
            native_models: vec![],
            instruction_files: vec![],
            instruction_tokens: 0,
            roots: vec![],
            config_path: None,
            warnings: vec![],
        };
        let p = Profile::full(&inv);
        assert!(p.skills.contains(&"opencode".to_string()));
        assert!(p.skills.contains(&"team:deploy".to_string()));
        assert!(!p.skills.contains(&"other:deploy".to_string()));
        assert!(p.servers.contains(&"team".to_string()));
        assert!(!p.servers.contains(&"other".to_string()));
    }
}
