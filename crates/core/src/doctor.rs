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
