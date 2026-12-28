//! Loft uses retained definitions for geometry, face boundaries and refusals.

use soliddraft_kernel_api::*;
use soliddraft_kernel_catallax::CatallaxKernel;

#[test]
fn face_profiles_keep_exact_holes_and_a_rotated_polygon_frame() {
    let k = CatallaxKernel::new();
    let rotated =
        Plane { origin: Vec3::new(1.0, 2.0, 3.0), normal: Vec3::new(0.6, 0.0, 0.8), x_dir: Vec3::new(0.8, 0.0, -0.6) };
    let mut ring = Profile::circle(Plane::XY, Point2::new(0.0, 0.0), 2.0);
    ring.holes.push(Profile::circle(Plane::XY, Point2::new(0.0, 0.0), 1.0).outer);
    for (profile, area) in
        [(Profile::rectangle(rotated, Point2::new(0.0, 0.0), 2.0, 2.0), 4.0), (ring, 3.0 * std::f64::consts::PI)]
    {
        let p = k.create_body_from_profile(&OpTag::new("profile"), &profile).unwrap();
        let original = k.extrude(&OpTag::new("original"), p.body, &Extrude { distance: 1.0, direction: None }).unwrap();
        let face = original.record.face_roles.iter().find(|f| f.role == FaceRole::EndCap).unwrap().face;
        let extracted = k.create_profile_from_face(&OpTag::new("face"), original.body, face).unwrap();
        let body =
            k.extrude(&OpTag::new("from_face"), extracted.body, &Extrude { distance: 2.0, direction: None }).unwrap();
        assert!((k.mass_properties(body.body).unwrap().volume - area * 2.0).abs() < 1e-7);
        catallax_recipe::Recipe::parse(&k.body_recipe(body.body).unwrap().to_string()).unwrap();
        for body in [p.body, original.body, extracted.body, body.body] {
            k.release(body).unwrap();
        }
    }
}

#[test]
fn coplanar_loft_is_refused_plainly_and_retained_lofts_export_as_native_recipes() {
    let k = CatallaxKernel::new();
    let a = k
        .create_body_from_profile(&OpTag::new("a"), &Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 2.0, 2.0))
        .unwrap();
    let error = k.loft(&OpTag::new("flat"), &[a.body, a.body], LoftShape::Ruled).unwrap_err();
    assert!(
        matches!(error,KernelError::InvalidInput(ref m) if m == "Loft profiles must enclose a solid. Move them onto different planes"),
        "{error}"
    );
    let plane = Plane { origin: Vec3::new(0.0, 0.0, 3.0), ..Plane::XY };
    let b = k
        .create_body_from_profile(&OpTag::new("b"), &Profile::rectangle(plane, Point2::new(0.0, 0.0), 4.0, 4.0))
        .unwrap();
    let body = k.loft(&OpTag::new("loft"), &[a.body, b.body], LoftShape::Ruled).unwrap();
    assert!((k.mass_properties(body.body).unwrap().volume - 28.0).abs() < 1e-7);
    let retained = k.body_recipe(body.body).unwrap();
    assert_eq!(retained["format"], "catallax-recipe/6");
    assert!(retained["steps"].as_array().unwrap().iter().any(|s| s["op"] == "loft"));
    catallax_recipe::Recipe::parse(&retained.to_string()).unwrap();
    for body in [a.body, b.body, body.body] {
        k.release(body).unwrap();
    }
}

#[test]
fn incompatible_holes_report_the_typed_refusal_in_plain_words() {
    let k = CatallaxKernel::new();
    let lower = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 4.0, 4.0);
    let plane = Plane { origin: Vec3::new(0.0, 0.0, 3.0), ..Plane::XY };
    let mut upper = Profile::rectangle(plane, Point2::new(0.0, 0.0), 4.0, 4.0);
    upper.holes.push(Profile::rectangle(plane, Point2::new(0.0, 0.0), 2.0, 2.0).outer);
    let a = k.create_body_from_profile(&OpTag::new("lower"), &lower).unwrap();
    let b = k.create_body_from_profile(&OpTag::new("upper"), &upper).unwrap();
    let error = k.loft(&OpTag::new("loft"), &[a.body, b.body], LoftShape::Ruled).unwrap_err();
    assert!(
        matches!(error, KernelError::InvalidInput(ref message)
        if message == "Loft profiles need matching closed regions and holes in the same order"),
        "{error}"
    );
    for body in [a.body, b.body] {
        k.release(body).unwrap();
    }
}

fn log_display_work(k: &CatallaxKernel, request: &str) {
    let evidence = k.take_diagnostics().unwrap();
    for call in evidence["calls"].as_array().unwrap() {
        for operation in call["operation_log"]["operations"].as_array().unwrap() {
            let stage = serde_json::json!({
                "request": request, "call": call["operation"], "operation": operation["operation"],
                "work": operation["work"], "status": operation["status"], "refusal": operation["refusal"],
            });
            eprintln!("three-section Smooth stage: {}", serde_json::to_string(&stage).unwrap());
        }
    }
}

#[test]
fn spline_loft_edge_fillet_keeps_its_proof_and_refuses_a_trimmed_neighbour_plainly() {
    let k = CatallaxKernel::with_diagnostics(20_000_000);
    let section = |height, points: &[(f64, f64)]| Profile {
        plane: Plane { origin: Vec3::new(0.0, 0.0, height), ..Plane::XY },
        outer: Loop(
            points
                .iter()
                .enumerate()
                .map(|(i, &(x, y))| {
                    let (u, v) = points[(i + 1) % points.len()];
                    Segment::Line { from: Point2::new(x, y), to: Point2::new(u, v) }
                })
                .collect(),
        ),
        holes: vec![],
    };
    let bottom = section(0.0, &[(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]);
    let top = section(2.0, &[(0.0, -1.0), (1.0, 0.0), (0.0, 2.0), (-2.0, 0.0)]);
    let a = k.create_body_from_profile(&OpTag::new("bottom"), &bottom).unwrap().body;
    let b = k.create_body_from_profile(&OpTag::new("top"), &top).unwrap().body;
    let loft = k.loft(&OpTag::new("loft"), &[a, b], LoftShape::Ruled).unwrap();
    assert_eq!(loft.record.edges.created.len(), 12);
    let at = |wanted: Vec3| {
        loft.record
            .edges
            .created
            .iter()
            .copied()
            .find(|&edge| {
                k.edge_midpoint(loft.body, edge).is_ok_and(|point| {
                    let [x, y, z] = point.coordinates.map(|coordinate| coordinate.value);
                    Vec3::new(x, y, z).distance(wanted) < 1e-10
                })
            })
            .expect("the intended straight loft edge")
    };
    let edge = at(Vec3::new(1.0, -0.5, 1.0));
    let neighbour = at(Vec3::new(0.5, 1.5, 1.0));
    let rounded = k.fillet(&OpTag::new("round"), loft.body, &[edge], 0.1).unwrap();
    assert!(rounded.record.face_roles.iter().any(|face| face.role == FaceRole::Blend { edge }));
    assert!(k.validate(rounded.body).unwrap().valid);
    let options = StepOptions::default();
    let exported = k.export_step(rounded.body, &options).unwrap();
    assert_eq!(exported.report.faces, 7);
    assert_eq!(exported.report.fitted_curves, 2);
    assert!(exported.report.within_tolerance);
    assert!(exported.report.max_deviation_mm <= options.tolerance, "{:?}", exported.report);
    assert!(exported.report.fit_mm > 0.0 && exported.report.fit_mm <= 0.0001, "{:?}", exported.report);
    let before = k.body_recipe(rounded.body).unwrap();
    let error = k.fillet(&OpTag::new("again"), rounded.body, &[neighbour], 0.1).unwrap_err();
    assert!(
        matches!(error, KernelError::InvalidInput(ref message)
        if message == "Fillet cannot round this loft edge because a side face has already been trimmed. Choose an edge on an untrimmed face"),
        "{error}"
    );
    assert_eq!(before, k.body_recipe(rounded.body).unwrap());
    for body in [a, b, loft.body, rounded.body] {
        k.release(body).unwrap();
    }
}

#[test]
fn three_section_smooth_display_fits_the_application_allowance() {
    use soliddraft_kernel_catallax::{APP_WORK_TARGET, with_request_allowance};

    assert_eq!(APP_WORK_TARGET, 20_000_000);
    let k = CatallaxKernel::with_operation_log();
    let profiles: Vec<_> = [(2.0, 0.0), (4.0, 3.0), (2.0, 6.0)]
        .into_iter()
        .map(|(size, z)| {
            let plane = Plane { origin: Vec3::new(0.0, 0.0, z), ..Plane::XY };
            k.create_body_from_profile(
                &OpTag::new("section"),
                &Profile::rectangle(plane, Point2::new(0.0, 0.0), size, size),
            )
            .unwrap()
            .body
        })
        .collect();
    let params = TessellationParams { chord_height: 0.01, ..Default::default() };
    let (answer, work) = with_request_allowance(APP_WORK_TARGET, || -> KernelResult<_> {
        let body = k.loft(&OpTag::new("smooth"), &profiles, LoftShape::Smooth)?;
        let mesh = k.rendering(body.body, &params)?;
        Ok((body, mesh))
    });
    eprintln!("three-section Smooth display: {work:?}; refusal: {:?}", answer.as_ref().err());
    log_display_work(&k, "build-and-display");
    assert!(!work.exhausted, "{work:?}; {:?}", answer.as_ref().err());
    let (body, mesh) = answer.unwrap();
    if let Some(bound) = &mesh.bounded {
        assert!(mesh.unproved);
        bound.validate().unwrap();
        assert_eq!(bound.kind, "spline display mesh");
        assert_eq!(bound.level_mm, 0.01);
        assert!(!bound.method.is_empty() && !bound.definition.is_empty());
    } else {
        assert!(!mesh.unproved);
    }
    assert!(!mesh.indices.is_empty());
    assert_eq!(mesh.triangle_faces.len(), mesh.triangle_count());
    let (certified, certificate_work) = with_request_allowance(0, || k.tessellate(body.body, &params));
    assert!(
        certified.is_err() && certificate_work.exhausted,
        "rendering cannot satisfy an independent certified request with different controls"
    );
    let faces = k.topology(body.body).unwrap().faces;
    assert_eq!(faces.len(), 6);
    assert!(mesh.triangle_faces.iter().all(|id| faces.iter().any(|face| face.id == *id)));
    let screen = soliddraft_kernel_api::drawing::ViewSpec {
        preview: true,
        ..soliddraft_kernel_api::drawing::ViewSpec::standard(soliddraft_kernel_api::drawing::StandardView::Isometric)
    };
    let (view, work) = with_request_allowance(0, || k.view_curves(body.body, &screen));
    let view = view.unwrap();
    eprintln!("named screen view: {work:?}; curves={}; unproved={}", view.curves.len(), view.unproved);
    assert!(!work.exhausted && view.unproved && !view.curves.is_empty());
    for spec in [
        soliddraft_kernel_api::drawing::ViewSpec { tolerance: 0.005, ..screen },
        soliddraft_kernel_api::drawing::ViewSpec { preview: false, ..screen },
    ] {
        let (view, work) = with_request_allowance(0, || k.view_curves(body.body, &spec));
        assert!(view.is_err() && work.exhausted, "named screen geometry cannot satisfy independent view controls");
    }
    // Background mass has its own application request allowance.
    let (mass, mass_work) = with_request_allowance(APP_WORK_TARGET, || k.mass_properties(body.body));
    eprintln!("three-section Smooth mass: {mass_work:?}; refusal: {:?}", mass.as_ref().err());
    assert!(!mass_work.exhausted, "{mass_work:?}; {:?}", mass.as_ref().err());
    let mass = mass.unwrap();
    assert!((mass.volume - 4596.0 / 70.0).abs() < 1e-7);
    assert!(mass.centroid.distance(Vec3::new(0.0, 0.0, 3.0)) < 1e-9);
    let valid = k.validate(body.body).unwrap();
    assert!(valid.valid && valid.manifold_solid, "{valid:?}");
    eprintln!(
        "display: {} positions, {} triangles; volume {} mm3",
        mesh.positions.len(),
        mesh.triangle_count(),
        mass.volume.without_mark()
    );
    for body in profiles.into_iter().chain([body.body]) {
        k.release(body).unwrap();
    }
}

/// A square loop starting at `start`, a corner index counter-clockwise from (-1, -1),
/// with half width `half`.
fn square_from(plane: Plane, half: f64, start: usize) -> Profile {
    let corners = [(-half, -half), (half, -half), (half, half), (-half, half)].map(|(u, v)| Point2::new(u, v));
    let segments = (0..4)
        .map(|i| {
            let (a, b) = ((start + i) % 4, (start + i + 1) % 4);
            Segment::Line { from: corners[a], to: corners[b] }
        })
        .collect();
    Profile { plane, outer: Loop(segments), holes: Vec::new() }
}

/// ROADMAP 6.8: a loft between squares whose loops start at opposite corners. Paired by
/// their first segments the ruled sides turn half a turn and close to a point, so the loft
/// refused. The section matching proposal pairs corresponding corners, and the loft is
/// the frustum of 10/3 (4 + 16 + 8).
#[test]
fn loops_drawn_from_other_corners_loft_without_a_twist() {
    let k = CatallaxKernel::new();
    let upper = Plane { origin: Vec3::new(0.0, 0.0, 10.0), ..Plane::XY };
    for start in 0..4 {
        let a = k.create_body_from_profile(&OpTag::new("a"), &square_from(Plane::XY, 1.0, 0)).unwrap();
        let b = k.create_body_from_profile(&OpTag::new("b"), &square_from(upper, 2.0, start)).unwrap();
        let loft = k.loft(&OpTag::new("loft"), &[a.body, b.body], LoftShape::Ruled).unwrap();
        let volume = k.mass_properties(loft.body).unwrap().volume;
        assert!((volume - 280.0 / 3.0).abs() < 1e-7, "upper loop from corner {start}: {volume}");
        for body in [a.body, b.body, loft.body] {
            k.release(body).unwrap();
        }
    }
}

fn slot(plane: Plane) -> Profile {
    let p = Point2::new;
    let segments = vec![
        Segment::Line { from: p(-10.0, -5.0), to: p(10.0, -5.0) },
        Segment::Arc { center: p(10.0, 0.0), from: p(10.0, -5.0), to: p(10.0, 5.0), clockwise: false },
        Segment::Line { from: p(10.0, 5.0), to: p(-10.0, 5.0) },
        Segment::Arc { center: p(-10.0, 0.0), from: p(-10.0, 5.0), to: p(-10.0, -5.0), clockwise: false },
    ];
    Profile { plane, outer: Loop(segments), holes: Vec::new() }
}

/// ROADMAP 6.8: a face bounded by lines and arcs, such as a slot's end, is an exact loft
/// profile. Before, only polygons and full circles were read and this loft was refused.
#[test]
fn a_face_of_lines_and_arcs_is_a_loft_profile() {
    let k = CatallaxKernel::new();
    let area = 200.0 + 25.0 * std::f64::consts::PI;
    let base = k.create_body_from_profile(&OpTag::new("slot"), &slot(Plane::XY)).unwrap();
    let block = k.extrude(&OpTag::new("block"), base.body, &Extrude { distance: 1.0, direction: None }).unwrap();
    for role in [FaceRole::EndCap, FaceRole::StartCap] {
        let face = block.record.face_roles.iter().find(|f| f.role == role).unwrap().face;
        let profile = k.create_profile_from_face(&OpTag::new("face"), block.body, face).unwrap();
        let again = k.extrude(&OpTag::new("again"), profile.body, &Extrude { distance: 2.0, direction: None }).unwrap();
        assert!((k.mass_properties(again.body).unwrap().volume - area * 2.0).abs() < 1e-7, "{role:?}");
        // A loft from the top face to the same slot 10 mm above it is the prism between.
        if role == FaceRole::EndCap {
            let plane = Plane { origin: Vec3::new(0.0, 0.0, 11.0), ..Plane::XY };
            let upper = k.create_body_from_profile(&OpTag::new("upper"), &slot(plane)).unwrap();
            let loft = k.loft(&OpTag::new("loft"), &[profile.body, upper.body], LoftShape::Ruled).unwrap();
            assert!((k.mass_properties(loft.body).unwrap().volume - area * 10.0).abs() < 1e-6);
            for body in [upper.body, loft.body] {
                k.release(body).unwrap();
            }
        }
        for body in [profile.body, again.body] {
            k.release(body).unwrap();
        }
    }
}
