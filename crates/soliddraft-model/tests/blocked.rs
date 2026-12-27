//! What a part says of a hole or a blend that its own faces leave no room for: the positions
//! that do not start on a hole's face, and what a refused fillet or chamfer runs into.

use std::sync::Arc;

use soliddraft_kernel_api::{FaceId, HoleDepth, HoleTip, Vec3};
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
    let chamfer = blend(&d, front, 3.5);
    let id = add(&mut d, FeatureKind::Chamfer(chamfer));
    let why = refusal(&d, id);
    assert!(why.contains("radius limit 3 mm; runs into Hole1"), "{why}");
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
