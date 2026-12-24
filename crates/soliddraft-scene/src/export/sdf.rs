//! The articulation as SDFormat: links placed in the model, and every joint, those that
//! close loops too. `base_link` is the world. SDFormat has no planar joint, and no joint
//! that both turns and slides.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use glam::{DMat4, DVec3};

use super::{
    Articulation, EFFORT, ExportJoint, Files, Format, JointMotion, Quantity, Shape, VELOCITY, escape, list,
    mesh_folder, num, overlay, rpy, safe, shade, stl, xml_comment,
};

fn pose(m: &DMat4) -> String {
    let t = (m.w_axis.truncate() * 0.001).to_array();
    format!("{} {}", list(&t), list(&rpy(m)))
}

/// A joint that closes a loop and that SDFormat can only write as holding it: left out.
fn open(j: &ExportJoint) -> bool {
    matches!(j.motion, JointMotion::Planar | JointMotion::Unnamed { .. })
}

/// What SDFormat cannot say of a joint.
fn joint_note(a: &Articulation, j: &ExportJoint) -> Option<String> {
    let child = &a.links[j.child].name;
    let mates = j.mates.join(", ");
    match j.motion {
        JointMotion::Planar => {
            Some(format!("SDF has no planar joint: {child} is held fixed to {}, from {mates}", a.links[j.parent].name))
        }
        JointMotion::Cylindrical => Some(format!(
            "SDF has no joint that turns and slides: {child} only turns, and the slide {mates} allows is left out{}",
            j.slide_limits.map_or_else(String::new, |[lo, hi]| format!(" with its limits {lo:.3} to {hi:.3} mm"))
        )),
        _ => None,
    }
}

/// What SDFormat cannot carry of `a`.
pub(super) fn notes(a: &Articulation) -> Vec<String> {
    let closing = a.loops.iter().filter(|j| !open(j));
    let mut notes: Vec<String> = a.joints.iter().chain(closing).filter_map(|j| joint_note(a, j)).collect();
    for j in a.loops.iter().filter(|j| open(j)) {
        notes.push(format!(
            "SDF cannot close a loop with a {} joint: the one between {} and {} is left out, from {}",
            j.motion.words(),
            a.links[j.parent].name,
            a.links[j.child].name,
            j.mates.join(", ")
        ));
    }
    let massless: Vec<&str> =
        a.links.iter().skip(1).filter(|l| l.inertial.is_none()).map(|l| l.name.as_str()).collect();
    if !massless.is_empty() {
        notes.push(format!("SDF readers give a link with no mass 1 kg: {}", massless.join(", ")));
    }
    notes.extend(super::placeholders(
        a,
        &[Quantity::Effort, Quantity::Velocity],
        format!("joints with no stored effort or speed limit get placeholders: {EFFORT} N or N·m, and {VELOCITY} m/s or rad/s"),
    ));
    notes
}

/// The articulation as SDFormat at `path`, with its meshes as binary STL in millimetres in
/// a folder beside it, scaled to metres: every file's path and bytes, the SDF last.
pub fn sdf_files(a: &Articulation, path: &Path) -> Files {
    let (folder_name, folder) = mesh_folder(path);
    let used: HashSet<usize> = a.links.iter().flat_map(|l| &l.parts).map(|p| p.mesh).collect();
    let mut files: Files = a
        .meshes
        .iter()
        .enumerate()
        .filter(|(i, _)| used.contains(i))
        .map(|(_, m)| m)
        .chain(&a.hulls)
        .map(|m| (folder.join(format!("{}.stl", m.name)), stl(m)))
        .collect();
    let mesh = |name: &str| {
        let file = escape(&format!("{folder_name}/{name}.stl"));
        format!("<mesh><uri>{file}</uri><scale>0.001 0.001 0.001</scale></mesh>")
    };
    let mut x = String::new();
    let _ = writeln!(x, "<?xml version=\"1.0\"?>");
    let _ =
        writeln!(x, "<!-- Written by SolidDraft from the assembly {}. Lengths in metres. -->", xml_comment(&a.name));
    let _ = writeln!(x, "<sdf version=\"1.11\">");
    let _ = writeln!(x, "  <model name=\"{}\">", escape(&safe(&a.name)));
    for l in a.links.iter().skip(1) {
        let _ = writeln!(x, "    <link name=\"{}\">", escape(&l.name));
        let _ = writeln!(x, "      <pose>{}</pose>", pose(&l.frame));
        if let Some(i) = &l.inertial {
            let t = i.inertia_kg_mm2.map(|r| r.map(|v| v * 1e-6));
            let _ = writeln!(x, "      <inertial>");
            let _ = writeln!(x, "        <pose>{} 0 0 0</pose>", list(&i.centre_mm.map(|v| v * 0.001)));
            let _ = writeln!(x, "        <mass>{}</mass>", num(i.mass_kg));
            let _ = writeln!(
                x,
                "        <inertia><ixx>{}</ixx><ixy>{}</ixy><ixz>{}</ixz><iyy>{}</iyy><iyz>{}</iyz><izz>{}</izz></inertia>",
                num(t[0][0]),
                num(t[0][1]),
                num(t[0][2]),
                num(t[1][1]),
                num(t[1][2]),
                num(t[2][2])
            );
            let _ = writeln!(x, "      </inertial>");
        }
        for (n, p) in l.parts.iter().enumerate() {
            let _ = writeln!(x, "      <visual name=\"visual_{n}\">");
            let _ = writeln!(x, "        <pose>{}</pose>", pose(&p.visual));
            let _ = writeln!(x, "        <geometry>{}</geometry>", mesh(&a.meshes[p.mesh].name));
            if let Some(c) = shade(a, p) {
                let c = list(&c);
                let _ = writeln!(x, "        <material><ambient>{c}</ambient><diffuse>{c}</diffuse></material>");
            }
            let _ = writeln!(x, "      </visual>");
        }
        let shapes = l.parts.iter().flat_map(|p| p.collision.shapes.iter().map(move |s| (p, s)));
        for (n, (p, shape)) in shapes.enumerate() {
            let (at, geometry) = match shape {
                Shape::Box { pose: at, size } => {
                    let size = list(&(DVec3::from_array(*size) * 0.001).to_array());
                    (p.visual * at.matrix(), format!("<box><size>{size}</size></box>"))
                }
                Shape::Cylinder { pose: at, radius, length } => (
                    p.visual * at.matrix(),
                    format!(
                        "<cylinder><radius>{}</radius><length>{}</length></cylinder>",
                        num(radius * 0.001),
                        num(length * 0.001)
                    ),
                ),
                Shape::Sphere { pose: at, radius } => {
                    (p.visual * at.matrix(), format!("<sphere><radius>{}</radius></sphere>", num(radius * 0.001)))
                }
                Shape::Convex { mesh: m } => (p.visual, mesh(&a.hulls[*m].name)),
            };
            let _ = writeln!(x, "      <collision name=\"collision_{n}\">");
            let _ = writeln!(x, "        <pose>{}</pose>", pose(&at));
            let _ = writeln!(x, "        <geometry>{geometry}</geometry>");
            let _ = writeln!(x, "      </collision>");
        }
        let _ = writeln!(x, "    </link>");
    }
    for j in a.joints.iter().chain(a.loops.iter().filter(|j| !open(j))) {
        joint(&mut x, a, j);
    }
    let _ = writeln!(x, "  </model>");
    let _ = writeln!(x, "</sdf>");
    files.push((path.to_path_buf(), overlay::apply(a, Format::Sdf, &x).into_bytes()));
    files
}

fn joint(x: &mut String, a: &Articulation, j: &ExportJoint) {
    let kind = match j.motion {
        JointMotion::Revolute | JointMotion::Cylindrical if j.limits.is_some() => "revolute",
        JointMotion::Revolute | JointMotion::Cylindrical => "continuous",
        JointMotion::Prismatic => "prismatic",
        JointMotion::Screw { .. } => "screw",
        JointMotion::Universal { .. } => "universal",
        JointMotion::Ball => "ball",
        JointMotion::Fixed | JointMotion::Planar | JointMotion::Unnamed { .. } => "fixed",
    };
    let parent = if j.parent == 0 { "world".to_owned() } else { escape(&a.links[j.parent].name) };
    let frame = a.links[j.parent].frame * j.frame;
    let _ = writeln!(x, "    <joint name=\"{}\" type=\"{kind}\">", escape(&j.name));
    if !j.mates.is_empty() {
        let _ = writeln!(x, "      <!-- from the mates {} -->", xml_comment(&j.mates.join(", ")));
    }
    let _ = writeln!(x, "      <parent>{parent}</parent>");
    let _ = writeln!(x, "      <child>{}</child>", escape(&a.links[j.child].name));
    let _ = writeln!(x, "      <pose relative_to=\"__model__\">{}</pose>", pose(&frame));
    if let JointMotion::Screw { pitch } = j.motion {
        // Metres a revolution.
        let _ = writeln!(
            x,
            "      <screw_thread_pitch>{}</screw_thread_pitch>",
            num(pitch * std::f64::consts::TAU * 0.001)
        );
    }
    let axis = |x: &mut String, tag: &str, local: DVec3, limits: Option<[f64; 2]>| {
        let direction = frame.transform_vector3(local).normalize();
        let _ = writeln!(x, "      <{tag}>");
        let _ = writeln!(x, "        <xyz expressed_in=\"__model__\">{}</xyz>", list(&direction.to_array()));
        let _ = writeln!(x, "        <limit>");
        if let Some([lo, hi]) = limits {
            let _ = writeln!(x, "          <lower>{}</lower>\n          <upper>{}</upper>", num(lo), num(hi));
        }
        let _ = writeln!(x, "          <effort>{EFFORT}</effort>\n          <velocity>{VELOCITY}</velocity>");
        let _ = writeln!(x, "        </limit>");
        if let Some((leader, k)) = j.mimic.as_ref().filter(|_| tag == "axis") {
            let _ = writeln!(
                x,
                "        <mimic joint=\"{}\"><multiplier>{}</multiplier><offset>0</offset><reference>0</reference></mimic>",
                escape(leader),
                num(*k)
            );
        }
        let _ = writeln!(x, "      </{tag}>");
    };
    match j.motion {
        JointMotion::Revolute | JointMotion::Screw { .. } => {
            axis(x, "axis", DVec3::X, j.limits.map(|l| l.map(f64::to_radians)));
        }
        JointMotion::Cylindrical => axis(x, "axis", DVec3::X, j.limits.map(|l| l.map(f64::to_radians))),
        JointMotion::Prismatic => axis(x, "axis", DVec3::X, j.limits.map(|l| l.map(|mm| mm * 0.001))),
        JointMotion::Universal { second } => {
            axis(x, "axis", DVec3::X, None);
            axis(x, "axis2", DVec3::from_array(second), None);
        }
        _ => {}
    }
    let _ = writeln!(x, "    </joint>");
}
