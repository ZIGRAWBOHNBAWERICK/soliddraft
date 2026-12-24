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
    Alignment, AssemblyDocument, ComponentId, CutKind, CutProfile, CutScope, CutStart, EndpointSelector, FaceSelector,
    FormRequest, GeneratorChoice, KernelSource, MateEdit, NewCut, OccurrencePath, OpenOptions, Placement, Step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, MassEstimate};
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
    let cuts = holes.iter().map(|&x| Profile::Circle([x, 0.0], 8.0)).collect();
    part_cut(path, z, height, outline, cuts, material);
}

/// A part from `z` up by `height`: its outline, then `cuts` through it.
fn part_cut(path: &Path, z: f64, height: f64, outline: Profile, cuts: Vec<Profile>, material: bool) {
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
    for cut in cuts {
        extrude(&mut doc, cut, ExtrudeOp::Cut);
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

fn rig(dir: PathBuf, head_stops: Option<[f64; 2]>) -> Rig {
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
    // The first component starts fixed; the Origin mate is what grounds this one.
    doc.set_fixed(&[base], false).unwrap();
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
        ("Rod head", (forearm, 2), (rod, 2), head_stops),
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
    let Rig { mut doc, dir, file } = rig(dir, None);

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

/// An empty assembly in a folder of its own, with what puts parts and mates in it.
struct Bench {
    doc: AssemblyDocument,
    dir: PathBuf,
    file: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    }
}

fn bench(name: &str) -> Bench {
    let dir = std::env::temp_dir().join(format!("soliddraft-robot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bench.dwasm");
    let mut doc = AssemblyDocument::new_with("Bench", options());
    doc.save(Some(&file)).unwrap();
    Bench { doc, dir, file }
}

impl Bench {
    /// A block 20 by 10 mm from `z` to `z + 10`, with holes at `holes`.
    fn block(&mut self, name: &str, z: f64, holes: &[f64]) -> ComponentId {
        part(&self.path(name), z, 10.0, Profile::Rectangle([0.0, 0.0], [20.0, 10.0]), holes, true);
        self.insert(name, name, [0.0, 0.0])
    }

    /// A bar 100 by 20 mm from the origin's side, with a bore at each of `bores`.
    fn bar(&mut self, name: &str, z: f64, bores: &[f64]) -> ComponentId {
        part(&self.path(name), z, 10.0, Profile::Rectangle([40.0, 0.0], [100.0, 20.0]), bores, true);
        self.insert(name, name, [0.0, 0.0])
    }

    fn path(&self, part: &str) -> PathBuf {
        self.dir.join(format!("{part}.dwprt"))
    }

    fn insert(&mut self, part: &str, name: &str, at: [f64; 2]) -> ComponentId {
        let placement = Placement::translation(DVec3::new(at[0], at[1], 0.0));
        let id = self.doc.insert(reference(&self.file, &self.path(part)), placement).unwrap();
        self.doc.rename(id, Some(name.into())).unwrap();
        self.doc.finish_loading();
        id
    }

    fn ground(&mut self, id: ComponentId) {
        self.doc.mate_origin("Ground", id, true, false).unwrap();
    }

    /// Lets `moved` slide along Y on `on`.
    fn slide(&mut self, name: &str, on: ComponentId, moved: ComponentId) {
        for datum in ["Top plane", "Right plane"] {
            let name = format!("{name} {datum}");
            self.doc
                .mate_coincident(&name, &plane(on, datum), &plane(moved, datum), Alignment::Aligned, false)
                .unwrap();
        }
    }

    /// Hinges bore `i` of `a` to bore `j` of `b`.
    fn hinge(&mut self, name: &str, (a, i): (ComponentId, usize), (b, j): (ComponentId, usize)) {
        let tops = [plane(a, "Top plane"), plane(b, "Top plane")];
        self.doc
            .mate_hinge(
                name,
                [&bore(a, i), &bore(b, j)],
                [&tops[0], &tops[1]],
                Alignment::Aligned,
                Alignment::Aligned,
                false,
            )
            .unwrap();
    }

    fn concentric(&mut self, name: &str, (a, i): (ComponentId, usize), (b, j): (ComponentId, usize)) {
        self.doc.mate_concentric(name, &bore(a, i), &bore(b, j), Alignment::Aligned, false, false).unwrap();
    }

    fn articulate(&mut self) -> Articulation {
        self.doc.finish_loading();
        weigh(|w| export::articulate(&mut self.doc, w)).unwrap()
    }

    /// Writes `format` and returns its text and the notes. With `SD_ROBOT_PROOF` set the
    /// files are kept there, under `case`, for each format's own checker.
    fn write(&mut self, case: &str, format: Format) -> (String, Vec<String>) {
        let out = std::env::var_os("SD_ROBOT_PROOF").map_or_else(|| self.dir.join("out"), PathBuf::from).join(case);
        let path = out.join(format!("{case}.{}", format.extension()));
        let (a, _) = weigh(|w| export::export(&mut self.doc, &path, w)).unwrap();
        (std::fs::read_to_string(path).unwrap(), a.notes)
    }
}

/// Everything the export says, checks and notes.
fn said(a: &Articulation) -> String {
    a.report().join("\n")
}

fn moving<'a>(a: &'a Articulation, child: &str) -> &'a export::ExportJoint {
    joint(a, child).0
}

/// Two stages that slide, one on the other, on a base.
fn telescope(name: &str) -> (Bench, [ComponentId; 3]) {
    let mut b = bench(name);
    let base = b.block("base", 0.0, &[]);
    let one = b.block("stage1", 20.0, &[0.0]);
    let two = b.block("stage2", 40.0, &[]);
    b.ground(base);
    b.slide("A", base, one);
    b.slide("B", one, two);
    b.doc.finish_loading();
    (b, [base, one, two])
}

#[test]
fn a_far_limit_mate_leaves_the_slides_as_the_joints() {
    let (mut b, [base, _, two]) = telescope("far-limit");
    let front = |id| plane(id, "Front plane");
    b.doc
        .mate_limit_distance("Reach", &front(base), &front(two), ["-50 mm", "50 mm"], Alignment::Aligned, false)
        .unwrap();
    let a = b.articulate();
    for stage in ["stage1", "stage2"] {
        assert_eq!(moving(&a, stage).motion, JointMotion::Prismatic, "{}", said(&a));
    }
    assert!(a.checks.iter().any(|c| c.text.contains("Reach") && c.text.contains("limit")), "{}", said(&a));
    // No format writes the redundant mate as a joint that holds the stage.
    for format in [Format::Sdf, Format::Usd] {
        let (text, notes) = b.write("far_limit", format);
        assert!(!text.contains("_loop"), "{text}");
        assert!(notes.iter().any(|n| n.contains("Reach")), "{notes:?}");
    }
}

#[test]
fn a_coupler_measured_from_the_ground_keeps_its_ratio() {
    let (mut b, [base, one, two]) = telescope("coupler");
    let front = |id| plane(id, "Front plane");
    let from = Some(occurrence(base));
    b.doc
        .mate_linear_coupler("Sync", &front(one), &front(two), [from.clone(), from.clone()], [1.0, 2.0], false, false)
        .unwrap();
    let a = b.articulate();
    // The second stage goes twice as far from the ground: as far again on the first.
    let lead = moving(&a, "stage1").name.clone();
    assert_eq!(moving(&a, "stage2").mimic, Some((lead, 1.0)), "{}", said(&a));
    // One to one holds the second stage still on the first, which no coupling says.
    b.doc.edit_mates(&[("Sync".into(), MateEdit::Ratio([1.0, 1.0]))]).unwrap();
    let a = b.articulate();
    assert_eq!(moving(&a, "stage2").mimic, None, "{}", said(&a));
    assert!(a.checks.iter().any(|c| c.text.contains("Sync")), "{}", said(&a));
}

#[test]
fn two_choices_for_one_part_give_their_meshes_names_of_their_own() {
    let mut b = bench("hull-names");
    part(&b.path("plate"), 0.0, 6.0, Profile::Rectangle([0.0, 0.0], [60.0, 30.0]), &[-15.0, 15.0], true);
    b.insert("plate", "first", [0.0, 0.0]);
    let second = b.insert("plate", "second", [100.0, 0.0]);
    b.doc.set_collision_shape(&occurrence(second), export::collision::choice("hulls").unwrap()).unwrap();
    let (mjcf, _) = b.write("hull_names", Format::Mjcf);
    let names: Vec<&str> = mjcf.split("<mesh name=\"").skip(1).map(|s| s.split('"').next().unwrap()).collect();
    let unique: std::collections::BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(names.len(), unique.len(), "{names:?}");
}

#[test]
fn part_names_a_file_cannot_hold_are_changed_and_reported() {
    let mut b = bench("names");
    let world = b.bar("world", 0.0, &[0.0]);
    let wrist = b.bar("wrist", 10.0, &[0.0]);
    b.ground(world);
    b.hinge("Turn", (world, 1), (wrist, 1));
    for (i, name) in ["wrist joint", "joints", "base_link", "Looks"].into_iter().enumerate() {
        part(&b.path(name), 0.0, 10.0, Profile::Rectangle([0.0, 0.0], [10.0, 10.0]), &[], true);
        b.insert(name, name, [0.0, 40.0 * (i + 1) as f64]);
    }
    let a = b.articulate();
    let links: Vec<&str> = a.links.iter().map(|l| l.name.as_str()).collect();
    let all: Vec<&str> = links.iter().copied().chain(a.joints.iter().map(|j| j.name.as_str())).collect();
    let unique: std::collections::BTreeSet<&str> = all.iter().copied().collect();
    assert_eq!(all.len(), unique.len(), "{all:?}");
    assert!(["world", "joints", "Looks"].iter().all(|reserved| !all.contains(reserved)), "{all:?}");
    let report = said(&a);
    for part in ["world", "wrist joint", "joints", "base_link", "Looks"] {
        assert!(a.notes.iter().any(|n| n.contains(&format!("part {part} "))), "{part}: {report}");
    }
    assert!(a.notes.iter().any(|n| n.contains("joint of wrist")), "{report}");
    for format in Format::ALL {
        b.write("names", format);
    }
}

#[test]
fn a_limit_a_format_or_joint_cannot_hold_is_named() {
    // Stops on the hinge that closes the parallelogram.
    let folder = bench("loop-limit");
    let dir = folder.dir.clone();
    let Rig { mut doc, .. } = rig(dir.clone(), Some([-135.0, 135.0]));
    let (a, files) = weigh(|w| export::export_files(&mut doc, &dir.join("loop.xml"), w)).unwrap();
    assert!(a.notes.iter().any(|n| n.contains("Rod head") && n.contains("limit")), "{:?}", a.notes);
    assert!(!files.is_empty());

    // A turn and a slide with a stop on the turn, and a distance from a plane to a bore.
    let mut b = bench("turn-limit");
    let base = b.bar("base", 0.0, &[0.0, 60.0]);
    let sleeve = b.bar("sleeve", 10.0, &[0.0]);
    b.ground(base);
    b.concentric("Spin", (base, 1), (sleeve, 1));
    let front = |id| plane(id, "Front plane");
    b.doc
        .mate_limit_angle("Sweep", &front(base), &front(sleeve), &plane(base, "Top plane"), [-30.0, 45.0], false)
        .unwrap();
    let a = b.articulate();
    let j = moving(&a, "sleeve");
    assert_eq!((j.motion, j.limits.is_some()), (JointMotion::Cylindrical, true), "{}", said(&a));
    let (urdf, _) = b.write("turn_limit", Format::Urdf);
    assert!(urdf.contains("type=\"revolute\"") && urdf.contains("<limit lower="), "{urdf}");
    let (sdf, _) = b.write("turn_limit", Format::Sdf);
    assert!(sdf.contains("type=\"revolute\""), "{sdf}");

    let (mut b, [base, one, _]) = telescope("bore-limit");
    b.doc
        .mate_limit_distance(
            "Bore",
            &plane(base, "Front plane"),
            &bore(one, 1),
            ["0 mm", "30 mm"],
            Alignment::Aligned,
            false,
        )
        .unwrap();
    let a = b.articulate();
    let named = a.checks.iter().any(|c| c.text.contains("Bore"));
    assert!(moving(&a, "stage1").limits.is_some() || named, "{}", said(&a));
}

/// Three levers hinged on a base: `left`, `motor` and `right`.
fn levers(name: &str) -> (Bench, [ComponentId; 4]) {
    let mut b = bench(name);
    let base = b.bar("base", 0.0, &[0.0, 30.0, 60.0]);
    b.ground(base);
    let mut lever = |part: &str, z: f64, at: f64| {
        part_cut(
            &b.path(part),
            z,
            5.0,
            Profile::Rectangle([0.0, 10.0], [10.0, 30.0]),
            vec![Profile::Circle([0.0, 0.0], 8.0)],
            true,
        );
        b.insert(part, part, [at, 0.0])
    };
    let ids = [lever("left", 20.0, 0.0), lever("motor", 30.0, 30.0), lever("right", 40.0, 60.0)];
    (b, [base, ids[0], ids[1], ids[2]])
}

#[test]
fn two_gears_on_one_joint_both_hold() {
    let (mut b, [base, left, motor, right]) = levers("gears");
    b.hinge("L", (base, 1), (left, 1));
    b.hinge("M", (base, 2), (motor, 1));
    b.hinge("R", (base, 3), (right, 1));
    b.doc.mate_gear("GL", ["L", "M"], [1.0, 1.0], false, false).unwrap();
    b.doc.mate_gear("GR", ["R", "M"], [1.0, 2.0], false, false).unwrap();
    let a = b.articulate();
    assert_eq!(a.checks, [], "{}", said(&a));
    // motor = -left and motor = -2 right, so right = left / 2.
    let lead = moving(&a, "left").name.clone();
    assert_eq!(moving(&a, "motor").mimic, Some((lead.clone(), -1.0)), "{}", said(&a));
    assert_eq!(moving(&a, "right").mimic, Some((lead, 0.5)), "{}", said(&a));
}

#[test]
fn a_gear_between_concentric_mates_still_couples_their_turns() {
    let (mut b, [base, left, motor, _]) = levers("concentric-gear");
    b.concentric("a", (base, 1), (left, 1));
    b.concentric("b", (base, 2), (motor, 1));
    b.doc.mate_gear("G", ["a", "b"], [1.0, 1.0], false, false).unwrap();
    let (urdf, _) = b.write("concentric_gear", Format::Urdf);
    assert!(urdf.contains("<mimic joint=\"left_joint\" multiplier=\"-1\""), "{urdf}");
    let (usd, notes) = b.write("concentric_gear", Format::Usd);
    assert!(!usd.contains("newton:mimicJoint") && notes.iter().any(|n| n.contains("G")), "{notes:?}");
    b.write("concentric_gear", Format::Mjcf);
    b.write("concentric_gear", Format::Sdf);
}

#[test]
fn a_screw_mate_is_a_screw_joint() {
    let mut b = bench("screw");
    let base = b.bar("base", 0.0, &[0.0]);
    let nut = b.bar("nut", 10.0, &[0.0]);
    b.ground(base);
    b.concentric("Axis", (base, 1), (nut, 1));
    b.doc.mate_screw("Thread", "Axis", 8.0, false, false).unwrap();
    let a = b.articulate();
    let j = moving(&a, "nut");
    let JointMotion::Screw { pitch } = j.motion else { panic!("{}", said(&a)) };
    assert_eq!(a.checks, [], "{}", said(&a));
    assert!((pitch - 8.0 / std::f64::consts::TAU).abs() < 1e-9, "{pitch}");
    // The solver agrees: a quarter turn about +Z takes the nut a quarter of the pitch up +Z.
    let about = DVec3::from_array(j.axis).z;
    assert!((about.abs() - 1.0).abs() < 1e-9, "{:?}", j.axis);
    let path = occurrence(nut);
    let at = b.doc.assembly().component(nut).unwrap().placement;
    b.doc.begin_drag(path).unwrap();
    b.doc.preview_drag(Placement::new(DQuat::from_rotation_z(FRAC_PI_2) * at.rotation, at.translation)).unwrap();
    b.doc.commit_drag().unwrap();
    let after = b.doc.assembly().component(nut).unwrap().placement;
    assert!((after.translation.z - at.translation.z - pitch * FRAC_PI_2).abs() < 1e-6, "{after:?}");
    let (sdf, _) = b.write("screw", Format::Sdf);
    assert!(sdf.contains("type=\"screw\"") && sdf.contains("<screw_thread_pitch>0.008"), "{sdf}");
    let (mjcf, _) = b.write("screw", Format::Mjcf);
    assert!(mjcf.contains("joint1=\"nut_joint_advance\" joint2=\"nut_joint\""), "{mjcf}");
    b.write("screw", Format::Urdf);
    b.write("screw", Format::Usd);
}

#[test]
fn a_part_without_inertia_is_named_not_dropped_silently() {
    let mut b = bench("no-inertia");
    b.block("odd", 0.0, &[]);
    let source = KernelSource::new(kernel());
    let measure = |k: &dyn Kernel, body| {
        let mut p = k.mass_properties(body).map_err(|e| e.to_string())?;
        p.inertia = None;
        p.inertia_enclosure = None;
        Ok(p)
    };
    let a = export::articulate(&mut b.doc, &Weigh { source: &source, measure: &measure }).unwrap();
    assert!(link(&a, "odd").1.inertial.is_none());
    assert!(a.checks.iter().any(|c| c.text.contains("has no mass")), "{}", said(&a));
}

#[test]
fn a_link_weighed_from_an_estimate_says_so() {
    let mut b = bench("estimated");
    b.block("odd", 0.0, &[]);
    let source = KernelSource::new(kernel());
    let measure = |k: &dyn Kernel, body| {
        let mut p = k.mass_properties(body).map_err(|e| e.to_string())?;
        p.estimate = Some(MassEstimate { volume_error: Some(0.02) });
        Ok(p)
    };
    let a = export::articulate(&mut b.doc, &Weigh { source: &source, measure: &measure }).unwrap();
    let said = "the mass, centre of mass and inertia of link odd are estimates, within about 2%";
    assert!(a.notes.iter().any(|note| note == said), "{:?}", a.notes);
}

#[test]
fn collision_choices_follow_the_tree() {
    let mut b = bench("choices");
    let keep = b.block("keep", 0.0, &[]);
    let gone = b.block("gone", 20.0, &[]);
    let sphere = export::collision::choice("sphere").unwrap();
    b.doc.set_collision_shape(&occurrence(gone), sphere).unwrap();
    b.doc.delete(&[gone]).unwrap();
    assert_eq!(b.doc.collision_shape(&occurrence(gone)), None);
    b.doc.save(None).unwrap();
    let text = serde_json::to_string(b.doc.assembly()).unwrap();
    assert!(!text.contains("sphere"), "{text}");
    assert!(b.doc.undo());
    assert_eq!(b.doc.collision_shape(&occurrence(gone)), sphere);
    b.doc.delete(&[gone]).unwrap();

    // Forming a sub-assembly would lose a choice, so it is refused while there is one.
    b.doc.set_collision_shape(&occurrence(keep), sphere).unwrap();
    let request =
        FormRequest { paths: vec![occurrence(keep)], path: b.dir.join("sub.dwasm"), origin: occurrence(keep) };
    let refused = b.doc.form_subassembly(&request).unwrap_err().to_string();
    assert!(refused.contains("collision shape"), "{refused}");
    b.doc.set_collision_shape(&occurrence(keep), None).unwrap();
    let formed = b.doc.form_subassembly(&request).unwrap().migration.component;
    b.doc.finish_loading();
    assert!(b.doc.set_collision_shape(&occurrence(formed), sphere).is_err());
}

#[test]
fn a_thin_frame_is_held_by_its_pieces_and_the_report_says_so() {
    let mut b = bench("outside");
    let inside = Profile::Rectangle([0.0, 0.0], [196.0, 96.0]);
    part_cut(&b.path("frame"), 0.0, 3.0, Profile::Rectangle([0.0, 0.0], [200.0, 100.0]), vec![inside], true);
    b.insert("frame", "frame", [0.0, 0.0]);
    let a = b.articulate();
    assert!(a.hulls.len() > 1, "{}", said(&a));
    // No face of a piece cuts through it: each has every corner behind it.
    for piece in &a.hulls {
        for t in &piece.triangles {
            let [p, q, r] = t.map(|i| piece.positions[i as usize]);
            let normal = (q - p).cross(r - p).normalize_or_zero();
            let above = piece.positions.iter().map(|v| normal.dot(*v - p)).fold(0.0, f64::max);
            assert!(above < 1e-2, "{}: a face has a corner {above} mm above it", piece.name);
        }
    }
    assert_eq!(a.links[1].parts[0].collision.outside_mm, 0.0, "{}", said(&a));
    assert!(said(&a).contains("no part reaches more than 0.01 mm outside them"), "{}", said(&a));
}

#[test]
fn a_part_cut_in_the_assembly_is_exported_cut_and_its_twin_whole() {
    let mut b = bench("cuts");
    let cut = b.block("plate", 0.0, &[]);
    b.insert("plate", "whole", [0.0, 40.0]);
    let start = CutStart {
        path: occurrence(cut),
        point: [5.0, 0.0, 10.0],
        normal: [0.0, 0.0, 1.0],
        x_dir: [1.0, 0.0, 0.0],
        face: None,
    };
    let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 4.0 }, depth: None };
    let new = NewCut { name: None, start, kind, parts: vec![occurrence(cut)] };
    b.doc.add_cut(new, CutScope::ThisConfiguration).unwrap();
    let a = b.articulate();
    let mass = |name: &str| link(&a, name).1.inertial.unwrap().mass_kg;
    let bore = std::f64::consts::PI * 4.0 * 10.0;
    assert!((mass("plate") - (2000.0 - bore) * DENSITY).abs() < 1e-9, "{}", said(&a));
    assert!((mass("whole") - 2000.0 * DENSITY).abs() < 1e-9, "{}", said(&a));
    assert_eq!(a.meshes.len(), 2, "each shows its own shape");
}
