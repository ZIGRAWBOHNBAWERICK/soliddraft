//! Mates on axes and points, on real parts through the commands the panel and the MCP tools
//! call: a shaft in a bore and a pin in a hole solve exactly, Lock rotation holds the spin,
//! a hole from a 60 degree circular pattern is refused by name, a shaft lies tangent on a
//! plane, a hinge seats a shaft, and vertices and edges mate to planes and to each other.
//!
//! Block A is 40 x 30 x 10, centred in plan and rising from z = 0, with a bore of
//! diameter 8 through it at (10, 5). Shaft B has diameter 8 and length 30 along its +Z.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde_json::json;
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, Entity, FaceSelector, KernelSource, Mate, MateEdit,
    MateEntry, MotionKey, OpenOptions, PickKind, Placement, RefusalCode, StoredSupport,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{CurveKind, Kernel, SurfaceKind, Topology, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EdgeRef, EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, FaceRef,
    FeatureId, FeatureKind, PatternFeature, PatternSpec, ProfileSource, SketchFeature, SketchPlane, VertexRef,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-mates-axes-{}-{name}", std::process::id()));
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

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn sketch(doc: &mut Document, draw: impl FnOnce(&mut Sketch)) -> FeatureId {
    let mut sketch = Sketch::new();
    draw(&mut sketch);
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    add(doc, FeatureKind::Sketch(SketchFeature { plane, sketch }))
}

fn extrude(doc: &mut Document, s: FeatureId, operation: ExtrudeOp, depth: f64) {
    add(
        doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: s },
            operation,
            end: EndCondition::Blind { depth },
            reverse: false,
            options: Default::default(),
        }),
    );
}

/// A 40 x 30 x 10 block with a bore of diameter 8 through it at (10, 5).
fn new_block_with_bore(path: &Path) {
    let mut doc = Document::new("Block", kernel());
    let s = sketch(&mut doc, |s| {
        s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Boss, 10.0);
    let s = sketch(&mut doc, |s| {
        s.circle_at(P2::new(10.0, 5.0), 8.0).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Cut, 10.0);
    doc.save(path).unwrap();
}

/// A shaft of diameter `d` and length `h` along +Z, its axis through the origin.
fn new_shaft(path: &Path, d: f64, h: f64) {
    let mut doc = Document::new("Shaft", kernel());
    let s = sketch(&mut doc, |s| {
        s.circle_at(P2::new(0.0, 0.0), d).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Boss, h);
    doc.save(path).unwrap();
}

/// A 10 x 10 x 5 tab at (20, 0) with a hole of diameter 4 through its middle, and a copy of
/// it turned `angle` degrees about Z.
fn new_tabs(path: &Path, angle: f64) {
    let mut doc = Document::new("Tabs", kernel());
    let s = sketch(&mut doc, |s| {
        s.rectangle(P2::new(20.0, 0.0), 10.0, 10.0).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Boss, 5.0);
    let s = sketch(&mut doc, |s| {
        s.circle_at(P2::new(20.0, 0.0), 4.0).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Cut, 5.0);
    let layout = PatternSpec::Circular { axis_origin: Vec3::ZERO, axis_direction: Vec3::Z, count: 2, angle };
    add(&mut doc, FeatureKind::Pattern(PatternFeature { layout, source: None, skipped: Vec::new() }));
    doc.save(path).unwrap();
}

/// A `w` x `d` x `h` block, centred in plan and rising from z = 0.
fn new_block(path: &Path, w: f64, d: f64, h: f64) {
    let mut doc = Document::new("Block", kernel());
    let s = sketch(&mut doc, |s| {
        s.rectangle(P2::new(0.0, 0.0), w, d).unwrap();
    });
    extrude(&mut doc, s, ExtrudeOp::Boss, h);
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

/// A part, read the way a pick reads it.
struct Part {
    doc: Document,
    topology: Topology,
}

impl Part {
    fn open(path: &Path) -> Part {
        let doc = Document::open(path, kernel()).unwrap();
        let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
        Part { doc, topology }
    }

    /// The faces of a kind, by centroid x then y.
    fn faces(&self, kind: SurfaceKind) -> Vec<FaceRef> {
        let mut found: Vec<_> = self.topology.faces.iter().filter(|f| f.surface == kind).collect();
        found.sort_by(|a, b| (a.centroid.x, a.centroid.y).partial_cmp(&(b.centroid.x, b.centroid.y)).unwrap());
        found.iter().map(|f| self.doc.face_ref(f.id).unwrap()).collect()
    }

    /// The planar face whose outward normal is `n`.
    fn plane(&self, n: [f64; 3]) -> FaceRef {
        let n = Vec3::new(n[0], n[1], n[2]);
        let found: Vec<_> = self.topology.faces.iter().filter(|f| f.normal == Some(n)).collect();
        assert_eq!(found.len(), 1, "one face looks along {n:?}");
        self.doc.face_ref(found[0].id).unwrap()
    }

    /// The vertex at `at`.
    fn vertex(&self, at: [f64; 3]) -> VertexRef {
        let at = Vec3::new(at[0], at[1], at[2]);
        let v = self.topology.vertices.iter().find(|v| v.position.distance(at) < 1e-9).expect("a vertex there");
        self.doc.vertex_ref(v.id).unwrap()
    }

    /// The straight edge whose midpoint is `at`.
    fn line(&self, at: [f64; 3]) -> EdgeRef {
        let at = Vec3::new(at[0], at[1], at[2]);
        let e = self
            .topology
            .edges
            .iter()
            .find(|e| e.curve == CurveKind::Line && e.midpoint.distance(at) < 1e-6)
            .expect("an edge there");
        self.doc.edge_ref(e.id).unwrap()
    }
}

fn picked(component: ComponentId, face: FaceRef) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::Picked(face) }
}

struct Rig {
    dir: PathBuf,
    root: PathBuf,
    doc: AssemblyDocument,
    a: ComponentId,
    b: ComponentId,
    pa: Part,
    pb: Part,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A made by `make_a`, held at the origin by O, and B made by `make_b`, inserted at
/// (3, 7, 30).
fn rig(name: &str, make_a: impl FnOnce(&Path), make_b: impl FnOnce(&Path)) -> Rig {
    let dir = folder(name);
    let (a_file, b_file, root) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    make_a(&a_file);
    make_b(&b_file);
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let a = doc.insert(reference(&root, &a_file), Placement::IDENTITY).unwrap();
    let b = doc.insert(reference(&root, &b_file), Placement::translation(DVec3::new(3.0, 7.0, 30.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    doc.save(None).unwrap();
    let (pa, pb) = (Part::open(&a_file), Part::open(&b_file));
    Rig { dir, root, doc, a, b, pa, pb }
}

fn shaft_rig(name: &str) -> Rig {
    rig(name, new_block_with_bore, |p| new_shaft(p, 8.0, 30.0))
}

impl Rig {
    fn placement(&self, c: ComponentId) -> Placement {
        self.doc.assembly().component(c).unwrap().placement
    }

    fn bore(&self) -> EndpointSelector {
        let [wall] = &self.pa.faces(SurfaceKind::Cylinder)[..] else { panic!("one bore") };
        picked(self.a, wall.clone())
    }

    fn shaft(&self) -> EndpointSelector {
        let [side] = &self.pb.faces(SurfaceKind::Cylinder)[..] else { panic!("one side") };
        picked(self.b, side.clone())
    }

    /// The round edge of `part`, on `component`, whose centre has this height.
    fn rim(component: ComponentId, part: &Part, z: f64) -> EndpointSelector {
        let rims = part.topology.edges.iter().filter(|e| e.curve == CurveKind::Circle);
        let rim = rims.min_by(|a, b| (a.midpoint.z - z).abs().total_cmp(&(b.midpoint.z - z).abs())).unwrap();
        EndpointSelector { path: component.into(), face: FaceSelector::PickedEdge(part.doc.edge_ref(rim.id).unwrap()) }
    }

    fn free(&mut self) -> (usize, Vec<String>) {
        let s = self.doc.solver();
        (s.remaining_dof, s.free.iter().map(|f| f.motion.clone()).collect())
    }

    fn reopened(&self) -> AssemblyDocument {
        let mut doc = AssemblyDocument::open(&self.root, options()).unwrap();
        doc.finish_loading();
        doc
    }
}

fn close(a: DVec3, b: [f64; 3]) {
    assert!(a.distance(DVec3::from_array(b)) <= 1e-12, "{a} against {b:?}");
}

/// A shaft in a bore lands on the bore's axis exactly, keeps its height, and keeps the
/// slide and the spin along the axis. Seated flush with a Coincident, only the spin is left.
/// The status reads the stored axes after a save and a reopen.
#[test]
fn a_shaft_in_a_bore_solves_exactly() {
    let mut r = shaft_rig("shaft");
    let (bore, shaft) = (r.bore(), r.shaft());
    r.doc.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false).unwrap();
    let p = r.placement(r.b);
    assert_eq!(p.rotation, DQuat::IDENTITY);
    assert_eq!(p.translation, DVec3::new(10.0, 5.0, 30.0));
    assert_eq!(r.free(), (2, vec!["translate_z".into(), "spin_z".into()]));

    let Some(MateEntry::Known(Mate::Concentric { a, b, alignment, lock_rotation, .. })) = r.doc.assembly().mates.last()
    else {
        panic!("a concentric mate")
    };
    assert_eq!((*alignment, *lock_rotation), (Some(Alignment::Aligned), None));
    assert_eq!(
        a.support,
        Some(StoredSupport::Axis {
            direction: [0, 0, 1],
            through: [10.0, 5.0, 0.0],
            radius: Some(4.0),
            outward: Some(false),
            slope: None,
        })
    );
    assert!(matches!(
        b.support,
        Some(StoredSupport::Axis { direction: [0, 0, 1], radius: Some(4.0), outward: Some(true), .. })
    ));
    let saved = serde_json::to_value(r.doc.assembly()).unwrap();
    let mate = saved["mates"].as_array().unwrap().iter().find(|m| m["kind"] == "concentric").unwrap().clone();
    assert_eq!(mate["a"]["support"]["kind"], json!("axis"));

    let bottoms = (picked(r.a, r.pa.plane([0.0, 0.0, -1.0])), picked(r.b, r.pb.plane([0.0, 0.0, -1.0])));
    r.doc.mate_coincident("F", &bottoms.0, &bottoms.1, Alignment::Aligned, false).unwrap();
    assert_eq!(r.placement(r.b).translation, DVec3::new(10.0, 5.0, 0.0));
    assert_eq!(r.free(), (1, vec!["spin_z".into()]));

    r.doc.save(None).unwrap();
    let mut reopened = r.reopened();
    assert_eq!(reopened.assembly(), r.doc.assembly());
    let status = reopened.solver();
    assert_eq!((status.remaining_dof, status.free.len()), (1, 1), "{status:?}");
    // A rebuild proves the stored axes again and moves nothing.
    let _ = reopened.rebuild();
    reopened.finish_loading();
    assert_eq!(reopened.assembly(), r.doc.assembly());
    assert!(reopened.mate_measurements().iter().all(|(_, m)| m.is_ok()));
}

/// Lock rotation holds the turn about the axis where the solve leaves it, as a quarter-turn
/// matrix, and turning it off frees the spin again.
#[test]
fn lock_rotation_holds_the_spin() {
    let mut r = shaft_rig("lock");
    let (bore, shaft) = (r.bore(), r.shaft());
    r.doc.mate_concentric("C", &bore, &shaft, Alignment::Aligned, true, false).unwrap();
    assert_eq!(r.free(), (1, vec!["translate_z".into()]));
    let Some(MateEntry::Known(Mate::Concentric { lock_rotation, .. })) = r.doc.assembly().mates.last() else {
        panic!("a concentric mate")
    };
    assert_eq!(*lock_rotation, Some(soliddraft_assembly::StoredTurn::Cube([[1, 0, 0], [0, 1, 0], [0, 0, 1]])));
    r.doc.edit_mates(&[("C".into(), MateEdit::LockRotation(false))]).unwrap();
    assert_eq!(r.free().0, 2);
    r.doc.edit_mates(&[("C".into(), MateEdit::LockRotation(true))]).unwrap();
    assert_eq!(r.free().0, 1);
    let reopened = {
        r.doc.save(None).unwrap();
        r.reopened()
    };
    assert_eq!(reopened.assembly(), r.doc.assembly());
}

/// A pin goes into the first tab's hole exactly. The copy turned 60 degrees has an
/// algebraic axis. Asking the pin to occupy both holes is refused without an edit;
/// either hole alone is supported, with a bounded proof for the algebraic copy.
#[test]
fn a_pin_in_a_hole_and_a_sixty_degree_copy() {
    let mut r = rig("pin", |p| new_tabs(p, 60.0), |p| new_shaft(p, 4.0, 12.0));
    let holes = r.pa.faces(SurfaceKind::Cylinder);
    assert_eq!(holes.len(), 2);
    let (first, copy) = (holes[1].clone(), holes[0].clone());
    let pin = r.shaft();
    r.doc.mate_concentric("C1", &picked(r.a, first), &pin, Alignment::Aligned, false, false).unwrap();
    assert_eq!(r.placement(r.b).translation, DVec3::new(20.0, 0.0, 30.0));

    let before = serde_json::to_value(r.doc.assembly()).unwrap();
    let depth = r.doc.undo_depth();
    let copied = picked(r.a, copy);
    let refused = r.doc.mate_concentric("C2", &copied, &pin, Alignment::Aligned, false, false).unwrap_err();
    assert_eq!(refused.code, RefusalCode::Uncertified, "{refused:?}");
    assert!(refused.mates.contains(&"C1".into()) && refused.mates.contains(&"C2".into()));
    assert_eq!(serde_json::to_value(r.doc.assembly()).unwrap(), before);
    assert_eq!(r.doc.undo_depth(), depth);
    r.doc.delete_mate("C1").unwrap();
    r.doc.mate_concentric("C2", &copied, &pin, Alignment::Aligned, false, false).unwrap();
    assert!(r.doc.solver().bounded.iter().any(|p| p.mate == "C2"));

    let mut q = rig("pin-quarter", |p| new_tabs(p, 90.0), |p| new_shaft(p, 4.0, 12.0));
    let holes = q.pa.faces(SurfaceKind::Cylinder);
    // The copy turned a quarter turn sits at (0, 20).
    let copy = holes[0].clone();
    let pin = q.shaft();
    q.doc.mate_concentric("C", &picked(q.a, copy), &pin, Alignment::Aligned, false, false).unwrap();
    close(q.placement(q.b).translation, [0.0, 20.0, 30.0]);
}

/// A shaft laid on the block's top turns flat and sits one radius above it; a Concentric
/// with a plane is refused by name.
#[test]
fn a_shaft_lies_tangent_on_a_plane() {
    let mut r = shaft_rig("tangent");
    let top = picked(r.a, r.pa.plane([0.0, 0.0, 1.0]));
    let shaft = r.shaft();
    r.doc.mate_tangent("T", &top, &shaft, Alignment::Opposed, false).unwrap();
    let p = r.placement(r.b);
    let axis = p.rotation * DVec3::Z;
    assert!(axis.z.abs() < 1e-12, "the axis lies flat: {axis}");
    assert_eq!(p.translation.z, 14.0, "the axis is one radius above the top");
    assert_eq!(r.free().0, 4);

    let refused = r.doc.mate_concentric("C", &top, &shaft, Alignment::Aligned, false, false).unwrap_err();
    assert_eq!((refused.code, refused.mates.clone()), (RefusalCode::UnsupportedReference, vec!["C".to_owned()]));
}

/// A hinge seats the shaft in the bore, flush at the bottom, and leaves the spin. Flipping
/// its planes alone asks the shaft to face both ways, which is refused and named.
#[test]
fn a_hinge_seats_a_shaft_and_leaves_the_spin() {
    let mut r = shaft_rig("hinge");
    let (bore, shaft) = (r.bore(), r.shaft());
    let bottoms = (picked(r.a, r.pa.plane([0.0, 0.0, -1.0])), picked(r.b, r.pb.plane([0.0, 0.0, -1.0])));
    r.doc
        .mate_hinge("H", [&bore, &shaft], [&bottoms.0, &bottoms.1], Alignment::Aligned, Alignment::Aligned, false)
        .unwrap();
    assert_eq!(r.placement(r.b).translation, DVec3::new(10.0, 5.0, 0.0));
    assert_eq!(r.free(), (1, vec!["spin_z".into()]));
    let refused = r.doc.edit_mates(&[("H".into(), MateEdit::PlaneAlignment(Alignment::Opposed))]).unwrap_err();
    assert_eq!((refused.code, refused.mates), (RefusalCode::OverConstrained, vec!["H".to_owned()]));
    // Flipping both turns the shaft over: it hangs from the bottom face instead.
    r.doc
        .edit_mates(&[
            ("H".into(), MateEdit::Alignment(Alignment::Opposed)),
            ("H".into(), MateEdit::PlaneAlignment(Alignment::Opposed)),
        ])
        .unwrap();
    let p = r.placement(r.b);
    close(p.rotation * DVec3::Z, [0.0, 0.0, -1.0]);
    close(p.translation, [10.0, 5.0, 0.0]);
}

/// Vertices and edges: a corner on a corner, an edge in a plane, a corner a distance from
/// a plane; an incompatible distance between two corners is refused by name.
#[test]
fn vertices_and_edges_mate_exactly() {
    let mut r = rig("points", |p| new_block(p, 40.0, 30.0, 10.0), |p| new_block(p, 20.0, 10.0, 6.0));
    let corner_a = picked_vertex(r.a, r.pa.vertex([20.0, 15.0, 10.0]));
    let corner_b = picked_vertex(r.b, r.pb.vertex([-10.0, -5.0, 0.0]));
    r.doc.mate_coincident("P", &corner_a, &corner_b, Alignment::Aligned, false).unwrap();
    assert_eq!(r.placement(r.b).translation, DVec3::new(30.0, 20.0, 10.0));
    assert_eq!(r.free().0, 3, "a point on a point leaves the three turns");
    let Some(MateEntry::Known(Mate::Coincident { a, .. })) = r.doc.assembly().mates.last() else { panic!() };
    assert!(matches!(a.entity, Entity::Vertex(_)));
    assert_eq!(a.support, Some(StoredSupport::Point { at: [20.0, 15.0, 10.0], radius: None, outward: None }));

    // B's bottom edge along X, at y = -5, in A's front face plane y = -15.
    let edge = EndpointSelector { path: r.b.into(), face: FaceSelector::PickedEdge(r.pb.line([0.0, -5.0, 0.0])) };
    let front = picked(r.a, r.pa.plane([0.0, -1.0, 0.0]));
    r.doc.delete_mate("P").unwrap();
    r.doc.mate_coincident("E", &front, &edge, Alignment::Aligned, false).unwrap();
    assert_eq!(r.placement(r.b).translation.y, -10.0);
    r.doc
        .mate_distance("D", &picked(r.a, r.pa.plane([0.0, 0.0, 1.0])), &corner_b, "5 mm", Alignment::Aligned, false)
        .unwrap();
    assert_eq!(r.placement(r.b).translation.z, 15.0);

    let refused = r.doc.mate_distance("Bad", &corner_a, &corner_b, "5 mm", Alignment::Aligned, false).unwrap_err();
    assert_eq!(refused.code, RefusalCode::Uncertified);
    // E alone keeps the corners 30 mm apart: D has no part in it, so it is not named.
    assert_eq!(refused.mates, ["Bad", "E"], "{refused}");
    assert!(refused.message.contains("misses by"), "{refused}");

    r.doc.save(None).unwrap();
    let reopened = r.reopened();
    assert_eq!(reopened.assembly(), r.doc.assembly());
}

fn picked_vertex(component: ComponentId, v: VertexRef) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::PickedVertex(v) }
}

/// Two axes held parallel or square fix turns only; the shaft keeps its place.
#[test]
fn axes_held_parallel_and_square() {
    let mut r = shaft_rig("axes");
    let (bore, shaft) = (r.bore(), r.shaft());
    r.doc.mate_parallel("P", &bore, &shaft, Alignment::Opposed, false).unwrap();
    let p = r.placement(r.b);
    close(p.rotation * DVec3::Z, [0.0, 0.0, -1.0]);
    assert_eq!(r.free().0, 4);
    r.doc.delete_mate("P").unwrap();
    r.doc.mate_perpendicular("S", &bore, &shaft, false).unwrap();
    let p = r.placement(r.b);
    assert!((p.rotation * DVec3::Z).z.abs() < 1e-12);
    assert_eq!(r.free().0, 5);
}

/// The bore's axis as the Concentric `C` stores it on A's end.
fn stored_bore(doc: &AssemblyDocument) -> [f64; 3] {
    let c = doc.assembly().known_mates().find(|m| m.name() == "C").expect("C");
    let soliddraft_assembly::Mate::Concentric { a, .. } = c else { panic!("a Concentric") };
    match &a.support {
        Some(soliddraft_assembly::StoredSupport::Axis { through, .. }) => *through,
        other => panic!("{other:?}"),
    }
}

/// A new revision of the block's file with its bore 5 mm further along x.
fn move_the_bore(file: &Path) {
    let mut part = Document::open(file, kernel()).unwrap();
    let id = part.features()[2].id;
    let FeatureKind::Sketch(mut s) = part.feature(id).unwrap().kind.clone() else { panic!("the bore's sketch") };
    // The circle and the point its centre is fixed at, 5 mm along x.
    let along = P2::new(5.0, 0.0);
    for e in s.sketch.entities.iter_mut().filter(|e| !e.construction) {
        e.translate(along);
    }
    for c in &mut s.sketch.constraints {
        if let soliddraft_model::sketch::ConstraintKind::Fix { at, .. } = &mut c.kind {
            *at = P2::new(at.u + along.u, at.v + along.v);
        }
    }
    solve(&mut s.sketch, None, true);
    part.execute(Command::EditFeature { id, kind: FeatureKind::Sketch(s) }).unwrap();
    part.save(file).unwrap();
}

/// A's bore moves 5 mm along x in a new revision of A's file. Update proves the new axis
/// to put the shaft on it, and stores that axis too, so the status and a reopened file
/// read the axis where it now is. Undo and Redo carry the stored axis with the revision.
#[test]
fn update_stores_the_axis_it_proved() {
    let mut r = shaft_rig("update-axis");
    let (bore, shaft) = (r.bore(), r.shaft());
    r.doc.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false).unwrap();
    assert_eq!(stored_bore(&r.doc), [10.0, 5.0, 0.0]);
    let a_file = r.dir.join("a.dwprt");
    move_the_bore(&a_file);

    let report = r.doc.rebuild();
    assert!(report.refusal.is_none(), "{report:?}");
    assert_eq!(stored_bore(&r.doc), [15.0, 5.0, 0.0], "the stored axis is the one Update proved");
    close(r.placement(r.b).translation, [15.0, 5.0, 30.0]);
    r.doc.save(None).unwrap();
    assert_eq!(stored_bore(&r.reopened()), [15.0, 5.0, 0.0]);

    // Undo puts back the axis Update replaced along with the old revision, Redo the new one,
    // and a file saved after Undo stores the old axis.
    assert_eq!(r.doc.undo_label(), Some("Update"));
    assert!(r.doc.undo());
    assert_eq!(stored_bore(&r.doc), [10.0, 5.0, 0.0], "Undo restores the stored axis");
    close(r.placement(r.b).translation, [10.0, 5.0, 30.0]);
    assert!(r.doc.redo());
    assert_eq!(stored_bore(&r.doc), [15.0, 5.0, 0.0], "Redo stores the proved axis again");
    close(r.placement(r.b).translation, [15.0, 5.0, 30.0]);
    assert!(r.doc.undo());
    r.doc.save(None).unwrap();
    assert_eq!(stored_bore(&r.reopened()), [10.0, 5.0, 0.0], "a file saved after Undo");
}

/// Every kind of pick says what it is and where it stands, on a part turned off the axes too.
#[test]
fn a_pick_says_what_it_is_and_where_it_stands() {
    let mut r = shaft_rig("picks");
    let rim = r.pa.topology.edges.iter().find(|e| e.curve == CurveKind::Circle && e.midpoint.z > 5.0).unwrap().id;
    let rim = FaceSelector::PickedEdge(r.pa.doc.edge_ref(rim).unwrap());
    let edge = FaceSelector::PickedEdge(r.pa.line([0.0, -15.0, 10.0]));
    let corner = FaceSelector::PickedVertex(r.pa.vertex([20.0, 15.0, 10.0]));
    let top = FaceSelector::Picked(r.pa.plane([0.0, 0.0, 1.0]));
    let on = |c: ComponentId, face: FaceSelector| EndpointSelector { path: c.into(), face };
    let (a, b, bore, shaft) = (r.a, r.b, r.bore(), r.shaft());
    let kinds = [
        (on(a, top), PickKind::Plane),
        (bore, PickKind::Cylinder),
        (on(a, rim), PickKind::Circle),
        (on(a, edge), PickKind::Line),
        (on(a, corner), PickKind::Point),
        (on(b, FaceSelector::Plane("Top plane".into())), PickKind::Plane),
        (shaft.clone(), PickKind::Cylinder),
    ];
    for (selector, kind) in kinds {
        assert_eq!(r.doc.pick_reference(&selector).unwrap().kind, kind, "{selector:?}");
    }
    let tilt = DQuat::from_rotation_x(0.4);
    r.doc.move_to(&[(b.into(), Placement::new(tilt, DVec3::new(3.0, 7.0, 30.0)))]).unwrap();
    let turned = r.doc.pick_reference(&shaft).unwrap();
    assert!(turned.direction.unwrap().cross(tilt * DVec3::Z).length() < 1e-12, "{turned:?}");
    assert!((turned.at - DVec3::new(3.0, 7.0, 30.0)).cross(tilt * DVec3::Z).length() < 1e-9, "{turned:?}");
}

/// A mate that is shown moves the parts on screen and nothing else. Letting go of it puts them
/// back to the bit; accepting it keeps just what was shown, as one undo step.
#[test]
fn a_shown_mate_leaves_no_trace_until_it_is_accepted() {
    let mut r = shaft_rig("shown");
    let (bore, shaft, b) = (r.bore(), r.shaft(), r.b);
    let row = r.doc.table().find(&b.into()).unwrap();
    let state = |d: &AssemblyDocument| (d.assembly().clone(), d.table().world(row), d.undo_depth());
    let before = state(&r.doc);
    let concentric = |d: &mut AssemblyDocument| d.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false);
    for _ in 0..2 {
        r.doc.preview(concentric).unwrap();
        assert!(r.doc.previewed());
        close(r.doc.table().world(row).translation, [10.0, 5.0, 30.0]);
        assert_eq!((r.doc.assembly(), r.doc.undo_depth()), (&before.0, before.2));
        assert_eq!(r.doc.accepted_worlds()[row.0 as usize], before.1);
        r.doc.cancel_drag();
        assert!(!r.doc.previewed());
        assert_eq!(state(&r.doc), before);
    }
    r.doc.preview(concentric).unwrap();
    r.doc.accept_preview().unwrap();
    close(r.placement(b).translation, [10.0, 5.0, 30.0]);
    assert_eq!(r.doc.undo_depth(), before.2 + 1);
    // A second mate that cannot hold is refused when it is shown, with nothing changed.
    let held = state(&r.doc);
    let side = on_side(&r);
    let refused = r.doc.preview(|d| d.mate_distance("D", &side, &shaft, "3 mm", Alignment::Opposed, false));
    assert_eq!(refused.unwrap_err().code, RefusalCode::OverConstrained);
    assert!(!r.doc.previewed());
    assert_eq!(state(&r.doc), held);
    assert!(r.doc.undo());
    assert_eq!(state(&r.doc).0.mates, before.0.mates);
}

fn on_side(r: &Rig) -> EndpointSelector {
    picked(r.a, r.pa.plane([1.0, 0.0, 0.0]))
}

/// A ring a mate would sink into the block slides out along what the mate leaves free, up or
/// down, whichever is nearer. One that fits, or that the mates place fully, stays.
#[test]
fn a_part_a_mate_would_sink_into_another_is_brought_out() {
    let ring = |hole: f64| {
        move |path: &Path| {
            let mut doc = Document::new("Ring", kernel());
            let s = sketch(&mut doc, |s| {
                s.rectangle(P2::new(0.0, 0.0), 16.0, 16.0).unwrap();
            });
            extrude(&mut doc, s, ExtrudeOp::Boss, 4.0);
            let s = sketch(&mut doc, |s| {
                s.circle_at(P2::new(0.0, 0.0), hole).unwrap();
            });
            extrude(&mut doc, s, ExtrudeOp::Cut, 4.0);
            doc.save(path).unwrap();
        }
    };
    // A hole as wide as the bore, a narrower one seen down the bore, and a wider one.
    for (hole, from, to) in [(8.0, 2.0, -4.0), (4.0, 2.0, -4.0), (12.0, 5.0, 10.0)] {
        let mut r = rig(&format!("ring-{hole}"), new_block_with_bore, ring(hole));
        let (bore, wall, b) = (r.bore(), r.shaft(), r.b);
        r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(60.0, 0.0, from)))]).unwrap();
        r.doc.preview(|d| d.mate_concentric("C", &bore, &wall, Alignment::Aligned, false, false)).unwrap();
        r.doc.accept_preview().unwrap();
        close(r.placement(b).translation, [10.0, 5.0, to]);
        // Set inside by a mate that leaves it no way out, it stays where it was asked to be.
        let (top, under) = (picked(r.a, r.pa.plane([0.0, 0.0, 1.0])), picked(b, r.pb.plane([0.0, 0.0, -1.0])));
        r.doc.preview(|d| d.mate_distance("D", &top, &under, "-7 mm", Alignment::Opposed, false)).unwrap();
        r.doc.accept_preview().unwrap();
        close(r.placement(b).translation, [10.0, 5.0, 3.0]);
    }
    // A shaft that fits the bore is not in the way of anything.
    let mut r = rig("ring-fits", new_block_with_bore, |p| new_shaft(p, 8.0, 6.0));
    let (bore, shaft, b) = (r.bore(), r.shaft(), r.b);
    r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(60.0, 0.0, 2.0)))]).unwrap();
    r.doc.preview(|d| d.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false)).unwrap();
    r.doc.accept_preview().unwrap();
    close(r.placement(b).translation, [10.0, 5.0, 2.0]);
}

/// Where a part ends up hidden or inside another is compared with where it was, for a mate that
/// is there already as for a new one, and what was done about it is told.
#[test]
fn every_mate_edit_keeps_parts_where_they_can_be_taken_hold_of() {
    let small = |path: &Path| new_block(path, 6.0, 6.0, 4.0);
    // It laps the block by a millimetre before the mate would put it right inside.
    let mut r = rig("lapping", new_block_with_bore, small);
    let b = r.b;
    r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(-22.0, 0.0, 3.0)))]).unwrap();
    let (side, own) = (on_side(&r), picked(b, r.pb.plane([1.0, 0.0, 0.0])));
    r.doc.in_window(|d| d.mate_distance("D", &side, &own, "-30 mm", Alignment::Aligned, false)).unwrap();
    assert_eq!(r.doc.reach().cleared, [b.into()]);
    let clear = |p: Placement| p.translation.z >= 10.0 || p.translation.z <= -4.0 || p.translation.y.abs() >= 18.0;
    assert!(clear(r.placement(b)), "{:?}", r.placement(b));

    // A mate that is there already, given a value that would bury the part again.
    r.doc.edit_mates(&[("D".into(), MateEdit::Distance("0 mm".into()))]).unwrap();
    r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(17.0, 0.0, 12.0)))]).unwrap();
    assert!(r.doc.reach().cleared.is_empty());
    let top = picked(r.a, r.pa.plane([0.0, 0.0, 1.0]));
    let under = picked(b, r.pb.plane([0.0, 0.0, -1.0]));
    r.doc.mate_distance("H", &top, &under, "2 mm", Alignment::Opposed, false).unwrap();
    assert_eq!(r.placement(b).translation.z, 12.0);
    let sink = [("H".into(), MateEdit::Distance("-7 mm".into()))];
    // A tool's command stays as it asked, and says what it did.
    let at = r.placement(b);
    r.doc.edit_mates(&sink).unwrap();
    assert_eq!((r.doc.reach().buried.as_slice(), r.doc.reach().cleared.len()), (&[b.into()][..], 0));
    assert_eq!(r.placement(b).translation, DVec3::new(at.translation.x, at.translation.y, 3.0));
    assert!(r.doc.undo());
    r.doc.in_window(|d| d.edit_mates(&sink)).unwrap();
    assert_eq!((r.doc.reach().cleared.len(), r.placement(b).translation.z), (1, 3.0));
    assert!(clear(r.placement(b)), "{:?}", r.placement(b));

    // Where the mates leave it no way out it stays, and that is told.
    let (corner, own) =
        (picked_vertex(r.a, r.pa.vertex([-20.0, -15.0, 0.0])), picked_vertex(b, r.pb.vertex([-3.0, -3.0, 0.0])));
    r.doc.delete_mate("D").unwrap();
    r.doc.delete_mate("H").unwrap();
    r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(60.0, 0.0, 0.0)))]).unwrap();
    r.doc.in_window(|d| d.mate_coincident("P", &corner, &own, Alignment::Aligned, false)).unwrap();
    close(r.placement(b).translation, [-17.0, -12.0, 0.0]);
    assert_eq!((r.doc.reach().stuck.clone(), r.doc.reach().cleared.len()), (vec![b.into()], 0));
}

/// An overlap is found by the space two parts share, wherever that is on them, and one that was there
/// hides no new one. Found out beside the window it comes to the same, in the same undo step.
#[test]
fn a_new_overlap_is_found_wherever_it_is() {
    // A small part stands in B already, and stays in it.
    for (name, plate, pin) in [("pin", 6.0, true), ("post", 30.0, false), ("wide-post", 200.0, false)] {
        for beside in [false, true] {
            let mut r = rig(
                &format!("overlap-{name}-{beside}"),
                |path| if pin { new_block_with_bore(path) } else { new_block(path, 20.0, 20.0, 50.0) },
                |path| new_block(path, plate, plate, 4.0),
            );
            let b = r.b;
            r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(-10.0, 0.0, 60.0)))]).unwrap();
            if pin {
                let file = r.dir.join("pin.dwprt");
                new_block(&file, 2.0, 2.0, 2.0);
                let at = Placement::translation(DVec3::new(-10.0, 0.0, 61.0));
                r.doc.insert(reference(&r.root, &file), at).unwrap();
                r.doc.finish_loading();
            }
            r.doc.set_reach_beside(beside);
            let settle = |doc: &mut AssemblyDocument| {
                assert_eq!(doc.reach_pending(), beside);
                while doc.reach_pending() {
                    doc.poll_reach();
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            };
            let (top, under) = (picked(r.a, r.pa.plane([0.0, 0.0, 1.0])), picked(b, r.pb.plane([0.0, 0.0, -1.0])));
            let (start, steps) = (r.placement(b), r.doc.undo_depth());
            let row = r.doc.table().find(&b.into()).unwrap();
            r.doc.preview(|d| d.mate_distance("H", &top, &under, "-2 mm", Alignment::Opposed, false)).unwrap();
            settle(&mut r.doc);
            let shown = r.doc.table().world(row);
            assert_eq!((r.doc.reach().cleared.as_slice(), r.placement(b)), (&[b.into()][..], start), "{name}");
            let [x, y] = if pin { [23.0, 18.0] } else { [(plate + 20.0) / 2.0; 2] };
            let at = shown.translation;
            assert!(at.x.abs() >= x - 1e-6 || at.y.abs() >= y - 1e-6, "{name}: {at}");
            r.doc.accept_preview().unwrap();
            assert_eq!((r.placement(b), r.doc.undo_depth()), (shown, steps + 1));

            // A change to a mate that is there is one step too, with what it moves clear.
            assert!(r.doc.undo());
            r.doc.mate_distance("H", &top, &under, "1 mm", Alignment::Opposed, false).unwrap();
            let (before, steps) = (r.placement(b), r.doc.undo_depth());
            r.doc.in_window(|d| d.edit_mates(&[("H".into(), MateEdit::Distance("-2 mm".into()))])).unwrap();
            settle(&mut r.doc);
            let after = r.placement(b);
            assert_eq!((r.doc.reach().cleared.as_slice(), r.doc.undo_depth()), (&[b.into()][..], steps + 1), "{name}");
            assert!(after.translation.x != before.translation.x || after.translation.y != before.translation.y);
            assert!(r.doc.undo());
            assert_eq!(r.placement(b), before);
            assert!(r.doc.redo());
            assert_eq!(r.placement(b), after);
        }
    }
}

/// Parts that slide along with one go as one with it: they are not in its way, and they are clear
/// too in the end. What was in another part already, and still is, hides nothing new.
#[test]
fn what_slides_along_is_brought_out_too() {
    let mut r = rig("along", new_block_with_bore, |path| new_block(path, 6.0, 6.0, 4.0));
    let (b, file) = (r.b, r.dir.join("b.dwprt"));
    let at = DVec3::new(-60.0, 0.0, 3.0);
    r.doc.move_to(&[(b.into(), Placement::translation(at))]).unwrap();
    // One laps it already, and two stand off above and below.
    let mut tied = Vec::new();
    for (i, off) in [DVec3::new(2.0, 0.0, 1.0), DVec3::Z * 6.0, DVec3::Z * -6.0].into_iter().enumerate() {
        let c = r.doc.insert(reference(&r.root, &file), Placement::translation(at + off)).unwrap();
        r.doc.finish_loading();
        r.doc.mate_lock(&format!("L{i}"), b, c, false).unwrap();
        tied.push((c, off));
    }
    let (side, own) = (on_side(&r), picked(b, r.pb.plane([1.0, 0.0, 0.0])));
    r.doc.in_window(|d| d.mate_distance("D", &side, &own, "-30 mm", Alignment::Aligned, false)).unwrap();
    assert_eq!((r.doc.reach().cleared.as_slice(), r.doc.reach().stuck.len()), (&[b.into()][..], 0));
    let main = r.placement(b).translation;
    for (c, off) in tied {
        let p = r.placement(c).translation;
        assert!(p.distance(main + off) < 1e-9, "it comes along: {p} for {main}");
        let clear = p.z >= 10.0 - 1e-9 || p.z <= -4.0 + 1e-9 || p.y.abs() >= 18.0 - 1e-9;
        assert!(clear, "and is clear of the block: {p}");
    }
}

/// A motion that is kept and an Update place parts through the mates too.
#[test]
fn a_kept_motion_and_an_update_bring_parts_out() {
    let mut r = rig("roads", new_block_with_bore, |path| new_block(path, 6.0, 6.0, 4.0));
    let b = r.b;
    r.doc.move_to(&[(b.into(), Placement::translation(DVec3::new(0.0, 0.0, 12.0)))]).unwrap();
    let top = picked(r.a, r.pa.plane([0.0, 0.0, 1.0]));
    let under = picked(b, r.pb.plane([0.0, 0.0, -1.0]));
    let height = r.doc.mate_distance("H", &top, &under, "2 mm", Alignment::Opposed, false).unwrap();
    let keys = [(0.0, 2.0), (1.0, -7.0)].map(|(time, value)| MotionKey { mate: height, time, value });
    r.doc.in_window(|d| d.finish_motion(&keys)).unwrap();
    let p = r.placement(b).translation;
    assert_eq!((r.doc.reach().cleared.as_slice(), p.z), (&[b.into()][..], 3.0));
    assert!(p.x.abs() >= 23.0 || p.y.abs() >= 18.0, "{p}");
    assert!(r.doc.take_reach_news() && !r.doc.take_reach_news(), "it is told once");

    // The bore moves in the block's file, and takes the shaft in it into a post beside it.
    for window in [true, false] {
        let mut r = shaft_rig(&format!("roads-update-{window}"));
        let post = r.dir.join("post.dwprt");
        new_block(&post, 10.0, 10.0, 40.0);
        let at = Placement::translation(DVec3::new(19.7, 5.0, 30.0));
        let post = r.doc.insert(reference(&r.root, &post), at).unwrap();
        r.doc.finish_loading();
        r.doc.set_fixed(&[post], true).unwrap();
        let (bore, shaft) = (r.bore(), r.shaft());
        r.doc.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false).unwrap();
        assert_eq!(r.doc.reach(), &Default::default());
        move_the_bore(&r.dir.join("a.dwprt"));
        let report = if window { r.doc.in_window(|d| d.rebuild()) } else { r.doc.rebuild() };
        assert!(report.refusal.is_none(), "{report:?}");
        let (reach, p) = (r.doc.reach().clone(), r.placement(r.b).translation);
        assert_eq!((p.x, p.y), (15.0, 5.0));
        if window {
            assert_eq!(reach.cleared, [r.b.into()]);
            assert!(p.z <= 1e-9 || p.z >= 70.0 - 1e-9, "past the post: {p}");
        } else {
            assert_eq!((reach.buried.as_slice(), p.z), (&[r.b.into()][..], 30.0));
        }
        assert!(r.doc.undo());
        assert_eq!(r.doc.reach(), &Default::default(), "an undo says nothing of it");
    }
}

/// While a mate is shown and not accepted, everything that writes, checks or lists the assembly
/// has the parts where they are accepted.
#[test]
fn a_shown_mate_is_in_no_file_check_or_list() {
    let mut r = shaft_rig("shown-nowhere");
    let (bore, shaft, b) = (r.bore(), r.shaft(), r.b);
    let source = KernelSource::new(kernel());
    let told = |doc: &mut AssemblyDocument| {
        let step = String::from_utf8(soliddraft_assembly::write_step(doc, &source).unwrap().bytes).unwrap();
        let step: Vec<String> = step.lines().filter(|l| !l.starts_with("FILE_NAME")).map(str::to_owned).collect();
        let clash = doc.check_interference(&Default::default()).unwrap();
        let rows: Vec<_> = (1..doc.table().len() as u32).map(soliddraft_assembly::OccurrenceIndex).collect();
        let placed: Vec<_> = rows
            .iter()
            .map(|row| {
                let bounds = doc.placed_bounds(*row);
                (doc.placed_local(*row), doc.placed_world(*row), bounds.min, bounds.max)
            })
            .collect();
        (step, format!("{:?}", clash.results), placed)
    };
    let before = told(&mut r.doc);
    r.doc.preview(|d| d.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false)).unwrap();
    let row = r.doc.table().find(&b.into()).unwrap();
    assert_ne!(r.doc.table().local(row), r.doc.placed_local(row), "the view has it elsewhere");
    assert_eq!(told(&mut r.doc), before);
    r.doc.accept_preview().unwrap();
    assert_ne!(told(&mut r.doc).0, before.0);
}

/// Two parts that are fixed cannot be brought together, and that is what is said.
#[test]
fn a_mate_between_two_fixed_parts_says_they_are_fixed() {
    let mut r = shaft_rig("fixed");
    r.doc.set_fixed(&[r.a, r.b], true).unwrap();
    let (bore, shaft) = (r.bore(), r.shaft());
    let refused = r.doc.mate_concentric("C", &bore, &shaft, Alignment::Aligned, false, false).unwrap_err();
    assert_eq!(refused.code, RefusalCode::BothFixed);
    assert!(refused.message.contains("both fixed"), "{refused}");
}

/// A round edge put on a flat face lies in it all round, and a distance from one is measured
/// to the edge's own plane, whichever was picked first. SolidWorks lists Coincident for a
/// circular edge and a plane, and reads it so.
#[test]
fn a_round_edge_lies_in_the_face_it_is_put_on() {
    let mut r = shaft_rig("rim");
    let (rim, side) = (Rig::rim(r.b, &r.pb, 0.0), on_side(&r));
    r.doc.mate_coincident("R", &rim, &side, Alignment::Aligned, false).unwrap();
    let p = r.placement(r.b);
    close(p.rotation * DVec3::Z, [1.0, 0.0, 0.0]);
    assert_eq!(p.translation.x, 20.0);
    assert_eq!(r.free().0, 3, "it slides on the face and spins");
    r.doc.edit_mates(&[("R".into(), MateEdit::Alignment(Alignment::Opposed))]).unwrap();
    let p = r.placement(r.b);
    close(p.rotation * DVec3::Z, [-1.0, 0.0, 0.0]);
    assert_eq!(p.translation.x, 20.0);
    r.doc.delete_mate("R").unwrap();

    r.doc.mate_distance("D", &rim, &side, "5 mm", Alignment::Aligned, false).unwrap();
    assert_eq!(r.placement(r.b).translation.x, 25.0);
    r.doc.delete_mate("D").unwrap();
    let limits = ["1 mm", "2 mm"];
    r.doc.mate_limit_distance("L", &side, &rim, limits, Alignment::Aligned, false).unwrap();
    let x = r.placement(r.b).translation.x;
    assert!((21.0..=22.0).contains(&x), "{x}");
}

/// The same edge on a face that lies off the axes.
#[test]
fn a_round_edge_lies_in_a_tilted_face() {
    let mut r = shaft_rig("tilted-rim");
    let turn = DQuat::from_rotation_y(0.3) * DQuat::from_rotation_x(0.2);
    r.doc.delete_mate("O").unwrap();
    r.doc.set_fixed(&[r.a], false).ok();
    r.doc.move_to(&[(r.a.into(), Placement::new(turn, DVec3::new(1.0, 2.0, 3.0)))]).unwrap();
    let (rim, side) = (Rig::rim(r.b, &r.pb, 0.0), on_side(&r));
    r.doc.mate_coincident("R", &side, &rim, Alignment::Aligned, false).unwrap();
    let (a, b) = (r.placement(r.a), r.placement(r.b));
    let normal = a.rotation * DVec3::X;
    assert!((b.rotation * DVec3::Z).distance(normal) < 1e-9);
    assert!((b.translation - a.apply(DVec3::new(20.0, 0.0, 0.0))).dot(normal).abs() < 1e-9);
}

/// An assembly saved before the picks themselves were read says nothing of it, and solves as
/// it did: the round edge's centre line lies in the face.
#[test]
fn an_older_assembly_keeps_its_centre_line() {
    let mut r = shaft_rig("older");
    let (rim, side) = (Rig::rim(r.b, &r.pb, 0.0), on_side(&r));
    r.doc.mate_coincident("R", &side, &rim, Alignment::Aligned, false).unwrap();
    let mut saved = r.doc.assembly().clone();
    let Some(MateEntry::Known(Mate::Coincident { picked, .. })) = saved.mates.last_mut() else { panic!() };
    assert!(std::mem::take(picked));
    std::fs::write(&r.root, saved.to_bytes(r.doc.id(), None, &[]).unwrap()).unwrap();
    let mut old = r.reopened();
    old.edit_mates(&[("R".into(), MateEdit::Alignment(Alignment::Opposed))]).unwrap();
    let p = old.assembly().component(r.b).unwrap().placement;
    assert!((p.rotation * DVec3::Z).x.abs() < 1e-9, "{p:?}");
    assert!((p.translation.x - 20.0).abs() < 1e-9, "{p:?}");
    let Some(MateEntry::Known(Mate::Coincident { picked, .. })) = old.assembly().mates.last() else { panic!() };
    assert!(!picked, "an edit keeps what it says");
}

/// A corner, a straight edge and a round edge put on a wall lie on the wall, not on its centre
/// line.
#[test]
fn what_is_put_on_a_wall_lies_on_it() {
    let mut r = shaft_rig("on-wall");
    let shaft = r.shaft();
    let off = |r: &Rig, at: [f64; 3]| {
        let p = r.placement(r.b);
        (DVec3::from_array(at) - p.translation).cross(p.rotation * DVec3::Z).length()
    };
    let corner = picked_vertex(r.a, r.pa.vertex([20.0, 15.0, 10.0]));
    r.doc.mate_coincident("P", &corner, &shaft, Alignment::Aligned, false).unwrap();
    assert!((off(&r, [20.0, 15.0, 10.0]) - 4.0).abs() < 1e-9);
    r.doc.delete_mate("P").unwrap();

    let edge = EndpointSelector { path: r.a.into(), face: FaceSelector::PickedEdge(r.pa.line([0.0, -15.0, 10.0])) };
    r.doc.mate_coincident("E", &shaft, &edge, Alignment::Aligned, false).unwrap();
    for x in [-20.0, 20.0] {
        assert!((off(&r, [x, -15.0, 10.0]) - 4.0).abs() < 1e-9);
    }
    r.doc.delete_mate("E").unwrap();

    let (rim, bore) = (Rig::rim(r.b, &r.pb, 0.0), r.bore());
    r.doc.mate_coincident("W", &rim, &bore, Alignment::Aligned, false).unwrap();
    assert!(off(&r, [10.0, 5.0, 0.0]) < 1e-9);
    let mut thin = rig("thin", new_block_with_bore, |p| new_shaft(p, 6.0, 30.0));
    let (rim, bore) = (Rig::rim(thin.b, &thin.pb, 0.0), thin.bore());
    let refused = thin.doc.mate_coincident("W", &rim, &bore, Alignment::Aligned, false).unwrap_err();
    assert!(refused.message.contains("different sizes"), "{refused}");

    // A flat face can only touch a wall.
    let side = on_side(&r);
    let refused = r.doc.mate_coincident("F", &side, &shaft, Alignment::Aligned, false).unwrap_err();
    assert!(refused.message.contains("Tangent"), "{refused}");
}

/// A tapered peg laid on a flat face touches it along one line of its wall, from upright too,
/// where no small turn brings it nearer.
#[test]
fn a_cone_lies_on_a_flat_face_along_its_wall() {
    let (taper, height) = (10.0_f64, 20.0);
    let mut r = rig("cone", new_block_with_bore, |path| {
        let mut doc = Document::new("Peg", kernel());
        let s = sketch(&mut doc, |s| {
            s.circle_at(P2::new(0.0, 0.0), 20.0).unwrap();
        });
        add(
            &mut doc,
            FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature: s },
                operation: ExtrudeOp::Boss,
                end: EndCondition::Blind { depth: height },
                reverse: false,
                options: ExtrudeOptions { taper: Some(taper), ..Default::default() },
            }),
        );
        doc.save(path).unwrap();
    });
    let [wall] = &r.pb.faces(SurfaceKind::Cone)[..] else { panic!("one cone") };
    let (wall, top) = (picked(r.b, wall.clone()), picked(r.a, r.pa.plane([0.0, 0.0, 1.0])));
    assert_eq!(r.doc.pick_reference(&wall).unwrap().kind, PickKind::Cone);
    let narrow = 10.0 - height * taper.to_radians().tan();
    // The lowest point of each rim, the wide one and the narrow one.
    let lowest = |p: Placement| {
        let axis = p.rotation * DVec3::Z;
        let dip = (1.0 - axis.z * axis.z).max(0.0).sqrt();
        [(DVec3::ZERO, 10.0), (DVec3::Z * height, narrow)].map(|(c, radius)| p.apply(c).z - radius * dip)
    };
    for alignment in [Alignment::Opposed, Alignment::Aligned] {
        r.doc.mate_tangent("T", &wall, &top, alignment, false).unwrap();
        let p = r.placement(r.b);
        let [wide, thin] = match alignment {
            Alignment::Opposed => lowest(p),
            // Behind the face it hangs from it: the highest points are on it.
            Alignment::Aligned => {
                let axis = p.rotation * DVec3::Z;
                let rise = (1.0 - axis.z * axis.z).max(0.0).sqrt();
                [p.translation.z + 10.0 * rise, p.apply(DVec3::Z * height).z + narrow * rise]
            }
        };
        assert!((wide - 10.0).abs() < 1e-7 && (thin - 10.0).abs() < 1e-7, "{alignment:?}: {wide} {thin} {p:?}");
        r.doc.delete_mate("T").unwrap();
    }
    let refused = r.doc.mate_coincident("C", &wall, &top, Alignment::Aligned, false).unwrap_err();
    assert!(refused.message.contains("Tangent"), "{refused}");
    // Only a mate that reads the cone's slope keeps it: an older version reads the others.
    let bore = r.bore();
    let kept = |doc: &AssemblyDocument| serde_json::to_string(&doc.assembly().mates).unwrap();
    r.doc.mate_concentric("C", &bore, &wall, Alignment::Aligned, false, false).unwrap();
    assert!(!kept(&r.doc).contains("slope"), "{}", kept(&r.doc));
    r.doc.delete_mate("C").unwrap();
    r.doc.mate_tangent("T", &wall, &top, Alignment::Opposed, false).unwrap();
    assert!(kept(&r.doc).contains("slope"));
}
