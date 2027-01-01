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
    Command, ContextFace, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource,
    SketchFeature, SketchPlane,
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
    let total: f64 = a.links.iter().filter_map(|l| l.inertial.map(|i| i.mass_kg.without_mark())).sum();
    assert!((total - whole.kg.without_mark()).abs() < 1e-12, "{total} {}", whole.kg);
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
                Some((l.name.clone(), serde_json::json!({ "mass": i.mass_kg.without_mark(), "com": at.to_array() })))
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
        let expected = serde_json::json!({ "links": links, "joints": joints, "total": whole.kg.without_mark() });
        std::fs::write(out.join("expected.json"), serde_json::to_string_pretty(&expected).unwrap()).unwrap();
        // The same arm kept as an assembly, with limits on what its drives give, for the
        // app to export and a simulator to run (soliddraft-app's live_link_simulator).
        std::fs::create_dir_all(out.join("rig")).unwrap();
        let mut kept = rig(out.join("rig"), None).doc;
        let model = weigh(|w| export::articulate(&mut kept, w)).unwrap();
        for (child, most) in [("upper", 0.05), ("forearm", 0.05), ("palm", 0.02), ("left", 0.5), ("right", 0.5)] {
            let id = joint(&model, child).0.id.clone();
            export::set_values(&mut kept, &model, &id, &[(export::Quantity::Effort, Some(most))]).unwrap();
        }
        kept.save(None).unwrap();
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
        p.volume = p.volume.marked(MassEstimate { volume_error: Some(0.02) });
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

/// Cuts and simulator values in one file: the newest format holds both, every robot file has
/// the cut part's mass, and a pose on screen moves no hole.
#[test]
fn a_part_cut_in_the_assembly_is_exported_cut_and_its_twin_whole() {
    let mut b = bench("cuts");
    let cut = b.block("plate", 0.0, &[]);
    let whole = b.insert("plate", "whole", [0.0, 40.0]);
    let start = CutStart {
        path: occurrence(cut),
        point: [5.0, 0.0, 10.0],
        normal: [0.0, 0.0, 1.0],
        x_dir: [1.0, 0.0, 0.0],
        face: None,
    };
    let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 4.0 }, depth: None };
    let new = NewCut { name: None, start, kind, parts: vec![occurrence(cut), occurrence(whole)] };
    // Shown on top of the plate, the twin is still beside the line.
    b.doc.finish_loading();
    b.doc.show_pose(&[(occurrence(whole), Placement::IDENTITY)]);
    b.doc.add_cut(new, CutScope::ThisConfiguration).unwrap();
    b.doc.end_pose();
    let bore = std::f64::consts::PI * 4.0 * 10.0;
    let check = |a: &Articulation| {
        let mass = |name: &str| link(a, name).1.inertial.unwrap().mass_kg;
        assert!((mass("plate") - (2000.0 - bore) * DENSITY).abs() < 1e-9, "{}", said(a));
        assert!((mass("whole") - 2000.0 * DENSITY).abs() < 1e-9, "{}", said(a));
        assert_eq!(a.meshes.len(), 2, "each shows its own shape");
    };
    let a = b.articulate();
    check(&a);
    b.doc.save(None).unwrap();
    assert_eq!(b.doc.assembly().format, "soliddraft-assembly/8");

    let plate = link(&a, "plate").1.id.clone();
    export::set_values(&mut b.doc, &a, &plate, &[(export::Quantity::Friction, Some(0.7))]).unwrap();
    b.doc.save(None).unwrap();
    let saved = b.doc.assembly().clone();
    assert_eq!((saved.format.as_str(), saved.cuts.len()), ("soliddraft-assembly/10", 1));
    b.doc = AssemblyDocument::open(&b.file, options()).unwrap();
    b.doc.finish_loading();
    assert_eq!(*b.doc.assembly(), saved);
    let a = b.articulate();
    check(&a);
    assert_eq!(link(&a, "plate").1.values.friction, [0.7]);
    let dir = b.dir.clone();
    for (name, open) in [
        ("cut.urdf", "<mass value=\""),
        ("cut.xml", " mass=\""),
        ("cut.sdf", "<mass>"),
        ("cut.usda", "physics:mass = "),
    ] {
        let text = export_text(&mut b.doc, &dir, name);
        let masses: Vec<f64> = text
            .split(open)
            .skip(1)
            .filter_map(|rest| rest.split(|c: char| !"0123456789.e-".contains(c)).next()?.parse().ok())
            .collect();
        for volume in [2000.0 - bore, 2000.0] {
            assert!(masses.iter().any(|m| (m - volume * DENSITY).abs() < 1e-6), "{name}: {volume} in {masses:?}");
        }
    }
    // An export read straight back leaves the values and the cut.
    for name in ["cut.urdf", "cut.xml"] {
        let text = export_text(&mut b.doc, &dir, name);
        read_text(&mut b.doc, name, &text).unwrap();
        assert_eq!(*b.doc.assembly(), saved, "{name}");
    }

    // The twin gone, the cut and the values stay with the plate; the plate gone, both go.
    b.doc.delete(&[whole]).unwrap();
    assert_eq!((b.doc.assembly().cuts[0].parts.len(), b.doc.assembly().simulation.links.len()), (1, 1));
    assert!(b.doc.undo());
    b.doc.delete(&[cut]).unwrap();
    assert!(b.doc.assembly().cuts.is_empty() && b.doc.assembly().simulation.is_empty());
    assert!(b.doc.undo());
    b.doc.finish_loading();
    assert_eq!(*b.doc.assembly(), saved);
}

/// `text` with `add` as the first thing inside the element whose start tag begins `open`.
fn inside(text: &str, open: &str, add: &str) -> String {
    let at = text.find(open).unwrap_or_else(|| panic!("no {open} in {text}"));
    let end = at + text[at..].find('>').unwrap() + 1;
    assert!(!text[..end].ends_with("/>"), "{open} holds nothing");
    format!("{}{add}{}", &text[..end], &text[end..])
}

/// `text` with each `from` replaced, which it must hold.
fn edited(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from} in {text}");
    text.replace(from, to)
}

#[test]
fn simulator_values_come_back_from_edited_urdf_and_mjcf_files_and_follow_renamed_parts() {
    use export::Quantity::{Effort, Friction, Velocity};
    let folder = bench("sim-values");
    let Rig { mut doc, dir, file } = rig(folder.dir.clone(), None);
    let model = |doc: &mut AssemblyDocument| weigh(|w| export::articulate(doc, w)).unwrap();
    let written = |doc: &mut AssemblyDocument, name: &str| {
        let path = dir.join(name);
        weigh(|w| export::export(doc, &path, w)).unwrap();
        std::fs::read_to_string(path).unwrap()
    };
    let read = |doc: &mut AssemblyDocument, name: &str, text: &str| {
        std::fs::write(dir.join(name), text).unwrap();
        weigh(|w| export::read_values(doc, &dir.join(name), w)).unwrap()
    };
    // An export read straight back gives nothing.
    for name in ["arm.urdf", "arm.xml"] {
        let text = written(&mut doc, name);
        assert_eq!(read(&mut doc, name, &text).notes, Vec::<String>::new());
        assert!(doc.assembly().simulation.is_empty(), "{name}: {:?}", doc.assembly().simulation);
    }
    let a = model(&mut doc);
    let (elbow, wrist) = (joint(&a, "forearm").0.id.clone(), joint(&a, "palm").0.id.clone());
    let forearm = link(&a, "forearm").1.id.clone();
    export::set_values(&mut doc, &a, &elbow, &[(Effort, Some(40.0)), (Velocity, Some(2.5))]).unwrap();
    export::set_values(&mut doc, &a, &forearm, &[(Friction, Some(0.8))]).unwrap();

    // A URDF another tool has added to: values, tags and sections SolidDraft does not
    // write, and a change to a mass, which the model decides.
    let urdf = written(&mut doc, "arm.urdf");
    let urdf = edited(&urdf, "effort=\"40\"", "effort=\"55\"");
    let urdf = inside(
        &urdf,
        "<joint name=\"palm_joint\"",
        "<dynamics damping=\"0.7\" friction=\"0.2\"/><safety_controller k_velocity=\"12\"/>",
    );
    let urdf = inside(&urdf, "<link name=\"palm\"", "<contact><lateral_friction value=\"1.2\"/></contact>");
    let urdf = inside(
        &urdf,
        "<robot ",
        "<transmission name=\"wrist_drive\"><type>transmission_interface/SimpleTransmission</type>\
         <joint name=\"palm_joint\"><hardwareInterface>EffortJointInterface</hardwareInterface></joint></transmission>\
         <gazebo reference=\"palm\"><sensor name=\"touch\" type=\"contact\"/></gazebo>",
    );
    let at = urdf.find("<mass value=\"").unwrap() + "<mass value=\"".len();
    let urdf = format!("{}9{}", &urdf[..at], &urdf[at..]);
    let got = read(&mut doc, "arm.urdf", &urdf);
    assert!(got.notes.iter().any(|n| n.contains("inertial")), "{:?}", got.notes);
    let a = model(&mut doc);
    let values = |a: &Articulation, id: &str| a.joint_by_id(id).unwrap().1.values;
    let e = values(&a, &elbow);
    assert_eq!((e.effort, e.velocity, e.damping), (Some(55.0), Some(2.5), None));
    let w = values(&a, &wrist);
    // The effort the export filled in is not taken for the user's.
    assert_eq!((w.effort, w.velocity, w.damping, w.friction), (None, None, Some(0.7), Some(0.2)));
    assert_eq!(link(&a, "forearm").1.values.friction, [0.8]);

    // Another name for the part: the values and additions follow, the ids stay.
    let palm = doc.assembly().components.iter().find(|c| c.name.as_deref() == Some("palm")).unwrap().id;
    doc.rename(palm, Some("hand".into())).unwrap();
    let a = model(&mut doc);
    assert_eq!(joint(&a, "hand").0.id, wrist);
    let urdf = written(&mut doc, "arm.urdf");
    for kept in [
        "damping=\"0.7\"",
        "<safety_controller k_velocity=\"12\"/>",
        "<lateral_friction value=\"1.2\"/>",
        "<sensor name=\"touch\" type=\"contact\"/>",
        "<gazebo reference=\"hand\">",
        "<joint name=\"hand_joint\">",
        "<mu1>0.8</mu1>",
    ] {
        assert!(urdf.contains(kept), "{kept} is not in {urdf}");
    }
    assert!(!urdf.contains("palm_joint"), "{urdf}");

    // The same values go out as MJCF, where another tool adds its own.
    let mjcf = written(&mut doc, "arm.xml");
    assert!(mjcf.contains("actuatorfrcrange=\"-55 55\"") && mjcf.contains("damping=\"0.7\""), "{mjcf}");
    let mjcf = edited(
        &mjcf,
        "<joint name=\"forearm_joint\"",
        "<joint name=\"forearm_joint\" armature=\"0.01\" damping=\"0.3\" frictionloss=\"0.05\"",
    );
    let mjcf = edited(
        &mjcf,
        "name=\"soliddraft_velocity_forearm_joint\" data=\"2.5\"",
        "name=\"soliddraft_velocity_forearm_joint\" data=\"3\"",
    );
    let mjcf = edited(&mjcf, "friction=\"0.8\"", "friction=\"0.6 0.01 0.001\"");
    let mjcf = edited(&mjcf, "<geom group=\"3\"/>", "<geom group=\"3\" solref=\"0.004 1\"/>");
    let mjcf = inside(&mjcf, "<worldbody", "<geom name=\"floor\" type=\"plane\" size=\"1 1 0.1\"/>");
    let mjcf = inside(&mjcf, "<mujoco ", "<actuator><motor name=\"elbow_motor\" joint=\"forearm_joint\"/></actuator>");
    read(&mut doc, "arm.xml", &mjcf);
    doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&file, options()).unwrap();
    assert_eq!(reopened.assembly().format, "soliddraft-assembly/10");
    reopened.finish_loading();
    let a = model(&mut reopened);
    let e = values(&a, &elbow);
    assert_eq!((e.effort, e.velocity, e.damping, e.friction), (Some(55.0), Some(3.0), Some(0.3), Some(0.05)));
    assert_eq!(link(&a, "forearm").1.values.friction, [0.6, 0.01, 0.001]);
    let mjcf = written(&mut reopened, "arm.xml");
    for kept in [
        "armature=\"0.01\"",
        "solref=\"0.004 1\"",
        "<geom name=\"floor\" type=\"plane\" size=\"1 1 0.1\"/>",
        "<motor name=\"elbow_motor\" joint=\"forearm_joint\"/>",
        "friction=\"0.6 0.01 0.001\"",
    ] {
        assert!(mjcf.contains(kept), "{kept} is not in {mjcf}");
    }
    // Each format keeps its own additions, and every format gets the values.
    let urdf = written(&mut reopened, "arm.urdf");
    assert!(urdf.contains("damping=\"0.3\"") && urdf.contains("wrist_drive") && !urdf.contains("armature"), "{urdf}");
    let sdf = written(&mut reopened, "arm.sdf");
    assert!(sdf.contains("<damping>0.3</damping>") && sdf.contains("<mu>0.6</mu>"), "{sdf}");
    let usd = written(&mut reopened, "arm.usda");
    assert!(usd.contains("staticFrictionEffort = 0.05") && usd.contains("physics:staticFriction = 0.6"), "{usd}");

    // Going round again adds nothing: each export read back leaves the values as they were,
    // also where a format can say less than is stored. URDF has only the sliding friction,
    // and MJCF none for a link without collision shapes.
    let shapeless = link(&a, "forearm").1.parts[0].path.clone();
    reopened.set_collision_shape(&shapeless, export::collision::choice("none").unwrap()).unwrap();
    let held = reopened.assembly().simulation.clone();
    for name in ["arm.urdf", "arm.xml", "arm.urdf"] {
        let text = written(&mut reopened, name);
        read(&mut reopened, name, &text);
        assert_eq!(reopened.assembly().simulation, held, "{name}");
    }

    // One undo step takes the whole read back.
    assert!(doc.undo());
    assert_eq!(values(&model(&mut doc), &elbow).damping, None);
}

/// The live link moves joints by forward kinematics over the tree. The parallelogram's
/// loop is cut there, so it closing again is a check on every frame along both sides.
#[test]
fn joint_positions_move_the_parts_and_still_close_the_parallelogram() {
    let folder = bench("pose");
    let Rig { mut doc, .. } = rig(folder.dir.clone(), None);
    let a = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let rest = a.link_frames(&export::Positions::new());
    for (l, frame) in a.links.iter().zip(&rest) {
        assert!(frame.abs_diff_eq(l.frame, 1e-9), "{}", l.name);
    }
    // The upper arm and the rod turn about +Z together and the forearm turns back
    // against them; the finger slides 5 mm.
    let turn = |child: &str, by: f64| {
        let (j, _) = joint(&a, child);
        let k = a.joint_by_id(&j.id).unwrap().0;
        (k, vec![by * j.axis[2].signum()])
    };
    let slide = a.joint_by_id(&joint(&a, "left").0.id).unwrap().0;
    let positions: export::Positions =
        [turn("upper", 0.4), turn("forearm", -0.4), turn("rod", 0.4), (slide, vec![0.005])].into();
    let frames = a.link_frames(&positions);
    let closing = &a.loops[0];
    let pivot = closing.frame.w_axis.truncate();
    let by_parent = frames[closing.parent].transform_point3(pivot);
    let at_rest = (a.links[closing.parent].frame * closing.frame).w_axis.truncate();
    let in_child = a.links[closing.child].frame.inverse().transform_point3(at_rest);
    let by_child = frames[closing.child].transform_point3(in_child);
    assert!(by_parent.distance(by_child) < 1e-6, "{by_parent} {by_child}");
    assert!(by_parent.distance(at_rest) > 10.0, "the pivot has not moved: {by_parent}");
    let places = a.part_places(&frames);
    let moved = |name: &str| {
        let part = &link(&a, name).1.parts[0];
        let now = places.iter().find(|(p, _)| *p == part.path).unwrap().1.translation;
        now - (a.links[link(&a, name).0].frame * part.visual).w_axis.truncate()
    };
    // The palm rides the parallelogram without turning; the other finger mirrors the first.
    let (palm, left, right) = (moved("palm"), moved("left"), moved("right"));
    assert!((left - palm - DVec3::Y * 5.0).length() < 1e-6, "{left} {palm}");
    assert!((right - palm + DVec3::Y * 5.0).length() < 1e-6, "{right} {palm}");
}

/// Writes the assembly's own file called `name` in `dir` and returns its text.
fn export_text(doc: &mut AssemblyDocument, dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    weigh(|w| export::export(doc, &path, w)).unwrap();
    std::fs::read_to_string(path).unwrap()
}

fn read_text(doc: &mut AssemblyDocument, name: &str, text: &str) -> Result<export::ReadBack, String> {
    weigh(|w| export::read_values_from(doc, Path::new(name), text.as_bytes(), w))
}

/// `text` with `add` before the end of its root element.
fn append(text: &str, add: &str) -> String {
    let at = text.rfind("</").unwrap();
    format!("{}{add}{}", &text[..at], &text[at..])
}

fn joint_id(doc: &mut AssemblyDocument, child: &str) -> (Articulation, String) {
    let a = weigh(|w| export::articulate(doc, w)).unwrap();
    let id = joint(&a, child).0.id.clone();
    (a, id)
}

#[test]
fn a_file_of_one_joint_or_of_another_robot_leaves_the_other_values_stored() {
    use export::Quantity::{Damping, Effort};
    let folder = bench("partial");
    let Rig { mut doc, .. } = rig(folder.dir.clone(), None);
    let (a, elbow) = joint_id(&mut doc, "forearm");
    export::set_values(&mut doc, &a, &elbow, &[(Effort, Some(40.0)), (Damping, Some(0.3))]).unwrap();
    let forearm = link(&a, "forearm").1.id.clone();
    export::set_values(&mut doc, &a, &forearm, &[(export::Quantity::Friction, Some(0.8))]).unwrap();
    let held = doc.assembly().simulation.clone();
    for (name, other) in
        [("other.urdf", "<robot name=\"other\"><link name=\"nothing_like_it\"/></robot>"), ("empty.xml", "<mujoco/>")]
    {
        assert!(read_text(&mut doc, name, other).unwrap_err().contains("names none"));
        assert_eq!(doc.assembly().simulation, held);
    }
    // The least URDF that holds the wrist: its two links with nothing in them.
    let part = "<robot name=\"Arm\"><link name=\"forearm\"/><link name=\"palm\"/><joint name=\"palm_joint\" type=\"revolute\">\
                <parent link=\"forearm\"/><child link=\"palm\"/><limit effort=\"7\" velocity=\"2\"/></joint></robot>";
    let read = read_text(&mut doc, "wrist.urdf", part).unwrap();
    assert_eq!(read.joints, 1, "{read:?}");
    let now = &doc.assembly().simulation;
    assert_eq!((&now.links, now.joints.len()), (&held.links, 2));
    assert!(now.joints.contains(&held.joints[0]), "{now:?}");
    assert!(now.extras.is_empty(), "{now:?}");
}

#[test]
fn deleting_a_part_leaves_the_rest_of_a_section_that_named_it() {
    let folder = bench("stale");
    let Rig { mut doc, dir, .. } = rig(folder.dir.clone(), None);
    let urdf = export_text(&mut doc, &dir, "arm.urdf");
    let six = ["upper", "forearm", "rod", "palm", "left", "right"].map(|l| format!("<joint name=\"{l}_joint\"/>"));
    let urdf = append(&urdf, &format!("<ros2_control name=\"arm\" type=\"system\">{}</ros2_control>", six.concat()));
    read_text(&mut doc, "arm.urdf", &urdf).unwrap();
    let id = |doc: &AssemblyDocument, name: &str| {
        doc.assembly().components.iter().find(|c| c.name.as_deref() == Some(name)).unwrap().id
    };
    let (palm, cap) = (id(&doc, "palm"), id(&doc, "cap"));
    for mate in
        ["Sync", "Grip", "left Top plane", "left Right plane", "right Top plane", "right Right plane", "Cap", "Wrist"]
    {
        doc.delete_mate(mate).unwrap();
    }
    doc.delete(&[palm, cap]).unwrap();
    doc.finish_loading();
    let (a, _) = weigh(|w| export::export_files(&mut doc, &dir.join("arm.urdf"), w)).unwrap();
    assert!(a.notes.iter().any(|n| n.contains("joint of ros2_control arm")), "{:?}", a.notes);
    let urdf = export_text(&mut doc, &dir, "arm.urdf");
    let named = |l: &str| urdf.contains(&format!("<joint name=\"{l}_joint\"/>"));
    assert_eq!(
        ["upper", "forearm", "rod", "palm", "left", "right"].map(named),
        [true, true, true, false, false, false]
    );
}

/// A stored motor names the same copy of a patterned part after the pattern grows, and the
/// same joint when its assembly is placed in another.
#[test]
fn what_an_addition_names_keeps_its_part_through_a_pattern_and_a_sub_assembly() {
    use soliddraft_assembly::{Direction, PatternRule};
    let mut b = bench("named-parts");
    let base = b.bar("base", 0.0, &[0.0, 60.0]);
    let lever = b.bar("lever", 10.0, &[0.0]);
    let pin = b.bar("pin", 100.0, &[]);
    b.ground(base);
    b.hinge("Turn", (base, 1), (lever, 1));
    let rows = Some(Direction { direction: [0.0, 1.0, 0.0], spacing: 60.0, count: 2 });
    let grid = |count| PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 200.0, count, second: rows.clone() };
    let pattern = b.doc.add_pattern(vec![pin], grid(2)).unwrap();
    let dir = b.dir.clone();
    // The copy on the second row, by where it is.
    let copy = |doc: &mut AssemblyDocument| {
        let a = weigh(|w| export::articulate(doc, w)).unwrap();
        let there = |l: &&export::Link| {
            l.parts.first().is_some_and(|p| (l.frame * p.visual).w_axis.truncate().distance(DVec3::Y * 60.0) < 1e-6)
        };
        a.links.iter().find(there).unwrap().name.clone()
    };
    let named = copy(&mut b.doc);
    let text = export_text(&mut b.doc, &dir, "grid.xml");
    let text = append(
        &text,
        &format!(
            "<actuator><motor name=\"drive\" joint=\"lever_joint\"/></actuator>\
             <sensor><framepos name=\"where\" objtype=\"body\" objname=\"{named}\"/></sensor>"
        ),
    );
    read_text(&mut b.doc, "grid.xml", &text).unwrap();
    // A value of the lever's own, with an addition that names another link.
    let urdf = export_text(&mut b.doc, &dir, "grid.urdf");
    let urdf = inside(&urdf, "<link name=\"lever\"", "<sensor name=\"cam\"><parent link=\"base\"/></sensor>");
    read_text(&mut b.doc, "grid.urdf", &urdf).unwrap();
    b.doc.put_pattern(Some(pattern), vec![pin], grid(3), Vec::new()).unwrap();
    b.doc.finish_loading();
    let now = copy(&mut b.doc);
    let text = export_text(&mut b.doc, &dir, "grid.xml");
    assert!(text.contains(&format!("objname=\"{now}\"")), "{now}: {text}");
    b.doc.save(None).unwrap();

    // In an assembly whose own components have the same numbers.
    let file = dir.join("outer.dwasm");
    let mut outer = AssemblyDocument::new_with("Outer", options());
    outer.save(Some(&file)).unwrap();
    for (name, x) in [("base", -500.0), ("lever", -800.0)] {
        let at = Placement::translation(DVec3::new(x, 0.0, 0.0));
        let id = outer.insert(reference(&file, &b.path(name)), at).unwrap();
        outer.rename(id, Some(format!("outer {name}"))).unwrap();
        // The first component starts fixed, which would make it one link with the inner base.
        outer.set_fixed(&[id], false).unwrap();
    }
    let sub = outer.insert(reference(&file, &b.file), Placement::IDENTITY).unwrap();
    outer.set_flexible(&occurrence(sub), true).unwrap();
    outer.finish_loading();
    let urdf = export_text(&mut outer, &dir, "outer.urdf");
    assert!(
        urdf.contains("<parent link=\"base\"/>") && !urdf.contains("<parent link=\"outer_base\"/>\n    </sensor>"),
        "{urdf}"
    );
    // What was added to the whole of the sub-assembly's file is not this one's, and is named.
    let a = weigh(|w| export::articulate(&mut outer, w)).unwrap();
    assert!(a.notes.iter().any(|n| n.contains("added to the whole of sub-assembly")), "{:?}", a.notes);
}

#[test]
fn a_sub_assemblys_values_go_to_its_own_joints_and_stay_its_own() {
    use export::Quantity::Damping;
    let mut b = bench("inner-values");
    let base = b.bar("base", 0.0, &[0.0]);
    let lever = b.bar("lever", 10.0, &[0.0]);
    b.ground(base);
    b.hinge("Turn", (base, 1), (lever, 1));
    // One value on the hinge, and one on what holds the base to the sub-assembly's origin.
    let (a, hinge) = joint_id(&mut b.doc, "lever");
    export::set_values(&mut b.doc, &a, &hinge, &[(Damping, Some(0.5))]).unwrap();
    let ground = joint(&a, "base").0.id.clone();
    assert!(ground.contains("base"), "{ground}");
    export::set_values(&mut b.doc, &a, &ground, &[(Damping, Some(7.0))]).unwrap();
    b.doc.save(None).unwrap();

    let file = b.dir.join("outer.dwasm");
    let mut outer = AssemblyDocument::new_with("Outer", options());
    outer.save(Some(&file)).unwrap();
    let sub = outer.insert(reference(&file, &b.file), Placement::IDENTITY).unwrap();
    outer.set_flexible(&occurrence(sub), true).unwrap();
    outer.finish_loading();
    let a = weigh(|w| export::articulate(&mut outer, w)).unwrap();
    let values: Vec<_> =
        a.joints.iter().filter_map(|j| Some((a.links[j.child].name.as_str(), j.values.damping?))).collect();
    assert_eq!(values, [("lever", 0.5)], "{}", said(&a));
    assert!(a.notes.iter().any(|n| n.contains("1 sets of simulator values in sub-assemblies")), "{:?}", a.notes);

    // Its own export read back copies nothing out of the sub-assembly.
    for name in ["outer.urdf", "outer.xml"] {
        let text = export_text(&mut outer, &b.dir, name);
        read_text(&mut outer, name, &text).unwrap();
        assert!(outer.assembly().simulation.is_empty(), "{name}: {:?}", outer.assembly().simulation);
    }
}

/// A pose and the exploded view move what is shown; what is written stays as assembled.
#[test]
fn a_step_file_written_while_a_pose_shows_has_the_assembled_places() {
    let mut b = bench("posed-step");
    let base = b.bar("base", 0.0, &[0.0]);
    let lever = b.bar("lever", 10.0, &[0.0]);
    b.ground(base);
    b.hinge("Turn", (base, 1), (lever, 1));
    let source = KernelSource::new(kernel());
    let step = |doc: &mut AssemblyDocument| {
        let bytes = soliddraft_assembly::write_step(doc, &source).unwrap().bytes;
        let text = String::from_utf8(bytes).unwrap();
        text.lines().filter(|l| !l.starts_with("FILE_NAME")).collect::<Vec<_>>().join("\n")
    };
    let assembled = step(&mut b.doc);
    let a = b.articulate();
    let turn = a.joint_by_id(&moving(&a, "lever").id).unwrap().0;
    let frames = a.link_frames(&[(turn, vec![0.7])].into());
    b.doc.show_pose(&a.part_places(&frames));
    let row = b.doc.table().find(&occurrence(lever)).unwrap();
    assert_ne!(b.doc.table().local(row), b.doc.placed_local(row));
    assert_eq!(step(&mut b.doc), assembled);
    b.doc.end_pose();
    b.doc.auto_explode(30.0).unwrap();
    b.doc.set_exploded(true).unwrap();
    assert_eq!(step(&mut b.doc), assembled);
}

/// One file with all an assembly can hold: a part held by Fix, a part shaped on another's
/// face, a chosen collision shape and simulator values. It is written with the newest
/// number, reopens with all of it, and exports with the parts where they are.
#[test]
fn a_fixed_part_and_one_shaped_in_context_save_with_simulator_values_and_export() {
    use soliddraft_kernel_api::{Plane, Vec3};
    let mut b = bench("in-context");
    let base = b.bar("base", 0.0, &[0.0, 60.0]);
    assert!(b.doc.is_fixed(&occurrence(base)), "the first part starts fixed");

    // A peg sketched on the base's top face, 10 mm up, as Edit part in context makes one.
    let mut peg = Document::new("Peg", kernel());
    let mut face = ContextFace::new(
        (b.doc.id().to_string(), "Bench"),
        "4",
        (base.to_string(), "base"),
        ("extrude1-end-cap", "Extrude1 · End cap"),
        Plane { origin: Vec3::new(0.0, 0.0, 10.0), normal: Vec3::Z, x_dir: Vec3::X },
    );
    face.document = identify_file(&b.path("base")).unwrap().id.to_string();
    let mut sketch = Sketch::new();
    sketch.circle_at(P2::new(30.0, 0.0), 10.0).map(drop).unwrap();
    solve(&mut sketch, None, true);
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        peg.execute(command).unwrap().created.unwrap()
    };
    let plane = SketchPlane::Context { context: face, offset: 0.0 };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 20.0 },
        reverse: false,
        options: Default::default(),
    }));
    let catalog = Catalog::built_in();
    let (_, aluminium) = catalog.material(&MaterialId("aluminium-6061-t6".into())).unwrap();
    let material = Some(aluminium.clone());
    peg.execute(Command::SetMaterial { material, default_appearance: None, scope: Default::default() }).unwrap();
    peg.save(b.path("peg")).unwrap();
    assert!(peg.part_json().contains(soliddraft_model::file::IN_CONTEXT_FORMAT));
    let peg = b.insert("peg", "peg", [0.0, 0.0]);
    let lever = b.bar("lever", 40.0, &[0.0]);
    b.hinge("Turn", (base, 1), (lever, 1));

    b.doc.set_collision_shape(&occurrence(peg), export::collision::choice("box").unwrap()).unwrap();
    let (a, hinge) = joint_id(&mut b.doc, "lever");
    export::set_values(&mut b.doc, &a, &hinge, &[(export::Quantity::Effort, Some(12.0))]).unwrap();
    let on_peg = link(&a, "peg").1.id.clone();
    export::set_values(&mut b.doc, &a, &on_peg, &[(export::Quantity::Friction, Some(0.7))]).unwrap();
    b.doc.save(None).unwrap();
    let saved = b.doc.assembly().clone();
    assert_eq!(saved.format, "soliddraft-assembly/10");

    b.doc = AssemblyDocument::open(&b.file, options()).unwrap();
    b.doc.finish_loading();
    assert_eq!(*b.doc.assembly(), saved);
    assert!(b.doc.is_fixed(&occurrence(base)) && !b.doc.is_fixed(&occurrence(peg)));
    assert_eq!((saved.collision.len(), saved.simulation.links.len(), saved.simulation.joints.len()), (1, 1, 1));

    // The base is the ground; the peg stands on its top face, whole.
    let a = b.articulate();
    let ground = moving(&a, "base");
    assert_eq!((ground.motion, ground.parent), (JointMotion::Fixed, 0), "{}", said(&a));
    assert_eq!((moving(&a, "lever").motion, moving(&a, "lever").values.effort), (JointMotion::Revolute, Some(12.0)));
    let held = link(&a, "peg").1;
    let mass = held.inertial.unwrap();
    let expected = std::f64::consts::PI * 25.0 * 20.0 * DENSITY;
    assert!((mass.mass_kg - expected).abs() < 1e-9, "{} {expected}", mass.mass_kg);
    near(held.frame.transform_point3(DVec3::from_array(mass.centre_mm)), [30.0, 0.0, 20.0], "the peg's centre");
    assert_eq!(held.values.friction, [0.7]);
    for format in Format::ALL {
        let (text, notes) = b.write("fixed_in_context", format);
        assert!(text.contains("peg") && !notes.iter().any(|n| n.contains("left out")), "{format:?}: {notes:?}");
    }
}
