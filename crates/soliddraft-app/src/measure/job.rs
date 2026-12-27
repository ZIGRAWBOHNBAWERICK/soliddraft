//! Reading picks beside the window: a component's part rebuilt from its file, the face or edge
//! of it that was drawn, and the kernel asked about the pair. The window shows what it knows from the
//! drawn shapes meanwhile. Dropping a [`Job`] ends its work.
//!
//! The desktop reads on a thread. The browser sends the parts' files to a worker with its own
//! kernel ([`Task`]), which keeps the last few parts it built.
//!
//! What was clicked is known by how it was drawn, never by how near it lies to anything. The
//! rebuilt part is drawn again with the body and face behind each piece ([`Drawn`]), and the
//! same part is always drawn the same: the piece with the very same triangles is the one. A
//! picture an older kernel made may differ. Then a face is known by its lasting name, and
//! anything else stays as it is drawn, which says "about".

use super::session::Spot;
use super::thing::{Sizes, Stand, Thing};
use serde::{Deserialize, Serialize};
use soliddraft_assembly::{DefinitionIndex, ExactInput, KernelSource};
use soliddraft_kernel_api::{BodyId, Kernel, MeasuredEntity, MeasuredShape, PairReading, Vec3, VertexId, read_things};
use soliddraft_model::{Document as Part, display::Drawn};
use soliddraft_tessellation::{Level, Quality};
use std::sync::{Arc, Mutex, mpsc};

/// Where a thing can be read from.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the worker builds parts on a kernel of its own"))]
pub(super) enum Home {
    /// Its own body, which a kernel holds: the thing says where.
    Held,
    /// A component's part, still to be built from its file.
    /// `quality` is what the assembly draws it at, when that is not its own.
    Part { definition: DefinitionIndex, input: ExactInput, kernel: Arc<dyn Kernel>, quality: Option<Quality> },
    /// Nowhere: it is only drawn.
    Drawn,
}

/// One of the things to read.
pub(super) struct Side {
    pub home: Home,
    pub picture: Picture,
    /// What is known of it so far.
    pub thing: Arc<Thing>,
    pub stand: Stand,
}

/// How a component's face, edge or corner was drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Picture {
    pub spot: Spot,
    /// Its triangles or segments, in the part's own frame. A corner's are those of an edge
    /// that ends there.
    pub samples: Vec<[Vec3; 3]>,
    /// The face's lasting name, or empty.
    pub name: String,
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

/// The part drawn as the assembly draws it, with what each piece is. A lattice has no body a
/// face belongs to.
fn drawn(part: &Part, quality: Option<Quality>) -> Option<Drawn> {
    if part.active_field().is_some() {
        return None;
    }
    part.drawn(&quality.unwrap_or(part.settings().viewport), Level::Standard)?.ok()
}

/// The body and face, edge or corner of the part that is drawn as `picture` is.
fn identify(part: &Part, drawn: &Drawn, picture: &Picture) -> Option<(BodyId, MeasuredEntity)> {
    // Drawn coordinates are of 32 bits, which a trip as text keeps.
    let same = |spot: Spot| {
        let samples = super::components::drawn(&drawn.mesh, spot);
        let bits = |p: &Vec3| [p.x, p.y, p.z].map(|c| (c as f32).to_bits());
        samples.len() == picture.samples.len()
            && samples.iter().flatten().zip(picture.samples.iter().flatten()).all(|(a, b)| bits(a) == bits(b))
    };
    match picture.spot {
        Spot::Face(_) => {
            let faces = || 0..drawn.faces.len();
            let named = |i: &usize| !picture.name.is_empty() && drawn.mesh.faces[*i].name == picture.name;
            let found = faces().find(|i| same(Spot::Face(*i as u32))).or_else(|| {
                let mut named = faces().filter(named);
                named.next().filter(|_| named.next().is_none())
            });
            let (body, face) = drawn.faces[found?];
            Some((body, MeasuredEntity::Face(face)))
        }
        Spot::Edge(_) | Spot::Corner { .. } => {
            let (body, edge) = drawn.edges[(0..drawn.edges.len()).find(|i| same(Spot::Edge(*i as u32)))?];
            let Spot::Corner { at, .. } = picture.spot else { return Some((body, MeasuredEntity::Edge(edge))) };
            // The end of that edge the corner was drawn at.
            let topology = part.kernel().topology(body).ok()?;
            let ends = topology.edge(edge)?.vertices.iter().filter_map(|v| topology.vertex(*v));
            let end = ends.min_by(|a, b| a.position.distance(at).total_cmp(&b.position.distance(at)))?;
            Some((body, MeasuredEntity::Vertex(end.id)))
        }
    }
}

/// The thing as its own part holds it, found by its picture.
fn own(part: &Part, drawn: &Drawn, picture: &Picture, thing: &Thing) -> Option<Thing> {
    let (body, entity) = identify(part, drawn, picture)?;
    let mut own = Thing::of(part.kernel(), body, entity, thing.title.clone()).ok()?;
    if !own.sizes.point {
        own.shape.near = thing.shape.near;
    }
    Some(own)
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
    let mut pictures: Vec<(DefinitionIndex, Option<Drawn>)> = Vec::new();
    let mut things = Vec::new();
    for side in &sides {
        let Home::Part { definition, input, kernel, quality } = &side.home else {
            things.push(side.thing.clone());
            continue;
        };
        let part = match built.iter().find(|(known, ..)| known == definition) {
            Some((_, part, _)) => Some(part.clone()),
            None => input.build(&KernelSource::new(kernel.clone())).ok().inspect(|part| {
                built.push((*definition, part.clone(), kernel.clone()));
            }),
        };
        let found = part.and_then(|part| {
            // A copy to read from, so that the window never waits for this part.
            let part = part.lock().expect("the part lock").fork();
            if !pictures.iter().any(|(known, _)| known == definition) {
                pictures.push((*definition, drawn(&part, *quality)));
            }
            let (_, drawn) = pictures.iter().find(|(known, _)| known == definition)?;
            own(&part, drawn.as_ref()?, &side.picture, &side.thing)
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
    quality: Option<Quality>,
    configuration: Option<soliddraft_document::ConfigurationId>,
    cuts: Vec<soliddraft_model::Feature>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TaskSide {
    /// Its part, by place in `parts`.
    part: Option<usize>,
    seen: Seen,
    shape: MeasuredShape,
    stand: Stand,
}

/// What the page knows a thing by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Seen {
    /// How a component's was drawn.
    Picture(Picture),
    /// The open part's own: its place among the faces, edges or corners of its body. The same
    /// file builds the same part, in the same order.
    Listed(Listed),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Listed {
    Face(usize),
    Edge(usize),
    Vertex(usize),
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
    part: Part,
    drawn: Option<Drawn>,
}

impl KeptPart {
    fn thing(&self, seen: &Seen, page: &Thing) -> Option<Thing> {
        match seen {
            Seen::Picture(picture) => own(&self.part, self.drawn.as_ref()?, picture, page),
            Seen::Listed(listed) => self.part.live_bodies().into_iter().find_map(|(_, body)| {
                let topology = self.part.kernel().topology(body).ok()?;
                let entity = match *listed {
                    Listed::Face(i) => MeasuredEntity::Face(topology.faces.get(i)?.id),
                    Listed::Edge(i) => MeasuredEntity::Edge(topology.edges.get(i)?.id),
                    Listed::Vertex(i) => MeasuredEntity::Vertex(topology.vertices.get(i)?.id),
                };
                let mut own = Thing::of(self.part.kernel(), body, entity, page.title.clone()).ok()?;
                own.shape.near = page.shape.near;
                // Of a part with several bodies, the one with this very shape there.
                let same = |a: &Vec3, b: &Vec3| a.distance(*b) <= 1e-12 * (1.0 + a.length());
                let (own_samples, samples) = (own.shape.samples.iter().flatten(), page.shape.samples.iter().flatten());
                let all = own.shape.samples.len() == page.shape.samples.len();
                (all && own_samples.zip(samples).all(|(a, b)| same(a, b))).then_some(own)
            }),
        }
    }
}

impl Kept {
    /// How many parts are kept.
    const PARTS: usize = 4;

    /// Builds the part, unless it is kept, and keeps it as the last.
    fn build(&mut self, kernel: &Arc<dyn Kernel>, asked: &TaskPart, bytes: &[u8]) -> Result<(), String> {
        let known = self.0.iter().position(|kept| kept.asked == *asked && kept.file == bytes);
        if let Some(at) = known {
            let kept = self.0.remove(at);
            self.0.push(kept);
            return Ok(());
        }
        let input = ExactInput::File {
            bytes: bytes.to_vec(),
            configuration: asked.configuration.clone(),
            cuts: Arc::new(asked.cuts.clone()),
        };
        let part = input.build(&KernelSource::new(kernel.clone()))?;
        let part = part.lock().expect("the part lock").fork();
        let drawn = drawn(&part, asked.quality);
        if self.0.len() == Self::PARTS {
            self.0.remove(0);
        }
        self.0.push(KeptPart { asked: asked.clone(), file: bytes.to_vec(), part, drawn });
        Ok(())
    }

    /// The part of `asked` and `bytes`, when it is kept.
    fn find(&self, asked: &TaskPart, bytes: &[u8]) -> Option<&KeptPart> {
        self.0.iter().find(|kept| kept.asked == *asked && kept.file == bytes)
    }

    /// The worker's half: answers `task` on `kernel`, with the parts' files in `files`.
    pub fn answer(&mut self, kernel: &Arc<dyn Kernel>, files: &[u8], task: &Task) -> Result<serde_json::Value, String> {
        let mut parts = Vec::new();
        let mut from = 0;
        for part in &task.parts {
            let file = files.get(from..from + part.bytes).ok_or("a part's file is cut short")?;
            from += part.bytes;
            // One that cannot be built leaves its thing as it is drawn.
            let _ = self.build(kernel, part, file);
            parts.push((part, file));
        }
        let mut told = Vec::new();
        let mut things = Vec::new();
        for side in &task.sides {
            let entity = match &side.seen {
                Seen::Picture(picture) => picture.spot.stand_in(),
                Seen::Listed(Listed::Face(_)) => Spot::Face(0).stand_in(),
                Seen::Listed(Listed::Edge(_)) => Spot::Edge(0).stand_in(),
                Seen::Listed(Listed::Vertex(_)) => MeasuredEntity::Vertex(VertexId::from_raw(0)),
            };
            let page = Thing::drawn(side.shape.clone(), entity, String::new());
            let part = side.part.and_then(|at| parts.get(at)).and_then(|(part, file)| self.find(part, file));
            let found = part.and_then(|part| part.thing(&side.seen, &page));
            told.push(found.as_ref().map(|thing| Known {
                shape: thing.shape.clone(),
                sizes: thing.sizes.clone(),
                outline: thing.outline.clone(),
            }));
            things.push(Arc::new(found.unwrap_or(page)));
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
                Home::Held => open().map(|bytes| (bytes, None, None, Vec::new())),
                Home::Part { input: ExactInput::File { bytes, configuration, cuts }, quality, .. } => {
                    Some((bytes.clone(), *quality, configuration.clone(), cuts.to_vec()))
                }
            };
            let seen = match &side.home {
                Home::Held => listed(&side.thing).map(Seen::Listed),
                Home::Drawn | Home::Part { .. } => None,
            };
            let part = file.map(|(bytes, quality, configuration, cuts)| {
                let part = TaskPart { bytes: bytes.len(), quality, configuration, cuts };
                let known = parts.iter().zip(&files).position(|(p, f)| *p == part && *f == bytes);
                known.unwrap_or_else(|| {
                    parts.push(part);
                    files.push(bytes);
                    parts.len() - 1
                })
            });
            let seen = seen.unwrap_or_else(|| Seen::Picture(side.picture.clone()));
            TaskSide { part, seen, shape: side.thing.shape.clone(), stand: side.stand }
        })
        .collect();
    (Task { parts, sides }, files.concat())
}

/// The place of a thing's own face, edge or corner in its body's lists.
#[cfg(any(test, target_arch = "wasm32"))]
fn listed(thing: &Thing) -> Option<Listed> {
    let (kernel, body, entity) = thing.source.as_ref()?;
    let topology = kernel.topology(*body).ok()?;
    Some(match entity {
        MeasuredEntity::Face(id) => Listed::Face(topology.faces.iter().position(|f| f.id == *id)?),
        MeasuredEntity::Edge(id) => Listed::Edge(topology.edges.iter().position(|e| e.id == *id)?),
        MeasuredEntity::Vertex(id) => Listed::Vertex(topology.vertices.iter().position(|v| v.id == *id)?),
    })
}

/// A worker's answer to `sides`, as the page keeps it.
#[cfg(any(test, target_arch = "wasm32"))]
fn taken(sides: &[Arc<Thing>], told: serde_json::Value) -> Result<Found, String> {
    let told: Told = serde_json::from_value(told).map_err(|error| error.to_string())?;
    let things = sides.iter().zip(told.things).map(|(thing, known)| match known {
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
        let known: Vec<_> = sides.into_iter().map(|side| side.thing).collect();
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
    use crate::assembly_cuts::panel::tests::tool;
    use crate::state::AppState;
    use serde_json::json;
    use soliddraft_kernel_api::{Certainty, Form};

    /// A part drawn with these shapes, each a sketch on the top plane extruded into a body of
    /// its own, as its file.
    fn part(bodies: &[(serde_json::Value, f64)]) -> (Vec<u8>, Part) {
        let mut state = AppState::new(crate::startup::new_document());
        for (i, (shapes, depth)) in bodies.iter().enumerate() {
            tool(&mut state, "sketch", json!({ "plane": "top", "shapes": shapes }));
            let sketch = format!("Sketch{}", i + 1);
            tool(&mut state, "extrude", json!({ "sketch": sketch, "depth": depth, "flip": false, "merge": i == 0 }));
        }
        let model = state.doc.model();
        (model.to_bytes().unwrap(), model.fork())
    }

    fn round(diameter: f64) -> serde_json::Value {
        json!({ "shape": "circle", "center": [0, 0, 0], "diameter": diameter })
    }

    /// Every face of the part as an assembly draws it, from the file's own picture.
    fn pictures(file: &[u8]) -> Vec<Picture> {
        let (mesh, _) = soliddraft_model::display::read(file, Level::Standard).unwrap().expect("a saved picture");
        let faces = mesh.faces.iter().enumerate();
        let picture = |(i, face): (usize, &soliddraft_assembly::MeshFace)| {
            let spot = Spot::Face(i as u32);
            Picture { spot, samples: super::super::components::drawn(&mesh, spot), name: face.name.clone() }
        };
        faces.map(picture).collect()
    }

    fn as_drawn(picture: &Picture) -> Arc<Thing> {
        let entity = picture.spot.stand_in();
        Arc::new(Thing::drawn(super::super::thing::drawn_shape(picture.samples.clone(), entity), entity, "It".into()))
    }

    /// A pin in the hole of a block, both bodies of one part, with less between them than a
    /// picture is off by. Each drawn face reads as itself.
    #[test]
    fn a_drawn_face_is_its_own_bodys_however_near_another_lies() {
        let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
        for pin in [9.5, 9.96, 9.9998] {
            let (file, model) = part(&[(json!([block, round(10.0)]), 10.0), (json!([round(pin)]), 10.0)]);
            let drawn = drawn(&model, None).unwrap();
            let (mut discs, mut walls) = (0, Vec::new());
            for picture in pictures(&file) {
                let thing = own(&model, &drawn, &picture, &as_drawn(&picture)).expect("each face is found");
                let far = picture.samples.iter().flatten().map(|p| p.x.hypot(p.y)).fold(0.0, f64::max);
                match thing.shape.form {
                    // The pin's two ends are the only flat faces that stay inside the hole.
                    Form::Plane { .. } if far < 5.1 => {
                        discs += 1;
                        let area = std::f64::consts::PI * (pin / 2.0).powi(2);
                        assert!((thing.sizes.area.unwrap().value - area).abs() < 1e-3, "{pin}: {:?}", thing.sizes);
                        assert!(thing.sizes.radius.is_none());
                    }
                    Form::Cylinder { radius, .. } => walls.push(radius * 2.0),
                    _ => assert!(far > 20.0, "{pin}: {:?}", thing.shape.form),
                }
            }
            walls.sort_by(f64::total_cmp);
            assert_eq!(discs, 2, "{pin}");
            assert!((walls[0] - pin).abs() < 1e-9 && (walls[1] - 10.0).abs() < 1e-9, "{pin}: {walls:?}");
        }
    }

    /// A picture that is not drawn the same any more: a face is known by its lasting name, and
    /// an edge stays as it is drawn, however near its own edge lies.
    #[test]
    fn a_picture_that_differs_is_known_by_name_or_not_at_all() {
        let (file, model) = part(&[(json!([round(8.0)]), 30.0)]);
        let drawn = drawn(&model, None).unwrap();
        let mut off = pictures(&file).remove(0);
        let right = identify(&model, &drawn, &off).unwrap();
        off.samples[0][0].x += 1e-3;
        assert_eq!(identify(&model, &drawn, &off), Some(right));
        off.name.clear();
        assert_eq!(identify(&model, &drawn, &off), None);
        let spot = Spot::Edge(0);
        let samples = super::super::components::drawn(&drawn.mesh, spot);
        let mut edge = Picture { spot, samples, name: String::new() };
        assert!(identify(&model, &drawn, &edge).is_some());
        edge.samples[0][0].x += 1e-3;
        assert_eq!(identify(&model, &drawn, &edge), None);
    }

    /// The desktop's thread and the browser's worker give one answer: two shafts of radius 4
    /// stand 20 apart, so 12 is left between them.
    #[test]
    fn a_thread_and_a_worker_read_two_components_alike() {
        let (file, _) = part(&[(json!([round(8.0)]), 30.0)]);
        let side = |p: &Picture| p.samples.iter().flatten().any(|p| p.z < 1.0) && p.samples.len() > 40;
        let wall = |p: &&Picture| side(p) && p.samples.iter().flatten().any(|p| p.z > 29.0);
        let all = pictures(&file);
        let picture = all.iter().find(wall).expect("the shaft's side");
        let kernel = crate::startup::kernel();
        let sides = || -> Vec<Side> {
            let input = || ExactInput::File { bytes: file.clone(), configuration: None, cuts: Arc::default() };
            [[0.0; 3], [20.0, 0.0, 0.0]]
                .into_iter()
                .enumerate()
                .map(|(i, translation)| Side {
                    home: Home::Part {
                        definition: DefinitionIndex(i as u32),
                        input: input(),
                        kernel: kernel.clone(),
                        quality: None,
                    },
                    picture: picture.clone(),
                    thing: as_drawn(picture),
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
        let known: Vec<_> = sides().into_iter().map(|side| side.thing).collect();
        let there = taken(&known, there).unwrap();
        for found in [here, there] {
            let reading = found.reading.unwrap();
            assert!((reading.distance.value - 12.0).abs() < 1e-9 && !reading.is_open(), "{reading:?}");
            assert_ne!(reading.distance.certainty, Certainty::Approximate);
            assert!((reading.centre.unwrap().value - 20.0).abs() < 1e-9, "{reading:?}");
            assert!((found.things[0].sizes.radius.unwrap().value - 4.0).abs() < 1e-9);
        }
    }

    /// The open part's own faces go to a worker by their place in their body, which a part of
    /// several bodies has more than once.
    #[test]
    fn a_worker_finds_the_open_parts_faces_on_the_right_body() {
        let (file, model) = part(&[(json!([round(8.0)]), 30.0), (json!([round(5.0)]), 40.0)]);
        let bodies = model.live_bodies();
        assert_eq!(bodies.len(), 2);
        for (_, body) in bodies {
            let kernel = model.kernel();
            let topology = kernel.topology(body).unwrap();
            for face in &topology.faces {
                let thing = Thing::of(kernel, body, MeasuredEntity::Face(face.id), "It".into()).unwrap();
                let picture = Picture { spot: Spot::Face(0), samples: Vec::new(), name: String::new() };
                let (area, thing) = (thing.sizes.area.unwrap().value, Arc::new(thing));
                let side = Side { home: Home::Held, picture, thing: thing.clone(), stand: Stand::default() };
                let (task, files) = task(&[side], || Some(file.clone()));
                let told = Kept::default().answer(&crate::startup::kernel(), &files, &task).unwrap();
                let told: Told = serde_json::from_value(told).unwrap();
                let known = told.things[0].as_ref().expect("the worker finds it");
                assert!((known.sizes.area.unwrap().value - area).abs() < 1e-9);
            }
        }
    }

    /// Letting go of a question stops its work, and no answer of it arrives.
    #[test]
    fn a_question_let_go_of_stops() {
        let (file, _) = part(&[(json!([round(8.0)]), 30.0)]);
        let picture = pictures(&file).remove(0);
        let thing = as_drawn(&picture);
        let side = Side { home: Home::Drawn, picture, thing, stand: Stand::default() };
        let job = start(vec![side], || None, crate::startup::kernel(), &egui::Context::default()).unwrap();
        let interrupt = job.interrupt.clone();
        drop(job);
        assert!(interrupt.stopped());
    }
}
