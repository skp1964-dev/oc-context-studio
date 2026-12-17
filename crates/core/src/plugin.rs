//! Plugin registration and maintenance.
//!
//! The plugin surfaces are thin JS packages that shell out to `ocstudio-cli`; this
//! module owns registering them with the host (OpenCode's `plugins` array in
//! the global config, and the Desktop plugin directory) plus the state file that
//! records what this tool wrote, so unregister stays scoped and idempotent.
//!
//! The state file lives at `~/.config/ocstudio/plugin-state.json` (invariant 6:
//! new fields use `serde(default)`, never a migration).

use crate::config_edit;
use crate::inventory::{home, studio_root};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Version of the `plugin-handshake` JSON contract.
pub const PLUGIN_CONTRACT_VERSION: u32 = 1;
/// Minimum OpenCode Desktop plugin contract this plugin targets.
pub const DESKTOP_CONTRACT_MIN: &str = "1.14";
/// Legacy constant name retained for Rust API compatibility.
pub const RUNE_CONTRACT_MIN: &str = DESKTOP_CONTRACT_MIN;

fn default_state_version() -> u32 {
    PLUGIN_CONTRACT_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OpenCodeRegistration {
    #[serde(default)]
    pub registered: bool,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    /// Absolute path of the config file this tool wrote the entry into.
    #[serde(default)]
    pub config: Option<String>,
    #[serde(default)]
    pub ocs_bin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DesktopRegistration {
    #[serde(default)]
    pub registered: bool,
    #[serde(default)]
    pub dir: Option<String>,
    #[serde(default)]
    pub contract_min: Option<String>,
}

/// Legacy Rust type alias retained for existing plugin-state integrations.
pub type RuneRegistration = DesktopRegistration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginState {
    #[serde(default = "default_state_version")]
    pub version: u32,
    #[serde(default)]
    pub ocs_bin: Option<String>,
    #[serde(default)]
    pub opencode: OpenCodeRegistration,
    #[serde(default)]
    pub rune: DesktopRegistration,
}

impl Default for PluginState {
    fn default() -> Self {
        Self {
            version: PLUGIN_CONTRACT_VERSION,
            ocs_bin: None,
            opencode: OpenCodeRegistration::default(),
            rune: DesktopRegistration::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginEntry {
    pub spec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    pub ours: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginStatus {
    pub ocs_bin: String,
    pub opencode: OpenCodeStatus,
    pub rune: DesktopStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenCodeStatus {
    pub registered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    pub entries: Vec<PluginEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopStatus {
    pub registered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_min: Option<String>,
    pub present: bool,
}

/// Legacy Rust type alias retained for status consumers.
pub type RuneStatus = DesktopStatus;

#[derive(Debug, Clone, Serialize)]
pub struct Handshake {
    pub version: u32,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpencodeResult {
    pub package: String,
    pub scope: String,
    pub config: PathBuf,
    pub ocs_bin: String,
    pub dry_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopResult {
    pub dir: PathBuf,
    pub source: PathBuf,
    pub contract_min: String,
}

/// Legacy Rust type alias retained for registration callers.
pub type RuneResult = DesktopResult;

#[derive(Debug, Clone, Serialize)]
pub struct DoctorFinding {
    pub level: String,
    pub message: String,
}

pub fn plugin_state_path() -> PathBuf {
    studio_root().join("plugin-state.json")
}

pub fn load_state() -> PluginState {
    match fs::read_to_string(plugin_state_path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => PluginState::default(),
    }
}

pub fn save_state(state: &PluginState) -> Result<()> {
    let p = plugin_state_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&p, serde_json::to_string_pretty(state)?)?;
    Ok(())
}

/// Resolve the CLI binary path, preferring `OCSTUDIO_CLI_BIN` over legacy `OCSTUDIO_BIN`.
pub fn resolve_cli_bin() -> PathBuf {
    if let Some(bin) = std::env::var_os("OCSTUDIO_CLI_BIN") {
        return PathBuf::from(bin);
    }
    if let Some(bin) = std::env::var_os("OCSTUDIO_BIN") {
        return PathBuf::from(bin);
    }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ocstudio-cli"))
}

/// Legacy Rust API retained for existing plugin integrations.
pub fn resolve_ocs() -> PathBuf {
    resolve_cli_bin()
}

/// The real global OpenCode config directory (not the `OPENCODE_CONFIG_DIR`
/// override), matching invariant 10.
pub fn real_opencode_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| home().join(".config"))
        .join("opencode")
}

/// Locate an installed plugin folder (`opencode`, `desktop`, or legacy `rune`).
pub fn resolve_plugin(kind: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OCSTUDIO_PLUGINS") {
        let p = PathBuf::from(dir).join(kind);
        if p.is_dir() {
            return Some(p);
        }
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    for root in [
        home().join(".local/share/ocstudio/plugins"),
        PathBuf::from("/usr/share/ocstudio/plugins"),
        cwd.join("plugins"),
    ] {
        let p = root.join(kind);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn existing_config(dir: &Path) -> PathBuf {
    let jsonc = dir.join("opencode.jsonc");
    if jsonc.is_file() {
        return jsonc;
    }
    let json = dir.join("opencode.json");
    if json.is_file() {
        return json;
    }
    jsonc
}

fn target_config(scope: &str, config: Option<&Path>, cwd: &Path) -> Result<(PathBuf, PathBuf)> {
    if let Some(c) = config {
        let c = c.to_path_buf();
        let dir = c
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.to_path_buf());
        return Ok((dir, c));
    }
    match scope {
        "project" => Ok((cwd.to_path_buf(), cwd.join("opencode.jsonc"))),
        _ => {
            let dir = real_opencode_config_dir();
            Ok((dir.clone(), existing_config(&dir)))
        }
    }
}

/// Parse the `plugins` array of a JSONC document into entries.
fn plugins_entries(text: &str) -> Vec<PluginEntry> {
    let Ok(root) = json5::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(arr) = root.get("plugins").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .map(|v| match v {
            Value::String(s) => PluginEntry {
                spec: s.clone(),
                options: None,
                ours: false,
            },
            Value::Object(o) => PluginEntry {
                spec: o
                    .get("package")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                options: o.get("options").cloned(),
                ours: false,
            },
            _ => PluginEntry {
                spec: String::new(),
                options: None,
                ours: false,
            },
        })
        .collect()
}

pub fn status() -> Result<PluginStatus> {
    let state = load_state();
    let ocs_bin = resolve_cli_bin().to_string_lossy().to_string();
    let package = state.opencode.package.clone();

    let config_path = match state.opencode.config.as_deref() {
        Some(p) => PathBuf::from(p),
        None => existing_config(&real_opencode_config_dir()),
    };
    let text = fs::read_to_string(&config_path).unwrap_or_default();
    let mut entries = plugins_entries(&text);
    if let Some(pkg) = package.as_deref() {
        for e in &mut entries {
            e.ours = e.spec == pkg;
        }
    }

    let desktop_dir = state.rune.dir.clone();
    let desktop_present = desktop_dir
        .as_deref()
        .map(|d| Path::new(d).is_dir())
        .unwrap_or(false);

    Ok(PluginStatus {
        ocs_bin,
        opencode: OpenCodeStatus {
            registered: state.opencode.registered,
            scope: state.opencode.scope.clone(),
            package,
            config: Some(config_path.to_string_lossy().to_string()),
            entries,
        },
        rune: DesktopStatus {
            registered: state.rune.registered,
            dir: desktop_dir,
            contract_min: state.rune.contract_min.clone(),
            present: desktop_present,
        },
    })
}

/// Arguments for `register_opencode`.
pub struct OpencodeArgs {
    pub scope: String,
    pub package: Option<String>,
    pub config: Option<PathBuf>,
    pub force: bool,
    pub dry_run: bool,
}

pub fn register_opencode(args: &OpencodeArgs) -> Result<OpencodeResult> {
    let package = match &args.package {
        Some(p) => p.clone(),
        None => resolve_plugin("opencode")
            .map(|p| p.to_string_lossy().to_string())
            .context("could not resolve the OpenCode plugin package; pass --package")?,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (dir, path) = target_config(&args.scope, args.config.as_deref(), &cwd)?;
    let ocs_bin = resolve_cli_bin().to_string_lossy().to_string();

    let entry = serde_json::to_string(&json!({
        "package": package,
        "options": { "ocsBin": ocs_bin },
    }))?;

    let original = fs::read_to_string(&path).unwrap_or_else(|_| "{}\n".to_string());
    let updated = config_edit::upsert_plugin(&original, &entry, &package, args.force)?;

    json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
    if !plugins_entries(&updated).iter().any(|e| e.spec == package) {
        bail!("inserted plugin could not be verified");
    }

    let mut result = OpencodeResult {
        package: package.clone(),
        scope: args.scope.clone(),
        config: path.clone(),
        ocs_bin: ocs_bin.clone(),
        dry_run: args.dry_run,
        preview: None,
    };

    if args.dry_run {
        result.preview = Some(updated);
        return Ok(result);
    }

    config_edit::write_config_atomic(&dir, &path, &updated, "register-plugin")?;

    let mut state = load_state();
    state.ocs_bin = Some(ocs_bin);
    state.opencode.registered = true;
    state.opencode.scope = Some(args.scope.clone());
    state.opencode.package = Some(package);
    state.opencode.config = Some(path.to_string_lossy().to_string());
    state.opencode.ocs_bin = Some(result.ocs_bin.clone());
    save_state(&state)?;

    Ok(result)
}

pub fn unregister_opencode(config: Option<PathBuf>) -> Result<bool> {
    let mut state = load_state();
    if !state.opencode.registered {
        return Ok(false);
    }
    let package = state
        .opencode
        .package
        .clone()
        .context("state records no OpenCode plugin package")?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let scope = state
        .opencode
        .scope
        .clone()
        .unwrap_or_else(|| "global".into());
    let (dir, path) = target_config(&scope, config.as_deref(), &cwd)?;

    let original = fs::read_to_string(&path).unwrap_or_else(|_| "{}\n".to_string());
    let (updated, removed) = config_edit::remove_plugin(&original, &package)?;
    if removed {
        json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
        config_edit::write_config_atomic(&dir, &path, &updated, "unregister-plugin")?;
    }

    state.opencode = OpenCodeRegistration::default();
    save_state(&state)?;
    Ok(removed)
}

fn parse_desktop_contract(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).context("read plugin.toml")?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("contract") {
            let rest = rest.trim_start();
            let rest = rest.strip_prefix('=').map(str::trim).unwrap_or(rest);
            let rest = rest.trim_matches('"').trim();
            if !rest.is_empty() {
                return Ok(rest.to_string());
            }
        }
    }
    Ok(DESKTOP_CONTRACT_MIN.to_string())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    if dst.exists() {
        fs::remove_dir_all(dst)?;
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src).context("read plugin source dir")? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub fn register_desktop(source: Option<PathBuf>, target: Option<PathBuf>) -> Result<DesktopResult> {
    let source = match source {
        Some(p) => p,
        None => resolve_plugin("desktop")
            .or_else(|| resolve_plugin("rune"))
            .context("could not resolve the Desktop plugin dir; pass --dir")?,
    };
    let plugin_toml = source.join("plugin.toml");
    if !plugin_toml.is_file() {
        bail!("{} is missing plugin.toml", source.display());
    }
    let contract_min = parse_desktop_contract(&plugin_toml)?;
    let legacy_target = studio_root().join("runtime/rune-plugins/ocstudio");
    let legacy_target_text = legacy_target.to_string_lossy().into_owned();
    let keep_legacy_target = load_state().rune.dir.as_deref() == Some(legacy_target_text.as_str());
    let target = target.unwrap_or_else(|| {
        if keep_legacy_target {
            legacy_target
        } else {
            studio_root().join("runtime/desktop-plugins/ocstudio")
        }
    });
    copy_dir(&source, &target)?;

    // Write the resolved ocstudio-cli binary path for init.js to pick up via
    // `require("./config.js")`.
    let ocs_bin = resolve_cli_bin().to_string_lossy().to_string();
    fs::write(
        target.join("config.js"),
        format!(
            "module.exports = {{ ocsBin: {} }};\n",
            serde_json::to_string(&ocs_bin)?
        ),
    )?;

    let mut state = load_state();
    state.rune.registered = true;
    state.rune.dir = Some(target.to_string_lossy().to_string());
    state.rune.contract_min = Some(contract_min.clone());
    save_state(&state)?;

    Ok(DesktopResult {
        dir: target,
        source,
        contract_min,
    })
}

/// Legacy registration function retained for existing Rust callers.
pub fn register_rune(source: Option<PathBuf>, target: Option<PathBuf>) -> Result<RuneResult> {
    register_desktop(source, target)
}

pub fn unregister_desktop() -> Result<bool> {
    let mut state = load_state();
    if !state.rune.registered {
        return Ok(false);
    }
    let removed = match state.rune.dir.as_deref() {
        Some(d) if Path::new(d).is_dir() => {
            fs::remove_dir_all(d)?;
            true
        }
        _ => false,
    };
    state.rune = DesktopRegistration::default();
    save_state(&state)?;
    Ok(removed)
}

/// Legacy unregistration function retained for existing Rust callers.
pub fn unregister_rune() -> Result<bool> {
    unregister_desktop()
}

pub fn doctor() -> Vec<DoctorFinding> {
    let mut out = Vec::new();
    let state = load_state();

    let cli_bin = resolve_cli_bin();
    if cli_bin.is_file() {
        out.push(DoctorFinding {
            level: "info".into(),
            message: format!("ocstudio-cli binary: {}", cli_bin.display()),
        });
    } else {
        out.push(DoctorFinding {
            level: "error".into(),
            message: format!("ocstudio-cli binary not found at {}", cli_bin.display()),
        });
    }

    if state.opencode.registered {
        let package = state.opencode.package.clone();
        let config = state.opencode.config.clone().unwrap_or_default();
        let text = fs::read_to_string(&config).unwrap_or_default();
        let present = package
            .as_deref()
            .map(|p| plugins_entries(&text).iter().any(|e| e.spec == p))
            .unwrap_or(false);
        if present {
            out.push(DoctorFinding {
                level: "info".into(),
                message: "OpenCode plugin entry present in the config".into(),
            });
        } else {
            out.push(DoctorFinding {
                level: "warn".into(),
                message: "OpenCode plugin is marked registered but its entry is missing".into(),
            });
        }
    } else {
        out.push(DoctorFinding {
            level: "info".into(),
            message: "OpenCode plugin not registered".into(),
        });
    }

    if state.rune.registered {
        let dir = state.rune.dir.clone().unwrap_or_default();
        if Path::new(&dir).join("plugin.toml").is_file() {
            out.push(DoctorFinding {
                level: "info".into(),
                message: format!("Desktop plugin present at {dir}"),
            });
        } else {
            out.push(DoctorFinding {
                level: "warn".into(),
                message: format!("Desktop plugin dir is missing plugin.toml: {dir}"),
            });
        }
    } else {
        out.push(DoctorFinding {
            level: "info".into(),
            message: "Desktop plugin not registered".into(),
        });
    }

    out
}

pub fn handshake() -> Handshake {
    Handshake {
        version: PLUGIN_CONTRACT_VERSION,
        commands: vec![
            "status".into(),
            "register-opencode".into(),
            "unregister-opencode".into(),
            "register-desktop".into(),
            "unregister-desktop".into(),
            // Legacy command aliases remain accepted.
            "register-rune".into(),
            "unregister-rune".into(),
            "doctor".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_with_defaults() {
        let s = PluginState::default();
        let text = serde_json::to_string(&s).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(value.get("rune").is_some());
        assert!(value.get("desktop").is_none());
        let back: PluginState = serde_json::from_str(&text).unwrap();
        assert_eq!(back.version, 1);
        assert!(!back.opencode.registered);
        assert!(!back.rune.registered);
    }

    #[test]
    fn state_tolerates_unknown_fields() {
        let text = r#"{"version":1,"opencode":{"registered":true,"package":"/p"},"rune":{"registered":true,"dir":"/old/plugin"},"future":123}"#;
        let back: PluginState = serde_json::from_str(text).unwrap();
        assert!(back.opencode.registered);
        assert_eq!(back.opencode.package.as_deref(), Some("/p"));
        assert!(back.rune.registered);
        assert_eq!(back.rune.dir.as_deref(), Some("/old/plugin"));
    }

    #[test]
    fn contract_parse_handles_forms() {
        let dir = std::env::temp_dir().join("ocstudio-contract-test");
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("plugin.toml");
        fs::write(&p, "id = \"ocstudio\"\ncontract = \"1.14\"\n").unwrap();
        assert_eq!(parse_desktop_contract(&p).unwrap(), "1.14");
        fs::write(&p, "contract=1.15\n").unwrap();
        assert_eq!(parse_desktop_contract(&p).unwrap(), "1.15");
        fs::write(&p, "id = \"x\"\n").unwrap();
        assert_eq!(parse_desktop_contract(&p).unwrap(), DESKTOP_CONTRACT_MIN);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plugins_entries_handles_string_and_object_forms() {
        let text = r#"{"plugins": ["/p/one", {"package": "/p/two", "options": {"a": 1}}]}"#;
        let entries = plugins_entries(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].spec, "/p/one");
        assert_eq!(entries[1].spec, "/p/two");
        assert!(entries[1].options.is_some());
    }
}
