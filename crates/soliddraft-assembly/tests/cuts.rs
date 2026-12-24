//! Cuts and hole series through a stack of three plates, with every volume worked out by
//! hand.
//!
//! The plate is 40 x 40 x 10, centred in plan and rising along +Z. Three of the one file
//! stack from z = 0: the top one at z = 20, the middle one at z = 10, the bottom one at 0.
//! An M6 series from the top face drills 6.6 mm (ISO 273 medium) through the upper two and
//! 5 mm (the tap drill) through the bottom one. The head of an M6 screw is 9 mm across
//! here (ISO 4762's least, 1.5 x 6), so the screw bears on a hole narrower than that and
//! passes one wider.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, BomView, CheckRequest, ComponentId, CutKind, CutProfile, CutRole, CutScope, CutStart,
    EndpointSelector, FaceSelector, KernelSource, LastHole, NewCut, OccurrencePath, OpenOptions, Outcome, Placement,
    SharedParts, write_step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::hole_wizard::HoleFit;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FaceRef, FeatureKind, ProfileSource,
    SketchFeature, SketchPlane,
};

const PLATE: f64 = 40.0 * 40.0 * 10.0;
/// What an M6 clearance hole and an M6 tapped hole take out of a plate.
const CLEAR: f64 = PI / 4.0 * 6.6 * 6.6 * 10.0;
const TAP: f64 = PI / 4.0 * 5.0 * 5.0 * 10.0;

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-cuts-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

fn plate(path: &Path) {
    holed_plate(path, None);
}

/// The plate, with a hole of its own through it at (10, 5) when `hole` gives a diameter.
fn holed_plate(path: &Path, hole: Option<f64>) {
    let mut doc = Document::new("Plate", kernel());
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), 40.0, 40.0).unwrap();
    if let Some(diameter) = hole {
        sketch.circle_at(P2::new(10.0, 5.0), diameter).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let add = |doc: &mut Document, kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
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

/// Sets the saved plate's thickness, keeping its features' ids.
fn set_height(path: &Path, height: f64) {
    let mut doc = Document::open(path, kernel()).unwrap();
    let id = doc.features()[1].id;
    let FeatureKind::Extrude(mut extrude) = doc.feature(id).unwrap().kind.clone() else { panic!("an extrusion") };
    extrude.end = EndCondition::Blind { depth: height };
    doc.execute(Command::EditFeature { id, kind: FeatureKind::Extrude(extrude) }).unwrap();
    doc.save(path).unwrap();
}

/// An assembly at `root` placing the plate at each of `at`.
fn stack(root: &Path, part: &Path, at: &[f64]) -> (AssemblyDocument, Vec<ComponentId>) {
    let parts: Vec<(&Path, f64)> = at.iter().map(|z| (part, *z)).collect();
    pile(root, &parts)
}

/// An assembly at `root` placing each file at its height.
fn pile(root: &Path, parts: &[(&Path, f64)]) -> (AssemblyDocument, Vec<ComponentId>) {
    let mut doc = AssemblyDocument::new_with("Stack", options());
    doc.save(Some(root)).unwrap();
    let ids = parts
        .iter()
        .map(|(part, z)| {
            let i = identify_file(part).unwrap();
            let mut reference = DocRef::new(i.id, i.kind, "", i.revision);
            reference.set_path(root, part);
            doc.insert(reference, Placement::translation(DVec3::new(0.0, 0.0, *z))).unwrap()
        })
        .collect();
    doc.finish_loading();
    (doc, ids)
}

/// The top face of `component` at (10, 5) on it.
fn top(component: ComponentId) -> CutStart {
    let (point, normal, x_dir) = ([10.0, 5.0, 10.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    CutStart { path: component.into(), point, normal, x_dir, face: None }
}

fn series(start: CutStart, parts: Vec<OccurrencePath>) -> NewCut {
    let kind = CutKind::HoleSeries {
        size: "M6".into(),
        fit: HoleFit::Normal,
        last: LastHole::Tapped,
        class: None,
        depth: None,
    };
    NewCut { name: None, start, kind, parts }
}

fn volume(doc: &mut AssemblyDocument) -> f64 {
    let source = KernelSource::new(kernel());
    let report = doc.mass_report(&source, &|k, b| k.mass_properties(b).map_err(|e| e.to_string()));
    assert!(report.left_out.is_empty(), "{:?}", report.left_out);
    report.volume_mm3
}

fn assert_volume(doc: &mut AssemblyDocument, expected: f64) {
    let found = volume(doc);
    assert!((found - expected).abs() < 0.5, "volume {found}, expected {expected}: {:?}", doc.cut_states());
}

fn roles(doc: &mut AssemblyDocument) -> Vec<(String, Option<CutRole>)> {
    doc.cut_states().iter().map(|s| (s.path.to_string(), s.role)).collect()
}

/// Each row of the bill: its name and quantity.
fn bill(doc: &mut AssemblyDocument) -> Vec<(String, u32)> {
    let mut rows: Vec<_> = doc.bom(BomView::Parts).lines.into_iter().map(|l| (l.name, l.quantity)).collect();
    rows.sort();
    rows
}

#[test]
fn a_hole_series_sizes_each_plate_and_follows_it_in_its_configuration() {
    let dir = folder("series");
    let (part, root) = (dir.join("plate.dwprt"), dir.join("stack.dwasm"));
    plate(&part);
    let before = identify_file(&part).unwrap().revision;
    let (mut doc, ids) = stack(&root, &part, &[20.0, 10.0, 0.0]);
    let [upper, middle, lower] = ids[..] else { unreachable!() };
    let open = doc.add_configuration("Open").unwrap();
    let default = doc.assembly().active_configuration().unwrap().id;

    let start = top(upper);
    let kind = series(start.clone(), Vec::new()).kind;
    let parts = doc.parts_reached(&start, &kind);
    assert_eq!(parts, [upper, middle, lower].map(OccurrencePath::from));
    doc.add_cut(series(start, parts), CutScope::ThisConfiguration).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
    assert_eq!(bill(&mut doc), [("plate (M6 clearance)".into(), 2), ("plate (M6 tapped)".into(), 1)]);
    let tapped = doc.cut_states().iter().find(|s| s.role == Some(CutRole::Tapped)).unwrap().path.clone();
    assert_eq!(tapped, lower.into());

    // The configuration the series was not made in keeps the plain plates.
    doc.activate_configuration(open).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE);
    doc.activate_configuration(default).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);

    // A plate moved off the line loses its hole; one shifted along the face keeps it where
    // the line now crosses it.
    let shift = |doc: &mut AssemblyDocument, id: ComponentId, x: f64| {
        doc.move_to(&[(id.into(), Placement::translation(DVec3::new(x, 0.0, 10.0)))]).unwrap();
    };
    shift(&mut doc, middle, 100.0);
    assert_volume(&mut doc, 3.0 * PLATE - CLEAR - TAP);
    assert_eq!(roles(&mut doc).iter().filter(|(_, role)| role.is_none()).count(), 1);
    shift(&mut doc, middle, 3.0);
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
    assert!(doc.undo() && doc.undo());
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);

    // Turned over, the plate is entered through its other face; tipped, through none.
    let turn = |doc: &mut AssemblyDocument, id: ComponentId, angle: f64| {
        let turned = Placement::new(DQuat::from_rotation_x(angle), DVec3::new(0.0, 0.0, 0.0));
        let about = turned.apply(DVec3::new(0.0, 0.0, 5.0));
        let placed = Placement::new(turned.rotation, DVec3::new(0.0, 0.0, 15.0) - about);
        doc.move_to(&[(id.into(), placed)]).unwrap();
    };
    turn(&mut doc, middle, PI);
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
    turn(&mut doc, middle, 0.001);
    assert_volume(&mut doc, 3.0 * PLATE - CLEAR - TAP);
    let why = doc.cut_states().iter().find(|s| s.role.is_none()).and_then(|s| s.problem.clone()).unwrap();
    assert!(why.contains("square"), "{why}");
    assert!(doc.undo() && doc.undo());

    let written = write_step(&mut doc, &KernelSource::new(kernel())).unwrap();
    assert_eq!((written.parts, written.occurrences), (2, 3), "{:?}", written.notes);

    doc.save(None).unwrap();
    assert_eq!(identify_file(&part).unwrap().revision, before, "the part file is not written");
    let mut reopened = AssemblyDocument::open(&root, options()).unwrap();
    assert_eq!(reopened.assembly().format, "soliddraft-assembly/8");
    assert_volume(&mut reopened, 3.0 * PLATE - 2.0 * CLEAR - TAP);
}

#[test]
fn a_plain_cut_stops_at_its_depth() {
    let dir = folder("cut");
    let (part, root) = (dir.join("plate.dwprt"), dir.join("stack.dwasm"));
    plate(&part);
    let (mut doc, ids) = stack(&root, &part, &[20.0, 10.0, 0.0]);
    let profile = CutProfile::Rectangle { width: 10.0, height: 8.0 };
    let kind = CutKind::Cut { profile, depth: Some(15.0) };
    let start = top(ids[0]);
    let parts = doc.parts_reached(&start, &kind);
    assert_eq!(parts.len(), 2, "the bottom plate is deeper than the cut");
    let cut = doc.add_cut(NewCut { name: None, start: start.clone(), kind, parts }, CutScope::ThisConfiguration);
    let cut = cut.unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 80.0 * 10.0 - 80.0 * 5.0);

    // Through everything, the three plates lose the same and are one row of the bill,
    // wherever each sits along the cut.
    let kind = CutKind::Cut { profile, depth: None };
    let parts = doc.parts_reached(&start, &kind);
    doc.edit_cut(cut, NewCut { name: None, start: start.clone(), kind, parts }).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 3.0 * 80.0 * 10.0);
    assert_eq!(bill(&mut doc), [("plate (cut)".into(), 3)]);

    // A blind cut is measured from its face, wherever the part's next revision puts it.
    let kind = CutKind::Cut { profile, depth: Some(4.0) };
    doc.edit_cut(cut, NewCut { name: None, start, kind, parts: vec![ids[0].into()] }).unwrap();
    set_height(&part, 12.0);
    doc.save(None).unwrap();
    let report = doc.rebuild();
    assert!(report.refusal.is_none(), "{report:?}");
    doc.finish_loading();
    assert_volume(&mut doc, 3.0 * PLATE * 1.2 - 80.0 * 4.0);
}

#[test]
fn a_screw_starts_on_whatever_lies_under_its_head() {
    let dir = folder("head");
    let [plain, pilot, wide, window] = ["plain", "pilot", "wide", "window"].map(|n| dir.join(format!("{n}.dwprt")));
    plate(&plain);
    holed_plate(&pilot, Some(3.0));
    holed_plate(&wide, Some(8.0));
    holed_plate(&window, Some(12.0));
    let bore = |d: f64| PI / 4.0 * d * d * 10.0;
    let parts: [(&Path, f64); 5] = [(&plain, 30.0), (&pilot, 20.0), (&wide, 10.0), (&window, 0.0), (&plain, -10.0)];
    let (mut doc, ids) = pile(&dir.join("stack.dwasm"), &parts);
    let own = 5.0 * PLATE - bore(3.0) - bore(8.0) - bore(12.0);
    assert_volume(&mut doc, own);

    let start = top(ids[0]);
    let kind = series(start.clone(), Vec::new()).kind;
    let reached = doc.parts_reached(&start, &kind);
    assert_eq!(reached, [ids[0], ids[1], ids[2], ids[4]].map(OccurrencePath::from), "the window lets it by");
    let cut = doc.add_cut(series(start.clone(), reached), CutScope::ThisConfiguration).unwrap();
    // The pilot hole is opened out, the 8 mm one is wide enough already.
    assert_volume(&mut doc, own - CLEAR - (CLEAR - bore(3.0)) - TAP);
    let expected = [("pilot (M6 clearance)", 1), ("plain (M6 clearance)", 1), ("plain (M6 tapped)", 1)];
    let mut rows: Vec<(String, u32)> = expected.map(|(n, q)| (n.into(), q)).to_vec();
    rows.extend([("wide".into(), 1), ("window".into(), 1)]);
    rows.sort();
    assert_eq!(bill(&mut doc), rows);
    assert!(doc.cut_states().iter().all(|s| s.problem.is_none()), "{:?}", doc.cut_states());

    // A thread cannot be cut in a hole wider than its drill.
    let pair = [ids[0], ids[2]].map(OccurrencePath::from).to_vec();
    doc.edit_cut(cut, series(start.clone(), pair)).unwrap();
    assert_volume(&mut doc, own - CLEAR);
    let why = doc.cut_states().iter().find_map(|s| s.problem.clone()).unwrap();
    assert!(why.contains("wider hole"), "{why}");

    // A tapped hole that stops 6 mm down, with its drill's point below.
    let pair = [ids[0], ids[4]].map(OccurrencePath::from).to_vec();
    let mut blind = series(start, pair);
    let CutKind::HoleSeries { depth, .. } = &mut blind.kind else { unreachable!() };
    *depth = Some(6.0);
    doc.edit_cut(cut, blind).unwrap();
    let point = PI * 2.5 * 2.5 * (2.5 / 59.0_f64.to_radians().tan()) / 3.0;
    assert_volume(&mut doc, own - CLEAR - PI / 4.0 * 25.0 * 6.0 - point);
}

#[test]
fn a_sub_assemblys_holes_show_where_it_is_placed() {
    let dir = folder("sub");
    let (part, inner, outer) = (dir.join("plate.dwprt"), dir.join("pair.dwasm"), dir.join("top.dwasm"));
    plate(&part);
    let (mut pair, ids) = stack(&inner, &part, &[10.0, 0.0]);
    let parts: Vec<OccurrencePath> = ids.iter().map(|&id| id.into()).collect();
    pair.add_cut(series(top(ids[0]), parts), CutScope::ThisConfiguration).unwrap();
    pair.save(None).unwrap();
    let (mut doc, _) = pile(&outer, &[(&inner, 0.0), (&inner, 40.0)]);
    assert_volume(&mut doc, 4.0 * PLATE - 2.0 * CLEAR - 2.0 * TAP);
}

#[test]
fn holes_written_into_shared_parts_leave_the_other_assembly_alone() {
    let dir = folder("parts");
    let (part, root) = (dir.join("plate.dwprt"), dir.join("stack.dwasm"));
    plate(&part);
    let other_root = dir.join("other.dwasm");
    let (mut other, _) = stack(&other_root, &part, &[0.0]);
    other.save(None).unwrap();
    let (mut doc, ids) = stack(&root, &part, &[20.0, 10.0, 0.0]);
    let parts: Vec<OccurrencePath> = ids.iter().map(|&id| id.into()).collect();
    let cut = doc.add_cut(series(top(ids[0]), parts), CutScope::ThisConfiguration).unwrap();
    doc.save(None).unwrap();

    let plan = doc.plan_holes_write(cut).unwrap();
    assert_eq!(plan.parts.len(), 1);
    assert_eq!(plan.parts[0].used_by, std::slice::from_ref(&other_root));
    let done = doc.write_holes(cut, SharedParts::NewConfiguration).unwrap();
    assert_eq!(done.files, std::slice::from_ref(&part));
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
    assert!(!doc.cut_out_of_date(cut));
    let mut other = AssemblyDocument::open(&other_root, options()).unwrap();
    other.rebuild();
    assert_volume(&mut other, PLATE);

    // The holes follow a moved plate when they are written again.
    doc.move_to(&[(ids[1].into(), Placement::translation(DVec3::new(3.0, 0.0, 10.0)))]).unwrap();
    assert!(doc.cut_out_of_date(cut));
    doc.write_holes(cut, SharedParts::NewConfiguration).unwrap();
    assert!(!doc.cut_out_of_date(cut), "{:?}", doc.cut_states());
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
}

#[test]
fn interference_checks_and_mates_read_the_cut_parts() {
    let dir = folder("exact");
    let (part, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    plate(&part);
    let mut doc = Document::new("Pin", kernel());
    let mut sketch = Sketch::new();
    sketch.circle_at(P2::new(0.0, 0.0), 4.9).unwrap();
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let add = |doc: &mut Document, kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let s = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let boss = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: s },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 30.0 },
        reverse: false,
        options: Default::default(),
    };
    add(&mut doc, FeatureKind::Extrude(boss));
    doc.save(&pin).unwrap();
    let parts: [(&Path, f64); 4] = [(&part, 20.0), (&part, 10.0), (&part, 0.0), (&pin, 0.0)];
    let (mut doc, ids) = pile(&dir.join("stack.dwasm"), &parts);
    let shank = ids[3];
    doc.move_to(&[(shank.into(), Placement::translation(DVec3::new(10.0, 5.0, 0.0)))]).unwrap();
    let through = |doc: &mut AssemblyDocument| {
        let report = doc.check_interference(&CheckRequest::default()).unwrap();
        let of_pin = |p: &&soliddraft_assembly::PairResult| p.a == shank.into() || p.b == shank.into();
        report.results.iter().filter(of_pin).filter(|p| p.outcome == Outcome::Interferes).count()
    };
    assert_eq!(through(&mut doc), 3, "the pin goes through solid plates");
    let cut: Vec<OccurrencePath> = ids[..3].iter().map(|&id| id.into()).collect();
    let holes = doc.add_cut(series(top(ids[0]), cut), CutScope::ThisConfiguration).unwrap();
    assert_eq!(through(&mut doc), 0, "the holes clear it");

    // A face the series made can be mated to, and only the cut part has it.
    let curved = |doc: &AssemblyDocument, id: ComponentId| {
        let mesh = doc.placed_occurrence(&id.into()).unwrap().mesh.unwrap();
        let bends = |f: &&soliddraft_assembly::MeshFace| {
            let (first, count) = (f.first as usize * 3, f.count as usize * 3);
            let normals = mesh.indices[first..first + count].iter().map(|&i| mesh.normals[i as usize]);
            let start = mesh.normals[mesh.indices[first] as usize];
            normals.into_iter().any(|n| (0..3).any(|k| (n[k] - start[k]).abs() > 0.1))
        };
        let name = &mesh.faces.iter().find(bends).expect("a round face").name;
        serde_json::from_str::<FaceRef>(name).unwrap()
    };
    let end = |id: ComponentId, face| EndpointSelector { path: id.into(), face: FaceSelector::Picked(face) };
    let (bore, side) = (curved(&doc, ids[0]), curved(&doc, shank));
    doc.mate_concentric("Fit", &end(ids[0], bore), &end(shank, side), Alignment::Aligned, false, false).unwrap();

    // Update reads the changed plate cut again, and the mate still finds its hole there:
    // the start stays on the face, which has moved.
    doc.save(None).unwrap();
    set_height(&part, 12.0);
    let report = doc.rebuild();
    assert!(report.refusal.is_none() && report.mate_refusal.is_none(), "{report:?}");
    doc.finish_loading();
    assert!(doc.assembly().unresolved_mates.is_empty(), "the mate is kept");
    assert_eq!(through(&mut doc), 0, "and the holes are still there");

    // With the series gone the mate has lost its face and is marked; undo gives both back.
    doc.delete_cut(holes).unwrap();
    assert_eq!(doc.assembly().unresolved_mates.len(), 1);
    assert!(doc.undo());
    doc.finish_loading();
    assert!(doc.assembly().unresolved_mates.is_empty());

    // Written into the parts, the hole is the part's own and the mate is on that one.
    doc.save(None).unwrap();
    doc.write_holes(holes, SharedParts::NewConfiguration).unwrap();
    doc.finish_loading();
    assert!(doc.assembly().unresolved_mates.is_empty(), "the mate follows the hole into the part");
    assert_eq!(through(&mut doc), 0);
}
