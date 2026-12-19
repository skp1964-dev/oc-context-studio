use anyhow::Result;
use eframe::egui;
use egui::{Color32, RichText};
use ocstudio_core::config_edit;
use ocstudio_core::doctor::{doctor, Level};
use ocstudio_core::library::{self, InstalledSkill};
use ocstudio_core::measure::{self, Measurement};
use ocstudio_core::models;
use ocstudio_core::{apply, inventory, ops, profile, Inventory, Profile};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

mod launcher;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("usage: ocstudio [--profile NAME] [--tab skills|mcp|instructions|findings]");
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

enum Action {
    Save,
    Apply,
    New,
    Clone,
    Delete,
    Revert,
    Refresh,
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
    folder_rx: Option<Receiver<Option<PathBuf>>>,
    folder_picking: bool,
    launch_target: apply::LaunchTarget,
    desktop_available: bool,
    launcher: launcher::LauncherState,
    launch_rx: Option<Receiver<Result<String, String>>>,
    launching: bool,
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
            models: cache.models,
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
            folder_rx: None,
            folder_picking: false,

            launch_target: apply::LaunchTarget::OpenCode,
            desktop_available: apply::opencode_desktop_bin().is_some(),
            launcher: launcher::LauncherState::default(),
            launch_rx: None,
            launching: false,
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
                            "Added '{name}' to ~/.config/ocstudio/library/mcp.json"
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
                Ok(match outcome {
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
        self.drain_folder(ctx);
        self.launcher.drain(ctx);
        self.drain_launch(ctx);
        let mut action: Option<Action> = None;
        let mut measure_req: Option<bool> = None;
        let mut test_req: Option<String> = None;
        let mut export_req: Option<String> = None;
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
            });
            ui.separator();

            if self.cur().is_none() {
                ui.label("Create or select a profile.")
                    .on_hover_text("Use New in the toolbar to create one.");
                return;
            }

            match self.tab {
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
                                 github:owner/repo[/path] into the managed library.",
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
                                 managed library.",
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
                        ui.small("Unselected servers are disabled in the launched profile.")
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
                                    if s.source == "managed" {
                                        ui.small(RichText::new("[managed]").color(
                                            Color32::from_rgb(90, 180, 110),
                                        ))
                                        .on_hover_text(
                                            "Onboarded into ~/.config/ocstudio/library; the global \
                                             OpenCode config is unchanged.",
                                        );
                                        if ui
                                            .small_button("export")
                                            .on_hover_text(
                                                "Copy this server into the global OpenCode config as \
                                                 disabled (no context cost). The config is backed up \
                                                 first; use the CLI with --force to replace an \
                                                 existing entry or --enable to activate it.",
                                            )
                                            .clicked()
                                        {
                                            export_req = Some(s.name.clone());
                                        }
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
                                        "Replace an existing managed skill with the same id.",
                                    );
                                });
                                ui.separator();
                                ui.small(
                                    "Installs into ~/.config/ocstudio/library/skills. OpenCode's \
                                     global config is not modified; select it in a profile to use it.",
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
                                        .on_hover_text("A command OpenCode starts for the session.");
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
                                    "Stored in ~/.config/ocstudio/library/mcp.json and used by \
                                     profiles launched here; the global config is not modified.",
                                );
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            let label = match o.kind {
                                OnboardKind::Skill => "Install skill",
                                OnboardKind::Mcp => "Add server",
                            };
                            if ui
                                .add_enabled(!o.busy, egui::Button::new(label))
                                .clicked()
                            {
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

        if let Some(name) = export_req {
            match config_edit::export_mcp(&name, false, false) {
                Ok(path) => {
                    self.status = format!("Exported {name} to {} (disabled)", path.display());
                }
                Err(e) => self.status = format!("Export failed: {e:#}"),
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
