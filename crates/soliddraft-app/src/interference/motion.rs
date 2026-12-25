//! The clashes of the timeline's motion, for the Motion panel, the assistant and MCP clients.
//!
//! Following a motion takes a while, so it is done beside the window: on a thread, or in the
//! browser on a worker ([`soliddraft_assembly::MotionHost`]). The call that asked is answered
//! when it is done. A script and a client without a window wait for it instead.

use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::MotionClashes;
use soliddraft_assistant::ToolOutput;

/// Who waits for a motion's clashes. One search answers both.
#[derive(Default)]
pub struct Waiting {
    /// A tool call.
    asked: bool,
    /// The Motion panel.
    panel: bool,
    /// What it gets, once the motion has been followed.
    pub(crate) answer: Option<ToolOutput>,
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

/// Starts following the motion. [`poll`] leaves the answer in [`Waiting::answer`].
pub(crate) fn start(state: &mut AppState) -> Result<(), String> {
    look(state)?;
    let waiting = &mut state.assembly.clashes;
    (waiting.asked, waiting.answer) = (true, None);
    Ok(())
}

/// Starts following the motion for the Motion panel, which [`poll`] hands what is found.
pub(crate) fn start_for_panel(state: &mut AppState) -> Result<(), String> {
    look(state)?;
    state.assembly.clashes.panel = true;
    Ok(())
}

/// Follows the motion, unless that is under way.
fn look(state: &mut AppState) -> Result<(), String> {
    let session = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let waiting = &state.assembly.clashes;
    if !session.doc.clashes_pending() || !(waiting.asked || waiting.panel) {
        session.doc.begin_clashes()?;
    }
    Ok(())
}

/// Takes the answer once it is there.
pub(crate) fn poll(state: &mut AppState) {
    let Waiting { asked, panel, .. } = state.assembly.clashes;
    if !asked && !panel {
        return;
    }
    let found = match state.assembly.session.as_mut() {
        Some(session) if session.doc.clashes_pending() => session.doc.poll_clashes(),
        _ => Some(Err("the check stopped: its assembly is no longer open".into())),
    };
    if let Some(found) = found {
        let found = found.map_err(|why| crate::geometry_message::for_user(&why));
        let answer = asked.then(|| match &found {
            Ok(found) => ToolOutput::json(&said(found)),
            Err(why) => ToolOutput::error(why.clone()),
        });
        state.assembly.clashes = Waiting { asked: false, panel: false, answer };
        match found {
            Ok(found) => crate::timeline::take_clashes(state, found),
            Err(why) if panel => state.assembly.timeline.error = Some(why),
            Err(_) => {}
        }
    }
}

/// Stops the check when nobody waits for its answer any more.
pub(crate) fn stop(state: &mut AppState) {
    let waiting = &mut state.assembly.clashes;
    let asked = std::mem::take(&mut waiting.asked);
    waiting.answer = None;
    if asked && !waiting.panel {
        cancel(state);
    }
}

/// Stops it for the Motion panel. A tool call still waiting keeps it.
pub(crate) fn stop_for_panel(state: &mut AppState) {
    let waiting = &mut state.assembly.clashes;
    if std::mem::take(&mut waiting.panel) && !waiting.asked {
        cancel(state);
    }
}

/// Stops it for whoever waits, as the user asks for in the panel. A tool call is told.
pub(crate) fn stop_for_user(state: &mut AppState) {
    let waiting = &mut state.assembly.clashes;
    waiting.panel = false;
    if std::mem::take(&mut waiting.asked) {
        waiting.answer = Some(ToolOutput::error("The user stopped the search for clashes."));
    }
    cancel(state);
}

fn cancel(state: &mut AppState) {
    if let Some(session) = state.assembly.session.as_mut() {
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
        "skipped": found.skipped, "complete": found.skipped.is_empty() && found.stops.is_none(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_stops_the_assistants_search_too() {
        let mut state = AppState::new(crate::startup::new_document());
        state.assembly.clashes.asked = true;
        // The panel closing leaves it, and its Cancel does not.
        stop_for_panel(&mut state);
        assert!(state.assembly.clashes.asked);
        crate::timeline::apply(&mut state, crate::timeline::TimelineAction::StopClashes);
        let waiting = &state.assembly.clashes;
        assert!(!waiting.asked && waiting.answer.is_some());
    }
}
