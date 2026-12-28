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
//!
//! A script that builds the part from nothing describes all of it, and the part keeps it.
//! [`sync`] then keeps the two in step: an edit in the app is written into the script's
//! text, which [`back`] finds, and [`panel`] is where the text is edited. Features keep their
//! identities through both, see [`identity`]. [`write`] writes a part that was built by hand
//! as a script, with the definitions of [`definition`].

mod back;
pub(crate) mod definition;
pub mod functions;
mod host;
mod identity;
pub(crate) mod job;
pub mod panel;
mod picture;
pub(crate) mod registry;
mod report;
pub mod sync;
pub(crate) mod tools;
mod write;

use serde_json::Value;
use soliddraft_document::DocumentId;
use soliddraft_model::{PartScript, ScriptCall};
use soliddraft_script::Limits;

use crate::command_tools::{Line, Run};
use crate::document::{Document, FeatureId};
use crate::state::{AppState, Note, NoteKind};
use identity::Keep;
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

    /// Whether the part is as it was. Which of its bodies is worked on is no change to it.
    fn same_part(self, other: Self) -> bool {
        self == Self { active_body: self.active_body, ..other }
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
    /// A script asked for while the app writes an edit into the part's. It starts after that.
    next: Option<job::Next>,
    /// What the assistant's last script came to, until its conversation takes it.
    pub(crate) answer: Option<soliddraft_assistant::ToolOutput>,
    /// The window's context, which a script that ends wakes.
    pub(crate) ctx: egui::Context,
    /// The script panel.
    pub panel: panel::Panel,
    /// How far the open part and its script are in step.
    pub(crate) sync: sync::Sync,
    /// The least time writing an edit in the script takes. Tests make it long.
    #[doc(hidden)]
    pub write_takes: std::time::Duration,
}

/// How a script is run.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct How {
    /// What it adds is marked as the assistant's.
    pub assistant: bool,
    /// It starts from an empty part, whether or not it says so.
    pub fresh: bool,
    /// Nobody reads its report or sees its picture, so they are not made.
    pub quiet: bool,
}

/// A clean run, not yet applied.
pub(crate) struct Tried {
    /// The program.
    pub source: String,
    /// Whether it built the part from nothing, so that it describes all of it.
    pub whole: bool,
    /// The commands it ran as it called them, in order.
    called: Vec<host::Called>,
    /// The same commands, with what each made.
    pub calls: Vec<ScriptCall>,
    /// The same commands, read.
    pub lines: Vec<Line>,
    /// What to tell the caller.
    pub report: Value,
    /// A picture of the result, as a PNG.
    pub snapshot: Option<Vec<u8>>,
    /// The part as the script left it.
    pub scratch: Document,
    /// What else than the user's edit the script changed, for a script the app wrote.
    pub told: Option<String>,
}

impl Tried {
    /// The script as the part keeps it.
    pub fn script(&self, name: &str) -> PartScript {
        PartScript::new(name, self.source.clone(), self.calls.clone())
    }
}

/// Runs `source` on a copy of `doc`. What a script that builds the whole part makes gets its
/// ids as `keep` says. `stopped` says when nobody wants the answer any more.
///
/// On the desktop the program runs in a process of its own. In the browser it runs right
/// here, so only the kernel worker may call this: the page ends the worker when the program
/// is past its time.
pub(crate) fn attempt(
    doc: &Document,
    source: &str,
    how: How,
    keep: &Keep,
    stopped: &dyn Fn() -> bool,
) -> Result<Tried, Failure> {
    let names: Vec<&str> = functions::all().iter().map(|f| f.name.as_str()).collect();
    let calls = doc.model().script().map(|script| script.calls.as_slice()).unwrap_or_default();
    let host = host::PartHost::new(doc, how.assistant, how.fresh, keep.plan(calls));
    #[cfg(not(target_arch = "wasm32"))]
    let (result, host) = soliddraft_script::process::run(source, &names, host, Limits::default(), stopped);
    #[cfg(target_arch = "wasm32")]
    let (result, host) = {
        let _ = stopped;
        crate::kernel_worker::tell_script_clock(true);
        let told = job::Told(host, Default::default());
        let (result, told) = soliddraft_script::engine::run(source, &names, told, Limits::default());
        crate::kernel_worker::tell_script_clock(false);
        (result, told.0)
    };
    let finished = result?;
    let mut left = host.finish()?;
    // Only a whole run shows which feature is which. When that is not what the plan said, the
    // same commands run again with the right ids.
    let next = doc.model().next_feature_id();
    let right = |left: &host::Left| keep.right(&left.doc.model().contents().features, &left.calls, next);
    if left.whole
        && let Some(plan) = right(&left)
    {
        let refused = |message| Failure { message, line: None };
        let mut again = host::PartHost::new(doc, how.assistant, true, plan);
        again.again(std::mem::take(&mut left.called)).map_err(refused)?;
        left = host::Left { sizes: left.sizes, ..again.finish()? };
    }
    let host::Left { doc: scratch, whole, called, calls, lines, sizes } = left;
    let mut report = Value::Null;
    if !how.quiet {
        report = report::report(doc, &scratch, &finished.printed);
        report["sizes"] = sizes.into();
    }
    let source = source.to_owned();
    let mut tried = Tried { source, whole, called, calls, lines, report, snapshot: None, scratch, told: None };
    // The page draws its own; see `job`.
    if cfg!(not(target_arch = "wasm32")) && !how.quiet {
        tried.snapshot = picture::snapshot(&mut tried.scratch);
    }
    Ok(tried)
}

/// Whose ids the features of a script somebody wrote get: those of the part it is run on, when
/// that is made by a script too.
pub(crate) fn alike(doc: &Document) -> Keep {
    Keep::Alike(doc.model().script().map(|_| doc.model().features().to_vec()).unwrap_or_default())
}

/// Makes the part what a clean run made of its copy, as one undo step called `label`. A
/// script that describes the whole part stays with it, as `name`. The commands of any other
/// run on the part itself. On any failure the part is put back as it was.
pub(crate) fn apply(
    doc: &mut Document,
    tried: &Tried,
    name: &str,
    label: &str,
    assistant: bool,
) -> Result<Vec<FeatureId>, String> {
    if tried.called.is_empty() {
        return Ok(Vec::new());
    }
    if tried.whole {
        doc.adopt(tried.scratch.model(), Some(tried.script(name)), label)?;
        doc.active_body = tried.scratch.active_body;
        doc.log_note(format!("{label}: {} commands", tried.called.len()));
        let made = tried.calls.iter().flat_map(|call| &call.made).map(|id| crate::document::app_id(*id));
        return Ok(made.filter(|id| doc.feature(*id).is_some()).collect());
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
    let tried = tried_and_applied(doc, source, name, How::default())?;
    Ok((tried.report, tried.snapshot))
}

/// [`run`] for a caller that reads no report: the part is not measured.
pub fn build(doc: &mut Document, source: &str) -> Result<(), Failure> {
    tried_and_applied(doc, source, "", How { quiet: true, ..How::default() }).map(drop)
}

fn tried_and_applied(doc: &mut Document, source: &str, name: &str, how: How) -> Result<Tried, Failure> {
    let refused = |message| Failure { message, line: None };
    sync::follow_now(doc).map_err(refused)?;
    let tried = attempt(doc, source, how, &alike(doc), &|| false)?;
    apply(doc, &tried, name, &label(name), false).map_err(refused)?;
    sync::follow_now(doc).map_err(refused)?;
    Ok(tried)
}

/// The part as a script, for a part that keeps none: a program that makes the same features
/// with the same names and sizes. It keeps the script from then on.
pub fn save_as_script(doc: &mut Document) -> Result<String, String> {
    if let Some(script) = doc.model().script() {
        return Ok(script.source.clone());
    }
    let tried = sync::written(doc, &|| false)?;
    apply(doc, &tried, "", SAVE, false)?;
    Ok(tried.source)
}

/// The undo step of a part saved as a script.
const SAVE: &str = "Save as script";

/// The undo step of the script file `name`.
fn label(name: &str) -> String {
    if name.is_empty() { "Run script".to_owned() } else { format!("Run {name}") }
}

/// The Run script command: asks for a script file and runs it on the open part.
pub(crate) fn choose(state: &mut AppState) {
    if job::busy(state) {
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
    if state.script.asked.take().is_none_or(|asked| !asked.same_part(Found::of(&state.doc))) {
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
    if let Err(message) =
        job::start(state, job::Task::Run { source: source.to_owned(), fresh: false }, job::Whose::File(name.to_owned()))
    {
        told(state, name, Err(Failure { message, line: None }));
    }
}

/// Takes the result of a script that has ended and keeps the part and its script in step, as
/// each frame does. True while one runs.
pub fn poll(state: &mut AppState) -> bool {
    job::poll(state);
    job::start_next(state);
    sync::follow(state);
    #[cfg(target_arch = "wasm32")]
    crate::web::show_part_script(state.doc.model().script().map_or("", |script| script.source.as_str()));
    state.script.job.is_some() || state.script.next.is_some()
}

/// Cancels the script that runs, as the window's Cancel does.
pub fn cancel(state: &mut AppState) {
    job::cancel(state);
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
