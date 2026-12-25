//! The clashes of the timeline's motion, for the assistant and MCP clients.
//!
//! Following a motion takes a while, so it is done beside the window: on a thread, or in the
//! browser on a worker ([`soliddraft_assembly::MotionHost`]). The call that asked is answered
//! when it is done. A script and a client without a window wait for it instead.

use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::MotionClashes;
use soliddraft_assistant::ToolOutput;

/// The call that waits for a motion's clashes.
#[derive(Default)]
pub struct Waiting {
    asked: bool,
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
    let session = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    session.doc.begin_clashes()?;
    state.assembly.clashes = Waiting { asked: true, answer: None };
    Ok(())
}

/// Takes the answer once it is there.
pub(crate) fn poll(state: &mut AppState) {
    if !state.assembly.clashes.asked {
        return;
    }
    let found = match state.assembly.session.as_mut() {
        Some(session) if session.doc.clashes_pending() => session.doc.poll_clashes(),
        _ => Some(Err("the check stopped: its assembly is no longer open".into())),
    };
    if let Some(found) = found {
        let answer = match found {
            Ok(found) => ToolOutput::json(&said(&found)),
            Err(why) => ToolOutput::error(crate::geometry_message::for_user(&why)),
        };
        state.assembly.clashes = Waiting { asked: false, answer: Some(answer) };
    }
}

/// Stops the check when nobody waits for its answer any more.
pub(crate) fn stop(state: &mut AppState) {
    if std::mem::take(&mut state.assembly.clashes).asked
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
        "skipped": found.skipped, "complete": found.skipped.is_empty() && found.stops.is_none(),
    })
}
