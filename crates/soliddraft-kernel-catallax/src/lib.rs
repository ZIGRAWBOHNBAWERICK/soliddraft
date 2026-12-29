//! Catallax's application entry behind SolidDraft's existing kernel interface.
//!
//! Profiles are deferred recipe fragments, not sheet geometry. Each solid owns an
//! immutable Catallax application build. Legacy history is derived from Catallax's
//! origin sets; display estimates never decide topology or operation success.

mod approximate;
mod assembly_measure;
mod assembly_views;
mod body_relation;
mod checks;
mod construction;
mod convert;
mod diagnostics;
mod distance;
mod drawing_queries;
mod edge_control;
mod face_areas;
mod face_levels;
mod feature_pattern;
mod field_preview;
mod form;
mod frames;
pub mod gpu_preview;
mod identity;
mod iges;
mod import;
mod lattice;
mod loft;
mod measure;
mod native;
mod pieces;
mod pmi;
mod proof_clock;
mod recognition;
mod request;
mod scan;
mod scene_solid;
mod shape;
mod shell;
mod slopes;
mod step;
mod step_assembly;
mod sweep;

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use catallax_app::{Error, EvaluatedApplicationOutcome, NumericalApplicationBody};

mod evaluated;
mod handover;
#[cfg(feature = "numerical-stand-in")]
mod stand_in;
use catallax_mesh::{MeshOptions, PreviewMesh, PreviewOptions, preview_mesh_body};
use catallax_numbers::{Decider, Rational};
use catallax_recipe::StepId;
pub(crate) use evaluated::{AppBody, Exact};
use serde_json::{Value, json};
use soliddraft_kernel_api::*;

use request::RequestPolicy;
pub use request::{
    APP_REQUEST_WORK, APP_WORK_TARGET, EDIT_STOPGAP_WORK, MASS_WORK, RequestWork, with_request_allowance,
};

/// The pinned Catallax application entry revision.
pub const CATALLAX_REVISION: &str = "3d8a779e600f32ae3a42dc66ce544639d3ec6759";

/// An in-process Catallax backend. There is no global kernel state or kernel thread.
#[derive(Default)]
pub struct CatallaxKernel {
    state: Mutex<State>,
    diagnostics: Option<diagnostics::Diagnostics>,
    recent_areas: face_areas::Recent,
    /// The descriptions of the last GPU previews, for the points of picks on them.
    descriptions: gpu_preview::Recent,
    /// How the last cage's smooth faces are made, for the next one that only moves its points.
    form_layout: form::Recent,
}

#[derive(Clone, Copy)]
struct RebuildSource {
    kernel: *const CatallaxKernel,
    previous: BodyId,
    input: Option<BodyId>,
    after: u64,
}

thread_local! {
    static REBUILD_SOURCE: std::cell::Cell<Option<RebuildSource>> = const { std::cell::Cell::new(None) };
}

#[derive(Default)]
struct State {
    next: u64,
    bodies: BTreeMap<BodyId, Stored>,
    fields: BTreeMap<BodyId, Arc<lattice::Field>>,
    field_source_support: BTreeMap<BodyId, bool>,
    capture: bool,
    questions: Vec<Value>,
    /// Imported STEP sources by SHA-256. Catallax reads them again for every build
    /// that continues an imported body, even when the import itself is reused.
    files: BTreeMap<String, Arc<[u8]>>,
    /// The file and body each exact checkpoint of a tolerant import was made from, by the
    /// checkpoint's SHA-256.
    checkpoints: BTreeMap<String, (String, String)>,
    /// Default STEP admission shared by the file's body imports and repair preview, by the file's
    /// SHA-256 and the pose it is read in, with the largest share of work it is known to be the
    /// answer for.
    tolerant_imports: BTreeMap<String, (Arc<catallax_import::tolerant::opened::OpenedStep>, u64)>,
    /// Each admitted file's import evidence, shared by the records of its bodies. It
    /// runs to megabytes, so a copy per body is what made assemblies take gigabytes.
    tolerant_evidence: BTreeMap<String, (Arc<catallax_import::tolerant::opened::OpenedStep>, SharedJson)>,
    /// What each such file says of all its bodies, kept as its evidence is.
    tolerant_facts: BTreeMap<String, (Arc<catallax_import::tolerant::opened::OpenedStep>, Arc<approximate::FileFacts>)>,
    /// Builds this kernel made since [`Kernel::keep_builds`], by recipe key, as bytes.
    kept: Option<Vec<Kept>>,
    /// Every body stored while keeping builds, so a hand-over finds the topology of one
    /// a later feature released.
    kept_solids: Vec<Arc<Solid>>,
    /// Builds another kernel handed over, by recipe key; a build of the same
    /// definition takes one instead of evaluating it.
    offered: BTreeMap<String, handover::Offer>,
    /// Bodies Catallax evaluated here rather than took from an offer.
    fresh: u64,
    /// Topologies computed here rather than taken from an offer.
    fresh_topologies: u64,
    /// Recipe keys whose topology has been handed over already.
    sent_topologies: std::collections::BTreeSet<String>,
    /// The early display meshes handed over already, by recipe key and display key.
    sent_previews: std::collections::BTreeSet<(String, String)>,
    /// Early display requests answered by sampling here rather than from an offer.
    fresh_previews: u64,
    /// The interface id this kernel gave each entity another kernel's id named, for
    /// builds adopted unread.
    handed_ids: BTreeMap<(u64, u64), u64>,
    /// How many offered builds were read from their bytes.
    offer_reads: Arc<std::sync::atomic::AtomicU64>,
    /// Operations whose exact results this kernel retains as numerical bodies, standing
    /// in for Catallax until it returns numerical results itself.
    stand_in: Vec<OpKind>,
}

/// A build kept for a hand-over: its recipe key, its bytes, and what adopting it unread
/// needs, once the body it built is stored.
type Kept = (String, Vec<u8>, Option<handover::HandedIdentity>);

struct Stored {
    steps: BTreeMap<u64, Value>,
    result: String,
    history: Vec<HistoryRecord>,
    solid: Option<Arc<Solid>>,
    /// A body known only within a tolerance, which has no exact solid.
    approximate: Option<Arc<approximate::Approximate>>,
}

impl Stored {
    fn legacy_recipe(&self) -> Value {
        json!({"format":"soliddraft-recipe/1", "name":"SolidDraft",
            "steps":self.steps.values().collect::<Vec<_>>(), "result":self.result})
    }

    /// Whether Catallax's sweep evaluator builds this body's whole recipe at once: a
    /// helix, a guide, a twist or a loft with rails is in it. Joins and cuts with such a
    /// body then go into that one recipe, as Catallax's thread and spring part does.
    fn swept(&self) -> bool {
        self.steps.values().any(|step| match step["op"].as_str() {
            Some("path_sweep") => {
                !step["guide"].is_null()
                    || step["twist"].as_f64().is_some_and(|twist| twist != 0.0)
                    || step["path"]["segments"]
                        .as_array()
                        .is_some_and(|segments| segments.iter().any(|segment| segment["kind"] == "helix"))
            }
            Some("loft") => step["rails"].as_array().is_some_and(|rails| !rails.is_empty()),
            _ => false,
        })
    }

    /// Whether a solid read from a CAD file is behind this body, whatever was done to it since.
    fn came_from_file(&self) -> bool {
        let read = [OpKind::ImportStep.name(), OpKind::ImportIges.name()];
        self.steps.values().any(|step| step["op"].as_str().is_some_and(|op| read.contains(&op)))
    }

    /// Whether this body is a closed triangle mesh as it was read or combined: an imported
    /// mesh, or the mesh Boolean of two. Two such bodies combine as meshes.
    fn mesh(&self) -> bool {
        self.steps.values().find(|step| step["id"] == self.result.as_str()).is_some_and(|step| {
            step["op"] == "import_mesh" || (step["op"] == "native" && step["native"]["op"] == "mesh_boolean")
        })
    }
}

/// What a step on a body known only within a tolerance goes on from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// The body's own recipe, for which Catallax has constructions: an earlier fillet's, a
    /// bend's or a sweep's.
    Recipe,
    /// The body as it stands, whatever made it.
    Body,
    /// The body that came from a file, as it would stand within a tolerance, though it opened
    /// exact: the step has no exact construction on it.
    Within,
}

struct Solid {
    app: AppBody,
    /// The recipe key of this build, for a hand-over of its topology.
    key: String,
    /// Early display meshes another kernel sampled for this build, by display key. More
    /// arrive when that kernel samples the build at other display settings.
    handed_previews: Mutex<handover::Previews>,
    /// The checked displays made here and their edges, by `checked_key`. They travel in a
    /// hand-over beside the early display meshes, so the browser's page draws its
    /// worker's checked meshes without making them again.
    checked: Mutex<handover::Checked>,
    /// The checked displays the kernel that handed this build over was refused, by key.
    handed_refused: Mutex<BTreeMap<String, String>>,
    /// The kernel instance that handed this build over, if one did.
    source: Option<u64>,
    ids: convert::Ids,
    display: MeshCache<catallax_mesh::Mesh>,
    print: MeshCache<PrintMesh>,
    /// `None` where Catallax refused to sample a preview, so it is not asked again.
    previews: MeshCache<Option<PreviewMesh>>,
    flat: OnceLock<bool>,
    rendering: MeshCache<catallax_numbers::OperationResult<catallax_mesh::DisplayMesh>>,
    area_prefix: Weak<Solid>,
    areas: face_areas::Areas,
    topology: OnceLock<KernelResult<Arc<Topology>>>,
    measured: OnceLock<KernelResult<Topology>>,
    mass: OnceLock<KernelResult<MassProperties>>,
    /// The body as it would stand within a tolerance, for a step with no exact construction.
    standing: OnceLock<Arc<approximate::Input>>,
    /// The work proving them may take before they are measured on the faces instead, or what
    /// [`mass_proof`] gives the body when they are first asked for: a body handed over by another
    /// build has no geometry read before something needs it.
    mass_proof: Option<u64>,
}

/// A certified mesh as an early display.
fn early_display(mesh: &catallax_mesh::Mesh) -> PreviewMesh {
    let faces = mesh.faces.iter();
    let edges = mesh.edges.iter();
    PreviewMesh {
        positions: mesh.positions.clone(),
        triangles: mesh.triangles.clone(),
        faces: faces.map(|f| catallax_mesh::PreviewFace { face: f.face, triangles: f.triangles.clone() }).collect(),
        edges: edges.map(|e| catallax_mesh::PreviewEdge { edge: e.edge, vertices: e.vertices.clone() }).collect(),
        omitted: Vec::new(),
    }
}

/// A display key as text, which a hand-over carries between kernels.
fn preview_key(key: &DisplayKey) -> String {
    format!("{key:?}")
}

/// The edges of an early display mesh, named in this kernel's ids.
fn preview_edges(mesh: &PreviewMesh, ids: &convert::Ids) -> Vec<EdgePolyline> {
    mesh.edges
        .iter()
        .map(|edge| EdgePolyline {
            edge: ids.edges[&edge.edge],
            points: edge.vertices.iter().map(|v| mesh.positions[*v].into()).collect(),
        })
        .collect()
}

/// The hand-over key of a checked display at `options`.
fn checked_key(options: &MeshOptions) -> String {
    format!("checked:{}", preview_key(&display_key(options)))
}

/// Every display control of a mesh request.
type DisplayKey = (Rational, Option<Rational>, Option<Rational>, Option<Rational>);

fn display_key(options: &MeshOptions) -> DisplayKey {
    (
        options.chord_tolerance.clone(),
        options.angular_deviation.clone(),
        options.max_edge_length.clone(),
        options.max_aspect_ratio.clone(),
    )
}

/// One body's meshes of one kind by their controls, the most recently asked last.
struct MeshCache<T>(Mutex<VecDeque<Arc<CachedMesh<T>>>>);

struct CachedMesh<T> {
    key: DisplayKey,
    value: Mutex<Option<Arc<T>>>,
}

impl<T> MeshCache<T> {
    fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// The values computed so far, with their keys.
    fn computed(&self) -> Vec<(DisplayKey, Arc<T>)> {
        let entries: Vec<_> = self.0.lock().map(|cached| cached.iter().cloned().collect()).unwrap_or_default();
        entries.into_iter().filter_map(|entry| Some((entry.key.clone(), entry.value.lock().ok()?.clone()?))).collect()
    }

    fn get(&self, key: DisplayKey, make: impl FnOnce() -> KernelResult<T>) -> KernelResult<Arc<T>> {
        let entry = {
            let mut cached =
                self.0.lock().map_err(|_| KernelError::Unavailable("Catallax display cache lock poisoned".into()))?;
            let entry = if let Some(i) = cached.iter().position(|entry| entry.key == key) {
                cached.remove(i).expect("the cached controls exist")
            } else {
                // Three viewport levels, the default mesh and a drawing tolerance coexist.
                const MESHES: usize = 5;
                if cached.len() == MESHES {
                    cached.pop_front();
                }
                Arc::new(CachedMesh { key, value: Mutex::new(None) })
            };
            cached.push_back(entry.clone());
            entry
        };
        // Only requests for these controls wait for their build. Background refinement
        // must not lock out a viewport or file query for an already available mesh.
        let mut value =
            entry.value.lock().map_err(|_| KernelError::Unavailable("Catallax mesh cache lock poisoned".into()))?;
        if let Some(mesh) = value.as_ref() {
            return Ok(mesh.clone());
        }
        let mesh = Arc::new(make()?);
        *value = Some(mesh.clone());
        Ok(mesh)
    }

    /// A finished mesh of any controls.
    fn any(&self) -> Option<Arc<T>> {
        self.0.lock().ok()?.iter().find_map(|entry| entry.value.try_lock().ok()?.clone())
    }

    /// Visits every finished mesh, skipping any still being made.
    fn each(&self, mut visit: impl FnMut(&T)) {
        if let Ok(cached) = self.0.lock() {
            for entry in cached.iter() {
                if let Ok(value) = entry.value.try_lock()
                    && let Some(mesh) = value.as_ref()
                {
                    visit(mesh);
                }
            }
        }
    }
}

fn screen_deviation(display: &catallax_mesh::DisplayMesh) -> Option<Rational> {
    if display.geometry.positions.iter().flatten().any(|value| !(*value as f32).is_finite()) {
        return None;
    }
    let rounding = display
        .geometry
        .positions
        .iter()
        .map(|point| {
            point
                .iter()
                .fold(0.0_f64, |sum, value| (sum + (*value - f64::from(*value as f32)).abs().next_up()).next_up())
        })
        .fold(0.0_f64, f64::max);
    let rounding = Rational::from_f64_exact(rounding)?;
    Some(&display.measurement.maximum_deviation + &rounding)
}

impl Solid {
    /// The body as it would stand within a tolerance, made the first time a step asks.
    fn standing(&self) -> KernelResult<Arc<approximate::Input>> {
        if let Some(input) = self.standing.get() {
            return Ok(input.clone());
        }
        let input = Arc::new(approximate::Input::of_exact(self)?);
        Ok(self.standing.get_or_init(|| input).clone())
    }

    /// The early display meshes another kernel handed over for this build.
    fn handed_previews(&self) -> MutexGuard<'_, handover::Previews> {
        self.handed_previews.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether every face is a plane and every edge a straight line. A body handed over and not
    /// read yet says no.
    fn is_flat(&self) -> bool {
        if self.app.unread().is_some() {
            return false;
        }
        *self.flat.get_or_init(|| {
            let built = self.app.checkpoint.built();
            let (model, body) = (&built.model, built.result);
            let plane =
                |face| matches!(model.geom().surface(model.face(face).surface), catallax_shapes::Surface::Plane(_));
            let line = |edge| matches!(model.geom().curve(model.edge(edge).curve), catallax_shapes::Curve::Line(_));
            model.faces_of_body(body).into_iter().all(plane) && model.edges_of_body(body).into_iter().all(line)
        })
    }

    fn has_splines(&self) -> bool {
        if let Some(handed) = self.app.unread() {
            return handed.splines;
        }
        let built = self.app.checkpoint.built();
        built.model.faces_of_body(built.result).iter().any(|face| {
            matches!(built.model.geom().surface(built.model.face(*face).surface), catallax_shapes::Surface::BSpline(_))
        })
    }

    fn rendering_answer(
        &self,
        dec: &mut Decider,
    ) -> Result<catallax_numbers::OperationResult<catallax_mesh::DisplayMesh>, Error> {
        use catallax_numbers::OperationResult;
        let mut options = MeshOptions::default();
        let answer = self.app.display_result(&options, dec)?;
        let OperationResult::Proven(proven) = &answer else { return Ok(answer) };
        if screen_deviation(&proven.value).is_none_or(|bound| bound <= options.chord_tolerance) {
            return Ok(answer);
        }

        let extent = proven.value.geometry.positions.iter().flatten().fold(0.0_f64, |max, p| max.max(p.abs()));
        let extent = Rational::from_f64_exact(extent).expect("screen deviation requires finite coordinates");
        // Allow one chord on either side of the first mesh. The L1 rounding error
        // of a vertex uses at most three binary32 half ulps at that extent.
        let reserve = (&extent + &options.chord_tolerance.mul_pow2(1)).mul_pow2(-22);
        let chord = &options.chord_tolerance - &reserve;
        if chord <= Rational::zero() {
            return Ok(answer);
        }
        options.chord_tolerance = chord;
        self.app.display_result(&options, dec)
    }

    fn rendering(&self) -> KernelResult<Arc<catallax_numbers::OperationResult<catallax_mesh::DisplayMesh>>> {
        use catallax_numbers::{Answer, OperationResult, Refusal};
        self.rendering.get(display_key(&MeshOptions::default()), || {
            let run = || numerical("display_result", |dec| match self.rendering_answer(dec) {
                Ok(OperationResult::Refused(refusal)) => Err(refusal),
                Ok(answer) => Ok(Answer::exact(answer)),
                Err(Error::Display(refusal)) => Err(refusal),
                Err(error) => Err(Refusal::new(error.code(), error.to_string())),
            });
            let (result, work) = RequestPolicy::Display.run(run);
            let (used, limit) = (work.total_used, work.request.limit);
            result.map(|answer| answer.value).map_err(|error| {
                if matches!(error.code, "mesh.spline-display-budget" | "numbers.operation-budget" | "numbers.budget-exhausted" | "application.work-limit") {
                    KernelError::DisplayLimit { used, limit }
                } else {
                    KernelError::Unsupported("Spline display bound (SD-DISPLAY-02): A measured deviation within 0.01 mm could not be established over the entire boundary. The existing part is retained".into())
                }
            })
        })
    }

    fn rendering_mesh(&self) -> KernelResult<Mesh> {
        use catallax_numbers::OperationResult;
        let answer = self.rendering()?;
        let (display, evidence) = match answer.as_ref() {
            OperationResult::Proven(answer) => (&answer.value, None),
            OperationResult::Bounded(answer) => (answer.value(), Some(answer.evidence())),
            OperationResult::Refused(refusal) => return Err(query_error("display_result", refusal.clone())),
        };
        let bound = screen_deviation(display).ok_or_else(|| {
            KernelError::Unsupported("The display coordinates cannot be represented on screen".into())
        })?;
        let level = MeshOptions::default().chord_tolerance;
        if bound > level {
            return Err(KernelError::Unsupported(
                "Spline display bound (SD-DISPLAY-03): The measured deviation exceeds 0.01 mm after screen-coordinate rounding. The existing part is retained".into(),
            ));
        }
        let mut mesh = convert::preview(&display.geometry, &self.ids);
        if let Some(evidence) = evidence {
            let mut measured = bound.to_f64_nearest();
            if Rational::from_f64_exact(measured).is_some_and(|value| value < bound) {
                measured = measured.next_up();
            }
            let definition = evidence.definition();
            mesh.bounded = Some(DisplayBound {
                kind: evidence.rule().case_kind.into(),
                rule: evidence.rule().name.into(),
                level_mm: evidence.level().to_f64_nearest(),
                measured_mm: measured,
                method: format!("{}; outward L1 bound for f32 screen-coordinate rounding", display.measurement.method),
                definition: json!({"revision":definition.revision,"representation":definition.representation,
                    "target":definition.target,"scope":format!("{:?}", definition.scope)})
                .to_string(),
            });
        } else {
            mesh.unproved = false;
        }
        if let Some(bound) = &mesh.bounded {
            bound.validate().map_err(KernelError::Unsupported)?;
        }
        Ok(mesh)
    }

    /// The certified mesh for these controls, for exports and proven results.
    fn display(&self, options: &MeshOptions, query: &str) -> KernelResult<Arc<catallax_mesh::Mesh>> {
        let key = display_key(options);
        let default = key == display_key(&MeshOptions::default());
        self.display.get(key, || {
            if default {
                return self.app.display(options, &mut Decider::default()).map(|answer| answer.value).map_err(
                    |error| match error {
                        Error::Display(refusal) => query_error(query, refusal),
                        other => KernelError::QueryFailed { query: query.into(), code: 0, message: other.to_string() },
                    },
                );
            }
            let native = if options.max_edge_length.is_some() {
                let built = self.app.checkpoint.built();
                let bounds = numerical("display_bounding_box", |dec| {
                    catallax_measure::bounding_box(
                        &built.model,
                        built.result,
                        &catallax_measure::Accuracy::default(),
                        dec,
                    )
                })
                .map_err(|e| query_error(query, e))?
                .value
                .ok_or_else(|| KernelError::InvalidInput("an empty body has no display bounds".into()))?;
                let extent = edge_control::display_extent(&bounds.min, &bounds.max, &options.chord_tolerance)?;
                edge_control::native_options(options, extent)?
            } else {
                options.clone()
            };
            let mesh = numerical(query, |dec| {
                self.app.display(&native, dec).map_err(|error| match error {
                    Error::Display(refusal) => refusal,
                    other => catallax_numbers::Refusal::new(other.code(), other.to_string()),
                })
            })
            .map_err(|e| query_error(query, e))?
            .value;
            edge_control::check(options, &mesh)?;
            Ok(mesh)
        })
    }

    /// An unproved mesh for the screen, sampled to the same targets with no claimed
    /// bounds. Catallax keeps it apart from the certified mesh and never exports it.
    /// `None` when Catallax refuses to sample one; the operation log keeps the refusal.
    fn preview(&self, options: &MeshOptions, query: &str) -> KernelResult<Arc<Option<PreviewMesh>>> {
        self.previews.get(display_key(options), || {
            // No display control changes the mesh of a flat body, so the first one serves them all.
            if self.is_flat()
                && let Some(mesh) = self.previews.any()
            {
                return Ok(Option::clone(&mesh));
            }
            let built = self.app.checkpoint.built();
            let mut decider = Decider::default();
            let span = catallax_numbers::OperationSpan::begin("brep", &query, query, &decider);
            let result = preview_mesh_body(&built.model, built.result, &PreviewOptions::from(options), &mut decider);
            span.finish(&decider, result.as_ref().err(), None);
            Ok(result.ok())
        })
    }
}

impl State {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn get(&self, body: BodyId) -> KernelResult<&Stored> {
        self.bodies.get(&body).ok_or(KernelError::UnknownBody(body))
    }

    /// The immutable sources that the import steps among `steps` read.
    fn sources(&self, steps: &BTreeMap<u64, Value>) -> KernelResult<BTreeMap<String, Arc<[u8]>>> {
        steps
            .values()
            .filter(|step| {
                matches!(step["op"].as_str(), Some("import_step" | "import_iges" | "import_mesh" | "scan_fit"))
            })
            .map(|step| {
                let sha = step["file"]["sha256"].as_str().unwrap_or_default();
                let bytes = self.files.get(sha).ok_or_else(|| {
                    KernelError::InvalidInput("the imported file of this body is no longer loaded".into())
                })?;
                Ok((sha.to_owned(), bytes.clone()))
            })
            .collect()
    }

    fn solid(&self, body: BodyId) -> KernelResult<Arc<Solid>> {
        if self.fields.contains_key(&body) {
            return Err(terminal_field(body));
        }
        let stored = self.get(body)?;
        if let Some(body) = &stored.approximate {
            return Err(body.needs_exact());
        }
        stored
            .solid
            .clone()
            .ok_or_else(|| KernelError::cannot("A sketch profile has no solid to work on", "pick a solid body"))
    }

    /// The solid for operations that require an exact input.
    fn feature_solid(&self, body: BodyId) -> KernelResult<Arc<Solid>> {
        if self.bodies.get(&body).and_then(|stored| stored.approximate.as_ref()).is_some_and(|a| a.numerical()) {
            return Err(approximate::feature_after());
        }
        self.solid(body)
    }

    /// The body, if it is known only within a tolerance.
    fn within_tolerance(&self, body: BodyId) -> Option<&Arc<approximate::Approximate>> {
        self.bodies.get(&body)?.approximate.as_ref()
    }

    fn edge_edit_refs(&self, body: BodyId, edges: &[EdgeId], way: Way) -> KernelResult<Vec<catallax_recipe::EdgeRef>> {
        if let Some(source) = &self.get(body)?.approximate {
            if way == Way::Body {
                let step = self.step(body)?;
                return edges.iter().map(|&edge| source.standing_edge(&step, body, edge)).collect();
            }
            return edges.iter().map(|&edge| source.edge_ref(body, edge)).collect();
        }
        let solid = self.feature_solid(body)?;
        edges.iter().map(|&edge| solid.edge_ref(edge, body)).collect()
    }

    fn step(&self, body: BodyId) -> KernelResult<StepId> {
        Ok(StepId::new(self.get(body)?.result.clone()).expect("generated step ids are valid"))
    }
}

impl CatallaxKernel {
    /// Starts an empty backend with its own body arena.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many feature bodies Catallax has evaluated in this kernel, not counting builds
    /// taken from an offered hand-over.
    pub fn fresh_builds(&self) -> u64 {
        self.state().map(|state| state.fresh).unwrap_or_default()
    }

    /// How many body topologies this kernel computed, not counting ones taken from an
    /// offered hand-over.
    pub fn fresh_topologies(&self) -> u64 {
        self.state().map(|state| state.fresh_topologies).unwrap_or_default()
    }

    /// How many offered builds this kernel read from their bytes.
    pub fn bodies_read(&self) -> u64 {
        self.state().map(|state| state.offer_reads.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or_default()
    }

    /// How many early display requests this kernel answered without a handed-over mesh.
    pub fn fresh_previews(&self) -> u64 {
        self.state().map(|state| state.fresh_previews).unwrap_or_default()
    }

    /// Enables synchronous per-call evidence and deterministic work accounting.
    pub fn with_diagnostics(max_work: u64) -> Self {
        Self::capture(Some(max_work))
    }

    /// Captures evidence without imposing a work allowance on normal application commands.
    pub fn with_operation_log() -> Self {
        Self::capture(None)
    }

    fn capture(max_work: Option<u64>) -> Self {
        Self {
            state: Mutex::new(State { capture: true, ..State::default() }),
            diagnostics: Some(diagnostics::Diagnostics::new(max_work)),
            recent_areas: face_areas::Recent::default(),
            descriptions: gpu_preview::Recent::default(),
            form_layout: form::Recent::default(),
        }
    }

    /// A backend whose builds of `ops` come back as numerical bodies, as Catallax will
    /// return rolling-ball fillets. It stands in for Catallax's numerical results in
    /// tests until Catallax returns them itself.
    #[cfg(feature = "numerical-stand-in")]
    pub fn with_numerical_stand_in(ops: &[OpKind]) -> Self {
        Self { state: Mutex::new(State { stand_in: ops.to_vec(), ..State::default() }), ..Self::default() }
    }

    /// Takes completed kernel calls and their portable recipe questions.
    pub fn take_diagnostics(&self) -> KernelResult<Value> {
        let mut state = self.state()?;
        let questions = std::mem::take(&mut state.questions);
        Ok(json!({"calls": self.diagnostics.as_ref().map(|d| d.take()).unwrap_or_default(),
            "questions":questions}))
    }

    /// The retained definition, using native recipes for fields and path sweeps.
    pub fn body_recipe(&self, body: BodyId) -> KernelResult<Value> {
        if let Some(field) = self.field(body)? {
            return Ok(field.recipe());
        }
        let state = self.state()?;
        let stored = state.get(body)?;
        let recipe = stored.legacy_recipe();
        let swept = stored.steps.values().any(|s| s["op"] == "path_sweep");
        // Retained-prefix callers read ordinary native wrappers in the legacy envelope.
        if swept
            || stored.steps.values().any(|s| {
                matches!(
                    s["op"].as_str(),
                    Some(
                        "scan_fit"
                            | "import_step"
                            | "import_iges"
                            | "import_mesh"
                            | "loft"
                            | "native_profile"
                            | "native_body"
                            | "feature_pattern"
                    )
                )
            })
        {
            let op = stored.history.last().map_or(OpKind::ImportStep, |record| record.op);
            return serde_json::to_value(converted_recipe(&recipe, op)?.recipe)
                .map_err(|e| KernelError::InvalidInput(e.to_string()));
        }
        Ok(recipe)
    }

    fn observe<T>(&self, operation: &str, run: impl FnOnce() -> KernelResult<T>) -> KernelResult<T> {
        match &self.diagnostics {
            Some(d) => d.observe(operation, run),
            None => run(),
        }
    }

    fn observe_export<T>(&self, operation: &str, run: impl FnOnce() -> KernelResult<T>) -> KernelResult<T> {
        match &self.diagnostics {
            Some(d) => d.observe_export(operation, run),
            None => run(),
        }
    }

    fn rebuild_source(&self) -> Option<RebuildSource> {
        REBUILD_SOURCE.get().filter(|source| std::ptr::eq(source.kernel, self))
    }

    fn advance_rebuild_source(&self, seq: u64) {
        if let Some(mut source) = self.rebuild_source() {
            source.after = seq;
            REBUILD_SOURCE.set(Some(source));
        }
    }

    /// Builds a body from `inputs` and one more step. The Catallax build runs without the
    /// body arena lock, so other threads keep reading and building bodies meanwhile.
    fn operation(
        &self,
        state: MutexGuard<'_, State>,
        tag: &OpTag,
        op: OpKind,
        inputs: &[BodyId],
        step: Value,
    ) -> KernelResult<OpResult> {
        self.operation_reading(state, tag, op, inputs, &[], &[], step, Way::Recipe)
    }

    /// Like [`CatallaxKernel::operation`], also reading the steps of `context` bodies
    /// whose faces the operation only looks at, so their history stays out of the result's.
    #[allow(clippy::too_many_arguments)]
    fn operation_reading(
        &self,
        state: MutexGuard<'_, State>,
        tag: &OpTag,
        op: OpKind,
        inputs: &[BodyId],
        context: &[BodyId],
        selected_edges: &[EdgeId],
        step: Value,
        way: Way,
    ) -> KernelResult<OpResult> {
        let (mut state, evaluated) = self.evaluate(state, op, inputs, context, step, way)?;
        let Evaluated {
            app,
            key,
            handed,
            names,
            steps,
            mut history,
            parents,
            approximate_parent,
            before,
            area_prefix,
            seq,
            result,
        } = evaluated;
        // Catallax names faces by recipe step; the interface uses the caller's tag.
        let mut tags: BTreeMap<String, OpTag> = names
            .into_iter()
            .filter_map(|(name, id)| {
                let n: u64 = name.strip_prefix("op_")?.split('_').next()?.parse().ok()?;
                let tag = if n == seq { tag.clone() } else { history.get(&n)?.tag.clone() };
                Some((id.as_str().to_owned(), tag))
            })
            .collect();
        for (key, source) in &steps {
            if source["op"] == "scan_fit" {
                let prefix = format!("op_{key}");
                let fitted_tag = if *key == seq { tag.clone() } else { history[key].tag.clone() };
                let scan_ids: Vec<_> = tags
                    .keys()
                    .filter(|id| id.as_str() == prefix || id.starts_with(&format!("{prefix}_scan_")))
                    .cloned()
                    .collect();
                for id in scan_ids {
                    tags.insert(format!("{id}__scan_origin"), fitted_tag.clone());
                }
            }
        }
        let app = match app {
            Outcome::Exact(app) => app,
            Outcome::Approximate(outcome, fitted) => {
                let parent_ids = parents.iter().map(|p| &p.ids).collect::<Vec<_>>();
                if outcome.body().definition().faces.is_empty() {
                    return Err(KernelError::Unsupported(NOTHING_LEFT.into()));
                }
                let before = approximate_parent.as_deref();
                let approximate = approximate::Approximate::new(
                    outcome,
                    fitted,
                    &parent_ids,
                    before,
                    &tags,
                    selected_edges,
                    &mut state.next,
                );
                let record = approximate.record(seq, tag, op, &parent_ids, before);
                history.insert(seq, record.clone());
                let body = BodyId::from_raw(state.id());
                state.bodies.insert(
                    body,
                    Stored {
                        steps,
                        result,
                        history: history.into_values().collect(),
                        solid: None,
                        approximate: Some(Arc::new(approximate)),
                    },
                );
                return Ok(OpResult { body, record });
            }
            Outcome::Tolerant(made) => {
                let exact = parents.iter().map(|p| &p.ids).collect::<Vec<_>>();
                let step = approximate::Step {
                    seq,
                    tag,
                    op,
                    before: &before,
                    exact: &exact,
                    tags: &tags,
                    selected: selected_edges,
                };
                let (approximate, record) = approximate::Approximate::made(&made, &step, &mut state.next)?;
                let bored = |at: usize| {
                    let role = |origin: &FaceOrigin| matches!(origin.role, FaceRole::Hole { placement, .. } if placement as usize == at);
                    record.face_roles.iter().any(role)
                };
                if op == OpKind::Hole && !(0..drilled(&steps, seq)).all(bored) {
                    return Err(KernelError::InvalidInput("The hole does not meet the part. Move it".into()));
                }
                // Judging the body takes a display of it, which nothing else needs to wait for.
                drop(state);
                approximate.judged(&made, &step)?;
                // How well its faces meet is told of the body and never keeps a step from building.
                let _ = approximate.measure_gaps();
                let mut state = self.state()?;
                history.insert(seq, record.clone());
                let body = BodyId::from_raw(state.id());
                state.bodies.insert(
                    body,
                    Stored {
                        steps,
                        result,
                        history: history.into_values().collect(),
                        solid: None,
                        approximate: Some(Arc::new(approximate)),
                    },
                );
                return Ok(OpResult { body, record });
            }
        };
        if op == OpKind::Fillet
            && let Some(refusal) = stopped_short(app.checkpoint.built(), &result)
        {
            return Err(refusal);
        }
        if is_empty(&app) {
            if op == OpKind::Sweep {
                return Err(KernelError::InvalidInput("Sweep path must leave the profile plane".into()));
            }
            if op == OpKind::Loft {
                return Err(KernelError::InvalidInput(
                    "Loft profiles must enclose a solid. Move them onto different planes".into(),
                ));
            }
            return Err(KernelError::Unsupported(NOTHING_LEFT.into()));
        }
        let parent_ids = parents.iter().map(|p| &p.ids).collect::<Vec<_>>();
        let source = app.handed_source();
        // The handing kernel's lineage holds only where every parent came from the same
        // kernel instance; a parent built here or handed over by an earlier one has ids it
        // never saw, so the exact keys decide instead.
        let lineage = source.filter(|source| parents.iter().all(|parent| parent.source == Some(*source)));
        let identity = app.handed_identity().cloned();
        let (ids, record) = if let (Some(identity), Some(source)) = (&identity, lineage) {
            // A body adopted unread takes the handing kernel's ids and record.
            let (faces, edges, vertices) = identity.worker_ids();
            let state = &mut *state;
            let mut handed =
                convert::Handed { faces, edges, vertices, source, seen: &mut state.handed_ids, next: &mut state.next };
            let ids = convert::Ids::handed(&app, &parent_ids, &tags, &mut handed, selected_edges);
            let record = ids.handed_record(&identity.record, &state.handed_ids, source, seq, tag, &result);
            (ids, record)
        } else {
            let ids = convert::Ids::new(&app, &parent_ids, &tags, &mut state.next, selected_edges);
            let record = ids.record(seq, tag, op, &result, &parent_ids);
            // Later builds of the same source find these ids through the ones it handed.
            if let (Some(identity), Some(source)) = (&identity, source) {
                let (faces, edges, vertices) = identity.worker_ids();
                let (ours_f, ours_e, ours_v) = ids.by_index();
                let pairs = faces
                    .iter()
                    .filter_map(|(index, theirs)| Some((*theirs, ours_f.get(index)?.raw())))
                    .chain(edges.iter().filter_map(|(index, theirs)| Some((*theirs, ours_e.get(index)?.raw()))))
                    .chain(vertices.iter().filter_map(|(index, theirs)| Some((*theirs, ours_v.get(index)?.raw()))));
                for (theirs, ours) in pairs.collect::<Vec<_>>() {
                    state.handed_ids.insert((source, theirs), ours);
                }
            }
            (ids, record)
        };
        history.insert(seq, record.clone());
        let body = BodyId::from_raw(state.id());
        let display = MeshCache::new();
        let topology = OnceLock::new();
        let mut handed_previews = handover::Previews::new();
        let mut handed_refused = BTreeMap::new();
        // A handed-over topology and early display are renamed into this kernel's ids, so
        // neither is computed again.
        if let Some(handed) = handed {
            let (faces, edges, vertices) = ids.by_index();
            if let Some(renamed) = handed.renamed(&faces, &edges, &vertices) {
                let _ = topology.set(Ok(Arc::new(renamed)));
            }
            handed_previews = handed.renamed_previews(&faces, &edges).unwrap_or_default();
            handed_refused = handed.refused.iter().cloned().collect();
        }
        let solid = Arc::new(Solid {
            source: app.handed_source(),
            app,
            key,
            handed_previews: Mutex::new(handed_previews),
            checked: Mutex::new(handover::Checked::new()),
            handed_refused: Mutex::new(handed_refused),
            ids,
            display,
            print: MeshCache::new(),
            previews: MeshCache::new(),
            flat: OnceLock::new(),
            rendering: MeshCache::new(),
            area_prefix,
            areas: face_areas::Areas::default(),
            topology,
            measured: OnceLock::new(),
            mass: OnceLock::new(),
            standing: OnceLock::new(),
            mass_proof: None,
        });
        // A build kept for a hand-over takes what adopting it unread needs, while the
        // body that made it is at hand: later features may release it.
        if let Some(kept) = state.kept.as_mut()
            && let Some(entry) = kept.iter_mut().find(|(key, _, identity)| *key == solid.key && identity.is_none())
        {
            entry.2 = handed_identity(&solid, &record);
        }
        if state.kept.is_some() {
            state.kept_solids.push(solid.clone());
        }
        state.bodies.insert(
            body,
            Stored { steps, result, history: history.into_values().collect(), solid: Some(solid), approximate: None },
        );
        Ok(OpResult { body, record })
    }

    /// Builds the chain of `inputs` and `context` with `step` on the end, stored nowhere.
    fn evaluate<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        op: OpKind,
        inputs: &[BodyId],
        context: &[BodyId],
        mut step: Value,
        way: Way,
    ) -> KernelResult<(MutexGuard<'a, State>, Evaluated)> {
        if let Some(field) = inputs.iter().chain(context).find(|body| state.fields.contains_key(body)) {
            return Err(terminal_field(*field));
        }
        // A body known only within a tolerance goes on by its own recipe, for the steps Catallax
        // builds from one, or as it stands.
        let approximate_of = |body: &BodyId| state.bodies.get(body).and_then(|s| s.approximate.as_ref());
        let approximates = || inputs.iter().chain(context).filter_map(approximate_of);
        let by_recipe = way == Way::Recipe && approximates().all(|a| a.numerical());
        let goes_on = if by_recipe {
            matches!(
                op,
                OpKind::Hole
                    | OpKind::Union
                    | OpKind::Subtract
                    | OpKind::Fillet
                    | OpKind::Chamfer
                    | OpKind::Pattern
                    | OpKind::Bend
                    | OpKind::Twist
            )
        } else {
            matches!(
                op,
                OpKind::Hole
                    | OpKind::Union
                    | OpKind::Subtract
                    | OpKind::Intersect
                    | OpKind::Fillet
                    | OpKind::Chamfer
                    | OpKind::Pattern
                    | OpKind::Mirror
                    | OpKind::Shell
                    | OpKind::Offset
            )
        };
        if !goes_on && let Some(body) = approximates().max_by_key(|a| a.opened_solid()) {
            return Err(if body.opened_solid() { body.needs_exact() } else { approximate::feature_after() });
        }
        let approximate_parent = inputs.iter().find_map(|body| approximate_of(body).cloned());
        let mut steps = BTreeMap::new();
        // The exact ones among them. For the build, a body that goes on as it stands is one step.
        let mut read = BTreeMap::new();
        let mut standing: Vec<(String, BodyId)> = Vec::new();
        let copies = step["op"] == "feature_pattern";
        let mut history = BTreeMap::new();
        let mut parents = Vec::new();
        let from_file = |body: &&BodyId| state.bodies.get(body).is_some_and(Stored::came_from_file);
        let restated = if way == Way::Within { inputs.iter().find(from_file) } else { None };
        for body in context.iter().chain(inputs) {
            let stored = state.get(*body)?;
            steps.extend(stored.steps.clone());
            let approximate = stored.approximate.is_some();
            if !(approximate && !by_recipe || restated == Some(body)) {
                read.extend(stored.steps.clone());
                continue;
            }
            // A feature pattern copies the steps that made its source, which can be the body it
            // adds the copies to. That one goes by a name of its own there.
            let named = |key: &str| copies && step[key] == stored.result.as_str();
            let name = match (named("base"), named("source")) {
                (true, _) => format!("{}{}", stored.result, feature_pattern::STANDING),
                (false, true) => continue,
                _ => stored.result.clone(),
            };
            if standing.iter().all(|(other, _)| *other != name) {
                standing.push((name, *body));
            }
        }
        for input in inputs {
            let stored = state.get(*input)?;
            history.extend(stored.history.iter().map(|r| (r.seq, r.clone())));
            if let Some(solid) = &stored.solid
                && standing.iter().all(|(_, body)| body != input)
            {
                parents.push(solid.clone());
            }
        }
        let seq = state.id();
        self.advance_rebuild_source(seq);
        let result = format!("op_{seq}");
        step["id"] = result.clone().into();
        // What the build does after it has read the bodies.
        let mut last: Vec<Value> = Vec::new();
        if copies && !by_recipe {
            let graph: Vec<&str> = step["graph"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let own = |step: &Value| step["id"].as_str().is_some_and(|id| graph.contains(&id));
            last.extend(
                steps.iter().filter(|(seq, step)| own(step) && !read.contains_key(seq)).map(|(_, s)| s.clone()),
            );
            let mut standing = step.clone();
            standing["base"] =
                format!("{}{}", step["base"].as_str().unwrap_or_default(), feature_pattern::STANDING).into();
            last.push(standing);
        } else {
            last.push(step.clone());
        }
        steps.insert(seq, step);
        // Read-only targets can supply geometry checkpoints without becoming history
        // parents. Independent tools still require an exact matching leading prefix.
        let mut prefix: Option<&Stored> = None;
        for body in inputs.iter().chain(context) {
            let stored = state.get(*body)?;
            if stored.solid.is_some()
                && prefix.is_none_or(|best| stored.steps.len() > best.steps.len())
                && stored.steps.iter().eq(read.iter().take(stored.steps.len()))
            {
                prefix = Some(stored);
            }
        }
        let prefix = prefix.and_then(|stored| stored.solid.clone());
        let retained = self
            .rebuild_source()
            .and_then(|source| state.bodies.get(&source.previous))
            .and_then(|stored| stored.solid.clone());
        let mut input = json!({"format":"soliddraft-recipe/1", "name":"SolidDraft", "result": result});
        let mut sources = state.sources(&read)?;
        let capture = state.capture;
        let offered = state.offered.clone();
        let keeping = state.kept.is_some();
        let stand_in = state.stand_in.clone();
        drop(state);
        let mut before = Vec::with_capacity(standing.len());
        let mut opened = catallax_features::OpenedFiles::new();
        for (step, body) in standing {
            // Catallax takes the opened body, and asks for the bytes its hash is of.
            let bytes = format!("The body of {step}").into_bytes();
            let sha = catallax_import::sha256_hex(&bytes);
            let body = match self.approximate(body)? {
                Some(approximate) => approximate::Before::of(step, &approximate)?,
                None => approximate::Before::of_exact(step, &*self.solid(body)?, self.shared_topology(body)?)?,
            };
            opened.insert(sha.clone(), body.file.clone());
            sources.insert(sha, bytes.into());
            before.push(body);
        }
        let reads = read.values().cloned().chain(before.iter().map(standing_step)).chain(last);
        input["steps"] = reads.collect();
        let mut questions = Vec::new();
        let files = sources.iter().map(|(sha, bytes)| (sha.clone(), &bytes[..])).collect();
        let built = build(
            &input,
            op,
            &parents,
            prefix.as_ref().map(|solid| &solid.app),
            retained.as_ref().map(|solid| &solid.app),
            &files,
            &opened,
            capture.then_some(&mut questions),
            &offered,
            &stand_in,
        );
        // An approximate input never yields a body passed off as exact, and a recipe that gave
        // up its own construction leaves the step to the body as it stands.
        let built = built.and_then(|built| match built.0 {
            Outcome::Exact(_) if approximate_parent.is_some() => Err(approximate::feature_after()),
            Outcome::Tolerant(_) if by_recipe && approximate_parent.is_some() => Err(approximate::feature_after()),
            _ => Ok(built),
        });
        // A build made here is kept for hand-over outside the lock; an offered one is not.
        let kept = match &built {
            Ok((Outcome::Exact(app), _, key, _, _)) if keeping && matches!(app.checkpoint, Exact::Checkpoint(_)) => {
                Some((key.clone(), handover::write(app.checkpoint.built())?))
            }
            _ => None,
        };
        let mut state = self.state()?;
        // A refused build keeps its question too.
        state.questions.extend(questions);
        if let (Some((key, bytes)), Some(list)) = (kept, state.kept.as_mut()) {
            list.push((key, bytes, None));
        }
        if matches!(&built, Ok((Outcome::Exact(app), _, _, _, _)) if matches!(app.checkpoint, Exact::Checkpoint(_)))
            || matches!(&built, Ok((Outcome::Approximate(..) | Outcome::Tolerant(_), _, _, _, _)))
        {
            state.fresh += 1;
        }
        let (app, names, key, handed, continued) = built?;
        let area_prefix = if continued { prefix.as_ref().map(Arc::downgrade).unwrap_or_default() } else { Weak::new() };
        Ok((
            state,
            Evaluated {
                app,
                key,
                handed,
                names,
                steps,
                history,
                parents,
                approximate_parent,
                before,
                area_prefix,
                seq,
                result,
            },
        ))
    }

    /// Stores a Catallax-native step that reads the solid `base` and builds the chain.
    #[allow(clippy::too_many_arguments)]
    fn native(
        &self,
        state: MutexGuard<'_, State>,
        tag: &OpTag,
        op: OpKind,
        base: BodyId,
        inputs: &[BodyId],
        native: catallax_recipe::Operation,
        sweep: Option<Value>,
        selected_edges: &[EdgeId],
        way: Way,
    ) -> KernelResult<OpResult> {
        let base = state.get(base)?.result.clone();
        let mut step = json!({"op":"native","base":base,"native":native});
        if let Some(sweep) = sweep {
            step["sweep"] = sweep;
        }
        self.operation_reading(state, tag, op, inputs, &[], selected_edges, step, way)
    }

    /// The names of picked edges for a step that builds this way.
    fn edge_edit_refs(&self, body: BodyId, edges: &[EdgeId], way: Way) -> KernelResult<Vec<catallax_recipe::EdgeRef>> {
        if way != Way::Within {
            return self.state()?.edge_edit_refs(body, edges, way);
        }
        let (solid, topology, step) = (self.solid(body)?, self.shared_topology(body)?, self.state()?.step(body)?);
        let input = solid.standing()?;
        let named = |&edge: &EdgeId| {
            let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
            input.edge(&step, info, &solid.sides(info, body))
        };
        edges.iter().map(named).collect()
    }

    /// The names of picked faces for a step that builds this way.
    fn face_edit_refs(&self, body: BodyId, faces: &[FaceId], way: Way) -> KernelResult<Vec<catallax_recipe::FaceRef>> {
        let (approximate, step) = (self.approximate(body)?, self.state()?.step(body)?);
        let input = match approximate {
            Some(approximate) => approximate.input()?,
            None => {
                let solid = self.solid(body)?;
                if way == Way::Recipe {
                    return faces.iter().map(|&face| solid.face_ref(face, body)).collect();
                }
                solid.standing()?
            }
        };
        let mut named = Vec::new();
        for &face in faces {
            let names = input.face(&step, face);
            if names.is_empty() {
                return Err(KernelError::UnknownFace { body, face });
            }
            named.extend(names);
        }
        Ok(named)
    }

    /// Builds a step from the recipes of the bodies it reads, or from those bodies as they stand.
    /// `own` says that Catallax may have a construction for the step on the recipe of a body it
    /// built within a tolerance. Where a recipe has no way on, an approximate body goes on as it
    /// stands, and so does an exact one that came from a file, since how well a file happens to
    /// open does not decide which steps its part takes. A refusal that judges the shape asked for
    /// stands: it is the answer a part made here gets, and no other construction changes it.
    fn either_way(
        &self,
        bodies: &[BodyId],
        own: bool,
        run: impl Fn(Way) -> KernelResult<OpResult>,
    ) -> KernelResult<OpResult> {
        let (within, opened, from_file) = {
            let state = self.state()?;
            let from_file = bodies.iter().any(|body| state.bodies.get(body).is_some_and(Stored::came_from_file));
            let within: Vec<bool> =
                bodies.iter().filter_map(|body| Some(state.within_tolerance(*body)?.opened_solid())).collect();
            (!within.is_empty(), within.contains(&true), from_file)
        };
        if opened || (within && !own) {
            return run(Way::Body);
        }
        let next = if within {
            Way::Body
        } else if from_file {
            Way::Within
        } else {
            return run(Way::Recipe);
        };
        NO_CONSTRUCTION.set(false);
        match run(Way::Recipe) {
            // The recipe's own reason stands, unless it is that it has no way on at all.
            Err(refused)
                if !approximate::stopped() && (NO_CONSTRUCTION.get() || refused == approximate::feature_after()) =>
            {
                run(next).map_err(|own| if refused == approximate::feature_after() { own } else { refused })
            }
            answer => answer,
        }
    }

    fn state(&self) -> KernelResult<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| KernelError::Unavailable("Catallax body arena lock poisoned".into()))
    }

    fn solid(&self, body: BodyId) -> KernelResult<Arc<Solid>> {
        self.state()?.solid(body)
    }

    /// The plane of a flat face in exact numbers, or as the file of a body known only within a
    /// tolerance states it.
    fn face_plane(&self, body: BodyId, face: FaceId) -> KernelResult<Option<approximate::FacePlane>> {
        match self.approximate(body)? {
            Some(approximate) => approximate.plane(body, face),
            None => self.solid(body)?.face_plane(body, face),
        }
    }

    /// An exact body's checked display and its edges: its display result where it has
    /// spline faces, its certified mesh otherwise. One handed over is taken as it is.
    fn checked_solid(&self, body: BodyId, params: &TessellationParams) -> KernelResult<(Mesh, Vec<EdgePolyline>)> {
        let solid = self.solid(body)?;
        let key = checked_key(&options(params)?);
        let refusal = |message: String| KernelError::QueryFailed { query: "tessellate".into(), code: 0, message };
        if let Some(handed) = solid.handed_previews().get(&key) {
            return Ok(handed.clone());
        }
        let refused = solid.handed_refused.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key).cloned();
        if let Some(reason) = refused {
            return Err(refusal(reason));
        }
        let lock = || solid.checked.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(made) = lock().get(&key) {
            return made.clone().map_err(refusal);
        }
        let made = if solid.has_splines() {
            self.rendering(body, params).and_then(|mesh| Ok((mesh, self.rendering_edges(body, params)?)))
        } else {
            self.tessellate(body, params).and_then(|mesh| Ok((mesh, self.tessellate_edges(body, params)?)))
        };
        // A refusal is kept, and handed over, so nobody makes the same mesh again; a
        // cancelled or interrupted call is not.
        match &made {
            Ok(made) => {
                lock().insert(key, Ok(made.clone()));
            }
            Err(error @ (KernelError::QueryFailed { .. } | KernelError::Unsupported(_))) => {
                lock().insert(key, Err(error.to_string()));
            }
            Err(_) => {}
        }
        made
    }

    /// The numerical body stored as `body`, if it is one.
    fn approximate(&self, body: BodyId) -> KernelResult<Option<Arc<approximate::Approximate>>> {
        Ok(self.state()?.get(body)?.approximate.clone())
    }

    /// The same for a body held as an opened file, which is measured, read and written as a
    /// mesh where one Catallax built by a construction of its own is not.
    fn opened_approximate(&self, body: BodyId) -> KernelResult<Option<Arc<approximate::Approximate>>> {
        Ok(self.approximate(body)?.filter(|approximate| approximate.opened_solid()))
    }

    /// Whether a body, exact or not, was read from a STEP file, before or after features.
    fn read_from_file(&self, body: BodyId) -> KernelResult<bool> {
        Ok(self.state()?.get(body)?.steps.values().any(|step| step["op"] == OpKind::ImportStep.name()))
    }
}

/// What another kernel needs to adopt `solid` without reading its bytes: its names and
/// ids by Catallax handle index, the record of the operation that made it and the facts
/// an edit asks for. `None` if an entity has no id.
fn handed_identity(solid: &Solid, record: &HistoryRecord) -> Option<handover::HandedIdentity> {
    let record = record.clone();
    let names = &solid.app.names;
    Some(handover::HandedIdentity {
        steps: solid.app.recipe().steps.iter().map(|step| step.id.as_str().to_owned()).collect(),
        faces: names
            .faces
            .iter()
            .map(|(cat, origins)| Some((cat.index(), solid.ids.faces.get(cat)?.raw(), origins.clone())))
            .collect::<Option<_>>()?,
        edges: names
            .edges
            .iter()
            .map(|(cat, name)| Some((cat.index(), solid.ids.edges.get(cat)?.raw(), name.clone())))
            .collect::<Option<_>>()?,
        vertices: names
            .vertices
            .iter()
            .map(|(cat, name)| Some((cat.index(), solid.ids.vertices.get(cat)?.raw(), name.clone())))
            .collect::<Option<_>>()?,
        record,
        splines: solid.has_splines(),
        surface: solid.app.is_surface(),
        planes: native::planes(&solid.app),
    })
}

/// A terminal field is last: no CAD step or B-rep query reads it.
fn terminal_field(body: BodyId) -> KernelError {
    KernelError::InvalidInput(format!(
        "lattice.cad-after-lattice: {body} is a terminal field; return before it to edit"
    ))
}

/// A body as the recipe of a step that goes on from it reads it: an import of its opened file.
fn standing_step(body: &approximate::Before) -> Value {
    let sha256 = catallax_import::sha256_hex(format!("The body of {}", body.step).as_bytes());
    let mut step = json!({"id": body.step, "op": OpKind::ImportStep.name(),
        "file": {"name": "body.step", "sha256": sha256},
        "pose": {"rotation": ["1", "0", "0", "0"], "translation": ["0", "0", "0"]}, "decisions": {}});
    if let Some(solid) = &body.only {
        step["source_solid"] = json!(solid);
    }
    step
}

/// How many places the hole step `seq` drills at.
fn drilled(steps: &BTreeMap<u64, Value>, seq: u64) -> usize {
    steps.get(&seq).and_then(|step| step["native"]["at"].as_array()).map_or(0, Vec::len)
}

/// The operation's result, before it becomes a stored body.
struct Evaluated {
    app: Outcome,
    key: String,
    /// The topology another kernel computed for an offered build.
    handed: Option<Arc<handover::HandedTopology>>,
    names: BTreeMap<String, catallax_recipe::StepId>,
    steps: BTreeMap<u64, Value>,
    history: BTreeMap<u64, HistoryRecord>,
    parents: Vec<Arc<Solid>>,
    approximate_parent: Option<Arc<approximate::Approximate>>,
    /// The bodies the step went on from as they stood.
    before: Vec<approximate::Before>,
    area_prefix: Weak<Solid>,
    seq: u64,
    result: String,
}

/// A fillet whose rolling contact ended below the radius it was asked for. Catallax
/// then builds the strip at the smaller radius where the ball reached a face boundary
/// and keeps the request in `requested_radius`. SolidDraft never builds a radius other
/// than the one the feature records, so it refuses as Catallax did before, naming the
/// largest radius that fits. A radius that consumes a face exactly still builds.
fn stopped_short(built: &catallax_features::Built, step: &str) -> Option<KernelError> {
    let limit = built
        .fillets
        .iter()
        .filter_map(|f| {
            let requested = f.requested_radius.as_ref()?.to_f64();
            let radius = f.radius.to_f64();
            (radius < requested).then_some(radius)
        })
        .min_by(f64::total_cmp)?;
    // Round down, so the advice is a radius that fits.
    let shown = (limit * 1000.0).floor() / 1000.0;
    Some(KernelError::Failed {
        op: OpKind::Fillet,
        code: 0,
        message: format!(
            "{}: step {step}: the ball of this radius reaches a face boundary before it can roll; radius limit {shown} mm",
            catallax_features::fillet::RADIUS_TOO_LARGE
        ),
    })
}

/// An extrusion that cannot start or end on the picked face: what, and what to do instead.
const LIMIT_FACE: (&str, &str) =
    ("The extrusion cannot start or end on that face", "pick a flat face or give it a depth");

fn is_empty(app: &AppBody) -> bool {
    app.is_empty()
}

/// Converts retained application definitions, preserving native steps and frames.
/// Points an imprint, split or fill that reads a stored path at the path step the
/// conversion inserts before it, `{tag}_path`.
fn named_path(native: &mut catallax_recipe::Operation, tag: &str) -> KernelResult<()> {
    if let catallax_recipe::Operation::Imprint { path: Some(path), .. }
    | catallax_recipe::Operation::Split { path: Some(path), .. }
    | catallax_recipe::Operation::Fill { boundary: Some(path), .. } = native
    {
        *path = catallax_recipe::StepId::new(format!("{tag}_path"))
            .map_err(|_| KernelError::InvalidInput("stored path name".into()))?;
    }
    Ok(())
}

fn converted_recipe(input: &Value, op: OpKind) -> KernelResult<catallax_app::soliddraft::Converted> {
    // The shared converter reads `soliddraft-recipe/1` only. Replace unsupported
    // steps during conversion, then restore their native definitions before building.
    let mut legacy = input.clone();
    let mut natives = Vec::new();
    // Guide paths of turned sweeps, by sweep tag; each becomes a path step before its sweep.
    let mut guides = Vec::new();
    let mut patterns = Vec::new();
    // An import has no counterpart there. A unit block stands in for it, built from a
    // stand-in profile that is dropped again once the import step is back.
    let mut imports = Vec::new();
    // A native step that makes a body from nothing, such as a filled path, stands in as a
    // unit block too, with its stored path, if any, restored beside it.
    let mut bodies = Vec::new();
    let mut scan_fits = Vec::new();
    let steps = legacy["steps"].as_array_mut().expect("generated recipe steps");
    for index in (0..steps.len()).rev() {
        if steps[index]["op"] == "scan_fit" {
            let tag = steps[index]["id"].as_str().expect("generated fit id").to_owned();
            scan_fits.push((tag.clone(), steps[index]["recipe"].clone()));
            let profile = format!("{tag}_fit_profile");
            steps[index] = json!({"id":tag,"op":"extrude","profile":profile,"distance":1.0});
            steps.insert(
                index,
                json!({"id":profile,"op":"profile","plane":"XY","rectangle":{"width":1,"height":1,"center":[0,0]}}),
            );
            continue;
        }
        if steps[index]["op"] == "native_body" {
            let tag = steps[index]["id"].as_str().expect("generated body id").to_owned();
            let native: catallax_recipe::Operation = serde_json::from_value(steps[index]["native"].clone())
                .map_err(|e| KernelError::InvalidInput(format!("stored Catallax step: {e}")))?;
            let profile = format!("{tag}_body_profile");
            bodies.push((tag.clone(), profile.clone(), native, steps[index]["sweep"].clone()));
            steps[index] = json!({"id":tag, "op":"extrude", "profile":profile, "distance":1.0});
            let rectangle = json!({"center":[0.0, 0.0], "width":1.0, "height":1.0});
            steps.insert(index, json!({"id":profile, "op":"profile", "plane":"XY", "rectangle":rectangle}));
            continue;
        }
        if !matches!(steps[index]["op"].as_str(), Some("import_step" | "import_iges" | "import_mesh")) {
            continue;
        }
        let mut native = steps[index].clone();
        let tag = native.as_object_mut().and_then(|o| o.remove("id")).and_then(|id| id.as_str().map(str::to_owned));
        let tag = tag.expect("generated import id");
        let native: catallax_recipe::Operation = serde_json::from_value(native)
            .map_err(|e| KernelError::InvalidInput(format!("stored import step: {e}")))?;
        let profile = format!("{tag}_import_profile");
        steps[index] = json!({"id":tag, "op":"extrude", "profile":profile, "distance":1.0});
        let rectangle = json!({"center":[0.0, 0.0], "width":1.0, "height":1.0});
        steps.insert(index, json!({"id":profile, "op":"profile", "plane":"XY", "rectangle":rectangle}));
        imports.push((tag, profile, native));
    }
    for step in legacy["steps"].as_array_mut().expect("generated recipe steps") {
        if step["op"] == "profile" {
            // The converter knows planes in doubles; the exact pose goes in below.
            step.as_object_mut().expect("a stored step is an object").remove("pose");
        }
        if step["op"] == "feature_pattern" || step["op"] == "tolerant_cut_pattern" {
            patterns.push(step.clone());
            *step =
                json!({"id":step["id"], "op":"boolean", "kind":"union", "target":step["base"], "tool":step["base"]});
            continue;
        }
        if step["op"] == "native_profile" {
            let tag = step["id"].as_str().expect("stored profile id").to_owned();
            let native: catallax_recipe::Operation = serde_json::from_value(step["native"].clone())
                .map_err(|_| loft::refusal("loft.incompatible-sections"))?;
            natives.push((tag.clone(), native, Value::Null));
            *step = json!({"id":tag,"op":"profile","plane":"XY","rectangle":{"width":1,"height":1,"center":[0,0]}});
            continue;
        }
        if step["op"] == "loft" {
            let tag = step["id"].as_str().expect("stored loft id").to_owned();
            let first = step["profiles"][0].clone();
            *step = json!({"id":tag,"op":"extrude","profile":first,"distance":1.0});
            continue;
        }
        if step["op"] == "extrude_tapered" {
            let tag = step["id"].as_str().expect("stored taper id").to_owned();
            let native = serde_json::from_value(step["native"].clone())
                .map_err(|_| KernelError::InvalidInput("Check the taper angle and depth".into()))?;
            natives.push((tag.clone(), native, Value::Null));
            *step = json!({"id":tag, "op":"extrude", "profile":step["native"]["profile"], "distance":1.0});
            continue;
        }
        if step["op"] == "path_sweep" {
            let tag = step["id"].as_str().expect("stored sweep id").to_owned();
            let profile = step["profile"].clone();
            let path = step["path"].clone();
            let guide = step["guide"].clone();
            let operation = sweep::operation(&tag, &profile, &path, !guide.is_null(), &step["twist"])?;
            natives.push((tag.clone(), operation, path));
            if !guide.is_null() {
                guides.push((tag.clone(), guide));
            }
            *step = json!({"id":tag,"op":"extrude","profile":profile,"distance":1.0});
            continue;
        }
        if step["op"] != "native" {
            continue;
        }
        let tag = step["id"].as_str().expect("generated step id").to_owned();
        let native: catallax_recipe::Operation = serde_json::from_value(step["native"].clone())
            .map_err(|e| KernelError::InvalidInput(format!("stored Catallax step: {e}")))?;
        natives.push((tag.clone(), native, step["sweep"].clone()));
        let base = step["base"].clone();
        *step = json!({"id":tag, "op":"boolean", "kind":"union", "target":base, "tool":base});
    }
    let mut converted =
        catallax_app::soliddraft::convert(&legacy.to_string()).map_err(|e| build_error(op, Error::Conversion(e)))?;
    for (tag, profile, native) in imports {
        let stand_in = converted.steps.remove(&profile).expect("converted stand-in profile");
        converted.recipe.steps.retain(|s| s.id != stand_in);
        let id = &converted.steps[&tag];
        let step = converted.recipe.steps.iter_mut().find(|s| &s.id == id).expect("converted import step");
        step.op = native;
    }
    for (tag, profile, native, sweep) in bodies {
        let stand_in = converted.steps.remove(&profile).expect("converted stand-in profile");
        converted.recipe.steps.retain(|s| s.id != stand_in);
        natives.push((tag, native, sweep));
    }
    for (tag, recipe) in scan_fits {
        scan::expand(&mut converted, &tag, recipe)?;
    }
    // Start in the newest format so adding a limited sweep or an all-faces shell does not
    // discard an otherwise identical target checkpoint merely to upgrade its recipe version.
    catallax_recipe::FORMAT_V6.clone_into(&mut converted.recipe.format);
    let sources = input["steps"].as_array().expect("generated recipe steps");
    let mut planes = BTreeMap::new();
    for source in sources {
        if source["op"] != "profile" {
            continue;
        }
        let plane: Plane = serde_json::from_value(source["plane"].clone())
            .map_err(|e| KernelError::InvalidInput(format!("stored profile frame: {e}")))?;
        let name = source["id"].as_str().expect("generated step id");
        let id = &converted.steps[name];
        let step = converted.recipe.steps.iter_mut().find(|s| &s.id == id).expect("converted profile step");
        if let catallax_recipe::Operation::Sketch { plane: pose, .. } = &mut step.op {
            if source["pose"].is_object() {
                *pose = serde_json::from_value(source["pose"].clone())
                    .map_err(|e| KernelError::InvalidInput(format!("stored profile pose: {e}")))?;
            } else if let Some(rotation) = frames::rotation(plane) {
                pose.rotation = rotation;
            }
            planes.insert(name.to_owned(), (plane, pose.rotation.clone()));
        }
    }
    // A sweep along the sketch normal uses the normal of the same certified frame.
    let sweep = |profile: &str, direction: &Value| -> KernelResult<Option<catallax_recipe::Vector3>> {
        let direction: Vec3 = serde_json::from_value(direction.clone())
            .map_err(|e| KernelError::InvalidInput(format!("stored sweep direction: {e}")))?;
        let (plane, rotation) = &planes[profile];
        Ok(frames::normal_sweep(*plane, rotation, direction))
    };
    for source in sources {
        if source["op"] != "extrude" || source["direction"].is_null() {
            continue;
        }
        let profile = source["profile"].as_str().expect("generated profile id");
        if let Some(direction) = sweep(profile, &source["direction"])? {
            let id = &converted.steps[source["id"].as_str().expect("generated step id")];
            let step = converted.recipe.steps.iter_mut().find(|s| &s.id == id).expect("converted extrusion step");
            if let catallax_recipe::Operation::Extrude { direction: d, .. } = &mut step.op {
                *d = Some(direction);
            }
        }
    }
    for (tag, mut native, stored_sweep) in natives {
        let id = converted.steps[&tag].clone();
        // Generated tags are already valid step ids, so native inputs name converted steps.
        debug_assert_eq!(id.as_str(), tag);
        if let Some(profile) = stored_sweep["profile"].as_str()
            && !stored_sweep["direction"].is_null()
            && let Some(direction) = sweep(profile, &stored_sweep["direction"])?
            && let catallax_recipe::Operation::ExtrudeTo { direction: d, .. }
            | catallax_recipe::Operation::ExtrudeFrom { direction: d, .. }
            | catallax_recipe::Operation::ExtrudeNext { direction: d, .. } = &mut native
        {
            *d = Some(direction);
        }
        let index = converted.recipe.steps.iter().position(|s| s.id == id).expect("converted native step");
        if stored_sweep["segments"].is_array() {
            named_path(&mut native, &tag)?;
        }
        converted.recipe.steps[index].op = native;
        if stored_sweep["segments"].is_array() {
            // The path as drawn, then its offset when it has one, so the step reads the last.
            for (at, path) in sweep::stored_path_steps(&tag, &stored_sweep)?.into_iter().enumerate() {
                let path = serde_json::from_value(path)
                    .map_err(|e| KernelError::InvalidInput(format!("stored sweep path: {e}")))?;
                converted.recipe.steps.insert(index + at, path);
            }
        }
    }
    for (tag, guide) in guides {
        let id = converted.steps[&tag].clone();
        let index = converted.recipe.steps.iter().position(|s| s.id == id).expect("converted sweep step");
        let guide = serde_json::from_value(sweep::stored_path(&sweep::guide_tag(&tag), &guide)?)
            .map_err(|e| KernelError::InvalidInput(format!("stored sweep guide: {e}")))?;
        converted.recipe.steps.insert(index, guide);
    }
    for source in sources.iter().filter(|s| s["op"] == "loft") {
        let profiles: Vec<String> = serde_json::from_value(source["profiles"].clone())
            .map_err(|_| loft::refusal("loft.incompatible-sections"))?;
        let shape: LoftShape =
            serde_json::from_value(source["shape"].clone()).map_err(|_| loft::refusal("loft.incompatible-sections"))?;
        let tag = source["id"].as_str().expect("stored loft id");
        let id = &converted.steps[tag];
        let index = converted.recipe.steps.iter().position(|s| &s.id == id).expect("converted loft");
        let mut rails = Vec::new();
        let mut guides = Vec::new();
        for (i, rail) in source["rails"].as_array().into_iter().flatten().enumerate() {
            let path: catallax_recipe::Step =
                serde_json::from_value(sweep::stored_path(&format!("{tag}_rail{i}"), rail)?)
                    .map_err(|_| loft::refusal("loft.rail"))?;
            rails.push(path.id.clone());
            guides.push(serde_json::from_value::<Sweep>(rail.clone()).map_err(|_| loft::refusal("loft.rail"))?);
            converted.recipe.steps.insert(index + i, path);
        }
        let at = index + rails.len();
        converted.recipe.steps[at].op = loft::operation(&profiles, shape, &converted.recipe, rails, &guides)?;
    }
    for pattern in patterns {
        if pattern["op"] == "tolerant_cut_pattern" {
            feature_pattern::expand_cut_tool(&mut converted, &pattern)?;
        } else {
            feature_pattern::expand(&mut converted, &pattern)?;
        }
    }
    Ok(converted)
}

/// What a build made: exact geometry, or geometry built within a stated tolerance.
/// A numerical body built from a rational fit keeps that fit to be measured on.
enum Outcome {
    Exact(AppBody),
    Approximate(Arc<NumericalApplicationBody>, Option<Arc<sweep::Fitted>>),
    /// What a step made on a body as it stood, within a stated tolerance.
    Tolerant(Arc<catallax_features::TolerantEvaluation>),
}

impl Outcome {
    fn new(outcome: EvaluatedApplicationOutcome, fitted: Option<Arc<sweep::Fitted>>) -> Self {
        match outcome {
            EvaluatedApplicationOutcome::Exact(app) => Outcome::Exact(app.into()),
            EvaluatedApplicationOutcome::Numerical(body) => Outcome::Approximate(body, fitted),
            EvaluatedApplicationOutcome::Tolerant(body) => Outcome::Tolerant(body),
        }
    }
}

impl From<EvaluatedApplicationOutcome> for Outcome {
    fn from(outcome: EvaluatedApplicationOutcome) -> Self {
        Outcome::new(outcome, None)
    }
}

/// A build's outcome, step ids, hand-over key and topology, and whether it
/// preserved the selected checkpoint's arena.
type BuildAnswer =
    (Outcome, BTreeMap<String, catallax_recipe::StepId>, String, Option<Arc<handover::HandedTopology>>, bool);

/// Builds a legacy recipe, returning the body and the legacy step names' Catallax step ids.
#[allow(clippy::too_many_arguments)]
fn build(
    input: &Value,
    op: OpKind,
    parents: &[Arc<Solid>],
    prefix: Option<&AppBody>,
    retained: Option<&AppBody>,
    files: &catallax_features::ImportFiles<'_>,
    opened: &catallax_features::OpenedFiles,
    questions: Option<&mut Vec<Value>>,
    offered: &BTreeMap<String, handover::Offer>,
    stand_in: &[OpKind],
) -> KernelResult<BuildAnswer> {
    let converted = converted_recipe(input, op)?;
    if let Some(questions) = questions {
        let problem = serde_json::to_value(&converted.recipe).expect("Catallax recipes serialize");
        questions.push(json!({"format":"catallax-question/1", "source":"recipe", "problem":problem}));
    }
    let key = handover::key(&converted.recipe);
    if let Some(offer) = offered.get(&key) {
        // A build that reads no files is adopted unread when its names came with it.
        if files.is_empty()
            && let Some(app) = AppBody::offered(offer.clone(), &converted.recipe)
        {
            return Ok((Outcome::Exact(app), converted.steps, key, offer.topology.clone(), false));
        }
        // An offer whose bytes cannot be read is passed over; the build is evaluated instead.
        if let Ok(built) = offer.built()
            && let Some(app) = AppBody::adopted(built, &converted.recipe)
        {
            return Ok((Outcome::Exact(app), converted.steps, key, offer.topology.clone(), false));
        }
    }
    // An offered or adopted body has no local continuation; don't read its geometry for one.
    // Locally built checkpoints use the same default decider policy below.
    let prefix = prefix.and_then(|app| app.checkpoint.continuation());
    let (leading, keeps_arena) = prefix.map_or((0, false), |checkpoint| {
        let prior = checkpoint.built().recipe();
        if converted.recipe.format != prior.format {
            return (0, false);
        }
        let shared = prior.steps.iter().zip(&converted.recipe.steps).take_while(|(old, new)| old == new).count();
        (shared, shared == prior.steps.len())
    });
    let retained = retained.and_then(|app| app.checkpoint.continuation()).filter(|checkpoint| {
        let prior = checkpoint.built().recipe();
        prior.format == converted.recipe.format
            && prior.steps.len().min(converted.recipe.steps.len()) > leading
            && prior.steps.iter().zip(&converted.recipe.steps).take(leading + 1).all(|(old, new)| old == new)
    });
    // Face areas can follow the ordinary input's arena, not a rewound edit source.
    let continued = retained.is_none() && keeps_arena;
    let prefix = retained.or(prefix).cloned();
    // Catallax tries the exact construction first and returns a numerical body, built
    // within its stated tolerance, where only that construction succeeds. Either is kept
    // as Catallax built it, never turned into a refusal or the other kind.
    let mut decider = Decider::default();
    let (outcome, work) = RequestPolicy::Edit.run(|| {
        if catallax_features::general_sweep::requires_numerical(&converted.recipe) {
            sweep::build_fitted(&converted.recipe, &mut decider).map(|(outcome, fitted)| (outcome, Some(fitted)))
        } else {
            // A wrap onto a cylinder has no exact build, and a plain loft between profiles
            // whose corresponding points join off any plane has no exact proof. Catallax
            // says so, and builds each within its stated tolerance instead.
            match catallax_app::build_with_opened_without_display(
                &converted.recipe,
                prefix,
                files,
                opened,
                &mut decider,
            ) {
                Err(error)
                    if matches!(error.code(), "wrap.requires-numerical-evaluation" | "loft.admissibility-unproven") =>
                {
                    sweep::build_fitted(&converted.recipe, &mut decider)
                        .map(|(outcome, fitted)| (outcome, Some(fitted)))
                }
                built => built.map(|outcome| (outcome, None)),
            }
        }
    });
    if work.exhausted_here() && work.request.limit == request::EDIT_STOPGAP_WORK {
        NO_CONSTRUCTION.set(true);
        return Err(KernelError::Failed { op, code: 0, message: request::EDIT_STOPGAP_REFUSAL.into() });
    }
    let (outcome, fitted) = if work.exhausted_here() { Err(Error::ResourceLimit) } else { outcome }.map_err(|e| {
        NO_CONSTRUCTION.set(!judges(&e));
        let spline = input["steps"].as_array()
            .and_then(|steps| steps.iter().find(|step| step["id"] == input["result"]))
            .and_then(|step| step["path"]["segments"].as_array())
            .is_some_and(|segments| segments.iter().any(|s| s["kind"] == "spline"));
        if op == OpKind::Sweep && spline && e.code() == "features.unsupported-path" {
            KernelError::InvalidInput("This spline sweep was refused because it needs one spline segment and a profile that keeps its direction".into())
        } else if op == OpKind::Fillet
            && let Some(reaches) = fillet_reaches(&e, parents)
        {
            reaches
        } else {
            build_error(op, e)
        }
    })?;
    // Checked before anything else reads the build, so no stand-in hides it.
    if op == OpKind::Fillet
        && let EvaluatedApplicationOutcome::Exact(app) = &outcome
        && let Some(refusal) = stopped_short(app.checkpoint.built(), input["result"].as_str().unwrap_or_default())
    {
        return Err(refusal);
    }
    #[cfg(feature = "numerical-stand-in")]
    let (outcome, fitted) = if stand_in.contains(&op) {
        let outcome = stand_in::numerical(outcome, &converted.recipe).map_err(|e| KernelError::Failed {
            op,
            code: 0,
            message: format!("{}: {}", e.code, e.detail),
        })?;
        (outcome, None)
    } else {
        (outcome, fitted)
    };
    #[cfg(not(feature = "numerical-stand-in"))]
    let _ = stand_in;
    Ok((Outcome::new(outcome, fitted), converted.steps, key, None, continued))
}

/// What a Catallax fillet refusal writes before each face of the input body the fillet
/// would run into, followed by the face's handle as Catallax prints it: "; reaches face #12".
const REACHES: &str = "; reaches face #";

/// What a Catallax `fillet.radius-too-large` refusal writes before the faces a ball of
/// that radius cannot touch at once, as a JSON list of each face's origins:
/// `; limiting contact supports [[{"step":"op_3",...}],[{"step":"op_45",...}]]`.
const LIMITING_SUPPORTS: &str = "; limiting contact supports ";

/// A fillet Catallax refused because it would run into faces other than those beside
/// its edges, or because no ball of its radius touches two faces at once, with those
/// faces as the input body's ids. `None` when the refusal names no such face, or names
/// one the input body does not have.
fn fillet_reaches(error: &Error, parents: &[Arc<Solid>]) -> Option<KernelError> {
    let Error::Build(catallax_features::BuildError::Geometry { refusal, .. }) = error else { return None };
    let handles = reached_handles(&refusal.detail);
    let (faces, between) = if handles.is_empty() {
        let supports = limiting_supports(&refusal.detail)?;
        let mut faces = Vec::new();
        for support in &supports {
            let made = parents.iter().map(|parent| parent.ids.faces_made_by(support)).find(|made| !made.is_empty())?;
            for face in made {
                if !faces.contains(&face) {
                    faces.push(face);
                }
            }
        }
        (faces, true)
    } else {
        let faces = handles
            .iter()
            .map(|index| {
                parents.iter().find_map(|parent| {
                    parent.ids.faces.iter().find_map(|(cat, face)| (cat.index() == *index).then_some(*face))
                })
            })
            .collect::<Option<Vec<FaceId>>>()?;
        (faces, false)
    };
    if faces.is_empty() {
        return None;
    }
    let radius_limit_mm = refusal
        .detail
        .split("; radius limit ")
        .skip(1)
        .filter_map(|rest| rest.split_once(" mm")?.0.parse::<f64>().ok())
        .filter(|limit| limit.is_finite() && *limit > 0.0)
        .min_by(f64::total_cmp);
    Some(KernelError::FilletReaches { faces, between, radius_limit_mm, message: format!("{}: {error}", error.code()) })
}

/// The origins of each face a refusal names after [`LIMITING_SUPPORTS`], first list only.
fn limiting_supports(detail: &str) -> Option<Vec<Vec<catallax_recipe::Origin>>> {
    let (_, rest) = detail.split_once(LIMITING_SUPPORTS)?;
    let mut list = serde_json::Deserializer::from_str(rest).into_iter::<Vec<Vec<catallax_recipe::Origin>>>();
    list.next()?.ok().filter(|supports| !supports.is_empty())
}

/// The face handles a refusal names after [`REACHES`], in order, each once.
fn reached_handles(detail: &str) -> Vec<u32> {
    let mut handles = Vec::new();
    for rest in detail.split(REACHES).skip(1) {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(index) = digits.parse()
            && !handles.contains(&index)
        {
            handles.push(index);
        }
    }
    handles
}

fn loft_fillet_refusal(error: &Error) -> Option<&'static str> {
    let Error::Build(catallax_features::BuildError::Geometry { refusal, .. }) = error else { return None };
    if refusal.code != "fillet.unsupported-spline" {
        return None;
    }
    Some(if refusal.detail.starts_with("a spline fillet's side face must be its whole patch, with no other trims") {
        "Fillet cannot round this loft edge because a side face has already been trimmed. Choose an edge on an untrimmed face"
    } else {
        "Fillet cannot round this loft edge. Pick an outside edge with untrimmed side faces and flat end faces"
    })
}

thread_local! {
    /// Whether the last build on this thread was refused for want of a construction, so that
    /// another one may still make the shape. See [`judges`].
    static NO_CONSTRUCTION: Cell<bool> = const { Cell::new(false) };
}

/// Whether a refusal is an answer about the shape that was asked for, such as a result that
/// touches itself or a radius that does not fit. The others say that this way of building has no
/// construction for it, or came to no answer.
fn judges(error: &Error) -> bool {
    let judged = |code: &str| {
        let (piece, reason) = code.split_once('.').unwrap_or((code, ""));
        match piece {
            // What exact numbers do not decide, and curves and surfaces with no exact form.
            "numbers" | "intersect" | "shapes" | "trace" => false,
            "application" => reason != "work-limit",
            "boolean" => matches!(reason, "self-touching-shell" | "not-solid" | "contact-empty" | "tolerant-empty"),
            "fillet" | "chamfer" => {
                let asked = ["ambiguous-", "conflicting-", "incompatible-", "invalid-", "lost-", "non-positive-"];
                matches!(
                    reason,
                    "radius-too-large" | "unsupported-overflow" | "tolerant-clearance" | "contact-off-face"
                ) || reason.starts_with("setback-")
                    || asked.iter().any(|kind| reason.starts_with(kind))
            }
            _ => {
                let unbuilt = ["unsupported-", "numerical-", "requires-"].iter().any(|kind| reason.starts_with(kind));
                !(unbuilt || reason.ends_with("-required") || reason.ends_with("-unproven"))
            }
        }
    };
    let Error::Build(catallax_features::BuildError::Geometry { refusal, .. }) = error else {
        return judged(error.code());
    };
    // A round that two ways of building refused names the reason of each.
    let each = refusal.detail.split("refused ").skip(1).filter_map(|rest| rest.split_once(": "));
    refusal.undecided().is_none() && each.map(|(code, _)| code).chain([refusal.code]).any(judged)
}

/// Why a wall or a hole has no room where it was asked for.
fn place_refusal(op: OpKind, error: &Error) -> Option<KernelError> {
    let (what, next) = match error.code() {
        "tolerant.too-thick" => {
            let Error::Build(catallax_features::BuildError::Geometry { refusal, .. }) = error else { return None };
            let most = refusal.detail.rsplit_once("works is ").and_then(|(_, rest)| rest.split_whitespace().next());
            let (what, smaller, size) = if op == OpKind::Offset {
                ("The distance is too large for this body", "try a smaller distance", "a distance")
            } else {
                ("The wall is too thick for this body", "try a thinner wall", "a wall")
            };
            let next = most.map_or(smaller.into(), |most| format!("try {size} of {most} mm or less"));
            return Some(KernelError::cannot(what, next));
        }
        "tolerant.level-edge" => (
            "This body has an edge that fades into a smooth face, so its wall cannot be built",
            "round that edge first or hollow the body before the step that made it",
        ),
        "tolerant.lost-face" => ("A face to leave open is no longer on the body", "pick the open faces again"),
        "hole.start-beside-wall" => (
            "The hole starts on a curved face with a wall within its width",
            "start it farther from the wall or make it narrower",
        ),
        "hole.start-unclear" | "field.hole-start" => {
            ("There is no face where this hole starts", "place it on a face of the body")
        }
        _ => return None,
    };
    Some(KernelError::cannot(what, next))
}

fn build_error(op: OpKind, error: Error) -> KernelError {
    if op == OpKind::Form {
        return form::refusal(&error);
    }
    // A step that has no construction on a body built within a tolerance.
    if error.code().starts_with("features.tolerant") {
        return approximate::feature_after();
    }
    if error.code() == "mesh-boolean.non-manifold" {
        return KernelError::InvalidInput(
            "These meshes would meet only along an edge or at a point. Move one so they overlap or stand apart".into(),
        );
    }
    if error.code() == "tolerant.empty" {
        return KernelError::Unsupported(NOTHING_LEFT.into());
    }
    if let Some(refused) = place_refusal(op, &error) {
        return refused;
    }
    if let Some(refused) = sweep::offset_refusal(error.code()) {
        return refused;
    }
    if matches!(op, OpKind::Bend | OpKind::Twist | OpKind::Split | OpKind::Imprint) {
        return shape::refusal(error.code());
    }
    if op == OpKind::Wrap && error.code().starts_with("wrap.") {
        return shape::wrap_refusal(error.code());
    }
    if op == OpKind::Fill && (error.code().starts_with("fill.") || error.code() == "shapes.rational-patch-unproven") {
        return shape::fill_refusal(error.code());
    }
    if op == OpKind::ExtrudeFrom && error.code() == "boolean.classify-ambiguous" {
        return KernelError::cannot(
            "The extrusion cannot be joined to the part along its start face",
            "move the sketch or pick another start face",
        );
    }
    // A sharp taper is the draft arrangement of an extrusion's sides.
    if op == OpKind::Extrude && error.code().starts_with("draft.") {
        return if matches!(
            error.code(),
            "draft.reversed-solid"
                | "draft.self-touching-shell"
                | "draft.oblique-annulus-crossing"
                | "draft.oblique-annulus-reversed"
                | "draft.oblique-annulus-touching"
        ) {
            KernelError::cannot(
                "The sharp taper closes up or crosses itself before the end",
                "use a smaller angle or depth",
            )
        } else {
            KernelError::cannot("This outline cannot be tapered", "use a smaller angle or a simpler outline")
        };
    }
    if matches!(op, OpKind::ExtrudeTo | OpKind::ExtrudeFrom | OpKind::Extrude | OpKind::Shell)
        && matches!(
            error.code(),
            "features.unsupported-curved-limit"
                | "features.unsupported-limit-surface"
                | "intersect.traced-pair-required"
                | "distance.unsupported-envelope"
                | "distance.cylinder-domain"
                | "features.unsupported-taper"
        )
    {
        return match (op, error.code()) {
            (OpKind::Shell, _) => {
                KernelError::cannot("This body cannot be hollowed", "try a thinner wall or open other faces")
            }
            (_, "features.unsupported-taper") => {
                KernelError::cannot("This outline cannot be tapered", "use a smaller angle or a simpler outline")
            }
            (_, "features.unsupported-curved-limit" | "features.unsupported-limit-surface") => {
                KernelError::cannot(LIMIT_FACE.0, LIMIT_FACE.1)
            }
            (OpKind::Extrude, _) => {
                KernelError::cannot("This extrusion could not be built", "try another depth or a simpler outline")
            }
            _ => KernelError::cannot(
                "The extrusion could not be built from or up to that face",
                "pick another face or give it a depth",
            ),
        };
    }
    if op == OpKind::Sweep {
        return sweep::refusal(error.code());
    }
    if matches!(op, OpKind::Offset | OpKind::Thicken) {
        return distance::refusal(op, error.code());
    }
    if op == OpKind::Pattern {
        return feature_pattern::refusal(error.code());
    }
    if op == OpKind::Loft {
        return loft::refusal(error.code());
    }
    if op == OpKind::Fillet
        && let Some(message) = loft_fillet_refusal(&error)
    {
        return KernelError::InvalidInput(message.into());
    }
    let code = error.code();
    if matches!(error, Error::Conversion(catallax_app::soliddraft::ConversionError::NotYet { .. })) {
        return KernelError::cannot(
            "This feature cannot be built from these inputs",
            "change its options or pick other faces",
        );
    }
    KernelError::Failed { op, code: 0, message: format!("{code}: {error}") }
}

/// A body whose coordinates a display cannot hold.
fn too_far_to_display() -> KernelError {
    KernelError::cannot("This shape is too far from the origin to be displayed", "move it nearer to the origin")
}

fn query_error(query: &str, error: catallax_numbers::Refusal) -> KernelError {
    if error.code == "mesh.vertex-limit" {
        return KernelError::InvalidInput(
            "This shape needs too much detail to display accurately. Try a smoother path or a simpler profile.".into(),
        );
    }
    KernelError::QueryFailed { query: query.into(), code: 0, message: format!("{}: {}", error.code, error.detail) }
}

/// The work proving a body's weight may take before it is measured on its faces instead, for one
/// whose proof is seldom worth more. Of 137 public parts that open exact 70 prove theirs within
/// this, and 20 times as much proves 5 more. The others are measured in a second or two, to
/// 0.0015%.
const WEIGHT_WORK: u64 = 1_000_000;

/// The work proving the weight of a body built here may take. Catallax integrates a spline face
/// that a round wall cuts along the curve where the two meet, and of the bosses and posts tried
/// none was proved within 100,000,000 units, which take over a minute. Measured on their faces
/// they are within 0.0011%. A spline face with straight cuts is proved in 40,000.
fn mass_proof(model: &catallax_topology::Model, body: catallax_topology::BodyId) -> u64 {
    use catallax_shapes::Curve;
    let cut = |curve: &Curve| matches!(curve, Curve::PatchSection(_) | Curve::PatchPair(_));
    let cut = model.edges_of_body(body).into_iter().any(|edge| cut(model.geom().curve(model.edge(edge).curve)));
    if cut { WEIGHT_WORK } else { MASS_WORK }
}

/// An exact body's mass properties, within the enclosures Catallax proves for them. `None`
/// where it has no proof for the body's spline faces, or only one too wide to show.
fn proven_mass(solid: &Solid) -> KernelResult<Option<MassProperties>> {
    let built = solid.app.checkpoint.built();
    let accuracy = catallax_measure::Accuracy::default();
    let fitted = built.model.blend_base(built.result).is_some();
    let mass = numerical("mass_properties", |dec| {
        let mut measure = || catallax_measure::mass_properties(&built.model, built.result, &accuracy, dec);
        let result = if fitted { catallax_numbers::refund_on_refusal(measure) } else { measure() };
        match result {
            // A failure to enclose second moments must not hide measurements we already offer.
            Err(_) if fitted => {
                let measured = catallax_measure::volume_area_centroid(&built.model, built.result, &accuracy, dec)?;
                Ok(catallax_numbers::Answer::with_marks(
                    catallax_measure::MassProperties {
                        volume: measured.value.volume,
                        area: measured.value.area,
                        centroid: measured.value.centroid,
                        inertia: None,
                    },
                    measured.marks,
                ))
            }
            result => result,
        }
    });
    let mass = match mass {
        Ok(answer) => answer.value,
        // A spline face whose moments the measure cannot enclose within its
        // budget, or a trimmed piece of a spline face it has no measure for.
        Err(refusal)
            if matches!(
                refusal.code,
                "measure.budget-exhausted" | "measure.unsupported-surface" | "numbers.geometric-gap-unproven"
            ) && solid.has_splines() =>
        {
            return Ok(None);
        }
        Err(refusal) => return Err(query_error("mass_properties", refusal)),
    };
    let Some(centroid) = &mass.centroid else {
        return Err(KernelError::cannot("An empty body has no mass properties", "pick a body with material"));
    };
    if !fitted {
        return Ok(convert::mass(&mass));
    }
    // The interval of a fitted body's inertia is shown with it, however wide.
    let inertia_enclosure = mass.inertia.as_ref().map(|tensor| {
        tensor.each_ref().map(|row| row.each_ref().map(|entry| [-step::f64_up(&(-&entry.lo)), step::f64_up(&entry.hi)]))
    });
    Ok(Some(MassProperties {
        volume: convert::midpoint(&mass.volume).into(),
        area: convert::midpoint(&mass.area),
        centroid: Vec3::from(centroid.each_ref().map(convert::midpoint)),
        inertia: mass.inertia.map(|i| i.map(|row| row.each_ref().map(convert::midpoint))),
        inertia_enclosure,
    }))
}

/// An exact body's mass properties without a proof, for when there is none or it takes more
/// work than a request may do: measured on its faces as an approximate body's are, or from
/// its display alone where its faces cannot be read one by one. Either way they say how far
/// they may be off. Also whether more to spend would give the same.
fn estimated_mass(solid: &Solid) -> KernelResult<(MassProperties, bool)> {
    let answer = solid.rendering()?;
    let display = match answer.as_ref() {
        catallax_numbers::OperationResult::Proven(answer) => &answer.value,
        catallax_numbers::OperationResult::Bounded(answer) => answer.value(),
        catallax_numbers::OperationResult::Refused(refusal) => {
            return Err(query_error("mass_properties", refusal.clone()));
        }
    };
    let built = solid.app.checkpoint.built();
    let model = &built.model;
    let key = |face: catallax_topology::FaceId| face.index().to_string();
    let sample = approximate::Sample {
        positions: display.geometry.positions.clone(),
        triangles: (display.geometry.triangles.iter())
            .map(|triangle| catallax_mesh::Triangle { vertices: triangle.vertices, face: key(triangle.face) })
            .collect(),
        ..Default::default()
    };
    let chord = MeshOptions::default().chord_tolerance.to_f64_nearest();
    let (measured, _) = RequestPolicy::Mass.run(|| {
        let mut dec = catallax_numbers::Decider::default();
        let surfaces = approximate::model_surfaces(model, built.result, key, &mut dec).ok()?;
        approximate::measure_on_faces(&sample, &surfaces, chord, approximate::WALK_WORK, &mut dec).ok()
    });
    if let Some(measured) = measured {
        return Ok((measured.mass, measured.settled));
    }
    // The display's measured distance from the curved faces, over their area, bounds how
    // much volume it can miss.
    let mass = display_mass(solid)?;
    let curved = |face| !matches!(model.geom().surface(model.face(face).surface), catallax_shapes::Surface::Plane(_));
    let corner = |vertex: usize| Vec3::from(display.geometry.positions[vertex]);
    let area: f64 = display
        .geometry
        .triangles
        .iter()
        .filter(|triangle| curved(triangle.face))
        .map(|triangle| {
            let [a, b, c] = triangle.vertices.map(corner);
            (b - a).cross(c - a).length() * 0.5
        })
        .sum();
    let missed = area * display.measurement.maximum_deviation.to_f64_nearest();
    let volume = mass.volume.marked(MassEstimate { volume_error: Some(missed / mass.volume.without_mark()) });
    Ok((MassProperties { volume, ..mass }, false))
}

/// The mass properties of what an exact body's display encloses, marked as an estimate.
fn display_mass(solid: &Solid) -> KernelResult<MassProperties> {
    let answer = solid.rendering()?;
    let mesh = match answer.as_ref() {
        catallax_numbers::OperationResult::Proven(answer) => &answer.value,
        catallax_numbers::OperationResult::Bounded(answer) => answer.value(),
        catallax_numbers::OperationResult::Refused(refusal) => {
            return Err(query_error("mass_properties", refusal.clone()));
        }
    };
    let positions: Vec<Vec3> = mesh.geometry.positions.iter().copied().map(Vec3::from).collect();
    let triangles: Vec<[usize; 3]> = mesh.geometry.triangles.iter().map(|t| t.vertices).collect();
    approximate::mass_of_closed(&positions, &triangles).map_err(|why| KernelError::Unsupported(why.into()))
}

/// Refuses a certified mesh whose chord bound the interface's f32 positions would break.
fn survives_f32(mesh: &catallax_mesh::Mesh, options: &MeshOptions) -> KernelResult<()> {
    let rounding_budget = options.chord_tolerance.to_f64_nearest();
    if mesh.positions.iter().any(|p| {
        let rounded = p.map(|v| f64::from(v as f32));
        !rounded.iter().all(|v| v.is_finite()) || Vec3::from(*p).distance(rounded.into()) > rounding_budget
    }) {
        return Err(KernelError::cannot(
            "This shape is too far from the origin for its size to be displayed",
            "move it nearer to the origin",
        ));
    }
    Ok(())
}

fn numerical<T>(
    operation: &str,
    run: impl FnOnce(&mut Decider) -> Result<catallax_numbers::Answer<T>, catallax_numbers::Refusal>,
) -> Result<catallax_numbers::Answer<T>, catallax_numbers::Refusal> {
    let mut decider = Decider::default();
    let span = catallax_numbers::OperationSpan::begin("brep", &operation, operation, &decider);
    let result = run(&mut decider);
    span.finish(&decider, result.as_ref().err(), result.as_ref().ok().map(|a| &a.marks));
    result
}

/// Whether a certified display spent the whole allowance it was given for itself. One that
/// ran out inside a caller's allowance is the caller's refusal, and carries another code.
fn out_of_display_work(error: &KernelError) -> bool {
    matches!(error, KernelError::QueryFailed { message, .. } if message.starts_with(Error::ResourceLimit.code()))
}

/// A rational lower bound of pi, so a requested angle in degrees becomes a bound in
/// radians that is never looser than asked.
const PI_BELOW: (i64, i64) = (314_159_265, 100_000_000);

fn options(params: &TessellationParams) -> KernelResult<MeshOptions> {
    let values = [
        params.chord_height,
        params.curve_angle_deg,
        params.surface_angle_deg,
        params.max_edge_length,
        params.max_aspect_ratio,
    ];
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(KernelError::InvalidInput("tessellation controls must be finite and nonnegative".into()));
    }
    let exact = |v: f64| Rational::parse(&v.to_string()).map_err(|e| KernelError::InvalidInput(e.to_string()));
    let mut options = MeshOptions::default();
    if params.chord_height > 0.0 {
        // Only an explicit bound needs room for the trait's f32 positions.
        // Zero disables this control; keep the already-certified native default.
        options.chord_tolerance = &exact(params.chord_height)? / &Rational::from_i64(2);
    }
    if params.surface_angle_deg > 0.0 {
        let pi = Rational::from_ratio(PI_BELOW.0, PI_BELOW.1).expect("pi bound");
        options.angular_deviation = Some(&(&exact(params.surface_angle_deg)? * &pi) / &Rational::from_i64(180));
    }
    if params.max_edge_length > 0.0 {
        options.max_edge_length = Some(exact(params.max_edge_length)?);
    }
    if params.max_aspect_ratio > 0.0 {
        options.max_aspect_ratio = Some(exact(params.max_aspect_ratio)?);
    }
    Ok(options)
}

fn edge_proof_run(
    report: catallax_app::EdgeProofReport,
    started: Option<u64>,
    id: impl Fn(catallax_app::EdgeProofKey) -> Option<EdgeId>,
) -> KernelResult<EdgeProofRun> {
    use catallax_app::EdgeProofOutcome;

    let cpu_ns = started.zip(proof_clock::proof_cpu_ns()).and_then(|(start, end)| end.checked_sub(start));
    let edges = report
        .edges
        .into_iter()
        .map(|row| {
            let edge = id(row.edge).ok_or_else(|| KernelError::QueryFailed {
                query: "prove_edges".into(),
                code: -1,
                message: "A reported edge has no interface identity".into(),
            })?;
            let bound_mm = match row.outcome {
                EdgeProofOutcome::Proved { upper_mm } => {
                    let mut bound = upper_mm.to_f64_nearest();
                    if Rational::from_f64_exact(bound).is_some_and(|value| value < upper_mm) {
                        bound = bound.next_up();
                    }
                    Some(bound)
                }
                EdgeProofOutcome::CouldNotProve(_) => None,
            };
            Ok(EdgeProof { edge, bound_mm })
        })
        .collect::<KernelResult<_>>()?;
    // Both Catallax whole-edge routines run serially on the calling thread.
    Ok(EdgeProofRun { edges, work_used: report.work, cpu_ns, threads_used: 1 })
}

impl CatallaxKernel {
    /// Stores a profile as a body to sweep, placed at `pose` when the plane in doubles is
    /// not the exact one.
    fn profile_body(&self, tag: &OpTag, profile: &Profile, pose: Option<Value>) -> KernelResult<OpResult> {
        profile.check()?;
        let mut state = self.state()?;
        let mut step = json!({
            "op":"profile", "plane":profile.plane,
            "loops":{"outer":profile.outer,"holes":profile.holes}
        });
        let mut checked = step.clone();
        if let Some(pose) = pose {
            step["pose"] = pose;
        }
        let (seq, result) = construction::profile_identity(self, &mut state, tag, &mut step);
        checked["id"] = result.clone().into();
        // Conversion validates the exact frame and joined profile without manufacturing a sheet.
        // The converter requires a body result, so validate with a structural extrusion only.
        let input = json!({
            "format":"soliddraft-recipe/1","name":"profile",
            "steps":[checked, {"id":"check_body","op":"extrude","profile":result,"distance":1}],
            "result":"check_body"
        });
        catallax_app::soliddraft::convert(&input.to_string())
            .map_err(|e| build_error(OpKind::Profile, Error::Conversion(e)))?;
        let record = HistoryRecord {
            seq,
            tag: tag.clone(),
            op: OpKind::Profile,
            faces: EntityChanges::default(),
            edges: EntityChanges::default(),
            vertices: EntityChanges::default(),
            face_roles: vec![],
        };
        let body = BodyId::from_raw(state.id());
        state.bodies.insert(
            body,
            Stored {
                steps: BTreeMap::from([(seq, step)]),
                result,
                history: vec![record.clone()],
                solid: None,
                approximate: None,
            },
        );
        Ok(OpResult { body, record })
    }
}

impl Kernel for CatallaxKernel {
    fn scan_reference(
        &self,
        source: &soliddraft_kernel_api::scan::ScanSource,
    ) -> KernelResult<soliddraft_kernel_api::scan::ScanReference> {
        self.observe("scan_reference", || scan::reference(source))
    }

    fn fit_scan(
        &self,
        source: &soliddraft_kernel_api::scan::ScanSource,
    ) -> KernelResult<soliddraft_kernel_api::scan::FittedScan> {
        self.observe("fit_scan", || scan::fit(source))
    }

    fn build_scan_fit(
        &self,
        tag: &OpTag,
        source: &soliddraft_kernel_api::scan::ScanSource,
        fit: &soliddraft_kernel_api::scan::ScanFit,
    ) -> KernelResult<OpResult> {
        self.observe("build_scan_fit", || {
            scan::validate(source, fit)?;
            let mut state = self.state()?;
            state.files.entry(source.sha256.clone()).or_insert_with(|| source.bytes.clone().into());
            self.operation(
                state,
                tag,
                OpKind::ScanFit,
                &[],
                json!({"op":"scan_fit","file":{"sha256":source.sha256},"recipe":fit.recipe}),
            )
        })
    }

    fn body_relation(
        &self,
        a: PlacedBody,
        b: PlacedBody,
        clearance: Option<f64>,
        contact: f64,
    ) -> KernelResult<BodyRelation> {
        self.observe("body_relation", || {
            RequestPolicy::Query.run(|| body_relation::relation(self, a, b, clearance, contact)).0
        })
    }

    fn propose_import(&self, source: &[u8], options: &ImportOptions) -> KernelResult<ProposalSet> {
        self.observe("propose_import", || import::propose(self, ImportFormat::Step, source, options))
    }

    fn form_surface(&self, cage: &Cage) -> KernelResult<Vec<FormPatch>> {
        form::surface(&self.form_layout, cage)
    }

    fn form_crossing(&self, cage: &Cage) -> KernelResult<Vec<u32>> {
        form::crossing(cage)
    }

    fn form_solid(&self, tag: &OpTag, cage: &Cage) -> KernelResult<OpResult> {
        self.observe("form_solid", || form::solid(self, tag, cage))
    }

    fn import_step(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        self.observe("import_step", || self.import_body(ImportFormat::Step, tag, request))
    }

    fn propose_import_source(
        &self,
        format: ImportFormat,
        source: &[u8],
        options: &ImportOptions,
    ) -> KernelResult<ProposalSet> {
        self.observe("propose_import", || import::propose(self, format, source, options))
    }

    fn replace_import_file(&self, request: &FileReplacementRequest<'_>) -> KernelResult<FileReplacement> {
        import::replace_file(request)
    }

    fn keep_builds(&self) -> KernelResult<()> {
        self.state()?.kept.get_or_insert_with(Vec::new);
        Ok(())
    }

    fn hand_over(&self) -> KernelResult<Vec<u8>> {
        let mut state = self.state()?;
        let kept = state.kept.take().unwrap_or_default();
        // Topologies computed here and not handed over yet, by recipe key: a kept build's,
        // or one of a build handed over before its topology was computed.
        let mut topologies: BTreeMap<String, handover::HandedTopology> = BTreeMap::new();
        let kept_solids = std::mem::take(&mut state.kept_solids);
        let solids = state.bodies.values().filter_map(|stored| stored.solid.as_deref());
        for solid in solids.chain(kept_solids.iter().map(|solid| solid.as_ref())) {
            let Some(Ok(topology)) = solid.topology.get() else { continue };
            if solid.key.is_empty() || topologies.contains_key(&solid.key) {
                continue;
            }
            // The early display meshes sampled so far travel with the topology. Once it
            // has gone, the ones sampled since go with it again, as a display change asks.
            let unsent = |key: &String| !state.sent_previews.contains(&(solid.key.clone(), key.clone()));
            let made = solid.checked.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let mut checked = Vec::new();
            let mut refused = Vec::new();
            for (key, made) in made.into_iter().filter(|(key, _)| unsent(key)) {
                match made {
                    Ok((mesh, edges)) => checked.push(handover::HandedPreview { key, mesh, edges }),
                    Err(reason) => refused.push((key, reason)),
                }
            }
            let previews: Vec<_> = solid
                .previews
                .computed()
                .into_iter()
                .filter_map(|(key, preview)| {
                    let mesh = preview.as_ref().as_ref()?;
                    Some(handover::HandedPreview {
                        key: preview_key(&key),
                        mesh: convert::preview(mesh, &solid.ids),
                        edges: preview_edges(mesh, &solid.ids),
                    })
                })
                .filter(|preview| unsent(&preview.key))
                .chain(checked)
                .collect();
            if state.sent_topologies.contains(&solid.key) && previews.is_empty() && refused.is_empty() {
                continue;
            }
            let (faces, edges, vertices) = solid.ids.by_index();
            let pairs = |ids: Vec<(u32, u64)>| ids.into_iter().map(|(index, raw)| (raw, index)).collect();
            topologies.insert(
                solid.key.clone(),
                handover::HandedTopology {
                    previews,
                    refused,
                    topology: Topology::clone(topology),
                    faces: pairs(faces.into_iter().map(|(index, id)| (index, id.raw())).collect()),
                    edges: pairs(edges.into_iter().map(|(index, id)| (index, id.raw())).collect()),
                    vertices: pairs(vertices.into_iter().map(|(index, id)| (index, id.raw())).collect()),
                },
            );
        }
        let mut handed: Vec<handover::Handed> = kept
            .into_iter()
            .map(|(key, body, identity)| {
                let topology = topologies.remove(&key);
                handover::Handed { key, body: Some(body), topology, identity }
            })
            .collect();
        handed.extend(topologies.into_iter().map(|(key, topology)| handover::Handed {
            key,
            body: None,
            topology: Some(topology),
            identity: None,
        }));
        for entry in &handed {
            if let Some(topology) = &entry.topology {
                state.sent_topologies.insert(entry.key.clone());
                for key in topology
                    .previews
                    .iter()
                    .map(|preview| &preview.key)
                    .chain(topology.refused.iter().map(|(key, _)| key))
                {
                    state.sent_previews.insert((entry.key.clone(), key.clone()));
                }
            }
        }
        drop(state);
        handover::encode(&handed)
    }

    fn offer_builds(&self, source: u64, bytes: &[u8]) -> KernelResult<usize> {
        let received = handover::decode(bytes)?;
        let count = received.len();
        let mut state = self.state()?;
        for (key, received) in received {
            match received {
                handover::Received::Build(mut offer) => {
                    offer.reads = state.offer_reads.clone();
                    offer.source = source;
                    state.offered.insert(key, offer);
                }
                // A topology for a build offered before: the body built from it next takes it.
                // One sent again carries early display meshes sampled since, which join the
                // offer's and those of every body already built from the same recipe.
                handover::Received::Topology(topology) => {
                    for solid in state.bodies.values().filter_map(|stored| stored.solid.as_deref()) {
                        if solid.key != key {
                            continue;
                        }
                        let (faces, edges, _) = solid.ids.by_index();
                        if let Some(previews) = topology.renamed_previews(&faces, &edges) {
                            solid.handed_previews().extend(previews);
                        }
                        let mut refused =
                            solid.handed_refused.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        refused.extend(topology.refused.iter().cloned());
                    }
                    if let Some(offer) = state.offered.get_mut(&key) {
                        match &mut offer.topology {
                            Some(earlier) => {
                                let earlier = Arc::make_mut(earlier);
                                earlier.previews.extend(topology.previews.iter().cloned());
                                earlier.refused.extend(topology.refused.iter().cloned());
                            }
                            None => offer.topology = Some(topology),
                        }
                    }
                }
            }
        }
        Ok(count)
    }

    fn body_kind(&self, body: BodyId) -> KernelResult<BodyKind> {
        if self.field(body)?.is_some() {
            return Ok(BodyKind::Solid);
        }
        if let Some(approximate) = self.approximate(body)? {
            return Ok(approximate.kind());
        }
        Ok(if self.solid(body)?.app.is_surface() { BodyKind::Sheet } else { BodyKind::Solid })
    }

    fn topology_ready(&self, body: BodyId) -> KernelResult<bool> {
        if self.field(body)?.is_some() || self.approximate(body)?.is_some() {
            return Ok(true);
        }
        Ok(self.solid(body)?.topology.get().is_some())
    }

    fn body_accuracy(&self, body: BodyId) -> KernelResult<BodyAccuracy> {
        if self.field(body)?.is_some() {
            return Ok(BodyAccuracy::Exact);
        }
        Ok(self.approximate(body)?.map_or(BodyAccuracy::Exact, |approximate| approximate.accuracy()))
    }

    fn exact_unread(&self, body: BodyId) -> KernelResult<bool> {
        let state = self.state()?;
        Ok(state.get(body)?.solid.as_ref().is_some_and(|solid| !solid.app.checkpoint.is_read()))
    }

    fn read_exact(&self, body: BodyId) -> KernelResult<()> {
        let solid = self.state()?.get(body)?.solid.clone();
        // Read outside the lock, so other queries are not held for it.
        if let Some(solid) = solid {
            let _ = solid.app.checkpoint.built();
        }
        Ok(())
    }

    fn read_offers(&self, at_most: usize) -> KernelResult<usize> {
        // Read outside the lock; offers share their read result, so the build that takes
        // one later finds it read. An offer that came with its names is adopted unread,
        // so it is read only when exact geometry is asked of it.
        let unread: Vec<handover::Offer> =
            self.state()?.offered.values().filter(|offer| !offer.is_read() && !offer.has_identity()).cloned().collect();
        for offer in unread.iter().take(at_most) {
            let _ = offer.built();
        }
        Ok(unread.len().saturating_sub(at_most))
    }

    fn source_solids(&self, format: ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        self.observe("source_solids", || import::source_solids(self, format, source))
    }

    fn read_import(&self, format: ImportFormat, request: &ImportStepRequest<'_>) -> KernelResult<()> {
        self.observe("source_solids", || import::read_ahead(self, format, request))
    }

    fn source_solid_names(&self, format: ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        self.observe("source_solid_names", || import::source_solid_names(self, format, source))
    }

    fn import_source(
        &self,
        format: ImportFormat,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
    ) -> KernelResult<ImportStepResult> {
        let op = match format {
            ImportFormat::Step => "import_step",
            ImportFormat::Iges => "import_iges",
            ImportFormat::Mesh => "import_mesh",
        };
        self.observe(op, || self.import_body(format, tag, request))
    }

    fn backend(&self) -> BackendInfo {
        BackendInfo { name: "catallax".into(), version: CATALLAX_REVISION.into() }
    }

    fn create_body_from_profile(&self, tag: &OpTag, profile: &Profile) -> KernelResult<OpResult> {
        self.observe("create_body_from_profile", || self.profile_body(tag, profile, None))
    }

    fn create_profile_on_face(&self, tag: &OpTag, profile: &Profile, support: FaceSupport) -> KernelResult<OpResult> {
        self.observe("create_profile_on_face", || {
            let plane = self.face_plane(support.body, support.face)?;
            let pose = match &plane {
                Some(plane) => native::face_pose(plane, support.offset, &profile.plane)?,
                None => None,
            };
            self.profile_body(tag, profile, pose)
        })
    }

    fn face_slopes(&self, body: BodyId, pull: Vec3) -> KernelResult<Vec<soliddraft_kernel_api::slopes::FaceSlope>> {
        self.observe("face_slopes", || {
            if self.approximate(body)?.is_some() {
                let topology = self.topology(body)?;
                let mesh = self.rendering(body, &TessellationParams::default())?;
                return Ok(soliddraft_kernel_api::slopes::of_display(&topology, &mesh, pull));
            }
            slopes::face_slopes(self, body, pull)
        })
    }

    fn create_profile_moved(&self, tag: &OpTag, profile: &Profile, to: &ProfilePlace) -> KernelResult<OpResult> {
        self.observe("create_profile_moved", || {
            let mut onto = 0.0;
            let mut face = None;
            // A face whose numbers are not rational has no exact place to stand on.
            let mut exact = true;
            if let Some((body, id)) = to.face {
                let carriers = self.face_carriers(body)?;
                let on = carriers.iter().find(|carrier| carrier.id == id).and_then(|carrier| carrier.on_plane);
                let on = on.ok_or(KernelError::UnknownFace { body, face: id })?;
                onto = (on - profile.plane.origin).dot(profile.plane.normal);
                face = self.face_plane(body, id)?;
                exact = face.is_some();
            }
            let pose = if exact { native::moved_pose(&profile.plane, face.as_ref(), to)? } else { None };
            self.profile_body(tag, &Profile { plane: to.plane(&profile.plane, onto), ..profile.clone() }, pose)
        })
    }

    fn pieces(&self, body: BodyId) -> KernelResult<usize> {
        self.observe("pieces", || match self.approximate(body)? {
            Some(approximate) => Ok(approximate.topology()?.face_groups()),
            None => pieces::count(self, body),
        })
    }

    fn piece_ends(&self, body: BodyId, direction: Vec3) -> KernelResult<Vec<[Vec3; 2]>> {
        self.observe("piece_ends", || pieces::ends(self, body, direction))
    }

    fn pieces_holding(&self, body: BodyId, inner: BodyId) -> KernelResult<Vec<Option<usize>>> {
        self.observe("pieces_holding", || pieces::holding(self, body, inner))
    }

    fn extrude_tapered(&self, tag: &OpTag, profile: BodyId, distance: f64, angle: f64) -> KernelResult<OpResult> {
        self.observe("extrude", || {
            let state = self.state()?;
            let native = catallax_recipe::Operation::ExtrudeTapered {
                profile: state.step(profile)?,
                distance: native::number(distance, "Depth")?,
                angle: native::degrees(angle, "Taper angle")?,
            };
            self.operation(state, tag, OpKind::Extrude, &[profile], json!({"op":"extrude_tapered","native":native}))
        })
    }

    fn extrude(&self, tag: &OpTag, profile: BodyId, params: &Extrude) -> KernelResult<OpResult> {
        self.observe("extrude", || {
            let state = self.state()?;
            let p = state.get(profile)?;
            if p.solid.is_some() {
                return Err(KernelError::InvalidInput("extrude needs a profile".into()));
            }
            let step =
                json!({"op":"extrude","profile":p.result,"distance":params.distance,"direction":params.direction});
            self.operation(state, tag, OpKind::Extrude, &[profile], step)
        })
    }

    fn extrude_on_face(
        &self,
        tag: &OpTag,
        profile: &Profile,
        support: soliddraft_kernel_api::FaceSupport,
        distance: f64,
    ) -> KernelResult<OpResult> {
        profile.check()?;
        if self.approximate(support.body)?.is_some() {
            // The recipe names a face of an exact body to stand on. Here the sketch stands where
            // the face's plane is, and the sweep runs along the sketch's normal.
            let sheet = self.create_profile_on_face(&OpTag::new(format!("{}.profile", tag.0)), profile, support)?;
            let along = profile.plane.normal * distance.signum();
            let result = self.extrude(tag, sheet.body, &Extrude { distance: distance.abs(), direction: Some(along) });
            let _ = self.release(sheet.body);
            return result;
        }
        let local = Profile { plane: Plane::XY, ..profile.clone() };
        let sheet = self.create_body_from_profile(&OpTag::new(format!("{}.profile", tag.0)), &local)?;
        let result = self.observe("extrude_on_face", || {
            let state = self.state()?;
            let solid = state.feature_solid(support.body)?;
            let face = solid.cat_face(support.face, support.body)?;
            let origin = solid.app.names.faces[&face]
                .first()
                .ok_or_else(|| KernelError::InvalidInput("the supporting face has no origin".into()))?;
            // Exact axes on the face keep every number of the sweep rational.
            let x_direction = match solid.face_plane(support.body, support.face)? {
                Some(plane) => native::sketch_axis(&plane, profile.plane.x_dir)?,
                None => None,
            };
            let x_direction = match x_direction {
                Some(exact) => exact,
                None => native::vector(profile.plane.x_dir, "sketch X direction")?,
            };
            let native = catallax_recipe::Operation::ExtrudeOnFace {
                profile: state.step(sheet.body)?,
                body: state.step(support.body)?,
                face: native::pattern(origin),
                normal_direction: native::vector(profile.plane.normal, "sketch normal direction")?,
                x_direction,
                offset: native::number(support.offset, "sketch offset")?,
                distance: native::number(distance, "extrusion distance")?,
                placement: catallax_recipe::Pose::identity(),
            };
            self.native(
                state,
                tag,
                OpKind::Extrude,
                support.body,
                &[support.body, sheet.body],
                native,
                None,
                &[],
                Way::Recipe,
            )
        });
        let _ = self.release(sheet.body);
        result
    }

    fn create_profile_from_face(&self, tag: &OpTag, body: BodyId, face: FaceId) -> KernelResult<OpResult> {
        self.observe("create_profile_from_face", || {
            let native = loft::face_profile(self.solid(body)?.as_ref(), body, face)?;
            let mut state = self.state()?;
            let mut step = json!({"op":"native_profile","native":native});
            let (seq, result) = construction::profile_identity(self, &mut state, tag, &mut step);
            let record = HistoryRecord {
                seq,
                tag: tag.clone(),
                op: OpKind::Profile,
                faces: EntityChanges::default(),
                edges: EntityChanges::default(),
                vertices: EntityChanges::default(),
                face_roles: vec![],
            };
            let body = BodyId::from_raw(state.id());
            state.bodies.insert(
                body,
                Stored {
                    steps: BTreeMap::from([(seq, step)]),
                    result,
                    history: vec![record.clone()],
                    solid: None,
                    approximate: None,
                },
            );
            Ok(OpResult { body, record })
        })
    }

    fn loft(&self, tag: &OpTag, profiles: &[BodyId], shape: LoftShape) -> KernelResult<OpResult> {
        self.guided_loft(tag, profiles, shape, &[])
    }

    fn guided_loft(
        &self,
        tag: &OpTag,
        profiles: &[BodyId],
        shape: LoftShape,
        rails: &[Sweep],
    ) -> KernelResult<OpResult> {
        self.observe("loft", || {
            if rails.iter().any(|rail| rail.segments.len() != 1 || rail.orientation == SweepOrientation::Screw) {
                return Err(loft::refusal("loft.rail"));
            }
            if profiles.len() < 2 {
                return Err(loft::refusal("loft.sections"));
            }
            let state = self.state()?;
            let mut names = Vec::new();
            for profile in profiles {
                let p = state.get(*profile)?;
                if p.solid.is_some() {
                    return Err(loft::refusal("loft.incompatible-sections"));
                }
                names.push(p.result.clone());
            }
            let mut step = json!({"op":"loft","profiles":names,"shape":shape});
            if !rails.is_empty() {
                step["rails"] = json!(rails);
            }
            self.operation(state, tag, OpKind::Loft, profiles, step)
        })
        .map_err(|error| match error {
            KernelError::Unavailable(_) => loft::refusal(""),
            other => other,
        })
    }

    fn sweep(&self, tag: &OpTag, profile: BodyId, params: &soliddraft_kernel_api::Sweep) -> KernelResult<OpResult> {
        self.guided_sweep(tag, profile, params, None, 0.0)
    }

    fn guided_sweep(
        &self,
        tag: &OpTag,
        profile: BodyId,
        path: &soliddraft_kernel_api::Sweep,
        guide: Option<&soliddraft_kernel_api::Sweep>,
        twist_deg: f64,
    ) -> KernelResult<OpResult> {
        self.observe("sweep", || {
            sweep::path_steps("checked", path)?;
            sweep::check_turn(path, guide, twist_deg)?;
            let state = self.state()?;
            let p = state.get(profile)?;
            if p.solid.is_some() || p.approximate.is_some() {
                return Err(KernelError::InvalidInput("Select a closed sketch to sweep".into()));
            }
            let result = p.result.clone();
            // A plain sweep keeps the step it always had, so its saved builds still match.
            let mut step = json!({"op":"path_sweep", "profile":result, "path":path});
            if let Some(guide) = guide {
                step["guide"] = json!(guide);
            }
            if twist_deg != 0.0 {
                step["twist"] = json!(as_meant(twist_deg));
            }
            self.operation(state, tag, OpKind::Sweep, &[profile], step)
        })
        .map_err(|error| match error {
            KernelError::Unavailable(_) => sweep::refusal(""),
            other => other,
        })
    }

    fn revolve(&self, tag: &OpTag, profile: BodyId, params: &Revolve) -> KernelResult<OpResult> {
        self.observe("revolve", || {
            let state = self.state()?;
            let p = state.get(profile)?;
            if p.solid.is_some() {
                return Err(KernelError::InvalidInput("revolve needs a profile".into()));
            }
            let step = json!({
                "op":"revolve","profile":p.result,"axis_origin":params.axis_origin,
                "axis_direction":params.axis_direction,"angle_deg":as_meant(params.angle_deg)
            });
            self.operation(state, tag, OpKind::Revolve, &[profile], step)
        })
    }

    fn boolean(&self, tag: &OpTag, op: BooleanOp, target: BodyId, tool: BodyId) -> KernelResult<OpResult> {
        self.observe("boolean", || {
            let state = self.state()?;
            // Two meshes combine triangle by triangle and stay a mesh. The general Boolean
            // would treat each triangle as a face of its own and take far longer.
            if state.get(target)?.mesh() && state.get(tool)?.mesh() {
                let native = catallax_recipe::Operation::MeshBoolean {
                    kind: match op {
                        BooleanOp::Union => catallax_recipe::BooleanKind::Union,
                        BooleanOp::Subtract => catallax_recipe::BooleanKind::Subtract,
                        BooleanOp::Intersect => catallax_recipe::BooleanKind::Intersect,
                    },
                    target: state.step(target)?,
                    tool: state.step(tool)?,
                };
                return self.native(state, tag, op.kind(), target, &[target, tool], native, None, &[], Way::Recipe);
            }
            for body in [target, tool] {
                if state.within_tolerance(body).is_none() {
                    state.solid(body)?;
                }
            }
            // An exact tool cuts and joins a body by the body's own recipe, and so does a tool
            // the sweep evaluator makes, whose whole recipe it builds with the Boolean in it.
            let own = |body: BodyId| state.within_tolerance(body).is_none_or(|a| a.numerical());
            let sweeps = state.within_tolerance(tool).is_none() || state.get(tool)?.swept();
            let recipe = op != BooleanOp::Intersect && own(target) && own(tool) && sweeps;
            let step =
                json!({"op":"boolean","kind":op,"target":state.get(target)?.result,"tool":state.get(tool)?.result});
            drop(state);
            let bodies = [target, tool];
            let run = |way| self.operation_reading(self.state()?, tag, op.kind(), &bodies, &[], &[], step.clone(), way);
            self.either_way(&bodies, recipe, run)
        })
    }

    fn fillet(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], radius: f64) -> KernelResult<OpResult> {
        self.fillet_with_style(tag, body, edges, radius, FilletStyle::Circular)
    }

    fn fillet_with_style(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        radius: f64,
        style: FilletStyle,
    ) -> KernelResult<OpResult> {
        use catallax_recipe::{EdgeSelection, FilletCorner, FilletFit, Operation, RadiusLaw, VariableFilletEdge};

        self.observe("fillet", || {
            if edges.is_empty() {
                return Err(KernelError::InvalidInput("a fillet needs at least one edge".into()));
            }
            let curvature_corner = matches!(
                style,
                FilletStyle::CurvatureContinuousCorner | FilletStyle::CurvatureContinuousSetback { .. }
            );
            let radius = native::number(radius, "fillet radius")?;
            let only_round = || {
                KernelError::cannot(
                    "This fillet style cannot be made on these edges",
                    "use a round fillet or pick other edges",
                )
            };
            let run = |way| {
                let refs = self.edge_edit_refs(body, edges, way)?;
                let state = self.state()?;
                let input = state.step(body)?;
                let operation = match style {
                    FilletStyle::Circular
                    | FilletStyle::CurvatureContinuousCorner
                    | FilletStyle::CurvatureContinuousSetback { .. } => Operation::Fillet {
                        body: input,
                        edges: EdgeSelection::Refs(refs),
                        radius: radius.clone(),
                        overflow: None,
                        corner: curvature_corner.then_some(FilletCorner::Curvature),
                        setback: match style {
                            FilletStyle::CurvatureContinuousSetback { setback, .. } => {
                                Some(native::number(setback, "fillet setback")?)
                            }
                            _ => None,
                        },
                        fit: match style {
                            FilletStyle::CurvatureContinuousSetback { fit: SetbackFit::Reduce, .. } => {
                                Some(FilletFit::Reduce)
                            }
                            FilletStyle::CurvatureContinuousSetback { fit: SetbackFit::Taper, .. } => {
                                Some(FilletFit::Taper)
                            }
                            _ => None,
                        },
                    },
                    FilletStyle::CurvatureContinuous => {
                        if state.within_tolerance(body).is_some() {
                            return Err(only_round());
                        }
                        Operation::FilletG2 {
                            body: input,
                            edges: EdgeSelection::Refs(refs),
                            radius: radius.clone(),
                            fullness: None,
                        }
                    }
                    FilletStyle::Variable { end_radius, reverse } => {
                        let end = native::number(end_radius, "end radius")?;
                        if state.within_tolerance(body).is_some() {
                            return Err(only_round());
                        }
                        let solid = state.solid(body)?;
                        let edges = refs
                            .into_iter()
                            .zip(edges)
                            .map(|(edge, &id)| {
                                Ok(VariableFilletEdge {
                                    edge,
                                    from: solid.variable_start(body, id, reverse)?,
                                    radius: RadiusLaw::Linear { start: radius.clone(), end: end.clone() },
                                })
                            })
                            .collect::<KernelResult<Vec<_>>>()?;
                        Operation::FilletVariable { body: input, edges }
                    }
                };
                self.native(state, tag, OpKind::Fillet, body, &[body], operation, None, edges, way)
            };
            match self.either_way(&[body], true, run) {
                Err(KernelError::Failed { message, .. })
                    if curvature_corner
                        && message
                            .rsplit_once("numerical continuation refused ")
                            .map_or(message.as_str(), |(_, reason)| reason)
                            .contains("fillet.unsupported-corner") =>
                {
                    Err(KernelError::cannot(
                        "This fillet style cannot turn the corner where these edges meet",
                        "use a round fillet or pick fewer edges",
                    ))
                }
                Err(KernelError::Failed { message, .. })
                    if !style.is_circular()
                        && (message.contains("numerical continuation refused features.numerical-embedding")
                            || message.contains("numerical continuation refused fillet.unsupported-end")
                            || message.contains("features.numerical-fillet-closure")
                            || message.contains("features.tolerant-input")) =>
                {
                    Err(only_round())
                }
                result => result,
            }
        })
    }

    fn chamfer(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], distance: f64) -> KernelResult<OpResult> {
        self.chamfer_distances(tag, body, edges, distance, None)
    }

    fn chamfer_distances(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        distance: f64,
        other_distance: Option<f64>,
    ) -> KernelResult<OpResult> {
        self.observe("chamfer", || {
            if edges.is_empty() {
                return Err(KernelError::InvalidInput("a chamfer needs at least one edge".into()));
            }
            self.either_way(&[body], true, |way| {
                let refs = self.edge_edit_refs(body, edges, way)?;
                let state = self.state()?;
                let native = catallax_recipe::Operation::Chamfer {
                    body: state.step(body)?,
                    edges: catallax_recipe::EdgeSelection::Refs(refs),
                    distance: native::number(distance, "chamfer distance")?,
                    other_distance: other_distance.map(|d| native::number(d, "second chamfer distance")).transpose()?,
                };
                self.native(state, tag, OpKind::Chamfer, body, &[body], native, None, edges, way)
            })
        })
    }

    fn edit_imported_face(&self, tag: &OpTag, body: BodyId, face: FaceId, edit: FaceEdit) -> KernelResult<OpResult> {
        self.observe("edit_imported_face", || self.direct_face(tag, body, face, edit))
    }

    fn shell_all_faces(&self, body: BodyId, thickness: f64) -> KernelResult<()> {
        self.observe("shell", || {
            let state = self.state()?;
            state.feature_solid(body)?;
            let base = state.get(body)?.result.clone();
            let native = shell::all_faces(state.step(body)?, thickness)?;
            let step = json!({"op":"native","base":base,"native":native});
            let (state, evaluated) = self.evaluate(state, OpKind::Shell, &[body], &[], step, Way::Recipe)?;
            drop(state);
            let empty = match &evaluated.app {
                Outcome::Exact(app) => is_empty(app),
                Outcome::Approximate(outcome, _) => outcome.body().definition().faces.is_empty(),
                Outcome::Tolerant(_) => false,
            };
            if empty {
                Ok(())
            } else {
                Err(KernelError::Failed {
                    op: OpKind::Shell,
                    code: 0,
                    message: "opening every face left material behind".into(),
                })
            }
        })
    }

    fn shell(&self, tag: &OpTag, body: BodyId, open: &[FaceId], thickness: f64) -> KernelResult<OpResult> {
        self.observe("shell", || {
            self.either_way(&[body], false, |way| {
                let open = self.face_edit_refs(body, open, way)?;
                let state = self.state()?;
                let operation = shell::operation(state.step(body)?, open, thickness)?;
                self.native(state, tag, OpKind::Shell, body, &[body], operation, None, &[], way)
            })
        })
    }

    fn extrude_to(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        limit: &ExtrudeLimit,
    ) -> KernelResult<OpResult> {
        self.observe("extrude_to", || {
            let state = self.state()?;
            if state.get(profile)?.solid.is_some() {
                return Err(KernelError::InvalidInput("extrude_to needs a profile".into()));
            }
            let solid = state.feature_solid(target)?;
            let (target_step, profile_step) = (state.step(target)?, state.step(profile)?);
            let exact = direction.map(|d| native::vector(d, "sweep direction")).transpose()?;
            let native = match limit {
                ExtrudeLimit::UpToNext => catallax_recipe::Operation::ExtrudeNext {
                    target: target_step,
                    profile: profile_step,
                    direction: exact,
                },
                ExtrudeLimit::UpToFace { face } => catallax_recipe::Operation::ExtrudeTo {
                    target: target_step,
                    profile: profile_step,
                    direction: exact,
                    limit: solid.face_ref(*face, target)?,
                },
            };
            let sweep = json!({"profile": state.get(profile)?.result, "direction": direction});
            let base = state.get(target)?.result.clone();
            let step = json!({"op":"native","base":base,"native":native,"sweep":sweep});
            // The swept solid's history starts at the profile: the target is only read.
            self.operation_reading(state, tag, OpKind::ExtrudeTo, &[profile], &[target], &[], step, Way::Recipe)
        })
    }

    fn extrude_from(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        start: FaceId,
        distance: f64,
    ) -> KernelResult<OpResult> {
        self.observe("extrude_from", || {
            let state = self.state()?;
            if state.get(profile)?.solid.is_some() {
                return Err(KernelError::InvalidInput("extrude_from needs a profile".into()));
            }
            let solid = state.feature_solid(target)?;
            let (target_step, profile_step) = (state.step(target)?, state.step(profile)?);
            let exact = direction.map(|d| native::vector(d, "sweep direction")).transpose()?;
            let native = catallax_recipe::Operation::ExtrudeFrom {
                target: target_step,
                profile: profile_step,
                direction: exact,
                start: solid.face_ref(start, target)?,
                distance: native::number(distance, "extrusion distance")?,
            };
            let sweep = json!({"profile": state.get(profile)?.result, "direction": direction});
            let base = state.get(target)?.result.clone();
            let step = json!({"op":"native","base":base,"native":native,"sweep":sweep});
            // As for a limited sweep, the start face's body is only read.
            self.operation_reading(state, tag, OpKind::ExtrudeFrom, &[profile], &[target], &[], step, Way::Recipe)
        })
    }

    fn hole(&self, tag: &OpTag, body: BodyId, params: &Hole) -> KernelResult<OpResult> {
        self.observe("hole", || {
            let state = self.state()?;
            /// A body whose faces say where a hole starts. A field body is refused by
            /// `solid` as a terminal field.
            enum Held {
                Exact(Arc<Solid>),
                Approximate(Arc<approximate::Approximate>),
            }
            impl Held {
                fn drilled(&self) -> native::Drilled<'_> {
                    match self {
                        Held::Exact(solid) => native::Drilled::Exact(solid),
                        Held::Approximate(approximate) => native::Drilled::Approximate(approximate),
                    }
                }
            }
            let hold = |of: BodyId| match state.within_tolerance(of) {
                Some(approximate) => Ok(Held::Approximate(approximate.clone())),
                None => state.solid(of).map(Held::Exact),
            };
            // A stage of a stepped hole is placed from a face of an earlier body.
            let mut held = BTreeMap::new();
            for of in params.placements.iter().filter_map(|p| p.on_face.and_then(|on| on.of)) {
                if of != body && !held.contains_key(&of) {
                    held.insert(of, hold(of)?);
                }
            }
            let own = hold(body)?;
            let step = state.step(body)?;
            // The planes are read outside the lock: a body within a tolerance reads its file.
            drop(state);
            let others = held.iter().map(|(of, earlier)| (*of, earlier.drilled())).collect();
            let native = native::hole(step, own.drilled(), &others, body, params)?;
            self.either_way(&[body], false, |way| {
                self.native(self.state()?, tag, OpKind::Hole, body, &[body], native.clone(), None, &[], way)
            })
        })
    }

    fn edit_shape(&self, tag: &OpTag, body: BodyId, edit: ShapeEdit<BodyId>) -> KernelResult<OpResult> {
        self.observe(edit.kind().name(), || shape::apply(self, tag, body, edit))
    }

    fn wrap(&self, tag: &OpTag, body: BodyId, profile: BodyId, face: FaceId, params: &Wrap) -> KernelResult<OpResult> {
        self.observe("wrap", || shape::wrap(self, tag, body, profile, face, params))
    }

    fn fill(&self, tag: &OpTag, boundary: &soliddraft_kernel_api::Sweep) -> KernelResult<OpResult> {
        self.observe("fill", || shape::fill(self, tag, boundary))
    }

    fn offset(&self, tag: &OpTag, body: BodyId, distance: f64) -> KernelResult<OpResult> {
        self.observe("offset", || {
            let state = self.state()?;
            let input = state.get(body)?;
            if input.solid.as_ref().is_some_and(|s| s.app.is_surface())
                || input.approximate.as_ref().is_some_and(|a| a.sheet().is_some())
            {
                drop(state);
                return shape::sheet(self, tag, body, shape::SheetEdit::Offset(distance));
            }
            drop(state);
            self.either_way(&[body], false, |way| {
                let state = self.state()?;
                let operation = distance::offset(state.step(body)?, distance)?;
                self.native(state, tag, OpKind::Offset, body, &[body], operation, None, &[], way)
            })
        })
        .map_err(|error| match error {
            KernelError::Unavailable(_) => distance::refusal(OpKind::Offset, ""),
            KernelError::Unsupported(message) if message == NOTHING_LEFT => KernelError::InvalidInput(
                "Offset at this distance would remove the whole body. Use a smaller inward distance".into(),
            ),
            other => other,
        })
    }

    fn thicken(&self, tag: &OpTag, body: BodyId, params: &Thicken) -> KernelResult<OpResult> {
        self.observe("thicken", || {
            let state = self.state()?;
            let solid = state.feature_solid(body)?;
            let operation = distance::thicken(state.step(body)?, params, |face| solid.face_ref(face, body))?;
            self.native(state, tag, OpKind::Thicken, body, &[body], operation, None, &[], Way::Recipe)
        })
        .map_err(|error| match error {
            KernelError::Unavailable(_) => distance::refusal(OpKind::Thicken, ""),
            other => other,
        })
    }

    fn pattern_feature(
        &self,
        tag: &OpTag,
        body: BodyId,
        source: BodyId,
        before: Option<BodyId>,
        layout: &PatternLayout,
    ) -> KernelResult<OpResult> {
        self.observe("pattern_feature", || {
            let state = self.state()?;
            if state.within_tolerance(body).is_none() {
                state.solid(body)?;
                // The steps of an approximate source would build again as exact ones.
                if state.within_tolerance(source).is_some() {
                    return Err(approximate::feature_after());
                }
            }
            drop(state);
            self.either_way(&[body], true, |way| {
                let state = self.state()?;
                let source_body = state.get(source)?;
                let before_body = before.map(|id| state.get(id)).transpose()?;
                if way == Way::Recipe && state.within_tolerance(body).is_some() {
                    // Pattern the exact tool and subtract the whole set from the input of
                    // the original cut. Replaying the exact-feature expander would apply
                    // each cut separately and then self-union two numerical operands.
                    let cut = source_body.steps.last_key_value().map(|(_, step)| step);
                    let (Some(cut), Some(base)) = (cut, before) else { return Err(approximate::feature_after()) };
                    let target = &before_body.expect("a body before the feature").result;
                    if body != source
                        || cut["op"] != "boolean"
                        || cut["kind"] != "subtract"
                        || cut["target"] != target.as_str()
                    {
                        return Err(approximate::feature_after());
                    }
                    let step = json!({"op":"tolerant_cut_pattern", "base":cut["target"],
                        "tool":cut["tool"], "layout":layout});
                    return self.operation_reading(state, tag, OpKind::Pattern, &[body], &[base], &[], step, way);
                }
                let graph = source_body
                    .steps
                    .keys()
                    .filter(|id| before_body.is_none_or(|b| !b.steps.contains_key(id)))
                    .map(|id| format!("op_{id}"))
                    .collect::<Vec<_>>();
                // A body read within a tolerance has no steps to make copies of.
                if graph.is_empty() || (before.is_none() && source_body.approximate.is_some()) {
                    return Err(feature_pattern::refusal("pattern.expansion"));
                }
                let mut context = vec![source];
                context.extend(before);
                let step = json!({"op":"feature_pattern", "base":state.get(body)?.result,
                    "source":source_body.result, "before":before_body.map(|b| &b.result), "graph":graph, "layout":layout});
                self.operation_reading(state, tag, OpKind::Pattern, &[body], &context, &[], step, way)
            })
        })
        .map_err(|error| match error {
            KernelError::Unavailable(_) => feature_pattern::refusal(""),
            other => other,
        })
    }

    fn pattern(&self, tag: &OpTag, body: BodyId, layout: &PatternLayout) -> KernelResult<OpResult> {
        self.observe("pattern", || {
            self.either_way(&[body], false, |way| {
                let state = self.state()?;
                let native = catallax_recipe::Operation::Pattern {
                    body: state.step(body)?,
                    layout: native::pattern_layout(layout)?,
                };
                self.native(state, tag, OpKind::Pattern, body, &[body], native, None, &[], way)
            })
        })
    }

    fn mirror(&self, tag: &OpTag, body: BodyId, params: &Mirror) -> KernelResult<OpResult> {
        self.observe("mirror", || {
            self.either_way(&[body], false, |way| {
                let state = self.state()?;
                let native = catallax_recipe::Operation::Mirror {
                    body: state.step(body)?,
                    plane: native::plane(params.plane_origin, params.plane_normal, "mirror plane")?,
                    keep_original: params.keep_original,
                };
                self.native(state, tag, OpKind::Mirror, body, &[body], native, None, &[], way)
            })
        })
    }

    fn draft(&self, tag: &OpTag, body: BodyId, faces: &[FaceId], params: &Draft) -> KernelResult<OpResult> {
        self.observe("draft", || {
            let state = self.state()?;
            let solid = state.feature_solid(body)?;
            if faces.is_empty() {
                return Err(KernelError::InvalidInput("a draft needs at least one face".into()));
            }
            let native = catallax_recipe::Operation::Draft {
                body: state.step(body)?,
                faces: faces.iter().map(|f| solid.face_ref(*f, body)).collect::<KernelResult<Vec<_>>>()?,
                pull: native::vector(params.pull, "pull direction")?,
                neutral: native::plane(params.neutral_origin, params.neutral_normal, "neutral plane")?,
                angle: native::degrees(params.angle_deg, "draft angle")?,
                keep_regions: None,
            };
            self.native(state, tag, OpKind::Draft, body, &[body], native, None, &[], Way::Recipe)
        })
    }

    fn supports_field_source(&self, body: BodyId) -> bool {
        self.check_field_source(body).unwrap_or(false)
    }

    fn lattice(&self, tag: &OpTag, body: BodyId, params: &Lattice) -> KernelResult<OpResult> {
        self.observe("lattice", || self.build_lattice(tag, body, params))
    }

    fn gyroid(&self, tag: &OpTag, body: BodyId, params: &Gyroid) -> KernelResult<OpResult> {
        self.observe("gyroid", || self.build_gyroid(tag, body, params))
    }

    fn field_grade(&self, field: GradedField, kind: GradeKind) -> KernelResult<()> {
        lattice::grade_support(field, kind)
    }

    fn export_field_stl(&self, body: BodyId) -> KernelResult<FieldExport> {
        self.observe_export("export_field_stl", || self.field(body)?.ok_or(KernelError::UnknownBody(body))?.export())
    }

    fn field_mass(&self, body: BodyId, accuracy: &FieldMassAccuracy) -> KernelResult<FieldMass> {
        self.observe("field_mass", || self.field(body)?.ok_or(KernelError::UnknownBody(body))?.mass(accuracy))
    }

    fn export_field_stand_in(&self, body: BodyId, accuracy: &FieldMassAccuracy) -> KernelResult<StandInExport> {
        self.observe_export("export_field_stand_in", || {
            self.field(body)?.ok_or(KernelError::UnknownBody(body))?.stand_in(accuracy)
        })
    }

    fn independent_check(&self, body: BodyId) -> KernelResult<IndependentCheck> {
        self.check_independently(body)
    }

    fn print_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<PrintMesh>> {
        self.observe_export("print_mesh", || {
            // Catallax's print check needs an exact model. A body held as an opened file is
            // written from `sampled_mesh`.
            if self.opened_approximate(body)?.is_some() {
                return Ok(None);
            }
            self.qualified_print(body, params).map(Some)
        })
    }

    fn sampled_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<SampledMesh>> {
        self.observe("tessellate", || match self.opened_approximate(body)? {
            Some(approximate) => approximate.export_mesh(&options(params)?, params.chord_height).map(Some),
            None => Ok(None),
        })
    }

    fn measured_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<SampledMesh>> {
        self.observe("tessellate", || match self.approximate(body)? {
            Some(approximate) => approximate.export_mesh(&options(params)?, params.chord_height).map(Some),
            None => Ok(None),
        })
    }

    fn export_field_stl_at(&self, body: BodyId, accuracy_mm: f64) -> KernelResult<FieldExport> {
        self.observe_export("export_field_stl", || {
            self.field(body)?.ok_or(KernelError::UnknownBody(body))?.export_at(Some(accuracy_mm))
        })
    }

    fn tessellate(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.observe("tessellate", || {
            if self.field(body)?.is_some() {
                return Err(KernelError::Unsupported("field meshes come only from the labelled field export".into()));
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.mesh(&options(params)?);
            }
            let solid = self.solid(body)?;
            let options = options(params)?;
            let mesh = solid.display(&options, "tessellate")?;
            survives_f32(&mesh, &options)?;
            Ok(convert::mesh(&mesh, &solid.ids, params))
        })
    }

    fn tessellate_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.observe("tessellate_edges", || {
            if self.field(body)?.is_some() {
                return Ok(vec![]);
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.edges(&options(params)?);
            }
            let solid = self.solid(body)?;
            let mesh = solid.display(&options(params)?, "tessellate_edges")?;
            Ok(mesh
                .edges
                .iter()
                .map(|edge| EdgePolyline {
                    edge: solid.ids.edges[&edge.edge],
                    points: edge.vertices.iter().map(|v| mesh.positions[*v].into()).collect(),
                })
                .collect())
        })
    }

    fn measure_work(&self, run: &mut dyn FnMut()) -> KernelResult<Option<u64>> {
        if !request::active()
            && let Some(diagnostics) = &self.diagnostics
        {
            let before = diagnostics.work_used();
            run();
            return Ok(before.zip(diagnostics.work_used()).map(|(before, after)| after.saturating_sub(before)));
        }
        let (_, work) = RequestPolicy::Edit.run(run);
        if work.request.exhausted {
            Err(KernelError::Unavailable("numbers.operation-budget: operation work allowance exhausted".into()))
        } else {
            Ok(Some(work.request.used))
        }
    }

    fn with_rebuild_source(&self, body: BodyId, input: Option<BodyId>, run: &mut dyn FnMut()) {
        struct Restore(Option<RebuildSource>);
        impl Drop for Restore {
            fn drop(&mut self) {
                REBUILD_SOURCE.set(self.0);
            }
        }
        let source = RebuildSource { kernel: self, previous: body, input, after: 0 };
        let _restore = Restore(REBUILD_SOURCE.replace(Some(source)));
        run();
    }

    fn reserve_proof_work(&self) -> KernelResult<Box<dyn ProofWork>> {
        construction::reserve_proof_work()
    }

    fn construction_edit(
        &self,
        body: BodyId,
        edits: &[ScalarEdit],
        params: &TessellationParams,
    ) -> KernelResult<ConstructionEdit> {
        self.observe("construction_edit", || construction::prepare(self, body, edits, params))
    }

    fn rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        if let Some(approximate) = self.approximate(body)? {
            return self.observe("preview", || approximate.mesh(&options(params)?));
        }
        if self.field(body)?.is_none() {
            let solid = self.solid(body)?;
            if solid.has_splines() {
                options(params)?;
                return self.observe("preview", || solid.rendering_mesh());
            }
        }
        self.preview(body, params)
    }

    fn rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        if self.field(body)?.is_some() {
            return self.preview_edges(body, params);
        }
        if let Some(approximate) = self.approximate(body)? {
            return self.observe("preview_edges", || approximate.edges(&options(params)?));
        }
        let solid = self.solid(body)?;
        if solid.has_splines() {
            options(params)?;
            return self.observe("preview_edges", || {
                let answer = solid.rendering()?;
                let mesh = match answer.as_ref() {
                    catallax_numbers::OperationResult::Proven(answer) => &answer.value.geometry,
                    catallax_numbers::OperationResult::Bounded(answer) => &answer.value().geometry,
                    catallax_numbers::OperationResult::Refused(refusal) => {
                        return Err(query_error("preview_edges", refusal.clone()));
                    }
                };
                Ok(mesh
                    .edges
                    .iter()
                    .map(|edge| EdgePolyline {
                        edge: solid.ids.edges[&edge.edge],
                        points: edge.vertices.iter().map(|v| mesh.positions[*v].into()).collect(),
                    })
                    .collect())
            });
        }

        self.preview_edges(body, params)
    }

    fn display_bound(&self, body: BodyId) -> KernelResult<Option<DisplayBound>> {
        self.observe("display_bound", || {
            if self.field(body)?.is_some() || self.approximate(body)?.is_some() {
                return Ok(None);
            }
            let solid = self.solid(body)?;
            if !solid.has_splines() {
                return Ok(None);
            }
            Ok(solid.rendering_mesh()?.bounded)
        })
    }

    fn preview(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.observe("preview", || {
            if let Some(field) = self.field(body)? {
                return Ok(field.preview());
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.mesh(&options(params)?);
            }
            let solid = self.solid(body)?;
            let options = options(params)?;
            if let Some((mesh, _)) = solid.handed_previews().get(&preview_key(&display_key(&options))) {
                return Ok(mesh.clone());
            }
            self.state()?.fresh_previews += 1;
            // Where Catallax cannot sample a preview, the screen shows the certified mesh.
            let preview = solid.preview(&options, "preview")?;
            let Some(mesh) = preview.as_ref() else {
                return self.tessellate(body, params);
            };
            if mesh.positions.iter().flatten().any(|v| !(*v as f32).is_finite()) {
                return Err(too_far_to_display());
            }
            Ok(convert::preview(mesh, &solid.ids))
        })
    }

    fn checked_rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        // A field shows its sample; a numerical body's only mesh is its measured sample,
        // which `tessellate` returns.
        if self.field(body)?.is_some() {
            return self.preview(body, params);
        }
        if self.approximate(body)?.is_some() {
            return self.tessellate(body, params);
        }
        Ok(self.checked_solid(body, params)?.0)
    }

    fn checked_rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        if self.field(body)?.is_some() {
            return self.preview_edges(body, params);
        }
        if self.approximate(body)?.is_some() {
            return self.tessellate_edges(body, params);
        }
        Ok(self.checked_solid(body, params)?.1)
    }

    fn gpu_preview(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<GpuPreview>> {
        self.observe("gpu_preview", || {
            if self.field(body)?.is_some() {
                return Ok(None);
            }
            let options = gpu_preview::options(params);
            let description = if let Some(approximate) = self.approximate(body)? {
                match approximate.gpu_description(&options)? {
                    Some(description) => description,
                    None => return Ok(None),
                }
            } else {
                let solid = self.solid(body)?;
                let built = solid.app.checkpoint.built();
                // A body Catallax cannot describe keeps the CPU preview.
                let Ok(described) = catallax_mesh::float::describe_body(&built.model, built.result, &options) else {
                    return Ok(None);
                };
                gpu_preview::rekey(
                    described,
                    |face| solid.ids.faces.get(face).copied(),
                    |edge| solid.ids.edges.get(edge).copied(),
                )?
            };
            let description = Arc::new(description);
            self.descriptions.keep(body, description.clone());
            Ok(Some(gpu_preview::preview(description)))
        })
    }

    fn face_level_points(
        &self,
        body: BodyId,
        params: &TessellationParams,
    ) -> KernelResult<Option<Vec<FaceLevelPoints>>> {
        self.observe("face_level_points", || {
            Ok(face_levels::planned(self, body, params, None)?.map(|(points, _)| points))
        })
    }

    fn face_level_mesh(
        &self,
        body: BodyId,
        params: &TessellationParams,
        choose: &mut dyn FnMut(&[FaceLevelPoints]) -> Option<Vec<FaceLevel>>,
    ) -> KernelResult<Option<Mesh>> {
        self.observe("face_level_mesh", || {
            Ok(face_levels::planned(self, body, params, Some(choose))?.and_then(|(_, mesh)| mesh))
        })
    }

    fn face_ray_point(&self, body: BodyId, face: FaceId, origin: Vec3, direction: Vec3) -> KernelResult<Option<Vec3>> {
        self.observe("face_ray_point", || {
            if self.descriptions.get(body).is_none()
                && self.gpu_preview(body, &TessellationParams::default())?.is_none()
            {
                return Ok(None);
            }
            let Some(description) = self.descriptions.get(body) else { return Ok(None) };
            Ok(gpu_preview::ray_point(&description, face, origin, direction))
        })
    }

    fn preview_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.observe("preview_edges", || {
            if self.field(body)?.is_some() {
                return Ok(vec![]);
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.edges(&options(params)?);
            }
            let solid = self.solid(body)?;
            let options = options(params)?;
            if let Some((_, edges)) = solid.handed_previews().get(&preview_key(&display_key(&options))) {
                return Ok(edges.clone());
            }
            let preview = solid.preview(&options, "preview_edges")?;
            let Some(mesh) = preview.as_ref() else {
                return self.tessellate_edges(body, params);
            };
            Ok(preview_edges(mesh, &solid.ids))
        })
    }

    fn prove_edges(&self, body: BodyId, work_limit: u64, interrupt: &Interrupt) -> KernelResult<EdgeProofRun> {
        use std::sync::atomic::{AtomicBool, Ordering};

        use catallax_topology::numerical::edge_proof::{EdgeProofKey, prove_exact_edges, prove_numerical_edges};

        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let _registration = interrupt.register(Box::new(move || stop.store(true, Ordering::Relaxed)));
        let started = proof_clock::proof_cpu_ns();
        if let Some(approximate) = self.approximate(body)? {
            let Ok(numerical) = approximate.body() else {
                // A checked tolerant import is not a proof of its source geometry.
                return Ok(EdgeProofRun { edges: Vec::new(), work_used: 0, cpu_ns: Some(0), threads_used: 0 });
            };
            let limit = catallax_topology::Tolerance::new(Rational::parse("0.01").expect("constant decimal"))
                .expect("positive whole-edge proof limit");
            let report = prove_numerical_edges(numerical, &limit, work_limit, &cancelled);
            return edge_proof_run(report, started, |key| match key {
                EdgeProofKey::Numerical(key) => approximate.edges.get(&key).copied(),
                EdgeProofKey::Exact(_) => None,
            });
        }
        // Use the retained model directly: a body handed over from the browser worker
        // may not have an evaluation checkpoint in this kernel.
        let solid = self.solid(body)?;
        let built = solid.app.checkpoint.built();
        let report = prove_exact_edges(&built.model, built.result, work_limit, &cancelled);
        edge_proof_run(report, started, |key| match key {
            EdgeProofKey::Exact(key) => solid.ids.edges.get(&key).copied(),
            EdgeProofKey::Numerical(_) => None,
        })
    }

    fn body_fit(&self, body: BodyId) -> KernelResult<Option<BodyFit>> {
        if self.field(body)?.is_some() {
            return Ok(None);
        }
        Ok(self.approximate(body)?.and_then(|approximate| approximate.fit()))
    }

    fn edge_gaps(&self, body: BodyId) -> KernelResult<Vec<EdgeGap>> {
        self.observe("edge_gaps", || {
            self.approximate(body)?.map_or(Ok(Vec::new()), |approximate| approximate.edge_gaps())
        })
    }

    fn mass_properties(&self, body: BodyId) -> KernelResult<MassProperties> {
        self.observe("mass_properties", || {
            if self.field(body)?.is_some() {
                return Err(KernelError::Unsupported("a field's moments need an explicit field mass request".into()));
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.mass_properties();
            }
            let solid = self.solid(body)?;
            if solid.app.is_surface() {
                return Err(KernelError::Unsupported(
                    "A surface body encloses no volume, so it has no mass properties.".into(),
                ));
            }
            if let Some(mass) = solid.mass.get() {
                return mass.clone();
            }
            // The weight is known whether or not its proof fits the work a request may do.
            let built = solid.app.checkpoint.built();
            let work = solid.mass_proof.unwrap_or_else(|| mass_proof(&built.model, built.result));
            let (proven, share) = request::within_share(work, || proven_mass(&solid));
            // Whether the next to ask would get no further with the proof.
            let tried = proven.is_some() || share == work;
            let (mass, lasts) = match proven.transpose() {
                Ok(Some(Some(mass))) => (Ok(mass), true),
                Err(refusal) => (Err(refusal), true),
                _ if approximate::stopped() => {
                    return Err(KernelError::Unavailable("the measurement was stopped".into()));
                }
                _ => {
                    let whole = approximate::whole_allowance();
                    let measured = estimated_mass(&solid);
                    let settled = measured.as_ref().is_ok_and(|(_, settled)| *settled);
                    (measured.map(|(mass, _)| mass), settled || (whole && !approximate::stopped()))
                }
            };
            // One that ended early is not the answer for the next, who may have more to spend.
            if tried && lasts { solid.mass.get_or_init(|| mass).clone() } else { mass }
        })
    }

    fn cached_mass_properties(&self, body: BodyId) -> Option<MassProperties> {
        if let Some(approximate) = self.approximate(body).ok()? {
            return approximate.cached_mass();
        }
        self.solid(body).ok()?.mass.get()?.as_ref().ok().copied()
    }

    fn validate(&self, body: BodyId) -> KernelResult<Validation> {
        self.observe("validate", || {
            if let Some(approximate) = self.approximate(body)? {
                return Ok(approximate.validation());
            }
            let solid = self.solid(body)?;
            let built = solid.app.checkpoint.built();
            let faults = built.model.check(built.result);
            Ok(Validation {
                valid: faults.is_empty(),
                kind: if solid.app.is_surface() { BodyKind::Sheet } else { BodyKind::Solid },
                manifold_solid: faults.is_empty() && !solid.app.is_surface(),
                issues: faults.iter().map(|f| format!("{f:?}")).collect(),
            })
        })
    }

    fn topology(&self, body: BodyId) -> KernelResult<Topology> {
        self.shared_topology(body).map(Arc::unwrap_or_clone)
    }

    fn shared_topology(&self, body: BodyId) -> KernelResult<Arc<Topology>> {
        let reuse = !request::active() && self.diagnostics.as_ref().is_none_or(diagnostics::Diagnostics::uncapped);
        self.observe("topology", || {
            if let Some(field) = self.field(body)? {
                return Ok(Arc::new(field.topology()));
            }
            if let Some(approximate) = self.approximate(body)? {
                return approximate.topology();
            }
            let solid = self.solid(body)?;
            // Logical topology uses the initial screen mesh, independent of later refinement requests.
            if let Some(value) = solid.topology.get() {
                return value.clone();
            }
            self.state()?.fresh_topologies += 1;
            if solid.has_splines() {
                let answer = solid.rendering()?;
                let mesh = match answer.as_ref() {
                    catallax_numbers::OperationResult::Proven(answer) => &answer.value,
                    catallax_numbers::OperationResult::Bounded(answer) => answer.value(),
                    catallax_numbers::OperationResult::Refused(refusal) => {
                        return Err(query_error("topology", refusal.clone()));
                    }
                };
                return solid
                    .topology
                    .get_or_init(|| {
                        let areas = reuse.then(|| self.recent_areas.query(&solid));
                        convert::rendering_topology(&solid.app, &solid.ids, &mesh.geometry, areas.as_ref())
                            .map(Arc::new)
                    })
                    .clone();
            }
            let mesh = match solid.display(&MeshOptions::default(), "topology") {
                Ok(mesh) => mesh,
                // Certifying the mesh of a body with hundreds of faces can take more than a
                // display may spend. All this view reads off the mesh is estimates, so the
                // mesh the screen draws serves, and the body still opens.
                Err(refused) if out_of_display_work(&refused) => {
                    let preview = solid.preview(&MeshOptions::default(), "topology")?;
                    let Some(mesh) = preview.as_ref() else { return Err(refused) };
                    return solid
                        .topology
                        .get_or_init(|| {
                            let areas = reuse.then(|| self.recent_areas.query(&solid));
                            convert::rendering_topology(&solid.app, &solid.ids, mesh, areas.as_ref()).map(Arc::new)
                        })
                        .clone();
                }
                Err(refused) => return Err(refused),
            };
            solid
                .topology
                .get_or_init(|| {
                    let areas = reuse.then(|| self.recent_areas.query(&solid));
                    convert::topology(&solid.app, &solid.ids, &mesh, false, areas.as_ref()).map(Arc::new)
                })
                .clone()
        })
    }

    fn face_carriers(&self, body: BodyId) -> KernelResult<Vec<FaceCarrier>> {
        self.observe("face_carriers", || {
            if let Some(approximate) = self.approximate(body)?
                && approximate.opened_solid()
            {
                return approximate.face_carriers();
            }
            let solid = self.solid(body)?;
            convert::face_carriers(&solid.app, &solid.ids)
        })
    }

    fn measured_topology(&self, body: BodyId) -> KernelResult<Topology> {
        let reuse = !request::active() && self.diagnostics.as_ref().is_none_or(diagnostics::Diagnostics::uncapped);
        self.observe("measured_topology", || {
            // An approximate body's measures are estimates on its display either way.
            if let Some(approximate) = self.approximate(body)? {
                return approximate.topology().map(Arc::unwrap_or_clone);
            }
            let solid = self.solid(body)?;
            if let Some(value) = solid.measured.get() {
                return value.clone();
            }
            let mesh = solid.display(&MeshOptions::default(), "measured_topology")?;
            solid
                .measured
                .get_or_init(|| {
                    let areas = reuse.then(|| self.recent_areas.query(&solid));
                    convert::topology(&solid.app, &solid.ids, &mesh, true, areas.as_ref())
                })
                .clone()
        })
    }

    fn edge_length(&self, body: BodyId, edge: EdgeId) -> KernelResult<Measurement> {
        self.observe("edge_length", || match self.approximate(body)? {
            Some(approximate) => approximate.edge_length(edge),
            None => measure::edge_length(self, body, edge),
        })
    }

    fn estimated_face(&self, body: BodyId, face: FaceId) -> KernelResult<Option<(f64, Vec3)>> {
        // Read on every frame a face is shown, so it keeps no diagnostics record.
        self.approximate(body)?.map(|approximate| approximate.face_numbers(face)).transpose()
    }

    fn undrawn_faces(&self, body: BodyId) -> KernelResult<Vec<UndrawnFace>> {
        self.approximate(body)?.map_or(Ok(Vec::new()), |approximate| approximate.undrawn_faces())
    }

    fn face_area(&self, body: BodyId, face: FaceId) -> KernelResult<Measurement> {
        self.observe("face_area", || match self.approximate(body)? {
            Some(approximate) => approximate.face_area(face),
            None => measure::face_area(self, body, face),
        })
    }

    fn edge_midpoint(&self, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
        self.observe("edge_midpoint", || match self.approximate(body)? {
            Some(approximate) => approximate.edge_midpoint(body, edge),
            None => measure::edge_midpoint(self, body, edge),
        })
    }

    fn measure_pair(
        &self,
        body: BodyId,
        a: PairEndpoint,
        b: PairEndpoint,
        quantity: PairQuantity,
    ) -> KernelResult<Measurement> {
        self.observe("measure_pair", || measure::measure_pair(self, body, a, b, quantity))
    }

    fn measured_shape(&self, body: BodyId, entity: MeasuredEntity, fine: bool) -> KernelResult<MeasuredShape> {
        self.observe("measured_shape", || match self.approximate(body)? {
            Some(_) if fine => Err(KernelError::Unsupported("finer samples of an approximate body".into())),
            Some(approximate) => approximate.measured_shape(body, entity),
            None => measure::measured_shape(self, body, entity, fine),
        })
    }

    fn exact_pair(&self, a: PlacedEntity, b: PlacedEntity) -> KernelResult<ExactPair> {
        self.observe("exact_pair", || measure::exact_pair(self, a, b))
    }

    fn face_support_plane(&self, body: BodyId, face: FaceId) -> KernelResult<ExactAxisPlane> {
        self.observe("face_support_plane", || assembly_measure::face_support_plane(self, body, face))
    }

    fn entity_support(&self, body: BodyId, entity: SupportEntity) -> KernelResult<ExactSupport> {
        self.observe("entity_support", || {
            // What a file states to its last digit is read as such, not as exact.
            if let (Some(_), SupportEntity::Face(_)) = (self.opened_approximate(body)?, entity) {
                return Err(KernelError::Unsupported("exact support of a body known within a tolerance".into()));
            }
            assembly_measure::entity_support(self, body, entity)
        })
    }

    fn entity_support_enclosed(&self, body: BodyId, entity: SupportEntity) -> KernelResult<EnclosedSupport> {
        self.observe("entity_support_enclosed", || {
            let stated = match (self.opened_approximate(body)?, entity) {
                (Some(opened), SupportEntity::Face(face)) => opened.face_support(body, face),
                _ => assembly_measure::enclosed_support(self, body, entity),
            };
            match (stated, entity) {
                (Err(refused), SupportEntity::Face(face)) if self.read_from_file(body)? => {
                    approximate::drawn_support(self, body, face).ok_or(refused)
                }
                (stated, _) => stated,
            }
        })
    }

    fn history(&self, body: BodyId) -> KernelResult<Vec<HistoryRecord>> {
        self.observe("history", || Ok(self.state()?.get(body)?.history.clone()))
    }

    fn release(&self, body: BodyId) -> KernelResult<()> {
        self.observe("release", || {
            let mut state = self.state()?;
            state.fields.remove(&body);
            state.field_source_support.remove(&body);
            state.bodies.remove(&body).map(|_| ()).ok_or(KernelError::UnknownBody(body))
        })
    }

    /// The recipe text, the history, cached certified meshes and previews, plus a
    /// fixed allowance per B-rep face and edge of every body the build kept.
    /// Catallax does not report its model's size, so the allowance is an estimate.
    fn retained_bytes(&self, body: BodyId) -> KernelResult<u64> {
        if let Some(field) = self.field(body)? {
            return Ok(field.retained_bytes());
        }
        const FACE: usize = 2048;
        const EDGE: usize = 512;
        let mesh_bytes = |m: &catallax_mesh::Mesh| {
            m.positions.len() * 24
                + m.triangles.len() * 32
                + m.faces.len() * 64
                + m.edges.iter().map(|e| 64 + e.vertices.len() * 8).sum::<usize>()
        };
        let state = self.state()?;
        let stored = state.get(body)?;
        let recipe: usize = stored.steps.values().map(|s| s.to_string().len()).sum();
        let history: usize = stored.history.iter().map(|r| 256 + r.face_roles.len() * 32).sum();
        let mut bytes = recipe + history;
        if let Some(approximate) = &stored.approximate {
            bytes += approximate.retained_bytes();
        }
        if let Some(solid) = &stored.solid {
            let brep = match solid.app.unread_bytes() {
                Some(unread) => unread,
                None => {
                    solid.app.checkpoint.built().bodies.len().max(1)
                        * (solid.ids.faces.len() * FACE + solid.ids.edges.len() * EDGE)
                }
            };
            bytes += brep;
            solid.display.each(|mesh| bytes += mesh_bytes(mesh));
            solid.print.each(|output| {
                let mesh = &output.mesh;
                bytes += output.stl.len()
                    + (mesh.positions.len() + mesh.normals.len()) * 12
                    + mesh.indices.len() * 4
                    + mesh.triangle_faces.len() * 8;
            });
            solid.previews.each(|m| {
                let Some(m) = m else { return };
                bytes += m.positions.len() * 24
                    + m.triangles.len() * 32
                    + m.faces.len() * 64
                    + m.edges.iter().map(|e| 64 + e.vertices.len() * 8).sum::<usize>()
            });
        }
        Ok(bytes as u64)
    }

    fn view_curves(&self, body: BodyId, spec: &drawing::ViewSpec) -> KernelResult<drawing::ViewCurves> {
        self.observe("view_curves", || drawing_queries::view_curves(self, body, spec))
    }
    fn view_solid(&self, body: BodyId) -> KernelResult<Option<ViewSolid>> {
        if self.approximate(body)?.is_some() {
            return Ok(None);
        }
        // A lattice, a gyroid or a sheet has no exact solid; its own view says why.
        let solid = drawing_queries::drawing_solid(self, body, "view_solid").ok();
        Ok(solid.map(|solid| ViewSolid(solid)))
    }
    fn assembly_view(&self, parts: &[PlacedSolid], spec: &drawing::ViewSpec) -> KernelResult<AssemblyViewCurves> {
        self.observe("assembly_view", || assembly_views::view(parts, spec))
    }
    /// A section for the screen is cut from the preview mesh, with no boolean; a
    /// certified one subtracts a half-space, as every backend's default does. Either is
    /// observed as one drawing query: its mesh or scratch boolean and the cut body's
    /// view are nested in this call's log and work scope, so a drawing's section costs
    /// what it costs on the display side.
    fn section_view(&self, body: BodyId, spec: &drawing::SectionSpec) -> KernelResult<drawing::SectionView> {
        self.observe("section_view", || {
            if spec.view.preview {
                let view = drawing_queries::resolved_view(self, body, &spec.view);
                let mut section = drawing::section::by_mesh_slice(self, body, &drawing::SectionSpec { view, ..*spec })?;
                section.curves.unproved = true;
                Ok(section)
            } else {
                drawing_queries::check_exact_tolerance(&spec.view)?;
                // A body built within a stated tolerance has no exact cut: its fine mesh
                // is cut instead, and the view is its line work like any other.
                if self.approximate(body)?.is_some() {
                    let view = drawing_queries::approximate_spec(self, body, &spec.view)?;
                    let mut section =
                        drawing::section::by_mesh_slice(self, body, &drawing::SectionSpec { view, ..*spec })?;
                    section.curves = drawing_queries::approximate_line_work(section.curves);
                    return Ok(section);
                }
                drawing_queries::drawing_solid(self, body, "section_view")?;
                // A drawing view has no work limit of its own: the cut, its body's
                // topology and its line work share one unlimited allowance, or the
                // caller's when a request is already running.
                // An inclined plane is cut by Catallax's own exact section first, which
                // holds the plane's two points exactly and keeps each face's and edge's
                // origin. Where that is refused, and for a plane along an axis, the cut is
                // the subtraction every backend has. Both are exact; neither is a mesh.
                RequestPolicy::Limited(request::UNLIMITED_WORK)
                    .run(|| {
                        if drawing_queries::inclined(&spec.view)
                            && let Ok(section) = drawing_queries::exact_section(self, body, spec)
                        {
                            return Ok(section);
                        }
                        drawing::section::by_half_space(self, body, spec)
                    })
                    .0
            }
        })
    }
    fn silhouette_curves(&self, body: BodyId, direction: Vec3) -> KernelResult<Vec<drawing::ViewCurve>> {
        self.observe("silhouette_curves", || drawing_queries::silhouette_curves(self, body, direction))
    }
    fn section_curves(&self, body: BodyId, plane: &Plane) -> KernelResult<Vec<drawing::ViewCurve>> {
        self.observe("section_curves", || drawing_queries::section_curves(self, body, plane))
    }
    fn chamfer_first_face(&self, body: BodyId, edge: EdgeId) -> KernelResult<FaceId> {
        let topology = self.shared_topology(body)?;
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        let sides = match self.approximate(body)? {
            Some(approximate) => approximate.sides(info),
            None => self.solid(body)?.sides(info, body),
        };
        sides.first().copied().ok_or_else(|| KernelError::InvalidInput(format!("{edge} has no face beside it")))
    }

    fn edge_curve(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::Curve3> {
        Ok(self.edge_drawing(body, edge)?.curve)
    }
    fn edge_drawing(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::ViewCurve> {
        self.observe("edge_curve", || {
            if let Some(approximate) = self.approximate(body)? {
                return drawing_queries::approximate_edge(&approximate, body, edge);
            }
            drawing_queries::edge_drawing(self.solid(body)?.as_ref(), body, edge)
        })
    }
    fn face_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::Curve3>>> {
        Ok(self
            .face_drawing_loops(body, face)?
            .into_iter()
            .map(|chain| chain.into_iter().map(|edge| edge.curve).collect())
            .collect())
    }
    fn face_drawing_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::ViewCurve>>> {
        self.observe("face_loops", || drawing_queries::face_drawing_loops(self.solid(body)?.as_ref(), body, face))
    }
    fn lines_and_arcs(&self, _: &drawing::Curve3, _: f64) -> KernelResult<Vec<drawing::Curve3>> {
        self.observe("lines_and_arcs", || {
            Err(KernelError::cannot("This curve cannot be written as lines and arcs", "export the sheet as PDF"))
        })
    }

    fn export_iges(&self, bodies: &[BodyId], options: &IgesOptions) -> KernelResult<IgesExport> {
        self.observe_export("export_iges", || {
            lattice::export_allowance("export_iges", || iges::export(self, bodies, options)).map(|(export, _)| export)
        })
    }

    fn export_step(&self, body: BodyId, options: &StepOptions) -> KernelResult<StepExport> {
        self.observe_export("export_step", || {
            let write = || match self.approximate(body)? {
                Some(approximate) => approximate.export_step(options),
                None => step::export(&self.solid(body)?.app, options, None),
            };
            lattice::export_allowance("export_step", write).map(|(export, _)| export)
        })
    }

    fn recognise(&self, body: BodyId) -> KernelResult<soliddraft_kernel_api::recognition::Recognised> {
        self.observe("recognise", || {
            if let Some(approximate) = self.opened_approximate(body)? {
                return approximate.recognise(self, body);
            }
            let solid = self.solid(body)?;
            let built = solid.app.checkpoint.built();
            if self.read_from_file(body)? {
                return approximate::recognise_import(self, body, &built.model, built.result, &solid.ids);
            }
            recognition::recognise(&built.model, built.result, &solid.ids.faces)
        })
    }

    fn pmi_nominals(&self, body: BodyId, pmi: &soliddraft_kernel_api::pmi::Pmi<FaceId>) -> KernelResult<Vec<Vec<f64>>> {
        let solid = self.solid(body)?;
        pmi::nominals(&solid, body, pmi)
    }

    fn export_step_with_pmi(
        &self,
        body: BodyId,
        options: &StepOptions,
        pmi: &soliddraft_kernel_api::pmi::PmiForStep,
    ) -> KernelResult<StepExport> {
        self.observe_export("export_step", || {
            // A body built within a tolerance has no exact faces to attach to yet.
            if self.approximate(body)?.is_some() {
                return Err(pmi::no_information());
            }
            let solid = self.solid(body)?;
            let (on_model, views) = pmi::on_model(&solid, body, pmi)?;
            let write = || step::export(&solid.app, options, Some(&on_model));
            lattice::export_allowance("export_step", write).map(|(export, _)| StepExport { views, ..export })
        })
    }

    fn solid_from_mesh(&self, mesh: &SceneMesh<'_>) -> KernelResult<MeshSolid> {
        self.observe("solid_from_mesh", || scene_solid::from_mesh(mesh))
    }

    fn solids_from_brep(&self, brep: &SceneBrep<'_>) -> KernelResult<Vec<Result<BrepSolid, String>>> {
        self.observe("solids_from_brep", || scene_solid::from_brep(brep))
    }

    fn read_step_structure(&self, source: &[u8]) -> KernelResult<soliddraft_kernel_api::StepStructure> {
        step_assembly::read(source)
    }

    fn write_step_structure(&self, structure: &soliddraft_kernel_api::StepStructure) -> KernelResult<Vec<u8>> {
        step_assembly::write(structure)
    }

    fn read_step_pmi(&self, source: &[u8]) -> KernelResult<soliddraft_kernel_api::pmi::StepPmi> {
        pmi::read(source)
    }

    fn patch_step_pmi(
        &self,
        source: &[u8],
        edits: &[soliddraft_kernel_api::pmi::StepPmiEdit],
    ) -> KernelResult<Vec<u8>> {
        pmi::patch(source, edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_judges_the_shape_or_only_the_way_of_building() {
        let refused = |code: &'static str, detail: &str| {
            let refusal = catallax_numbers::Refusal::new(code, detail);
            judges(&Error::Build(catallax_features::BuildError::Geometry { step: StepId::new("a").unwrap(), refusal }))
        };
        for code in
            ["boolean.self-touching-shell", "fillet.radius-too-large", "chamfer.unsupported-overflow", "hole.depth"]
        {
            assert!(refused(code, "why"), "{code}");
        }
        for code in ["intersect.traced-pair-required", "boolean.classify-ambiguous", "fillet.unsupported-corner"] {
            assert!(!refused(code, "why"), "{code}");
        }
        // Two ways were tried, and one of them says the radius does not fit.
        let both = "exact path refused fillet.radius-too-large: a face; numerical continuation refused \
                    fillet.numerical-chain: no chain";
        assert!(refused("fillet.numerical-chain", both));
        let both = "exact path refused fillet.unsupported-topology: a ring; numerical continuation refused \
                    fillet.numerical-chain: no chain";
        assert!(!refused("fillet.numerical-chain", both));
        assert!(!judges(&Error::ResourceLimit));
    }

    /// A bevel with two distances has the first on the same face whichever way it is built, on an
    /// exact import that has had steps since.
    #[test]
    fn both_ways_of_building_set_the_same_face_back_first() {
        let k = CatallaxKernel::new();
        let block = |k: &CatallaxKernel, tag: &str, size: [f64; 2], depth: f64| {
            let profile = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), size[0], size[1]);
            let sheet = k.create_body_from_profile(&OpTag::new(tag), &profile).unwrap().body;
            k.extrude(&OpTag::new(tag), sheet, &Extrude { distance: depth, direction: None }).unwrap().body
        };
        let step = k.export_step(block(&k, "plate", [40.0, 30.0], 10.0), &StepOptions::default()).unwrap().text;
        let k = CatallaxKernel::new();
        let request = ImportStepRequest {
            source_solid: None,
            name: "plate.step",
            source: step.as_bytes(),
            sha256: &catallax_import::sha256_hex(step.as_bytes()),
            options: &ImportOptions::default(),
            decisions: &[],
            route: None,
            was_exact: false,
            numbering: None,
            pose: None,
        };
        let plate = k.import_step(&OpTag::new("z"), &request).unwrap().bodies[0].result.body;
        let post = block(&k, "a", [10.0, 10.0], 16.0);
        let body = k.boolean(&OpTag::new("b"), BooleanOp::Union, plate, post).unwrap().body;
        assert_eq!(k.body_accuracy(body).unwrap(), BodyAccuracy::Exact);
        let topology = k.topology(body).unwrap();
        let up = |face: &FaceInfo| face.normal.is_some_and(|n| n.distance(Vec3::Z) < 1e-6);
        let mut compared = Vec::new();
        for edge in &topology.edges {
            // The edges round the top of the file's own block and round that of the step after it.
            let faces: Vec<_> = edge.faces.iter().filter_map(|face| topology.face(*face)).collect();
            let Some(top) = faces.iter().find(|face| up(face) && face.centroid.z > 1.0) else { continue };
            let bevelled = |way: Way| {
                let refs = k.edge_edit_refs(body, &[edge.id], way)?;
                let state = k.state()?;
                let native = catallax_recipe::Operation::Chamfer {
                    body: state.step(body)?,
                    edges: catallax_recipe::EdgeSelection::Refs(refs),
                    distance: native::number(0.25, "first")?,
                    other_distance: Some(native::number(0.75, "second")?),
                };
                let tag = OpTag::new(format!("{way:?} {}", edge.id));
                let made = k.native(state, &tag, OpKind::Chamfer, body, &[body], native, None, &[edge.id], way)?;
                let level = |face: &&FaceInfo| up(face) && (face.centroid.z - top.centroid.z).abs() < 1e-6;
                Ok::<_, KernelError>(
                    k.topology(made.body)?.faces.iter().filter(level).map(|face| face.area).sum::<f64>(),
                )
            };
            // Not every edge has an exact construction.
            let Ok(exact) = bevelled(Way::Recipe) else { continue };
            let within = bevelled(Way::Within).unwrap();
            assert!((exact - within).abs() < 1e-3, "{edge:?}: {exact} and {within}");
            let first = k.chamfer_first_face(body, edge.id).unwrap() == top.id;
            let wanted = top.area - edge.length * if first { 0.25 } else { 0.75 };
            assert!((exact - wanted).abs() < 1e-6, "{edge:?}: {exact} is not {wanted}");
            compared.push(top.id);
        }
        compared.sort_unstable();
        compared.dedup();
        assert_eq!(compared.len(), 2, "edges of both tops were compared");
    }

    #[test]
    fn a_fillet_refusal_names_each_face_it_reaches_once() {
        let detail = "exact path refused fillet.radius-too-large: the ball reaches a face; radius limit 4 mm; \
                      reaches face #12; numerical continuation refused fillet.radius-too-large: the same face; \
                      reaches face #12; reaches face #3.";
        assert_eq!(reached_handles(detail), [12, 3]);
        assert!(reached_handles("fillet.unsupported-overflow: a face; reaches face #").is_empty());
    }

    /// The faces a ball cannot touch at once, as Catallax names them by origin before
    /// the terminal radius limit.
    #[test]
    fn a_fillet_refusal_names_the_faces_it_does_not_fit_between() {
        let detail = r#"no ball of this radius rolls along the edge against both faces; maximum unknown; limiting contact supports [[{"step":"op_3","role":{"side":{"segment":"l0s2"}}}],[{"step":"op_45","role":{"side":{"segment":"l0s1"}}}]]; radius limit 3.999 mm"#;
        let supports = limiting_supports(detail).unwrap();
        assert_eq!(supports.len(), 2);
        assert_eq!(supports[0][0].step.as_str(), "op_3");
        assert_eq!(supports[1][0].step.as_str(), "op_45");
        assert!(limiting_supports("fillet.radius-too-large: a; radius limit 4 mm").is_none());
        assert!(limiting_supports("a; limiting contact supports not json; radius limit 4 mm").is_none());
    }

    /// Checkpoint 2, Q32: the field draws only field-only features, lattices and gyroids.
    /// Every other body, early preview included, is drawn from the boundary model.
    #[test]
    fn only_field_only_features_preview_from_the_field() {
        use std::collections::BTreeSet;
        let kernel = CatallaxKernel::new();
        let params = TessellationParams::default();
        let block = contract::block(&kernel);
        let pin = contract::cylinder(&kernel, Vec3::new(1.0, 1.0, 1.0), 0.5, 3.0);
        let cut = kernel.boolean(&OpTag::new("cut"), BooleanOp::Subtract, block, pin).unwrap().body;
        let top: Vec<EdgeId> =
            kernel.topology(block).unwrap().edges.iter().filter(|e| e.bbox.min.z > 10.0 - 1e-6).map(|e| e.id).collect();
        let rounded = kernel.fillet(&OpTag::new("round"), block, &top, 2.0).unwrap().body;
        for body in [block, pin, cut, rounded] {
            assert!(kernel.field(body).unwrap().is_none(), "{body:?} has no field stage");
            let preview = kernel.preview(body, &params).unwrap();
            let drawn: BTreeSet<FaceId> = preview.triangle_faces.iter().copied().collect();
            let faces: BTreeSet<FaceId> = kernel.topology(body).unwrap().faces.iter().map(|f| f.id).collect();
            assert_eq!(drawn, faces, "{body:?} is previewed face by face from its boundary model");
        }
        let lattice = kernel
            .lattice(
                &OpTag::new("lattice"),
                block,
                &Lattice {
                    cell: LatticeCell::Cubic,
                    cell_size_mm: 5.0,
                    radius_mm: Grade::Constant(1.0),
                    frame: FieldFrame::Part,
                    accuracy_mm: 0.1,
                    min_detail_mm: 0.5,
                },
            )
            .unwrap()
            .body;
        let gyroid = kernel
            .gyroid(
                &OpTag::new("gyroid"),
                block,
                &Gyroid {
                    kind: GyroidKind::Network,
                    period_mm: 10.0,
                    level: Grade::Constant(0.0),
                    frame: FieldFrame::Part,
                    accuracy_mm: 0.1,
                    min_detail_mm: 0.5,
                },
            )
            .unwrap()
            .body;
        for body in [lattice, gyroid] {
            let field = kernel.field(body).unwrap().expect("a field-only feature keeps its field stage");
            let preview = kernel.preview(body, &params).unwrap();
            assert!(preview.unproved && preview.triangle_count() > 0);
            assert_eq!(preview.positions, field.preview().positions, "{body:?} is drawn from its field sample");
        }
    }

    #[test]
    fn an_exact_view_of_a_cold_cylinder_builds_no_display_mesh() {
        let kernel = CatallaxKernel::new();
        let body = contract::cylinder(&kernel, Vec3::ZERO, 5.0, 10.0);
        let view = kernel.view_curves(body, &drawing::ViewSpec::standard(drawing::StandardView::Top)).unwrap();
        assert!(view.catallax && !view.unproved);
        assert_eq!(kernel.state().unwrap().fresh_topologies, 0);
        let mut meshes = 0;
        kernel.solid(body).unwrap().display.each(|_| meshes += 1);
        assert_eq!(meshes, 0);
    }

    #[test]
    fn certified_display_is_cached_after_a_refused_request_retries() {
        let kernel = CatallaxKernel::new();
        let body = contract::cylinder(&kernel, Vec3::ZERO, 5.0, 10.0);
        let solid = kernel.solid(body).unwrap();
        let retained = kernel.retained_bytes(body).unwrap();
        let mut meshes = 0;
        solid.display.each(|_| meshes += 1);
        assert_eq!(meshes, 0, "building and accounting must not request a mesh");
        let options = MeshOptions::default();
        let (refused, work) = catallax_numbers::with_operation_budget(0, || kernel.topology(body));
        assert!(work.exhausted);
        assert!(matches!(refused, Err(KernelError::QueryFailed { message, .. })
            if message.contains("numbers.operation-budget")));
        let (mesh, work) = catallax_numbers::with_operation_budget(100_000_000, || solid.display(&options, "test"));
        assert!(!work.exhausted);
        assert!(work.used > 0);
        let mesh = mesh.unwrap();
        let (cached, work) = catallax_numbers::with_operation_budget(0, || solid.display(&options, "test"));
        assert!(!work.exhausted);
        assert_eq!(work.used, 0);
        assert!(Arc::ptr_eq(&mesh, &cached.unwrap()));
        assert!(kernel.retained_bytes(body).unwrap() > retained);
        assert!(kernel.topology(body).is_ok(), "a mesh refusal must not poison the topology cache");
    }

    fn area_proofs(kernel: &CatallaxKernel) -> usize {
        kernel.take_diagnostics().unwrap()["calls"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|call| call["operation_log"]["operations"].as_array().unwrap())
            .filter(|entry| entry["operation"] == "face_area")
            .count()
    }

    fn uncached_rendering_topology(solid: &Solid) -> Topology {
        let mesh = solid.rendering().unwrap();
        let mesh = match mesh.as_ref() {
            catallax_numbers::OperationResult::Proven(answer) => &answer.value,
            catallax_numbers::OperationResult::Bounded(answer) => answer.value(),
            catallax_numbers::OperationResult::Refused(refusal) => panic!("{refusal}"),
        };
        convert::rendering_topology(&solid.app, &solid.ids, &mesh.geometry, None).unwrap()
    }

    #[test]
    fn unchanged_face_areas_survive_a_cut_and_feed_both_topology_views() {
        fn cut(kernel: &CatallaxKernel) -> (BodyId, BodyId) {
            let block = contract::block(kernel);
            let pin = contract::cylinder(kernel, Vec3::new(1.0, 1.0, 8.0), 0.5, 3.0);
            let cut = kernel.boolean(&OpTag::new("cut"), BooleanOp::Subtract, block, pin).unwrap().body;
            (block, cut)
        }

        let kernel = CatallaxKernel::with_operation_log();
        let (stock, body) = cut(&kernel);
        let solid = kernel.solid(body).unwrap();
        let mesh = solid.display(&MeshOptions::default(), "test").unwrap();
        let expected = convert::topology(&solid.app, &solid.ids, &mesh, false, None).unwrap();
        let expected_measured = convert::topology(&solid.app, &solid.ids, &mesh, true, None).unwrap();
        kernel.topology(stock).unwrap();
        area_proofs(&kernel);

        let actual = kernel.topology(body).unwrap();
        assert_eq!(serde_json::to_vec(&actual).unwrap(), serde_json::to_vec(&expected).unwrap());
        let recomputed = area_proofs(&kernel);
        assert!(recomputed > 0 && recomputed < actual.faces.len());
        let measured = kernel.measured_topology(body).unwrap();
        assert_eq!(serde_json::to_vec(&measured).unwrap(), serde_json::to_vec(&expected_measured).unwrap());
        assert_eq!(area_proofs(&kernel), 0);
    }

    #[test]
    fn unchanged_face_areas_reuse_the_start_cap_of_a_rebuilt_spline_sweep() {
        let kernel = CatallaxKernel::with_operation_log();
        let profile = Profile::rectangle(Plane::XY, [9.0, -2.0].into(), 4.0, 2.0);
        let sheet = kernel.create_body_from_profile(&OpTag::new("profile"), &profile).unwrap().body;
        let sweep = |height| Sweep {
            start: [0.0; 3],
            orientation: SweepOrientation::Fixed,
            segments: vec![PathSegment::Spline {
                id: "rail".into(),
                degree: 3,
                control_points: vec![[0.0; 3], [2.0, 0.0, height], [2.0, 2.0, 2.0 * height], [0.0, 2.0, 3.0 * height]],
                weights: vec![1.0; 4],
                knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            }],
            offset: None,
        };
        let run = |height| kernel.sweep(&OpTag::new("sweep"), sheet, &sweep(height)).unwrap().body;
        let before = run(10.0);
        kernel.topology(before).unwrap();
        assert_eq!(area_proofs(&kernel), 6);

        let after = run(20.0);
        let solid = kernel.solid(after).unwrap();
        let expected = uncached_rendering_topology(&solid);
        let actual = kernel.topology(after).unwrap();
        assert_eq!(area_proofs(&kernel), 5, "only the start cap of the revised sweep is unchanged");
        assert!(serde_json::to_vec(&actual).unwrap() == serde_json::to_vec(&expected).unwrap());
    }

    #[test]
    fn unchanged_face_areas_keep_loft_patch_enclosures_through_a_fillet() {
        let kernel = CatallaxKernel::with_operation_log();
        let section = |height, points: [Point2; 4]| Profile {
            plane: Plane { origin: Vec3::new(0.0, 0.0, height), ..Plane::XY },
            outer: Loop((0..4).map(|i| Segment::Line { from: points[i], to: points[(i + 1) % 4] }).collect()),
            holes: vec![],
        };
        let point = |(x, y)| Point2::new(x, y);
        let bottom = section(0.0, [(-0.1, -0.1), (0.1, -0.1), (0.1, 0.1), (-0.1, 0.1)].map(point));
        let top = section(0.2, [(0.0, -0.1), (0.1, 0.0), (0.0, 0.2), (-0.2, 0.0)].map(point));
        let a = kernel.create_body_from_profile(&OpTag::new("bottom"), &bottom).unwrap().body;
        let b = kernel.create_body_from_profile(&OpTag::new("top"), &top).unwrap().body;
        let loft = kernel.loft(&OpTag::new("loft"), &[a, b], LoftShape::Ruled).unwrap();
        kernel.topology(loft.body).unwrap();
        assert_eq!(area_proofs(&kernel), 6);

        let edge = loft
            .record
            .edges
            .created
            .iter()
            .copied()
            .find(|&edge| {
                kernel.edge_midpoint(loft.body, edge).is_ok_and(|point| {
                    let [x, y, z] = point.coordinates.map(|coordinate| coordinate.value);
                    Vec3::new(x, y, z).distance(Vec3::new(0.1, -0.05, 0.1)) < 1e-10
                })
            })
            .unwrap();
        let body = kernel.fillet(&OpTag::new("round"), loft.body, &[edge], 0.01).unwrap().body;
        let solid = kernel.solid(body).unwrap();
        let expected = uncached_rendering_topology(&solid);
        let actual = kernel.topology(body).unwrap();
        assert_eq!(area_proofs(&kernel), 5, "the fillet leaves two of the loft's side faces intact");
        assert!(serde_json::to_vec(&actual).unwrap() == serde_json::to_vec(&expected).unwrap());
    }

    #[test]
    fn face_carriers_match_the_topology_and_build_no_mesh() {
        let kernel = CatallaxKernel::new();
        let block = contract::block(&kernel);
        let pin = contract::cylinder(&kernel, Vec3::new(1.0, 1.0, 1.0), 0.5, 3.0);
        let cut = kernel.boolean(&OpTag::new("cut"), BooleanOp::Subtract, block, pin).unwrap().body;
        for body in [block, pin, cut] {
            let carriers = kernel.face_carriers(body).unwrap();
            let mut meshes = 0;
            kernel.solid(body).unwrap().display.each(|_| meshes += 1);
            assert_eq!(meshes, 0, "carriers come from the model");
            let topology = kernel.topology(body).unwrap();
            let ids = |mut faces: Vec<FaceId>| {
                faces.sort();
                faces
            };
            assert_eq!(
                ids(carriers.iter().map(|f| f.id).collect()),
                ids(topology.faces.iter().map(|f| f.id).collect())
            );
            for carrier in &carriers {
                let face = topology.face(carrier.id).unwrap();
                assert_eq!(
                    (carrier.surface, carrier.normal, &carrier.origins),
                    (face.surface, face.normal, &face.origins)
                );
                // The offset a sketch plane takes, bit for bit, wherever a rebuild reads it here.
                if let (Some(normal), Some(point)) = (carrier.normal, carrier.on_plane) {
                    let (exact, display) = (point.dot(normal), face.centroid.dot(normal));
                    assert!((exact - display).abs() < 1e-9, "{}", carrier.id);
                    if exact != 0.0 {
                        assert_eq!(exact.to_bits(), display.to_bits(), "{}", carrier.id);
                    }
                } else {
                    assert_eq!((carrier.normal, carrier.on_plane), (None, None));
                }
            }
        }
    }

    #[test]
    fn retained_prefixes_branch_and_refuse_without_replaying_or_changing_earlier_bodies() {
        let kernel = CatallaxKernel::with_operation_log();
        let base = contract::block(&kernel);
        let base_recipe = kernel.body_recipe(base).unwrap();
        let options = StepOptions::default();
        let original = kernel.export_step(base, &options).unwrap();
        for x in [-8.0, 8.0] {
            let profile = kernel
                .create_body_from_profile(
                    &OpTag::new("tool_sketch"),
                    &Profile::rectangle(Plane::XY.with_origin(Vec3::new(x, 0.0, 0.0)), Point2::new(0.0, 0.0), 4.0, 6.0),
                )
                .unwrap();
            let tool = kernel
                .extrude(&OpTag::new("tool"), profile.body, &Extrude { distance: 10.0, direction: None })
                .unwrap()
                .body;
            kernel.take_diagnostics().unwrap();
            let cut = kernel.boolean(&OpTag::new("cut"), BooleanOp::Subtract, base, tool).unwrap().body;
            let evidence = kernel.take_diagnostics().unwrap();
            let recipe = kernel.body_recipe(cut).unwrap();
            let (Outcome::Exact(replayed), steps, ..) = build(
                &recipe,
                OpKind::Subtract,
                &[],
                None,
                None,
                &Default::default(),
                &Default::default(),
                None,
                &Default::default(),
                &[],
            )
            .unwrap() else {
                panic!("an exact cut")
            };
            let operations = evidence["calls"][0]["operation_log"]["operations"].as_array().unwrap();
            let result = steps[recipe["result"].as_str().unwrap()].as_str();
            assert!(operations.iter().any(|op| op["id"] == result), "{evidence}");
            for step in base_recipe["steps"].as_array().unwrap() {
                let old = steps[step["id"].as_str().unwrap()].as_str();
                assert!(!operations.iter().any(|op| op["id"] == old), "replayed {old}: {evidence}");
            }
            let solid = kernel.solid(cut).unwrap();
            assert_eq!(solid.app.names, replayed.names);
            assert_eq!(kernel.export_step(cut, &options).unwrap(), step::export(&replayed, &options, None).unwrap());
            assert!((kernel.mass_properties(cut).unwrap().volume - 11760.0).abs() < 1e-6);

            // The later-created target is not the leading operand. This refusal
            // must neither consume nor mutate the earlier body's checkpoint.
            let error = kernel.boolean(&OpTag::new("empty"), BooleanOp::Subtract, tool, base).unwrap_err();
            assert!(matches!(error, KernelError::Unsupported(_)), "{error}");
            assert_eq!(kernel.export_step(base, &options).unwrap(), original);
        }
        assert_eq!(kernel.mass_properties(base).unwrap().volume, 12000.0);
    }

    #[test]
    fn edited_cut_reuses_a_profile_beyond_the_ordinary_input_checkpoint() {
        let kernel = CatallaxKernel::with_operation_log();
        let base = contract::block(&kernel);
        let profile = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 4.0, 6.0);
        let build_cut = |profile, distance| {
            let sheet = kernel.create_body_from_profile(&OpTag::new("profile"), profile).unwrap();
            let tool = kernel.extrude(&OpTag::new("tool"), sheet.body, &Extrude { distance, direction: None }).unwrap();
            let cut = kernel.boolean(&OpTag::new("cut"), BooleanOp::Subtract, base, tool.body).unwrap();
            kernel.release(tool.body).unwrap();
            kernel.release(sheet.body).unwrap();
            (cut.body, sheet.record.seq)
        };
        let (previous, profile_seq) = build_cut(&profile, 4.0);
        let (uncontinued, fresh_seq) = build_cut(&profile, 5.0);
        assert_ne!(fresh_seq, profile_seq);
        kernel.take_diagnostics().unwrap();
        let mut edited = None;
        kernel.with_rebuild_source(previous, Some(base), &mut || edited = Some(build_cut(&profile, 5.0)));
        let (edited, edited_seq) = edited.unwrap();
        assert_eq!(edited_seq, profile_seq);

        let evidence = kernel.take_diagnostics().unwrap();
        let profile_step = format!("op_{profile_seq}");
        let cut = evidence["calls"].as_array().unwrap().iter().find(|c| c["operation"] == "boolean").unwrap();
        let operations = cut["operation_log"]["operations"].as_array().unwrap();
        assert!(!operations.iter().any(|op| op["id"] == profile_step), "replayed the unchanged profile: {evidence}");

        let recipe = kernel.body_recipe(edited).unwrap();
        let (Outcome::Exact(fresh), ..) = build(
            &recipe,
            OpKind::Subtract,
            &[],
            None,
            None,
            &Default::default(),
            &Default::default(),
            None,
            &Default::default(),
            &[],
        )
        .unwrap() else {
            panic!("an exact cut")
        };
        let options = StepOptions::default();
        assert_eq!(kernel.export_step(edited, &options).unwrap(), step::export(&fresh, &options, None).unwrap());
        assert_eq!(kernel.export_step(edited, &options).unwrap(), kernel.export_step(uncontinued, &options).unwrap());

        let changed = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 3.0, 6.0);
        let mut edited = None;
        kernel.with_rebuild_source(previous, Some(base), &mut || edited = Some(build_cut(&changed, 5.0)));
        let (edited, edited_seq) = edited.unwrap();
        assert_ne!(edited_seq, profile_seq);
        assert_ne!(kernel.mass_properties(edited).unwrap().volume, kernel.mass_properties(uncontinued).unwrap().volume);
    }

    #[test]
    fn limited_sweeps_reuse_read_only_targets_without_claiming_their_history() {
        let kernel = CatallaxKernel::with_operation_log();
        let target = contract::block(&kernel);
        let original = kernel.export_step(target, &StepOptions::default()).unwrap();
        let target_recipe = kernel.body_recipe(target).unwrap();
        let bottom =
            kernel.topology(target).unwrap().faces.iter().find(|face| face.normal == Some(-Vec3::Z)).unwrap().id;
        let profile = kernel
            .create_body_from_profile(
                &OpTag::new("post"),
                &Profile::circle(Plane::XY.with_origin(Vec3::new(0.0, 0.0, -5.0)), Point2::new(0.0, 0.0), 3.0),
            )
            .unwrap()
            .body;

        for limit in [ExtrudeLimit::UpToNext, ExtrudeLimit::UpToFace { face: bottom }] {
            kernel.take_diagnostics().unwrap();
            let swept = kernel.extrude_to(&OpTag::new("sweep"), profile, target, None, &limit).unwrap();
            let evidence = kernel.take_diagnostics().unwrap();
            let operations = evidence["calls"][0]["operation_log"]["operations"].as_array().unwrap();
            for step in target_recipe["steps"].as_array().unwrap() {
                let id = &step["id"];
                assert!(!operations.iter().any(|op| &op["id"] == id), "rebuilt read-only target {id}: {evidence}");
            }
            let recipe = kernel.body_recipe(swept.body).unwrap();
            let (Outcome::Exact(fresh), ..) = build(
                &recipe,
                OpKind::ExtrudeTo,
                &[],
                None,
                None,
                &Default::default(),
                &Default::default(),
                None,
                &Default::default(),
                &[],
            )
            .unwrap() else {
                panic!("an exact sweep")
            };
            assert_eq!(kernel.solid(swept.body).unwrap().app.names, fresh.names);
            assert_eq!(
                kernel.export_step(swept.body, &StepOptions::default()).unwrap(),
                step::export(&fresh, &StepOptions::default(), None).unwrap()
            );
            assert!((kernel.mass_properties(swept.body).unwrap().volume - 45.0 * std::f64::consts::PI).abs() < 1e-6);
            let history = kernel.history(swept.body).unwrap();
            assert_eq!(history.iter().map(|record| record.tag.as_str()).collect::<Vec<_>>(), ["post", "sweep"]);
            assert!(swept.record.faces.deleted.is_empty());
            assert_eq!(kernel.export_step(target, &StepOptions::default()).unwrap(), original);
        }
    }
}

#[cfg(test)]
mod format_doc {
    /// docs/needs-catallax.md says which recipe format the adapter writes; it must name the
    /// format the adapter really writes.
    #[test]
    fn the_doc_names_the_recipe_format_the_adapter_writes() {
        let doc = include_str!("../../../docs/needs-catallax.md");
        let written = catallax_recipe::FORMAT_V6.rsplit('/').next().expect("a numbered format");
        let claim = doc.split("The adapter emits recipe format ").nth(1).expect("the doc names the adapter's format");
        assert!(
            claim.starts_with(&format!("{written} ")),
            "the doc says format {}, the adapter writes {written}",
            claim.split_whitespace().next().unwrap_or_default()
        );
    }
}

/// Temporary: why a hole in an exact body of a file is refused both ways, and its STEP export.
#[cfg(test)]
mod zz {
    use super::*;
    use std::time::Instant;

    const ABC: &str = "https://concept-collection.github.io/abc-step-1000/step/";

    fn fetched(url: &str) -> Vec<u8> {
        let unpack = if url.ends_with(".gz") { "gunzip" } else { "cat" };
        let line = format!("curl -sSfL -m 100 '{url}' | {unpack}");
        std::process::Command::new("sh").args(["-c", &line]).output().unwrap().stdout
    }

    fn opened(k: &CatallaxKernel, source: &[u8], solid: &str, route: Option<ImportRoute>) -> KernelResult<BodyId> {
        let request = ImportStepRequest {
            source_solid: Some(solid),
            name: "part.step",
            source,
            sha256: &catallax_import::sha256_hex(source),
            options: &ImportOptions::default(),
            decisions: &[],
            route,
            was_exact: false,
            numbering: None,
            pose: None,
        };
        let read = k.import_step(&OpTag::new(format!("{solid} {route:?}")), &request)?;
        read.bodies.first().map(|body| body.result.body).ok_or_else(|| KernelError::InvalidInput("none".into()))
    }

    fn drilled(name: &str, url: &str, into: [f64; 3], point: [f64; 3], size: f64) {
        let source = fetched(url);
        let k = CatallaxKernel::new();
        let (into, point) = (Vec3::from(into), Vec3::from(point));
        for solid in k.source_solids(ImportFormat::Step, &source).unwrap() {
            let Ok(body) = opened(&k, &source, &solid, None) else { continue };
            let topology = k.topology(body).unwrap();
            let on = |face: &&FaceInfo| {
                face.normal.is_some_and(|n| n.distance(Vec3::new(-into.x, -into.y, -into.z)) < 1e-6)
                    && (point - face.centroid).dot(into).abs() < 1e-4
                    && face.bbox.min.distance(point) + face.bbox.max.distance(point)
                        < 2.0 * face.bbox.min.distance(face.bbox.max) + 1.0
            };
            if !topology.faces.iter().any(|face| on(&face)) {
                continue;
            }
            eprintln!("ZZ {name} {solid}: {:?}, {} faces", k.body_accuracy(body), topology.faces.len());
            let hole = Hole {
                placements: vec![HolePlacement { point, direction: into, on_face: None }],
                diameter: size,
                depth: HoleDepth::Blind { depth: size },
                tip: HoleTip::Flat,
                head: None,
            };
            let from = Instant::now();
            if let Ok(exact) = k.solid(body) {
                let standing = exact.standing();
                eprintln!("ZZ {name} stands {:?} in {:.1}", standing.map(|_| ()), from.elapsed().as_secs_f64());
                for way in [Way::Recipe, Way::Within] {
                    let from = Instant::now();
                    let step = k.state().unwrap().step(body).unwrap();
                    let native =
                        native::hole(step, native::Drilled::Exact(&exact), &BTreeMap::new(), body, &hole).unwrap();
                    let tag = OpTag::new(format!("{way:?}"));
                    let state = k.state().unwrap();
                    let made = k.native(state, &tag, OpKind::Hole, body, &[body], native, None, &[], way);
                    let made = made.map(|made| k.body_accuracy(made.body));
                    eprintln!("ZZ {name} {way:?}: {made:?} in {:.1} s", from.elapsed().as_secs_f64());
                }
            }
            let from = Instant::now();
            let made = opened(&k, &source, &solid, Some(ImportRoute::Tolerant)).and_then(|body| {
                eprintln!("ZZ {name} read within tolerance: {:?}", k.body_accuracy(body));
                k.hole(&OpTag::new("read"), body, &hole)
            });
            let made = made.map(|made| k.body_accuracy(made.body));
            eprintln!("ZZ {name} as read: {made:?} in {:.1} s", from.elapsed().as_secs_f64());
        }
    }

    fn written(name: &str, url: &str) {
        let source = fetched(url);
        let k = CatallaxKernel::new();
        for solid in k.source_solids(ImportFormat::Step, &source).unwrap() {
            let Ok(body) = opened(&k, &source, &solid, None) else {
                eprintln!("ZZ {name} {solid}: does not open");
                continue;
            };
            let from = Instant::now();
            let Err(refused) = k.export_step(body, &StepOptions::default()) else { continue };
            let took = from.elapsed().as_secs_f64();
            let faces = k.topology(body).unwrap().faces.len();
            eprintln!("ZZ {name} {solid}: {:?}, {faces} faces, {refused:?} in {took:.1} s", k.body_accuracy(body));
            let from = Instant::now();
            let stands = k.solid(body).and_then(|exact| exact.standing().map(|_| ()));
            eprintln!("ZZ {name} {solid} stands {stands:?} in {:.1} s", from.elapsed().as_secs_f64());
        }
        eprintln!("ZZ {name}: all asked");
    }

    #[test]
    fn zz_174() {
        let into = [0.7071067811753268, -0.7071067811977683, 0.0];
        let at = [-12.677582075959881, 9.773058226472576, 4.566666603088379];
        drilled("174", &format!("{ABC}00000174_b21aa794b6b64d87a57c245e_step_004.step.gz"), into, at, 4.7);
    }

    #[test]
    fn zz_226() {
        let into = [-0.6661647368111939, 0.0, 0.7458046281897646];
        let at = [18.01122921306155, 3.0903332233428955, 12.858936533922714];
        drilled("226", &format!("{ABC}00000226_000ace8ff6634150be81fe86_step_000.step.gz"), into, at, 11.0);
    }

    #[test]
    fn zz_lou() {
        let at = [-0.6874566674232483, -59.2, 30.377822875976562];
        drilled("lou", "https://raw.githubusercontent.com/louzhang15/Turret/d1bf3b94b84645d7ae13fcfdd3b920af57571f76/Bubble-machine/Bubble-machine.step", [0.0, -1.0, 0.0], at, 2.1);
    }

    #[test]
    fn zz_702() {
        written("702", &format!("{ABC}00000702_8f22a06b9f7d45968243494a_step_000.step.gz"));
    }

    #[test]
    fn zz_aut() {
        written("aut", "https://raw.githubusercontent.com/YiannisBourkelis/autoptis/e80df6249f36489d956e4a683973fff606d60412/hardware/case/step/autoptis_assembly.step");
    }
}
