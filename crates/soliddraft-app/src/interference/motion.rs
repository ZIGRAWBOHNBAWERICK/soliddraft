//! The clashes of the timeline's motion, for the Motion panel, the assistant and MCP clients.
//!
//! Following a motion takes a while, so it is done beside the window: on a thread, or in the
//! browser on a worker ([`soliddraft_assembly::MotionHost`]). The call that asked is answered
//! when it is done. A script and a client without a window wait for it instead.

use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::{CLASH_MM, MotionClashes};
use soliddraft_assistant::ToolOutput;
use std::collections::BTreeMap;

/// Who waits for a motion's clashes: a tool call, one each at a time, or the Motion panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Asker {
    Assistant,
    Client,
    Panel,
}

/// Those who wait for a motion's clashes, each call with its own answer once the motion has been
/// followed. The motion is followed once for all of them.
#[derive(Default)]
pub struct Waiting(BTreeMap<Asker, Option<ToolOutput>>);

impl Waiting {
    /// Whether this one's call still waits. One that was stopped does not.
    pub(crate) fn waits(&self, asker: Asker) -> bool {
        self.0.get(&asker).is_some_and(Option::is_none)
    }

    /// This one's answer, once it is there.
    pub(crate) fn take(&mut self, asker: Asker) -> Option<ToolOutput> {
        if self.waits(asker) { None } else { self.0.remove(&asker).flatten() }
    }

    /// Whether anyone's call still waits.
    pub(crate) fn any(&self) -> bool {
        self.0.values().any(Option::is_none)
    }

    /// Gives everyone who still waits this answer.
    fn answer(&mut self, answer: &ToolOutput) {
        self.0.values_mut().filter(|got| got.is_none()).for_each(|got| *got = Some(answer.clone()));
    }
}

/// What a list of a motion's clashes leaves out, in the user's words.
pub(crate) fn limit() -> String {
    format!(
        "An overlap {CLASH_MM} mm thick or more is always listed. A thinner one, such as a press fit, may not be: \
         check interference to see those."
    )
}

/// What a drag with collision detection lets pass, in the user's words.
pub(crate) fn drag_limit() -> String {
    format!("Stops at an overlap {CLASH_MM} mm thick at the latest. A thinner one, such as a press fit, may pass.")
}

/// The timeline's action.
const ACTION: &str = "clashes";

/// Whether a tool call asks for a motion's clashes, by the timeline tool or by the assistant's
/// tool that holds it.
pub(crate) fn asks(name: &str, input: &Value) -> bool {
    match name {
        "assembly_timeline" => input["action"] == ACTION,
        "assembly_parts" => input["action"] == "timeline" && input["timeline"]["action"] == ACTION,
        _ => false,
    }
}

/// Starts following the motion for `asker`, or lets it wait with another call that asked the same.
/// [`poll`] leaves the answer in [`Waiting`].
pub(crate) fn start(state: &mut AppState, asker: Asker) -> Result<(), String> {
    // A search of an assembly that has changed since ends here, and those who asked are told.
    poll(state);
    let session = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    if !(state.assembly.clashes.any() && session.doc.clashes_pending()) {
        session.doc.begin_clashes()?;
    }
    state.assembly.clashes.0.insert(asker, None);
    Ok(())
}

/// Takes the answer once it is there, for everyone who waits for it.
pub(crate) fn poll(state: &mut AppState) {
    if !state.assembly.clashes.any() {
        return;
    }
    let found = match state.assembly.session.as_mut() {
        Some(session) if session.doc.clashes_pending() => session.doc.poll_clashes(),
        _ => Some(Err("the check stopped: its assembly is no longer open".into())),
    };
    if let Some(found) = found {
        let found = found.map_err(|why| crate::geometry_message::for_user(&why));
        let answer = match &found {
            Ok(found) => ToolOutput::json(&said(found)),
            Err(why) => ToolOutput::error(why.clone()),
        };
        // The panel has its answer in what it shows.
        let panel = state.assembly.clashes.waits(Asker::Panel);
        state.assembly.clashes.0.remove(&Asker::Panel);
        state.assembly.clashes.answer(&answer);
        match found {
            Ok(found) => crate::timeline::take_clashes(state, found),
            Err(why) if panel => state.assembly.timeline.error = Some(why),
            Err(_) => {}
        }
    }
}

/// Stops the check for everyone, as the user asks for in the panel. A call that waits is told.
pub(crate) fn stop_for_user(state: &mut AppState) {
    let waiting = &mut state.assembly.clashes;
    waiting.0.remove(&Asker::Panel);
    waiting.answer(&ToolOutput::error("The user stopped the search for clashes."));
    if let Some(session) = state.assembly.session.as_mut() {
        session.doc.cancel_clashes();
    }
}

/// Lets `asker` wait no more, and stops the check when nobody else does.
pub(crate) fn stop(state: &mut AppState, asker: Asker) {
    let waited = state.assembly.clashes.waits(asker);
    state.assembly.clashes.0.remove(&asker);
    if waited
        && !state.assembly.clashes.any()
        && let Some(session) = state.assembly.session.as_mut()
    {
        session.doc.cancel_clashes();
    }
}

/// The clashes as a tool answers them, times to a tenth of a millisecond.
pub(crate) fn said(found: &MotionClashes) -> Value {
    let time = |t: f64| (t * 1e4).round() / 1e4;
    let clashes: Vec<Value> = found
        .clashes
        .iter()
        .map(|c| {
            let part = |path, label| json!({ "path": path, "label": label });
            json!({
                "parts": [part(&c.a, &c.a_label), part(&c.b, &c.b_label)],
                "first": time(c.first), "last": time(c.last), "within": time(c.within), "faces": c.faces,
            })
        })
        .collect();
    json!({
        "clashes": clashes, "until": time(found.until), "stops": found.stops, "parts_checked": found.parts,
        "skipped": found.skipped, "complete": found.skipped.is_empty() && found.stops.is_none(), "note": format!("{} Parts that only touch are not listed.", limit()),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use glam::DVec3;
    use soliddraft_assembly::{
        Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, OpenOptions, Placement,
    };
    use std::sync::Arc;

    /// Two blocks one above the other, never saved, the upper one driven down into the lower.
    pub(crate) fn driven_blocks() -> (AssemblyDocument, [ComponentId; 2]) {
        let mut block = crate::document::Document::new("Block", crate::startup::kernel());
        let params = crate::document::ExtrudeParams::default();
        block.apply(crate::document::Command::AddExtrude { params, via_assistant: false }).unwrap();
        let part = block.model().to_bytes().unwrap();
        let known = soliddraft_document::identify(std::io::Cursor::new(&part)).unwrap();
        let store = Arc::new(soliddraft_document::CacheOnlyStore::new());
        soliddraft_document::RevisionStore::record(&*store, known.id, &known.revision, &part);
        let options = OpenOptions {
            revisions: Some(store),
            display: Some(Arc::new(soliddraft_assembly::KernelSource::new(crate::startup::kernel()))),
            ..OpenOptions::default()
        };
        let mut doc = AssemblyDocument::new_with("Pair", options);
        let reference = soliddraft_document::DocRef::new(known.id, known.kind, "block.dwprt", known.revision);
        let ids = [0.0, 400.0].map(|z| doc.insert(reference.clone(), Placement::translation(DVec3::Z * z)).unwrap());
        doc.finish_loading();
        doc.mate_origin("Ground", ids[0], true, false).unwrap();
        let plane =
            |i: usize, name: &str| EndpointSelector { path: ids[i].into(), face: FaceSelector::Plane(name.into()) };
        for name in ["Front plane", "Right plane"] {
            doc.mate_coincident(name, &plane(0, name), &plane(1, name), Alignment::Aligned, false).unwrap();
        }
        let tops = [plane(0, "Top plane"), plane(1, "Top plane")];
        doc.mate_distance("Height", &tops[0], &tops[1], "400 mm", Alignment::Aligned, false).unwrap();
        doc.set_motion_keys("Height", &[(0.0, 400.0), (1.0, 0.0)]).unwrap();
        (doc, ids)
    }

    /// The assistant and a client wait for one motion, each for its own answer. Stopping one leaves
    /// the other its answer, and stopping both ends the search.
    #[test]
    fn each_caller_gets_its_own_answer() {
        let mut state = AppState::new(crate::document::Document::new("Part", crate::startup::kernel()));
        let (mut doc, _) = driven_blocks();
        let scene = soliddraft_assembly::Scene::new(&mut doc);
        state.assembly.session = Some(crate::assembly::AssemblySession::new(doc, scene));
        start(&mut state, Asker::Client).unwrap();
        start(&mut state, Asker::Assistant).unwrap();
        stop(&mut state, Asker::Assistant);
        assert!(!state.assembly.clashes.waits(Asker::Assistant));
        assert!(state.assembly.clashes.take(Asker::Assistant).is_none());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while state.assembly.clashes.waits(Asker::Client) {
            poll(&mut state);
            assert!(std::time::Instant::now() < until, "the client's call was never answered");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let answer = state.assembly.clashes.take(Asker::Client).unwrap();
        assert!(!answer.is_error, "{answer:?}");
        let answer: Value = serde_json::from_str(&answer.content).unwrap();
        assert_eq!(answer["clashes"].as_array().unwrap().len(), 1, "{answer}");
        let note = answer["note"].as_str().unwrap();
        assert!(note.starts_with(&limit()) && note.contains("0.05 mm"), "{note}");

        for asker in [Asker::Client, Asker::Assistant] {
            start(&mut state, asker).unwrap();
        }
        for asker in [Asker::Client, Asker::Assistant] {
            assert!(state.assembly.session.as_ref().unwrap().doc.clashes_pending());
            stop(&mut state, asker);
        }
        assert!(!state.assembly.session.as_ref().unwrap().doc.clashes_pending());

        // The user's Cancel in the panel ends the assistant's search too, and says so. The panel
        // closing does not.
        for asker in [Asker::Assistant, Asker::Panel] {
            start(&mut state, asker).unwrap();
        }
        stop(&mut state, Asker::Panel);
        assert!(state.assembly.clashes.waits(Asker::Assistant));
        crate::timeline::apply(&mut state, crate::timeline::TimelineAction::StopClashes);
        assert!(!state.assembly.session.as_ref().unwrap().doc.clashes_pending());
        assert!(state.assembly.clashes.take(Asker::Assistant).unwrap().is_error);
    }
}
