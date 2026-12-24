//! Code mode: one TypeScript program that builds or edits the part.
//!
//! A run works on a scratch copy of the part. Every command the program calls is a recipe
//! [`Line`](crate::command_tools::Line), the same typed command the ribbon, the assistant and
//! MCP clients run, and the run keeps those lines. When the program ends cleanly the lines
//! run again on the open part, reusing what the scratch copy built, as one undo step. When
//! anything fails the scratch copy is dropped, so the part and its file are as they were.
//!
//! [`functions`] lists what a program can call, [`host`] runs it, [`report`] measures the
//! result and [`picture`] draws it. [`job`] runs it beside the window, where the user can
//! cancel it. The sandbox itself is the `soliddraft-script` crate.

pub mod functions;
mod host;
pub(crate) mod job;
mod picture;
pub(crate) mod registry;
mod report;
pub(crate) mod tools;

use serde_json::Value;
use soliddraft_document::DocumentId;
use soliddraft_script::Limits;

use crate::command_tools::{Line, Run};
use crate::document::{Document, FeatureId};
use crate::state::{AppState, Note, NoteKind};
pub(crate) use report::estimated;
pub use soliddraft_script::Failure;
#[cfg(not(target_arch = "wasm32"))]
pub use soliddraft_script::process::{serve_when_asked, use_engine};

/// The file extensions a script can have.
pub const EXTENSIONS: [&str; 2] = ["ts", "js"];

/// The open part as it stood when a script was asked for or ran. What the script found and
/// what its commands do hold for that part only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    part: DocumentId,
    revision: u64,
    /// Changes that rebuild nothing, such as a material.
    edits: u64,
    active_body: u32,
}

impl Found {
    pub(crate) fn of(doc: &Document) -> Self {
        Self { part: doc.instance(), revision: doc.revision(), edits: doc.edits, active_body: doc.active_body }
    }
}

/// What the app remembers about scripts.
#[derive(Default)]
pub struct State {
    /// The last run's report, or its failure as `{"failed", "line"}`.
    pub last: Option<Value>,
    /// The open part a script file was asked for: a file that arrives later runs only on
    /// that.
    asked: Option<Found>,
    /// The script that runs now.
    pub(crate) job: Option<job::Job>,
    /// What the assistant's last script came to, until its conversation takes it.
    pub(crate) answer: Option<soliddraft_assistant::ToolOutput>,
    /// The window's context, which a script that ends wakes.
    pub(crate) ctx: egui::Context,
}

/// A clean run, not yet applied.
pub(crate) struct Tried {
    /// The commands it ran as it called them, in order.
    called: Vec<host::Called>,
    /// The same commands, read.
    pub lines: Vec<Line>,
    /// What to tell the caller.
    pub report: Value,
    /// A picture of the result, as a PNG.
    pub snapshot: Option<Vec<u8>>,
    /// The part as the script left it.
    pub scratch: Document,
}

/// Runs `source` on a copy of `doc`. `assistant` marks what it adds as the assistant's, and
/// `stopped` says when nobody wants the answer any more.
///
/// On the desktop the program runs in a process of its own. In the browser it runs right
/// here, so only the kernel worker may call this: the page ends the worker when the program
/// is past its time.
pub(crate) fn attempt(
    doc: &Document,
    source: &str,
    assistant: bool,
    stopped: &dyn Fn() -> bool,
) -> Result<Tried, Failure> {
    let names: Vec<&str> = functions::all().iter().map(|f| f.name.as_str()).collect();
    let host = host::PartHost::new(doc, assistant);
    #[cfg(not(target_arch = "wasm32"))]
    let (result, host) = soliddraft_script::process::run(source, &names, host, Limits::default(), stopped);
    #[cfg(target_arch = "wasm32")]
    let (result, host) = {
        let _ = stopped;
        crate::kernel_worker::tell_script_clock(true);
        let (result, told) = soliddraft_script::engine::run(source, &names, job::Told(host), Limits::default());
        crate::kernel_worker::tell_script_clock(false);
        (result, told.0)
    };
    let finished = result?;
    let host::Left { doc: scratch, called, lines, sizes } = host.finish()?;
    let mut report = report::report(doc, &scratch, &finished.printed);
    report["sizes"] = sizes.into();
    let mut tried = Tried { called, lines, report, snapshot: None, scratch };
    // The page draws its own; see `job`.
    if cfg!(not(target_arch = "wasm32")) {
        tried.snapshot = picture::snapshot(&mut tried.scratch);
    }
    Ok(tried)
}

/// Runs a clean run's commands on the part itself, as one undo step called `label`. On any
/// failure the part is put back as it was.
pub(crate) fn apply(doc: &mut Document, tried: &Tried, label: &str, assistant: bool) -> Result<Vec<FeatureId>, String> {
    if tried.lines.is_empty() {
        return Ok(Vec::new());
    }
    doc.reuse_builds_from(tried.scratch.model());
    let depth = doc.undo_depth();
    let mut run = Run::default();
    doc.set_assistant_mark(assistant);
    let ran = tried.lines.iter().try_for_each(|line| line.run(doc, &mut run));
    doc.set_assistant_mark(false);
    if let Err(error) = ran {
        doc.abandon(depth).ok();
        return Err(host::plainly(&error));
    }
    if doc.undo_depth() > depth {
        doc.group_undo(depth, label.to_owned());
    }
    doc.log_note(format!("{label}: {} commands", tried.lines.len()));
    run.made.retain(|id| doc.feature(*id).is_some());
    Ok(run.made)
}

/// Runs a script on the part and applies it when it runs clean, all before it returns.
pub fn run(doc: &mut Document, source: &str, name: &str) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let tried = attempt(doc, source, false, &|| false)?;
    apply(doc, &tried, &label(name), false).map_err(|message| Failure { message, line: None })?;
    Ok((tried.report, tried.snapshot))
}

/// The undo step of the script file `name`.
fn label(name: &str) -> String {
    if name.is_empty() { "Run script".to_owned() } else { format!("Run {name}") }
}

/// The Run script command: asks for a script file and runs it on the open part.
pub(crate) fn choose(state: &mut AppState) {
    if state.script.job.is_some() {
        state.note(job::BUSY, NoteKind::Error);
        return;
    }
    state.script.asked = Some(Found::of(&state.doc));
    match crate::platform::open_script(&EXTENSIONS) {
        Some(Ok((name, bytes))) => run_file(state, &name, &bytes),
        Some(Err(error)) => state.note(error, NoteKind::Error),
        None => {}
    }
}

/// Starts a script file that has been read, on the part it was asked for.
pub(crate) fn run_file(state: &mut AppState, name: &str, bytes: &[u8]) {
    if state.script.asked.take() != Some(Found::of(&state.doc)) {
        state.note("The part changed while the script was being chosen, so it did not run.", NoteKind::Error);
        return;
    }
    match std::str::from_utf8(bytes) {
        Ok(source) => start(state, name, source),
        Err(_) => told(state, name, Err(Failure { message: "The file is not text.".into(), line: None })),
    }
}

/// Starts a script on the open part, beside the window. [`State::last`] has what it came to.
pub fn start(state: &mut AppState, name: &str, source: &str) {
    if let Err(message) = job::start(state, source, job::Whose::File(name.to_owned())) {
        told(state, name, Err(Failure { message, line: None }));
    }
}

/// Takes the result of a script that has ended, as each frame does. True while one runs.
pub fn poll(state: &mut AppState) -> bool {
    job::poll(state);
    state.script.job.is_some()
}

/// Says in the status bar what a script file came to.
fn told(state: &mut AppState, name: &str, ran: Result<Value, Failure>) {
    let (last, text, kind) = match ran {
        Ok(report) => {
            let text = format!("{name}: {}", report::sentence(&report));
            (report, text, NoteKind::Ok)
        }
        Err(failure) => {
            let at = failure.line.map(|line| format!(", line {line}")).unwrap_or_default();
            let text = format!("{name}{at}: {} The part is unchanged.", failure.message);
            (serde_json::json!({ "failed": failure.message, "line": failure.line }), text, NoteKind::Error)
        }
    };
    #[cfg(target_arch = "wasm32")]
    crate::web::show_script(&last);
    state.script.last = Some(last);
    // These words are plain already, and a script's own message is shown as it wrote it.
    state.note = Some(Note { text, kind, at: web_time::Instant::now(), report: false, plain: true });
}
