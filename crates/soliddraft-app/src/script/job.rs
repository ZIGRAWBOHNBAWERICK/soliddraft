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
use soliddraft_script::{CANCELLED, Failure};
use web_time::Instant;

use super::{Found, Tried, apply, label, told, tools};
use crate::state::AppState;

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
}

#[cfg(not(target_arch = "wasm32"))]
type Ran = Tried;
/// The commands the worker's copy ran, and its report.
#[cfg(target_arch = "wasm32")]
type Ran = (Vec<super::host::Called>, Value);

/// The script that runs now. Dropping it stops it.
pub(crate) struct Job {
    whose: Whose,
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

/// Starts `source` on a copy of the open part.
pub(super) fn start(state: &mut AppState, source: &str, whose: Whose) -> Result<(), String> {
    if state.script.job.is_some() {
        return Err(BUSY.into());
    }
    let assistant = matches!(whose, Whose::Assistant { .. });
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
                let ran = stop.run(|| super::attempt(&doc, &source, assistant, &|| stop.stopped()));
                let _ = sender.send(ran);
                ctx.request_repaint();
            })
            .map_err(|error| format!("The script could not start: {error}."))?;
        Job { whose, found, began, cancelled, answer, interrupt }
    };
    #[cfg(target_arch = "wasm32")]
    let job = {
        let live = std::rc::Rc::new(std::cell::Cell::new(true));
        let wanted = live.clone();
        let (_, part) = state.doc.model().snapshot().encode().map_err(|error| error.to_string())?;
        let job = crate::kernel_worker::Job::Script {
            source: source.to_owned(),
            assistant,
            active_body: state.doc.active_body,
        };
        let answered = move |answer: Result<Value, String>| {
            let _ = sender.send(heard(answer));
        };
        let kernel = state.doc.kernel().clone();
        crate::kernel_worker::submit(part.to_vec(), &job, kernel, &ctx, move || wanted.get(), answered)
            .map_err(|_| "The script could not start. Reload the page and try again.".to_owned())?;
        Job { whose, found, began, cancelled, answer, live }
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
    start(state, &source, Whose::Assistant { input, caller: caller.clone() })
}

/// Stops the assistant's script when its answer is stopped.
pub(crate) fn stop_for_assistant(state: &mut AppState) {
    state.script.job.take_if(|job| matches!(job.whose, Whose::Assistant { .. }));
    state.script.answer = None;
}

/// Takes the result of the script that runs, once it has one. The window asks each frame.
pub(crate) fn poll(state: &mut AppState) {
    let Some(job) = &state.script.job else { return };
    let ran = if job.cancelled {
        Err(Failure { message: CANCELLED.into(), line: None })
    } else if job.found != Found::of(&state.doc) {
        Err(Failure { message: CHANGED.into(), line: None })
    } else {
        match job.answer.try_recv() {
            Ok(ran) => ran,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Failure { message: LOST.into(), line: None }),
        }
    };
    let mut job = state.script.job.take().expect("a script runs");
    let whose = std::mem::replace(&mut job.whose, Whose::File(String::new()));
    // Its thread, its process and its worker go first.
    drop(job);
    let assistant = matches!(whose, Whose::Assistant { .. });
    let tried = ran.and_then(|ran| on_the_page(state, ran, assistant));
    match whose {
        Whose::File(name) => {
            let ran = tried.and_then(|tried| {
                if state.in_sketch() || state.editor.is_some() {
                    return Err(Failure { message: OPENED.into(), line: None });
                }
                apply(&mut state.doc, &tried, &label(&name), false)
                    .map_err(|message| Failure { message, line: None })?;
                Ok(tried.report)
            });
            told(state, &name, ran);
        }
        Whose::Assistant { input, caller } => {
            state.script.answer = Some(match tried {
                Ok(tried) => tools::output(state.assistant_tools().proposed_script(&input, tried, &caller)),
                Err(failure) => ToolOutput::error(tools::said(&failure)),
            });
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn on_the_page(_: &AppState, ran: Ran, _: bool) -> Result<Tried, Failure> {
    Ok(ran)
}

/// Runs the commands the worker ran on a copy of the page's part.
#[cfg(target_arch = "wasm32")]
fn on_the_page(state: &AppState, (called, report): Ran, assistant: bool) -> Result<Tried, Failure> {
    let refused = |error: String| Failure { message: super::host::plainly(&error), line: None };
    let lines = called.iter().map(super::host::line_of).collect::<Result<Vec<_>, _>>().map_err(refused)?;
    let mut scratch = state.doc.scratch();
    if scratch.model().is_dirty() {
        let _ = scratch.rebuild();
    }
    scratch.set_assistant_mark(assistant);
    let mut run = crate::command_tools::Run::default();
    let ran = lines.iter().try_for_each(|line| line.run(&mut scratch, &mut run));
    scratch.set_assistant_mark(false);
    ran.map_err(refused)?;
    let snapshot = if assistant { super::picture::snapshot(&mut scratch) } else { None };
    Ok(Tried { called, lines, report, snapshot, scratch })
}

/// Runs a script in the browser's kernel worker, on the part it was sent.
pub(crate) fn in_worker(part: &soliddraft_model::Document, source: &str, assistant: bool, active_body: u32) -> Value {
    let mut doc = crate::document::Document::from_model(part.fork());
    doc.active_body = active_body;
    match super::attempt(&doc, source, assistant, &|| false) {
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
    fn call(&mut self, name: &str, input: &str, line: Option<u32>) -> Result<String, String> {
        crate::kernel_worker::tell_script_clock(false);
        let answer = self.0.call(name, input, line);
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
    let what = match &job.whose {
        Whose::File(name) => name.as_str(),
        Whose::Assistant { .. } => "The assistant's script",
    };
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
