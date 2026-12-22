use anyhow::Result;
use eframe::egui;
use egui::{Color32, RichText};
use ocstudio_core::doctor::{doctor, Level};
use ocstudio_core::library::{self, InstalledSkill};
use ocstudio_core::measure::{self, Measurement};
use ocstudio_core::models;
use ocstudio_core::providers::{self, ModelInfo, ProbeResult};
use ocstudio_core::{apply, inventory, ops, profile, Inventory, Profile};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

mod console;
mod launcher;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "usage: ocstudio [--profile NAME] [--tab skills|mcp|instructions|findings|providers]"
        );
        return Ok(());
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([980.0, 620.0])
            .with_title("OC Context Studio"),
        ..Default::default()
    };
    eframe::run_native(
        "OC Context Studio",
        opts,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("gui: {e}"))
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Skills,
    Mcp,
    Instructions,
    Findings,
    Providers,
    Console,
}

enum MeasureMsg {
    One(String, Measurement),
    Done(usize),
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum OnboardKind {
    Skill,
    Mcp,
}

enum OnboardMsg {
    Skill(Result<Vec<InstalledSkill>, String>),
    Mcp(Result<String, String>),
}

struct OnboardState {
    kind: OnboardKind,
    source: String,
    id: String,
    force: bool,
    name: String,
    remote: bool,
    url: String,
    command: String,
    extra: String,
    cwd: String,
    busy: bool,
    error: bool,
    result: Option<String>,
}

impl OnboardState {
    fn skill() -> Self {
        Self {
            kind: OnboardKind::Skill,
            source: String::new(),
            id: String::new(),
            force: false,
            name: String::new(),
            remote: true,
            url: String::new(),
            command: String::new(),
            extra: String::new(),
            cwd: String::new(),
            busy: false,
            error: false,
            result: None,
        }
    }

    fn mcp() -> Self {
        Self {
            kind: OnboardKind::Mcp,
            remote: true,
            ..Self::skill()
        }
    }
}

#[derive(Default)]
struct ProviderState {
    id: String,
    name: String,
    url: String,
    kind: providers::ApiKind,
    api_key_env: String,
    /// One-time token held only in memory for probing/testing; never saved.
    api_token: String,
    test_after: bool,
    force: bool,
    probe: Option<ProbeResult>,
    chosen: std::collections::BTreeSet<String>,
    configured: Vec<providers::ProviderSummary>,
    busy: bool,
    scanning: bool,
    error: bool,
    result: Option<String>,
    remove_confirm: Option<String>,
    /// Endpoints found by the last localhost scan.
    discovered: Vec<ProbeResult>,
    /// Whether the add/edit form is expanded.
    show_form: bool,
    /// Last model-list validation report shown in the Providers tab.
    sanitize: Option<providers::SanitizeReport>,
}

enum ProviderMsg {
    Probed(Result<ProbeResult, String>),
    Added(Box<Result<providers::OnboardResult, String>>),
    Tested(Result<providers::EndpointTest, String>),
    Sanitized(Box<Result<providers::SanitizeReport, String>>),
    Scanned(Vec<ProbeResult>),
}

fn with_configured_models(mut list: Vec<String>) -> Vec<String> {
    for reference in providers::configured_model_refs() {
        if !list.contains(&reference) {
            list.push(reference);
        }
    }
    list
}

enum Action {
    Save,
    Apply,
    New,
    Clone,
    Delete,
    Revert,
    Refresh,
}

fn sanitize_provider_id(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if c == '-' {
            out.push('-');
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() || out.len() > 64 {
        String::new()
    } else {
        out
    }
}

fn suggest_provider_id(probe: &ProbeResult) -> Option<String> {
    if let Some(owner) = probe.models.iter().find_map(|m| m.owned_by.as_deref()) {
        let id = sanitize_provider_id(owner);
        if !id.is_empty() {
            return Some(id);
        }
    }
    let after = probe
        .base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&probe.base_url);
    let authority = after.split('/').next().unwrap_or("");
    let host = authority
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(authority);
    if matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        return Some("local".to_string());
    }
    let id = sanitize_provider_id(host);
    (!id.is_empty()).then_some(id)
}

fn parse_kv(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = ops::parse_kv_pair(line).map_err(|e| e.to_string())?;
        out.insert(k, v.trim().to_string());
    }
    Ok(out)
}

struct App {
    inv: Inventory,
    profiles: Vec<Profile>,
    current: Option<usize>,
    tab: Tab,
    skill_filter: String,
    server_filter: String,
    name_draft: String,
    status: String,
    dirty: bool,
    cwd: PathBuf,
    measure_rx: Option<Receiver<MeasureMsg>>,
    measuring: bool,
    models: Vec<String>,
    recent_models: Vec<String>,
    models_rx: Option<Receiver<Vec<String>>>,
    models_loading: bool,
    models_updated: Option<u64>,
    model_filter: String,
    model_popup_open: bool,
    test_rx: Option<Receiver<models::TestResult>>,
    testing: bool,
    test_model: String,
    test_result: Option<models::TestResult>,
    test_window: bool,
    onboard: Option<OnboardState>,
    onboard_rx: Option<Receiver<OnboardMsg>>,
    provider: Option<ProviderState>,
    provider_rx: Option<Receiver<ProviderMsg>>,
    folder_rx: Option<Receiver<Option<PathBuf>>>,
    folder_picking: bool,
    launch_target: apply::LaunchTarget,
    desktop_available: bool,
    launcher: launcher::LauncherState,
    launch_rx: Option<Receiver<Result<String, String>>>,
    launching: bool,
    console: console::ConsoleTab,
}

impl App {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cache = models::load_cache();
        let recent = models::load_recent();
        let mut app = App {
            inv: inventory::scan(&cwd),
            profiles: Vec::new(),
            current: None,
            tab: Tab::Skills,
            skill_filter: String::new(),
            server_filter: String::new(),
            name_draft: String::new(),
            status: String::new(),
            dirty: false,
            cwd,
            measure_rx: None,
            measuring: false,
            models: with_configured_models(cache.models),
            recent_models: recent.models,
            models_rx: None,
            models_loading: false,
            models_updated: (cache.updated > 0).then_some(cache.updated),
            model_filter: String::new(),
            model_popup_open: false,
            test_rx: None,
            testing: false,
            test_model: String::new(),
            test_result: None,
            test_window: false,
            onboard: None,
            onboard_rx: None,
            provider: Some(ProviderState {
                configured: providers::list_providers().unwrap_or_default(),
                ..ProviderState::default()
            }),
            provider_rx: None,
            folder_rx: None,
            folder_picking: false,

            launch_target: apply::LaunchTarget::OpenCode,
            desktop_available: apply::opencode_desktop_bin().is_some(),
            launcher: launcher::LauncherState::default(),
            launch_rx: None,
            launching: false,
            console: console::ConsoleTab::default(),
        };
        app.reload_profiles();
        if app.profiles.is_empty() {
            let mut full = Profile::full(&app.inv);
            full.name = "full".into();
            full.description = "Everything you curated globally".into();
            let mut lean = Profile::lean(&app.inv);
            lean.name = "lean".into();
            lean.description = "No MCP, three skills - for small windows".into();
            let _ = profile::save(&full);
            let _ = profile::save(&lean);
            app.reload_profiles();
            app.status = "Created starter profiles: full, lean".into();
        }
        let args: Vec<String> = std::env::args().collect();
        if let Some(t) = args
            .iter()
            .position(|a| a == "--tab")
            .and_then(|i| args.get(i + 1))
        {
            app.tab = match t.as_str() {
                "mcp" => Tab::Mcp,
                "instructions" => Tab::Instructions,
                "findings" => Tab::Findings,
                "providers" => Tab::Providers,
                _ => Tab::Skills,
            };
        }
        let want = args
            .iter()
            .position(|a| a == "--profile")
            .and_then(|i| args.get(i + 1))
            .cloned();
        let mut selected = 0;
        if let Some(name) = want {
            if let Some(i) = app.profiles.iter().position(|p| p.name == name) {
                selected = i;
            } else {
                app.status = format!("Profile '{name}' not found; selected the first one");
            }
        }
        app.select(selected);
        app.refresh_models();
        app
    }

    fn reload_profiles(&mut self) {
        self.profiles = profile::list_profiles().unwrap_or_default();
    }

    fn select(&mut self, i: usize) {
        if let Some(p) = self.profiles.get(i) {
            self.current = Some(i);
            self.name_draft = p.name.clone();
            self.status.clear();
            self.dirty = false;
            self.model_filter.clear();
            self.model_popup_open = false;
        }
    }

    fn cur(&self) -> Option<&Profile> {
        self.current.and_then(|i| self.profiles.get(i))
    }

    fn cur_mut(&mut self) -> Option<&mut Profile> {
        self.current.and_then(move |i| self.profiles.get_mut(i))
    }

    fn refresh_models(&mut self) {
        if self.models_loading {
            return;
        }
        self.models_loading = true;
        let (tx, rx) = std::sync::mpsc::channel();
        self.models_rx = Some(rx);
        std::thread::spawn(move || {
            let found = ops::detect_models_cached();
            let _ = tx.send(found);
        });
    }

    fn drain_models(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.models_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(found) => {
                self.models_loading = false;
                let found = with_configured_models(found);
                if !found.is_empty() {
                    self.models = found;
                    self.models_updated = Some(models::now_secs());
                } else if self.models.is_empty() {
                    self.status = "No models detected; type provider/model manually".to_string();
                }
            }
            Err(TryRecvError::Empty) => {
                self.models_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => self.models_loading = false,
        }
    }

    /// Open a native folder picker on a worker thread: the portal dialog must
    /// never block the render loop.
    fn start_folder_pick(&mut self) {
        if self.folder_picking {
            return;
        }
        let Some(p) = self.cur() else {
            self.status = "Select a profile first".to_string();
            return;
        };
        // Start in the profile's launch directory when it exists.
        let start = p
            .launch_cwd
            .as_deref()
            .map(profile::expand_tilde)
            .filter(|d| d.is_dir())
            .unwrap_or_else(|| self.cwd.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        self.folder_rx = Some(rx);
        self.folder_picking = true;
        self.status = "Choose the launch directory…".to_string();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Working directory for the session")
                .set_directory(start)
                .pick_folder();
            let _ = tx.send(picked);
        });
    }

    fn drain_folder(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.folder_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Some(path)) => {
                self.folder_picking = false;
                if let Some(p) = self.cur_mut() {
                    p.launch_cwd = Some(path.display().to_string());
                    self.dirty = true;
                }
                self.status = format!("Launch directory set to {}", path.display());
            }
            Ok(None) => {
                self.folder_picking = false;
                self.status = "Folder picker cancelled".to_string();
            }
            Err(TryRecvError::Empty) => {
                self.folder_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => self.folder_picking = false,
        }
    }

    fn start_test(&mut self, model: String) {
        if self.testing {
            return;
        }
        if !models::valid_model(&model) {
            self.status = "Cannot test: expected provider/model".to_string();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.test_rx = Some(rx);
        self.testing = true;
        self.test_model = model.clone();
        self.test_result = None;
        self.test_window = true;
        self.recent_models = models::remember(&model);
        self.status = format!("Testing {model}…");
        std::thread::spawn(move || {
            let _ = tx.send(models::test_connection(&model));
        });
    }

    fn rescan_after_onboard(&mut self) {
        let name = self.cur().map(|p| p.name.clone());
        self.inv = inventory::scan(&self.cwd);
        self.reload_profiles();
        if let Some(name) = name {
            if let Some(i) = self.profiles.iter().position(|p| p.name == name) {
                self.select(i);
            }
        }
    }

    fn start_onboard(&mut self) {
        let Some(state) = &mut self.onboard else {
            return;
        };
        if state.busy {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.onboard_rx = Some(rx);
        match state.kind {
            OnboardKind::Skill => {
                let source = state.source.trim().to_string();
                if source.is_empty() {
                    state.error = true;
                    state.result = Some("Source is empty".into());
                    return;
                }
                let id = if state.id.trim().is_empty() {
                    None
                } else {
                    Some(state.id.trim().to_string())
                };
                let force = state.force;
                state.busy = true;
                state.error = false;
                state.result = None;
                std::thread::spawn(move || {
                    let r = library::add_skills(&source, id.as_deref(), force)
                        .map_err(|e| format!("{e:#}"));
                    let _ = tx.send(OnboardMsg::Skill(r));
                });
            }
            OnboardKind::Mcp => {
                let name = state.name.trim().to_string();
                if !library::valid_name(&name) {
                    state.error = true;
                    state.result = Some("Server name must use letters, digits, '-' or '_'".into());
                    return;
                }
                let extra = match parse_kv(&state.extra) {
                    Ok(map) => map,
                    Err(e) => {
                        state.error = true;
                        state.result = Some(e);
                        return;
                    }
                };
                let cfg = if state.remote {
                    match library::remote_config(state.url.trim(), extra) {
                        Ok(cfg) => cfg,
                        Err(e) => {
                            state.error = true;
                            state.result = Some(format!("{e:#}"));
                            return;
                        }
                    }
                } else {
                    let command: Vec<String> = state
                        .command
                        .split_whitespace()
                        .map(str::to_string)
                        .collect();
                    let cwd = if state.cwd.trim().is_empty() {
                        None
                    } else {
                        Some(state.cwd.trim().to_string())
                    };
                    match library::local_config(command, extra, cwd) {
                        Ok(cfg) => cfg,
                        Err(e) => {
                            state.error = true;
                            state.result = Some(format!("{e:#}"));
                            return;
                        }
                    }
                };
                let force = state.force;
                state.busy = true;
                state.error = false;
                state.result = None;
                std::thread::spawn(move || {
                    let r = library::add_mcp(&name, cfg, force)
                        .map_err(|e| format!("{e:#}"))
                        .map(|_| name);
                    let _ = tx.send(OnboardMsg::Mcp(r));
                });
            }
        }
    }

    fn drain_onboard(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.onboard_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(msg) => match msg {
                OnboardMsg::Skill(Ok(skills)) => {
                    self.rescan_after_onboard();
                    if let Some(p) = self.cur_mut() {
                        for skill in &skills {
                            if !p.skills.contains(&skill.id) {
                                p.skills.push(skill.id.clone());
                            }
                        }
                    }
                    self.dirty = true;
                    self.status = format!("Onboarded {} skill(s)", skills.len());
                    if let Some(o) = &mut self.onboard {
                        o.busy = false;
                        o.error = false;
                        o.result = Some(
                            skills
                                .iter()
                                .map(|s| {
                                    format!(
                                        "Installed '{}' ({} files, {} bytes)\n{}",
                                        s.id,
                                        s.files,
                                        s.bytes,
                                        s.path.display()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n"),
                        );
                    }
                }
                OnboardMsg::Skill(Err(e)) => {
                    if let Some(o) = &mut self.onboard {
                        o.busy = false;
                        o.error = true;
                        o.result = Some(e);
                    }
                }
                OnboardMsg::Mcp(Ok(name)) => {
                    self.rescan_after_onboard();
                    if let Some(p) = self.cur_mut() {
                        if !p.servers.contains(&name) {
                            p.servers.push(name.clone());
                        }
                        p.hard_off.retain(|x| x != &name);
                    }
                    self.dirty = true;
                    self.status = format!("Onboarded MCP server {name}");
                    if let Some(o) = &mut self.onboard {
                        o.busy = false;
                        o.error = false;
                        o.result = Some(format!(
                            "Added '{name}' to the native OpenCode config (disabled by default). \
                             Enable it with `ocstudio-cli mcp enable {name}`."
                        ));
                    }
                }
                OnboardMsg::Mcp(Err(e)) => {
                    if let Some(o) = &mut self.onboard {
                        o.busy = false;
                        o.error = true;
                        o.result = Some(e);
                    }
                }
            },
            Err(TryRecvError::Empty) => {
                self.onboard_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => {
                if let Some(o) = &mut self.onboard {
                    o.busy = false;
                }
            }
        }
    }

    fn start_provider_probe(&mut self) {
        let Some(p) = &self.provider else {
            return;
        };
        if p.busy {
            return;
        }
        let url = p.url.trim().to_string();
        let kind = p.kind;
        let env = p.api_key_env.trim().to_string();
        let env = (!env.is_empty()).then_some(env);
        let token = p.api_token.trim().to_string();
        let token = (!token.is_empty()).then_some(token);
        let test_after = p.test_after;
        if url.is_empty() {
            if let Some(p) = &mut self.provider {
                p.error = true;
                p.result = Some("Base URL is empty".into());
            }
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.provider_rx = Some(rx);
        if let Some(p) = &mut self.provider {
            p.busy = true;
            p.error = false;
            p.result = None;
            p.probe = None;
        }
        self.status = "Probing provider endpoint…".to_string();
        std::thread::spawn(move || {
            let r = (|| -> Result<ProbeResult, String> {
                let mut probe =
                    providers::probe_endpoint_with(&url, kind, env.as_deref(), token.as_deref())
                        .map_err(|e| format!("{e:#}"))?;
                if test_after {
                    let first = probe
                        .models
                        .first()
                        .ok_or_else(|| "probe returned no models to test".to_string())?;
                    let result = providers::test_endpoint(
                        kind,
                        &probe.base_url,
                        &first.id,
                        env.as_deref(),
                        token.as_deref(),
                    )
                    .map_err(|e| format!("{e:#}"))?;
                    probe.test = Some(result);
                }
                Ok(probe)
            })();
            let _ = tx.send(ProviderMsg::Probed(r));
        });
    }

    fn start_provider_add(&mut self) {
        let Some(p) = &self.provider else {
            return;
        };
        if p.busy {
            return;
        }
        let Some(probe) = p.probe.as_ref() else {
            if let Some(p) = &mut self.provider {
                p.error = true;
                p.result = Some("Probe the endpoint first to choose models".into());
            }
            return;
        };
        let models: Vec<ModelInfo> = probe
            .models
            .iter()
            .filter(|m| p.chosen.contains(&m.id))
            .cloned()
            .collect();
        let id = p.id.trim().to_string();
        let name = p.name.trim().to_string();
        let base_url = probe.base_url.clone();
        let kind = p.kind;
        let env = p.api_key_env.trim().to_string();
        let env = (!env.is_empty()).then_some(env);
        let token = p.api_token.trim().to_string();
        let token = (!token.is_empty()).then_some(token);
        let test_after = p.test_after;
        let force = p.force;
        if !library::valid_name(&id) {
            if let Some(p) = &mut self.provider {
                p.error = true;
                p.result = Some("Provider id must use letters, digits, '-' or '_'".into());
            }
            return;
        }
        if models.is_empty() {
            if let Some(p) = &mut self.provider {
                p.error = true;
                p.result = Some("Select at least one model to add".into());
            }
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.provider_rx = Some(rx);
        if let Some(p) = &mut self.provider {
            p.busy = true;
            p.error = false;
            p.result = None;
        }
        self.status = format!("Adding provider {id}…");
        std::thread::spawn(move || {
            let r = (|| -> Result<providers::OnboardResult, String> {
                let mut tested = None;
                if test_after {
                    let first = models
                        .first()
                        .ok_or_else(|| "select a model to test".to_string())?;
                    let result = providers::test_endpoint(
                        kind,
                        &base_url,
                        &first.id,
                        env.as_deref(),
                        token.as_deref(),
                    )
                    .map_err(|e| format!("{e:#}"))?;
                    if !result.ok {
                        return Err(format!("connection test failed: {}", result.error));
                    }
                    tested = Some(result);
                }
                let mut result = providers::write_provider(&providers::ProviderDraft {
                    id: &id,
                    name: (!name.is_empty()).then_some(name.as_str()),
                    base_url: &base_url,
                    kind,
                    api_key_env: env.as_deref(),
                    api_key: token.as_deref(),
                    models: &models,
                    force,
                })
                .map_err(|e| format!("{e:#}"))?;
                result.test = tested;
                Ok(result)
            })();
            let _ = tx.send(ProviderMsg::Added(Box::new(r)));
        });
    }

    fn start_provider_test(&mut self, id: String) {
        let Some(p) = &self.provider else {
            return;
        };
        if p.busy {
            return;
        }
        let env = p.api_key_env.trim().to_string();
        let env = (!env.is_empty()).then_some(env);
        let token = p.api_token.trim().to_string();
        let token = (!token.is_empty()).then_some(token);
        let (tx, rx) = std::sync::mpsc::channel();
        self.provider_rx = Some(rx);
        if let Some(p) = &mut self.provider {
            p.busy = true;
            p.error = false;
            p.result = None;
            p.remove_confirm = None;
        }
        self.status = format!("Testing provider {id}…");
        std::thread::spawn(move || {
            let r = providers::test_configured(&id, None, env.as_deref(), token.as_deref())
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(ProviderMsg::Tested(r));
        });
    }

    fn start_provider_sanitize(&mut self, id: String, apply: bool) {
        let Some(p) = &self.provider else {
            return;
        };
        if p.busy {
            return;
        }
        let env = p.api_key_env.trim().to_string();
        let env = (!env.is_empty()).then_some(env);
        let token = p.api_token.trim().to_string();
        let token = (!token.is_empty()).then_some(token);
        let test = p.test_after;
        let (tx, rx) = std::sync::mpsc::channel();
        self.provider_rx = Some(rx);
        if let Some(p) = &mut self.provider {
            p.busy = true;
            p.error = false;
            p.result = None;
            p.remove_confirm = None;
            p.sanitize = None;
        }
        self.status = format!(
            "{} provider {id}…",
            if apply {
                "Pruning stale models of"
            } else {
                "Validating model list of"
            }
        );
        std::thread::spawn(move || {
            let r = providers::sanitize_provider(&providers::SanitizeOptions {
                id: &id,
                api_key_env: env.as_deref(),
                api_key: token.as_deref(),
                test,
                apply,
            })
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(ProviderMsg::Sanitized(Box::new(r)));
        });
    }

    fn remove_provider_now(&mut self, id: &str) {
        match providers::remove_provider(id) {
            Ok(removed) => {
                let list = providers::list_providers().unwrap_or_default();
                let message = if removed {
                    format!("Removed provider {id}")
                } else {
                    format!("No provider named {id}")
                };
                if let Some(p) = &mut self.provider {
                    p.configured = list;
                    p.remove_confirm = None;
                    p.error = false;
                    p.result = Some(message.clone());
                }
                if removed {
                    self.inv = inventory::scan(&self.cwd);
                    self.refresh_models();
                }
                self.status = message;
            }
            Err(e) => {
                let message = format!("{e:#}");
                if let Some(p) = &mut self.provider {
                    p.remove_confirm = None;
                    p.error = true;
                    p.result = Some(message.clone());
                }
                self.status = "Removing provider failed".to_string();
            }
        }
    }

    fn set_provider_enabled_now(&mut self, id: &str, enabled: bool) {
        match providers::set_enabled(id, enabled) {
            Ok(result) => {
                let list = providers::list_providers().unwrap_or_default();
                let message = if result.changed {
                    format!(
                        "{} provider {id}",
                        if enabled { "Enabled" } else { "Disabled" }
                    )
                } else {
                    format!(
                        "Provider {id} was already {}",
                        if enabled { "enabled" } else { "disabled" }
                    )
                };
                if let Some(p) = &mut self.provider {
                    p.configured = list;
                    p.error = false;
                    p.result = Some(message.clone());
                }
                if result.changed {
                    self.inv = inventory::scan(&self.cwd);
                    self.refresh_models();
                }
                self.status = message;
            }
            Err(e) => {
                let message = format!("{e:#}");
                if let Some(p) = &mut self.provider {
                    p.error = true;
                    p.result = Some(message.clone());
                }
                self.status = "Changing provider state failed".to_string();
            }
        }
    }

    fn drain_provider(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.provider_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(ProviderMsg::Probed(Ok(probe))) => {
                let count = probe.models.len();
                let suggested = suggest_provider_id(&probe);
                let owner = probe.models.iter().find_map(|m| m.owned_by.clone());
                let failed_test = probe.test.as_ref().filter(|t| !t.ok);
                let message = match &probe.test {
                    Some(test) if !test.ok => format!(
                        "Probed {count} model(s) at {} but connection test failed: {}",
                        probe.models_url, test.error
                    ),
                    Some(test) => format!(
                        "Probed {count} model(s) at {} · test OK ({}ms)",
                        probe.models_url, test.elapsed_ms
                    ),
                    None => format!("Probed {count} model(s) at {}", probe.models_url),
                };
                if let Some(p) = &mut self.provider {
                    p.busy = false;
                    p.error = failed_test.is_some();
                    if p.id.trim().is_empty() {
                        if let Some(id) = suggested {
                            p.id = id;
                        }
                    }
                    if p.name.trim().is_empty() {
                        if let Some(owner) = owner {
                            p.name = owner;
                        }
                    }
                    p.chosen = probe.models.iter().map(|m| m.id.clone()).collect();
                    p.result = Some(message.clone());
                    p.probe = Some(probe);
                    p.show_form = true;
                }
                self.status = format!("Probed {count} model(s)");
            }
            Ok(ProviderMsg::Probed(Err(e))) => {
                if let Some(p) = &mut self.provider {
                    p.busy = false;
                    p.error = true;
                    p.result = Some(e);
                }
                self.status = "Provider probe failed".to_string();
            }
            Ok(ProviderMsg::Added(result)) => match *result {
                Ok(result) => {
                    let mut message = format!(
                        "Added provider {} to {} ({} model(s))",
                        result.id,
                        result.path.display(),
                        result.models.len()
                    );
                    if let Some(test) = &result.test {
                        if test.ok {
                            message.push_str(&format!(" · test OK ({}ms)", test.elapsed_ms));
                        } else {
                            message.push_str(&format!(" · test FAILED: {}", test.error));
                        }
                    }
                    let list = providers::list_providers().unwrap_or_default();
                    if let Some(p) = &mut self.provider {
                        p.configured = list;
                        p.busy = false;
                        p.error = result.test.as_ref().is_some_and(|test| !test.ok);
                        p.result = Some(message.clone());
                        p.api_token.clear();
                    }
                    self.inv = inventory::scan(&self.cwd);
                    self.refresh_models();
                    self.status = message;
                }
                Err(e) => {
                    if let Some(p) = &mut self.provider {
                        p.busy = false;
                        p.error = true;
                        p.result = Some(e);
                    }
                    self.status = "Adding provider failed".to_string();
                }
            },
            Ok(ProviderMsg::Tested(Ok(test))) => {
                let message = if test.ok {
                    format!(
                        "Connection OK: {} · {} · {}ms · {}",
                        test.model,
                        test.url,
                        test.elapsed_ms,
                        test.text.trim()
                    )
                } else {
                    format!(
                        "Connection failed: {} · {} · HTTP {} · {}",
                        test.model, test.url, test.status, test.error
                    )
                };
                if let Some(p) = &mut self.provider {
                    p.busy = false;
                    p.error = !test.ok;
                    p.result = Some(message.clone());
                }
                self.status = if test.ok {
                    format!("Connection OK: {}", test.model)
                } else {
                    format!("Connection failed: {}", test.model)
                };
            }
            Ok(ProviderMsg::Tested(Err(e))) => {
                if let Some(p) = &mut self.provider {
                    p.busy = false;
                    p.error = true;
                    p.result = Some(e);
                }
                self.status = "Provider test failed".to_string();
            }
            Ok(ProviderMsg::Sanitized(result)) => match *result {
                Ok(report) => {
                    let stale = report.missing.len() + report.failing.len();
                    let message = if report.applied {
                        format!(
                            "Sanitized {}: kept {}/{} model(s), pruned {stale}",
                            report.id,
                            report.kept.len(),
                            report.declared.len()
                        )
                    } else if stale == 0 {
                        format!(
                            "Sanitized {}: all {} declared model(s) are served",
                            report.id,
                            report.declared.len()
                        )
                    } else {
                        format!(
                            "Sanitized {}: {} missing, {} failing of {} declared (dry run)",
                            report.id,
                            report.missing.len(),
                            report.failing.len(),
                            report.declared.len()
                        )
                    };
                    let applied = report.applied;
                    if let Some(p) = &mut self.provider {
                        p.busy = false;
                        p.error = false;
                        if applied {
                            p.configured = providers::list_providers().unwrap_or_default();
                        }
                        p.result = Some(message.clone());
                        p.sanitize = Some(report);
                    }
                    if applied {
                        self.inv = inventory::scan(&self.cwd);
                        self.refresh_models();
                    }
                    self.status = message;
                }
                Err(e) => {
                    if let Some(p) = &mut self.provider {
                        p.busy = false;
                        p.error = true;
                        p.result = Some(e);
                    }
                    self.status = "Provider sanitize failed".to_string();
                }
            },
            Ok(ProviderMsg::Scanned(found)) => {
                let count = found.len();
                let detail = if count == 0 {
                    "No local model server answered (tried Basalt :8080, Ollama :11434, \
                     LM Studio :1234, vLLM :8000). Start one or add a custom endpoint."
                        .to_string()
                } else {
                    format!(
                        "Found {count} local endpoint(s): {}",
                        found
                            .iter()
                            .map(|f| f.base_url.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                if let Some(p) = &mut self.provider {
                    p.scanning = false;
                    p.busy = false;
                    p.error = false;
                    p.discovered = found;
                    if !p.discovered.is_empty() {
                        p.show_form = true;
                    }
                    p.result = Some(detail.clone());
                }
                self.status = if count == 0 {
                    "No local model servers found".to_string()
                } else {
                    format!("Found {count} local endpoint(s)")
                };
            }
            Err(TryRecvError::Empty) => {
                self.provider_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => {
                if let Some(p) = &mut self.provider {
                    p.busy = false;
                    p.scanning = false;
                }
            }
        }
    }
    fn start_provider_scan(&mut self) {
        if self.provider.as_ref().is_some_and(|p| p.busy || p.scanning) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.provider_rx = Some(rx);
        if let Some(p) = &mut self.provider {
            p.busy = true;
            p.scanning = true;
            p.error = false;
            p.result = None;
            p.discovered.clear();
        }
        self.status = "Scanning local model servers…".to_string();
        std::thread::spawn(move || {
            let found = providers::discover_local();
            let _ = tx.send(ProviderMsg::Scanned(found));
        });
    }

    fn providers_tab(&mut self, ui: &mut egui::Ui) {
        if self.provider.is_none() {
            self.provider = Some(ProviderState {
                configured: providers::list_providers().unwrap_or_default(),
                ..ProviderState::default()
            });
        }

        let mut scan_clicked = false;
        let mut refresh_clicked = false;
        let mut test_provider: Option<String> = None;
        let mut sanitize_provider: Option<String> = None;
        let mut prune_provider: Option<String> = None;
        let mut toggle_provider: Option<(String, bool)> = None;
        let mut remove_provider: Option<String> = None;
        let mut edit_provider: Option<providers::ProviderSummary> = None;
        let mut use_model: Option<String> = None;
        let mut preset_clicked: Option<providers::LocalPreset> = None;
        let mut discovered_clicked: Option<ProbeResult> = None;
        let mut probe_clicked = false;
        let mut add_clicked = false;

        ui.horizontal(|ui| {
            ui.heading("Model providers");
            ui.small(
                "Global to this machine: entries live in the active native OpenCode config, \
                 not in a profile.",
            );
        });
        ui.horizontal(|ui| {
            let busy = self.provider.as_ref().is_some_and(|p| p.busy);
            if ui
                .add_enabled(!busy, egui::Button::new("Scan localhost"))
                .on_hover_text(
                    "Probe Basalt :8080, Ollama :11434, LM Studio :1234 and vLLM :8000 in \
                     parallel. Nothing is written until you add a provider.",
                )
                .clicked()
            {
                scan_clicked = true;
            }
            if ui
                .button("Add custom endpoint")
                .on_hover_text(
                    "Open the add/edit form for any OpenAI- or Anthropic-compatible URL.",
                )
                .clicked()
            {
                if let Some(p) = &mut self.provider {
                    p.show_form = true;
                    p.probe = None;
                    p.chosen.clear();
                    p.error = false;
                    p.result = None;
                }
            }
            if ui
                .button("Refresh list")
                .on_hover_text("Re-read providers from the active native config.")
                .clicked()
            {
                refresh_clicked = true;
            }
            if let Some(p) = self.provider.as_ref() {
                if p.busy {
                    ui.spinner();
                    ui.label(if p.scanning {
                        "Scanning localhost…"
                    } else {
                        "Working…"
                    });
                }
            }
        });
        ui.separator();

        if let Some(p) = &mut self.provider {
            ui.horizontal(|ui| {
                ui.strong(format!("Configured providers ({})", p.configured.len()));
                if p.configured.is_empty() {
                    ui.small("none yet — scan localhost or add an endpoint");
                }
            });
            if p.configured.is_empty() {
                ui.add_space(4.0);
            } else {
                for provider in &p.configured {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&provider.id).strong());
                            if provider.disabled {
                                ui.label(
                                    RichText::new("disabled")
                                        .color(Color32::from_rgb(210, 150, 70)),
                                );
                            }
                            ui.small(format!("[{}] {}", provider.block, provider.kind.label()));
                            if let Some(name) = &provider.name {
                                ui.label(name);
                            }
                            if let Some(base) = &provider.base_url {
                                ui.small(base);
                            }
                            if let Some(env) = &provider.api_key_env {
                                ui.small(format!("{{env:{env}}}"));
                            }
                        });
                        if provider.models.is_empty() {
                            ui.small("no models declared");
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                for model in &provider.models {
                                    let full = format!("{}/{}", provider.id, model);
                                    let label = match provider.model_contexts.get(model) {
                                        Some(context) => format!("{full} · {context}"),
                                        None => full.clone(),
                                    };
                                    let enabled = !provider.disabled && !p.busy;
                                    if ui
                                        .add_enabled(enabled, egui::Button::new(label).small())
                                        .on_hover_text(if provider.disabled {
                                            "Enable this provider to use its models."
                                        } else {
                                            "Use this model in the current profile and test it."
                                        })
                                        .clicked()
                                    {
                                        use_model = Some(full);
                                    }
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            let (toggle_label, toggle_enabled, toggle_tip) = if provider.disabled {
                                (
                                    "Enable",
                                    true,
                                    "Enable this provider: remove it from disabled_providers \
                                     (and, when an enabled_providers allowlist exists, add it \
                                     there). The declaration is unchanged.",
                                )
                            } else {
                                (
                                    "Disable",
                                    false,
                                    "Disable this provider: keep its declaration but add it \
                                     to disabled_providers so OpenCode, model pickers and \
                                     profiles ignore it.",
                                )
                            };
                            if ui
                                .add_enabled(!p.busy, egui::Button::new(toggle_label))
                                .on_hover_text(toggle_tip)
                                .clicked()
                            {
                                toggle_provider = Some((provider.id.clone(), toggle_enabled));
                            }
                            if ui
                                .add_enabled(!p.busy, egui::Button::new("Test"))
                                .on_hover_text(
                                    "Send one tiny completion/message request using the \
                                     declared model and credentials.",
                                )
                                .clicked()
                            {
                                test_provider = Some(provider.id.clone());
                            }
                            if ui
                                .add_enabled(!p.busy, egui::Button::new("Sanitize"))
                                .on_hover_text(
                                    "Probe the live model list and report declared models \
                                     the endpoint no longer serves; prune them after review.",
                                )
                                .clicked()
                            {
                                sanitize_provider = Some(provider.id.clone());
                            }
                            if ui
                                .add_enabled(!p.busy, egui::Button::new("Edit"))
                                .on_hover_text(
                                    "Load this provider into the form; probe, choose models and \
                                     add with Overwrite to change it.",
                                )
                                .clicked()
                            {
                                edit_provider = Some(provider.clone());
                            }
                            if p.remove_confirm.as_deref() == Some(provider.id.as_str()) {
                                if ui
                                    .add_enabled(!p.busy, egui::Button::new("Confirm remove"))
                                    .clicked()
                                {
                                    remove_provider = Some(provider.id.clone());
                                }
                                if ui.button("Cancel").clicked() {
                                    p.remove_confirm = None;
                                }
                            } else if ui
                                .add_enabled(!p.busy, egui::Button::new("Remove"))
                                .on_hover_text(
                                    "Remove the provider from the active native config \
                                     (backed up first).",
                                )
                                .clicked()
                            {
                                p.remove_confirm = Some(provider.id.clone());
                            }
                        });
                        if let Some(report) = p
                            .sanitize
                            .as_ref()
                            .filter(|report| report.id == provider.id)
                        {
                            let stale = report.missing.len() + report.failing.len();
                            ui.horizontal_wrapped(|ui| {
                                if stale == 0 {
                                    ui.small(
                                        RichText::new("model list OK")
                                            .color(Color32::from_rgb(90, 180, 110)),
                                    );
                                } else {
                                    ui.small(
                                        RichText::new(format!("{stale} stale model(s)"))
                                            .color(Color32::from_rgb(210, 150, 70)),
                                    );
                                    for model in &report.missing {
                                        ui.small(format!("missing: {model}"));
                                    }
                                    for check in &report.failing {
                                        ui.small(format!("failing: {}", check.model));
                                    }
                                    if !report.applied
                                        && ui
                                            .add_enabled(
                                                !p.busy,
                                                egui::Button::new(format!("Prune {stale}")),
                                            )
                                            .on_hover_text(
                                                "Rewrite this provider\'s model list, keeping \
                                                 only served models (backed up first).",
                                            )
                                            .clicked()
                                    {
                                        prune_provider = Some(provider.id.clone());
                                    }
                                }
                            });
                        }
                    });
                }
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.strong("Quick add");
                ui.small("fill and probe a common local server");
            });
            ui.horizontal_wrapped(|ui| {
                for preset in providers::LOCAL_PRESETS {
                    if ui
                        .add_enabled(
                            !p.busy,
                            egui::Button::new(format!("{} · {}", preset.label, preset.url)),
                        )
                        .on_hover_text(format!(
                            "Probe {} as an {}-compatible endpoint.",
                            preset.url,
                            preset.kind.label()
                        ))
                        .clicked()
                    {
                        preset_clicked = Some(*preset);
                    }
                }
            });

            if !p.discovered.is_empty() {
                ui.add_space(6.0);
                ui.strong(format!("Found on localhost ({})", p.discovered.len()));
                for found in &p.discovered {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&found.base_url).strong());
                        ui.small(format!(
                            "{} · {} model(s)",
                            found.kind.label(),
                            found.models.len()
                        ));
                        for model in found.models.iter().take(6) {
                            ui.small(&model.id);
                        }
                        if found.models.len() > 6 {
                            ui.small(format!("+{} more", found.models.len() - 6));
                        }
                        if ui.button("Use").clicked() {
                            discovered_clicked = Some(found.clone());
                        }
                    });
                }
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = if p.show_form {
                    "▾ Add / edit endpoint"
                } else {
                    "▸ Add / edit endpoint"
                };
                if ui.button(label).clicked() {
                    p.show_form = !p.show_form;
                }
                if p.show_form && p.force {
                    ui.small(format!(
                        "overwrite mode for {}",
                        if p.id.trim().is_empty() {
                            "the next provider"
                        } else {
                            p.id.trim()
                        }
                    ));
                }
            });

            if p.show_form {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Protocol").on_hover_text(
                        "OpenAI uses /v1/models + /v1/chat/completions; Anthropic uses \
                         /v1/models + /v1/messages with x-api-key and anthropic-version \
                         headers.",
                    );
                    if ui
                        .selectable_value(
                            &mut p.kind,
                            providers::ApiKind::OpenAi,
                            "OpenAI-compatible",
                        )
                        .changed()
                    {
                        p.probe = None;
                        p.result = None;
                    }
                    if ui
                        .selectable_value(
                            &mut p.kind,
                            providers::ApiKind::Anthropic,
                            "Anthropic-compatible",
                        )
                        .changed()
                    {
                        p.probe = None;
                        p.result = None;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Base URL").on_hover_text(
                        "Base URL or /models URL, for example http://127.0.0.1:8080/v1. \
                         A root URL tries /v1/models, then /models.",
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut p.url)
                            .hint_text("http://127.0.0.1:8080/v1")
                            .desired_width(390.0),
                    );
                    if ui
                        .add_enabled(!p.busy, egui::Button::new("Probe"))
                        .on_hover_text("Fetch the endpoint's model list with curl.")
                        .clicked()
                    {
                        probe_clicked = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("API key env").on_hover_text(
                        "Optional environment variable holding the API token. Stored as \
                         {env:VAR}; literal keys are never written to the config.",
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut p.api_key_env)
                            .hint_text("MY_API_KEY (optional)")
                            .desired_width(240.0),
                    );
                    ui.small("stored as {env:VAR}");
                });
                ui.horizontal(|ui| {
                    ui.label("One-time token").on_hover_text(
                        "Optional token used only for this probe/test and kept in memory. \
                         It is never written to the config; use API key env for the stored \
                         reference.",
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut p.api_token)
                            .password(true)
                            .hint_text("not saved (optional)")
                            .desired_width(240.0),
                    );
                    ui.checkbox(&mut p.test_after, "Test connection")
                        .on_hover_text(
                        "Probe (and for Add, before writing) sends one tiny completion/message \
                         request to the first selected model.",
                    );
                });
                let models = p
                    .probe
                    .as_ref()
                    .map(|pr| pr.models.clone())
                    .unwrap_or_default();
                let probe_meta = p
                    .probe
                    .as_ref()
                    .map(|pr| (pr.base_url.clone(), pr.models_url.clone()));
                if let Some((base_url, models_url)) = probe_meta {
                    ui.separator();
                    ui.small(format!(
                        "Config base URL: {base_url}  ·  probed {models_url}"
                    ));
                    ui.horizontal(|ui| {
                        ui.label("Provider id")
                            .on_hover_text("Letters, digits, '-' or '_'. Used as <id>/<model>.");
                        ui.add(
                            egui::TextEdit::singleline(&mut p.id)
                                .hint_text("basalt")
                                .desired_width(150.0),
                        );
                        ui.label("Name").on_hover_text("Display name in OpenCode.");
                        ui.add(
                            egui::TextEdit::singleline(&mut p.name)
                                .hint_text("Basalt")
                                .desired_width(170.0),
                        );
                        ui.checkbox(&mut p.force, "Overwrite")
                            .on_hover_text("Replace an existing provider with the same id.");
                    });
                    ui.label(format!("Models ({})", models.len()));
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for model in &models {
                                let mut checked = p.chosen.contains(&model.id);
                                let mut details = Vec::new();
                                if let Some(context) = model.context {
                                    details.push(format!("context={context}"));
                                }
                                if let Some(output) = model.output {
                                    details.push(format!("output={output}"));
                                }
                                if !model.input_modalities.is_empty() {
                                    details.push(format!(
                                        "input={}",
                                        model.input_modalities.join(",")
                                    ));
                                }
                                if !model.output_modalities.is_empty() {
                                    details.push(format!(
                                        "output={}",
                                        model.output_modalities.join(",")
                                    ));
                                }
                                if model.reasoning_supported == Some(true) {
                                    if model.reasoning_efforts.is_empty() {
                                        details.push("reasoning=yes".into());
                                    } else {
                                        details.push(format!(
                                            "reasoning={}",
                                            model.reasoning_efforts.join(",")
                                        ));
                                    }
                                }
                                if let Some(tools) = model.tools {
                                    details.push(format!("tools={tools}"));
                                }
                                if let Some(owner) = &model.owned_by {
                                    details.push(format!("owned_by={owner}"));
                                }
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut checked, &model.id).changed() {
                                        if checked {
                                            p.chosen.insert(model.id.clone());
                                        } else {
                                            p.chosen.remove(&model.id);
                                        }
                                    }
                                    if !details.is_empty() {
                                        ui.small(details.join("  "));
                                    }
                                });
                            }
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        let label = if p.force {
                            "Add / update provider"
                        } else {
                            "Add provider"
                        };
                        if ui
                            .add_enabled(!p.busy && !p.chosen.is_empty(), egui::Button::new(label))
                            .on_hover_text(
                                "Write providers.<id> to the active native config (backed up, \
                                 validated, atomic).",
                            )
                            .clicked()
                        {
                            add_clicked = true;
                        }
                        if p.busy {
                            ui.spinner();
                            ui.label("Working…");
                        }
                    });
                    if p.api_token.trim().is_empty() && p.api_key_env.trim().is_empty() {
                        ui.small(
                            "No credentials will be written (token optional for no-auth \
                             endpoints).",
                        );
                    }
                } else {
                    ui.separator();
                    ui.small(format!(
                        "Writes to {}",
                        ocstudio_core::config_edit::native_config_path().display()
                    ));
                    if p.busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Probing endpoint…");
                        });
                    }
                }
            }

            if let Some(r) = &p.result {
                ui.separator();
                let color = if p.error {
                    Color32::from_rgb(220, 80, 80)
                } else {
                    Color32::from_rgb(90, 180, 110)
                };
                ui.label(RichText::new(r).color(color));
            }
        }

        if refresh_clicked {
            let list = providers::list_providers().unwrap_or_default();
            if let Some(p) = &mut self.provider {
                p.configured = list;
                p.error = false;
                p.result = Some("Provider list refreshed".to_string());
            }
            self.inv = inventory::scan(&self.cwd);
            self.refresh_models();
            self.status = "Provider list refreshed".to_string();
        }
        if scan_clicked {
            self.start_provider_scan();
        }
        if let Some(preset) = preset_clicked {
            if let Some(p) = &mut self.provider {
                p.url = preset.url.to_string();
                p.kind = preset.kind;
                if p.id.trim().is_empty() {
                    p.id = sanitize_provider_id(preset.label);
                }
                if p.name.trim().is_empty() {
                    p.name = preset.label.to_string();
                }
                p.force = false;
                p.probe = None;
                p.chosen.clear();
                p.show_form = true;
                p.error = false;
                p.result = Some(format!("Probing {} at {}…", preset.label, preset.url));
            }
            self.start_provider_probe();
        }
        if let Some(found) = discovered_clicked {
            let suggested = suggest_provider_id(&found);
            if let Some(p) = &mut self.provider {
                p.url = found.base_url.clone();
                p.kind = found.kind;
                if p.id.trim().is_empty() {
                    if let Some(id) = suggested {
                        p.id = id;
                    }
                }
                if p.name.trim().is_empty() {
                    p.name = found
                        .models
                        .iter()
                        .find_map(|m| m.owned_by.clone())
                        .unwrap_or_default();
                }
                p.chosen = found.models.iter().map(|m| m.id.clone()).collect();
                p.probe = Some(found);
                p.show_form = true;
                p.force = false;
                p.error = false;
                p.result = Some("Endpoint loaded; review models and click Add provider.".into());
            }
        }
        if let Some(provider) = edit_provider {
            if let Some(p) = &mut self.provider {
                p.id = provider.id.clone();
                p.name = provider.name.clone().unwrap_or_default();
                p.url = provider.base_url.clone().unwrap_or_default();
                p.kind = provider.kind;
                p.api_key_env = provider.api_key_env.clone().unwrap_or_default();
                p.api_token.clear();
                p.force = true;
                p.probe = None;
                p.chosen.clear();
                p.show_form = true;
                p.error = false;
                p.result = Some(format!(
                    "Editing {}; click Probe, choose models, then Add / update provider.",
                    provider.id
                ));
            }
        }
        if let Some((id, enabled)) = toggle_provider {
            self.set_provider_enabled_now(&id, enabled);
        }
        if let Some(id) = test_provider {
            self.start_provider_test(id);
        }
        if let Some(id) = sanitize_provider {
            self.start_provider_sanitize(id, false);
        }
        if let Some(id) = prune_provider {
            self.start_provider_sanitize(id, true);
        }
        if let Some(id) = remove_provider {
            self.remove_provider_now(&id);
        }
        if probe_clicked {
            self.start_provider_probe();
        }
        if add_clicked {
            self.start_provider_add();
        }
        if let Some(model) = use_model {
            if let Some(prof) = self.cur_mut() {
                prof.model = Some(model.clone());
                self.dirty = true;
                self.status = format!("Selected {model}");
                self.start_test(model);
            } else {
                self.status = "Create or select a profile before choosing a model".to_string();
            }
        }
    }

    fn drain_test(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.test_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(r) => {
                self.testing = false;
                self.status = if r.ok {
                    format!("Connection OK: {}", r.model)
                } else {
                    format!("Connection failed: {}", r.model)
                };
                self.test_result = Some(r);
                self.test_window = true;
            }
            Err(TryRecvError::Empty) => {
                self.test_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(TryRecvError::Disconnected) => self.testing = false,
        }
    }

    /// Editable model selector: free text, the three most recent models, then
    /// the detected catalog. Returns true when a re-detection was requested.
    fn model_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let current = self.cur().and_then(|p| p.model.clone()).unwrap_or_default();
        let shown = if current.trim().is_empty() {
            "(provider default)".to_string()
        } else {
            current.clone()
        };
        let mut typed: Option<String> = None;
        let mut picked: Option<Option<String>> = None;
        let mut refresh = false;
        let was_open = self.model_popup_open;
        let mut filter = if was_open {
            self.model_filter.clone()
        } else {
            String::new()
        };

        let combo = egui::ComboBox::from_id_salt("model-picker")
            .selected_text(RichText::new(shown).monospace())
            .width(280.0)
            .height(620.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.set_min_width(560.0);
                ui.label(RichText::new("Provider / model").small().strong())
                    .on_hover_text(
                        "Free text. Any provider/model OpenCode accepts can be typed, even \
                         when it is not in the detected list. Press Enter to commit.",
                    );
                let mut draft = current.clone();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .hint_text("provider/model")
                        .desired_width(540.0),
                );
                if resp.changed() {
                    typed = Some(draft.clone());
                    filter = draft.clone();
                }
                if !was_open && !resp.has_focus() {
                    resp.request_focus();
                }
                if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    picked = Some(Some(draft.trim().to_string()));
                    ui.memory_mut(|m| m.close_popup());
                }
                if ui
                    .button("Use provider default")
                    .on_hover_text("Clear the model and let OpenCode choose for the session.")
                    .clicked()
                {
                    picked = Some(None);
                    ui.memory_mut(|m| m.close_popup());
                }

                ui.separator();
                ui.label(RichText::new("Recent").small().strong())
                    .on_hover_text("Models last saved, applied or selected in OC Context Studio.");
                if self.recent_models.is_empty() {
                    ui.weak("Nothing yet");
                } else {
                    for m in self.recent_models.iter().take(3) {
                        if ui.selectable_label(&current == m, m).clicked() {
                            picked = Some(Some(m.clone()));
                            ui.memory_mut(|m| m.close_popup());
                        }
                    }
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Detected").small().strong())
                        .on_hover_text(
                            "Models currently reachable through `opencode models`: configured \
                             providers and accounts on this machine.",
                        );
                    if ui
                        .small_button("refresh")
                        .on_hover_text("Run `opencode models` again.")
                        .clicked()
                    {
                        refresh = true;
                    }
                    if self.models_loading {
                        ui.spinner().on_hover_text("Detecting models…");
                    } else {
                        ui.weak(format!("{} models", self.models.len()));
                    }
                    if !filter.trim().is_empty()
                        && ui
                            .small_button("show all")
                            .on_hover_text(
                                "Ignore the typed filter and list every detected model again.",
                            )
                            .clicked()
                    {
                        filter.clear();
                    }
                });
                let needle = filter.trim().to_lowercase();
                let mut shown_count = 0usize;
                egui::ScrollArea::vertical()
                    .id_salt("detected-models")
                    .max_height(340.0)
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .show(ui, |ui| {
                        ui.set_min_width(530.0);
                        for m in &self.models {
                            if !needle.is_empty() && !m.to_lowercase().contains(&needle) {
                                continue;
                            }
                            if shown_count >= 300 {
                                ui.weak("… keep typing to narrow the list");
                                break;
                            }
                            shown_count += 1;
                            if ui.selectable_label(&current == m, m).clicked() {
                                picked = Some(Some(m.clone()));
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                        if shown_count == 0 && !self.models_loading {
                            if self.models.is_empty() {
                                ui.weak("No models detected yet — click refresh.");
                            } else {
                                ui.weak("No match. Type a provider/model and press Enter.");
                            }
                        }
                    });
            });
        self.model_popup_open = combo.inner.is_some();
        if self.model_popup_open {
            self.model_filter = filter.clone();
        } else {
            self.model_filter.clear();
        }
        combo.response.on_hover_text(
            "Model stored in the profile. Type any provider/model, pick one of the three recent \
             models, or choose from the detected catalog.",
        );

        if let Some(v) = typed {
            let v = v.trim().to_string();
            if let Some(p) = self.cur_mut() {
                p.model = if v.is_empty() { None } else { Some(v) };
            }
            self.dirty = true;
        }
        if let Some(v) = picked {
            let v = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(p) = self.cur_mut() {
                p.model = v.clone();
            }
            self.dirty = true;
            if let Some(m) = v {
                self.recent_models = models::remember(&m);
            }
        }
        refresh
    }

    fn start_measure(&mut self, all: bool) {
        if self.measuring {
            return;
        }
        let servers: Vec<ocstudio_core::Server> = self
            .inv
            .servers
            .iter()
            .filter(|s| all || !s.disabled)
            .cloned()
            .collect();
        if servers.is_empty() {
            self.status = "No servers to measure".into();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.measure_rx = Some(rx);
        self.measuring = true;
        self.status = format!(
            "Measuring {} server(s) — this can take a minute…",
            servers.len()
        );
        std::thread::spawn(move || {
            let mut cache = measure::load();
            for s in &servers {
                let m = measure::measure_server(s, Duration::from_secs(30));
                cache.servers.insert(s.name.clone(), m.clone());
                if tx.send(MeasureMsg::One(s.name.clone(), m)).is_err() {
                    return;
                }
            }
            let _ = measure::save(&cache);
            let _ = tx.send(MeasureMsg::Done(servers.len()));
        });
    }

    fn drain_measurements(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.measure_rx.take() else {
            return;
        };
        let mut keep = true;
        loop {
            match rx.try_recv() {
                Ok(MeasureMsg::One(name, m)) => {
                    if let Some(s) = self.inv.servers.iter_mut().find(|s| s.name == name) {
                        if m.error.is_none() {
                            s.tokens = m.tokens;
                            s.measured = true;
                        }
                    }
                    self.status = match m.error {
                        Some(e) => format!("{name}: {e}"),
                        None => format!("{name}: {} tokens ({} chars)", m.tokens, m.chars),
                    };
                }
                Ok(MeasureMsg::Done(n)) => {
                    self.measuring = false;
                    self.status = format!("Measured {n} server(s)");
                    keep = false;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.measuring = false;
                    keep = false;
                    break;
                }
            }
        }
        if keep {
            self.measure_rx = Some(rx);
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn run(&mut self, action: Action) {
        let result: Result<String> = (|| match action {
            Action::Refresh => {
                self.inv = inventory::scan(&self.cwd);
                self.reload_profiles();
                self.refresh_models();
                Ok(format!(
                    "Rescanned: {} skills, {} MCP servers; refreshing models",
                    self.inv.skills.len(),
                    self.inv.servers.len()
                ))
            }
            Action::New => {
                let n = self.profiles.len() + 1;
                let mut p = Profile::new(&format!("profile-{n}"));
                p.description = "New profile".into();
                profile::save(&p)?;
                self.reload_profiles();
                let idx = self
                    .profiles
                    .iter()
                    .position(|x| x.name == p.name)
                    .unwrap_or(0);
                self.select(idx);
                Ok(format!("Created {}", p.name))
            }
            Action::Clone => {
                let Some(src) = self.cur().cloned() else {
                    anyhow::bail!("no profile selected")
                };
                let mut p = src;
                p.name = format!("{}-copy", p.name);
                profile::save(&p)?;
                self.reload_profiles();
                let idx = self
                    .profiles
                    .iter()
                    .position(|x| x.name == p.name)
                    .unwrap_or(0);
                self.select(idx);
                Ok(format!("Cloned to {}", p.name))
            }
            Action::Delete => {
                let Some(p) = self.cur().cloned() else {
                    anyhow::bail!("no profile selected")
                };
                let _ = apply::remove_agent(&p);
                profile::delete(&p.name)?;
                self.reload_profiles();
                self.current = None;
                if !self.profiles.is_empty() {
                    self.select(0);
                }
                Ok("Deleted profile".into())
            }
            Action::Save | Action::Apply => {
                let Some(mut p) = self.cur().cloned() else {
                    anyhow::bail!("no profile selected")
                };
                let old = p.name.clone();
                p.name = self.name_draft.trim().to_string();
                p.validate()?;
                if p.name != old {
                    profile::delete(&old)?;
                    let _ = apply::remove_agent(&Profile {
                        name: old.clone(),
                        ..p.clone()
                    });
                }
                profile::save(&p)?;
                let report = apply::apply(&p, &self.inv)?;
                self.reload_profiles();
                let idx = self
                    .profiles
                    .iter()
                    .position(|x| x.name == p.name)
                    .unwrap_or(0);
                self.select(idx);
                self.dirty = false;
                if let Some(r) = ops::remember_profile_model(&p) {
                    self.recent_models = r;
                }
                if matches!(action, Action::Apply) {
                    Ok(format!(
                        "Applied: agent {} + runtime {}",
                        report.agent_file.display(),
                        report.runtime_dir.display()
                    ))
                } else {
                    Ok(format!("Saved {}", p.name))
                }
            }
            Action::Revert => {
                let Some(p) = self.cur().cloned() else {
                    anyhow::bail!("no profile selected")
                };
                apply::remove_agent(&p)?;
                Ok("Removed generated agent and runtime".into())
            }
        })();
        match result {
            Ok(msg) => self.status = msg,
            Err(e) => self.status = format!("Error: {e:#}"),
        }
    }

    fn start_launch(&mut self, mut request: launcher::LaunchRequest) {
        if self.launching {
            return;
        }

        let selected_profile = match request.profile_name.as_deref() {
            Some(name) => {
                let Some(index) = self
                    .profiles
                    .iter()
                    .position(|profile| profile.name == name)
                else {
                    self.status = format!("Error: profile '{name}' no longer exists");
                    return;
                };
                let mut selected = self.profiles[index].clone();
                if self.current == Some(index) {
                    let old_name = selected.name.clone();
                    selected.name = self.name_draft.trim().to_string();
                    if let Err(error) = selected.validate() {
                        self.status = format!("Error: {error:#}");
                        return;
                    }
                    if selected.name != old_name
                        && self
                            .profiles
                            .iter()
                            .any(|profile| profile.name == selected.name)
                    {
                        self.status =
                            format!("Error: a profile named '{}' already exists", selected.name);
                        return;
                    }
                    if let Err(error) = profile::save(&selected) {
                        self.status = format!("Error: save profile: {error:#}");
                        return;
                    }
                    if selected.name != old_name {
                        let _ = profile::delete(&old_name);
                        let _ = apply::remove_agent(&Profile {
                            name: old_name,
                            ..selected.clone()
                        });
                    }
                    self.profiles[index] = selected.clone();
                    self.name_draft = selected.name.clone();
                    self.dirty = false;
                    if let Some(recent) = ops::remember_profile_model(&selected) {
                        self.recent_models = recent;
                    }
                }
                request.profile_name = Some(selected.name.clone());
                Some(selected)
            }
            None => None,
        };

        let inventory = self.inv.clone();
        let launch_warning = selected_profile
            .as_ref()
            .and_then(|profile| profile.window_warning(&inventory));
        let (tx, rx) = std::sync::mpsc::channel();
        self.launch_rx = Some(rx);
        self.launching = true;
        self.status = "Preparing launch…".to_string();
        std::thread::spawn(move || {
            let result = (|| -> Result<String> {
                let directory = request
                    .session
                    .as_ref()
                    .map(|session| session.directory.clone())
                    .unwrap_or_else(|| request.project.canonical.clone());
                let args: Vec<String> = Vec::new();
                let plan = ops::LaunchPlan {
                    target: request.target,
                    project: &request.project,
                    session: request.session.as_ref(),
                    directory,
                    profile: selected_profile.as_ref(),
                    profile_mode: request.profile_mode,
                    mode: request.mode,
                    args: &args,
                };
                let outcome = ops::execute_launch(&plan, &inventory)?;
                let message = match outcome {
                    ops::LaunchOutcome::OpenedSession(id) => format!("Opened session {id}"),
                    ops::LaunchOutcome::CreatedSession(id) => {
                        let action = if request.mode == ops::LaunchMode::Fork {
                            "Forked session"
                        } else {
                            "Created session"
                        };
                        format!("{action} {id}")
                    }
                    ops::LaunchOutcome::StrictLaunched(terminal) => {
                        format!("Started strict isolated session in {terminal}")
                    }
                };
                Ok(match launch_warning {
                    Some(warning) => format!("{message} — warning: {warning}"),
                    None => message,
                })
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    fn drain_launch(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.launch_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(message)) => {
                self.launching = false;
                self.status = message;
            }
            Ok(Err(error)) => {
                self.launching = false;
                self.status = format!("Launch failed: {error}");
            }
            Err(TryRecvError::Empty) => {
                self.launch_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            Err(TryRecvError::Disconnected) => {
                self.launching = false;
                self.status = "Launch failed: worker stopped unexpectedly".to_string();
            }
        }
    }
    fn budget_bar(&self, ui: &mut egui::Ui) {
        let Some(p) = self.cur() else { return };
        let b = p.budget(&self.inv);
        let pct = b.percent.clamp(0.0, 1.0);
        let color = if b.percent > 0.8 {
            Color32::from_rgb(220, 80, 80)
        } else if b.percent > 0.55 {
            Color32::from_rgb(225, 170, 60)
        } else {
            Color32::from_rgb(90, 180, 110)
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Fixed prompt").strong())
                .on_hover_text(
                    "Tokens spent before the conversation starts: harness and tool signatures, \
                     the advertised skill catalog, MCP instruction blocks and AGENTS.md.",
                );
            ui.add(
                egui::ProgressBar::new(pct)
                    .desired_width(420.0)
                    .fill(color)
                    .text(format!(
                        "~{} / {}  ({:.0}%)",
                        b.total,
                        b.window,
                        b.percent * 100.0
                    )),
            )
            .on_hover_text(
                "Green < 55%, amber < 80%, red above. Above ~80% a small-context model may \
                 fail before it can answer.",
            );
            ui.label(format!(
                "base {} · skills {} · mcp {} · instr {}",
                b.base, b.skills, b.mcp, b.instructions
            ))
            .on_hover_text(
                "base = harness/tools (~2500); skills = advertised descriptions; \
                 mcp = measured or estimated instruction blocks; instr = AGENTS.md and extras.",
            );
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_measurements(ctx);
        self.drain_models(ctx);
        self.drain_test(ctx);
        self.drain_onboard(ctx);
        self.drain_provider(ctx);
        self.console.drain(ctx);
        self.drain_folder(ctx);
        self.launcher.drain(ctx);
        self.drain_launch(ctx);
        let mut action: Option<Action> = None;
        let mut measure_req: Option<bool> = None;
        let mut test_req: Option<String> = None;
        let mut pick_folder = false;
        let mut open_launcher = false;

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            let mut picked: Option<usize> = None;
            ui.horizontal(|ui| {
                ui.heading("OC Context Studio").on_hover_text(
                    "Choose what OpenCode advertises to the model, and see the token cost \
                     before the conversation starts.",
                );
                ui.separator();
                let label = self
                    .cur()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "(no profile)".into());
                let combo = egui::ComboBox::from_id_salt("profile-pick")
                    .selected_text(label)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        let mut choose = None;
                        for (i, p) in self.profiles.iter().enumerate() {
                            if ui
                                .selectable_label(self.current == Some(i), &p.name)
                                .on_hover_text(format!(
                                    "{} skills · {} MCP servers · window {}",
                                    p.skills.len(),
                                    p.servers.len(),
                                    p.model_context
                                ))
                                .clicked()
                            {
                                choose = Some(i);
                            }
                        }
                        if let Some(i) = choose {
                            picked = Some(i);
                        }
                    });
                combo.response.on_hover_text(
                    "Switch the profile being edited. Unsaved edits stay in the form.",
                );
                if let Some(i) = picked {
                    self.select(i);
                }
                if ui
                    .button("New")
                    .on_hover_text("Create an empty profile and select it.")
                    .clicked()
                {
                    action = Some(Action::New);
                }
                if ui
                    .button("Clone")
                    .on_hover_text("Duplicate the current profile under a new name.")
                    .clicked()
                {
                    action = Some(Action::Clone);
                }
                if ui
                    .button("Delete")
                    .on_hover_text(
                        "Delete the profile definition, its generated agent and its runtime \
                         directory. This cannot be undone.",
                    )
                    .clicked()
                {
                    action = Some(Action::Delete);
                }
                ui.separator();
                if ui
                    .button("Refresh")
                    .on_hover_text(
                        "Re-scan skills, MCP servers and instruction files, and refresh the \
                         detected model list.",
                    )
                    .clicked()
                {
                    action = Some(Action::Refresh);
                }
                if ui
                    .button("Providers")
                    .on_hover_text(
                        "Manage global model providers: scan localhost, probe an OpenAI- or \
                         Anthropic-compatible endpoint, test it, enable/disable it, and add \
                         or remove models in the native OpenCode config.",
                    )
                    .clicked()
                {
                    self.tab = Tab::Providers;
                }
                if ui
                    .button("Save")
                    .on_hover_text(
                        "Validate the name and model, write the profile, then generate the soft \
                         agent and the isolated runtime config.",
                    )
                    .clicked()
                {
                    action = Some(Action::Save);
                }
                if ui
                    .button("Apply")
                    .on_hover_text(
                        "Save and write the generated agent file and runtime directory without \
                         launching OpenCode.",
                    )
                    .clicked()
                {
                    action = Some(Action::Apply);
                }
                if ui
                    .small_button("Revert")
                    .on_hover_text(
                        "Remove the generated ocstudio-* agent and runtime directory. The profile \
                         definition itself is kept.",
                    )
                    .clicked()
                {
                    action = Some(Action::Revert);
                }
                ui.separator();
                if ui
                    .add_enabled(
                        !self.launching,
                        egui::Button::new(if self.launching { "Launching…" } else { "Launch…" }),
                    )
                    .on_hover_text(
                        "Browse OpenCode projects and sessions, then resume, fork, create, or apply a profile.",
                    )
                    .clicked()
                {
                    open_launcher = true;
                }
                let dir_hint = match self.cur().and_then(|p| p.launch_cwd.as_deref()) {
                    Some(dir) => format!(
                        "Profile-first launch directory: {dir}. The Launch… dialog uses its selected project/session. Click to change this path."
                    ),
                    None => "No profile-first launch directory set. The Launch… dialog uses its selected project/session. Click to choose a profile-first path."
                        .to_string(),
                };
                ui.add_enabled_ui(!self.folder_picking, |ui| {
                    if ui.small_button("Dir…").on_hover_text(dir_hint).clicked() {
                        pick_folder = true;
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Name").on_hover_text(
                    "Profile name. Used for the JSON file and ocstudio-<slug> agent.",
                );
                let name_resp =
                    ui.add(egui::TextEdit::singleline(&mut self.name_draft).desired_width(190.0));
                let name_changed = name_resp.changed();
                name_resp.on_hover_text(
                    "Letters, digits, '-', '_' and spaces. Renaming on Save also moves the \
                     generated agent.",
                );
                if name_changed {
                    self.dirty = true;
                }

                ui.label("Model").on_hover_text(
                    "Model recorded in the profile. The dropdown accepts free text and lists the \
                     three most recent models followed by everything `opencode models` reports.",
                );
                let refresh = self.model_picker(ui);
                if refresh {
                    self.refresh_models();
                }
                if self.models_loading {
                    ui.spinner().on_hover_text("Detecting reachable models…");
                }

                let model_now = self.cur().and_then(|p| p.model.clone()).unwrap_or_default();
                let can_test = models::valid_model(&model_now) && !self.testing;
                let test_btn = ui
                    .add_enabled(can_test, egui::Button::new("Test connection"))
                    .on_hover_text(
                        "Send a tiny prompt to this model through a minimal isolated config \
                         (no skills, no MCP, no project instructions). Shows the response, \
                         latency, tokens and cost.",
                    )
                    .on_disabled_hover_text(if self.testing {
                        "A connection test is already running."
                    } else {
                        "Enter a valid provider/model first."
                    });
                if test_btn.clicked() {
                    test_req = Some(model_now);
                }
                if let Some(r) = &self.test_result {
                    let (mark, color) = if r.ok {
                        ("✓", Color32::from_rgb(90, 180, 110))
                    } else {
                        ("✗", Color32::from_rgb(220, 80, 80))
                    };
                    ui.label(RichText::new(mark).color(color).strong())
                        .on_hover_text(format!(
                            "Last test: {} · {:.1}s · {} in / {} out · ${:.6}",
                            r.model,
                            r.elapsed_ms as f64 / 1000.0,
                            r.input_tokens,
                            r.output_tokens,
                            r.cost
                        ));
                }

                ui.label("Window").on_hover_text(
                    "Context window used for the budget bar. It does not select a model.",
                );
                let mut win = self.cur().map(|p| p.model_context).unwrap_or(128_000) as u64;
                let resp = ui
                    .add(
                        egui::DragValue::new(&mut win)
                            .range(4_000..=2_000_000)
                            .speed(1000),
                    )
                    .on_hover_text("Drag or type a token count. Presets are shortcuts.");
                if resp.changed() {
                    if let Some(p) = self.cur_mut() {
                        p.model_context = win as usize;
                    }
                    self.dirty = true;
                }
                for preset in [32_000usize, 128_000, 200_000, 1_000_000] {
                    if ui
                        .small_button(format!("{}k", preset / 1000))
                        .on_hover_text(format!("Set the budget window to {preset} tokens."))
                        .clicked()
                    {
                        if let Some(p) = self.cur_mut() {
                            p.model_context = preset;
                        }
                        self.dirty = true;
                    }
                }
                if !self.models.is_empty() {
                    let age = self
                        .models_updated
                        .map(models::human_age)
                        .unwrap_or_else(|| "unknown".to_string());
                    ui.small(format!("{} models", self.models.len()))
                        .on_hover_text(format!(
                            "Detected with `opencode models` ({age}). Refreshed in the background."
                        ));
                }
            });
        });

        egui::SidePanel::left("list")
            .default_width(190.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Profiles").strong())
                    .on_hover_text("Stored as JSON in ~/.config/ocstudio/profiles.");
                ui.separator();
                let mut choose = None;
                for (i, p) in self.profiles.iter().enumerate() {
                    let label = format!(
                        "{}\n{} skills · {} mcp",
                        p.name,
                        p.skills.len(),
                        p.servers.len()
                    );
                    if ui
                        .selectable_label(self.current == Some(i), label)
                        .on_hover_text(format!(
                            "{} skills, {} MCP servers\nmodel: {}\nwindow: {}",
                            p.skills.len(),
                            p.servers.len(),
                            p.model.as_deref().unwrap_or("(provider default)"),
                            p.model_context
                        ))
                        .clicked()
                    {
                        choose = Some(i);
                    }
                }
                if let Some(i) = choose {
                    self.select(i);
                }
                ui.add_space(8.0);
                ui.separator();
                let roots = self
                    .inv
                    .roots
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                ui.small(format!(
                    "Inventory: {} skills, {} servers\nScan root: {}",
                    self.inv.skills.len(),
                    self.inv.servers.len(),
                    self.cwd.display()
                ))
                .on_hover_text(format!("Skill roots scanned:\n{roots}"));
            });

        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.add_space(4.0);
            self.budget_bar(ui);
            ui.horizontal(|ui| {
                ui.separator();
                ui.label(&self.status)
                    .on_hover_text("Result of the last action or background job.");
                if self.dirty {
                    ui.label(RichText::new("(unsaved)").color(Color32::from_rgb(225, 170, 60)))
                        .on_hover_text(
                            "Changes are in the form only; Save, Apply or Launch writes them.",
                        );
                }
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Skills, "Skills")
                    .on_hover_text(
                        "Choose which skills the model may see. Unchecked skills are denied.",
                    );
                ui.selectable_value(&mut self.tab, Tab::Mcp, "MCP servers")
                    .on_hover_text("Choose which MCP servers contribute tools and instructions.");
                ui.selectable_value(&mut self.tab, Tab::Instructions, "Instructions")
                    .on_hover_text("Files merged into every request (AGENTS.md and extras).");
                ui.selectable_value(&mut self.tab, Tab::Findings, "Findings")
                    .on_hover_text("Waste and configuration problems detected by the doctor.");
                ui.selectable_value(&mut self.tab, Tab::Console, "Agent")
                    .on_hover_text(
                        "Natural-language agent console: a model drives ocstudio's tools, \
                         with approval for mutations.",
                    );
                ui.selectable_value(&mut self.tab, Tab::Providers, "Providers")
                    .on_hover_text(
                        "Manage global model providers, including local Basalt, Ollama, \
                         LM Studio and vLLM servers.",
                    );
            });
            ui.separator();

            if self.tab == Tab::Providers {
                self.providers_tab(ui);
                return;
            }
            if self.tab == Tab::Console {
                self.console.ui(ui);
                return;
            }

            if self.cur().is_none() {
                ui.label("Create or select a profile.")
                    .on_hover_text("Use New in the toolbar to create one.");
                return;
            }

            match self.tab {
                Tab::Console => {}
                Tab::Skills => {
                    ui.horizontal(|ui| {
                        ui.label("Filter")
                            .on_hover_text("Case-insensitive match on skill id and name.");
                        ui.text_edit_singleline(&mut self.skill_filter)
                            .on_hover_text("Narrow the list without changing the selection.");
                        if ui
                            .button("All")
                            .on_hover_text(
                                "Select every skill in the inventory, including compatibility \
                                 imports and skills denied globally.",
                            )
                            .clicked()
                        {
                            let ids: Vec<String> =
                                self.inv.skills.iter().map(|s| s.id.clone()).collect();
                            if let Some(p) = self.cur_mut() {
                                p.skills = ids;
                            }
                            self.dirty = true;
                        }
                        if ui
                            .button("None")
                            .on_hover_text("Clear every skill from this profile.")
                            .clicked()
                        {
                            if let Some(p) = self.cur_mut() {
                                p.skills.clear();
                            }
                            self.dirty = true;
                        }
                        if ui
                            .button("Add skill…")
                            .on_hover_text(
                                "Onboard a skill from a local path, an HTTPS URL or \
                                 github:owner/repo[/path] into the native OpenCode skills root.",
                            )
                            .clicked()
                        {
                            self.onboard = Some(OnboardState::skill());
                        }
                        let total: usize = self
                            .cur()
                            .map(|p| p.selected_skills(&self.inv).iter().map(|s| s.tokens).sum())
                            .unwrap_or(0);
                        ui.label(format!("selected ≈ {} tokens", total))
                            .on_hover_text(
                                "Advertised description cost of the selected skills, before any \
                                 conversation.",
                            );
                    });
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let inv = &self.inv;
                            let Some(pi) = self.current else { return };
                            let p = &mut self.profiles[pi];
                            let filter = self.skill_filter.to_lowercase();
                            let mut shown = 0;
                            for s in &inv.skills {
                                if !filter.is_empty()
                                    && !s.id.to_lowercase().contains(&filter)
                                    && !s.name.to_lowercase().contains(&filter)
                                {
                                    continue;
                                }
                                if shown >= 400 {
                                    ui.label("... more (use the filter)");
                                    break;
                                }
                                shown += 1;
                                ui.horizontal(|ui| {
                                    let mut on = p.skills.contains(&s.id);
                                    let changed = ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text(format!(
                                            "Include '{}' in this profile (source: {}).",
                                            s.id, s.source
                                        ))
                                        .changed();
                                    if changed {
                                        if on {
                                            p.skills.push(s.id.clone());
                                        } else {
                                            p.skills.retain(|x| x != &s.id);
                                        }
                                        self.dirty = true;
                                    }
                                    let cost = if s.policy_denied {
                                        "  pol".into()
                                    } else if s.advertised() {
                                        format!("{:>5}", s.tokens)
                                    } else {
                                        "  hid".into()
                                    };
                                    ui.monospace(cost).on_hover_text(if s.policy_denied {
                                        "Blocked by a native policy; removed regardless of profile selection."
                                    } else if s.advertised() {
                                        "Estimated description cost in the advertised catalog."
                                    } else {
                                        "Not advertised (auto-invoke disabled or no description); \
                                         still loadable by id."
                                    });
                                    ui.monospace(format!("{:<30}", s.id));
                                    ui.small(format!("[{}]", s.source)).on_hover_text(format!(
                                        "Discovered in the '{}' skill root.",
                                        s.source
                                    ));
                                    if s.globally_denied {
                                        ui.small(
                                            RichText::new("denied globally")
                                                .color(Color32::from_rgb(225, 170, 60)),
                                        )
                                        .on_hover_text(
                                            "A global permission rule denies this skill. Selecting \
                                             it in the profile re-enables it for this profile.",
                                        );
                                    }
                                    let text = if s.description.chars().count() > 90 {
                                        format!(
                                            "{}…",
                                            s.description.chars().take(90).collect::<String>()
                                        )
                                    } else {
                                        s.description.clone()
                                    };
                                    ui.label(text).on_hover_text(format!(
                                        "{}\n\n{}",
                                        s.description,
                                        s.path.display()
                                    ));
                                });
                            }
                        });
                }
                Tab::Mcp => {
                    ui.horizontal(|ui| {
                        ui.label("Filter")
                            .on_hover_text("Match on the server name.");
                        ui.text_edit_singleline(&mut self.server_filter)
                            .on_hover_text("Narrow the list without changing the selection.");
                        if ui
                            .button("None")
                            .on_hover_text("Clear every MCP server from this profile.")
                            .clicked()
                        {
                            if let Some(p) = self.cur_mut() {
                                p.servers.clear();
                            }
                            self.dirty = true;
                        }
                        if ui
                            .button("Add MCP…")
                            .on_hover_text(
                                "Onboard a remote (HTTP) or local (stdio) MCP server into the \
                                 native OpenCode config (disabled by default).",
                            )
                            .clicked()
                        {
                            self.onboard = Some(OnboardState::mcp());
                        }
                        let enabled_btn = ui
                            .add_enabled(!self.measuring, egui::Button::new("Measure enabled"))
                            .on_hover_text(
                                "Probe each globally enabled server with a real JSON-RPC \
                                 initialize and cache its instruction cost.",
                            )
                            .on_disabled_hover_text("A measurement run is already in progress.");
                        let all_btn = ui
                            .add_enabled(!self.measuring, egui::Button::new("Measure all"))
                            .on_hover_text(
                                "Probe every configured server, including servers disabled in \
                                 the global config.",
                            )
                            .on_disabled_hover_text("A measurement run is already in progress.");
                        if enabled_btn.clicked() {
                            measure_req = Some(false);
                        }
                        if all_btn.clicked() {
                            measure_req = Some(true);
                        }
                        if self.measuring {
                            ui.spinner().on_hover_text("Measuring MCP servers…");
                        }
                        ui.small("Unselected servers are denied by the profile (tools blocked); strict mode also disables their connections.")
                            .on_hover_text(
                                "The runtime config writes `disabled: true` for every server not \
                                 selected, so it neither connects nor contributes instructions.",
                            );
                    });
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let inv = &self.inv;
                            let Some(pi) = self.current else { return };
                            let p = &mut self.profiles[pi];
                            let filter = self.server_filter.to_lowercase();
                            for s in &inv.servers {
                                if !filter.is_empty() && !s.name.to_lowercase().contains(&filter) {
                                    continue;
                                }
                                ui.horizontal(|ui| {
                                    let mut on = p.servers.contains(&s.name);
                                    let changed = ui
                                        .checkbox(&mut on, "")
                                        .on_hover_text(format!(
                                            "Enable '{}' in this profile. Disabling it also \
                                             removes its instruction block.",
                                            s.name
                                        ))
                                        .changed();
                                    if changed {
                                        if on {
                                            p.servers.push(s.name.clone());
                                            p.hard_off.retain(|x| x != &s.name);
                                        } else {
                                            p.servers.retain(|x| x != &s.name);
                                            if !p.hard_off.contains(&s.name) {
                                                p.hard_off.push(s.name.clone());
                                            }
                                        }
                                        self.dirty = true;
                                    }
                                    ui.monospace(format!("{:<22}", s.name));
                                    ui.small(format!("[{}]", s.kind)).on_hover_text(
                                        if s.kind == "remote" {
                                            "Remote Streamable HTTP MCP server."
                                        } else {
                                            "Local stdio MCP server."
                                        },
                                    );
                                    if s.disabled {
                                        ui.small(RichText::new("[disabled]").color(
                                            Color32::from_rgb(180, 140, 80),
                                        ))
                                        .on_hover_text(
                                            "Disabled in the native OpenCode config. Enable it \
                                             with `ocstudio-cli mcp enable NAME` (or edit the \
                                             config); strict profiles can still enable it.",
                                        );
                                    }
                                    let cost = if s.measured {
                                        format!("{:>5}t", s.tokens)
                                    } else {
                                        format!("~{:>4}t", s.tokens)
                                    };
                                    ui.monospace(cost).on_hover_text(if s.measured {
                                        "Measured from the server's initialize response."
                                    } else {
                                        "Estimate (120 tokens). Click Measure for the real cost."
                                    });
                                    if s.disabled {
                                        ui.small(
                                            RichText::new("globally off").color(Color32::GRAY),
                                        )
                                        .on_hover_text(
                                            "Disabled in the global config. Selecting it here \
                                             enables it for this profile only.",
                                        );
                                    }
                                    ui.label(&s.target).on_hover_text(&s.target);
                                });
                            }
                        });
                }
                Tab::Instructions => {
                    ui.label("Files merged into every request for this project:")
                        .on_hover_text(
                            "Discovered AGENTS.md files (global and from the current directory \
                             upward) for this project.",
                        );
                    for f in &self.inv.instruction_files {
                        ui.monospace(format!(
                            "{:>6}  {}",
                            ocstudio_core::approx_tokens(
                                &std::fs::read_to_string(f).unwrap_or_default()
                            ),
                            f.display()
                        ))
                        .on_hover_text("Estimated token cost of this instruction file.");
                    }
                    ui.add_space(8.0);
                    ui.small(format!(
                        "Total ≈ {} tokens (counted in the budget).",
                        self.inv.instruction_tokens
                    ))
                    .on_hover_text("Ambient instructions are paid for on every request.");
                    ui.add_space(8.0);
                    ui.label("Extra instruction files for this profile:")
                        .on_hover_text(
                            "Absolute paths or ~/... added to the generated runtime config's \
                             `instructions` array.",
                        );
                    let Some(pi) = self.current else { return };
                    let p = &mut self.profiles[pi];
                    let mut remove = None;
                    for (i, x) in p.extra_instructions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("x")
                                .on_hover_text("Remove this file from the profile.")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            ui.monospace(x).on_hover_text("Extra instruction file.");
                        });
                    }
                    if let Some(i) = remove {
                        p.extra_instructions.remove(i);
                        self.dirty = true;
                    }
                    let mut new = String::new();
                    ui.horizontal(|ui| {
                        let resp = ui
                            .add(
                                egui::TextEdit::singleline(&mut new)
                                    .hint_text("~/notes/rules.md")
                                    .desired_width(360.0),
                            )
                            .on_hover_text(
                                "Type a path and press Enter (or click away) to add it.",
                            );
                        if resp.lost_focus() && !new.is_empty() {
                            p.extra_instructions.push(new);
                            self.dirty = true;
                        }
                    });
                }
                Tab::Findings => {
                    let findings = doctor(&self.inv, self.cur());
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for f in findings {
                                let (tag, color, help) = match f.level {
                                    Level::Info => (
                                        "info",
                                        Color32::GRAY,
                                        "Informational: worth knowing, not urgent.",
                                    ),
                                    Level::Warn => (
                                        "warn",
                                        Color32::from_rgb(225, 170, 60),
                                        "Warning: costs context or is easy to get wrong.",
                                    ),
                                    Level::Critical => (
                                        "CRIT",
                                        Color32::from_rgb(220, 80, 80),
                                        "Critical: likely to break small-context models.",
                                    ),
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!("[{tag}]")).color(color).strong(),
                                    )
                                    .on_hover_text(help);
                                    ui.label(RichText::new(f.title).strong());
                                });
                                ui.label(f.detail);
                                ui.add_space(6.0);
                            }
                        });
                }
                Tab::Providers => {}
            }
        });

        if self.test_window {
            let mut open = true;
            let mut close = false;
            let mut retest: Option<String> = None;
            egui::Window::new("Model connection test")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_width(560.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if self.testing {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("Testing {}", self.test_model));
                        });
                        ui.label(
                            "A tiny prompt is sent through a minimal isolated config: no skills, \
                             no MCP servers, no project instructions. This can take up to 90 \
                             seconds.",
                        )
                        .on_hover_text(
                            "Runs `opencode run --standalone` with a temporary config directory; \
                             profiles and the global config are not modified. The temporary \
                             session is archived and deleted afterwards.",
                        );
                    } else if let Some(r) = &self.test_result {
                        let (head, color) = if r.ok {
                            ("Connected", Color32::from_rgb(90, 180, 110))
                        } else {
                            ("Connection failed", Color32::from_rgb(220, 80, 80))
                        };
                        ui.label(RichText::new(head).strong().color(color));
                        ui.label(format!(
                            "{}  ·  {:.1}s  ·  {} in / {} out  ·  ${:.6}",
                            r.model,
                            r.elapsed_ms as f64 / 1000.0,
                            r.input_tokens,
                            r.output_tokens,
                            r.cost
                        ))
                        .on_hover_text(
                            "Tokens and cost are for the test prompt only; a real session also \
                             pays the profile's fixed prompt.",
                        );
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                if r.ok {
                                    ui.label(RichText::new(r.text.trim()).monospace());
                                } else {
                                    ui.label(
                                        RichText::new(r.error.trim())
                                            .monospace()
                                            .color(Color32::from_rgb(220, 80, 80)),
                                    );
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .button("Test again")
                                .on_hover_text("Run the same connection test again.")
                                .clicked()
                            {
                                retest = Some(r.model.clone());
                            }
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                        });
                    } else {
                        ui.label("No result yet.");
                    }
                });
            if close || !open {
                self.test_window = false;
            }
            if let Some(m) = retest {
                self.start_test(m);
            }
        }

        if self.onboard.is_some() {
            let mut open = true;
            let mut close = false;
            let mut start = false;
            if let Some(o) = &mut self.onboard {
                let title = match o.kind {
                    OnboardKind::Skill => "Onboard skill",
                    OnboardKind::Mcp => "Onboard MCP server",
                };
                egui::Window::new(title)
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(true)
                    .default_width(580.0)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        match o.kind {
                            OnboardKind::Skill => {
                                ui.label("Source").on_hover_text(
                                    "A local directory containing SKILL.md, a local .md file, an \
                                     HTTPS URL to SKILL.md, or github:owner/repo[/path].",
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut o.source)
                                        .hint_text(
                                            "https://…/SKILL.md  ·  /path/to/skill  ·  \
                                             github:owner/repo/path",
                                        )
                                        .desired_width(540.0),
                                );
                                ui.horizontal(|ui| {
                                    ui.label("ID (optional)").on_hover_text(
                                        "Defaults to the source name, slugified. It becomes the \
                                         directory name and the OpenCode skill id.",
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut o.id)
                                            .hint_text("my-skill")
                                            .desired_width(180.0),
                                    );
                                    ui.checkbox(&mut o.force, "Overwrite").on_hover_text(
                                        "Replace an existing native skill with the same id.",
                                    );
                                });
                                ui.separator();
                                ui.small(
                                    "Installs into the native OpenCode skills root \
                                     (~/.config/opencode/skills). Select it in a profile to make \
                                     it visible to the native profile agent.",
                                );
                            }
                            OnboardKind::Mcp => {
                                ui.horizontal(|ui| {
                                    ui.label("Name")
                                        .on_hover_text("Unique name: letters, digits, '-', '_'.");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut o.name)
                                            .hint_text("my-server")
                                            .desired_width(180.0),
                                    );
                                    ui.checkbox(&mut o.force, "Overwrite").on_hover_text(
                                        "Replace an existing managed server with the same name.",
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut o.remote, true, "Remote (HTTP)")
                                        .on_hover_text("Streamable HTTP MCP endpoint.");
                                    ui.radio_value(&mut o.remote, false, "Local (stdio)")
                                        .on_hover_text(
                                            "A command OpenCode starts for the session.",
                                        );
                                });
                                if o.remote {
                                    ui.label("URL").on_hover_text(
                                        "https://… is recommended; http:// is accepted.",
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut o.url)
                                            .hint_text("https://example.com/mcp")
                                            .desired_width(540.0),
                                    );
                                    ui.label("Headers (KEY=VALUE per line)").on_hover_text(
                                        "Sent with every request. Prefer {env:NAME} placeholders \
                                         over pasting tokens.",
                                    );
                                    ui.add(
                                        egui::TextEdit::multiline(&mut o.extra)
                                            .desired_rows(3)
                                            .desired_width(540.0)
                                            .hint_text("Authorization=Bearer {env:TOKEN}"),
                                    );
                                } else {
                                    ui.label("Command").on_hover_text(
                                        "Command and arguments separated by spaces. Quoting is \
                                         not interpreted.",
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut o.command)
                                            .hint_text("npx -y @scope/server")
                                            .desired_width(540.0),
                                    );
                                    ui.label("Environment (KEY=VALUE per line)").on_hover_text(
                                        "Extra environment variables for the server process.",
                                    );
                                    ui.add(
                                        egui::TextEdit::multiline(&mut o.extra)
                                            .desired_rows(3)
                                            .desired_width(540.0)
                                            .hint_text("API_KEY={env:API_KEY}"),
                                    );
                                    ui.label("Working directory (optional)").on_hover_text(
                                        "Relative paths resolve from the workspace.",
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut o.cwd)
                                            .hint_text(".")
                                            .desired_width(220.0),
                                    );
                                }
                                ui.separator();
                                ui.small(
                                    "Adds to the native OpenCode config \
                                     (~/.config/opencode/opencode.jsonc), disabled by default. \
                                     Enable it with `ocstudio-cli mcp enable NAME`.",
                                );
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            let label = match o.kind {
                                OnboardKind::Skill => "Install skill",
                                OnboardKind::Mcp => "Add server",
                            };
                            if ui.add_enabled(!o.busy, egui::Button::new(label)).clicked() {
                                start = true;
                            }
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                            if o.busy {
                                ui.spinner();
                                ui.label("Working…");
                            }
                        });
                        if let Some(r) = &o.result {
                            ui.separator();
                            let color = if o.error {
                                Color32::from_rgb(220, 80, 80)
                            } else {
                                Color32::from_rgb(90, 180, 110)
                            };
                            ui.label(RichText::new(r).color(color));
                        }
                    });
            }
            if close || !open {
                self.onboard = None;
            }
            if start {
                self.start_onboard();
            }
        }

        if let Some(m) = test_req {
            self.start_test(m);
        }
        if let Some(all) = measure_req {
            self.start_measure(all);
        }
        if pick_folder {
            self.start_folder_pick();
        }
        if let Some(a) = action {
            self.run(a);
        }
        if open_launcher {
            self.launcher.open(self.launch_target);
        }
        if let Some(request) =
            self.launcher
                .show(ctx, &self.profiles, &self.inv, self.desktop_available)
        {
            self.launch_target = request.target;
            self.start_launch(request);
        }
    }
}
