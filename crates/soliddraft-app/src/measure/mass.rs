//! Requested body properties, computed away from the interface thread: on a worker
//! thread on the desktop, and in the kernel worker in the browser.

use crate::document::{Document, FeatureId};
use soliddraft_document::DocumentId;
use soliddraft_kernel_api::{BodyId, MassEstimate, MassProperties};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc;

/// Properties already computed for `body` of `doc`. Inspection reads them; it never
/// starts a measurement.
pub(crate) fn cached(doc: &Document, body: BodyId) -> Option<MassProperties> {
    doc.kernel().cached_mass_properties(body).or_else(|| measured(doc.instance(), body))
}

/// What follows a volume or a mass that is an estimate, with how far off it may be.
pub(crate) fn estimate_within(estimate: Option<MassEstimate>) -> String {
    estimate.map(|e| format!(" ({})", e.words())).unwrap_or_default()
}

/// What follows any other estimated number.
pub(crate) fn estimate(estimate: Option<MassEstimate>) -> &'static str {
    if estimate.is_some() { " (estimate)" } else { "" }
}

/// Why there are no properties, in the user's words.
pub(crate) fn refusal(error: &str) -> String {
    crate::geometry_message::for_user(error.strip_prefix("unsupported: ").unwrap_or(error))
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

#[cfg(not(target_arch = "wasm32"))]
use super::MASS_WORK_LIMIT;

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
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<Worker>,
}

impl State {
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
                let (result, work) = soliddraft_kernel_catallax::with_request_allowance(MASS_WORK_LIMIT, || {
                    model.kernel().mass_properties(request.body)
                });
                log::debug!("mass properties: {} work units in {} ms", work.used, started.elapsed().as_millis());
                let result = if work.exhausted {
                    Err(format!("mass_properties: numbers.operation-budget: {} work units exhausted", work.limit))
                } else {
                    result.map(|_| None).map_err(|e| e.to_string())
                };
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

    /// Accepts an answer only for the document revision that requested it.
    pub(crate) fn poll(&mut self, doc: &Document) -> Option<String> {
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

    /// Pending or refused properties for this feature, without querying geometry.
    pub(crate) fn message<'a>(&'a self, doc: &Document, feature: FeatureId) -> Option<&'a str> {
        let request = Request::of(doc, feature)?;
        if self.pending.as_ref().is_some_and(|p| p.request == request) {
            return Some("Calculating mass properties...");
        }
        self.failure.as_ref().filter(|(failed, _)| *failed == request).map(|(_, error)| error.as_str())
    }
}

pub(crate) fn show_inertia_enclosure(ui: &mut egui::Ui, enclosure: [[[f64; 2]; 3]; 3]) {
    ui.collapsing("Inertia about centroid (mm⁵ at unit density)", |ui| {
        for (axis, row) in ["X", "Y", "Z"].into_iter().zip(enclosure) {
            ui.monospace(format!("{axis}: {}", row.map(|[lo, hi]| format!("[{lo}, {hi}]")).join("  ")));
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
        state.poll(&doc);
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
            volume,
            area: 1.0,
            centroid: soliddraft_kernel_api::Vec3::new(0.0, 0.0, 0.0),
            inertia: None,
            inertia_enclosure: None,
            estimate: None,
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
        assert!(state.poll(&doc).is_none());
        assert_eq!(measured(doc.instance(), request.body), Some(properties(1.0)));

        // A late answer: the part changed after the request, and its body did not.
        let (sender, answer) = mpsc::channel();
        state.pending = Some(Pending { request, answer });
        doc.apply(Command::Rename { id: feature, name: "Renamed".into() }).unwrap();
        sender.send(Ok(Some(properties(2.0)))).unwrap();
        assert!(state.poll(&doc).is_none());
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
        assert!(state.poll(&doc).is_none());
        assert!(state.pending.is_some());
        sender.send(Err("measure.unsupported-surface".into())).unwrap();
        assert_eq!(state.poll(&doc).as_deref(), Some("measure.unsupported-surface"));
        assert_eq!(state.message(&doc, feature), Some("measure.unsupported-surface"));

        let (sender, answer) = mpsc::channel();
        state.pending = Some(Pending { request, answer });
        state.failure = None;
        doc.apply(Command::Rename { id: feature, name: "Changed".into() }).unwrap();
        sender.send(Err("obsolete refusal".into())).unwrap();
        assert!(state.poll(&doc).is_none());
        assert!(state.pending.is_none());
        assert!(state.message(&doc, feature).is_none());
        assert!(state.failure.is_none());
        assert!(!request.current(&Document::new("Other part", crate::startup::kernel())));
    }
}
