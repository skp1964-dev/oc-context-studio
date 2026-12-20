use egui::{Color32, RichText};
use ocstudio_core::apply::LaunchTarget;
use ocstudio_core::ops::{LaunchMode, ProfileMode};
use ocstudio_core::workspace::{self, ProjectRef, SessionRef};
use ocstudio_core::{Inventory, Profile};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct LauncherState {
    open: bool,
    target: LaunchTarget,
    projects: Vec<ProjectRef>,
    sessions: Vec<SessionRef>,
    projects_rx: Option<Receiver<Result<Vec<ProjectRef>, String>>>,
    sessions_rx: Option<Receiver<Result<Vec<SessionRef>, String>>>,
    projects_loading: bool,
    sessions_loading: bool,
    selected_project: Option<String>,
    selected_session: Option<String>,
    new_session: bool,
    profile_choice: Option<String>,
    strict: bool,
    overlay: bool,
    show_all: bool,
    show_children: bool,
    filter: String,
    filter_id: Option<egui::Id>,
    focus_filter: bool,
    error: Option<String>,
}

pub struct LaunchRequest {
    pub target: LaunchTarget,
    pub project: ProjectRef,
    pub session: Option<SessionRef>,
    pub profile_name: Option<String>,
    pub profile_mode: ProfileMode,
    pub mode: LaunchMode,
}

impl Default for LauncherState {
    fn default() -> Self {
        Self {
            open: false,
            target: LaunchTarget::OpenCode,
            projects: Vec::new(),
            sessions: Vec::new(),
            projects_rx: None,
            sessions_rx: None,
            projects_loading: false,
            sessions_loading: false,
            selected_project: None,
            selected_session: None,
            new_session: true,
            profile_choice: None,
            strict: false,
            overlay: false,
            show_all: false,
            show_children: false,
            filter: String::new(),
            filter_id: None,
            focus_filter: false,
            error: None,
        }
    }
}

impl LauncherState {
    pub fn open(&mut self, target: LaunchTarget) {
        self.open = true;
        self.target = target;
        self.selected_project = None;
        self.selected_session = None;
        self.new_session = true;
        self.profile_choice = None;
        self.strict = false;
        self.overlay = false;
        self.show_all = false;
        self.show_children = false;
        self.filter.clear();
        self.focus_filter = true;
        self.error = None;
        self.start_projects();
    }

    pub fn drain(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.projects_rx.take() {
            match rx.try_recv() {
                Ok(Ok(projects)) => {
                    self.projects_loading = false;
                    self.projects = projects;
                    let current_exists = self.selected_project.as_ref().is_some_and(|id| {
                        self.projects.iter().any(|project| {
                            &project.id == id && visible_project(project, self.show_all)
                        })
                    });
                    if !current_exists {
                        self.selected_project = self
                            .projects
                            .iter()
                            .find(|project| visible_project(project, self.show_all))
                            .map(|project| project.id.clone());
                        self.start_sessions();
                    }
                }
                Ok(Err(error)) => {
                    self.projects_loading = false;
                    self.error = Some(error);
                }
                Err(TryRecvError::Empty) => {
                    self.projects_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
                Err(TryRecvError::Disconnected) => {
                    self.projects_loading = false;
                    self.error = Some("Project request stopped unexpectedly".into());
                }
            }
        }

        if let Some(rx) = self.sessions_rx.take() {
            match rx.try_recv() {
                Ok(Ok(sessions)) => {
                    self.sessions_loading = false;
                    self.sessions = sessions;
                    if self
                        .selected_session
                        .as_ref()
                        .is_some_and(|id| !self.sessions.iter().any(|session| &session.id == id))
                    {
                        self.selected_session = None;
                        self.new_session = true;
                    }
                    self.error = None;
                }
                Ok(Err(error)) => {
                    self.sessions_loading = false;
                    self.error = Some(error);
                }
                Err(TryRecvError::Empty) => {
                    self.sessions_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
                Err(TryRecvError::Disconnected) => {
                    self.sessions_loading = false;
                    self.error = Some("Session request stopped unexpectedly".into());
                }
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        profiles: &[Profile],
        inventory: &Inventory,
        desktop_available: bool,
    ) -> Option<LaunchRequest> {
        if !self.open {
            return None;
        }

        let mut open = self.open;
        let mut requested = None;
        let mut changed_project = None;
        let mut target_changed = false;
        let mut retry = false;
        let mut filters_changed = false;
        let mut include_all_changed = false;
        let mut include_children_changed = false;
        let mut close_requested = false;

        let focused_id = ctx.memory(|memory| memory.focused());
        let filter_focused = self.filter_id.is_some_and(|id| Some(id) == focused_id);
        let no_other_widget_focused = focused_id.is_none() || filter_focused;
        let (escape_pressed, slash_pressed, enter_pressed, up_pressed, down_pressed) = ctx
            .input_mut(|input| {
                let escape = input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                let slash =
                    !filter_focused && input.consume_key(egui::Modifiers::NONE, egui::Key::Slash);
                let enter = no_other_widget_focused
                    && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                let navigate = no_other_widget_focused && !filter_focused;
                let up = navigate && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                let down =
                    navigate && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                (escape, slash, enter, up, down)
            });

        egui::Window::new("Launch with OpenCode")
            .open(&mut open)
            .default_size([920.0, 620.0])
            .min_width(760.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Target").strong());
                    target_changed |= ui
                        .radio_value(&mut self.target, LaunchTarget::OpenCode, "Terminal")
                        .changed();
                    ui.add_enabled_ui(desktop_available, |ui| {
                        target_changed |= ui
                            .radio_value(&mut self.target, LaunchTarget::OpenCodeDesktop, "Desktop")
                            .changed();
                    });
                    ui.separator();
                    if self.target == LaunchTarget::OpenCodeDesktop {
                        ui.label("Desktop opens the selected session in the app.")
                            .on_hover_text("Profiles are applied through the OpenCode service before the deep link opens.");
                    } else {
                        ui.label("Terminal uses the shared OpenCode service.")
                            .on_hover_text("Resume or create sessions; profiles switch the session to the native profile agent (or use the experimental permission overlay).");
                    }
                });
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label("Filter");
                    let filter_response = ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("project, session, or directory"),
                    );
                    self.filter_id = Some(filter_response.id);
                    filters_changed |= filter_response.changed();
                    include_all_changed |= ui.checkbox(&mut self.show_all, "Show archived, global and missing projects").changed();
                    include_children_changed |= ui.checkbox(&mut self.show_children, "Include child sessions").changed();
                });

                ui.columns(2, |columns| {
                    columns[0].heading("Projects");
                    if self.projects_loading {
                        columns[0].horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading projects…");
                        });
                    }
                    egui::ScrollArea::vertical()
                        .max_height(330.0)
                        .show(&mut columns[0], |ui| {
                            let mut project_pick = None;
                            for project in self.projects.iter().filter(|project| {
                                visible_project(project, self.show_all)
                                    && matches_filter(&self.filter, &project_display_name(project), &project.canonical.display().to_string())
                            }) {
                                let selected = self.selected_project.as_deref() == Some(&project.id);
                                let label = format!("{}\n{}", project_display_name(project), project.canonical.display());
                                if ui.selectable_label(selected, label).clicked() {
                                    project_pick = Some(project.id.clone());
                                }
                            }
                            if self.projects.is_empty() && !self.projects_loading {
                                ui.label("No projects found.");
                            } else if !self.projects_loading
                                && self.projects.iter().all(|project| {
                                    !visible_project(project, self.show_all)
                                        || !matches_filter(
                                            &self.filter,
                                            &project_display_name(project),
                                            &project.canonical.display().to_string(),
                                        )
                                })
                            {
                                ui.label("No matching projects. Enable Show archived, global and missing projects to include hidden entries.");
                            }
                            if project_pick.is_some() {
                                changed_project = project_pick;
                            }
                        });

                    columns[1].heading("Sessions");
                    if self.sessions_loading {
                        columns[1].horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading sessions…");
                        });
                    }
                    if self.selected_project.is_some() {
                        egui::ScrollArea::vertical()
                            .max_height(330.0)
                            .show(&mut columns[1], |ui| {
                                let mut session_pick = None;
                                let visible_sessions: Vec<&SessionRef> = self
                                    .sessions
                                    .iter()
                                    .filter(|session| {
                                        matches_filter(
                                            &self.filter,
                                            &session.title,
                                            &session.directory.display().to_string(),
                                        )
                                    })
                                    .collect();
                                for session in visible_sessions.iter().copied() {
                                    let selected = !self.new_session
                                        && self.selected_session.as_deref() == Some(&session.id);
                                    ui.horizontal(|ui| {
                                        let activity = if session.busy { "● Busy" } else { "○ Idle" };
                                        let response = ui.selectable_label(
                                            selected,
                                            format!("{}  {}", activity, truncate(&session.title, 52)),
                                        );
                                        if response.clicked() {
                                            session_pick = Some(session.id.clone());
                                        }
                                        response.on_hover_text(format!(
                                            "{}\nagent: {}\nmodel: {}\nupdated: {}",
                                            session.directory.display(),
                                            session.agent.as_deref().unwrap_or("default"),
                                            session.model.as_deref().unwrap_or("provider default"),
                                            relative_time(session.updated)
                                        ));
                                        ui.small(relative_time(session.updated));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.add_space(24.0);
                                        ui.small(format!("agent: {}", session.agent.as_deref().unwrap_or("default")));
                                        if let Some(profile) = session_profile(session, profiles) {
                                            ui.label(RichText::new(format!("profile: {profile}")).color(Color32::from_rgb(90, 150, 210)));
                                        }
                                        if let Some(project) = self.projects.iter().find(|project| {
                                            Some(project.id.as_str()) == self.selected_project.as_deref()
                                        }) {
                                            if session.directory != project.canonical {
                                                ui.small(format!("in {}", session.directory.display()));
                                            }
                                        }
                                    });
                                    if session.busy {
                                        ui.add_space(3.0);
                                        ui.label(RichText::new("Applying a profile while this session is busy takes effect on a later step.").weak());
                                    }
                                    ui.separator();
                                }
                                if let Some(session_id) = session_pick {
                                    self.selected_session = Some(session_id);
                                    self.new_session = false;
                                    self.strict = false;
                                    self.overlay = false;
                                }
                                if visible_sessions.is_empty() && !self.sessions_loading {
                                    if self.sessions.is_empty() {
                                        ui.label("No sessions in this project. Create one below.");
                                    } else {
                                        ui.label("No sessions match this filter.");
                                    }
                                }
                                if ui.selectable_label(self.new_session, "+ New session").clicked() {
                                    self.new_session = true;
                                    self.selected_session = None;
                                    self.strict = false;
                                    self.overlay = false;
                                }
                            });
                    } else if !self.projects_loading {
                        columns[1].label("Select a project to see its sessions.");
                    }
                });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Profile");
                    let label = self.profile_choice.as_deref().unwrap_or("None — no profile");
                    egui::ComboBox::from_id_salt("launcher-profile-choice")
                        .selected_text(label)
                        .width(280.0)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(self.profile_choice.is_none(), "None — no profile").clicked() {
                                self.profile_choice = None;
                            }
                            for profile in profiles {
                                if ui.selectable_label(self.profile_choice.as_deref() == Some(&profile.name), &profile.name).clicked() {
                                    self.profile_choice = Some(profile.name.clone());
                                }
                            }
                        });
                    if let Some(profile) = self.profile_choice.as_deref().and_then(|name| profiles.iter().find(|profile| profile.name == name)) {
                        let budget = profile.budget(inventory);
                        let warning = profile.window_warning(inventory);
                        let text = format!(
                            "{} skills · {} MCP · ≈{} tokens{}",
                            profile.skills.len(),
                            profile.servers.len(),
                            budget.total,
                            if warning.is_some() { " — exceeds window" } else { "" }
                        );
                        let response = if warning.is_some() {
                            ui.label(RichText::new(text).color(Color32::from_rgb(220, 80, 80)))
                        } else {
                            ui.small(text)
                        };
                        response.on_hover_text(warning.unwrap_or_else(|| {
                            "Estimate from the inventory currently loaded in OC Context Studio. Project-specific instruction files may change the total.".into()
                        }));
                    }
                });

                let strict_allowed = self.target == LaunchTarget::OpenCode && self.new_session && self.profile_choice.is_some();
                ui.add_enabled_ui(strict_allowed, |ui| {
                    ui.checkbox(&mut self.strict, "Strict terminal isolation (runtime config + --standalone)");
                });
                if !strict_allowed {
                    self.strict = false;
                }
                let overlay_allowed = !self.new_session
                    && self.profile_choice.is_some()
                    && !self.strict;
                ui.add_enabled_ui(overlay_allowed, |ui| {
                    ui.checkbox(
                        &mut self.overlay,
                        "Experimental: permission overlay (keep current agent)",
                    )
                    .on_hover_text(
                        "Apply the profile as session permission rules instead of switching to the profile agent. \
                         Use this to preserve plan/build on an existing session.",
                    );
                });
                if !overlay_allowed {
                    self.overlay = false;
                }

                if let Some(error) = &self.error {
                    ui.colored_label(Color32::from_rgb(220, 80, 80), error);
                    ui.horizontal(|ui| {
                        if ui.button("Retry").clicked() {
                            retry = true;
                        }
                        ui.small("Start the OpenCode service if it is not running, then retry.");
                    });
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let action_enabled = self.selected_project.is_some()
                        && !self.projects_loading
                        && !self.sessions_loading
                        && (self.new_session || self.selected_session.is_some());
                    let label = if self.new_session {
                        if self.profile_choice.is_some() { "New session with profile" } else { "New session" }
                    } else if self.profile_choice.is_some() {
                        "Apply profile & open"
                    } else {
                        "Resume"
                    };
                    if ui.add_enabled(action_enabled, egui::Button::new(label)).clicked() {
                        requested = self.make_request(
                            if self.new_session { LaunchMode::New } else { LaunchMode::Resume },
                        );
                    }
                    if !self.new_session
                        && self.selected_session.is_some()
                        && ui
                            .add_enabled(
                                !self.sessions_loading,
                                egui::Button::new("Fork session"),
                            )
                            .on_hover_text("Create a child session from this conversation, then open the child.")
                            .clicked()
                    {
                        requested = self.make_request(LaunchMode::Fork);
                    }
                    if ui.button("Cancel").clicked() {
                        close_requested = true;
                    }
                });
            });

        if slash_pressed || self.focus_filter {
            if let Some(id) = self.filter_id {
                ctx.memory_mut(|memory| memory.request_focus(id));
                self.focus_filter = false;
            }
        }
        if escape_pressed {
            close_requested = true;
        }
        if (up_pressed || down_pressed) && !self.sessions_loading {
            let visible_sessions: Vec<String> = self
                .sessions
                .iter()
                .filter(|session| {
                    matches_filter(
                        &self.filter,
                        &session.title,
                        &session.directory.display().to_string(),
                    )
                })
                .map(|session| session.id.clone())
                .collect();
            if !visible_sessions.is_empty() {
                let current_index = self.selected_session.as_ref().and_then(|id| {
                    visible_sessions
                        .iter()
                        .position(|candidate| candidate == id)
                });
                let next_index = match (current_index, down_pressed) {
                    (Some(index), true) => (index + 1).min(visible_sessions.len() - 1),
                    (Some(index), false) => index.saturating_sub(1),
                    (None, true) => 0,
                    (None, false) => visible_sessions.len() - 1,
                };
                self.selected_session = Some(visible_sessions[next_index].clone());
                self.new_session = false;
                self.strict = false;
            } else {
                let visible_projects: Vec<String> = self
                    .projects
                    .iter()
                    .filter(|project| {
                        visible_project(project, self.show_all)
                            && matches_filter(
                                &self.filter,
                                &project_display_name(project),
                                &project.canonical.display().to_string(),
                            )
                    })
                    .map(|project| project.id.clone())
                    .collect();
                if !visible_projects.is_empty() {
                    let current_index = self.selected_project.as_ref().and_then(|id| {
                        visible_projects
                            .iter()
                            .position(|candidate| candidate == id)
                    });
                    let next_index = match (current_index, down_pressed) {
                        (Some(index), true) => (index + 1).min(visible_projects.len() - 1),
                        (Some(index), false) => index.saturating_sub(1),
                        (None, true) => 0,
                        (None, false) => visible_projects.len() - 1,
                    };
                    changed_project = Some(visible_projects[next_index].clone());
                }
            }
        }
        let primary_enabled = self.selected_project.is_some()
            && !self.projects_loading
            && !self.sessions_loading
            && (self.new_session || self.selected_session.is_some());
        if enter_pressed && requested.is_none() && primary_enabled {
            requested = self.make_request(if self.new_session {
                LaunchMode::New
            } else {
                LaunchMode::Resume
            });
        }
        if target_changed {
            self.profile_choice = None;
            self.strict = false;
            self.overlay = false;
            self.start_projects();
        }
        if close_requested {
            open = false;
        }
        self.open = open;

        if include_all_changed {
            self.start_projects();
            self.start_sessions();
        }
        if let Some(project_id) = changed_project {
            self.selected_project = Some(project_id);
            self.selected_session = None;
            self.new_session = true;
            self.sessions.clear();
            self.start_sessions();
        } else {
            if filters_changed
                && self.selected_session.as_ref().is_some_and(|id| {
                    self.sessions
                        .iter()
                        .find(|session| &session.id == id)
                        .is_some_and(|session| {
                            !matches_filter(
                                &self.filter,
                                &session.title,
                                &session.directory.display().to_string(),
                            )
                        })
                })
            {
                self.selected_session = None;
                self.new_session = true;
            }
            if include_children_changed {
                self.start_sessions();
            }
        }
        if retry {
            if self
                .error
                .as_deref()
                .is_some_and(|error| error.to_ascii_lowercase().contains("session"))
            {
                self.start_sessions();
            } else {
                self.start_projects();
            }
        }
        if requested.is_some() {
            self.open = false;
        }
        requested
    }

    fn make_request(&self, mode: LaunchMode) -> Option<LaunchRequest> {
        let project = self
            .selected_project
            .as_deref()
            .and_then(|id| self.projects.iter().find(|project| project.id == id))?
            .clone();
        let session = self
            .selected_session
            .as_deref()
            .and_then(|id| self.sessions.iter().find(|session| session.id == id))
            .cloned();
        let profile_mode = if self.strict {
            ProfileMode::Strict
        } else if self.profile_choice.is_some() {
            if self.overlay && !self.new_session {
                ProfileMode::Overlay
            } else {
                ProfileMode::Agent
            }
        } else {
            ProfileMode::None
        };
        Some(LaunchRequest {
            target: self.target,
            project,
            session,
            profile_name: self.profile_choice.clone(),
            profile_mode,
            mode,
        })
    }

    fn start_projects(&mut self) {
        self.projects_loading = true;
        self.error = None;
        let include_archived = self.show_all;
        let (tx, rx) = std::sync::mpsc::channel();
        self.projects_rx = Some(rx);
        std::thread::spawn(move || {
            let result = workspace::list_projects(include_archived)
                .map(|mut projects| {
                    projects.sort_by(|left, right| {
                        right.active.cmp(&left.active).then_with(|| {
                            project_display_name(left).cmp(&project_display_name(right))
                        })
                    });
                    projects
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    fn start_sessions(&mut self) {
        let Some(project) = self.selected_project.clone() else {
            self.sessions.clear();
            self.sessions_loading = false;
            return;
        };
        self.sessions_loading = true;
        self.error = None;
        let root_only = !self.show_children;
        let include_archived = self.show_all;
        let (tx, rx) = std::sync::mpsc::channel();
        self.sessions_rx = Some(rx);
        std::thread::spawn(move || {
            let result = workspace::list_sessions(
                Some(&project),
                None,
                100,
                root_only,
                include_archived,
                None,
            )
            .map(|mut sessions| {
                sessions.sort_by_key(|session| std::cmp::Reverse(session.updated));
                sessions
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }
}

fn visible_project(project: &ProjectRef, show_all: bool) -> bool {
    if show_all {
        return true;
    }
    project.id != "global"
        && project.canonical != std::path::Path::new("global")
        && !project.canonical.starts_with("/tmp")
        && project.canonical.is_dir()
}

fn project_display_name(project: &ProjectRef) -> String {
    project
        .name
        .clone()
        .or_else(|| {
            project
                .canonical
                .file_name()
                .map(|name| name.to_string_lossy().into())
        })
        .unwrap_or_else(|| project.canonical.display().to_string())
}

fn matches_filter(filter: &str, first: &str, second: &str) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    filter.is_empty()
        || first.to_ascii_lowercase().contains(&filter)
        || second.to_ascii_lowercase().contains(&filter)
}

fn session_profile(session: &SessionRef, profiles: &[Profile]) -> Option<String> {
    if let Some(profile) = session
        .metadata
        .get("ocstudio")
        .and_then(|marker| marker.get("profile"))
        .and_then(|value| value.as_str())
    {
        return Some(profile.to_string());
    }
    let agent = session.agent.as_deref()?;
    profiles
        .iter()
        .find(|profile| profile.agent_id() == agent)
        .map(|profile| profile.name.clone())
}

fn relative_time(timestamp_ms: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let seconds = now.saturating_sub(timestamp_ms) / 1_000;
    match seconds {
        0..=59 => "now".into(),
        60..=3_599 => format!("{}m ago", seconds / 60),
        3_600..=86_399 => format!("{}h ago", seconds / 3_600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars.saturating_sub(1)).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_case_insensitively_across_name_and_directory() {
        assert!(matches_filter("KiCad", "Design session", "/work/KiCad"));
        assert!(matches_filter("design", "Design session", "/work/kicad"));
        assert!(!matches_filter(
            "unrelated",
            "Design session",
            "/work/kicad"
        ));
        assert!(matches_filter("  ", "anything", "/anywhere"));
    }

    #[test]
    fn project_visibility_hides_global_tmp_and_missing_by_default() {
        let global = ProjectRef {
            id: "global".into(),
            canonical: std::path::PathBuf::from("global"),
            ..ProjectRef::default()
        };
        let temporary = ProjectRef {
            id: "temporary".into(),
            canonical: std::path::PathBuf::from("/tmp"),
            ..ProjectRef::default()
        };
        let missing = ProjectRef {
            id: "missing".into(),
            canonical: std::path::PathBuf::from("/ocstudio-missing-project-test"),
            ..ProjectRef::default()
        };
        assert!(!visible_project(&global, false));
        assert!(!visible_project(&temporary, false));
        assert!(!visible_project(&missing, false));
        assert!(visible_project(&global, true));
        assert!(visible_project(&missing, true));
    }

    #[test]
    fn project_display_name_falls_back_to_directory_name() {
        let project = ProjectRef {
            canonical: std::path::PathBuf::from("/work/repo"),
            ..ProjectRef::default()
        };
        assert_eq!(project_display_name(&project), "repo");
    }
}
