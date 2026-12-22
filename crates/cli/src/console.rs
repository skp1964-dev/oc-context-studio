//! Interactive agent console (TUI).
//!
//! The model runs in a worker thread: the UI never blocks on a request and
//! tool calls stream back as events. The console is read-only in this phase;
//! mutating tools stay behind the approval gate in [`ocstudio_core::agent_loop`].

use anyhow::{bail, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ocstudio_core::{agent_loop, llm};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use ratatui::Frame;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Everything the console needs to start.
pub struct ConsoleOptions {
    pub client: llm::OpenAiModel,
    pub model_ref: String,
    pub max_steps: usize,
    pub trace_dir: Option<PathBuf>,
    pub allow_mutations: bool,
    pub auto: std::collections::BTreeSet<String>,
}

enum Request {
    Prompt(String),
    Shutdown,
}

enum WorkerEvent {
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
        trace: Option<PathBuf>,
    },
    Error(String),
}

#[allow(clippy::too_many_arguments)]
fn worker(
    client: llm::OpenAiModel,
    model_ref: String,
    max_steps: usize,
    trace_dir: Option<PathBuf>,
    allow_mutations: bool,
    auto: std::collections::BTreeSet<String>,
    requests: Receiver<Request>,
    events: Sender<WorkerEvent>,
    approvals: Receiver<bool>,
) {
    while let Ok(request) = requests.recv() {
        match request {
            Request::Shutdown => break,
            Request::Prompt(prompt) => {
                let trace = match &trace_dir {
                    Some(dir) => match agent_loop::TraceWriter::create(dir) {
                        Ok(writer) => Some(writer),
                        Err(error) => {
                            let _ = events.send(WorkerEvent::Error(format!("{error:#}")));
                            continue;
                        }
                    },
                    None => None,
                };
                let sink = |event: agent_loop::AgentEvent| {
                    let agent_loop::AgentEvent::Tool(record) = event;
                    let preview: String = record.output.chars().take(160).collect();
                    let _ = events.send(WorkerEvent::Tool {
                        name: record.name,
                        ok: record.ok,
                        preview,
                    });
                };
                let approve = |spec: &ocstudio_core::agent_api::ToolSpec,
                               arguments: &serde_json::Value| {
                    if auto.contains(spec.name) {
                        return true;
                    }
                    if !allow_mutations {
                        return false;
                    }
                    let arguments = serde_json::to_string(arguments).unwrap_or_default();
                    if events
                        .send(WorkerEvent::Approval {
                            name: spec.name.to_string(),
                            arguments,
                        })
                        .is_err()
                    {
                        return false;
                    }
                    approvals.recv().unwrap_or(false)
                };
                let mut agent = agent_loop::Agent::new(&client, &model_ref);
                agent.read_only = auto.is_empty() && !allow_mutations;
                agent.approve = Some(&approve);
                agent.max_steps = max_steps;
                agent.trace = trace.as_ref();
                agent.events = Some(&sink);
                match agent.run(&prompt) {
                    Ok(outcome) => {
                        let trace_path = trace.as_ref().map(|writer| writer.path().to_path_buf());
                        let _ = events.send(WorkerEvent::Final {
                            text: outcome.text,
                            steps: outcome.steps,
                            usage: outcome.usage,
                            trace: trace_path,
                        });
                    }
                    Err(error) => {
                        let _ = events.send(WorkerEvent::Error(format!("{error:#}")));
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum EntryKind {
    User,
    Assistant,
    Tool(bool),
    Error,
    Info,
}

struct Entry {
    kind: EntryKind,
    text: String,
}

struct Console {
    entries: Vec<Entry>,
    input: Vec<char>,
    cursor: usize,
    working: bool,
    spinner: usize,
    scroll: u16,
    auto_scroll: bool,
    quit: bool,
    model: String,
    approvals: Sender<bool>,
    pending_approval: Option<String>,
}

impl Console {
    fn new(model: String, approvals: Sender<bool>) -> Self {
        Self {
            entries: vec![Entry {
                kind: EntryKind::Info,
                text: format!("agent console for {model} · read-only tools · /help for commands"),
            }],
            input: Vec::new(),
            cursor: 0,
            working: false,
            spinner: 0,
            scroll: 0,
            auto_scroll: true,
            quit: false,
            model,
            approvals,
            pending_approval: None,
        }
    }

    fn spinner(&self) -> &'static str {
        SPINNER[self.spinner % SPINNER.len()]
    }

    fn submit(&mut self, requests: &Sender<Request>) {
        let text: String = self.input.iter().collect::<String>().trim().to_string();
        if text.is_empty() || self.working {
            return;
        }
        self.input.clear();
        self.cursor = 0;
        match text.as_str() {
            "/quit" | "/q" => {
                self.quit = true;
                return;
            }
            "/clear" => {
                self.entries.clear();
                return;
            }
            "/help" => {
                self.entries.push(Entry {
                    kind: EntryKind::Info,
                    text: "/clear clears the transcript · /quit exits · Enter sends the prompt · \
                           PgUp/PgDn scroll · Esc follows the tail again"
                        .to_string(),
                });
                return;
            }
            _ => {}
        }
        self.entries.push(Entry {
            kind: EntryKind::User,
            text: text.clone(),
        });
        self.working = true;
        self.auto_scroll = true;
        let _ = requests.send(Request::Prompt(text));
    }

    fn on_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Tool { name, ok, preview } => {
                let preview = preview.replace('\n', " ");
                let detail = if preview.is_empty() {
                    String::new()
                } else {
                    format!(" · {preview}")
                };
                self.entries.push(Entry {
                    kind: EntryKind::Tool(ok),
                    text: format!("{name}{} {detail}", if ok { " ok" } else { " failed" }),
                });
                self.auto_scroll = true;
            }
            WorkerEvent::Approval { name, arguments } => {
                self.pending_approval = Some(format!("allow {name} with {arguments}? [y/N]"));
            }
            WorkerEvent::Final {
                text,
                steps,
                usage,
                trace,
            } => {
                self.pending_approval = None;
                self.working = false;
                if !text.is_empty() {
                    self.entries.push(Entry {
                        kind: EntryKind::Assistant,
                        text,
                    });
                }
                let mut note = format!(
                    "({steps} step(s), {} input / {} output tokens)",
                    usage.input, usage.output
                );
                if let Some(path) = trace {
                    note.push_str(&format!(" · trace {}", path.display()));
                }
                self.entries.push(Entry {
                    kind: EntryKind::Info,
                    text: note,
                });
                self.auto_scroll = true;
            }
            WorkerEvent::Error(error) => {
                self.working = false;
                self.entries.push(Entry {
                    kind: EntryKind::Error,
                    text: error,
                });
                self.auto_scroll = true;
            }
        }
    }

    /// Approximate wrapped line count at \`width\` columns for scroll math.
    fn wrapped_lines(&self, width: usize) -> usize {
        let width = width.max(1);
        let body: usize = self
            .entries
            .iter()
            .map(|entry| {
                entry
                    .text
                    .lines()
                    .map(|line| (line.chars().count() + 4).div_ceil(width).max(1))
                    .sum::<usize>()
            })
            .sum();
        body + usize::from(self.working)
    }
}

fn draw(frame: &mut Frame, console: &Console) {
    let area = frame.area();
    let chunks = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .split(area);

    let mut lines: Vec<Line> = Vec::new();
    for entry in &console.entries {
        let (prefix, color) = match entry.kind {
            EntryKind::User => ("you", Color::Cyan),
            EntryKind::Assistant => ("model", Color::Green),
            EntryKind::Tool(true) => ("tool", Color::Yellow),
            EntryKind::Tool(false) => ("tool", Color::Red),
            EntryKind::Error => ("error", Color::Red),
            EntryKind::Info => ("info", Color::DarkGray),
        };
        let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
        if entry.text.is_empty() {
            lines.push(Line::from(Span::styled(format!("{prefix}>"), style)));
            continue;
        }
        for (index, text) in entry.text.lines().enumerate() {
            if index == 0 {
                lines.push(Line::from(vec![
                    Span::styled(format!("{prefix}> "), style),
                    Span::raw(text.to_string()),
                ]));
            } else {
                lines.push(Line::from(format!("  {text}")));
            }
        }
    }
    if console.working {
        lines.push(Line::from(Span::styled(
            format!("  {} thinking…", console.spinner()),
            Style::default().fg(Color::DarkGray),
        )));
    }

    let transcript = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(Block::bordered().title(" OC Context Studio · agent console "));
    let inner_width = chunks[0].width.saturating_sub(2) as usize;
    let inner_height = chunks[0].height.saturating_sub(2) as usize;
    let total = console.wrapped_lines(inner_width);
    let scroll = if console.auto_scroll {
        total.saturating_sub(inner_height)
    } else {
        (console.scroll as usize).min(total)
    };
    frame.render_widget(transcript.scroll((scroll as u16, 0)), chunks[0]);

    if let Some(question) = &console.pending_approval {
        frame.render_widget(
            Paragraph::new(question.as_str())
                .style(Style::default().fg(Color::Yellow))
                .block(Block::bordered().title(" approval ")),
            chunks[1],
        );
    } else {
        let input: String = console.input.iter().collect();
        let block = Block::bordered().title(" prompt · Enter sends · /help ");
        let inner = block.inner(chunks[1]);
        frame.render_widget(Paragraph::new(format!("> {input}")).block(block), chunks[1]);
        let x = (inner.x + 2 + console.cursor as u16).min(inner.x + inner.width.saturating_sub(1));
        frame.set_cursor_position((x, inner.y));
    }

    let status = if console.pending_approval.is_some() {
        format!(" {} · approval pending · y allow · n deny ", console.model)
    } else if console.working {
        format!(" {} · working {} ", console.model, console.spinner())
    } else {
        format!(" {} · ready ", console.model)
    };
    frame.render_widget(
        Paragraph::new(format!("{status} · PgUp/PgDn scroll · Ctrl+C quit"))
            .style(Style::default().fg(Color::DarkGray)),
        chunks[2],
    );
}

fn handle_key(console: &mut Console, key: KeyEvent, requests: &Sender<Request>) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if console.pending_approval.is_some() {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                let _ = console.approvals.send(true);
                console.pending_approval = None;
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                let _ = console.approvals.send(false);
                console.pending_approval = None;
            }
            KeyCode::Char('c') if ctrl => console.quit = true,
            _ => {}
        }
        return;
    }
    match key.code {
        KeyCode::Char('c') | KeyCode::Char('q') if ctrl => console.quit = true,
        KeyCode::Char(character) if !ctrl => {
            console.input.insert(console.cursor, character);
            console.cursor += 1;
        }
        KeyCode::Backspace if console.cursor > 0 => {
            console.cursor -= 1;
            console.input.remove(console.cursor);
        }
        KeyCode::Delete if console.cursor < console.input.len() => {
            console.input.remove(console.cursor);
        }
        KeyCode::Left => console.cursor = console.cursor.saturating_sub(1),
        KeyCode::Right => console.cursor = (console.cursor + 1).min(console.input.len()),
        KeyCode::Home => console.cursor = 0,
        KeyCode::End => console.cursor = console.input.len(),
        KeyCode::Enter => console.submit(requests),
        KeyCode::PageUp => {
            console.auto_scroll = false;
            console.scroll = console.scroll.saturating_sub(5);
        }
        KeyCode::PageDown => {
            console.auto_scroll = false;
            console.scroll = console.scroll.saturating_add(5);
        }
        KeyCode::Esc => console.auto_scroll = true,
        _ => {}
    }
}

/// Run the interactive console until the user quits.
pub fn run(options: ConsoleOptions) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        bail!("the agent console needs a terminal; use 'ocstudio-cli ask' for one-shot prompts");
    }
    let ConsoleOptions {
        client,
        model_ref,
        max_steps,
        trace_dir,
        allow_mutations,
        auto,
    } = options;
    let model = model_ref.clone();
    let (request_tx, request_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let (approval_tx, approval_rx) = mpsc::channel();
    std::thread::spawn(move || {
        worker(
            client,
            model_ref,
            max_steps,
            trace_dir,
            allow_mutations,
            auto,
            request_rx,
            event_tx,
            approval_rx,
        )
    });

    let mut console = Console::new(model, approval_tx);
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut console, &request_tx, &event_rx);
    ratatui::restore();
    let _ = request_tx.send(Request::Shutdown);
    result
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    console: &mut Console,
    requests: &Sender<Request>,
    events: &Receiver<WorkerEvent>,
) -> Result<()> {
    loop {
        terminal.draw(|frame| draw(frame, console))?;
        if event::poll(Duration::from_millis(120))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    handle_key(console, key, requests);
                }
            }
        } else {
            console.spinner = console.spinner.wrapping_add(1);
        }
        while let Ok(event) = events.try_recv() {
            console.on_worker_event(event);
        }
        if console.quit {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> Console {
        let (approvals, _rx) = mpsc::channel();
        Console::new("test/model".to_string(), approvals)
    }

    #[test]
    fn slash_commands_do_not_call_the_model() {
        let (tx, rx) = mpsc::channel();
        let mut console = console();
        console.input = "/clear".chars().collect();
        console.cursor = console.input.len();
        console.submit(&tx);
        assert!(console.entries.is_empty());
        console.input = "/quit".chars().collect();
        console.cursor = console.input.len();
        console.submit(&tx);
        assert!(console.quit);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn prompt_is_queued_and_input_cleared() {
        let (tx, rx) = mpsc::channel();
        let mut console = console();
        console.input = "inspect profiles".chars().collect();
        console.cursor = console.input.len();
        console.submit(&tx);
        assert!(console.working);
        assert!(console.input.is_empty());
        match rx.try_recv() {
            Ok(Request::Prompt(text)) => assert_eq!(text, "inspect profiles"),
            _ => panic!("expected a queued prompt"),
        }
    }

    #[test]
    fn draws_the_console_frame() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let console = console();
        terminal.draw(|frame| draw(frame, &console)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("OC Context Studio"));
        assert!(text.contains("prompt"));
        assert!(text.contains("ready"));
    }

    #[test]
    fn wrapped_lines_grows_with_content() {
        let mut console = console();
        let before = console.wrapped_lines(40);
        console.entries.push(Entry {
            kind: EntryKind::Assistant,
            text: "x".repeat(200),
        });
        assert!(console.wrapped_lines(40) > before);
    }
}
