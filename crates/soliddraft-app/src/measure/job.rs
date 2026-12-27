//! Reading picks beside the window: a component's part rebuilt from its file, its own face or
//! edge found, and the kernel asked about the pair. The window shows what it knows from the
//! drawn shapes meanwhile. Dropping a [`Job`] ends its work.
//!
//! The desktop reads on a thread. The browser sends the parts' files to a worker with its own
//! kernel ([`Task`]), which keeps the last few parts it built.

use super::session::Spot;
use super::thing::{Sizes, Stand, Thing};
use serde::{Deserialize, Serialize};
use soliddraft_assembly::{DefinitionIndex, ExactInput, KernelSource};
use soliddraft_kernel_api::{BodyId, Kernel, MeasuredShape, PairReading, Vec3, read_things};
use soliddraft_model::Document as Part;
use std::sync::{Arc, Mutex, mpsc};

/// Where a thing can be read from.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the worker builds parts on a kernel of its own"))]
pub(super) enum Home {
    /// Its own body, which a kernel holds: the thing says where.
    Held,
    /// A component's part, still to be built from its file.
    Part { definition: DefinitionIndex, input: ExactInput, kernel: Arc<dyn Kernel> },
    /// Nowhere: it is only drawn.
    Drawn,
}

/// One of the things to read.
pub(super) struct Side {
    pub home: Home,
    pub spot: Spot,
    /// What is known of it so far.
    pub thing: Arc<Thing>,
    pub stand: Stand,
}

/// A component's part, built for this question or before it.
pub(super) type Built = (DefinitionIndex, Arc<Mutex<Part>>, Arc<dyn Kernel>);

/// What was found.
pub(super) struct Found {
    /// Each thing as its own part holds it, or as it was known.
    pub things: Vec<Arc<Thing>>,
    /// What lies between two of them.
    pub reading: Option<PairReading>,
    /// The parts built on the window's own kernel, for the next question.
    pub built: Vec<Built>,
}

/// The thing drawn as `thing` is, on one of `bodies` of its own part.
fn own(kernel: &Arc<dyn Kernel>, bodies: &[BodyId], spot: Spot, thing: &Thing) -> Option<Thing> {
    let mut own = bodies.iter().find_map(|body| {
        let entity = super::components::own_entity(&**kernel, *body, spot, &thing.shape.samples)?;
        Thing::of(kernel, *body, entity, thing.title.clone()).ok()
    })?;
    if !own.sizes.point {
        own.shape.near = thing.shape.near;
    }
    Some(own)
}

/// The bodies of a part to look for a thing on. A lattice has none a face belongs to.
fn bodies(part: &Part) -> Vec<BodyId> {
    if part.active_field().is_some() {
        return Vec::new();
    }
    part.live_bodies().into_iter().map(|(_, body)| body).collect()
}

/// What lies between two things where they stand, with their kernel when it holds both.
fn between(things: &[Arc<Thing>], stands: &[Stand]) -> Option<PairReading> {
    let ([a, b], [s, t]) = (things, stands) else { return None };
    read_things(&a.placed(*s), &b.placed(*t))
}

/// Reads the sides on this thread.
#[cfg(any(test, not(target_arch = "wasm32")))]
fn read(sides: Vec<Side>) -> Found {
    let mut built: Vec<Built> = Vec::new();
    let mut things = Vec::new();
    for side in &sides {
        let part = match &side.home {
            Home::Part { definition, input, kernel } => match built.iter().find(|(known, ..)| known == definition) {
                Some((_, part, _)) => Some(part.clone()),
                None => input.build(&KernelSource::new(kernel.clone())).ok().inspect(|part| {
                    built.push((*definition, part.clone(), kernel.clone()));
                }),
            },
            Home::Held | Home::Drawn => None,
        };
        let found = part.and_then(|part| {
            let (kernel, bodies) = {
                let part = part.lock().expect("the part lock");
                (part.kernel().clone(), bodies(&part))
            };
            own(&kernel, &bodies, side.spot, &side.thing)
        });
        things.push(found.map_or_else(|| side.thing.clone(), Arc::new));
    }
    let stands: Vec<_> = sides.iter().map(|side| side.stand).collect();
    Found { reading: between(&things, &stands), things, built }
}

/// A question being worked out.
pub(super) struct Job {
    answer: mpsc::Receiver<Found>,
    #[cfg(not(target_arch = "wasm32"))]
    interrupt: soliddraft_kernel_api::Interrupt,
    /// Which question it is to the worker.
    #[cfg(target_arch = "wasm32")]
    asked: u64,
}

/// What a look at a [`Job`] gives.
pub(super) enum Look {
    Working,
    Found(Box<Found>),
    /// It ended without an answer.
    Ended,
}

impl Job {
    pub fn look(&self) -> Look {
        match self.answer.try_recv() {
            Ok(found) => Look::Found(Box::new(found)),
            Err(mpsc::TryRecvError::Empty) => Look::Working,
            Err(mpsc::TryRecvError::Disconnected) => Look::Ended,
        }
    }

    /// Waits a moment too short to notice, so that an answer which is quick shows at once.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn first_look(&self) -> Look {
        match self.answer.recv_timeout(std::time::Duration::from_millis(30)) {
            Ok(found) => Look::Found(Box::new(found)),
            Err(mpsc::RecvTimeoutError::Timeout) => Look::Working,
            Err(mpsc::RecvTimeoutError::Disconnected) => Look::Ended,
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn first_look(&self) -> Look {
        self.look()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Job {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

/// Starts reading `sides`. `open` gives the open part's file, which only the browser needs.
/// `None` when no worker could start: what is drawn stays the answer.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn start(
    sides: Vec<Side>,
    _open: impl Fn() -> Option<Vec<u8>>,
    _kernel: Arc<dyn Kernel>,
    ctx: &egui::Context,
) -> Option<Job> {
    let interrupt = soliddraft_kernel_api::Interrupt::within_limits();
    let (send, answer) = mpsc::channel();
    let (stopper, ctx) = (interrupt.clone(), ctx.clone());
    let work = move || {
        let found = stopper.run(|| read(sides));
        // A stopped reading found less than there is.
        if !stopper.stopped() {
            let _ = send.send(found);
            ctx.request_repaint();
        }
    };
    std::thread::Builder::new().name("measure".into()).spawn(work).ok()?;
    Some(Job { answer, interrupt })
}

/// A question for a worker. The parts' files travel beside it, one after the other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    parts: Vec<TaskPart>,
    sides: Vec<TaskSide>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TaskPart {
    /// The length of its file.
    bytes: usize,
    configuration: Option<soliddraft_document::ConfigurationId>,
    cuts: Vec<soliddraft_model::Feature>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TaskSide {
    /// Its part, by place in `parts`.
    part: Option<usize>,
    spot: Spot,
    shape: MeasuredShape,
    stand: Stand,
}

/// A thing as a worker found it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Known {
    shape: MeasuredShape,
    sizes: Sizes,
    outline: Vec<[Vec3; 2]>,
}

/// What a worker answers: each thing it found on its own part, and what lies between two.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Told {
    things: Vec<Option<Known>>,
    reading: Option<PairReading>,
}

/// The parts a worker built for its last questions.
#[derive(Default)]
pub(crate) struct Kept(Vec<KeptPart>);

struct KeptPart {
    asked: TaskPart,
    file: Vec<u8>,
    part: Arc<Mutex<Part>>,
}

impl Kept {
    /// How many parts are kept.
    const PARTS: usize = 4;

    fn part(&mut self, kernel: &Arc<dyn Kernel>, wanted: &TaskPart, bytes: &[u8]) -> Result<Arc<Mutex<Part>>, String> {
        let known = self.0.iter().position(|kept| kept.asked == *wanted && kept.file == bytes);
        if let Some(at) = known {
            let kept = self.0.remove(at);
            self.0.push(kept);
        } else {
            let input = ExactInput::File {
                bytes: bytes.to_vec(),
                configuration: wanted.configuration.clone(),
                cuts: Arc::new(wanted.cuts.clone()),
            };
            let part = input.build(&KernelSource::new(kernel.clone()))?;
            if self.0.len() == Self::PARTS {
                self.0.remove(0);
            }
            self.0.push(KeptPart { asked: wanted.clone(), file: bytes.to_vec(), part });
        }
        Ok(self.0.last().expect("the part was just kept").part.clone())
    }

    /// The worker's half: answers `task` on `kernel`, with the parts' files in `files`.
    pub fn answer(&mut self, kernel: &Arc<dyn Kernel>, files: &[u8], task: &Task) -> Result<serde_json::Value, String> {
        let mut parts = Vec::new();
        let mut from = 0;
        for part in &task.parts {
            let file = files.get(from..from + part.bytes).ok_or("a part's file is cut short")?;
            from += part.bytes;
            parts.push(self.part(kernel, part, file).ok());
        }
        let mut told = Vec::new();
        let mut things = Vec::new();
        for side in &task.sides {
            let entity = side.spot.stand_in();
            let drawn = Thing::drawn(side.shape.clone(), entity, String::new());
            let part = side.part.and_then(|at| parts.get(at)?.clone());
            let found = part.and_then(|part| {
                let bodies = bodies(&part.lock().expect("the part lock"));
                own(kernel, &bodies, side.spot, &drawn)
            });
            told.push(found.as_ref().map(|thing| Known {
                shape: thing.shape.clone(),
                sizes: thing.sizes.clone(),
                outline: thing.outline.clone(),
            }));
            things.push(Arc::new(found.unwrap_or(drawn)));
        }
        let stands: Vec<_> = task.sides.iter().map(|side| side.stand).collect();
        let told = Told { things: told, reading: between(&things, &stands) };
        serde_json::to_value(told).map_err(|error| error.to_string())
    }
}

/// The question as it is sent to a worker, with the parts' files. `open` gives the open
/// part's.
#[cfg(any(test, target_arch = "wasm32"))]
fn task(sides: &[Side], open: impl Fn() -> Option<Vec<u8>>) -> (Task, Vec<u8>) {
    let (mut parts, mut files): (Vec<TaskPart>, Vec<Vec<u8>>) = Default::default();
    let sides = sides
        .iter()
        .map(|side| {
            let file = match &side.home {
                // The browser always asks for a part's file.
                Home::Drawn | Home::Part { input: ExactInput::Built(_), .. } => None,
                Home::Held => open().map(|bytes| (bytes, None, Vec::new())),
                Home::Part { input: ExactInput::File { bytes, configuration, cuts }, .. } => {
                    Some((bytes.clone(), configuration.clone(), cuts.to_vec()))
                }
            };
            let part = file.map(|(bytes, configuration, cuts)| {
                let part = TaskPart { bytes: bytes.len(), configuration, cuts };
                let known = parts.iter().zip(&files).position(|(p, f)| *p == part && *f == bytes);
                known.unwrap_or_else(|| {
                    parts.push(part);
                    files.push(bytes);
                    parts.len() - 1
                })
            });
            TaskSide { part, spot: side.spot, shape: side.thing.shape.clone(), stand: side.stand }
        })
        .collect();
    (Task { parts, sides }, files.concat())
}

/// A worker's answer to `sides`, as the page keeps it.
#[cfg(any(test, target_arch = "wasm32"))]
fn taken(sides: &[(Arc<Thing>, Spot)], told: serde_json::Value) -> Result<Found, String> {
    let told: Told = serde_json::from_value(told).map_err(|error| error.to_string())?;
    let things = sides.iter().zip(told.things).map(|((thing, _), known)| match known {
        None => thing.clone(),
        Some(Known { shape, sizes, outline }) => Arc::new(Thing { shape, sizes, outline, ..(**thing).clone() }),
    });
    Ok(Found { things: things.collect(), reading: told.reading, built: Vec::new() })
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use crate::kernel_worker::OwnWorker;
    use std::cell::RefCell;

    thread_local! {
        /// The worker that reads, with the parts it keeps.
        static WORKER: RefCell<Option<OwnWorker>> = const { RefCell::new(None) };
        /// The question it works on.
        static ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        static BUSY: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }

    /// Ends the worker, and with it what it works on and keeps.
    pub fn end() {
        BUSY.set(None);
        let worker = WORKER.take();
        drop(worker);
    }

    pub fn start(
        sides: Vec<Side>,
        open: impl Fn() -> Option<Vec<u8>>,
        kernel: Arc<dyn Kernel>,
        ctx: &egui::Context,
    ) -> Option<Job> {
        // A worker cannot be stopped inside a question, so one still asked goes with it.
        if BUSY.get().is_some() {
            end();
        }
        let (task, files) = task(&sides, open);
        let worker = match WORKER.take().filter(|worker| !worker.stopped()) {
            Some(worker) => worker,
            None => OwnWorker::new(kernel).ok()?,
        };
        let asked = ASKED.replace(ASKED.get() + 1);
        let (send, answer) = mpsc::channel();
        let known: Vec<_> = sides.into_iter().map(|side| (side.thing, side.spot)).collect();
        let job = crate::kernel_worker::Job::Measure { task };
        let sent = worker.submit(files, &job, ctx, move |told| {
            if BUSY.get() == Some(asked) {
                BUSY.set(None);
            }
            if let Ok(found) = told.and_then(|told| taken(&known, told)) {
                let _ = send.send(found);
            }
        });
        sent.ok()?;
        BUSY.set(Some(asked));
        WORKER.set(Some(worker));
        Some(Job { answer, asked })
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if BUSY.get() == Some(self.asked) {
                end();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) use browser::{end, start};

/// Lets go of the worker, once Measure closes.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn end() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Command, ExtrudeParams, ProfileKind};
    use soliddraft_kernel_api::{Certainty, MeasuredEntity, SurfaceKind};

    /// A shaft of radius 4 and length 30 as a part file, and its side as it is drawn.
    fn shaft() -> (Vec<u8>, Thing) {
        let mut doc = crate::startup::new_document();
        let profile = ProfileKind::Circle { diameter: 8.0 };
        let params = ExtrudeParams { profile, depth: 30.0, ..Default::default() };
        doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        let body = doc.model().body().unwrap();
        let kernel = doc.kernel().clone();
        let side = kernel.topology(body).unwrap().faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap().id;
        let shape = kernel.measured_shape(body, MeasuredEntity::Face(side), false).unwrap();
        let drawn = super::super::thing::drawn_shape(shape.samples, MeasuredEntity::Face(side));
        let thing = Thing::drawn(drawn, MeasuredEntity::Face(side), "Shaft".into());
        (doc.model().to_bytes().unwrap(), thing)
    }

    /// The desktop's thread and the browser's worker give one answer: two shafts of radius 4
    /// stand 20 apart, so 12 is left between them.
    #[test]
    fn a_thread_and_a_worker_read_two_components_alike() {
        let (file, thing) = shaft();
        let thing = Arc::new(thing);
        let kernel = crate::startup::kernel();
        let sides = || -> Vec<Side> {
            let input = || ExactInput::File { bytes: file.clone(), configuration: None, cuts: Arc::default() };
            [[0.0; 3], [20.0, 0.0, 0.0]]
                .into_iter()
                .enumerate()
                .map(|(i, translation)| Side {
                    home: Home::Part { definition: DefinitionIndex(i as u32), input: input(), kernel: kernel.clone() },
                    spot: Spot::Face(0),
                    thing: thing.clone(),
                    stand: Stand { translation, ..Stand::default() },
                })
                .collect()
        };
        let here = read(sides());
        assert_eq!(here.built.len(), 2);
        let (task, files) = task(&sides(), || None);
        assert_eq!(files.len(), file.len(), "one part is sent once");
        let task: Task = serde_json::from_str(&serde_json::to_string(&task).unwrap()).unwrap();
        let mut kept = Kept::default();
        let there = kept.answer(&crate::startup::kernel(), &files, &task).unwrap();
        kept.answer(&crate::startup::kernel(), &files, &task).unwrap();
        assert_eq!(kept.0.len(), 1, "the part is built once");
        let known: Vec<_> = sides().into_iter().map(|side| (side.thing, side.spot)).collect();
        let there = taken(&known, there).unwrap();
        for found in [here, there] {
            let reading = found.reading.unwrap();
            assert!((reading.distance.value - 12.0).abs() < 1e-9 && !reading.is_open(), "{reading:?}");
            assert_ne!(reading.distance.certainty, Certainty::Approximate);
            assert!((reading.centre.unwrap().value - 20.0).abs() < 1e-9, "{reading:?}");
            assert!((found.things[0].sizes.radius.unwrap().value - 4.0).abs() < 1e-9);
        }
    }

    /// Letting go of a question stops its work, and no answer of it arrives.
    #[test]
    fn a_question_let_go_of_stops() {
        let (_, thing) = shaft();
        let side = Side { home: Home::Drawn, spot: Spot::Face(0), thing: Arc::new(thing), stand: Stand::default() };
        let job = start(vec![side], || None, crate::startup::kernel(), &egui::Context::default()).unwrap();
        let interrupt = job.interrupt.clone();
        drop(job);
        assert!(interrupt.stopped());
    }
}
