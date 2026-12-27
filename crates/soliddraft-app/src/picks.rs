//! When the picks that tools collect are let go.
//!
//! A pick names a face, an edge or a point of one document at one step of its history. It is
//! used once: it goes when its tool has made something of it or is cancelled, which each tool
//! sees to, and it goes for every tool here once another document is worked in or the document
//! went to another step of its history. Whatever took it there, undo, redo or a change taken
//! back, the document counts the move itself, so nothing that makes one has to say so here.
//!
//! What was typed or set in a tool stays. A form that changes an item already in the document
//! goes back to that item's own picks, and reads the item again when the item itself changed.

use crate::document::Selection;
use crate::state::AppState;
use soliddraft_document::DocumentId;

/// The document picks are made in, and how often it went back or forth in its history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    document: DocumentId,
    steps_back: u64,
}

/// Where the user works.
fn active(state: &AppState) -> Option<Place> {
    let (document, steps_back) = if state.drawing.is_active() {
        state.drawing.session.as_ref().map(|s| (s.instance, s.doc.steps_back()))
    } else if state.assembly.is_active() {
        state.assembly.session.as_ref().map(|s| (s.instance, s.doc.steps_back()))
    } else {
        Some((state.doc.instance(), state.doc.steps_back()))
    }?;
    Some(Place { document, steps_back })
}

/// Lets go of every tool's picks when the place they were made in is no longer where the user
/// works. Runs once a frame, before anything reads a pick.
pub(crate) fn follow(state: &mut AppState) {
    let now = active(state);
    if now != state.picked_in && std::mem::replace(&mut state.picked_in, now).is_some() {
        release(state);
    }
}

fn release(state: &mut AppState) {
    let assembly = &mut state.assembly;
    if let Some(s) = assembly.session.as_mut() {
        s.release_face();
    }
    assembly.mate.release_picks();
    assembly.screws.release_picks();
    if let Some(session) = assembly.session.as_mut() {
        assembly.part_ops.release_picks(session);
        assembly.cuts.release_picks(&mut session.doc);
    }
    if let Some(context) = assembly.in_context.as_mut() {
        context.picked = None;
    }
    if let Some(drawing) = state.drawing.session.as_mut() {
        drawing.release_picks();
    }
    // The open sketch, or the one an open feature's form would open again.
    let left = state.editor.as_mut().and_then(|e| e.left_sketch.as_mut()).map(|left| &mut left.session);
    for sketch in state.sketch.as_mut().into_iter().chain(left) {
        sketch.release_picks();
    }
    // These two take the selected face as a pick, so it is let go too.
    if (state.measure.open || state.pmi.open)
        && matches!(state.doc.selection, Some(Selection::Face(_) | Selection::Edge(_) | Selection::Vertex(_)))
    {
        state.doc.selection = None;
    }
    state.measure.release_picks();
    state.pmi.release_picks();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly_cuts::panel::tests::stack;
    use crate::part_ops::{Operation, PartOpsAction, put_pattern};
    use soliddraft_assembly::PatternRule;

    /// A pattern being changed keeps what was typed through an undo that left it alone, takes
    /// its sizes from one that changed it, and closes with one that took it away.
    #[test]
    fn undo_puts_a_pattern_being_changed_back_on_the_pattern() {
        let (mut state, [seed, other, _], _) = stack("pattern");
        let state = &mut state;
        let rule = |count| PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 50.0, count, second: None };
        let seeds = vec![seed.steps()[0].component];
        let id = put_pattern(state, None, seeds.clone(), rule(3), Vec::new()).unwrap();
        put_pattern(state, Some(id), seeds, rule(5), Vec::new()).unwrap();
        let session = state.assembly.session.as_mut().unwrap();
        session.doc.set_hidden(std::slice::from_ref(&other), true).unwrap();

        crate::part_ops::apply(state, PartOpsAction::Open(Operation::EditPattern(id)));
        state.assembly.part_ops.first.count = 7;
        follow(state);
        let undo = |state: &mut AppState| {
            crate::assembly::step(state, true).unwrap();
            follow(state);
            (state.assembly.part_ops.open, state.assembly.part_ops.first.count)
        };
        assert_eq!(undo(state), (Some(Operation::EditPattern(id)), 7));
        assert_eq!(undo(state), (Some(Operation::EditPattern(id)), 3));
        assert_eq!(undo(state).0, None);
    }

    /// A dimension started on one line, or a corner on one, starts over after an undo.
    #[test]
    fn undo_lets_go_of_the_first_of_two_sketch_picks() {
        let mut state = AppState::new(crate::startup::new_document());
        let state = &mut state;
        let square = serde_json::json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
        let shapes = serde_json::json!({ "plane": "top", "shapes": [square] });
        crate::assembly_cuts::panel::tests::tool(state, "sketch", shapes);
        let feature = state.doc.features[0].id;
        let sketch = state.doc.sketch_of(feature).unwrap().sketch.clone();
        let line = sketch.entities.last().unwrap().id;
        let plane = soliddraft_kernel_api::Plane::XY;
        let session = crate::state::SketchSession::new(feature, plane, sketch, false);
        let session = state.sketch.insert(session);
        session.dim_first = Some(crate::state::SketchSel::Entity(line));
        session.corner_first = Some((line, crate::sketch::P2::new(0.0, 0.0)));
        follow(state);
        assert!(state.sketch.as_ref().unwrap().dim_first.is_some());
        state.doc.undo().unwrap();
        follow(state);
        let session = state.sketch.as_ref().unwrap();
        assert!(session.dim_first.is_none() && session.corner_first.is_none());
    }

    /// The same file opened again is another assembly to pick on, with the same id and no
    /// history yet.
    #[test]
    fn a_file_opened_again_starts_with_no_picks() {
        let (mut state, ..) = stack("again");
        let state = &mut state;
        follow(state);
        let was = state.picked_in;
        let path = state.assembly.session.as_ref().unwrap().doc.path().unwrap().to_path_buf();
        crate::assembly_cuts::panel::tests::tool(state, "open", serde_json::json!({ "path": path }));
        follow(state);
        assert!(was.is_some() && state.picked_in != was);
    }
}
