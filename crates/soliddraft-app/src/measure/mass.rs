//! Requested body properties, computed away from the interface thread: on a worker
//! thread on the desktop, and in the kernel worker in the browser.

use crate::document::{Document, FeatureId, ProofState, Selection};
use soliddraft_document::DocumentId;
use soliddraft_kernel_api::{BodyId, BodyKind, MassEstimate, MassProperties};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc;

/// Properties already computed for `body` of `doc`. Inspection reads them; it never
/// starts a measurement.
pub(crate) fn cached(doc: &Document, body: BodyId) -> Option<MassProperties> {
    doc.kernel().cached_mass_properties(body).or_else(|| measured(doc.instance(), body))
}

/// What follows any other estimated number; a volume or a mass says its own.
pub(crate) fn estimate(estimate: Option<MassEstimate>) -> &'static str {
    if estimate.is_some() { " (estimate)" } else { "" }
}

/// Why there are no properties, in the user's words.
pub(crate) fn refusal(error: &str) -> String {
    crate::geometry_message::for_user(error)
}

/// What the Mass props command measures: the selected feature, face or edge's feature, or else
/// the body in hand, which is the part's own when nothing is selected. `None` when the part has
/// no body. What is measured is what the panel then shows as selected.
pub(crate) fn target(doc: &Document) -> Option<(Selection, FeatureId)> {
    let feature = doc.selection.and_then(|selected| doc.selection_feature(selected)).and_then(|id| doc.feature(id));
    if let Some(feature) = feature.filter(|f| !f.is_sketch() && f.body.is_some()) {
        return Some((Selection::Feature(feature.id), feature.id));
    }
    let last = doc.display_index()?;
    Some((Selection::Body, doc.features[last].id))
}

/// How far off the volume and the mass may be, in words: what the panel and the tools say.
pub(crate) fn error_words(properties: &MassProperties) -> String {
    match properties.estimate() {
        None => "none, the shape is exact".into(),
        Some(estimate) => estimate.within().unwrap_or_else(|| "not known".into()),
    }
}

/// A number of the panel, to the hundredth the tools give it to.
fn number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    // No minus before a zero.
    (rounded + 0.0).to_string()
}

/// The rows a panel shows for a measured body, the same for a feature and for a body. None
/// until it was measured. A surface has an area only.
pub(crate) fn rows(doc: &Document, body: BodyId, key: u32) -> Vec<(String, String)> {
    let Some(found) = cached(doc, body) else { return Vec::new() };
    let about = estimate(found.estimate());
    let area = ("Surface area".to_owned(), format!("{} mm²{about}", number(found.area)));
    if doc.kernel().body_kind(body).is_ok_and(|kind| kind == BodyKind::Sheet) {
        return vec![area];
    }
    let mass = match soliddraft_materials::mass::of_body(&found, doc.body_material(key)) {
        Ok(mass) => mass.kg.text(6, "kg"),
        Err(why) => why.to_string(),
    };
    let volume = found.volume;
    let centre = [found.centroid.x, found.centroid.y, found.centroid.z].map(number).join(", ");
    vec![
        ("Volume".to_owned(), format!("{} mm³{}", number(volume.without_mark()), volume.mark())),
        area,
        ("Mass".to_owned(), mass),
        ("Centre of mass".to_owned(), format!("{centre} mm{about}")),
        ("Mass error".to_owned(), error_words(&found)),
    ]
}

/// Why the body shown cannot be measured once nothing more is building, or `None` while
/// a rebuild or the display can still bring an exact body.
fn not_measurable(proof: &ProofState) -> Option<&'static str> {
    let settled = !proof.pending
        && !proof.transient
        && proof.display_ready
        && proof.displayed_edit.is_none()
        && proof.displayed_revision == proof.requested_revision;
    if !settled || proof.current_proved_display() {
        return None;
    }
    Some(if proof.failed {
        "The last change did not build, so the body shown is not its result and is not measured."
    } else if proof.answered_within_bound {
        "The body shown is a preview within a stated bound, so it has no exact mass."
    } else {
        "The body shown is a preview, so its mass is not measured."
    })
}

/// Enough for every feature row of a long tree and a few earlier revisions.
const KEPT: usize = 256;

thread_local! {
    /// Answers the kernel does not keep itself: the browser's kernel worker measures its
    /// own rebuild of the part. Each document has its own kernel, whose body ids another
    /// document's kernel reuses, so an answer is kept under the document instance, a
    /// fresh id for every open part, as well as the body. A body never changes, so an
    /// answer never goes stale.
    static MEASURED: RefCell<VecDeque<(DocumentId, BodyId, MassProperties)>> = const { RefCell::new(VecDeque::new()) };
}

fn measured(document: DocumentId, body: BodyId) -> Option<MassProperties> {
    MEASURED.with_borrow(|measured| {
        measured.iter().find(|(d, b, _)| (*d, *b) == (document, body)).map(|(_, _, properties)| *properties)
    })
}

fn keep(document: DocumentId, body: BodyId, properties: MassProperties) {
    MEASURED.with_borrow_mut(|measured| {
        measured.retain(|(d, b, _)| (*d, *b) != (document, body));
        if measured.len() == KEPT {
            measured.pop_front();
        }
        measured.push_back((document, body, properties));
    });
}

#[derive(Clone, Copy, PartialEq)]
struct Request {
    /// The open document, not the part's saved id: two opens of one file have different
    /// kernels.
    document: DocumentId,
    revision: u64,
    feature: FeatureId,
    body: BodyId,
}

impl Request {
    fn of(doc: &Document, feature: FeatureId) -> Option<Self> {
        doc.proof_state().current_proved_display().then_some(())?;
        Some(Self { document: doc.instance(), revision: doc.revision(), feature, body: doc.feature(feature)?.body? })
    }

    fn current(self, doc: &Document) -> bool {
        Self::of(doc, self.feature) == Some(self)
    }

    #[cfg(target_arch = "wasm32")]
    fn describe(self) -> String {
        format!("doc {:?} rev {} feature {} body {:?}", self.document, self.revision, self.feature, self.body)
    }
}

/// Properties for the cache to keep, or `None` when the kernel keeps them itself.
type Measured = Result<Option<MassProperties>, String>;

struct Pending {
    request: Request,
    answer: mpsc::Receiver<Measured>,
    /// The kernel worker's job number, for its trace.
    #[cfg(target_arch = "wasm32")]
    id: u64,
}

impl Pending {
    /// Notes this request's step in the browser check's trace.
    fn trace(&self, stage: &str, doc: &Document) {
        #[cfg(target_arch = "wasm32")]
        crate::kernel_worker::trace(stage, self.id, format!("asked {} now {}", self.request.describe(), describe(doc)));
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (stage, doc);
    }
}

#[cfg(target_arch = "wasm32")]
fn describe(doc: &Document) -> String {
    format!("doc {:?} rev {} exact {}", doc.instance(), doc.revision(), doc.proof_state().current_proved_display())
}

#[cfg(not(target_arch = "wasm32"))]
type Job = Box<dyn FnOnce() + Send>;

#[cfg(not(target_arch = "wasm32"))]
struct Worker {
    next: std::sync::Arc<std::sync::Mutex<Option<Job>>>,
    wake: mpsc::SyncSender<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Worker {
    fn new() -> Result<Self, String> {
        let next = std::sync::Arc::new(std::sync::Mutex::new(None::<Job>));
        let queued = next.clone();
        let (wake, ready) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("mass-properties".into())
            .spawn(move || {
                while ready.recv().is_ok() {
                    let job = queued.lock().unwrap().take();
                    if let Some(job) = job {
                        job();
                    }
                }
            })
            .map_err(|_| "Could not start the measurement. Try again.")?;
        Ok(Self { next, wake })
    }

    fn submit(&self, job: Job) -> Result<(), String> {
        *self.next.lock().unwrap() = Some(job);
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(())) => Err("The measurement stopped. Try again.".into()),
        }
    }

    fn clear_queue(&self) {
        self.next.lock().unwrap().take();
    }
}

/// One worker and one replaceable queued request per window.
#[derive(Default)]
pub(crate) struct State {
    pending: Option<Pending>,
    failure: Option<(Request, String)>,
    /// Asked for while the part was still building: measured when it is there.
    waiting: Option<(DocumentId, FeatureId)>,
    /// Why this feature of this revision, as it is shown, is not measured at all.
    unmeasurable: Option<(DocumentId, u64, FeatureId, &'static str)>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<Worker>,
}

impl State {
    /// Keeps the worker busy until the returned sender is used or dropped, so a test can look
    /// at the window while a measurement waits, however fast the machine is.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn hold(&mut self) -> Result<mpsc::Sender<()>, String> {
        if self.worker.is_none() {
            self.worker = Some(Worker::new()?);
        }
        let (release, held) = mpsc::channel::<()>();
        let (started, running) = mpsc::channel();
        let worker = self.worker.as_ref().expect("just made");
        worker.submit(Box::new(move || {
            let _ = started.send(());
            let _ = held.recv();
        }))?;
        // A later request replaces a queued job, so this one has to be running first.
        running.recv().map_err(|_| "The measurement stopped. Try again.")?;
        Ok(release)
    }

    /// Measures what `feature` left, now or as soon as the part has been built. What becomes of
    /// it is for [`Self::message`] and [`rows`] to say.
    pub(crate) fn ask(&mut self, doc: &Document, feature: FeatureId, ctx: &egui::Context) -> Result<(), String> {
        (self.waiting, self.unmeasurable) = (None, None);
        let proof = doc.proof_state();
        if proof.current_proved_display() {
            return self.request(doc, feature, ctx);
        }
        match not_measurable(&proof) {
            Some(why) => self.unmeasurable = Some((doc.instance(), doc.revision(), feature, why)),
            None => self.waiting = Some((doc.instance(), feature)),
        }
        Ok(())
    }

    /// Starts a measurement without waiting for it on the interface thread.
    pub(crate) fn request(&mut self, doc: &Document, feature: FeatureId, ctx: &egui::Context) -> Result<(), String> {
        #[cfg(target_arch = "wasm32")]
        if Request::of(doc, feature).is_none() {
            crate::kernel_worker::trace("not sent: no request", 0, format!("feature {feature} {}", describe(doc)));
        }
        let request = Request::of(doc, feature).ok_or("Select a solid feature with measurable properties")?;
        self.failure = None;
        if cached(doc, request.body).is_some() {
            #[cfg(target_arch = "wasm32")]
            crate::kernel_worker::trace("not sent: cached", 0, request.describe());
            self.pending = None;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(worker) = &self.worker {
                worker.clear_queue();
            }
            return Ok(());
        }
        if let Some(pending) = self.pending.as_ref().filter(|pending| pending.request == request) {
            pending.trace("not sent: already pending", doc);
            return Ok(());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The fork retains the immutable body even if the user opens another part.
            let model = doc.model().fork();
            let ctx = ctx.clone();
            let (sender, answer) = mpsc::channel();
            if self.worker.is_none() {
                self.worker = Some(Worker::new()?);
            }
            let submitted = self.worker.as_ref().unwrap().submit(Box::new(move || {
                let started = std::time::Instant::now();
                let result = model.kernel().mass_properties(request.body);
                log::debug!("mass properties in {} ms", started.elapsed().as_millis());
                let result = result.map(|_| None).map_err(|e| e.to_string());
                let _ = sender.send(result);
                ctx.request_repaint();
            }));
            if let Err(error) = submitted {
                self.worker = None;
                return Err(error);
            }
            self.pending = Some(Pending { request, answer });
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (_, part) = doc.model().snapshot().encode().map_err(|error| error.to_string())?;
            let job = crate::kernel_worker::Job::MassProperties {
                feature: soliddraft_model::FeatureId(u32::try_from(feature).map_err(|_| "No such feature")?),
            };
            let (sender, answer) = mpsc::channel();
            // Its builds are the measured part's, wanted whether or not the answer is shown.
            let id = crate::kernel_worker::submit(
                part,
                &job,
                doc.kernel().clone(),
                ctx,
                || true,
                move |result| {
                    // Kept only once `poll` finds the request still current.
                    let _ = sender.send(result.and_then(|value| {
                        serde_json::from_value::<MassProperties>(value).map(Some).map_err(|error| error.to_string())
                    }));
                },
            )?;
            let pending = Pending { request, answer, id };
            pending.trace("enqueued", doc);
            self.pending = Some(pending);
            Ok(())
        }
    }

    /// Starts what waited for the part to be built, and accepts an answer only for the document
    /// revision that requested it.
    pub(crate) fn poll(&mut self, doc: &Document, ctx: &egui::Context) -> Option<String> {
        if let Some((document, feature)) = self.waiting {
            if document != doc.instance() || doc.feature(feature).is_none() {
                self.waiting = None;
            } else if let Err(why) = self.ask(doc, feature, ctx) {
                return Some(why);
            }
        }
        let pending = self.pending.as_ref()?;
        if !pending.request.current(doc) {
            pending.trace("dropped: part changed before the answer", doc);
            self.pending = None;
            self.failure = None;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(worker) = &self.worker {
                worker.clear_queue();
            }
            return None;
        }
        let result = match pending.answer.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("The measurement stopped. Try again.".into()),
        };
        let request = pending.request;
        pending.trace(if result.is_ok() { "accepted" } else { "accepted failure" }, doc);
        self.pending = None;
        if !request.current(doc) {
            return None;
        }
        match result {
            Ok(properties) => {
                if let Some(properties) = properties {
                    keep(request.document, request.body, properties);
                }
                None
            }
            Err(error) => {
                self.failure = Some((request, error.clone()));
                Some(error)
            }
        }
    }

    /// True while a measurement runs or waits for the part.
    pub(crate) fn working(&self) -> bool {
        self.pending.is_some() || self.waiting.is_some()
    }

    /// Pending or refused properties for this feature, without querying geometry.
    pub(crate) fn message<'a>(&'a self, doc: &Document, feature: FeatureId) -> Option<&'a str> {
        if self.waiting == Some((doc.instance(), feature)) {
            return Some("Waiting for the rebuild to finish...");
        }
        if let Some((document, revision, of, why)) = self.unmeasurable
            && (document, revision, of) == (doc.instance(), doc.revision(), feature)
        {
            return Some(why);
        }
        let request = Request::of(doc, feature)?;
        if self.pending.as_ref().is_some_and(|p| p.request == request) {
            return Some("Calculating mass properties...");
        }
        self.failure.as_ref().filter(|(failed, _)| *failed == request).map(|(_, error)| error.as_str())
    }
}

/// The moments of inertia about the centre of mass, at unit density.
pub(crate) fn show_inertia(ui: &mut egui::Ui, inertia: [[f64; 3]; 3]) {
    crate::look::fold("Inertia about centroid (mm⁵ at unit density)").show(ui, |ui| {
        for (axis, row) in ["X", "Y", "Z"].into_iter().zip(inertia) {
            ui.monospace(format!("{axis}: {}", row.map(|moment| format!("{moment:.6e}")).join("  ")));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Command, ExtrudeParams};

    #[test]
    fn an_unfinished_old_request_does_not_block_the_edited_part() {
        let mut doc = Document::new("Body", crate::startup::kernel());
        let feature =
            doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        let request = Request::of(&doc, feature).unwrap();
        let (_held_sender, answer) = mpsc::channel();
        let mut state = State { pending: Some(Pending { request, answer }), ..Default::default() };
        doc.apply(Command::Rename { id: feature, name: "Changed".into() }).unwrap();
        state.poll(&doc, &egui::Context::default());
        assert!(state.pending.is_none());
        state.request(&doc, feature, &egui::Context::default()).unwrap();
        assert_eq!(state.message(&doc, feature), Some("Calculating mass properties..."));
    }

    #[test]
    fn a_cached_answer_is_available_while_an_old_request_is_unfinished() {
        let mut doc = Document::new("Body", crate::startup::kernel());
        let feature =
            doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        let request = Request::of(&doc, feature).unwrap();
        let (_held_sender, answer) = mpsc::channel();
        let mut state = State { pending: Some(Pending { request, answer }), ..Default::default() };
        doc.apply(Command::Rename { id: feature, name: "Changed".into() }).unwrap();
        doc.mass_properties(feature).unwrap();
        state.request(&doc, feature, &egui::Context::default()).unwrap();
        assert!(state.pending.is_none());
        assert!(state.message(&doc, feature).is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_busy_worker_runs_only_the_latest_queued_request() {
        use std::time::Duration;
        let worker = Worker::new().unwrap();
        let (started, running) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let (finished, answers) = mpsc::channel();
        worker
            .submit(Box::new(move || {
                started.send(()).unwrap();
                held.recv().unwrap();
            }))
            .unwrap();
        running.recv_timeout(Duration::from_secs(5)).unwrap();
        for revision in 0..32 {
            let finished = finished.clone();
            worker
                .submit(Box::new(move || {
                    finished.send(revision).unwrap();
                }))
                .unwrap();
        }
        assert_eq!(answers.try_recv(), Err(mpsc::TryRecvError::Empty));
        release.send(()).unwrap();
        assert_eq!(answers.recv_timeout(Duration::from_secs(5)).unwrap(), 31);
        drop(finished);
        drop(worker);
        assert!(answers.recv_timeout(Duration::from_secs(5)).is_err());
    }

    fn properties(volume: f64) -> MassProperties {
        MassProperties {
            volume: volume.into(),
            area: 1.0,
            centroid: soliddraft_kernel_api::Vec3::new(0.0, 0.0, 0.0),
            inertia: None,
        }
    }

    #[test]
    fn a_kept_answer_belongs_to_one_open_part_even_when_another_reuses_its_body_id() {
        let mut first = Document::new("First", crate::startup::kernel());
        let mut second = Document::new("Second", crate::startup::kernel());
        let a = first
            .apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false })
            .unwrap()
            .unwrap();
        let b = second
            .apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false })
            .unwrap()
            .unwrap();
        let body = Request::of(&first, a).unwrap().body;
        assert_eq!(Request::of(&second, b).unwrap().body, body, "each part's kernel numbers bodies alike");
        keep(first.instance(), body, properties(108_000.0));
        assert_eq!(measured(first.instance(), body), Some(properties(108_000.0)));
        assert_eq!(measured(second.instance(), body), None);
    }

    #[test]
    fn an_answer_is_kept_only_while_its_request_is_current() {
        let mut doc = Document::new("Body", crate::startup::kernel());
        let feature =
            doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        let request = Request::of(&doc, feature).unwrap();
        let (sender, answer) = mpsc::channel();
        let mut state = State { pending: Some(Pending { request, answer }), ..Default::default() };
        sender.send(Ok(Some(properties(1.0)))).unwrap();
        assert!(state.poll(&doc, &egui::Context::default()).is_none());
        assert_eq!(measured(doc.instance(), request.body), Some(properties(1.0)));

        // A late answer: the part changed after the request, and its body did not.
        let (sender, answer) = mpsc::channel();
        state.pending = Some(Pending { request, answer });
        doc.apply(Command::Rename { id: feature, name: "Renamed".into() }).unwrap();
        sender.send(Ok(Some(properties(2.0)))).unwrap();
        assert!(state.poll(&doc, &egui::Context::default()).is_none());
        assert_eq!(measured(doc.instance(), request.body), Some(properties(1.0)), "a late answer is not kept");
    }

    #[test]
    fn pending_and_refused_properties_cannot_follow_another_revision_or_part() {
        let mut doc = Document::new("Body", crate::startup::kernel());
        let feature =
            doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        let request = Request::of(&doc, feature).unwrap();
        let (sender, answer) = mpsc::channel();
        let mut state = State { pending: Some(Pending { request, answer }), ..Default::default() };
        assert_eq!(state.message(&doc, feature), Some("Calculating mass properties..."));
        assert!(state.poll(&doc, &egui::Context::default()).is_none());
        assert!(state.pending.is_some());
        sender.send(Err("measure.unsupported-surface".into())).unwrap();
        assert_eq!(state.poll(&doc, &egui::Context::default()).as_deref(), Some("measure.unsupported-surface"));
        assert_eq!(state.message(&doc, feature), Some("measure.unsupported-surface"));

        let (sender, answer) = mpsc::channel();
        state.pending = Some(Pending { request, answer });
        state.failure = None;
        doc.apply(Command::Rename { id: feature, name: "Changed".into() }).unwrap();
        sender.send(Err("obsolete refusal".into())).unwrap();
        assert!(state.poll(&doc, &egui::Context::default()).is_none());
        assert!(state.pending.is_none());
        assert!(state.message(&doc, feature).is_none());
        assert!(state.failure.is_none());
        assert!(!request.current(&Document::new("Other part", crate::startup::kernel())));
    }
}
