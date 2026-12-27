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
use soliddraft_assembly::{ExactInput, KernelSource, OccurrencePath};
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
            None => Subject::part(&state.doc),
        }
    }

    fn part(doc: &crate::document::Document) -> Subject {
        Subject::Part { document: doc.instance(), revision: doc.revision(), edits: doc.edits }
    }
}

/// A distinct part to measure.
struct Piece {
    name: String,
    /// How many of it the assembly shows.
    count: usize,
    /// The first of them.
    path: Option<OccurrencePath>,
    /// What it is measured from, or why it cannot be.
    source: Result<Source, String>,
}

enum Source {
    /// The open part.
    #[cfg(not(target_arch = "wasm32"))]
    Model(std::sync::Arc<model::Document>),
    /// A part of the assembly, with what the assembly's cuts take from it.
    File(ExactInput),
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
    waiting: std::collections::VecDeque<Result<Source, String>>,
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
    pub fn of_assembly(&self) -> bool {
        matches!(self.subject, Some(Subject::Assembly { .. }))
    }

    /// The open copy of the part this is an answer about and its name, and whether it is of
    /// `doc` as it was.
    pub fn of_part(&self, doc: &crate::document::Document) -> Option<(DocumentId, &str, bool)> {
        let Some(Subject::Part { document, .. }) = self.subject else { return None };
        let name = self.answer()?.first()?.name.as_str();
        Some((document, name, self.subject != Some(Subject::part(doc))))
    }

    /// The revision of the assembly this is an answer about.
    pub fn measured_at(&self) -> Option<&ContentHash> {
        self.answer()?;
        match &self.subject {
            Some(Subject::Assembly { revision, .. }) => Some(revision),
            _ => None,
        }
    }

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

    /// The volume and area of the parts whose size is known, with how many parts that leaves
    /// out, or why none is.
    fn size(&self) -> Option<Result<(measure::Size, usize), String>> {
        let measured = self.answer()?;
        let (mut sizes, mut unknown) = (Vec::new(), None);
        for one in measured {
            match one.report.as_ref().map_err(Clone::clone).and_then(PartReport::size) {
                Ok(size) => sizes.push(size.times(one.count)),
                Err(why) => {
                    unknown.get_or_insert(if measured.len() > 1 { format!("{}: {why}", one.name) } else { why });
                }
            }
        }
        let left_out = measured.len() - sizes.len();
        Some(match unknown.filter(|_| sizes.is_empty()) {
            Some(why) => Err(why),
            None => Ok((measure::Size::total(sizes.into_iter()), left_out)),
        })
    }
}

/// Whether the window is on screen: one about the part goes with the part's tab, and one about
/// the assembly with that.
pub(crate) fn shown(state: &AppState) -> bool {
    let assembly = state.assembly.is_active() && state.assembly.session.is_some();
    let its_own = match state.precision.subject {
        Some(Subject::Assembly { .. }) => assembly,
        Some(Subject::Part { .. }) => !assembly,
        None => false,
    };
    state.precision.open && its_own && !state.drawing.is_active()
}

/// Opens the window and measures what is on screen, or closes the window that is there.
pub(crate) fn toggle(state: &mut AppState, ctx: &egui::Context) {
    if shown(state) {
        state.precision = State::default();
        return;
    }
    start(state, ctx);
}

fn start(state: &mut AppState, ctx: &egui::Context) {
    if let Err(why) = measure_again(state, ctx) {
        let subject = Some(Subject::of(state));
        state.precision = State { open: true, subject, message: Some(why), ..State::default() };
    }
}

/// Measures what is on screen in place of the answer there is, which stays when that cannot
/// begin.
pub(crate) fn measure_again(state: &mut AppState, ctx: &egui::Context) -> Result<(), String> {
    let pieces = pieces(state)?;
    let run = Some(begin(state, pieces, ctx)?);
    state.precision = State { open: true, subject: Some(Subject::of(state)), run, ..State::default() };
    Ok(())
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
        let source = Source::File(ExactInput::File {
            bytes: state.doc.model().snapshot().encode().map_err(|error| error.to_string())?.1,
            configuration: None,
            cuts: Default::default(),
        });
        return Ok(vec![Piece { name: state.doc.shown_name(), count: 1, path: None, source: Ok(source) }]);
    }
    let s = state.assembly.session.as_mut().ok_or("No assembly is open.")?;
    s.doc.finish_loading();
    let table = s.doc.table();
    let mut shown: Vec<(soliddraft_assembly::DefinitionIndex, usize, OccurrencePath)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for row in table.subtree(soliddraft_assembly::OccurrenceIndex::ROOT) {
        let definition = table.definition(row);
        if !table.flags(row).drawn_part() {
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
    let pieces = shown.into_iter().map(|(definition, count, path)| {
        let of = s.doc.store().get(definition);
        let source = match of.kind {
            soliddraft_document::DocKind::Mesh => {
                Err("It is a mesh, which has no exact shape to measure. Convert it to a solid first.".into())
            }
            _ => s.doc.exact_file(definition).map(Source::File),
        };
        Piece { name: of.label.clone(), count, path: Some(path), source }
    });
    Ok(pieces.collect())
}

/// Builds a part of an assembly as the assembly shows it, and measures it: on a thread of the
/// desktop's, or on the browser's kernel worker.
pub(crate) fn measure_input(
    kernel: &std::sync::Arc<dyn soliddraft_kernel_api::Kernel>,
    input: &ExactInput,
    stop: &Interrupt,
) -> Result<PartReport, String> {
    let part = stop.run(|| input.build(&KernelSource::new(kernel.clone())))?;
    let part = part.lock().map_err(|_| STOPPED.to_owned())?;
    measure::part(&part, stop)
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
                Ok(Source::Model(doc)) => measure::part(doc, &stop),
                Ok(Source::File(input)) => measure_input(&kernel, input, &stop),
                Err(why) => Err(why.clone()),
            };
            let steps = wants_steps(&listed, &report);
            // Nobody waits for a run that was cancelled.
            if stop.stopped() || send.send(Answer::Part(report)).is_err() {
                return;
            }
            repaint.request_repaint();
            if steps && let Ok(Source::Model(doc)) = &piece.source {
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
    let waiting = pieces.into_iter().map(|piece| piece.source).collect();
    let worker = crate::kernel_worker::OwnWorker::new(state.doc.kernel().clone())?;
    let browser = Browser { worker, send, waiting, last: Vec::new() };
    let mut run = Run { pieces: named, answers, on_steps: false, browser };
    run.browser.next(ctx)?;
    Ok(run)
}

#[cfg(target_arch = "wasm32")]
impl Browser {
    /// Sends the next part, if one waits.
    fn next(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(source) = self.waiting.pop_front() else { return Ok(()) };
        let send = self.send.clone();
        let input = source.and_then(|Source::File(input)| match input {
            ExactInput::File { bytes, configuration, cuts } => Ok((bytes, configuration, cuts)),
            // Only a file is asked for.
            ExactInput::Built(_) => Err(STOPPED.to_owned()),
        });
        let (bytes, configuration, cuts) = match input {
            Ok(input) => input,
            Err(why) => {
                let _ = send.send(Answer::Part(Err(why)));
                return Ok(());
            }
        };
        let job = crate::kernel_worker::Job::Precision { configuration, cuts: cuts.to_vec() };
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
                        if steps {
                            state.steps = Some(Err(why));
                        } else {
                            // Some of the parts are no answer for all of them.
                            state.measured.clear();
                            state.message = Some(why);
                        }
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::document::{Command, Document, ExtrudeParams, ProfileKind};
    use glam::DVec3;
    use soliddraft_assembly::{
        AssemblyDocument, CutKind, CutScope, CutStart, LastHole, NewCut, OpenOptions, Placement,
    };
    use std::sync::Arc;

    const PLATE_MM3: f64 = 16_000.0;

    /// Two plates 40 x 40 x 10 mm, each its own file in `dir`, the first with a hole the assembly
    /// drills in it, saved.
    fn drilled(dir: &std::path::Path, options: OpenOptions) -> AssemblyDocument {
        let root = dir.join("rig.dwasm");
        let mut doc = AssemblyDocument::new_with("Rig", options);
        doc.save(Some(&root)).unwrap();
        let ids = ["plate", "cover"].map(|name| {
            let mut part = Document::new(name, crate::startup::kernel());
            let profile = ProfileKind::Rectangle { width: 40.0, height: 40.0 };
            let params = ExtrudeParams { profile, depth: 10.0, ..Default::default() };
            part.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
            let file = dir.join(format!("{name}.dwprt"));
            std::fs::write(&file, part.model().to_bytes().unwrap()).unwrap();
            let of = soliddraft_document::identify_file(&file).unwrap();
            let mut reference = soliddraft_document::DocRef::new(of.id, of.kind, "", of.revision);
            reference.set_path(&root, &file);
            let at = if name == "plate" { 0.0 } else { 100.0 };
            doc.insert(reference, Placement::translation(DVec3::new(at, 0.0, 0.0))).unwrap()
        });
        doc.finish_loading();
        let start = CutStart {
            path: ids[0].into(),
            point: [5.0, 5.0, 10.0],
            normal: [0.0, 0.0, 1.0],
            x_dir: [1.0, 0.0, 0.0],
            face: None,
        };
        let kind = CutKind::HoleSeries {
            size: "M6".into(),
            fit: soliddraft_model::hole_wizard::HoleFit::Normal,
            last: LastHole::Tapped,
            class: None,
            depth: None,
        };
        let cut = NewCut { name: None, start, kind, parts: vec![ids[0].into()] };
        doc.add_cut(cut, CutScope::AllConfigurations).unwrap();
        doc.save(None).unwrap();
        doc
    }

    #[test]
    fn a_part_is_measured_with_the_holes_the_assembly_makes_and_one_that_is_gone_is_named() {
        let dir = std::env::temp_dir().join(format!("soliddraft-precision-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(crate::startup::new_document());
        let kernel = state.doc.kernel().clone();
        let options = |revisions| OpenOptions {
            display: Some(Arc::new(KernelSource::new(kernel.clone()))),
            revisions,
            ..OpenOptions::default()
        };
        let mut doc = drilled(&dir, options(Some(state.revisions.clone())));
        let whole = doc
            .mass_report(&KernelSource::new(kernel.clone()), &|k, b| k.mass_properties(b).map_err(|e| e.to_string()));
        assert!(whole.volume_mm3 < 2.0 * PLATE_MM3 - 100.0, "the hole is drilled: {}", whole.volume_mm3);
        let show = |state: &mut AppState, mut doc: AssemblyDocument| {
            let scene = soliddraft_assembly::Scene::new(&mut doc);
            crate::assembly::replace(state, doc, scene);
        };
        show(&mut state, doc);

        let volume = |report: &PartReport| report.size().unwrap().volume.without_mark();
        let pieces = pieces(&mut state).unwrap();
        assert_eq!(pieces.len(), 2);
        let mut found = 0.0;
        for piece in &pieces {
            let Ok(Source::File(input)) = &piece.source else { panic!("{} has a file", piece.name) };
            let here = measure_input(&kernel, input, &Interrupt::new()).unwrap();
            found += volume(&here);
            // The browser's worker is sent the same.
            let ExactInput::File { bytes, configuration, cuts } = input else { panic!("a file") };
            let job =
                crate::kernel_worker::Job::Precision { configuration: configuration.clone(), cuts: cuts.to_vec() };
            let job = serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
            let answer = crate::kernel_worker::Host::new(kernel.clone()).run(bytes, &job).unwrap();
            let there: PartReport = serde_json::from_value(answer).unwrap();
            assert_eq!(volume(&there), volume(&here));
        }
        assert!((found - whole.volume_mm3).abs() < 1e-6, "{found} against {}", whole.volume_mm3);

        // A window left over from a part is not on screen, so the button measures the assembly.
        let ctx = egui::Context::default();
        let part = Subject::Part { document: state.doc.instance(), revision: 0, edits: 0 };
        state.precision = State { open: true, subject: Some(part), ..State::default() };
        assert!(!shown(&state));
        toggle(&mut state, &ctx);
        assert!(shown(&state) && state.precision.running());
        toggle(&mut state, &ctx);
        assert!(!state.precision.open);

        // Opened elsewhere with one file gone, the other part is measured still.
        std::fs::remove_file(dir.join("cover.dwprt")).unwrap();
        let doc = AssemblyDocument::open(dir.join("rig.dwasm"), options(None)).unwrap();
        show(&mut state, doc);
        toggle(&mut state, &ctx);
        while state.precision.running() {
            poll(&mut state.precision, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let said = state.precision.headline().unwrap();
        assert_eq!(said, "1 of 2 parts is exact. 1 part could not be measured.");
        let (size, left_out) = state.precision.size().unwrap().unwrap();
        assert!((size.volume - (whole.volume_mm3 - PLATE_MM3)).abs() < 1e-6 && left_out == 1, "{size:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
