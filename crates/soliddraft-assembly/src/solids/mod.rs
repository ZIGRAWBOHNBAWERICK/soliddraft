//! Scene parts as solids: a mesh reference body made into a part file with real faces.
//!
//! The kernel fits planes, cylinders, cones, spheres and tori to the mesh and keeps flat facets
//! where none fits ([`soliddraft_kernel_api::Kernel::solid_from_mesh`]). The part imports the
//! file that gives, so it opens, saves and reopens as any imported part does, also where its
//! solid is not exact. Colours follow by place: a face takes the colour of the triangles it
//! replaced. [`place`] puts the parts where the meshes were.

mod nearest;
mod place;
mod tolerance;

pub use place::{PlacedSolids, SolidPlan, SolidsWanted};
pub use tolerance::fitting_distance;

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};
use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::{BodyAccuracy, FaceRole, FittedFaces, ImportFormat, Kernel, SceneMesh, StayedFlat};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{
    AppearanceTarget, Command, Document as PartDocument, FaceRef, FeatureStatus, ImportStepFeature, sha256_hex,
};
use soliddraft_tessellation::Level;

use crate::mesh::DisplayMesh;
use crate::placement::Placement;
use crate::step::{drawn, import_solids};
use nearest::Nearest;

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
    /// Where the part goes in the mesh's frame. A part turned in its file is made square to its
    /// own faces, so its planes lie along them.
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
    let [x, y, z] = solid.translation_mm;
    let turn = DQuat::from_array(solid.rotation).normalize();
    let placement = Placement::new(turn, DVec3::new(x, y, z));
    let mut made: Option<(PartDocument, bool)> = None;
    let mut near: Option<Nearest> = None;
    let mut parts = Vec::with_capacity(job.looks.len());
    for look in &job.looks {
        // The shape is built once; each part is then a document of its own.
        let (base, whole) = match &made {
            Some((doc, whole)) => (doc.fork(), *whole),
            None => {
                let files: Vec<ImportStepFeature> = solid
                    .files
                    .iter()
                    .map(|file| {
                        let extension = if file.format == ImportFormat::Mesh { "obj" } else { "step" };
                        let name = format!("{}.{extension}", look.name);
                        ImportStepFeature { format: file.format, ..ImportStepFeature::new(name, file.bytes.clone()) }
                    })
                    .collect();
                let (doc, whole) = import_solids(kernel, &look.name, &files)?;
                made = Some((doc.fork(), whole));
                (doc, whole)
            }
        };
        let mut doc = base;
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
        paint(&mut doc, look, mesh, &placement, &mut near, &mut notes)?;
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

/// A part file of a solid a scene holds as STEP, with its colour and the colours of some of its
/// faces, each by the face's name in the file. Also whether all of it was built.
pub fn solid_from_step(
    kernel: &Arc<dyn Kernel>,
    name: &str,
    step: Vec<u8>,
    colour: Option<Appearance>,
    faces: &BTreeMap<String, Appearance>,
) -> Result<(Vec<u8>, bool), String> {
    let file = ImportStepFeature::new(format!("{name}.step"), step);
    let (mut doc, whole) = import_solids(kernel, name, &[file])?;
    let set = |target, appearance: &Appearance| Command::SetAppearance {
        target,
        appearance: Some(appearance.clone()),
        scope: ConfigScope::All,
    };
    let mut commands: Vec<Command> = colour.iter().map(|a| set(AppearanceTarget::Part, a)).collect();
    if !faces.is_empty() {
        for (_, body) in doc.live_bodies() {
            for face in &kernel.topology(body).map_err(|e| e.to_string())?.faces {
                let key = face.origins.iter().find_map(|origin| match &origin.role {
                    FaceRole::Imported { key } => Some(key),
                    _ => None,
                });
                if let Some(a) = key.and_then(|key| faces.get(key))
                    && let Ok(face) = doc.face_ref(face.id)
                {
                    commands.push(set(AppearanceTarget::Face { face }, a));
                }
            }
        }
    }
    if !commands.is_empty() {
        doc.execute(Command::Batch { label: "Colours".into(), commands }).map_err(|e| e.to_string())?;
    }
    Ok((doc.to_bytes().map_err(|e| e.to_string())?, whole))
}

/// Gives the part its colours: the look's own, or each face the colour that covers most of the
/// triangles it lies on.
fn paint(
    doc: &mut PartDocument,
    look: &SolidLook,
    mesh: &DisplayMesh,
    placement: &Placement,
    near: &mut Option<Nearest>,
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
            let near = near.get_or_insert_with(|| Nearest::new(mesh));
            // The mesh face of a triangle, by the first triangle of the next one.
            let ends: Vec<u32> = look
                .faces
                .iter()
                .scan(0, |end, (count, _)| {
                    *end += count;
                    Some(*end)
                })
                .collect();
            let style_of = |t: u32| look.faces.get(ends.partition_point(|end| *end <= t)).and_then(|(_, s)| *s);
            let quality = doc.settings().viewport;
            let mut shown = match doc.display_data(&quality, &[Level::Standard]) {
                Some(Ok(shown)) => shown,
                _ => Vec::new(),
            };
            let shown = shown.pop().map(|d| d.mesh).unwrap_or_default();
            let (mut mixed, mut unnamed) = (0usize, 0usize);
            for face in &shown.faces {
                let mut votes: BTreeMap<Option<Style>, f64> = BTreeMap::new();
                for (centre, area) in largest_triangles(&shown, face.first, face.count) {
                    if let Some(t) = near.triangle(placement.apply(centre)) {
                        *votes.entry(style_of(t)).or_default() += area;
                    }
                }
                let Some((style, most)) = votes.iter().max_by(|a, b| a.1.total_cmp(b.1)) else { continue };
                if *most < 0.95 * votes.values().sum::<f64>() {
                    mixed += 1;
                }
                let Some(style) = style else { continue };
                match serde_json::from_str::<FaceRef>(&face.name) {
                    Ok(face) => commands.push(set(AppearanceTarget::Face { face }, appearance(*style))),
                    Err(_) => unnamed += 1,
                }
            }
            if mixed > 0 {
                notes.push(format!(
                    "{} crossed a change of colour and took the larger one.",
                    counted(&[(mixed, "face", "faces")])
                ));
            }
            if unnamed > 0 || shown.faces.is_empty() {
                notes.push(match unnamed {
                    0 => "Its face colours could not be carried over.".into(),
                    n => format!("{} could not take their colour.", counted(&[(n, "face", "faces")])),
                });
            }
        }
    }
    if !commands.is_empty() {
        doc.execute(Command::Batch { label: "Colours".into(), commands }).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The centres and areas of a face's largest triangles, enough to say what it lies on.
fn largest_triangles(mesh: &DisplayMesh, first: u32, count: u32) -> Vec<(DVec3, f64)> {
    const ENOUGH: usize = 24;
    let mut out: Vec<(DVec3, f64)> = (first..first + count)
        .map(|t| {
            let [a, b, c] = triangle(mesh, t);
            ((a + b + c) / 3.0, (b - a).cross(c - a).length() / 2.0)
        })
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.truncate(ENOUGH);
    out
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
