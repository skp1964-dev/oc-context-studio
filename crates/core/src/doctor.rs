use crate::inventory::{Inventory, LEGACY_SELF_MCP};
use crate::profile::Profile;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Level {
    Info,
    Warn,
    Critical,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub detail: String,
}

pub fn doctor(inv: &Inventory, profile: Option<&Profile>) -> Vec<Finding> {
    let mut out = Vec::new();
    let enabled: Vec<&crate::inventory::Server> =
        inv.servers.iter().filter(|s| !s.disabled).collect();
    let legacy: Vec<&crate::inventory::Server> = inv.servers.iter().filter(|s| s.legacy).collect();

    if !legacy.is_empty() {
        out.push(Finding {
            level: Level::Warn,
            title: "Legacy V1 MCP entries".into(),
            detail: format!(
                "{} server(s) are declared at mcp level instead of mcp.servers: {}",
                legacy.len(),
                legacy
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }

    if inv
        .servers
        .iter()
        .any(|s| s.name == LEGACY_SELF_MCP && !s.disabled)
    {
        out.push(Finding {
            level: Level::Warn,
            title: "Legacy ocstudio MCP server is enabled".into(),
            detail: "The 22-tool ocstudio management server is deprecated. Remove or disable the `ocstudio` entry in opencode.jsonc (use `mcp serve --allow-mutations` only for compatibility) and use the plugin package instead.".into(),
        });
    }

    let (legacy_skills, legacy_servers) = crate::library::legacy_pending();
    if !legacy_skills.is_empty() || !legacy_servers.is_empty() {
        out.push(Finding {
            level: Level::Warn,
            title: "Legacy studio library entries are not loaded".into(),
            detail: format!(
                "{} skill(s) and {} server(s) remain in ~/.config/ocstudio/library and are no longer merged into profiles. Run `ocstudio-cli library project` to copy them into the native roots/config.",
                legacy_skills.len(),
                legacy_servers.len()
            ),
        });
    }

    if enabled.len() > 8 {
        out.push(Finding {
            level: Level::Warn,
            title: "Many MCP servers enabled".into(),
            detail: format!(
                "{} servers connect and contribute instruction blocks. Keep the ones you need per profile.",
                enabled.len()
            ),
        });
    }

    let catalog: usize = inv
        .skills
        .iter()
        .filter(|s| s.advertised() && !s.globally_denied && !s.policy_denied)
        .map(|s| s.tokens)
        .sum();
    if catalog > 15_000 {
        out.push(Finding {
            level: Level::Critical,
            title: "Skills catalog is large".into(),
            detail: format!(
                "{} advertised skills cost about {} tokens before the conversation starts.",
                inv.skills
                    .iter()
                    .filter(|s| s.autoinvoke && !s.globally_denied)
                    .count(),
                catalog
            ),
        });
    }

    let compat = inv
        .skills
        .iter()
        .filter(|s| {
            (s.source == "claude" || s.source == "agents") && !s.globally_denied && !s.policy_denied
        })
        .count();
    if compat > 10 {
        out.push(Finding {
            level: Level::Warn,
            title: "Compatibility skill roots are being read".into(),
            detail: format!(
                "{compat} skills come from ~/.claude or ~/.agents. Deny or move them if you did not choose them for OpenCode."
            ),
        });
    }

    let dup: Vec<_> = inv.skills.iter().filter(|s| s.shadowed > 0).collect();
    if !dup.is_empty() {
        out.push(Finding {
            level: Level::Info,
            title: "Duplicate skill IDs".into(),
            detail: format!(
                "{} skill(s) shadow an earlier definition with the same path-derived ID.",
                dup.len()
            ),
        });
    }

    let long: Vec<_> = inv
        .skills
        .iter()
        .filter(|s| s.description.chars().count() > 600)
        .collect();
    if !long.is_empty() {
        out.push(Finding {
            level: Level::Info,
            title: "Long skill descriptions".into(),
            detail: format!(
                "{} descriptions exceed 600 characters ({}) — shortening them is a direct context saving.",
                long.len(),
                long.iter().map(|s| s.id.as_str()).take(8).collect::<Vec<_>>().join(", ")
            ),
        });
    }

    let fixed = crate::inventory::BASE_TOKENS + catalog + inv.instruction_tokens;
    if fixed > 24_000 {
        out.push(Finding {
            level: Level::Critical,
            title: "Fixed prompt exceeds a 32k window".into(),
            detail: format!(
                "~{fixed} tokens of fixed prompt (base + skills + instructions). A 32k-context model cannot start a turn."
            ),
        });
    }

    if let Some(p) = profile {
        let blocked_skills: Vec<&str> = p
            .skills
            .iter()
            .filter(|id| {
                inv.skills
                    .iter()
                    .any(|skill| &skill.id == *id && skill.policy_denied)
            })
            .map(String::as_str)
            .collect();
        let blocked_servers: Vec<&str> = p
            .servers
            .iter()
            .filter(|name| {
                inv.servers
                    .iter()
                    .any(|server| &server.name == *name && server.policy_denied)
            })
            .map(String::as_str)
            .collect();
        if !blocked_skills.is_empty() || !blocked_servers.is_empty() {
            out.push(Finding {
                level: Level::Warn,
                title: "Profile selects policy-blocked resources".into(),
                detail: format!(
                    "Native policies hard-deny these regardless of the profile: skills [{}], servers [{}].",
                    blocked_skills.join(", "),
                    blocked_servers.join(", ")
                ),
            });
        }
        if p.servers.iter().any(|s| s == LEGACY_SELF_MCP) {
            out.push(Finding {
                level: Level::Warn,
                title: "Legacy ocstudio MCP server selected".into(),
                detail: "The 22-tool ocstudio management server is deprecated and no longer selected by presets; use the plugin package (commands, RPC, Desktop GUI) instead."
                    .into(),
            });
        }
        if let Some(model) = p
            .model
            .as_deref()
            .and_then(|model| inv.native_models.iter().find(|item| item.matches(model)))
        {
            if model.context > 0 && model.context != p.model_context {
                out.push(Finding {
                    level: Level::Warn,
                    title: "Profile window differs from native model metadata".into(),
                    detail: format!(
                        "profile '{}' uses a {} token window; the native model {} reports {}. The budget currently uses the configured window. Run `ocstudio-cli profile set {} --window auto` to adopt it.",
                        p.name,
                        p.model_context,
                        model.reference(),
                        model.context,
                        p.name
                    ),
                });
            }
        }
        let b = p.budget(inv);
        let msg = format!(
            "profile '{}': ~{} tokens fixed, {:.0}% of a {} window",
            p.name,
            b.total,
            b.percent * 100.0,
            b.window
        );
        out.push(Finding {
            level: if b.percent > 0.6 {
                Level::Critical
            } else {
                Level::Info
            },
            title: "Profile budget".into(),
            detail: msg,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Server;

    fn server(name: &str, disabled: bool) -> Server {
        Server {
            name: name.into(),
            kind: "local".into(),
            target: "cmd".into(),
            disabled,
            legacy: false,
            policy_denied: false,
            source: "config".into(),
            tokens: 0,
            measured: false,
            config: serde_json::Value::Null,
        }
    }

    fn inventory(servers: Vec<Server>) -> Inventory {
        Inventory {
            skills: vec![],
            servers,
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

    #[test]
    fn warns_when_legacy_self_mcp_is_enabled() {
        let findings = doctor(&inventory(vec![server(LEGACY_SELF_MCP, false)]), None);
        assert!(findings
            .iter()
            .any(|f| f.title.contains("Legacy ocstudio MCP server is enabled")));

        let findings = doctor(&inventory(vec![server(LEGACY_SELF_MCP, true)]), None);
        assert!(!findings
            .iter()
            .any(|f| f.title.contains("Legacy ocstudio MCP server is enabled")));
    }
}
