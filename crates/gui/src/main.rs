use anyhow::Result;
use eframe::egui;
use egui::{Color32, RichText};
use ocstudio_core::doctor::{doctor, Level};
use ocstudio_core::measure::{self, Measurement};
use ocstudio_core::{apply, inventory, profile, Inventory, Profile};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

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

enum Action {
    Save,
    Apply,
    Launch,
    New,
    Clone,
    Delete,
    Revert,
    Refresh,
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
}

impl App {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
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
        };
        app.reload_profiles();
        if app.profiles.is_empty() {
            let mut full = Profile::full(&app.inv);
            full.name = "full".into();
            full.description = "Everything you curated globally".into();
            let mut lean = Profile::lean(&app.inv);
            lean.name = "lean".into();
            lean.description = "No MCP, three skills - for small windows".into();
            lean.model_context = 32_000;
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
        if let Some(name) = want {
            if let Some(i) = app.profiles.iter().position(|p| p.name == name) {
                app.select(i);
                return app;
            }
            app.status = format!("Profile '{name}' not found; selected the first one");
        }
        app.select(0);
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
        }
    }

    fn cur(&self) -> Option<&Profile> {
        self.current.and_then(|i| self.profiles.get(i))
    }

    fn cur_mut(&mut self) -> Option<&mut Profile> {
        self.current.and_then(move |i| self.profiles.get_mut(i))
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
                Ok(format!(
                    "Rescanned: {} skills, {} MCP servers",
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
                let Some(mut p) = self.cur().cloned() else {
                    anyhow::bail!("no profile selected")
                };
                let _ = apply::remove_agent(&p);
                profile::delete(&p.name)?;
                p.name.clear();
                self.reload_profiles();
                self.current = None;
                if !self.profiles.is_empty() {
                    self.select(0);
                }
                Ok("Deleted profile".into())
            }
            Action::Save | Action::Apply | Action::Launch => {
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
                match action {
                    Action::Launch => {
                        apply::launch(&p, &self.inv, &[], false)?;
                        Ok(format!("Launched {} in a private server", p.name))
                    }
                    Action::Apply => Ok(format!(
                        "Applied: agent {} + runtime {}",
                        report.agent_file.display(),
                        report.runtime_dir.display()
                    )),
                    _ => Ok(format!("Saved {}", p.name)),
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
            ui.label(RichText::new("Fixed prompt").strong());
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
            );
            ui.label(format!(
                "base {} · skills {} · mcp {} · instr {}",
                b.base, b.skills, b.mcp, b.instructions
            ));
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_measurements(ctx);
        let mut action: Option<Action> = None;
        let mut measure_req: Option<bool> = None;

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            let mut picked: Option<usize> = None;
            ui.horizontal(|ui| {
                ui.heading("OC Context Studio");
                ui.separator();
                let label = self
                    .cur()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "(no profile)".into());
                egui::ComboBox::from_id_salt("profile-pick")
                    .selected_text(label)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        let mut choose = None;
                        for (i, p) in self.profiles.iter().enumerate() {
                            if ui
                                .selectable_label(self.current == Some(i), &p.name)
                                .clicked()
                            {
                                choose = Some(i);
                            }
                        }
                        if let Some(i) = choose {
                            picked = Some(i);
                        }
                    });
                if let Some(i) = picked {
                    self.select(i);
                }
                if ui.button("New").clicked() {
                    action = Some(Action::New);
                }
                if ui.button("Clone").clicked() {
                    action = Some(Action::Clone);
                }
                if ui.button("Delete").clicked() {
                    action = Some(Action::Delete);
                }
                ui.separator();
                if ui.button("Refresh").clicked() {
                    action = Some(Action::Refresh);
                }
                if ui.button("Save").clicked() {
                    action = Some(Action::Save);
                }
                if ui.button("Apply").clicked() {
                    action = Some(Action::Apply);
                }
                if ui.button("Launch").clicked() {
                    action = Some(Action::Launch);
                }
                if ui
                    .small_button("Revert")
                    .on_hover_text("Remove the generated agent and runtime directory")
                    .clicked()
                {
                    action = Some(Action::Revert);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Name");
                if ui
                    .add(egui::TextEdit::singleline(&mut self.name_draft).desired_width(200.0))
                    .changed()
                {
                    self.dirty = true;
                }
                ui.label("Model");
                let mut model = self.cur().and_then(|p| p.model.clone()).unwrap_or_default();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut model)
                            .hint_text("provider/model")
                            .desired_width(240.0),
                    )
                    .changed()
                {
                    if let Some(p) = self.cur_mut() {
                        p.model = if model.trim().is_empty() {
                            None
                        } else {
                            Some(model)
                        };
                    }
                    self.dirty = true;
                }
                ui.label("Window");
                let mut win = self.cur().map(|p| p.model_context).unwrap_or(128_000) as u64;
                if ui
                    .add(
                        egui::DragValue::new(&mut win)
                            .range(4_000..=2_000_000)
                            .speed(1000),
                    )
                    .changed()
                {
                    if let Some(p) = self.cur_mut() {
                        p.model_context = win as usize;
                    }
                    self.dirty = true;
                }
                for preset in [32_000usize, 128_000, 200_000, 1_000_000] {
                    if ui.small_button(format!("{}k", preset / 1000)).clicked() {
                        if let Some(p) = self.cur_mut() {
                            p.model_context = preset;
                        }
                        self.dirty = true;
                    }
                }
            });
        });

        egui::SidePanel::left("list")
            .default_width(190.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Profiles").strong());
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
                ui.small(format!(
                    "Inventory: {} skills, {} servers\nScan root: {}",
                    self.inv.skills.len(),
                    self.inv.servers.len(),
                    self.cwd.display()
                ));
            });

        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.add_space(4.0);
            self.budget_bar(ui);
            ui.horizontal(|ui| {
                ui.separator();
                ui.label(&self.status);
                if self.dirty {
                    ui.label(RichText::new("(unsaved)").color(Color32::from_rgb(225, 170, 60)));
                }
            });
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Skills, "Skills");
                ui.selectable_value(&mut self.tab, Tab::Mcp, "MCP servers");
                ui.selectable_value(&mut self.tab, Tab::Instructions, "Instructions");
                ui.selectable_value(&mut self.tab, Tab::Findings, "Findings");
            });
            ui.separator();

            if self.cur().is_none() {
                ui.label("Create or select a profile.");
                return;
            }

            match self.tab {
                Tab::Skills => {
                    ui.horizontal(|ui| {
                        ui.label("Filter");
                        ui.text_edit_singleline(&mut self.skill_filter);
                        if ui.button("All").clicked() {
                            let ids: Vec<String> =
                                self.inv.skills.iter().map(|s| s.id.clone()).collect();
                            if let Some(p) = self.cur_mut() {
                                p.skills = ids;
                            }
                            self.dirty = true;
                        }
                        if ui.button("None").clicked() {
                            if let Some(p) = self.cur_mut() {
                                p.skills.clear();
                            }
                            self.dirty = true;
                        }
                        let total: usize = self
                            .cur()
                            .map(|p| p.selected_skills(&self.inv).iter().map(|s| s.tokens).sum())
                            .unwrap_or(0);
                        ui.label(format!("selected ≈ {} tokens", total));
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
                                    let cb = ui.checkbox(&mut on, "");
                                    if cb.changed() {
                                        if on {
                                            p.skills.push(s.id.clone());
                                        } else {
                                            p.skills.retain(|x| x != &s.id);
                                        }
                                        self.dirty = true;
                                    }
                                    let cost = if s.autoinvoke {
                                        format!("{:>5}", s.tokens)
                                    } else {
                                        "  hid".into()
                                    };
                                    ui.monospace(cost);
                                    ui.monospace(format!("{:<30}", s.id));
                                    ui.small(format!("[{}]", s.source));
                                    if s.globally_denied {
                                        ui.small(
                                            RichText::new("denied globally")
                                                .color(Color32::from_rgb(225, 170, 60)),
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
                                    ui.label(text).on_hover_text(&s.description);
                                });
                            }
                        });
                }
                Tab::Mcp => {
                    ui.horizontal(|ui| {
                        ui.label("Filter");
                        ui.text_edit_singleline(&mut self.server_filter);
                        if ui.button("None").clicked() {
                            if let Some(p) = self.cur_mut() {
                                p.servers.clear();
                            }
                            self.dirty = true;
                        }
                        let measure_enabled = ui
                            .add_enabled(!self.measuring, egui::Button::new("Measure enabled"))
                            .clicked();
                        let measure_all = ui
                            .add_enabled(!self.measuring, egui::Button::new("Measure all"))
                            .clicked();
                        if measure_enabled {
                            measure_req = Some(false);
                        }
                        if measure_all {
                            measure_req = Some(true);
                        }
                        if self.measuring {
                            ui.spinner();
                        }
                        ui.small("Unselected servers are disabled in the launched profile.");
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
                                    if ui.checkbox(&mut on, "").changed() {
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
                                    ui.small(format!("[{}]", s.kind));
                                    let cost = if s.measured {
                                        format!("{:>5}t", s.tokens)
                                    } else {
                                        format!("~{:>4}t", s.tokens)
                                    };
                                    ui.monospace(cost).on_hover_text(if s.measured {
                                        "measured from the server's initialize response"
                                    } else {
                                        "estimate — click Measure"
                                    });
                                    if s.disabled {
                                        ui.small(
                                            RichText::new("globally off").color(Color32::GRAY),
                                        );
                                    }
                                    ui.label(&s.target).on_hover_text(&s.target);
                                });
                            }
                        });
                }
                Tab::Instructions => {
                    ui.label("Files merged into every request for this project:");
                    for f in &self.inv.instruction_files {
                        ui.monospace(format!(
                            "{:>6}  {}",
                            ocstudio_core::approx_tokens(
                                &std::fs::read_to_string(f).unwrap_or_default()
                            ),
                            f.display()
                        ));
                    }
                    ui.add_space(8.0);
                    ui.small(format!(
                        "Total ≈ {} tokens (counted in the budget).",
                        self.inv.instruction_tokens
                    ));
                    ui.add_space(8.0);
                    ui.label("Extra instruction files for this profile:");
                    let Some(pi) = self.current else { return };
                    let p = &mut self.profiles[pi];
                    let mut remove = None;
                    for (i, x) in p.extra_instructions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("x").clicked() {
                                remove = Some(i);
                            }
                            ui.monospace(x);
                        });
                    }
                    if let Some(i) = remove {
                        p.extra_instructions.remove(i);
                        self.dirty = true;
                    }
                    let mut new = String::new();
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut new)
                                    .hint_text("~/notes/rules.md")
                                    .desired_width(360.0),
                            )
                            .lost_focus()
                            && !new.is_empty()
                        {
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
                                let (tag, color) = match f.level {
                                    Level::Info => ("info", Color32::GRAY),
                                    Level::Warn => ("warn", Color32::from_rgb(225, 170, 60)),
                                    Level::Critical => ("CRIT", Color32::from_rgb(220, 80, 80)),
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!("[{tag}]")).color(color).strong(),
                                    );
                                    ui.label(RichText::new(f.title).strong());
                                });
                                ui.label(f.detail);
                                ui.add_space(6.0);
                            }
                        });
                }
            }
        });

        if let Some(all) = measure_req {
            self.start_measure(all);
        }
        if let Some(a) = action {
            self.run(a);
        }
    }
}
