//! URDF and OpenUSD export with joints, read back through this crate's own importers:
//! a grounded shaft, a second shaft on a limited Hinge, a third on a free Hinge geared to
//! the second, and a loose block no mate holds.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CheckRequest, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice,
    KernelSource, OccurrencePath, OpenOptions, Placement, Step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_api::counting::{Counting, MeshRoute};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};
use soliddraft_scene::export::{self, Articulation, Weigh};
use soliddraft_scene::{JointKind, Options, Scene, read};

const LID_TURN: f64 = 0.2;
const LID_STOPS_FROM_REST: [f64; 2] = [-30.0 - LID_TURN.to_degrees(), 45.0 - LID_TURN.to_degrees()];

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn weigh<R>(f: impl FnOnce(&Weigh) -> R) -> R {
    weigh_on(kernel(), f)
}

fn weigh_on<R>(kernel: Arc<dyn Kernel>, f: impl FnOnce(&Weigh) -> R) -> R {
    let source = KernelSource::new(kernel);
    f(&Weigh { source: &source, measure: &|k, b| k.mass_properties(b).map_err(|e| e.to_string()) })
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-export-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn part(path: &Path, circle: bool) {
    let mut doc = Document::new("Part", kernel());
    let mut sketch = Sketch::new();
    if circle {
        sketch.circle_at(P2::new(0.0, 0.0), 10.0).unwrap();
    } else {
        sketch.rectangle(P2::new(0.0, 0.0), 10.0, 10.0).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let add = |doc: &mut Document, kind| {
        doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
            .unwrap()
            .created
            .unwrap()
    };
    let s = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: s },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

fn cylinder(component: ComponentId) -> EndpointSelector {
    EndpointSelector {
        path: component.into(),
        face: FaceSelector::Generator {
            feature: "Boss-Extrude1".into(),
            generator: GeneratorChoice::Side,
            normal: None,
        },
    }
}

fn datum(component: ComponentId, plane: &str) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::Plane(plane.into()) }
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    }
}

fn rig(dir: &Path, reverse_lid: bool) -> AssemblyDocument {
    let (shaft, block) = (dir.join("shaft.dwprt"), dir.join("block.dwprt"));
    part(&shaft, true);
    part(&block, false);
    let file = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&file)).unwrap();
    let a = doc.insert(reference(&file, &shaft), Placement::IDENTITY).unwrap();
    let b = doc
        .insert(reference(&file, &shaft), Placement::new(DQuat::from_rotation_z(LID_TURN), DVec3::new(2.0, 1.0, 20.0)))
        .unwrap();
    let c = doc.insert(reference(&file, &shaft), Placement::translation(DVec3::new(0.0, 0.0, 40.0))).unwrap();
    doc.insert(reference(&file, &block), Placement::translation(DVec3::new(50.0, 0.0, 0.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    let planes = |x: ComponentId| [datum(a, "Top plane"), datum(x, "Top plane")];
    let (lid, limits) = if reverse_lid { ([b, a], [-45.0, 30.0]) } else { ([a, b], [-30.0, 45.0]) };
    add_hinge(&mut doc, "Lid", lid, Some(limits));
    let [pa, pc] = planes(c);
    doc.mate_hinge("Spin", [&cylinder(a), &cylinder(c)], [&pa, &pc], Alignment::Aligned, Alignment::Aligned, false)
        .unwrap();
    doc.mate_gear("G", ["Lid", "Spin"], [1.0, 2.0], false, false).unwrap();
    doc.finish_loading();
    doc.save(None).unwrap();
    doc
}

fn shafts(dir: &Path, name: &str) -> (AssemblyDocument, [ComponentId; 2]) {
    let shaft = dir.join("shaft.dwprt");
    part(&shaft, true);
    let file = dir.join("hinge.dwasm");
    let mut doc = AssemblyDocument::new_with(name, options());
    doc.save(Some(&file)).unwrap();
    let a = doc.insert(reference(&file, &shaft), Placement::IDENTITY).unwrap();
    let b = doc.insert(reference(&file, &shaft), Placement::IDENTITY).unwrap();
    doc.finish_loading();
    (doc, [a, b])
}

fn component(id: ComponentId) -> OccurrencePath {
    OccurrencePath::root().child(Step::component(id))
}

fn add_hinge(doc: &mut AssemblyDocument, name: &str, [a, b]: [ComponentId; 2], limits: Option<[f64; 2]>) {
    doc.mate_hinge_limited(
        name,
        [&cylinder(a), &cylinder(b)],
        [&datum(a, "Top plane"), &datum(b, "Top plane")],
        [Alignment::Aligned; 2],
        limits,
        false,
    )
    .unwrap();
}

fn exported_scene(doc: &mut AssemblyDocument, path: &Path) -> Scene {
    weigh(|w| export::export(doc, path, w)).unwrap();
    read(path, &Options::default()).unwrap()
}

fn check_joints(a: &Articulation) {
    let kinds: Vec<JointKind> = a.joints.iter().map(|j| j.kind).collect();
    assert_eq!(a.links.len(), 5, "base_link and four parts");
    assert_eq!(
        kinds.iter().filter(|k| **k == JointKind::Fixed).count(),
        2,
        "the grounded shaft and the loose block: {kinds:?}"
    );
    let lid = a.joints.iter().find(|j| j.mates.contains(&"Lid".into())).unwrap();
    assert_eq!((lid.kind, lid.limits), (JointKind::Revolute, Some(LID_STOPS_FROM_REST)));
    assert!((DVec3::from_array(lid.axis).z.abs() - 1.0).abs() < 1e-9, "{:?}", lid.axis);
    let spin = a.joints.iter().find(|j| j.mates.contains(&"Spin".into())).unwrap();
    assert_eq!(spin.kind, JointKind::Continuous);
    let (leader, k) = spin.mimic.clone().expect("the gear makes Spin follow Lid");
    assert_eq!(leader, lid.name);
    // A 1:2 gear, opposite by default: Spin turns twice as far the other way.
    assert!((k + 2.0).abs() < 1e-12, "{k}");
    assert!(a.notes.iter().any(|n| n.contains("fixed where it stands")), "{:?}", a.notes);
}

/// The joints the importer read, by kind, with each moving joint's axis in the world.
fn read_back(scene: &Scene) -> Vec<(JointKind, Option<[f64; 2]>, DVec3, bool)> {
    let mut out: Vec<_> = scene
        .joints
        .iter()
        .map(|j| {
            let world = scene.world(j.parent) * j.frame;
            (j.kind, j.limits, world.transform_vector3(j.axis).normalize(), j.mimic.is_some())
        })
        .collect();
    out.sort_by_key(|(k, ..)| format!("{k:?}"));
    out
}

fn check_read(scene: &Scene, what: &str) {
    let joints = read_back(scene);
    let moving: Vec<_> = joints.iter().filter(|(k, ..)| *k != JointKind::Fixed).collect();
    assert_eq!(moving.len(), 2, "{what}: {joints:?}");
    for (kind, limits, axis, _) in &moving {
        assert!((axis.z.abs() - 1.0).abs() < 1e-6, "{what}: a joint turns about Z, not {axis}");
        if *kind == JointKind::Revolute {
            let [lo, hi] = limits.unwrap();
            let [expected_lo, expected_hi] = LID_STOPS_FROM_REST;
            assert!((lo - expected_lo).abs() < 1e-6 && (hi - expected_hi).abs() < 1e-6, "{what}: {lo} {hi}");
        }
    }
    assert!(joints.iter().any(|j| j.3), "{what}: the mimic joint comes back");
    assert_eq!(scene.nodes.iter().filter(|n| n.body.is_some()).count(), 4, "{what}: four bodies");
    // Each body's mesh sits where the assembly placed it: the shafts on the axis, the
    // block 50 mm along X, every top at 10 mm.
    let mut centres: Vec<(f64, f64)> = scene
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.body.is_some())
        .map(|(i, n)| {
            let m = &scene.meshes[n.body.unwrap().mesh];
            let w = scene.world(i);
            let pts: Vec<DVec3> = m.positions.iter().map(|p| w.transform_point3(*p)).collect();
            let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.x), h.max(p.x)));
            ((lo + hi) * 0.5, pts.iter().map(|p| p.z).fold(f64::MIN, f64::max))
        })
        .collect();
    centres.sort_by(|a, b| a.0.total_cmp(&b.0));
    for ((x, top), want) in centres.iter().zip([0.0, 0.0, 0.0, 50.0]) {
        assert!((x - want).abs() < 1e-3 && (top - 10.0).abs() < 1e-3, "{what}: {centres:?}");
    }
}

#[test]
fn urdf_and_usd_carry_the_hinges_the_gear_and_the_placements() {
    let dir = folder("robot");
    let mut doc = rig(&dir, false);
    let articulation = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    check_joints(&articulation);

    let urdf = dir.join("out/rig.urdf");
    std::fs::create_dir_all(urdf.parent().unwrap()).unwrap();
    let (_, files) = weigh(|w| export::export(&mut doc, &urdf, w)).unwrap();
    assert_eq!(files.last(), Some(&urdf));
    assert!(files.iter().any(|f| f.extension().is_some_and(|e| e == "stl")));
    check_read(&read(&urdf, &Options::default()).unwrap(), "URDF");

    let usd = dir.join("out/rig.usda");
    weigh(|w| export::export(&mut doc, &usd, w)).unwrap();
    check_read(&read(&usd, &Options::default()).unwrap(), "USD");

    // The export changes nothing in the assembly, and refuses another extension.
    assert!(!doc.is_dirty());
    assert!(weigh(|w| export::export(&mut doc, &dir.join("out/rig.step"), w)).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn export_uses_saved_placements_while_exploded_or_dragging() {
    let dir = folder("accepted");
    let (mut doc, [a, b]) = shafts(&dir, "Rig");
    doc.mate_origin("Ground", a, true, false).unwrap();
    let loose = component(b);
    doc.add_explode_step(vec![loose.clone()], DVec3::X, 75.0).unwrap();
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(dir.join("hinge.dwasm"), options()).unwrap();
    doc.finish_loading();
    let row = doc.table().find(&loose).unwrap();
    let paths = [dir.join("rig.urdf"), dir.join("rig.usda")];
    let files =
        |doc: &mut AssemblyDocument| paths.each_ref().map(|p| weigh(|w| export::export_files(doc, p, w)).unwrap().1);
    let accepted = files(&mut doc);

    doc.set_exploded(true).unwrap();
    assert_eq!(doc.table().world(row).translation, DVec3::X * 75.0);
    let exploded = files(&mut doc);
    assert!(doc.is_exploded());
    assert_eq!(doc.table().world(row).translation, DVec3::X * 75.0);

    doc.begin_drag(loose).unwrap();
    let later = DVec3::new(30.0, 20.0, 0.0);
    doc.preview_drag(Placement::translation(later)).unwrap();
    assert_eq!(doc.table().world(row).translation, later);
    let preview = files(&mut doc);
    assert!(doc.dragging());
    assert_eq!(doc.table().world(row).translation, later);
    doc.commit_drag().unwrap();
    assert_ne!(files(&mut doc), accepted, "export includes the drag after committing it");
    std::fs::remove_dir_all(dir).unwrap();
    for (format, (expected, (exploded, preview))) in
        ["URDF", "USD"].into_iter().zip(accepted.iter().zip(exploded.iter().zip(&preview)))
    {
        assert!(expected == exploded, "{format} changed with the exploded view");
        assert!(expected == preview, "{format} changed during a drag preview");
    }
}

#[test]
fn export_keeps_disconnected_hinges() {
    let dir = folder("disconnected");
    let (mut doc, ends) = shafts(&dir, "Rig");
    let file = dir.join("hinge.dwasm");
    let block = dir.join("block.dwprt");
    part(&block, false);
    let ground = doc.insert(reference(&file, &block), Placement::IDENTITY).unwrap();
    doc.finish_loading();
    doc.mate_origin("Ground", ground, true, false).unwrap();
    add_hinge(&mut doc, "Separate hinge", ends, None);
    // The first component starts fixed, which would join the hinge to the ground.
    doc.set_fixed(&ends[..1], false).unwrap();
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(&file, options()).unwrap();
    for extension in ["urdf", "usda"] {
        let scene = exported_scene(&mut doc, &dir.join(format!("rig.{extension}")));
        let kinds: Vec<_> = scene.joints.iter().map(|j| j.kind).collect();
        assert_eq!(kinds, [JointKind::Fixed, JointKind::Fixed, JointKind::Continuous], "{extension}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fixed_part_with_no_mate_belongs_to_the_ground_link() {
    let dir = folder("fixed");
    let (mut doc, [a, b]) = shafts(&dir, "Rig");
    doc.set_fixed(&[a, b], true).unwrap();
    let robot = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let links: Vec<usize> = robot.links.iter().map(|l| l.parts.len()).collect();
    let joints: Vec<_> = robot.joints.iter().map(|j| (j.kind, j.parent, j.child)).collect();
    assert_eq!((links, joints), (vec![0, 2], vec![(JointKind::Fixed, 0, 1)]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_keeps_mates_in_each_subassembly_occurrence() {
    let dir = folder("nested");
    let mut child = rig(&dir, false);
    child.save(None).unwrap();
    let file = dir.join("parent.dwasm");
    let mut doc = AssemblyDocument::new_with("Parent", options());
    doc.save(Some(&file)).unwrap();
    let child = reference(&file, &dir.join("rig.dwasm"));
    let turned = Placement::new(DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2), DVec3::X * 100.0);
    let placed = [doc.insert(child.clone(), Placement::IDENTITY).unwrap(), doc.insert(child, turned).unwrap()];
    doc.finish_loading();
    // Rigid, each rig is one body: only fixed joints hold its parts.
    let rigid = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    assert!(rigid.joints.iter().all(|j| j.kind == JointKind::Fixed), "{:?}", rigid.joints);
    for id in placed {
        doc.set_flexible(&component(id), true).unwrap();
    }
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(&file, options()).unwrap();
    let a = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let mut axes = Vec::new();
    for joint in &a.joints {
        if let Some((leader, multiplier)) = &joint.mimic {
            assert!((multiplier + 2.0).abs() < 1e-12, "{joint:?}");
            let leader = a.joints.iter().find(|j| j.name == *leader).unwrap();
            let holder = |link: usize| a.links[link].parts[0].path.to_string().split_once('/').unwrap().0.to_owned();
            assert_eq!(holder(leader.child), holder(joint.child));
            axes.push(DVec3::from_array(joint.axis));
        }
    }
    assert_eq!(axes.len(), 2, "each placed rig keeps its own gear and hinges");
    for want in [DVec3::Z, DVec3::X] {
        assert!(axes.iter().any(|axis| (*axis - want).length() < 1e-6), "{axes:?}");
    }
    for extension in ["urdf", "usda"] {
        let scene = exported_scene(&mut doc, &dir.join(format!("rig.{extension}")));
        assert_eq!(scene.joints.iter().filter(|j| j.kind == JointKind::Revolute).count(), 2, "{extension}");
        assert_eq!(scene.joints.iter().filter(|j| j.mimic.is_some()).count(), 2, "{extension}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A rigid sub-assembly held by mates on two of its parts is one body in the file: one joint
/// from the base carries all three mates, and the two parts are fixed to each other.
#[test]
fn export_makes_one_link_of_what_the_mates_hold_rigid() {
    let dir = folder("rigid-body");
    let block = dir.join("block.dwprt");
    part(&block, false);
    let pack = dir.join("pack.dwasm");
    let mut child = AssemblyDocument::new_with("Pack", options());
    child.save(Some(&pack)).unwrap();
    let base = child.insert(reference(&pack, &block), Placement::IDENTITY).unwrap();
    let pin = child.insert(reference(&pack, &block), Placement::translation(DVec3::new(30.0, 0.0, 0.0))).unwrap();
    child.finish_loading();
    child.mate_origin("O", base, true, false).unwrap();
    child.mate_lock("L", base, pin, false).unwrap();
    child.save(None).unwrap();
    let file = dir.join("root.dwasm");
    let mut doc = AssemblyDocument::new_with("Root", options());
    doc.save(Some(&file)).unwrap();
    let bed = doc.insert(reference(&file, &block), Placement::IDENTITY).unwrap();
    let sub = doc.insert(reference(&file, &pack), Placement::translation(DVec3::new(100.0, 40.0, 20.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("Bed", bed, true, false).unwrap();
    let inside = |c: ComponentId, plane: &str| EndpointSelector {
        path: component(sub).child(Step::component(c)),
        face: FaceSelector::Plane(plane.into()),
    };
    for (name, plane, to, distance) in [
        ("Height", "Top plane", base, "20 mm"),
        ("Across", "Right plane", pin, "130 mm"),
        ("Along", "Front plane", pin, "-40 mm"),
    ] {
        doc.mate_distance(name, &datum(bed, plane), &inside(to, plane), distance, Alignment::Aligned, false).unwrap();
    }
    let a = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    // Nothing can move against the bed, so the bed and both parts of the pack are one link,
    // held to base_link by one fixed joint.
    let parts: Vec<String> = a.links[1].parts.iter().map(|p| p.path.to_string()).collect();
    assert_eq!((a.links.len(), parts), (2, vec![format!("{bed}"), format!("{sub}/{base}"), format!("{sub}/{pin}")]));
    let joints: Vec<_> = a.joints.iter().map(|j| (j.kind, j.parent, j.child)).collect();
    assert_eq!(joints, [(JointKind::Fixed, 0, 1)], "{:?}", a.joints);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exported_hinge_stops_start_at_the_accepted_turn_in_either_order() {
    check_hinge_stops(false);
    check_hinge_stops(true);
}

fn check_hinge_stops(reversed: bool) {
    let dir = folder("stops");
    let (mut doc, [a, b]) = shafts(&dir, "Rig");
    doc.mate_origin("Ground", a, true, false).unwrap();
    let (ends, limits) = if reversed { ([b, a], [-45.0, 30.0]) } else { ([a, b], [-30.0, 45.0]) };
    add_hinge(&mut doc, "Hinge", ends, Some(limits));
    doc.begin_drag(component(b)).unwrap();
    let turn = DQuat::from_rotation_z(30_f64.to_radians());
    doc.preview_drag(Placement::new(turn, DVec3::ZERO)).unwrap();
    doc.commit_drag().unwrap();
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(dir.join("hinge.dwasm"), options()).unwrap();
    assert!(doc.assembly().component(b).unwrap().placement.rotation.angle_between(turn) < 1e-7);
    for extension in ["urdf", "usda"] {
        let scene = exported_scene(&mut doc, &dir.join(format!("rig.{extension}")));
        let (_, limits, axis, _) = read_back(&scene).into_iter().find(|j| j.0 == JointKind::Revolute).unwrap();
        assert!((axis - DVec3::Z).length() < 1e-6, "{extension}: {axis}");
        let [lo, hi] = limits.unwrap();
        assert!((lo + 60.0).abs() < 1e-6 && (hi - 15.0).abs() < 1e-6, "{extension}: {lo} {hi}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gear_multiplier_uses_the_exported_direction_of_each_hinge() {
    let dir = folder("reverse-gear");
    let mut doc = rig(&dir, true);
    let a = weigh(|w| export::articulate(&mut doc, w)).unwrap();
    let lid = a.joints.iter().find(|j| j.mates.iter().any(|m| m == "Lid")).unwrap();
    let spin = a.joints.iter().find(|j| j.mates.iter().any(|m| m == "Spin")).unwrap();
    assert_eq!(spin.mimic, Some((lid.name.clone(), 2.0)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lock_holds_an_existing_hinge_fixed_in_both_exports() {
    let dir = folder("locked");
    let (mut doc, [a, b]) = shafts(&dir, "Rig");
    doc.mate_origin("Ground", a, true, false).unwrap();
    add_hinge(&mut doc, "Hinge", [a, b], None);
    doc.mate_lock("Lock", a, b, false).unwrap();
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(dir.join("hinge.dwasm"), options()).unwrap();
    for extension in ["urdf", "usda"] {
        let scene = exported_scene(&mut doc, &dir.join(format!("rig.{extension}")));
        let kinds: Vec<_> = scene.joints.iter().map(|j| j.kind).collect();
        // Locked parts are one link, held to base_link.
        assert_eq!(kinds, [JointKind::Fixed], "{extension}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// An export asks whether parts overlap where they start and shows no more of it, so it does not
/// have them meshed finely to measure how deep they are into each other, as a check does.
#[test]
fn an_export_does_not_measure_the_overlaps_it_names() {
    let dir = folder("pressed");
    let (shaft, file) = (dir.join("shaft.dwprt"), dir.join("pressed.dwasm"));
    part(&shaft, true);
    let counting = Arc::new(Counting::new(kernel()));
    let options = OpenOptions { display: Some(Arc::new(KernelSource::new(counting.clone()))), ..options() };
    let mut doc = AssemblyDocument::new_with("Pressed", options);
    doc.save(Some(&file)).unwrap();
    // The upper one is 0.005 mm into the lower.
    for z in [0.0, 9.995] {
        doc.insert(reference(&file, &shaft), Placement::translation(DVec3::Z * z)).unwrap();
    }
    doc.finish_loading();
    let certified = || counting.take_routes().into_iter().filter(|(_, route)| *route == MeshRoute::Certified).count();
    let export = |doc: &mut AssemblyDocument| {
        // The check meshes the parts the export has built to weigh them, on the export's kernel.
        let a = weigh_on(counting.clone(), |w| export::articulate(doc, w)).unwrap();
        let overlaps = a.checks.iter().filter(|c| c.text.contains("overlap at the start")).count();
        assert_eq!(overlaps, 1, "{:?}", a.checks);
    };
    certified();
    export(&mut doc);
    assert_eq!(certified(), 1, "the one part is meshed once to see what is near it");
    export(&mut doc);
    assert_eq!(certified(), 0, "nothing is meshed again");
    let report = doc.check_interference(&CheckRequest::default()).unwrap();
    assert!(report.results[0].depth_mm.is_some(), "{report:?}");
    assert_eq!(certified(), 1, "a check measures the overlap on a finer mesh");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn urdf_accepts_hyphen_runs_and_xml_characters_in_names() {
    let dir = folder("xml");
    let (mut doc, [a, b]) = shafts(&dir, "Robot --- & <fixture>\u{1}");
    doc.mate_origin("Ground", a, true, false).unwrap();
    add_hinge(&mut doc, "Spin --- & <fixture>-", [a, b], None);
    let path = dir.join("rig & fixture.urdf");
    let scene = exported_scene(&mut doc, &path);
    assert!(scene.joints.iter().any(|j| j.kind == JointKind::Continuous));
    assert_eq!(scene.nodes.iter().filter(|n| n.body.is_some()).count(), 2);
    let xml = std::fs::read_to_string(path).unwrap();
    assert!(xml.contains("filename=\"rig &amp; fixture_meshes/"));
    for after in xml.split("<!--").skip(1) {
        let comment = after.split_once("-->").unwrap().0;
        assert!(!comment.contains("--") && !comment.ends_with('-'), "{comment:?}");
    }
    assert!(!xml.contains('\u{1}'), "XML 1.0 excludes this control character");
    std::fs::remove_dir_all(dir).unwrap();
}
