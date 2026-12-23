//! A robot arm and gripper made for this test, exported: a base, an upper arm, a forearm
//! and a rod that close a parallelogram, a wrist with stops, a palm with a cap locked to
//! it, and two fingers, one sliding between limits and one coupled to it. All lengths are
//! millimetres and every part is aluminium 6061-T6.
//!
//! With `SD_ROBOT_PROOF` set to a folder, the four formats and what the assembly says of
//! them (`expected.json`) are left there for each format's own checker.

use std::f64::consts::FRAC_PI_2;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource,
    OccurrencePath, OpenOptions, Placement, Step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::{Catalog, MaterialId};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};
use soliddraft_scene::JointKind;
use soliddraft_scene::export::{self, Articulation, Format, JointMotion, Level, Weigh};

/// kg/mm³ of aluminium 6061-T6.
const DENSITY: f64 = 2713.0e-9;

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn weigh<R>(f: impl FnOnce(&Weigh) -> R) -> R {
    let source = KernelSource::new(kernel());
    f(&Weigh { source: &source, measure: &|k, b| k.mass_properties(b).map_err(|e| e.to_string()) })
}

enum Profile {
    /// Centre and size.
    Rectangle([f64; 2], [f64; 2]),
    /// Centre and diameter.
    Circle([f64; 2], f64),
}

/// A part from `z` up by `height`: its outline, then holes 8 mm across at `holes`.
fn part(path: &Path, z: f64, height: f64, outline: Profile, holes: &[f64], material: bool) {
    let mut doc = Document::new("Part", kernel());
    let add = |doc: &mut Document, kind| {
        doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
            .unwrap()
            .created
            .unwrap()
    };
    let extrude = |doc: &mut Document, profile: Profile, operation| {
        let mut sketch = Sketch::new();
        match profile {
            Profile::Rectangle([x, y], [w, h]) => sketch.rectangle(P2::new(x, y), w, h).map(drop).unwrap(),
            Profile::Circle([x, y], d) => sketch.circle_at(P2::new(x, y), d).map(drop).unwrap(),
        }
        solve(&mut sketch, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: z };
        let s = add(doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(
            doc,
            FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature: s },
                operation,
                end: EndCondition::Blind { depth: height },
                reverse: false,
                options: Default::default(),
            }),
        );
    };
    extrude(&mut doc, outline, ExtrudeOp::Boss);
    for &x in holes {
        extrude(&mut doc, Profile::Circle([x, 0.0], 8.0), ExtrudeOp::Cut);
    }
    if material {
        let catalog = Catalog::built_in();
        let (_, aluminium) = catalog.material(&MaterialId("aluminium-6061-t6".into())).unwrap();
        doc.execute(Command::SetMaterial {
            material: Some(aluminium.clone()),
            default_appearance: None,
            scope: Default::default(),
        })
        .unwrap();
    }
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

/// The bore the `n`th cut left.
fn bore(component: ComponentId, n: usize) -> EndpointSelector {
    EndpointSelector {
        path: component.into(),
        face: FaceSelector::Generator {
            feature: format!("Cut-Extrude{n}"),
            generator: GeneratorChoice::Side,
            normal: None,
        },
    }
}

fn plane(component: ComponentId, name: &str) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::Plane(name.into()) }
}

fn occurrence(id: ComponentId) -> OccurrencePath {
    OccurrencePath::root().child(Step::component(id))
}

struct Rig {
    doc: AssemblyDocument,
    dir: PathBuf,
    file: PathBuf,
}

fn rig(dir: PathBuf) -> Rig {
    let file = dir.join("arm.dwasm");
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Arm", options);
    doc.save(Some(&file)).unwrap();
    let insert = |doc: &mut AssemblyDocument, name: &str, at: [f64; 2], turned: bool| {
        let turn = if turned { DQuat::from_rotation_z(FRAC_PI_2) } else { DQuat::IDENTITY };
        let placement = Placement::new(turn, DVec3::new(at[0], at[1], 0.0));
        let id = doc.insert(reference(&file, &dir.join(format!("{name}.dwprt"))), placement).unwrap();
        doc.rename(id, Some(name.into())).unwrap();
        id
    };
    let make = |name: &str, z, height, outline, holes: &[f64]| {
        part(&dir.join(format!("{name}.dwprt")), z, height, outline, holes, true);
    };
    use Profile::{Circle, Rectangle};
    make("base", 0.0, 20.0, Rectangle([15.0, 0.0], [60.0, 30.0]), &[0.0, 30.0]);
    make("upper", 20.0, 10.0, Rectangle([50.0, 0.0], [120.0, 20.0]), &[0.0, 100.0]);
    make("forearm", 30.0, 10.0, Rectangle([40.0, 0.0], [100.0, 20.0]), &[0.0, 30.0, 80.0]);
    make("rod", 40.0, 10.0, Rectangle([50.0, 0.0], [120.0, 12.0]), &[0.0, 100.0]);
    make("palm", 40.0, 10.0, Rectangle([0.0, 0.0], [20.0, 60.0]), &[0.0]);
    make("cap", 50.0, 4.0, Circle([0.0, 0.0], 10.0), &[]);
    make("finger", 50.0, 20.0, Rectangle([0.0, 0.0], [10.0, 8.0]), &[]);
    let base = insert(&mut doc, "base", [0.0, 0.0], false);
    let upper = insert(&mut doc, "upper", [0.0, 0.0], true);
    let forearm = insert(&mut doc, "forearm", [0.0, 100.0], false);
    let rod = insert(&mut doc, "rod", [30.0, 0.0], true);
    let palm = insert(&mut doc, "palm", [80.0, 100.0], false);
    let cap = insert(&mut doc, "cap", [80.0, 100.0], false);
    let finger = |doc: &mut AssemblyDocument, name: &str, y: f64| {
        let placement = Placement::translation(DVec3::new(80.0, y, 0.0));
        let id = doc.insert(reference(&file, &dir.join("finger.dwprt")), placement).unwrap();
        doc.rename(id, Some(name.into())).unwrap();
        id
    };
    let left = finger(&mut doc, "left", 115.0);
    let right = finger(&mut doc, "right", 85.0);
    doc.finish_loading();

    doc.mate_origin("Ground", base, true, false).unwrap();
    let aligned = [Alignment::Aligned; 2];
    for (name, (a, i), (b, j), stops) in [
        ("Shoulder", (base, 1), (upper, 1), None),
        ("Elbow", (upper, 2), (forearm, 1), None),
        ("Rod foot", (base, 2), (rod, 1), None),
        ("Rod head", (forearm, 2), (rod, 2), None),
        ("Wrist", (forearm, 3), (palm, 1), Some([-90.0, 90.0])),
    ] {
        let tops = [plane(a, "Top plane"), plane(b, "Top plane")];
        doc.mate_hinge_limited(name, [&bore(a, i), &bore(b, j)], [&tops[0], &tops[1]], aligned, stops, false)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    doc.mate_lock("Cap", palm, cap, false).unwrap();
    for (side, id) in [("left", left), ("right", right)] {
        for datum in ["Top plane", "Right plane"] {
            let name = format!("{side} {datum}");
            doc.mate_coincident(&name, &plane(palm, datum), &plane(id, datum), Alignment::Aligned, false).unwrap();
        }
    }
    let front = |id| plane(id, "Front plane");
    doc.mate_limit_distance("Grip", &front(palm), &front(left), ["-25 mm", "-5 mm"], Alignment::Aligned, false)
        .unwrap();
    let from = Some(occurrence(palm));
    doc.mate_linear_coupler("Sync", &front(left), &front(right), [from.clone(), from], [1.0, 1.0], true, false)
        .unwrap();
    doc.finish_loading();
    doc.save(None).unwrap();
    Rig { doc, dir, file }
}

fn link<'a>(a: &'a Articulation, name: &str) -> (usize, &'a export::Link) {
    a.links.iter().enumerate().find(|(_, l)| l.name == name).unwrap_or_else(|| panic!("no link {name}"))
}

/// The joint that moves `name`, and where it sits in the assembly.
fn joint<'a>(a: &'a Articulation, name: &str) -> (&'a export::ExportJoint, DVec3) {
    let (i, _) = link(a, name);
    let j = a.joints.iter().find(|j| j.child == i).unwrap();
    (j, (a.links[j.parent].frame * j.frame).w_axis.truncate())
}

fn near(a: DVec3, b: [f64; 3], what: &str) {
    assert!(a.distance(DVec3::from_array(b)) < 1e-6, "{what}: {a} is not {b:?}");
}

/// Where each moving joint of the arm is in the assembly, on the plane z = 0.
const PIVOTS: [(&str, [f64; 2]); 5] = [
    ("base/upper", [0.0, 0.0]),
    ("upper/forearm", [0.0, 100.0]),
    ("base/rod", [30.0, 0.0]),
    ("forearm/rod", [30.0, 100.0]),
    ("forearm/palm", [80.0, 100.0]),
];

fn between(a: &Articulation, x: usize, y: usize) -> String {
    let mut names = [&a.links[x].name, &a.links[y].name];
    let order = ["base", "upper", "forearm", "rod", "palm"];
    names.sort_by_key(|n| order.iter().position(|o| o == n));
    format!("{}/{}", names[0], names[1])
}

#[test]
fn an_arm_and_gripper_export_with_their_joints_masses_and_collision_shapes() {
    let proof = std::env::var_os("SD_ROBOT_PROOF").map(PathBuf::from);
    let dir = std::env::temp_dir().join(format!("soliddraft-robot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Rig { mut doc, dir, file } = rig(dir);

    let a = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let report = a.report().join("\n");
    assert_eq!(a.checks, [], "{report}");

    // Links: the cap is one body with the palm.
    let names: Vec<&str> = a.links.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["base_link", "base", "upper", "forearm", "rod", "palm", "left", "right"], "{report}");
    let cap: Vec<&str> = link(&a, "palm").1.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(cap, ["palm", "cap"]);

    // Joints: every pivot where the bores are, a parallelogram cut at one of them.
    assert_eq!(a.loops.len(), 1, "{report}");
    let mut pivots: Vec<(String, DVec3)> = a
        .joints
        .iter()
        .chain(&a.loops)
        .filter(|j| j.motion == JointMotion::Revolute)
        .map(|j| (between(&a, j.parent, j.child), (a.links[j.parent].frame * j.frame).w_axis.truncate()))
        .collect();
    pivots.sort_by(|x, y| x.0.cmp(&y.0));
    let mut expected = PIVOTS;
    expected.sort_by(|x, y| x.0.cmp(y.0));
    assert_eq!(pivots.len(), 5, "{report}");
    for ((name, at), (want, [x, y])) in pivots.iter().zip(expected) {
        assert_eq!(name, want);
        near(DVec3::new(at.x, at.y, 0.0), [x, y, 0.0], name);
    }
    let (wrist, _) = joint(&a, "palm");
    assert_eq!(wrist.kind, JointKind::Revolute);
    let [lo, hi] = wrist.limits.unwrap();
    assert!((lo + 90.0).abs() < 1e-6 && (hi - 90.0).abs() < 1e-6, "{lo} {hi}");
    let (grip, _) = joint(&a, "left");
    assert_eq!((grip.kind, grip.axis), (JointKind::Prismatic, [0.0, 1.0, 0.0]), "{report}");
    let [lo, hi] = grip.limits.unwrap();
    assert!((lo + 10.0).abs() < 1e-6 && (hi - 10.0).abs() < 1e-6, "{lo} {hi}");
    let (follower, _) = joint(&a, "right");
    assert_eq!(follower.mimic, Some((grip.name.clone(), -1.0)), "{report}");

    // Mass: the links add up to the assembly's own report, and a finger is a block.
    let whole = weigh(|w| doc.mass_report(w.source, w.measure)).mass.unwrap();
    let total: f64 = a.links.iter().filter_map(|l| l.inertial.map(|i| i.mass_kg)).sum();
    assert!((total - whole.mass_kg).abs() < 1e-12, "{total} {}", whole.mass_kg);
    let (_, left) = link(&a, "left");
    let i = left.inertial.unwrap();
    let m = 10.0 * 8.0 * 20.0 * DENSITY;
    assert!((i.mass_kg - m).abs() < 1e-9, "{} {m}", i.mass_kg);
    near(left.frame.transform_point3(DVec3::from_array(i.centre_mm)), [80.0, 115.0, 60.0], "the finger's centre");
    // The link's X is the slide, the assembly's Y.
    let about = |a: f64, b: f64| m * (a * a + b * b) / 12.0;
    for (axis, want) in [(0, about(10.0, 20.0)), (1, about(8.0, 20.0)), (2, about(10.0, 8.0))] {
        let got = i.inertia_kg_mm2[axis][axis];
        assert!((got - want).abs() < 1e-9, "axis {axis}: {got} {want} {:?}", i.inertia_kg_mm2);
    }

    // Collision shapes: a box, a cylinder, and a chosen one in place of the automatic.
    let used = |a: &Articulation, l: &str, p: usize| export::collision::words(link(a, l).1.parts[p].collision.used);
    assert_eq!((used(&a, "left", 0), used(&a, "palm", 1)), ("box", "cylinder"), "{report}");
    let finger = link(&a, "left").1.parts[0].path.clone();
    doc.set_collision_shape(&finger, export::collision::choice("cylinder").unwrap()).unwrap();
    let chosen = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    assert_eq!(used(&chosen, "left", 0), "cylinder");
    doc.save(None).unwrap();
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    };
    let reopened = AssemblyDocument::open(&file, options).unwrap();
    assert_eq!(reopened.assembly().format, "soliddraft-assembly/6");
    assert_eq!(reopened.collision_shape(&finger), export::collision::choice("cylinder").unwrap());
    assert!(doc.undo());
    assert_eq!(doc.collision_shape(&finger), None);

    // All four write from the one model.
    let out = proof.clone().unwrap_or_else(|| dir.join("out"));
    let mut said = Vec::new();
    for format in Format::ALL {
        let path = out.join(format!("arm.{}", format.extension()));
        let (written, files) = weigh(|w| export::export(&mut doc, &path, w)).unwrap();
        assert_eq!(files.last(), Some(&path));
        said.push((std::fs::read_to_string(&path).unwrap(), written.notes.join("\n")));
    }
    let [(urdf, urdf_notes), (mjcf, _), (sdf, _), (usd, _)] = said.try_into().unwrap();
    assert!(urdf_notes.contains("URDF has no closed loops"), "{urdf_notes}");
    assert_eq!(urdf.matches("<joint ").count(), a.joints.len());
    assert_eq!(mjcf.matches("<connect ").count(), 2, "a turning joint closes at two points");
    assert_eq!(sdf.matches("<joint ").count(), a.joints.len() + 1);
    assert_eq!(usd.matches("physics:excludeFromArticulation = true").count(), 1);

    if proof.is_some() {
        let links: serde_json::Map<String, serde_json::Value> = a
            .links
            .iter()
            .filter_map(|l| {
                let i = l.inertial?;
                let at = l.frame.transform_point3(DVec3::from_array(i.centre_mm)) * 0.001;
                Some((l.name.clone(), serde_json::json!({ "mass": i.mass_kg, "com": at.to_array() })))
            })
            .collect();
        let joints: serde_json::Map<String, serde_json::Value> = a
            .joints
            .iter()
            .filter(|j| j.motion != JointMotion::Fixed)
            .map(|j| {
                let at = (a.links[j.parent].frame * j.frame).w_axis.truncate() * 0.001;
                (j.name.clone(), serde_json::json!({ "at": at.to_array(), "axis": j.axis }))
            })
            .collect();
        let expected = serde_json::json!({ "links": links, "joints": joints, "total": whole.mass_kg });
        std::fs::write(out.join("expected.json"), serde_json::to_string_pretty(&expected).unwrap()).unwrap();
    }

    // A part no mate holds, inside the forearm and with no material: both are said.
    part(&dir.join("stray.dwprt"), 30.0, 10.0, Profile::Rectangle([0.0, 0.0], [10.0, 10.0]), &[], false);
    let at = Placement::translation(DVec3::new(50.0, 100.0, 0.0));
    doc.insert(reference(&file, &dir.join("stray.dwprt")), at).unwrap();
    let broken = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let errors: Vec<&str> = broken.checks.iter().filter(|c| c.level == Level::Error).map(|c| c.text.as_str()).collect();
    assert!(errors.iter().any(|e| e.contains("overlap at the start")), "{:?}", broken.checks);
    assert!(broken.checks.iter().any(|c| c.text.contains("has no mass")), "{:?}", broken.checks);
    std::fs::remove_dir_all(dir).unwrap();
}
