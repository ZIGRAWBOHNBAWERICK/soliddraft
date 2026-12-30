//! What a part says of a hole or a blend that its own faces leave no room for: the positions
//! that do not start on a hole's face, and what a refused fillet or chamfer runs into.

use std::sync::Arc;

use soliddraft_kernel_api::{FaceId, FilletStyle, HoleDepth, HoleTip, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{ConstraintKind, EntityKind, P2, PointRef, Sketch, solve::solve};
use soliddraft_model::{
    BLENDS_MEET, BlendFeature, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId,
    FeatureKind, FeatureStatus, HoleFeature, ProfileSource, SketchFeature, SketchPlane, builds_at, plane_on_face,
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

/// A hole 3 mm in from the front edge of a plate, then a fillet and a chamfer of that edge
/// that would cross it, and ones that stay short of it.
#[test]
fn a_blend_that_would_cross_a_hole_names_it_and_the_size_to_stay_under() {
    let mut d = Document::new("Plate", Arc::new(CatallaxKernel::new()));
    let mut plate = Sketch::new();
    plate.rectangle(P2::new(0.0, 0.0), 60.0, 40.0).unwrap();
    extrude(&mut d, plate, 10.0, ExtrudeOp::Boss);
    let face = d.face_ref(face_towards(&d, Vec3::Z).0).unwrap();
    add(
        &mut d,
        FeatureKind::Hole(HoleFeature {
            face,
            points: vec![P2::new(0.0, -14.0)],
            diameter: 6.0,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: None,
            thread: None,
            sketch: None,
            wizard: None,
            stages: Vec::new(),
        }),
    );
    let front = Vec3::new(0.0, -20.0, 10.0);
    let fillet = blend(&d, front, 4.0);
    let id = add(&mut d, FeatureKind::Fillet(fillet));
    let why = refusal(&d, id);
    assert!(why.contains("radius limit 3 mm; runs into Hole1"), "{why}");
    d.execute(Command::DeleteFeature { id }).unwrap();
    let smaller = blend(&d, front, builds_at(&why).expect("a radius that builds"));
    let id = add(&mut d, FeatureKind::Fillet(smaller));
    assert_eq!(d.status(id), Some(&FeatureStatus::Ok), "the radius it names builds");
    d.execute(Command::DeleteFeature { id }).unwrap();
    let chamfer = blend(&d, front, 3.5);
    let id = add(&mut d, FeatureKind::Chamfer(chamfer));
    let why = refusal(&d, id);
    assert!(why.contains("radius limit 3 mm; runs into Hole1"), "{why}");
    d.execute(Command::DeleteFeature { id }).unwrap();
    let smaller = blend(&d, front, builds_at(&why).expect("a setback that builds"));
    let id = add(&mut d, FeatureKind::Chamfer(smaller));
    assert_eq!(d.status(id), Some(&FeatureStatus::Ok), "the setback it names builds");
    d.execute(Command::DeleteFeature { id }).unwrap();
    let fillet = blend(&d, front, 2.0);
    let id = add(&mut d, FeatureKind::Fillet(fillet));
    assert_eq!(d.status(id), Some(&FeatureStatus::Ok));
}

/// A triangular prism, whose side edges meet at 60°, with a hole in one face 5 mm from an
/// edge: the fillet meets the face r tan 60° from that edge, so it has to stay under
/// 5 / tan 60° = 2.887 mm.
#[test]
fn the_size_a_blend_must_stay_under_follows_the_angle_of_its_edge() {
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
    let id = add(&mut d, FeatureKind::Fillet(fillet));
    let why = refusal(&d, id);
    assert!(why.contains("radius limit 2.887 mm; runs into Hole1"), "{why}");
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

/// Chamfers on the rims of a grid of holes that meet each other before they reach anything
/// else: the two rims are 12 apart, so each setback has to stay under 6.
#[test]
fn blends_of_picked_edges_that_meet_say_so_and_name_no_face() {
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
    let why = refused(&mut d, rims, FeatureKind::Chamfer);
    assert!(why.contains(&format!("radius limit 6 mm{BLENDS_MEET} at Hole1")), "{why}");

    // Two edges 10 apart: rounds of 6 meet in the middle of the face.
    let mut d = plate(40.0, 10.0);
    let mut both = blend(&d, Vec3::new(0.0, -5.0, 10.0), 6.0);
    both.edges.extend(blend(&d, Vec3::new(0.0, 5.0, 10.0), 6.0).edges);
    let why = refused(&mut d, both, FeatureKind::Fillet);
    let (_, sides) = why.split_once(&format!("radius limit 5 mm{BLENDS_MEET} at ")).unwrap_or_else(|| panic!("{why}"));
    assert_eq!(sides.matches("Side of").count(), 2, "{why}");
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
    let asked = chamfer(&d, 12.0, 2.0);
    let why = refused(&mut d, asked, FeatureKind::Chamfer);
    assert!(why.contains("runs into Hole1") && !why.contains("radius limit"), "{why}");
}

/// A block 10 thick whose top face narrows from 20 to 5 mm behind its front edge, and a
/// radius from 1 to 15 along that edge. It passes the 10 mm front face near its thick end
/// either way; it crosses the slanted side only when the thick end is at the narrow one.
#[test]
fn a_radius_that_varies_is_measured_where_it_is() {
    let mut d = Document::new("Wedge", Arc::new(CatallaxKernel::new()));
    let corners = [P2::new(0.0, 0.0), P2::new(60.0, 0.0), P2::new(60.0, 20.0), P2::new(0.0, 5.0)];
    let mut outline = Sketch::new();
    let lines: Vec<_> =
        (0..4).map(|i| outline.add(EntityKind::Line { a: corners[i], b: corners[(i + 1) % 4] }, false)).collect();
    for i in 0..4 {
        let (a, b) = (PointRef::new(lines[i], 1), PointRef::new(lines[(i + 1) % 4], 0));
        outline.constrain(ConstraintKind::Coincident { a, b });
    }
    extrude(&mut d, outline, 10.0, ExtrudeOp::Boss);
    for (reverse, slant) in [(false, false), (true, true)] {
        let style = FilletStyle::Variable { end_radius: 15.0, reverse };
        let asked = BlendFeature { fillet_style: style, ..blend(&d, Vec3::new(30.0, 0.0, 10.0), 1.0) };
        let why = refused(&mut d, asked, FeatureKind::Fillet);
        assert_eq!(why.contains("Side of line 3"), slant, "{why}");
        assert_eq!(why.contains("Start cap"), !slant, "{why}");
        assert!(!why.contains("radius limit"), "{why}");
    }

    // The engine rounds a varying radius only on a block with no openings, so a hole is not
    // what stops it here, and is not named.
    let mut d = plate(60.0, 40.0);
    drill(&mut d, vec![P2::new(-24.0, -12.0)], 6.0);
    let style = FilletStyle::Variable { end_radius: 15.0, reverse: false };
    let asked = BlendFeature { fillet_style: style, ..blend(&d, Vec3::new(0.0, -20.0, 10.0), 1.0) };
    let why = refused(&mut d, asked, FeatureKind::Fillet);
    assert!(!why.contains("runs into"), "{why}");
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
