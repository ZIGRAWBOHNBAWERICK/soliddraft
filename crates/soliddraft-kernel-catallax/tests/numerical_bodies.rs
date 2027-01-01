//! Bodies Catallax builds within a stated tolerance: retained, displayed, picked,
//! measured and written as approximate, never refused or passed off as exact.

#![cfg(feature = "numerical-stand-in")]
use soliddraft_kernel_api::*;
use soliddraft_kernel_catallax::CatallaxKernel;

/// A 10 x 8 x 6 mm block whose extrusion comes back as a numerical body.
fn numerical_block(k: &CatallaxKernel) -> OpResult {
    let profile = k
        .create_body_from_profile(&OpTag::new("profile"), &Profile::rectangle(Plane::XY, [0.0, 0.0].into(), 10.0, 8.0))
        .unwrap()
        .body;
    k.extrude(&OpTag::new("stock"), profile, &Extrude { distance: 6.0, direction: None }).unwrap()
}

#[test]
fn a_numerical_body_is_kept_and_labelled_approximate() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let block = numerical_block(&k);
    let body = block.body;
    assert_eq!(k.body_accuracy(body).unwrap(), BodyAccuracy::Approximate { tolerance_mm: "0.01".into() });
    assert_eq!(k.body_kind(body).unwrap(), BodyKind::Solid);
    let validation = k.validate(body).unwrap();
    assert!(validation.valid && validation.manifold_solid, "{validation:?}");
    assert_eq!(block.record.op, OpKind::Extrude);
    assert_eq!(block.record.faces.created.len(), 6);
    let roles: Vec<_> = block.record.face_roles.iter().map(|f| &f.role).collect();
    assert!(roles.contains(&&FaceRole::StartCap) && roles.contains(&&FaceRole::EndCap), "{roles:?}");
    assert_eq!(k.history(body).unwrap().last(), Some(&block.record));

    // An exact build on the same backend stays exact.
    let exact = CatallaxKernel::with_numerical_stand_in(&[OpKind::Fillet]);
    assert_eq!(exact.body_accuracy(numerical_block(&exact).body).unwrap(), BodyAccuracy::Exact);
}

#[test]
fn a_numerical_body_displays_and_picks_by_its_own_faces_and_edges() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    let topology = k.topology(body).unwrap();
    assert_eq!((topology.faces.len(), topology.edges.len(), topology.vertex_count), (6, 12, 8));
    assert_eq!(topology.kind, BodyKind::Solid);
    for face in &topology.faces {
        assert_eq!(face.accuracy, FaceAccuracy::Approximate { tolerance_mm: 0.01 });
        assert!(!face.origins.is_empty(), "face {:?} lost its feature", face.id);
        assert_eq!(face.edges.len(), 4);
        assert_eq!(face.surface, SurfaceKind::Plane);
    }
    assert!(topology.edges.iter().all(|e| e.faces.len() == 2 && e.vertices.len() == 2 && e.curve == CurveKind::Line));
    let top = topology.faces.iter().find(|f| f.normal == Some(Vec3::Z)).unwrap();
    assert!((top.area - 80.0).abs() < 1e-6, "{top:?}");
    assert!((top.centroid.z - 6.0).abs() < 1e-6);

    let params = TessellationParams::default();
    let mesh = k.rendering(body, &params).unwrap();
    assert!(mesh.unproved, "an approximate body's display claims no bound");
    let faces: std::collections::BTreeSet<_> = mesh.triangle_faces.iter().copied().collect();
    assert_eq!(faces, topology.faces.iter().map(|f| f.id).collect());
    assert_eq!(k.preview(body, &params).unwrap(), mesh);
    let edges = k.rendering_edges(body, &params).unwrap();
    assert_eq!(edges.len(), 12);
    assert!(edges.iter().all(|e| topology.edge(e.edge).is_some()));
    assert_eq!(k.display_bound(body).unwrap(), None);
}

#[test]
fn a_numerical_body_is_measured_with_its_mass_properties_as_estimates() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    assert_eq!(k.cached_mass_properties(body), None);
    let mass = k.mass_properties(body).unwrap();
    assert!((mass.volume - 480.0).abs() < 1e-6, "{mass:?}");
    assert!((mass.area - 376.0).abs() < 1e-6);
    assert!(mass.centroid.distance(Vec3::new(0.0, 0.0, 3.0)) < 1e-6);
    // A block of sides a, b and c: V (b^2 + c^2) / 12 about its x axis.
    let inertia = mass.inertia.unwrap();
    assert!((inertia[0][0] - 480.0 * (64.0 + 36.0) / 12.0).abs() < 1e-4, "{inertia:?}");
    assert!(inertia[0][1].abs() < 1e-6);
    assert_eq!(k.cached_mass_properties(body), Some(mass));

    let topology = k.topology(body).unwrap();
    let long = topology.edges.iter().find(|e| (e.length - 10.0).abs() < 1e-6).unwrap();
    let length = k.edge_length(body, long.id).unwrap();
    assert_eq!(length.certainty, Certainty::Approximate);
    assert!((length.value - 10.0).abs() < 1e-6 && length.lo == length.value && length.hi == length.value);
    let top = topology.faces.iter().find(|f| f.normal == Some(Vec3::Z)).unwrap();
    let area = k.face_area(body, top.id).unwrap();
    assert_eq!(area.certainty, Certainty::Approximate);
    assert!((area.value - 80.0).abs() < 1e-6);
}

#[test]
fn a_numerical_body_writes_its_own_approximate_step_file() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    let export = k.export_step(body, &StepOptions { product_name: "block".into(), tolerance: 1e-7 }).unwrap();
    assert!(export.text.starts_with("ISO-10303-21;"), "{}", &export.text[..80]);
    assert!(export.text.contains("'block'"));
    assert_eq!(export.text.matches("ADVANCED_FACE").count(), 6);
    let report = export.report;
    // Catallax bounds the rounding of each written length, not the file's distance from
    // the body, so the report keeps the two apart and claims no deviation.
    let approximate = report.approximate.clone().unwrap();
    assert_eq!(approximate.tolerance_mm, 0.01);
    assert!(approximate.max_length_rounding_mm <= 1e-7, "{report:?}");
    assert_eq!(report.max_deviation, soliddraft_kernel_api::NOT_ESTABLISHED);
    assert_eq!((report.max_deviation_mm, report.fit_mm), (0.0, 0.0));
    // An unestablished distance never meets a requested tolerance.
    assert!(!report.within_tolerance);
    assert_eq!((report.solids, report.faces, report.edges, report.vertices), (1, 6, 12, 8));
}

/// The recipe of a stand-in body builds again as an exact one, so a round goes on from the body
/// as it stands, and what it makes is approximate too.
#[test]
fn an_edge_edit_goes_on_from_a_numerical_body_and_stays_approximate() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    let topology = k.topology(body).unwrap();
    let edge = topology.edges.iter().find(|e| (e.length - 6.0).abs() < 1e-6).unwrap().id;
    let rounded = k.fillet(&OpTag::new("round"), body, &[edge], 1.0).unwrap();
    assert!(matches!(k.body_accuracy(rounded.body).unwrap(), BodyAccuracy::Approximate { .. }));
    let volume = k.mass_properties(rounded.body).unwrap().volume;
    assert!((volume - 480.0 + (1.0 - std::f64::consts::PI / 4.0) * 6.0).abs() < 1e-3, "{volume}");
    let round = FaceRole::Blend { edge };
    assert!(rounded.record.face_roles.iter().any(|made| made.role == round), "{:?}", rounded.record);
    // Every face the round left keeps its id and its names.
    let after = k.topology(rounded.body).unwrap();
    for face in &topology.faces {
        assert_eq!(after.face(face.id).map(|now| &now.origins), Some(&face.origins));
    }
    let hollow = k.shell(&OpTag::new("shell"), body, &[], 1.0).unwrap().body;
    let volume = k.mass_properties(hollow).unwrap().volume;
    assert!((volume - (480.0 - 8.0 * 6.0 * 4.0)).abs() < 1e-3, "{volume}");
    // A flat face thickens from such a body as it stands, and stays approximate.
    let top = topology.faces.iter().find(|face| face.normal == Some(Vec3::Z)).unwrap().id;
    let thicken = Thicken { faces: vec![top], thickness: 1.0, side: ThickenSide::Front };
    let thickened = k.thicken(&OpTag::new("thicken"), body, &thicken).unwrap().body;
    assert!(matches!(k.body_accuracy(thickened).unwrap(), BodyAccuracy::Approximate { .. }));
    let volume = k.mass_properties(thickened).unwrap().volume;
    assert!((volume - 80.0).abs() < 1e-3, "{volume}");
    // A command that only reads the body adds no feature on a model body either.
    let carriers = k.face_carriers(body).unwrap();
    assert!(!carriers.is_empty());
    assert_eq!(k.body_accuracy(body).unwrap(), BodyAccuracy::Approximate { tolerance_mm: "0.01".into() });
    // The body is unchanged by the refusal and frees like any other.
    assert!((k.mass_properties(body).unwrap().volume - 480.0).abs() < 1e-6);
    assert!(k.retained_bytes(body).unwrap() > 0);
    k.release(body).unwrap();
    assert!(matches!(k.topology(body), Err(KernelError::UnknownBody(_))));
}

/// A body built within a tolerance here is written as a mesh and measured like an imported
/// one, as an estimate. Its features are not read.
#[test]
fn a_numerical_body_is_written_as_a_mesh_and_has_no_feature_reading() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    let topology = k.topology(body).unwrap();
    let params = TessellationParams::default();
    // The print check needs an exact model, so there is none; the mesh states how far it
    // strays, and the edges are where the faces meet.
    assert_eq!(k.print_mesh(body, &params).map(|checked| checked.is_none()), Ok(true));
    let measured = k.sampled_mesh(body, &params).unwrap().unwrap();
    assert!(measured.mesh.unproved && measured.stray_mm.is_some_and(|mm| mm < 0.02), "{:?}", measured.stray_mm);
    let gaps = k.edge_gaps(body).unwrap();
    assert!(gaps.len() == 12 && gaps.iter().all(|g| g.gap_mm.is_some_and(|mm| mm < 1e-6)), "{gaps:?}");
    assert!(k.recognise(body).is_ok());
    // A mate reads a flat face as the body states it, not as an exact one.
    let top = topology.faces.iter().find(|f| f.normal == Some(Vec3::Z)).unwrap().id;
    assert!(k.entity_support(body, SupportEntity::Face(top)).is_err());
    let stated = k.entity_support_enclosed(body, SupportEntity::Face(top));
    assert!(matches!(stated, Ok(EnclosedSupport::Plane { .. })), "{stated:?}");
    // The middle of an edge is as uncertain as the body, and so is what is measured from it.
    let middle = k.edge_midpoint(body, topology.edges[0].id).unwrap();
    for c in middle.coordinates {
        assert_eq!(c.certainty, Certainty::Approximate);
        assert!((c.hi - c.value - 0.01).abs() < 1e-9 && (c.value - c.lo - 0.01).abs() < 1e-9, "{c:?}");
    }
    let edges: Vec<_> = topology.edges.iter().filter(|e| e.curve == CurveKind::Line).collect();
    let between = |x: EdgeId, y: EdgeId| {
        k.measure_pair(body, PairEndpoint::EdgeMidpoint(x), PairEndpoint::EdgeMidpoint(y), PairQuantity::PointDistance)
    };
    let gap = between(edges[0].id, edges[1].id).unwrap();
    assert_eq!(gap.certainty, Certainty::Approximate);
    let truth = edges[0].midpoint.distance(edges[1].midpoint);
    assert!((gap.value - truth).abs() < 1e-9 && gap.hi - gap.value >= 0.02, "{gap:?} is not {truth}");
    let face = |z: Vec3| PairEndpoint::Face(topology.faces.iter().find(|f| f.normal == Some(z)).unwrap().id);
    let (top, bottom) = (face(Vec3::Z), face(-Vec3::Z));
    let height = k.measure_pair(body, top, bottom, PairQuantity::MinimumDistance).unwrap();
    assert_eq!(height.certainty, Certainty::Approximate);
    assert!((height.value - 6.0).abs() < 1e-9 && height.lo < 6.0 && height.hi > 6.0, "{height:?}");
}

/// A hole goes into an approximate body as it stands, never into an exact one its recipe
/// would build again.
#[test]
fn a_hole_never_turns_an_approximate_body_into_an_exact_one() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let body = numerical_block(&k).body;
    let hole = Hole {
        placements: vec![HolePlacement {
            point: Vec3::new(5.0, 4.0, 6.0),
            direction: Vec3::new(0.0, 0.0, -1.0),
            on_face: None,
        }],
        diameter: 2.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
    };
    let drilled = k.hole(&OpTag::new("drilled"), body, &hole).unwrap().body;
    assert!(matches!(k.body_accuracy(drilled).unwrap(), BodyAccuracy::Approximate { .. }));
    // The hole's middle is on a corner of the block, so a quarter of it is in the material.
    let volume = k.mass_properties(drilled).unwrap().volume;
    assert!((volume - 480.0 + 6.0 * std::f64::consts::PI / 4.0).abs() < 1e-3, "{volume}");
}

/// A feature pattern reads its source and earlier bodies only as context, never through
/// their exact solids. An approximate source must not replay as an exact build.
#[test]
fn an_approximate_pattern_source_is_never_replayed_as_exact() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Union]);
    let block = |tag: &str, center: Vec3, w: f64, h: f64, depth: f64| {
        let sheet = k
            .create_body_from_profile(
                &OpTag::new(format!("{tag}.profile")),
                &Profile::rectangle(Plane::XY.with_origin(center), Point2::new(0.0, 0.0), w, h),
            )
            .unwrap()
            .body;
        k.extrude(&OpTag::new(tag), sheet, &Extrude { distance: depth, direction: None }).unwrap().body
    };
    let stock = block("stock", Vec3::ZERO, 30.0, 10.0, 2.0);
    let tool = block("boss.tool", Vec3::new(-10.0, 0.0, 2.0), 2.0, 2.0, 3.0);
    assert_eq!(k.body_accuracy(stock).unwrap(), BodyAccuracy::Exact);
    let boss = k.boolean(&OpTag::new("boss"), BooleanOp::Union, stock, tool).unwrap().body;
    assert!(matches!(k.body_accuracy(boss).unwrap(), BodyAccuracy::Approximate { .. }));
    let layout = PatternLayout::Linear { step: Vec3::new(6.0, 0.0, 0.0), count: 3 };
    let error = k.pattern_feature(&OpTag::new("row"), stock, boss, Some(stock), &layout).unwrap_err().to_string();
    assert!(error.contains(AFTER_APPROXIMATE_BODY), "{error}");
    // The exact base is untouched and still takes exact work.
    assert!((k.mass_properties(stock).unwrap().volume - 600.0).abs() < 1e-6);
    // A body relation reads both bodies from the one Model, approximate or exact alike.
    let placed = |body| PlacedBody { body, rotation: [0.0, 0.0, 0.0, 1.0], translation: [0.0; 3] };
    let relation = k.body_relation(placed(stock), placed(boss), None, 0.0).unwrap();
    assert_eq!(relation.overlap.unwrap().positive, Some(true));
    assert!(relation.gap.unwrap().unwrap().zero);
}

#[test]
fn a_numerical_body_is_drawn_and_sectioned_as_its_own_line_work() {
    let k = CatallaxKernel::with_numerical_stand_in(&[OpKind::Extrude]);
    let circle = Profile::circle(Plane::XY, [0.0, 0.0].into(), 5.0);
    let profile = k.create_body_from_profile(&OpTag::new("profile"), &circle).unwrap().body;
    let peg = k.extrude(&OpTag::new("peg"), profile, &Extrude { distance: 6.0, direction: None }).unwrap().body;
    assert!(matches!(k.body_accuracy(peg).unwrap(), BodyAccuracy::Approximate { .. }));

    // A drawing's own view, not a screen preview of one: saved and exported, every curve
    // approximate.
    let spec = drawing::ViewSpec::standard(drawing::StandardView::Front);
    let preview = k.view_curves(peg, &drawing::ViewSpec { preview: true, ..spec }).unwrap();
    assert!(preview.unproved && !preview.curves.is_empty());
    let view = k.view_curves(peg, &spec).unwrap();
    assert!(!view.unproved && view.catallax && !view.approximate.is_empty(), "{view:?}");
    assert!(view.curves.iter().any(|curve| curve.visible));

    // A section through the axis is cut from the mesh and hatches the 10 by 6 mm cut.
    let cut = drawing::section::SectionSpec { view: spec, origin: Vec3::new(0.0, 0.0, 3.0), along: None };
    let section = k.section_view(peg, &cut).unwrap();
    assert!(!section.curves.unproved && section.curves.catallax);
    let area: f64 = section.region_areas(&spec.frame().unwrap()).iter().sum();
    assert!((area - 60.0).abs() < 0.1, "{area}");

    // Edges keep their kind for dimensions: the rims are circles of the peg's radius.
    let topology = k.topology(peg).unwrap();
    let mut circles = 0;
    for edge in &topology.edges {
        let drawn = k.edge_drawing(peg, edge.id).unwrap();
        assert!(drawn.approximate);
        match (edge.curve, drawn.curve) {
            (CurveKind::Circle, drawing::Curve3::Circle { radius, normal, .. }) => {
                assert!((radius - 5.0).abs() < 1e-3 && normal.z.abs() > 1.0 - 1e-6, "{radius} {normal:?}");
                circles += 1;
            }
            (CurveKind::Line, drawing::Curve3::Line { .. }) => {}
            other => panic!("edge {:?} drawn as {other:?}", edge.id),
        }
    }
    assert_eq!(circles, 2);

    // The same body cuts on a Model plane and joins an assembly view with its own line work.
    let cut = k.section_curves(peg, &Plane { origin: Vec3::new(0.0, 0.0, 3.0), ..Plane::XY }).unwrap();
    assert!(!cut.is_empty());
    assert!(cut.iter().all(|curve| curve.approximate));
    let view_solid = k.view_solid(peg).unwrap().expect("an approximate solid");
    let placed = PlacedSolid { solid: view_solid, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0] };
    let view = drawing::ViewSpec::standard(drawing::StandardView::Front);
    let assembly = k.assembly_view(&[placed], &view).unwrap();
    assert!(assembly.instances[0].curves.is_some());
    assert!(!assembly.approximate.is_empty());
}
