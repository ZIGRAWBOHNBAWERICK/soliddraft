//! What each part receives from the assembly's cuts, and the definitions that show it.
//!
//! [`AssemblyDocument::sync_cuts`] runs after every change to the truth and once loading
//! ends. A hole series gives a Hole to each part its screw bears on ([`super::entry`]); a
//! plain cut gives a sketch and a Cut-Extrude to each part it names. An occurrence that
//! gets features moves to a derived definition keyed by them. What a feature removes is
//! measured as it is added: one that removes nothing is left out, and a part that loses
//! nothing keeps its own definition.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use glam::DVec3;
use serde::{Deserialize, Serialize};
use soliddraft_document::{ContentHash, DocKind};
use soliddraft_kernel_api::{Plane, Vec3};
use soliddraft_model::hole_wizard::{HoleEndCondition, HoleStandard, HoleType, HoleWizardSpec};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, ContextFace, Document as PartDocument, EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, FaceRef,
    Feature, FeatureId, FeatureKind, FeatureStatus, HoleFeature, ProfileSource, SketchFeature, SketchPlane,
};
use soliddraft_tessellation::{DisplayMesh, Level};

use super::entry::{HEAD_RADIUS, Line, enter, holding, named, onto, round, screw_entry, vector};
use super::{AssemblyCut, CutKind, CutProfile, CutStart, DEFAULT_CLASS, LastHole};
use crate::document::{AssemblyDocument, EditError};
use crate::file::display_entry;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::OccurrencePath;
use crate::placement::Placement;
use crate::store::{DefinitionIndex, LoadState};

/// The first feature id a cut uses in a part, far above any the part makes itself.
const FIRST_FEATURE: u32 = 0x4000_0000;

/// The id of a feature of cut `cut`, made `depth` sub-assemblies down, on a part's body
/// number `body`. A cut's faces keep their names whatever else the part, the assembly or
/// an assembly above it gains.
fn feature_id(depth: usize, cut: u32, body: u32, k: u32) -> FeatureId {
    let depth = u32::try_from(depth.min(15)).expect("small");
    FeatureId(FIRST_FEATURE | depth << 26 | cut << 6 | body << 1 | k)
}

/// The most bodies of a part one cut can reach, and the highest id a cut can have: what
/// [`feature_id`] has room for.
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

impl Built {
    fn effect(&self, id: FeatureId) -> Option<&Effect> {
        self.effects.iter().find(|(f, _)| *f == id).map(|(_, e)| e)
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
    role: CutRole,
    label: String,
}

/// What a part gets.
#[derive(Default)]
struct Given {
    features: Vec<Feature>,
    gifts: Vec<Gift>,
}

/// One part a hole series reaches: where the line enters it and the hole there.
pub(crate) struct Entered {
    pub path: OccurrencePath,
    pub row: OccurrenceIndex,
    pub role: CutRole,
    pub feature: Feature,
}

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

fn feature(depth: usize, cut: &AssemblyCut, k: u32, name: String, kind: FeatureKind) -> Feature {
    let id = feature_id(depth, cut.id, 0, k);
    Feature { body: 0, id, name, kind, suppressed: false, via_assistant: false }
}

/// The hole a part gets on `face` where the series' line enters it.
fn hole(depth_at: usize, cut: &AssemblyCut, role: CutRole, face: FaceRef, line: &Line) -> Feature {
    let CutKind::HoleSeries { size, fit, class, depth, .. } = &cut.kind else { unreachable!("a hole series") };
    let tapped = role == CutRole::Tapped;
    let mut spec =
        HoleWizardSpec::new(HoleStandard::Iso, if tapped { HoleType::StraightTap } else { HoleType::Simple });
    spec.size.clone_from(size);
    spec.fit = *fit;
    // Only the last part's hole can stop short.
    if let Some(depth) = depth.filter(|_| tapped) {
        spec.end_condition = HoleEndCondition::Blind { depth };
    }
    let values = spec.resolve_defaults();
    let thread = tapped.then(|| spec.size_row().hole_thread(None)).flatten().map(|mut thread| {
        thread.class = class.clone().unwrap_or_else(|| DEFAULT_CLASS.into());
        thread
    });
    // The face's sketch frame: a hole's points are the line's in it, whatever its depth.
    let frame = soliddraft_model::plane_on_face(vector(-line.along), Vec3::ZERO);
    let along = |axis: Vec3| (line.origin.dot(DVec3::new(axis.x, axis.y, axis.z)) * 1e9).round() / 1e9 + 0.0;
    let hole = HoleFeature {
        face,
        points: vec![P2::new(along(frame.x_dir), along(frame.y_dir()))],
        diameter: values.diameter,
        depth: spec.legacy_depth(),
        tip: values.tip,
        head: None,
        thread,
        sketch: None,
        wizard: Some(spec),
        stages: Vec::new(),
    };
    feature(depth_at, cut, 0, cut.name.clone(), FeatureKind::Hole(hole))
}

/// The sketch and the Cut-Extrude a plain cut adds to a part.
fn extrusion(
    depth_at: usize,
    cut: &AssemblyCut,
    line: &Line,
    context: (&str, &str, &str, &str),
) -> Result<Vec<Feature>, String> {
    let CutKind::Cut { profile, depth } = cut.kind else { unreachable!("a plain cut") };
    let (assembly, assembly_name, own, start) = context;
    let plane = Plane { origin: vector(line.origin), normal: vector(-line.along), x_dir: vector(line.across) };
    let face = ContextFace::new((assembly, assembly_name), own, (cut.start.path.to_string(), start), ("", ""), plane);
    let mut sketch = Sketch::new();
    match profile {
        CutProfile::Circle { diameter } => sketch.circle_at(P2::ZERO, diameter),
        CutProfile::Rectangle { width, height } => sketch.rectangle(P2::ZERO, width, height),
    }
    .map_err(|e| e.to_string())?;
    solve(&mut sketch, None, false);
    let plane = SketchPlane::Context { context: face, offset: 0.0 };
    let kind = FeatureKind::Sketch(SketchFeature { plane, sketch });
    let drawn = feature(depth_at, cut, 0, format!("{} sketch", cut.name), kind);
    let extrude = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: drawn.id },
        operation: ExtrudeOp::Cut,
        end: depth.map_or(EndCondition::ThroughAll, |depth| EndCondition::Blind { depth }),
        // The plane faces out of the start face, so the cut goes against it.
        reverse: true,
        options: ExtrudeOptions::default(),
    };
    let cut_out = feature(depth_at, cut, 1, cut.name.clone(), FeatureKind::Extrude(extrude));
    Ok(vec![drawn, cut_out])
}

/// The volume of a part's body `key`; nothing once a cut has taken the whole body.
fn volume(part: &PartDocument, key: u32) -> Result<f64, String> {
    let Some((_, body)) = part.live_bodies().into_iter().find(|(k, _)| *k == key) else { return Ok(0.0) };
    part.kernel().mass_properties(body).map(|m| m.volume).map_err(|e| e.to_string())
}

/// Adds one feature to one body and keeps it only when it takes material away.
fn take(part: &mut PartDocument, feature: Feature) -> Effect {
    let (id, body) = (feature.id, feature.body);
    let before = match volume(part, body) {
        Ok(v) => v,
        Err(why) => return Effect::Failed(why),
    };
    let position = part.active_count();
    if let Err(e) = part.execute(Command::InsertFeature { feature, position }) {
        return Effect::Failed(e.to_string());
    }
    let effect = match part.status(id) {
        // Less than a part in ten to the eleventh is the measure's own noise.
        Some(FeatureStatus::Ok) => match volume(part, body) {
            Ok(after) if before - after > before * 1e-11 => Effect::Removed,
            Ok(_) => Effect::Nothing,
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

/// Adds a cut's features to a part built in memory. A hole goes to the body that has its
/// face; a cut to every body it takes something from. Returns what each feature but a
/// sketch did.
pub(crate) fn apply_features(part: &mut PartDocument, features: &[Feature]) -> Vec<(FeatureId, Effect)> {
    let mut effects = Vec::new();
    for feature in features {
        let bodies: Vec<u32> = match &feature.kind {
            FeatureKind::Hole(hole) => part
                .live_bodies()
                .iter()
                .filter(|(_, b)| part.resolve_face(&hole.face, *b).is_ok())
                .map(|b| b.0)
                .collect(),
            FeatureKind::Extrude(_) => part.live_bodies().iter().map(|(key, _)| *key).collect(),
            // A cut's sketch, which every body's extrusion shares.
            _ => {
                let position = part.active_count();
                let _ = part.execute(Command::InsertFeature { feature: feature.clone(), position });
                continue;
            }
        };
        let mut effect = Effect::Nothing;
        if bodies.len() > BODIES {
            effect = Effect::Failed("it has too many bodies to cut".into());
        }
        for (n, body) in bodies.iter().take(BODIES).enumerate() {
            let mut one = feature.clone();
            one.body = *body;
            one.id = FeatureId(feature.id.0 | u32::try_from(n).expect("small") << 1);
            match take(part, one) {
                Effect::Removed if effect == Effect::Nothing => effect = Effect::Removed,
                Effect::Failed(why) => effect = Effect::Failed(why),
                _ => {}
            }
        }
        effects.push((feature.id, effect));
    }
    effects
}

/// A number for the solid a part's bodies make: two parts of one file cut to the same
/// shape get the same one, however their cuts were placed.
fn shape_number(part: &PartDocument) -> Result<u32, String> {
    let mut bodies = Vec::new();
    for (_, body) in part.live_bodies() {
        let m = part.kernel().mass_properties(body).map_err(|e| e.to_string())?;
        let near = |v: f64, to: f64| (v / to).round() as i64;
        // Volume and area to nine figures of themselves, lengths to a tenth of a micron.
        let size = m.volume.abs().cbrt().max(1.0);
        let at = [m.centroid.x, m.centroid.y, m.centroid.z].map(|v| near(v, 1e-4));
        let spread = m.inertia.map(|i| i.map(|row| row.map(|v| near(v, size.powi(5) * 1e-8))));
        bodies.push(format!(
            "{} {} {at:?} {spread:?}",
            near(m.volume, size.powi(3) * 1e-9),
            near(m.area, size.powi(2) * 1e-8)
        ));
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

    /// The row of a part occurrence a cut can reach, `Err` with why not, `None` when it is
    /// suppressed here.
    fn cut_row(&self, path: &OccurrencePath) -> Option<Result<OccurrenceIndex, String>> {
        let table = self.table();
        let Some(row) = table.find(path) else { return Some(Err("it is no longer in the assembly".into())) };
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
    fn base_of(&self, row: OccurrenceIndex) -> DefinitionIndex {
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

    /// `start` as its part is now: on the face it names, wherever that face has moved.
    fn seated(&self, start: &CutStart) -> Result<CutStart, String> {
        let gone = "the part the cut starts on is not in this configuration";
        let row = self.cut_row(&start.path).unwrap_or_else(|| Err(gone.into()))?;
        let Some(face) = &start.face else { return Ok(start.clone()) };
        let [point, out] = [start.point, start.normal].map(DVec3::from_array);
        let mesh = self.base_mesh(row)?;
        let face = named(mesh, face, out).ok_or("the face the cut starts on is no longer on its part")?;
        Ok(CutStart { point: onto(mesh, face, point, out).to_array(), ..start.clone() })
    }

    /// The holes a series gives, in the order its line enters the parts, and the parts it
    /// cannot give one to.
    pub(crate) fn series_holes(
        &self,
        depth_at: usize,
        cut: &AssemblyCut,
        worlds: &[Placement],
    ) -> (Vec<Entered>, Vec<(OccurrencePath, String)>) {
        let CutKind::HoleSeries { size, last, .. } = &cut.kind else { return Default::default() };
        let mut screw = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
        screw.size.clone_from(size);
        let head = screw.size_row().nominal_mm * HEAD_RADIUS;
        let mut problems = Vec::new();
        let start = match self.seated(&cut.start) {
            Ok(start) => start,
            Err(why) => return (Vec::new(), cut.parts.iter().map(|p| (p.clone(), why.clone())).collect()),
        };
        let from = worlds[self.table().find(&start.path).expect("seated").0 as usize];
        let mut entered = Vec::new();
        for path in &cut.parts {
            let row = match self.cut_row(path) {
                Some(Ok(row)) => row,
                Some(Err(why)) => {
                    problems.push((path.clone(), why));
                    continue;
                }
                None => continue,
            };
            let line = Line::new(&start, from, worlds[row.0 as usize]);
            let found = self.base_mesh(row).and_then(|mesh| {
                let (t, face) = screw_entry(mesh, &line, head)?;
                let face: FaceRef = serde_json::from_str(&mesh.faces[face].name)
                    .map_err(|_| "its face there has no saved name a hole can start on".to_owned())?;
                Ok((t, face))
            });
            match found {
                Ok((t, face)) => entered.push((t, path.clone(), row, face, line)),
                Err(why) => problems.push((path.clone(), why)),
            }
        }
        entered.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let count = entered.len();
        let holes = entered
            .into_iter()
            .enumerate()
            .map(|(i, (_, path, row, face, line))| {
                // Clearance in every part the screw passes, the thread in the one it ends in.
                let ends = i + 1 == count && count > 1 && *last == LastHole::Tapped;
                let role = if ends { CutRole::Tapped } else { CutRole::Clearance };
                Entered { path, row, role, feature: hole(depth_at, cut, role, face, &line) }
            })
            .collect();
        (holes, problems)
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

    /// The parts a cut starting at `start` would reach, in tree order for a plain cut and
    /// in the order the line enters them for a hole series.
    pub fn parts_reached(&mut self, start: &CutStart, kind: &CutKind) -> Vec<OccurrencePath> {
        self.finish_loading();
        let parts: Vec<OccurrencePath> = self
            .placed_occurrences()
            .into_iter()
            .filter(|o| o.is_active_leaf() && o.kind == DocKind::Part && !o.is_hidden())
            .map(|o| o.path)
            .collect();
        let probe = AssemblyCut {
            id: 0,
            name: "probe".into(),
            start: start.clone(),
            kind: kind.clone(),
            parts,
            suppressed: false,
            written: None,
        };
        let worlds = self.design_worlds();
        match *kind {
            CutKind::HoleSeries { .. } => self.series_holes(0, &probe, &worlds).0.into_iter().map(|e| e.path).collect(),
            CutKind::Cut { profile, depth } => {
                let Some(Ok(from)) = self.cut_row(&start.path) else { return Vec::new() };
                let from = worlds[from.0 as usize];
                probe
                    .parts
                    .into_iter()
                    .filter(|path| {
                        let Some(Ok(row)) = self.cut_row(path) else { return false };
                        let line = Line::new(start, from, worlds[row.0 as usize]);
                        self.base_mesh(row).is_ok_and(|mesh| reaches(mesh, &line, profile, depth))
                    })
                    .collect()
            }
        }
    }

    /// The active cuts, those of the sub-assemblies placed included, with their paths from
    /// this assembly and how many sub-assemblies down they were made. The deeper come
    /// first, as they were there before this assembly's.
    fn scoped_cuts(&self) -> Vec<(usize, AssemblyCut)> {
        let table = self.table();
        let mut out = Vec::new();
        for row in (1..table.len()).rev().map(|i| OccurrenceIndex(u32::try_from(i).expect("rows fit"))) {
            let flags = table.flags(row);
            if flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED) || !flags.has(Flags::ASSEMBLY) {
                continue;
            }
            let Some(sub) = &self.store().get(table.definition(row)).assembly else { continue };
            let under = table.path(row);
            let from_here = |p: &OccurrencePath| OccurrencePath([under.steps(), p.steps()].concat());
            for cut in sub.cuts.iter().filter(|c| !c.suppressed && c.written.is_none()) {
                let mut cut = cut.clone();
                cut.start.path = from_here(&cut.start.path);
                cut.parts = cut.parts.iter().map(from_here).collect();
                out.push((under.steps().len(), cut));
            }
        }
        out.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
        out.extend(self.assembly.cuts.iter().filter(|c| !c.suppressed).map(|c| (0, c.clone())));
        out
    }

    /// What every active cut gives every part, and how each of this assembly's came out.
    fn plan(&self) -> (HashMap<OccurrenceIndex, Given>, Vec<CutPartState>, HashSet<u32>) {
        let worlds = self.design_worlds();
        let mut given: HashMap<OccurrenceIndex, Given> = HashMap::new();
        let mut states = Vec::new();
        let mut stale = HashSet::new();
        let label =
            |path: &OccurrencePath| self.table().find(path).map_or_else(|| path.to_string(), |row| self.label(row));
        for (depth_at, cut) in self.scoped_cuts() {
            let (cut, own) = (&cut, depth_at == 0);
            let mut state = |path: &OccurrencePath, role: Option<CutRole>, problem: Option<String>| {
                if own {
                    states.push(CutPartState { cut: cut.id, path: path.clone(), label: label(path), role, problem });
                }
            };
            match &cut.kind {
                CutKind::HoleSeries { size, .. } => {
                    let (holes, problems) = self.series_holes(depth_at, cut, &worlds);
                    for (path, why) in problems {
                        state(&path, None, Some(why));
                    }
                    if let Some(written) = &cut.written {
                        let now: BTreeMap<_, _> =
                            holes.iter().map(|e| (&e.path, super::parts::mark(&e.feature))).collect();
                        let then: BTreeMap<_, _> = written.iter().map(|w| (&w.path, w.made.clone())).collect();
                        if now != then {
                            stale.insert(cut.id);
                        }
                    }
                    for e in holes {
                        state(&e.path, Some(e.role), None);
                        if cut.written.is_none() {
                            let part = given.entry(e.row).or_default();
                            let what = if e.role == CutRole::Tapped { "tapped" } else { "clearance" };
                            let label = format!("{size} {what}");
                            let gift = Gift { feature: e.feature.id, cut: cut.id, own, role: e.role, label };
                            part.gifts.push(gift);
                            part.features.push(e.feature);
                        }
                    }
                }
                CutKind::Cut { .. } => {
                    let seated = match self.seated(&cut.start) {
                        Ok(seated) => seated,
                        Err(why) => {
                            for path in &cut.parts {
                                state(path, None, Some(why.clone()));
                            }
                            continue;
                        }
                    };
                    let from = worlds[self.table().find(&seated.path).expect("seated").0 as usize];
                    let start = label(&seated.path);
                    for path in &cut.parts {
                        let made = match self.cut_row(path) {
                            None => continue,
                            Some(Err(why)) => Err(why),
                            Some(Ok(row)) => {
                                let line = Line::new(&seated, from, worlds[row.0 as usize]);
                                let id = self.id().to_string();
                                let at = path.to_string();
                                let context = (id.as_str(), self.assembly.name.as_str(), at.as_str(), start.as_str());
                                extrusion(depth_at, cut, &line, context).map(|features| (row, features))
                            }
                        };
                        match made {
                            Ok((row, features)) => {
                                state(path, Some(CutRole::Cut), None);
                                let part = given.entry(row).or_default();
                                let feature = features.last().expect("the extrusion").id;
                                let label = "cut".into();
                                part.gifts.push(Gift { feature, cut: cut.id, own, role: CutRole::Cut, label });
                                part.features.extend(features);
                            }
                            Err(why) => state(path, None, Some(why)),
                        }
                    }
                }
            }
        }
        (given, states, stale)
    }

    /// Shows every part as the active cuts leave it. Cheap when nothing changed: a part's
    /// definition is made once for the features it gets. Does nothing while the assembly
    /// is still loading; it runs again when loading ends.
    pub(crate) fn sync_cuts(&mut self) {
        let cut_below = self.store().iter().any(|(_, d)| d.assembly.as_ref().is_some_and(|a| !a.cuts.is_empty()));
        if (self.assembly.cuts.is_empty() && self.cut_shapes.is_empty() && !cut_below) || self.is_loading() {
            return;
        }
        let (mut given, mut states, stale) = self.plan();
        let rows: Vec<OccurrenceIndex> = (1..self.table().len())
            .map(|i| OccurrenceIndex(u32::try_from(i).expect("rows fit")))
            .filter(|&r| {
                let flags = self.table().flags(r);
                !flags.has(Flags::REMOVED) && !flags.has(Flags::ASSEMBLY)
            })
            .collect();
        let mut changed = false;
        let mut used = HashSet::new();
        for row in rows {
            let base = self.base_of(row);
            let want = match given.remove(&row) {
                None => base,
                Some(part) => self.cut_part(base, self.table().path(row), part, &mut states),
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
        if changed {
            self.table.refresh_bounds(&self.store);
            self.drop_bvh();
            self.changes.structure = true;
        }
    }

    /// The definition the part at `path` shows with what it is given, noting in `states`
    /// what could not be done.
    fn cut_part(
        &mut self,
        base: DefinitionIndex,
        path: OccurrencePath,
        given: Given,
        states: &mut [CutPartState],
    ) -> DefinitionIndex {
        let mut refuse = |gift: &Gift, why: String| {
            let mine = |s: &&mut CutPartState| gift.own && s.cut == gift.cut && s.path == path;
            for state in states.iter_mut().filter(mine) {
                state.role = None;
                state.problem = Some(why.clone());
            }
        };
        let made = match self.cut_definition(base, given.features) {
            Ok(made) => made,
            Err(why) => {
                given.gifts.iter().for_each(|g| refuse(g, why.clone()));
                return base;
            }
        };
        let shape = &self.cut_shapes[&made];
        let mut labels = Vec::new();
        for gift in &given.gifts {
            match (shape.built.effect(gift.feature), gift.role) {
                (Some(Effect::Removed), _) => labels.push(gift.label.clone()),
                (Some(Effect::Failed(why)), _) => refuse(gift, why.clone()),
                // A screw passes a hole already wide enough for it, but cannot be held
                // by one.
                (_, CutRole::Clearance) => {}
                (_, CutRole::Tapped) => {
                    refuse(gift, "it already has a wider hole there, so it cannot be tapped".into());
                }
                (_, CutRole::Cut) => refuse(gift, "the cut takes nothing from it".into()),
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

    /// The definition of `base` with `features` added, built on first use.
    fn cut_definition(&mut self, base: DefinitionIndex, features: Vec<Feature>) -> Result<DefinitionIndex, String> {
        let mark = ContentHash::of_bytes(&serde_json::to_vec(&features).map_err(|e| e.to_string())?);
        let d = self.store().get(base);
        let (mut key, kind, name, quality) = (d.key.clone(), d.kind, d.label.clone(), d.quality);
        key.cut = Some(mark.clone());
        if let Some(found) = self.store().find(&key)
            && self.store().get(found).mesh.is_some()
            && self.cut_shapes.contains_key(&found)
        {
            return Ok(found);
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
        let (mesh, built) = match self.cut_meshes.get(&key).cloned().or_else(|| self.saved_cut(made)) {
            Some(kept) => kept,
            None => {
                let built = self.build_cut(made)?;
                self.store.get_mut(made).state = LoadState::ExactReady;
                built
            }
        };
        self.cut_shapes.get_mut(&made).expect("just inserted").built = built;
        let state = self.store.get(made).state;
        self.store.set_mesh(made, mesh, None);
        if state == LoadState::ExactReady {
            self.store.get_mut(made).state = state;
        }
        self.changes.meshes.push(made);
        Ok(made)
    }

    /// Builds a derived definition's part, pictures it and notes what each cut did.
    fn build_cut(&mut self, made: DefinitionIndex) -> Result<(Arc<DisplayMesh>, Built), String> {
        let source = self.options.display.clone();
        let source = source.as_deref().and_then(|d| d.kernel_source()).ok_or("cuts cannot be shown in this view")?;
        let shape = &self.cut_shapes[&made];
        let (base, features) = (shape.base, shape.features.clone());
        // The part on its own, then the features one by one, to measure what each takes.
        let crate::document::ExactInput::File { bytes, configuration, .. } = self.uncut_input(base)? else {
            return Err("the part's file is needed to cut it".into());
        };
        let mut part = source.exact(&bytes, configuration.as_ref())?;
        let effects = apply_features(&mut part, &features);
        let quality = self.store.get(made).quality.unwrap_or(part.settings().viewport);
        let mut data = part
            .display_data(&quality, &[Level::Standard])
            .ok_or("the cut leaves nothing of the part")?
            .map_err(|e| e.to_string())?;
        let mesh = data.pop().ok_or("no picture of the cut part could be made")?.mesh;
        let removed = effects.iter().any(|(_, e)| *e == Effect::Removed);
        let variant = if removed { shape_number(&part)? } else { 0 };
        self.keep_exact(made, Arc::new(std::sync::Mutex::new(part)), source);
        Ok((Arc::new(mesh), Built { effects, variant }))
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
