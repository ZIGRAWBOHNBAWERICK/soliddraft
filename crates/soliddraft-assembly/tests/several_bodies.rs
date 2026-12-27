//! Parts of several bodies in an assembly: mates on a face of any of them, which hold when a size
//! changes, and the checks, which take the bodies of one part together and never compare them with
//! each other. A ball bearing is one such part (`generators.rs` in the app); these are others.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::DVec3;
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CheckRequest, ClearanceOutcome, ComponentId, EndpointSelector, FaceSelector,
    GeneratorChoice, HoleAlignmentRequest, KernelSource, OccurrencePath, OpenOptions, Outcome, Placement, build_part,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{CurveKind, Kernel, StepContent, StepDefinition};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

/// A block of its own body: its middle and size in plan, where it starts and how high it is, and
/// the diameter of a hole through its middle.
struct Block {
    x: f64,
    size: [f64; 2],
    from: f64,
    height: f64,
    hole: f64,
}

fn block(x: f64, size: [f64; 2], from: f64, height: f64) -> Block {
    Block { x, size, from, height, hole: 0.0 }
}

fn part(path: &Path, blocks: &[Block]) {
    let mut doc = Document::new("Part", kernel());
    for (body, b) in (0u32..).zip(blocks) {
        let mut sketch = Sketch::new();
        sketch.rectangle(P2::new(b.x, 0.0), b.size[0], b.size[1]).unwrap();
        if b.hole > 0.0 {
            sketch.circle_at(P2::new(b.x, 0.0), b.hole).unwrap();
        }
        solve(&mut sketch, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: b.from };
        let mut add = |kind| {
            let command = Command::AddFeatureInBody { body, kind, position: None, via_assistant: false };
            doc.execute(command).unwrap().created.unwrap()
        };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: b.height },
            reverse: false,
            options: Default::default(),
        }));
    }
    assert_eq!(doc.live_bodies().len(), blocks.len());
    doc.save(path).unwrap();
}

/// The part at `path` as it comes back from its own STEP file, a solid for each body.
fn from_step(path: &Path) {
    let doc = Document::open(path, kernel()).unwrap();
    let step = doc.export(soliddraft_exchange::Format::Step).unwrap().bytes;
    let content = StepContent::Part { step, colour: None };
    let definition = StepDefinition { name: "Imported".into(), part_number: "1".into(), content };
    let built = build_part(&kernel(), &definition).unwrap();
    assert!(built.whole);
    std::fs::write(path, built.bytes).unwrap();
    assert_eq!(Document::open(path, kernel()).unwrap().live_bodies().len(), doc.live_bodies().len());
}

struct Rig {
    dir: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

/// Parts of these blocks, each this far along X; the first held on the origin, and `imported` when
/// that is asked.
fn rig(name: &str, parts: &[(&[Block], f64)], imported: bool) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-several-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rig.dwasm");
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Rig", options);
    doc.save(Some(&file)).unwrap();
    let mut ids = Vec::new();
    for (i, (blocks, x)) in parts.iter().enumerate() {
        let to = dir.join(format!("p{i}.dwprt"));
        part(&to, blocks);
        if imported && i == 0 {
            from_step(&to);
        }
        let known = identify_file(&to).unwrap();
        let mut reference = DocRef::new(known.id, known.kind, "", known.revision);
        reference.set_path(&file, &to);
        ids.push(doc.insert(reference, Placement::translation(DVec3::new(*x, 0.0, 0.0))).unwrap());
    }
    doc.finish_loading();
    doc.mate_origin("O", ids[0], true, false).unwrap();
    doc.save(None).unwrap();
    Rig { dir, doc, ids }
}

impl Rig {
    fn open(&self, i: usize) -> Document {
        Document::open(self.dir.join(format!("p{i}.dwprt")), kernel()).unwrap()
    }

    fn end(&self, i: usize, face: FaceSelector) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face }
    }

    fn cap(&self, i: usize, extrusion: u32, generator: GeneratorChoice) -> EndpointSelector {
        let feature = format!("Boss-Extrude{extrusion}");
        self.end(i, FaceSelector::Generator { feature, generator, normal: None })
    }

    fn at(&self, i: usize) -> DVec3 {
        self.doc.assembly().component(self.ids[i]).unwrap().placement.translation
    }

    fn done(self) {
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

#[test]
fn a_mate_holds_a_face_of_the_second_body_when_its_size_changes() {
    let frame = [block(0.0, [40.0, 30.0], 0.0, 10.0), Block { hole: 4.0, ..block(40.0, [12.0, 12.0], 0.0, 20.0) }];
    let cap = [Block { hole: 4.0, ..block(0.0, [8.0, 8.0], 0.0, 3.0) }];
    let mut r = rig("mates", &[(&frame, 0.0), (&cap, 70.0)], false);

    // Every face, edge and corner is found again by its name, in the body it is on.
    let own = r.open(0);
    for (_, body) in own.live_bodies() {
        let topology = own.kernel().topology(body).unwrap();
        for face in &topology.faces {
            assert_eq!(own.find_face(&own.face_ref(face.id).unwrap()).unwrap(), (body, face.id));
        }
        for edge in topology.edges.iter().filter(|e| e.curve == CurveKind::Line) {
            assert_eq!(own.find_edge(&own.edge_ref(edge.id).unwrap()).unwrap(), (body, edge.id));
        }
        for corner in topology.vertices.iter().filter(|v| v.position.y.abs() > 5.0) {
            assert_eq!(own.find_vertex(&own.vertex_ref(corner.id).unwrap()).unwrap(), (body, corner.id));
        }
    }
    // The rim of the second body's hole, which a screw would be mated to.
    let rim = |part: &Document| {
        let (_, body) = *part.live_bodies().last().unwrap();
        let edges = part.kernel().topology(body).unwrap().edges;
        let rim = edges.iter().find(|e| e.curve == CurveKind::Circle).unwrap();
        FaceSelector::PickedEdge(part.edge_ref(rim.id).unwrap())
    };
    let ends = [r.end(0, rim(&own)), r.end(1, rim(&r.open(1)))];
    r.doc.mate_concentric("Axis", &ends[0], &ends[1], Alignment::Aligned, false, false).unwrap();
    let (top, bottom) = (r.cap(0, 2, GeneratorChoice::EndCap), r.cap(1, 1, GeneratorChoice::StartCap));
    r.doc.mate_coincident("Seat", &top, &bottom, Alignment::Opposed, false).unwrap();
    assert!(r.at(1).distance(DVec3::new(40.0, 0.0, 20.0)) < 1e-9, "{}", r.at(1));

    // Both bodies' holes are looked at.
    let holes = r.doc.check_hole_alignment(&HoleAlignmentRequest::default()).unwrap();
    assert_eq!((holes.complete, holes.holes.len(), holes.aligned), (true, 2, 1), "{holes:#?}");

    // The second body grows and the first gets lower: the cap stays on the second.
    let mut part = own;
    for (name, depth) in [("Boss-Extrude1", 7.0), ("Boss-Extrude2", 26.0)] {
        let feature = part.features().iter().find(|f| f.name == name).unwrap().clone();
        let FeatureKind::Extrude(mut extrude) = feature.kind else { panic!("an extrusion") };
        extrude.end = EndCondition::Blind { depth };
        part.execute(Command::EditFeature { id: feature.id, kind: FeatureKind::Extrude(extrude) }).unwrap();
    }
    part.save(r.dir.join("p0.dwprt")).unwrap();
    let report = r.doc.rebuild();
    assert!(report.refusal.is_none(), "{:?}", report.refusal);
    assert!(r.at(1).distance(DVec3::new(40.0, 0.0, 26.0)) < 1e-9, "{}", r.at(1));

    // What is mirrored or patterned turns about the middle of all the bodies.
    let middle = r.doc.component_middle(r.ids[0]).unwrap();
    assert!(middle.distance(DVec3::new(13.0, 0.0, 13.0)) < 1e-9, "{middle}");
    r.done();
}

/// Two bodies that share the space from x 5 to 10, and small blocks in the one, in both, in the
/// other, half out of it and away from both. The same is said of the part made here and of the
/// part of two solids its STEP file holds.
#[test]
fn a_clash_check_takes_the_bodies_of_a_part_together() {
    clash_with_two_bodies("clash", false);
    clash_with_two_bodies("clash-imported", true);
}

fn clash_with_two_bodies(name: &str, imported: bool) {
    let both = [block(0.0, [20.0, 20.0], 0.0, 10.0), block(15.0, [20.0, 20.0], 0.0, 10.0)];
    let small = [block(0.0, [4.0, 4.0], 3.0, 4.0)];
    let places = [-5.0, 7.5, 18.0, 25.0, 32.0, 47.0];
    let mut parts: Vec<(&[Block], f64)> = vec![(&both, 0.0)];
    parts.extend(places.map(|x| (small.as_slice(), x)));
    let mut r = rig(name, &parts, imported);
    let paths: Vec<OccurrencePath> = r.ids.iter().map(|id| (*id).into()).collect();

    let report = r.doc.check_interference(&CheckRequest::default()).unwrap();
    // Seven parts: no pair is a part with itself, though its two bodies share space.
    assert_eq!((report.parts.len(), report.pairs, report.complete), (7, 21, true), "{report:#?}");
    assert_eq!((report.interferes, report.clear), (4, 17), "{report:#?}");
    for (i, shared) in [(1, 64.0), (2, 64.0), (3, 64.0), (4, 32.0)] {
        let found = report.results.iter().find(|p| p.b == paths[i]).unwrap_or_else(|| panic!("{i}: {report:#?}"));
        assert_eq!((&found.a, found.outcome), (&paths[0], Outcome::Interferes), "{found:#?}");
        let depth = found.depth_mm.unwrap();
        let wide = if i == 4 { 2.0 } else { 4.0 };
        assert!(depth.lo <= wide && depth.hi.unwrap() >= wide - 1e-9 && depth.lo > 0.9 * wide, "{i}: {depth:?}");
        let volume = found.overlap_mm3.unwrap();
        assert!(volume.lo <= shared + 1e-9 && volume.hi >= shared - 1e-9, "{i}: {volume:?}");
        // Where one body alone has it all, the volume is known.
        assert!(i == 2 || volume.hi - volume.lo < 1e-6, "{i}: {volume:?}");
    }

    // The nearest body says how far: the fifth is 5 from the second body and 20 from the first.
    let request = CheckRequest { clearance: Some(6.0), ..CheckRequest::default() };
    let report = r.doc.check_interference(&request).unwrap();
    let found = report.results.iter().find(|p| p.a == paths[0] && p.b == paths[5]).unwrap();
    assert_eq!((found.outcome, found.clearance), (Outcome::Clear, Some(ClearanceOutcome::Below)), "{found:#?}");
    assert!((found.distance.lo - 5.0).abs() < 0.05 && (found.distance.hi.unwrap() - 5.0).abs() < 0.05, "{found:#?}");
    assert!(!report.results.iter().any(|p| p.a == paths[0] && p.b == paths[6]), "20 away: {report:#?}");
    r.done();
}

/// Faces of one body that lie inside another of the same part, or against it, bound nothing of the
/// part: how deep something is in it is what it would be without them.
#[test]
fn a_buried_face_hides_no_overlap() {
    let both = || vec![block(0.0, [20.0, 20.0], 0.0, 10.0), block(15.0, [20.0, 20.0], 0.0, 10.0)];
    let nested = vec![block(0.0, [100.0, 100.0], 0.0, 100.0), block(0.0, [20.0, 20.0], 0.0, 50.0)];
    let slabs = (0..10).map(|k| block(0.0, [20.0, 20.0], f64::from(k), 1.0)).collect();
    let rail = vec![block(50.0, [200.0, 30.0], -5.0, 20.0), block(50.0, [200.0, 30.0], -5.0, 5.0)];
    let small = |x: f64| block(x, [4.0, 4.0], 3.0, 4.0);
    // The part, what is in it, the widest ball they share, and how wide one that lies in one body is.
    let cases: [(&str, Vec<Block>, Block, f64, f64); 5] = [
        ("flush", both(), small(12.0), 4.0, 4.0),
        ("across", both(), small(10.0), 4.0, 4.0),
        ("nested", nested, block(0.0, [10.0, 10.0], 50.0, 5.0), 5.0, 5.0),
        ("slabs", slabs, block(0.0, [10.0, 10.0], -1.0, 12.0), 10.0, 1.0),
        ("rider", rail, block(0.0, [20.0, 20.0], 0.0, 6.0), 6.0, 6.0),
    ];
    for (name, bodies, other, wide, held) in cases {
        let mut r = rig(&format!("buried-{name}"), &[(&bodies, 0.0), (&[other], 0.0)], false);
        let report = r.doc.check_interference(&CheckRequest::default()).unwrap();
        assert_eq!((report.interferes, report.complete), (1, true), "{name}: {report:#?}");
        let depth = report.results[0].depth_mm.unwrap();
        let most = depth.hi.unwrap();
        assert!(depth.lo <= wide && most >= wide - 1e-9, "{name}: {depth:?}, not {wide}");
        assert!(depth.lo > 0.97 * held && most < 1.03 * wide, "{name}: {depth:?}");
        r.done();
    }
}

/// A mate that puts a part in another is told of when what they share lies against a buried face.
#[test]
fn a_mate_that_sinks_a_part_beside_a_buried_face_is_told_of() {
    let rail = [block(50.0, [200.0, 30.0], -5.0, 20.0), block(50.0, [200.0, 30.0], -5.0, 5.0)];
    // It sticks out of the rail on both sides, so only the space they share says so.
    let bar = [block(0.0, [20.0, 60.0], 0.0, 6.0)];
    let mut r = rig("sunk", &[(&rail, 0.0), (&bar, 300.0)], false);
    let ends = [0, 1].map(|i| r.end(i, FaceSelector::Plane("Right plane".into())));
    r.doc.mate_coincident("In", &ends[0], &ends[1], Alignment::Aligned, false).unwrap();
    assert!(r.at(1).length() < 1e-9, "{}", r.at(1));
    assert_eq!(r.doc.reach().buried, [r.ids[1].into()]);
    r.done();
}

/// Slides `slider` 100 mm along `rail` in a second and says from when to when they clash.
fn slid(name: &str, rail: &[Block], slider: &[Block]) -> Vec<(f64, f64)> {
    let mut r = rig(name, &[(rail, 0.0), (slider, 0.0)], false);
    let plane = |r: &Rig, i: usize, name: &str| r.end(i, FaceSelector::Plane(name.into()));
    for name in ["Front plane", "Top plane"] {
        let (a, b) = (plane(&r, 0, name), plane(&r, 1, name));
        r.doc.mate_coincident(name, &a, &b, Alignment::Aligned, false).unwrap();
    }
    let (a, b) = (plane(&r, 0, "Right plane"), plane(&r, 1, "Right plane"));
    r.doc.mate_distance("Slide", &a, &b, "0 mm", Alignment::Aligned, false).unwrap();
    r.doc.set_motion_keys("Slide", &[(0.0, 0.0), (1.0, 100.0)]).unwrap();
    let found = r.doc.motion_clashes().unwrap();
    assert!(found.skipped.is_empty() && found.parts == 2, "{found:#?}");
    r.done();
    found.clashes.iter().map(|clash| (clash.first, clash.last)).collect()
}

#[test]
fn a_motion_through_several_bodies_is_one_clash() {
    let slider = [block(0.0, [20.0, 20.0], 0.0, 6.0)];
    // It is in the rail all the way, and rides on a buried face of the rail's second body.
    let rail = [block(50.0, [200.0, 30.0], -5.0, 20.0), block(50.0, [200.0, 30.0], -5.0, 5.0)];
    assert_eq!(slid("rider", &rail, &slider), [(0.0, 1.0)]);
    // It goes from one body into the next that touches it, from x 20 to 40, and later meets a third.
    let row =
        [block(25.0, [10.0, 30.0], 0.0, 6.0), block(35.0, [10.0, 30.0], 0.0, 6.0), block(75.0, [10.0, 30.0], 0.0, 6.0)];
    let found = slid("row", &row, &slider);
    let wanted = [(0.1, 0.5), (0.6, 0.9)];
    assert_eq!(found.len(), wanted.len(), "{found:?}");
    for (found, wanted) in found.iter().zip(wanted) {
        assert!((found.0 - wanted.0).abs() < 2e-3 && (found.1 - wanted.1).abs() < 2e-3, "{found:?}, not {wanted:?}");
    }
}

/// A guarded drag stops at a wall whose end is the end of two of its bodies.
#[test]
fn a_guarded_drag_stops_at_the_face_two_bodies_share() {
    let wall = [block(0.0, [20.0, 20.0], 0.0, 10.0), block(7.5, [5.0, 10.0], 0.0, 10.0)];
    let mut r = rig("drag", &[(&wall, 0.0), (&[block(0.0, [4.0, 4.0], 3.0, 4.0)], 40.0)], false);
    r.doc.begin_guarded_drag(r.ids[1].into(), None).unwrap();
    r.doc.preview_drag(Placement::IDENTITY).unwrap();
    while r.doc.drag_pending() {
        r.doc.poll_drag();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let report = r.doc.drag_report().unwrap();
    assert!(report.stopped && report.error.is_none(), "{report:?}");
    let row = r.doc.table().find(&r.ids[1].into()).unwrap();
    let x = r.doc.table().world(row).translation.x;
    assert!(x > 12.0 && x < 12.05, "stopped at {x}");
    r.doc.cancel_drag();
    r.done();
}

/// A slider that rides on one body of its rail runs into the stop, which is another, and back.
#[test]
fn a_motion_runs_into_the_second_body() {
    let rail = [block(50.0, [200.0, 30.0], -5.0, 5.0), block(110.0, [10.0, 30.0], -5.0, 15.0)];
    let slider = [block(0.0, [20.0, 20.0], 0.0, 6.0)];
    let mut r = rig("motion", &[(&rail, 0.0), (&slider, 0.0)], false);
    let plane = |r: &Rig, i: usize, name: &str| r.end(i, FaceSelector::Plane(name.into()));
    for name in ["Front plane", "Top plane"] {
        let (a, b) = (plane(&r, 0, name), plane(&r, 1, name));
        r.doc.mate_coincident(name, &a, &b, Alignment::Aligned, false).unwrap();
    }
    let (a, b) = (plane(&r, 0, "Right plane"), plane(&r, 1, "Right plane"));
    r.doc.mate_distance("Slide", &a, &b, "0 mm", Alignment::Aligned, false).unwrap();
    r.doc.set_motion_keys("Slide", &[(0.0, 0.0), (1.0, 100.0), (2.0, 0.0)]).unwrap();
    let found = r.doc.motion_clashes().unwrap();
    assert!(found.skipped.is_empty(), "{found:#?}");
    let [clash] = &found.clashes[..] else { panic!("one clash: {found:#?}") };
    // The stop's face is at 105 and the slider's front 10 ahead of its middle.
    assert!((clash.first - 0.95).abs() < 5e-3 && (clash.last - 1.05).abs() < 5e-3, "{clash:#?}");
    r.done();
}
