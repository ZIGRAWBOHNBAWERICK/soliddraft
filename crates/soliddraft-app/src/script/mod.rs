//! Code mode: one TypeScript program that builds or edits the part.
//!
//! A run works on a scratch copy of the part. Every command the program calls is a recipe
//! [`Line`](crate::command_tools::Line), the same typed command the ribbon, the assistant and
//! MCP clients run, and the run keeps those lines. When the program ends cleanly the lines
//! run again on the open part, reusing what the scratch copy built, as one undo step. When
//! anything fails the scratch copy is dropped, so the part and its file are as they were.
//!
//! [`functions`] lists what a program can call, [`host`] runs it, [`report`] measures the
//! result and [`picture`] draws it. The sandbox itself is the `soliddraft-script` crate.

pub mod functions;
mod host;
mod picture;
pub(crate) mod registry;
mod report;
pub(crate) mod tools;

use serde_json::Value;
use soliddraft_document::DocumentId;

use crate::command_tools::{Line, Run};
use crate::document::{Document, FeatureId};
use crate::state::{AppState, Note, NoteKind};
pub use soliddraft_script::Failure;

/// The file extensions a script can have.
pub const EXTENSIONS: [&str; 2] = ["ts", "js"];

/// What the app remembers about scripts.
#[derive(Default)]
pub struct State {
    /// The last run's report, or its failure as `{"failed", "line"}`.
    pub last: Option<Value>,
    /// The open part a script file was asked for, and its revision then: a file that
    /// arrives later runs only on that.
    asked: Option<(DocumentId, u64)>,
}

/// A clean run, not yet applied.
pub(crate) struct Tried {
    /// The commands it ran, in order.
    pub lines: Vec<Line>,
    /// What to tell the caller.
    pub report: Value,
    /// A picture of the result, as a PNG.
    pub snapshot: Option<Vec<u8>>,
    /// The part as the script left it.
    pub scratch: Document,
}

/// Runs `source` on a copy of `doc`. `assistant` marks what it adds as the assistant's.
pub(crate) fn attempt(doc: &Document, source: &str, assistant: bool) -> Result<Tried, Failure> {
    let names: Vec<&str> = functions::all().iter().map(|f| f.name.as_str()).collect();
    let host = host::PartHost::new(doc, assistant);
    let (result, host) = soliddraft_script::run(source, &names, host, soliddraft_script::Limits::default());
    let finished = result?;
    let host::Left { doc: mut scratch, lines, sizes } = host.finish()?;
    let mut report = report::report(doc, &scratch, &finished.printed);
    report["sizes"] = sizes.into();
    let snapshot = picture::snapshot(&mut scratch);
    Ok(Tried { lines, report, snapshot, scratch })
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

/// Runs a script on the part and applies it when it runs clean.
pub fn run(doc: &mut Document, source: &str, name: &str) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let tried = attempt(doc, source, false)?;
    let label = if name.is_empty() { "Run script".to_owned() } else { format!("Run {name}") };
    apply(doc, &tried, &label, false).map_err(|message| Failure { message, line: None })?;
    Ok((tried.report, tried.snapshot))
}

/// The Run script command: asks for a script file and runs it on the open part.
pub(crate) fn choose(state: &mut AppState) {
    state.script.asked = Some((state.doc.instance(), state.doc.revision()));
    match crate::platform::open_script(&EXTENSIONS) {
        Some(Ok((name, bytes))) => run_file(state, &name, &bytes),
        Some(Err(error)) => state.note(error, NoteKind::Error),
        None => {}
    }
}

/// Runs a script file that has been read, on the part it was asked for.
pub(crate) fn run_file(state: &mut AppState, name: &str, bytes: &[u8]) {
    if state.script.asked.take() != Some((state.doc.instance(), state.doc.revision())) {
        state.note("The part changed while the script was being chosen, so it did not run.", NoteKind::Error);
        return;
    }
    let ran = std::str::from_utf8(bytes)
        .map_err(|_| Failure { message: "The file is not text.".into(), line: None })
        .and_then(|source| run(&mut state.doc, source, name));
    let (last, text, kind) = match ran {
        Ok((report, _)) => {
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
