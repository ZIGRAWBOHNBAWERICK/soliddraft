//! The command line along the bottom of the window, and the assistant session that opens
//! above it.
//!
//! The bar holds a row of tool chips, a prompt where a typed command runs, as on AutoCAD's
//! command line, and the status of the active document: a command's id or label runs it,
//! Tab completes the name, Up and Down walk back through what was typed, and Enter on an
//! empty line repeats the last one. The names come from the command registry
//! ([`crate::commands`]), so a typed command runs exactly what its ribbon button runs.
//!
//! The status keeps its headline and units on the bar and shows the rest while there is
//! room. A click on it lists everything, whatever the width of the window.
//!
//! [`AI_COMMAND`] opens the assistant session: a terminal-like pane that grows upward from
//! the bar. A line there that is a command's name, or starts with `/`, runs the command;
//! anything else goes to the assistant, which answers and proposes changes as it did in the
//! old chat panel (`chat.rs`). Escape or `exit` collapses it back to the bar.
//!
//! The chips start as the selection tools. Dragging a chip moves it, dragging a ribbon
//! button onto the row adds it, + adds one by name and right-click removes one. The row and
//! the session's height are kept in the settings file.

use crate::chat::{ChatMessage, Role, ToolActivity, ToolState};
use crate::command_tools::{Proposal, ProposalStatus};
use crate::commands::{self, CommandSpec, Context, History};
use crate::icons::{self, Icon};
use crate::menu::{self, Row};
use crate::state::{AppAction, AppState, Note, NoteKind};
use crate::theme;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, CornerRadius, Key, Modifiers, Rect, RectAlign, Sense, Stroke, StrokeKind, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// The typed command that opens the assistant session. The name lives here alone.
pub const AI_COMMAND: &str = "ai";

/// Words that close the session when typed in it, with or without a leading `/`.
pub const CLOSE_WORDS: [&str; 2] = ["exit", "close"];

/// The chips a new bar starts with: the selection tools.
pub const DEFAULT_TOOLS: [&str; 5] = ["sketch_select", "cancel", "measure", "normal_to", "zoom_fit"];

pub const SESSION_MIN_HEIGHT: f32 = 160.0;
pub const SESSION_DEFAULT_HEIGHT: f32 = 320.0;
/// The tallest a saved session height may be; the window caps it further.
const SESSION_MAX_HEIGHT: f32 = 2000.0;
/// How many typed lines Up and Down go back through.
const HISTORY: usize = 100;
/// How long a note stays on the bar. The status details keep the latest one after that.
pub const NOTE_ON_BAR: Duration = Duration::from_secs(6);
pub const SESSION_IDLE_SECONDS: f64 = 30.0;
/// What the bar keeps for the prompt, its `Command:` mark included, and for the status,
/// however many chips there are.
const PROMPT_MIN_WIDTH: f32 = 220.0;
const STATUS_MIN_WIDTH: f32 = 200.0;
/// Coordinates at their widest, so the details do not come and go as the pointer moves.
const WIDEST_POSITION: &str = "x -000.0   y -000.0   z -000.0 mm";

/// The egui id of the bar while the session is closed.
pub fn bar_id() -> egui::Id {
    egui::Id::new("command_line")
}

/// The egui id of the panel while the session is open; its height lives under this id.
pub fn session_id() -> egui::Id {
    egui::Id::new("command_session")
}

/// The bar's prompt id. The session overlay has its own id on a different layer.
pub fn input_id() -> egui::Id {
    egui::Id::new("command_line_input")
}

/// What the user arranged: the chips and the session's height. The `command_line` key of
/// the settings file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarSettings {
    /// The chips, by command id, left to right.
    pub tools: Vec<String>,
    /// The session pane's height in logical pixels.
    pub session_height: f32,
}

impl Default for BarSettings {
    fn default() -> Self {
        Self { tools: DEFAULT_TOOLS.map(str::to_owned).to_vec(), session_height: SESSION_DEFAULT_HEIGHT }
    }
}

impl BarSettings {
    /// Drops ids no command of the app has and repeats, and brings the height into range,
    /// so a stale or hand-edited file cannot break the bar.
    pub fn cleaned(mut self) -> Self {
        let mut seen = Vec::new();
        self.tools.retain(|id| {
            let keep = commands::get(id).is_some_and(CommandSpec::in_app) && !seen.contains(id);
            seen.push(id.clone());
            keep
        });
        if !self.session_height.is_finite() {
            self.session_height = SESSION_DEFAULT_HEIGHT;
        }
        self.session_height = self.session_height.clamp(SESSION_MIN_HEIGHT, SESSION_MAX_HEIGHT);
        self
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.tools.iter().position(|t| t == id)
    }

    /// Puts a command's chip before the chip at `at`, or last; a chip already on the bar
    /// moves there.
    pub fn place(&mut self, id: &str, at: Option<usize>) {
        let mut at = at.unwrap_or(self.tools.len());
        if let Some(from) = self.position(id) {
            self.tools.remove(from);
            if from < at {
                at -= 1;
            }
        }
        self.tools.insert(at.min(self.tools.len()), id.to_owned());
    }

    pub fn remove(&mut self, id: &str) {
        self.tools.retain(|t| t != id);
    }
}

/// What the bar says about the active document. Each workspace fills one in.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// The state to see at a glance, such as `Rebuild OK`. Always on the bar.
    pub headline: (String, Color32),
    pub note: Option<StatusNote>,
    /// The rest, the most useful first. On the bar while they fit.
    pub details: Vec<String>,
    /// Where the pointer is, or the units. Always on the bar.
    pub position: String,
}

/// The latest message for the user.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusNote {
    pub text: String,
    pub color: Color32,
    /// Still new enough for the bar.
    pub fresh: bool,
    /// The details link to the import report.
    pub report: bool,
    /// Shows for as long as its cause lasts, so it leaves the pointer's position in its place.
    pub lasts: bool,
}

impl StatusNote {
    pub fn of(note: &Note) -> Self {
        let color = match note.kind {
            NoteKind::Info => theme::muted(),
            NoteKind::Ok => theme::ok(),
            NoteKind::Warn => theme::warn(),
            NoteKind::Error | NoteKind::Refused => theme::error(),
            NoteKind::Answer => theme::ok(),
        };
        Self {
            // A note that something was done names files and views, and gives no refusal to word.
            text: if note.plain || matches!(note.kind, NoteKind::Ok | NoteKind::Answer) {
                note.text.clone()
            } else {
                crate::geometry_message::for_user(&note.text)
            },
            color,
            fresh: note.at.elapsed() < NOTE_ON_BAR,
            report: note.report,
            lasts: false,
        }
    }
}

/// A message the bar has shown, kept so it can be read again.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub text: String,
    pub color: Color32,
    pub at: web_time::Instant,
}

/// How many messages the details keep.
const KEPT_MESSAGES: usize = 12;

/// What is dragged onto the chip row: a command, from the ribbon or from the row itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolDrag {
    pub id: &'static str,
}

/// The names Tab offers after one Tab, and the one shown now.
#[derive(Clone, Debug, PartialEq)]
struct Completion {
    names: Vec<&'static str>,
    shown: Option<usize>,
    context: Context,
    session: bool,
    /// A `/` typed before the name, kept in front of it.
    slash: bool,
}

/// The bar's and the session's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandLine {
    /// What is typed at the prompt.
    pub input: String,
    pub session_open: bool,
    /// Put the keyboard on the prompt next frame.
    pub focus_requested: bool,
    pub settings: BarSettings,
    /// Lines typed, the oldest first.
    pub history: Vec<String>,
    /// While Up and Down walk the history: the place, and what was typed before.
    browsing: Option<(usize, String)>,
    completion: Option<Completion>,
    /// Move the prompt's cursor to the end next frame, after the text was replaced.
    cursor_to_end: bool,
    /// The search in the + menu.
    adding: String,
    idle_since: Option<f64>,
    session_rect: Option<Rect>,
    /// The last messages the bar has shown, the newest first.
    pub messages: std::collections::VecDeque<Shown>,
}

impl CommandLine {
    /// The bar as the settings file left it.
    pub fn load() -> Self {
        Self { settings: crate::settings::command_line(), ..Default::default() }
    }

    /// Keeps `note` with the last messages, once however long the bar shows it.
    fn keep_message(&mut self, note: &StatusNote) {
        if note.fresh && self.messages.front().is_none_or(|last| last.text != note.text) {
            self.messages.push_front(Shown {
                text: note.text.clone(),
                color: note.color,
                at: web_time::Instant::now(),
            });
            self.messages.truncate(KEPT_MESSAGES);
        }
    }

    pub fn open_session(&mut self) {
        self.session_open = true;
        self.focus_requested = true;
        self.idle_since = None;
    }

    pub fn close_session(&mut self) {
        self.session_open = false;
        self.idle_since = None;
        self.session_rect = None;
    }

    pub fn toggle_session(&mut self) {
        if self.session_open { self.close_session() } else { self.open_session() }
    }

    fn remember(&mut self, line: &str) {
        let line = line.trim();
        if !line.is_empty() && self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_owned());
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        self.browsing = None;
        self.completion = None;
    }

    /// Up (`back`) and Down at the prompt: the line typed before or after the one shown.
    /// Down past the latest brings back what was being typed.
    pub fn browse(&mut self, back: bool) {
        let len = self.history.len();
        let at = match (&self.browsing, back) {
            (_, _) if len == 0 => return,
            (None, true) => len - 1,
            (None, false) => return,
            (Some((i, _)), true) => i.saturating_sub(1),
            (Some((i, _)), false) if i + 1 < len => i + 1,
            (Some(_), false) => {
                if let Some((_, typed)) = self.browsing.take() {
                    self.input = typed;
                }
                self.cursor_to_end = true;
                return;
            }
        };
        let typed = match self.browsing.take() {
            Some((_, typed)) => typed,
            None => std::mem::take(&mut self.input),
        };
        self.browsing = Some((at, typed));
        self.input = self.history[at].clone();
        self.completion = None;
        self.cursor_to_end = true;
    }

    /// Tab at the prompt. One name that fits completes it; several complete as far as
    /// they agree, and the next Tab steps through them. Only the first word completes.
    pub fn complete(&mut self, context: Context) {
        self.refresh_completion(context);
        if let Some(c) = self.completion.as_mut().filter(|c| c.names.len() > 1) {
            let next = c.shown.map_or(0, |i| (i + 1) % c.names.len());
            c.shown = Some(next);
            self.input = format!("{}{}", if c.slash { "/" } else { "" }, c.names[next]);
            self.cursor_to_end = true;
            return;
        }
        if self.input.trim().contains(char::is_whitespace) {
            return;
        }
        let slash = self.input.trim_start().starts_with('/');
        let names = completions(&self.input, context, self.session_open);
        let prefix = if slash { "/" } else { "" };
        match names.as_slice() {
            [] => {}
            [one] => {
                self.input = format!("{prefix}{one}");
                self.completion = None;
            }
            [first, rest @ ..] => {
                let common = rest.iter().fold(first.len(), |n, name| {
                    first.bytes().zip(name.bytes()).take(n).take_while(|(a, b)| a == b).count()
                });
                let typed = self.input.trim().trim_start_matches('/').len();
                if common > typed {
                    self.input = format!("{prefix}{}", &first[..common]);
                }
                self.completion = Some(Completion { names, shown: None, context, session: self.session_open, slash });
            }
        }
        self.cursor_to_end = true;
    }

    fn refresh_completion(&mut self, context: Context) {
        if self.completion.as_ref().is_some_and(|c| c.context != context || c.session != self.session_open) {
            self.completion = None;
        }
    }
}

/// The command a name stands for: its id, or its label, either case. Where two commands
/// share a label, the one the context offers wins.
pub fn named(name: &str, context: Context) -> Option<&'static CommandSpec> {
    let name = name.trim().to_lowercase();
    let called = |c: &CommandSpec| {
        c.id == name || c.label.to_lowercase() == name || c.tile.is_some_and(|tile| tile.to_lowercase() == name)
    };
    let found: Vec<&'static CommandSpec> = commands::all().iter().filter(|c| c.in_app() && called(c)).collect();
    found.iter().find(|c| c.available(context)).or(found.first()).copied()
}

/// The names Tab offers for the start of one: the ids of the commands the context offers,
/// with the session's own words while it is open, in alphabetical order.
pub fn completions(start: &str, context: Context, session: bool) -> Vec<&'static str> {
    let start = start.trim().trim_start_matches('/').to_lowercase();
    let mut names: Vec<&'static str> =
        commands::all().iter().filter(|c| c.available(context) && c.id.starts_with(&start)).map(|c| c.id).collect();
    if session {
        names.extend(CLOSE_WORDS.iter().filter(|w| w.starts_with(&start)));
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// What a typed line asks for.
#[derive(Debug)]
pub enum Typed<'a> {
    Nothing,
    /// A command, and what was typed after its name.
    Command(&'static CommandSpec, &'a str),
    /// A word that closes the session; only while it is open.
    Close,
    /// No command has that name. The closest commands, by search.
    Unknown(Vec<&'static CommandSpec>),
}

/// Reads a typed line. The whole line is tried as a name first, so a label of two words
/// works, then its first word, with the rest kept for the command.
pub fn resolve(line: &str, context: Context, session: bool) -> Typed<'_> {
    let line = line.trim();
    let bare = line.strip_prefix('/').unwrap_or(line).trim_start();
    if bare.is_empty() {
        return Typed::Nothing;
    }
    if session && CLOSE_WORDS.iter().any(|w| bare.eq_ignore_ascii_case(w)) {
        return Typed::Close;
    }
    if let Some(c) = named(bare, context) {
        return Typed::Command(c, "");
    }
    let (word, rest) = bare.split_once(char::is_whitespace).map_or((bare, ""), |(w, r)| (w, r.trim()));
    if let Some(c) = named(word, context) {
        return Typed::Command(c, rest);
    }
    Typed::Unknown(closest(word, context))
}

/// The commands closest to a name no command has: the ones whose id or label is a few
/// edits away, so a misspelling such as "filet" offers fillet, or else what the search
/// finds for it.
fn closest(word: &str, context: Context) -> Vec<&'static CommandSpec> {
    let word = word.to_lowercase();
    let most = (word.chars().count() / 3).max(1);
    let mut near: Vec<(usize, &'static CommandSpec)> = commands::all()
        .iter()
        .filter(|c| c.available(context))
        .filter_map(|c| {
            let d = edits(&word, c.id).min(edits(&word, &c.label.to_lowercase()));
            (d <= most).then_some((d, c))
        })
        .collect();
    near.sort_by_key(|(d, _)| *d);
    if near.is_empty() {
        return commands::search_here(&word, &History::default(), context)
            .into_iter()
            .take(3)
            .map(|m| m.command)
            .collect();
    }
    near.into_iter().take(3).map(|(_, c)| c).collect()
}

/// How many single-character insertions, deletions or substitutions turn `a` into `b`.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + usize::from(ca != *cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

fn unknown_text(line: &str, closest: &[&'static CommandSpec]) -> String {
    let word = line.trim().trim_start_matches('/').split_whitespace().next().unwrap_or_default();
    if closest.is_empty() {
        format!("No command is called \"{word}\"")
    } else {
        let names: Vec<&str> = closest.iter().map(|c| c.id).collect();
        format!("No command is called \"{word}\". Closest: {}", names.join(", "))
    }
}

/// Runs a typed command as its ribbon button would, and says what came of it: its label,
/// or why it did not run.
fn run(state: &mut AppState, command: &'static CommandSpec, rest: &str) -> String {
    let label = command.label_in(state);
    if command.action_now(state).is_none() {
        let why = command.hint_now(state).unwrap_or_else(|| "not available here".to_owned());
        return format!("{label}: {why}");
    }
    if command.id == "scene" {
        return match crate::viewport::scenes::Scene::parse(rest) {
            Some(scene) => {
                state.push(AppAction::SetScene(scene));
                format!("Scene: {}", scene.label())
            }
            None => format!("Choose a scene: {}", crate::viewport::scenes::Scene::ALL.map(|s| s.id()).join(", ")),
        };
    }
    state.run_command(command);
    if rest.is_empty() {
        label
    } else {
        format!("{label} · typed values are not read yet, so \"{rest}\" was left out")
    }
}

/// Enter at the bar's prompt.
fn submit_bar(state: &mut AppState, line: String) {
    let line = match line.trim() {
        "" => match state.command_line.history.last() {
            Some(last) => last.clone(),
            None => return,
        },
        _ => line,
    };
    state.command_line.remember(&line);
    match resolve(&line, Context::of(state), false) {
        Typed::Nothing | Typed::Close => {}
        Typed::Command(c, rest) if c.id == AI_COMMAND => {
            state.command_line.open_session();
            if !rest.is_empty() {
                state.chat.draft = rest.to_owned();
                state.push(AppAction::SendChat);
            }
        }
        Typed::Command(c, rest) => {
            let enabled = c.action_now(state).is_some();
            let said = run(state, c, rest);
            if !enabled || !rest.is_empty() {
                state.note(said, NoteKind::Info);
            }
        }
        Typed::Unknown(closest) => state.note(unknown_text(&line, &closest), NoteKind::Error),
    }
}

/// Enter at the session's prompt: a command's name, or `/` and a command, runs it there;
/// anything else is for the assistant.
fn submit_session(state: &mut AppState, line: String) {
    if line.trim().is_empty() {
        return;
    }
    state.command_line.remember(&line);
    let slash = line.trim_start().starts_with('/');
    let echo = |state: &mut AppState, said: String| {
        state.chat.messages.push(ChatMessage::new(Role::Command, line.trim()));
        state.chat.messages.push(ChatMessage::new(Role::System, said));
    };
    match resolve(&line, Context::of(state), true) {
        Typed::Nothing => {}
        Typed::Close => state.command_line.close_session(),
        Typed::Command(c, rest) if slash || rest.is_empty() || c.id == "scene" => {
            if c.id == AI_COMMAND {
                state.command_line.close_session();
                return;
            }
            let said = run(state, c, rest);
            echo(state, said);
        }
        Typed::Unknown(closest) if slash => echo(state, unknown_text(&line, &closest)),
        _ => {
            state.chat.draft = line.trim().to_owned();
            state.send_chat();
        }
    }
}

/// The Edit Suite bar stays below history; its session covers history without moving the viewport.
pub fn panel(root: &mut egui::Ui, state: &mut AppState, status: &Status) {
    let now = root.input(|i| i.time);
    let activity = root.input(|i| {
        i.events.iter().any(|event| match event {
            egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_) => true,
            egui::Event::PointerMoved(pos) | egui::Event::PointerButton { pos, .. } => {
                state.command_line.session_rect.is_some_and(|rect| rect.contains(*pos))
            }
            egui::Event::MouseWheel { .. } => i
                .pointer
                .hover_pos()
                .is_some_and(|pos| state.command_line.session_rect.is_some_and(|rect| rect.contains(pos))),
            _ => false,
        })
    });
    if state.command_line.session_open {
        let since = state.command_line.idle_since.get_or_insert(now);
        if activity || state.chat.busy() {
            *since = now;
        }
        if now - *since >= SESSION_IDLE_SECONDS {
            state.command_line.close_session();
        } else {
            root.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }
    let available = root.available_rect_before_wrap();
    let was_open = state.command_line.session_open;
    let bar_rect = egui::Panel::bottom(bar_id())
        .exact_size(theme::COMMAND_LINE_HEIGHT)
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::command_line()).inner_margin(egui::Margin::ZERO))
        .show(root, |ui| bar(ui, state, status, was_open))
        .response
        .rect;
    if !state.command_line.session_open {
        return;
    }
    if !was_open {
        state.command_line.focus_requested = true;
    }
    let max = (available.height() - theme::COMMAND_LINE_HEIGHT - 100.0).max(SESSION_MIN_HEIGHT);
    let height = state.command_line.settings.session_height.clamp(SESSION_MIN_HEIGHT, max);
    let rect = Rect::from_min_max(pos2(bar_rect.left(), bar_rect.top() - height), bar_rect.right_top());
    state.command_line.session_rect = Some(rect);
    egui::Area::new(session_id().with("overlay")).fixed_pos(rect.min).order(egui::Order::Foreground).show(
        root.ctx(),
        |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            let region = ui.interact(rect, ui.id().with("session_region"), Sense::hover());
            region.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "AI session"));
            session(ui, state);
            let handle = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 5.0));
            let resize = ui
                .interact(handle, ui.id().with("resize_session"), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            if resize.dragged()
                && let Some(pointer) = resize.interact_pointer_pos()
            {
                state.command_line.settings.session_height =
                    (bar_rect.top() - pointer.y).clamp(SESSION_MIN_HEIGHT, max);
            }
        },
    );
}

/// The bar: the chips, then the prompt, or while the session is open a line saying the
/// typing happens above, then the status. The chips scroll sideways once they would crowd
/// out the other two.
fn bar(ui: &mut egui::Ui, state: &mut AppState, status: &Status, session_open: bool) {
    if let Some(note) = &status.note {
        state.command_line.keep_message(note);
    }
    let rect = ui.max_rect();
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, theme::line()));
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add_space(8.0);
        egui::ScrollArea::horizontal()
            .id_salt("chip_row")
            .max_width((ui.available_width() - PROMPT_MIN_WIDTH - STATUS_MIN_WIDTH - 220.0).max(24.0))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .show(ui, |ui| ui.horizontal_centered(|ui| chips(ui, state)));

        ai_chip(ui, state);

        ui.add_space(6.0);
        let x = ui.cursor().left();
        ui.painter().vline(x, rect.y_range().shrink(7.0), Stroke::new(1.0, theme::line()));
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.add_space(6.0);
            status_row(
                ui,
                status,
                &state.command_line.messages,
                (ui.available_width() - PROMPT_MIN_WIDTH - 200.0).max(STATUS_MIN_WIDTH),
            );
            if state.start.is_none() {
                crate::bottom_popovers::show_right_controls(ui, state);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if session_open {
                    let text = format!("Typing goes to the session above · Esc or {} closes it", CLOSE_WORDS[0]);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(text).font(theme::mono(theme::text::LABEL)).color(theme::muted()),
                        )
                        .truncate(),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("Command:")
                            .font(theme::mono(theme::text::LABEL))
                            .color(theme::command_prompt()),
                    );
                    prompt(ui, state, false);
                }
            });
        });
    });
}

/// One line of status text, cut short with an ellipsis past `width`.
fn status_text(ui: &egui::Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// The status on the bar, at most `room` wide: the headline and the position first, then
/// a fresh note and as many details as fit. A click lists all of it.
fn status_row(ui: &mut egui::Ui, status: &Status, messages: &std::collections::VecDeque<Shown>, room: f32) {
    const GAP: f32 = 14.0;
    const MARGIN: f32 = 6.0;
    let room = room.max(STATUS_MIN_WIDTH) - 2.0 * MARGIN;
    let small = theme::font(theme::text::LABEL);
    let (headline, color) = &status.headline;
    let headline = status_text(ui, headline, theme::font_semibold(theme::text::LABEL), *color, room * 0.6);
    let mut position = status_text(ui, &status.position, small.clone(), theme::muted(), room - headline.size().x - GAP);
    let widest = ui.painter().layout_no_wrap(WIDEST_POSITION.to_owned(), small.clone(), theme::muted()).size().x;
    let mut left = room - headline.size().x - GAP - widest.max(position.size().x);
    let mut middle = Vec::new();
    let mut cut = None;
    if let Some(note) = status.note.as_ref().filter(|n| n.fresh) {
        let whole = ui.painter().layout_no_wrap(note.text.clone(), small.clone(), note.color).size().x;
        // A message that does not fit takes the pointer's place too while it is new.
        if whole > left - GAP && !note.lasts {
            position = status_text(ui, "", small.clone(), theme::muted(), 1.0);
            left = room - headline.size().x - GAP;
        }
        if whole > left - GAP {
            cut = Some(note.text.clone());
        }
        if left > GAP + 40.0 {
            let galley = status_text(ui, &note.text, small.clone(), note.color, left - GAP);
            left -= GAP + galley.size().x;
            middle.push(galley);
        }
    }
    for detail in &status.details {
        let galley = ui.painter().layout_no_wrap(detail.clone(), small.clone(), theme::muted());
        if GAP + galley.size().x > left {
            break;
        }
        left -= GAP + galley.size().x;
        middle.push(galley);
    }
    let width = headline.size().x + GAP + position.size().x + middle.iter().map(|g| GAP + g.size().x).sum::<f32>();
    let (rect, resp) = ui.allocate_exact_size(vec2(width + 2.0 * MARGIN, 24.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Status details"));
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::hover());
    }
    let mut x = rect.left() + MARGIN;
    for galley in std::iter::once(&headline).chain(&middle).chain(std::iter::once(&position)) {
        let at = pos2(x, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley.clone(), theme::ink());
        x += galley.size().x + GAP;
    }
    let resp = resp.on_hover_text(cut.unwrap_or_else(|| "Click for the full status and the last messages".to_owned()));
    egui::Popup::menu(&resp)
        .align(RectAlign::TOP_END)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| status_details(ui, status, messages));
}

/// Everything the status has to say, one line each, then the messages before the last one.
fn status_details(ui: &mut egui::Ui, status: &Status, messages: &std::collections::VecDeque<Shown>) {
    // A menu justifies its rows, which would stretch the words of a wrapped message.
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| status_lines(ui, status, messages));
}

fn status_lines(ui: &mut egui::Ui, status: &Status, messages: &std::collections::VecDeque<Shown>) {
    ui.set_width(340.0);
    let row = |ui: &mut egui::Ui, text: &str, color: Color32| {
        ui.add(egui::Label::new(egui::RichText::new(text).size(theme::text::LABEL).color(color)).wrap());
    };
    let (headline, color) = &status.headline;
    ui.label(egui::RichText::new(headline).family(theme::semibold()).size(theme::text::LABEL).color(*color));
    if let Some(note) = &status.note {
        row(ui, &note.text, note.color);
        if note.report && ui.link(egui::RichText::new("Open the import report").size(theme::text::LABEL)).clicked() {
            crate::import::report::request(ui.ctx());
            ui.close();
        }
    }
    for detail in &status.details {
        row(ui, detail, theme::muted());
    }
    if !status.position.is_empty() {
        row(ui, &status.position, theme::muted());
    }
    let earlier: Vec<&Shown> =
        messages.iter().filter(|m| status.note.as_ref().is_none_or(|note| note.text != m.text)).collect();
    if earlier.is_empty() {
        return;
    }
    ui.separator();
    ui.label(
        egui::RichText::new("Last messages").family(theme::semibold()).size(theme::text::LABEL).color(theme::ink()),
    );
    egui::ScrollArea::vertical()
        .id_salt("last_messages")
        .max_height((ui.ctx().content_rect().height() - 200.0).max(120.0))
        .show(ui, |ui| {
            for message in earlier {
                row(ui, &format!("{} · {}", ago(message.at.elapsed()), message.text), message.color);
            }
        });
}

/// How long ago a message showed, in words.
fn ago(since: std::time::Duration) -> String {
    match since.as_secs() {
        0..60 => "Just now".to_owned(),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s => format!("{} h ago", s / 3600),
    }
}

/// The prompt's text field, with Tab, Up, Down, Enter and Escape taken before it sees them.
fn prompt(ui: &mut egui::Ui, state: &mut AppState, session: bool) {
    let id = if session { input_id().with("overlay") } else { input_id() };
    let focused = ui.memory(|m| m.has_focus(id));
    let none = Modifiers::NONE;
    let (tab, up, down, enter, escape) = if focused {
        ui.input_mut(|i| {
            (
                i.consume_key(none, Key::Tab),
                i.consume_key(none, Key::ArrowUp),
                i.consume_key(none, Key::ArrowDown),
                i.consume_key(none, Key::Enter),
                i.consume_key(none, Key::Escape),
            )
        })
    } else {
        Default::default()
    };
    let context = Context::of(state);
    state.command_line.refresh_completion(context);
    if up || down {
        state.command_line.browse(up);
    }
    if tab {
        state.command_line.complete(context);
    }
    let (ink, hint, hint_ink) = if session {
        let ink = theme::terminal_ink();
        let hint_ink = ink.lerp_to_gamma(theme::terminal_bg(), 0.4);
        (ink, "Ask the assistant, or type a command".to_owned(), hint_ink)
    } else {
        let hint = if cfg!(target_arch = "wasm32") {
            "Type a command, Tab completes".to_owned()
        } else {
            format!("Type a command, Tab completes · {AI_COMMAND} opens the assistant")
        };
        (theme::ink(), hint, theme::muted())
    };
    let cl = &mut state.command_line;
    let edit = egui::TextEdit::singleline(&mut cl.input)
        .id(id)
        .font(theme::mono(theme::text::BODY))
        .text_color(ink)
        .hint_text(hint)
        .frame(egui::Frame::NONE)
        .desired_width(ui.available_width() - 12.0)
        .return_key(None)
        .event_filter(egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
    let resp = theme::add_text_edit_with_hint(ui, edit, hint_ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Command line"));
    if resp.changed() {
        cl.completion = None;
        cl.browsing = None;
    }
    if cl.focus_requested {
        resp.request_focus();
        cl.focus_requested = false;
    }
    if std::mem::take(&mut cl.cursor_to_end)
        && let Some(mut s) = egui::text_edit::TextEditState::load(ui.ctx(), id)
    {
        let end = egui::text::CCursor::new(cl.input.chars().count());
        s.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        s.store(ui.ctx(), id);
    }
    completion_list(ui, cl, &resp);
    if enter {
        let line = std::mem::take(&mut state.command_line.input);
        if session { submit_session(state, line) } else { submit_bar(state, line) }
    }
    if escape {
        let cl = &mut state.command_line;
        if !cl.input.is_empty() {
            cl.input.clear();
        } else if session && state.chat.busy() {
            state.stop_chat();
        } else if session {
            cl.close_session();
        } else {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    }
}

/// The names Tab found, over the prompt, while there are several.
fn completion_list(ui: &egui::Ui, cl: &mut CommandLine, field: &egui::Response) {
    let Some(c) = cl.completion.as_ref().filter(|c| c.names.len() > 1) else { return };
    let slash = if c.slash { "/" } else { "" };
    let mut picked = None;
    egui::Area::new(egui::Id::new("command_completions"))
        .order(egui::Order::Foreground)
        .fixed_pos(field.rect.left_top() - vec2(4.0, 6.0))
        .pivot(Align2::LEFT_BOTTOM)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                for (i, name) in c.names.iter().enumerate().take(14) {
                    let label = commands::get(name).map(|c| c.label).unwrap_or("closes the session");
                    let text = egui::RichText::new(format!("{name:<24}{label}")).font(theme::mono(theme::text::LABEL));
                    if ui.add(egui::Button::selectable(c.shown == Some(i), text)).clicked() {
                        picked = Some(*name);
                    }
                }
                if c.names.len() > 14 {
                    ui.label(egui::RichText::new(format!("{} more", c.names.len() - 14)).color(theme::muted()));
                }
            });
        });
    if let Some(name) = picked {
        cl.input = format!("{slash}{name}");
        cl.completion = None;
        cl.cursor_to_end = true;
        cl.focus_requested = true;
    }
}

/// The chip row, then + to add a chip. Takes a dropped command anywhere on the row.
fn chips(ui: &mut egui::Ui, state: &mut AppState) {
    let dragging = egui::DragAndDrop::payload::<ToolDrag>(ui.ctx());
    let start = ui.cursor().left();
    let tools = state.command_line.settings.tools.clone();
    let mut run = None;
    let mut drop: Option<(usize, &'static str)> = None;
    let mut remove = None;
    let mut reset = false;
    for (i, id) in tools.iter().enumerate() {
        let Some(command) = commands::get(id) else { continue };
        if !(command.shown)(state) {
            continue;
        }
        let resp = chip(ui, state, command, dragging.as_ref().is_some_and(|d| d.id == command.id));
        resp.dnd_set_drag_payload(ToolDrag { id: command.id });
        let pointer_x = ui.ctx().pointer_interact_pos().map_or(resp.rect.center().x, |p| p.x);
        let at = if pointer_x < resp.rect.center().x { i } else { i + 1 };
        if resp.dnd_hover_payload::<ToolDrag>().is_some() {
            let x = if at == i { resp.rect.left() - 2.5 } else { resp.rect.right() + 2.5 };
            ui.painter().vline(x, resp.rect.y_range().expand(2.0), Stroke::new(2.0, theme::command_prompt()));
        }
        if let Some(d) = resp.dnd_release_payload::<ToolDrag>() {
            drop = Some((at, d.id));
        }
        if resp.clicked() {
            run = Some(command);
        }
        menu::context(&resp, command.label, |ui| {
            if Row::new(Icon::Close, format!("Remove {} from the bar", command.label)).show(ui) {
                remove = Some(command.id);
            }
            if Row::new(Icon::Undo, "Reset the bar").show(ui) {
                reset = true;
            }
        });
    }
    let plus = add_button(ui, state);
    if let Some(d) = plus.dnd_release_payload::<ToolDrag>() {
        drop = Some((tools.len(), d.id));
    }
    let row = Rect::from_x_y_ranges(start..=ui.cursor().left(), ui.max_rect().y_range());
    let area = ui.interact(row, ui.id().with("chip_row"), Sense::hover());
    if let Some(d) = area.dnd_release_payload::<ToolDrag>() {
        drop = Some((tools.len(), d.id));
    }
    if let Some(d) = dragging {
        if area.contains_pointer() {
            ui.painter().rect_stroke(
                row.shrink2(vec2(-3.0, 4.0)),
                CornerRadius::same(theme::RADIUS),
                Stroke::new(1.0, theme::command_prompt()),
                StrokeKind::Inside,
            );
        }
        // The dragged command follows the pointer.
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            let label = commands::get(d.id).map_or(d.id, |c| c.label);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.id().with("chip_ghost")));
            let galley = painter.layout_no_wrap(
                label.to_owned(),
                theme::font_medium(theme::text::LABEL),
                theme::selection_ink(),
            );
            let r = Rect::from_min_size(p + vec2(12.0, 6.0), galley.size() + vec2(16.0, 8.0));
            painter.rect(
                r,
                CornerRadius::same(99),
                theme::selection_bg(),
                Stroke::new(1.0, theme::command_prompt()),
                StrokeKind::Inside,
            );
            painter.galley(r.center() - galley.size() / 2.0, galley, theme::selection_ink());
        }
    }
    let bar = &mut state.command_line.settings;
    if let Some((at, id)) = drop {
        bar.place(id, Some(at));
    }
    if let Some(id) = remove {
        bar.remove(id);
    }
    if reset {
        bar.tools = BarSettings::default().tools;
    }
    if let Some(command) = run {
        state.run_command(command);
    }
}

fn ai_chip(ui: &mut egui::Ui, state: &mut AppState) {
    let turns = state.chat.messages.iter().filter(|m| matches!(m.role, Role::User | Role::Command)).count();
    let label = if turns == 0 {
        "ai".to_owned()
    } else {
        format!("ai · {turns} {}", if turns == 1 { "turn" } else { "turns" })
    };
    let btn = egui::Button::new(
        egui::RichText::new(&label).font(theme::mono(theme::text::LABEL)).color(theme::terminal_ink()),
    )
    .fill(theme::terminal_bg())
    .stroke(Stroke::new(1.0, if state.command_line.session_open { theme::accent() } else { theme::terminal_bg() }))
    .corner_radius(CornerRadius::same(theme::RADIUS));
    if ui.add_sized(vec2(0.0, 22.0), btn).on_hover_text("Open the AI session").clicked() {
        state.command_line.open_session();
    }
}

/// One chip: the command's icon and label in a pill, lit while the command is on.
fn chip(ui: &mut egui::Ui, state: &AppState, command: &'static CommandSpec, lifted: bool) -> egui::Response {
    let label = command.tile_caption(state);
    let enabled = command.is_enabled(state);
    let active = (command.active)(state);
    let galley = ui.painter().layout_no_wrap(label.clone(), theme::font_medium(theme::text::LABEL), theme::ink());
    let size = vec2(galley.size().x + 36.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let name = format!("{label} on the command bar");
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, name.clone()));
    // A chip at rest has no outline; the one whose command is on has the accent's.
    let (fill, edge, ink) = if active {
        (theme::selection_bg(), Stroke::new(1.0, theme::command_prompt()), theme::selection_ink())
    } else if resp.hovered() && enabled {
        (theme::hover(), Stroke::NONE, theme::ink())
    } else {
        (theme::chip(), Stroke::NONE, if enabled { theme::ink() } else { theme::muted().gamma_multiply(0.7) })
    };
    let fill = if lifted { fill.gamma_multiply(0.4) } else { fill };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(99), fill, edge, StrokeKind::Inside);
    let icon = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0));
    icons::paint(painter, command.icon, icon, ink);
    painter.galley(pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    let tip = format!("{}\nDrag to move · right-click to remove", command.tip(state));
    resp.on_hover_text(tip)
}

/// + at the end of the row: a menu of the commands to add as chips.
fn add_button(ui: &mut egui::Ui, state: &mut AppState) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add a tool to the bar"));
    let bg = if resp.hovered() { theme::hover() } else { theme::panel() };
    ui.painter().rect(rect, CornerRadius::same(99), bg, Stroke::new(1.0, theme::line()), StrokeKind::Inside);
    let c = rect.center();
    let s = Stroke::new(1.4, theme::muted());
    ui.painter().hline((c.x - 4.5)..=(c.x + 4.5), c.y, s);
    ui.painter().vline(c.x, (c.y - 4.5)..=(c.y + 4.5), s);
    let resp = resp.on_hover_text("Add a tool to the bar, or drag a ribbon button here");
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(240.0);
        let field = ui.add(crate::look::outlined(
            egui::TextEdit::singleline(&mut state.command_line.adding)
                .hint_text("Find a command")
                .desired_width(f32::INFINITY),
        ));
        field.request_focus();
        let context = Context::of(state);
        let query = state.command_line.adding.trim().to_owned();
        let found: Vec<&'static CommandSpec> = if query.is_empty() {
            commands::all().iter().filter(|c| c.available(context)).take(12).collect()
        } else {
            commands::search_here(&query, &state.commands, context).into_iter().take(12).map(|m| m.command).collect()
        };
        for command in found {
            let on_bar = state.command_line.settings.position(command.id).is_some();
            let text = if on_bar { format!("{} (on the bar)", command.label) } else { command.label.to_owned() };
            if ui.add_enabled(!on_bar, egui::Button::new(text)).on_hover_text(command.doc).clicked() {
                state.command_line.settings.place(command.id, None);
                state.command_line.adding.clear();
                ui.close();
            }
        }
    });
    resp
}

/// The session pane: a header, the scrollback and the prompt, on the terminal's dark ground.
fn session(ui: &mut egui::Ui, state: &mut AppState) {
    let full = ui.max_rect();
    ui.painter().rect_filled(full, CornerRadius::ZERO, theme::terminal_bg());
    // Text egui colours itself, such as the prompt's hint and cursor, follows the dark ground.
    let visuals = ui.visuals_mut();
    visuals.widgets.noninteractive.fg_stroke.color = theme::terminal_ink();
    visuals.text_cursor.stroke.color = theme::terminal_accent();
    visuals.selection.bg_fill = theme::terminal_accent().gamma_multiply(0.35);
    let header = Rect::from_min_size(full.min, vec2(full.width(), 26.0));
    ui.painter().hline(full.x_range(), header.bottom(), Stroke::new(1.0, theme::terminal_line()));
    let reserve = 280.0;
    let left_part = Rect::from_min_max(header.min + vec2(12.0, 0.0), pos2(header.right() - reserve, header.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(left_part), |ui| {
        ui.horizontal_centered(|ui| {
            ui.label(
                egui::RichText::new("assistant").font(theme::mono(theme::text::SMALL)).color(theme::terminal_muted()),
            );
            crate::ai::picker::show(ui, state);
        });
    });

    let now = ui.input(|i| i.time);
    let left = (SESSION_IDLE_SECONDS - (now - state.command_line.idle_since.unwrap_or(now))).ceil().max(0.0);
    ui.painter().text(
        pos2(header.right() - 36.0, header.center().y),
        Align2::RIGHT_CENTER,
        format!("Collapses when idle, {left:.0} s"),
        theme::mono(theme::text::SMALL),
        theme::terminal_muted(),
    );

    let close = Rect::from_center_size(pos2(header.right() - 16.0, header.center().y), vec2(20.0, 20.0));
    let close_resp = ui.interact(close, ui.id().with("session_close"), Sense::click());
    close_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close the session"));
    if close_resp.hovered() {
        ui.painter().rect_filled(close, CornerRadius::same(4), theme::terminal_line());
    }
    icons::paint(ui.painter(), Icon::Close, close.shrink(5.0), theme::terminal_ink());
    if close_resp.on_hover_text("Close the session (Esc)").clicked() {
        state.command_line.close_session();
    }

    let prompt_h = 30.0;
    let body =
        Rect::from_min_max(pos2(full.left(), header.bottom() + 1.0), pos2(full.right(), full.bottom() - prompt_h));
    let mut actions = Vec::new();
    ui.scope_builder(egui::UiBuilder::new().max_rect(body.shrink2(vec2(12.0, 6.0))), |ui| {
        // The frame gives the scroll area's edge fades the dark ground to fade into.
        egui::Frame::new().fill(theme::terminal_bg()).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("session_scrollback")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    banner(ui);
                    let previewing = state.chat.preview.as_ref().map(|(id, _)| id.clone());
                    for msg in state.chat.messages.clone() {
                        let cards: Vec<(Proposal, bool)> = msg
                            .proposals
                            .iter()
                            .filter_map(|id| state.chat.book.get(id))
                            .map(|p| {
                                let mut p = p.clone();
                                p.status = state.proposal_status(&p.id).unwrap_or(p.status);
                                let undo = state.can_undo(&p.id);
                                (p, undo)
                            })
                            .collect();
                        line(ui, &msg, &cards, previewing.as_deref(), &mut actions);
                    }
                });
        });
    });
    for a in actions {
        state.push(a);
    }

    let row = Rect::from_min_max(pos2(full.left(), full.bottom() - prompt_h), full.max);
    ui.painter().hline(full.x_range(), row.top(), Stroke::new(1.0, theme::terminal_line()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(row.shrink2(vec2(12.0, 0.0))), |ui| {
        ui.horizontal_centered(|ui| {
            ui.label(egui::RichText::new("›").font(theme::mono(theme::text::HEADING)).color(theme::terminal_accent()));
            if state.chat.busy() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let stop = egui::Button::new(egui::RichText::new("Stop").font(theme::mono(theme::text::LABEL)));
                    if ui.add(stop).on_hover_text("Stop the answer (Esc)").clicked() {
                        state.push(AppAction::StopChat);
                    }
                    ui.label(
                        egui::RichText::new("working…")
                            .font(theme::mono(theme::text::LABEL))
                            .color(theme::terminal_muted()),
                    );
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| prompt(ui, state, true));
                });
            } else {
                prompt(ui, state, true);
            }
        });
    });
}

fn banner(ui: &mut egui::Ui) {
    let shortcut = commands::get(AI_COMMAND).and_then(CommandSpec::shortcut_text).unwrap_or_default();
    ui.label(
        egui::RichText::new("Welcome to the SolidDraft session.")
            .font(theme::mono(theme::text::BODY))
            .color(theme::terminal_accent()),
    );
    for text in [
        "Type a command's name to run it (Tab completes, a leading / always means a command),".to_owned(),
        "or write to the assistant in plain words: it reads the part and proposes changes you apply.".to_owned(),
        format!("Esc or {} closes the session; {AI_COMMAND} or {shortcut} opens it again.", CLOSE_WORDS[0]),
    ] {
        ui.label(egui::RichText::new(text).font(theme::mono(theme::text::LABEL)).color(theme::terminal_muted()));
    }
    ui.add_space(6.0);
}

fn text(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(theme::mono(theme::text::LABEL)).color(color)).wrap());
}

/// A line typed at the prompt: the prompt mark, then the text.
fn typed(ui: &mut egui::Ui, line: &str) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(egui::RichText::new("›").font(theme::mono(theme::text::LABEL)).color(theme::terminal_accent()));
        text(ui, line, theme::terminal_ink());
    });
}

fn line(
    ui: &mut egui::Ui,
    msg: &ChatMessage,
    cards: &[(Proposal, bool)],
    previewing: Option<&str>,
    actions: &mut Vec<AppAction>,
) {
    match msg.role {
        Role::System => text(ui, &msg.text, theme::terminal_muted()),
        Role::User | Role::Command => typed(ui, &msg.text),
        Role::Assistant => {
            if !msg.text.is_empty() {
                text(ui, &msg.text, theme::terminal_ink());
            } else if msg.streaming && msg.tools.is_empty() {
                text(ui, "Thinking…", theme::terminal_muted());
            }
            for t in &msg.tools {
                tool_line(ui, t);
            }
            for (p, can_undo) in cards {
                proposal_card(ui, p, *can_undo, previewing == Some(p.id.as_str()), actions);
            }
        }
    }
}

fn tool_line(ui: &mut egui::Ui, t: &ToolActivity) {
    let (said, color) = match &t.state {
        ToolState::Running(0) => (format!("  └ {} …", t.name), theme::terminal_muted()),
        ToolState::Running(bytes) => (format!("  └ {} … {bytes} bytes", t.name), theme::terminal_muted()),
        ToolState::Done(s) => (format!("  └ {} · {s}", t.name), theme::terminal_muted()),
        ToolState::Failed(e) => (format!("  └ {} failed: {e}", t.name), theme::error()),
    };
    text(ui, &said, color);
}

fn proposal_card(ui: &mut egui::Ui, p: &Proposal, can_undo: bool, previewing: bool, actions: &mut Vec<AppAction>) {
    let inactive = matches!(p.status, ProposalStatus::Discarded | ProposalStatus::Undone);
    let (accent, ink) = if inactive {
        (theme::terminal_line(), theme::terminal_muted())
    } else {
        (theme::terminal_accent(), theme::terminal_ink())
    };
    ui.add_space(4.0);
    egui::Frame::new()
        .stroke(Stroke::new(1.0, accent))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            let status = match &p.status {
                ProposalStatus::Pending => "proposal",
                ProposalStatus::Applied { .. } => "applied",
                ProposalStatus::Undone => "undone",
                ProposalStatus::Discarded => "discarded",
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("[{}] {status}", p.id))
                        .font(theme::mono(theme::text::LABEL))
                        .color(accent),
                );
                text(ui, &p.summary, ink);
            });
            let value_width = (ui.available_width() - 140.0).max(80.0);
            egui::Grid::new(("session_proposal", &p.id)).num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                for (k, v) in &p.rows {
                    ui.label(
                        egui::RichText::new(k).font(theme::mono(theme::text::LABEL)).color(theme::terminal_muted()),
                    );
                    ui.scope(|ui| {
                        ui.set_max_width(value_width);
                        ui.add(
                            egui::Label::new(egui::RichText::new(v).font(theme::mono(theme::text::LABEL)).color(ink))
                                .wrap(),
                        );
                    });
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            match &p.status {
                ProposalStatus::Pending => {
                    ui.horizontal(|ui| {
                        if p.preview.result.is_some() {
                            let label = if previewing { "Hide preview" } else { "Preview" };
                            if ui.add(egui::Button::new(label).selected(previewing)).clicked() {
                                actions.push(AppAction::PreviewProposal(p.id.clone()));
                            }
                        }
                        let apply = egui::Button::new(egui::RichText::new("Apply").color(theme::terminal_bg()))
                            .fill(theme::terminal_accent())
                            .stroke(Stroke::NONE);
                        if ui.add(apply).clicked() {
                            actions.push(AppAction::ApplyProposal(p.id.clone()));
                        }
                        if ui.button("Discard").clicked() {
                            actions.push(AppAction::DiscardProposal(p.id.clone()));
                        }
                    });
                }
                ProposalStatus::Applied { .. } => {
                    ui.horizontal_wrapped(|ui| {
                        text(ui, p.applied_text(), theme::terminal_muted());
                        if ui.add_enabled(can_undo, egui::Button::new(format!("Undo {}", p.id))).clicked() {
                            actions.push(AppAction::UndoProposal(p.id.clone()));
                        }
                    });
                }
                ProposalStatus::Undone | ProposalStatus::Discarded => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part() -> Context {
        Context::default()
    }

    #[test]
    fn names_run_by_id_or_label_and_the_rest_is_kept() {
        let id = |line: &str| match resolve(line, part(), false) {
            Typed::Command(c, rest) => Some((c.id, rest.to_owned())),
            _ => None,
        };
        assert_eq!(id("zoom_fit"), Some(("zoom_fit", String::new())));
        assert_eq!(id("Fit"), Some(("zoom_fit", String::new())), "a label works, in any case");
        assert_eq!(id("  find issues "), Some(("find_issues", String::new())), "a label of two words");
        assert_eq!(id("/extrude"), Some(("extrude", String::new())));
        assert_eq!(id("ai add a boss"), Some((AI_COMMAND, "add a boss".to_owned())));
        assert!(matches!(resolve("   ", part(), false), Typed::Nothing));
        assert!(matches!(resolve("filet", part(), false), Typed::Unknown(c) if c.iter().any(|c| c.id == "fillet")));
        assert!(matches!(resolve("model_summary", part(), false), Typed::Unknown(_)), "agent-only commands stay out");
    }

    /// Only a refusal is worded for the user. A file the user named is shown as it is named.
    #[test]
    fn a_note_that_something_was_done_is_shown_as_it_is() {
        let note = |text: &str, kind| {
            let note = Note { text: text.into(), kind, at: web_time::Instant::now(), report: false, plain: false };
            StatusNote::of(&note).text
        };
        for done in ["Exported part-numbers.pdf", "Saved kernel proof 2.dwprt", "Exported numbers.top-view.pdf"] {
            assert_eq!(note(done, NoteKind::Ok), done);
        }
        assert!(note("mass_properties failed (status 0): x", NoteKind::Error).starts_with("The mass properties"));
    }

    #[test]
    fn edits_count_single_character_changes() {
        assert_eq!(edits("filet", "fillet"), 1);
        assert_eq!(edits("extrdue", "extrude"), 2);
        assert_eq!(edits("", "fit"), 3);
        assert_eq!(edits("fit", "fit"), 0);
    }

    #[test]
    fn a_shared_label_takes_the_command_the_workspace_offers() {
        let drawing = Context { drawing: true, ..Default::default() };
        assert_eq!(named("explain", part()).map(|c| c.id), Some("explain"));
        assert_eq!(named("explain", drawing).map(|c| c.id), Some("drawing_explain"));
    }

    #[test]
    fn close_words_close_only_the_session() {
        assert!(matches!(resolve("exit", part(), true), Typed::Close));
        assert!(matches!(resolve("/Close", part(), true), Typed::Close));
        assert!(matches!(resolve("close sketch", part(), false), Typed::Command(c, _) if c.id == "exit_sketch"));
    }

    #[test]
    fn tab_completes_then_steps_through_the_names() {
        let mut cl = CommandLine { input: "zoom".into(), ..Default::default() };
        cl.complete(part());
        assert_eq!(cl.input, "zoom_fit", "one name fits");
        cl.input = "view_b".into();
        cl.complete(part());
        assert_eq!(cl.input, "view_b", "view_back and view_bottom agree no further");
        cl.complete(part());
        assert_eq!(cl.input, "view_back");
        cl.complete(part());
        assert_eq!(cl.input, "view_bottom");
        cl.complete(part());
        assert_eq!(cl.input, "view_back", "and round again");
        let mut cl = CommandLine { input: "/ex".into(), session_open: true, ..Default::default() };
        cl.complete(part());
        assert!(cl.input.starts_with("/ex"), "the slash stays: {}", cl.input);
        assert!(completions("ex", part(), true).contains(&"exit"));
        assert!(!completions("ex", part(), false).contains(&"exit"));
    }

    #[test]
    fn tab_rebuilds_cached_names_after_the_command_context_changes() {
        for session_open in [false, true] {
            let mut cl = CommandLine {
                input: "re".into(),
                history: vec!["zoom_fit".into()],
                session_open,
                ..Default::default()
            };
            cl.complete(part());
            assert!(cl.completion.as_ref().unwrap().names.contains(&"replace_face"));
            let sketch = Context { sketch: true, ..part() };
            cl.complete(sketch);
            assert_eq!(cl.input, "re", "several names still fit");
            let names = cl.completion.as_ref().unwrap().names.clone();
            assert!(!names.contains(&"replace_face"));
            assert!(!names.is_empty());
            for _ in 0..names.len() * 2 {
                cl.complete(sketch);
                assert!(names.contains(&cl.input.as_str()));
            }
            assert_eq!(cl.history, ["zoom_fit"]);
        }
    }

    #[test]
    fn up_and_down_walk_the_history_and_come_back_to_the_typing() {
        let mut cl = CommandLine::default();
        cl.browse(true);
        assert_eq!(cl.input, "", "nothing typed yet");
        for line in ["extrude", "fillet", "fillet", "zoom_fit"] {
            cl.remember(line);
        }
        assert_eq!(cl.history, ["extrude", "fillet", "zoom_fit"], "a repeat is kept once");
        cl.input = "half typed".into();
        cl.browse(true);
        assert_eq!(cl.input, "zoom_fit");
        cl.browse(true);
        cl.browse(true);
        cl.browse(true);
        assert_eq!(cl.input, "extrude", "stops at the oldest");
        cl.browse(false);
        assert_eq!(cl.input, "fillet");
        cl.browse(false);
        cl.browse(false);
        assert_eq!(cl.input, "half typed");
    }

    #[test]
    fn chips_move_add_and_clean_up() {
        let mut bar = BarSettings::default();
        assert_eq!(bar.tools, DEFAULT_TOOLS);
        bar.place("zoom_fit", Some(0));
        assert_eq!(bar.tools[0], "zoom_fit");
        bar.place("zoom_fit", Some(3));
        assert_eq!(bar.tools, ["sketch_select", "cancel", "zoom_fit", "measure", "normal_to"]);
        bar.place("fillet", None);
        assert_eq!(bar.tools.last().unwrap(), "fillet");
        bar.remove("cancel");
        assert!(bar.position("cancel").is_none());
        let stale = BarSettings {
            tools: vec!["fillet".into(), "gone".into(), "model_summary".into(), "fillet".into()],
            session_height: f32::NAN,
        };
        let clean = stale.cleaned();
        assert_eq!(clean.tools, ["fillet"]);
        assert_eq!(clean.session_height, SESSION_DEFAULT_HEIGHT);
    }
}
