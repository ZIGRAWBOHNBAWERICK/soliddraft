//! Drag previews: while the user drags a feature's dimension, intermediate results come
//! from a worker off the interface thread, and the exact result of the final value is
//! applied as one command, so one drag is one undo step.
//!
//! The worker holds a fork of the part, which shares the part's feature builds on the
//! same kernel. For each value it edits the dragged feature in the fork and lets the
//! model rebuild from that feature down, so an intermediate result is the whole part as the edit would leave it. It
//! answers only the newest value it has been asked for, so a fast drag gets results at
//! the worker's pace and none for values the drag has already passed. Results arrive as
//! display meshes without picks: preview state stays in the feature controls and tree, never saved, exported,
//! measured or used for a reference. Those all read the document, which a drag leaves
//! alone until its final value is applied.
//!
//! A drag's [`Setup`] is the document revision, the selection, the feature and the
//! dimension. When any of them changes the drag is obsolete: its results and errors are
//! dropped and nothing is applied. Within one drag, a result older than the one shown is
//! dropped, and an error is shown only for the newest value; an error for a value the
//! drag has passed is dropped.
//!
//! The meshes of values already built are kept for the rest of the drag, starting with
//! the document's own mesh at the starting value, so dragging back over them shows them
//! at once without asking the worker.

use crate::document::{
    CandidateDisplay, Command, DisplayMesh, Document, EndKind, FeatureId, FeatureKind, FeatureStatus, ReadyDisplay,
    Selection, ViewToken, construction_view, fmt_mm, ready_display, ready_fallback, ready_preview,
};
#[cfg(not(target_arch = "wasm32"))]
use soliddraft_kernel_api::Interrupt;
use soliddraft_kernel_api::{ProofWork, TessellationParams};
use soliddraft_model as model;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc,
};

/// A feature dimension a drag can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    /// A boss's depth, or a blind cut's.
    Depth,
    Radius,
    Distance,
}

impl Dimension {
    /// The dimension a feature offers for dragging, if it has one.
    pub fn of(kind: &FeatureKind) -> Option<Dimension> {
        match kind {
            FeatureKind::Extrude(p) if p.end == EndKind::Blind => Some(Dimension::Depth),
            FeatureKind::Cut(p) if !p.through_all && p.up_to.is_none() => Some(Dimension::Depth),
            FeatureKind::Fillet(_) => Some(Dimension::Radius),
            FeatureKind::Chamfer(_) => Some(Dimension::Distance),
            FeatureKind::Combine { .. }
            | FeatureKind::Extrude(_)
            | FeatureKind::Cut(_)
            | FeatureKind::ReferencePlane(_)
            | FeatureKind::Parting(_)
            | FeatureKind::Plastic(_)
            | FeatureKind::Sketch(_)
            | FeatureKind::Hole(_)
            | FeatureKind::Thread(_)
            | FeatureKind::Pattern(_)
            | FeatureKind::Mirror(_)
            | FeatureKind::Slot(_)
            | FeatureKind::BaseFlange(_)
            | FeatureKind::EdgeFlange(_)
            | FeatureKind::Draft(_)
            | FeatureKind::DirectFace(_)
            | FeatureKind::Shell(_)
            | FeatureKind::Offset(_)
            | FeatureKind::Shape(_)
            | FeatureKind::Thicken(_)
            | FeatureKind::Wrap(_)
            | FeatureKind::Scan(_)
            | FeatureKind::ImportStep(_)
            | FeatureKind::Lattice(_)
            | FeatureKind::Gyroid(_)
            | FeatureKind::Form(_)
            | FeatureKind::Revolve(_)
            | FeatureKind::Loft(_)
            | FeatureKind::Sweep(_) => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Dimension::Depth => "Depth",
            Dimension::Radius => "Radius",
            Dimension::Distance => "Distance",
        }
    }

    /// The dimension's value in `kind`, when `kind` has it.
    pub fn get(self, kind: &FeatureKind) -> Option<f64> {
        match (self, kind) {
            (Dimension::Depth, FeatureKind::Extrude(p)) => Some(p.depth),
            (Dimension::Depth, FeatureKind::Cut(p)) if !p.through_all => Some(p.depth),
            (Dimension::Radius, FeatureKind::Fillet(p)) => Some(p.radius),
            (Dimension::Distance, FeatureKind::Chamfer(p)) => Some(p.distance),
            _ => None,
        }
    }

    /// `kind` with the dimension set to `value`.
    pub fn with(self, kind: &FeatureKind, value: f64) -> FeatureKind {
        let mut kind = kind.clone();
        match (self, &mut kind) {
            (Dimension::Depth, FeatureKind::Extrude(p)) => p.depth = value,
            (Dimension::Depth, FeatureKind::Cut(p)) => p.depth = value,
            (Dimension::Radius, FeatureKind::Fillet(p)) => p.radius = value,
            (Dimension::Distance, FeatureKind::Chamfer(p)) => p.distance = value,
            _ => {}
        }
        kind
    }
}

/// The command that edits feature `id` to `kind`.
pub fn edit_command(id: FeatureId, kind: FeatureKind) -> Option<Command> {
    Some(match kind {
        FeatureKind::Extrude(params) => Command::EditExtrude { id, params },
        FeatureKind::Cut(params) => Command::EditCut { id, params },
        FeatureKind::Fillet(params) => Command::EditFillet { id, params },
        FeatureKind::Chamfer(params) => Command::EditChamfer { id, params },
        kind @ (FeatureKind::Parting(_)
        | FeatureKind::Plastic(_)
        | FeatureKind::Hole(_)
        | FeatureKind::Thread(_)
        | FeatureKind::Pattern(_)
        | FeatureKind::Mirror(_)
        | FeatureKind::Slot(_)
        | FeatureKind::BaseFlange(_)
        | FeatureKind::EdgeFlange(_)
        | FeatureKind::Draft(_)
        | FeatureKind::DirectFace(_)
        | FeatureKind::Shell(_)
        | FeatureKind::Offset(_)
        | FeatureKind::Shape(_)
        | FeatureKind::Thicken(_)
        | FeatureKind::Wrap(_)
        | FeatureKind::Revolve(_)
        | FeatureKind::Loft(_)
        | FeatureKind::Form(_)
        | FeatureKind::Sweep(_)) => Command::EditFeature { id, kind },
        FeatureKind::Combine { .. }
        | FeatureKind::ReferencePlane(_)
        | FeatureKind::Sketch(_)
        | FeatureKind::Scan(_)
        | FeatureKind::ImportStep(_)
        | FeatureKind::Lattice(_)
        | FeatureKind::Gyroid(_) => {
            return None;
        }
    })
}

/// What a drag's results depend on. Any change makes them obsolete.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setup {
    document: soliddraft_document::DocumentId,
    basis: Option<soliddraft_kernel_api::BodyId>,
    pub revision: u64,
    pub selection: Option<Selection>,
    pub feature: FeatureId,
    pub dimension: Dimension,
}

impl Setup {
    /// The setup of a drag of `dimension` on `feature` in `doc` as it is now.
    pub fn of(doc: &Document, feature: FeatureId, dimension: Dimension) -> Setup {
        Setup {
            document: doc.model().id(),
            basis: doc.display_body(),
            revision: doc.revision(),
            selection: doc.selection,
            feature,
            dimension,
        }
    }
}

/// One displayed value. Its geometry is not a saved or exportable body.
#[derive(Clone, Debug)]
pub struct Intermediate {
    pub value: f64,
    pub mesh: Arc<DisplayMesh>,
    pub proved: bool,
    candidate: Option<CandidateDisplay>,
}

#[derive(Clone, Debug)]
pub enum Shown {
    Waiting,
    Result(Intermediate),
    Failed { value: f64, message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Finish {
    Applied { value: f64 },
    Pending { value: f64 },
    Failed { value: f64, message: String },
    Refused { value: f64, message: String },
    Unchanged,
    Obsolete,
}

const CACHED: usize = 16;

#[derive(Clone)]
struct Cached {
    shown: Intermediate,
    proof: Option<ProvedBuild>,
}

/// The existing drag lifecycle owns the document's worker until commit/cancel.
pub struct DragPreview {
    setup: Setup,
    base: FeatureKind,
    source: Arc<model::Document>,
    start: f64,
    value: f64,
    latest: u64,
    shown_request: u64,
    proof_request: u64,
    shown: Shown,
    proof: Option<Result<ProvedBuild, String>>,
    notice: Option<String>,
    cache: Vec<Cached>,
    worker: Worker,
}

impl DragPreview {
    pub fn start(doc: &mut Document, feature: FeatureId, dimension: Dimension) -> Result<Self, String> {
        let item = doc.feature(feature).ok_or("no such feature")?;
        let start = dimension.get(&item.kind).ok_or_else(|| format!("{} has no {}", item.name, dimension.label()))?;
        if item.status == FeatureStatus::Inactive {
            return Err(format!("{} is not built; unsuppress it or move the rollback bar below it", item.name));
        }
        let base = item.kind.clone();
        let setup = Setup::of(doc, feature, dimension);
        let mut cache = Vec::new();
        if !doc.proof_pending()
            && item.status == FeatureStatus::Ok
            && let Some(mesh) = doc.display_body().and_then(|body| doc.meshes.get(&body))
        {
            cache.push(Cached {
                shown: Intermediate { value: start, mesh: mesh.clone(), proved: true, candidate: None },
                proof: None,
            });
        }
        let worker = doc.take_worker()?;
        let source = Arc::new(doc.model().fork());
        Ok(Self {
            setup,
            base,
            source,
            start,
            value: start,
            latest: 0,
            shown_request: 0,
            proof_request: 0,
            shown: Shown::Waiting,
            proof: None,
            notice: None,
            cache,
            worker,
        })
    }

    pub fn setup(&self) -> Setup {
        self.setup
    }
    pub fn feature(&self) -> FeatureId {
        self.setup.feature
    }
    pub fn dimension(&self) -> Dimension {
        self.setup.dimension
    }
    pub fn value(&self) -> f64 {
        self.value
    }
    pub fn start_value(&self) -> f64 {
        self.start
    }
    pub fn shown(&self) -> &Shown {
        &self.shown
    }
    pub fn mesh(&self) -> Option<Arc<DisplayMesh>> {
        match &self.shown {
            Shown::Result(value) => Some(value.mesh.clone()),
            Shown::Waiting | Shown::Failed { .. } => None,
        }
    }
    pub fn pending(&self) -> bool {
        self.proof_request < self.latest
    }
    pub fn current_request(&self) -> Option<u64> {
        (self.latest != 0).then_some(self.latest)
    }
    pub fn displayed_request(&self) -> Option<u64> {
        matches!(self.shown, Shown::Result(_)).then_some(self.shown_request)
    }
    pub fn proved_request(&self) -> Option<u64> {
        let proved = match &self.proof {
            Some(Ok(proof)) => proof.failure.is_none() && !proof.model.is_dirty(),
            _ => matches!(&self.shown, Shown::Result(shown) if shown.proved),
        };
        (proved && self.proof_request == self.latest).then_some(self.latest)
    }
    pub fn is_current(&self, doc: &Document) -> bool {
        Setup::of(doc, self.setup.feature, self.setup.dimension) == self.setup
    }
    fn token(&self) -> ViewToken {
        ViewToken { revision: self.setup.revision, request: self.latest, transient: true }
    }

    pub fn request(&mut self, value: f64, doc: &mut Document) {
        if !value.is_finite() || value == self.value {
            return;
        }
        doc.discard_provisional(self.token());
        self.value = value;
        self.latest = self.worker.invalidate();
        self.proof = None;
        self.notice = None;
        if let Some(hit) = self.cache.iter().find(|entry| entry.shown.value == value) {
            self.shown = Shown::Result(hit.shown.clone());
            self.shown_request = self.latest;
            self.proof_request = self.latest;
            self.proof = hit.proof.clone().map(Ok);
            if let Some(candidate) = &hit.shown.candidate {
                doc.show_provisional(self.token(), candidate.clone());
            }
            return;
        }
        self.shown = Shown::Waiting;
        let edit = ScalarDraft { feature: model::FeatureId(self.feature() as u32), dimension: self.dimension(), value };
        let result = self.worker.enqueue(self.latest, doc.build_job(self.source.clone(), Some(edit)));
        if let Err(message) = result {
            self.shown = Shown::Failed { value, message: message.clone() };
            self.proof = Some(Err(message));
            self.proof_request = self.latest;
        }
    }

    pub fn poll(&mut self, doc: &mut Document) -> bool {
        let mut changed = false;
        for answer in self.worker.answers() {
            if answer.request != self.latest {
                doc.hold_proof_answer(answer);
                continue;
            }
            // The early display runs beside the exact proof and may answer after it.
            if self.proof_request == answer.request && matches!(answer.kind, AnswerKind::Construction(_)) {
                continue;
            }
            match answer.kind {
                AnswerKind::Construction(Ok(candidate))
                    if self.shown_request == answer.request
                        && matches!(&self.shown, Shown::Result(Intermediate { candidate: Some(shown), .. }) if !candidate.replaces(shown)) =>
                    {}
                AnswerKind::Construction(Ok(candidate)) => {
                    self.shown = Shown::Result(Intermediate {
                        value: self.value,
                        mesh: candidate.mesh(),
                        proved: false,
                        candidate: Some(candidate.clone()),
                    });
                    self.shown_request = answer.request;
                    doc.show_provisional(self.token(), candidate);
                    changed = true;
                }
                AnswerKind::Construction(Err(message)) => self.notice = Some(message),
                AnswerKind::Proved(result) => {
                    self.proof_request = answer.request;
                    match &result {
                        Ok(proof) if proof.failure.is_none() => {
                            if let Some(display) = &proof.display {
                                let candidate = CandidateDisplay::Proved(display.clone());
                                let shown = Intermediate {
                                    value: self.value,
                                    mesh: candidate.mesh(),
                                    proved: true,
                                    candidate: Some(candidate.clone()),
                                };
                                self.shown = Shown::Result(shown.clone());
                                self.shown_request = self.latest;
                                if self.cache.len() == CACHED {
                                    self.cache.remove(0);
                                }
                                self.cache.push(Cached { shown, proof: Some(proof.clone()) });
                                doc.show_provisional(self.token(), candidate);
                            }
                            self.notice = proof.display_error.clone();
                        }
                        Ok(proof) => {
                            self.shown = Shown::Failed {
                                value: self.value,
                                message: proof.failure.clone().expect("matched failed proof"),
                            };
                            doc.discard_provisional(self.token());
                        }
                        Err(message) => {
                            self.shown = Shown::Failed { value: self.value, message: message.clone() };
                            doc.discard_provisional(self.token());
                        }
                    }
                    self.proof = Some(result);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Rendering evidence for the current completed drag answer, never model proof.
    pub fn display_bound(&self) -> Option<soliddraft_kernel_api::DisplayBound> {
        self.proved_request()?;
        let proof = self.proof.as_ref()?.as_ref().ok()?;
        if proof.failure.is_some() {
            return None;
        }
        proof.display.as_ref()?;
        proof.model.kernel().display_bound(proof.model.body()?).ok().flatten()
    }

    pub fn label(&self) -> (String, bool) {
        if let Shown::Failed { value, message } = &self.shown {
            return (format!("Edit failed · {} {} mm: {message}", self.dimension().label(), fmt_mm(*value)), true);
        }
        let phase = if self.pending() { "Working" } else { "Preview" };
        let mut label = format!("{phase} · {} {} mm", self.dimension().label(), fmt_mm(self.value));
        if let Some(notice) = &self.notice {
            label.push_str(&format!(" · {notice}"));
        }
        (label, false)
    }

    pub fn cancel(self, doc: &mut Document) {
        if self.setup.document != doc.model().id()
            || self.setup.revision != doc.revision()
            || self.setup.basis != doc.display_body()
        {
            return;
        }
        doc.discard_provisional(self.token());
        doc.return_worker(self.worker);
    }

    pub fn finish(self, doc: &mut Document) -> Finish {
        if !self.is_current(doc) {
            self.cancel(doc);
            return Finish::Obsolete;
        }
        let value = self.value;
        if value == self.start {
            self.cancel(doc);
            return Finish::Unchanged;
        }
        let Some(command) = edit_command(self.feature(), self.dimension().with(&self.base, value)) else {
            self.cancel(doc);
            return Finish::Unchanged;
        };
        let feature = self.feature();
        let token = self.token();
        let candidate = if self.proof.is_none() {
            match &self.shown {
                Shown::Result(value) => value.candidate.clone(),
                _ => None,
            }
        } else {
            None
        };
        let prepared = PreparedBuild { worker: self.worker, request: self.latest, completed: self.proof, candidate };
        doc.discard_provisional(token);
        drop(self.cache);
        drop(self.shown);
        match doc.apply_prepared(command, prepared) {
            Err(message) => Finish::Refused { value, message },
            Ok(false) => Finish::Pending { value },
            Ok(true) => match doc.feature(feature).map(|feature| &feature.status) {
                Some(FeatureStatus::Error(message)) => Finish::Failed { value, message: message.clone() },
                _ => match doc.display_failure() {
                    Some(message) => Finish::Failed { value, message: message.to_owned() },
                    None => Finish::Applied { value },
                },
            },
        }
    }
}

#[derive(Clone)]
pub(crate) struct ProvedBuild {
    pub model: Arc<model::Document>,
    pub display: Option<Arc<ReadyDisplay>>,
    /// False when `display` is the part's preview, kept because its checked display
    /// failed.
    pub checked: bool,
    pub failure: Option<String>,
    pub display_error: Option<String>,
}

pub(crate) struct PreparedBuild {
    pub worker: Worker,
    pub request: u64,
    pub completed: Option<Result<ProvedBuild, String>>,
    pub candidate: Option<CandidateDisplay>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScalarDraft {
    pub feature: model::FeatureId,
    pub dimension: Dimension,
    pub value: f64,
}

pub(crate) struct Job {
    pub source: Arc<model::Document>,
    pub edit: Option<ScalarDraft>,
    pub baseline: Option<Arc<model::Document>>,
    pub params: TessellationParams,
    pub level: soliddraft_tessellation::Level,
    pub curved_surfaces: Option<crate::graphics::CurvedSurfaces>,
    /// The GPU preview of the thread that asked, which the proof meshes its preview on.
    pub gpu: Option<Arc<crate::viewport::gpu_preview::Gpu>>,
}

pub(crate) enum AnswerKind {
    Construction(Result<CandidateDisplay, String>),
    Proved(Result<ProvedBuild, String>),
}

pub(crate) struct Answer {
    pub request: u64,
    pub kind: AnswerKind,
}

struct Queued {
    request: u64,
    job: Job,
}

struct ProofTask {
    request: u64,
    model: model::Document,
    level: soliddraft_tessellation::Level,
    curved_surfaces: Option<crate::graphics::CurvedSurfaces>,
    allowance: Box<dyn ProofWork>,
    gpu: Option<Arc<crate::viewport::gpu_preview::Gpu>>,
}

/// An early display of one request, built beside that request's exact proof.
// The browser shows its kernel worker's proved part and has no early construction display.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct ConstructionTask {
    request: u64,
    baseline: Arc<model::Document>,
    edits: Vec<soliddraft_kernel_api::ScalarEdit>,
    params: TessellationParams,
    model: model::Document,
}

/// Sends answers and wakes the interface, which draws no frames while it only waits.
#[derive(Clone)]
struct Answered {
    sender: mpsc::Sender<Answer>,
    repaint: Option<egui::Context>,
}

impl Answered {
    fn send(&self, answer: Answer) -> Result<(), ()> {
        self.sender.send(answer).map_err(|_| ())?;
        if let Some(ctx) = &self.repaint {
            ctx.request_repaint();
        }
        Ok(())
    }
}

/// Applies a request's edit and reserves its exact proof. Neither builds anything,
/// so the proof starts without waiting for the early display.
fn prepare(queued: Queued) -> Result<(ProofTask, Option<ConstructionTask>), Answer> {
    let Queued { request, job: Job { source, edit, baseline, params, level, curved_surfaces, gpu } } = queued;
    let refused = |message: String| Answer { request, kind: AnswerKind::Proved(Err(message)) };
    let mut model = Arc::try_unwrap(source).unwrap_or_else(|source| source.fork());
    if let Some(edit) = edit {
        crate::document::scalar_draft_command(&model, edit)
            .and_then(|command| {
                model.execute_deferred(command).map(|_| ()).map_err(|e| crate::document::refused(&model, e))
            })
            .map_err(refused)?;
    }
    // No operation budget is active on the worker, so this is the same per-build
    // allowance that a construction request reserves for its proof.
    let allowance = model.kernel().reserve_proof_work().map_err(|error| refused(error.to_string()))?;
    let construction = baseline.and_then(|baseline| {
        let edits = crate::document::scalar_edits(&baseline, &model).filter(|edits| !edits.is_empty())?;
        if baseline.live_bodies().len() != 1 {
            return None;
        }
        baseline.body()?;
        Some(ConstructionTask { request, baseline, edits, params, model: model.fork() })
    });
    Ok((ProofTask { request, model, level, curved_surfaces, allowance, gpu }, construction))
}

// The browser shows its kernel worker's proved part and has no early construction display.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn construct(task: ConstructionTask, answered: &Answered) -> Result<(), ()> {
    let ConstructionTask { request, baseline, edits, params, model } = task;
    let Some(body) = baseline.body() else {
        return Ok(());
    };
    // The exact proof already holds its own allowance; this request's is dropped unused.
    let candidate = model
        .kernel()
        .construction_edit(body, &edits, &params)
        .and_then(|preview| preview.display)
        .map_err(|error| error.to_string())
        .and_then(|display| construction_view(display, &model))
        .map(|view| CandidateDisplay::Construction(Arc::new(view)));
    answered.send(Answer { request, kind: AnswerKind::Construction(candidate) })
}

/// Applies `edit` to `source`, then rebuilds, proves and meshes it on the calling thread,
/// through the same steps as the desktop's proof worker. The browser's kernel worker runs
/// it, so the page's thread never does.
pub(crate) fn prove_now(
    source: Arc<model::Document>,
    edit: Option<ScalarDraft>,
    level: soliddraft_tessellation::Level,
    curved_surfaces: Option<crate::graphics::CurvedSurfaces>,
    rebuilt: &dyn Fn(&model::Document),
) -> Result<ProvedBuild, String> {
    let job =
        Job { source, edit, baseline: None, params: TessellationParams::default(), level, curved_surfaces, gpu: None };
    let (task, _) = prepare(Queued { request: 1, job }).map_err(|answer| match answer.kind {
        AnswerKind::Proved(Err(error)) => error,
        _ => "The edit could not be prepared.".into(),
    })?;
    Ok(prove(task, &AtomicU64::new(1), &AtomicU64::new(0), None, &|_| {}, rebuilt))
}

/// A feature that shapes the body did not build. A sketch that did not build blocks
/// each active feature that uses it, so it is not a failure of the body itself.
fn model_failure(model: &model::Document) -> Option<String> {
    let mut shaping = model.features().iter().filter(|feature| !matches!(feature.kind, model::FeatureKind::Sketch(_)));
    shaping.find_map(|feature| match model.status(feature.id) {
        Some(model::FeatureStatus::Failed(message)) => Some(format!("{}: {message}", feature.name)),
        Some(status @ (model::FeatureStatus::RepairNeeded(_) | model::FeatureStatus::Blocked(_))) => {
            Some(format!("{}: {status:?}", feature.name))
        }
        _ => None,
    })
}

/// Rebuilds and proves `task`'s part and makes its checked display. `rebuilt` sees the
/// part as soon as it is rebuilt. On a machine with a GPU preview, `early` gets the
/// rebuilt part's GPU preview before the checked display is made.
fn prove(
    task: ProofTask,
    newest: &AtomicU64,
    protected: &AtomicU64,
    previous: Option<&model::Document>,
    early: &dyn Fn(CandidateDisplay),
    rebuilt: &dyn Fn(&model::Document),
) -> ProvedBuild {
    let ProofTask { request, mut model, level, curved_surfaces, allowance, gpu } = task;
    // The proof meshes its preview on the GPU of the thread that asked for it.
    crate::viewport::gpu_preview::with_active(gpu, move || {
        if let Some(previous) = previous {
            model.reuse_builds_from(previous);
        }
        let mut display = None;
        let mut display_error = None;
        let mut failure = None;
        let mut preview = None;
        let result = allowance.run(&mut || {
            model.rebuild();
            failure = model_failure(&model);
            if failure.is_none() && wanted(request, newest, protected) {
                rebuilt(&model);
                match ready_preview(&model, level, curved_surfaces) {
                    Ok(Some(view)) => {
                        let view = Arc::new(view);
                        preview = Some(view.clone());
                        early(CandidateDisplay::Preview(view));
                    }
                    Ok(None) => {}
                    Err(error) => log::warn!("no GPU preview of request {request}: {error}"),
                }
            }
            // A part with a failed feature is shown as well, without that feature.
            if wanted(request, newest, protected) {
                match ready_display(&model, level, curved_surfaces) {
                    Ok(view) => display = view.map(Arc::new),
                    Err(error) => display_error = Some(error),
                }
            }
            Ok(())
        });
        if let Err(error) = result
            && failure.is_none()
        {
            display_error = Some(error.to_string());
        }
        // A built part is always drawn: when its checked display fails, its preview stays,
        // and the reason goes to the log only.
        let mut checked = true;
        if let Some(error) = &display_error {
            let kept = preview.or_else(|| match ready_fallback(&model, level, curved_surfaces) {
                Ok(view) => view.map(Arc::new),
                Err(fallback) => {
                    log::warn!("no preview of request {request} either: {fallback}");
                    None
                }
            });
            if let Some(view) = kept {
                log::warn!("the checked display of request {request} failed; its preview stays: {error}");
                display = Some(view);
                display_error = None;
                checked = false;
            }
        }
        ProvedBuild { model: Arc::new(model), display, checked, failure, display_error }
    })
}

fn wanted(request: u64, newest: &AtomicU64, protected: &AtomicU64) -> bool {
    newest.load(Ordering::Acquire) == request || protected.load(Ordering::Acquire) == request
}

// The browser schedules no proof here: its kernel worker takes each request.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn next_work<T>(pending: &mut Vec<T>, newest: u64, protected: u64, key: impl Fn(&T) -> u64) -> Option<T> {
    pending.retain(|work| {
        let request = key(work);
        request == newest || request == protected
    });
    let index = pending.iter().position(|work| key(work) == newest).or_else(|| (!pending.is_empty()).then_some(0))?;
    Some(pending.swap_remove(index))
}

/// The oldest wanted work. Early displays keep request order, so a committed
/// request's display is ready before a newer transient request replaces it.
// The browser shows its kernel worker's proved part and has no early construction display.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn oldest_work<T>(pending: &mut Vec<T>, newest: u64, protected: u64, key: impl Fn(&T) -> u64) -> Option<T> {
    pending.retain(|work| {
        let request = key(work);
        request == newest || request == protected
    });
    (!pending.is_empty()).then(|| pending.remove(0))
}

/// The requests the desktop's worker threads are building, each with the interrupt that
/// stops it part way. A request nobody wants any more is stopped at once, so it never
/// holds back the requests after it; that is what lets these builds go without a work limit.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
struct Building(Arc<std::sync::Mutex<Vec<(u64, Interrupt)>>>);

#[cfg(not(target_arch = "wasm32"))]
impl Building {
    /// Runs `work` for `request` where [`Self::stop`] reaches it, unless `wanted` says
    /// the request is no longer wanted.
    fn run<T>(&self, request: u64, wanted: impl Fn() -> bool, work: impl FnOnce() -> T) -> Option<T> {
        struct Unlist<'a>(&'a Building, Interrupt);
        impl Drop for Unlist<'_> {
            fn drop(&mut self) {
                self.0.listed().retain(|(_, listed)| *listed != self.1);
            }
        }
        let interrupt = Interrupt::new();
        // Listed before the check, so a stop that comes between the two still finds it.
        self.listed().push((request, interrupt.clone()));
        let _unlist = Unlist(self, interrupt.clone());
        wanted().then(|| interrupt.run(work))
    }

    /// Stops each listed request that `wanted` refuses.
    fn stop(&self, wanted: impl Fn(u64) -> bool) {
        for (request, interrupt) in self.listed().iter() {
            if !wanted(*request) {
                interrupt.stop();
            }
        }
    }

    fn listed(&self) -> std::sync::MutexGuard<'_, Vec<(u64, Interrupt)>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One scheduler, with independent construction and exact jobs. A long proof
/// cannot hold the next edit's construction preview behind it, and a slow
/// construction preview cannot hold its own proof behind it.
pub(crate) struct Worker {
    answers: mpsc::Receiver<Answer>,
    newest: Arc<AtomicU64>,
    protected: Arc<AtomicU64>,
    request: u64,
    #[cfg(not(target_arch = "wasm32"))]
    jobs: mpsc::Sender<Queued>,
    #[cfg(not(target_arch = "wasm32"))]
    building: Building,
    #[cfg(target_arch = "wasm32")]
    answered: Answered,
    /// Requests the browser's kernel worker is building, by request number.
    #[cfg(target_arch = "wasm32")]
    waiting: std::collections::HashMap<u64, Queued>,
    #[cfg(target_arch = "wasm32")]
    built: mpsc::Sender<(u64, Result<(), String>)>,
    /// The kernel worker's answers: its builds were offered to the part's kernel first.
    #[cfg(target_arch = "wasm32")]
    built_answers: mpsc::Receiver<(u64, Result<(), String>)>,
    /// Answered requests whose offered builds are still being read, a few a frame.
    #[cfg(target_arch = "wasm32")]
    reading: Vec<Queued>,
    #[cfg(target_arch = "wasm32")]
    previous: Option<Arc<model::Document>>,
    /// Requests whose rebuilt part the kernel worker handed over before its answer.
    #[cfg(target_arch = "wasm32")]
    early: mpsc::Sender<u64>,
    #[cfg(target_arch = "wasm32")]
    early_built: mpsc::Receiver<u64>,
    /// Requests whose early hand-over is still being read, a few builds a frame.
    #[cfg(target_arch = "wasm32")]
    early_reading: Vec<u64>,
    /// GPU previews the page is meshing for requests not yet proved.
    #[cfg(target_arch = "wasm32")]
    previews: Vec<EarlyPreview>,
}

/// A GPU preview the browser's page is meshing for a request whose rebuilt part the
/// kernel worker handed over ahead of its answer.
#[cfg(target_arch = "wasm32")]
struct EarlyPreview {
    request: u64,
    model: model::Document,
    target: crate::document::PreviewTarget,
    pending: crate::viewport::gpu_preview::Pending,
}

impl Worker {
    /// `repaint` is woken after each answer, so the interface need not poll for one.
    pub(crate) fn new(repaint: Option<egui::Context>) -> Result<Self, String> {
        let (sender, answers) = mpsc::channel();
        let answered = Answered { sender, repaint };
        let newest = Arc::new(AtomicU64::new(0));
        let protected = Arc::new(AtomicU64::new(0));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (jobs, queue) = mpsc::channel::<Queued>();
            let (proofs, proof_queue) = mpsc::channel::<ProofTask>();
            let (constructions, construction_queue) = mpsc::channel::<ConstructionTask>();
            let building = Building::default();
            let proving = building.clone();
            let constructing = building.clone();
            let current = newest.clone();
            let retained = protected.clone();
            let finished = answered.clone();
            let refusals = answered.clone();
            std::thread::Builder::new()
                .name("edit-proof".into())
                .spawn(move || {
                    let mut previous: Option<Arc<model::Document>> = None;
                    let mut pending = Vec::new();
                    loop {
                        if pending.is_empty() {
                            match proof_queue.recv() {
                                Ok(task) => pending.push(task),
                                Err(_) => break,
                            }
                        }
                        pending.extend(proof_queue.try_iter());
                        let Some(task) = next_work(
                            &mut pending,
                            current.load(Ordering::Acquire),
                            retained.load(Ordering::Acquire),
                            |task| task.request,
                        ) else {
                            continue;
                        };
                        let request = task.request;
                        let early = |display| {
                            if wanted(request, &current, &retained) {
                                let _ = finished.send(Answer { request, kind: AnswerKind::Construction(Ok(display)) });
                            }
                        };
                        let Some(result) = proving.run(
                            request,
                            || wanted(request, &current, &retained),
                            || prove(task, &current, &retained, previous.as_deref(), &early, &|_| {}),
                        ) else {
                            continue;
                        };
                        if result.failure.is_none() && !result.model.is_dirty() {
                            previous = Some(result.model.clone());
                        }
                        if wanted(request, &current, &retained)
                            && finished.send(Answer { request, kind: AnswerKind::Proved(Ok(result)) }).is_err()
                        {
                            break;
                        }
                    }
                })
                .map_err(|error| format!("cannot start the edit worker: {error}"))?;
            let current = newest.clone();
            let retained = protected.clone();
            std::thread::Builder::new()
                .name("edit-construction".into())
                .spawn(move || {
                    let mut pending = Vec::new();
                    loop {
                        if pending.is_empty() {
                            match construction_queue.recv() {
                                Ok(task) => pending.push(task),
                                Err(_) => break,
                            }
                        }
                        pending.extend(construction_queue.try_iter());
                        let Some(task) = oldest_work(
                            &mut pending,
                            current.load(Ordering::Acquire),
                            retained.load(Ordering::Acquire),
                            |task| task.request,
                        ) else {
                            continue;
                        };
                        let request = task.request;
                        let live = || wanted(request, &current, &retained);
                        if constructing.run(request, live, || construct(task, &answered)) == Some(Err(())) {
                            break;
                        }
                    }
                })
                .map_err(|error| format!("cannot start edit construction: {error}"))?;
            let current = newest.clone();
            let retained = protected.clone();
            std::thread::Builder::new()
                .name("edit-prepare".into())
                .spawn(move || {
                    for queued in queue {
                        if !wanted(queued.request, &current, &retained) {
                            continue;
                        }
                        match prepare(queued) {
                            Ok((proof, construction)) => {
                                if proofs.send(proof).is_err()
                                    || construction.is_some_and(|task| constructions.send(task).is_err())
                                {
                                    break;
                                }
                            }
                            Err(answer) => {
                                if refusals.send(answer).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                })
                .map_err(|error| format!("cannot start edit preparation: {error}"))?;
            Ok(Self { answers, newest, protected, request: 0, jobs, building })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (built, built_answers) = mpsc::channel();
            let (early, early_built) = mpsc::channel();
            Ok(Self {
                answers,
                newest,
                protected,
                request: 0,
                answered,
                waiting: std::collections::HashMap::new(),
                built,
                built_answers,
                reading: Vec::new(),
                previous: None,
                early,
                early_built,
                early_reading: Vec::new(),
                previews: Vec::new(),
            })
        }
    }

    pub(crate) fn protect(&mut self, request: Option<u64>) {
        self.protected.store(request.unwrap_or(0), Ordering::Release);
        self.drop_unwanted();
    }

    pub(crate) fn activate(&mut self, request: u64) {
        self.newest.store(request, Ordering::Release);
        self.drop_unwanted();
    }

    pub(crate) fn invalidate(&mut self) -> u64 {
        self.request =
            self.request.checked_add(1).filter(|request| *request != u64::MAX).expect("edit request space exhausted");
        self.newest.store(self.request, Ordering::Release);
        self.drop_unwanted();
        self.request
    }

    /// Stops the desktop's builds nobody wants any more, the moment they stop being
    /// wanted. The browser's kernel worker cannot stop part way; see [`Self::stop_unwanted`].
    fn drop_unwanted(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.building.stop(|request| wanted(request, &self.newest, &self.protected));
    }

    /// Stops the builds nobody wants any more, such as a cancelled edit's, instead of
    /// letting them run to the end. The browser replaces its kernel worker to do it.
    pub(crate) fn stop_unwanted(&mut self) {
        self.drop_unwanted();
        #[cfg(target_arch = "wasm32")]
        crate::kernel_worker::abandon_unwanted();
    }

    /// Whether a desktop worker thread is still building a request, wanted or not.
    pub(crate) fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let busy = !self.building.listed().is_empty();
        #[cfg(target_arch = "wasm32")]
        let busy = false;
        busy
    }

    pub(crate) fn enqueue(&mut self, request: u64, job: Job) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.jobs.send(Queued { request, job }).map_err(|_| "the edit worker stopped".into())
        }
        // The browser builds in its kernel worker; the page proves from the builds it hands
        // over, without evaluating geometry on the interface thread.
        #[cfg(target_arch = "wasm32")]
        {
            let (_, part) = job.source.snapshot().encode().map_err(|error| error.to_string())?;
            // With a GPU preview, the worker hands the rebuilt part over first and makes
            // the checked meshes; the page meshes the preview meanwhile.
            let build = crate::kernel_worker::Job::Build {
                edit: job.edit,
                level: job.level,
                curved_surfaces: job.curved_surfaces,
                checked: crate::viewport::gpu_preview::route_active(),
            };
            let kernel = job.source.kernel().clone();
            let ctx = self.answered.repaint.clone().unwrap_or_default();
            let built = self.built.clone();
            let early = self.early.clone();
            let (newest, protected) = (self.newest.clone(), self.protected.clone());
            let live = move || wanted(request, &newest, &protected);
            crate::kernel_worker::submit_with_early(
                part,
                &build,
                kernel,
                &ctx,
                live,
                move |result| {
                    let _ = built.send((request, result.map(|_| ())));
                },
                move || {
                    let _ = early.send(request);
                },
            )?;
            self.waiting.insert(request, Queued { request, job });
            Ok(())
        }
    }

    /// Rebuilds a request's part on the page's kernel from the rebuilt part the kernel
    /// worker handed over early, and starts meshing its GPU preview.
    #[cfg(target_arch = "wasm32")]
    fn start_preview(&mut self, request: u64) {
        let Some(queued) = self.waiting.get(&request) else { return };
        let job = &queued.job;
        let mut model = job.source.fork();
        if let Some(edit) = job.edit {
            let edited = crate::document::scalar_draft_command(&model, edit).and_then(|command| {
                model.execute_deferred(command).map(|_| ()).map_err(|e| crate::document::refused(&model, e))
            });
            if let Err(error) = edited {
                log::warn!("no GPU preview of request {request}: {error}");
                return;
            }
        }
        model.rebuild();
        if model_failure(&model).is_some() {
            return;
        }
        let target = match crate::document::preview_target(&model, job.level, job.curved_surfaces) {
            Ok(Some(target)) => target,
            Ok(None) => return,
            Err(error) => {
                log::warn!("no GPU preview of request {request}: {error}");
                return;
            }
        };
        let kernel = model.kernel().clone();
        if let Some(pending) = crate::viewport::gpu_preview::start(kernel, target.body, target.params) {
            self.previews.push(EarlyPreview { request, model, target, pending });
        }
    }

    /// Sends each GPU preview the page has meshed for a request still wanted and not yet
    /// proved.
    #[cfg(target_arch = "wasm32")]
    fn send_previews(&mut self) {
        let mut waiting = Vec::new();
        for preview in std::mem::take(&mut self.previews) {
            let Some(meshed) = preview.pending.take() else {
                waiting.push(preview);
                continue;
            };
            let EarlyPreview { request, model, target, .. } = preview;
            if let Some(meshing) = meshed
                && wanted(request, &self.newest, &self.protected)
            {
                let view = crate::document::preview_display(&model, target, meshing);
                let candidate = CandidateDisplay::Preview(Arc::new(view));
                let _ = self.answered.send(Answer { request, kind: AnswerKind::Construction(Ok(candidate)) });
            }
        }
        self.previews = waiting;
    }

    /// Proves an answered request on the page's kernel, from the builds and topologies the
    /// kernel worker handed over, and sends its answer.
    #[cfg(target_arch = "wasm32")]
    fn prove_answered(&mut self, queued: Queued) {
        let request = queued.request;
        // The proof's checked display replaces any preview still being meshed.
        self.previews.retain(|preview| preview.request != request);
        match prepare(queued) {
            Ok((proof, _)) => {
                let built = prove(proof, &self.newest, &self.protected, self.previous.as_deref(), &|_| {}, &|_| {});
                if built.failure.is_none() && !built.model.is_dirty() {
                    self.previous = Some(built.model.clone());
                }
                let _ = self.answered.send(Answer { request, kind: AnswerKind::Proved(Ok(built)) });
            }
            Err(answer) => {
                let _ = self.answered.send(answer);
            }
        }
    }

    pub(crate) fn answers(&mut self) -> Vec<Answer> {
        #[cfg(target_arch = "wasm32")]
        {
            let done: Vec<_> = self.built_answers.try_iter().collect();
            for (request, result) in done {
                let Some(queued) = self.waiting.remove(&request) else { continue };
                if !wanted(request, &self.newest, &self.protected) {
                    continue;
                }
                if let Err(error) = result {
                    let _ = self.answered.send(Answer { request, kind: AnswerKind::Proved(Err(error)) });
                    continue;
                }
                self.reading.push(queued);
            }
            for request in self.early_built.try_iter().collect::<Vec<_>>() {
                if self.waiting.contains_key(&request) && wanted(request, &self.newest, &self.protected) {
                    self.early_reading.push(request);
                }
            }
            // The offered builds are read one a frame; the proof and the preview wait until
            // none is unread, so no frame holds the page for all of them.
            let kernel = self.reading.first().map(|queued| queued.job.source.kernel().clone()).or_else(|| {
                self.early_reading
                    .iter()
                    .find_map(|request| self.waiting.get(request))
                    .map(|q| q.job.source.kernel().clone())
            });
            let unread = kernel.map(|kernel| kernel.read_offers(1).unwrap_or(0));
            if unread == Some(0) {
                for request in std::mem::take(&mut self.early_reading) {
                    if wanted(request, &self.newest, &self.protected) {
                        self.start_preview(request);
                    }
                }
                for queued in std::mem::take(&mut self.reading) {
                    let request = queued.request;
                    if wanted(request, &self.newest, &self.protected) {
                        self.prove_answered(queued);
                    }
                }
            } else if unread.is_some()
                && let Some(ctx) = &self.answered.repaint
            {
                ctx.request_repaint();
            }
            self.send_previews();
            // A request replaced before its answer came is not waited for.
            let (newest, protected) = (self.newest.clone(), self.protected.clone());
            self.waiting.retain(|request, _| wanted(*request, &newest, &protected));
            self.previews.retain(|preview| wanted(preview.request, &newest, &protected));
            if !self.previews.is_empty()
                && let Some(ctx) = &self.answered.repaint
            {
                ctx.request_repaint();
            }
        }
        self.answers.try_iter().collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.protected.store(u64::MAX, Ordering::Release);
        self.newest.store(u64::MAX, Ordering::Release);
        self.drop_unwanted();
    }
}
