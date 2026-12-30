//! Where the user is looking: a refusal, or an answer that nothing else on the screen shows,
//! stands in the panel that was used or beside what was pressed, until the next press or key.
//! The status bar keeps a copy.
//!
//! Every message of a command comes this way, from [`AppState::note`](crate::state::AppState::note)
//! and from the drawing's session. What a panel already says in its own box is not said twice.

use crate::look::{self, Tone};
use crate::state::{AppState, NoteKind};
use egui::{Context, Id, Pos2, Rect, Ui, pos2};
use std::collections::HashMap;

/// A place a panel keeps for the answer to what was done in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Host {
    /// The options sheet.
    Sheet,
    /// The properties pane of the side column.
    Props,
}

/// What the user did last.
#[derive(Clone, Debug, Default)]
struct Act {
    /// Where the pointer was; `None` for a key.
    pos: Option<Pos2>,
    command: Option<&'static str>,
    /// The panels that stood when it was done: one that was not there was opened by it.
    stood: Vec<Host>,
}

#[derive(Clone, Debug)]
struct Answer {
    words: String,
    tone: Tone,
}

#[derive(Default)]
pub struct State {
    act: Option<Act>,
    shown: Option<Answer>,
    /// Drawn since it came.
    drawn: bool,
    /// Hosted by a panel this frame.
    hosted: bool,
    /// Where each command's tile was drawn in this frame.
    tiles: HashMap<&'static str, Rect>,
    hosts: Vec<(Host, Rect)>,
}

impl State {
    /// A command ran, from a tile, a menu, a key or a typed name.
    pub(crate) fn ran(&mut self, command: &'static str) {
        self.shown = None;
        let stood = self.stood();
        self.act.get_or_insert_with(|| Act { stood, ..Act::default() }).command = Some(command);
    }

    /// Where a command's tile is, to stand beside it.
    pub(crate) fn tile(&mut self, command: &'static str, rect: Rect) {
        self.tiles.insert(command, rect);
    }

    /// A message of the app's. What was only done, and shows by itself, stays in the status bar.
    pub(crate) fn said(&mut self, words: &str, kind: NoteKind) {
        let tone = match kind {
            NoteKind::Error | NoteKind::Refused => Tone::Error,
            NoteKind::Warn => Tone::Warning,
            NoteKind::Answer => Tone::Done,
            NoteKind::Info | NoteKind::Ok => return,
        };
        // Nothing was pressed, so nobody is looking anywhere for it.
        if self.act.is_none() {
            return;
        }
        self.shown = Some(Answer { words: words.to_owned(), tone });
        self.drawn = false;
    }

    /// Whether an answer waits for a frame to draw it.
    pub(crate) fn owed(&self) -> bool {
        self.shown.is_some() && !self.drawn
    }

    fn stood(&self) -> Vec<Host> {
        self.hosts.iter().map(|(host, _)| *host).collect()
    }

    /// Whether the panel `host` at `rect` is where the answer belongs: the command opened it,
    /// the press was inside it, or what was done was not a command from a tile or a menu, as
    /// a pick in the view while a panel stands.
    fn belongs(&self, host: Host, rect: Rect) -> bool {
        let Some(act) = &self.act else { return false };
        !act.stood.contains(&host)
            || act.pos.is_some_and(|at| rect.contains(at))
            || act.command.is_none()
            || act.pos.is_none()
    }
}

/// Takes what the user does in this frame, before anything else reads it.
pub(crate) fn begin(ctx: &Context, state: &mut AppState) {
    let (pressed, released, key) = ctx.input(|i| {
        let mut released = None;
        let mut key = false;
        let mut pressed = None;
        for event in &i.events {
            match event {
                egui::Event::PointerButton { pos, pressed: true, .. } => pressed = Some(*pos),
                egui::Event::PointerButton { pos, pressed: false, .. } => released = Some(*pos),
                egui::Event::Key { pressed: true, repeat: false, .. } => key = true,
                _ => {}
            }
        }
        (pressed, released, key)
    });
    let answers = &mut state.answers;
    if pressed.is_some() || key {
        answers.act = Some(Act { pos: pressed, command: None, stood: answers.stood() });
        answers.shown = None;
    }
    // A drag ends somewhere else than it began, and is answered there.
    if let (Some(at), Some(act)) = (released, answers.act.as_mut()) {
        act.pos = Some(at);
    }
    answers.tiles.clear();
    answers.hosts.clear();
    answers.hosted = false;
}

/// The box in a panel, above what the panel holds.
pub(crate) fn host(ui: &mut Ui, state: &mut AppState, host: Host) {
    if let Some(session) = state.drawing.session.as_mut()
        && let Some((words, kind)) = session.answer.take()
    {
        state.answers.said(&words, kind);
    }
    let rect = ui.max_rect();
    state.answers.hosts.push((host, rect));
    let Some(answer) = state.answers.shown.clone().filter(|_| state.answers.belongs(host, rect)) else { return };
    if state.answers.hosted {
        return;
    }
    let words = words(&answer);
    state.answers.drawn = true;
    state.answers.hosted = true;
    let width = ui.available_width();
    let at = ui.cursor().min;
    // A panel's answer lies over the panel's top without moving the controls below it: a
    // press on a field under it must not make the layout shift before the click lands.
    egui::Area::new(Id::new(("answer in panel", host)))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            look::message_ground(answer.tone).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                ui.set_max_width(width - 16.0);
                look::message_words(ui, answer.tone, words);
            });
        });
}

/// The words the status bar shows for it.
fn words(answer: &Answer) -> String {
    match answer.tone {
        Tone::Done => answer.words.clone(),
        Tone::Error | Tone::Warning => crate::geometry_message::for_user(&answer.words),
    }
}

/// The box beside what was pressed, when no panel holds the answer. Call it after everything
/// that may hold it is drawn.
pub(crate) fn show(ctx: &Context, state: &mut AppState) {
    if let Some(session) = state.drawing.session.as_mut()
        && let Some((words, kind)) = session.answer.take()
    {
        state.answers.said(&words, kind);
    }
    let answers = &mut state.answers;
    let Some(answer) = answers.shown.clone() else { return };
    if answers.hosted || answers.hosts.iter().any(|(host, rect)| answers.belongs(*host, *rect)) {
        return;
    }
    answers.drawn = true;
    let words = words(&answer);
    let tone = answer.tone;
    let act = answers.act.clone().unwrap_or_default();
    let tile = act.command.and_then(|command| answers.tiles.get(command)).copied();
    let free = crate::windows::free_view(ctx, state);
    let width = 320.0_f32.min(free.width().max(120.0));
    let (anchor_x, anchor_y, below) = match (tile, act.pos) {
        (Some(tile), Some(pointer)) if !tile.contains(pointer) => {
            let y = if pointer.y < free.top() {
                free.top()
            } else if pointer.y > free.bottom() {
                free.bottom()
            } else {
                pointer.y
            };
            let below = pointer.y <= free.center().y;
            (pointer.x, if below { (y + 6.0).max(free.top()) } else { (y - 6.0).min(free.bottom()) }, below)
        }
        (Some(tile), _) => {
            if tile.bottom() <= free.top() {
                (tile.left(), free.top(), true)
            } else if tile.top() >= free.bottom() {
                (tile.left(), free.bottom(), false)
            } else if tile.center().y <= free.center().y {
                (tile.left(), (tile.bottom() + 6.0).max(free.top()), true)
            } else {
                (tile.left(), (tile.top() - 6.0).min(free.bottom()), false)
            }
        }
        (None, Some(pointer)) => {
            let y = if pointer.y < free.top() {
                free.top()
            } else if pointer.y > free.bottom() {
                free.bottom()
            } else {
                pointer.y
            };
            let below = pointer.y <= free.center().y;
            (pointer.x, if below { (y + 6.0).max(free.top()) } else { (y - 6.0).min(free.bottom()) }, below)
        }
        // A typed name or a key: below the bars over the view.
        (None, None) => (free.center().x, free.top(), true),
    };
    let x = if tile.is_none() && act.pos.is_none() {
        (anchor_x - width / 2.0).clamp(free.left(), (free.right() - width).max(free.left()))
    } else {
        anchor_x.clamp(free.left(), (free.right() - width).max(free.left()))
    };
    let (pivot, at) = if below {
        (egui::Align2::LEFT_TOP, pos2(x, anchor_y))
    } else {
        (egui::Align2::LEFT_BOTTOM, pos2(x, anchor_y))
    };
    let id = Id::new("answer beside");
    if egui::AreaState::load(ctx, id).is_none() {
        ctx.request_discard("the answer's first pass only measures it");
    }
    egui::Area::new(id).order(egui::Order::Foreground).pivot(pivot).fixed_pos(at).interactable(false).show(ctx, |ui| {
        look::message_ground(tone).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
            ui.set_max_width(width - 16.0);
            look::message_words(ui, tone, words);
        });
    });
}
