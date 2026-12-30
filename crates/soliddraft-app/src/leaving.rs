//! Leaving an open form. A form holds work once what it says differs from when it opened, and
//! that work is in no document until the form is finished. One rule keeps it, whichever form it
//! is: whatever would close the form, or save or replace the part without it, asks first
//! ([`asks`]); a part whose open form holds work counts as unsaved when its tab, the window or
//! the page closes; and autosave keeps the form beside the part's recovery copy
//! ([`KeptForm`]), so it opens again as it was.
//!
//! Finish and Cancel are the form's own two ways out and ask nothing.

use serde::{Deserialize, Serialize};

use crate::app::{BodyAction, EditorAction, HoleAction};
use crate::assembly::AssemblyAction;
use crate::document::FeatureId;
use crate::drawing::DrawingAction;
use crate::state::{AppAction, AppState, EditorParams, FeatureEditor};
use crate::theme;

/// What waits for the answer about the open form.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaving {
    pub then: AppAction,
}

impl Leaving {
    /// What is left to do once the form is finished. An undo is not: what it was asked to take back
    /// was the form's own change, and now it would take the finished feature away again.
    pub(crate) fn after_finish(self) -> Option<AppAction> {
        (!matches!(self.then, AppAction::Undo | AppAction::Redo)).then_some(self.then)
    }
}

/// The answers to the question about the open form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Finishes the form, and goes on once that worked.
    Finish,
    /// Goes on without what the form holds.
    Without,
    /// Stays in the form.
    Keep,
}

/// An open form in a recovery copy.
#[derive(Serialize, Deserialize)]
pub(crate) struct KeptForm {
    pub target: Option<FeatureId>,
    pub merge: bool,
    pub params: EditorParams,
}

impl KeptForm {
    /// The open form as a recovery copy keeps it.
    pub(crate) fn of(form: &FeatureEditor) -> Option<serde_json::Value> {
        let kept = KeptForm { target: form.target, merge: form.merge, params: form.params.clone() };
        serde_json::to_value(kept).inspect_err(|e| log::warn!("the open form cannot be kept: {e}")).ok()
    }
}

/// Whether the action writes the part and leaves the form open.
fn saves(action: &AppAction) -> bool {
    matches!(action, AppAction::Save | AppAction::SaveAs(_))
}

/// Whether the action closes the part's open form, puts another in its place, or saves or
/// replaces the part it belongs to.
fn leaves(state: &AppState, action: &AppAction) -> bool {
    let another = |id: &soliddraft_document::DocumentId| *id != state.doc.instance() && *id != state.doc.model().id();
    match action {
        AppAction::Body(body) => !matches!(
            body,
            BodyAction::NewBody | BodyAction::SelectBody(_) | BodyAction::RenameBody | BodyAction::StartCombine
        ),
        AppAction::Hole(hole) => *hole == HoleAction::Start,
        AppAction::Editor(editor) => matches!(editor, EditorAction::EditFeature(_)),
        AppAction::SketchTool(_) => !state.in_sketch(),
        // A freeform shape takes its own steps back.
        AppAction::Undo | AppAction::Redo => {
            let own = matches!(state.editor.as_ref().map(|form| &form.params), Some(EditorParams::Form(_)));
            !own && !state.drawing.is_active() && !state.assembly.is_active()
        }
        AppAction::BringPartForward(id) => another(id),
        // An assembly or a drawing leaves the part and its form as they are.
        AppAction::ShowTab(id) | AppAction::SaveTab(id) => {
            another(id) && crate::tabs::kind(state, *id) == Some(soliddraft_document::DocKind::Part)
        }
        AppAction::Drawing(drawing) => matches!(drawing, DrawingAction::MakeDrawing),
        AppAction::Assembly(assembly) => {
            matches!(assembly, AssemblyAction::FromPart | AssemblyAction::EditPartInContext(_))
        }
        AppAction::StartSketch
        | AppAction::StartSketchOn(_)
        | AppAction::UseInSketch
        | AppAction::NewSketchFor(_)
        | AppAction::EditSketch(_)
        | AppAction::Profile(_)
        | AppAction::PreviewProposal(_)
        | AppAction::ApplyProposal(_)
        | AppAction::UndoProposal(_)
        | AppAction::NewPart
        | AppAction::NewPartTab
        | AppAction::NewDrawing
        | AppAction::Open(_)
        | AppAction::OpenBytes { .. }
        | AppAction::ShowOpened
        | AppAction::OpenComponentPart(_)
        | AppAction::RestoreRecovery(_)
        | AppAction::ShowScan => true,
        action => saves(action),
    }
}

/// Holds `action` back and asks when it would leave behind what the open form holds. Returns
/// true while it asks: the action runs after the answer.
pub(crate) fn asks(state: &mut AppState, action: &AppAction) -> bool {
    if !state.form_holds_work() || !leaves(state, action) {
        return false;
    }
    // Closing the form's own tab has asked already, and its Save finishes the form first. One that
    // would not finish keeps the tab.
    let own = state.doc.instance();
    if !state.closing.as_ref().is_some_and(|closing| closing.saving && closing.target == own) {
        state.leaving = Some(Leaving { then: action.clone() });
    }
    true
}

/// Asks what becomes of the open form.
pub fn question(ctx: &egui::Context, state: &mut AppState) {
    let Some(leaving) = state.leaving.as_ref() else { return };
    let Some(form) = state.editor.as_ref().filter(|form| form.holds_work()) else {
        // It was finished or closed some other way.
        let then = leaving.clone().after_finish();
        state.leaving = None;
        if let Some(then) = then {
            state.push(then);
        }
        return;
    };
    let name = form.title();
    let saves = saves(&leaving.then);
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::new("leave open form")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(
            egui::RichText::new(format!("Finish {name} first?")).family(theme::semibold()).size(theme::text::HEADING),
        );
        ui.add_space(4.0);
        let text = if saves {
            "What you did in it is not in the part, so the file would not have it."
        } else {
            "What you did in it is not in the part. Going on without it throws it away."
        };
        ui.label(egui::RichText::new(text).color(theme::muted()));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let without = if saves { "Save without it" } else { "Discard" };
            for (label, pick) in
                [("Finish", Answer::Finish), (without, Answer::Without), ("Keep editing", Answer::Keep)]
            {
                let button = ui.button(label);
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("Form question: {label}"), button.rect);
                if button.clicked() {
                    answer = Some(pick);
                }
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(Answer::Keep);
    }
    // Enter finishes, as it does in the form, unless it presses the button that has the keyboard.
    if answer.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) && ctx.memory(|m| m.focused().is_none()) {
        answer = Some(Answer::Finish);
    }
    if let Some(answer) = answer {
        state.push(AppAction::Leave(answer));
    }
}
