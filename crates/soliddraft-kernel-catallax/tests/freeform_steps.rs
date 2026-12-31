//! Imported parts with no exact construction for a step: a freeform part, whose faces are splines,
//! and an exact ring cut beside its axis. Both go on within a tolerance, with their faces' names.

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
    match built {
        catallax_app::EvaluatedApplicationOutcome::Model(body) => body.publish(&mut dec).unwrap().bytes,
        catallax_app::EvaluatedApplicationOutcome::Numerical(body) => {
            catallax_import::tolerant::edit::write_fitted(body.body(), None, &mut dec).unwrap().bytes
        }
        _ => panic!("a form is a model body"),
    }
}

fn imported(k: &CatallaxKernel, source: &[u8]) -> BodyId {
    let feature = soliddraft_model::ImportStepFeature::new("part.step", source.to_vec());
    let request = ImportStepRequest {
        source_solid: None,
        name: "part.step",
        source,
        sha256: &feature.sha256,
        was_exact: None,
        prove: false,
        pose: None,
    };
    k.import_step(&OpTag::new("part"), &request).unwrap().bodies[0].result.body
}

/// A block standing on a plane, as a cut's tool.
fn tool(k: &CatallaxKernel, on: Plane, size: [f64; 2], depth: f64) -> BodyId {
    let profile = Profile::rectangle(on, [0.0, 0.0].into(), size[0], size[1]);
    let sheet = k.create_body_from_profile(&OpTag::new("sketch"), &profile).unwrap().body;
    let along = Extrude { distance: depth, direction: Some(on.normal) };
    k.extrude(&OpTag::new("tool"), sheet, &along).unwrap().body
}

/// A ring that opens exact is cut by a plane beside its axis, where the section is no line,
/// circle or ellipse and has no exact construction.
#[test]
fn an_exact_import_takes_a_cut_that_has_no_exact_construction() {
    let recipe = json!({"format":catallax_recipe::FORMAT_V6, "name":"ring", "result":"ring",
        "steps":[{"id":"ring","op":"torus","major":"5","minor":"1",
            "pose":{"rotation":["1","0","0","0"],"translation":["0","0","0"]}}]});
    let recipe = catallax_recipe::Recipe::parse(&recipe.to_string()).unwrap();
    let mut dec = catallax_numbers::Decider::default();
    let app = catallax_app::build_incremental_without_display(&recipe, None, &mut dec).unwrap();
    let built = app.checkpoint.built();
    let mut source = Vec::new();
    catallax_step::write_step(&built.model, &[built.result], &Default::default(), &mut dec, &mut source).unwrap();

    let k = CatallaxKernel::new();
    let ring = imported(&k, &source);
    assert_eq!(k.body_accuracy(ring).unwrap(), BodyAccuracy::Exact);
    let block = tool(&k, Plane::YZ.with_origin(Vec3::new(2.0, 0.0, 0.0)), [20.0, 20.0], 20.0);
    let cut = k.boolean(&OpTag::new("cut"), BooleanOp::Subtract, ring, block).unwrap();
    assert_eq!(k.body_accuracy(cut.body).unwrap(), BodyAccuracy::Tolerant);

    // The height of the ring over a point is twice the root of what is left of the tube's square.
    let height = |x: f64, y: f64| 2.0 * (1.0 - (x.hypot(y) - 5.0).powi(2)).max(0.0).sqrt();
    let step = 0.005;
    let at = |i: i32| (f64::from(i) + 0.5) * step;
    let left: f64 = (-1200..400).flat_map(|i| (-1200..1200).map(move |j| height(at(i), at(j)))).sum();
    let volume = k.mass_properties(cut.body).unwrap().volume.without_mark();
    assert!((volume - left * step * step).abs() < 0.01, "{volume} is not {}", left * step * step);

    let topology = k.topology(cut.body).unwrap();
    let round = |face: &&FaceInfo| face.surface == SurfaceKind::Torus;
    let imported = topology
        .faces
        .iter()
        .filter(round)
        .all(|face| face.origins.iter().any(|origin| matches!(origin.role, FaceRole::Imported { .. })));
    assert!(imported && topology.faces.iter().any(|face| round(&face)), "{:?}", topology.faces);
    let flat = topology.faces.iter().filter(|face| face.normal == Some(Vec3::X));
    assert!(flat.clone().count() == 2 && flat.clone().all(|face| !face.origins.is_empty()), "the two ends");
}

#[test]
fn a_freeform_part_is_cut_drilled_and_rounded() {
    let k = CatallaxKernel::new();
    let whole = imported(&k, &joint());
    let is = |body: BodyId, wanted: f64| {
        assert_eq!(k.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        let volume = k.mass_properties(body).unwrap().volume.without_mark();
        assert!((volume / wanted - 1.0).abs() < 1e-5, "{volume} is not {wanted}");
    };
    is(whole, 160_259.74);
    let named = |body: BodyId| k.topology(body).unwrap().faces.into_iter().map(|f| f.origins).collect::<Vec<_>>();
    let before = named(whole);

    let below = Plane { origin: Vec3::new(0.0, 0.0, 8.0), normal: -Vec3::Z, x_dir: Vec3::X };
    let tool = tool(&k, below, [400.0, 400.0], 100.0);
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
    // It comes out on a smooth face, which is neither flat nor round.
    let found = k.recognise(bored).unwrap();
    let holes: Vec<_> = found.holes.iter().filter(|hole| (hole.diameter - 12.0).abs() < 1e-6).collect();
    let [read] = holes[..] else { panic!("one hole of 12: {found:#?}") };
    assert_eq!((read.through, read.tapered, read.bottoms.len()), (Some(true), false, 0), "{read:?}");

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
