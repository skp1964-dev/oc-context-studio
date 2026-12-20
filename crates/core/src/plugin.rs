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
/// OpenCode Desktop GUI contract this plugin targets (the `./gui-experimental`
/// part shipped in the same package).
pub const DESKTOP_CONTRACT_MIN: &str = "1.22";
/// Legacy constant name retained for Rust API compatibility.
pub const RUNE_CONTRACT_MIN: &str = DESKTOP_CONTRACT_MIN;
/// The single official plugin package (server + RPC + Desktop GUI parts).
pub const PLUGIN_PACKAGE_NAME: &str = "ocstudio-plugin";
/// Directory name of the consolidated package under a plugin root.
pub const PLUGIN_DIR_NAME: &str = "ocstudio";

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

/// Resolve the consolidated plugin package (server + RPC + GUI parts).
pub fn resolve_plugin_package() -> Option<PathBuf> {
    for kind in [PLUGIN_DIR_NAME, "opencode"] {
        if let Some(dir) = resolve_plugin(kind) {
            return Some(dir);
        }
    }
    None
}

/// Resolve a config entry spec to a local package directory, when it names one.
fn local_package_dir(spec: &str, config_path: &Path) -> Option<PathBuf> {
    let raw = spec.strip_prefix("file://").unwrap_or(spec);
    let path = Path::new(raw);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else if raw.starts_with("./") || raw.starts_with("../") {
        config_path.parent()?.join(raw)
    } else {
        return None;
    };
    resolved.is_dir().then_some(resolved)
}

/// Whether a `plugins` entry is the OC Context Studio package (npm name,
/// package directory, or a legacy local plugin folder).
fn entry_is_ours(spec: &str, config_path: &Path) -> bool {
    if spec == PLUGIN_PACKAGE_NAME
        || spec.starts_with(&format!("{PLUGIN_PACKAGE_NAME}@"))
        || spec == PLUGIN_DIR_NAME
    {
        return true;
    }
    let Some(dir) = local_package_dir(spec, config_path) else {
        return false;
    };
    if let Ok(text) = fs::read_to_string(dir.join("package.json")) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if value.get("name").and_then(Value::as_str) == Some(PLUGIN_PACKAGE_NAME) {
                return true;
            }
        }
    }
    dir.file_name().and_then(|n| n.to_str()) == Some(PLUGIN_DIR_NAME)
        || is_legacy_desktop_plugin(&dir)
}

/// The separate Desktop folder written by earlier versions (now deprecated;
/// the GUI part ships inside the package).
fn is_legacy_desktop_plugin(dir: &Path) -> bool {
    if dir.file_name().and_then(|n| n.to_str()) != Some("desktop")
        || !dir.join("plugin.toml").is_file()
    {
        return false;
    }
    fs::read_to_string(dir.join("init.js"))
        .map(|text| text.contains("OC Context Studio"))
        .unwrap_or(false)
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

/// Parse entries and mark the ones that reference OC Context Studio, resolving
/// relative paths against the config file that contains them.
fn plugins_entries_at(text: &str, config_path: &Path) -> Vec<PluginEntry> {
    let mut entries = plugins_entries(text);
    for entry in &mut entries {
        entry.ours = entry_is_ours(&entry.spec, config_path);
    }
    entries
}

pub fn status() -> Result<PluginStatus> {
    let state = load_state();
    let ocs_bin = resolve_cli_bin().to_string_lossy().to_string();

    let config_path = match state.opencode.config.as_deref() {
        Some(p) if Path::new(p).is_file() => PathBuf::from(p),
        _ => existing_config(&real_opencode_config_dir()),
    };
    let text = fs::read_to_string(&config_path).unwrap_or_default();
    let entries = plugins_entries_at(&text, &config_path);
    let ours = entries.iter().find(|e| e.ours);
    let package = ours.map(|e| e.spec.clone());

    // The GUI part ships inside the same package. Report it from the manifest
    // when the entry points at a local directory; for a published package trust
    // that it carries the declared GUI part.
    let (gui_registered, gui_dir, gui_contract, gui_present) = match ours {
        Some(entry) => match local_package_dir(&entry.spec, &config_path) {
            Some(dir) => {
                let gui_dir = dir.join("gui");
                let manifest = gui_dir.join("plugin.toml");
                let present = manifest.is_file();
                let contract = if present {
                    parse_desktop_contract(&manifest).ok()
                } else {
                    None
                };
                (
                    present,
                    Some(gui_dir.to_string_lossy().to_string()),
                    contract,
                    present,
                )
            }
            None if entry.spec.starts_with(PLUGIN_PACKAGE_NAME) => {
                (true, None, Some(DESKTOP_CONTRACT_MIN.to_string()), true)
            }
            None => (false, None, None, false),
        },
        None => (false, None, None, false),
    };

    // Legacy separate Desktop registrations (kept for status until removed).
    let legacy_dir = state.rune.dir.clone();
    let legacy_present = legacy_dir
        .as_deref()
        .map(|d| Path::new(d).join("plugin.toml").is_file())
        .unwrap_or(false);
    let legacy_contract = state.rune.contract_min.clone();
    let legacy_registered = state.rune.registered && legacy_present;

    let registered = ours.is_some();
    let desktop_registered = gui_registered || legacy_registered;
    let desktop_dir = if gui_registered {
        gui_dir.clone()
    } else {
        legacy_dir
    };
    let desktop_contract = if gui_registered {
        gui_contract
    } else {
        legacy_contract
    };
    let desktop_present = if gui_registered {
        gui_present
    } else {
        legacy_present
    };

    Ok(PluginStatus {
        ocs_bin,
        opencode: OpenCodeStatus {
            registered,
            scope: if registered {
                state
                    .opencode
                    .scope
                    .clone()
                    .or_else(|| Some("global".into()))
            } else {
                None
            },
            package,
            config: Some(config_path.to_string_lossy().to_string()),
            entries,
        },
        rune: DesktopStatus {
            registered: desktop_registered,
            dir: desktop_dir,
            contract_min: desktop_contract,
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
        None => resolve_plugin_package()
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
    let cwd = std::env::current_dir().unwrap_or_default();
    let scope = state
        .opencode
        .scope
        .clone()
        .unwrap_or_else(|| "global".into());
    let config = config.or_else(|| state.opencode.config.clone().map(PathBuf::from));
    let (dir, path) = target_config(&scope, config.as_deref(), &cwd)?;

    let original = fs::read_to_string(&path).unwrap_or_else(|_| "{}\n".to_string());
    let entries = plugins_entries_at(&original, &path);
    let mut specs: Vec<String> = entries
        .iter()
        .filter(|e| e.ours)
        .map(|e| e.spec.clone())
        .collect();
    if let Some(package) = state.opencode.package.clone() {
        if !specs.contains(&package) && entries.iter().any(|e| e.spec == package) {
            specs.push(package);
        }
    }
    if specs.is_empty() {
        state.opencode = OpenCodeRegistration::default();
        state.rune = DesktopRegistration::default();
        state.ocs_bin = None;
        save_state(&state)?;
        return Ok(false);
    }

    let mut updated = original;
    let mut removed = false;
    for spec in specs {
        let (next, did_remove) = config_edit::remove_plugin(&updated, &spec)?;
        if did_remove {
            updated = next;
            removed = true;
        }
    }
    if removed {
        json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
        config_edit::write_config_atomic(&dir, &path, &updated, "unregister-plugin")?;
    }

    state.opencode = OpenCodeRegistration::default();
    // The GUI part lives in the same package, so it goes with the entry.
    state.rune = DesktopRegistration::default();
    state.ocs_bin = None;
    save_state(&state)?;
    Ok(removed)
}

/// Read a simple `key = "value"` field from plugin.toml.
fn manifest_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim().trim_matches('"').trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

fn parse_desktop_contract(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).context("read plugin.toml")?;
    Ok(manifest_field(&text, "contract").unwrap_or_else(|| DESKTOP_CONTRACT_MIN.to_string()))
}

pub fn register_desktop(
    source: Option<PathBuf>,
    _target: Option<PathBuf>,
) -> Result<DesktopResult> {
    // Deprecated compatibility command: the GUI part ships in the same package
    // as the server part, so registering the package is all that is needed.
    // The old separate copy is no longer written.
    let package = source
        .or_else(resolve_plugin_package)
        .context("could not resolve the OC Context Studio plugin package")?;
    let gui = package.join("gui");
    let manifest = gui.join("plugin.toml");
    if !manifest.is_file() {
        bail!(
            "{} does not ship a Desktop GUI part (gui/plugin.toml)",
            package.display()
        );
    }
    let contract_min = parse_desktop_contract(&manifest)?;
    register_opencode(&OpencodeArgs {
        scope: "global".into(),
        package: Some(package.to_string_lossy().to_string()),
        config: None,
        force: true,
        dry_run: false,
    })?;
    let mut state = load_state();
    // The GUI part is reported from the package entry; drop any legacy copy state.
    state.rune = DesktopRegistration::default();
    save_state(&state)?;
    Ok(DesktopResult {
        dir: gui,
        source: package,
        contract_min,
    })
}

/// Legacy registration function retained for existing Rust callers.
pub fn register_rune(source: Option<PathBuf>, target: Option<PathBuf>) -> Result<RuneResult> {
    register_desktop(source, target)
}

pub fn unregister_desktop() -> Result<bool> {
    let removed_entry = unregister_opencode(None)?;
    let mut state = load_state();
    let mut removed_dir = false;
    if let Some(dir) = state.rune.dir.clone() {
        let path = PathBuf::from(&dir);
        // Only remove directories this tool created under its own runtime root.
        if path.starts_with(studio_root().join("runtime")) && path.is_dir() {
            fs::remove_dir_all(&path)?;
            removed_dir = true;
        }
    }
    state.rune = DesktopRegistration::default();
    save_state(&state)?;
    Ok(removed_entry || removed_dir)
}

/// Legacy unregistration function retained for existing Rust callers.
pub fn unregister_rune() -> Result<bool> {
    unregister_desktop()
}

/// Structured validation of the consolidated plugin package layout.
#[derive(Debug, Clone, Serialize)]
pub struct PackageCheck {
    pub dir: PathBuf,
    pub server: bool,
    pub rpc: bool,
    pub gui: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gui_contract: Option<String>,
    pub problems: Vec<String>,
}

fn contract_major_minor(contract: &str) -> Option<(u32, u32)> {
    let mut parts = contract.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Validate the package layout: package.json exports, server/RPC/GUI entry
/// files, and the GUI manifest. Used by `plugin doctor` and the contract tests.
pub fn validate_package(dir: &Path) -> PackageCheck {
    let mut check = PackageCheck {
        dir: dir.to_path_buf(),
        server: false,
        rpc: false,
        gui: false,
        gui_contract: None,
        problems: Vec::new(),
    };
    let text = match fs::read_to_string(dir.join("package.json")) {
        Ok(text) => text,
        Err(error) => {
            check
                .problems
                .push(format!("package.json is unreadable: {error}"));
            return check;
        }
    };
    let package: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            check
                .problems
                .push(format!("package.json is not valid JSON: {error}"));
            return check;
        }
    };
    let name = package.get("name").and_then(Value::as_str).unwrap_or("");
    if name != PLUGIN_PACKAGE_NAME {
        check.problems.push(format!(
            "package name is `{name}`, expected `{PLUGIN_PACKAGE_NAME}`"
        ));
    }
    let export_path = |key: &str| -> Option<PathBuf> {
        package
            .get("exports")
            .and_then(|exports| exports.get(key))
            .and_then(Value::as_str)
            .map(|path| dir.join(path))
    };
    match export_path(".").or_else(|| export_path("./server")) {
        Some(path) if path.is_file() => check.server = true,
        Some(path) => check
            .problems
            .push(format!("server entry is missing: {}", path.display())),
        None => check
            .problems
            .push("package.json exports has no `.` or `./server` entry".into()),
    }
    match export_path("./rpc") {
        Some(path) if path.is_file() => check.rpc = true,
        Some(path) => check
            .problems
            .push(format!("rpc entry is missing: {}", path.display())),
        None => check
            .problems
            .push("package.json exports has no `./rpc` entry".into()),
    }
    match export_path("./gui-experimental") {
        Some(manifest)
            if manifest.file_name().and_then(|n| n.to_str()) == Some("plugin.toml")
                && manifest.is_file() =>
        {
            match fs::read_to_string(&manifest) {
                Ok(manifest_text) => {
                    let id = manifest_field(&manifest_text, "id");
                    if id.as_deref() != Some("ocstudio") {
                        check.problems.push(format!(
                            "gui plugin.toml id is `{}`, expected `ocstudio`",
                            id.as_deref().unwrap_or("missing")
                        ));
                    }
                    match manifest_field(&manifest_text, "contract") {
                        Some(contract) => {
                            if contract_major_minor(&contract).is_none() {
                                check.problems.push(format!(
                                    "gui plugin.toml contract `{contract}` is not MAJOR.MINOR"
                                ));
                            }
                            check.gui_contract = Some(contract);
                        }
                        None => check
                            .problems
                            .push("gui plugin.toml has no contract".into()),
                    }
                    let entry =
                        manifest_field(&manifest_text, "entry").unwrap_or_else(|| "init.js".into());
                    let entry_path = manifest.parent().map(|p| p.join(&entry));
                    match &entry_path {
                        Some(path) if path.is_file() => check.gui = true,
                        Some(path) => check
                            .problems
                            .push(format!("gui entry is missing: {}", path.display())),
                        None => check
                            .problems
                            .push("gui plugin.toml has no parent directory".into()),
                    }
                    let uses_rpc = entry_path
                        .and_then(|path| fs::read_to_string(path).ok())
                        .map(|text| text.contains("RpcAsync"))
                        .unwrap_or(false);
                    if uses_rpc && !manifest_text.contains("server-rpc") {
                        check.problems.push(
                            "gui part calls RpcAsync without the `server-rpc` capability".into(),
                        );
                    }
                }
                Err(error) => check
                    .problems
                    .push(format!("gui plugin.toml is unreadable: {error}")),
            }
        }
        Some(path) => check.problems.push(format!(
            "`./gui-experimental` must resolve to plugin.toml (got {})",
            path.display()
        )),
        None => check
            .problems
            .push("package.json exports has no `./gui-experimental` entry".into()),
    }
    check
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
    if let Some(recorded) = state.ocs_bin.as_deref() {
        if Path::new(recorded) != cli_bin {
            out.push(DoctorFinding {
                level: "warn".into(),
                message: format!(
                    "legacy plugin state records ocs_bin `{recorded}`; the current CLI is `{}`. Run plugin unregister-* to clear stale state.",
                    cli_bin.display()
                ),
            });
        }
    }

    match resolve_plugin_package() {
        Some(dir) => {
            let check = validate_package(&dir);
            if check.problems.is_empty() {
                let mut message = format!(
                    "plugin package: {} (server={}, rpc={}, gui={}",
                    dir.display(),
                    check.server,
                    check.rpc,
                    check.gui
                );
                if let Some(contract) = &check.gui_contract {
                    message.push_str(&format!(", contract={contract}"));
                }
                message.push(')');
                out.push(DoctorFinding {
                    level: "info".into(),
                    message,
                });
            } else {
                for problem in &check.problems {
                    out.push(DoctorFinding {
                        level: "warn".into(),
                        message: format!("plugin package {}: {problem}", dir.display()),
                    });
                }
            }
        }
        None => out.push(DoctorFinding {
            level: "info".into(),
            message: "OC Context Studio plugin package not found (looked for plugins/ocstudio)"
                .into(),
        }),
    }

    match status() {
        Ok(s) => {
            if s.opencode.registered {
                out.push(DoctorFinding {
                    level: "info".into(),
                    message: format!(
                        "plugin entry registered in {}",
                        s.opencode.config.as_deref().unwrap_or("(unknown config)")
                    ),
                });
                if s.rune.registered && s.rune.present {
                    out.push(DoctorFinding {
                        level: "info".into(),
                        message: format!(
                            "Desktop GUI part present ({})",
                            s.rune.dir.as_deref().unwrap_or("(published package)")
                        ),
                    });
                } else {
                    out.push(DoctorFinding {
                        level: "warn".into(),
                        message: "Desktop GUI part missing: the registered package has no gui/plugin.toml".into(),
                    });
                }
            } else {
                out.push(DoctorFinding {
                    level: "info".into(),
                    message: "plugin not registered: add the package to the `plugins` array (use native `opencode plugin add` for published packages)".into(),
                });
            }
        }
        Err(error) => out.push(DoctorFinding {
            level: "warn".into(),
            message: format!("plugin status unavailable: {error}"),
        }),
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

    #[test]
    fn consolidated_package_is_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/ocstudio");
        let check = validate_package(&dir);
        assert!(check.problems.is_empty(), "{:?}", check.problems);
        assert!(check.server && check.rpc && check.gui);
        assert_eq!(check.gui_contract.as_deref(), Some(DESKTOP_CONTRACT_MIN));
    }

    #[test]
    fn entry_is_ours_handles_names_and_local_paths() {
        let dir = std::env::temp_dir().join(format!("ocstudio-entry-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let config = dir.join("opencode.jsonc");
        let pkg = dir.join("my-plugin");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("package.json"), r#"{"name":"ocstudio-plugin"}"#).unwrap();
        assert!(entry_is_ours(&pkg.to_string_lossy(), &config));
        assert!(entry_is_ours("ocstudio-plugin", &config));
        assert!(entry_is_ours("ocstudio-plugin@1.2.3", &config));
        assert!(entry_is_ours("./my-plugin", &config));

        let other = dir.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("package.json"), r#"{"name":"someone-else"}"#).unwrap();
        fs::write(other.join("plugin.toml"), "id = \"x\"\n").unwrap();
        assert!(!entry_is_ours(&other.to_string_lossy(), &config));
        fs::remove_dir_all(&dir).ok();
    }
}
