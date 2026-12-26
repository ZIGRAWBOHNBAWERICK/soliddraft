//! When the picks that tools collect are let go.
//!
//! A pick names a face, an edge or a point of one document as it stood when it was clicked.
//! It is used once: it goes when its tool has made something of it or is cancelled, which each
//! tool sees to, and it goes for every tool here when undo or redo changes what was picked on
//! or when another document takes its place. What a tool was set to do stays.

use crate::document::Selection;
use crate::state::AppState;
use soliddraft_document::DocumentId;

/// The document the user works in.
fn active(state: &AppState) -> Option<DocumentId> {
    if state.drawing.is_active() {
        state.drawing.session.as_ref().map(|s| s.instance)
    } else if state.assembly.is_active() {
        state.assembly.session.as_ref().map(|s| s.doc.id())
    } else {
        Some(state.doc.instance())
    }
}

/// Lets go of every tool's picks when another document has become the active one. Runs once a
/// frame.
pub(crate) fn follow_document(state: &mut AppState) {
    let now = active(state);
    if now == state.picked_in {
        return;
    }
    if std::mem::replace(&mut state.picked_in, now).is_some() {
        release(state);
        if let Some(s) = state.drawing.session.as_mut() {
            s.release_picks();
        }
    }
}

/// Lets go of every tool's picks after undo or redo, and before another document is shown.
pub(crate) fn release(state: &mut AppState) {
    let assembly = &mut state.assembly;
    assembly.mate.release_picks();
    assembly.part_ops.release_picks();
    assembly.cuts.release_picks();
    if let Some(context) = assembly.in_context.as_mut() {
        context.picked = None;
    }
    // The open sketch, or the one an open feature's form would open again.
    let left = state.editor.as_mut().and_then(|e| e.left_sketch.as_mut()).map(|left| &mut left.session);
    for sketch in state.sketch.as_mut().into_iter().chain(left) {
        sketch.pending.clear();
    }
    // These two take the selected face as a pick, so it is let go too.
    if (state.measure.open || state.pmi.open)
        && matches!(state.doc.selection, Some(Selection::Face(_) | Selection::Edge(_)))
    {
        state.doc.selection = None;
    }
    state.measure.release_picks();
    state.pmi.release_picks();
}
