//! End-to-end Hole Wizard model tests on Catallax:
//! - ISO M6 counterbore 4-hole pattern driven by an editable position sketch (with
//!   dimensions and sketch linear pattern), edit positions later, change standard to
//!   ANSI Inch 1/4", save (soliddraft-part/7), reopen, rebuild, and add a later feature on top.
//! - Through-all tapped hole (ISO M6 & ANSI Inch 1/4-20 UNC) with cosmetic thread.
//! - Slot and Counterbore Slot geometry on Catallax.
//! - End conditions: Blind, Through All, Up To Next, Up To Vertex, Up To Surface,
//!   Offset From Surface, Flip direction, Head clearance, Near-side countersink.
//! - Non-planar face refusal by name.
//! - Pipe taps and countersink slots.
//! - Backward-compatible old-file reader for soliddraft-part/2 legacy holes.

use std::sync::Arc;

use soliddraft_kernel_api::{FaceId, HoleDepth, HoleHead, HoleTip, SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::file::{FORMAT, HOLE_WIZARD_FORMAT};
use soliddraft_model::hole_wizard::{
    CalloutParam, CalloutTolerance, CountersinkOption, HoleEndCondition, HoleFit, HoleStandard, HoleType,
    HoleWizardSpec, ToleranceMode,
};
use soliddraft_model::sketch::{
    ConstraintKind, EntityId, EntityKind, P2, PointRef, Sketch, SolveStatus,
    solve::solve,
    tools::{Operation, PatternDirection, PatternSpec},
};
use soliddraft_model::{
    BlendFeature, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind,
    FeatureStatus, HoleFeature, ProfileSource, SketchFeature, SketchPlane,
};

fn doc() -> Document {
    Document::new("HoleWizardPart", Arc::new(CatallaxKernel::new()))
}

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn plate(doc: &mut Document, width: f64, height: f64, thickness: f64) -> FeatureId {
    let mut s = Sketch::new();
    s.rectangle(P2::ZERO, width, height).unwrap();
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::FullyDefined);
    let sketch = add(
        doc,
        FeatureKind::Sketch(SketchFeature {
            plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
            sketch: s,
        }),
    );
    add(
        doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: sketch },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: thickness },
            reverse: false,
            options: Default::default(),
        }),
    )
}

fn face_facing(doc: &Document, normal: Vec3, z_approx: f64) -> FaceId {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    topology
        .faces
        .iter()
        .find(|f| f.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-6) && (f.centroid.z - z_approx).abs() < 1e-4)
        .expect("expected planar face")
        .id
}

fn volume(doc: &Document) -> f64 {
    doc.kernel().mass_properties(doc.body().unwrap()).unwrap().volume
}

fn all_ok(doc: &Document) {
    for (id, status) in doc.statuses() {
        assert!(status.is_ok(), "{id}: {status:?}");
    }
}

fn hole_from_spec(
    face: soliddraft_model::FaceRef,
    sketch: Option<FeatureId>,
    points: Vec<P2>,
    spec: HoleWizardSpec,
) -> HoleFeature {
    let resolved = spec.resolve_defaults();
    let depth = spec.legacy_depth();
    HoleFeature {
        face,
        points,
        diameter: resolved.diameter,
        depth,
        tip: resolved.tip,
        head: resolved.head,
        thread: resolved.thread,
        sketch,
        wizard: Some(spec),
        stages: Vec::new(),
    }
}

#[test]
fn iso_m6_four_hole_counterbore_edit_positions_switch_to_ansi_inch_save_reopen_and_later_feature() {
    let mut d = doc();
    plate(&mut d, 120.0, 80.0, 15.0);
    let plate_vol = volume(&d);
    assert!((plate_vol - 120.0 * 80.0 * 15.0).abs() < 1e-3);

    let top = d.face_ref(face_facing(&d, Vec3::Z, 15.0)).unwrap();

    // Build a 2x2 position sketch using a fixed seed point + retained linear pattern.
    let mut pos_sketch = Sketch::new();
    let seed: EntityId = pos_sketch.add(EntityKind::Point { p: P2::new(-30.0, -20.0) }, false);
    pos_sketch.constrain(ConstraintKind::Fix { point: PointRef::new(seed, 0), at: P2::new(-30.0, -20.0) });
    pos_sketch
        .apply_operation(&Operation::Pattern {
            entities: vec![seed],
            spec: PatternSpec::Linear {
                step: P2::new(60.0, 0.0),
                count: 2,
                second: Some(PatternDirection { step: P2::new(0.0, 40.0), count: 2 }),
            },
            skipped: vec![],
        })
        .unwrap();
    solve(&mut pos_sketch, None, true);
    assert_eq!(
        pos_sketch
            .entities
            .iter()
            .filter(|e| e.id != soliddraft_model::sketch::ORIGIN && matches!(e.kind, EntityKind::Point { .. }))
            .count(),
        4,
        "2x2 linear pattern yields 4 hole points"
    );

    let sketch_id = add(
        &mut d,
        FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Face { face: top.clone() }, sketch: pos_sketch }),
    );

    // ISO M6 Socket Head Cap Screw counterbore, Through All.
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Counterbore);
    spec.size = "M6".into();
    spec.fit = HoleFit::Normal;
    spec.end_condition = HoleEndCondition::ThroughAll;
    spec.set_tolerance(CalloutTolerance {
        param: CalloutParam::CounterboreDepth,
        mode: ToleranceMode::Bilateral { upper: 0.1, lower: -0.05 },
        precision: 2,
    });
    let hole_id = add(&mut d, FeatureKind::Hole(hole_from_spec(top.clone(), Some(sketch_id), vec![], spec.clone())));
    all_ok(&d);

    // Check exact removed volume for 4x ISO M6 SHCS counterbore (Ø6.6 thru 15mm, Ø11.0 x 6.4mm cbore).
    let expected_removed_iso = 4.0
        * (std::f64::consts::PI * (3.3_f64).powi(2) * (15.0 - 6.4) + std::f64::consts::PI * (5.5_f64).powi(2) * 6.4);
    let vol_iso = volume(&d);
    assert!(
        ((plate_vol - vol_iso) - expected_removed_iso).abs() < 1e-2,
        "ISO M6 4x cbore removed {}, expected {expected_removed_iso}",
        plate_vol - vol_iso
    );

    // Edit positions later by editing the position sketch: change pattern to 3x2 (6 holes)!
    let FeatureKind::Sketch(mut edited_sf) = d.feature(sketch_id).unwrap().kind.clone() else { panic!() };
    let pat_id = edited_sf.sketch.patterns[0].id;
    edited_sf
        .sketch
        .apply_operation(&Operation::EditPattern {
            group: pat_id,
            spec: PatternSpec::Linear {
                step: P2::new(30.0, 0.0),
                count: 3,
                second: Some(PatternDirection { step: P2::new(0.0, 40.0), count: 2 }),
            },
            skipped: vec![],
        })
        .unwrap();
    solve(&mut edited_sf.sketch, None, true);
    d.execute(Command::EditFeature { id: sketch_id, kind: FeatureKind::Sketch(edited_sf) }).unwrap();
    all_ok(&d);
    let vol_6holes = volume(&d);
    assert!(
        ((plate_vol - vol_6holes) - 1.5 * expected_removed_iso).abs() < 1e-2,
        "editing position sketch to 6 holes updates geometry immediately"
    );

    // Change standard to ANSI Inch 1/4" SHCS Counterbore!
    spec.set_standard(HoleStandard::AnsiInch);
    assert_eq!(spec.size, "1/4");
    let inch_hole = hole_from_spec(top.clone(), Some(sketch_id), vec![], spec);
    let inch_diam = inch_hole.diameter;
    let Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter: inch_cb_d, depth: inch_cb_h }) = inch_hole.head
    else {
        panic!("expected counterbore head");
    };
    d.execute(Command::EditFeature { id: hole_id, kind: FeatureKind::Hole(inch_hole) }).unwrap();
    all_ok(&d);

    let expected_removed_inch = 6.0
        * (std::f64::consts::PI * (inch_diam / 2.0).powi(2) * (15.0 - inch_cb_h)
            + std::f64::consts::PI * (inch_cb_d / 2.0).powi(2) * inch_cb_h);
    let vol_inch = volume(&d);
    assert!(
        ((plate_vol - vol_inch) - expected_removed_inch).abs() < 1e-2,
        "ANSI Inch 1/4 6x cbore removed {}, expected {expected_removed_inch}",
        plate_vol - vol_inch
    );

    // Save: must bump format to soliddraft-part/7.
    assert_eq!(d.truth()["format"], HOLE_WIZARD_FORMAT);
    assert_eq!(d.manifest().format, HOLE_WIZARD_FORMAT);
    let saved_bytes = d.to_bytes().unwrap();
    let saved_hash = d.geometry_hash();

    // Reopen in a fresh kernel and rebuild.
    let mut reopened = Document::from_bytes(&saved_bytes, Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert_eq!(reopened.geometry_hash(), saved_hash);
    assert!((volume(&reopened) - vol_inch).abs() < 1e-4);

    // Add a later feature on top (fillet an outer vertical edge of the plate).
    let topo = reopened.kernel().topology(reopened.body().unwrap()).unwrap();
    let vertical_edge = topo
        .edges
        .iter()
        .find(|e| (e.bbox.max.z - e.bbox.min.z - 15.0).abs() < 1e-4 && (e.bbox.max.x - e.bbox.min.x).abs() < 1e-4)
        .expect("outer vertical edge")
        .id;
    let edge_ref = reopened.edge_ref(vertical_edge).unwrap();
    let fillet = add(
        &mut reopened,
        FeatureKind::Fillet(BlendFeature {
            edges: vec![edge_ref],
            size: 2.0,
            other_distance: None,
            fillet_style: Default::default(),
        }),
    );
    assert_eq!(reopened.status(fillet), Some(&FeatureStatus::Ok));
    assert!(volume(&reopened) < vol_inch);
}

#[test]
fn through_all_tapped_holes_with_cosmetic_thread_iso_and_ansi_inch() {
    let mut d = doc();
    plate(&mut d, 100.0, 60.0, 12.0);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 12.0)).unwrap();

    // 1. ISO M6 Through-All Straight Tap with cosmetic thread.
    let mut s1 = Sketch::new();
    s1.add(EntityKind::Point { p: P2::new(-25.0, 0.0) }, false);
    s1.add(EntityKind::Point { p: P2::new(-5.0, 0.0) }, false);
    let sk1 =
        add(&mut d, FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Face { face: top.clone() }, sketch: s1 }));

    let mut iso_tap = HoleWizardSpec::new(HoleStandard::Iso, HoleType::StraightTap);
    iso_tap.size = "M6".into();
    iso_tap.end_condition = HoleEndCondition::ThroughAll;
    iso_tap.options.cosmetic_thread = true;
    add(&mut d, FeatureKind::Hole(hole_from_spec(top.clone(), Some(sk1), vec![], iso_tap)));

    // 2. ANSI Inch 1/4-20 UNC Through-All Straight Tap with cosmetic thread.
    let mut s2 = Sketch::new();
    s2.add(EntityKind::Point { p: P2::new(25.0, 0.0) }, false);
    let sk2 =
        add(&mut d, FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Face { face: top.clone() }, sketch: s2 }));

    let mut inch_tap = HoleWizardSpec::new(HoleStandard::AnsiInch, HoleType::StraightTap);
    inch_tap.size = "1/4-20".into();
    inch_tap.end_condition = HoleEndCondition::ThroughAll;
    inch_tap.options.cosmetic_thread = true;
    add(&mut d, FeatureKind::Hole(hole_from_spec(top, Some(sk2), vec![], inch_tap)));

    all_ok(&d);

    let walls = d.threaded_walls();
    assert_eq!(walls.len(), 3, "2 ISO M6 + 1 ANSI Inch 1/4-20 walls");
    let callouts: Vec<String> = d.pmi_rows().into_iter().filter(|r| r.feature.is_some()).map(|r| r.callout()).collect();
    assert_eq!(callouts, vec!["2\u{d7} M6x1-6H THRU", "1/4-20 UNC-2B THRU"]);

    // Round-trip save & reopen preserves both cosmetic threads.
    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert_eq!(reopened.threaded_walls().len(), 3);
    let reopened_callouts: Vec<String> =
        reopened.pmi_rows().into_iter().filter(|r| r.feature.is_some()).map(|r| r.callout()).collect();
    assert_eq!(reopened_callouts, callouts);
}

#[test]
fn slots_and_counterbore_slots_build_and_round_trip() {
    let mut d = doc();
    plate(&mut d, 100.0, 60.0, 12.0);
    let before = volume(&d);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 12.0)).unwrap();

    // Simple through slot: M6 normal (width 6.6), length 12.0.
    let mut slot_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Slot);
    slot_spec.size = "M6".into();
    slot_spec.slot_length = Some(12.0);
    slot_spec.end_condition = HoleEndCondition::ThroughAll;
    add(&mut d, FeatureKind::Hole(hole_from_spec(top.clone(), None, vec![P2::new(-25.0, 0.0)], slot_spec)));
    all_ok(&d);

    let slot_area = 12.0 * 6.6 + std::f64::consts::PI * (3.3_f64).powi(2);
    let after_slot = volume(&d);
    assert!(((before - after_slot) - slot_area * 12.0).abs() < 1e-2);

    // Counterbore slot: M6 SHCS (width 6.6, cbore 11.0 x 6.4, length 12.0) + 1.0 mm head clearance.
    let mut cb_slot_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::CounterboreSlot);
    cb_slot_spec.size = "M6".into();
    cb_slot_spec.slot_length = Some(12.0);
    cb_slot_spec.end_condition = HoleEndCondition::ThroughAll;
    cb_slot_spec.options.head_clearance = Some(1.0);
    add(&mut d, FeatureKind::Hole(hole_from_spec(top, None, vec![P2::new(25.0, 0.0)], cb_slot_spec)));
    all_ok(&d);

    let cb_area = 12.0 * 11.0 + std::f64::consts::PI * (5.5_f64).powi(2);
    let expected_cb_slot = cb_area * 7.4 + slot_area * (12.0 - 7.4);
    assert!(((after_slot - volume(&d)) - expected_cb_slot).abs() < 1e-2);

    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert!((volume(&reopened) - volume(&d)).abs() < 1e-4);
}

#[test]
fn end_conditions_up_to_surface_offset_up_to_vertex_up_to_next_and_near_side_csk() {
    let mut d = doc();
    plate(&mut d, 120.0, 80.0, 20.0);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 20.0)).unwrap();
    let bottom = d.face_ref(face_facing(&d, -Vec3::Z, 0.0)).unwrap();

    // 1. Offset from surface: 5 mm short of bottom => 15 mm deep blind hole.
    let mut offset_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    offset_spec.size = "M6".into();
    offset_spec.end_condition =
        HoleEndCondition::OffsetFromSurface { face: bottom.clone(), offset: 5.0, reverse_offset: false };
    offset_spec.options.near_side_csk = Some(CountersinkOption { diameter: 8.6, angle_deg: 90.0 });
    let mut h_off = hole_from_spec(top.clone(), None, vec![P2::new(-35.0, 0.0)], offset_spec);
    h_off.tip = HoleTip::Flat;
    add(&mut d, FeatureKind::Hole(h_off));

    // 2. Up to surface (bottom face, 20 mm deep).
    let mut surf_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    surf_spec.size = "M6".into();
    surf_spec.end_condition = HoleEndCondition::UpToSurface { face: bottom };
    let mut h_surf = hole_from_spec(top.clone(), None, vec![P2::new(0.0, 0.0)], surf_spec);
    h_surf.tip = HoleTip::Flat;
    add(&mut d, FeatureKind::Hole(h_surf));

    // 3. Up to next (simple flat hole).
    let mut next_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    next_spec.size = "M6".into();
    next_spec.end_condition = HoleEndCondition::UpToNext;
    let mut h_next = hole_from_spec(top.clone(), None, vec![P2::new(35.0, 0.0)], next_spec);
    h_next.tip = HoleTip::Flat;
    add(&mut d, FeatureKind::Hole(h_next));

    // 4. Up to vertex (a bottom corner vertex at z = 0 => 20 mm deep).
    let topo = d.kernel().topology(d.body().unwrap()).unwrap();
    let v_id = topo.vertices.iter().find(|v| v.position.z.abs() < 1e-6).unwrap().id;
    let v_ref = d.vertex_ref(v_id).unwrap();
    let mut vtx_spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    vtx_spec.size = "M6".into();
    vtx_spec.end_condition = HoleEndCondition::UpToVertex { vertex: v_ref };
    let mut h_vtx = hole_from_spec(top, None, vec![P2::new(0.0, 20.0)], vtx_spec);
    h_vtx.tip = HoleTip::Flat;
    add(&mut d, FeatureKind::Hole(h_vtx));

    all_ok(&d);
}

#[test]
fn a_hole_on_a_curved_face_is_refused_by_name() {
    let mut d = doc();
    // Build a cylinder so we have a curved cylindrical face.
    let mut s = Sketch::new();
    s.circle_at(P2::ZERO, 40.0).unwrap();
    solve(&mut s, None, true);
    let sk = add(
        &mut d,
        FeatureKind::Sketch(SketchFeature {
            plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
            sketch: s,
        }),
    );
    add(
        &mut d,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: sk },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 20.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    let topo = d.kernel().topology(d.body().unwrap()).unwrap();
    let cyl_face = topo.faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap().id;
    let cyl_ref = d.face_ref(cyl_face).unwrap();

    // Non-planar face refuses by name.
    let spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    let bad_face = add(&mut d, FeatureKind::Hole(hole_from_spec(cyl_ref, None, vec![P2::ZERO], spec)));
    match d.status(bad_face) {
        Some(FeatureStatus::Failed(msg)) => {
            assert!(msg.contains("planar"), "expected planar refusal, got: {msg}");
        }
        other => panic!("expected Failed on non-planar face, got {other:?}"),
    }
}

/// A pipe tap drills the straight hole its taper thread is tapped in, and a countersink slot
/// takes a flat screw head along its run, whichever way it points.
#[test]
fn pipe_taps_and_countersink_slots_build_and_round_trip() {
    let mut d = doc();
    plate(&mut d, 100.0, 60.0, 12.0);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 12.0)).unwrap();
    let whole = volume(&d);

    let mut pipe = HoleWizardSpec::new(HoleStandard::AnsiInch, HoleType::TaperedTap);
    pipe.size = "1/4 NPT".into();
    pipe.options.cosmetic_thread = true;
    add(&mut d, FeatureKind::Hole(hole_from_spec(top.clone(), None, vec![P2::new(-35.0, 0.0)], pipe)));
    all_ok(&d);
    let drilled = std::f64::consts::PI * (0.4375 * 25.4 / 2.0_f64).powi(2) * 12.0;
    let after_pipe = volume(&d);
    assert!((whole - after_pipe - drilled).abs() < 1e-2, "{} drilled, not {drilled}", whole - after_pipe);
    let callout = d.pmi_rows().into_iter().find(|r| r.feature.is_some()).unwrap().callout();
    assert_eq!(callout, "1/4-18 NPT THRU");

    let mut left = after_pipe;
    for (at, angle) in [(0.0, 0.0), (30.0, 35.0)] {
        let mut slot = HoleWizardSpec::new(HoleStandard::Iso, HoleType::CountersinkSlot);
        slot.size = "M6".into();
        slot.slot_length = Some(12.0);
        slot.slot_angle_deg = angle;
        let values = slot.resolve_defaults();
        let Some(HoleHead::Countersink { diameter: mouth, angle_deg }) = values.head else { panic!("a countersink") };
        add(&mut d, FeatureKind::Hole(hole_from_spec(top.clone(), None, vec![P2::new(at, 0.0)], slot)));
        all_ok(&d);
        let area = |w: f64| 12.0 * w + std::f64::consts::PI * w * w / 4.0;
        let (w, tan) = (values.diameter, (angle_deg / 2.0).to_radians().tan());
        let seat = (mouth - w) / 2.0 / tan;
        // The area is quadratic in the depth, so Simpson's rule is exact.
        let cone = seat / 6.0 * (area(mouth) + 4.0 * area((mouth + w) / 2.0) + area(w));
        let removed = cone + area(w) * (12.0 - seat);
        let now = volume(&d);
        assert!((left - now - removed).abs() < 1e-2, "at {angle}\u{b0}: {} removed, not {removed}", left - now);
        left = now;
    }
    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert!((volume(&reopened) - left).abs() < 1e-4);
}

#[test]
fn old_v2_hole_file_opens_and_rebuilds_identically() {
    let mut d = doc();
    plate(&mut d, 60.0, 40.0, 10.0);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 10.0)).unwrap();
    // Legacy hole without wizard or sketch writes soliddraft-part/2!
    add(
        &mut d,
        FeatureKind::Hole(HoleFeature {
            face: top,
            points: vec![P2::new(0.0, 0.0)],
            diameter: 6.6,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter: 11.0, depth: 6.4 }),
            thread: None,
            sketch: None,
            wizard: None,
            stages: Vec::new(),
        }),
    );
    all_ok(&d);
    assert_eq!(d.truth()["format"], FORMAT, "legacy hole keeps soliddraft-part/2");
    let v2_json = d.part_json();
    let parsed: serde_json::Value = serde_json::from_str(&v2_json).unwrap();
    let hole_json = parsed["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"]["type"] == "hole")
        .expect("hole feature in json");
    assert!(hole_json["kind"].get("wizard").is_none());
    assert!(hole_json["kind"].get("sketch").is_none());
    let reopened = Document::from_part_json(&v2_json, Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert_eq!(reopened.part_json(), v2_json);
    assert!((volume(&reopened) - volume(&d)).abs() < 1e-4);
}

/// The integral of `f` over `a..b` by 48-point Gauss-Legendre quadrature.
fn integral(f: impl Fn(f64) -> f64, a: f64, b: f64) -> f64 {
    const N: usize = 48;
    let (h, c) = ((b - a) / 2.0, (b + a) / 2.0);
    let mut sum = 0.0;
    for i in 0..N {
        let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (N as f64 + 0.5)).cos();
        let mut slope = 0.0;
        for _ in 0..100 {
            let (mut p0, mut p1) = (1.0, x);
            for k in 2..=N {
                let k = k as f64;
                (p0, p1) = (p1, ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k);
            }
            slope = N as f64 * (x * p1 - p0) / (x * x - 1.0);
            let step = p1 / slope;
            x -= step;
            if step.abs() < 1e-16 {
                break;
            }
        }
        sum += 2.0 / ((1.0 - x * x) * slope * slope) * f(c + h * x);
    }
    sum * h
}

fn sketch_on(doc: &mut Document, plane: SketchPlane, build: impl FnOnce(&mut Sketch)) -> FeatureId {
    let mut s = Sketch::new();
    build(&mut s);
    solve(&mut s, None, true);
    add(doc, FeatureKind::Sketch(SketchFeature { plane, sketch: s }))
}

fn extrusion(
    sketch: FeatureId,
    operation: ExtrudeOp,
    end: EndCondition,
    options: soliddraft_model::ExtrudeOptions,
) -> FeatureKind {
    FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: sketch },
        operation,
        end,
        reverse: false,
        options,
    })
}

fn simple_m6(face: soliddraft_model::FaceRef, at: P2, end: HoleEndCondition) -> HoleFeature {
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    spec.size = "M6".into();
    spec.end_condition = end;
    let mut h = hole_from_spec(face, None, vec![at], spec);
    h.tip = HoleTip::Flat;
    h
}

#[test]
fn holes_end_on_a_curved_or_tilted_surface() {
    // A 40 mm cube from z = -20 to 20 over y = -40 to 0, bored along y with radius 10.
    let mut d = doc();
    let block = sketch_on(&mut d, SketchPlane::Datum { datum: DatumPlane::Top, offset: -20.0 }, |s| {
        s.rectangle(P2::new(0.0, -20.0), 40.0, 40.0).unwrap();
    });
    add(&mut d, extrusion(block, ExtrudeOp::Boss, EndCondition::Blind { depth: 40.0 }, Default::default()));
    let bore = sketch_on(&mut d, SketchPlane::Datum { datum: DatumPlane::Front, offset: 0.0 }, |s| {
        s.circle_at(P2::ZERO, 20.0).unwrap();
    });
    add(&mut d, extrusion(bore, ExtrudeOp::Cut, EndCondition::ThroughAll, Default::default()));
    all_ok(&d);
    let before = volume(&d);
    let top = d.face_ref(face_facing(&d, Vec3::Z, 20.0)).unwrap();
    let topo = d.kernel().topology(d.body().unwrap()).unwrap();
    let curved = topo.faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap().id;
    let curved = d.face_ref(curved).unwrap();
    // Up to the bore's top: each hole ends where it first meets the curved face.
    let h = simple_m6(top.clone(), P2::new(0.0, -20.0), HoleEndCondition::UpToSurface { face: curved.clone() });
    let r = h.diameter / 2.0;
    let id = add(&mut d, FeatureKind::Hole(h));
    all_ok(&d);
    let chord = |x: f64| 2.0 * (r * r - x * x).max(0.0).sqrt();
    let removed = integral(
        |t| chord(r * t.sin()) * (20.0 - (100.0 - (r * t.sin()).powi(2)).sqrt()) * r * t.cos(),
        -std::f64::consts::FRAC_PI_2,
        std::f64::consts::FRAC_PI_2,
    );
    let tol = 1e-6 * before;
    assert!((before - volume(&d) - removed).abs() < tol, "{} removed, not {removed}", before - volume(&d));
    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert!((volume(&reopened) - volume(&d)).abs() < tol);
    // Offset from a curved face, and a countersink up to one, are refused with what to do instead.
    d.execute(Command::DeleteFeature { id }).unwrap();
    let offset = HoleEndCondition::OffsetFromSurface { face: curved.clone(), offset: 2.0, reverse_offset: false };
    let id = add(&mut d, FeatureKind::Hole(simple_m6(top.clone(), P2::new(0.0, -20.0), offset)));
    assert!(matches!(d.status(id), Some(FeatureStatus::Failed(m)) if m.contains("end it on the face itself")));
    d.execute(Command::DeleteFeature { id }).unwrap();
    let mut csk = simple_m6(top, P2::new(0.0, -20.0), HoleEndCondition::UpToSurface { face: curved });
    csk.wizard.as_mut().unwrap().options.near_side_csk = Some(CountersinkOption { diameter: 9.0, angle_deg: 90.0 });
    let id = add(&mut d, FeatureKind::Hole(csk));
    assert!(matches!(d.status(id), Some(FeatureStatus::Failed(m)) if m.contains("give it a flat bottom or a depth")));
    assert!((volume(&d) - before).abs() < tol, "the refused holes leave the block");
}

#[test]
fn holes_end_on_and_short_of_a_tilted_face() {
    // A wedge 40 mm wide and 40 mm deep whose top falls from 30 mm at x = -20 to 10 mm
    // at x = 20, so z = 20 - x / 2 over it.
    let mut d = doc();
    let wedge = sketch_on(&mut d, SketchPlane::Datum { datum: DatumPlane::Front, offset: 0.0 }, |s| {
        s.polyline_loop(&[P2::new(-20.0, 0.0), P2::new(20.0, 0.0), P2::new(20.0, 10.0), P2::new(-20.0, 30.0)]).unwrap();
    });
    let both = soliddraft_model::ExtrudeOptions {
        direction2: Some(EndCondition::Blind { depth: 20.0 }),
        ..Default::default()
    };
    add(&mut d, extrusion(wedge, ExtrudeOp::Boss, EndCondition::Blind { depth: 20.0 }, both));
    all_ok(&d);
    let mut expected = volume(&d);
    let bottom = d.face_ref(face_facing(&d, -Vec3::Z, 0.0)).unwrap();
    let topo = d.kernel().topology(d.body().unwrap()).unwrap();
    let slope = topo.faces.iter().find(|f| f.normal.is_some_and(|n| n.x > 0.1 && n.z > 0.1)).unwrap().id;
    let slope = d.face_ref(slope).unwrap();
    // On the bottom face u runs along x. Up to the slope at x = -10: 25 mm at its axis.
    let h = simple_m6(bottom.clone(), P2::new(-10.0, 0.0), HoleEndCondition::UpToSurface { face: slope.clone() });
    let area = std::f64::consts::PI * (h.diameter / 2.0).powi(2);
    add(&mut d, FeatureKind::Hole(h));
    all_ok(&d);
    expected -= area * 25.0;
    assert!((volume(&d) - expected).abs() < 1e-6 * expected, "{} is not {expected}", volume(&d));
    // 5 mm short of the slope, measured across it, at x = 10: 15 mm less the drop.
    let short = HoleEndCondition::OffsetFromSurface { face: slope.clone(), offset: 5.0, reverse_offset: false };
    let h = simple_m6(bottom.clone(), P2::new(10.0, 0.0), short);
    add(&mut d, FeatureKind::Hole(h));
    all_ok(&d);
    expected -= area * (15.0 - 5.0 * 1.25f64.sqrt());
    assert!((volume(&d) - expected).abs() < 1e-6 * expected, "{} is not {expected}", volume(&d));
    // A counterbore up to the slope at x = 0: the bore 20 mm at its axis, the counterbore
    // its own depth from the bottom.
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Counterbore);
    spec.size = "M6".into();
    spec.end_condition = HoleEndCondition::UpToSurface { face: slope };
    let mut h = hole_from_spec(bottom, None, vec![P2::new(0.0, 12.0)], spec);
    h.tip = HoleTip::Flat;
    let Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter, depth }) = h.effective_head() else {
        panic!("a counterbore head")
    };
    let bore = std::f64::consts::PI * (h.diameter / 2.0).powi(2);
    add(&mut d, FeatureKind::Hole(h));
    all_ok(&d);
    expected -= bore * 20.0 + (std::f64::consts::PI * (diameter / 2.0).powi(2) - bore) * depth;
    assert!((volume(&d) - expected).abs() < 1e-6 * expected, "{} is not {expected}", volume(&d));
    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    all_ok(&reopened);
    assert!((volume(&reopened) - volume(&d)).abs() < 1e-6 * expected);
}
