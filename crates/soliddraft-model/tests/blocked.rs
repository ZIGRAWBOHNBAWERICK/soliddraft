//! What a part says of a hole or a blend that its own faces leave no room for: the positions
//! that do not start on a hole's face, and what a refused fillet or chamfer runs into.

use std::f64::consts::PI;
use std::sync::Arc;

use soliddraft_kernel_api::{FaceId, FilletStyle, HoleDepth, HoleTip, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{ConstraintKind, EntityKind, P2, PointRef, Sketch, solve::solve};
use soliddraft_model::{
    BlendFeature, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind,
    FeatureStatus, HoleFeature, ProfileSource, SketchFeature, SketchPlane, plane_on_face,
};

fn add(d: &mut Document, kind: FeatureKind) -> FeatureId {
    d.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false }).unwrap().created.unwrap()
}

/// `sketch` on the top plane, extruded `depth` up.
fn extrude(d: &mut Document, mut sketch: Sketch, depth: f64, operation: ExtrudeOp) {
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let profile = add(d, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(
        d,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation,
            end: EndCondition::Blind { depth },
            reverse: false,
            options: Default::default(),
        }),
    );
}

fn face_towards(d: &Document, normal: Vec3) -> (FaceId, Vec3) {
    let topology = d.kernel().topology(d.body().unwrap()).unwrap();
    let face = topology.faces.iter().find(|f| f.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-9)).unwrap();
    (face.id, face.centroid)
}

/// The edge with its middle at `middle`, as a fillet or chamfer of `size` takes it.
fn blend(d: &Document, middle: Vec3, size: f64) -> BlendFeature {
    let topology = d.kernel().topology(d.body().unwrap()).unwrap();
    let edge = topology.edges.iter().find(|e| e.midpoint.distance(middle) < 1e-6).expect("the edge");
    BlendFeature {
        edges: vec![d.edge_ref(edge.id).unwrap()],
        size,
        other_distance: None,
        fillet_style: Default::default(),
    }
}

fn refusal(d: &Document, id: FeatureId) -> String {
    match d.status(id) {
        Some(FeatureStatus::Failed(why)) => why.clone(),
        other => panic!("not refused: {other:?}"),
    }
}

/// An L-shaped face with a round opening: a 60 x 40 block, a 20 x 20 corner and a Ø10 hole
/// cut out of it.
#[test]
fn positions_off_a_faces_outline_or_in_an_opening_too_wide_to_cut_are_told() {
    let mut d = Document::new("L", Arc::new(CatallaxKernel::new()));
    let mut block = Sketch::new();
    block.rectangle(P2::new(0.0, 0.0), 60.0, 40.0).unwrap();
    extrude(&mut d, block, 10.0, ExtrudeOp::Boss);
    let mut corner = Sketch::new();
    corner.rectangle(P2::new(20.0, 10.0), 20.0, 20.0).unwrap();
    extrude(&mut d, corner, 10.0, ExtrudeOp::Cut);
    let mut bore = Sketch::new();
    bore.add(EntityKind::Circle { center: P2::new(-15.0, 0.0), radius: 5.0 }, false);
    extrude(&mut d, bore, 10.0, ExtrudeOp::Cut);
    let face = d.face_ref(face_towards(&d, Vec3::Z).0).unwrap();
    let points = [
        P2::new(0.0, 0.0),    // on the face
        P2::new(20.0, 10.0),  // in the cut corner
        P2::new(31.0, -5.0),  // past the outline
        P2::new(30.0, -10.0), // on the outline: half a hole, on purpose
        P2::new(-15.0, 0.0),  // at the middle of the opening
    ];
    assert_eq!(d.hole_positions_off_face(&face, &points, 6.0), [1, 2, 4]);
    assert_eq!(d.hole_positions_off_face(&face, &points, 14.0), [1, 2], "a wider hole cuts the opening's rim");
}

fn volume(d: &Document) -> f64 {
    d.kernel().mass_properties(d.body().unwrap()).unwrap().volume.without_mark()
}

/// Adds the fillet or chamfer `made`, which builds, and gives what it took from the part.
fn takes(d: &mut Document, made: BlendFeature, kind: fn(BlendFeature) -> FeatureKind) -> f64 {
    let before = volume(d);
    let id = add(d, kind(made));
    assert_eq!(d.status(id), Some(&FeatureStatus::Ok));
    assert!(d.kernel().validate(d.body().unwrap()).unwrap().manifold_solid);
    let taken = before - volume(d);
    d.execute(Command::DeleteFeature { id }).unwrap();
    taken
}

/// What a blend `deep` at `x` from a corner would take where a hole of radius 3 about
/// `centre` already is, from the hole's near side to `reach`.
fn had_by_a_hole(centre: f64, reach: f64, deep: impl Fn(f64) -> f64) -> f64 {
    let (from, steps) = (centre - 3.0, 200_000);
    let step = (reach - from) / f64::from(steps);
    (0..steps)
        .map(|i| from + (f64::from(i) + 0.5) * step)
        .map(|x| deep(x) * 2.0 * (9.0 - (x - centre).powi(2)).max(0.0).sqrt() * step)
        .sum()
}

/// A hole 3 mm in from the front edge of a plate, then a fillet and a chamfer of that edge
/// that cross it. Each takes what the hole had not.
#[test]
fn a_blend_that_crosses_a_hole_takes_what_the_hole_had_not() {
    let mut d = plate(60.0, 40.0);
    drill(&mut d, vec![P2::new(0.0, -14.0)], 6.0);
    let front = Vec3::new(0.0, -20.0, 10.0);
    let round = |x: f64| 4.0 - (16.0 - (4.0 - x).powi(2)).sqrt();
    let fillet = blend(&d, front, 4.0);
    let taken = takes(&mut d, fillet, FeatureKind::Fillet);
    let expected = 60.0 * 16.0 * (1.0 - PI / 4.0) - had_by_a_hole(6.0, 4.0, round);
    assert!((taken - expected).abs() < 1e-3, "{taken} for {expected}");
    let chamfer = blend(&d, front, 3.5);
    let taken = takes(&mut d, chamfer, FeatureKind::Chamfer);
    let expected = 60.0 * 3.5 * 3.5 / 2.0 - had_by_a_hole(6.0, 3.5, |x| 3.5 - x);
    assert!((taken - expected).abs() < 1e-3, "{taken} for {expected}");
}

/// A triangular prism, whose side edges meet at 60°, with a hole in one face 5 mm from an
/// edge. A round of 4 reaches 6.9 mm along that face, across the hole.
#[test]
fn a_round_on_a_sharp_edge_takes_what_the_hole_had_not() {
    let mut d = Document::new("Prism", Arc::new(CatallaxKernel::new()));
    let corners = [P2::new(0.0, 0.0), P2::new(40.0, 0.0), P2::new(20.0, 20.0 * 3.0_f64.sqrt())];
    let mut triangle = Sketch::new();
    let lines: Vec<_> =
        (0..3).map(|i| triangle.add(EntityKind::Line { a: corners[i], b: corners[(i + 1) % 3] }, false)).collect();
    for i in 0..3 {
        let (a, b) = (PointRef::new(lines[i], 1), PointRef::new(lines[(i + 1) % 3], 0));
        triangle.constrain(ConstraintKind::Coincident { a, b });
    }
    extrude(&mut d, triangle, 20.0, ExtrudeOp::Boss);
    let (side, middle) = face_towards(&d, -Vec3::Y);
    let plane = plane_on_face(-Vec3::Y, middle);
    let at = Vec3::new(8.0, 0.0, 10.0) - plane.origin;
    let face = d.face_ref(side).unwrap();
    add(
        &mut d,
        FeatureKind::Hole(HoleFeature {
            face,
            points: vec![P2::new(at.dot(plane.x_dir), at.dot(plane.y_dir()))],
            diameter: 6.0,
            depth: HoleDepth::Blind { depth: 4.0 },
            tip: HoleTip::Flat,
            head: None,
            thread: None,
            sketch: None,
            wizard: None,
            stages: Vec::new(),
        }),
    );
    let fillet = blend(&d, Vec3::new(0.0, 0.0, 10.0), 4.0);
    let taken = takes(&mut d, fillet, FeatureKind::Fillet);
    // The ball's centre is 4√3 along each face from the edge.
    let reach = 4.0 * 3.0_f64.sqrt();
    let round = |x: f64| 4.0 - (16.0 - (reach - x).powi(2)).sqrt();
    let expected = 20.0 * 16.0 * (3.0_f64.sqrt() - PI / 3.0) - had_by_a_hole(8.0, reach, round);
    assert!((taken - expected).abs() < 1e-3, "{taken} for {expected}");
}

/// A `width` by `depth` plate, 10 thick, on the top plane.
fn plate(width: f64, depth: f64) -> Document {
    let mut d = Document::new("Plate", Arc::new(CatallaxKernel::new()));
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), width, depth).unwrap();
    extrude(&mut d, sketch, 10.0, ExtrudeOp::Boss);
    d
}

/// Through holes of `diameter` at `points` in the top face, in its own coordinates, which for a
/// plate on the top plane are the plane's.
fn drill(d: &mut Document, points: Vec<P2>, diameter: f64) {
    let face = d.face_ref(face_towards(d, Vec3::Z).0).unwrap();
    add(
        d,
        FeatureKind::Hole(HoleFeature {
            face,
            points,
            diameter,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: None,
            thread: None,
            sketch: None,
            wizard: None,
            stages: Vec::new(),
        }),
    );
}

/// What the feature `kind` of `blend` is refused with. The feature is taken out again.
fn refused(d: &mut Document, blend: BlendFeature, kind: fn(BlendFeature) -> FeatureKind) -> String {
    let id = add(d, kind(blend));
    let why = refusal(d, id);
    d.execute(Command::DeleteFeature { id }).unwrap();
    why
}

/// Blends of picked edges that meet are built, and what two of them share is taken once.
#[test]
fn blends_of_picked_edges_that_meet_take_what_they_share_once() {
    let mut d = plate(100.0, 100.0);
    let at = [-30.0, -10.0, 10.0, 30.0];
    drill(&mut d, at.iter().flat_map(|&u| at.iter().map(move |&v| P2::new(u, v))).collect(), 8.0);
    let topology = d.kernel().topology(d.body().unwrap()).unwrap();
    let rims: Vec<_> = topology
        .edges
        .iter()
        .filter(|e| (e.midpoint.z - 10.0).abs() < 1e-6 && e.length < 30.0)
        .map(|e| d.edge_ref(e.id).unwrap())
        .collect();
    assert_eq!(rims.len(), 16);
    let rims = BlendFeature { edges: rims, size: 9.0, other_distance: None, fillet_style: Default::default() };
    // Setbacks of 9 on holes 20 apart: cones 13 - ρ deep at ρ from each axis, which overlap. By
    // quadrature over the top face.
    let taken = takes(&mut d, rims, FeatureKind::Chamfer);
    assert!((taken - 26_587.3).abs() < 0.5, "{taken}");

    // Two edges 10 apart: rounds of 6 meet in the middle of the face.
    let mut d = plate(40.0, 10.0);
    let mut both = blend(&d, Vec3::new(0.0, -5.0, 10.0), 6.0);
    both.edges.extend(blend(&d, Vec3::new(0.0, 5.0, 10.0), 6.0).edges);
    let taken = takes(&mut d, both, FeatureKind::Fillet);
    let deep = |x: f64| if x < 6.0 { 6.0 - (36.0 - (6.0 - x).powi(2)).sqrt() } else { 0.0 };
    let steps = 200_000;
    let across: f64 = (0..steps)
        .map(|i| (f64::from(i) + 0.5) * 10.0 / f64::from(steps))
        .map(|x| deep(x).max(deep(10.0 - x)) * 10.0 / f64::from(steps))
        .sum();
    assert!((taken - 40.0 * across).abs() < 1e-3, "{taken} for {}", 40.0 * across);
}

/// A hole 5 mm in from the front top edge of a plate 10 thick. What is in the way of a blend
/// with two sizes depends on which face takes which.
#[test]
fn each_face_takes_its_own_setback() {
    let front = Vec3::new(0.0, -20.0, 10.0);
    let mut d = plate(60.0, 40.0);
    drill(&mut d, vec![P2::new(0.0, -12.0)], 6.0);
    let top = face_towards(&d, Vec3::Z).0;
    let edge = blend(&d, front, 2.0).edges;
    let body = d.body().unwrap();
    let id = d.find_edge(&edge[0]).unwrap().1;
    let top_first = d.kernel().chamfer_first_face(body, id).unwrap() == top;
    let chamfer = |d: &Document, on_top: f64, down: f64| {
        let (first, other) = if top_first { (on_top, down) } else { (down, on_top) };
        BlendFeature { other_distance: Some(other), ..blend(d, front, first) }
    };
    // 2 on the top stops short of the hole; 12 down the side passes its 10 mm.
    let asked = chamfer(&d, 2.0, 12.0);
    let why = refused(&mut d, asked, FeatureKind::Chamfer);
    assert!(why.contains("Start cap") && !why.contains("Hole1") && !why.contains("radius limit"), "{why}");
    // 12 on the top crosses the hole, and 2 down the side stays on it: the slope takes what the
    // hole had not, which is 2/3 mm deep at the hole's middle, 8 mm in.
    let asked = chamfer(&d, 12.0, 2.0);
    let taken = takes(&mut d, asked, FeatureKind::Chamfer);
    let expected = 60.0 * 12.0 * 2.0 / 2.0 - 9.0 * PI * 2.0 / 3.0;
    assert!((taken - expected).abs() < 1e-3, "{taken} for {expected}");
}

/// A block 10 thick whose top face narrows from 20 to 5 mm behind its front edge, and a
/// radius from 1 to 15 along that edge. It runs past the 10 mm front face near its thick end,
/// and past the top face where that end is the narrow one, and takes what lies under it there.
#[test]
fn a_radius_that_varies_takes_what_lies_under_it() {
    let corners = [P2::new(0.0, 0.0), P2::new(60.0, 0.0), P2::new(60.0, 20.0), P2::new(0.0, 5.0)];
    // Removed volumes by quadrature of the circle's section along the edge.
    for (reverse, expected) in [(false, 1026.274), (true, 961.212)] {
        let mut d = Document::new("Wedge", Arc::new(CatallaxKernel::new()));
        let mut outline = Sketch::new();
        let lines: Vec<_> =
            (0..4).map(|i| outline.add(EntityKind::Line { a: corners[i], b: corners[(i + 1) % 4] }, false)).collect();
        for i in 0..4 {
            let (a, b) = (PointRef::new(lines[i], 1), PointRef::new(lines[(i + 1) % 4], 0));
            outline.constrain(ConstraintKind::Coincident { a, b });
        }
        extrude(&mut d, outline, 10.0, ExtrudeOp::Boss);
        let style = FilletStyle::Variable { end_radius: 15.0, reverse };
        let asked = BlendFeature { fillet_style: style, ..blend(&d, Vec3::new(30.0, 0.0, 10.0), 1.0) };
        let taken = takes(&mut d, asked, FeatureKind::Fillet);
        assert!((taken - expected).abs() < 0.05, "reverse {reverse}: {taken} for {expected}");
    }
}

/// A rectangle cut out of each corner in turn: every position clearly on the material is on
/// the face, and one in the notch is not.
#[test]
fn a_notch_at_any_corner_leaves_the_rest_of_the_face_on_it() {
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let mut d = plate(60.0, 40.0);
        let mut notch = Sketch::new();
        notch.rectangle(P2::new(30.0 * x, 20.0 * y), 20.0, 10.0).unwrap();
        extrude(&mut d, notch, 10.0, ExtrudeOp::Cut);
        let face = d.face_ref(face_towards(&d, Vec3::Z).0).unwrap();
        // Every millimetre over the plate, clear of the outline.
        let grid: Vec<P2> = (-29..30)
            .flat_map(|u| (-19..20).map(move |v| P2::new(f64::from(u) + 0.37, f64::from(v) + 0.41)))
            .filter(|p| p.u.abs() < 29.9 && p.v.abs() < 19.9)
            .collect();
        let off = d.hole_positions_off_face(&face, &grid, 0.001);
        for (i, p) in grid.iter().enumerate() {
            let cut = p.u * x > 20.0 && p.v * y > 15.0;
            assert_eq!(off.contains(&i), cut, "notch at {x}, {y}: {p:?}");
        }
    }
}

/// A second body does not stop the check of a hole on the first.
#[test]
fn positions_are_checked_in_a_part_with_two_bodies() {
    let mut d = plate(60.0, 40.0);
    let face = d.face_ref(face_towards(&d, Vec3::Z).0).unwrap();
    let mut block = Sketch::new();
    block.rectangle(P2::new(0.0, 0.0), 5.0, 5.0).unwrap();
    solve(&mut block, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Front, offset: 100.0 };
    let in_body = |d: &mut Document, kind| {
        d.execute(Command::AddFeatureInBody { body: 1, kind, position: None, via_assistant: false }).unwrap().created
    };
    let profile = in_body(&mut d, FeatureKind::Sketch(SketchFeature { plane, sketch: block })).unwrap();
    in_body(
        &mut d,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 5.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    assert_eq!(d.live_bodies().len(), 2);
    let points = [P2::new(0.0, 0.0), P2::new(100.0, 0.0)];
    assert_eq!(d.hole_positions_off_face(&face, &points, 6.0), [1]);
}
