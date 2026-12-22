//! Transport-agnostic capability registry for agent-facing tools.
//!
//! `tool_specs` describes the capabilities and `call_tool` executes them. The
//! MCP stdio server in `mcp_server` is the first transport; a future HTTP or
//! REST adapter can reuse this module without reimplementing the operations.

use crate::{apply, doctor, inventory, library, measure, models, ops, profile};
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub read_only: bool,
    pub destructive: bool,
    pub open_world: bool,
}

#[derive(Debug)]
pub enum ToolError {
    InvalidParams(String),
    Execution(anyhow::Error),
}

impl From<anyhow::Error> for ToolError {
    fn from(error: anyhow::Error) -> Self {
        Self::Execution(error)
    }
}

impl From<serde_json::Error> for ToolError {
    fn from(error: serde_json::Error) -> Self {
        Self::Execution(error.into())
    }
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args)
        .map_err(|error| ToolError::InvalidParams(format!("invalid arguments: {error}")))
}

fn cwd(cwd: Option<&str>) -> Result<PathBuf> {
    match cwd.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Ok(profile::expand_tilde(value)),
        None => std::env::current_dir().context("resolve current directory"),
    }
}

fn inventory_for(dir: Option<&str>) -> Result<inventory::Inventory> {
    Ok(inventory::scan(&cwd(dir)?))
}

#[derive(Debug, Default, Deserialize)]
struct ScanArgs {
    cwd: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct DoctorArgs {
    profile: Option<String>,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProfileShowArgs {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct ProfileSetArgs {
    name: String,
    #[serde(default)]
    add_skills: Vec<String>,
    #[serde(default)]
    rm_skills: Vec<String>,
    #[serde(default)]
    add_mcps: Vec<String>,
    #[serde(default)]
    rm_mcps: Vec<String>,
    #[serde(default)]
    hard_off: Vec<String>,
    model: Option<String>,
    window: Option<usize>,
    description: Option<String>,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProfileNewArgs {
    name: String,
    from: Option<String>,
    #[serde(default = "full_preset")]
    preset: String,
    cwd: Option<String>,
}

fn full_preset() -> String {
    "full".to_string()
}

#[derive(Debug, Deserialize)]
struct ProfileNameArgs {
    name: String,
}

#[derive(Debug, Deserialize)]
struct BudgetArgs {
    name: String,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SkillNewArgs {
    id: String,
    description: String,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
struct SkillAddArgs {
    source: String,
    id: Option<String>,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
struct SkillRemoveArgs {
    id: String,
}

#[derive(Debug, Deserialize)]
struct McpAddLocalArgs {
    name: String,
    command: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    cwd: Option<String>,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
struct McpAddRemoteArgs {
    name: String,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
struct McpExportArgs {
    name: String,
    #[serde(default)]
    enable: bool,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
struct McpRemoveArgs {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ApplyArgs {
    name: String,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NameArgs {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct MeasureArgs {
    #[serde(default)]
    servers: Vec<String>,
    #[serde(default)]
    all: bool,
    #[serde(default = "default_timeout")]
    timeout: u64,
    cwd: Option<String>,
}

fn default_timeout() -> u64 {
    30
}

#[derive(Debug, Default, Deserialize)]
struct ModelsListArgs {
    #[serde(default)]
    recent: bool,
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Deserialize)]
struct ModelTestArgs {
    model: String,
}

fn object(properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn boolean(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn integer(description: &str) -> Value {
    json!({ "type": "integer", "description": description })
}

fn string_array(description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "string" },
        "description": description
    })
}

fn command_array(description: &str) -> Value {
    json!({
        "type": "array",
        "items": { "type": "string" },
        "minItems": 1,
        "description": description
    })
}

fn string_map(description: &str) -> Value {
    json!({
        "type": "object",
        "additionalProperties": { "type": "string" },
        "description": description
    })
}

pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "scan",
            description: "Scan skills, MCP servers and instruction files with token estimates.",
            input_schema: object(json!({ "cwd": string("Optional working directory to scan.") }), &[]),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "doctor",
            description: "Report context-waste and configuration problems, optionally for one profile.",
            input_schema: object(
                json!({
                    "profile": string("Optional profile name to check."),
                    "cwd": string("Optional working directory to scan.")
                }),
                &[],
            ),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "profile_list",
            description: "List profiles with model, context window and skill/server counts.",
            input_schema: object(json!({}), &[]),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "profile_show",
            description: "Show one profile's full JSON definition.",
            input_schema: object(json!({ "name": string("Profile name.") }), &["name"]),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "budget",
            description: "Compute a profile's fixed-prompt token budget against its context window.",
            input_schema: object(
                json!({
                    "name": string("Profile name."),
                    "cwd": string("Optional working directory to scan.")
                }),
                &["name"],
            ),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "profile_set",
            description: "Edit a profile's skills, MCP servers, model, window or description, then re-apply it.",
            input_schema: object(
                json!({
                    "name": string("Profile name."),
                    "add_skills": string_array("Skill IDs to add."),
                    "rm_skills": string_array("Skill IDs to remove."),
                    "add_mcps": string_array("MCP server names to add."),
                    "rm_mcps": string_array("MCP server names to remove."),
                    "hard_off": string_array("MCP server names that must not connect."),
                    "model": string("Model id, e.g. provider/model."),
                    "window": integer("Context window in tokens."),
                    "description": string("Profile description."),
                    "cwd": string("Optional working directory to scan for validation.")
                }),
                &["name"],
            ),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "profile_new",
            description: "Create a profile from a full/lean/empty preset or an existing profile, then apply it.",
            input_schema: object(
                json!({
                    "name": string("New profile name."),
                    "from": string("Optional existing profile to clone."),
                    "preset": string("Preset: full, lean or empty. Defaults to full."),
                    "cwd": string("Optional working directory to scan.")
                }),
                &["name"],
            ),
            read_only: false,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "profile_delete",
            description: "Delete a profile and remove its generated agent and runtime files.",
            input_schema: object(json!({ "name": string("Profile name.") }), &["name"]),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "skill_list",
            description: "List skills installed by OC Context Studio in the native skills root.",
            input_schema: object(json!({}), &[]),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "skill_new",
            description: "Create a starter SKILL.md in the native OpenCode skills root.",
            input_schema: object(
                json!({
                    "id": string("Skill id; slugified on install."),
                    "description": string("Frontmatter description used for discovery."),
                    "force": boolean("Replace an existing skill with the same id.")
                }),
                &["id", "description"],
            ),
            read_only: false,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "skill_add",
            description: "Install an existing skill from a local path, HTTPS URL, GitHub source or catalog.",
            input_schema: object(
                json!({
                    "source": string("Local path, HTTPS URL, github:owner/repo[/path] or catalog."),
                    "id": string("Optional skill id override."),
                    "force": boolean("Replace an existing skill with the same id.")
                }),
                &["source"],
            ),
            read_only: false,
            destructive: false,
            open_world: true,
        },
        ToolSpec {
            name: "skill_remove",
            description: "Remove a skill installed by OC Context Studio from the native skills root.",
            input_schema: object(json!({ "id": string("Installed skill id.") }), &["id"]),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "mcp_list",
            description: "List native MCP servers installed by OC Context Studio.",
            input_schema: object(json!({}), &[]),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "mcp_add_local",
            description: "Add a local (stdio) MCP server to the native config (disabled by default).",
            input_schema: object(
                json!({
                    "name": string("Server name."),
                    "command": command_array("Command and arguments."),
                    "env": string_map("Environment variables as key/value strings."),
                    "cwd": string("Optional working directory."),
                    "force": boolean("Replace an existing server with the same name.")
                }),
                &["name", "command"],
            ),
            read_only: false,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "mcp_add_remote",
            description: "Add a remote (Streamable HTTP) MCP server to the native config (disabled by default).",
            input_schema: object(
                json!({
                    "name": string("Server name."),
                    "url": string("Remote MCP URL."),
                    "headers": string_map("HTTP headers as key/value strings."),
                    "force": boolean("Replace an existing server with the same name.")
                }),
                &["name", "url"],
            ),
            read_only: false,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "mcp_export",
            description: "Deprecated compatibility: project a legacy server or flip a tracked native server's disabled flag.",
            input_schema: object(
                json!({
                    "name": string("Managed server name."),
                    "enable": boolean("Export it enabled instead of disabled."),
                    "force": boolean("Replace an existing entry.")
                }),
                &["name"],
            ),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "mcp_remove",
            description: "Remove a server installed by OC Context Studio from the native config.",
            input_schema: object(json!({ "name": string("Installed server name.") }), &["name"]),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "apply",
            description: "Write a profile's generated agent and isolated runtime config.",
            input_schema: object(
                json!({
                    "name": string("Profile name."),
                    "cwd": string("Optional working directory to scan.")
                }),
                &["name"],
            ),
            read_only: false,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "revert",
            description: "Remove a profile's generated agent and runtime files.",
            input_schema: object(json!({ "name": string("Profile name.") }), &["name"]),
            read_only: false,
            destructive: true,
            open_world: false,
        },
        ToolSpec {
            name: "measure",
            description: "Probe MCP servers' initialize instructions and cache their token costs.",
            input_schema: object(
                json!({
                    "servers": string_array("Server names; omit to measure enabled servers."),
                    "all": boolean("Include servers disabled in the config."),
                    "timeout": integer("Per-server timeout in seconds. Defaults to 30."),
                    "cwd": string("Optional working directory to scan.")
                }),
                &[],
            ),
            read_only: false,
            destructive: false,
            open_world: true,
        },
        ToolSpec {
            name: "models_list",
            description: "List cached, recent or detected OpenCode models.",
            input_schema: object(
                json!({
                    "recent": boolean("Return the recently used list."),
                    "refresh": boolean("Re-run OpenCode model detection.")
                }),
                &[],
            ),
            read_only: true,
            destructive: false,
            open_world: false,
        },
        ToolSpec {
            name: "model_test",
            description: "Test a model connection with a tiny isolated prompt.",
            input_schema: object(
                json!({ "model": string("Model id, e.g. provider/model.") }),
                &["model"],
            ),
            read_only: false,
            destructive: false,
            open_world: true,
        },
    ]
}

/// Look up one tool descriptor by name.
pub fn tool_spec(name: &str) -> Option<ToolSpec> {
    tool_specs().into_iter().find(|tool| tool.name == name)
}

pub fn call_tool(name: &str, args: Value) -> Result<Value, ToolError> {
    let args = if args.is_null() { json!({}) } else { args };
    match name {
        "scan" => {
            let args: ScanArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            Ok(serde_json::to_value(inventory)?)
        }
        "doctor" => {
            let args: DoctorArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let selected = match args.profile {
                Some(name) => Some(profile::load(&name)?),
                None => None,
            };
            let findings = doctor::doctor(&inventory, selected.as_ref());
            Ok(serde_json::to_value(findings)?)
        }
        "profile_list" => {
            let _: Value = parse(args)?;
            let profiles: Vec<Value> = profile::list_profiles()?
                .into_iter()
                .map(|p| {
                    json!({
                        "name": p.name,
                        "description": p.description,
                        "model": p.model,
                        "model_context": p.model_context,
                        "skills": p.skills.len(),
                        "servers": p.servers.len(),
                        "hard_off": p.hard_off.len(),
                        "launch_cwd": p.launch_cwd,
                    })
                })
                .collect();
            Ok(Value::Array(profiles))
        }
        "profile_show" => {
            let args: ProfileShowArgs = parse(args)?;
            Ok(serde_json::to_value(profile::load(&args.name)?)?)
        }
        "budget" => {
            let args: BudgetArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let profile = profile::load(&args.name)?;
            let budget = profile.budget(&inventory);
            Ok(json!({ "profile": args.name, "budget": budget }))
        }
        "profile_set" => {
            let args: ProfileSetArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let mut profile = profile::load(&args.name)?;
            let edits = ops::ProfileEdits {
                add_skills: args.add_skills,
                rm_skills: args.rm_skills,
                add_mcps: args.add_mcps,
                rm_mcps: args.rm_mcps,
                hard_off: args.hard_off,
                model: args.model,
                window: args.window,
                description: args.description,
                subagents: None,
            };
            let warnings = ops::apply_profile_edits(&mut profile, &edits, &inventory);
            profile::save(&profile)?;
            let report = apply::apply(&profile, &inventory)?;
            ops::remember_profile_model(&profile);
            Ok(json!({
                "profile": profile,
                "warnings": warnings,
                "apply": report,
            }))
        }
        "profile_new" => {
            let args: ProfileNewArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let profile =
                ops::new_profile(&args.name, args.from.as_deref(), &args.preset, &inventory)?;
            let path = profile::save(&profile)?;
            let report = apply::apply(&profile, &inventory)?;
            Ok(json!({
                "profile": profile,
                "path": path,
                "apply": report,
            }))
        }
        "profile_delete" => {
            let args: ProfileNameArgs = parse(args)?;
            let profile = profile::load(&args.name)?;
            apply::remove_agent(&profile)?;
            profile::delete(&args.name)?;
            Ok(json!({ "deleted": args.name }))
        }
        "skill_list" => {
            let _: Value = parse(args)?;
            let skills: Vec<Value> = library::list_skills()
                .into_iter()
                .map(|(id, path)| json!({ "id": id, "path": path }))
                .collect();
            Ok(Value::Array(skills))
        }
        "skill_new" => {
            let args: SkillNewArgs = parse(args)?;
            let skill = library::create_skill(&args.id, &args.description, args.force)?;
            Ok(serde_json::to_value(skill)?)
        }
        "skill_add" => {
            let args: SkillAddArgs = parse(args)?;
            let installed = library::add_skills(&args.source, args.id.as_deref(), args.force)?;
            Ok(serde_json::to_value(installed)?)
        }
        "skill_remove" => {
            let args: SkillRemoveArgs = parse(args)?;
            library::remove_skill(&args.id)?;
            Ok(json!({ "removed": args.id }))
        }
        "mcp_list" => {
            let _: Value = parse(args)?;
            Ok(serde_json::to_value(library::installed_mcp_library())?)
        }
        "mcp_add_local" => {
            let args: McpAddLocalArgs = parse(args)?;
            let config = library::local_config(args.command, args.env, args.cwd)?;
            library::add_mcp(&args.name, config.clone(), args.force)?;
            Ok(json!({ "added": args.name, "config": config }))
        }
        "mcp_add_remote" => {
            let args: McpAddRemoteArgs = parse(args)?;
            let config = library::remote_config(&args.url, args.headers)?;
            library::add_mcp(&args.name, config.clone(), args.force)?;
            Ok(json!({ "added": args.name, "config": config }))
        }
        "mcp_export" => {
            let args: McpExportArgs = parse(args)?;
            let path = library::export_mcp(&args.name, args.enable, args.force)?;
            Ok(json!({
                "name": args.name,
                "path": path,
                "enabled": args.enable,
            }))
        }
        "mcp_remove" => {
            let args: McpRemoveArgs = parse(args)?;
            let removed = library::remove_mcp(&args.name)?;
            Ok(json!({ "name": args.name, "removed": removed }))
        }
        "apply" => {
            let args: ApplyArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let profile = profile::load(&args.name)?;
            let report = apply::apply(&profile, &inventory)?;
            ops::remember_profile_model(&profile);
            Ok(json!({ "profile": args.name, "apply": report }))
        }
        "revert" => {
            let args: NameArgs = parse(args)?;
            let profile = profile::load(&args.name)?;
            apply::remove_agent(&profile)?;
            Ok(json!({ "reverted": args.name }))
        }
        "measure" => {
            let args: MeasureArgs = parse(args)?;
            let inventory = inventory_for(args.cwd.as_deref())?;
            let picked = ops::pick_servers(&inventory, args.all, &args.servers);
            if picked.is_empty() {
                return Ok(json!({ "measurements": [], "message": "nothing to measure" }));
            }
            let (_, fresh) = measure::measure_and_store(&picked, Duration::from_secs(args.timeout));
            let measurements: Vec<Value> = fresh
                .into_iter()
                .map(
                    |(server, measurement)| json!({ "server": server, "measurement": measurement }),
                )
                .collect();
            Ok(json!({ "measurements": measurements }))
        }
        "models_list" => {
            let args: ModelsListArgs = parse(args)?;
            let (models, source) = if args.recent {
                (models::load_recent().models, "recent")
            } else if args.refresh {
                (models::detect().unwrap_or_default(), "detected")
            } else {
                let cache = models::load_cache().models;
                if cache.is_empty() {
                    (models::detect().unwrap_or_default(), "detected")
                } else {
                    (cache, "cache")
                }
            };
            Ok(json!({ "models": models, "source": source }))
        }
        "model_test" => {
            let args: ModelTestArgs = parse(args)?;
            let result = ops::test_model(&args.model)?;
            Ok(serde_json::to_value(result)?)
        }
        _ => Err(ToolError::InvalidParams(format!("unknown tool: {name}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_unique_and_named() {
        let mut names = std::collections::BTreeSet::new();
        for tool in tool_specs() {
            assert!(tool
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'));
            assert!(names.insert(tool.name), "duplicate tool {}", tool.name);
            assert!(!tool.description.is_empty());
        }
        assert!(names.contains("scan"));
        assert!(names.contains("profile_set"));
        assert!(names.contains("mcp_export"));
    }

    #[test]
    fn read_only_tools_are_a_strict_subset() {
        let all = tool_specs();
        let read_only = all.iter().filter(|tool| tool.read_only).count();
        assert!(read_only > 0);
        assert!(read_only < all.len());
        assert!(all
            .iter()
            .filter(|tool| tool.read_only)
            .all(|tool| !tool.destructive));
    }

    #[test]
    fn schemas_are_object_shaped() {
        for tool in tool_specs() {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            let properties = tool.input_schema["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("{} has no properties object", tool.name));
            if let Some(required) = tool.input_schema["required"].as_array() {
                for field in required {
                    let field = field.as_str().expect("required field name");
                    assert!(
                        properties.contains_key(field),
                        "{} requires missing field {field}",
                        tool.name
                    );
                }
            }
        }
    }

    #[test]
    fn rejects_unknown_tools_and_bad_arguments() {
        match call_tool("no_such_tool", json!({})).unwrap_err() {
            ToolError::InvalidParams(message) => assert!(message.contains("unknown tool")),
            error => panic!("unexpected error: {error:?}"),
        }
        match call_tool("profile_show", json!({})).unwrap_err() {
            ToolError::InvalidParams(message) => assert!(message.contains("invalid arguments")),
            error => panic!("unexpected error: {error:?}"),
        }
    }
}
