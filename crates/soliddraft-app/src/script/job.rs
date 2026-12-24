//! A script that runs beside the window, which stays usable, with a way to cancel it.
//!
//! On the desktop a thread runs the script on a copy of the part and the script's own
//! process beside it. In the browser the kernel worker does both, on the part's saved bytes,
//! and answers with the commands the script ran. The page runs those on its own copy, on the
//! builds the worker handed over. Either way the page or window alone changes the part, and
//! only while it is as the script found it.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde_json::Value;
use soliddraft_assistant::{Caller, ToolOutput};
#[cfg(target_arch = "wasm32")]
use soliddraft_script::Place;
use soliddraft_script::{CANCELLED, Failure};
use web_time::Instant;

use super::{Found, How, Tried, apply, label, sync, told, tools};
use crate::state::{AppState, NoteKind};

/// Why a second script does not start.
pub(super) const BUSY: &str = "Another script is still running. Wait for it to end, or cancel it.";
const CHANGED: &str = "The part changed while the script ran, so nothing was applied. Run it again.";
const OPENED: &str = "A sketch or feature was opened while the script ran, so nothing was applied. Run it again.";
const LOST: &str = "The script was stopped because it asked for more than a script can use.";

/// How long a script runs before the window says so.
const SHOWN_AFTER: Duration = Duration::from_millis(300);

/// Who asked for a script, and so what becomes of its result.
pub(crate) enum Whose {
    /// The user chose the file of this name: its commands change the part.
    File(String),
    /// The assistant sent it with this tool input: it becomes a card.
    Assistant { input: Value, caller: Caller },
    /// The user edited the part's own script in its panel.
    Panel,
    /// The part was written as a script, which must make the same part before it stays.
    Written,
    /// An edit in the app changed the part's script: the script must make the edited part.
    Follow(sync::Following),
}

impl Whose {
    /// What the user is told that runs, or none for what the app does by itself.
    fn shown(&self) -> Option<&str> {
        match self {
            Self::File(name) => Some(name),
            Self::Assistant { .. } => Some("The assistant's script"),
            Self::Panel => Some("The part's script"),
            Self::Written => Some("Saving the part as a script"),
            Self::Follow(_) => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Ran = Tried;
/// The commands the worker's copy ran, and its report.
#[cfg(target_arch = "wasm32")]
type Ran = (Vec<super::host::Called>, Value);

/// How the script that runs was started. The page runs its commands again the same way.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
struct Asked {
    source: String,
    how: How,
}

/// The script that runs now. Dropping it stops it.
pub(crate) struct Job {
    whose: Whose,
    asked: Asked,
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

/// A script that waits for the app's own check of an edit.
pub(crate) struct Next {
    source: String,
    whose: Whose,
    fresh: bool,
}

/// Whether a script that somebody asked for runs or waits. The app's own check of an edit is
/// not one.
pub(super) fn busy(state: &AppState) -> bool {
    let asked = |job: &Job| !matches!(job.whose, Whose::Follow(_));
    state.script.next.is_some() || state.script.job.as_ref().is_some_and(asked)
}

/// Starts the script that waits, once the part and its script are in step.
pub(super) fn start_next(state: &mut AppState) {
    if state.script.job.is_some() || state.script.next.is_none() || !sync::settled_now(state) {
        return;
    }
    if let Some(Next { source, whose, fresh }) = state.script.next.take()
        && let Err(message) = start(state, &source, whose, fresh)
    {
        state.note(message, NoteKind::Error);
    }
}

/// Starts `source` on a copy of the open part, or on an empty one when it is `fresh`.
pub(super) fn start(state: &mut AppState, source: &str, whose: Whose, fresh: bool) -> Result<(), String> {
    if busy(state) {
        return Err(BUSY.into());
    }
    if state.script.job.is_some() {
        state.script.next = Some(Next { source: source.to_owned(), whose, fresh });
        return Ok(());
    }
    let how = How { assistant: matches!(whose, Whose::Assistant { .. }), fresh };
    let asked = Asked { source: source.to_owned(), how };
    let (sender, answer) = channel();
    let ctx = state.script.ctx.clone();
    let (found, began, cancelled) = (Found::of(&state.doc), Instant::now(), false);
    #[cfg(not(target_arch = "wasm32"))]
    let job = {
        let interrupt = soliddraft_kernel_api::Interrupt::new();
        let (stop, doc, source) = (interrupt.clone(), state.doc.scratch(), source.to_owned());
        std::thread::Builder::new()
            .name("script".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let ran = stop.run(|| super::attempt(&doc, &source, how, &|| stop.stopped()));
                let _ = sender.send(ran);
                ctx.request_repaint();
            })
            .map_err(|error| format!("The script could not start: {error}."))?;
        Job { whose, asked, found, began, cancelled, answer, interrupt }
    };
    #[cfg(target_arch = "wasm32")]
    let job = {
        let live = std::rc::Rc::new(std::cell::Cell::new(true));
        let wanted = live.clone();
        let (_, part) = state.doc.model().snapshot().encode().map_err(|error| error.to_string())?;
        let job = crate::kernel_worker::Job::Script {
            source: source.to_owned(),
            assistant: how.assistant,
            fresh,
            active_body: state.doc.active_body,
        };
        let answered = move |answer: Result<Value, String>| {
            let _ = sender.send(heard(answer));
        };
        let kernel = state.doc.kernel().clone();
        crate::kernel_worker::submit(part.to_vec(), &job, kernel, &ctx, move || wanted.get(), answered)
            .map_err(|_| "The script could not start. Reload the page and try again.".to_owned())?;
        Job { whose, asked, found, began, cancelled, answer, live }
    };
    state.script.job = Some(job);
    Ok(())
}

/// The worker's answer to [`in_worker`].
#[cfg(target_arch = "wasm32")]
fn heard(answer: Result<Value, String>) -> Result<Ran, Failure> {
    // The worker's own trouble is a program that used up its memory or its stack.
    let own = |error: &String| !error.starts_with("The kernel worker");
    let mut answer = answer
        .map_err(|error| Failure { message: Some(error).filter(own).unwrap_or_else(|| LOST.into()), line: None })?;
    if let Some(message) = answer["failed"].as_str() {
        return Err(Failure { message: message.into(), line: answer["line"].as_u64().map(|line| line as u32) });
    }
    let called = serde_json::from_value(answer["called"].take()).unwrap_or_default();
    Ok((called, answer["report"].take()))
}

/// Starts the assistant's script. [`poll`] leaves its result in `answer`.
pub(crate) fn start_for_assistant(state: &mut AppState, input: Value, caller: &Caller) -> Result<(), String> {
    let source = input["script"].as_str().unwrap_or_default().to_owned();
    state.script.answer = None;
    start(state, &source, Whose::Assistant { input, caller: caller.clone() }, false)
}

/// Stops the assistant's script when its answer is stopped.
pub(crate) fn stop_for_assistant(state: &mut AppState) {
    state.script.job.take_if(|job| matches!(job.whose, Whose::Assistant { .. }));
    state.script.next.take_if(|next| matches!(next.whose, Whose::Assistant { .. }));
    state.script.answer = None;
}

/// Takes the result of the script that runs, once it has one. The window asks each frame.
pub(crate) fn poll(state: &mut AppState) {
    let Some(job) = &state.script.job else { return };
    // An edit's check goes on while the user makes the next one.
    let same = match job.whose {
        Whose::Follow(_) => job.found.part == state.doc.instance(),
        _ => job.found == Found::of(&state.doc),
    };
    let ran = if job.cancelled {
        Err(Failure { message: CANCELLED.into(), line: None })
    } else if !same {
        Err(Failure { message: CHANGED.into(), line: None })
    } else {
        match job.answer.try_recv() {
            Ok(ran) => ran,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Failure { message: LOST.into(), line: None }),
        }
    };
    let mut job = state.script.job.take().expect("a script runs");
    let whose = std::mem::replace(&mut job.whose, Whose::Panel);
    let asked = std::mem::replace(&mut job.asked, Asked { source: String::new(), how: How::default() });
    // Its thread, its process and its worker go first.
    drop(job);
    if matches!(whose, Whose::Follow(_)) && !same {
        return;
    }
    let mut tried = ran.and_then(|ran| on_the_page(state, ran, &asked));
    if !matches!(whose, Whose::Assistant { .. } | Whose::Follow(_)) && (state.in_sketch() || state.editor.is_some()) {
        tried = Err(Failure { message: OPENED.into(), line: None });
    }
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
                let name = state.doc.model().script().map(|script| script.name.clone()).unwrap_or_default();
                apply(&mut state.doc, &tried, &name, "Edit script", false).map_err(refused)?;
                Ok(tried.report)
            });
            super::panel::ended(state, &ran);
            told(state, "Script", ran);
        }
        Whose::Written => {
            let ran = tried.map_err(|failure| refused(sync::not_the_same(&failure.message))).and_then(|tried| {
                sync::keep_written(&mut state.doc, &tried).map_err(refused)?;
                Ok(tried.report)
            });
            super::panel::ended(state, &ran);
            told(state, "Script", ran);
        }
        Whose::Follow(following) => sync::settled(state, &following, tried),
        Whose::Assistant { input, caller } => {
            state.script.answer = Some(match tried {
                Ok(tried) => tools::output(state.assistant_tools().proposed_script(&input, tried, &caller)),
                Err(failure) => ToolOutput::error(tools::said(&failure)),
            });
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn on_the_page(_: &AppState, ran: Ran, _: &Asked) -> Result<Tried, Failure> {
    Ok(ran)
}

/// Runs the commands the worker ran on a copy of the page's part.
#[cfg(target_arch = "wasm32")]
fn on_the_page(state: &AppState, (called, report): Ran, asked: &Asked) -> Result<Tried, Failure> {
    let refused = |error: String| Failure { message: super::host::plainly(&error), line: None };
    let mut host = super::host::PartHost::new(&state.doc, asked.how.assistant, asked.how.fresh);
    host.again(called).map_err(refused)?;
    let super::host::Left { doc: mut scratch, whole, called, calls, lines, .. } = host.finish()?;
    let snapshot = if asked.how.assistant { super::picture::snapshot(&mut scratch) } else { None };
    Ok(Tried { source: asked.source.clone(), whole, called, calls, lines, report, snapshot, scratch })
}

/// Runs a script in the browser's kernel worker, on the part it was sent.
pub(crate) fn in_worker(part: &soliddraft_model::Document, source: &str, how: How, active_body: u32) -> Value {
    let mut doc = crate::document::Document::from_model(part.fork());
    doc.active_body = active_body;
    match super::attempt(&doc, source, how, &|| false) {
        Ok(tried) => serde_json::json!({ "called": tried.called, "report": tried.report }),
        Err(failure) => serde_json::json!({ "failed": failure.message, "line": failure.line }),
    }
}

/// Tells the page when the program itself runs and when a command does, so the page can
/// time the program.
#[cfg(target_arch = "wasm32")]
pub(super) struct Told<H>(pub H);

#[cfg(target_arch = "wasm32")]
impl<H: soliddraft_script::Host> soliddraft_script::Host for Told<H> {
    fn call(&mut self, name: &str, input: &str, place: Place) -> Result<String, String> {
        crate::kernel_worker::tell_script_clock(false);
        let answer = self.0.call(name, input, place);
        crate::kernel_worker::tell_script_clock(true);
        answer
    }
}

/// The window a script that takes a while shows, with its Cancel.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    state.script.ctx = ctx.clone();
    let Some(job) = &mut state.script.job else { return };
    if let Some(wait) = SHOWN_AFTER.checked_sub(job.began.elapsed()) {
        ctx.request_repaint_after(wait);
        return;
    }
    let Some(what) = job.whose.shown() else { return };
    let mut open = true;
    let window = egui::Window::new("Running script").collapsible(false).resizable(false).open(&mut open);
    // Below the ribbon, clear of the tree and the window's own bar.
    window.anchor(egui::Align2::CENTER_TOP, [0.0, 140.0]).show(ctx, |ui| {
        ui.label(what);
        ui.label("The part changes only when the script ends without an error.");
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
