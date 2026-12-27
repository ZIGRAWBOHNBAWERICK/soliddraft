//! The static checks (interference, clearance, hole alignment) for the panel, the assistant and MCP
//! clients.
//!
//! A check may take a while, so it is done beside the window: on a thread, or in the browser on a
//! worker ([`soliddraft_assembly::MotionHost`]). One runs at a time, and answers everyone who asked
//! the same. A script and a client without a window wait for it instead ([`super::tools`]).

use super::motion::Asker;
use super::panel;
use super::tools::answered;
use crate::state::AppState;
use soliddraft_assembly::AssemblyCheck;
use soliddraft_assistant::ToolOutput;
use soliddraft_document::ContentHash;
use std::collections::BTreeMap;

/// A check of the assembly as it was when it was asked for.
type Wanted = (AssemblyCheck, ContentHash);

/// What one asker wants, and the answer to a tool call once it is there.
struct Asked {
    check: Wanted,
    answer: Option<ToolOutput>,
}

/// Those who wait for a check, one question each at a time.
#[derive(Default)]
pub struct Checks {
    asked: BTreeMap<Asker, Asked>,
    running: Option<Wanted>,
}

impl Checks {
    /// Whether this one still waits.
    pub(crate) fn waits(&self, asker: Asker) -> bool {
        self.asked.get(&asker).is_some_and(|asked| asked.answer.is_none())
    }

    /// This one's answer, once it is there.
    pub(crate) fn take(&mut self, asker: Asker) -> Option<ToolOutput> {
        if self.waits(asker) { None } else { self.asked.remove(&asker)?.answer }
    }

    /// Whether a check runs, whoever asked for it.
    pub(crate) fn runs(&self) -> bool {
        self.running.is_some()
    }

    /// Gives everyone who waits for `check` this answer. The panel takes its own from the report.
    fn answer(&mut self, check: &Wanted, answer: &ToolOutput) {
        let waiting = |asked: &Asked| asked.answer.is_none() && asked.check == *check;
        self.asked.retain(|asker, asked| *asker != Asker::Panel || !waiting(asked));
        for asked in self.asked.values_mut().filter(|asked| waiting(asked)) {
            asked.answer = Some(answer.clone());
        }
    }
}

/// Starts `check` for `asker`, or lets it wait for the one that runs. [`poll`] leaves the answer in
/// [`Checks`], and the panel's in what it shows.
pub(crate) fn start(state: &mut AppState, asker: Asker, check: AssemblyCheck) -> Result<(), String> {
    // One of the assembly as it was before an edit ends here, so nobody joins it.
    poll(state);
    let session = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let check = (check, session.doc.revision());
    state.assembly.checks.asked.insert(asker, Asked { check, answer: None });
    settle(state);
    Ok(())
}

/// Ends what nobody waits for any more, and starts what someone does.
fn settle(state: &mut AppState) {
    loop {
        let checks = &mut state.assembly.checks;
        let mut waiting = checks.asked.values().filter(|asked| asked.answer.is_none()).map(|asked| &asked.check);
        if let Some(running) = &checks.running {
            if waiting.any(|check| check == running) {
                return;
            }
            checks.running = None;
            if let Some(session) = state.assembly.session.as_mut() {
                session.doc.cancel_check();
            }
            continue;
        }
        let Some(check) = waiting.next().cloned() else { return };
        let begun = match state.assembly.session.as_mut() {
            Some(session) if session.doc.revision() != check.1 => Err(CHANGED.into()),
            Some(session) => session.doc.begin_check(check.0.clone()),
            None => Err(CLOSED.into()),
        };
        match begun {
            Ok(()) => state.assembly.checks.running = Some(check),
            Err(why) => refuse(state, &check, &why),
        }
    }
}

const CLOSED: &str = "the check stopped: its assembly is no longer open";
const CHANGED: &str = "The assembly changed before the check was done. Check again.";

/// Tells everyone who waits for `check` why it has no answer.
fn refuse(state: &mut AppState, check: &Wanted, why: &str) {
    let why = crate::geometry_message::for_user(why);
    let asked = state.assembly.checks.asked.get(&Asker::Panel);
    if asked.is_some_and(|asked| asked.check == *check) {
        panel::refuse(state, why.clone());
    }
    state.assembly.checks.answer(check, &ToolOutput::error(why));
}

/// Takes the answer of the check that runs once it is there, for everyone who waits for it, and
/// starts the next. An edit of the assembly ends it: its answer would be of parts that are no longer
/// so. Answers whether one still runs.
pub fn poll(state: &mut AppState) -> bool {
    let Some(check) = state.assembly.checks.running.clone() else { return false };
    let found = match state.assembly.session.as_mut() {
        Some(session) if !session.doc.check_pending() => Some(Err(CLOSED.into())),
        Some(session) if session.doc.revision() != check.1 => {
            session.doc.cancel_check();
            Some(Err(CHANGED.into()))
        }
        Some(session) => session.doc.poll_check(),
        None => Some(Err(CLOSED.into())),
    };
    if let Some(found) = found {
        state.assembly.checks.running = None;
        match found {
            Ok((found, revision)) => {
                let answer = answered(&found).map_or_else(ToolOutput::error, |value| ToolOutput::json(&value));
                let asked = state.assembly.checks.asked.get(&Asker::Panel);
                if asked.is_some_and(|asked| asked.check == check) {
                    panel::take(state, found, revision);
                }
                state.assembly.checks.answer(&check, &answer);
            }
            Err(why) => refuse(state, &check, &why),
        }
        settle(state);
    }
    state.assembly.checks.running.is_some()
}

/// Stops every check, as the user asks for in the panel, whoever asked for it. A call that waits is
/// told.
pub(crate) fn stop_for_user(state: &mut AppState) {
    let asked = &mut state.assembly.checks.asked;
    asked.remove(&Asker::Panel);
    for asked in asked.values_mut().filter(|asked| asked.answer.is_none()) {
        asked.answer = Some(ToolOutput::error("The user stopped the check."));
    }
    settle(state);
}

/// Lets `asker` wait no more, and stops the check when nobody else does.
pub(crate) fn stop(state: &mut AppState, asker: Asker) {
    state.assembly.checks.asked.remove(&asker);
    settle(state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assembly::{CheckRequest, HoleAlignmentRequest};

    fn wait(state: &mut AppState, asker: Asker) -> ToolOutput {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while state.assembly.checks.waits(asker) {
            poll(state);
            assert!(std::time::Instant::now() < until, "the call was never answered");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        state.assembly.checks.take(asker).expect("an answer")
    }

    /// The panel, the assistant and a client ask at once: two the same, one something else. Each
    /// gets its own answer, stopping one leaves the others theirs, and stopping all ends the check.
    #[test]
    fn each_asker_gets_its_own_answer() {
        let mut state = AppState::new(crate::document::Document::new("Part", crate::startup::kernel()));
        let (mut doc, ids) = crate::interference::motion::tests::driven_blocks();
        let scene = soliddraft_assembly::Scene::new(&mut doc);
        state.assembly.session = Some(crate::assembly::AssemblySession::new(doc, scene));
        let pairs = || AssemblyCheck::Interference(CheckRequest::default());
        start(&mut state, Asker::Panel, pairs()).unwrap();
        start(&mut state, Asker::Assistant, pairs()).unwrap();
        start(&mut state, Asker::Client, AssemblyCheck::Holes(HoleAlignmentRequest::default())).unwrap();
        assert!(state.assembly.checks.runs());
        let said = wait(&mut state, Asker::Assistant);
        assert!(!said.is_error && said.content.contains("\"pairs\": 1"), "{said:?}");
        assert!(state.assembly.interference.report.is_some());
        let said = wait(&mut state, Asker::Client);
        assert!(!said.is_error && said.content.contains("hole_alignment"), "{said:?}");
        assert!(!poll(&mut state));

        start(&mut state, Asker::Panel, pairs()).unwrap();
        start(&mut state, Asker::Client, pairs()).unwrap();
        stop(&mut state, Asker::Panel);
        assert!(state.assembly.session.as_ref().unwrap().doc.check_pending());
        stop(&mut state, Asker::Client);
        assert!(!state.assembly.session.as_ref().unwrap().doc.check_pending());

        // Cancel in the panel ends the check whoever asked for it, and says so.
        start(&mut state, Asker::Assistant, pairs()).unwrap();
        stop_for_user(&mut state);
        assert!(!state.assembly.session.as_ref().unwrap().doc.check_pending());
        assert!(state.assembly.checks.take(Asker::Assistant).unwrap().is_error);

        // One asked after an edit is of the assembly after it, and the one before it is told why it
        // has no answer.
        start(&mut state, Asker::Assistant, pairs()).unwrap();
        state.assembly.session.as_mut().unwrap().doc.set_fixed(&ids[1..], true).unwrap();
        start(&mut state, Asker::Client, pairs()).unwrap();
        let before = state.assembly.checks.take(Asker::Assistant).expect("an answer at once");
        assert!(before.is_error && before.content.contains("changed"), "{before:?}");
        let after = wait(&mut state, Asker::Client);
        assert!(!after.is_error, "{after:?}");
    }
}
