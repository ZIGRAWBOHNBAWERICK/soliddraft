//! The articulation as MuJoCo's MJCF. A joint with more than one freedom is several
//! joints on one body; a joint that closes a loop is an equality constraint, and so is a
//! gear.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use glam::{DMat4, DVec3};

use super::{
    Articulation, ExportJoint, Files, Format, JointMotion, Shape, escape, list, mesh_folder, num, overlay, safe, shade,
    stl, xml_comment,
};

/// How far apart, metres, the two points that hold a loop's turning joint are.
const SPAN: f64 = 0.05;

fn pose(m: &DMat4) -> String {
    let (_, q, t) = m.to_scale_rotation_translation();
    format!("pos=\"{}\" quat=\"{}\"", list(&(t * 0.001).to_array()), list(&[q.w, q.x, q.y, q.z]))
}

/// The `<joint>` elements of a body.
fn joints(x: &mut String, pad: &str, j: &ExportJoint) {
    let name = escape(&j.name);
    let mut one = |suffix: &str, kind: &str, axis: DVec3, range: Option<[f64; 2]>| {
        let range = range.map_or_else(String::new, |r| format!(" range=\"{}\"", list(&r)));
        let axis = list(&axis.to_array());
        let _ = writeln!(x, "{pad}<joint name=\"{name}{suffix}\" type=\"{kind}\" axis=\"{axis}\"{range}/>");
    };
    let turn = j.limits.map(|l| l.map(f64::to_radians));
    let slide = |l: Option<[f64; 2]>| l.map(|l| l.map(|mm| mm * 0.001));
    match j.motion {
        JointMotion::Fixed | JointMotion::Unnamed { .. } => {}
        JointMotion::Revolute => one("", "hinge", DVec3::X, turn),
        JointMotion::Prismatic => one("", "slide", DVec3::X, slide(j.limits)),
        JointMotion::Cylindrical => {
            one("_slide", "slide", DVec3::X, slide(j.slide_limits));
            one("", "hinge", DVec3::X, turn);
        }
        JointMotion::Screw { .. } => {
            one("_advance", "slide", DVec3::X, None);
            one("", "hinge", DVec3::X, turn);
        }
        JointMotion::Planar => {
            one("_y", "slide", DVec3::Y, None);
            one("_z", "slide", DVec3::Z, None);
            one("", "hinge", DVec3::X, None);
        }
        JointMotion::Universal { second } => {
            one("", "hinge", DVec3::X, None);
            one("_second", "hinge", DVec3::from_array(second), None);
        }
        JointMotion::Ball => {
            let _ = writeln!(x, "{pad}<joint name=\"{name}\" type=\"ball\"/>");
        }
    }
}

fn body(x: &mut String, a: &Articulation, link: usize, depth: usize) {
    let pad = "  ".repeat(depth);
    let l = &a.links[link];
    let j = a.joints.iter().find(|j| j.child == link).expect("every link but base_link hangs from a joint");
    let _ = writeln!(x, "{pad}<body name=\"{}\" {}>", escape(&l.name), pose(&j.frame));
    let inner = "  ".repeat(depth + 1);
    if let Some(i) = &l.inertial {
        let t = i.inertia_kg_mm2.map(|r| r.map(|v| v * 1e-6));
        let _ = writeln!(
            x,
            "{inner}<inertial pos=\"{}\" mass=\"{}\" fullinertia=\"{}\"/>",
            list(&i.centre_mm.map(|v| v * 0.001)),
            num(i.mass_kg.without_mark()),
            list(&[t[0][0], t[1][1], t[2][2], t[0][1], t[0][2], t[1][2]])
        );
    }
    joints(x, &inner, j);
    for p in &l.parts {
        let colour = shade(a, p).map_or_else(String::new, |c| format!(" rgba=\"{}\"", list(&c)));
        let _ = writeln!(
            x,
            "{inner}<geom class=\"visual\" mesh=\"{}\" {}{colour}/>",
            escape(&a.meshes[p.mesh].name),
            pose(&p.visual)
        );
        for shape in &p.collision.shapes {
            let geom = match shape {
                Shape::Box { pose: at, size } => {
                    let half = size.map(|v| v * 0.0005);
                    format!("type=\"box\" size=\"{}\" {}", list(&half), pose(&(p.visual * at.matrix())))
                }
                Shape::Cylinder { pose: at, radius, length } => format!(
                    "type=\"cylinder\" size=\"{}\" {}",
                    list(&[radius * 0.001, length * 0.0005]),
                    pose(&(p.visual * at.matrix()))
                ),
                Shape::Sphere { pose: at, radius } => {
                    format!("type=\"sphere\" size=\"{}\" {}", num(radius * 0.001), pose(&(p.visual * at.matrix())))
                }
                Shape::Convex { mesh } => {
                    format!("type=\"mesh\" mesh=\"{}\" {}", escape(&a.hulls[*mesh].name), pose(&p.visual))
                }
            };
            let _ = writeln!(x, "{inner}<geom class=\"collision\" {geom}/>");
        }
    }
    for child in a.joints.iter().filter(|j| j.parent == link) {
        self::body(x, a, child.child, depth + 1);
    }
    let _ = writeln!(x, "{pad}</body>");
}

/// The name MuJoCo knows a link by.
fn name(a: &Articulation, link: usize) -> String {
    if link == 0 { "world".to_owned() } else { escape(&a.links[link].name) }
}

/// The equality constraints of the joint that closes a loop, or why it has none.
fn closing(a: &Articulation, j: &ExportJoint) -> Result<Vec<String>, String> {
    let ends = format!("body1=\"{}\" body2=\"{}\"", name(a, j.parent), name(a, j.child));
    let at = |along: f64| {
        let point = j.frame.transform_point3(DVec3::X * along * 1000.0) * 0.001;
        list(&point.to_array())
    };
    let connect = |along: f64| format!("<connect {ends} anchor=\"{}\"/>", at(along));
    match j.motion {
        JointMotion::Revolute => Ok(vec![connect(0.0), connect(SPAN)]),
        JointMotion::Ball => Ok(vec![connect(0.0)]),
        JointMotion::Fixed => Ok(vec![format!("<weld {ends}/>")]),
        _ => Err(format!(
            "MJCF cannot close a loop with a {} joint: the one between {} and {} is left out, from {}",
            j.motion.words(),
            a.links[j.parent].name,
            a.links[j.child].name,
            j.mates.join(", ")
        )),
    }
}

/// What MJCF cannot carry of `a`.
pub(super) fn notes(a: &Articulation) -> Vec<String> {
    let note = |j: &ExportJoint| match closing(a, j) {
        Err(why) => Some(why),
        // Two points hold the loop and no stop with them.
        Ok(_) => j.limits.map(|[lo, hi]| {
            format!(
                "MJCF cannot limit a joint that closes a loop: the limit of {lo:.3} to {hi:.3} deg between {} and \
                 {} is left out, from {}",
                a.links[j.parent].name,
                a.links[j.child].name,
                j.mates.join(", ")
            )
        }),
    };
    a.loops.iter().filter_map(note).collect()
}

/// How stiffly the equality constraints are held unless a file's own default says other.
pub(super) const HELD: [(&str, &str); 2] = [("solref", "0.004 1"), ("solimp", "0.95 0.99 0.001")];

/// The articulation as MJCF at `path`, with its meshes as binary STL in millimetres in a
/// folder beside it, scaled to metres: every file's path and bytes, the MJCF last.
pub fn mjcf_files(a: &Articulation, path: &Path) -> Files {
    let (folder_name, folder) = mesh_folder(path);
    let used: HashSet<usize> = a.links.iter().flat_map(|l| &l.parts).map(|p| p.mesh).collect();
    let meshes: Vec<_> =
        a.meshes.iter().enumerate().filter(|(i, _)| used.contains(i)).map(|(_, m)| m).chain(&a.hulls).collect();
    let mut files: Files = meshes.iter().map(|m| (folder.join(format!("{}.stl", m.name)), stl(m))).collect();
    let mut x = String::new();
    let _ =
        writeln!(x, "<!-- Written by SolidDraft from the assembly {}. Lengths in metres. -->", xml_comment(&a.name));
    let _ = writeln!(x, "<mujoco model=\"{}\">", escape(&safe(&a.name)));
    // A link with no mass of its own takes one from its collision shapes only.
    let _ = writeln!(x, "  <compiler angle=\"radian\" autolimits=\"true\" inertiagrouprange=\"3 3\"/>");
    let _ = writeln!(x, "  <default>");
    // A coupling or a closed loop holds as its mates do. With MuJoCo's own softness a
    // finger of a few grams lags its partner by most of a millimetre.
    let [(solref, stiff), (solimp, firm)] = HELD;
    let _ = writeln!(x, "    <equality {solref}=\"{stiff}\" {solimp}=\"{firm}\"/>");
    let _ = writeln!(x, "    <default class=\"visual\">");
    let _ = writeln!(x, "      <geom type=\"mesh\" contype=\"0\" conaffinity=\"0\" group=\"2\"/>");
    let _ = writeln!(x, "    </default>");
    let _ = writeln!(x, "    <default class=\"collision\">");
    let _ = writeln!(x, "      <geom group=\"3\"/>");
    let _ = writeln!(x, "    </default>");
    let _ = writeln!(x, "  </default>");
    let _ = writeln!(x, "  <asset>");
    for m in &meshes {
        let file = escape(&format!("{folder_name}/{}.stl", m.name));
        let _ = writeln!(x, "    <mesh name=\"{}\" file=\"{file}\" scale=\"0.001 0.001 0.001\"/>", escape(&m.name));
    }
    let _ = writeln!(x, "  </asset>");
    let _ = writeln!(x, "  <worldbody>");
    for j in a.joints.iter().filter(|j| j.parent == 0) {
        body(&mut x, a, j.child, 2);
    }
    let _ = writeln!(x, "  </worldbody>");

    // Links a joint ties do not collide: MuJoCo leaves out only some of them itself.
    let tied: Vec<&ExportJoint> = a.joints.iter().chain(&a.loops).filter(|j| j.parent != 0).collect();
    if !tied.is_empty() {
        let _ = writeln!(x, "  <contact>");
        for j in tied {
            let _ = writeln!(x, "    <exclude body1=\"{}\" body2=\"{}\"/>", name(a, j.parent), name(a, j.child));
        }
        let _ = writeln!(x, "  </contact>");
    }
    let mut equality: Vec<String> = a.loops.iter().filter_map(|j| closing(a, j).ok()).flatten().collect();
    for j in &a.joints {
        if let Some((leader, k)) = &j.mimic {
            let pair = format!("joint1=\"{}\" joint2=\"{}\"", escape(&j.name), escape(leader));
            equality.push(format!("<joint {pair} polycoef=\"0 {} 0 0 0\"/>", num(*k)));
        }
        if let JointMotion::Screw { pitch } = j.motion {
            let pair = format!("joint1=\"{0}_advance\" joint2=\"{0}\"", escape(&j.name));
            equality.push(format!("<joint {pair} polycoef=\"0 {} 0 0 0\"/>", num(pitch * 0.001)));
        }
    }
    if !equality.is_empty() {
        let _ = writeln!(x, "  <equality>");
        for e in equality {
            let _ = writeln!(x, "    {e}");
        }
        let _ = writeln!(x, "  </equality>");
    }
    let _ = writeln!(x, "</mujoco>");
    files.push((path.to_path_buf(), overlay::apply(a, Format::Mjcf, &x).into_bytes()));
    files
}
