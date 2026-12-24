//! Keeps a part and the script that makes it in step.
//!
//! An edit in the app changes the part as it always does. Then, beside the window, the script
//! that says the same is found ([`super::back`]) and run from nothing on a copy. Everything
//! that run made is compared with the edited part. What the edit asked for has to be there,
//! and what else changed has to follow from it, such as holes that follow a height, and the
//! user is told of it. Then the text, its commands and the part they made take the place of
//! the old ones together, inside the edit's own undo entry. When no script says the edit, such
//! as one of a hole a loop made, the edit is taken back and the user is told why.
//!
//! Each undo entry is settled by itself, the first one first, so a refused edit takes no other
//! with it. Edits made meanwhile, colours and other things a script does not describe stay.
//! What waits for that, a script to run or the answer to a tool call, waits for this part as
//! it is, and only the app's own writing may change it meanwhile.

use std::time::Duration;

use serde_json::json;
use soliddraft_document::DocumentId;
use soliddraft_model::{Contents, Outcome, PartScript};
use soliddraft_script::Failure;
use web_time::Instant;

use super::back::{self, Way, same_part};
use super::identity::Keep;
use super::{Found, How, Tried, attempt, job};
use crate::document::Document;
use crate::state::{AppState, NoteKind};

const TAKEN_BACK: &str = "The change was taken back.";

/// How long the app looks for the script of one edit, its runs included.
pub(super) const LIMIT: Duration = Duration::from_secs(300);
const TOO_LONG: &str = "Writing this change in the script took more than 5 minutes.";
const CANCELLED: &str = "Writing the change in the script was cancelled.";

/// How far the open part and its script are in step.
#[derive(Default)]
pub(crate) struct Sync {
    /// The open part, its revision and its edits when an edit was last looked for.
    seen: Option<(DocumentId, u64, u64)>,
    /// What became of an edit while a sketch or a form was open. It waits until that is closed.
    ready: Option<(Edit, Result<Option<Tried>, String>)>,
    /// What the user was told, and why edits were refused, since the part was last in step.
    /// One message does not take the place of another.
    told: Vec<String>,
    refused: Vec<String>,
    /// Whether the part has been in step since.
    over: bool,
}

/// Why edits were refused since the part was last in step, and what else the script changed.
pub fn said(state: &AppState) -> (&[String], &[String]) {
    (&state.script.sync.refused, &state.script.sync.told)
}

/// What became of the last edits, once the part and its script are in step.
pub(crate) fn outcome(state: &AppState) -> Result<Option<String>, String> {
    let sync = &state.script.sync;
    if !sync.refused.is_empty() {
        return Err(sync.refused.join(" "));
    }
    Ok((!sync.told.is_empty()).then(|| sync.told.join(" ")))
}

/// Whether a sketch or a form is open, which holds the part as it is.
fn form_open(state: &AppState) -> bool {
    state.in_sketch() || state.editor.is_some()
}

/// Whether an edit is still to be written into the script, and nothing keeps it from being.
pub(crate) fn writes(state: &AppState) -> bool {
    !settled_now(state) && !form_open(state)
}

/// One edit that is being written into the script, with all it was written for: an answer
/// holds only while the open part still has this edit on this script.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Edit {
    part: DocumentId,
    depth: usize,
    script: PartScript,
    wanted: Contents,
}

impl Edit {
    /// The first edit the script of `doc` does not say yet, and a copy of the part with it.
    fn first(doc: &Document) -> Option<(Self, Document)> {
        let (depth, copy) = doc.due()?;
        let script = doc.model().script()?.clone();
        let edit = Self { part: doc.instance(), depth, script, wanted: copy.model().contents() };
        Some((edit, copy))
    }
}

/// What a part written as a script is told when the script makes something else.
fn not_the_same(why: &str) -> String {
    format!("The part can't be saved as a script yet. {why}")
}

/// Writes a part that keeps no script as one, and runs it to see that it makes the very same
/// part. The features keep their ids, which files that use the part refer to.
pub(super) fn written(doc: &Document, stopped: &dyn Fn() -> bool) -> Result<Tried, String> {
    let source = super::write::part(doc, stopped)?;
    let keep = Keep::Named { features: doc.model().features().to_vec(), plan: Vec::new() };
    let how = How { fresh: true, ..How::default() };
    let tried = attempt(doc, &source, how, &keep, stopped).map_err(|failure| not_the_same(&failure.message))?;
    if same_part(&tried.scratch.model().contents(), &doc.model().contents()) {
        Ok(tried)
    } else {
        Err(not_the_same("The script makes another part."))
    }
}

/// Finds the script that makes `doc`, a part with one edit since its script described it, and
/// runs it. None when the edit changed nothing a script says.
pub(super) fn follow_up(doc: &mut Document, stopped: &dyn Fn() -> bool) -> Result<Option<Tried>, String> {
    // The copy is not built yet, and shows all features whatever the rollback bar hides.
    let _ = doc.rebuild();
    let Some((script, was)) = doc.model().script().and_then(|script| Some((script, script.described()?))) else {
        return Ok(None);
    };
    let wanted = doc.model().contents();
    let deletes = was.features.iter().any(|f| wanted.features.iter().all(|own| own.id != f.id));
    let mut why: Option<String> = None;
    for way in [Way::Lines, Way::AtEnd].into_iter().take(1 + usize::from(deletes)) {
        let made = back::write_back(doc, script, was, way, stopped).and_then(|back| {
            let Some(back) = back else { return Ok(None) };
            let keep = Keep::Named { features: wanted.features.clone(), plan: back.plan.clone() };
            let how = How { fresh: true, quiet: true, ..How::default() };
            let mut tried = attempt(doc, &back.source, how, &keep, stopped)
                .map_err(|failure| format!("The script does not run with this change. {failure}"))?;
            tried.told = back::explained(&tried.scratch.model().contents(), &wanted, &back)?;
            Ok(Some(tried))
        });
        match made {
            Ok(made) => return Ok(made),
            Err(_) if stopped() => return Err(TOO_LONG.into()),
            // The second way may know the reason where the first only knows that it can't.
            Err(error) if why.as_ref().is_none_or(|why| why == back::UNSAID) => why = Some(error),
            Err(_) => {}
        }
    }
    Err(why.unwrap_or_default())
}

/// Takes what became of an edit: its script and what that made, or the edit back. Answers
/// what the user should know.
fn settle(
    doc: &mut Document,
    edit: &Edit,
    ran: Result<Option<Tried>, String>,
    wait: bool,
) -> Result<Option<String>, String> {
    let lost = |labels: Vec<String>| {
        let labels = labels.join(", ");
        if labels.is_empty() { String::new() } else { format!(" What came after it went too: {labels}.") }
    };
    let why = match ran {
        Ok(Some(tried)) => {
            let made = tried.scratch.model();
            let outcome = Outcome::Written(Box::new(made.whole()), tried.script(&edit.script.name));
            match doc.settle(edit.depth, outcome, Some(made), wait).map(lost) {
                Ok(lost) if lost.is_empty() => return Ok(tried.told),
                Ok(lost) => return Err(format!("The script changed what a later change was made on.{lost}")),
                Err(why) => why,
            }
        }
        // Nothing to write is an answer only when the script makes the part with the edit.
        Ok(None) if edit.script.described().is_none_or(|was| !same_part(was, &edit.wanted)) => back::UNSAID.to_owned(),
        Ok(None) => match doc.settle(edit.depth, Outcome::Said, None, wait) {
            Ok(_) => return Ok(None),
            Err(why) => why,
        },
        Err(why) => why,
    };
    // Whatever stood in the way, the edit does not stay without a script that says it.
    let labels = doc.settle(edit.depth, Outcome::Refused, None, wait)?;
    Err(format!("{why} {TAKEN_BACK}{}", lost(labels)))
}

/// Brings the part's script in step with the part before it returns, for a command line or an
/// MCP client. A change the script can't follow is taken back and says why. Answers what else
/// the script changed.
pub fn follow_now(doc: &mut Document) -> Result<Option<String>, String> {
    let (mut told, mut refused) = (Vec::new(), Vec::new());
    // Each turn settles one entry.
    for _ in 0..=doc.undo_depth() + 1 {
        let Some((edit, mut copy)) = Edit::first(doc) else { break };
        let began = Instant::now();
        let ran = follow_up(&mut copy, &|| began.elapsed() > LIMIT);
        match settle(doc, &edit, ran, true) {
            Ok(said) => told.extend(said),
            Err(why) => refused.push(why),
        }
    }
    if refused.is_empty() { Ok((!told.is_empty()).then(|| told.join(" "))) } else { Err(refused.join(" ")) }
}

/// Keeps the open part and its script in step while the window runs, without holding it.
pub(super) fn follow(state: &mut AppState) {
    let open = form_open(state);
    if !open && let Some((edit, ran)) = state.script.sync.ready.take() {
        take(state, &edit, ran);
    }
    let now = (state.doc.instance(), state.doc.revision(), state.doc.edits);
    if state.script.sync.seen == Some(now) {
        return;
    }
    if state.script.sync.seen.is_some_and(|(part, ..)| part != now.0) {
        state.script.sync.over = true;
    }
    if settled_now(state) {
        state.script.sync.seen = Some(now);
        state.script.sync.over = true;
        // The edit it was for was undone.
        state.script.job.take_if(|job| job.edit().is_some());
        return;
    }
    let asked = state.script.job.as_ref().is_some_and(|job| job.edit().is_none());
    // An open sketch or form is not an edit yet, and an edit that still builds is not done.
    if asked || open || state.doc.proof_pending() {
        return;
    }
    state.script.sync.seen = Some(now);
    let Some((edit, copy)) = Edit::first(&state.doc) else { return };
    if state.script.job.as_ref().and_then(job::Job::edit) == Some(&edit) {
        return;
    }
    state.script.job = None;
    if std::mem::take(&mut state.script.sync.over) {
        state.script.sync.told.clear();
        state.script.sync.refused.clear();
    }
    if let Err(why) = job::follow(state, edit, copy) {
        state.note(why, NoteKind::Error);
    }
}

/// Whether the open part is the one its script describes.
pub(super) fn settled_now(state: &AppState) -> bool {
    state.doc.model().in_step()
}

/// Takes the answer of a job that [`follow`] started. `cancelled` when the user stopped it.
pub(super) fn settled(state: &mut AppState, edit: Edit, ran: Result<Option<Tried>, Failure>, cancelled: bool) {
    let ran = ran.map_err(|failure| if cancelled { CANCELLED.to_owned() } else { failure.message });
    // What is open holds the part as it is.
    if form_open(state) {
        state.script.sync.ready = Some((edit, ran));
        return;
    }
    take(state, &edit, ran);
}

/// What a job that took longer than [`LIMIT`] came to.
pub(super) fn too_long() -> Failure {
    Failure { message: TOO_LONG.into(), line: None }
}

fn take(state: &mut AppState, edit: &Edit, ran: Result<Option<Tried>, String>) {
    // The next edit is looked for whatever becomes of this one.
    state.script.sync.seen = None;
    // Undone or replaced in the meantime, so nobody asks any more.
    if Edit::first(&state.doc).is_none_or(|(first, _)| first != *edit) {
        return;
    }
    let before = Found::of(&state.doc);
    match settle(&mut state.doc, edit, ran, false) {
        Ok(told) => state.script.sync.told.extend(told),
        Err(why) => state.script.sync.refused.push(why),
    }
    match outcome(state) {
        Ok(Some(told)) => state.note(told, NoteKind::Info),
        Ok(None) => {}
        Err(why) => refused(state, why),
    }
    // What waits was asked for on this part, which only the app has changed since.
    let after = Found::of(&state.doc);
    for found in state.script.asked.iter_mut().chain(state.script.next.iter_mut().map(|next| &mut next.found)) {
        if found.same_part(before) {
            *found = after;
        }
    }
}

fn refused(state: &mut AppState, why: String) {
    #[cfg(target_arch = "wasm32")]
    crate::web::show_script(&json!({ "failed": why, "line": null }));
    state.script.last = Some(json!({ "failed": why, "line": null }));
    state.note =
        Some(crate::state::Note { text: why, kind: NoteKind::Error, at: Instant::now(), report: false, plain: true });
}
