//! A script that runs beside the window, which stays usable, with a way to cancel it.
//!
//! On the desktop a thread runs the script on a copy of the part and the script's own
//! process beside it. In the browser the kernel worker does both, on the part's saved bytes.
//! For a script that builds the whole part it answers with the part. For any other it answers
//! with the commands the script ran, and the page runs those on its own copy, on the builds
//! the worker handed over. Writing the part, or an edit of it, as a script goes the same way,
//! so nothing of it holds the window. Either way the page or window alone changes the part, and
//! only while it is as the script found it.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_assistant::{Caller, ToolOutput};
use soliddraft_document::DocumentId;
#[cfg(target_arch = "wasm32")]
use soliddraft_script::Place;
use soliddraft_script::{CANCELLED, Failure};
use web_time::Instant;

use super::{Found, How, Tried, alike, apply, label, sync, told, tools};
use crate::document::Document;
use crate::generators::Placing;
use crate::state::{AppState, NoteKind};

/// Why a second script does not start.
pub(super) const BUSY: &str = "Another script is still running. Wait for it to end, or cancel it.";
const CHANGED: &str = "The part changed while the script ran, so nothing was applied. Run it again.";
const OPENED: &str = "A sketch or feature was opened while the script ran, so nothing was applied. Run it again.";
const ELSEWHERE: &str =
    "Another part was opened before the script could run, so it did not run. Go back to its part and run it again.";
const WAITED: &str = "The part changed before the script could run, so it did not run. Run it again.";
const WRITTEN: &str = "The part's script has changed since: it now says your last change of the part, which the text you ran does not. Run it again to replace that change, or discard your text.";
const LOST: &str = "The script was stopped because it asked for more than a script can use.";

/// How long a script runs before the window says so.
const SHOWN_AFTER: Duration = Duration::from_millis(300);
/// How long it takes to write an edit in the script before the window says so.
const FOLLOW_SHOWN_AFTER: Duration = Duration::from_secs(2);
const EMPTY: &str =
    "This script makes nothing. Write a command, or use Remove script to let the part go on without one.";

/// What there is to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "task", rename_all = "snake_case")]
pub enum Task {
    /// Run a script, on an empty part when it is `fresh`.
    Run { source: String, fresh: bool },
    /// Run the script of a standard part on an empty part. Nobody reads its report, so the
    /// part is not measured before it is handed over.
    Place { source: String },
    /// Write the part as a script.
    Write,
    /// Write the part's last edit into its script.
    Follow,
}

/// Does it on a copy of the part. None when there is nothing to change.
fn perform(
    task: &Task,
    doc: &mut Document,
    assistant: bool,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<Tried>, Failure> {
    let refused = |message| Failure { message, line: None };
    match task {
        Task::Run { source, fresh } => {
            let how = How { assistant, fresh: *fresh, quiet: false };
            super::attempt(doc, source, how, &alike(doc), stopped).map(Some)
        }
        Task::Place { source } => {
            let how = How { fresh: true, quiet: true, ..How::default() };
            super::attempt(doc, source, how, &alike(doc), stopped).map(Some)
        }
        Task::Write => sync::written(doc, stopped).map(Some).map_err(refused),
        Task::Follow => sync::follow_up(doc, stopped).map_err(refused),
    }
}

/// Who asked for a script, and so what becomes of its result.
pub(crate) enum Whose {
    /// The user chose the file of this name: its commands change the part.
    File(String),
    /// The assistant sent it with this tool input, and it becomes a card, or an MCP client
    /// did, whose script applies at once.
    Assistant { input: Value, caller: Caller },
    /// The user edited the part's own script in its panel.
    Panel,
    /// The part was written as a script, which must make the same part before it stays.
    Written,
    /// The app writes an edit into the part's script.
    Follow(Box<sync::Edit>),
    /// The user makes a standard part, a new one that the open part has nothing to do with.
    Place(Box<Placing>),
}

impl Whose {
    /// Whether the app's own assistant sent it, so that it becomes a card.
    fn is_assistant(&self) -> bool {
        matches!(self, Self::Assistant { caller: Caller::Assistant { .. }, .. })
    }

    /// What the user is told that runs, and what that means for the part.
    fn shown(&self) -> (&str, &str) {
        const CLEAN: &str = "The part changes only when the script ends without an error.";
        match self {
            Self::File(name) => (name, CLEAN),
            Self::Assistant { .. } if self.is_assistant() => ("The assistant's script", CLEAN),
            Self::Assistant { .. } => ("The script of a connected program", CLEAN),
            Self::Panel => ("The part's script", CLEAN),
            Self::Written => ("Saving the part as a script", CLEAN),
            Self::Follow(_) => ("Writing your change in the part's script", "Cancel takes the change back."),
            Self::Place(placing) => (placing.generator.title, "You can go on working while it is made."),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Ran = Option<Tried>;
/// The worker's answer; see [`in_worker`].
#[cfg(target_arch = "wasm32")]
type Ran = Value;

/// The script that runs now. Dropping it stops it.
pub(crate) struct Job {
    whose: Whose,
    task: Task,
    found: Found,
    began: Instant,
    cancelled: bool,
    answer: Receiver<Result<Ran, Failure>>,
    #[cfg(not(target_arch = "wasm32"))]
    interrupt: soliddraft_kernel_api::Interrupt,
    #[cfg(target_arch = "wasm32")]
    live: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.interrupt.stop();
        #[cfg(target_arch = "wasm32")]
        {
            self.live.set(false);
            crate::kernel_worker::abandon_unwanted();
        }
    }
}

impl Job {
    /// The edit it writes into the script, when that is what it does.
    pub(super) fn edit(&self) -> Option<&sync::Edit> {
        match &self.whose {
            Whose::Follow(edit) => Some(edit),
            _ => None,
        }
    }
}

/// A script that waits until the last edits are in the part's script. It was asked for on one
/// part as it was then, and runs on no other.
pub(crate) struct Next {
    task: Task,
    whose: Whose,
    pub(super) found: Found,
    /// The part's script when it was asked for.
    source: String,
}

fn own_source(state: &AppState) -> String {
    state.doc.model().script().map(|script| script.source.clone()).unwrap_or_default()
}

/// Whether a script that somebody asked for runs or waits. What the app does about an edit is
/// not one.
pub(crate) fn busy(state: &AppState) -> bool {
    state.script.next.is_some() || state.script.job.as_ref().is_some_and(|job| job.edit().is_none())
}

/// Starts the script that waits, once the part and its script are in step. Whoever asked for it
/// is told when it can't run any more.
pub(super) fn start_next(state: &mut AppState) {
    let now = Found::of(&state.doc);
    let Some(next) = &state.script.next else { return };
    let mut why = None;
    if matches!(next.whose, Whose::Place(_)) {
        // It is made from nothing, whatever becomes of the open part.
        if state.script.job.is_some() {
            return;
        }
    } else if next.found.part != now.part {
        why = Some(ELSEWHERE);
    } else if !next.found.same_part(now) {
        why = Some(WAITED);
    } else if state.script.job.is_some() || !sync::settled_now(state) {
        return;
    } else if matches!(next.whose, Whose::Panel) && next.source != own_source(state) {
        why = Some(WRITTEN);
    }
    let Some(Next { task, whose, found, .. }) = state.script.next.take() else { return };
    if let Some(why) = why {
        return ended(state, whose, &task, found.part, Err(Failure { message: why.into(), line: None }));
    }
    let copy = copy_for(state, &whose);
    let sent = matches!(whose, Whose::Assistant { .. });
    if let Err(message) = begin(state, task, whose, copy) {
        if sent {
            state.script.answer = Some(ToolOutput::error(message.clone()));
        }
        state.note(message, NoteKind::Error);
    }
}

/// Starts a task on a copy of the open part, once its script says every edit.
pub(crate) fn start(state: &mut AppState, task: Task, whose: Whose) -> Result<(), String> {
    if busy(state) {
        return Err(BUSY.into());
    }
    let waits = !matches!(whose, Whose::Place(_)) && !sync::settled_now(state);
    if state.script.job.is_some() || waits {
        let (found, source) = (Found::of(&state.doc), own_source(state));
        state.script.next = Some(Next { task, whose, found, source });
        return Ok(());
    }
    let copy = copy_for(state, &whose);
    begin(state, task, whose, copy)
}

/// The part a task works on: a copy of the open one, or an empty one for a standard part.
fn copy_for(state: &AppState, whose: &Whose) -> Document {
    match whose {
        // Nobody sees it before it is placed, so it is not drawn here.
        Whose::Place(placing) => crate::generators::empty(state, placing.generator.title).scratch(),
        _ => state.doc.scratch(),
    }
}

/// Starts writing an edit into the part's script. `copy` is the part with that edit.
pub(super) fn follow(state: &mut AppState, edit: sync::Edit, copy: Document) -> Result<(), String> {
    begin(state, Task::Follow, Whose::Follow(Box::new(edit)), copy)
}

fn begin(state: &mut AppState, task: Task, whose: Whose, copy: Document) -> Result<(), String> {
    let assistant = whose.is_assistant();
    let (sender, answer) = channel();
    let ctx = state.script.ctx.clone();
    let (found, began, cancelled) = (Found::of(&state.doc), Instant::now(), false);
    #[cfg(not(target_arch = "wasm32"))]
    let job = {
        let interrupt = soliddraft_kernel_api::Interrupt::new();
        let (stop, asked, mut doc) = (interrupt.clone(), task.clone(), copy);
        let least = if task == Task::Follow { state.script.write_takes } else { Duration::ZERO };
        std::thread::Builder::new()
            .name("script".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let ran = stop.run(|| perform(&asked, &mut doc, assistant, &|| stop.stopped()));
                while began.elapsed() < least && !stop.stopped() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let _ = sender.send(ran);
                ctx.request_repaint();
            })
            .map_err(|error| format!("The script could not start: {error}."))?;
        Job { whose, task, found, began, cancelled, answer, interrupt }
    };
    #[cfg(target_arch = "wasm32")]
    let job = {
        let live = std::rc::Rc::new(std::cell::Cell::new(true));
        let wanted = live.clone();
        // An edit the script does not say yet is saved with the part the script describes, so
        // the worker sees both.
        let (_, part) = copy.model().snapshot().encode().map_err(|error| error.to_string())?;
        let job = crate::kernel_worker::Job::Script { task: task.clone(), assistant, active_body: copy.active_body };
        let answered = move |answer: Result<Value, String>| {
            let _ = sender.send(heard(answer));
        };
        let kernel = state.doc.kernel().clone();
        crate::kernel_worker::submit(part.to_vec(), &job, kernel, &ctx, move || wanted.get(), answered)
            .map_err(|_| "The script could not start. Reload the page and try again.".to_owned())?;
        Job { whose, task, found, began, cancelled, answer, live }
    };
    state.script.job = Some(job);
    Ok(())
}

/// The worker's answer to [`in_worker`].
#[cfg(target_arch = "wasm32")]
fn heard(answer: Result<Value, String>) -> Result<Ran, Failure> {
    // A worker that stops at a script ran out of memory or stack on it.
    let own = |error: &String| error != crate::kernel_worker::STOPPED;
    let answer = answer.map_err(|error| match Some(error).filter(own) {
        Some(message) => Failure { message, line: None },
        None => Failure { message: LOST.into(), line: crate::kernel_worker::script_line() },
    })?;
    if let Some(message) = answer["failed"].as_str() {
        return Err(Failure { message: message.into(), line: answer["line"].as_u64().map(|line| line as u32) });
    }
    Ok(answer)
}

/// Starts the script of the assistant or an MCP client. [`poll`] leaves its result in `answer`.
pub(crate) fn start_for_assistant(state: &mut AppState, input: Value, caller: &Caller) -> Result<(), String> {
    let source = input["script"].as_str().unwrap_or_default().to_owned();
    state.script.answer = None;
    start(state, Task::Run { source, fresh: false }, Whose::Assistant { input, caller: caller.clone() })
}

/// Stops the assistant's script when its answer is stopped.
pub(crate) fn stop_for_assistant(state: &mut AppState) {
    let ran = state.script.job.take_if(|job| job.whose.is_assistant()).is_some();
    let waited = state.script.next.take_if(|next| next.whose.is_assistant()).is_some();
    if ran || waited {
        state.script.answer = None;
    }
}

/// Takes the result of the script that runs, once it has one. The window asks each frame.
pub(crate) fn poll(state: &mut AppState) {
    let Some(job) = &state.script.job else { return };
    // An edit is written into the script while the user makes the next one.
    let same = match job.whose {
        Whose::Follow(_) => job.found.part == state.doc.instance(),
        Whose::Place(_) => true,
        _ => job.found == Found::of(&state.doc),
    };
    let ran = if job.cancelled {
        Err(Failure { message: CANCELLED.into(), line: None })
    } else if !same {
        Err(Failure { message: CHANGED.into(), line: None })
    } else {
        match job.answer.try_recv() {
            Ok(ran) => ran,
            Err(TryRecvError::Empty) if job.edit().is_some() && job.began.elapsed() > sync::LIMIT => {
                Err(sync::too_long())
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Failure { message: LOST.into(), line: None }),
        }
    };
    let mut job = state.script.job.take().expect("a script runs");
    let whose = std::mem::replace(&mut job.whose, Whose::Panel);
    let task = std::mem::replace(&mut job.task, Task::Follow);
    let (cancelled, part) = (job.cancelled, job.found.part);
    // Its thread, its process and its worker go first.
    drop(job);
    let ran = ran.and_then(|ran| on_the_page(|| copy_for(state, &whose), ran, &task, whose.is_assistant()));
    let whose = match whose {
        Whose::Follow(_) if !same => return,
        Whose::Follow(edit) => return sync::settled(state, *edit, ran, cancelled),
        other => other,
    };
    let tried = ran.and_then(|tried| tried.ok_or_else(|| Failure { message: EMPTY.into(), line: None }));
    ended(state, whose, &task, part, tried);
}

/// Gives what a script came to, on `part`, to whoever asked for it.
fn ended(state: &mut AppState, whose: Whose, task: &Task, part: DocumentId, mut tried: Result<Tried, Failure>) {
    if let Whose::Place(placing) = whose {
        let tried = tried.map_err(|failure| Failure { line: None, ..failure });
        return crate::generators::ended(state, &placing, tried);
    }
    if tried.is_ok() && !matches!(whose, Whose::Assistant { .. }) && (state.in_sketch() || state.editor.is_some()) {
        tried = Err(Failure { message: OPENED.into(), line: None });
    }
    let source = if let Task::Run { source, .. } = task { source.as_str() } else { "" };
    let refused = |message| Failure { message, line: None };
    match whose {
        Whose::File(name) => {
            let ran = tried.and_then(|tried| {
                apply(&mut state.doc, &tried, &name, &label(&name), false).map_err(refused)?;
                Ok(tried.report)
            });
            told(state, &name, ran);
        }
        Whose::Panel => {
            let ran = tried.and_then(|tried| {
                if tried.called.is_empty() {
                    return Err(refused(EMPTY.into()));
                }
                let name = state.doc.model().script().map(|script| script.name.clone()).unwrap_or_default();
                apply(&mut state.doc, &tried, &name, "Edit script", false).map_err(refused)?;
                Ok(tried.report)
            });
            super::panel::ended(state, part, source, &ran);
            told(state, "Script", ran);
        }
        Whose::Written => {
            let ran = tried.and_then(|tried| {
                apply(&mut state.doc, &tried, "", super::SAVE, false).map_err(refused)?;
                Ok(tried.report)
            });
            super::panel::ended(state, part, source, &ran);
            told(state, "Script", ran);
        }
        Whose::Follow(_) | Whose::Place(_) => {}
        Whose::Assistant { input, caller } => {
            state.script.answer = Some(match tried {
                Ok(tried) => tools::output(state.assistant_tools().proposed_script(&input, tried, &caller)),
                Err(failure) => ToolOutput::error(tools::said(&failure)),
            });
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn on_the_page(_: impl FnOnce() -> Document, ran: Ran, _: &Task, _: bool) -> Result<Option<Tried>, Failure> {
    Ok(ran)
}

/// The worker's result on `copy`, the part it was sent: the whole part it made, or its commands
/// run again. The assistant's card shows its commands, so those always run.
#[cfg(target_arch = "wasm32")]
fn on_the_page(
    copy: impl FnOnce() -> Document,
    mut answer: Ran,
    task: &Task,
    assistant: bool,
) -> Result<Option<Tried>, Failure> {
    let refused = |error: String| Failure { message: super::host::plainly(&error), line: None };
    fn read<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Failure> {
        serde_json::from_value(value).map_err(|_| Failure { message: LOST.into(), line: None })
    }
    if answer.is_null() {
        return Ok(None);
    }
    let source = answer["source"].as_str().unwrap_or_default().to_owned();
    let told = answer["told"].as_str().map(str::to_owned);
    let called: Vec<super::host::Called> = read(answer["called"].take())?;
    let calls: Vec<soliddraft_model::ScriptCall> = read(answer["calls"].take())?;
    let (report, made) = (answer["report"].take(), answer["made"].take());
    if !assistant && !made.is_null() {
        let mut scratch = copy();
        scratch.become_whole(read(made)?).map_err(refused)?;
        scratch.active_body = answer["active_body"].as_u64().unwrap_or_default() as u32;
        let (lines, snapshot) = (Vec::new(), None);
        return Ok(Some(Tried { source, whole: true, called, calls, lines, report, snapshot, scratch, told }));
    }
    let plan = calls.iter().flat_map(|call| call.made.iter().copied()).collect();
    let fresh = matches!(task, Task::Run { fresh: true, .. } | Task::Place { .. });
    let mut host = super::host::PartHost::new(&copy(), assistant, fresh, plan);
    host.again(called).map_err(refused)?;
    let super::host::Left { doc: mut scratch, whole, called, calls, lines, .. } = host.finish()?;
    let snapshot = if assistant { super::picture::snapshot(&mut scratch) } else { None };
    Ok(Some(Tried { source, whole, called, calls, lines, report, snapshot, scratch, told }))
}

/// Does a task in the browser's kernel worker, on the part it was sent.
pub(crate) fn in_worker(part: &soliddraft_model::Document, task: &Task, assistant: bool, active_body: u32) -> Value {
    let mut doc = Document::from_model(part.fork());
    doc.active_body = active_body;
    match perform(task, &mut doc, assistant, &|| false) {
        Ok(None) => Value::Null,
        Ok(Some(tried)) => serde_json::json!({
            "source": tried.source, "called": tried.called, "calls": tried.calls, "report": tried.report,
            "made": tried.whole.then(|| tried.scratch.model().whole()), "active_body": tried.scratch.active_body,
            "told": tried.told,
        }),
        Err(failure) => serde_json::json!({ "failed": failure.message, "line": failure.line }),
    }
}

/// Tells the page when the program itself runs and when a command does, so the page can
/// time the program, and which line it is on, so the page can name it when it stops it.
#[cfg(target_arch = "wasm32")]
pub(super) struct Told<H>(pub H, pub soliddraft_script::Reports);

#[cfg(target_arch = "wasm32")]
impl<H: soliddraft_script::Host> soliddraft_script::Host for Told<H> {
    fn call(&mut self, name: &str, input: &str, place: Place) -> Result<String, String> {
        crate::kernel_worker::tell_script_clock(false);
        let answer = self.0.call(name, input, place);
        crate::kernel_worker::tell_script_clock(true);
        answer
    }

    fn moved(&mut self, line: u32, top: u32) {
        if let Some(line) = self.1.line(line, top) {
            crate::kernel_worker::tell_script_line(line);
        }
    }
}

/// Cancels what runs. The next [`poll`] takes that for its answer.
pub(super) fn cancel(state: &mut AppState) {
    if let Some(job) = &mut state.script.job {
        job.cancelled = true;
    }
}

/// The window a script that takes a while shows, with its Cancel.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    state.script.ctx = ctx.clone();
    let Some(job) = &mut state.script.job else { return };
    let after = if job.edit().is_some() { FOLLOW_SHOWN_AFTER } else { SHOWN_AFTER };
    if let Some(wait) = after.checked_sub(job.began.elapsed()) {
        ctx.request_repaint_after(wait);
        return;
    }
    let (what, means) = job.whose.shown();
    let mut open = true;
    let window = egui::Window::new("Running script").collapsible(false).resizable(false).open(&mut open);
    // Below the ribbon, clear of the tree and the window's own bar.
    window.anchor(egui::Align2::CENTER_TOP, [0.0, 140.0]).show(ctx, |ui| {
        ui.label(what);
        ui.label(means);
        let cancel = ui.button("Cancel");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Cancel script", cancel.rect);
        job.cancelled |= cancel.clicked();
    });
    job.cancelled |= !open;
    if job.cancelled {
        ctx.request_repaint();
    }
}
