//! Scene parts as solids: a mesh reference body made into a part file with real faces.
//!
//! The kernel fits planes, cylinders, cones, spheres and tori to the mesh and keeps flat facets
//! where none fits ([`soliddraft_kernel_api::Kernel::solid_from_mesh`]). The part imports the
//! file that gives, so it opens, saves and reopens as any imported part does, also where its
//! solid is not exact. It keeps the mesh's frame: a solid the kernel fitted square to its own
//! faces is turned back by its import. The kernel says which triangles each face replaced, and
//! the face takes the colour of most of their area. [`place`] puts the parts where the meshes
//! were.

mod place;
mod tolerance;

pub use place::{PlacedSolids, SolidPlan, SolidsWanted};
pub use tolerance::fitting_distance;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};
use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::{
    BodyAccuracy, FaceInfo, FaceRole, FittedFaces, ImportFormat, ImportPose, Kernel, MeshSolid, SceneMesh, SolidSource,
    StayedFlat,
};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{
    AppearanceTarget, Command, Document as PartDocument, FeatureKind, FeatureStatus, ImportStepFeature, feature_of_tag,
    sha256_hex,
};

use crate::mesh::DisplayMesh;
use crate::placement::Placement;
use crate::step::{drawn, import_solids};

/// A colour as display meshes pack it: sRGB, metallic and roughness.
type Style = [u8; 5];

/// One part to make of a mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidLook {
    /// The part's name.
    pub name: String,
    /// The colour of the whole part, when the mesh has one.
    pub colour: Option<Appearance>,
    /// The mesh's faces, for a mesh of several colours: how many triangles each has, in
    /// triangle order, and its colour.
    pub faces: Vec<(u32, Option<[u8; 5]>)>,
    /// Whether the mesh shows images, which a part's faces do not.
    pub textured: bool,
}

/// The parts to make of one shape. Meshes of the same shape differ in name and colour only, so
/// their faces are fitted once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidJob {
    /// The farthest a face may lie from the mesh, in millimetres. Without one it is taken from
    /// the mesh ([`fitting_distance`]).
    pub within_mm: Option<f64>,
    /// The parts.
    pub looks: Vec<SolidLook>,
}

/// What a mesh became, for the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidReport {
    /// The part's name.
    pub name: String,
    /// How many faces the part has.
    pub faces: usize,
    /// How many solids it holds.
    pub solids: usize,
    /// The fitted faces.
    pub fitted: FittedFaces,
    /// The areas that kept flat facets, largest first.
    pub stayed_flat: Vec<StayedFlat>,
    /// The mesh's triangles.
    pub triangles: usize,
    /// The largest distance found between the part and the mesh, in millimetres.
    pub distance_mm: f64,
    /// The distance the faces were fitted within, in millimetres.
    pub within_mm: f64,
    /// Whether every solid is exact, so any feature can follow.
    pub exact: bool,
    /// What else changed.
    pub notes: Vec<String>,
}

/// A part file made of a mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidPart {
    /// The `.dwprt` file.
    pub bytes: Vec<u8>,
    /// Where the part goes in the mesh's frame. Anything but the identity is a part turned in
    /// its file that opens within a tolerance: its import cannot turn it back yet.
    pub placement: Placement,
    /// What it became.
    pub report: SolidReport,
}

/// Counts of things in words: "2 planes, 1 cylinder".
fn counted(counts: &[(usize, &str, &str)]) -> String {
    let some = counts.iter().filter(|(n, ..)| *n > 0);
    some.map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many })).collect::<Vec<_>>().join(", ")
}

/// A length for people: enough digits to say something, and no more.
pub fn millimetres(mm: f64) -> String {
    if mm == 0.0 {
        return "0 mm".into();
    }
    let digits = (2 - mm.abs().log10().floor() as i32).clamp(0, 6) as usize;
    let text = format!("{mm:.digits$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text} mm")
}

impl SolidReport {
    /// What was fitted, how far it lies from the mesh, and what stayed flat with the reason, one
    /// sentence each.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let f = &self.fitted;
        let fitted = counted(&[
            (f.planes, "flat face", "flat faces"),
            (f.cylinders, "cylinder", "cylinders"),
            (f.cones, "cone", "cones"),
            (f.spheres, "sphere", "spheres"),
            (f.tori, "torus", "tori"),
        ]);
        let faces = counted(&[(self.faces, "face", "faces")]);
        if fitted.is_empty() {
            out.push(format!("Every face is flat: {faces} from {} triangles.", self.triangles));
        } else {
            out.push(format!("Fitted {fitted}. The part has {faces}."));
        }
        out.push(match self.distance_mm {
            0.0 => "It follows the mesh exactly.".into(),
            mm => format!("It lies at most {} from the mesh.", millimetres(mm)),
        });
        const SHOWN: usize = 4;
        for area in self.stayed_flat.iter().take(SHOWN) {
            let whole = area.triangles >= self.triangles;
            let what = if whole { "All of it".into() } else { counted(&[(area.triangles, "triangle", "triangles")]) };
            out.push(format!("{what} stayed flat: {}.", area.reason));
        }
        if let Some(more) = self.stayed_flat.len().checked_sub(SHOWN).filter(|n| *n > 0) {
            out.push(format!("{} stayed flat too.", counted(&[(more, "more area", "more areas")])));
        }
        if !self.exact {
            out.push(
                "It opened within a tolerance: it draws, weighs, measures, saves and reopens, but some features cannot \
                 follow."
                    .into(),
            );
        }
        out.extend(self.notes.iter().cloned());
        out
    }
}

/// Tells meshes of one shape from others, whatever their colours: the hash of their corners and
/// triangles.
pub(crate) fn shape_of(mesh: &DisplayMesh) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(mesh.indices.len() * 12);
    for index in &mesh.indices {
        bytes.extend(mesh.positions[*index as usize].iter().flat_map(|v| v.to_bits().to_le_bytes()));
    }
    sha256_hex(&bytes)
}

fn appearance(style: Style) -> Appearance {
    let [r, g, b, metallic, roughness] = style;
    let name = format!("#{r:02x}{g:02x}{b:02x}");
    let id = format!("scene-{}-{metallic:02x}{roughness:02x}", &name[1..]);
    let unit = |v: u8| f32::from(v) / 255.0;
    Appearance { metallic: unit(metallic), roughness: unit(roughness), ..Appearance::new(id, name, Srgb::new(r, g, b)) }
}

/// The parts `job` asks for, made of `mesh` on `kernel`. Refused when the mesh bounds no
/// solid, with the reason.
pub fn solids_from_mesh(
    kernel: &Arc<dyn Kernel>,
    mesh: &DisplayMesh,
    job: &SolidJob,
) -> Result<Vec<SolidPart>, String> {
    let points: Vec<[f64; 3]> = mesh.positions.iter().map(|p| p.map(f64::from)).collect();
    let triangles = mesh.indices.as_chunks::<3>().0;
    let within_mm = job.within_mm.unwrap_or_else(|| fitting_distance(mesh));
    let solid = kernel
        .solid_from_mesh(&SceneMesh { points: &points, triangles, tolerance_mm: within_mm })
        .map_err(crate::step::said)?;
    let mut made: Option<Built> = None;
    let mut parts = Vec::with_capacity(job.looks.len());
    for look in &job.looks {
        // The shape is built once; each part is then a document of its own.
        let built = match &mut made {
            Some(built) => built,
            None => made.insert(build(kernel, &look.name, &solid)?),
        };
        let (whole, placement) = (built.whole, built.placement);
        let mut doc = built.doc.fork();
        doc.new_identity();
        doc.set_name(look.name.clone());
        let mut notes = Vec::new();
        if !whole {
            let built = doc.features().iter().filter(|f| matches!(doc.status(f.id), Some(FeatureStatus::Ok))).count();
            notes.push(format!("Some of its solids could not be built; it has {built}."));
        }
        if !drawn(&doc) {
            notes.push("Some of its faces could not be drawn.".into());
        }
        paint(&mut doc, look, mesh, &solid.files, &mut notes)?;
        if !nameable(&doc) {
            notes.push("A sketch, a hole or a fillet cannot use its faces yet.".into());
        }
        if look.textured {
            notes.push("Its images stay with the mesh; the part shows their average colour.".into());
        }
        let bodies = doc.live_bodies();
        let faces = bodies.iter().map(|(_, b)| kernel.topology(*b).map_or(0, |t| t.faces.len())).sum();
        let mut stayed_flat = solid.flat.clone();
        stayed_flat.sort_by_key(|area| std::cmp::Reverse(area.triangles));
        let report = SolidReport {
            name: look.name.clone(),
            faces,
            solids: bodies.len(),
            fitted: solid.fitted,
            stayed_flat,
            triangles: triangles.len(),
            distance_mm: solid.deviation_mm,
            within_mm,
            exact: bodies.iter().all(|(_, b)| matches!(kernel.body_accuracy(*b), Ok(BodyAccuracy::Exact))),
            notes,
        };
        let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
        parts.push(SolidPart { bytes, placement, report });
    }
    Ok(parts)
}

/// The part of one shape, before it takes a name and colours.
struct Built {
    doc: PartDocument,
    /// Whether every solid was built.
    whole: bool,
    placement: Placement,
}

/// Imports the files of `solid` as a part in the mesh's frame.
fn build(kernel: &Arc<dyn Kernel>, name: &str, solid: &MeshSolid) -> Result<Built, String> {
    let import = |pose: Option<&ImportPose>| {
        let feature = |file: &SolidSource| {
            let extension = if file.format == ImportFormat::Mesh { "obj" } else { "step" };
            let new = ImportStepFeature::new(format!("{name}.{extension}"), file.bytes.clone());
            ImportStepFeature { format: file.format, pose: pose.cloned(), ..new }
        };
        import_solids(kernel, name, &solid.files.iter().map(feature).collect::<Vec<_>>())
    };
    if let Some(pose) = &solid.pose {
        if let Ok((doc, true)) = import(Some(pose)) {
            return Ok(Built { doc, whole: true, placement: Placement::IDENTITY });
        }
        // The import of a solid that opens within a tolerance cannot turn it yet. The part
        // keeps the frame of its file, and what places it takes the turn.
        let (doc, whole) = import(None)?;
        let turn = DQuat::from_array(solid.rotation).normalize();
        let placement = Placement::new(turn, DVec3::from_array(solid.translation_mm));
        return Ok(Built { doc, whole, placement });
    }
    let (doc, whole) = import(None)?;
    Ok(Built { doc, whole, placement: Placement::IDENTITY })
}

/// Whether the part has a lasting name for its faces, which a feature or a colour needs.
fn nameable(doc: &PartDocument) -> bool {
    doc.live_bodies().iter().all(|(_, body)| {
        let topology = doc.kernel().topology(*body);
        topology.is_ok_and(|t| t.faces.first().is_none_or(|face| doc.face_pieces_ref(face.id).is_ok()))
    })
}

/// The name the file of its import gives a face, if it has one.
fn key_in_file(face: &FaceInfo) -> Option<&str> {
    face.origins.iter().find_map(|origin| match &origin.role {
        FaceRole::Imported { key } => Some(key.as_str()),
        _ => None,
    })
}

/// A part made of a solid a scene holds as STEP.
#[derive(Clone, Debug, PartialEq)]
pub struct StepSolid {
    /// The `.dwprt` file.
    pub bytes: Vec<u8>,
    /// Whether all of the solid was built.
    pub whole: bool,
    /// How many faces could not take their colour.
    pub unpainted: usize,
}

/// A part file of a solid a scene holds as STEP, with its colour and the colours of some of its
/// faces, each by the face's name in the file.
pub fn solid_from_step(
    kernel: &Arc<dyn Kernel>,
    name: &str,
    step: Vec<u8>,
    colour: Option<Appearance>,
    faces: &BTreeMap<String, Appearance>,
) -> Result<StepSolid, String> {
    let file = ImportStepFeature::new(format!("{name}.step"), step);
    let (mut doc, whole) = import_solids(kernel, name, &[file])?;
    let set = |target, appearance: &Appearance| Command::SetAppearance {
        target,
        appearance: Some(appearance.clone()),
        scope: ConfigScope::All,
    };
    let mut commands: Vec<Command> = colour.iter().map(|a| set(AppearanceTarget::Part, a)).collect();
    let mut unpainted: BTreeSet<&str> = faces.keys().map(String::as_str).collect();
    if !faces.is_empty() {
        for (_, body) in doc.live_bodies() {
            for face in &kernel.topology(body).map_err(|e| e.to_string())?.faces {
                let key = key_in_file(face).map(whole_face).unwrap_or_default();
                if let (Some(a), Ok(face)) = (faces.get(key), doc.face_ref(face.id)) {
                    commands.push(set(AppearanceTarget::Face { face }, a));
                    unpainted.remove(key);
                }
            }
        }
    }
    if !commands.is_empty() {
        doc.execute(Command::Batch { label: "Colours".into(), commands }).map_err(|e| e.to_string())?;
    }
    let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
    Ok(StepSolid { bytes, whole, unpainted: unpainted.len() })
}

/// The colour that covers most of the area a face replaced, and whether another covers the rest.
type Vote = (Option<Style>, bool);

/// The vote on each face of the solid, by the hash of its file and its name there.
fn votes<'a>(look: &SolidLook, mesh: &DisplayMesh, files: &'a [SolidSource]) -> HashMap<(String, &'a str), Vote> {
    // The mesh face of a triangle, by the first triangle of the next one.
    let ends: Vec<u32> = look
        .faces
        .iter()
        .scan(0, |end, (count, _)| {
            *end += count;
            Some(*end)
        })
        .collect();
    let style_of = |t: u32| look.faces.get(ends.partition_point(|end| *end <= t)).and_then(|(_, style)| *style);
    let area = |t: u32| {
        let [a, b, c] = triangle(mesh, t);
        (b - a).cross(c - a).length() / 2.0
    };
    let mut out = HashMap::new();
    for file in files {
        let sha256 = sha256_hex(&file.bytes);
        for face in &file.faces {
            let mut areas: BTreeMap<Option<Style>, f64> = BTreeMap::new();
            for t in &face.triangles {
                *areas.entry(style_of(*t)).or_default() += area(*t);
            }
            areas.retain(|_, area| *area > 0.0);
            let Some((style, _)) = areas.iter().max_by(|a, b| a.1.total_cmp(b.1)) else { continue };
            out.insert((sha256.clone(), face.key.as_str()), (*style, areas.len() > 1));
        }
    }
    out
}

/// The number of a file's face in `key`. A face the import reads as several keeps its number on
/// the first, and the others count on from it: `#17`, then `#17/2`.
fn whole_face(key: &str) -> &str {
    match key.rsplit_once('/') {
        Some((face, piece)) if piece.parse::<u32>().is_ok() => face,
        _ => key,
    }
}

/// Gives the part its colours: the look's own, or each face the colour that covers most of the
/// triangles it replaced.
fn paint(
    doc: &mut PartDocument,
    look: &SolidLook,
    mesh: &DisplayMesh,
    files: &[SolidSource],
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let set = |target: AppearanceTarget, appearance: Appearance| Command::SetAppearance {
        target,
        appearance: Some(appearance),
        scope: ConfigScope::All,
    };
    let mut styles: Vec<Option<Style>> = look.faces.iter().map(|(_, style)| *style).collect();
    styles.sort_unstable();
    styles.dedup();
    let mut commands = Vec::new();
    match styles.as_slice() {
        [] | [None] => commands.extend(look.colour.clone().map(|a| set(AppearanceTarget::Part, a))),
        [Some(style)] => commands.push(set(AppearanceTarget::Part, look.colour.clone().unwrap_or(appearance(*style)))),
        _ => {
            let votes = votes(look, mesh, files);
            // The file a face came from, through the feature that imported it.
            let imports: HashMap<_, _> = doc
                .features()
                .iter()
                .filter_map(|f| match &f.kind {
                    FeatureKind::ImportStep(import) => Some((f.id, import.sha256.clone())),
                    _ => None,
                })
                .collect();
            let (mut faces, mut mixed, mut lost) = (0usize, 0usize, 0usize);
            for (_, body) in doc.live_bodies() {
                for face in &doc.kernel().topology(body).map_err(|e| e.to_string())?.faces {
                    faces += 1;
                    let feature = face.origins.first().and_then(|origin| feature_of_tag(origin.tag.as_str()));
                    let file = feature.and_then(|id| imports.get(&id)).cloned();
                    let vote = file.zip(key_in_file(face)).and_then(|(file, key)| votes.get(&(file, whole_face(key))));
                    let Some((style, crossed)) = vote else {
                        lost += 1;
                        continue;
                    };
                    mixed += usize::from(*crossed);
                    let Some(style) = style else { continue };
                    match doc.face_ref(face.id) {
                        Ok(face) => commands.push(set(AppearanceTarget::Face { face }, appearance(*style))),
                        Err(_) => lost += 1,
                    }
                }
            }
            if mixed > 0 {
                notes.push(match mixed {
                    1 => {
                        "The mesh has more than one colour on 1 face, which took the one that covers most of it.".into()
                    }
                    n => format!(
                        "The mesh has more than one colour on {n} faces, which took the one that covers most of each."
                    ),
                });
            }
            if lost > 0 && lost == faces {
                notes.push("The colours of its faces could not be carried over; the part has one colour.".into());
            } else if lost > 0 {
                notes.push(format!("{} could not take the mesh's colour.", counted(&[(lost, "face", "faces")])));
            }
        }
    }
    if !commands.is_empty() {
        doc.execute(Command::Batch { label: "Colours".into(), commands }).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn triangle(mesh: &DisplayMesh, t: u32) -> [DVec3; 3] {
    let corner = |k: usize| DVec3::from_array(mesh.positions[mesh.indices[t as usize * 3 + k] as usize].map(f64::from));
    [corner(0), corner(1), corner(2)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_what_was_fitted_and_what_stayed_flat() {
        let mut report = SolidReport {
            name: "knob".into(),
            faces: 40,
            solids: 1,
            fitted: FittedFaces { planes: 2, cylinders: 1, ..Default::default() },
            stayed_flat: vec![StayedFlat { reason: "its edge is too long".into(), triangles: 37 }],
            triangles: 500,
            distance_mm: 0.012_345,
            within_mm: 0.05,
            exact: true,
            notes: Vec::new(),
        };
        assert_eq!(
            report.lines(),
            [
                "Fitted 2 flat faces, 1 cylinder. The part has 40 faces.",
                "It lies at most 0.0123 mm from the mesh.",
                "37 triangles stayed flat: its edge is too long.",
            ]
        );
        report.fitted = FittedFaces::default();
        report.distance_mm = 0.0;
        report.stayed_flat = vec![StayedFlat { reason: "nothing fits".into(), triangles: 500 }];
        assert_eq!(
            report.lines(),
            [
                "Every face is flat: 40 faces from 500 triangles.",
                "It follows the mesh exactly.",
                "All of it stayed flat: nothing fits.",
            ]
        );
    }
}
