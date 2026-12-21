//! Shared command operations.
//!
//! Typed glue logic shared by the CLI and the GUI (and, later, `ocstudio-cli serve`
//! and the plugin surfaces). Callers own the presentation: this module
//! returns data and errors, never printed text.

use crate::{apply, models, profile, workspace, Inventory, Profile, Server};
use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Parse a single `KEY=VALUE` pair. The key is trimmed; the value is
/// returned verbatim — callers decide whether to trim it (the GUI does).
pub fn parse_kv_pair(line: &str) -> Result<(String, String)> {
    let (k, v) = line
        .split_once('=')
        .with_context(|| format!("expected KEY=VALUE, got '{line}'"))?;
    if k.trim().is_empty() {
        bail!("empty key in '{line}'");
    }
    Ok((k.trim().to_string(), v.to_string()))
}

/// Parse repeatable CLI flags of the form `KEY=VALUE` (e.g. `--header`,
/// `--env`) into a map.
pub fn kv(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for pair in pairs {
        let (k, v) = parse_kv_pair(pair)?;
        out.insert(k, v);
    }
    Ok(out)
}

/// The servers `measure` should probe: disabled ones only when `all`,
/// and only the named ones when `names` is non-empty.
pub fn pick_servers<'a>(inv: &'a Inventory, all: bool, names: &[String]) -> Vec<&'a Server> {
    inv.servers
        .iter()
        .filter(|s| all || !s.disabled)
        .filter(|s| names.is_empty() || names.contains(&s.name))
        .collect()
}

/// Test a model connection with a tiny isolated prompt. Errors when the
/// model string is malformed or the connection fails.
pub fn test_model(model: &str) -> Result<models::TestResult> {
    if !models::valid_model(model) {
        bail!("expected provider/model (for example deepseek/deepseek-flash)");
    }
    let r = models::test_connection(model);
    if r.ok {
        Ok(r)
    } else {
        bail!("connection failed: {}", r.error);
    }
}

/// Detect models via `opencode models`, writing the cache when detection
/// yields anything. Returns the detected list (possibly empty).
pub fn detect_models_cached() -> Vec<String> {
    let mut found = models::detect().unwrap_or_default();
    for reference in crate::providers::configured_model_refs() {
        if !found.contains(&reference) {
            found.push(reference);
        }
    }
    if !found.is_empty() {
        let _ = models::save_cache(&found);
    }
    found
}

/// Build a new profile: clone `from` when given, otherwise start from the
/// `full`/`lean`/`empty` preset, then rename to `name`.
pub fn new_profile(
    name: &str,
    from: Option<&str>,
    preset: &str,
    inv: &Inventory,
) -> Result<Profile> {
    let mut p = match from {
        Some(from) => profile::load(from)?,
        None => match preset {
            "full" => Profile::full(inv),
            "lean" => Profile::lean(inv),
            "empty" => Profile::new(name),
            other => bail!("unknown preset '{other}' (full|lean|empty)"),
        },
    };
    p.name = name.to_string();
    Ok(p)
}

/// Field edits applied by `ocstudio-cli profile set`.
#[derive(Default)]
pub struct ProfileEdits {
    pub add_skills: Vec<String>,
    pub rm_skills: Vec<String>,
    pub add_mcps: Vec<String>,
    pub rm_mcps: Vec<String>,
    pub hard_off: Vec<String>,
    pub model: Option<String>,
    pub window: Option<usize>,
    pub description: Option<String>,
    /// Replace the subagent allowlist. `Some([])` denies every subagent.
    pub subagents: Option<Vec<String>>,
}

/// Apply `edits` to `p`. Returns warning messages for ids that are not
/// present in `inv`; callers decide how to surface them.
pub fn apply_profile_edits(p: &mut Profile, edits: &ProfileEdits, inv: &Inventory) -> Vec<String> {
    let mut warnings = Vec::new();
    for s in &edits.add_skills {
        if !inv.skills.iter().any(|x| x.id == *s) {
            warnings.push(format!("skill '{s}' is not in the inventory"));
        }
        if !p.skills.contains(s) {
            p.skills.push(s.clone());
        }
    }
    p.skills.retain(|s| !edits.rm_skills.contains(s));
    for s in &edits.add_mcps {
        if !inv.servers.iter().any(|x| x.name == *s) {
            warnings.push(format!("MCP server '{s}' is not configured"));
        }
        if !p.servers.contains(s) {
            p.servers.push(s.clone());
        }
    }
    p.servers.retain(|s| !edits.rm_mcps.contains(s));
    for s in &edits.hard_off {
        if !p.hard_off.contains(s) {
            p.hard_off.push(s.clone());
        }
    }
    if let Some(m) = &edits.model {
        p.model = Some(m.clone());
    }
    if let Some(w) = edits.window {
        p.model_context = w;
    }
    if let Some(d) = &edits.description {
        p.description = d.clone();
    }
    if let Some(subagents) = &edits.subagents {
        p.subagents = Some(subagents.clone());
    }
    warnings
}

/// Remember the profile's model as recently used. Returns the updated
/// recent-model list, or `None` when the profile has no model.
pub fn remember_profile_model(p: &Profile) -> Option<Vec<String>> {
    p.model.as_deref().map(models::remember)
}

/// Apply a profile by switching the session to its generated native agent.
/// Removes any previous OC Context Studio overlay/marker first and records the
/// previous agent so `profile unapply` can restore it.
pub fn apply_profile_agent_to_session(
    session_id: &str,
    selected_profile: &Profile,
    inv: &Inventory,
) -> Result<workspace::SessionRef> {
    let current = workspace::get_session(session_id)?;
    let previous = ocstudio_marker(&current.metadata)?;
    let applied_agent = selected_profile.agent_id();
    let previous_agent = match &previous {
        Some(marker) if marker.applied_agent.is_some() => marker
            .previous_agent
            .clone()
            .or_else(|| current.agent.clone()),
        Some(_) => current.agent.clone(),
        None => current.agent.clone(),
    };
    apply::write_agent(selected_profile, inv)?;
    if previous.is_some() {
        clear_profile_from_session(session_id)?;
    }
    workspace::set_session_agent(session_id, &applied_agent)?;
    let updated = workspace::get_session(session_id)?;
    let mut metadata = metadata_object(updated.metadata.clone())?;
    let previous_agent = previous_agent.filter(|agent| agent != &applied_agent);
    metadata.insert(
        "ocstudio".into(),
        profile_marker_value_with_agent(
            selected_profile,
            &[],
            Some(&applied_agent),
            previous_agent.as_deref(),
        )?,
    );
    workspace::patch_session(session_id, None, Some(Value::Object(metadata)))?;
    let updated = workspace::get_session(session_id)?;
    anyhow::ensure!(
        updated.agent.as_deref() == Some(applied_agent.as_str()),
        "OpenCode did not switch the session to the profile agent"
    );
    anyhow::ensure!(
        ocstudio_marker(&updated.metadata)?.is_some_and(|marker| {
            marker.profile == selected_profile.name
                && marker.applied_agent.as_deref() == Some(applied_agent.as_str())
        }),
        "OpenCode did not persist the OC Context Studio session marker"
    );
    Ok(updated)
}

/// Apply a profile's permissions to a live session without replacing foreign rules.
pub fn apply_profile_to_session(
    session_id: &str,
    selected_profile: &Profile,
    inv: &Inventory,
) -> Result<workspace::SessionRef> {
    let current = workspace::get_session(session_id)?;
    let previous = ocstudio_marker(&current.metadata)?;
    let marked_rules = previous
        .as_ref()
        .map(|marker| marker.rules.as_slice())
        .unwrap_or_default();
    let base = remove_marked_rules(&current.permissions, marked_rules);
    let known_servers: Vec<String> = inv
        .servers
        .iter()
        .map(|server| server.name.clone())
        .collect();
    let overlay = selected_profile.overlay_rules(&known_servers);
    validate_overlay(&overlay)?;

    let mut permissions = base;
    permissions.extend(overlay.iter().cloned());
    if current.permissions == permissions
        && previous.as_ref().is_some_and(|marker| {
            marker.profile == selected_profile.name && marker.rules == overlay
        })
    {
        return Ok(current);
    }

    let mut metadata = metadata_object(current.metadata.clone())?;
    metadata.insert(
        "ocstudio".into(),
        profile_marker_value(selected_profile, &overlay)?,
    );
    workspace::patch_session(
        session_id,
        Some(&permissions),
        Some(Value::Object(metadata)),
    )?;

    let updated = workspace::get_session(session_id)?;
    anyhow::ensure!(
        updated.permissions == permissions,
        "OpenCode did not persist the requested session permissions"
    );
    let marker = ocstudio_marker(&updated.metadata)?;
    anyhow::ensure!(
        marker.is_some_and(
            |marker| marker.profile == selected_profile.name && marker.rules == overlay
        ),
        "OpenCode did not persist the OC Context Studio session marker"
    );
    Ok(updated)
}

/// Remove only the rules owned by OC Context Studio and keep foreign metadata.
pub fn clear_profile_from_session(session_id: &str) -> Result<workspace::SessionRef> {
    let current = workspace::get_session(session_id)?;
    let Some(marker) = ocstudio_marker(&current.metadata)? else {
        return Ok(current);
    };
    let permissions = remove_marked_rules(&current.permissions, &marker.rules);
    let mut metadata = metadata_object(current.metadata.clone())?;
    metadata.remove("ocstudio");
    workspace::patch_session(
        session_id,
        Some(&permissions),
        Some(Value::Object(metadata)),
    )?;

    let mut updated = workspace::get_session(session_id)?;
    anyhow::ensure!(
        updated.permissions == permissions,
        "OpenCode did not restore the session's previous permissions"
    );
    anyhow::ensure!(
        ocstudio_marker(&updated.metadata)?.is_none(),
        "OpenCode did not clear the OC Context Studio session marker"
    );
    // A native agent application is undone by restoring the previous agent,
    // but only when the user has not switched the agent in the meantime.
    let restore = marker
        .applied_agent
        .as_deref()
        .is_some_and(|applied| updated.agent.as_deref() == Some(applied));
    if restore {
        if let Some(previous) = marker.previous_agent.as_deref() {
            workspace::set_session_agent(session_id, previous)?;
            updated = workspace::get_session(session_id)?;
            anyhow::ensure!(
                updated.agent.as_deref() == Some(previous),
                "OpenCode did not restore the session's previous agent"
            );
        }
    }
    Ok(updated)
}

#[derive(Debug)]
struct ProfileMarker {
    profile: String,
    rules: Vec<crate::Rule>,
    applied_agent: Option<String>,
    previous_agent: Option<String>,
}

fn profile_marker_value(profile: &Profile, rules: &[crate::Rule]) -> Result<Value> {
    profile_marker_value_with_agent(profile, rules, None, None)
}

fn profile_marker_value_with_agent(
    profile: &Profile,
    rules: &[crate::Rule],
    applied_agent: Option<&str>,
    previous_agent: Option<&str>,
) -> Result<Value> {
    let mut value = json!({
        "profile": profile.name,
        "applied_at": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("read system clock")?
            .as_millis(),
        "rules": rules,
    });
    if let Some(agent) = applied_agent {
        value["applied_agent"] = json!(agent);
    }
    if let Some(agent) = previous_agent {
        value["previous_agent"] = json!(agent);
    }
    Ok(value)
}
fn ocstudio_marker(metadata: &Value) -> Result<Option<ProfileMarker>> {
    let Some(marker) = metadata.get("ocstudio") else {
        return Ok(None);
    };
    let object = marker
        .as_object()
        .context("session metadata.ocstudio marker is not an object")?;
    let profile = object
        .get("profile")
        .and_then(Value::as_str)
        .context("session metadata.ocstudio.profile is missing or invalid")?
        .to_string();
    let rules = object
        .get("rules")
        .cloned()
        .context("session metadata.ocstudio.rules is missing")
        .and_then(|value| serde_json::from_value(value).context("parse OC Context Studio rules"))?;
    let applied_agent = object
        .get("applied_agent")
        .and_then(Value::as_str)
        .map(str::to_string);
    let previous_agent = object
        .get("previous_agent")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Some(ProfileMarker {
        profile,
        rules,
        applied_agent,
        previous_agent,
    }))
}

fn metadata_object(metadata: Value) -> Result<Map<String, Value>> {
    match metadata {
        Value::Object(object) => Ok(object),
        Value::Null => Ok(Map::new()),
        _ => bail!("session metadata is not an object; refusing to overwrite it"),
    }
}

fn remove_marked_rules(existing: &[crate::Rule], marked: &[crate::Rule]) -> Vec<crate::Rule> {
    let mut to_remove = marked.to_vec();
    let mut kept = Vec::with_capacity(existing.len());
    for rule in existing {
        if let Some(index) = to_remove.iter().position(|candidate| candidate == rule) {
            to_remove.remove(index);
        } else {
            kept.push(rule.clone());
        }
    }
    kept
}

fn validate_overlay(rules: &[crate::Rule]) -> Result<()> {
    if rules
        .iter()
        .any(|rule| !matches!(rule.effect.as_str(), "allow" | "deny" | "ask"))
    {
        bail!("profile overlay contains an unsupported permission effect");
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Resume,
    New,
    Fork,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileMode {
    None,
    /// Apply the profile by selecting its generated native agent.
    Agent,
    /// Experimental: apply the profile as session permissions while keeping
    /// the current agent (preserves plan/build on an existing session).
    Overlay,
    Strict,
}

pub struct LaunchPlan<'a> {
    pub target: apply::LaunchTarget,
    pub project: &'a workspace::ProjectRef,
    pub session: Option<&'a workspace::SessionRef>,
    pub directory: PathBuf,
    pub profile: Option<&'a Profile>,
    pub profile_mode: ProfileMode,
    pub mode: LaunchMode,
    pub args: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    OpenedSession(String),
    CreatedSession(String),
    StrictLaunched(String),
}

/// Resolve, prepare and open a project/session launch from the shared CLI and GUI flow.
pub fn execute_launch(plan: &LaunchPlan<'_>, inv: &Inventory) -> Result<LaunchOutcome> {
    anyhow::ensure!(
        plan.directory.is_dir(),
        "project/session directory does not exist: {}",
        plan.directory.display()
    );
    match plan.profile_mode {
        ProfileMode::None => anyhow::ensure!(plan.profile.is_none(), "select a profile mode"),
        ProfileMode::Agent | ProfileMode::Overlay => {
            anyhow::ensure!(plan.profile.is_some(), "the profile mode needs a profile")
        }
        ProfileMode::Strict => {
            anyhow::ensure!(plan.profile.is_some(), "strict mode needs a profile");
            anyhow::ensure!(
                plan.mode == LaunchMode::New && plan.session.is_none(),
                "strict mode is only supported when creating a new session"
            );
            anyhow::ensure!(
                plan.target == apply::LaunchTarget::OpenCode,
                "strict mode is available only in a terminal"
            );
            let profile = plan.profile.context("strict mode needs a profile")?;
            let terminal =
                apply::launch_in_terminal(profile, inv, plan.args, Some(&plan.directory))?;
            return Ok(LaunchOutcome::StrictLaunched(terminal));
        }
    }

    let (session_id, created) = match plan.mode {
        LaunchMode::Resume => {
            let session = plan.session.context("resume requires a session")?;
            anyhow::ensure!(
                session.project_id == plan.project.id,
                "selected session does not belong to the selected project"
            );
            match plan.profile_mode {
                ProfileMode::Agent => {
                    apply_profile_agent_to_session(
                        &session.id,
                        plan.profile.context("agent mode needs a profile")?,
                        inv,
                    )?;
                }
                ProfileMode::Overlay => {
                    apply_profile_to_session(
                        &session.id,
                        plan.profile.context("overlay mode needs a profile")?,
                        inv,
                    )?;
                }
                ProfileMode::None | ProfileMode::Strict => {}
            }
            (session.id.clone(), false)
        }
        LaunchMode::New => {
            anyhow::ensure!(
                plan.session.is_none(),
                "new session cannot have a parent session"
            );
            let profile = plan.profile;
            let mut agent = None;
            let mut model = None;
            let title;
            if let Some(profile) = profile {
                apply::write_agent(profile, inv)?;
                agent = Some(profile.agent_id());
                model = profile.model.as_deref();
                // New sessions use the native agent only; the permission
                // overlay exists for existing sessions that must keep their
                // current agent (e.g. plan/build).
                title = format!("{} (profile)", profile.name);
            } else {
                title = "New session".to_string();
            }
            let permissions = Vec::new();
            let metadata = Value::Object(Map::new());
            let session = workspace::create_session(
                &plan.directory,
                agent.as_deref(),
                model,
                &permissions,
                metadata,
                Some(&title),
            )?;
            (session.id, true)
        }
        LaunchMode::Fork => {
            let parent = plan.session.context("fork requires a parent session")?;
            anyhow::ensure!(
                parent.project_id == plan.project.id,
                "selected session does not belong to the selected project"
            );
            let fork = workspace::fork_session(&parent.id)?;
            match plan.profile_mode {
                ProfileMode::Agent => {
                    apply_profile_agent_to_session(
                        &fork.id,
                        plan.profile.context("agent mode needs a profile")?,
                        inv,
                    )?;
                }
                ProfileMode::Overlay => {
                    apply_profile_to_session(
                        &fork.id,
                        plan.profile.context("overlay mode needs a profile")?,
                        inv,
                    )?;
                }
                ProfileMode::None | ProfileMode::Strict => {}
            }
            (fork.id, true)
        }
    };

    if plan.profile_mode == ProfileMode::Strict {
        let profile = plan.profile.context("strict mode needs a profile")?;
        let mut args = vec!["--session".to_string(), session_id.clone()];
        args.extend_from_slice(plan.args);
        apply::launch_in_terminal(profile, inv, &args, Some(&plan.directory))?;
    } else {
        match plan.target {
            apply::LaunchTarget::OpenCode => {
                apply::launch_session_in_terminal(&session_id, &plan.directory, plan.args)?;
            }
            apply::LaunchTarget::OpenCodeDesktop => {
                apply::open_session_in_desktop(&session_id)?;
            }
        }
    }

    Ok(if created {
        LaunchOutcome::CreatedSession(session_id)
    } else {
        LaunchOutcome::OpenedSession(session_id)
    })
}
/// Effective launch directory: an explicit override wins over the
/// profile's persisted `launch_cwd`.
pub fn effective_launch_cwd(p: &Profile, directory: Option<&str>) -> Result<Option<PathBuf>> {
    match directory {
        Some(d) => Ok(Some(apply::resolve_dir(d)?)),
        None => apply::resolve_launch_cwd(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Skill;

    fn skill(id: &str, source: &str) -> Skill {
        Skill {
            id: id.into(),
            name: id.into(),
            description: "test skill".into(),
            path: PathBuf::from("/tmp/skill"),
            source: source.into(),
            tokens: 10,
            autoinvoke: true,
            globally_denied: false,
            policy_denied: false,
            shadowed: 0,
        }
    }

    fn server(name: &str, disabled: bool) -> Server {
        Server {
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

    fn inv(skills: Vec<Skill>, servers: Vec<Server>) -> Inventory {
        Inventory {
            skills,
            servers,
            providers: Vec::new(),
            policies: Vec::new(),
            native_tools: Vec::new(),
            native_models: Vec::new(),
            instruction_files: Vec::new(),
            instruction_tokens: 0,
            roots: Vec::new(),
            config_path: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn overlay_subtraction_preserves_foreign_duplicate_rules() {
        let studio_rule = crate::Rule::new("skill", "*", "deny");
        let foreign_rule = crate::Rule::new("tool_a", "*", "ask");
        let existing = vec![
            foreign_rule.clone(),
            studio_rule.clone(),
            studio_rule.clone(),
            foreign_rule.clone(),
        ];
        let remaining = remove_marked_rules(&existing, std::slice::from_ref(&studio_rule));
        assert_eq!(
            remaining,
            vec![foreign_rule.clone(), studio_rule, foreign_rule]
        );
    }

    #[test]
    fn profile_marker_and_metadata_preserve_foreign_values() {
        let metadata = json!({
            "other-client": { "keep": true },
            "ocstudio": {
                "profile": "lean",
                "rules": [{ "action": "skill", "resource": "*", "effect": "deny" }]
            }
        });
        let marker = ocstudio_marker(&metadata).unwrap().unwrap();
        assert_eq!(marker.profile, "lean");
        assert_eq!(marker.rules, vec![crate::Rule::new("skill", "*", "deny")]);
        assert!(marker.applied_agent.is_none());
        assert!(marker.previous_agent.is_none());

        let mut object = metadata_object(metadata).unwrap();
        object.remove("ocstudio");
        assert_eq!(object["other-client"]["keep"], true);
        assert!(metadata_object(Value::String("foreign".into())).is_err());
    }

    #[test]
    fn profile_marker_reads_and_writes_agent_fields() {
        let metadata = json!({
            "ocstudio": {
                "profile": "demo",
                "rules": [],
                "applied_agent": "ocstudio-demo",
                "previous_agent": "build"
            }
        });
        let marker = ocstudio_marker(&metadata).unwrap().unwrap();
        assert_eq!(marker.profile, "demo");
        assert!(marker.rules.is_empty());
        assert_eq!(marker.applied_agent.as_deref(), Some("ocstudio-demo"));
        assert_eq!(marker.previous_agent.as_deref(), Some("build"));

        let profile = Profile::new("demo");
        let value =
            profile_marker_value_with_agent(&profile, &[], Some("ocstudio-demo"), Some("build"))
                .unwrap();
        assert_eq!(value["applied_agent"], "ocstudio-demo");
        assert_eq!(value["previous_agent"], "build");
        let plain = profile_marker_value(&profile, &[]).unwrap();
        assert!(plain.get("applied_agent").is_none());
        assert!(plain.get("previous_agent").is_none());
    }
    #[test]
    fn kv_pair_trims_key_and_keeps_value_verbatim() {
        assert_eq!(
            parse_kv_pair("A=B").unwrap(),
            ("A".to_string(), "B".to_string())
        );
        // Everything after the first '=' belongs to the value.
        assert_eq!(
            parse_kv_pair("A=B=C").unwrap(),
            ("A".to_string(), "B=C".to_string())
        );
        // The key is trimmed; the value is returned verbatim.
        assert_eq!(
            parse_kv_pair("  A  = v ").unwrap(),
            ("A".to_string(), " v ".to_string())
        );
    }

    #[test]
    fn kv_pair_errors() {
        let e = parse_kv_pair("noequals").unwrap_err();
        assert!(e.to_string().contains("expected KEY=VALUE"));
        let e = parse_kv_pair("   =v").unwrap_err();
        assert!(e.to_string().contains("empty key"));
    }

    #[test]
    fn kv_collects_pairs() {
        let pairs = vec!["A=1".to_string(), " B =2".to_string()];
        let m = kv(&pairs).unwrap();
        assert_eq!(m.get("A").map(String::as_str), Some("1"));
        assert_eq!(m.get("B").map(String::as_str), Some("2"));
        assert!(kv(&["bad".to_string()]).is_err());
    }

    #[test]
    fn pick_servers_respects_all_and_names() {
        let i = inv(
            Vec::new(),
            vec![
                server("on", false),
                server("off", true),
                server("other", false),
            ],
        );
        let names = |vs: Vec<&Server>| vs.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(pick_servers(&i, false, &[])), vec!["on", "other"]);
        assert_eq!(
            names(pick_servers(&i, true, &[])),
            vec!["on", "off", "other"]
        );
        assert_eq!(names(pick_servers(&i, false, &["on".into()])), vec!["on"]);
        // A named but disabled server is only picked with all = true.
        assert!(pick_servers(&i, false, &["off".into()]).is_empty());
        assert_eq!(pick_servers(&i, true, &["off".into()]).len(), 1);
    }

    #[test]
    fn profile_edits_apply_in_order_and_warn() {
        let i = inv(
            vec![skill("alpha", "opencode"), skill("beta", "opencode")],
            vec![server("srv", false)],
        );
        let mut p = Profile::new("t");
        let edits = ProfileEdits {
            add_skills: vec!["alpha".into(), "gamma".into()],
            rm_skills: vec!["alpha".into()],
            add_mcps: vec!["srv".into(), "ghost".into()],
            rm_mcps: Vec::new(),
            hard_off: vec!["srv".into(), "srv".into()],
            model: Some("acme/x".into()),
            window: Some(64_000),
            description: Some("d".into()),
            subagents: None,
        };
        let warnings = apply_profile_edits(&mut p, &edits, &i);
        assert_eq!(
            warnings,
            vec![
                "skill 'gamma' is not in the inventory",
                "MCP server 'ghost' is not configured",
            ]
        );
        // alpha was added, then removed by --rm-skill; gamma stays.
        assert!(!p.skills.contains(&"alpha".to_string()));
        assert!(p.skills.contains(&"gamma".to_string()));
        assert!(p.servers.contains(&"srv".to_string()));
        // Unknown ids are warned about but still added (preserves CLI behavior).
        assert!(p.servers.contains(&"ghost".to_string()));
        // hard-off entries are deduplicated.
        assert_eq!(p.hard_off, vec!["srv".to_string()]);
        assert_eq!(p.model.as_deref(), Some("acme/x"));
        assert_eq!(p.model_context, 64_000);
        assert_eq!(p.description, "d");
    }

    #[test]
    fn new_profile_renames_and_validates_preset() {
        let i = inv(vec![skill("alpha", "opencode")], vec![server("srv", false)]);
        let p = new_profile("renamed", None, "empty", &i).unwrap();
        assert_eq!(p.name, "renamed");
        assert!(p.skills.is_empty());

        let p = new_profile("renamed", None, "full", &i).unwrap();
        assert_eq!(p.name, "renamed");
        assert!(p.skills.contains(&"alpha".to_string()));
        assert!(p.servers.contains(&"srv".to_string()));

        let p = new_profile("renamed", None, "lean", &i).unwrap();
        assert_eq!(p.name, "renamed");
        assert_eq!(p.model_context, 32_000);
        assert!(p.hard_off.contains(&"srv".to_string()));

        let e = new_profile("renamed", None, "bogus", &i).unwrap_err();
        assert!(e.to_string().contains("unknown preset 'bogus'"));
    }

    #[test]
    fn remember_profile_model_is_none_without_model() {
        let p = Profile::new("t");
        assert!(remember_profile_model(&p).is_none());
    }

    #[test]
    fn effective_launch_cwd_override_wins() {
        let mut p = Profile::new("t");
        // No persisted cwd.
        assert_eq!(effective_launch_cwd(&p, None).unwrap(), None);
        // A blank persisted cwd is ignored.
        p.launch_cwd = Some("   ".into());
        assert_eq!(effective_launch_cwd(&p, None).unwrap(), None);
        // The override wins over a persisted path that does not exist.
        p.launch_cwd = Some("definitely-not-here".into());
        let here = std::env::current_dir().unwrap();
        let here_str = here.to_str().unwrap().to_string();
        assert_eq!(
            effective_launch_cwd(&p, Some(&here_str)).unwrap(),
            Some(here.clone())
        );
        // A nonexistent override is an error.
        assert!(effective_launch_cwd(&p, Some("definitely-not-here")).is_err());
        // A persisted absolute directory is resolved.
        p.launch_cwd = Some(here_str);
        assert_eq!(effective_launch_cwd(&p, None).unwrap(), Some(here));
    }

    #[test]
    fn strict_launch_rejects_desktop_before_starting_any_process() {
        let inventory = inv(Vec::new(), Vec::new());
        let profile = Profile::new("strict");
        let project = workspace::ProjectRef {
            id: "project".into(),
            canonical: PathBuf::from("/tmp"),
            ..workspace::ProjectRef::default()
        };
        let args = Vec::new();
        let plan = LaunchPlan {
            target: apply::LaunchTarget::OpenCodeDesktop,
            project: &project,
            session: None,
            directory: PathBuf::from("/tmp"),
            profile: Some(&profile),
            profile_mode: ProfileMode::Strict,
            mode: LaunchMode::New,
            args: &args,
        };
        let error = execute_launch(&plan, &inventory).unwrap_err();
        assert!(error.to_string().contains("only in a terminal"));
    }
}
