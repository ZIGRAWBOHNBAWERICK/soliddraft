//! What each part receives from the assembly's cuts, and the definitions that show it.
//!
//! [`AssemblyDocument::sync_cuts`] runs in every edit of the assembly
//! ([`AssemblyDocument::settle`]) and once loading ends. A hole series is tried on every part
//! its line meets, and only the parts it takes material from are in the order the screw goes
//! through them ([`AssemblyDocument::series_holes`]); a plain cut gives a sketch and a
//! Cut-Extrude to each part it names. An occurrence that gets features moves to a derived
//! definition keyed by them. What a feature removes is measured as it is added: one that
//! removes nothing is left out, and a part that loses nothing keeps its own definition.
//!
//! Everything a cut makes is worked out from the assembly that holds it: the lines from the
//! truth's own placements below it, and the names of the faces from how far below it the part
//! is. So a part shows the same faces whether that assembly is open or placed in another.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use glam::DVec3;
use serde::{Deserialize, Serialize};
use soliddraft_document::{ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{BodyId, CurveKind, FaceCarrier, Plane, Vec3};
use soliddraft_model::hole_wizard::{HoleEndCondition, HoleStandard, HoleType, HoleWizardSpec};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, ContextFace, Document as PartDocument, EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, FaceRef,
    Feature, FeatureId, FeatureKind, FeatureStatus, HoleFeature, ProfileSource, SketchFeature, SketchPlane,
};
use soliddraft_tessellation::{DisplayMesh, Level, MeshFace, Quality};

use super::entry::{HEAD_RADIUS, Line, enter, faces_along, holding, named, onto, round, vector};
use super::parts::is_marked;
use super::{AssemblyCut, CutKind, CutProfile, CutStart, DEFAULT_CLASS, LastHole};
use crate::document::{AssemblyDocument, EditError, Edited, ExactInput};
use crate::file::display_entry;
use crate::mates::bodies::Scope;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::OccurrencePath;
use crate::placement::Placement;
use crate::source::KernelSource;
use crate::store::{DefinitionIndex, LoadState};

/// The first feature id a cut uses in a part, far above any the part makes itself.
const FIRST_FEATURE: u32 = 0x4000_0000;

/// The id of a feature of cut `cut` on a part's body number `body`. `above` is how many
/// sub-assemblies lie between the part and the assembly that holds the cut: every assembly a
/// part is in is another number of them above it, so two cuts on one part never share an id,
/// and the id is the same from wherever the part is looked at. A cut's faces keep their names
/// whatever else the part, the assembly or an assembly above it gains.
pub(super) fn feature_id(above: usize, cut: u32, body: usize, k: u32) -> FeatureId {
    let (above, body) = (u32::try_from(above).expect("checked"), u32::try_from(body).expect("checked"));
    FeatureId(FIRST_FEATURE | above << 26 | cut << 6 | body << 1 | k)
}

/// How many sub-assemblies may lie between a part and its cut, how many bodies of a part one
/// cut can reach, and the highest id a cut can have: what [`feature_id`] has room for.
const LEVELS: usize = 16;
const BODIES: usize = 32;
pub(crate) const CUT_IDS: u32 = 1 << 20;

/// What one part gets from one cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CutRole {
    /// A clearance hole.
    Clearance,
    /// A tapped hole.
    Tapped,
    /// A plain cut.
    Cut,
}

/// How one part of one cut came out.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CutPartState {
    /// The cut.
    pub cut: u32,
    /// The part.
    pub path: OccurrencePath,
    /// Its name in the tree.
    pub label: String,
    /// What it gets; unset when it gets nothing.
    pub role: Option<CutRole>,
    /// Why it gets nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// What adding one of a cut's features to a part did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Effect {
    /// It took material away.
    Removed,
    /// There was nothing for it to take, so it was left out.
    Nothing,
    /// It could not be built, and why.
    Failed(String),
}

/// What building a cut part found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Built {
    /// The effect of each feature, by id.
    pub effects: Vec<(FeatureId, Effect)>,
    /// A number for the solid left, the same for any two parts of one file cut to the
    /// same shape; 0 when nothing was removed.
    pub variant: u32,
}

/// The effect of the feature `id` among `effects`.
fn effect_of(effects: &[(FeatureId, Effect)], id: FeatureId) -> Effect {
    effects.iter().find(|(f, _)| *f == id).map_or(Effect::Nothing, |(_, e)| e.clone())
}

/// The entry of a part's copy that keeps what cutting it was found to do ([`CutAsked`]).
pub(crate) const EFFECTS_ENTRY: &str = "cut-effects";

/// What features were found to take from parts, by a mark of the part, what is cut from it
/// before and the feature; and the copies of parts whose saved findings were read.
#[derive(Default)]
pub(crate) struct Found {
    known: HashMap<ContentHash, Effect>,
    read: HashSet<(DocumentId, ContentHash)>,
}

/// The findings of a document and every copy of it that reads its structure again.
pub(crate) type CutEffects = Arc<Mutex<Found>>;

/// The findings the cuts as they are now rest on, by part and revision: saved with it.
pub(crate) type CutAsked = BTreeMap<(DocumentId, ContentHash), BTreeMap<ContentHash, Effect>>;

/// A part cut in memory while the cuts are worked out, and what each feature did.
pub(crate) type Trial = (Arc<Mutex<PartDocument>>, Vec<(FeatureId, Effect)>);

/// The part, its picture and what was found of it.
type BuiltCut = (Arc<Mutex<PartDocument>>, Arc<DisplayMesh>, Built);

/// What a trial is kept under: the part, the features left out of it and those cut from it.
fn trial_mark(base: DefinitionIndex, without: &[FeatureId], features: &[Feature]) -> Result<ContentHash, String> {
    let mark = serde_json::to_vec(&(base.0, without, features)).map_err(|e| e.to_string())?;
    Ok(ContentHash::of_bytes(&mark))
}

/// A part as its file has it, which every cut of it starts from. It is built for the first cut
/// that asks and forked for each, so however many of its placements are cut, the part and all
/// that is read of it (its box, its faces) is worked out once.
pub(crate) struct Uncut {
    input: ExactInput,
    part: OnceLock<Result<Mutex<PartDocument>, String>>,
}

impl Uncut {
    /// The part with `without` left out and `features` cut from it.
    fn cut(&self, source: &KernelSource, without: &[FeatureId], features: &[Feature]) -> Result<Trial, String> {
        let part = self.part.get_or_init(|| match &self.input {
            ExactInput::File { bytes, configuration, .. } => {
                source.exact(bytes, configuration.as_ref()).map(Mutex::new)
            }
            ExactInput::Built(_) => Err("the part's file is needed to cut it".into()),
        });
        let part = part.as_ref().map_err(Clone::clone)?;
        // The lock ends with this line: copies of one part are cut side by side.
        let mut part = part.lock().map_err(|_| "the part is busy".to_owned())?.fork();
        for id in without.iter().rev().filter(|id| part.feature(**id).is_some()).copied().collect::<Vec<_>>() {
            part.execute(Command::DeleteFeature { id }).map_err(|e| e.to_string())?;
        }
        let effects = apply_features(&mut part, features);
        Ok((Arc::new(Mutex::new(part)), effects))
    }
}

/// One cut part to build, apart from the document, so any thread can.
struct CutJob {
    /// The part, when working out the cuts built it already.
    trial: Option<Trial>,
    uncut: Arc<Uncut>,
    features: Arc<Vec<Feature>>,
    quality: Option<Quality>,
}

impl CutJob {
    fn build(&self, source: &KernelSource) -> Result<BuiltCut, String> {
        let (exact, effects) = match &self.trial {
            Some(trial) => trial.clone(),
            None => self.uncut.cut(source, &[], &self.features)?,
        };
        let part = exact.lock().map_err(|_| "the part is busy".to_owned())?;
        let quality = self.quality.unwrap_or(part.settings().viewport);
        let mut data = part
            .display_data(&quality, &[Level::Standard])
            .ok_or("the cut leaves nothing of the part")?
            .map_err(|e| e.to_string())?;
        let mesh = data.pop().ok_or("no picture of the cut part could be made")?.mesh;
        let removed = effects.iter().any(|(_, e)| *e == Effect::Removed);
        let variant = if removed { shape_number(&part)? } else { 0 };
        drop(part);
        Ok((exact, Arc::new(mesh), Built { effects, variant }))
    }
}

/// The features a derived definition adds to its part.
#[derive(Clone)]
pub(crate) struct CutShape {
    /// The part as the assembly places it without cuts.
    pub base: DefinitionIndex,
    pub features: Arc<Vec<Feature>>,
    pub built: Built,
    /// What the bill of materials adds to the part's name, such as "M6 tapped".
    pub label: String,
}

/// The cut revisions of a document and of every copy of it that reads its structure again
/// (a candidate, a drag, an Update): a revision is named by what it holds, so they share
/// them, and whichever of them proves a face finds the shape another one made.
pub(crate) type CutRevisions = Arc<Mutex<HashMap<ContentHash, CutRevision>>>;

/// A part as some cuts leave it, told apart from the part itself wherever a reference's
/// revision says which shape to build.
#[derive(Clone)]
pub(crate) struct CutRevision {
    /// The revision of the file.
    pub pinned: ContentHash,
    pub features: Arc<Vec<Feature>>,
}

/// The revision of a part pinned at `pinned` with the features marked `cut` added.
pub(crate) fn shown_revision(pinned: &ContentHash, cut: &ContentHash) -> ContentHash {
    ContentHash::of_bytes(&serde_json::to_vec(&(pinned, cut)).expect("hashes always serialise"))
}

/// What one cut gives one part.
struct Gift {
    /// The feature that removes material.
    feature: FeatureId,
    /// The cut and whether it is this assembly's own.
    cut: u32,
    own: bool,
    label: String,
}

/// What a part gets.
#[derive(Default)]
struct Given {
    features: Vec<Feature>,
    gifts: Vec<Gift>,
}

/// An active cut, its paths seen from the root.
#[derive(Clone)]
pub(super) struct Scoped {
    pub cut: AssemblyCut,
    /// The assembly that holds it: where that is placed, and its document and name.
    under: OccurrencePath,
    holder: DocumentId,
    name: String,
}

impl Scoped {
    /// How many sub-assemblies lie between the part at `path` and the cut's assembly.
    fn above(&self, path: &OccurrencePath) -> Result<usize, String> {
        let above = path.steps().len() - self.under.steps().len() - 1;
        if above < LEVELS { Ok(above) } else { Err("it is too many sub-assemblies down to cut".into()) }
    }

    /// `path` as the cut's assembly has it.
    fn within(&self, path: &OccurrencePath) -> OccurrencePath {
        OccurrencePath(path.steps()[self.under.steps().len()..].to_vec())
    }
}

/// Where a series' line meets one part: the flat faces a hole could start on, in the order
/// the drill meets them. Each of the part's bodies is drilled from the first that is its own.
struct Met {
    path: OccurrencePath,
    row: OccurrenceIndex,
    above: usize,
    line: Line,
    faces: Vec<(f64, FaceRef)>,
}

/// One part a hole series drills: its role and the hole, from each face it may start on.
struct Entered {
    path: OccurrencePath,
    row: OccurrenceIndex,
    role: CutRole,
    group: Vec<Feature>,
}

/// A hole a written series asks of a part as the parts are now.
#[derive(Clone, Debug)]
pub(crate) struct Wanted {
    pub cut: u32,
    pub path: OccurrencePath,
    /// The hole from each face it may start on ([`drilled`] takes one for each body).
    pub group: Vec<Feature>,
}

/// A part a cut would reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    /// The part.
    pub path: OccurrencePath,
    /// It is hidden in the active configuration.
    pub hidden: bool,
}

/// What every active cut gives every part, and how each of this assembly's came out.
#[derive(Default)]
struct Plan {
    given: HashMap<OccurrenceIndex, Given>,
    states: Vec<CutPartState>,
    stale: HashSet<u32>,
    wanted: Vec<Wanted>,
}

/// What a part says when a hole takes nothing from it: it lies beside the hole, or already
/// has a wider one there.
const UNTOUCHED: &str = "the hole takes nothing from it: it lies beside it, or has a wider hole there";

/// Whether a cut of `profile` and `depth` along `line` can meet the part drawn as `mesh`,
/// by their extents along the line and across it.
fn reaches(mesh: &DisplayMesh, line: &Line, profile: CutProfile, depth: Option<f64>) -> bool {
    let (x, y) = (line.across, line.along.cross(line.across));
    let mut low = DVec3::INFINITY;
    let mut high = DVec3::NEG_INFINITY;
    for p in &mesh.positions {
        let d = DVec3::from(p.map(f64::from)) - line.origin;
        let local = DVec3::new(d.dot(x), d.dot(y), d.dot(line.along));
        low = low.min(local);
        high = high.max(local);
    }
    let (w, h) = match profile {
        CutProfile::Circle { diameter } => (diameter / 2.0, diameter / 2.0),
        CutProfile::Rectangle { width, height } => (width / 2.0, height / 2.0),
    };
    let touch = 1e-6;
    low.x < w - touch
        && high.x > touch - w
        && low.y < h - touch
        && high.y > touch - h
        && high.z > touch
        && depth.is_none_or(|depth| low.z < depth - touch)
}

fn feature(above: usize, cut: &AssemblyCut, k: u32, name: String, kind: FeatureKind) -> Feature {
    Feature { body: 0, id: feature_id(above, cut.id, 0, k), name, kind, suppressed: false, via_assistant: false }
}

/// The hole `role` gives the part the line meets as `met`, one feature for each face it may
/// start on, all with the one id.
fn holes(cut: &AssemblyCut, role: CutRole, met: &Met) -> Vec<Feature> {
    let CutKind::HoleSeries { size, fit, class, depth, .. } = &cut.kind else { unreachable!("a hole series") };
    let tapped = role == CutRole::Tapped;
    let first = met.faces[0].0;
    let line = &met.line;
    // The face's sketch frame: a hole's points are the line's in it, whatever its depth.
    let frame = soliddraft_model::plane_on_face(vector(-line.along), Vec3::ZERO);
    let along = |axis: Vec3| (line.origin.dot(DVec3::new(axis.x, axis.y, axis.z)) * 1e9).round() / 1e9 + 0.0;
    let point = P2::new(along(frame.x_dir), along(frame.y_dir()));
    let one = |(t, face): &(f64, FaceRef)| {
        let ty = if tapped { HoleType::StraightTap } else { HoleType::Simple };
        let mut spec = HoleWizardSpec::new(HoleStandard::Iso, ty);
        spec.size.clone_from(size);
        spec.fit = *fit;
        // Only the last part's hole can stop short, at one depth from where the screw enters
        // the part whichever of its bodies is drilled.
        if let Some(depth) = depth.filter(|_| tapped) {
            let deeper = ((t - first) * 1e5).round() / 1e5;
            if deeper >= depth {
                return None;
            }
            spec.end_condition = HoleEndCondition::Blind { depth: depth - deeper };
        }
        let values = spec.resolve_defaults();
        let thread = tapped.then(|| spec.size_row().hole_thread(None)).flatten().map(|mut thread| {
            thread.class = class.clone().unwrap_or_else(|| DEFAULT_CLASS.into());
            thread
        });
        let hole = HoleFeature {
            face: face.clone(),
            points: vec![point],
            diameter: values.diameter,
            depth: spec.legacy_depth(),
            tip: values.tip,
            head: None,
            thread,
            sketch: None,
            wizard: Some(spec),
            stages: Vec::new(),
        };
        Some(feature(met.above, cut, 0, cut.name.clone(), FeatureKind::Hole(hole)))
    };
    met.faces.iter().map_while(one).collect()
}

/// The radius of the clearance hole of a series.
fn clearance_radius(kind: &CutKind) -> f64 {
    let CutKind::HoleSeries { size, fit, .. } = kind else { return 0.0 };
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    spec.size.clone_from(size);
    spec.fit = *fit;
    spec.resolve_defaults().diameter / 2.0
}

/// The sketch and the Cut-Extrude a plain cut starting at `start` adds to the part at `path`.
fn extrusion(
    scoped: &Scoped,
    start: (&CutStart, &str),
    path: &OccurrencePath,
    line: &Line,
) -> Result<Vec<Feature>, String> {
    let (cut, above) = (&scoped.cut, scoped.above(path)?);
    let CutKind::Cut { profile, depth } = cut.kind else { unreachable!("a plain cut") };
    let plane = Plane { origin: vector(line.origin), normal: vector(-line.along), x_dir: vector(line.across) };
    let holder = scoped.holder.to_string();
    let (own, from) = (scoped.within(path).to_string(), scoped.within(&start.0.path).to_string());
    let face = ContextFace::new((&holder, &scoped.name), &own, (from, start.1), ("", ""), plane);
    let mut sketch = Sketch::new();
    match profile {
        CutProfile::Circle { diameter } => sketch.circle_at(P2::ZERO, diameter),
        CutProfile::Rectangle { width, height } => sketch.rectangle(P2::ZERO, width, height),
    }
    .map_err(|e| e.to_string())?;
    solve(&mut sketch, None, false);
    let plane = SketchPlane::Context { context: face, offset: 0.0 };
    let kind = FeatureKind::Sketch(SketchFeature { plane, sketch });
    let drawn = feature(above, cut, 0, format!("{} sketch", cut.name), kind);
    let extrude = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: drawn.id },
        operation: ExtrudeOp::Cut,
        end: depth.map_or(EndCondition::ThroughAll, |depth| EndCondition::Blind { depth }),
        // The plane faces out of the start face, so the cut goes against it.
        reverse: true,
        options: ExtrudeOptions::default(),
    };
    let cut_out = feature(above, cut, 1, cut.name.clone(), FeatureKind::Extrude(extrude));
    Ok(vec![drawn, cut_out])
}

/// A length in whole nanometres, and a direction's component in parts in ten to the ninth: far
/// finer than two shapes differ, far coarser than two ways of working out one shape.
fn length(v: f64) -> i64 {
    (v * 1e6).round() as i64
}
fn axis(d: DVec3) -> [i64; 3] {
    d.to_array().map(|v| (v * 1e9).round() as i64)
}
fn place(p: DVec3) -> [i64; 3] {
    p.to_array().map(length)
}

/// A direction, or its opposite: whichever points up its first axis.
fn either_way(d: DVec3) -> DVec3 {
    let first = d.to_array().into_iter().find(|v| v.abs() > 1e-9).unwrap_or_default();
    if first < 0.0 { -d } else { d }
}

fn vec(v: Vec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// The surface each face of a body lies on, in one order whatever made the body.
fn surfaces(part: &PartDocument, body: BodyId) -> Result<Vec<String>, String> {
    let kernel = part.kernel();
    let mut out: Vec<String> = match kernel.face_carriers(body) {
        Ok(faces) => {
            let name = |f: &FaceCarrier| match (f.normal, f.on_plane, &f.axis) {
                (Some(n), Some(p), _) => format!("plane {:?} {}", axis(vec(n)), length(vec(n).dot(vec(p)))),
                (_, _, Some(c)) => {
                    let d = either_way(vec(c.direction));
                    let foot = vec(c.point) - d * vec(c.point).dot(d);
                    format!("cylinder {:?} {:?} {}", axis(d), place(foot), length(c.radius))
                }
                _ => format!("{:?}", f.surface),
            };
            faces.iter().map(name).collect()
        }
        // A backend without them answers with the topology.
        Err(_) => {
            let faces = kernel.topology(body).map_err(|e| e.to_string())?.faces;
            faces.iter().map(|f| format!("{:?} {:?}", f.surface, f.normal.map(|n| axis(vec(n))))).collect()
        }
    };
    out.sort();
    Ok(out)
}

/// The corners and round edges of a body, and how many edges it has.
fn corners(part: &PartDocument, body: BodyId) -> Result<Vec<String>, String> {
    let kernel = part.kernel();
    let topology = kernel.topology(body).map_err(|e| e.to_string())?;
    let mut out = vec![format!("{} edges", topology.edges.len())];
    out.extend(topology.vertices.iter().map(|v| format!("corner {:?}", place(vec(v.position)))));
    for edge in topology.edges.iter().filter(|e| e.curve == CurveKind::Circle) {
        if let Ok(Curve3::Circle { center, normal, radius } | Curve3::Arc { center, normal, radius, .. }) =
            kernel.edge_curve(body, edge.id)
        {
            let normal = axis(either_way(vec(normal)));
            out.push(format!("round {:?} {normal:?} {}", place(vec(center)), length(radius)));
        }
    }
    out.sort();
    Ok(out)
}

/// Whether the feature `id` took material from its body. What is left of a solid is bounded by
/// what bounded it and by the walls of the cut, so a cut that takes something moves the
/// boundary, and one that takes nothing leaves it as it was. No volume is measured: that would
/// integrate over the whole part, to a precision that has to tell the smallest cut from noise.
pub(super) fn takes(part: &PartDocument, id: FeatureId) -> Result<bool, String> {
    let key = part.feature(id).ok_or("the cut is not in the part")?.body;
    let Some((_, after)) = part.live_bodies().into_iter().find(|(k, _)| *k == key) else { return Ok(true) };
    let before = part.body_before(id).ok_or("the part has no body before the cut")?;
    if surfaces(part, before)? != surfaces(part, after)? {
        return Ok(true);
    }
    Ok(corners(part, before)? != corners(part, after)?)
}

/// The bodies of a part a feature of a cut applies to, each by its number and key with the
/// feature for it. `group` is one feature, or a hole from each face it may start on, of which
/// a body takes the first that is its own.
pub(super) fn drilled(part: &PartDocument, group: &[Feature]) -> Vec<(usize, u32, Feature)> {
    let bodies = part.live_bodies().into_iter().enumerate();
    bodies
        .filter_map(|(n, (key, body))| {
            let own = |f: &&Feature| match &f.kind {
                FeatureKind::Hole(hole) => part.resolve_face(&hole.face, body).is_ok(),
                _ => true,
            };
            Some((n, key, Feature { body: key, ..group.iter().find(own)?.clone() }))
        })
        .collect()
}

/// Adds one feature to one body and keeps it only when it takes material away.
fn take(part: &mut PartDocument, feature: Feature) -> Effect {
    let id = feature.id;
    let position = part.active_count();
    if let Err(e) = part.execute(Command::InsertFeature { feature, position }) {
        return Effect::Failed(e.to_string());
    }
    let effect = match part.status(id) {
        Some(FeatureStatus::Ok) => match takes(part, id) {
            Ok(true) => Effect::Removed,
            Ok(false) => Effect::Nothing,
            Err(why) => Effect::Failed(why),
        },
        Some(FeatureStatus::Failed(why)) => Effect::Failed(why.clone()),
        Some(FeatureStatus::RepairNeeded(_)) => Effect::Failed("its face there cannot be found".into()),
        _ => Effect::Failed("the part's tree is rolled back or ends in a field".into()),
    };
    if effect != Effect::Removed {
        let _ = part.execute(Command::DeleteFeature { id });
    }
    effect
}

/// Adds a cut's features to a part built in memory, each to every body it takes something
/// from. Neighbours with one id are one hole from the faces it may start on. Returns what
/// each but a sketch did.
pub(crate) fn apply_features(part: &mut PartDocument, features: &[Feature]) -> Vec<(FeatureId, Effect)> {
    let mut effects = Vec::new();
    for group in features.chunk_by(|a, b| a.id == b.id) {
        // A cut's sketch, which every body's extrusion shares.
        if let FeatureKind::Sketch(_) = group[0].kind {
            let position = part.active_count();
            let _ = part.execute(Command::InsertFeature { feature: group[0].clone(), position });
            continue;
        }
        let bodies = drilled(part, group);
        let mut effect = Effect::Nothing;
        if bodies.len() > BODIES {
            effect = Effect::Failed("it has too many bodies to cut".into());
        }
        for (n, _, mut one) in bodies.into_iter().filter(|(n, ..)| *n < BODIES) {
            one.id = FeatureId(one.id.0 | u32::try_from(n).expect("small") << 1);
            match take(part, one) {
                Effect::Removed if effect == Effect::Nothing => effect = Effect::Removed,
                Effect::Failed(why) => effect = Effect::Failed(why),
                _ => {}
            }
        }
        effects.push((group[0].id, effect));
    }
    effects
}

/// A number for the solid a part's bodies make: two parts of one file cut to the same
/// shape get the same one, however their cuts were placed. Cuts leave planes, cylinders and
/// drill points, so the surfaces with their corners and round edges say what the shape is.
fn shape_number(part: &PartDocument) -> Result<u32, String> {
    let mut bodies = Vec::new();
    for (_, body) in part.live_bodies() {
        bodies.push([surfaces(part, body)?, corners(part, body)?].concat().join(","));
    }
    bodies.sort();
    let hash = ContentHash::of_bytes(bodies.join(";").as_bytes());
    Ok(u32::from_str_radix(hash.short(), 16).expect("eight hex digits").max(1))
}

impl AssemblyDocument {
    /// The world placements the design gives, with any exploded view set aside.
    fn design_worlds(&self) -> Vec<Placement> {
        self.accepted_worlds().into_owned()
    }

    fn scope(&self) -> Scope<'_> {
        Scope::new(&self.assembly, &self.table, &self.store)
    }

    /// The row of a part occurrence a cut can reach, `Err` with why not, `None` when it is
    /// suppressed here. What is inside a suppressed sub-assembly may have no row at all.
    pub(super) fn cut_row(&self, path: &OccurrencePath) -> Option<Result<OccurrenceIndex, String>> {
        let table = self.table();
        let Some(row) = table.find(path) else {
            let there = self.scope().world(path).is_some();
            return (!there).then(|| Err("it is no longer in the assembly".into()));
        };
        let flags = table.flags(row);
        if flags.has(Flags::SUPPRESSED) || flags.has(Flags::REMOVED) {
            return None;
        }
        if self.store().get(table.definition(row)).kind != DocKind::Part {
            return Some(Err("only parts can be cut".into()));
        }
        Some(Ok(row))
    }

    /// The definition a row shows before any cut.
    pub(super) fn base_of(&self, row: OccurrenceIndex) -> DefinitionIndex {
        let d = self.table().definition(row);
        self.cut_shapes.get(&d).map_or(d, |s| s.base)
    }

    fn base_mesh(&self, row: OccurrenceIndex) -> Result<&DisplayMesh, String> {
        let d = self.store().get(self.base_of(row));
        d.mesh.as_deref().ok_or_else(|| d.problem.clone().unwrap_or_else(|| "it has not loaded".into()))
    }

    /// Checks that `start` is on a flat face of a part, and records which.
    pub(crate) fn name_start_face(&self, start: &mut CutStart) -> Result<(), EditError> {
        let row = self.table().find(&start.path).ok_or_else(|| EditError::NoOccurrence(start.path.clone()))?;
        if self.store().get(self.table().definition(row)).kind != DocKind::Part {
            return Err(EditError::Invalid("a cut starts on a face of a part".into()));
        }
        if start.face.is_none() {
            let [point, out] = [start.point, start.normal].map(DVec3::from_array);
            let mesh = self.base_mesh(row).map_err(EditError::Invalid)?;
            let face = holding(mesh, point, out).and_then(|f| serde_json::from_str(&f.name).ok());
            let face = face.ok_or_else(|| EditError::Invalid("the start is not on a flat face of the part".into()))?;
            start.face = Some(face);
        }
        Ok(())
    }

    /// `start` as its part is now: on the face it names, wherever that face has moved. While
    /// the part is suppressed the start stays where it last was, and so do the holes of the
    /// other parts: only that one part is gone.
    fn seated(&self, start: &CutStart) -> Result<CutStart, String> {
        let row = match self.cut_row(&start.path) {
            None => return Ok(start.clone()),
            Some(Err(_)) => return Err("the part the cut starts on is no longer in the assembly".into()),
            Some(Ok(row)) => row,
        };
        let Some(face) = &start.face else { return Ok(start.clone()) };
        let [point, out] = [start.point, start.normal].map(DVec3::from_array);
        let mesh = self.base_mesh(row)?;
        let face = named(mesh, face, out).ok_or("the face the cut starts on is no longer on its part")?;
        Ok(CutStart { point: onto(mesh, face, point, out).to_array(), ..start.clone() })
    }

    /// `cut`, held by the sub-assembly at `under`, starting where its part's face is now.
    pub(crate) fn seated_cut(&self, under: &OccurrencePath, cut: &AssemblyCut) -> AssemblyCut {
        let mut from_here = cut.start.clone();
        from_here.path = OccurrencePath([under.steps(), cut.start.path.steps()].concat());
        let point = self.seated(&from_here).map_or(cut.start.point, |seated| seated.point);
        AssemblyCut { start: CutStart { point, ..cut.start.clone() }, ..cut.clone() }
    }

    /// Keeps in the truth where each of this assembly's cuts starts now, which is where it
    /// stays while its part is suppressed.
    pub(crate) fn reseat_cuts(&mut self, edited: &mut Edited) {
        if self.is_loading() {
            return;
        }
        let points: Vec<[f64; 3]> =
            self.assembly.cuts.iter().map(|c| self.seated(&c.start).map_or(c.start.point, |s| s.point)).collect();
        if self.assembly.cuts.iter().zip(&points).all(|(c, point)| c.start.point == *point) {
            return;
        }
        let before = &mut edited.before;
        if before.whole.is_none() && before.configured.is_none() {
            before.cuts.get_or_insert_with(|| self.assembly.cuts.clone());
        }
        for (cut, point) in self.assembly.cuts.iter_mut().zip(points) {
            cut.start.point = point;
        }
    }

    /// The line of `start` in the frame of the part at `path`, both placed as the cut's own
    /// assembly has them.
    fn line_in(&self, scoped: &Scoped, start: &CutStart, path: &OccurrencePath) -> Result<Line, String> {
        let scope = self.scope();
        let at = |p: &OccurrencePath| scope.relative(&scoped.under, p).ok_or("it is no longer in the assembly");
        Ok(Line::new(start, at(&start.path)?, at(path)?))
    }

    /// The parts a series' line meets a flat face of, within `near` of the line, in the order
    /// it does; and why it meets none on the others. Suppressed parts are in neither.
    fn met(&self, scoped: &Scoped, near: f64) -> (Vec<Met>, Vec<(OccurrencePath, String)>) {
        let cut = &scoped.cut;
        let start = match self.seated(&cut.start) {
            Ok(start) => start,
            Err(why) => return (Vec::new(), cut.parts.iter().map(|p| (p.clone(), why.clone())).collect()),
        };
        let mut problems = Vec::new();
        let mut met = Vec::new();
        for path in &cut.parts {
            let Some(row) = self.cut_row(path) else { continue };
            let found = row.and_then(|row| {
                let (above, line) = (scoped.above(path)?, self.line_in(scoped, &start, path)?);
                let mesh = self.base_mesh(row)?;
                let named = |(t, face): (f64, usize)| {
                    let face = serde_json::from_str(&mesh.faces[face].name);
                    face.map(|face| (t, face)).map_err(|_| "its face there has no saved name a hole can start on")
                };
                let faces = faces_along(mesh, &line, near)?.into_iter().map(named).collect::<Result<_, _>>()?;
                Ok(Met { path: path.clone(), row, above, line, faces })
            });
            match found {
                Ok(found) => met.push(found),
                Err(why) => problems.push((path.clone(), why)),
            }
        }
        met.sort_by(|a, b| a.faces[0].0.total_cmp(&b.faces[0].0).then_with(|| a.path.cmp(&b.path)));
        (met, problems)
    }

    /// The holes a series gives, in the order its screw goes through the parts, and the parts
    /// it gives none, with why. Each part is drilled first: one that loses no material is not
    /// held by the screw and has no place in the order. The rest get clearance but the last,
    /// which gets the thread.
    fn series_holes(
        &mut self,
        scoped: &Scoped,
        given: &HashMap<OccurrenceIndex, Given>,
    ) -> (Vec<Entered>, Vec<(OccurrencePath, String)>) {
        let CutKind::HoleSeries { size, last, .. } = &scoped.cut.kind else { return Default::default() };
        let mut screw = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
        screw.size.clone_from(size);
        let (met, mut problems) = self.met(scoped, screw.size_row().nominal_mm * HEAD_RADIUS);
        let mut order = Vec::new();
        for part in met {
            let clear = holes(&scoped.cut, CutRole::Clearance, &part);
            match self.hole_effect(scoped, &part, CutRole::Clearance, &clear, given) {
                Effect::Removed => order.push((part, clear)),
                Effect::Nothing => problems.push((part.path, UNTOUCHED.into())),
                Effect::Failed(why) => problems.push((part.path, why)),
            }
        }
        let count = order.len();
        let mut entered = Vec::with_capacity(count);
        for (i, (part, clear)) in order.into_iter().enumerate() {
            let (role, group) = if i + 1 == count && count > 1 && *last == LastHole::Tapped {
                let tapped = holes(&scoped.cut, CutRole::Tapped, &part);
                match self.hole_effect(scoped, &part, CutRole::Tapped, &tapped, given) {
                    Effect::Removed => (CutRole::Tapped, tapped),
                    Effect::Nothing => {
                        let why = "it already has a wider hole there, so it cannot be tapped";
                        problems.push((part.path, why.into()));
                        continue;
                    }
                    Effect::Failed(why) => {
                        problems.push((part.path, why));
                        continue;
                    }
                }
            } else {
                (CutRole::Clearance, clear)
            };
            entered.push(Entered { path: part.path, row: part.row, role, group });
        }
        (entered, problems)
    }

    /// What the hole `group` takes from the part met. A written series is tried on the part
    /// without the holes written into it, and a part that holds the very hole lost material
    /// to it.
    fn hole_effect(
        &mut self,
        scoped: &Scoped,
        part: &Met,
        role: CutRole,
        group: &[Feature],
        given: &HashMap<OccurrenceIndex, Given>,
    ) -> Effect {
        let Some(written) = &scoped.cut.written else {
            let before = given.get(&part.row).map(|g| g.features.clone()).unwrap_or_default();
            return self.effect(part.row, &[], &before, group);
        };
        let there = written.iter().find(|w| w.path == part.path && self.shows_written(w)).map(|w| &w.made);
        let holds = |role| there.is_some_and(|made| is_marked(made, &holes(&scoped.cut, role, part)));
        if holds(role) || (role == CutRole::Clearance && holds(CutRole::Tapped)) {
            return Effect::Removed;
        }
        let without = self.written_features(part.row);
        self.effect(part.row, &without, &[], group)
    }

    /// The features the written series of this assembly put into the file of the part at
    /// `row`.
    fn written_features(&self, row: OccurrenceIndex) -> Vec<FeatureId> {
        let document = self.store.get(self.table.definition(row)).key.document;
        let written = self.assembly.cuts.iter().filter_map(|c| c.written.as_ref()).flatten();
        let mut out: Vec<FeatureId> =
            written.filter(|w| w.document == document).flat_map(|w| w.features.iter().copied()).collect();
        out.sort();
        out.dedup();
        out
    }

    /// What `group` takes from the part at `row`, its features `without` left out and `before`
    /// cut from it. Found by cutting the part, once: what was found is kept with the assembly.
    fn effect(&mut self, row: OccurrenceIndex, without: &[FeatureId], before: &[Feature], group: &[Feature]) -> Effect {
        let base = self.base_of(row);
        let key = &self.store.get(base).key;
        let part = (key.document, key.revision.clone());
        let asked = serde_json::to_vec(&(&part, &key.configuration, without, before, group));
        let asked = ContentHash::of_bytes(&asked.expect("features always serialise"));
        let effect = match self.found(&part, &asked) {
            Some(effect) => effect,
            None => match self.cut_exact(base, without, &[before, group].concat()) {
                // Not a finding: the part may be there the next time.
                Err(why) => return Effect::Failed(why),
                Ok((_, effects)) => {
                    let effect = effect_of(&effects, group[0].id);
                    let mut found = self.cut_effects.lock().expect("the findings lock");
                    found.known.insert(asked.clone(), effect.clone());
                    effect
                }
            },
        };
        self.cut_asked.entry(part).or_default().insert(asked, effect.clone());
        effect
    }

    /// A finding made in this session, or saved with the copy of the part in a file this
    /// document reads.
    fn found(&self, part: &(DocumentId, ContentHash), asked: &ContentHash) -> Option<Effect> {
        let mut found = self.cut_effects.lock().expect("the findings lock");
        if let Some(effect) = found.known.get(asked) {
            return Some(effect.clone());
        }
        if found.read.insert(part.clone()) {
            for bytes in self.saved_entries(part, EFFECTS_ENTRY) {
                let saved: BTreeMap<ContentHash, Effect> = serde_json::from_slice(&bytes).unwrap_or_default();
                found.known.extend(saved);
            }
        }
        found.known.get(asked).cloned()
    }

    /// The part `base` shows, built with `features` cut from it and those `without` names left
    /// out, and what each did. Kept while the cuts are being worked out.
    fn cut_exact(
        &mut self,
        base: DefinitionIndex,
        without: &[FeatureId],
        features: &[Feature],
    ) -> Result<Trial, String> {
        let mark = trial_mark(base, without, features)?;
        if let Some(trial) = self.cut_trials.get(&mark) {
            return Ok(trial.clone());
        }
        let source = self.options.display.clone();
        let source = source.as_deref().and_then(|d| d.kernel_source()).ok_or("cuts cannot be shown in this view")?;
        let trial = self.uncut(base)?.cut(source, without, features)?;
        self.cut_trials.insert(mark, trial.clone());
        Ok(trial)
    }

    /// The start on the flat face of the part at `path` that a ray meets, the ray in the
    /// frame the view shows the assembly in.
    pub fn cut_start_under(&mut self, path: &OccurrencePath, origin: DVec3, dir: DVec3) -> Result<CutStart, String> {
        self.finish_loading();
        let row = self.cut_row(path).unwrap_or_else(|| Err("it is suppressed".into()))?;
        let into = self.table().world(row).inverse();
        let (origin, dir) = (into.apply(origin), into.rotate(dir).normalize());
        let mesh = self.base_mesh(row)?;
        let (t, face) = enter(mesh, origin, dir).ok_or("click a flat face of the part")?;
        let face = mesh.faces[face].name.clone();
        self.start_on(path, row, &face, origin + dir * t)
    }

    /// The start at `at`, a point in the assembly's frame on a flat face of the part at
    /// `path`.
    pub fn cut_start_at(&mut self, path: &OccurrencePath, at: DVec3) -> Result<CutStart, String> {
        self.finish_loading();
        let row = self.cut_row(path).unwrap_or_else(|| Err("it is suppressed".into()))?;
        let at = self.design_worlds()[row.0 as usize].inverse().apply(at);
        let mesh = self.base_mesh(row)?;
        // The face the point lies on: the nearest one met head on from just outside it.
        let face = mesh.faces.iter().enumerate().find_map(|(index, f)| {
            let normal = mesh.indices.get(f.first as usize * 3).map(|&i| mesh.normals[i as usize])?;
            let out = DVec3::from(normal.map(f64::from)).normalize_or_zero();
            let (t, met) = enter(mesh, at + out * 1e-2, -out)?;
            (met == index && (t - 1e-2).abs() < 1e-3).then(|| f.name.clone())
        });
        let face = face.ok_or("the point is not on a face of the part")?;
        self.start_on(path, row, &face, at)
    }

    /// The start at `point` on the face the mesh calls `face`, its plane read from the
    /// part itself.
    fn start_on(
        &mut self,
        path: &OccurrencePath,
        row: OccurrenceIndex,
        face: &str,
        point: DVec3,
    ) -> Result<CutStart, String> {
        let face: FaceRef = serde_json::from_str(face).map_err(|_| "that face has no saved name".to_owned())?;
        let source = self.options.display.clone();
        let source = source.as_deref().and_then(|d| d.kernel_source()).ok_or("this view cannot make cuts")?;
        let part = self.exact(self.base_of(row), source)?;
        let part = part.lock().map_err(|_| "the part is busy".to_owned())?;
        let (body, id) = part
            .live_bodies()
            .into_iter()
            .find_map(|(_, body)| Some((body, part.resolve_face(&face, body).ok()?)))
            .ok_or("that face cannot be found on the part")?;
        let carriers = part.kernel().face_carriers(body).map_err(|e| e.to_string())?;
        let carrier = carriers.into_iter().find(|c| c.id == id).ok_or("that face cannot be found on the part")?;
        let (Some(normal), Some(on)) = (carrier.normal, carrier.on_plane) else {
            return Err("a cut starts on a flat face; that one is curved".into());
        };
        let normal = DVec3::new(normal.x, normal.y, normal.z).normalize();
        let on = DVec3::new(on.x, on.y, on.z);
        // A click lands near enough: to a tenth of a micron, then onto the face's plane.
        let point = DVec3::from_array(point.to_array().map(|v| (v * 1e4).round() / 1e4));
        let point = round(point - normal * (point - on).dot(normal));
        let x = soliddraft_model::plane_on_face(vector(normal), Vec3::ZERO).x_dir;
        let (point, normal, x_dir) = (point.to_array(), normal.to_array(), [x.x, x.y, x.z]);
        Ok(CutStart { path: path.clone(), point, normal, x_dir, face: Some(face) })
    }

    /// The parts a cut starting at `start` would reach, in tree order for a plain cut and in
    /// the order the line enters them for a hole series. Hidden parts are among them, marked
    /// so; suppressed ones are not.
    pub fn parts_reached(&mut self, start: &CutStart, kind: &CutKind) -> Vec<Reached> {
        self.finish_loading();
        let there: Vec<Reached> = self
            .placed_occurrences()
            .into_iter()
            .filter(|o| o.is_active_leaf() && o.kind == DocKind::Part)
            .map(|o| Reached { hidden: o.is_hidden(), path: o.path })
            .collect();
        let probe = self.own_scope(AssemblyCut {
            id: 0,
            name: "probe".into(),
            start: start.clone(),
            kind: kind.clone(),
            parts: there.iter().map(|r| r.path.clone()).collect(),
            suppressed: false,
            written: None,
        });
        let hidden = |path: &OccurrencePath| there.iter().any(|r| r.path == *path && r.hidden);
        let found: Vec<OccurrencePath> = match *kind {
            CutKind::HoleSeries { .. } => {
                // As the picture shows it, without drilling every part each time the panel
                // moves: the holes themselves are tried when the series is made.
                self.met(&probe, clearance_radius(kind)).0.into_iter().map(|m| m.path).collect()
            }
            CutKind::Cut { profile, depth } => {
                let Ok(start) = self.seated(start) else { return Vec::new() };
                let reached = |path: &&OccurrencePath| {
                    let Some(Ok(row)) = self.cut_row(path) else { return false };
                    let Ok(line) = self.line_in(&probe, &start, path) else { return false };
                    self.base_mesh(row).is_ok_and(|mesh| reaches(mesh, &line, profile, depth))
                };
                probe.cut.parts.iter().filter(reached).cloned().collect()
            }
        };
        found.into_iter().map(|path| Reached { hidden: hidden(&path), path }).collect()
    }

    /// `cut` as one of this assembly's.
    fn own_scope(&self, cut: AssemblyCut) -> Scoped {
        Scoped { cut, under: OccurrencePath::root(), holder: self.id(), name: self.name().to_owned() }
    }

    /// The active cuts, those of the sub-assemblies placed included. The deeper come first,
    /// as they were there before this assembly's.
    fn scoped_cuts(&self) -> Vec<Scoped> {
        let table = self.table();
        let mut out = Vec::new();
        for row in (1..table.len()).rev().map(|i| OccurrenceIndex(u32::try_from(i).expect("rows fit"))) {
            let flags = table.flags(row);
            if flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED) || !flags.has(Flags::ASSEMBLY) {
                continue;
            }
            let d = self.store().get(table.definition(row));
            let Some(sub) = &d.assembly else { continue };
            let under = table.path(row);
            let from_here = |p: &OccurrencePath| OccurrencePath([under.steps(), p.steps()].concat());
            for cut in sub.cuts.iter().filter(|c| !c.suppressed && c.written.is_none()) {
                let mut cut = cut.clone();
                cut.start.path = from_here(&cut.start.path);
                cut.parts = cut.parts.iter().map(from_here).collect();
                let (holder, name) = (d.key.document, sub.name.clone());
                out.push(Scoped { cut, under: under.clone(), holder, name });
            }
        }
        out.sort_by_key(|scoped| std::cmp::Reverse(scoped.under.steps().len()));
        out.extend(self.assembly.cuts.iter().filter(|c| !c.suppressed).map(|c| self.own_scope(c.clone())));
        out
    }

    /// Whether this assembly or one it places has cuts, or parts are still shown cut.
    pub(crate) fn has_cuts(&self) -> bool {
        !self.assembly.cuts.is_empty()
            || !self.cut_shapes.is_empty()
            || self.store().iter().any(|(_, d)| d.assembly.as_ref().is_some_and(|a| !a.cuts.is_empty()))
    }

    /// How many cuts are active, here and in the sub-assemblies placed.
    pub(crate) fn active_cuts(&self) -> usize {
        self.scoped_cuts().len()
    }

    /// The occurrences whose faces the mates solved here read, with each mate's name.
    fn mated_parts(&self) -> Vec<(OccurrencePath, String)> {
        let mut out = Vec::new();
        for (under, holder) in self.mate_holders() {
            for mate in holder.known_mates() {
                for end in mate.faces() {
                    let path = OccurrencePath([under.steps(), end.path.steps()].concat());
                    out.push((path, mate.name().to_owned()));
                }
            }
        }
        out
    }

    /// Whether a mate reads a part that a cut may reach.
    pub(crate) fn mates_read_cuts(&self) -> bool {
        let cut: HashSet<OccurrencePath> = self.scoped_cuts().into_iter().flat_map(|s| s.cut.parts).collect();
        !cut.is_empty() && self.mated_parts().iter().any(|(path, _)| cut.contains(path))
    }

    /// The mated parts shown cut, each with the mark of what is cut from it.
    pub(crate) fn mated_cuts(&self) -> Vec<(OccurrencePath, ContentHash)> {
        if self.cut_shapes.is_empty() {
            return Vec::new();
        }
        let shown = |path: OccurrencePath| {
            let row = self.table().find(&path)?;
            Some((path, self.store().get(self.table().definition(row)).key.cut.clone()?))
        };
        let mut out: Vec<_> = self.mated_parts().into_iter().filter_map(|(path, _)| shown(path)).collect();
        out.sort();
        out.dedup();
        out
    }

    /// The names of the mates that read a part shown cut.
    pub(crate) fn mates_on_cuts(&self) -> Vec<String> {
        let cut: HashSet<OccurrencePath> = self.mated_cuts().into_iter().map(|(path, _)| path).collect();
        let mut names: Vec<String> =
            self.mated_parts().into_iter().filter(|(path, _)| cut.contains(path)).map(|(_, name)| name).collect();
        names.sort();
        names.dedup();
        names
    }

    /// What moves when a part a cut starts on or goes through does, without what is fixed.
    pub(crate) fn movers_of_cut_parts(&self) -> BTreeSet<OccurrencePath> {
        let scope = self.scope();
        let cuts = self.scoped_cuts().into_iter();
        let parts = cuts.flat_map(|s| s.cut.parts.into_iter().chain([s.cut.start.path]));
        parts.map(|path| scope.mover(&path)).filter(|mover| !scope.fixed(mover)).collect()
    }

    /// Works out every active cut.
    fn plan(&mut self) -> Plan {
        let mut plan = Plan::default();
        let names = self.listed_labels();
        for scoped in self.scoped_cuts() {
            let own = scoped.under.is_root();
            let mut said: Vec<(OccurrencePath, Option<CutRole>, Option<String>)> = Vec::new();
            match &scoped.cut.kind {
                CutKind::HoleSeries { size, .. } => {
                    let (holes, problems) = self.series_holes(&scoped, &plan.given);
                    said.extend(problems.into_iter().map(|(path, why)| (path, None, Some(why))));
                    if let Some(written) = &scoped.cut.written {
                        let now: BTreeMap<_, _> = holes.iter().map(|e| (&e.path, &e.group)).collect();
                        let then: BTreeMap<_, _> =
                            written.iter().filter(|w| self.shows_written(w)).map(|w| (&w.path, &w.made)).collect();
                        let same = now.len() == then.len()
                            && now
                                .iter()
                                .all(|(path, group)| then.get(path).is_some_and(|made| is_marked(made, group)));
                        if !same {
                            plan.stale.insert(scoped.cut.id);
                        }
                    }
                    for e in holes {
                        said.push((e.path.clone(), Some(e.role), None));
                        if scoped.cut.written.is_some() {
                            plan.wanted.push(Wanted { cut: scoped.cut.id, path: e.path, group: e.group });
                            continue;
                        }
                        let what = if e.role == CutRole::Tapped { "tapped" } else { "clearance" };
                        let label = format!("{size} {what}");
                        let part = plan.given.entry(e.row).or_default();
                        part.gifts.push(Gift { feature: e.group[0].id, cut: scoped.cut.id, own, label });
                        part.features.extend(e.group);
                    }
                }
                CutKind::Cut { .. } => match self.seated(&scoped.cut.start) {
                    Err(why) => said.extend(scoped.cut.parts.iter().map(|p| (p.clone(), None, Some(why.clone())))),
                    Ok(start) => {
                        let from = self.name_at(&start.path);
                        for path in &scoped.cut.parts {
                            let Some(row) = self.cut_row(path) else { continue };
                            let made = row.and_then(|row| {
                                let line = self.line_in(&scoped, &start, path)?;
                                Ok((row, extrusion(&scoped, (&start, &from), path, &line)?))
                            });
                            match made {
                                Ok((row, features)) => {
                                    said.push((path.clone(), Some(CutRole::Cut), None));
                                    let feature = features.last().expect("the extrusion").id;
                                    let part = plan.given.entry(row).or_default();
                                    let gift = Gift { feature, cut: scoped.cut.id, own, label: "cut".into() };
                                    part.gifts.push(gift);
                                    part.features.extend(features);
                                }
                                Err(why) => said.push((path.clone(), None, Some(why))),
                            }
                        }
                    }
                },
            }
            if own {
                for (path, role, problem) in said {
                    let row = self.table().find(&path);
                    let label = row.map_or_else(|| self.name_at(&path), |row| names[row.0 as usize].clone());
                    plan.states.push(CutPartState { cut: scoped.cut.id, path, label, role, problem });
                }
            }
        }
        plan
    }

    /// What the tree calls the occurrence at `path`.
    fn name_at(&self, path: &OccurrencePath) -> String {
        self.scope().name_of(path)
    }

    /// Whether the part a series wrote `written` for is there and shows the configuration
    /// that has the hole, and the hole in it: it can be deleted or suppressed in the part.
    fn shows_written(&self, written: &super::WrittenPart) -> bool {
        let Some(Ok(row)) = self.cut_row(&written.path) else { return false };
        let key = &self.store().get(self.table().definition(row)).key;
        let made = |face: &MeshFace| {
            serde_json::from_str::<FaceRef>(&face.name).is_ok_and(|face| written.features.contains(&face.feature))
        };
        key.document == written.document
            && key.configuration == written.configuration
            && self.base_mesh(row).is_ok_and(|mesh| mesh.faces.iter().any(made))
    }

    /// Shows every part as the active cuts leave it. Cheap when nothing changed: a part's
    /// definition is made once for the features it gets. Does nothing while the assembly
    /// is still loading; it runs again when loading ends.
    pub(crate) fn sync_cuts(&mut self) {
        if !self.has_cuts() || self.is_loading() {
            return;
        }
        self.cut_asked.clear();
        let Plan { mut given, mut states, stale, wanted } = self.plan();
        let rows: Vec<OccurrenceIndex> = (1..self.table().len())
            .map(|i| OccurrenceIndex(u32::try_from(i).expect("rows fit")))
            .filter(|&r| {
                let flags = self.table().flags(r);
                !flags.has(Flags::REMOVED) && !flags.has(Flags::ASSEMBLY)
            })
            .collect();
        // Every part's definition first, so that those to build are built together.
        let mut made = HashMap::new();
        let mut missing = Vec::new();
        for (row, part) in rows.iter().filter_map(|row| Some((*row, given.get(row)?))) {
            let definition = self.cut_definition(self.base_of(row), part.features.clone());
            if let Ok((d, true)) = &definition
                && !missing.contains(d)
            {
                missing.push(*d);
            }
            made.insert(row, definition.map(|(d, _)| d));
        }
        let failed = self.build_cuts(&missing);
        let mut changed = false;
        let mut used = HashSet::new();
        for row in rows {
            let base = self.base_of(row);
            let want = match (given.remove(&row), made.remove(&row)) {
                (Some(part), Some(made)) => {
                    let made = made.and_then(|d| failed.get(&d).map_or(Ok(d), |why| Err(why.clone())));
                    self.cut_part(base, self.table().path(row), part, made, &mut states)
                }
                _ => base,
            };
            used.insert(want);
            if self.table().definition(row) != want {
                self.table.set_definition(row, want);
                changed = true;
            }
        }
        // Shapes no part shows any more keep their picture but not their exact body.
        let unused: Vec<DefinitionIndex> = self.cut_shapes.keys().filter(|d| !used.contains(d)).copied().collect();
        for d in unused {
            self.release_exact(d);
        }
        self.cut_states = states;
        self.cuts_out_of_date = stale;
        self.cuts_wanted = wanted;
        self.cut_trials.clear();
        self.uncut_parts.clear();
        if changed {
            self.table.refresh_bounds(&self.store);
            self.drop_bvh();
            self.changes.structure = true;
        }
    }

    /// The definition the part at `path` shows with what it is given: `made`, unless nothing
    /// was taken from it. Notes in `states` what could not be done.
    fn cut_part(
        &mut self,
        base: DefinitionIndex,
        path: OccurrencePath,
        given: Given,
        made: Result<DefinitionIndex, String>,
        states: &mut [CutPartState],
    ) -> DefinitionIndex {
        let mut refuse = |gift: &Gift, why: String| {
            let mine = |s: &&mut CutPartState| gift.own && s.cut == gift.cut && s.path == path;
            for state in states.iter_mut().filter(mine) {
                state.role = None;
                state.problem = Some(why.clone());
            }
        };
        let made = match made {
            Ok(made) => made,
            Err(why) => {
                given.gifts.iter().for_each(|g| refuse(g, why.clone()));
                return base;
            }
        };
        let shape = &self.cut_shapes[&made];
        let mut labels = Vec::new();
        for gift in &given.gifts {
            match effect_of(&shape.built.effects, gift.feature) {
                Effect::Removed => labels.push(gift.label.clone()),
                Effect::Failed(why) => refuse(gift, why),
                Effect::Nothing => refuse(gift, "the cut takes nothing from it".into()),
            }
        }
        if labels.is_empty() {
            return base;
        }
        labels.sort();
        labels.dedup();
        self.cut_shapes.get_mut(&made).expect("looked up above").label = labels.join(", ");
        made
    }

    /// The definition of `base` with `features` added, and whether it is still to be built.
    fn cut_definition(
        &mut self,
        base: DefinitionIndex,
        features: Vec<Feature>,
    ) -> Result<(DefinitionIndex, bool), String> {
        let mark = ContentHash::of_bytes(&serde_json::to_vec(&features).map_err(|e| e.to_string())?);
        let d = self.store().get(base);
        let (mut key, kind, name, quality) = (d.key.clone(), d.kind, d.label.clone(), d.quality);
        key.cut = Some(mark.clone());
        if let Some(found) = self.store().find(&key)
            && self.store().get(found).mesh.is_some()
            && self.cut_shapes.contains_key(&found)
        {
            return Ok((found, false));
        }
        let made = self.store.intern(key.clone(), kind, name);
        self.store.get_mut(made).quality = quality;
        let features = Arc::new(features);
        let pinned = key.revision.clone();
        let revision = CutRevision { pinned: pinned.clone(), features: features.clone() };
        self.cut_revisions.lock().expect("the revisions lock").insert(shown_revision(&pinned, &mark), revision);
        let shape = CutShape { base, features, built: Built::default(), label: String::new() };
        self.cut_shapes.insert(made, shape);
        self.share_reference(base, made);
        // A picture made before the structure was read again, or saved in the file.
        let kept = self.cut_meshes.get(&key).cloned().or_else(|| self.saved_cut(made));
        let missing = kept.is_none();
        if let Some((mesh, built)) = kept {
            self.show_cut(made, mesh, built);
        }
        Ok((made, missing))
    }

    /// Gives a derived definition its picture and what was found when it was built.
    fn show_cut(&mut self, made: DefinitionIndex, mesh: Arc<DisplayMesh>, built: Built) {
        self.cut_shapes.get_mut(&made).expect("a derived definition").built = built;
        self.store.set_mesh(made, mesh, None);
        self.changes.meshes.push(made);
    }

    /// Builds the parts of the derived definitions `missing`, pictures them and notes what each
    /// cut did. No part depends on another, so they are built on every core, as opening does.
    /// Returns why each that could not be built was not.
    fn build_cuts(&mut self, missing: &[DefinitionIndex]) -> HashMap<DefinitionIndex, String> {
        let source = self.options.display.clone();
        let Some(source) = source.as_deref().and_then(|d| d.kernel_source()) else {
            return missing.iter().map(|d| (*d, "cuts cannot be shown in this view".to_owned())).collect();
        };
        let jobs: Vec<Result<CutJob, String>> = missing.iter().map(|d| self.cut_job(*d)).collect();
        let build = |job: &Result<CutJob, String>| job.as_ref().map_err(Clone::clone)?.build(source);
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8).min(jobs.len());
        let built: Vec<Result<BuiltCut, String>> = if threads <= 1 || self.options.loads_here() {
            jobs.iter().map(build).collect()
        } else {
            let next = AtomicUsize::new(0);
            let mut done: Vec<(usize, Result<BuiltCut, String>)> = std::thread::scope(|scope| {
                let work = || {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(job) = jobs.get(i) else { return done };
                        done.push((i, build(job)));
                    }
                };
                let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
                workers.into_iter().flat_map(|w| w.join().expect("a cut builder")).collect()
            });
            done.sort_by_key(|(i, _)| *i);
            done.into_iter().map(|(_, built)| built).collect()
        };
        let mut failed = HashMap::new();
        for (&made, built) in missing.iter().zip(built) {
            match built {
                Ok((part, mesh, built)) => {
                    self.keep_exact(made, part, source);
                    self.show_cut(made, mesh, built);
                    self.store.get_mut(made).state = LoadState::ExactReady;
                }
                Err(why) => {
                    failed.insert(made, why);
                }
            }
        }
        failed
    }

    /// What builds the part of a derived definition.
    fn cut_job(&mut self, made: DefinitionIndex) -> Result<CutJob, String> {
        let shape = &self.cut_shapes[&made];
        let (base, quality, features) = (shape.base, self.store.get(made).quality, shape.features.clone());
        let trial = self.cut_trials.get(&trial_mark(base, &[], &features)?).cloned();
        Ok(CutJob { trial, uncut: self.uncut(base)?, features, quality })
    }

    /// The part `base` shows, before any cut. Kept while the cuts are being worked out.
    fn uncut(&mut self, base: DefinitionIndex) -> Result<Arc<Uncut>, String> {
        if let Some(uncut) = self.uncut_parts.get(&base) {
            return Ok(uncut.clone());
        }
        let uncut = Arc::new(Uncut { input: self.uncut_input(base)?, part: OnceLock::new() });
        self.uncut_parts.insert(base, uncut.clone());
        Ok(uncut)
    }

    /// The copy of a cut part's picture a file this document reads holds, with what was
    /// found when it was built.
    fn saved_cut(&self, def: DefinitionIndex) -> Option<(Arc<DisplayMesh>, Built)> {
        let (mesh, note) = self.saved_cut_mesh(def)?;
        Some((Arc::new(mesh), serde_json::from_str(&note).ok()?))
    }

    /// The display entry a derived definition's copy is saved under.
    pub(crate) fn cut_entry(&self, d: DefinitionIndex) -> String {
        let d = self.store().get(d);
        let mark = d.key.cut.as_ref().map(ContentHash::short).unwrap_or_default();
        format!("cut-{mark}-{}", display_entry(d.quality.as_ref(), d.key.configuration.as_ref()))
    }

    /// How each part of each active cut came out.
    pub fn cut_states(&mut self) -> &[CutPartState] {
        self.finish_loading();
        &self.cut_states
    }

    /// How each part of each active cut came out, as last worked out.
    pub fn cut_results(&self) -> &[CutPartState] {
        &self.cut_states
    }

    /// Whether the holes a series wrote into its parts no longer lie where the parts are.
    pub fn cut_out_of_date(&self, id: u32) -> bool {
        self.cuts_out_of_date.contains(&id)
    }

    /// What the cuts add to the name of the part `definition` shows, such as "M6 tapped",
    /// and the number that keeps its bill row apart.
    pub(crate) fn cut_name(&self, definition: DefinitionIndex) -> Option<(&str, u32)> {
        self.cut_shapes.get(&definition).map(|s| (s.label.as_str(), s.built.variant))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Condvar;
    use std::time::Duration;

    use soliddraft_kernel_api::counting::Counting;
    use soliddraft_kernel_catallax::CatallaxKernel;
    use soliddraft_model::sketch::{P2, Sketch, solve::solve};
    use soliddraft_model::{DatumPlane, Document, ExtrudeFeature, ExtrudeOp, ProfileSource, SketchPlane};

    use super::*;

    /// A square `side` wide on the Top plane, extruded 10 as `operation`.
    fn extrude(part: &mut Document, side: f64, operation: ExtrudeOp) {
        let mut sketch = Sketch::new();
        sketch.rectangle(P2::new(0.0, 0.0), side, side).unwrap();
        solve(&mut sketch, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
        let mut add = |kind| {
            let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
            part.execute(command).unwrap().created.unwrap()
        };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: Default::default(),
        }));
    }

    #[test]
    fn copies_of_one_part_are_cut_at_the_same_time() {
        let kernel = Arc::new(Counting::new(Arc::new(CatallaxKernel::new())));
        let mut part = Document::new("Plate", kernel.clone());
        extrude(&mut part, 40.0, ExtrudeOp::Boss);
        let bytes = part.to_bytes().unwrap();
        extrude(&mut part, 6.0, ExtrudeOp::Cut);
        let cut = part.features()[2..].to_vec();
        let input = ExactInput::File { bytes, configuration: None, cuts: Arc::default() };
        let uncut = Uncut { input, part: OnceLock::new() };
        let source = KernelSource::new(kernel.clone());
        uncut.cut(&source, &[], &[]).unwrap();

        // The first cut to reach the kernel stays there until the other one does.
        let (arrived, both) = (Mutex::new(0), Condvar::new());
        kernel.hold_operations(move || {
            let mut arrived = arrived.lock().unwrap();
            *arrived += 1;
            both.notify_all();
            let wait = Duration::from_secs(30);
            let (_arrived, waited) = both.wait_timeout_while(arrived, wait, |arrived| *arrived < 2).unwrap();
            assert!(!waited.timed_out(), "one cut waits for the other to end");
        });
        std::thread::scope(|scope| {
            let one = || uncut.cut(&source, &[], &cut).map(|(_, effects)| effects);
            let cuts = [scope.spawn(one), scope.spawn(one)];
            for effects in cuts.map(|c| c.join().expect("a cut").unwrap()) {
                assert!(matches!(effects[..], [(_, Effect::Removed)]), "{} effects", effects.len());
            }
        });
    }
}
