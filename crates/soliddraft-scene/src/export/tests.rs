//! Simulator values and additions on robots with every kind of joint, made here without an
//! assembly behind them. With `SD_ROBOT_PROOF` set to a folder, files are left there for each
//! format's own checker.

use std::path::Path;

use glam::{DMat4, DVec3};
use soliddraft_assembly::{CollisionShape, OccurrencePath, SimJoint, SimLink};

use super::collision::Frame;
use super::overlay::{self, Edited};
use super::values::{joint_at, joint_count};
use super::*;

const UNIVERSAL: JointMotion = JointMotion::Universal { second: [0.0, 1.0, 0.0] };
const SCREW: JointMotion = JointMotion::Screw { pitch: 1.0 };
const MOTIONS: [(&str, JointMotion); 8] = [
    ("turn", JointMotion::Revolute),
    ("slider", JointMotion::Prismatic),
    ("sleeve", JointMotion::Cylindrical),
    ("nut", SCREW),
    ("puck", JointMotion::Planar),
    ("cross", UNIVERSAL),
    ("ball", JointMotion::Ball),
    ("held", JointMotion::Fixed),
];

/// Where a link sits on another: along it, and apart from its other children.
fn step(parent: usize, child: usize) -> DMat4 {
    DMat4::from_translation(DVec3::new(0.0, 50.0 * (child as f64 - parent as f64 - 1.0), 50.0))
}

fn tie(a: &Articulation, motion: JointMotion, parent: usize, child: usize) -> ExportJoint {
    let kind = match motion {
        JointMotion::Revolute => JointKind::Continuous,
        JointMotion::Prismatic => JointKind::Prismatic,
        JointMotion::Planar => JointKind::Planar,
        JointMotion::Fixed => JointKind::Fixed,
        JointMotion::Ball => JointKind::Spherical,
        _ => JointKind::Other,
    };
    let end = |i: usize| if i == 0 { "base".to_owned() } else { i.to_string() };
    ExportJoint {
        id: format!("joint:{}~{}", end(parent), end(child)),
        name: format!("{}_joint", a.links[child].name),
        frame: step(parent, child),
        ..ExportJoint::tying(kind, motion, parent, child)
    }
}

/// Links in the order given, each a box of 1 kg moving so on the link of that number.
pub(super) fn robot(joints: &[(&str, JointMotion, usize)]) -> Articulation {
    let corners = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 20.0]].map(DVec3::from_array);
    let mesh = ExportMesh {
        name: "wedge".into(),
        positions: corners.to_vec(),
        triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        uvs: Vec::new(),
        faces: Vec::new(),
    };
    let base = Link { name: "base_link".into(), id: "link:base".into(), ..Link::default() };
    let mut a = Articulation {
        name: "Every joint".into(),
        document: "one".into(),
        links: vec![base],
        joints: Vec::new(),
        loops: Vec::new(),
        meshes: vec![mesh],
        hulls: Vec::new(),
        materials: Vec::new(),
        images: Vec::new(),
        notes: Vec::new(),
        checks: Vec::new(),
        extras: Vec::new(),
    };
    for &(name, motion, parent) in joints {
        let n = a.links.len();
        let path: OccurrencePath = n.to_string().parse().unwrap();
        let shape = Shape::Box { pose: Frame { at: [0.0; 3], turn: [0.0, 0.0, 0.0, 1.0] }, size: [20.0; 3] };
        let shapes = vec![shape];
        let collision = Collision { chosen: None, used: CollisionShape::Box, shapes, outside_mm: 0.0 };
        a.links.push(Link {
            id: format!("link:{n}"),
            name: name.into(),
            anchor: Some(path.clone()),
            parts: vec![LinkPart {
                path,
                name: name.into(),
                mesh: 0,
                visual: DMat4::IDENTITY,
                colour: None,
                material: None,
                collision,
            }],
            inertial: Some(Inertial {
                mass_kg: 1.0.into(),
                volume_mm3: 8000.0.into(),
                centre_mm: [0.0; 3],
                inertia_kg_mm2: [[70.0, 0.0, 0.0], [0.0, 70.0, 0.0], [0.0, 0.0, 70.0]],
            }),
            frame: a.links[parent].frame * step(parent, n),
            ..Link::default()
        });
        let j = tie(&a, motion, parent, n);
        a.joints.push(j);
    }
    a
}

/// Two hinges and a third link: an arm of `upper`, `fore` and `palm`.
fn arm() -> Articulation {
    robot(&[
        ("upper", JointMotion::Revolute, 0),
        ("fore", JointMotion::Revolute, 1),
        ("palm", JointMotion::Revolute, 2),
    ])
}

fn path(format: Format) -> &'static Path {
    Path::new(if format == Format::Mjcf { "robot.xml" } else { "robot.urdf" })
}

fn text(a: &Articulation, format: Format) -> String {
    written(a, format, path(format))
}

fn read(a: &Articulation, format: Format, text: &str) -> Result<Edited, String> {
    overlay::read(a, format, text, path(format))
}

/// Stores what a file changes, as the assembly does, and returns what was said of it.
fn keep(a: &mut Articulation, format: Format, text: &str) -> String {
    let edited = read(a, format, text).unwrap();
    for (i, SimLink { friction, extras, .. }) in edited.links {
        (a.links[i].values.friction, a.links[i].extras) = (friction, extras);
    }
    let tree = a.joints.len();
    for (k, record) in edited.joints {
        let j = if k < tree { &mut a.joints[k] } else { &mut a.loops[k - tree] };
        let SimJoint { effort, velocity, damping, friction, extras, .. } = record;
        (j.values, j.extras) = (JointValues { effort, velocity, damping, friction }, extras);
    }
    if let Some(file) = edited.file {
        a.extras = file;
    }
    edited.notes.join("\n")
}

/// `text` with `from` replaced once.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from} in {text}");
    text.replacen(from, to, 1)
}

/// `text` with `add` before the end of its root element.
fn append(text: &str, add: &str) -> String {
    let at = text.rfind("</").unwrap();
    format!("{}{add}{}", &text[..at], &text[at..])
}

/// The start tag that begins `open`.
fn tag<'a>(text: &'a str, open: &str) -> &'a str {
    let at = text.find(open).unwrap_or_else(|| panic!("no {open} in {text}"));
    &text[at..=at + text[at..].find('>').unwrap()]
}

/// The element that begins `open`, to its own end tag.
fn element<'a>(text: &'a str, open: &str) -> &'a str {
    let at = text.find(open).unwrap_or_else(|| panic!("no {open} in {text}"));
    let name = open[1..].split([' ', '>']).next().unwrap();
    let end = format!("</{name}>");
    &text[at..at + text[at..].find(&end).unwrap() + end.len()]
}

fn given(effort: f64, velocity: f64, damping: f64, friction: f64) -> JointValues {
    JointValues { effort: Some(effort), velocity: Some(velocity), damping: Some(damping), friction: Some(friction) }
}

fn proof(a: &Articulation, case: &str) {
    let Some(out) = std::env::var_os("SD_ROBOT_PROOF") else { return };
    for format in Format::ALL {
        let mut a = a.clone();
        let path = Path::new(&out).join(case).join(format!("{case}.{}", format.extension()));
        for (path, bytes) in files(&mut a, format, &path) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }
}

#[test]
fn a_file_changes_only_the_links_and_joints_it_holds() {
    let mut a = arm();
    a.joints[1].values = given(40.0, 2.0, 0.3, 0.1);
    a.joints[2].values.effort = Some(0.0);
    a.links[2].values.friction = vec![0.8];
    let motors =
        "<actuator><motor name=\"m1\" joint=\"upper_joint\"/><motor name=\"m2\" joint=\"fore_joint\"/></actuator>";
    let whole = append(&text(&a, Format::Mjcf), motors);
    keep(&mut a, Format::Mjcf, &whole);
    let added =
        "<gazebo><plugin name=\"p\"><joint_name>fore_joint</joint_name></plugin></gazebo><material name=\"red\"/>";
    let whole = append(&text(&a, Format::Urdf), added);
    keep(&mut a, Format::Urdf, &whole);

    // One joint of three.
    let urdf = "<robot name=\"r\"><joint name=\"palm_joint\" type=\"continuous\"><limit effort=\"7\" velocity=\"2\"/></joint></robot>";
    let edited = read(&a, Format::Urdf, urdf).unwrap();
    assert!(edited.links.is_empty() && edited.file.is_none(), "{:?} {:?}", edited.links, edited.file);
    let [(2, palm)] = edited.joints.as_slice() else { panic!("{:?}", edited.joints) };
    assert_eq!((palm.effort, palm.velocity), (Some(7.0), Some(2.0)));
    // The same in MJCF, with a motor of its own: the others stay.
    let mjcf = "<mujoco><worldbody><body name=\"palm\"><joint name=\"palm_joint\" damping=\"4\"/></body></worldbody>\
                <actuator><motor name=\"m3\" joint=\"palm_joint\"/></actuator></mujoco>";
    let mut b = a.clone();
    keep(&mut b, Format::Mjcf, mjcf);
    assert_eq!((b.joints[1].values, b.joints[2].values.damping), (a.joints[1].values, Some(4.0)));
    let out = text(&b, Format::Mjcf);
    assert!(["m1", "m2", "m3"].iter().all(|m| out.contains(&format!("name=\"{m}\""))), "{out}");
    assert_eq!(b.links[2].values.friction, [0.8]);

    // A file of another robot, and one with nothing in it.
    for (format, other) in [
        (Format::Urdf, "<robot name=\"other\"><link name=\"nothing_like_it\"/></robot>"),
        (Format::Urdf, "<robot name=\"other\"><link name=\"base_link\"/></robot>"),
        (Format::Mjcf, "<mujoco/>"),
    ] {
        let refused = read(&a, format, other).err().unwrap_or_else(|| panic!("{other} was read"));
        assert!(refused.contains("names none"), "{refused}");
    }
    // Another SolidDraft assembly numbers its parts the same way; its names are what counts.
    let mut other = robot(&[("leg", JointMotion::Revolute, 0), ("foot", JointMotion::Revolute, 1)]);
    other.document = "two".into();
    other.joints[1].values.effort = Some(9.0);
    for format in [Format::Urdf, Format::Mjcf] {
        assert!(read(&a, format, &text(&other, format)).is_err());
    }

    // Read straight back, nothing changes; a value taken out of a joint the file holds goes.
    for format in [Format::Urdf, Format::Mjcf] {
        let edited = read(&a, format, &text(&a, format)).unwrap();
        assert!(
            edited.links.is_empty() && edited.joints.is_empty() && edited.file.is_none() && edited.notes.is_empty()
        );
    }
    let taken = swap(&text(&a, Format::Urdf), "damping=\"0.3\"", "");
    let said = keep(&mut a, Format::Urdf, &taken);
    assert_eq!(a.joints[1].values.damping, None);
    assert!(said.contains("damping of fore_joint"), "{said}");
}

#[test]
fn only_what_names_something_gone_is_left_out() {
    let mut a = arm();
    let urdf = append(
        &text(&a, Format::Urdf),
        "<ros2_control name=\"arm\" type=\"system\"><joint name=\"upper_joint\"/><joint name=\"fore_joint\"/>\
         <joint name=\"palm_joint\"/></ros2_control>\
         <transmission name=\"wrist\"><type>simple</type><joint name=\"palm_joint\"/></transmission>\
         <link name=\"camera\"/><joint name=\"camera_joint\" type=\"fixed\"><parent link=\"palm\"/><child link=\"camera\"/></joint>\
         <gazebo><plugin name=\"drive\"><leftJoint>upper_joint</leftJoint><rightJoint>palm_joint</rightJoint></plugin></gazebo>",
    );
    keep(&mut a, Format::Urdf, &urdf);
    let mjcf = text(&a, Format::Mjcf);
    let mjcf = swap(&mjcf, "<joint name=\"palm_joint\"", "<site name=\"tip\"/><joint name=\"palm_joint\"");
    let mjcf = append(
        &mjcf,
        "<tendon><fixed name=\"pull\"><joint joint=\"palm_joint\" coef=\"1\"/></fixed>\
         <fixed name=\"both\"><joint joint=\"fore_joint\" coef=\"1\"/><joint joint=\"palm_joint\" coef=\"1\"/></fixed></tendon>\
         <actuator><motor name=\"m1\" joint=\"upper_joint\"/><motor name=\"m3\" joint=\"palm_joint\"/>\
         <motor name=\"mt\" tendon=\"pull\"/></actuator>\
         <sensor><jointpos joint=\"fore_joint\"/><jointpos joint=\"palm_joint\"/><touch site=\"tip\"/></sensor>",
    );
    keep(&mut a, Format::Mjcf, &mjcf);
    proof(&a, "additions");
    for format in [Format::Urdf, Format::Mjcf] {
        assert!(!format_notes(&a, format).join("\n").contains("left out: "), "{:?}", format_notes(&a, format));
    }

    // The palm goes, with its joint and what was added to it.
    a.links.pop();
    a.joints.pop();
    let urdf = text(&a, Format::Urdf);
    for kept in
        ["<ros2_control name=\"arm\"", "<joint name=\"upper_joint\"/>", "<joint name=\"fore_joint\"/>", "leftJoint"]
    {
        assert!(urdf.contains(kept), "{kept}: {urdf}");
    }
    for gone in ["palm", "{sd:", "wrist", "camera", "rightJoint"] {
        assert!(!urdf.contains(gone), "{gone}: {urdf}");
    }
    let mjcf = text(&a, Format::Mjcf);
    for kept in ["m1", "both", "<jointpos joint=\"fore_joint\"/>", "<joint joint=\"fore_joint\" coef=\"1\"/>"] {
        assert!(mjcf.contains(kept), "{kept}: {mjcf}");
    }
    for gone in ["palm", "{sd:", "m3", "mt", "pull", "tip"] {
        assert!(!mjcf.contains(gone), "{gone}: {mjcf}");
    }
    let said = format_notes(&a, Format::Urdf).join("\n");
    assert!(said.contains("joint of ros2_control arm") && said.contains("camera"), "{said}");
    assert!(format_notes(&a, Format::Mjcf).join("\n").contains("motor m3 of actuator"));
    proof(&a, "additions_after");

    // Reading that export back does not make the loss last: with the palm back, all is.
    let held = a.extras.clone();
    for format in [Format::Urdf, Format::Mjcf] {
        let again = text(&a, format);
        keep(&mut a, format, &again);
        assert_eq!(a.extras, held);
    }
    // Nor does an edit elsewhere in it.
    let again = append(&text(&a, Format::Urdf), "<material name=\"red\"/>");
    keep(&mut a, Format::Urdf, &again);
    let whole = arm();
    a.links.push(whole.links[3].clone());
    a.joints.push(whole.joints[2].clone());
    let urdf = text(&a, Format::Urdf);
    assert!(urdf.contains("rightJoint") && urdf.contains("camera_joint") && urdf.contains("\"red\""), "{urdf}");
}

#[test]
fn zero_effort_is_a_limit_in_mjcf() {
    let mut a = arm();
    a.joints[0].values.effort = Some(0.0);
    let mjcf = text(&a, Format::Mjcf);
    assert!(
        tag(&mjcf, "<joint name=\"upper_joint\"").contains("actuatorfrcrange=\"-0.000000001 0.000000001\""),
        "{mjcf}"
    );
    let mut b = arm();
    keep(&mut b, Format::Mjcf, &mjcf);
    assert_eq!(b.joints[0].values.effort, Some(0.0));
    proof(&a, "no_effort");
}

#[test]
fn added_elements_that_name_the_same_things_stay_apart() {
    let mut a = arm();
    let close = tie(&a, JointMotion::Revolute, 1, 3);
    a.loops.push(ExportJoint { name: "closing".into(), ..close });
    let own = text(&a, Format::Mjcf);
    let pair = "<connect body1=\"upper\" body2=\"palm\"";
    let add = format!("{pair} anchor=\"0.1 0 0\"/>{pair} anchor=\"0.2 0 0\"/>");
    // Before the model's own two of the same bodies, and after them.
    for at in ["<equality>", "</equality>"] {
        let edited = own.replace(at, &if at.starts_with("</") { format!("{add}{at}") } else { format!("{at}{add}") });
        let mut b = a.clone();
        assert_eq!(keep(&mut b, Format::Mjcf, &edited), "");
        let out = text(&b, Format::Mjcf);
        assert_eq!(out.matches(pair).count(), 4, "{out}");
        assert!(out.contains("0.1 0 0") && out.contains("0.2 0 0"), "{out}");
        proof(&b, "same_names");
    }
}

#[test]
fn what_was_added_to_a_model_element_goes_with_it() {
    let mut a = arm();
    for (name, child) in [("to_fore", 2), ("to_palm", 3)] {
        let j = tie(&a, JointMotion::Revolute, 1, child);
        a.loops.push(ExportJoint { name: name.into(), id: format!("joint:{name}"), ..j });
    }
    let own = text(&a, Format::Mjcf);
    let pair = "<connect body1=\"upper\" body2=\"palm\"";
    keep(&mut a, Format::Mjcf, &own.replace(pair, &format!("{pair} solref=\"0.01 1\"")));
    assert_eq!(text(&a, Format::Mjcf).matches("solref=\"0.01 1\"").count(), 2);
    // The other loop's constraints are of one of the same bodies, and take nothing.
    a.links.pop();
    a.joints.pop();
    a.loops.pop();
    let out = text(&a, Format::Mjcf);
    assert!(out.contains("body2=\"fore\" anchor") && !out.contains("solref=\"0.01 1\""), "{out}");
}

#[test]
fn a_files_own_softness_of_equality_constraints_stands_in_the_exports_place() {
    let mut a = arm();
    let own = text(&a, Format::Mjcf);
    assert!(own.contains("<equality solref=\"0.004 1\""), "{own}");
    assert_eq!(keep(&mut a, Format::Mjcf, &own), "");
    assert!(a.extras.is_empty(), "{:?}", a.extras);
    assert_eq!(keep(&mut a, Format::Mjcf, &swap(&own, "0.004 1", "0.02 1")), "");
    let out = text(&a, Format::Mjcf);
    assert!(out.contains("solref=\"0.02 1\"") && !out.contains("0.004 1"), "{out}");
    assert_eq!(out.matches("<equality solref").count(), 1, "{out}");
}

#[test]
fn a_default_class_leaves_its_values_and_the_models_to_each_joint() {
    let mut a = arm();
    let own = text(&a, Format::Mjcf);
    let class = "<default><joint damping=\"1\" armature=\"0.01\" range=\"-1 1\"/><geom friction=\"0.4\"/>";
    let said = keep(&mut a, Format::Mjcf, &swap(&own, "<default>", class));
    assert!(said.contains("fore_joint: joint range"), "{said}");
    assert!(a.joints.iter().all(|j| j.values.damping == Some(1.0)));
    assert!(a.links[1..].iter().all(|l| l.values.friction == [0.4]));
    a.joints[1].values.damping = None;
    a.links[1].values.friction.clear();
    let out = text(&a, Format::Mjcf);
    assert_eq!((out.matches("damping=").count(), out.matches("friction=").count()), (2, 2), "{out}");
    assert!(out.contains("<joint armature=\"0.01\"/>") && !out.contains("range=\"-1 1\""), "{out}");
}

#[test]
fn a_limit_the_user_writes_is_theirs_where_the_export_had_none() {
    let mut a = arm();
    let own = text(&a, Format::Urdf);
    let open = tag(&own, "<joint name=\"fore_joint\"").to_owned();
    let edited = swap(&own, &open, &format!("{open}<limit effort=\"100\" velocity=\"1\"/>"));
    assert_eq!(keep(&mut a, Format::Urdf, &edited), "");
    assert_eq!((a.joints[1].values.effort, a.joints[1].values.velocity), (Some(100.0), Some(1.0)));
    // A slide has a limit in the export, with these numbers only to fill it.
    let mut b = robot(&[("slider", JointMotion::Prismatic, 0)]);
    let own = text(&b, Format::Urdf);
    keep(&mut b, Format::Urdf, &own);
    assert_eq!(b.joints[0].values, JointValues::default());
}

/// Whether `text` gives the joint called `name` the value `which`, 40 for effort and so on.
fn has(format: Format, text: &str, name: &str, which: Quantity) -> bool {
    let said = |at: &str, words: [&str; 4]| at.contains(words[Quantity::ALL.iter().position(|q| *q == which).unwrap()]);
    match format {
        Format::Urdf => said(
            element(text, &format!("<joint name=\"{name}\"")),
            ["effort=\"40\"", "velocity=\"3\"", "damping=\"0.25\"", "friction=\"0.125\""],
        ),
        Format::Mjcf => {
            let speed = format!("<numeric name=\"soliddraft_velocity_{name}\" data=\"3\"/>");
            let open = format!("<joint name=\"{name}\"");
            let at = if text.contains(&open) { tag(text, &open) } else { "" };
            let effort = "actuatorfrcrange=\"-40 40\"";
            (which == Quantity::Velocity && text.contains(&speed))
                || said(at, [effort, "\n", "damping=\"0.25\"", "frictionloss=\"0.125\""])
        }
        Format::Sdf => said(
            element(text, &format!("<joint name=\"{name}\"")),
            ["<effort>40<", "<velocity>3<", "<damping>0.25<", "<friction>0.125<"],
        ),
        Format::Usd => {
            let at = text.find(&format!(" \"{name}\"")).map_or("", |at| &text[at..]);
            let at = &at[..at.find("\n        }").unwrap_or(0)];
            said(at, ["maxForce = 40", "maxJointVelocity = ", "physics:damping = 0.", "dynamicFrictionEffort = 0.125"])
        }
    }
}

#[test]
fn every_stored_value_is_in_the_file_or_named_as_left_out() {
    // Each kind of joint, in the tree and closing a loop.
    let tree: Vec<_> = MOTIONS.iter().map(|&(name, motion)| (name, motion, 0)).collect();
    let mut a = robot(&tree);
    for (i, &(name, motion)) in MOTIONS.iter().enumerate() {
        let j = tie(&a, motion, i + 1, (i + 1) % MOTIONS.len() + 1);
        a.loops.push(ExportJoint { name: format!("{name}_loop"), id: format!("joint:loop{i}~x"), ..j });
    }
    for j in a.joints.iter_mut().chain(&mut a.loops) {
        j.values = given(40.0, 3.0, 0.25, 0.125);
    }
    a.links[1].values.friction = vec![0.5, 0.01, 0.001];
    a.links[2].values.friction = vec![0.5];
    a.links[2].parts[0].collision.shapes.clear();
    for format in Format::ALL {
        let out = text(&a, format);
        for k in 0..joint_count(&a) {
            let name = &joint_at(&a, k).name;
            for which in Quantity::ALL {
                let there = out.contains(&format!("\"{name}\"")) && has(format, &out, name, which);
                assert_eq!(there, carry::holds(&a, format, k, which), "{format:?} {name} {}: {out}", which.name());
            }
        }
        // The note lists every one the table has no place for.
        for k in 0..joint_count(&a) {
            let mut one = a.clone();
            let own = joint_at(&a, k).name.clone();
            let others = one.joints.iter_mut().chain(&mut one.loops).filter(|j| j.name != own);
            others.for_each(|j| j.values = JointValues::default());
            one.links.iter_mut().for_each(|l| l.values.friction.clear());
            let said = carry::notes(&one, format).unwrap_or_default();
            for which in Quantity::ALL {
                assert_eq!(
                    said.contains(which.name()),
                    !carry::holds(&a, format, k, which),
                    "{format:?} {own}: {said}"
                );
            }
        }
    }
    let said = |format| format_notes(&a, format).join("\n");
    let mut b = a.clone();
    b.joints.iter_mut().chain(&mut b.loops).for_each(|j| j.values = JointValues::default());
    assert!(carry::notes(&b, Format::Mjcf).unwrap().contains("friction of slider"));
    assert!(carry::notes(&b, Format::Urdf).unwrap().contains("torsional friction, rolling friction of turn"));
    // The sleeve's slide has a drive and no stored effort.
    assert!(said(Format::Usd).contains("placeholder drive force"), "{}", said(Format::Usd));
    proof(&a, "every_loop");
    a.loops.clear();
    proof(&a, "every_joint");
}

#[test]
fn a_universal_joint_keeps_what_each_turn_says() {
    let mut a = robot(&[("cross", UNIVERSAL, 0)]);
    a.joints[0].values.damping = Some(0.3);
    let own = text(&a, Format::Mjcf);
    let second = tag(&own, "<joint name=\"cross_joint_second\"").to_owned();
    assert!(second.contains("damping=\"0.3\""), "{second}");
    let edited = swap(&own, &second, &second.replace("0.3", "0.9"));
    keep(&mut a, Format::Mjcf, &edited);
    let out = text(&a, Format::Mjcf);
    assert!(tag(&out, "<joint name=\"cross_joint\"").contains("damping=\"0.3\""), "{out}");
    assert!(tag(&out, "<joint name=\"cross_joint_second\"").contains("damping=\"0.9\""), "{out}");
    let again = read(&a, Format::Mjcf, &out).unwrap();
    assert!(again.joints.is_empty(), "{:?}", again.joints);
    // One that has lost it has none.
    let without = swap(&out, " damping=\"0.9\"", "");
    keep(&mut a, Format::Mjcf, &without);
    let out = text(&a, Format::Mjcf);
    assert!(tag(&out, "<joint name=\"cross_joint_second\"").contains("damping=\"0\""), "{out}");
}

#[test]
fn openusd_has_joint_friction_as_an_effort_on_its_axis() {
    let mut a = robot(&[("turn", JointMotion::Revolute, 0), ("sleeve", JointMotion::Cylindrical, 1)]);
    a.joints.iter_mut().for_each(|j| j.values = given(40.0, 1.0, 0.25, 0.125));
    let out = text(&a, Format::Usd);
    for (axis, api) in [("angular", 1), ("rotX", 1), ("transX", 0)] {
        assert_eq!(out.matches(&format!("\"PhysxJointAxisAPI:{axis}\"")).count(), api, "{out}");
        for of in ["static", "dynamic"] {
            let line = format!("float physxJointAxis:{axis}:{of}FrictionEffort = 0.125");
            assert_eq!(out.matches(&line).count(), api, "{line}: {out}");
        }
    }
    // Degrees a second.
    assert!(out.contains("physxJointAxis:rotX:maxJointVelocity = 57.29577951308232"), "{out}");
    assert!(!out.contains("physxJoint:"), "{out}");
}

#[test]
fn names_inside_additions_follow_a_rename() {
    let mut a = arm();
    let urdf = append(
        &text(&a, Format::Urdf),
        "<gazebo reference=\"palm_joint\"><implicitSpringDamper>1</implicitSpringDamper></gazebo>\
         <gazebo><plugin name=\"p\"><leftJoint>palm_joint</leftJoint><robotBaseFrame>palm</robotBaseFrame>\
         <joints>fore_joint, palm_joint</joints><param name=\"tip_link\">palm</param><topic>palm</topic></plugin></gazebo>",
    );
    keep(&mut a, Format::Urdf, &urdf);
    let mjcf = append(
        &text(&a, Format::Mjcf),
        "<actuator><motor name=\"m\" jointinparent=\"palm_joint\"/></actuator>\
         <sensor><framepos objtype=\"body\" objname=\"palm\" reftype=\"body\" refname=\"palm\"/></sensor>",
    );
    keep(&mut a, Format::Mjcf, &mjcf);
    a.links[3].name = "hand".into();
    a.joints[2].name = "hand_joint".into();
    let urdf = text(&a, Format::Urdf);
    for now in [
        "<gazebo reference=\"hand_joint\">",
        "<leftJoint>hand_joint</leftJoint>",
        "<robotBaseFrame>hand</robotBaseFrame>",
        "<joints>fore_joint, hand_joint</joints>",
        "<param name=\"tip_link\">hand</param>",
        // Not under a name that says it is a link.
        "<topic>palm</topic>",
    ] {
        assert!(urdf.contains(now), "{now}: {urdf}");
    }
    let mjcf = text(&a, Format::Mjcf);
    assert!(mjcf.contains("jointinparent=\"hand_joint\"") && mjcf.contains("refname=\"hand\""), "{mjcf}");
    assert!(!mjcf.contains("palm"), "{mjcf}");
}

#[test]
fn what_the_model_decides_is_not_kept_where_the_export_had_none() {
    let mut a = arm();
    a.links[1].inertial = None;
    let own = text(&a, Format::Urdf);
    let link = tag(&own, "<link name=\"upper\"").to_owned();
    let joint = tag(&own, "<joint name=\"fore_joint\"").to_owned();
    let edited =
        swap(&own, &link, &format!("{link}<inertial><mass value=\"9\"/></inertial><sensor name=\"s\" type=\"ray\"/>"));
    let more = "<mimic joint=\"upper_joint\"/><limit lower=\"-1\" upper=\"1\" effort=\"5\" velocity=\"6\"/>";
    let edited = swap(&edited, &joint, &format!("{joint}{more}"));
    let said = keep(&mut a, Format::Urdf, &edited);
    for what in ["inertial", "mimic", "limit lower", "limit upper"] {
        assert!(said.contains(what), "{what}: {said}");
    }
    let out = text(&a, Format::Urdf);
    assert!(!out.contains("<mass value=\"9\"") && !out.contains("mimic") && !out.contains("lower="), "{out}");
    assert!(out.contains("<sensor name=\"s\" type=\"ray\"/>") && out.contains("effort=\"5\""), "{out}");

    let own = text(&a, Format::Mjcf);
    let body = tag(&own, "<body name=\"upper\"").to_owned();
    let edited = swap(&own, &body, &format!("{body}<inertial pos=\"0 0 0\" mass=\"9\" diaginertia=\"1 1 1\"/>"));
    let edited = swap(&edited, "<compiler ", "<compiler settotalmass=\"50\" ");
    let said = keep(&mut a, Format::Mjcf, &edited);
    assert!(said.contains("inertial") && said.contains("settotalmass"), "{said}");
    let out = text(&a, Format::Mjcf);
    assert!(!out.contains("mass=\"9\"") && !out.contains("settotalmass"), "{out}");
}

#[test]
fn a_long_chain_exports_and_reads_back() {
    let names: Vec<String> = (0..300).map(|i| format!("l{i}")).collect();
    let links: Vec<_> = names.iter().enumerate().map(|(i, n)| (n.as_str(), JointMotion::Revolute, i)).collect();
    let mut a = robot(&links);
    for format in Format::ALL {
        assert!(text(&a, format).contains("l299"), "{format:?}");
    }
    let own = text(&a, Format::Mjcf);
    let last = tag(&own, "<joint name=\"l299_joint\"").to_owned();
    keep(&mut a, Format::Mjcf, &swap(&own, &last, &last.replace("/>", " damping=\"2\"/>")));
    assert_eq!(a.joints[299].values.damping, Some(2.0));
    // A file that nests far past the robot is still refused.
    let deep = format!("<mujoco>{}{}</mujoco>", "<a>".repeat(5000), "</a>".repeat(5000));
    assert!(read(&a, Format::Mjcf, &deep).err().unwrap().contains("too deeply"));
}

#[test]
fn a_planar_joints_values_stay_out_of_a_urdf() {
    let mut a = robot(&[("puck", JointMotion::Planar, 0)]);
    a.joints[0].values = given(40.0, 3.0, 0.25, 0.125);
    let out = text(&a, Format::Urdf);
    let joint = element(&out, "<joint name=\"puck_joint\"");
    assert!(!joint.contains("limit") && !joint.contains("dynamics"), "{joint}");
    let said = format_notes(&a, Format::Urdf).join("\n");
    assert!(said.contains("effort, velocity, damping, friction of puck_joint"), "{said}");
    // What a file says there is of its slides: kept as an addition, and the turn's values too.
    let open = tag(&out, "<joint name=\"puck_joint\"").to_owned();
    keep(&mut a, Format::Urdf, &swap(&out, &open, &format!("{open}<dynamics damping=\"9\"/>")));
    assert_eq!(a.joints[0].values, given(40.0, 3.0, 0.25, 0.125));
    assert!(text(&a, Format::Urdf).contains("<dynamics damping=\"9\"/>"));
}
