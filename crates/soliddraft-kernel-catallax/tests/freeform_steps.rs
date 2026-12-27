//! A freeform part, whose faces are splines that no exact construction takes, goes through a cut,
//! a hole and a round like any other body, with its faces' names and the planned volumes.

use serde_json::{Value, json};
use soliddraft_kernel_api::*;
use soliddraft_kernel_catallax::CatallaxKernel;

/// The planned three-way joint as a STEP file: a smooth body where 3, 5 and 6 faces meet.
fn joint() -> Vec<u8> {
    let cages: Value = serde_json::from_str(include_str!("../../soliddraft-form/tests/data/cages.json")).unwrap();
    let shape = &cages["joint"];
    let (points, faces) = (shape["points"].as_array().unwrap(), shape["faces"].as_array().unwrap());
    let written: Vec<Vec<String>> =
        points.iter().map(|p| p.as_array().unwrap().iter().map(Value::to_string).collect()).collect();
    let numbers = |count: usize| (1..=count).collect::<Vec<_>>();
    let cage = json!({"form":1, "points":written, "point_ids":numbers(points.len()), "faces":faces,
        "face_ids":numbers(faces.len()), "next_id":points.len().max(faces.len()) + 1});
    let recipe = json!({"format":catallax_recipe::FORMAT_V6, "name":"joint", "result":"form",
        "steps":[{"id":"form","op":"form","cage":cage}]});
    let recipe = catallax_recipe::Recipe::parse(&recipe.to_string()).unwrap();
    let mut dec = catallax_numbers::Decider::default();
    let files = Default::default();
    let built = catallax_app::build_incremental_with_files_without_display(&recipe, None, &files, &mut dec).unwrap();
    let catallax_app::EvaluatedApplicationOutcome::Numerical(body) = built else { panic!("a form is numerical") };
    catallax_step::numerical::build(body.body(), &Default::default(), &mut dec).unwrap().bytes().to_vec()
}

#[test]
fn a_freeform_part_is_cut_drilled_and_rounded() {
    let k = CatallaxKernel::new();
    let source = joint();
    let feature = soliddraft_model::ImportStepFeature::new("joint.step", source.clone());
    let options = ImportOptions::default();
    let request = ImportStepRequest {
        source_solid: None,
        name: "joint.step",
        source: &source,
        sha256: &feature.sha256,
        options: &options,
        decisions: &[],
        route: None,
        was_exact: false,
        numbering: None,
        pose: None,
    };
    let whole = k.import_step(&OpTag::new("form"), &request).unwrap().bodies[0].result.body;
    let is = |body: BodyId, wanted: f64| {
        assert_eq!(k.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        let volume = k.mass_properties(body).unwrap().volume;
        assert!((volume / wanted - 1.0).abs() < 1e-5, "{volume} is not {wanted}");
    };
    is(whole, 160_259.74);
    let named = |body: BodyId| k.topology(body).unwrap().faces.into_iter().map(|f| f.origins).collect::<Vec<_>>();
    let before = named(whole);

    let below = Profile::rectangle(Plane::XY.with_origin(Vec3::new(0.0, 0.0, 8.0)), [0.0, 0.0].into(), 400.0, 400.0);
    let sheet = k.create_body_from_profile(&OpTag::new("sketch"), &below).unwrap().body;
    let down = Extrude { distance: 100.0, direction: Some(-Vec3::Z) };
    let tool = k.extrude(&OpTag::new("tool"), sheet, &down).unwrap().body;
    let cut = k.boolean(&OpTag::new("cut"), BooleanOp::Subtract, whole, tool).unwrap().body;
    is(cut, 147_520.47);
    // What the cut left of the smooth faces has the names it had; the flat face has the tool's.
    let (mut kept, mut new) = (0, 0);
    for origins in named(cut) {
        if before.contains(&origins) {
            kept += 1
        } else {
            new += 1
        }
        assert!(!origins.is_empty());
    }
    assert!(kept > 10 && new == 1, "{kept} kept, {new} new");

    let hole = Hole {
        placements: vec![HolePlacement { point: Vec3::new(20.0, 20.0, 8.0), direction: Vec3::Z, on_face: None }],
        diameter: 12.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
    };
    let bored = k.hole(&OpTag::new("hole"), cut, &hole).unwrap().body;
    is(bored, 139_792.30);

    let topology = k.topology(bored).unwrap();
    let mouth = topology.edges.iter().find(|edge| {
        let kinds: Vec<_> = edge.faces.iter().map(|f| topology.face(*f).unwrap().surface).collect();
        kinds.contains(&SurfaceKind::Plane) && kinds.contains(&SurfaceKind::Cylinder)
    });
    let mouth = mouth.expect("the hole's mouth in the flat face").id;
    let rounded = k.fillet(&OpTag::new("round"), bored, &[mouth], 2.0).unwrap();
    is(rounded.body, 139_757.53);
    let made = rounded.record.face_roles.iter().filter(|made| made.role == FaceRole::Blend { edge: mouth });
    assert_eq!(made.count(), 1, "{:?}", rounded.record.face_roles);
}
