use crate::inventory::Inventory;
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
        .filter(|s| !s.globally_denied)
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
        .filter(|s| (s.source == "claude" || s.source == "agents") && !s.globally_denied)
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
