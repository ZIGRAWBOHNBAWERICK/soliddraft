//! The articulation as URDF. URDF is a tree: a joint that closes a loop is left out and
//! named. It has no ball, universal or screw joint, and no joint that both turns and
//! slides.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use glam::{DMat4, DVec3};

use super::{
    Articulation, EFFORT, ExportJoint, Files, Format, Inertial, JointMotion, Link, LinkPart, Quantity, Shape, VELOCITY,
    carry, escape, list, mesh_folder, num, overlay, rpy, safe, shade, stl, xml_comment,
};
use crate::{JointKind, Slot, Wrap};

/// The slide limit, metres, of a slide with no stops: URDF asks for one, and SolidDraft's
/// import reads this one back as none.
pub(crate) const UNLIMITED: f64 = 1e9;

/// What the materials' files cannot carry.
fn material_notes(a: &Articulation, notes: &mut Vec<String>) {
    let dropped: Vec<&str> =
        a.materials.iter().filter(|m| m.texture(Slot::Occlusion).is_some()).map(|m| m.name.as_str()).collect();
    if !dropped.is_empty() {
        let note = format!("URDF has no ambient occlusion maps; they are left out for: {}", dropped.join(", "));
        notes.push(note);
    }
    let mirrored: Vec<&str> = a
        .materials
        .iter()
        .filter(|m| m.textures.iter().any(|t| t.slot != Slot::Occlusion && t.wrap.contains(&Wrap::Mirror)))
        .map(|m| m.name.as_str())
        .collect();
    if !mirrored.is_empty() {
        let note = format!(
            "URDF's mesh files cannot mirror a texture past its edge; it repeats instead, for: {}",
            mirrored.join(", ")
        );
        notes.push(note);
    }
}

/// The stops of a slide URDF leaves out, in words.
fn slide_stops(j: &ExportJoint) -> String {
    j.slide_limits.map_or_else(String::new, |[lo, hi]| format!(" with its limits {lo:.3} to {hi:.3} mm"))
}

/// What URDF cannot say of a joint.
fn joint_note(a: &Articulation, j: &ExportJoint) -> Option<String> {
    let child = &a.links[j.child].name;
    let mates = j.mates.join(", ");
    let what = match j.motion {
        JointMotion::Ball => "URDF has no ball joint",
        JointMotion::Universal { .. } => "URDF has no universal joint",
        JointMotion::Cylindrical => {
            return Some(format!(
                "URDF has no joint that turns and slides: {child} only turns, and the slide {mates} allows is left \
                 out{}",
                slide_stops(j)
            ));
        }
        JointMotion::Screw { .. } => {
            return Some(format!("URDF has no screw joint: {child} turns and the advance {mates} gives is left out"));
        }
        _ => return None,
    };
    Some(format!("{what}: {child} is held fixed to {}, from {mates}", a.links[j.parent].name))
}

/// What URDF cannot carry of `a`.
pub(super) fn notes(a: &Articulation) -> Vec<String> {
    let mut notes = Vec::new();
    material_notes(a, &mut notes);
    notes.extend(a.joints.iter().filter_map(|j| joint_note(a, j)));
    for j in &a.loops {
        let limits = if j.limits.is_some() || j.slide_limits.is_some() { " with its limits" } else { "" };
        notes.push(format!(
            "URDF has no closed loops: the {} joint between {} and {} is left out{limits}, from {}",
            j.motion.words(),
            a.links[j.parent].name,
            a.links[j.child].name,
            j.mates.join(", ")
        ));
    }
    if carry::missing(a, Format::Urdf, &[Quantity::Effort, Quantity::Velocity]) {
        notes.push(format!("joints with no stored effort or speed limit get placeholders: {EFFORT} N or N·m, and {VELOCITY} m/s or rad/s"));
    }
    notes
}

fn origin(m: &DMat4) -> String {
    format!("<origin xyz=\"{}\" rpy=\"{}\"/>", list(&(m.w_axis.truncate() * 0.001).to_array()), list(&rpy(m)))
}

fn inertial(x: &mut String, i: &Inertial) {
    let t = i.inertia_kg_mm2.map(|r| r.map(|v| v * 1e-6));
    let _ = writeln!(x, "    <inertial>");
    let _ = writeln!(x, "      <origin xyz=\"{}\" rpy=\"0 0 0\"/>", list(&i.centre_mm.map(|v| v * 0.001)));
    let _ = writeln!(x, "      <mass value=\"{}\"/>", num(i.mass_kg.without_mark()));
    let _ = writeln!(
        x,
        "      <inertia ixx=\"{}\" ixy=\"{}\" ixz=\"{}\" iyy=\"{}\" iyz=\"{}\" izz=\"{}\"/>",
        num(t[0][0]),
        num(t[0][1]),
        num(t[0][2]),
        num(t[1][1]),
        num(t[1][2]),
        num(t[2][2])
    );
    let _ = writeln!(x, "    </inertial>");
}

/// The articulation as a URDF at `path`, with its meshes as binary STL in millimetres in a
/// `<name>_meshes` folder beside it, scaled to metres in the URDF: every file's path and
/// bytes, the URDF last.
pub fn urdf_files(a: &Articulation, path: &Path) -> Files {
    let (folder_name, folder) = mesh_folder(path);
    let mut files = Vec::new();
    // A part that shows its mesh's own materials, where they need more than a colour,
    // takes an OBJ; every other takes the STL.
    let textured = |p: &LinkPart| p.material.is_none() && crate::export_looks::needs_obj(a, &a.meshes[p.mesh]);
    let parts = || a.links.iter().flat_map(|l| &l.parts);
    for (i, m) in a.meshes.iter().enumerate() {
        let uses: Vec<bool> = parts().filter(|p| p.mesh == i).map(textured).collect();
        if uses.contains(&false) {
            files.push((folder.join(format!("{}.stl", m.name)), stl(m)));
        }
        if uses.contains(&true) {
            files.extend(crate::export_looks::obj_files(a, m, &folder));
        }
    }
    files.extend(a.hulls.iter().map(|m| (folder.join(format!("{}.stl", m.name)), stl(m))));
    let mut written = HashSet::new();
    files.retain(|(p, _)| written.insert(p.clone()));
    let mesh = |name: &str| {
        let file = escape(&format!("{folder_name}/{name}"));
        format!("<mesh filename=\"{file}\" scale=\"0.001 0.001 0.001\"/>")
    };
    let mut x = String::new();
    let _ = writeln!(x, "<?xml version=\"1.0\"?>");
    let _ =
        writeln!(x, "<!-- Written by SolidDraft from the assembly {}. Lengths in metres. -->", xml_comment(&a.name));
    let _ = writeln!(x, "<robot name=\"{}\">", escape(&safe(&a.name)));
    for l in &a.links {
        link(&mut x, a, l, &mesh, &textured);
    }
    for j in &a.joints {
        let kind = match (j.kind, j.motion) {
            (JointKind::Revolute, _) => "revolute",
            (_, JointMotion::Cylindrical | JointMotion::Screw { .. }) if j.limits.is_some() => "revolute",
            (JointKind::Continuous, _) | (_, JointMotion::Cylindrical | JointMotion::Screw { .. }) => "continuous",
            (JointKind::Prismatic, _) => "prismatic",
            (JointKind::Planar, _) => "planar",
            _ => "fixed",
        };
        let _ = writeln!(x, "  <joint name=\"{}\" type=\"{kind}\">", escape(&j.name));
        if !j.mates.is_empty() {
            let _ = writeln!(x, "    <!-- from the mates {} -->", xml_comment(&j.mates.join(", ")));
        }
        let _ = writeln!(x, "    <parent link=\"{}\"/>", escape(&a.links[j.parent].name));
        let _ = writeln!(x, "    <child link=\"{}\"/>", escape(&a.links[j.child].name));
        let _ = writeln!(x, "    {}", origin(&j.frame));
        if kind != "fixed" {
            let _ = writeln!(x, "    <axis xyz=\"1 0 0\"/>");
        }
        let limits = match kind {
            "revolute" => j.limits.map(|limits| limits.map(f64::to_radians)),
            "prismatic" => Some(j.limits.map_or([-UNLIMITED, UNLIMITED], |limits| limits.map(|mm| mm * 0.001))),
            _ => None,
        };
        if let Some([lo, hi]) = limits {
            let _ = writeln!(
                x,
                "    <limit lower=\"{}\" upper=\"{}\" effort=\"{EFFORT}\" velocity=\"{VELOCITY}\"/>",
                num(lo),
                num(hi)
            );
        }
        if let Some((leader, k)) = &j.mimic {
            let _ = writeln!(x, "    <mimic joint=\"{}\" multiplier=\"{}\" offset=\"0\"/>", escape(leader), num(*k));
        }
        let _ = writeln!(x, "  </joint>");
    }
    let _ = writeln!(x, "</robot>");
    files.push((path.to_path_buf(), overlay::apply(a, Format::Urdf, &x).into_bytes()));
    files
}

fn link(
    x: &mut String,
    a: &Articulation,
    l: &Link,
    mesh: &dyn Fn(&str) -> String,
    textured: &dyn Fn(&LinkPart) -> bool,
) {
    let _ = writeln!(x, "  <link name=\"{}\">", escape(&l.name));
    if let Some(i) = &l.inertial {
        inertial(x, i);
    }
    for (n, p) in l.parts.iter().enumerate() {
        let extension = if textured(p) { "obj" } else { "stl" };
        let _ = writeln!(x, "    <visual>");
        let _ = writeln!(x, "      {}", origin(&p.visual));
        let _ = writeln!(x, "      <geometry>{}</geometry>", mesh(&format!("{}.{extension}", a.meshes[p.mesh].name)));
        // An OBJ carries its own materials.
        if !textured(p)
            && let Some([r, g, b, opacity]) = shade(a, p)
        {
            let _ = writeln!(
                x,
                "      <material name=\"{}_{n}_colour\"><color rgba=\"{}\"/></material>",
                escape(&l.name),
                list(&[r, g, b, opacity])
            );
        }
        let _ = writeln!(x, "    </visual>");
    }
    for p in &l.parts {
        for shape in &p.collision.shapes {
            let (at, geometry) = match shape {
                Shape::Box { pose, size } => {
                    let size = list(&(DVec3::from_array(*size) * 0.001).to_array());
                    (p.visual * pose.matrix(), format!("<box size=\"{size}\"/>"))
                }
                Shape::Cylinder { pose, radius, length } => (
                    p.visual * pose.matrix(),
                    format!("<cylinder radius=\"{}\" length=\"{}\"/>", num(radius * 0.001), num(length * 0.001)),
                ),
                Shape::Sphere { pose, radius } => {
                    (p.visual * pose.matrix(), format!("<sphere radius=\"{}\"/>", num(radius * 0.001)))
                }
                Shape::Convex { mesh: m } => (p.visual, mesh(&format!("{}.stl", a.hulls[*m].name))),
            };
            let _ = writeln!(x, "    <collision>");
            let _ = writeln!(x, "      {}", origin(&at));
            let _ = writeln!(x, "      <geometry>{geometry}</geometry>");
            let _ = writeln!(x, "    </collision>");
        }
    }
    let _ = writeln!(x, "  </link>");
}
