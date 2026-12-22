//! In-app agent console panel.
//!
//! The model runs on a worker thread: the egui render loop only drains
//! channel messages. Mutating tools ask for approval through the same
//! channels, so the worker blocks while the user decides.

use egui::{Color32, RichText};
use ocstudio_core::{agent_api, agent_loop, llm, providers};
use std::sync::mpsc::{self, Receiver, Sender};

enum Msg {
    Tool {
        name: String,
        ok: bool,
        preview: String,
    },
    Approval {
        name: String,
        arguments: String,
    },
    Final {
        text: String,
        steps: usize,
        usage: llm::Usage,
    },
    Error(String),
}

#[derive(Clone, Copy)]
enum Kind {
    User,
    Assistant,
    Tool(bool),
    Error,
    Info,
}

/// Console state owned by the main app.
pub struct ConsoleTab {
    model: String,
    input: String,
    entries: Vec<(Kind, String)>,
    working: bool,
    pending: Option<String>,
    approvals: Option<Sender<bool>>,
    rx: Option<Receiver<Msg>>,
    allow_mutations: bool,
}

impl Default for ConsoleTab {
    fn default() -> Self {
        let model = std::env::var("OPENCODE_MODEL").unwrap_or_default();
        let mut tab = Self {
            model,
            input: String::new(),
            entries: Vec::new(),
            working: false,
            pending: None,
            approvals: None,
            rx: None,
            allow_mutations: false,
        };
        tab.push(
            Kind::Info,
            "Agent console: ask a model to inspect or change ocstudio. Mutating tools ask first."
                .to_string(),
        );
        tab
    }
}

impl ConsoleTab {
    fn push(&mut self, kind: Kind, text: String) {
        self.entries.push((kind, text));
    }

    /// Send the current input to the worker.
    fn send(&mut self) {
        let prompt = self.input.trim().to_string();
        if prompt.is_empty() || self.working {
            return;
        }
        let model = self.model.trim().to_string();
        if model.is_empty() {
            self.push(
                Kind::Error,
                "Set a model reference first (provider/model).".into(),
            );
            return;
        }
        self.input.clear();
        self.entries.push((Kind::User, prompt.clone()));
        self.working = true;
        self.pending = None;
        let (rx, approvals) = start_worker(model, prompt, self.allow_mutations);
        self.rx = Some(rx);
        self.approvals = Some(approvals);
    }

    /// Drain worker messages; called once per frame from `App::update`.
    pub fn drain(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(Msg::Tool { name, ok, preview }) => {
                    let preview = preview.replace('\n', " ");
                    let detail = if preview.is_empty() {
                        String::new()
                    } else {
                        format!(" · {preview}")
                    };
                    self.push(
                        Kind::Tool(ok),
                        format!("{name}{} {detail}", if ok { " ok" } else { " failed" }),
                    );
                }
                Ok(Msg::Approval { name, arguments }) => {
                    self.pending = Some(format!("Allow {name} with {arguments}?"));
                }
                Ok(Msg::Final { text, steps, usage }) => {
                    if !text.is_empty() {
                        self.push(Kind::Assistant, text);
                    }
                    self.push(
                        Kind::Info,
                        format!(
                            "({steps} step(s), {} input / {} output tokens)",
                            usage.input, usage.output
                        ),
                    );
                    self.working = false;
                    self.pending = None;
                }
                Ok(Msg::Error(error)) => {
                    self.push(Kind::Error, error);
                    self.working = false;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.working = false;
                    self.pending = None;
                    break;
                }
            }
        }
        self.rx = Some(rx);
        if self.working {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Model");
            ui.add(
                egui::TextEdit::singleline(&mut self.model)
                    .id(egui::Id::new("console-model"))
                    .hint_text("provider/model")
                    .desired_width(300.0),
            )
            .on_hover_text("Any configured provider/model, including local SLM endpoints.");
            ui.checkbox(&mut self.allow_mutations, "Allow mutations (confirm each)")
                .on_hover_text(
                    "When off the model only sees read-only tools. When on, every mutating \
                     tool call asks for approval.",
                );
            if ui.button("Clear").clicked() {
                self.entries.clear();
            }
            if self.working {
                ui.spinner();
            }
        });
        ui.separator();

        let reserved = if self.pending.is_some() { 170.0 } else { 130.0 };
        let height = (ui.available_height() - reserved).max(80.0);
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                for (kind, text) in &self.entries {
                    let (prefix, color) = match kind {
                        Kind::User => ("you", Color32::from_rgb(110, 190, 220)),
                        Kind::Assistant => ("model", Color32::from_rgb(120, 200, 140)),
                        Kind::Tool(true) => ("tool", Color32::from_rgb(220, 190, 90)),
                        Kind::Tool(false) => ("tool", Color32::from_rgb(220, 90, 90)),
                        Kind::Error => ("error", Color32::from_rgb(220, 90, 90)),
                        Kind::Info => ("info", Color32::GRAY),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{prefix}:")).color(color).strong());
                        ui.label(text);
                    });
                }
                if self.working {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("working…");
                    });
                }
            });

        let mut decision: Option<bool> = None;
        if let Some(question) = self.pending.clone() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(question).color(Color32::YELLOW));
                if ui.button("Allow").clicked() {
                    decision = Some(true);
                }
                if ui.button("Deny").clicked() {
                    decision = Some(false);
                }
            });
        }
        if let Some(allow) = decision {
            if let Some(tx) = &self.approvals {
                let _ = tx.send(allow);
            }
            self.pending = None;
        }

        ui.separator();
        let mut submit = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 70.0).max(120.0);
            // Explicit id: widgets created conditionally above (the working
            // spinner, the approval row) would otherwise shift the auto id,
            // and egui drops keyboard focus when a widget's id changes.
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .id(egui::Id::new("console-prompt"))
                    .hint_text("Ask the console to inspect or change ocstudio…")
                    .desired_width(width),
            );
            submit = ui.button("Send").clicked()
                || (response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)));
        });
        if submit {
            self.send();
        }
    }
}

fn start_worker(
    model_ref: String,
    prompt: String,
    allow_mutations: bool,
) -> (Receiver<Msg>, Sender<bool>) {
    let (event_tx, event_rx) = mpsc::channel();
    let (approval_tx, approval_rx) = mpsc::channel::<bool>();
    std::thread::spawn(move || {
        let run = || -> anyhow::Result<()> {
            let endpoint = providers::resolve_model_endpoint(&model_ref)?;
            if endpoint.kind != providers::ApiKind::OpenAi {
                anyhow::bail!(
                    "the console currently supports OpenAI-compatible providers only ({} is {})",
                    endpoint.provider,
                    endpoint.kind.label()
                );
            }
            let client =
                llm::OpenAiModel::new(&endpoint.base_url, endpoint.api_key_env.clone(), None);
            let sink = |event: agent_loop::AgentEvent| {
                let agent_loop::AgentEvent::Tool(record) = event;
                let preview: String = record.output.chars().take(160).collect();
                let _ = event_tx.send(Msg::Tool {
                    name: record.name,
                    ok: record.ok,
                    preview,
                });
            };
            let approve = |spec: &agent_api::ToolSpec, arguments: &serde_json::Value| {
                if !allow_mutations {
                    return false;
                }
                let arguments = serde_json::to_string(arguments).unwrap_or_default();
                if event_tx
                    .send(Msg::Approval {
                        name: spec.name.to_string(),
                        arguments,
                    })
                    .is_err()
                {
                    return false;
                }
                approval_rx.recv().unwrap_or(false)
            };
            let mut agent = agent_loop::Agent::new(&client, &model_ref);
            agent.read_only = !allow_mutations;
            agent.approve = Some(&approve);
            agent.events = Some(&sink);
            let (profiles, _) = ocstudio_core::apply::studio_paths();
            let root = profiles.parent().unwrap_or(&profiles);
            let trace = agent_loop::TraceWriter::create(&root.join("traces"))?;
            agent.trace = Some(&trace);
            match agent.run(&prompt) {
                Ok(outcome) => {
                    let _ = event_tx.send(Msg::Final {
                        text: outcome.text,
                        steps: outcome.steps,
                        usage: outcome.usage,
                    });
                }
                Err(error) => {
                    let _ = event_tx.send(Msg::Error(format!("{error:#}")));
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            let _ = event_tx.send(Msg::Error(format!("{error:#}")));
        }
    });
    (event_rx, approval_tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, tab: &mut ConsoleTab, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| tab.ui(ui));
        });
    }

    fn tab_key() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn text(s: &str) -> egui::Event {
        egui::Event::Text(s.to_string())
    }

    /// Focus the prompt input by tabbing through the console widgets, probing
    /// with a letter after each Tab until the letter lands in the input.
    fn focus_prompt(ctx: &egui::Context, tab: &mut ConsoleTab) {
        for _ in 0..12 {
            frame(ctx, tab, vec![tab_key()]);
            frame(ctx, tab, vec![text("x")]);
            if tab.input.ends_with('x') {
                tab.input.clear();
                return;
            }
        }
        panic!("could not focus the console prompt input: {:?}", tab.input);
    }

    /// Regression: a state change that adds or removes widgets before the
    /// prompt (spinner while the agent works, approval row) must not shift the
    /// prompt's widget id, because that silently drops keyboard focus and the
    /// next letters typed go nowhere.
    #[test]
    fn prompt_keeps_focus_when_agent_state_changes() {
        let ctx = egui::Context::default();
        let mut tab = ConsoleTab::default();
        frame(&ctx, &mut tab, vec![]);
        focus_prompt(&ctx, &mut tab);

        tab.working = true; // the "working" spinner appears before the prompt
        frame(&ctx, &mut tab, vec![]);
        frame(&ctx, &mut tab, vec![text("a")]);

        tab.pending = Some("Allow scan with {\"cwd\": \"/tmp\"}?".into()); // approval row
        frame(&ctx, &mut tab, vec![]);
        frame(&ctx, &mut tab, vec![text("b")]);

        tab.working = false; // run finishes, spinner disappears
        tab.pending = None;
        frame(&ctx, &mut tab, vec![]);
        frame(&ctx, &mut tab, vec![text("c")]);

        assert_eq!(tab.input, "abc", "letters after the first were dropped");
    }
}
