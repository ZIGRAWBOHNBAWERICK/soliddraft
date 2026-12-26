//! Inspect > Precision: how precise the part or the assembly on screen is, imported or not.
//!
//! One press measures it beside the work, with progress and Cancel, and answers in one
//! sentence: how well the faces meet, where that is worst, shown on the model, and the volume
//! and area with how sure they are. The numbers behind it are folded below. It measures and
//! states; it changes nothing in the part.
//!
//! A part is measured whole. An assembly is measured part by part, each distinct one once, at
//! the revision it shows. The desktop measures on a thread of its own, the browser on a kernel
//! worker of its own, one part after another.

pub(crate) mod measure;
mod panel;
pub(crate) mod words;

pub(crate) use panel::{mark, window};

use crate::state::AppState;
use measure::{PartReport, Steps};
use soliddraft_assembly::OccurrencePath;
use soliddraft_document::{ContentHash, DocumentId};
use soliddraft_kernel_api::Interrupt;
use soliddraft_model as model;
use std::sync::mpsc::{Receiver, TryRecvError};

const CANCELLED: &str = "Cancelled.";
const STOPPED: &str = "The measurement stopped. Try again.";

/// What was measured, and the state it was in.
#[derive(Clone, Debug, PartialEq)]
enum Subject {
    /// Kernel bodies never change: an edit, a new revision or another open copy is another.
    Part {
        document: DocumentId,
        revision: u64,
        edits: u64,
    },
    Assembly {
        document: DocumentId,
        revision: ContentHash,
    },
}

impl Subject {
    fn of(state: &AppState) -> Subject {
        match state.assembly.session.as_ref().filter(|_| state.assembly.is_active()) {
            Some(s) => Subject::Assembly { document: s.doc.id(), revision: s.doc.revision() },
            None => {
                Subject::Part { document: state.doc.instance(), revision: state.doc.revision(), edits: state.doc.edits }
            }
        }
    }
}

/// A distinct part to measure.
struct Piece {
    name: String,
    /// How many of it the assembly shows.
    count: usize,
    /// The first of them.
    path: Option<OccurrencePath>,
    source: Source,
}

enum Source {
    /// The open part.
    #[cfg(not(target_arch = "wasm32"))]
    Model(std::sync::Arc<model::Document>),
    File {
        bytes: Vec<u8>,
        configuration: Option<soliddraft_document::ConfigurationId>,
    },
}

/// A part that was measured, or why it was not.
#[derive(Clone, Debug)]
pub(crate) struct Measured {
    pub name: String,
    pub count: usize,
    pub path: Option<OccurrencePath>,
    pub report: Result<PartReport, String>,
}

enum Answer {
    Part(Result<PartReport, String>),
    Steps(Result<Steps, String>),
}

struct Run {
    /// The parts in hand, in order. Those measured are in `State::measured`.
    pieces: Vec<(String, usize, Option<OccurrencePath>)>,
    answers: Receiver<Answer>,
    /// The parts are done and the steps are being built a second way.
    on_steps: bool,
    #[cfg(not(target_arch = "wasm32"))]
    interrupt: Interrupt,
    #[cfg(target_arch = "wasm32")]
    browser: Browser,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Run {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

/// The browser's worker, ended with the run, and what it has still to be sent.
#[cfg(target_arch = "wasm32")]
struct Browser {
    worker: crate::kernel_worker::OwnWorker,
    send: std::sync::mpsc::Sender<Answer>,
    waiting: std::collections::VecDeque<Vec<u8>>,
    configurations: std::collections::VecDeque<Option<soliddraft_document::ConfigurationId>>,
    last: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct State {
    pub open: bool,
    subject: Option<Subject>,
    run: Option<Run>,
    measured: Vec<Measured>,
    /// A second method's build of the open part's steps, once it is in.
    steps: Option<Result<Steps, String>>,
    message: Option<String>,
}

impl State {
    pub fn running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.on_steps)
    }

    /// The answer, once every part is measured.
    fn answer(&self) -> Option<&[Measured]> {
        (!self.running() && !self.measured.is_empty()).then_some(&self.measured)
    }

    /// The part that is off most, and the place, when it is off by enough to matter.
    fn worst(&self) -> Option<(&Measured, &measure::Place)> {
        let places = self.answer()?.iter().filter_map(|m| Some((m, m.report.as_ref().ok()?.worst()?)));
        // A place nobody could see or measure is not worth looking for.
        let places = places.filter(|(_, place)| place.mm >= words::LEAST);
        places.max_by(|a, b| a.1.mm.total_cmp(&b.1.mm))
    }

    /// The answer in a sentence.
    pub fn headline(&self) -> Option<String> {
        let measured = self.answer()?;
        Some(match (&self.subject, measured) {
            (Some(Subject::Part { .. }), [one]) => match &one.report {
                Ok(report) => words::part(report, "This part"),
                Err(why) => format!("This part could not be measured. {why}"),
            },
            _ => words::assembly(&measured.iter().map(|m| (m.name.as_str(), &m.report)).collect::<Vec<_>>()),
        })
    }

    fn size(&self) -> Option<Result<measure::Size, String>> {
        let measured = self.answer()?;
        let mut sizes = Vec::new();
        for one in measured {
            match one.report.as_ref().map_err(Clone::clone).and_then(PartReport::size) {
                Ok(size) => sizes.push(size.times(one.count)),
                Err(why) => return Some(Err(if measured.len() > 1 { format!("{}: {why}", one.name) } else { why })),
            }
        }
        Some(Ok(measure::Size::total(sizes.into_iter())))
    }
}

/// Opens the window and measures what is on screen, or closes the window.
pub(crate) fn toggle(state: &mut AppState, ctx: &egui::Context) {
    if state.precision.open {
        state.precision = State::default();
        return;
    }
    start(state, ctx);
}

fn start(state: &mut AppState, ctx: &egui::Context) {
    let subject = Subject::of(state);
    state.precision = State { open: true, subject: Some(subject), ..State::default() };
    let begun = pieces(state).and_then(|pieces| begin(state, pieces, ctx));
    match begun {
        Ok(run) => state.precision.run = Some(run),
        Err(why) => state.precision.message = Some(why),
    }
}

/// The distinct parts on screen.
fn pieces(state: &mut AppState) -> Result<Vec<Piece>, String> {
    if !state.assembly.is_active() {
        if !state.doc.proof_state().current_proved_model() {
            return Err("The part is still building, or a feature needs repair. Measure it once it is built.".into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let source = Source::Model(std::sync::Arc::new(state.doc.model().fork()));
        #[cfg(target_arch = "wasm32")]
        let source = Source::File {
            bytes: state.doc.model().snapshot().encode().map_err(|error| error.to_string())?.1,
            configuration: None,
        };
        return Ok(vec![Piece { name: state.doc.name.clone(), count: 1, path: None, source }]);
    }
    let s = state.assembly.session.as_mut().ok_or("No assembly is open.")?;
    s.doc.finish_loading();
    let table = s.doc.table();
    let mut shown: Vec<(soliddraft_assembly::DefinitionIndex, usize, OccurrencePath)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for row in table.subtree(soliddraft_assembly::OccurrenceIndex::ROOT) {
        let definition = table.definition(row);
        let is_part = s.doc.store().get(definition).kind == soliddraft_document::DocKind::Part;
        if !is_part || !table.flags(row).drawn_part() {
            continue;
        }
        match at.get(&definition) {
            Some(i) => {
                let entry: &mut (_, usize, _) = &mut shown[*i];
                entry.1 += 1;
            }
            None => {
                at.insert(definition, shown.len());
                shown.push((definition, 1, table.path(row)));
            }
        }
    }
    if shown.is_empty() {
        return Err("No part is shown, so there is nothing to measure.".into());
    }
    let mut pieces = Vec::new();
    for (definition, count, path) in shown {
        let name = s.doc.store().get(definition).label.clone();
        let bytes = s.doc.definition_file(definition).map_err(|why| format!("{name}: {why}"))?;
        let configuration = s.doc.reference(definition).and_then(|r| r.configuration.clone());
        pieces.push(Piece { name, count, path: Some(path), source: Source::File { bytes, configuration } });
    }
    Ok(pieces)
}

/// The part in a saved file, as `configuration` of it shows.
fn read(
    kernel: &std::sync::Arc<dyn soliddraft_kernel_api::Kernel>,
    bytes: &[u8],
    configuration: Option<&soliddraft_document::ConfigurationId>,
) -> Result<model::Document, String> {
    soliddraft_assembly::KernelSource::new(kernel.clone()).exact(bytes, configuration)
}

/// Measures the part in a saved file: the browser's kernel worker's side of it.
pub(crate) fn measure_file(
    kernel: &std::sync::Arc<dyn soliddraft_kernel_api::Kernel>,
    bytes: &[u8],
    configuration: Option<&soliddraft_document::ConfigurationId>,
) -> Result<PartReport, String> {
    measure::part(&read(kernel, bytes, configuration)?, &Interrupt::new())
}

/// Whether the steps are worth building a second way: only the open part's own.
fn wants_steps(pieces: &[(String, usize, Option<OccurrencePath>)], report: &Result<PartReport, String>) -> bool {
    matches!(pieces, [(_, _, None)]) && report.as_ref().is_ok_and(|r| r.built_here)
}

#[cfg(not(target_arch = "wasm32"))]
fn begin(state: &AppState, pieces: Vec<Piece>, ctx: &egui::Context) -> Result<Run, String> {
    let kernel = state.doc.kernel().clone();
    let interrupt = Interrupt::new();
    let (send, answers) = std::sync::mpsc::channel();
    let named: Vec<_> = pieces.iter().map(|p| (p.name.clone(), p.count, p.path.clone())).collect();
    let (stop, repaint, listed) = (interrupt.clone(), ctx.clone(), named.clone());
    let work = move || {
        for piece in pieces {
            let report = match &piece.source {
                Source::Model(doc) => measure::part(doc, &stop),
                Source::File { bytes, configuration } => {
                    stop.run(|| read(&kernel, bytes, configuration.as_ref())).and_then(|doc| measure::part(&doc, &stop))
                }
            };
            let steps = wants_steps(&listed, &report);
            // Nobody waits for a run that was cancelled.
            if stop.stopped() || send.send(Answer::Part(report)).is_err() {
                return;
            }
            repaint.request_repaint();
            if steps && let Source::Model(doc) = &piece.source {
                let _ = send.send(Answer::Steps(stop.run(|| measure::steps(doc))));
                repaint.request_repaint();
            }
        }
    };
    std::thread::Builder::new()
        .name("precision".into())
        .spawn(work)
        .map_err(|_| "The measurement could not start. Try again.".to_owned())?;
    Ok(Run { pieces: named, answers, on_steps: false, interrupt })
}

#[cfg(target_arch = "wasm32")]
fn begin(state: &AppState, pieces: Vec<Piece>, ctx: &egui::Context) -> Result<Run, String> {
    let (send, answers) = std::sync::mpsc::channel();
    let named = pieces.iter().map(|p| (p.name.clone(), p.count, p.path.clone())).collect();
    let (mut waiting, mut configurations) = (std::collections::VecDeque::new(), std::collections::VecDeque::new());
    for piece in pieces {
        let Source::File { bytes, configuration } = piece.source;
        waiting.push_back(bytes);
        configurations.push_back(configuration);
    }
    let worker = crate::kernel_worker::OwnWorker::new(state.doc.kernel().clone())?;
    let browser = Browser { worker, send, waiting, configurations, last: Vec::new() };
    let mut run = Run { pieces: named, answers, on_steps: false, browser };
    run.browser.next(ctx)?;
    Ok(run)
}

#[cfg(target_arch = "wasm32")]
impl Browser {
    /// Sends the next part, if one waits.
    fn next(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(bytes) = self.waiting.pop_front() else { return Ok(()) };
        let job = crate::kernel_worker::Job::Precision { configuration: self.configurations.pop_front().flatten() };
        let send = self.send.clone();
        self.last.clone_from(&bytes);
        self.worker.submit(bytes, &job, ctx, move |answer| {
            let _ = send.send(Answer::Part(answer.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))));
        })
    }

    fn steps(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let send = self.send.clone();
        self.worker.submit(self.last.clone(), &crate::kernel_worker::Job::BuildSteps, ctx, move |answer| {
            let _ = send.send(Answer::Steps(answer.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))));
        })
    }
}

/// Takes what was measured since the last frame.
pub(crate) fn poll(state: &mut State, ctx: &egui::Context) {
    let Some(run) = &mut state.run else { return };
    let mut done = false;
    loop {
        match run.answers.try_recv() {
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                // The thread ends once it has said everything.
                if !run.on_steps && state.measured.len() < run.pieces.len() {
                    state.measured.clear();
                    state.message = Some(STOPPED.into());
                }
                done = true;
                break;
            }
            Ok(Answer::Part(report)) => {
                let (name, count, path) = run.pieces[state.measured.len()].clone();
                let steps = wants_steps(&run.pieces, &report);
                state.measured.push(Measured { name, count, path, report });
                if state.measured.len() == run.pieces.len() {
                    run.on_steps = steps;
                    done = !steps;
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let sent = if steps { run.browser.steps(ctx) } else { run.browser.next(ctx) };
                    if let Err(why) = sent {
                        state.message = Some(why);
                        done = true;
                    }
                }
                if done {
                    break;
                }
            }
            Ok(Answer::Steps(steps)) => {
                state.steps = Some(steps);
                done = true;
                break;
            }
        }
    }
    if done {
        state.run = None;
    } else {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}
