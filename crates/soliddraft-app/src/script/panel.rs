//! The script panel: the text of the script the open part keeps, to read, edit and run.

use std::collections::HashMap;

use egui::text::LayoutJob;
use egui::{Button, FontId, RichText, ScrollArea, TextEdit, Ui};
use serde_json::Value;
use soliddraft_document::DocumentId;
use soliddraft_script::Failure;

use super::job::{self, Task, Whose};
use crate::state::{AppState, NoteKind};

/// What the panel holds between frames. A text the user has changed and not run belongs to
/// its part: another part shows its own, and the text is there again with its part.
#[derive(Default)]
pub struct Panel {
    /// Whether it is on screen.
    pub open: bool,
    /// The text as the user has it.
    pub draft: String,
    /// The part's own text when the draft began.
    from: String,
    /// Why the last run of the draft failed, with its line.
    failed: Option<(String, Option<u32>)>,
    /// The part the draft is of. None before the panel has shown one.
    part: Option<DocumentId>,
    /// The changed texts of other parts, each with the part's own when it began.
    others: HashMap<DocumentId, (String, String)>,
}

impl Panel {
    /// Whether the user has changed the text and not run it.
    pub fn edited(&self) -> bool {
        self.draft != self.from
    }

    /// Shows the part's own text again.
    pub fn discard(&mut self, own: &str) {
        self.draft = own.to_owned();
        self.from = own.to_owned();
        self.failed = None;
    }

    /// Turns to a part and its own text.
    fn turn_to(&mut self, part: DocumentId, own: &str) {
        if self.part.is_some_and(|shown| shown != part) {
            if self.edited()
                && let Some(shown) = self.part
            {
                self.others.insert(shown, (std::mem::take(&mut self.draft), std::mem::take(&mut self.from)));
            }
            self.discard(own);
            if let Some((draft, from)) = self.others.remove(&part) {
                (self.draft, self.from) = (draft, from);
            }
        }
        self.part = Some(part);
        if !self.edited() && self.from != own {
            self.discard(own);
        }
    }
}

/// The open part's own text.
fn own_text(state: &AppState) -> String {
    state.doc.model().script().map(|script| script.source.clone()).unwrap_or_default()
}

/// Runs the draft: the part becomes what it makes.
pub fn run(state: &mut AppState) {
    let (part, own) = (state.doc.instance(), own_text(state));
    let panel = &mut state.script.panel;
    panel.turn_to(part, &own);
    panel.failed = None;
    let source = panel.draft.clone();
    if let Err(why) = job::start(state, Task::Run { source, fresh: true }, Whose::Panel) {
        state.note(why, NoteKind::Error);
    }
}

/// The Save part as script command: writes the part as a script and keeps it with the part.
pub fn save_as_script(state: &mut AppState) {
    state.script.panel.open = true;
    if state.doc.model().script().is_some() {
        return;
    }
    if let Err(why) = job::start(state, Task::Write, Whose::Written) {
        state.script.panel.failed = Some((why.clone(), None));
        state.note(why, NoteKind::Error);
    }
}

/// Notes what a run that the panel started on `part` came to. `source` is the text that ran:
/// what the user has typed since stays.
pub(super) fn ended(state: &mut AppState, part: DocumentId, source: &str, ran: &Result<Value, Failure>) {
    let own = own_text(state);
    let open = state.doc.instance();
    let panel = &mut state.script.panel;
    if part != open || panel.part.is_some_and(|shown| shown != open) {
        return;
    }
    match ran {
        Ok(_) if panel.draft == source || !panel.edited() => panel.discard(&own),
        Ok(_) => (panel.from, panel.failed) = (own, None),
        Err(failure) => panel.failed = Some((failure.message.clone(), failure.line)),
    }
}

/// Draws the panel, when it is open.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    if !state.script.panel.open {
        return;
    }
    let script = state.doc.model().script().map(|script| (script.name.clone(), script.source.clone()));
    let own = own_text(state);
    state.script.panel.turn_to(state.doc.instance(), &own);
    let (mut open, mut asked) = (true, None);
    let busy = job::busy(state);
    let some = !state.doc.features.is_empty();
    let panel = &mut state.script.panel;
    egui::Window::new("Script")
        .open(&mut open)
        .default_size([480.0, 420.0])
        .min_width(320.0)
        .default_pos([(ctx.content_rect().right() - 510.0).max(0.0), 150.0])
        .show(ctx, |ui| match &script {
            None => {
                ui.label(
                    "This part keeps no script. Run a script that builds the whole part, or save this part as one.",
                );
                if control(ui, some && !busy, "Save part as script") {
                    asked = Some(Asked::Save);
                }
                said(ui, panel);
            }
            Some((name, _)) => {
                ui.label(if name.is_empty() { "The script that makes this part." } else { name.as_str() });
                ui.horizontal(|ui| {
                    let edited = panel.edited();
                    for (label, on, asks) in [
                        ("Run", edited && !busy, Asked::Run),
                        ("Discard changes", edited, Asked::Discard),
                        ("Save a copy", true, Asked::Copy),
                        ("Remove script", !busy, Asked::Remove),
                    ] {
                        if control(ui, on, label) {
                            asked = Some(asks);
                        }
                    }
                });
                if panel.edited() && panel.from != own {
                    ui.label("The part has changed since you began to edit. Run replaces that change.");
                }
                said(ui, panel);
                text(ui, panel);
            }
        });
    panel.open = open;
    match asked {
        Some(Asked::Run) => run(state),
        Some(Asked::Discard) => state.script.panel.discard(&own),
        Some(Asked::Copy) => save_copy(state, &own),
        Some(Asked::Save) => save_as_script(state),
        Some(Asked::Remove) => {
            if let Err(why) = state.doc.drop_script() {
                state.note(why, NoteKind::Error);
            } else {
                state.script.panel.discard("");
                state.note("The part no longer keeps its script. Undo brings it back.", NoteKind::Info);
            }
        }
        None => {}
    }
}

#[derive(Clone, Copy)]
enum Asked {
    Run,
    Discard,
    Copy,
    Save,
    Remove,
}

fn control(ui: &mut Ui, on: bool, label: &str) -> bool {
    let button = ui.add_enabled(on, Button::new(label));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(format!("Script {label}"), button.rect);
    button.clicked()
}

fn said(ui: &mut Ui, panel: &Panel) {
    if let Some((why, line)) = &panel.failed {
        let at = line.map(|line| format!("Line {line}: ")).unwrap_or_default();
        ui.label(RichText::new(format!("{at}{why}")).color(ui.visuals().error_fg_color));
    }
}

/// The text with its line numbers, which the messages name.
fn text(ui: &mut Ui, panel: &mut Panel) {
    let font = crate::theme::mono(crate::theme::text::BODY);
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let color = ui.visuals().text_color();
    ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let lines = panel.draft.split('\n').count();
            let numbers = (1..=lines).map(|n| format!("{n:>3}")).collect::<Vec<_>>().join("\n");
            let numbers = LayoutJob::simple(numbers, font.clone(), ui.visuals().weak_text_color(), f32::INFINITY);
            ui.add(egui::Label::new(numbers).selectable(false));
            let mut layout = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                let job = LayoutJob::simple(text.as_str().to_owned(), font.clone(), color, f32::INFINITY);
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let field = TextEdit::multiline(&mut panel.draft)
                .id_salt("part_script")
                .code_editor()
                .font(font.clone())
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .desired_rows(((ui.available_height() / height) as usize).max(4))
                .desired_width(f32::INFINITY)
                .layouter(&mut layout);
            let field = ui.add(field);
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control(
                "Script text",
                egui::Rect::from_min_size(field.rect.min, egui::vec2(60.0, height * 2.0)),
            );
            field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Script text"));
        });
    });
}

fn save_copy(state: &mut AppState, text: &str) {
    let kept = state.doc.model().script().map(|script| script.name.clone()).filter(|name| !name.is_empty());
    let name = kept.unwrap_or_else(|| format!("{}.ts", state.doc.name));
    let Some(path) = crate::platform::save_path("Save script", "Script", "ts", &name) else { return };
    #[cfg(not(target_arch = "wasm32"))]
    let saved = std::fs::write(&path, text).map_err(|error| format!("The script was not saved: {error}."));
    #[cfg(target_arch = "wasm32")]
    let saved = crate::web::download(&path.to_string_lossy(), text.as_bytes());
    match saved {
        Ok(()) => state.note(format!("Saved {}", path.display()), NoteKind::Ok),
        Err(why) => state.note(why, NoteKind::Error),
    }
}
