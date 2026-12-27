//! Cuts and hole series through a stack of three plates, with every volume worked out by
//! hand.
//!
//! The plate is 40 x 40 x 10, centred in plan and rising along +Z. Three of the one file
//! stack from z = 0: the top one at z = 20, the middle one at z = 10, the bottom one at 0.
//! An M6 series from the top face drills 6.6 mm (ISO 273 medium) through the upper two and
//! 5 mm (the tap drill) through the bottom one. The head of an M6 screw is 9 mm across
//! here (ISO 4762's least, 1.5 x 6), so the screw bears on a hole narrower than that and
//! passes one wider.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, BomView, CheckRequest, ComponentId, CutInto, CutKind, CutProfile, CutRole, CutScope,
    CutStart, Direction, DiskFiles, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource, LastHole,
    MirrorChoice, MirrorPlane, NewCut, OccurrencePath, OpenOptions, Outcome, PatternRule, Placement, SharedParts,
    write_step,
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

/// The parts shown that a cut reaches.
fn reached(doc: &mut AssemblyDocument, start: &CutStart, kind: &CutKind) -> Vec<OccurrencePath> {
    doc.parts_reached(start, kind).into_iter().filter(|r| !r.hidden).map(|r| r.path).collect()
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
    report.volume_mm3.without_mark()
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
    let parts = reached(&mut doc, &start, &kind);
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
    let parts = reached(&mut doc, &start, &kind);
    assert_eq!(parts.len(), 2, "the bottom plate is deeper than the cut");
    let cut = doc.add_cut(NewCut { name: None, start: start.clone(), kind, parts }, CutScope::ThisConfiguration);
    let cut = cut.unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 80.0 * 10.0 - 80.0 * 5.0);

    // Through everything, the three plates lose the same and are one row of the bill,
    // wherever each sits along the cut.
    let kind = CutKind::Cut { profile, depth: None };
    let parts = reached(&mut doc, &start, &kind);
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
    let reached = reached(&mut doc, &start, &kind);
    let drilled = [ids[0], ids[1], ids[4]].map(OccurrencePath::from);
    assert_eq!(reached, drilled, "it goes through the two wider holes without touching them");
    let cut = doc.add_cut(series(start.clone(), reached), CutScope::ThisConfiguration).unwrap();
    // The pilot hole is opened out, the 8 mm one is wide enough already.
    assert_volume(&mut doc, own - CLEAR - (CLEAR - bore(3.0)) - TAP);
    let expected = [("pilot (M6 clearance)", 1), ("plain (M6 clearance)", 1), ("plain (M6 tapped)", 1)];
    let mut rows: Vec<(String, u32)> = expected.map(|(n, q)| (n.into(), q)).to_vec();
    rows.extend([("wide".into(), 1), ("window".into(), 1)]);
    rows.sort();
    assert_eq!(bill(&mut doc), rows);
    assert!(doc.cut_states().iter().all(|s| s.problem.is_none()), "{:?}", doc.cut_states());

    // A part it takes nothing from holds no screw, and says so when it is asked for.
    let pair = [ids[0], ids[2]].map(OccurrencePath::from).to_vec();
    doc.edit_cut(cut, series(start.clone(), pair)).unwrap();
    assert_volume(&mut doc, own - CLEAR);
    let why = doc.cut_states().iter().find_map(|s| s.problem.clone()).unwrap();
    assert!(why.contains("takes nothing from it"), "{why}");

    // One wider than the drill but not than the screw would be opened out, and cannot be tapped.
    let mid = dir.join("mid.dwprt");
    holed_plate(&mid, Some(6.0));
    let (mut loose, two) = pile(&dir.join("loose.dwasm"), &[(&plain, 10.0), (&mid, 0.0)]);
    let both = two.iter().map(|&id| id.into()).collect();
    loose.add_cut(series(top(two[0]), both), CutScope::ThisConfiguration).unwrap();
    let why = loose.cut_states().iter().find_map(|s| s.problem.clone()).unwrap();
    assert!(why.contains("cannot be tapped"), "{why}");

    // A tapped hole that stops 6 mm down, with its drill's point below.
    let pair = [ids[0], ids[4]].map(OccurrencePath::from).to_vec();
    let mut blind = series(start, pair);
    let CutKind::HoleSeries { depth, .. } = &mut blind.kind else { unreachable!() };
    *depth = Some(6.0);
    doc.edit_cut(cut, blind).unwrap();
    let point = PI * 2.5 * 2.5 * (2.5 / 59.0_f64.to_radians().tan()) / 3.0;
    assert_volume(&mut doc, own - CLEAR - PI / 4.0 * 25.0 * 6.0 - point);
}

/// Whether a cut takes something is read off the part's boundary: a drill as wide as the hole
/// already there runs along its wall and moves nothing, and one a hair wider moves it.
#[test]
fn a_drill_as_wide_as_the_hole_takes_nothing() {
    let dir = folder("same");
    let [plain, same, tighter] = ["plain", "same", "tighter"].map(|n| dir.join(format!("{n}.dwprt")));
    plate(&plain);
    holed_plate(&same, Some(6.6));
    holed_plate(&tighter, Some(6.5999));
    let (mut doc, ids) = pile(&dir.join("stack.dwasm"), &[(&plain, 20.0), (&same, 10.0), (&tighter, 0.0)]);
    let mut clear = series(top(ids[0]), ids.iter().map(|&id| id.into()).collect());
    let CutKind::HoleSeries { last, .. } = &mut clear.kind else { unreachable!() };
    *last = LastHole::Clearance;
    doc.add_cut(clear, CutScope::ThisConfiguration).unwrap();
    let states = doc.cut_states();
    let spared: Vec<&str> = states.iter().filter(|s| s.role.is_none()).map(|s| s.label.as_str()).collect();
    assert_eq!((states.len(), spared), (3, vec!["same<1>"]), "{states:?}");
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

/// A hole along Z in the assembly's frame: where, and its diameter, in hundredths.
type Hole = (i64, i64, i64);

/// The round holes of every part that is not suppressed, by path, read from its picture.
fn holes(doc: &mut AssemblyDocument) -> BTreeMap<String, Vec<Hole>> {
    doc.finish_loading();
    let mut out = BTreeMap::new();
    for o in doc.placed_occurrences().into_iter().filter(|o| o.is_active_leaf()) {
        let mesh = o.mesh.as_ref().unwrap_or_else(|| panic!("{} has no picture", o.path));
        let mut found: Vec<Hole> = Vec::new();
        for face in &mesh.faces {
            let used = &mesh.indices[face.first as usize * 3..(face.first + face.count) as usize * 3];
            let normal = |i: u32| DVec3::from(mesh.normals[i as usize].map(f64::from));
            if used.iter().all(|&i| normal(i).distance(normal(used[0])) < 0.1) {
                continue;
            }
            let at = used.iter().map(|&i| o.placement.apply(DVec3::from(mesh.positions[i as usize].map(f64::from))));
            let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
            at.for_each(|p| (low, high) = (low.min(p), high.max(p)));
            let tenths = |v: f64| (v * 10.0).round() as i64 * 10;
            let middle = (low + high) / 2.0;
            found.push((tenths(middle.x), tenths(middle.y), tenths(high.x - low.x)));
        }
        found.sort();
        found.dedup();
        if !found.is_empty() {
            out.insert(o.path.to_string(), found);
        }
    }
    out
}

const WIDE: i64 = 660;
const DRILL: i64 = 500;

/// An assembly as its file alone shows it, with nothing to build parts with.
fn from_file(file: &Path) -> AssemblyDocument {
    let options = OpenOptions { display: None, revisions: None, ..options() };
    AssemblyDocument::open(file, options).unwrap()
}

/// Checks the holes of every part against `expected`, here and in the file saved and opened.
fn assert_holes(doc: &mut AssemblyDocument, expected: &[(ComponentId, Hole)]) {
    let expected: BTreeMap<String, Vec<Hole>> =
        expected.iter().map(|(id, hole)| (OccurrencePath::from(*id).to_string(), vec![*hole])).collect();
    assert_eq!(holes(doc), expected, "{:?}", doc.cut_states());
    let file = doc.save(None).unwrap();
    let mut reopened = from_file(&file);
    assert_eq!(holes(&mut reopened), expected, "reopened: {:?}", reopened.cut_states());
}

fn at(x: f64, z: f64) -> Placement {
    Placement::translation(DVec3::new(x, 0.0, z))
}

/// Three plates with an M6 series through them from the top one's face.
fn drilled_stack(name: &str) -> (AssemblyDocument, [ComponentId; 3], u32, PathBuf) {
    let dir = folder(name);
    let part = dir.join("plate.dwprt");
    plate(&part);
    let (mut doc, ids) = stack(&dir.join("stack.dwasm"), &part, &[20.0, 10.0, 0.0]);
    let parts = ids.iter().map(|&id| id.into()).collect();
    let cut = doc.add_cut(series(top(ids[0]), parts), CutScope::AllConfigurations).unwrap();
    (doc, ids.try_into().unwrap(), cut, dir)
}

fn into_parts(doc: &mut AssemblyDocument, cut: u32) {
    doc.save(None).unwrap();
    doc.write_holes(cut, SharedParts::NewConfiguration).unwrap();
    assert!(!doc.cut_out_of_date(cut), "{:?}", doc.cut_states());
}

#[test]
fn deleting_a_part_works_the_other_holes_out_again() {
    let (mut doc, [upper, middle, lower], _, _) = drilled_stack("delete");
    let all = [(upper, (1000, 500, WIDE)), (middle, (1000, 500, WIDE)), (lower, (1000, 500, DRILL))];
    assert_holes(&mut doc, &all);
    doc.delete(&[lower]).unwrap();
    assert_holes(&mut doc, &[(upper, (1000, 500, WIDE)), (middle, (1000, 500, DRILL))]);
    assert!(doc.undo());
    assert_holes(&mut doc, &all);
    // The series goes with the part it starts on.
    doc.delete(&[upper]).unwrap();
    assert_holes(&mut doc, &[]);
    assert!(doc.assembly().cuts.is_empty() && doc.cut_states().is_empty());
    assert!(doc.undo());
    assert_holes(&mut doc, &all);
}

#[test]
fn a_part_beside_the_line_takes_no_place_in_the_screws_order() {
    let dir = folder("beside");
    let part = dir.join("plate.dwprt");
    plate(&part);
    let (mut doc, ids) = stack(&dir.join("stack.dwasm"), &part, &[20.0, 10.0, 0.0, -30.0]);
    // Its edge is 3.8 mm from the axis: under the head, outside both holes.
    doc.move_to(&[(ids[3].into(), at(33.8, -30.0))]).unwrap();
    let start = top(ids[0]);
    let kind = series(start.clone(), Vec::new()).kind;
    assert_eq!(reached(&mut doc, &start, &kind), [ids[0], ids[1], ids[2]].map(OccurrencePath::from));
    let all = ids.iter().map(|&id| id.into()).collect();
    doc.add_cut(series(start, all), CutScope::ThisConfiguration).unwrap();
    let on = |id, d| (id, (1000, 500, d));
    assert_holes(&mut doc, &[on(ids[0], WIDE), on(ids[1], WIDE), on(ids[2], DRILL)]);
    let beside = doc.cut_states().iter().find(|s| s.path == ids[3].into()).unwrap();
    assert!(beside.role.is_none() && beside.problem.is_some(), "{beside:?}");
}

#[test]
fn writing_again_moves_only_the_holes_of_the_part_that_moved() {
    let (mut doc, [upper, middle, lower], cut, _) = drilled_stack("rewrite");
    into_parts(&mut doc, cut);
    let all = [(upper, (1000, 500, WIDE)), (middle, (1000, 500, WIDE)), (lower, (1000, 500, DRILL))];
    assert_holes(&mut doc, &all);
    doc.move_to(&[(middle.into(), at(3.0, 10.0))]).unwrap();
    assert!(doc.cut_out_of_date(cut));
    assert_holes(&mut doc, &[all[0], (middle, (1300, 500, WIDE)), all[2]]);
    into_parts(&mut doc, cut);
    assert_holes(&mut doc, &all);
    // And back: the two that are alike share a configuration again.
    doc.move_to(&[(middle.into(), at(0.0, 10.0))]).unwrap();
    into_parts(&mut doc, cut);
    assert_holes(&mut doc, &all);
    let configurations = doc.configurations_for(upper).unwrap();
    assert_eq!(configurations, ["Default", "Hole series 1", "Hole series 1 2"]);
}

#[test]
fn a_written_series_follows_the_assemblys_configurations() {
    let dir = folder("written-configurations");
    let files = ["a", "b", "c"].map(|n| dir.join(format!("{n}.dwprt")));
    files.iter().for_each(|f| plate(f));
    let heights: Vec<(&Path, f64)> = files.iter().map(PathBuf::as_path).zip([20.0, 10.0, 0.0]).collect();
    for scope in [CutScope::ThisConfiguration, CutScope::AllConfigurations] {
        let (mut doc, ids) = pile(&dir.join(format!("{scope:?}.dwasm")), &heights);
        let open = doc.add_configuration("Open").unwrap();
        let default = doc.assembly().active_configuration().unwrap().id;
        let parts = ids.iter().map(|&id| id.into()).collect();
        let into = CutInto::Parts(SharedParts::NewConfiguration);
        doc.put_cut(None, series(top(ids[0]), parts), scope, into).unwrap();
        let on = |id, d| (id, (1000, 500, d));
        let all = [on(ids[0], WIDE), on(ids[1], WIDE), on(ids[2], DRILL)];
        assert_holes(&mut doc, &all);
        doc.activate_configuration(open).unwrap();
        assert_holes(&mut doc, if scope == CutScope::ThisConfiguration { &[] } else { &all });
        // A plate that sits elsewhere in one configuration has its hole elsewhere there only.
        if scope == CutScope::AllConfigurations {
            doc.move_to(&[(ids[1].into(), at(3.0, 10.0))]).unwrap();
            let cut = doc.assembly().cuts[0].id;
            doc.write_holes(cut, SharedParts::NewConfiguration).unwrap();
            assert_holes(&mut doc, &all);
        }
        doc.activate_configuration(default).unwrap();
        assert_holes(&mut doc, &all);
    }
}

#[test]
fn written_holes_go_when_they_are_suppressed_dropped_or_off_the_line() {
    let (mut doc, [upper, middle, lower], cut, dir) = drilled_stack("take-out");
    let all = [(upper, (1000, 500, WIDE)), (middle, (1000, 500, WIDE)), (lower, (1000, 500, DRILL))];
    into_parts(&mut doc, cut);
    doc.set_cut_suppressed(cut, true).unwrap();
    assert_holes(&mut doc, &[]);
    doc.set_cut_suppressed(cut, false).unwrap();
    assert_holes(&mut doc, &all);
    // Unticked.
    doc.edit_cut(cut, series(top(upper), vec![upper.into(), lower.into()])).unwrap();
    assert_holes(&mut doc, &[all[0], all[2]]);
    assert!(doc.undo());
    assert_holes(&mut doc, &all);
    // Taken out in the part itself: the series says so, and puts them back when asked.
    let mut part = Document::open(dir.join("plate.dwprt"), kernel()).unwrap();
    let hole = part.features().iter().find(|f| matches!(f.kind, FeatureKind::Hole(_))).unwrap().id;
    part.execute(Command::DeleteFeature { id: hole }).unwrap();
    part.save(dir.join("plate.dwprt")).unwrap();
    assert!(doc.rebuild().refusal.is_none());
    doc.finish_loading();
    assert!(holes(&mut doc).len() < 3 && doc.cut_out_of_date(cut));
    into_parts(&mut doc, cut);
    assert_holes(&mut doc, &all);
    // Off the line.
    doc.move_to(&[(middle.into(), at(100.0, 10.0))]).unwrap();
    into_parts(&mut doc, cut);
    assert_holes(&mut doc, &[all[0], all[2]]);
    // Back into the assembly: the file keeps nothing of it.
    let parts = [upper, middle, lower].map(OccurrencePath::from).to_vec();
    doc.put_cut(Some(cut), series(top(upper), parts), CutScope::ThisConfiguration, CutInto::Assembly).unwrap();
    assert_holes(&mut doc, &[all[0], all[2]]);
    let part = Document::open(dir.join("plate.dwprt"), kernel()).unwrap();
    assert_eq!((part.features().len(), part.configuration_names().len()), (2, 1));
}

#[test]
fn a_clash_check_reads_each_pattern_copys_own_cuts() {
    let dir = folder("copies");
    let (part, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    plate(&part);
    rod(&pin, 4.0, 60.0);
    let (mut doc, ids) = pile(&dir.join("copies.dwasm"), &[(&part, 0.0), (&pin, -45.0)]);
    doc.move_to(&[(ids[1].into(), Placement::translation(DVec3::new(10.0, 5.0, -45.0)))]).unwrap();
    let rule = PatternRule::Linear { direction: [0.0, 0.0, -1.0], spacing: 20.0, count: 3, second: None };
    doc.add_pattern(vec![ids[0]], rule).unwrap();
    doc.finish_loading();
    let copies: Vec<OccurrencePath> =
        doc.placed_occurrences().into_iter().map(|o| o.path).filter(|p| p.steps()[0].member.is_some()).collect();
    let clashes = |doc: &mut AssemblyDocument| {
        let report = doc.check_interference(&CheckRequest::default()).unwrap();
        let hit = report.results.iter().filter(|p| p.outcome == Outcome::Interferes);
        let mut hit: Vec<_> = hit.map(|p| if p.a == ids[1].into() { p.b.clone() } else { p.a.clone() }).collect();
        hit.sort();
        hit
    };
    let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 6.0 }, depth: None };
    let new = |parts| NewCut { name: None, start: top(ids[0]), kind: kind.clone(), parts };
    let cut = doc.add_cut(new(vec![ids[0].into()]), CutScope::ThisConfiguration).unwrap();
    assert_eq!(clashes(&mut doc), copies);
    doc.edit_cut(cut, new(copies)).unwrap();
    assert_eq!(clashes(&mut doc), [ids[0].into()]);
}

#[test]
fn a_cut_stays_on_its_copy_when_the_pattern_changes() {
    let dir = folder("pattern");
    let part = dir.join("plate.dwprt");
    plate(&part);
    let (mut doc, ids) = stack(&dir.join("pattern.dwasm"), &part, &[0.0]);
    let rule = |count| PatternRule::Linear {
        direction: [1.0, 0.0, 0.0],
        spacing: 50.0,
        count,
        second: Some(Direction { direction: [0.0, 1.0, 0.0], spacing: 50.0, count: 2 }),
    };
    let pattern = doc.put_pattern(None, vec![ids[0]], rule(3), Vec::new()).unwrap();
    let above = |doc: &AssemblyDocument| {
        let mut all = doc.placed_occurrences().into_iter();
        all.find(|o| o.placement.translation == DVec3::new(0.0, 50.0, 0.0)).unwrap().path
    };
    let copy = above(&doc);
    let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 6.0 }, depth: None };
    let start = CutStart { path: copy.clone(), ..top(ids[0]) };
    doc.add_cut(NewCut { name: None, start, kind, parts: vec![copy] }, CutScope::ThisConfiguration).unwrap();
    let there = |doc: &mut AssemblyDocument| holes(doc).into_values().collect::<Vec<_>>();
    assert_eq!(there(&mut doc), [[(1000, 5500, 600)]]);
    doc.put_pattern(Some(pattern), vec![ids[0]], rule(4), Vec::new()).unwrap();
    assert_eq!(there(&mut doc), [[(1000, 5500, 600)]]);
    assert_eq!(doc.assembly().cuts[0].parts, [above(&doc)]);
    // With the row it was in gone, so is the cut.
    let one = PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 50.0, count: 4, second: None };
    doc.put_pattern(Some(pattern), vec![ids[0]], one, Vec::new()).unwrap();
    assert!(there(&mut doc).is_empty() && doc.assembly().cuts.is_empty());
}

#[test]
fn every_body_of_a_part_on_the_line_is_drilled() {
    let dir = folder("bodies");
    let (part, plain) = (dir.join("double.dwprt"), dir.join("plate.dwprt"));
    plate(&plain);
    plate(&part);
    let mut doc = Document::open(&part, kernel()).unwrap();
    // A second plate under the first, a body of its own.
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), 40.0, 40.0).unwrap();
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: -20.0 };
    let body = doc.next_body();
    let mut add = |kind| {
        doc.execute(Command::AddFeatureInBody { body, via_assistant: false, kind, position: None })
            .unwrap()
            .created
            .unwrap()
    };
    let s = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: s },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 10.0 },
        reverse: false,
        options: Default::default(),
    }));
    assert_eq!(doc.live_bodies().len(), 2);
    doc.save(&part).unwrap();
    let (mut doc, ids) = pile(&dir.join("bodies.dwasm"), &[(&part, 0.0), (&plain, -30.0)]);
    assert_volume(&mut doc, 3.0 * PLATE);
    let parts = ids.iter().map(|&id| id.into()).collect();
    let cut = doc.add_cut(series(top(ids[0]), parts), CutScope::ThisConfiguration).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
    into_parts(&mut doc, cut);
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
}

#[test]
fn the_opposite_hand_of_a_sub_assembly_has_its_cuts_mirrored() {
    let dir = folder("mirror");
    let (part, inner, outer) = (dir.join("plate.dwprt"), dir.join("pair.dwasm"), dir.join("top.dwasm"));
    plate(&part);
    let (mut pair, ids) = stack(&inner, &part, &[10.0, 0.0]);
    let parts = ids.iter().map(|&id| id.into()).collect();
    pair.add_cut(series(top(ids[0]), parts), CutScope::ThisConfiguration).unwrap();
    pair.save(None).unwrap();
    let (mut doc, placed) = pile(&outer, &[(&inner, 0.0)]);
    let plane = MirrorPlane { point: DVec3::new(50.0, 0.0, 0.0), normal: DVec3::X };
    let choice = MirrorChoice::Opposite { file: None };
    doc.mirror(&plane, &[(placed[0], choice)], &BTreeMap::new(), &mut DiskFiles).unwrap();
    doc.finish_loading();
    assert_volume(&mut doc, 4.0 * PLATE - 2.0 * CLEAR - 2.0 * TAP);
    let mut found: Vec<Hole> = holes(&mut doc).into_values().flatten().collect();
    found.sort();
    assert_eq!(found, [(1000, 500, DRILL), (1000, 500, WIDE), (9000, 500, DRILL), (9000, 500, WIDE)]);
}

/// A rod of `diameter` and `length` up from the origin.
fn rod(path: &Path, diameter: f64, length: f64) {
    let mut doc = Document::new("Pin", kernel());
    let mut sketch = Sketch::new();
    sketch.circle_at(P2::new(0.0, 0.0), diameter).unwrap();
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let s = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: s },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: length },
        reverse: false,
        options: Default::default(),
    }));
    doc.save(path).unwrap();
}

/// The round face of the part at `path`, to mate to.
fn round_face(doc: &AssemblyDocument, path: impl Into<OccurrencePath>) -> EndpointSelector {
    let path = path.into();
    let mesh = doc.placed_occurrence(&path).unwrap().mesh.unwrap();
    let bends = |f: &&soliddraft_assembly::MeshFace| {
        let used = &mesh.indices[f.first as usize * 3..(f.first + f.count) as usize * 3];
        let normal = |i: u32| DVec3::from(mesh.normals[i as usize].map(f64::from));
        used.iter().any(|&i| normal(i).distance(normal(used[0])) > 0.1)
    };
    let name = &mesh.faces.iter().find(bends).expect("a round face").name;
    EndpointSelector { path, face: FaceSelector::Picked(serde_json::from_str::<FaceRef>(name).unwrap()) }
}

#[test]
fn a_mate_on_a_hole_is_solved_where_the_hole_ends_up() {
    let (mut doc, [upper, middle, lower], _, dir) = drilled_stack("mated");
    let pin = dir.join("pin.dwprt");
    rod(&pin, 4.0, 60.0);
    let i = identify_file(&pin).unwrap();
    let mut reference = DocRef::new(i.id, i.kind, "", i.revision);
    reference.set_path(&dir.join("stack.dwasm"), &pin);
    let pin = doc.insert(reference, Placement::translation(DVec3::new(10.0, 5.0, -5.0))).unwrap();
    doc.finish_loading();
    let (hole, shank) = (round_face(&doc, middle), round_face(&doc, pin));
    doc.mate_concentric("Fit", &hole, &shank, Alignment::Aligned, false, false).unwrap();
    let x = |doc: &AssemblyDocument, id: ComponentId| doc.assembly().component(id).unwrap().placement.translation.x;

    doc.set_fixed(&[upper], false).unwrap();

    // The plate slides, its hole goes back to the line, and the pin is in the hole.
    doc.move_to(&[(middle.into(), at(3.0, 10.0))]).unwrap();
    assert!(
        (x(&doc, middle) - 3.0).abs() < 1e-6 && (x(&doc, pin) - 10.0).abs() < 1e-6,
        "{} {}",
        x(&doc, middle),
        x(&doc, pin)
    );
    assert!(doc.assembly().unresolved_mates.is_empty());
    // The line moves with the plate it starts on, and the pin with the line.
    doc.move_to(&[(upper.into(), at(2.0, 20.0))]).unwrap();
    assert!((x(&doc, pin) - 12.0).abs() < 1e-6, "{}", x(&doc, pin));
    assert!(doc.undo());
    assert!((x(&doc, pin) - 10.0).abs() < 1e-6);
    let file = doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(file, options()).unwrap();
    reopened.finish_loading();
    assert!(format!("{:?}", reopened.solver().state).contains("Under"), "{:?}", reopened.solver());

    // A pin that cannot follow and a plate whose hole does not stay cannot both be right.
    doc.set_fixed(&[pin], true).unwrap();
    let before = doc.assembly().clone();
    let refused = doc.move_to(&[(upper.into(), at(2.0, 20.0))]).unwrap_err().to_string();
    assert!(refused.contains("Fit"), "{refused}");
    assert_eq!(*doc.assembly(), before);
    assert_eq!(holes(&mut doc)[&OccurrencePath::from(lower).to_string()], [(1000, 500, DRILL)]);
}

#[test]
fn a_sub_assembly_mated_on_its_own_hole_can_be_made_flexible() {
    let dir = folder("flexible");
    let (part, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    plate(&part);
    rod(&pin, 4.0, 40.0);
    let inner = dir.join("inner.dwasm");
    let (mut sub, ids) = pile(&inner, &[(&part, 10.0), (&part, 0.0), (&pin, -5.0)]);
    sub.move_to(&[(ids[2].into(), Placement::translation(DVec3::new(10.0, 5.0, -5.0)))]).unwrap();
    sub.add_cut(series(top(ids[0]), vec![ids[0].into(), ids[1].into()]), CutScope::ThisConfiguration).unwrap();
    let (hole, shank) = (round_face(&sub, ids[1]), round_face(&sub, ids[2]));
    sub.mate_concentric("Fit", &hole, &shank, Alignment::Aligned, false, false).unwrap();
    sub.save(None).unwrap();
    let (mut doc, placed) = pile(&dir.join("outer.dwasm"), &[(&inner, 0.0), (&inner, 50.0)]);
    doc.set_flexible(&placed[0].into(), true).unwrap();
    // Cut again a level up, the faces keep their names.
    let within = |id: ComponentId| {
        OccurrencePath([OccurrencePath::from(placed[0]).steps(), OccurrencePath::from(id).steps()].concat())
    };
    let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 3.0 }, depth: None };
    let start = CutStart { path: within(ids[0]), point: [-10.0, -5.0, 10.0], ..top(ids[0]) };
    let parts = vec![within(ids[0]), within(ids[1])];
    doc.add_cut(NewCut { name: None, start, kind, parts }, CutScope::ThisConfiguration).unwrap();
    assert!(doc.assembly().unresolved_mates.is_empty());
    let deep = holes(&mut doc);
    assert_eq!(deep[&within(ids[1]).to_string()], [(-1000, -500, 300), (1000, 500, DRILL)]);
}

#[test]
fn a_series_into_the_parts_is_one_undo_step_with_the_files() {
    let (mut doc, [upper, middle, lower], cut, dir) = drilled_stack("one-step");
    doc.delete_cut(cut).unwrap();
    doc.save(None).unwrap();
    let part = dir.join("plate.dwprt");
    let before = std::fs::read(&part).unwrap();
    let steps = doc.undo_depth();
    let parts = [upper, middle, lower].map(OccurrencePath::from).to_vec();
    let into = CutInto::Parts(SharedParts::NewConfiguration);
    let (_, done) = doc.put_cut(None, series(top(upper), parts), CutScope::ThisConfiguration, into).unwrap();
    assert_eq!((done.files, doc.undo_depth()), (vec![part.clone()], steps + 1));
    let after = std::fs::read(&part).unwrap();
    assert!(doc.undo());
    assert!(doc.assembly().cuts.is_empty() && std::fs::read(&part).unwrap() == before);
    assert_holes(&mut doc, &[]);
    assert!(doc.redo());
    assert!(std::fs::read(&part).unwrap() == after);
    let all = [(upper, (1000, 500, WIDE)), (middle, (1000, 500, WIDE)), (lower, (1000, 500, DRILL))];
    assert_holes(&mut doc, &all);
    // A file the user changed since is theirs.
    std::fs::write(&part, b"mine").unwrap();
    assert!(doc.undo());
    assert_eq!(std::fs::read(&part).unwrap(), b"mine");
}

/// The volume another assembly in the folder shows once it has read the files again.
fn seen_by(root: &Path) -> f64 {
    let mut other = AssemblyDocument::open(root, options()).unwrap();
    let report = other.rebuild();
    assert!(report.refusal.is_none(), "{report:?}");
    other.finish_loading();
    volume(&mut other)
}

#[test]
fn what_another_assembly_shows_changes_only_when_the_user_says_so() {
    let dir = folder("shared");
    let (a, b) = (dir.join("a.dwprt"), dir.join("b.dwprt"));
    plate(&a);
    plate(&b);
    let other = dir.join("other.dwasm");
    stack(&other, &a, &[0.0]).0.save(None).unwrap();
    let same = |x: f64, y: f64| (x - y).abs() < 0.5;
    let pair = |name: &str, shared| {
        let (mut doc, ids) = pile(&dir.join(name), &[(&a, 10.0), (&b, 0.0)]);
        let parts = ids.iter().map(|&id| id.into()).collect();
        let made = doc.put_cut(None, series(top(ids[0]), parts), CutScope::ThisConfiguration, CutInto::Parts(shared));
        (doc, ids, made.unwrap().0)
    };
    let both = |ids: &[ComponentId]| [(ids[0], (1000, 500, WIDE)), (ids[1], (1000, 500, DRILL))];

    // Into a copy: the file the other one places is not touched.
    let before = std::fs::read(&a).unwrap();
    let (mut doc, ids, cut) = pair("copy.dwasm", SharedParts::SaveCopy);
    assert_holes(&mut doc, &both(&ids));
    assert!(std::fs::read(&a).unwrap() == before && dir.join("a (holes).dwprt").is_file());
    doc.set_cut_suppressed(cut, true).unwrap();
    assert_holes(&mut doc, &[]);
    std::fs::remove_file(dir.join("copy.dwasm")).unwrap();
    plate(&b);

    // Into a new configuration, which the other one then shows too: moving the holes here
    // leaves it that configuration as it is.
    let (mut doc, ids, cut) = pair("new.dwasm", SharedParts::NewConfiguration);
    assert!(same(seen_by(&other), PLATE));
    let mut user = AssemblyDocument::open(&other, options()).unwrap();
    user.rebuild();
    let placed = user.assembly().components[0].id;
    user.set_configuration(placed, Some("Hole series 1")).unwrap();
    user.save(None).unwrap();
    doc.set_fixed(&[ids[0]], false).unwrap();
    doc.move_to(&[(ids[0].into(), at(4.0, 10.0))]).unwrap();
    let start = CutStart { point: [6.0, 5.0, 10.0], ..top(ids[0]) };
    let parts = ids.iter().map(|&id| id.into()).collect();
    doc.edit_cut(cut, series(start, parts)).unwrap();
    assert_holes(&mut doc, &both(&ids));
    let mut user = AssemblyDocument::open(&other, options()).unwrap();
    user.rebuild();
    assert_eq!(holes(&mut user).into_values().collect::<Vec<_>>(), [[(1000, 500, WIDE)]]);
    std::fs::remove_file(dir.join("new.dwasm")).unwrap();

    // Into what it shows, because the user said so; leaving the series out here does not
    // take the hole back from the other one.
    plate(&a);
    plate(&b);
    stack(&other, &a, &[0.0]).0.save(None).unwrap();
    let (mut doc, ids, cut) = pair("anyway.dwasm", SharedParts::WriteAnyway);
    assert_holes(&mut doc, &both(&ids));
    assert!(same(seen_by(&other), PLATE - CLEAR));
    doc.set_cut_suppressed(cut, true).unwrap();
    assert_holes(&mut doc, &[]);
    assert!(same(seen_by(&other), PLATE - CLEAR));
    doc.set_cut_suppressed(cut, false).unwrap();
    assert_holes(&mut doc, &both(&ids));
}

#[test]
fn two_series_in_the_same_files_come_and_go_apart() {
    let (mut doc, [upper, middle, lower], first, dir) = drilled_stack("two");
    let parts = [upper, middle, lower].map(OccurrencePath::from).to_vec();
    let start = CutStart { point: [-10.0, -5.0, 10.0], ..top(upper) };
    let second = doc.add_cut(series(start, parts), CutScope::AllConfigurations).unwrap();
    into_parts(&mut doc, first);
    into_parts(&mut doc, second);
    let one = |x: i64, y: i64| {
        let of = |id: ComponentId, d| (OccurrencePath::from(id).to_string(), vec![(x, y, d)]);
        BTreeMap::from([of(upper, WIDE), of(middle, WIDE), of(lower, DRILL)])
    };
    let mut both = one(-1000, -500);
    one(1000, 500).into_iter().for_each(|(path, hole)| both.get_mut(&path).unwrap().extend(hole));
    assert_eq!(holes(&mut doc), both);
    doc.set_cut_suppressed(first, true).unwrap();
    assert_eq!(holes(&mut doc), one(-1000, -500));
    doc.set_cut_suppressed(first, false).unwrap();
    assert_eq!(holes(&mut doc), both);

    // A mate on a written hole stays on it when its plate gets a hole of its own.
    let pin = dir.join("pin.dwprt");
    rod(&pin, 4.0, 60.0);
    let i = identify_file(&pin).unwrap();
    let mut reference = DocRef::new(i.id, i.kind, "", i.revision);
    reference.set_path(&dir.join("stack.dwasm"), &pin);
    let pin = doc.insert(reference, Placement::translation(DVec3::new(-10.0, -5.0, -5.0))).unwrap();
    doc.finish_loading();
    let (hole, shank) = (round_face(&doc, middle), round_face(&doc, pin));
    doc.mate_concentric("Fit", &hole, &shank, Alignment::Aligned, false, false).unwrap();
    let x = |doc: &AssemblyDocument| doc.assembly().component(pin).unwrap().placement.translation.x;
    let was = x(&doc);
    doc.move_to(&[(middle.into(), at(3.0, 10.0))]).unwrap();
    assert!((x(&doc) - was - 3.0).abs() < 1e-6, "the hole is in the file, and moves with its plate");
    into_parts(&mut doc, first);
    let plates = |doc: &mut AssemblyDocument| {
        let mut out = holes(doc);
        assert!(out.remove(&OccurrencePath::from(pin).to_string()).is_some(), "the pin is round itself");
        out
    };
    assert_eq!(plates(&mut doc), both);
    assert!(doc.assembly().unresolved_mates.is_empty() && (x(&doc) - was).abs() < 1e-6, "{}", x(&doc));

    // The holes of a deleted series stay, whatever the other one does.
    doc.delete_cut(first).unwrap();
    assert_eq!(plates(&mut doc), both);
    doc.set_cut_suppressed(second, true).unwrap();
    assert_eq!(plates(&mut doc), one(1000, 500));
    doc.set_cut_suppressed(second, false).unwrap();
    assert_eq!(plates(&mut doc), both);
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_saved_leaves_every_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let dir = folder("failed-save");
    let locked = dir.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    let files = [dir.join("a.dwprt"), locked.join("b.dwprt"), dir.join("c.dwprt")];
    files.iter().for_each(|f| plate(f));
    let heights: Vec<(&Path, f64)> = files.iter().map(PathBuf::as_path).zip([20.0, 10.0, 0.0]).collect();
    let (mut doc, ids) = pile(&dir.join("stack.dwasm"), &heights);
    let parts = ids.iter().map(|&id| id.into()).collect();
    doc.save(None).unwrap();
    let (before, truth) = (files.each_ref().map(|f| std::fs::read(f).unwrap()), doc.assembly().clone());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let into = CutInto::Parts(SharedParts::NewConfiguration);
    let refused = doc.put_cut(None, series(top(ids[0]), parts), CutScope::ThisConfiguration, into);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused.unwrap_err().to_string().contains("cannot write"));
    assert!(files.each_ref().map(|f| std::fs::read(f).unwrap()) == before);
    assert_eq!(*doc.assembly(), truth);
}

#[test]
fn a_hidden_part_on_the_line_is_offered() {
    let (mut doc, [upper, middle, lower], cut, _) = drilled_stack("hidden");
    doc.delete_cut(cut).unwrap();
    doc.set_hidden(&[middle.into()], true).unwrap();
    let start = top(upper);
    let kind = series(start.clone(), Vec::new()).kind;
    let offered: Vec<_> = doc.parts_reached(&start, &kind).into_iter().map(|r| (r.path, r.hidden)).collect();
    assert_eq!(offered, [(upper.into(), false), (middle.into(), true), (lower.into(), false)]);
    let parts = offered.into_iter().map(|(path, _)| path).collect();
    doc.add_cut(series(start, parts), CutScope::ThisConfiguration).unwrap();
    assert_volume(&mut doc, 3.0 * PLATE - 2.0 * CLEAR - TAP);
}

#[test]
fn holes_stay_where_they_were_while_the_part_they_start_on_is_suppressed() {
    let (mut doc, [upper, middle, lower], _, dir) = drilled_stack("start");
    let rest = [(middle, (1000, 500, WIDE)), (lower, (1000, 500, DRILL))];
    doc.set_suppressed(&[upper.into()], true).unwrap();
    assert_holes(&mut doc, &rest);
    doc.set_suppressed(&[upper.into()], false).unwrap();
    assert_holes(&mut doc, &[(upper, (1000, 500, WIDE)), rest[0], rest[1]]);

    // The same when it is inside a sub-assembly that is suppressed, which has no rows when
    // the file is opened.
    let part = dir.join("plate.dwprt");
    let (mut single, inside) = stack(&dir.join("single.dwasm"), &part, &[0.0]);
    single.save(None).unwrap();
    let files: [(&Path, f64); 2] = [(&dir.join("single.dwasm"), 10.0), (&part, 0.0)];
    let (mut outer, ids) = pile(&dir.join("outer.dwasm"), &files);
    let deep = OccurrencePath([OccurrencePath::from(ids[0]).steps(), OccurrencePath::from(inside[0]).steps()].concat());
    let start = CutStart { path: deep.clone(), ..top(ids[0]) };
    outer.add_cut(series(start, vec![deep, ids[1].into()]), CutScope::ThisConfiguration).unwrap();
    outer.set_suppressed(&[ids[0].into()], true).unwrap();
    assert_holes(&mut outer, &[(ids[1], (1000, 500, WIDE))]);
}

/// A small random number generator, so a failing run can be run again.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % sides
    }
}

/// The holes the active series give the plates, worked out afresh from where the plates are:
/// the ones on the line lose a clearance hole, the last a thread's.
fn worked_out(doc: &AssemblyDocument) -> BTreeMap<String, Vec<Hole>> {
    let placed = doc.placed_occurrences();
    let mut out: BTreeMap<String, Vec<Hole>> = BTreeMap::new();
    for cut in doc.assembly().cuts.iter().filter(|c| !c.suppressed) {
        let start = placed.iter().find(|o| o.path == cut.start.path).expect("a start");
        let line = start.placement.apply(DVec3::from(cut.start.point));
        let mut on: Vec<_> = placed
            .iter()
            .filter(|o| o.is_active_leaf() && cut.parts.contains(&o.path))
            .map(|o| (o.placement.translation, o.path.to_string()))
            .filter(|(p, _)| (p.x - line.x).abs() < 20.0 && (p.y - line.y).abs() < 20.0 && p.z + 9.0 < line.z)
            .collect();
        on.sort_by(|a, b| b.0.z.total_cmp(&a.0.z));
        let count = on.len();
        for (i, (_, path)) in on.into_iter().enumerate() {
            let d = if i + 1 == count && count > 1 { DRILL } else { WIDE };
            let hole = ((line.x * 100.0).round() as i64, (line.y * 100.0).round() as i64, d);
            out.entry(path).or_default().push(hole);
        }
    }
    out.values_mut().for_each(|h| h.sort());
    out
}

/// `CUT_SEEDS` runs more of them.
#[test]
fn random_edits_leave_every_hole_where_a_fresh_computation_puts_it() {
    let base = folder("random");
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let seeds = std::env::var("CUT_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(2_u64);
    for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let dir = base.join(seed.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let files = ["one.dwprt", "two.dwprt"].map(|n| dir.join(n));
        files.iter().for_each(|f| plate(f));
        let count = 3 + dice.roll(3);
        let heights: Vec<(&Path, f64)> =
            (0..count).map(|i| (files[dice.roll(2)].as_path(), 10.0 * (count - 1 - i) as f64)).collect();
        let root = dir.join("stack.dwasm");
        let (mut doc, ids) = pile(&root, &heights);
        doc.set_fixed(&[ids[0]], false).unwrap();
        let open = doc.add_configuration("Open").unwrap();
        let default = doc.assembly().active_configuration().unwrap().id;
        for (point, scope) in [([10.0, 5.0], CutScope::AllConfigurations), ([-10.0, -5.0], CutScope::ThisConfiguration)]
        {
            let mut start = top(ids[0]);
            start.point = [point[0], point[1], 10.0];
            let parts = ids.iter().map(|&id| id.into()).collect();
            doc.add_cut(series(start, parts), scope).unwrap();
        }
        doc.save(None).unwrap();
        let mut history = Vec::new();
        for _ in 0..12 {
            let id = ids[dice.roll(count)];
            let there = doc.assembly().component(id).cloned();
            let cuts: Vec<u32> = doc.assembly().cuts.iter().map(|c| c.id).collect();
            let cut = (!cuts.is_empty()).then(|| cuts[dice.roll(cuts.len())]);
            let was = holes(&mut doc);
            let (name, done): (&str, Result<(), String>) = match (dice.roll(12), there, cut) {
                (0 | 1, Some(c), _) => {
                    let x = [0.0, 3.0, -4.0, 100.0][dice.roll(4)];
                    let to = Placement::translation(DVec3::new(x, 0.0, c.placement.translation.z));
                    ("move", doc.move_to(&[(id.into(), to)]).map_err(|e| e.to_string()))
                }
                (2, Some(c), _) => {
                    ("suppress", doc.set_suppressed(&[id.into()], !c.suppressed).map_err(|e| e.to_string()))
                }
                // The holes a series wrote stay in the files when it goes with its start.
                (3, Some(_), _)
                    if doc.assembly().components.len() > 2
                        && !doc.assembly().cuts.iter().any(|c| c.written.is_some() && c.start.path == id.into()) =>
                {
                    ("delete", doc.delete(&[id]).map_err(|e| e.to_string()))
                }
                (4, Some(_), _) if doc.assembly().patterns.is_empty() => {
                    // Copies under the stack, on the line, and beside it.
                    let direction = if dice.roll(2) == 0 { [0.0, 0.0, -1.0] } else { [0.0, 1.0, 0.0] };
                    let spacing = 10.0 * count as f64 + 50.0;
                    let rule = PatternRule::Linear { direction, spacing, count: 2 + dice.roll(2) as u32, second: None };
                    let made = doc.put_pattern(None, vec![id], rule, Vec::new());
                    ("pattern", made.map(drop).map_err(|e| e.to_string()))
                }
                (4, ..) if !doc.assembly().patterns.is_empty() => {
                    let p = doc.assembly().patterns[0].clone();
                    let PatternRule::Linear { direction, spacing, count, .. } = p.rule else { unreachable!() };
                    let rule = PatternRule::Linear { direction, spacing, count: 5 - count, second: None };
                    let made = doc.put_pattern(Some(p.id), p.seeds, rule, Vec::new());
                    ("edit pattern", made.map(drop).map_err(|e| e.to_string()))
                }
                (5, ..) => {
                    let active = doc.assembly().active_configuration().unwrap().id;
                    let to = if active == open { default } else { open };
                    ("configuration", doc.activate_configuration(to).map(drop).map_err(|e| e.to_string()))
                }
                (6 | 7, _, Some(cut)) => {
                    ("write", doc.write_holes(cut, SharedParts::NewConfiguration).map(drop).map_err(|e| e.to_string()))
                }
                (8, _, Some(cut)) => {
                    let old = doc.assembly().cut(cut).unwrap().clone();
                    let all = doc.placed_occurrences().into_iter().map(|o| o.path);
                    let mut parts: Vec<_> = all.filter(|_| dice.roll(4) > 0).collect();
                    if parts.is_empty() {
                        parts = old.parts;
                    }
                    let into = if dice.roll(2) == 0 {
                        CutInto::Assembly
                    } else {
                        CutInto::Parts(SharedParts::NewConfiguration)
                    };
                    let new = NewCut { name: None, start: old.start, kind: old.kind, parts };
                    let made = doc.put_cut(Some(cut), new, CutScope::ThisConfiguration, into);
                    ("edit cut", made.map(drop).map_err(|e| e.to_string()))
                }
                (9, _, Some(cut)) => {
                    let off = doc.assembly().cut(cut).unwrap().suppressed;
                    ("suppress cut", doc.set_cut_suppressed(cut, !off).map(drop).map_err(|e| e.to_string()))
                }
                (10, ..) => ("undo", doc.undo().then_some(()).ok_or("nothing to undo".into())),
                _ => ("redo", doc.redo().then_some(()).ok_or("nothing to redo".into())),
            };
            history.push(format!("{name}{}", done.as_ref().err().map(|e| format!(" ({e})")).unwrap_or_default()));
            let now = holes(&mut doc);
            if done.is_err() {
                assert_eq!(now, was, "seed {seed}: refused, and nothing changes: {history:?}");
                continue;
            }
            *seen.entry(name).or_default() += 1;
            // Holes in the part files stay where they were written until they are written again.
            let stale = doc.assembly().cuts.iter().any(|c| !c.suppressed && doc.cut_out_of_date(c.id));
            // A copy beside the line repeats its original's part file, written holes included.
            let written = doc.assembly().cuts.iter().any(|c| c.written.is_some());
            let mut ours = now.clone();
            ours.retain(|path, _| {
                !written || !path.contains(':') || {
                    let path: OccurrencePath = path.parse().unwrap();
                    doc.assembly().cuts.iter().any(|c| c.parts.contains(&path))
                }
            });
            if !stale {
                assert_eq!(ours, worked_out(&doc), "seed {seed}: {history:?} {:?}", doc.cut_states());
            }
            doc.save(None).unwrap();
            assert_eq!(holes(&mut from_file(&root)), now, "seed {seed}: reopened after {history:?}");
            if dice.roll(6) == 0 {
                history.push("reopen".into());
                doc = AssemblyDocument::open(&root, options()).unwrap();
            }
        }
    }
    println!("{seen:?}");
    assert!(seen.len() >= 6, "most kinds of edit were made: {seen:?}");
}

/// A plate stood 3 mm aside in a configuration that was left before a mate lined it up. Its hole
/// is written where the mate puts it there; and a configuration that cannot be shown refuses the
/// write and is named.
#[test]
fn holes_are_written_where_the_mates_put_the_parts_in_each_configuration() {
    let dir = folder("mated-since");
    let files = ["a", "b", "c"].map(|n| dir.join(format!("{n}.dwprt")));
    files.iter().for_each(|f| plate(f));
    let heights: Vec<(&Path, f64)> = files.iter().map(PathBuf::as_path).zip([20.0, 10.0, 0.0]).collect();
    let (mut doc, ids) = pile(&dir.join("stack.dwasm"), &heights);
    let open = doc.add_configuration("Open").unwrap();
    let default = doc.assembly().active_configuration().unwrap().id;
    doc.activate_configuration(open).unwrap();
    doc.move_to(&[(ids[1].into(), at(3.0, 10.0))]).unwrap();
    doc.activate_configuration(default).unwrap();
    let side = |id: ComponentId| {
        let (feature, normal) = ("Boss-Extrude1".into(), Some([1.0, 0.0, 0.0]));
        let face = FaceSelector::Generator { feature, generator: GeneratorChoice::Side, normal };
        EndpointSelector { path: id.into(), face }
    };
    doc.mate_coincident("X", &side(ids[0]), &side(ids[1]), Alignment::Aligned, false).unwrap();
    let hole = || series(top(ids[0]), ids.iter().map(|&id| id.into()).collect());
    let into = || CutInto::Parts(SharedParts::NewConfiguration);
    doc.put_cut(None, hole(), CutScope::AllConfigurations, into()).unwrap();
    let all = [(ids[0], (1000, 500, WIDE)), (ids[1], (1000, 500, WIDE)), (ids[2], (1000, 500, DRILL))];
    assert_holes(&mut doc, &all);
    doc.activate_configuration(open).unwrap();
    assert_holes(&mut doc, &all);
    assert!(!doc.cut_out_of_date(doc.assembly().cuts[0].id), "{:?}", doc.cut_states());

    // Held 3 mm aside in Open, and lined up by the mate: Open cannot be shown.
    let (mut doc, ids) = pile(&dir.join("held.dwasm"), &heights);
    let open = doc.add_configuration("Open").unwrap();
    let default = doc.assembly().active_configuration().unwrap().id;
    doc.activate_configuration(open).unwrap();
    doc.move_to(&[(ids[1].into(), at(3.0, 10.0))]).unwrap();
    doc.activate_configuration(default).unwrap();
    doc.mate_coincident("X", &side(ids[0]), &side(ids[1]), Alignment::Aligned, false).unwrap();
    doc.set_fixed(&[ids[0], ids[1]], true).unwrap();
    let before: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let parts = ids.iter().map(|&id| id.into()).collect();
    let refused = doc.put_cut(None, series(top(ids[0]), parts), CutScope::AllConfigurations, into());
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("configuration Open") && refused.contains('X'), "{refused}");
    assert_eq!(files.iter().map(|f| std::fs::read(f).unwrap()).collect::<Vec<_>>(), before);
}
