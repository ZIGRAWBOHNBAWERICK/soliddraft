//! Relations of a sketch to edges and corners of the part follow the part, give exact places,
//! survive the file, and keep their last place when the part loses what they name.
use std::sync::Arc;

use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::file::{FORMAT, PART_RELATIONS_FORMAT};
use soliddraft_model::sketch::{Constraint, ConstraintKind, EntityKind, P2, PointRef, Sketch};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind, LinkSource,
    ProfileSource, SketchFeature, SketchPlane,
};

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
    doc.execute(command).unwrap().created.unwrap()
}

fn extrude(sketch: FeatureId, depth: f64, operation: ExtrudeOp) -> FeatureKind {
    FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: sketch },
        operation,
        end: EndCondition::Blind { depth },
        reverse: false,
        options: Default::default(),
    })
}

/// A block whose outline is `corners`, on the Top plane, 10 mm tall.
fn outline(corners: &[(f64, f64)]) -> Sketch {
    let mut s = Sketch::new();
    let at = |i: usize| P2::new(corners[i % corners.len()].0, corners[i % corners.len()].1);
    let lines: Vec<_> = (0..corners.len()).map(|i| s.add(EntityKind::Line { a: at(i), b: at(i + 1) }, false)).collect();
    for (i, line) in lines.iter().enumerate() {
        let next = lines[(i + 1) % lines.len()];
        s.constrain(ConstraintKind::Coincident { a: PointRef::new(*line, 1), b: PointRef::new(next, 0) });
    }
    s
}

fn put(doc: &mut Document, id: FeatureId, sketch: Sketch) {
    let FeatureKind::Sketch(f) = doc.feature(id).unwrap().kind.clone() else { panic!() };
    doc.execute(Command::EditFeature { id, kind: FeatureKind::Sketch(SketchFeature { sketch, ..f }) }).unwrap();
}

fn shown(doc: &Document, id: FeatureId) -> Sketch {
    doc.built_sketch(id).unwrap().linked.clone().expect("a sketch with links")
}

fn reopened(doc: &Document) -> Document {
    Document::from_bytes(&doc.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap()
}

/// A skewed block, and a sketch on its top with a triangle: one corner on a corner of the
/// block, one on the middle of its slanted side, one on its left side.
fn attached() -> (Document, FeatureId, FeatureId, FeatureId) {
    attached_on(|doc, top| SketchPlane::Face { face: doc.plane_ref(top).unwrap() })
}

fn attached_on(
    plane: impl Fn(&Document, soliddraft_kernel_api::FaceId) -> SketchPlane,
) -> (Document, FeatureId, FeatureId, FeatureId) {
    let mut doc = Document::new("Attached", Arc::new(CatallaxKernel::new()));
    let datum = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let first = outline(&[(0.0, 0.0), (50.0, 0.0), (40.0, 30.0), (0.0, 30.0)]);
    let base = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane: datum, sketch: first }));
    let block = add(&mut doc, extrude(base, 10.0, ExtrudeOp::Boss));
    let t = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let top = t.faces.iter().find(|f| f.normal.is_some_and(|n| n.z > 0.5)).unwrap().id;
    let plane = plane(&doc, top);
    let sketch = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch: Sketch::new() }));
    let plane = doc.built_sketch(sketch).unwrap().plane;
    let up = |x: f64, y: f64| {
        let d = soliddraft_kernel_api::Vec3::new(x, y, 10.0) - plane.origin;
        P2::new(d.dot(plane.x_dir), d.dot(plane.y_dir()))
    };
    let edge = |x: f64, y: f64| {
        let near = |e: &&soliddraft_kernel_api::EdgeInfo| {
            (e.midpoint - soliddraft_kernel_api::Vec3::new(x, y, 10.0)).length() < 1e-6
        };
        LinkSource::Edge(doc.edge_ref(t.edges.iter().find(near).unwrap().id).unwrap())
    };
    let corner = t.vertices.iter().find(|v| v.position.x > 49.0 && v.position.z > 9.0).unwrap().id;
    let sources = [LinkSource::Corner(doc.vertex_ref(corner).unwrap()), edge(45.0, 15.0), edge(0.0, 15.0)];
    // Drawn a little off, as a pointer lands.
    let mut s = outline(&[(50.0, 0.0), (44.9, 15.1), (0.05, 20.0)]);
    s.entities.iter_mut().skip(1).for_each(|e| {
        for i in 0..2 {
            let p = e.point(i).unwrap();
            e.set_point(i, up(p.u, p.v));
        }
    });
    let held: Vec<_> = sources
        .iter()
        .map(|source| {
            let kind = doc.link_curves(sketch, source).unwrap().remove(0);
            s.attach(kind, source.link(Vec::new()))
        })
        .collect();
    s.constrain(ConstraintKind::Coincident { a: PointRef::new(1, 0), b: PointRef::new(held[0], 0) });
    s.constrain(ConstraintKind::Midpoint { point: PointRef::new(2, 0), line: held[1] });
    s.constrain(ConstraintKind::PointOn { point: PointRef::new(3, 0), entity: held[2] });
    put(&mut doc, sketch, s);
    (doc, base, block, sketch)
}

/// Where the triangle's corners are in the part.
fn corners(doc: &Document, sketch: FeatureId) -> [(f64, f64); 3] {
    let (s, plane) = (shown(doc, sketch), doc.built_sketch(sketch).unwrap().plane);
    [1, 2, 3].map(|line| {
        let p = s.point(PointRef::new(line, 0)).unwrap();
        let at = plane.to_world(soliddraft_kernel_api::Point2::new(p.u, p.v));
        (at.x, at.y)
    })
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

#[test]
fn a_sketch_stays_on_the_edges_and_corners_it_was_drawn_on() {
    let (mut doc, base, block, sketch) = attached();
    let at = corners(&doc, sketch);
    assert!(near(at[0], (50.0, 0.0)) && near(at[1], (45.0, 15.0)) && at[2].0.abs() < 1e-9, "{at:?}");
    // The edges are no part of the profile, which builds against the very faces it lies on.
    assert_eq!(doc.built_sketch(sketch).unwrap().regions.as_ref().map(Vec::len), Ok(1));
    let cut = add(&mut doc, extrude(sketch, 4.0, ExtrudeOp::Boss));
    assert!(doc.status(cut).unwrap().is_ok(), "{:?}", doc.status(cut));

    // Another outline: the corner, the middle and the side all move, and the sketch with them.
    put(&mut doc, base, outline(&[(-5.0, -4.0), (70.0, -4.0), (58.0, 32.0), (-5.0, 32.0)]));
    let at = corners(&doc, sketch);
    assert!(near(at[0], (70.0, -4.0)) && near(at[1], (64.0, 14.0)) && (at[2].0 + 5.0).abs() < 1e-9, "{at:?}");
    assert!(doc.status(cut).unwrap().is_ok(), "{:?}", doc.status(cut));
    let back = reopened(&doc);
    assert_eq!(corners(&back, sketch), at);
    assert_eq!(back.semantic_hash(), doc.semantic_hash());

    // Without the block the sketch has no face to lie on, and is as it was when the block is back.
    doc.execute(Command::SetSuppressed { id: block, suppressed: true }).unwrap();
    assert!(!doc.status(sketch).unwrap().is_ok());
    doc.undo().unwrap();
    assert_eq!(corners(&doc, sketch), at);
}

#[test]
fn a_sketch_on_a_plane_outlives_the_block_and_names_all_it_lost() {
    let (mut doc, _, block, sketch) = attached_on(|_, _| SketchPlane::Datum { datum: DatumPlane::Top, offset: 10.0 });
    let at = corners(&doc, sketch);
    assert_eq!(shown(&doc, sketch).missing_links().count(), 0);
    doc.execute(Command::SetSuppressed { id: block, suppressed: true }).unwrap();
    assert!(doc.status(sketch).unwrap().is_ok(), "{:?}", doc.status(sketch));
    assert_eq!(shown(&doc, sketch).missing_links().count(), 3);
    assert_eq!(corners(&doc, sketch), at, "it keeps its place");
    doc.undo().unwrap();
    assert_eq!(shown(&doc, sketch).missing_links().count(), 0);
}

fn vertex(doc: &Document, x: f64, y: f64) -> soliddraft_kernel_api::VertexId {
    let t = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let at = soliddraft_kernel_api::Vec3::new(x, y, 10.0);
    t.vertices.iter().find(|v| v.position.distance(at) < 1e-6).unwrap_or_else(|| panic!("no corner at {x}, {y}")).id
}

/// Where the corner `r` names is now.
fn found(doc: &Document, r: &soliddraft_model::VertexRef) -> (f64, f64) {
    let body = doc.body().unwrap();
    let id = doc.resolve_vertex(r, body).unwrap();
    let at = doc.kernel().topology(body).unwrap().vertex(id).unwrap().position;
    (at.x, at.y)
}

/// Cuts `sketch` out of the part from the plane at `from` up, before the feature at `position`.
fn cut(doc: &mut Document, sketch: Sketch, from: f64, position: Option<usize>) -> FeatureId {
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: from };
    let command = |kind, position| Command::AddFeature { kind, name: None, position, via_assistant: false };
    let kind = FeatureKind::Sketch(SketchFeature { plane, sketch });
    let drawn = doc.execute(command(kind, position)).unwrap().created.unwrap();
    let kind = extrude(drawn, 30.0, ExtrudeOp::Cut);
    let made = doc.execute(command(kind, position.map(|at| at + 1))).unwrap().created.unwrap();
    assert!(doc.status(made).unwrap().is_ok(), "{:?}", doc.status(made));
    drawn
}

fn rectangle(x: (f64, f64), y: (f64, f64)) -> Sketch {
    outline(&[(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)])
}

fn slab() -> (Document, FeatureId) {
    let mut doc = Document::new("Slab", Arc::new(CatallaxKernel::new()));
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let sketch = rectangle((0.0, 60.0), (0.0, 40.0));
    let base = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(&mut doc, extrude(base, 10.0, ExtrudeOp::Boss));
    (doc, base)
}

/// A corner is where its faces meet, whatever else those faces lose: a cut that splits one of
/// them in two takes no corner away.
#[test]
fn a_corner_keeps_its_name_when_a_cut_splits_its_faces() {
    // A slot across the top leaves two pieces of it with four corners each.
    let (mut doc, _) = slab();
    cut(&mut doc, rectangle((25.0, 35.0), (-5.0, 45.0)), 6.0, None);
    for x in [0.0, 25.0, 35.0, 60.0] {
        for y in [0.0, 40.0] {
            assert_eq!(found(&doc, &doc.vertex_ref(vertex(&doc, x, y)).unwrap()), (x, y));
        }
    }

    // A sketch holds a corner; then a notch before it splits the front.
    let (mut doc, base) = slab();
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 10.0 };
    let sketch = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch: Sketch::new() }));
    let source = LinkSource::Corner(doc.vertex_ref(vertex(&doc, 60.0, 0.0)).unwrap());
    let kind = doc.link_curves(sketch, &source).unwrap().remove(0);
    let mut s = outline(&[(60.0, 0.0), (50.0, 20.0), (40.0, 0.0)]);
    let held = s.attach(kind, source.link(Vec::new()));
    s.constrain(ConstraintKind::Coincident { a: PointRef::new(1, 0), b: PointRef::new(held, 0) });
    put(&mut doc, sketch, s);
    cut(&mut doc, rectangle((10.0, 20.0), (-5.0, 5.0)), 0.0, Some(2));
    assert_eq!(shown(&doc, sketch).missing_links().count(), 0, "{:?}", shown(&doc, sketch).links);
    put(&mut doc, base, rectangle((0.0, 72.0), (-3.0, 40.0)));
    assert_eq!(shown(&doc, sketch).missing_links().count(), 0);
    assert!(near(corners(&doc, sketch)[0], (72.0, -3.0)), "it follows: {:?}", corners(&doc, sketch));
}

/// A round cut across an edge leaves two corners where the same three faces meet. Each is told
/// by where its edges run, and never by its place, which the other one can come to take.
#[test]
fn two_corners_of_the_same_faces_are_not_taken_for_each_other() {
    let (mut doc, _) = slab();
    let round = |x: f64| {
        let mut s = Sketch::new();
        s.circle_at(P2::new(x, 0.0), 12.0).unwrap();
        s
    };
    let drawn = cut(&mut doc, round(30.0), 0.0, None);
    let [left, right] = [24.0, 36.0].map(|x| doc.vertex_ref(vertex(&doc, x, 0.0)).unwrap());
    assert!(left.piece.is_some() && right.piece.is_some());
    assert_eq!((found(&doc, &left), found(&doc, &right)), ((24.0, 0.0), (36.0, 0.0)));
    // By its own width: the left corner is now where the right one was.
    put(&mut doc, drawn, round(42.0));
    let (l, r) = (found(&doc, &left), found(&doc, &right));
    assert!(near(l, (36.0, 0.0)) && near(r, (48.0, 0.0)), "{l:?} {r:?}");
    // The front's left end goes, which the left corner's edge ran to.
    cut(&mut doc, rectangle((-5.0, 6.0), (-5.0, 8.0)), 0.0, None);
    let (l, r) = (found(&doc, &left), found(&doc, &right));
    assert!(near(l, (36.0, 0.0)) && near(r, (48.0, 0.0)), "{l:?} {r:?}");
}

#[test]
fn a_corner_that_goes_is_reported_and_the_rest_still_follows() {
    let (mut doc, base, _, sketch) = attached();
    let before = corners(&doc, sketch);
    // Five sides now: the slanted side and its corner at the bottom are two others.
    let FeatureKind::Sketch(f) = doc.feature(base).unwrap().kind.clone() else { panic!() };
    let mut s = f.sketch;
    s.entities.retain(|e| e.id != 2);
    s.constraints.retain(|c: &Constraint| !c.entities().contains(&2));
    let at = |x, y| P2::new(x, y);
    s.add(EntityKind::Line { a: at(50.0, 0.0), b: at(55.0, 10.0) }, false);
    s.add(EntityKind::Line { a: at(55.0, 10.0), b: at(40.0, 30.0) }, false);
    put(&mut doc, base, s);
    let now = shown(&doc, sketch);
    let lost: Vec<bool> = now
        .constraints
        .iter()
        .filter(|c| !c.entities().contains(&2) || c.entities().len() == 2)
        .map(|c| now.lost_its_source(c))
        .collect();
    assert_eq!(now.missing_links().count(), 2, "{:?}", now.links);
    assert_eq!(lost.iter().filter(|l| **l).count(), 2, "{lost:?}");
    let after = corners(&doc, sketch);
    assert!(near(after[0], before[0]) && near(after[1], before[1]), "a lost one stays: {after:?}");
    assert_eq!(corners(&reopened(&doc), sketch), after);
}

/// What is built from a sketch's points or open curves, not its regions, follows too.
#[test]
fn holes_and_thin_walls_go_where_an_attached_sketch_went() {
    let (mut doc, base, _, sketch) = attached();
    let FeatureKind::Sketch(f) = doc.feature(sketch).unwrap().kind.clone() else { panic!() };
    let SketchPlane::Face { face } = f.plane.clone() else { panic!() };
    // One hole level with the middle of the slanted side, 10 mm to its left.
    let mut s = f.sketch.clone();
    s.constraints.clear();
    s.entities.retain(|e| e.id == 0 || s.links.iter().any(|l| l.entities.contains(&e.id)));
    let edge = s.links[1].entities[0];
    let middle = s.entity(edge).unwrap().midpoint();
    let (mark, hole) = (
        s.add(EntityKind::Point { p: middle }, true),
        s.add(EntityKind::Point { p: P2::new(middle.u - 10.0, middle.v) }, false),
    );
    let (mark, hole_at) = (PointRef::new(mark, 0), PointRef::new(hole, 0));
    s.constrain(ConstraintKind::Midpoint { point: mark, line: edge });
    s.constrain(ConstraintKind::Horizontal { target: soliddraft_sketch::Align::Points(mark, hole_at) });
    let kind = soliddraft_sketch::DistanceKind::Aligned;
    s.constrain(ConstraintKind::Distance { a: mark, b: hole_at, kind, value: 10.0, label: P2::ZERO });
    s.drop_unused_attachments();
    let holes = add(&mut doc, FeatureKind::Sketch(SketchFeature { sketch: s, ..f }));
    let hole = add(
        &mut doc,
        FeatureKind::Hole(soliddraft_model::HoleFeature {
            face,
            points: Vec::new(),
            diameter: 4.0,
            depth: soliddraft_kernel_api::HoleDepth::Through,
            tip: soliddraft_kernel_api::HoleTip::Flat,
            head: None,
            thread: None,
            sketch: Some(holes),
            wizard: None,
            stages: Vec::new(),
        }),
    );
    // The triangle as a thin wall on top: its box shows where its curves are.
    let mut wall = extrude(sketch, 3.0, ExtrudeOp::Boss);
    let FeatureKind::Extrude(e) = &mut wall else { unreachable!() };
    let side = soliddraft_model::ThinSide::One { reverse: true };
    e.options.thin = Some(soliddraft_model::ThinFeature { thickness: 1.0, side });
    let wall = add(&mut doc, wall);
    let check = |doc: &Document, middle: (f64, f64), corner: f64| {
        assert!([hole, wall].iter().all(|id| doc.status(*id).unwrap().is_ok()), "{:?}", doc.status(wall));
        let t = doc.kernel().topology(doc.body().unwrap()).unwrap();
        let rims = t.edges.iter().filter(|e| e.curve == soliddraft_kernel_api::CurveKind::Circle && e.bbox.max.z < 0.1);
        let centres: Vec<f64> = rims.map(|e| (e.bbox.min.x + e.bbox.max.x) / 2.0).collect();
        assert!(!centres.is_empty() && centres.iter().all(|x| (x - middle.0 + 10.0).abs() < 1e-6), "{centres:?}");
        let top = t.vertices.iter().filter(|v| v.position.z > 12.9).map(|v| v.position.x).fold(f64::MIN, f64::max);
        assert!((top - corner).abs() < 1e-6, "{top}");
    };
    check(&doc, (45.0, 15.0), 50.0);
    put(&mut doc, base, outline(&[(-5.0, -4.0), (70.0, -4.0), (58.0, 32.0), (-5.0, 32.0)]));
    check(&doc, (64.0, 14.0), 70.0);
}

#[test]
fn only_a_part_that_holds_such_a_relation_takes_the_new_format() {
    let (mut doc, _, _, sketch) = attached();
    assert_eq!(doc.truth()["format"], PART_RELATIONS_FORMAT);
    let json = doc.part_json();
    let older = json.replace(PART_RELATIONS_FORMAT, "soliddraft-part/19");
    let refused = Document::from_part_json(&older, Arc::new(CatallaxKernel::new())).expect_err("refused");
    assert!(refused.to_string().contains(PART_RELATIONS_FORMAT), "{refused}");

    // A projected edge alone is what it always was, and so is a sketch that let go.
    let mut s = shown(&doc, sketch);
    s.links.retain(|l| l.kind == soliddraft_sketch::ModelLinkKind::Edge);
    s.links.iter_mut().for_each(|l| l.attachment = false);
    let ids: Vec<_> = s.drawn().map(|e| e.id).collect();
    s.constraints.retain(|c| c.entities().iter().all(|id| ids.contains(id)));
    put(&mut doc, sketch, s);
    assert_eq!(doc.truth()["format"], FORMAT);
    assert!(!doc.part_json().contains("attachment"));
}
