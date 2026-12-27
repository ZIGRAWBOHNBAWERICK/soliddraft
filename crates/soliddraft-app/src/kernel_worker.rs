//! Kernel work the browser runs off its interface thread.
//!
//! The page has one thread, and a long Catallax query on it freezes the camera and every
//! control until it ends. The browser build therefore starts a dedicated Web Worker
//! (`kernel_worker.js`) that loads the page's own WebAssembly module. The worker has its own
//! memory and its own Catallax kernel: it never sees the page's bodies. Each job carries
//! the part's saved bytes, the worker rebuilds them, reusing what it built for the
//! previous job, and answers with plain data.
//!
//! The interface stays the owner of its part. A job's answer is accepted only for the
//! document and revision that asked for it; the caller keeps that check. A newer job of
//! the same kind replaces one that has not started. A worker that fails ends the jobs that
//! wait for it, and the next job starts a new worker, so a failure never takes the part on
//! screen with it. The user reads one of [`UPDATED`], [`STOPPED`] and [`NOT_STARTED`];
//! the reason goes to the browser's console.
//!
//! [`Host`] is the worker's half. It is plain Rust, so native tests run it directly.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::Kernel;
use soliddraft_model as model;
use std::sync::Arc;

/// What the user reads when the worker cannot load the page's module: a page left open
/// over an update finds its build gone.
pub const UPDATED: &str = "SolidDraft was updated. Reload the page.";

/// What the user reads when the worker fails at a job: a panic, a trap or spent memory.
pub const STOPPED: &str = "The operation stopped unexpectedly. Try again.";

/// What the user reads when the page cannot start a worker.
pub const NOT_STARTED: &str = "The operation could not start. Reload the page and try again.";

/// Marks a job's error as the worker's own failure rather than a refusal of the job, so
/// the page shows [`STOPPED`] in its place and logs what follows.
const OWN_FAILURE: &str = "worker failure: ";

/// One request to the kernel worker. The part travels beside it as saved bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "job", rename_all = "snake_case")]
pub enum Job {
    /// Volume, area, centroid and inertia of the body after `feature`.
    MassProperties { feature: model::FeatureId },
    /// The part after an optional dimension edit, rebuilt, proved and meshed as the
    /// desktop's proof worker does it.
    Build {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edit: Option<crate::drag::ScalarDraft>,
        #[serde(default)]
        level: soliddraft_tessellation::Level,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curved_surfaces: Option<crate::graphics::CurvedSurfaces>,
        /// The page shows GPU previews: the worker hands the rebuilt part over as soon as
        /// it is built, so the page can mesh its preview, and then makes the checked
        /// meshes the page shows in its place.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        checked: bool,
    },
    /// Warm the viewport meshes for a display setting while the open document stays usable.
    /// For a page that shows GPU previews, these are the checked meshes.
    Remesh {
        curved_surfaces: Option<crate::graphics::CurvedSurfaces>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        checked: bool,
    },
    /// Measure how precise the part is, as `configuration` of it shows with the `cuts` an
    /// assembly makes in it, in a worker isolated from viewport jobs.
    Precision {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        configuration: Option<soliddraft_document::ConfigurationId>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cuts: Vec<model::Feature>,
    },
    /// Build the part's steps a second way.
    BuildSteps,
    /// Run a script on a copy of the part, or write the part or its last edit as one, and
    /// answer with what that made. The page times the program and replaces the worker when it
    /// is past its time.
    Script { task: crate::script::job::Task, assistant: bool, active_body: u32 },
    /// Build the part file of one part of a STEP assembly. The bytes sent are the part's
    /// own STEP file rather than a saved part.
    StepPart { name: String, part_number: String, colour: Option<[f64; 3]> },
    /// Check a motion of an assembly. The bytes sent are the assembly with the files it is
    /// made of, or none when it is the one the worker has `kept`, and `task` is a
    /// [`soliddraft_assembly::MotionTask`].
    Motion {
        task: serde_json::Value,
        #[serde(default)]
        kept: bool,
    },
    /// Read what was picked to measure in an assembly, or a pair of the open part the kernel
    /// is asked about. The bytes sent are the files of the parts it names.
    Measure { task: crate::measure::job::Task },
    /// Make the part files of one shape of an imported scene. The bytes sent are its mesh, as
    /// `mesh.bin` holds it.
    MeshSolid { parts: soliddraft_assembly::SolidJob },
}

/// The slot of a script.
const SCRIPT: &str = "script";

impl Job {
    /// Jobs of one slot replace each other while they wait.
    pub fn slot(&self) -> &'static str {
        match self {
            Job::MassProperties { .. } => "mass_properties",
            Job::Build { .. } => "build",
            Job::Remesh { .. } => "remesh",
            Job::Precision { .. } => "precision",
            Job::BuildSteps => "build_steps",
            Job::Script { .. } => SCRIPT,
            Job::StepPart { .. } => "step_part",
            Job::MeshSolid { .. } => "mesh_solid",
            Job::Measure { .. } => "measure",
            Job::Motion { .. } => "motion",
        }
    }
}

/// The assembly a motion's worker was sent last. A drag asks at every move of the pointer, and its
/// assembly, with every file it is made of, goes over once.
#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Default)]
struct SentRig(Option<Arc<Vec<u8>>>);

#[cfg(any(test, target_arch = "wasm32"))]
impl SentRig {
    /// What to send for a check of `rig`, and whether the worker has kept it.
    fn next(&mut self, rig: &Arc<Vec<u8>>) -> (Vec<u8>, bool) {
        if self.0.as_ref().is_some_and(|sent| Arc::ptr_eq(sent, rig)) {
            return (Vec::new(), true);
        }
        self.0 = Some(rig.clone());
        (rig.to_vec(), false)
    }
}

/// The worker's kernel and the part it built last.
pub struct Host {
    kernel: Arc<dyn Kernel>,
    part: Option<(Vec<u8>, model::Document)>,
    /// The assembly whose motions it checks.
    rig: Option<soliddraft_assembly::MotionRig>,
    /// The parts it measured last.
    measured: crate::measure::job::Kept,
}

impl Host {
    /// A host keeps every build its kernel makes, for [`Host::take_hand_over`]. A kernel
    /// without hand-over still answers jobs; its answers just carry no builds.
    pub fn new(kernel: Arc<dyn Kernel>) -> Self {
        let _ = kernel.keep_builds();
        Self { kernel, part: None, rig: None, measured: Default::default() }
    }

    /// The builds made since the last call, as bytes the page's kernel can be offered,
    /// so it rebuilds the same part without evaluating it again. Keeps keeping builds.
    pub fn take_hand_over(&mut self) -> Result<Vec<u8>, String> {
        let bytes = self.kernel.hand_over().map_err(|error| error.to_string())?;
        self.kernel.keep_builds().map_err(|error| error.to_string())?;
        Ok(bytes)
    }

    /// Runs `job` against the part saved as `part` and answers with plain data.
    pub fn run(&mut self, part: &[u8], job: &Job) -> Result<serde_json::Value, String> {
        self.run_with(part, job, &|_| {})
    }

    /// [`Host::run`], handing a checked build's part over to `early` as soon as it is
    /// rebuilt, before its checked meshes are made, and what a motion check has found so far.
    pub fn run_with(&mut self, part: &[u8], job: &Job, early: &dyn Fn(Vec<u8>)) -> Result<serde_json::Value, String> {
        let kernel = self.kernel.clone();
        if let Job::StepPart { name, part_number, colour } = job {
            let definition = soliddraft_kernel_api::StepDefinition {
                name: name.clone(),
                part_number: part_number.clone(),
                content: soliddraft_kernel_api::StepContent::Part { step: part.to_vec(), colour: *colour },
            };
            let built = soliddraft_assembly::build_part(&kernel, &definition);
            // The page only places the file, so it is offered none of the builds.
            let _ = self.take_hand_over();
            let built = built?;
            return Ok(
                serde_json::json!({ "bytes": built.bytes, "whole": built.whole, "drawn": built.drawn, "exact": built.exact, "solid": built.solid }),
            );
        }
        if let Job::MeshSolid { parts } = job {
            let (mesh, _) = soliddraft_assembly::DisplayMesh::decode(part).map_err(|error| error.to_string())?;
            let made = soliddraft_assembly::solids_from_mesh(&kernel, &mesh, parts);
            // The page only places the files, as with a STEP assembly's parts.
            let _ = self.take_hand_over();
            return serde_json::to_value(made?).map_err(|error| error.to_string());
        }
        if let Job::Motion { task, kept } = job {
            let task = serde_json::from_value(task.clone()).map_err(|error| error.to_string())?;
            let part = (!kept).then_some(part);
            let tell = |found: soliddraft_assembly::MotionAnswer| {
                if let Ok(found) = serde_json::to_vec(&found) {
                    early(found);
                }
            };
            let answer = soliddraft_assembly::MotionRig::run(&mut self.rig, &kernel, part, &task, &tell);
            // The page takes places and times, and none of the builds.
            let _ = self.take_hand_over();
            return serde_json::to_value(answer?).map_err(|error| error.to_string());
        }
        if let Job::Measure { task } = job {
            let answer = self.measured.answer(&kernel, part, task);
            // The page takes numbers, and none of the builds.
            let _ = self.take_hand_over();
            return answer;
        }
        if let Job::Precision { configuration, cuts } = job {
            let input = soliddraft_assembly::ExactInput::File {
                bytes: part.to_vec(),
                configuration: configuration.clone(),
                cuts: Arc::new(cuts.clone()),
            };
            let report = crate::precision::measure_input(&kernel, &input, &soliddraft_kernel_api::Interrupt::new());
            // The page takes the numbers, and none of the builds.
            let _ = self.take_hand_over();
            return serde_json::to_value(report?).map_err(|error| error.to_string());
        }
        let doc = self.open(part)?;
        match job {
            Job::MassProperties { feature } => {
                built(doc, *feature)?;
                let body = doc.body_after(*feature).ok_or("The feature has no body to measure")?;
                let (result, work) =
                    soliddraft_kernel_catallax::with_request_allowance(crate::measure::MASS_WORK_LIMIT, || {
                        doc.kernel().mass_properties(body)
                    });
                if work.exhausted {
                    return Err(format!(
                        "mass_properties: numbers.operation-budget: {} work units exhausted",
                        work.limit
                    ));
                }
                let properties = result.map_err(|error| error.to_string())?;
                serde_json::to_value(properties).map_err(|error| error.to_string())
            }
            Job::Build { edit, level, curved_surfaces, checked } => {
                // The rebuilt part goes to the page at once, with the topology of each of
                // its bodies, so the page meshes its GPU preview while this worker makes
                // the checked meshes.
                let hand_early = |model: &model::Document| {
                    if !*checked {
                        return;
                    }
                    for (_, body) in model.live_bodies() {
                        let _ = kernel.topology(body);
                    }
                    match kernel.hand_over() {
                        Ok(bytes) => {
                            let _ = kernel.keep_builds();
                            if !bytes.is_empty() {
                                early(bytes);
                            }
                        }
                        Err(error) => log::warn!("the kernel worker could not hand its rebuilt part over: {error}"),
                    }
                };
                let build = || -> Result<serde_json::Value, String> {
                    let source = std::sync::Arc::new(doc.fork());
                    let proved = crate::drag::prove_now(source, *edit, *level, *curved_surfaces, &hand_early)?;
                    let model = &proved.model;
                    let statuses: Vec<_> = model
                        .features()
                        .iter()
                        .map(|feature| serde_json::json!({ "feature": feature.id, "status": built(model, feature.id).err() }))
                        .collect();
                    let triangles = proved.display.as_ref().map(|display| display.mesh.indices.len() / 3);
                    sample_display_levels(model, *curved_surfaces);
                    Ok(serde_json::json!({
                        "failure": proved.failure,
                        "display_error": proved.display_error,
                        "statuses": statuses,
                        "triangles": triangles,
                    }))
                };
                if *checked { crate::viewport::gpu_preview::checked_route(build) } else { build() }
            }
            Job::Remesh { curved_surfaces, checked } => {
                for (_, body) in doc.live_bodies() {
                    let kernel = doc.kernel();
                    let topology = kernel.topology(body).map_err(|error| error.to_string())?;
                    if curved_surfaces.is_some() && !crate::graphics::topology_supports_curved_surfaces(&topology) {
                        continue;
                    }
                    let levels =
                        crate::graphics::body_mesh_levels(*curved_surfaces, &doc.settings().viewport, &topology);
                    for params in levels.all() {
                        if *checked {
                            // A refused checked mesh leaves the page its preview.
                            let _ = kernel.checked_rendering(body, params);
                            let _ = kernel.checked_rendering_edges(body, params);
                        } else {
                            kernel.preview(body, params).map_err(|error| error.to_string())?;
                            kernel.preview_edges(body, params).map_err(|error| error.to_string())?;
                        }
                    }
                }
                Ok(serde_json::Value::Null)
            }
            Job::Script { task, assistant, active_body } => {
                Ok(crate::script::job::in_worker(doc, task, *assistant, *active_body))
            }
            Job::BuildSteps => {
                serde_json::to_value(crate::precision::measure::steps(doc)?).map_err(|error| error.to_string())
            }
            Job::StepPart { .. }
            | Job::MeshSolid { .. }
            | Job::Motion { .. }
            | Job::Measure { .. }
            | Job::Precision { .. } => {
                unreachable!("answered before the part is opened")
            }
        }
    }

    /// The part these bytes save, rebuilt on the worker's kernel. The same bytes reuse the
    /// last part whole; other bytes reuse its feature builds wherever their inputs match.
    fn open(&mut self, part: &[u8]) -> Result<&model::Document, String> {
        if self.part.as_ref().is_none_or(|(bytes, _)| bytes.as_slice() != part) {
            let previous = self.part.take().map(|(_, doc)| doc);
            let doc = model::Document::from_bytes_with_input(part, self.kernel.clone(), previous.as_ref(), |_| {})
                .map_err(|error| format!("{OWN_FAILURE}could not read the part: {error}"))?;
            self.part = Some((part.to_vec(), doc));
        }
        Ok(&self.part.as_ref().expect("the part was just opened").1)
    }
}

/// Samples the early display of the part's shown body at every display level, as the
/// page's display quality asks for them, so the hand-over carries each and the page
/// samples none. For a page that shows GPU previews, these are the checked meshes.
fn sample_display_levels(model: &model::Document, curved_surfaces: Option<crate::graphics::CurvedSurfaces>) {
    use soliddraft_tessellation::Level;
    let Some((_, body)) = model.live_bodies().last().copied() else { return };
    let kernel = model.kernel();
    let Ok(topology) = kernel.topology(body) else { return };
    if curved_surfaces.is_some() && !crate::graphics::topology_supports_curved_surfaces(&topology) {
        return;
    }
    let levels = crate::graphics::body_mesh_levels(curved_surfaces, &model.settings().viewport, &topology);
    let checked = crate::viewport::gpu_preview::route_active();
    for level in [Level::Coarse, Level::Standard, Level::Fine] {
        let params = *levels.params(level);
        if checked {
            let _ = kernel.checked_rendering(body, &params);
            let _ = kernel.checked_rendering_edges(body, &params);
        } else {
            let _ = kernel.preview(body, &params);
            let _ = kernel.preview_edges(body, &params);
        }
    }
}

/// Refuses a feature the worker's rebuild did not build, rather than measuring the body
/// it passed through.
fn built(doc: &model::Document, feature: model::FeatureId) -> Result<(), String> {
    match doc.status(feature) {
        Some(status) if status.is_ok() => Ok(()),
        Some(model::FeatureStatus::Failed(why)) => Err(why.clone()),
        Some(_) => Err("This feature could not be built, so check the features before it.".into()),
        None => Err("This feature is no longer in the part.".into()),
    }
}

#[cfg(target_arch = "wasm32")]
pub use browser::{
    MotionWorkers, OwnWorker, abandon_unwanted, submit, submit_with_early, trace, worker_hand_over, worker_run,
};
#[cfg(target_arch = "wasm32")]
pub(crate) use browser::{script_line, tell_script_clock, tell_script_line};

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::{Host, Job, NOT_STARTED, OWN_FAILURE, STOPPED, UPDATED};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    /// Takes what a motion check has found so far, before its answer.
    type Told = Box<dyn FnMut(&[u8])>;

    /// What a job's answer is handed to on the interface thread.
    type Answered = Box<dyn FnOnce(Result<serde_json::Value, String>)>;

    thread_local! {
        static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
        /// Each worker the page starts, numbered: a restarted worker numbers its entities
        /// from the start again, so the page's kernel keeps each worker's ids apart.
        static SESSIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
        static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
        /// Looks at the script's clock, once a script has run.
        static WATCH: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
        /// The line the running script's worker last said it was on.
        static SCRIPT_LINE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    }

    /// How often the page looks at a script's clock.
    const WATCH_EVERY_MS: i32 = 200;

    /// Whether the page still wants a job's builds: a cancelled or replaced job's answer
    /// still arrives, and its builds must not reach the kernel a later job reads.
    type Live = Box<dyn Fn() -> bool>;

    /// What a job was sent as, so a restarted worker can be sent it again.
    struct Sent {
        slot: &'static str,
        header: String,
        part: Vec<u8>,
    }

    /// Who waits for a job: its answer's handler, the context to repaint, the kernel of
    /// the part that asked, which is offered the builds the worker made for the job,
    /// whether that job is still wanted, and the job as sent.
    type Waiting = (Answered, egui::Context, Arc<dyn soliddraft_kernel_api::Kernel>, Live, Sent);

    #[derive(Default)]
    struct Shared {
        /// Which worker the page started this is, for [`soliddraft_kernel_api::Kernel::offer_builds`].
        session: u64,
        waiting: HashMap<u64, Waiting>,
        /// What runs when a job hands its rebuilt part over before its answer.
        early: HashMap<u64, Box<dyn FnMut()>>,
        /// Who takes what a motion check has found so far.
        told: HashMap<u64, Told>,
        /// The running script's own time so far in milliseconds, and since when it runs;
        /// none while one of its commands does. Both are by the worker's clock.
        script: (f64, Option<f64>),
        /// The last panic the worker reported, the reason for the trap that follows it.
        panic: Option<String>,
        stopped: bool,
    }

    impl Shared {
        /// Whether job `id`'s builds are still wanted, before they are copied off the message.
        fn live(&self, id: u64) -> bool {
            self.waiting.get(&id).is_some_and(|(_, _, _, live, _)| live())
        }

        /// Offers a job's rebuilt part to the page's kernel ahead of its answer, and tells
        /// whoever waits for it.
        fn early(&mut self, id: u64, hand_over: &[u8]) {
            let Some((_, ctx, kernel, _, _)) = self.waiting.get(&id) else { return };
            if let Err(error) = kernel.offer_builds(self.session, hand_over) {
                log::warn!("the page could not take the kernel worker's rebuilt part: {error}");
                return;
            }
            ctx.request_repaint();
            if let Some(early) = self.early.get_mut(&id) {
                early();
            }
        }

        fn answer(&mut self, id: u64, result: Result<serde_json::Value, String>, hand_over: &[u8]) {
            self.early.remove(&id);
            self.told.remove(&id);
            if let Some((answered, ctx, kernel, _, _)) = self.waiting.remove(&id) {
                // The builds come first, so a rebuild the answer starts takes them.
                if !hand_over.is_empty()
                    && let Err(error) = kernel.offer_builds(self.session, hand_over)
                {
                    log::warn!("the page could not take the kernel worker's builds: {error}");
                }
                answered(result);
                ctx.request_repaint();
            }
        }

        /// Ends every waiting job with `said`. The reason goes to the browser's console.
        fn stop(&mut self, said: &str, reason: &str) {
            if !self.stopped {
                log::error!("the kernel worker stopped: {reason}");
            }
            self.stopped = true;
            self.early.clear();
            self.told.clear();
            for (_, (answered, ctx, _, _, _)) in self.waiting.drain() {
                answered(Err(said.into()));
                ctx.request_repaint();
            }
        }
    }

    struct Client {
        worker: web_sys::Worker,
        shared: Rc<RefCell<Shared>>,
        _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
        _error: Closure<dyn FnMut(web_sys::ErrorEvent)>,
    }

    impl Drop for Client {
        fn drop(&mut self) {
            self.worker.terminate();
        }
    }

    impl Client {
        fn start(hand_over: bool) -> Result<Self, String> {
            let glue = glue_url().ok_or_else(|| failure(NOT_STARTED, "the page names no application module"))?;
            let script = wasm_bindgen::link_to!(module = "/src/kernel_worker.js");
            let options = web_sys::WorkerOptions::new();
            options.set_type(web_sys::WorkerType::Module);
            options.set_name("soliddraft-kernel");
            let worker = web_sys::Worker::new_with_options(&script, &options)
                .map_err(|error| failure(NOT_STARTED, format_args!("{error:?}")))?;
            let session = SESSIONS.with(|sessions| sessions.replace(sessions.get() + 1));
            let shared = Rc::new(RefCell::new(Shared { session, ..Shared::default() }));
            let on_message = shared.clone();
            let message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
                received(&mut on_message.borrow_mut(), &event.data());
            });
            let on_error = shared.clone();
            let error = Closure::<dyn FnMut(web_sys::ErrorEvent)>::new(move |event: web_sys::ErrorEvent| {
                event.prevent_default();
                on_error.borrow_mut().stop(STOPPED, &event.message());
            });
            worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
            worker.set_onerror(Some(error.as_ref().unchecked_ref()));
            let init = js_sys::Object::new();
            set(&init, "glue", &glue.into());
            // The page's compiled module. The worker instantiates it without fetching or
            // compiling it again, however the page's loader got its bytes.
            set(&init, "module", &wasm_bindgen::module());
            set(&init, "handOver", &hand_over.into());
            let message_init = js_sys::Object::new();
            set(&message_init, "init", &init);
            worker.post_message(&message_init).map_err(|error| failure(NOT_STARTED, format_args!("{error:?}")))?;
            Ok(Self { worker, shared, _message: message, _error: error })
        }
    }

    /// A worker for long work, such as a proof: it never waits for viewport jobs or supplies
    /// builds to the page. Dropping this client ends its work without interrupting any other
    /// job.
    pub struct OwnWorker {
        client: Client,
        kernel: Arc<dyn soliddraft_kernel_api::Kernel>,
    }

    impl OwnWorker {
        pub fn new(kernel: Arc<dyn soliddraft_kernel_api::Kernel>) -> Result<Self, String> {
            Ok(Self { client: Client::start(false)?, kernel })
        }

        /// Whether it failed, so that a new one is needed.
        pub fn stopped(&self) -> bool {
            self.client.shared.borrow().stopped
        }

        pub fn submit(
            &self,
            part: Vec<u8>,
            job: &Job,
            ctx: &egui::Context,
            answered: impl FnOnce(Result<serde_json::Value, String>) + 'static,
        ) -> Result<(), String> {
            self.submit_told(part, job, ctx, None, answered)
        }

        /// [`Self::submit`], with `told` taking what the job has found so far, when it says.
        fn submit_told(
            &self,
            part: Vec<u8>,
            job: &Job,
            ctx: &egui::Context,
            told: Option<Told>,
            answered: impl FnOnce(Result<serde_json::Value, String>) + 'static,
        ) -> Result<(), String> {
            let id = NEXT.with(|next| next.replace(next.get() + 1));
            let header = serde_json::to_string(job).map_err(|error| error.to_string())?;
            let sent = Sent { slot: job.slot(), header, part };
            post(&self.client.worker, id, &sent)?;
            let mut shared = self.client.shared.borrow_mut();
            shared.told.extend(told.map(|told| (id, told)));
            shared.waiting.insert(id, (Box::new(answered), ctx.clone(), self.kernel.clone(), Box::new(|| false), sent));
            Ok(())
        }
    }

    thread_local! {
        /// The workers that check motions, by what they check.
        static MOTIONS: RefCell<HashMap<&'static str, (OwnWorker, super::SentRig)>> = RefCell::new(HashMap::new());
    }

    /// Checks an assembly's motions on workers of their own: one for drags, one for clashes and
    /// one that solves the timeline. Each keeps the assembly it was sent for the next check, until
    /// a check nobody waits for any more ends it.
    pub struct MotionWorkers {
        ctx: egui::Context,
        kernel: Arc<dyn soliddraft_kernel_api::Kernel>,
    }

    impl MotionWorkers {
        pub fn new(ctx: egui::Context, kernel: Arc<dyn soliddraft_kernel_api::Kernel>) -> Self {
            Self { ctx, kernel }
        }
    }

    impl soliddraft_assembly::MotionHost for MotionWorkers {
        fn start(
            &self,
            rig: Arc<Vec<u8>>,
            task: soliddraft_assembly::MotionTask,
            wanted: &soliddraft_kernel_api::Interrupt,
        ) -> soliddraft_assembly::MotionReply {
            const MOTION_STOPPED: &str = "The motion check stopped. Try again.";
            let (send, reply) = std::sync::mpsc::channel();
            let slot = task.slot();
            let ended = MOTIONS.with_borrow_mut(|motions| motions.remove(slot));
            let alive = ended.filter(|(worker, _)| !worker.client.shared.borrow().stopped);
            let answered = send.clone();
            let fresh = || OwnWorker::new(self.kernel.clone()).map(|worker| (worker, super::SentRig::default()));
            let started = alive.map_or_else(fresh, Ok).and_then(|(worker, mut sent)| {
                let task = serde_json::to_value(&task).map_err(|error| error.to_string())?;
                // Held until the answer: a check stopped before it takes its worker with it.
                let stopper = wanted.register(Box::new(move || {
                    let ended = MOTIONS.with_borrow_mut(|motions| motions.remove(slot));
                    drop(ended);
                }));
                let (bytes, kept) = sent.next(&rig);
                let telling = send.clone();
                let told = Box::new(move |found: &[u8]| {
                    if let Ok(found) = serde_json::from_slice(found) {
                        let _ = telling.send(Ok(found));
                    }
                });
                worker.submit_told(bytes, &Job::Motion { task, kept }, &self.ctx, Some(told), move |answer| {
                    let own = |error: String| if error == STOPPED { MOTION_STOPPED.into() } else { error };
                    let read = |answer| serde_json::from_value(answer).map_err(|error| failure(MOTION_STOPPED, error));
                    let _ = answered.send(answer.map_err(own).and_then(read));
                    drop(stopper);
                })?;
                MOTIONS.with_borrow_mut(|motions| motions.insert(slot, (worker, sent)));
                Ok(())
            });
            if started.is_err() {
                let _ = send.send(Err("The motion check could not start. Reload the page and try again.".into()));
            }
            reply
        }
    }

    fn received(shared: &mut Shared, data: &JsValue) {
        if let Some(id) = get(data, "id").as_f64() {
            let kind =
                ["answer", "early", "fatal", "superseded"].into_iter().find(|key| !get(data, key).is_undefined());
            trace("page received", id as u64, kind.unwrap_or("other").into());
        }
        if let Some(panic) = get(data, "panic").as_string() {
            shared.panic = Some(panic);
            return;
        }
        if let Some(runs) = get(data, "script_runs").as_bool() {
            // The worker's own stamp: a page busy drawing hears this late.
            let at = get(data, "at").as_f64().unwrap_or_else(js_sys::Date::now);
            let (spent, since) = &mut shared.script;
            *spent += since.take().map_or(0.0, |since| (at - since).max(0.0));
            *since = runs.then_some(at);
            return;
        }
        if let Some(line) = get(data, "script_line").as_f64() {
            SCRIPT_LINE.set(Some(line as u32));
            return;
        }
        let Some(id) = get(data, "id").as_f64().map(|id| id as u64) else {
            if let Some(reason) = get(data, "unloaded").as_string() {
                shared.stop(UPDATED, &reason);
            } else if let Some(fatal) = get(data, "fatal").as_string() {
                let reason = shared.panic.take().unwrap_or(fatal);
                shared.stop(STOPPED, &reason);
            }
            return;
        };
        if get(data, "superseded").is_truthy() {
            // The interface already asked again; nobody waits for this answer.
            shared.waiting.remove(&id);
            shared.early.remove(&id);
            shared.told.remove(&id);
        } else if let Ok(early) = get(data, "early").dyn_into::<js_sys::Uint8Array>() {
            if let Some(told) = shared.told.get_mut(&id) {
                told(&early.to_vec());
                if let Some((_, ctx, _, _, _)) = shared.waiting.get(&id) {
                    ctx.request_repaint();
                }
            } else if shared.live(id) {
                shared.early(id, &early.to_vec());
            }
        } else if let Some(answer) = get(data, "answer").as_string() {
            // A job no longer wanted has its builds dropped unread, not offered.
            let hand_over = if shared.live(id) {
                get(data, "hand_over").dyn_into::<js_sys::Uint8Array>().map(|bytes| bytes.to_vec()).unwrap_or_default()
            } else {
                trace("page dropped builds", id, String::new());
                Vec::new()
            };
            shared.answer(id, decode(&answer), &hand_over);
        } else if let Some(fatal) = get(data, "fatal").as_string() {
            let reason = shared.panic.take().unwrap_or(fatal);
            shared.answer(id, Err(STOPPED.into()), &[]);
            shared.stop(STOPPED, &reason);
        }
    }

    /// Logs why the worker failed, and gives what the user reads instead.
    fn failure(said: &str, reason: impl std::fmt::Display) -> String {
        log::error!("the kernel worker failed: {reason}");
        said.into()
    }

    fn decode(answer: &str) -> Result<serde_json::Value, String> {
        let mut answer: serde_json::Value = serde_json::from_str(answer)
            .map_err(|error| failure(STOPPED, format_args!("unreadable answer: {error}")))?;
        match answer.get_mut("err").map(serde_json::Value::take) {
            Some(serde_json::Value::String(error)) => Err(match error.strip_prefix(OWN_FAILURE) {
                Some(reason) => failure(STOPPED, reason),
                None => error,
            }),
            _ => Ok(answer.get_mut("ok").map(serde_json::Value::take).unwrap_or_default()),
        }
    }

    /// Sends `job` and the part's saved bytes to the kernel worker. `answered` runs on the
    /// interface thread with the answer, and `ctx` repaints then. The builds the worker made
    /// for the job are offered to `kernel`, the part's own, just before.
    pub fn submit(
        part: Vec<u8>,
        job: &Job,
        kernel: Arc<dyn soliddraft_kernel_api::Kernel>,
        ctx: &egui::Context,
        live: impl Fn() -> bool + 'static,
        answered: impl FnOnce(Result<serde_json::Value, String>) + 'static,
    ) -> Result<u64, String> {
        submit_with_early(part, job, kernel, ctx, live, answered, || {})
    }

    /// [`submit`], with `early` run when a checked build hands its rebuilt part over,
    /// after the part has been offered to `kernel` and before the job's answer.
    pub fn submit_with_early(
        part: Vec<u8>,
        job: &Job,
        kernel: Arc<dyn soliddraft_kernel_api::Kernel>,
        ctx: &egui::Context,
        live: impl Fn() -> bool + 'static,
        answered: impl FnOnce(Result<serde_json::Value, String>) + 'static,
        early: impl FnMut() + 'static,
    ) -> Result<u64, String> {
        CLIENT.with_borrow_mut(|client| {
            if client.as_ref().is_none_or(|client| client.shared.borrow().stopped) {
                // Dropping the stopped client here, outside its own handlers, ends it.
                *client = Some(Client::start(true)?);
            }
            let client = client.as_ref().expect("the kernel worker started");
            if job.slot() == super::SCRIPT {
                client.shared.borrow_mut().script = (0.0, None);
                SCRIPT_LINE.set(None);
                watch_script();
            }
            let id = NEXT.with(|next| next.replace(next.get() + 1));
            let header = serde_json::to_string(job).map_err(|error| error.to_string())?;
            let sent = Sent { slot: job.slot(), header, part };
            post(&client.worker, id, &sent)?;
            let mut shared = client.shared.borrow_mut();
            shared.waiting.insert(id, (Box::new(answered), ctx.clone(), kernel, Box::new(live), sent));
            shared.early.insert(id, Box::new(early));
            Ok(id)
        })
    }

    /// Posts job `id` to `worker`.
    fn post(worker: &web_sys::Worker, id: u64, sent: &Sent) -> Result<(), String> {
        let bytes = js_sys::Uint8Array::from(sent.part.as_slice());
        let message = js_sys::Object::new();
        set(&message, "id", &(id as f64).into());
        set(&message, "slot", &sent.slot.into());
        set(&message, "header", &sent.header.as_str().into());
        set(&message, "part", &bytes);
        if tracing() {
            set(&message, "trace", &true.into());
        }
        worker
            .post_message_with_transfer(&message, &js_sys::Array::of1(&bytes.buffer()))
            .map_err(|error| failure(STOPPED, format_args!("it did not take the job: {error:?}")))
    }

    /// Stops the worker's jobs that nobody wants any more, such as a cancelled edit's
    /// build, instead of letting them run to completion. The worker cannot be interrupted
    /// inside a job, so it is replaced: the jobs still wanted are sent again to a new
    /// worker under their ids, and the unwanted ones are dropped unanswered, as a
    /// superseded job is. Returns whether a job was dropped.
    pub fn abandon_unwanted() -> bool {
        CLIENT.with_borrow_mut(|client| {
            let Some(old) = client.as_ref() else { return false };
            let mut shared = old.shared.borrow_mut();
            let unwanted: Vec<u64> =
                shared.waiting.iter().filter(|(_, (_, _, _, live, _))| !live()).map(|(id, _)| *id).collect();
            if unwanted.is_empty() || shared.stopped {
                return false;
            }
            for id in &unwanted {
                shared.waiting.remove(id);
                shared.early.remove(id);
                trace("page abandoned job", *id, String::new());
            }
            drop(shared);
            replace(client);
            true
        })
    }

    /// Ends the worker and the job it runs, and sends the jobs still waiting to a new one.
    fn replace(client: &mut Option<Client>) {
        // Dropping the old client terminates its worker.
        let Some(old) = client.take() else { return };
        let (wanted, mut early) = {
            let mut shared = old.shared.borrow_mut();
            let wanted: Vec<(u64, Waiting)> = shared.waiting.drain().collect();
            (wanted, std::mem::take(&mut shared.early))
        };
        drop(old);
        let fresh = match Client::start(true) {
            Ok(fresh) => fresh,
            Err(error) => {
                for (_, (answered, ctx, _, _, _)) in wanted {
                    answered(Err(error.clone()));
                    ctx.request_repaint();
                }
                return;
            }
        };
        for (id, waiting) in wanted {
            match post(&fresh.worker, id, &waiting.4) {
                Ok(()) => {
                    let mut shared = fresh.shared.borrow_mut();
                    shared.waiting.insert(id, waiting);
                    if let Some(early) = early.remove(&id) {
                        shared.early.insert(id, early);
                    }
                }
                Err(error) => {
                    let (answered, ctx, _, _, _) = waiting;
                    answered(Err(error));
                    ctx.request_repaint();
                }
            }
        }
        *client = Some(fresh);
    }

    /// Looks at the script's clock on a timer of the page's own, which goes on while no
    /// frame is drawn. The engine stops most programs itself. One inside a built-in
    /// function that never ends is stopped here, with the worker it runs in.
    fn watch_script() {
        WATCH.with_borrow_mut(|watch| {
            if watch.is_some() {
                return;
            }
            let look = Closure::<dyn FnMut()>::new(stop_overlong_script);
            let set = web_sys::window().map(|window| {
                window.set_interval_with_callback_and_timeout_and_arguments_0(
                    look.as_ref().unchecked_ref(),
                    WATCH_EVERY_MS,
                )
            });
            if matches!(set, Some(Ok(_))) {
                *watch = Some(look);
            }
        });
    }

    fn stop_overlong_script() {
        let limits = soliddraft_script::Limits::default();
        CLIENT.with_borrow_mut(|client| {
            let Some(old) = client.as_ref() else { return };
            let mut shared = old.shared.borrow_mut();
            let (spent, Some(since)) = shared.script else { return };
            let backstop = soliddraft_script::engine::backstop(&limits).as_secs_f64() * 1e3;
            if spent + js_sys::Date::now() - since < backstop {
                return;
            }
            shared.script = (0.0, None);
            let script = shared.waiting.iter().find(|(_, waiting)| waiting.4.slot == super::SCRIPT).map(|(id, _)| *id);
            let Some((answered, ctx, _, _, _)) = script.and_then(|id| shared.waiting.remove(&id)) else { return };
            drop(shared);
            replace(client);
            let failed = soliddraft_script::engine::overtime(&limits);
            answered(Ok(serde_json::json!({ "failed": failed, "line": script_line() })));
            ctx.request_repaint();
        });
    }

    /// The line the script was last on, for a stop the page makes or hears of too late.
    pub(crate) fn script_line() -> Option<u32> {
        SCRIPT_LINE.get()
    }

    /// Tells the page, from the worker, which line the script is on.
    pub(crate) fn tell_script_line(line: u32) {
        let message = js_sys::Object::new();
        set(&message, "script_line", &line.into());
        if let Ok(scope) = js_sys::global().dyn_into::<web_sys::DedicatedWorkerGlobalScope>() {
            let _ = scope.post_message(&message);
        }
    }

    /// Tells the page, from the worker, that the script's own program runs or that it waits
    /// for a command or has ended.
    pub(crate) fn tell_script_clock(runs: bool) {
        let message = js_sys::Object::new();
        set(&message, "script_runs", &runs.into());
        set(&message, "at", &js_sys::Date::now().into());
        if let Ok(scope) = js_sys::global().dyn_into::<web_sys::DedicatedWorkerGlobalScope>() {
            let _ = scope.post_message(&message);
        }
    }

    /// The array a browser check sets as `sdKernelTrace` to follow each job, if any.
    fn trace_list() -> Option<js_sys::Array> {
        get(&js_sys::global(), "sdKernelTrace").dyn_into::<js_sys::Array>().ok()
    }

    fn tracing() -> bool {
        trace_list().is_some()
    }

    /// Notes one step of job `id` in the page's `sdKernelTrace`, when a check set one.
    pub fn trace(stage: &str, id: u64, detail: String) {
        if let Some(list) = trace_list() {
            let entry = js_sys::Object::new();
            set(&entry, "stage", &stage.into());
            set(&entry, "id", &(id as f64).into());
            set(&entry, "detail", &detail.into());
            set(&entry, "at", &js_sys::Date::now().into());
            list.push(&entry);
        }
    }

    /// The builds the worker's kernel made for the job just answered, as bytes the page's
    /// kernel can be offered. Empty when there is no host yet or nothing was built.
    pub fn worker_hand_over() -> Vec<u8> {
        HOST.with_borrow_mut(|host| host.as_mut().and_then(|host| host.take_hand_over().ok())).unwrap_or_default()
    }

    /// The worker's entry: runs job `id` on this worker's kernel and answers as JSON. A
    /// checked build posts its rebuilt part to the page as `{ id, early }` before that.
    pub fn worker_run(header: &str, part: &[u8], id: f64) -> String {
        let early = |bytes: Vec<u8>| {
            let bytes = js_sys::Uint8Array::from(bytes.as_slice());
            let message = js_sys::Object::new();
            set(&message, "id", &id.into());
            set(&message, "early", &bytes);
            if let Ok(scope) = js_sys::global().dyn_into::<web_sys::DedicatedWorkerGlobalScope>() {
                let _ = scope.post_message_with_transfer(&message, &js_sys::Array::of1(&bytes.buffer()));
            }
        };
        let job = serde_json::from_str::<Job>(header).map_err(|error| format!("{OWN_FAILURE}unreadable job: {error}"));
        let result = job.and_then(|job| {
            HOST.with_borrow_mut(|host| {
                host.get_or_insert_with(|| {
                    report_panics();
                    Host::new(crate::startup::kernel())
                })
                .run_with(part, &job, &early)
            })
        });
        match result {
            Ok(value) => serde_json::json!({ "ok": value }),
            Err(error) => serde_json::json!({ "err": error }),
        }
        .to_string()
    }

    /// A panic in the worker traps the module. The page learns why before the trap does.
    fn report_panics() {
        std::panic::set_hook(Box::new(|info| {
            let message = js_sys::Object::new();
            set(&message, "panic", &info.to_string().into());
            if let Ok(scope) = js_sys::global().dyn_into::<web_sys::DedicatedWorkerGlobalScope>() {
                let _ = scope.post_message(&message);
            }
        }));
    }

    /// The page's own glue, which the worker imports too. Trunk preloads it under its
    /// content-hashed name.
    fn glue_url() -> Option<String> {
        let document = web_sys::window()?.document()?;
        let links = document.query_selector_all("link[rel=modulepreload]").ok()?;
        (0..links.length())
            .filter_map(|i| links.item(i)?.dyn_into::<web_sys::HtmlLinkElement>().ok())
            .map(|link| link.href())
            .find(|href| href.ends_with(".js") && !href.contains("/snippets/"))
    }

    fn set(object: &js_sys::Object, key: &str, value: &JsValue) {
        let _ = js_sys::Reflect::set(object, &key.into(), value);
    }

    fn get(object: &JsValue, key: &str) -> JsValue {
        js_sys::Reflect::get(object, &key.into()).unwrap_or(JsValue::UNDEFINED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> crate::document::Document {
        crate::startup::demo_document()
    }

    #[test]
    fn the_worker_measures_the_part_it_was_sent() {
        let doc = demo();
        let feature = *doc.model().features().last().map(|f| &f.id).unwrap();
        let body = doc.model().body_after(feature).unwrap();
        let expected = doc.kernel().mass_properties(body).unwrap();
        let (_, part) = doc.model().snapshot().encode().unwrap();
        let mut host = Host::new(crate::startup::kernel());
        let answer = host.run(&part, &Job::MassProperties { feature }).unwrap();
        let measured: soliddraft_kernel_api::MassProperties = serde_json::from_value(answer).unwrap();
        assert_eq!(measured, expected);
    }

    #[test]
    fn the_same_part_is_not_rebuilt_and_an_edited_one_reuses_its_builds() {
        let mut doc = demo();
        let first = doc.model().features()[0].id;
        let (_, part) = doc.model().snapshot().encode().unwrap();
        let mut host = Host::new(crate::startup::kernel());
        host.run(&part, &Job::MassProperties { feature: first }).unwrap();
        let built = host.part.as_ref().unwrap().1.body_after(first);
        host.run(&part, &Job::MassProperties { feature: first }).unwrap();
        assert_eq!(host.part.as_ref().unwrap().1.body_after(first), built);

        let last = doc.features.last().unwrap().id;
        doc.apply(crate::document::Command::Rename { id: last, name: "Renamed".into() }).unwrap();
        let (_, renamed) = doc.model().snapshot().encode().unwrap();
        assert_ne!(renamed, part);
        host.run(&renamed, &Job::MassProperties { feature: first }).unwrap();
        assert_eq!(host.part.as_ref().unwrap().1.body_after(first), built, "unchanged inputs reuse the build");
    }

    #[test]
    fn a_feature_the_worker_cannot_find_is_refused() {
        let (_, part) = demo().model().snapshot().encode().unwrap();
        let mut host = Host::new(crate::startup::kernel());
        let error = host.run(&part, &Job::MassProperties { feature: model::FeatureId(9999) }).unwrap_err();
        assert!(error.contains("no longer in the part"), "{error}");
        assert!(host.run(b"not a part", &Job::MassProperties { feature: model::FeatureId(1) }).is_err());
    }

    #[test]
    fn the_worker_builds_proves_and_meshes_an_edited_part() {
        let doc = demo();
        let base = doc.features[0].id;
        let (_, part) = doc.model().snapshot().encode().unwrap();
        let edit = crate::drag::ScalarDraft {
            feature: model::FeatureId(u32::try_from(base).unwrap()),
            dimension: crate::drag::Dimension::Depth,
            value: 12.0,
        };
        let mut host = Host::new(crate::startup::kernel());
        for job in [
            Job::Build { edit: Some(edit), level: Default::default(), curved_surfaces: None, checked: false },
            Job::Build { edit: None, level: Default::default(), curved_surfaces: None, checked: false },
        ] {
            let answer = host.run(&part, &job).unwrap();
            assert_eq!(answer["failure"], serde_json::Value::Null, "{answer}");
            assert!(answer["triangles"].as_u64().unwrap() > 0, "{answer}");
            let statuses = answer["statuses"].as_array().unwrap();
            assert_eq!(statuses.len(), doc.features.len());
            assert!(statuses.iter().all(|status| status["status"].is_null()), "{answer}");
        }
        let too_deep = crate::drag::ScalarDraft { value: -5.0, ..edit };
        let refused = host.run(
            &part,
            &Job::Build { edit: Some(too_deep), level: Default::default(), curved_surfaces: None, checked: false },
        );
        assert!(refused.is_err() || !refused.as_ref().unwrap()["failure"].is_null(), "{refused:?}");
    }

    #[test]
    fn the_page_rebuilds_an_edited_part_from_the_workers_hand_over_without_evaluating_it() {
        let doc = demo();
        let base = doc.features[0].id;
        let (_, part) = doc.model().snapshot().encode().unwrap();
        let edit = crate::drag::ScalarDraft {
            feature: model::FeatureId(u32::try_from(base).unwrap()),
            dimension: crate::drag::Dimension::Depth,
            value: 12.0,
        };
        let worker = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut host = Host::new(worker.clone());
        let answer = host
            .run(
                &part,
                &Job::Build { edit: Some(edit), level: Default::default(), curved_surfaces: None, checked: false },
            )
            .unwrap();
        assert_eq!(answer["failure"], serde_json::Value::Null, "{answer}");
        let bytes = host.take_hand_over().unwrap();

        // The page applies the same edit to its own definitions and rebuilds from the offer.
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        assert!(page.offer_builds(1, &bytes).unwrap() > 0);
        let mut edited = model::Document::from_bytes(&part, page.clone()).unwrap();
        let command = crate::document::scalar_draft_command(&edited, edit).unwrap();
        edited.execute_deferred(command).unwrap();
        edited.rebuild();
        assert!(edited.features().iter().all(|feature| edited.status(feature.id).is_some_and(|s| s.is_ok())));
        assert_eq!(page.fresh_builds(), 0, "the part and its edit were both taken from the worker");
        assert!(page.mass_properties(edited.body().unwrap()).unwrap().volume.without_mark() > 0.0);
    }

    /// The browser's sequence on the bracket: open through the worker, adopt on the page,
    /// then a depth edit through the worker. The page must name every face as its own
    /// build would and take every build from the worker.
    #[test]
    fn an_edit_after_an_adopted_open_names_faces_as_a_fresh_build_does() {
        let part = include_bytes!("../../../site/parts/bracket.dwprt").to_vec();
        let worker = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut host = Host::new(worker.clone());
        host.run(&part, &Job::Build { edit: None, level: Default::default(), curved_surfaces: None, checked: false })
            .unwrap();
        page.offer_builds(1, &host.take_hand_over().unwrap()).unwrap();
        let opened = model::Document::from_bytes(&part, page.clone()).unwrap();
        assert_eq!(page.fresh_builds(), 0);
        let base = opened.features().iter().find(|f| matches!(f.kind, model::FeatureKind::Extrude(_))).unwrap().id;
        let (_, saved) = opened.snapshot().encode().unwrap();
        let edit = crate::drag::ScalarDraft { feature: base, dimension: crate::drag::Dimension::Depth, value: 12.0 };
        host.run(
            &saved,
            &Job::Build { edit: Some(edit), level: Default::default(), curved_surfaces: None, checked: false },
        )
        .unwrap();
        page.offer_builds(1, &host.take_hand_over().unwrap()).unwrap();
        let mut edited = opened.fork();
        edited.execute_deferred(crate::document::scalar_draft_command(&edited, edit).unwrap()).unwrap();
        edited.reuse_builds_from(&opened);
        edited.rebuild();

        let mut fresh = model::Document::from_bytes(&part, crate::startup::kernel()).unwrap();
        fresh.execute_deferred(crate::document::scalar_draft_command(&fresh, edit).unwrap()).unwrap();
        fresh.rebuild();
        for feature in fresh.features() {
            assert_eq!(edited.status(feature.id), fresh.status(feature.id), "{}", feature.name);
            assert_eq!(edited.generated_faces(feature.id), fresh.generated_faces(feature.id), "{}", feature.name);
        }
        assert_eq!(page.fresh_builds(), 0, "every build was taken from the worker");
        // The page shows the edited part without reading any handed-over body.
        crate::document::ready_display(&edited, soliddraft_tessellation::Level::Standard, None).unwrap();
        assert_eq!(page.bodies_read(), 0, "the edit and its display read no exact body");
    }

    /// A restarted worker numbers its entities from the start again. The builds a second
    /// worker hands over take new page ids, never the ids of entities a first worker's
    /// builds took on the same page kernel.
    #[test]
    fn a_second_workers_builds_take_none_of_the_firsts_ids() {
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let build = Job::Build { edit: None, level: Default::default(), curved_surfaces: None, checked: false };
        let bracket = include_bytes!("../../../site/parts/bracket.dwprt").to_vec();
        let mut first = Host::new(Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
        first.run(&bracket, &build).unwrap();
        page.offer_builds(1, &first.take_hand_over().unwrap()).unwrap();
        let opened = model::Document::from_bytes(&bracket, page.clone()).unwrap();
        let tray = include_bytes!("../../../site/parts/tray.dwprt").to_vec();
        let mut second = Host::new(Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
        second.run(&tray, &build).unwrap();
        page.offer_builds(2, &second.take_hand_over().unwrap()).unwrap();
        let other = model::Document::from_bytes(&tray, page.clone()).unwrap();
        assert_eq!(page.fresh_builds(), 0, "both parts were taken from their workers");
        let ids = |doc: &model::Document| {
            let (_, body) = doc.live_bodies().last().copied().unwrap();
            let topology = page.topology(body).unwrap();
            let faces = topology.faces.iter().map(|face| face.id.raw());
            faces.chain(topology.edges.iter().map(|edge| edge.id.raw())).collect::<std::collections::BTreeSet<_>>()
        };
        let (bracket, tray) = (ids(&opened), ids(&other));
        let shared: Vec<_> = bracket.intersection(&tray).take(5).collect();
        assert!(shared.is_empty(), "the tray took ids of the bracket: {shared:?}");
    }

    /// The tree names a body every frame, through `Kernel::body_kind`. On a body adopted
    /// unread with no topology handed over, that answers from what came with the build
    /// and reads no exact geometry, where the topology the name asked for before does.
    #[test]
    fn a_body_kind_reads_no_exact_geometry() {
        let part = include_bytes!("../../../site/parts/bracket.dwprt").to_vec();
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let worker = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        worker.keep_builds().unwrap();
        // Built and handed over before anything meshed it, so no topology travels.
        model::Document::from_bytes(&part, worker.clone()).unwrap();
        page.offer_builds(1, &worker.hand_over().unwrap()).unwrap();
        let opened = model::Document::from_bytes(&part, page.clone()).unwrap();
        let (_, body) = opened.live_bodies().last().copied().unwrap();
        assert_eq!(page.bodies_read(), 0);
        assert_eq!(page.body_kind(body).unwrap(), soliddraft_kernel_api::BodyKind::Solid);
        assert_eq!(page.bodies_read(), 0, "the body's kind read its exact geometry");
        page.topology(body).unwrap();
        assert_eq!(page.bodies_read(), 1, "its topology is computed from the exact geometry");
    }

    /// The browser with a GPU preview. The worker hands the rebuilt part over as soon as
    /// it is built, then makes the checked meshes. The page describes the body for its GPU
    /// from the early hand-over, and takes every checked mesh from the answer's without
    /// reading the exact body.
    #[test]
    fn a_checked_build_hands_its_part_over_early_and_its_checked_meshes_after() {
        use soliddraft_tessellation::Level;

        let part = include_bytes!("../../../site/parts/bracket.dwprt").to_vec();
        let worker = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut host = Host::new(worker.clone());
        let early = std::cell::RefCell::new(Vec::new());
        let job = Job::Build { edit: None, level: Default::default(), curved_surfaces: None, checked: true };
        host.run_with(&part, &job, &|bytes| early.borrow_mut().push(bytes)).unwrap();
        let early = early.into_inner();
        assert_eq!(early.len(), 1, "one early hand-over");
        assert!(page.offer_builds(1, &early[0]).unwrap() > 0);
        let opened = model::Document::from_bytes(&part, page.clone()).unwrap();
        assert_eq!(page.fresh_builds(), 0, "the early hand-over carried the part");
        let (_, body) = opened.live_bodies().last().copied().unwrap();
        let topology = page.topology(body).unwrap();
        let levels = crate::graphics::body_mesh_levels(None, &opened.settings().viewport, &topology);
        assert!(page.gpu_preview(body, levels.params(Level::Standard)).unwrap().is_some());

        page.offer_builds(1, &host.take_hand_over().unwrap()).unwrap();
        let read = page.bodies_read();
        // A level the certified mesher refuses is handed over as refused, and the page
        // keeps its preview rather than trying again.
        let mut made = 0;
        for level in [Level::Coarse, Level::Standard, Level::Fine] {
            let params = levels.params(level);
            let mesh = page.checked_rendering(body, params);
            let theirs = worker.checked_rendering(worker_body(&host), params);
            assert_eq!(mesh.is_ok(), theirs.is_ok(), "{mesh:?} against {theirs:?}");
            if let Ok(mesh) = mesh {
                assert!(!mesh.indices.is_empty());
                page.checked_rendering_edges(body, params).unwrap();
                made += 1;
            }
        }
        assert!(made > 0, "every level was refused");
        assert_eq!(page.bodies_read(), read, "the page made a checked mesh the worker had made");
        assert_eq!(page.fresh_previews(), 0, "the page sampled a CPU preview");
    }

    /// The shown body of the part the host built last, in the worker's kernel.
    fn worker_body(host: &Host) -> soliddraft_kernel_api::BodyId {
        host.part.as_ref().unwrap().1.live_bodies().last().unwrap().1
    }

    /// The browser's route for Convert to solid: the mesh's bytes go to the worker with the
    /// names and colours, and the part files come back as plain data.
    #[test]
    fn a_mesh_comes_back_from_the_worker_as_a_part_file() {
        let mesh = soliddraft_assembly::DisplayMesh::cuboid(glam::DVec3::ZERO, glam::DVec3::new(30.0, 20.0, 10.0));
        let look = |name: &str| soliddraft_assembly::SolidLook {
            name: name.into(),
            colour: None,
            faces: mesh.faces.iter().map(|f| (f.count, f.style)).collect(),
            textured: false,
        };
        let parts = soliddraft_assembly::SolidJob { within_mm: None, looks: vec![look("plate"), look("lid")] };
        let sent = serde_json::to_string(&Job::MeshSolid { parts }).unwrap();
        let mut host = Host::new(Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
        let answer = host.run(&mesh.encode("import"), &serde_json::from_str(&sent).unwrap()).unwrap();
        let made: Vec<soliddraft_assembly::SolidPart> = serde_json::from_value(answer).unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for (part, name) in made.iter().zip(["plate", "lid"]) {
            let doc = model::Document::from_bytes(&part.bytes, crate::startup::kernel()).unwrap();
            assert_eq!((doc.name(), part.report.faces, part.report.exact), (name, 6, true));
            let volume = doc.kernel().mass_properties(doc.body().unwrap()).unwrap().volume.without_mark();
            assert!((volume - 6000.0).abs() < 1e-6, "{volume}");
            ids.insert(doc.id());
        }
        assert_eq!(ids.len(), 2, "each part is a document of its own");
    }

    /// The page's half of a motion check, with the worker beside it: what is sent and answered
    /// goes over as JSON and bytes, as in the browser.
    struct Beside(std::sync::Mutex<(Host, super::SentRig)>, Arc<std::sync::Mutex<Vec<usize>>>);

    impl soliddraft_assembly::MotionHost for Beside {
        fn start(
            &self,
            rig: Arc<Vec<u8>>,
            task: soliddraft_assembly::MotionTask,
            _: &soliddraft_kernel_api::Interrupt,
        ) -> soliddraft_assembly::MotionReply {
            let (send, reply) = std::sync::mpsc::channel();
            let mut beside = self.0.lock().unwrap();
            let (bytes, kept) = beside.1.next(&rig);
            self.1.lock().unwrap().push(bytes.len());
            let header = serde_json::to_string(&Job::Motion { task: serde_json::to_value(&task).unwrap(), kept });
            let tell = |found: Vec<u8>| send.send(Ok(serde_json::from_slice(&found).unwrap())).unwrap();
            let answer = beside.0.run_with(&bytes, &serde_json::from_str(&header.unwrap()).unwrap(), &tell);
            let answer = answer.map(|answer| serde_json::from_str(&answer.to_string()).unwrap());
            send.send(answer).unwrap();
            reply
        }
    }

    /// The browser's route for a check of parts that stand still: it says how far it is, and comes to
    /// what the desktop finds.
    #[test]
    fn parts_compared_by_the_worker_are_as_the_desktop_compares_them() {
        use soliddraft_assembly::{AssemblyCheck, AssemblyChecked, CheckRequest, HoleAlignmentRequest};
        let same = soliddraft_document::DocumentId::new();
        let checked = |host: bool| {
            let (mut doc, _) = crate::interference::motion::tests::driven_blocks();
            if host {
                let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
                let beside = (Host::new(kernel), super::SentRig::default());
                doc.set_motion_host(Arc::new(Beside(std::sync::Mutex::new(beside), Default::default())));
            }
            let holes = HoleAlignmentRequest::default();
            [
                AssemblyCheck::Interference(CheckRequest::default()),
                AssemblyCheck::Interference(CheckRequest { clearance: Some(500.0), ..CheckRequest::default() }),
                AssemblyCheck::Interference(CheckRequest { clearance: Some(-1.0), ..CheckRequest::default() }),
                AssemblyCheck::Holes(holes),
            ]
            .map(|check| {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
                doc.begin_check(check).unwrap();
                loop {
                    if let Some(found) = doc.poll_check() {
                        let mut found = found.unwrap().0;
                        // Each call has blocks of its own.
                        if let AssemblyChecked::Interference(Ok(report)) = &mut found {
                            report.parts.iter_mut().for_each(|part| part.document = same);
                        }
                        break found;
                    }
                    assert!(std::time::Instant::now() < until, "the check never ended");
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            })
        };
        assert_eq!(checked(true), checked(false));
    }

    /// The browser's route for guarded drags, clashes and playing: the assembly goes to the worker
    /// with edits no file has, and what comes back is what a thread of the desktop finds.
    #[test]
    fn a_motion_checked_by_the_worker_is_the_one_the_desktop_checks() {
        use glam::DVec3;
        use soliddraft_assembly::{CameraKey, Placement, TimelineEdit};
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));

        let hosted = |host: bool| {
            // Its own, as one solved already is not solved again.
            let (mut doc, ids) = crate::interference::motion::tests::driven_blocks();
            assert!(!doc.motion_solved().whole);
            if host {
                let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
                let beside = (Host::new(kernel), super::SentRig::default());
                doc.set_motion_host(Arc::new(Beside(std::sync::Mutex::new(beside), sent.clone())));
            }
            let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
            let wait = || {
                assert!(std::time::Instant::now() < until, "the check never ended");
                std::thread::sleep(std::time::Duration::from_millis(2));
            };
            doc.begin_motion().unwrap();
            while doc.motion_solved().working {
                doc.poll_motion().unwrap();
                wait();
            }
            let solved = doc.motion_solved();
            assert!(solved.whole && solved.stops.is_none(), "{solved:?}");
            let middle = doc.place_at(0.5).unwrap();
            // A view is no part of the motion: a key of it leaves what is solved.
            let view = CameraKey { time: 0.0, target: [0.0; 3], distance: 900.0, yaw: 0.0, pitch: 30.0 };
            doc.edit_timeline(&TimelineEdit { camera: Some(vec![view]), ..TimelineEdit::default() }).unwrap();
            assert_eq!(doc.motion_solved(), solved);
            assert!(doc.undo());
            doc.begin_clashes().unwrap();
            let clashes = loop {
                match doc.poll_clashes() {
                    Some(found) => break found.unwrap(),
                    None => wait(),
                }
            };
            doc.delete_mate("Height").unwrap();
            doc.begin_guarded_drag(ids[1].into(), None).unwrap();
            for z in [300.0, 0.0] {
                doc.preview_drag(Placement::translation(DVec3::Z * z)).unwrap();
                while doc.drag_pending() {
                    doc.poll_drag();
                    wait();
                }
            }
            let report = doc.drag_report().unwrap().clone();
            let row = doc.table().find(&ids[1].into()).unwrap();
            let stopped = doc.table().world(row);
            doc.cancel_drag();
            assert!(doc.undo());
            (clashes, report, stopped, middle)
        };
        let desktop = hosted(false);
        let browser = hosted(true);
        assert_eq!(browser, desktop);
        // The solving, the clashes and the drag have the assembly sent once each, and the drag's
        // second move nothing more.
        let sent = sent.lock().unwrap();
        assert!(sent.len() == 4 && sent[..3].iter().all(|bytes| *bytes > 0) && sent[3] == 0, "{sent:?}");
        let (clashes, report, stopped, middle) = desktop;
        assert!((middle.parts[1].1.translation.z - 200.0).abs() < 1e-9, "{middle:?}");
        assert_eq!(clashes.clashes.len(), 1, "{clashes:?}");
        let clash = &clashes.clashes[0];
        assert!(clash.first > 0.0 && clash.last == 1.0, "{clash:?}");
        assert!(report.stopped && report.error.is_none(), "{report:?}");
        // The drag stops where the motion clashes: it is 400 a second.
        assert!((stopped.translation.z - 400.0 * (1.0 - clash.first)).abs() < 0.05, "{stopped:?} against {clash:?}");
    }

    /// The browser's route for what a mate buries: the worker moves it clear as a thread of the
    /// desktop does, and has the assembly sent once for all the values typed.
    #[test]
    fn a_part_a_mate_buries_is_moved_clear_by_the_worker_as_on_the_desktop() {
        use soliddraft_assembly::MateEdit;
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let moved = |host: bool| {
            let (mut doc, ids) = crate::interference::motion::tests::driven_blocks();
            doc.delete_mate("Right plane").unwrap();
            if host {
                let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
                let beside = (Host::new(kernel), super::SentRig::default());
                doc.set_motion_host(Arc::new(Beside(std::sync::Mutex::new(beside), sent.clone())));
            }
            doc.set_reach_beside(true);
            let row = doc.table().find(&ids[1].into()).unwrap();
            let found = ["1 mm", "1.5 mm"].map(|height| {
                let sink = [("Height".to_owned(), MateEdit::Distance(height.into()))];
                doc.preview(|doc| doc.edit_mates(&sink)).unwrap();
                let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
                while doc.reach_pending() {
                    assert!(std::time::Instant::now() < until, "the answer never came");
                    doc.poll_reach();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                (doc.reach().clone(), doc.table().world(row))
            });
            doc.accept_preview().unwrap();
            (found, doc.assembly().component(ids[1]).unwrap().placement)
        };
        let desktop = moved(false);
        assert_eq!(moved(true), desktop);
        let ([(reach, at), _], kept) = &desktop;
        assert!(reach.cleared.len() == 1 && at.translation.x.abs() > 1.0, "{desktop:?}");
        assert!(kept.translation.x.abs() > 1.0, "{desktop:?}");
        let sent = sent.lock().unwrap();
        assert!(sent.len() == 2 && sent[0] > 0 && sent[1] == 0, "{sent:?}");
    }

    /// What the user reads when the worker fails reaches the screen as written, and a part
    /// the worker cannot read is its failure, not a refusal of the job.
    #[test]
    fn worker_failures_are_told_in_plain_words() {
        for said in [UPDATED, STOPPED, NOT_STARTED] {
            assert_eq!(crate::geometry_message::for_user(said), said);
            assert!(!said.contains("kernel") && !said.contains("worker"), "{said}");
        }
        let job = Job::MassProperties { feature: model::FeatureId(1) };
        let mut host = Host::new(Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
        let failed = host.run(b"not a part", &job).unwrap_err();
        assert!(failed.starts_with(OWN_FAILURE), "{failed}");
    }

    #[test]
    fn jobs_round_trip_as_the_worker_reads_them() {
        let job = Job::MassProperties { feature: model::FeatureId(3) };
        let header = serde_json::to_string(&job).unwrap();
        assert_eq!(header, r#"{"job":"mass_properties","feature":3}"#);
        assert_eq!(serde_json::from_str::<Job>(&header).unwrap(), job);
    }

    /// A curve change in the browser: the worker samples the bodies the page already
    /// holds at the new setting, and the page shows them without sampling them again.
    #[test]
    fn a_remesh_hands_its_meshes_to_bodies_the_page_already_holds() {
        use crate::graphics::{CurvedSurfaces, body_mesh_levels};

        let part = include_bytes!("../../../site/parts/bracket.dwprt").to_vec();
        let worker = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let page = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut host = Host::new(worker.clone());
        host.run(&part, &Job::Build { edit: None, level: Default::default(), curved_surfaces: None, checked: false })
            .unwrap();
        page.offer_builds(1, &host.take_hand_over().unwrap()).unwrap();
        let opened = model::Document::from_bytes(&part, page.clone()).unwrap();

        let choice = Some(CurvedSurfaces::Ultra);
        host.run(&part, &Job::Remesh { curved_surfaces: choice, checked: false }).unwrap();
        page.offer_builds(1, &host.take_hand_over().unwrap()).unwrap();
        let sampled = page.fresh_previews();
        let mut levels = 0;
        for (_, body) in opened.live_bodies() {
            let topology = page.topology(body).unwrap();
            for params in body_mesh_levels(choice, &opened.settings().viewport, &topology).all() {
                page.preview(body, params).unwrap();
                page.preview_edges(body, params).unwrap();
                levels += 1;
            }
        }
        assert!(levels > 0);
        assert_eq!(page.fresh_previews(), sampled, "the page sampled no level the worker had made");
    }
}
