//! Shared command operations.
//!
//! Typed glue logic shared by the CLI and the GUI (and, later, `ocs serve`
//! and the plugin surfaces). Callers own the presentation: this module
//! returns data and errors, never printed text.

use crate::{apply, models, profile, Inventory, Profile, Server};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::PathBuf;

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
    let found = models::detect().unwrap_or_default();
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

/// Field edits applied by `ocs profile set`.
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
    warnings
}

/// Remember the profile's model as recently used. Returns the updated
/// recent-model list, or `None` when the profile has no model.
pub fn remember_profile_model(p: &Profile) -> Option<Vec<String>> {
    p.model.as_deref().map(models::remember)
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
            description: String::new(),
            path: PathBuf::from("/tmp/skill"),
            source: source.into(),
            tokens: 10,
            autoinvoke: true,
            globally_denied: false,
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
            instruction_files: Vec::new(),
            instruction_tokens: 0,
            roots: Vec::new(),
            config_path: None,
            warnings: Vec::new(),
        }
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
}
