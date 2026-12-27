//! Assemblies written for robotics and simulation: URDF, MJCF, SDF and OpenUSD (the
//! SimReady Robot-Body-Neutral profile), all from one [`Articulation`].
//!
//! - **Links** are the groups of parts the mates let nothing move apart
//!   ([`AssemblyDocument::kinematics`]). Each shows its parts' display meshes and has its own
//!   collision shapes ([`collision`]).
//! - **Joints** are what the mates between two links leave free, with limits from hinge
//!   stops, Limit Angle and Limit Distance mates. `base_link` sits at the assembly's origin
//!   and the parts the mates hold to it hang from it, as does each group nothing holds.
//!   The joints form a tree from `base_link`; a joint that would close a loop is in
//!   [`Articulation::loops`].
//! - **Mass** is the assembly's exact mass report, per link, about the link's centre of
//!   mass along the link's axes.
//! - **Checks** ([`check`]) name overlaps at the start, impossible inertia, unit slips and
//!   mates no joint can carry.
//!
//! Each format says what it could not carry in [`Articulation::notes`]. Lengths are written
//! in metres everywhere. Each joint frame puts the joint's axis along its X.
//!
//! Materials go with the links. A part shows the materials and texture maps its mesh
//! reference keeps, unless it has been given another colour since the import. OpenUSD
//! carries them as UsdPreviewSurface materials; URDF, SDF and MJCF as colours, and URDF
//! also as OBJ meshes with MTL files where there are textures or several materials.

mod additions;
mod carry;
pub mod check;
pub mod collision;
mod mjcf;
mod overlay;
mod pose;
mod sdf;
#[cfg(test)]
mod tests;
mod urdf;
mod usd;
mod values;
mod xml;

pub(crate) use urdf::UNLIMITED;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use glam::{DMat3, DMat4, DQuat, DVec3};
use serde::Serialize;
use soliddraft_assembly::mass::Measure;
use soliddraft_assembly::mates::{Mechanism, SlideCoupling};
use soliddraft_assembly::{
    AssemblyDocument, DisplayMesh, KernelSource, Kinematics, Mate, Motion, OccurrencePath, Placement, Relative,
    SimExtra, Stop, mate_axis,
};
use soliddraft_document::DocKind;
use soliddraft_kernel_api::Amount;

use crate::export_looks::{Looks, mesh_surface};
use crate::{Image, JointKind, Material};

pub use check::{Finding, Level};
pub use collision::{Collision, Shape};
pub use mjcf::mjcf_files;
pub use pose::{Positions, freedoms};
pub use sdf::sdf_files;
pub use urdf::urdf_files;
pub use usd::usda_text;
pub use values::{JointValues, LinkValues, Quantity, ReadBack, read_values, read_values_from, set_values};

/// The limits written where a format asks for one the assembly does not store.
pub(crate) const EFFORT: f64 = 100.0;
/// See [`EFFORT`]: radians or metres a second.
pub(crate) const VELOCITY: f64 = 1.0;

/// What measures the parts: the kernels their pinned revisions rebuild on, and how one
/// body's mass properties are taken.
pub struct Weigh<'a> {
    /// Rebuilds pinned parts.
    pub source: &'a KernelSource,
    /// One body's mass properties.
    pub measure: &'a Measure<'a>,
}

/// An assembly as links and joints, ready to write.
#[derive(Clone, Debug, Serialize)]
pub struct Articulation {
    /// The robot's name: the assembly's.
    pub name: String,
    /// The assembly's id, which the ids of its links and joints mean something in.
    #[serde(skip)]
    pub document: String,
    /// The links, `base_link` first.
    pub links: Vec<Link>,
    /// The joints of the tree; each link but `base_link` is the child of exactly one.
    pub joints: Vec<ExportJoint>,
    /// The joints that close loops.
    pub loops: Vec<ExportJoint>,
    /// The meshes the links show, one per part revision.
    #[serde(skip)]
    pub meshes: Vec<ExportMesh>,
    /// The convex collision meshes, in their parts' frames.
    #[serde(skip)]
    pub hulls: Vec<ExportMesh>,
    /// The materials links and mesh faces take.
    #[serde(skip)]
    pub materials: Vec<Material>,
    /// The images the materials' textures show.
    #[serde(skip)]
    pub images: Vec<Image>,
    /// What was carried as something less than the assembly says, in words.
    pub notes: Vec<String>,
    /// What is wrong with the model for a simulator, in words.
    pub checks: Vec<Finding>,
    /// What edited robot files added beyond the links and joints, written back.
    #[serde(skip)]
    pub extras: Vec<SimExtra>,
}

/// One link.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Link {
    /// What the link is known by across renamed parts: written into the files and used by
    /// the live link.
    pub id: String,
    /// A name unique in the file.
    pub name: String,
    /// Its simulator values.
    pub values: LinkValues,
    /// What edited robot files added to it.
    #[serde(skip)]
    pub extras: Vec<SimExtra>,
    /// The part its id names.
    #[serde(skip)]
    pub anchor: Option<OccurrencePath>,
    /// The parts that make it, none for `base_link`.
    pub parts: Vec<LinkPart>,
    /// Its mass, centre of mass and inertia, unset while a part's mass is unknown.
    pub inertial: Option<Inertial>,
    /// Its frame in the assembly's, millimetres.
    #[serde(skip)]
    pub frame: DMat4,
}

/// One part of a link.
#[derive(Clone, Debug, Serialize)]
pub struct LinkPart {
    /// The occurrence it is.
    pub path: OccurrencePath,
    /// Its name in the tree.
    pub name: String,
    /// Its mesh.
    pub mesh: usize,
    /// The part's frame in the link's, millimetres.
    #[serde(skip)]
    pub visual: DMat4,
    /// Its colour, sRGB 0 to 1, when the assembly gives it one.
    pub colour: Option<[f64; 3]>,
    /// The material that replaces whatever its mesh's faces take.
    #[serde(skip)]
    pub material: Option<usize>,
    /// Its collision shapes.
    pub collision: Collision,
}

/// A link's mass, in its frame.
#[derive(Clone, Copy, Debug)]
pub struct Inertial {
    /// Mass, kg. The files hold the number; the report and the notes say when it is an estimate.
    pub mass_kg: Amount,
    /// Volume, mm³.
    pub volume_mm3: Amount,
    /// Centre of mass, millimetres, in the link's frame.
    pub centre_mm: [f64; 3],
    /// Inertia about the centre of mass along the link's axes, kg·mm².
    pub inertia_kg_mm2: [[f64; 3]; 3],
}

impl Serialize for Inertial {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = serializer.serialize_struct("Inertial", 5)?;
        out.serialize_field("mass_kg", &self.mass_kg.without_mark())?;
        out.serialize_field("volume_mm3", &self.volume_mm3.without_mark())?;
        out.serialize_field("centre_mm", &self.centre_mm)?;
        out.serialize_field("inertia_kg_mm2", &self.inertia_kg_mm2)?;
        match self.mass_kg.estimate() {
            Some(estimate) => out.serialize_field("estimate", &estimate)?,
            None => out.skip_field("estimate")?,
        }
        out.end()
    }
}

/// One joint.
#[derive(Clone, Debug, Serialize)]
pub struct ExportJoint {
    /// What the joint is known by: the two links it ties.
    pub id: String,
    /// A name unique in the file.
    pub name: String,
    /// Its simulator values.
    pub values: JointValues,
    /// What edited robot files added to it.
    #[serde(skip)]
    pub extras: Vec<SimExtra>,
    /// The nearest joint kind; [`Self::motion`] says exactly.
    pub kind: JointKind,
    /// How the child moves against the parent.
    pub motion: JointMotion,
    /// The parent link.
    pub parent: usize,
    /// The child link.
    pub child: usize,
    /// The joint's frame in the parent link's, millimetres; the axis is its X.
    #[serde(skip)]
    pub frame: DMat4,
    /// The axis in the assembly's frame, for the record. X when the joint has no axis.
    pub axis: [f64; 3],
    /// Lower and upper limits of the turn in degrees, or of a slide in millimetres.
    pub limits: Option<[f64; 2]>,
    /// The slide limits of a joint that both turns and slides, millimetres.
    pub slide_limits: Option<[f64; 2]>,
    /// The mates it comes from.
    pub mates: Vec<String>,
    /// The joint it follows and how: (leader, multiplier).
    pub mimic: Option<(String, f64)>,
}

impl ExportJoint {
    /// A joint of `motion` from `parent` to `child`, without a name, place or limits.
    fn tying(kind: JointKind, motion: JointMotion, parent: usize, child: usize) -> ExportJoint {
        ExportJoint {
            id: String::new(),
            name: String::new(),
            values: JointValues::default(),
            extras: Vec::new(),
            kind,
            motion,
            parent,
            child,
            frame: DMat4::IDENTITY,
            axis: [1.0, 0.0, 0.0],
            limits: None,
            slide_limits: None,
            mates: Vec::new(),
            mimic: None,
        }
    }
}

/// How a joint moves, in its own frame, the axis along X.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JointMotion {
    /// Not at all.
    Fixed,
    /// Turns about X.
    Revolute,
    /// Slides along X.
    Prismatic,
    /// Turns about and slides along X.
    Cylindrical,
    /// Turns about X and advances along it, millimetres per radian.
    Screw {
        /// Millimetres advanced per radian.
        pitch: f64,
    },
    /// Slides along Y and Z and turns about X.
    Planar,
    /// Turns about X and about a second axis.
    Universal {
        /// That axis.
        second: [f64; 3],
    },
    /// Turns every way about its origin.
    Ball,
    /// Some other motion no joint names; written fixed.
    Unnamed {
        /// How many freedoms it has.
        freedoms: usize,
    },
}

impl JointMotion {
    /// What a report calls it.
    pub fn words(self) -> &'static str {
        match self {
            JointMotion::Fixed => "fixed",
            JointMotion::Revolute => "turning",
            JointMotion::Prismatic => "sliding",
            JointMotion::Cylindrical => "turning and sliding",
            JointMotion::Screw { .. } => "screw",
            JointMotion::Planar => "planar",
            JointMotion::Universal { .. } => "universal",
            JointMotion::Ball => "ball",
            JointMotion::Unnamed { .. } => "unnamed",
        }
    }
}

/// A mesh, millimetres, in its part's frame.
#[derive(Clone, Debug)]
pub struct ExportMesh {
    /// A file-safe name.
    pub name: String,
    /// Vertex positions.
    pub positions: Vec<DVec3>,
    /// Triangles.
    pub triangles: Vec<[u32; 3]>,
    /// A texture coordinate per vertex, origin at the bottom left; empty without
    /// textures.
    pub uvs: Vec<[f32; 2]>,
    /// The mesh's faces by material, as first triangle, count and material; empty for a
    /// mesh that keeps no surface.
    pub faces: Vec<(u32, u32, Option<usize>)>,
}

pub(crate) fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let s = s.trim_matches('_').to_owned();
    match s.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => s,
        _ => format!("n_{s}"),
    }
}

/// `name`, or with a number after it when `taken` has it.
fn unique(taken: &mut HashSet<String>, name: String) -> String {
    let mut out = name.clone();
    let mut n = 1;
    while !taken.insert(out.clone()) {
        n += 1;
        out = format!("{name}_{n}");
    }
    out
}

/// A frame at `at` whose X is `axis` and whose other axes follow `like` as closely as
/// they can.
fn axis_frame(at: DVec3, axis: DVec3, like: DQuat) -> DMat4 {
    let turn = DQuat::from_rotation_arc(like * DVec3::X, axis);
    DMat4::from_rotation_translation((turn * like).normalize(), at)
}

fn mat(p: &Placement) -> DMat4 {
    DMat4::from_rotation_translation(p.rotation, p.translation)
}

fn export_mesh(name: &str, m: &DisplayMesh) -> ExportMesh {
    ExportMesh {
        name: safe(name),
        positions: m.positions.iter().map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)).collect(),
        triangles: m.indices.as_chunks::<3>().0.to_vec(),
        uvs: Vec::new(),
        faces: Vec::new(),
    }
}

/// The range a stop leaves about or along `axis`, for a child that is the second link of
/// the motion, or the first.
fn about(stop: &Stop, axis: DVec3, child_is_second: bool) -> Option<[f64; 2]> {
    let along = stop.direction.dot(axis);
    if along.abs() < 1.0 - 1e-6 {
        return None;
    }
    let [lo, hi] = stop.range;
    Some(if (along > 0.0) == child_is_second { [lo, hi] } else { [-hi, -lo] })
}

/// The tightest of the stops of one kind, each one marked in `held`.
fn limits(stops: &[Stop], turn: bool, axis: DVec3, child_is_second: bool, held: &mut [bool]) -> Option<[f64; 2]> {
    stops
        .iter()
        .filter(|s| s.turn == turn)
        .filter_map(|s| {
            let range = about(s, axis, child_is_second)?;
            held[s.limit] = true;
            Some(range)
        })
        .reduce(tightest)
}

fn tightest([a, b]: [f64; 2], [c, d]: [f64; 2]) -> [f64; 2] {
    [a.max(c), b.min(d)]
}

/// The links, before they are joined into a tree.
struct Bodies {
    links: Vec<Link>,
    /// The articulation link of each kinematic link.
    of: Vec<usize>,
    meshes: Vec<ExportMesh>,
    hulls: Vec<ExportMesh>,
    looks: Looks,
    /// The link and joint names used so far.
    taken: HashSet<String>,
}

/// The names no link or joint may take: MuJoCo's world body, and the root link and the
/// scopes the files make themselves.
const RESERVED: [&str; 5] = ["base_link", "world", "joints", "Looks", "PhysicsMaterials"];

/// Builds each link's parts, their meshes, collision shapes and mass.
fn bodies(
    doc: &mut AssemblyDocument,
    kinematics: &Kinematics,
    weigh: &Weigh,
    notes: &mut Vec<String>,
    checks: &mut Vec<Finding>,
) -> Result<Bodies, String> {
    let weighed: HashMap<OccurrencePath, _> =
        doc.part_masses(weigh.source, weigh.measure).into_iter().map(|p| (p.path.clone(), p)).collect();
    let occurrences: HashMap<OccurrencePath, _> =
        doc.placed_occurrences().into_iter().map(|o| (o.path.clone(), o)).collect();
    let mut meshes: Vec<ExportMesh> = Vec::new();
    let mut hulls = Vec::new();
    let mut looks = Looks::default();
    // Each definition's mesh and the appearance id its surface stands for, and its shapes.
    let mut mesh_of: HashMap<usize, (usize, Option<String>)> = HashMap::new();
    let mut shapes_of: HashMap<(usize, Option<soliddraft_assembly::CollisionShape>), Collision> = HashMap::new();
    let mut taken: HashSet<String> = RESERVED.map(str::to_owned).into();
    // Convex meshes are files and MJCF assets, apart from the link and joint names.
    let mut hull_names = HashSet::new();
    let mut links = vec![Link { name: "base_link".into(), ..Link::default() }];
    let mut of = Vec::new();
    for group in &kinematics.links {
        let mut parts = Vec::new();
        let mut masses = Vec::new();
        let mut unknown = Vec::new();
        let mut frame = None;
        for path in group {
            let Some(occ) = occurrences.get(path) else { continue };
            let Some(mesh) = occ.mesh.as_ref() else {
                notes.push(format!("{} has no display mesh loaded and is left out", occ.label));
                continue;
            };
            let d = occ.definition.0 as usize;
            let (m, stands_for) = match mesh_of.get(&d) {
                Some(made) => made.clone(),
                None => {
                    let name = format!("{}_{}", safe(&occ.definition_label), meshes.len());
                    let mut made = export_mesh(&name, mesh);
                    let mut stands_for = None;
                    if occ.kind == DocKind::Mesh {
                        match mesh_surface(doc, occ.definition, &mut made, &mut looks) {
                            Ok(colour) => stands_for = colour,
                            Err(e) => notes.push(format!(
                                "the materials of {} cannot be read from its file; it is exported with its colour: {e}",
                                occ.definition_label
                            )),
                        }
                    }
                    meshes.push(made);
                    mesh_of.insert(d, (meshes.len() - 1, stands_for.clone()));
                    (meshes.len() - 1, stands_for)
                }
            };
            let chosen = doc.collision_shape(path);
            let collision = shapes_of
                .entry((d, chosen))
                .or_insert_with(|| {
                    let made = hulls.len();
                    let collision = collision::fit(&meshes[m], chosen, &mut hulls);
                    // Two choices for one part make meshes from one name.
                    for hull in &mut hulls[made..] {
                        hull.name = unique(&mut hull_names, std::mem::take(&mut hull.name));
                    }
                    collision
                })
                .clone();
            let colour = occ.colour.as_ref().map(|a| {
                let c = a.base_color;
                [c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0]
            });
            // The mesh's own materials stand until the component is given another colour.
            let material = occ
                .colour
                .as_ref()
                .filter(|a| meshes[m].faces.is_empty() || stands_for.as_deref() != Some(a.id.0.as_str()))
                .map(|a| looks.appearance(a));
            let world = mat(&occ.placement);
            frame.get_or_insert(world);
            match weighed.get(path).map(|w| &w.mass) {
                Some(Ok(mass)) if mass.inertia_kg_mm2.is_some() => masses.push(*mass),
                Some(Ok(_)) => unknown.push((occ.label.clone(), "its inertia is unavailable".to_owned())),
                Some(Err(why)) => unknown.push((occ.label.clone(), why.clone())),
                None => unknown.push((occ.label.clone(), "it was not measured".to_owned())),
            }
            parts.push(LinkPart {
                path: path.clone(),
                name: occ.label.clone(),
                mesh: m,
                visual: world,
                colour,
                material,
                collision,
            });
        }
        let Some(frame) = frame else {
            of.push(0);
            continue;
        };
        let name = unique(&mut taken, safe(&parts[0].name));
        if name != parts[0].name {
            notes.push(format!("the link of part {} is named {name} in the files", parts[0].name));
        }
        for (part, why) in &unknown {
            checks.push(Finding::warning(format!("{name} has no mass in the file. {part}")).because(why.clone()));
        }
        let mut estimate = None;
        let inertial = (unknown.is_empty() && !masses.is_empty())
            .then(|| soliddraft_materials::mass::combine_in_place(masses))
            .and_then(|m| {
                estimate = m.kg.estimate();
                Some(Inertial {
                    mass_kg: m.kg,
                    volume_mm3: m.volume_mm3,
                    centre_mm: m.centre_mm,
                    inertia_kg_mm2: m.inertia_kg_mm2?,
                })
            });
        if let Some(estimate) = estimate.filter(|_| inertial.is_some()) {
            // "estimate, within about 0.2%" reads on from "estimates".
            let words = estimate.words();
            let within = words.trim_start_matches("estimate");
            notes.push(format!("the mass, centre of mass and inertia of link {name} are estimates{within}"));
        }
        of.push(links.len());
        links.push(Link { name, parts, inertial, frame, ..Link::default() });
    }
    if links.len() == 1 {
        return Err("the assembly has no parts to export".into());
    }
    Ok(Bodies { links, of, meshes, hulls, looks, taken })
}

/// The joint a motion makes between `parent` and `child`, with its frame in the
/// assembly's frame.
fn joint(
    relative: &Relative,
    child_is_second: bool,
    child_frame: DMat4,
    parent: usize,
    child: usize,
    held: &mut [bool],
) -> (ExportJoint, DMat4) {
    let (_, like, at) = child_frame.to_scale_rotation_translation();
    let stops = &relative.stops;
    let mut slide_limits = None;
    let mut turn_limits = None;
    let (kind, motion, axis, frame) = match relative.motion {
        Motion::Revolute { point, axis } => {
            turn_limits = limits(stops, true, axis, child_is_second, held);
            let kind = if turn_limits.is_some() { JointKind::Revolute } else { JointKind::Continuous };
            (kind, JointMotion::Revolute, axis, axis_frame(point, axis, like))
        }
        Motion::Prismatic { axis } => {
            turn_limits = limits(stops, false, axis, child_is_second, held);
            (JointKind::Prismatic, JointMotion::Prismatic, axis, axis_frame(at, axis, like))
        }
        Motion::Cylindrical { point, axis } => {
            turn_limits = limits(stops, true, axis, child_is_second, held);
            slide_limits = limits(stops, false, axis, child_is_second, held);
            (JointKind::Other, JointMotion::Cylindrical, axis, axis_frame(point, axis, like))
        }
        Motion::Screw { point, axis, pitch } => {
            // A stop on the advance is a stop on the turn that makes it.
            let advance = limits(stops, false, axis, child_is_second, held).map(|mm| {
                let [a, b] = mm.map(|mm| (mm / pitch).to_degrees());
                [a.min(b), a.max(b)]
            });
            turn_limits = limits(stops, true, axis, child_is_second, held).into_iter().chain(advance).reduce(tightest);
            (JointKind::Other, JointMotion::Screw { pitch }, axis, axis_frame(point, axis, like))
        }
        Motion::Planar { point, normal } => {
            (JointKind::Planar, JointMotion::Planar, normal, axis_frame(point, normal, like))
        }
        Motion::Universal { point, first, second } => {
            // X along the first turn and Y as near the second as a frame allows.
            let y = (second - first * second.dot(first)).normalize();
            let frame = DMat4::from_translation(point) * DMat4::from_mat3(DMat3::from_cols(first, y, first.cross(y)));
            let second = frame.inverse().transform_vector3(second).normalize().to_array();
            (JointKind::Other, JointMotion::Universal { second }, first, frame)
        }
        Motion::Ball { point } => {
            (JointKind::Spherical, JointMotion::Ball, DVec3::X, DMat4::from_rotation_translation(like, point))
        }
        Motion::Other { freedoms } => (JointKind::Fixed, JointMotion::Unnamed { freedoms }, DVec3::X, child_frame),
    };
    let made = ExportJoint {
        axis: axis.to_array(),
        limits: turn_limits,
        slide_limits,
        mates: relative.mates.clone(),
        ..ExportJoint::tying(kind, motion, parent, child)
    };
    (made, frame)
}

/// The joints: a tree from `base_link`, and the joints that close loops.
struct Tree {
    joints: Vec<ExportJoint>,
    loops: Vec<ExportJoint>,
    /// Which joint each motion became: (in the tree, index).
    of_motion: Vec<Option<(bool, usize)>>,
}

fn tree(
    kinematics: &Kinematics,
    links: &mut [Link],
    of: &[usize],
    taken: &mut HashSet<String>,
    held: &mut [bool],
    notes: &mut Vec<String>,
) -> Tree {
    let n = links.len();
    let ends: Vec<[usize; 2]> = kinematics.motions.iter().map(|m| m.links.map(|k| of[k])).collect();
    // The parts the mates hold to the assembly's origin hang from base_link.
    let ground = of.first().copied().filter(|&l| l != 0);
    // Joints a format names join first. Turning joints join after them, so a loop is cut at
    // a turn, which every format can close. What no joint names, or only some formats do,
    // joins last: a redundant mate must not take the place of the joint it repeats.
    let rank = |i: usize| match kinematics.motions[i].motion {
        Motion::Revolute { .. } => 1,
        Motion::Planar { .. } => 2,
        Motion::Other { .. } => 3,
        _ => 0,
    };
    let mut root: Vec<usize> = (0..n).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    if let Some(g) = ground {
        root[g] = 0;
    }
    let mut order: Vec<usize> = (0..ends.len()).filter(|&i| ends[i][0] != ends[i][1]).collect();
    order.sort_by_key(|&i| (rank(i), ends[i]));
    let mut in_tree = vec![false; ends.len()];
    for &i in &order {
        let [a, b] = ends[i].map(|l| find(&mut root, l));
        if a != b {
            root[a.max(b)] = a.min(b);
            in_tree[i] = true;
        }
    }
    let mut adjacent = vec![Vec::new(); n];
    for &i in order.iter().filter(|&&i| in_tree[i]) {
        let [a, b] = ends[i];
        adjacent[a].push((b, i));
        adjacent[b].push((a, i));
    }
    let mut joints: Vec<ExportJoint> = Vec::new();
    let mut of_motion = vec![None; ends.len()];
    let mut reached = vec![false; n];
    reached[0] = true;
    // A joint takes its link's name; a number is added where another name has it.
    let mut name = |link: &str, word: &str, notes: &mut Vec<String>| {
        let wanted = format!("{link}_{word}");
        let name = unique(taken, wanted.clone());
        if name != wanted {
            notes.push(format!("the joint of {link} is named {name} in the files, as {wanted} is taken"));
        }
        name
    };
    let fixed = |child: usize| ExportJoint::tying(JointKind::Fixed, JointMotion::Fixed, 0, child);
    for start in std::iter::once(0).chain(ground).chain(1..n) {
        let mut queue = VecDeque::new();
        if start == 0 {
            queue.push_back(0);
        } else if !reached[start] {
            reached[start] = true;
            if Some(start) != ground {
                notes
                    .push(format!("{} is held by no mate to the rest and is fixed where it stands", links[start].name));
            }
            let mut j = fixed(start);
            j.name = name(&links[start].name, "fixed", notes);
            j.frame = links[start].frame;
            joints.push(j);
            queue.push_back(start);
        }
        while let Some(at) = queue.pop_front() {
            for &(next, i) in &adjacent[at] {
                if reached[next] {
                    continue;
                }
                reached[next] = true;
                let second = ends[i][1] == next;
                let (mut j, world) = joint(&kinematics.motions[i], second, links[next].frame, at, next, held);
                links[next].frame = world;
                j.frame = links[at].frame.inverse() * world;
                let word = if j.motion == JointMotion::Fixed { "fixed" } else { "joint" };
                j.name = name(&links[next].name, word, notes);
                of_motion[i] = Some((true, joints.len()));
                joints.push(j);
                queue.push_back(next);
            }
        }
    }
    let mut loops = Vec::new();
    for &i in order.iter().filter(|&&i| !in_tree[i]) {
        let [a, b] = ends[i];
        let (mut j, world) = joint(&kinematics.motions[i], true, links[b].frame, a, b, held);
        j.frame = links[a].frame.inverse() * world;
        j.name = name(&links[b].name, "loop", notes);
        of_motion[i] = Some((false, loops.len()));
        loops.push(j);
    }
    Tree { joints, loops, of_motion }
}

/// How joints follow one another: each follower's leader and the multiplier of the
/// leader's value. A leader follows no other, so no file holds a chain or two leaders.
struct Coupled(Vec<(usize, f64)>);

impl Coupled {
    fn new(joints: usize) -> Coupled {
        Coupled((0..joints).map(|j| (j, 1.0)).collect())
    }

    /// Adds `follow = k * lead`; false when what already holds says otherwise.
    fn add(&mut self, follow: usize, lead: usize, k: f64) -> bool {
        let ((f, a), (l, b)) = (self.0[follow], self.0[lead]);
        if f == l {
            return (a - k * b).abs() <= 1e-9 * a.abs().max(1.0);
        }
        // `follow` is `a` of `f` and `lead` is `b` of `l`, so `f` is `k * b / a` of `l`. The
        // smaller group joins the larger, so a later mate leaves the first leader leading.
        let group = |root| self.0.iter().filter(|j| j.0 == root).count();
        let (from, to, by) = if group(f) > group(l) { (l, f, a / (k * b)) } else { (f, l, k * b / a) };
        for joint in &mut self.0 {
            if joint.0 == from {
                *joint = (to, joint.1 * by);
            }
        }
        true
    }
}

/// The one joint that follows another when a Linear Coupler holds `slide`, as
/// (follower, leader, multiplier). Each side of the coupler is the travel of a link from
/// the link it is measured from: the sum of the slides between them.
fn coupled_slides(tree: &Tree, of: &[usize], slide: &SlideCoupling) -> Option<(usize, usize, f64)> {
    let travel = |to: usize, from: usize, direction: DVec3| {
        // The joints from a link down to base_link.
        let down = |mut link: usize| {
            let mut joints = Vec::new();
            while let Some(j) = tree.joints.iter().position(|j| j.child == link) {
                joints.push(j);
                link = tree.joints[j].parent;
            }
            joints
        };
        let (here, there) = (down(to), down(from));
        let only = |a: &[usize], b: &[usize]| a.iter().copied().filter(|j| !b.contains(j)).collect::<Vec<_>>();
        let mut terms = BTreeMap::new();
        for (joints, sense) in [(only(&here, &there), 1.0), (only(&there, &here), -1.0)] {
            for j in joints {
                let along = DVec3::from_array(tree.joints[j].axis).dot(direction);
                match tree.joints[j].motion {
                    JointMotion::Fixed => {}
                    JointMotion::Prismatic => {
                        terms.insert(j, sense * along);
                    }
                    // A turn between them makes the travel no multiple of a joint.
                    _ => return None,
                }
            }
        }
        Some(terms)
    };
    let lead = travel(of[slide.lead.0], of[slide.from[0]], slide.lead.1)?;
    let follow = travel(of[slide.follow.0], of[slide.from[1]], slide.follow.1)?;
    // follow - factor * lead = 0, over the joints.
    let mut terms = follow.clone();
    for (&j, &c) in &lead {
        *terms.entry(j).or_insert(0.0) -= slide.factor * c;
    }
    terms.retain(|_, c| c.abs() > 1e-9);
    let [(&a, &p), (&b, &q)] = terms.iter().collect::<Vec<_>>()[..] else { return None };
    let of_follower = |j: usize| follow.contains_key(&j) && !lead.contains_key(&j);
    Some(if of_follower(b) && !of_follower(a) { (b, a, -p / q) } else { (a, b, -q / p) })
}

/// Makes joints follow one another as the Gears and Linear Couplers say.
fn couple(
    doc: &mut AssemblyDocument,
    kinematics: &Kinematics,
    links: &[Link],
    of: &[usize],
    tree: &mut Tree,
    checks: &mut Vec<Finding>,
) {
    let link_of: HashMap<&OccurrencePath, usize> =
        links.iter().enumerate().flat_map(|(i, l)| l.parts.iter().map(move |p| (&p.path, i))).collect();
    let part_link = |prefix: &OccurrencePath, path: &OccurrencePath| {
        link_of.get(&OccurrencePath([prefix.steps(), path.steps()].concat())).copied()
    };
    // The joints with one turn a Gear can take, by the mates that make them.
    let turning: BTreeMap<(&OccurrencePath, _), usize> = kinematics
        .motions
        .iter()
        .zip(&tree.of_motion)
        .filter_map(|(m, made)| made.filter(|(in_tree, _)| *in_tree).map(|(_, j)| (m, j)))
        .filter(|(_, j)| {
            use JointMotion::{Cylindrical, Revolute, Screw};
            matches!(tree.joints[*j].motion, Revolute | Cylindrical | Screw { .. })
        })
        .flat_map(|(m, j)| m.ids.iter().map(move |(prefix, id)| ((prefix, *id), j)))
        .collect();
    // The Screws a screw joint carries.
    let screws: HashSet<(&OccurrencePath, _)> = kinematics
        .motions
        .iter()
        .filter(|m| matches!(m.motion, Motion::Screw { .. }))
        .flat_map(|m| m.ids.iter().map(|(prefix, id)| (prefix, *id)))
        .collect();
    let mut coupled = Coupled::new(tree.joints.len());
    // The joints each carried mate ties, the follower first.
    let mut carried: Vec<(usize, usize, String)> = Vec::new();
    let mut add = |found: Option<(usize, usize, f64)>, mate: &str, checks: &mut Vec<Finding>| match found {
        Some((follow, lead, k)) if follow != lead && coupled.add(follow, lead, k) => {
            carried.push((follow, lead, mate.to_owned()));
        }
        Some((follow, lead, _)) if follow != lead => {
            checks.push(Finding::warning(format!("{mate} gives joints a ratio other mates deny, so it is left out")))
        }
        _ => checks.push(Finding::warning(format!("no joint carries the coupling of {mate}, so it is left out"))),
    };
    let placements: HashMap<OccurrencePath, Placement> =
        doc.placed_occurrences().into_iter().map(|o| (o.path, o.placement)).collect();
    for (prefix, holder) in doc.mate_holders() {
        for mate in holder.known_mates().filter(|m| !holder.unresolved_mates.contains(&m.id())) {
            let Mate::Mechanical { name, mechanism, joints, factor, reverse, .. } = mate else { continue };
            // A joint's turn and its sense against the mate's own axis.
            let driven = |id| {
                let j = *turning.get(&(&prefix, id))?;
                let (end, direction) = holder.known_mates().filter(|m| m.id() == id).find_map(|m| {
                    let end = match m {
                        Mate::Hinge { axes, .. } => &axes[0],
                        Mate::Concentric { a, .. } => a,
                        _ => return None,
                    };
                    let part = OccurrencePath([prefix.steps(), end.path.steps()].concat());
                    Some((end, mate_axis(end, *placements.get(&part)?)?.1))
                })?;
                let parent = part_link(&prefix, &end.path) == Some(tree.joints[j].parent);
                let axis = DVec3::from_array(tree.joints[j].axis);
                Some((j, if parent == (axis.dot(direction) > 0.0) { 1.0 } else { -1.0 }))
            };
            if *mechanism == Mechanism::Screw && screws.contains(&(&prefix, mate.id())) {
                continue;
            }
            let found: Vec<(usize, f64)> = joints.iter().filter_map(|&id| driven(id)).collect();
            let found = match (mechanism, &found[..]) {
                (Mechanism::Gear, &[(lead, lead_sign), (follow, follow_sign)]) if factor[0] != 0.0 => {
                    let sign = if *reverse { -1.0 } else { 1.0 };
                    Some((follow, lead, -sign * factor[1] / factor[0] * lead_sign * follow_sign))
                }
                _ => None,
            };
            add(found, name, checks);
        }
    }
    for slide in &kinematics.slides {
        add(coupled_slides(tree, of, slide), &slide.mate, checks);
    }
    for (j, &(leader, k)) in coupled.0.iter().enumerate() {
        if leader != j {
            tree.joints[j].mimic = Some((tree.joints[leader].name.clone(), k));
        }
    }
    for (follow, lead, mate) in carried {
        let j = if tree.joints[follow].mimic.is_some() { follow } else { lead };
        tree.joints[j].mates.push(mate);
    }
}

/// Builds the articulation of the open assembly at its accepted placements, and checks
/// it. Changes nothing in the assembly.
pub fn articulate(doc: &mut AssemblyDocument, weigh: &Weigh) -> Result<Articulation, String> {
    doc.finish_loading();
    let mut notes: Vec<String> = doc.doubts().into_iter().map(|(name, why)| format!("{name}: {why}")).collect();
    let mut checks = Vec::new();
    let kinematics = match doc.kinematics() {
        Ok(k) => k,
        Err(why) => {
            // With mates that cannot be read, every part is its own link, held where it is.
            checks.push(Finding::error("the mates cannot be read, so no joint can be made".to_owned()).because(why));
            let leaves = doc.placed_occurrences().into_iter().filter(|o| o.is_active_leaf());
            let links = std::iter::once(Vec::new()).chain(leaves.map(|o| vec![o.path])).collect();
            Kinematics { links, ..Kinematics::default() }
        }
    };
    let Bodies { mut links, of, meshes, hulls, looks, mut taken } =
        bodies(doc, &kinematics, weigh, &mut notes, &mut checks)?;
    let mut held = vec![false; kinematics.limits.len()];
    let mut made = tree(&kinematics, &mut links, &of, &mut taken, &mut held, &mut notes);
    couple(doc, &kinematics, &links, &of, &mut made, &mut checks);
    for (mate, _) in kinematics.limits.iter().zip(&held).filter(|(_, held)| !**held) {
        checks.push(Finding::warning(format!("no joint carries the limit of {mate}, so it is left out")));
    }

    // Parts and mass move from the assembly's frame into their link's.
    for link in &mut links {
        let inverse = link.frame.inverse();
        for part in &mut link.parts {
            part.visual = inverse * part.visual;
        }
        if let Some(i) = &mut link.inertial {
            let turn = DMat3::from_mat4(inverse);
            i.centre_mm = inverse.transform_point3(DVec3::from_array(i.centre_mm)).to_array();
            let tensor = DMat3::from_cols_array_2d(&i.inertia_kg_mm2);
            i.inertia_kg_mm2 = (turn * tensor * turn.transpose()).to_cols_array_2d();
        }
    }
    for (_, holder) in doc.mate_holders() {
        for mate in holder.known_mates().filter(|m| holder.unresolved_mates.contains(&m.id())) {
            checks.push(Finding::warning(format!(
                "{} names a face its part no longer has, so no joint carries it",
                mate.name()
            )));
        }
    }
    for mate in &kinematics.unmatched {
        checks.push(Finding::warning(format!("{mate} ties more than two links, so no joint carries it")));
    }
    let mut a = Articulation {
        name: doc.name().to_owned(),
        document: doc.id().to_string(),
        links,
        joints: made.joints,
        loops: made.loops,
        meshes,
        hulls,
        materials: looks.materials,
        images: looks.images,
        notes,
        checks,
        extras: Vec::new(),
    };
    check::run(doc, &mut a);
    values::attach(doc, &mut a);
    Ok(a)
}

impl Articulation {
    /// The largest distance a part reaches outside its collision shapes, in words.
    pub fn reach_words(&self) -> String {
        let parts = self.links.iter().flat_map(|l| &l.parts).filter(|p| p.collision.outside_mm > 0.0);
        match parts.max_by(|a, b| a.collision.outside_mm.total_cmp(&b.collision.outside_mm)) {
            Some(p) => format!(
                "collision shapes: {} reaches up to {:.3} mm outside them, the most of any part",
                p.name, p.collision.outside_mm
            ),
            None => "collision shapes: no part reaches more than 0.01 mm outside them".to_owned(),
        }
    }

    /// The model in lines: each link with its mass and its parts' collision shapes, each
    /// joint, the checks and the notes.
    pub fn report(&self) -> Vec<String> {
        let mut out = Vec::new();
        for link in &self.links {
            let mass = match &link.inertial {
                Some(i) => format!(", {}", i.mass_kg.text(6, "kg")),
                None => String::new(),
            };
            let friction = link.values.friction.first().map_or_else(String::new, |f| format!(", friction {f}"));
            out.push(format!("link {}{mass}{friction} [{}]", link.name, link.id));
            for p in &link.parts {
                let how = if p.collision.chosen.is_some() { "chosen" } else { "automatic" };
                let shapes = match p.collision.shapes.len() {
                    0 | 1 => collision::words(p.collision.used).to_owned(),
                    n => format!("{} of {n}", collision::words(p.collision.used)),
                };
                out.push(format!("  part {} {}: collision {shapes} ({how})", p.path, p.name));
            }
        }
        for (joint, closes) in self.joints.iter().map(|j| (j, "")).chain(self.loops.iter().map(|j| (j, "loop "))) {
            let mut line = format!(
                "{closes}joint {}: {} {} -> {}",
                joint.name,
                joint.motion.words(),
                self.links[joint.parent].name,
                self.links[joint.child].name
            );
            if let Some([lo, hi]) = joint.limits {
                let unit = if joint.motion == JointMotion::Prismatic { "mm" } else { "deg" };
                line += &format!(", {lo:.3} to {hi:.3} {unit}");
            }
            if let Some((leader, k)) = &joint.mimic {
                line += &format!(", follows {leader} x {k}");
            }
            if !joint.mates.is_empty() {
                line += &format!(", from {}", joint.mates.join(", "));
            }
            for which in Quantity::ALL {
                if let Some(v) = joint.values.get(which) {
                    line += &format!(", {} {v}", which.name());
                }
            }
            out.push(format!("{line} [{}]", joint.id));
        }
        out.push(self.reach_words());
        out.extend(self.checks.iter().map(Finding::line));
        out.extend(self.notes.iter().map(|n| format!("note: {n}")));
        out
    }
}

/// Files to write: each path with its bytes.
pub type Files = Vec<(PathBuf, Vec<u8>)>;

/// The formats an articulation is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// URDF.
    Urdf,
    /// MuJoCo's MJCF.
    Mjcf,
    /// SDFormat.
    Sdf,
    /// OpenUSD text for the SimReady Robot-Body-Neutral profile.
    Usd,
}

impl Format {
    /// Every format, in the order the app lists them.
    pub const ALL: [Format; 4] = [Format::Urdf, Format::Mjcf, Format::Sdf, Format::Usd];

    /// Its file extension.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Urdf => "urdf",
            Format::Mjcf => "xml",
            Format::Sdf => "sdf",
            Format::Usd => "usda",
        }
    }

    /// What its stored additions are filed under.
    fn key(self) -> &'static str {
        match self {
            Format::Urdf => "urdf",
            Format::Mjcf => "mjcf",
            Format::Sdf => "sdf",
            Format::Usd => "usd",
        }
    }

    /// What it is called.
    pub fn words(self) -> &'static str {
        match self {
            Format::Urdf => "URDF",
            Format::Mjcf => "MJCF",
            Format::Sdf => "SDF",
            Format::Usd => "USD SimReady",
        }
    }

    /// The format a path's extension names.
    pub fn of_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "mjcf" => Some(Format::Mjcf),
            e => Format::ALL.into_iter().find(|f| f.extension() == e),
        }
    }
}

/// What `format` cannot carry of `a`, or fills in for it.
pub fn format_notes(a: &Articulation, format: Format) -> Vec<String> {
    let mut notes = match format {
        Format::Urdf => urdf::notes(a),
        Format::Mjcf => mjcf::notes(a),
        Format::Sdf => sdf::notes(a),
        Format::Usd => usd::notes(a),
    };
    notes.extend(overlay::notes(a, format));
    notes
}

/// The text of `a`'s own file in `format` at `path`, without its meshes.
fn written(a: &Articulation, format: Format, path: &Path) -> String {
    let files = match format {
        Format::Urdf => urdf_files(a, path),
        Format::Mjcf => mjcf_files(a, path),
        Format::Sdf => sdf_files(a, path),
        Format::Usd => usd::files(a, path),
    };
    let named = files.into_iter().last().map(|(_, bytes)| bytes).unwrap_or_default();
    String::from_utf8(named).expect("robot files are text")
}

/// The files of `a` in `format` at `path`, the named file last, with the format's own notes
/// added to `a`.
pub fn files(a: &mut Articulation, format: Format, path: &Path) -> Files {
    let notes = format_notes(a, format);
    a.notes.extend(notes);
    match format {
        Format::Urdf => urdf_files(a, path),
        Format::Mjcf => mjcf_files(a, path),
        Format::Sdf => sdf_files(a, path),
        Format::Usd => usd::files(a, path),
    }
}

/// The open assembly's export to `path`, without writing anything: the articulation and
/// every file's path and bytes, the named file last. The extension picks the format.
pub fn export_files(doc: &mut AssemblyDocument, path: &Path, weigh: &Weigh) -> Result<(Articulation, Files), String> {
    let format = Format::of_path(path).ok_or("export an assembly to a .urdf, .xml (MJCF), .sdf or .usda file")?;
    let mut a = articulate(doc, weigh)?;
    let files = files(&mut a, format, path);
    Ok((a, files))
}

/// Exports the open assembly to `path`, writing every file. Returns the articulation and
/// the files, the named one last.
pub fn export(doc: &mut AssemblyDocument, path: &Path, weigh: &Weigh) -> Result<(Articulation, Vec<PathBuf>), String> {
    let (a, files) = export_files(doc, path, weigh)?;
    let mut written = Vec::new();
    for (p, bytes) in files {
        if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        written.push(p);
    }
    Ok((a, written))
}

pub(crate) fn num(v: f64) -> String {
    let v = if v.abs() < 1e-12 { 0.0 } else { v };
    format!("{v}")
}

/// Numbers with spaces between.
pub(crate) fn list(v: &[f64]) -> String {
    v.iter().map(|&v| num(v)).collect::<Vec<_>>().join(" ")
}

pub(crate) fn xml_char(ch: char) -> char {
    match ch {
        '\u{0}'..='\u{8}' | '\u{b}'..='\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => '\u{fffd}',
        _ => ch,
    }
}

pub(crate) fn escape(s: &str) -> String {
    s.chars()
        .map(xml_char)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

pub(crate) fn xml_comment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().map(xml_char) {
        if ch == '-' && out.ends_with('-') {
            out.push(' ');
        }
        out.push(ch);
    }
    if out.ends_with('-') {
        out.push(' ');
    }
    out
}

/// A mesh as binary STL in millimetres.
pub(crate) fn stl(m: &ExportMesh) -> Vec<u8> {
    let mut out = vec![0u8; 80];
    out[..21].copy_from_slice(b"SolidDraft millimetre");
    out.extend((m.triangles.len() as u32).to_le_bytes());
    for t in &m.triangles {
        let [a, b, c] = t.map(|i| m.positions[i as usize]);
        let n = (b - a).cross(c - a).normalize_or_zero();
        for v in [n, a, b, c] {
            for k in v.to_array() {
                out.extend((k as f32).to_le_bytes());
            }
        }
        out.extend(0u16.to_le_bytes());
    }
    out
}

/// The folder an export keeps its meshes in, beside the file: its name and its path.
pub(crate) fn mesh_folder(path: &Path) -> (String, PathBuf) {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("robot");
    let name = format!("{}_meshes", stem.chars().map(xml_char).collect::<String>());
    let folder = dir.join(&name);
    (name, folder)
}

/// Roll, pitch and yaw as URDF and SDF take them: fixed axes X, Y then Z.
pub(crate) fn rpy(m: &DMat4) -> [f64; 3] {
    let (_, q, _) = m.to_scale_rotation_translation();
    let (yaw, pitch, roll) = q.to_euler(glam::EulerRot::ZYX);
    [roll, pitch, yaw]
}

/// A link's one material without textures, else its colour: what a format with flat
/// colours shows of a part, as red, green, blue and opacity.
pub(crate) fn shade(a: &Articulation, part: &LinkPart) -> Option<[f64; 4]> {
    let single = part.material.or_else(|| {
        let faces = &a.meshes[part.mesh].faces;
        faces.first().and_then(|f| f.2).filter(|_| faces.len() == 1)
    });
    let opacity = single.map_or(1.0, |i| a.materials[i].base_color[3]);
    part.colour
        .or_else(|| single.map(|i| [0, 1, 2].map(|k| a.materials[i].base_color[k])))
        .map(|[r, g, b]| [r, g, b, opacity])
}
