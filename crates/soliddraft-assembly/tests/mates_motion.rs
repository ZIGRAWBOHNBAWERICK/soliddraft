//! Bounded mates through real part loading, transactions, saving and reopening.
use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource, MateEdit,
    OpenOptions, Placement, RefusalCode,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}
fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}
#[derive(Clone, Copy)]
enum Profile {
    Block,
    Circle,
    Trapezoid,
}
fn part(path: &Path, profile: Profile) {
    let mut doc = Document::new("Part", kernel());
    let mut sketch = Sketch::new();
    match profile {
        Profile::Circle => {
            sketch.circle_at(P2::new(0.0, 0.0), 10.0).unwrap();
        }
        Profile::Block => {
            sketch.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
        }
        Profile::Trapezoid => {
            sketch
                .polyline_loop(&[
                    P2::new(-20.0, -15.0),
                    P2::new(20.0, -15.0),
                    P2::new(10.0, 15.0),
                    P2::new(-10.0, 15.0),
                ])
                .unwrap();
        }
    }
    solve(&mut sketch, None, true);
    let kind = FeatureKind::Sketch(SketchFeature {
        plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
        sketch,
    });
    let sketch = doc
        .execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap();
    doc.execute(Command::AddFeature {
        kind: FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: sketch },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: Default::default(),
        }),
        name: None,
        position: None,
        via_assistant: false,
    })
    .unwrap();
    doc.save(path).unwrap();
}
fn datum(component: ComponentId, plane: &str) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::Plane(plane.into()) }
}
fn cylinder(component: ComponentId) -> EndpointSelector {
    EndpointSelector {
        path: component.into(),
        face: FaceSelector::Generator {
            feature: "Boss-Extrude1".into(),
            generator: GeneratorChoice::Side,
            normal: None,
        },
    }
}
struct Rig {
    dir: PathBuf,
    file: PathBuf,
    doc: AssemblyDocument,
    a: ComponentId,
    b: ComponentId,
}
fn rig(name: &str, profile: Profile) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-motion-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("part.dwprt");
    part(&source, profile);
    let file = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&file)).unwrap();
    let identity = identify_file(&source).unwrap();
    let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
    reference.set_path(&file, &source);
    let a = doc.insert(reference.clone(), Placement::IDENTITY).unwrap();
    doc.set_fixed(&[a], false).unwrap();
    let b = doc.insert(reference, Placement::new(DQuat::from_rotation_z(0.4), DVec3::new(3.0, 4.0, 20.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    Rig { dir, file, doc, a, b }
}
fn bounded(doc: &mut AssemblyDocument, name: &str) {
    let status = doc.solver();
    assert!(status.diagnostics.is_empty(), "{status:?}");
    let p = status.bounded.iter().find(|p| p.mate == name).unwrap_or_else(|| panic!("{name}: {status:?}"));
    assert_eq!(p.certainty, "bounded");
    assert!(p.residual_mm <= 1e-9 && p.residual_angle <= 1e-9);
}
#[test]
fn angle_with_rotation_locked_slot_replays_the_application_request() {
    use soliddraft_assembly::SlotInput;
    let dir = std::env::temp_dir().join(format!("soliddraft-angle-slot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&file)).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mates-angle-slot");
    let mut parts = Vec::new();
    for (name, at) in
        [("plate.dwprt", Placement::IDENTITY), ("pin.dwprt", Placement::translation(DVec3::new(40.0, 7.0, 30.0)))]
    {
        let path = dir.join(name);
        std::fs::copy(source.join(name), &path).unwrap();
        let id = identify_file(&path).unwrap();
        let mut reference = DocRef::new(id.id, id.kind, "", id.revision);
        reference.set_path(&file, &path);
        parts.push(doc.insert(reference, at).unwrap());
    }
    doc.finish_loading();
    let (a, b) = (parts[0], parts[1]);
    doc.mate_origin("O", a, true, false).unwrap();
    doc.mate_angle("A", &datum(a, "Right plane"), &datum(b, "Right plane"), &datum(a, "Top plane"), 30.0, false)
        .unwrap();
    let slot = EndpointSelector {
        path: a.into(),
        face: FaceSelector::Generator {
            feature: "Cut-Extrude1".into(),
            generator: GeneratorChoice::Side,
            normal: Some([0.0, 1.0, 0.0]),
        },
    };
    doc.mate_slot("SL", &slot, &cylinder(b), Alignment::Aligned, &SlotInput::Free, true, false).unwrap();
    bounded(&mut doc, "SL");
    assert_eq!(doc.assembly().component(a).unwrap().placement, Placement::IDENTITY);
    doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "SL");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_angle_edits_and_reopens_with_a_bound_on_the_stored_pose() {
    let mut r = rig("angle", Profile::Block);
    let a = datum(r.a, "Right plane");
    let b = datum(r.b, "Right plane");
    let reference = datum(r.a, "Top plane");
    r.doc.mate_angle("A", &a, &b, &reference, -30.0, false).unwrap();
    bounded(&mut r.doc, "A");
    r.doc.edit_mates(&[("A".into(), MateEdit::Degrees(45.0))]).unwrap();
    bounded(&mut r.doc, "A");
    r.doc.save(None).unwrap();
    let bytes = std::fs::read(&r.file).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "A");
    reopened.save(None).unwrap();
    assert_eq!(bytes, std::fs::read(&r.file).unwrap());
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn limit_angle_refuses_invalid_ranges_without_changing_truth() {
    let mut r = rig("limit", Profile::Block);
    let a = datum(r.a, "Right plane");
    let b = datum(r.b, "Right plane");
    let reference = datum(r.a, "Top plane");
    r.doc.mate_limit_angle("L", &a, &b, &reference, [-15.0, 15.0], false).unwrap();
    bounded(&mut r.doc, "L");
    let before = serde_json::to_vec(r.doc.assembly()).unwrap();
    let err = r.doc.edit_mates(&[("L".into(), MateEdit::AngleLimits([90.0, -90.0]))]).unwrap_err();
    assert_eq!(err.code, RefusalCode::InvalidValue);
    assert_eq!(before, serde_json::to_vec(r.doc.assembly()).unwrap());
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn rotated_cylinders_have_axis_distances_and_curved_tangency() {
    let mut r = rig("curved", Profile::Circle);
    let a = cylinder(r.a);
    let b = cylinder(r.b);
    r.doc.mate_distance("D", &a, &b, "15 mm", Alignment::Aligned, false).unwrap();
    bounded(&mut r.doc, "D");
    r.doc.delete_mate("D").unwrap();
    r.doc.mate_tangent("T", &a, &b, Alignment::Opposed, false).unwrap();
    bounded(&mut r.doc, "T");
    let at = r.doc.assembly().component(r.b).unwrap().placement.translation;
    assert!((DVec3::new(at.x, at.y, 0.0).length() - 10.0).abs() < 1e-8);
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn a_rotated_distance_has_a_bounded_measurement() {
    let mut r = rig("plane", Profile::Block);
    let a = datum(r.a, "Right plane");
    let b = datum(r.b, "Right plane");
    let reference = datum(r.a, "Top plane");
    r.doc.mate_angle("A", &a, &b, &reference, 30.0, false).unwrap();
    let a = datum(r.a, "Top plane");
    let b = datum(r.b, "Top plane");
    r.doc.mate_distance("D", &a, &b, "5 mm", Alignment::Aligned, false).unwrap();
    bounded(&mut r.doc, "D");
    let measurement = r.doc.measure_planes(&a, &b).unwrap();
    assert!(measurement.lo <= 5.0 + 1e-9 && measurement.hi >= 5.0 - 1e-9);
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn nonparallel_width_centres_real_sloping_faces_and_names_the_other_modes() {
    use soliddraft_assembly::WidthInput;
    let mut r = rig("nonparallel", Profile::Trapezoid);
    let side = |component: ComponentId, line| EndpointSelector {
        path: component.into(),
        face: FaceSelector::Label(format!("Boss-Extrude1 · Side of line {line}")),
    };
    let (g0, g1, t0, t1) = (side(r.a, 2), side(r.a, 4), side(r.b, 2), side(r.b, 4));
    for mode in [
        WidthInput::Free,
        WidthInput::Dimension { distance: "2 mm".into(), flipped: false },
        WidthInput::Percent { percent: 25.0, flipped: false },
    ] {
        let error = r.doc.mate_width("W", [&g0, &g1], [&t0, &t1], Alignment::Aligned, &mode, false).unwrap_err();
        assert!(error.message.contains("so the tab can only be centred"), "{error}");
    }
    r.doc.mate_width("W", [&g0, &g1], [&t0, &t1], Alignment::Aligned, &WidthInput::Centered, false).unwrap();
    bounded(&mut r.doc, "W");
    r.doc.mate_linear_coupler("K", &g0, &t0, [None, None], [1.0, 2.0], false, false).unwrap();
    bounded(&mut r.doc, "K");
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn point_point_distance_uses_persistent_vertices() {
    let mut r = rig("point-distance", Profile::Block);
    let vertex = |component: ComponentId| EndpointSelector {
        path: component.into(),
        face: FaceSelector::Vertex(vec![
            "Boss-Extrude1 · End cap".into(),
            "Boss-Extrude1 · Side of line 2".into(),
            "Boss-Extrude1 · Side of line 3".into(),
        ]),
    };
    r.doc.mate_distance("D", &vertex(r.a), &vertex(r.b), "12 mm", Alignment::Aligned, false).unwrap();
    bounded(&mut r.doc, "D");
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn zero_point_distance_accepts_a_strict_fully_constrained_assembly() {
    let mut r = rig("zero-point-distance", Profile::Block);
    for plane in ["Right plane", "Top plane"] {
        r.doc.mate_parallel(plane, &datum(r.a, plane), &datum(r.b, plane), Alignment::Aligned, false).unwrap();
    }
    let vertex = |component: ComponentId| EndpointSelector {
        path: component.into(),
        face: FaceSelector::Vertex(vec![
            "Boss-Extrude1 · End cap".into(),
            "Boss-Extrude1 · Side of line 2".into(),
            "Boss-Extrude1 · Side of line 3".into(),
        ]),
    };
    r.doc.mate_distance("D", &vertex(r.a), &vertex(r.b), "0 mm", Alignment::Aligned, true).unwrap();
    assert_eq!(r.doc.solver().remaining_dof, 0);
    bounded(&mut r.doc, "D");
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    assert_eq!(reopened.solver().remaining_dof, 0);
    let update = reopened.rebuild();
    assert!(update.mate_refusal.is_none(), "{update:?}");
    reopened.finish_loading();
    assert_eq!(reopened.solver().remaining_dof, 0);
    bounded(&mut reopened, "D");
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn zero_axis_distance_leaves_only_the_axial_translation() {
    let mut r = rig("zero-axis-distance", Profile::Circle);
    for plane in ["Right plane", "Top plane"] {
        r.doc.mate_parallel(plane, &datum(r.a, plane), &datum(r.b, plane), Alignment::Aligned, false).unwrap();
    }
    r.doc.mate_distance("D", &cylinder(r.a), &cylinder(r.b), "0 mm", Alignment::Aligned, false).unwrap();
    let status = r.doc.solver();
    assert_eq!(status.remaining_dof, 1, "{status:?}");
    assert_eq!(status.free.iter().map(|f| f.motion.as_str()).collect::<Vec<_>>(), ["translate_z"]);
    r.doc
        .mate_distance("Axial", &datum(r.a, "Top plane"), &datum(r.b, "Top plane"), "5 mm", Alignment::Aligned, true)
        .unwrap();
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    assert_eq!(reopened.solver().remaining_dof, 0);
    let update = reopened.rebuild();
    assert!(update.mate_refusal.is_none(), "{update:?}");
    reopened.finish_loading();
    assert_eq!(reopened.solver().remaining_dof, 0);
    bounded(&mut reopened, "D");
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn pre_b5_axis_aligned_assembly_keeps_exact_proofs_and_archive_bytes() {
    let dir = std::env::temp_dir().join(format!("soliddraft-motion-{}-exact-fixture", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files: [(&str, &[u8]); 3] = [
        ("a.dwprt", include_bytes!("fixtures/mates-axis-aligned/a.dwprt")),
        ("b.dwprt", include_bytes!("fixtures/mates-axis-aligned/b.dwprt")),
        ("rig.dwasm", include_bytes!("fixtures/mates-axis-aligned/rig.dwasm")),
    ];
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    let mut doc = AssemblyDocument::open(dir.join("rig.dwasm"), options()).unwrap();
    doc.finish_loading();
    assert!(doc.solver().bounded.is_empty());
    for (_, measurement) in doc.mate_measurements() {
        if let Some(measurement) = measurement.unwrap() {
            assert_eq!(measurement.certainty, soliddraft_kernel_api::Certainty::Exact);
            assert!(!measurement.rational.is_empty());
        }
    }
    let report = doc.rebuild();
    assert!(report.refusal.is_none() && report.mate_refusal.is_none(), "{report:?}");
    doc.finish_loading();
    doc.save(None).unwrap();
    assert_same_archive_with_current_writer(&std::fs::read(dir.join("rig.dwasm")).unwrap(), files[2].1);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A re-saved archive matches its fixture entry for entry and byte for byte, except that
/// `manifest.json` names this build as its writer and says the name the file was saved
/// under, "rig", and that the components' numbers, given on opening, are written beside it.
/// Everything else in the manifest stays, the hashes among them, so a release version bump
/// needs no regenerated fixture.
fn assert_same_archive_with_current_writer(saved: &[u8], fixture: &[u8]) {
    use std::io::{Cursor, Read};
    const NUMBERS: &str = "numbers.json";
    let mut saved = zip::ZipArchive::new(Cursor::new(saved)).unwrap();
    let mut fixture = zip::ZipArchive::new(Cursor::new(fixture)).unwrap();
    assert_eq!(saved.comment(), fixture.comment());
    assert_eq!(saved.len(), fixture.len() + 1);
    assert!(saved.by_name(NUMBERS).is_ok());
    for index in 0..fixture.len() {
        let mut theirs = fixture.by_index(index).unwrap();
        let name = theirs.name().unwrap().into_owned();
        let mut ours = saved.by_name(&name).unwrap();
        assert_eq!(ours.compression(), theirs.compression(), "{name}");
        assert_eq!(ours.last_modified(), theirs.last_modified(), "{name}");
        assert_eq!(ours.unix_mode(), theirs.unix_mode(), "{name}");
        let (mut got, mut want) = (Vec::new(), Vec::new());
        ours.read_to_end(&mut got).unwrap();
        theirs.read_to_end(&mut want).unwrap();
        if name == "manifest.json" {
            let mut got: serde_json::Value = serde_json::from_slice(&got).unwrap();
            let mut want: serde_json::Value = serde_json::from_slice(&want).unwrap();
            got["sections"].as_array_mut().unwrap().retain(|section| section["name"] != NUMBERS);
            want["writer"] = serde_json::Value::from(soliddraft_document::manifest::writer());
            want["called"] = serde_json::json!({ "name": "rig" });
            assert_eq!(got, want);
        } else {
            assert_eq!(ours.crc32(), theirs.crc32(), "{name}");
            assert_eq!(got, want, "{name}");
        }
    }
}

#[test]
fn orthogonal_width_keeps_its_bisector_choice_while_the_part_turns() {
    let mut r = rig("orthogonal-width", Profile::Block);
    let (g0, g1, t0, t1) =
        (datum(r.a, "Right plane"), datum(r.a, "Top plane"), datum(r.b, "Right plane"), datum(r.b, "Top plane"));
    let width = r
        .doc
        .mate_width("W", [&g0, &g1], [&t0, &t1], Alignment::Aligned, &soliddraft_assembly::WidthInput::Centered, false)
        .unwrap();
    bounded(&mut r.doc, "W");
    let measurements = r.doc.mate_measurements();
    assert!(measurements.into_iter().find(|(id, _)| *id == width).unwrap().1.unwrap().is_none());
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn drag_previews_stop_at_distance_limits_and_release_is_one_undo_step() {
    let mut r = rig("drag-distance", Profile::Block);
    r.doc
        .mate_limit_distance(
            "L",
            &datum(r.a, "Top plane"),
            &datum(r.b, "Top plane"),
            ["0 mm", "10 mm"],
            Alignment::Aligned,
            false,
        )
        .unwrap();
    let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
    let before = r.doc.assembly().clone();
    let depth = r.doc.undo_depth();
    r.doc.begin_drag(path.clone()).unwrap();
    for z in [3.0, 5.0, 40.0] {
        r.doc.preview_drag(Placement::translation(DVec3::new(4.0, 7.0, z))).unwrap();
        assert_eq!(&before, r.doc.assembly());
        assert_eq!(depth, r.doc.undo_depth());
    }
    let row = r.doc.table().find(&path).unwrap();
    assert_eq!(r.doc.table().local(row).translation, DVec3::new(4.0, 7.0, 10.0));
    r.doc.commit_drag().unwrap();
    assert_eq!(r.doc.undo_depth(), depth + 1);
    assert_eq!(r.doc.assembly().component(r.b).unwrap().placement.translation.z, 10.0);
    assert!(r.doc.undo());
    assert_eq!(&before, r.doc.assembly());
    let redo = r.doc.redo_depth();
    r.doc.begin_drag(path.clone()).unwrap();
    r.doc.preview_drag(Placement::translation(DVec3::new(9.0, 5.0, -20.0))).unwrap();
    r.doc.cancel_drag();
    assert_eq!(&before, r.doc.assembly());
    assert_eq!(r.doc.redo_depth(), redo);
    assert_eq!(r.doc.table().local(row), before.component(r.b).unwrap().placement);
    assert!(r.doc.redo());
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn hinge_stops_hold_during_rotation_and_invalid_updates_keep_the_preview() {
    let mut r = rig("drag-hinge", Profile::Circle);
    r.doc
        .mate_hinge(
            "H",
            [&cylinder(r.a), &cylinder(r.b)],
            [&datum(r.a, "Top plane"), &datum(r.b, "Top plane")],
            Alignment::Aligned,
            Alignment::Aligned,
            false,
        )
        .unwrap();
    r.doc.edit_mates(&[("H".into(), MateEdit::AngleLimits([-30.0, 30.0]))]).unwrap();
    let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
    let depth = r.doc.undo_depth();
    r.doc.begin_drag(path.clone()).unwrap();
    for degrees in [15.0_f64, 80.0, -70.0] {
        r.doc
            .preview_drag(Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(20.0, 10.0, 9.0)))
            .unwrap();
        let row = r.doc.table().find(&path).unwrap();
        let pose = r.doc.table().local(row);
        let expected = degrees.clamp(-30.0, 30.0).to_radians();
        assert!(pose.rotation.angle_between(DQuat::from_rotation_z(expected)) < 1e-7, "{pose:?}");
        assert!(pose.translation.length() < 1e-8);
    }
    let row = r.doc.table().find(&path).unwrap();
    let shown = r.doc.table().local(row);
    assert_eq!(
        r.doc.preview_drag(Placement { rotation: DQuat::IDENTITY, translation: DVec3::NAN }).unwrap_err().code,
        RefusalCode::InvalidValue
    );
    assert_eq!(shown, r.doc.table().local(row));
    r.doc.commit_drag().unwrap();
    assert_eq!(r.doc.undo_depth(), depth + 1);
    bounded(&mut r.doc, "H");
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "H");
    assert_eq!(r.doc.assembly(), reopened.assembly());
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn limit_angle_drag_and_saving_a_preview_keep_accepted_truth() {
    let mut r = rig("drag-angle", Profile::Block);
    r.doc
        .mate_limit_angle(
            "A",
            &datum(r.a, "Right plane"),
            &datum(r.b, "Right plane"),
            &datum(r.a, "Top plane"),
            [-10.0, 15.0],
            false,
        )
        .unwrap();
    let before = r.doc.assembly().clone();
    let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
    r.doc.begin_drag(path.clone()).unwrap();
    r.doc.preview_drag(Placement::new(DQuat::from_rotation_z(70_f64.to_radians()), DVec3::new(6.0, 7.0, 8.0))).unwrap();
    let row = r.doc.table().find(&path).unwrap();
    assert!(r.doc.table().local(row).rotation.angle_between(DQuat::from_rotation_z(15_f64.to_radians())) < 1e-7);
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    assert_eq!(reopened.assembly(), &before);
    r.doc.cancel_drag();
    assert_eq!(r.doc.table().local(row), before.component(r.b).unwrap().placement);
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn dragging_either_end_of_a_floating_lock_moves_the_whole_group() {
    let mut r = rig("drag-floating", Profile::Block);
    r.doc.delete_mate("O").unwrap();
    r.doc.mate_lock("Lock", r.a, r.b, false).unwrap();
    let before = r
        .doc
        .assembly()
        .component(r.a)
        .unwrap()
        .placement
        .inverse()
        .compose(&r.doc.assembly().component(r.b).unwrap().placement);
    let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
    let target = Placement::new(DQuat::from_rotation_z(0.7), DVec3::new(20.0, 25.0, 30.0));
    r.doc.begin_drag(path).unwrap();
    r.doc.preview_drag(target).unwrap();
    r.doc.commit_drag().unwrap();
    let a = r.doc.assembly().component(r.a).unwrap().placement;
    let b = r.doc.assembly().component(r.b).unwrap().placement;
    assert!(b.translation.distance(target.translation) < 1e-8);
    assert!(b.rotation.angle_between(target.rotation) < 1e-7);
    let relative = a.inverse().compose(&b);
    assert!(relative.translation.distance(before.translation) < 1e-8);
    assert!(relative.rotation.angle_between(before.rotation) < 1e-7);
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn ordinary_edits_never_capture_a_drag_preview_in_history() {
    for edit in ["hide", "suppress", "move", "move_by"] {
        for cancel_explicitly in [false, true] {
            let mut r = rig(&format!("drag-interleave-{edit}-{cancel_explicitly}"), Profile::Block);
            let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
            let before = r.doc.assembly().clone();
            r.doc.begin_drag(path.clone()).unwrap();
            r.doc.preview_drag(Placement::translation(DVec3::new(10.0, 0.0, 0.0))).unwrap();
            match edit {
                "hide" => r.doc.set_hidden(std::slice::from_ref(&path), true).unwrap(),
                "suppress" => r.doc.set_suppressed(std::slice::from_ref(&path), true).unwrap(),
                "move" => r.doc.move_to(&[(path.clone(), Placement::translation(DVec3::new(20.0, 0.0, 0.0)))]).unwrap(),
                "move_by" => r.doc.move_by(std::slice::from_ref(&path), &Placement::translation(DVec3::X)).unwrap(),
                _ => unreachable!(),
            }
            if cancel_explicitly {
                r.doc.cancel_drag();
            }
            assert!(r.doc.undo());
            assert_eq!(&before, r.doc.assembly());
            let row = r.doc.table().find(&path).unwrap();
            let accepted = r.doc.assembly().component(r.b).unwrap().placement;
            assert_eq!(r.doc.table().local(row), accepted, "{edit}, cancel {cancel_explicitly}");
            assert_eq!(r.doc.table().world(row), accepted);
            assert!(r.doc.redo());
            let accepted = r.doc.assembly().component(r.b).unwrap().placement;
            assert_eq!(r.doc.table().local(row), accepted);
            assert_eq!(r.doc.table().world(row), accepted);
            if edit == "move_by" {
                assert_eq!(accepted.translation, before.component(r.b).unwrap().placement.translation + DVec3::X);
            }
            std::fs::remove_dir_all(r.dir).unwrap();
        }
    }
}

#[test]
fn limited_hinge_aligns_an_exactly_reversed_axis_and_corrects_reversed_drag_targets() {
    for (index, limits) in [[-30.0, 30.0], [-180.0, 180.0], [0.0, 0.0]].into_iter().enumerate() {
        let mut r = rig(&format!("hinge-antipodal-{index}"), Profile::Circle);
        let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
        let reversed = Placement { rotation: DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0), translation: DVec3::ZERO };
        r.doc.move_to(&[(path.clone(), reversed)]).unwrap();
        r.doc
            .mate_hinge(
                "Unlimited",
                [&cylinder(r.a), &cylinder(r.b)],
                [&datum(r.a, "Top plane"), &datum(r.b, "Top plane")],
                Alignment::Aligned,
                Alignment::Aligned,
                false,
            )
            .unwrap();
        assert!(r.doc.assembly().component(r.b).unwrap().placement.rotation.angle_between(DQuat::IDENTITY) < 1e-7);
        assert!(r.doc.undo());
        assert_eq!(r.doc.assembly().component(r.b).unwrap().placement, reversed);
        r.doc
            .mate_hinge_limited(
                "H",
                [&cylinder(r.a), &cylinder(r.b)],
                [&datum(r.a, "Top plane"), &datum(r.b, "Top plane")],
                [Alignment::Aligned; 2],
                Some(limits),
                false,
            )
            .unwrap();
        bounded(&mut r.doc, "H");
        let accepted = r.doc.assembly().clone();
        for rotation in [reversed.rotation, DQuat::from_rotation_y(std::f64::consts::PI - 0.1)] {
            r.doc.begin_drag(path.clone()).unwrap();
            r.doc.preview_drag(Placement::new(rotation, DVec3::ZERO)).unwrap();
            r.doc.commit_drag().unwrap();
            bounded(&mut r.doc, "H");
            assert!(r.doc.assembly().component(r.a).unwrap().placement.rotation.angle_between(DQuat::IDENTITY) < 1e-7);
        }
        let at = r.doc.assembly().component(r.b).unwrap().placement;
        r.doc.begin_drag(path).unwrap();
        r.doc.preview_drag(at).unwrap();
        r.doc.commit_drag().unwrap();
        assert_eq!(r.doc.assembly().component(r.b).unwrap().placement, at);
        assert_eq!(r.doc.assembly().mates, accepted.mates);
        std::fs::remove_dir_all(r.dir).unwrap();
    }
}

#[test]
fn limited_hinge_can_move_its_first_axis_when_the_second_is_held() {
    for indirect in [false, true] {
        let mut r = rig(&format!("hinge-fixed-second-{indirect}"), Profile::Circle);
        r.doc.delete_mate("O").unwrap();
        if indirect {
            let reference = r.doc.assembly().sources[0].document.clone();
            let ground = r.doc.insert(reference, Placement::IDENTITY).unwrap();
            r.doc.finish_loading();
            r.doc.mate_origin("Ground", ground, true, false).unwrap();
            r.doc.mate_lock("Held", ground, r.b, false).unwrap();
        } else {
            r.doc.mate_origin("Ground", r.b, true, false).unwrap();
        }
        let held = r.doc.assembly().component(r.b).unwrap().placement;
        let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.a));
        r.doc
            .move_to(&[(path, Placement { rotation: DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0), translation: DVec3::ZERO })])
            .unwrap();
        r.doc
            .mate_hinge_limited(
                "H",
                [&cylinder(r.a), &cylinder(r.b)],
                [&datum(r.a, "Top plane"), &datum(r.b, "Top plane")],
                [Alignment::Aligned; 2],
                Some([-30.0, 30.0]),
                false,
            )
            .unwrap();
        bounded(&mut r.doc, "H");
        let a = r.doc.assembly().component(r.a).unwrap().placement;
        let b = r.doc.assembly().component(r.b).unwrap().placement;
        assert!((a.rotation * DVec3::Z - b.rotation * DVec3::Z).length() < 1e-8);
        assert!(a.translation.distance(b.translation) < 1e-8);
        assert!(b.translation.distance(held.translation) < 1e-8);
        assert!(b.rotation.angle_between(held.rotation) < 1e-7);
        std::fs::remove_dir_all(r.dir).unwrap();
    }
}

#[test]
fn unrestricted_hinge_stops_preserve_non_axial_plane_alignment() {
    let mut r = rig("hinge-nonaxial-antipodal", Profile::Circle);
    let path = soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(r.b));
    r.doc
        .move_to(&[(path, Placement { rotation: DQuat::from_xyzw(1.0, 0.0, 0.0, 0.0), translation: DVec3::ZERO })])
        .unwrap();
    r.doc
        .mate_hinge(
            "Unlimited",
            [&cylinder(r.a), &cylinder(r.b)],
            [&datum(r.a, "Right plane"), &datum(r.b, "Right plane")],
            Alignment::Aligned,
            Alignment::Aligned,
            false,
        )
        .unwrap();
    assert!(r.doc.undo());
    r.doc
        .mate_hinge_limited(
            "H",
            [&cylinder(r.a), &cylinder(r.b)],
            [&datum(r.a, "Right plane"), &datum(r.b, "Right plane")],
            [Alignment::Aligned; 2],
            Some([-180.0, 180.0]),
            false,
        )
        .unwrap();
    bounded(&mut r.doc, "H");
    assert!(r.doc.assembly().component(r.b).unwrap().placement.rotation.angle_between(DQuat::IDENTITY) < 1e-7);
    std::fs::remove_dir_all(r.dir).unwrap();
}

fn occurrence(c: ComponentId) -> soliddraft_assembly::OccurrencePath {
    soliddraft_assembly::OccurrencePath::root().child(soliddraft_assembly::Step::component(c))
}
fn hinge(doc: &mut AssemblyDocument, name: &str, a: ComponentId, b: ComponentId) {
    doc.mate_hinge(
        name,
        [&cylinder(a), &cylinder(b)],
        [&datum(a, "Top plane"), &datum(b, "Top plane")],
        Alignment::Aligned,
        Alignment::Aligned,
        false,
    )
    .unwrap();
}
fn move_under_mates(doc: &mut AssemblyDocument, component: ComponentId, target: Placement) {
    doc.begin_drag(occurrence(component)).unwrap();
    doc.preview_drag(target).unwrap();
    doc.commit_drag().unwrap();
}
#[test]
fn gear_is_driven_from_either_joint_and_preserves_its_phase_after_reopen() {
    let mut r = rig("gear-motion", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    let c = r.doc.insert(reference, Placement::IDENTITY).unwrap();
    r.doc.finish_loading();
    hinge(&mut r.doc, "H1", r.a, r.b);
    hinge(&mut r.doc, "H2", r.a, c);
    let initial = r.doc.assembly().component(r.b).unwrap().placement.rotation.to_euler(glam::EulerRot::XYZ).2;
    r.doc.mate_gear("G", ["H1", "H2"], [2.0, 1.0], false, false).unwrap();
    move_under_mates(
        &mut r.doc,
        r.b,
        Placement::new(DQuat::from_rotation_z(initial + std::f64::consts::FRAC_PI_2), DVec3::ZERO),
    );
    assert!(
        r.doc
            .assembly()
            .component(c)
            .unwrap()
            .placement
            .rotation
            .angle_between(DQuat::from_rotation_z(-std::f64::consts::FRAC_PI_4))
            < 1e-7
    );
    move_under_mates(&mut r.doc, c, Placement::new(DQuat::from_rotation_z(-std::f64::consts::FRAC_PI_2), DVec3::ZERO));
    assert!(
        r.doc
            .assembly()
            .component(r.b)
            .unwrap()
            .placement
            .rotation
            .angle_between(DQuat::from_rotation_z(initial + std::f64::consts::PI))
            < 1e-7
    );
    bounded(&mut r.doc, "G");
    let before = r.doc.assembly().clone();
    assert!(r.doc.delete_mate("H1").is_err());
    assert_eq!(&before, r.doc.assembly());
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "G");
    assert_eq!(reopened.assembly(), &before);
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn screw_tracks_multiple_turns_and_can_be_driven_by_axial_travel() {
    let mut r = rig("screw-motion", Profile::Circle);
    r.doc.mate_concentric("C", &cylinder(r.a), &cylinder(r.b), Alignment::Aligned, false, false).unwrap();
    let initial = r.doc.assembly().component(r.b).unwrap().placement;
    let initial_angle = initial.rotation.to_euler(glam::EulerRot::XYZ).2;
    r.doc.mate_screw("S", "C", 8.0, false, false).unwrap();
    let depth = r.doc.undo_depth();
    r.doc.begin_drag(occurrence(r.b)).unwrap();
    for quarter in 1..=10 {
        let shown = r.doc.table().local(r.doc.table().find(&occurrence(r.b)).unwrap());
        let target = Placement::new(
            DQuat::from_rotation_z(initial_angle + quarter as f64 * std::f64::consts::FRAC_PI_2),
            shown.translation,
        );
        r.doc.preview_drag(target).unwrap();
        let shown = r.doc.table().local(r.doc.table().find(&occurrence(r.b)).unwrap());
        assert!(
            (shown.translation.z - (initial.translation.z + quarter as f64 * 2.0)).abs() < 1e-8,
            "quarter {quarter}: {shown:?}"
        );
    }
    r.doc.commit_drag().unwrap();
    assert_eq!(r.doc.undo_depth(), depth + 1);
    bounded(&mut r.doc, "S");
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "S");
    let before = reopened.assembly().component(r.b).unwrap().placement;
    move_under_mates(&mut reopened, r.b, Placement::new(before.rotation, before.translation + DVec3::Z * 2.0));
    let after = reopened.assembly().component(r.b).unwrap().placement;
    assert!((after.translation.z - before.translation.z - 2.0).abs() < 1e-8);
    assert!(after.rotation.angle_between(before.rotation * DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2)) < 1e-7);
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn rack_and_pinion_moves_in_both_directions_and_reverse_changes_sign() {
    let mut r = rig("rack-motion", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    let rack = r.doc.insert(reference, Placement::IDENTITY).unwrap();
    r.doc.finish_loading();
    hinge(&mut r.doc, "H", r.a, r.b);
    r.doc
        .mate_parallel("PX", &datum(r.a, "Right plane"), &datum(rack, "Right plane"), Alignment::Aligned, false)
        .unwrap();
    r.doc.mate_parallel("P", &datum(r.a, "Top plane"), &datum(rack, "Top plane"), Alignment::Aligned, false).unwrap();
    let initial = r.doc.assembly().component(r.b).unwrap().placement.rotation.to_euler(glam::EulerRot::XYZ).2;
    r.doc.mate_rack_and_pinion("R", "H", &datum(rack, "Right plane"), Some(r.a.into()), 40.0, true, false).unwrap();
    move_under_mates(
        &mut r.doc,
        r.b,
        Placement::new(DQuat::from_rotation_z(initial + std::f64::consts::FRAC_PI_2), DVec3::ZERO),
    );
    assert!((r.doc.assembly().component(rack).unwrap().placement.translation.x + 10.0).abs() < 1e-8);
    let old = r.doc.assembly().component(rack).unwrap().placement;
    move_under_mates(&mut r.doc, rack, Placement::new(old.rotation, DVec3::new(-20.0, 0.0, 0.0)));
    assert!(
        r.doc
            .assembly()
            .component(r.b)
            .unwrap()
            .placement
            .rotation
            .angle_between(DQuat::from_rotation_z(initial + std::f64::consts::PI))
            < 1e-7
    );
    bounded(&mut r.doc, "R");
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn linear_coupler_can_be_dragged_from_either_end_and_stops_at_a_limit() {
    let mut r = rig("linear-motion", Profile::Block);
    let reference = r.doc.assembly().sources[0].document.clone();
    let c = r.doc.insert(reference, Placement::IDENTITY).unwrap();
    r.doc.finish_loading();
    r.doc.move_to(&[(occurrence(r.b), Placement::translation(DVec3::new(3.0, 4.0, 20.0)))]).unwrap();
    r.doc
        .mate_linear_coupler(
            "L",
            &datum(r.b, "Right plane"),
            &datum(c, "Right plane"),
            [Some(r.a.into()), Some(r.a.into())],
            [1.0, 2.0],
            false,
            false,
        )
        .unwrap();
    let b = r.doc.assembly().component(r.b).unwrap().placement;
    move_under_mates(&mut r.doc, c, Placement::translation(DVec3::new(10.0, 0.0, 0.0)));
    assert!((r.doc.assembly().component(r.b).unwrap().placement.translation.x - (b.translation.x + 5.0)).abs() < 1e-8);
    r.doc
        .mate_limit_distance(
            "Stop",
            &datum(r.a, "Right plane"),
            &datum(c, "Right plane"),
            ["0 mm", "12 mm"],
            Alignment::Aligned,
            false,
        )
        .unwrap();
    move_under_mates(&mut r.doc, c, Placement::translation(DVec3::new(100.0, 0.0, 0.0)));
    assert!((r.doc.assembly().component(c).unwrap().placement.translation.x - 12.0).abs() < 1e-8);
    let at_stop = r.doc.assembly().component(r.b).unwrap().placement.translation.x;
    let stop = r.doc.assembly().component(c).unwrap().placement.translation.x;
    r.doc.edit_mates(&[("L".into(), MateEdit::Reverse(true))]).unwrap();
    move_under_mates(&mut r.doc, c, Placement::IDENTITY);
    assert!((r.doc.assembly().component(r.b).unwrap().placement.translation.x - at_stop - stop / 2.0).abs() < 1e-8);
    assert!(r.doc.solver().bounded.is_empty());
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn mechanical_settings_reject_invalid_values_and_capture_the_current_phase() {
    let mut r = rig("mechanical-settings", Profile::Circle);
    r.doc.mate_concentric("C", &cylinder(r.a), &cylinder(r.b), Alignment::Aligned, false, false).unwrap();
    let before = r.doc.assembly().clone();
    assert_eq!(r.doc.mate_screw("Bad", "C", 0.0, false, false).unwrap_err().code, RefusalCode::InvalidValue);
    assert_eq!(r.doc.assembly(), &before);
    r.doc.mate_screw("S", "C", 8.0, false, false).unwrap();
    let pose = r.doc.assembly().component(r.b).unwrap().placement;
    r.doc.edit_mates(&[("S".into(), MateEdit::Reverse(true)), ("S".into(), MateEdit::Pitch(16.0))]).unwrap();
    assert_eq!(r.doc.assembly().component(r.b).unwrap().placement, pose);
    move_under_mates(
        &mut r.doc,
        r.b,
        Placement::new(pose.rotation * DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2), pose.translation),
    );
    assert!((r.doc.assembly().component(r.b).unwrap().placement.translation.z - pose.translation.z + 4.0).abs() < 1e-8);
    let before = r.doc.assembly().clone();
    assert_eq!(
        r.doc.edit_mates(&[("S".into(), MateEdit::Pitch(f64::NAN))]).unwrap_err().code,
        RefusalCode::InvalidValue
    );
    assert!(r.doc.edit_mates(&[("C".into(), MateEdit::LockRotation(true))]).is_err());
    assert_eq!(r.doc.assembly(), &before);
    bounded(&mut r.doc, "S");
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn an_exact_plane_group_stays_canonical_after_a_free_spin_drag() {
    let mut r = rig("drag-exact-free-spin", Profile::Block);
    let reference = r.doc.assembly().sources[0].document.clone();
    let c = r.doc.insert(reference, Placement::IDENTITY).unwrap();
    r.doc.finish_loading();
    r.doc
        .mate_distance("D", &datum(r.b, "Top plane"), &datum(c, "Top plane"), "0.2 mm", Alignment::Aligned, false)
        .unwrap();
    for z in [0.1, 0.01, 0.3, 1.234, 0.6789, -0.1, 100.123] {
        move_under_mates(&mut r.doc, r.b, Placement::new(DQuat::from_rotation_z(0.7), DVec3::new(3.0, 4.0, z)));
        assert!(r.doc.solver().bounded.is_empty());
        let before = r.doc.assembly().clone();
        let depth = r.doc.undo_depth();
        r.doc.edit_mates(&[]).unwrap();
        assert_eq!(r.doc.assembly(), &before, "a free-spin drag at {z} must retain the original exact solve");
        assert_eq!(r.doc.undo_depth(), depth);
    }
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn nested_screw_winding_belongs_to_the_parent_occurrence() {
    let mut r = rig("nested-screw-motion", Profile::Circle);
    r.doc.mate_concentric("C", &cylinder(r.a), &cylinder(r.b), Alignment::Aligned, false, false).unwrap();
    r.doc.mate_screw("S", "C", 8.0, false, false).unwrap();
    let initial = r.doc.assembly().component(r.b).unwrap().placement;
    let initial_angle = initial.rotation.to_euler(glam::EulerRot::XYZ).2;
    r.doc.save(None).unwrap();
    let child_bytes = std::fs::read(&r.file).unwrap();
    let parent_file = r.dir.join("parent.dwasm");
    let mut parent = AssemblyDocument::new_with("Parent", options());
    parent.save(Some(&parent_file)).unwrap();
    let identity = identify_file(&r.file).unwrap();
    let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
    reference.set_path(&parent_file, &r.file);
    let child = parent.insert(reference.clone(), Placement::IDENTITY).unwrap();
    let other = parent.insert(reference, Placement::new(DQuat::IDENTITY, DVec3::X * 100.0)).unwrap();
    parent.finish_loading();
    let path = occurrence(child).child(soliddraft_assembly::Step::component(r.b));
    for sub in [child, other] {
        parent.set_flexible(&occurrence(sub), true).unwrap();
    }
    let depth = parent.undo_depth();
    parent.begin_drag(path.clone()).unwrap();
    for quarter in 1..=10 {
        let shown = parent.table().local(parent.table().find(&path).unwrap());
        parent
            .preview_drag(Placement::new(
                DQuat::from_rotation_z(initial_angle + quarter as f64 * std::f64::consts::FRAC_PI_2),
                shown.translation,
            ))
            .unwrap();
        let shown = parent.table().local(parent.table().find(&path).unwrap());
        assert!(
            (shown.translation.z - (initial.translation.z + quarter as f64 * 2.0)).abs() < 1e-8,
            "quarter {quarter}: {shown:?}"
        );
    }
    parent.commit_drag().unwrap();
    assert_eq!(parent.undo_depth(), depth + 1);
    let other_path = occurrence(other).child(soliddraft_assembly::Step::component(r.b));
    assert_eq!(parent.table().local(parent.table().find(&other_path).unwrap()), initial);
    let accepted = parent.assembly().clone();
    assert!(parent.undo());
    assert!(parent.redo());
    assert_eq!(parent.assembly(), &accepted);
    parent.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&parent_file, options()).unwrap();
    reopened.finish_loading();
    assert_eq!(reopened.assembly(), &accepted);
    let before = reopened.table().local(reopened.table().find(&path).unwrap());
    reopened.begin_drag(path.clone()).unwrap();
    reopened
        .preview_drag(Placement::new(
            DQuat::from_rotation_z(initial_angle + 11.0 * std::f64::consts::FRAC_PI_2),
            before.translation,
        ))
        .unwrap();
    reopened.commit_drag().unwrap();
    let after = reopened.table().local(reopened.table().find(&path).unwrap());
    assert!((after.translation.z - initial.translation.z - 22.0).abs() < 1e-8);
    reopened.save(None).unwrap();
    let grandparent_file = r.dir.join("grandparent.dwasm");
    let mut grandparent = AssemblyDocument::new_with("Grandparent", options());
    grandparent.save(Some(&grandparent_file)).unwrap();
    let identity = identify_file(&parent_file).unwrap();
    let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
    reference.set_path(&grandparent_file, &parent_file);
    let parent_id = grandparent.insert(reference, Placement::IDENTITY).unwrap();
    grandparent.finish_loading();
    let nested = occurrence(parent_id)
        .child(soliddraft_assembly::Step::component(child))
        .child(soliddraft_assembly::Step::component(r.b));
    // Its own flexible sub-assembly comes along once the parent is flexible here.
    grandparent.set_flexible(&occurrence(parent_id), true).unwrap();
    let before = grandparent.table().local(grandparent.table().find(&nested).unwrap());
    grandparent.begin_drag(nested.clone()).unwrap();
    grandparent
        .preview_drag(Placement::new(
            DQuat::from_rotation_z(initial_angle + 12.0 * std::f64::consts::FRAC_PI_2),
            before.translation,
        ))
        .unwrap();
    grandparent.commit_drag().unwrap();
    let after = grandparent.table().local(grandparent.table().find(&nested).unwrap());
    assert!((after.translation.z - initial.translation.z - 24.0).abs() < 1e-8);
    grandparent.save(None).unwrap();
    assert_eq!(std::fs::read(&r.file).unwrap(), child_bytes);
    std::fs::remove_dir_all(r.dir).unwrap();
}

fn wait_motion(doc: &mut AssemblyDocument) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while doc.drag_pending() {
        doc.poll_drag();
        assert!(std::time::Instant::now() < deadline, "collision worker timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    if let Some(report) = doc.drag_report() {
        assert!(report.error.is_none(), "{report:?}");
    }
}

#[test]
fn guarded_drag_stops_before_contact_and_cannot_tunnel_to_a_clear_endpoint() {
    for (name, target_z, clearance) in
        [("collision", 5.0, None), ("tunnel", -30.0, None), ("dynamic", -30.0, Some(2.0))]
    {
        let mut r = rig(&format!("guard-{name}"), Profile::Block);
        let path = occurrence(r.b);
        let before = r.doc.assembly().clone();
        let depth = r.doc.undo_depth();
        if name == "collision" {
            r.doc.begin_drag(path.clone()).unwrap();
            r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, target_z))).unwrap();
            assert_eq!(r.doc.check_interference(&soliddraft_assembly::CheckRequest::default()).unwrap().interferes, 1);
            r.doc.cancel_drag();
        }
        r.doc.begin_guarded_drag(path.clone(), clearance).unwrap();
        r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, target_z))).unwrap();
        assert!(r.doc.drag_pending());
        wait_motion(&mut r.doc);
        assert_eq!(&before, r.doc.assembly());
        assert_eq!(depth, r.doc.undo_depth());
        let row = r.doc.table().find(&path).unwrap();
        let z = r.doc.table().world(row).translation.z;
        let stop = 10.0 + clearance.unwrap_or(0.0);
        assert!(z > stop && z < stop + 0.03, "{name}: stopped at {z}");
        let report = r.doc.drag_report().unwrap();
        assert_eq!(report.tier, "certified_mesh");
        assert!(report.stopped && report.faces.len() == 2, "{report:?}");
        for face in &report.faces {
            let row = r.doc.table().find(&face.path).unwrap();
            let mesh = r.doc.store().get(r.doc.table().definition(row)).mesh.as_ref().unwrap();
            assert!(
                mesh.faces.iter().any(|named| named.name == face.reference),
                "nearest face {:?} has no display face: {:?}",
                face.face,
                mesh.faces.iter().map(|f| &f.name).collect::<Vec<_>>()
            );
        }
        assert!(report.distance.unwrap().lo >= clearance.unwrap_or(0.0));
        r.doc.save(None).unwrap();
        let reopened = AssemblyDocument::open(&r.file, options()).unwrap();
        assert_eq!(&before, reopened.assembly(), "saving must not publish the preview");
        r.doc.commit_drag().unwrap();
        wait_motion(&mut r.doc);
        assert!(!r.doc.dragging());
        assert_eq!(r.doc.undo_depth(), depth + 1);
        assert!(r.doc.undo());
        assert_eq!(&before, r.doc.assembly());
        assert!(r.doc.redo());
        assert_eq!(r.doc.assembly().component(r.b).unwrap().placement.translation.z, z);
        std::fs::remove_dir_all(r.dir).unwrap();
    }
}

#[test]
fn guarded_release_waits_for_latest_wish_and_cancel_discards_inflight_work() {
    let mut r = rig("guard-lifecycle", Profile::Block);
    let path = occurrence(r.b);
    let before = r.doc.assembly().clone();
    let depth = r.doc.undo_depth();
    r.doc.begin_guarded_drag(path.clone(), None).unwrap();
    for z in [25.0, 30.0, 40.0] {
        r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, z))).unwrap();
    }
    r.doc.commit_drag().unwrap();
    wait_motion(&mut r.doc);
    assert!(!r.doc.dragging());
    assert_eq!(r.doc.assembly().component(r.b).unwrap().placement.translation.z, 40.0);
    assert_eq!(r.doc.undo_depth(), depth + 1);
    r.doc.undo();
    r.doc.begin_guarded_drag(path.clone(), None).unwrap();
    r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, -30.0))).unwrap();
    r.doc.cancel_drag();
    r.doc.poll_drag();
    assert!(!r.doc.drag_pending());
    assert_eq!(&before, r.doc.assembly());
    r.doc.begin_guarded_drag(path, None).unwrap();
    r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, 30.0))).unwrap();
    r.doc.rename(r.b, Some("Renamed during check".into())).unwrap();
    r.doc.poll_drag();
    assert!(!r.doc.drag_pending());
    assert_eq!(r.doc.assembly().component(r.b).unwrap().placement, before.component(r.b).unwrap().placement);
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn guarded_rotation_and_a_mate_driven_follower_cannot_cross_an_obstacle() {
    let mut r = rig("guard-rotation", Profile::Block);
    let path = occurrence(r.b);
    r.doc.begin_guarded_drag(path, None).unwrap();
    r.doc
        .preview_drag(Placement::new(DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2), DVec3::new(3.0, 4.0, 20.0)))
        .unwrap();
    wait_motion(&mut r.doc);
    assert!(r.doc.drag_report().unwrap().stopped);
    let checked = r.doc.check_interference(&soliddraft_assembly::CheckRequest::default()).unwrap();
    assert_eq!(checked.clear, 1, "{checked:?}");
    r.doc.cancel_drag();
    let reference = r.doc.assembly().sources[0].document.clone();
    let c = r.doc.insert(reference, Placement::translation(DVec3::new(3.0, 4.0, 40.0))).unwrap();
    r.doc.finish_loading();
    r.doc.mate_lock("Link", r.b, c, false).unwrap();
    r.doc.begin_guarded_drag(occurrence(c), None).unwrap();
    r.doc.preview_drag(Placement::translation(DVec3::new(3.0, 4.0, 0.0))).unwrap();
    wait_motion(&mut r.doc);
    assert!(r.doc.drag_report().unwrap().stopped);
    let b = r.doc.table().world(r.doc.table().find(&occurrence(r.b)).unwrap()).translation.z;
    let c = r.doc.table().world(r.doc.table().find(&occurrence(c)).unwrap()).translation.z;
    assert!(b > 10.0 && b < 10.03, "follower at {b}");
    assert!((c - b - 20.0).abs() < 1e-8, "{b} {c}");
    r.doc.cancel_drag();
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn universal_joint_turns_the_output_by_the_hooke_relation_and_reopens() {
    let mut r = rig("universal-joint", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    // The output shaft's bearing is tilted 40 degrees about X, so the shafts meet at 40
    // degrees and the plane of both shafts is the YZ plane.
    let bend = 40f64.to_radians();
    let tilt = DQuat::from_rotation_x(bend);
    let bearing = r.doc.insert(reference.clone(), Placement::new(tilt, DVec3::ZERO)).unwrap();
    let output = r.doc.insert(reference, Placement::new(tilt, DVec3::ZERO)).unwrap();
    r.doc.finish_loading();
    r.doc.mate_lock("L", r.a, bearing, false).unwrap();
    hinge(&mut r.doc, "H1", r.a, r.b);
    hinge(&mut r.doc, "H2", bearing, output);
    // The input's zero direction, along Y, lies in the plane of both shafts: the textbook
    // reference pose, where both turns count from zero.
    move_under_mates(&mut r.doc, r.b, Placement::IDENTITY);
    assert!(r.doc.mate_universal_joint("U", &cylinder(r.b), &cylinder(r.b), false).is_err());
    r.doc.mate_universal_joint("U", &cylinder(r.b), &cylinder(output), false).unwrap();
    let start = r.doc.assembly().component(output).unwrap().placement.rotation;
    let axis = tilt * DVec3::Z;
    let expect = |input: f64| {
        // tan(output) = tan(input) / cos(bend), on the branch that follows the input.
        let turn = input.sin().atan2(input.cos() * bend.cos());
        DQuat::from_axis_angle(axis, turn) * start
    };
    for degrees in [30.0f64, 90.0, 150.0] {
        let input = degrees.to_radians();
        move_under_mates(&mut r.doc, r.b, Placement::new(DQuat::from_rotation_z(input), DVec3::ZERO));
        let turned = r.doc.assembly().component(output).unwrap().placement.rotation;
        assert!(turned.angle_between(expect(input)) < 1e-7, "{degrees}: {turned:?} against {:?}", expect(input));
    }
    // Driven from the output, the input follows back.
    move_under_mates(&mut r.doc, output, Placement::new(expect(60f64.to_radians()), DVec3::ZERO));
    let input = r.doc.assembly().component(r.b).unwrap().placement.rotation;
    assert!(input.angle_between(DQuat::from_rotation_z(60f64.to_radians())) < 1e-7, "{input:?}");
    bounded(&mut r.doc, "U");
    let before = r.doc.assembly().clone();
    let refused = r.doc.edit_mates(&[("U".into(), MateEdit::Reverse(true))]).unwrap_err();
    assert_eq!(refused.code, RefusalCode::Invalid, "{refused:?}");
    assert_eq!(&before, r.doc.assembly());
    r.doc.save(None).unwrap();
    let mut reopened = AssemblyDocument::open(&r.file, options()).unwrap();
    reopened.finish_loading();
    bounded(&mut reopened, "U");
    assert_eq!(reopened.assembly(), &before);
    std::fs::remove_dir_all(r.dir).unwrap();
}
#[test]
fn universal_joint_refuses_shafts_at_right_angles() {
    // A Hooke's joint locks with its shafts at right angles: tan(output) cos(b) = tan(input)
    // leaves the input no turn. Both quarter-turn bearings put the output shaft at right
    // angles to the input's Z. About Y the output's zero arm stays along the input's, so the
    // measured angle stays finite; about X the input arm lies along the output axis.
    for (name, tilt) in [
        ("arms-alike", DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)),
        ("arm-on-axis", DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2)),
    ] {
        let mut r = rig(&format!("universal-joint-square-{name}"), Profile::Circle);
        let reference = r.doc.assembly().sources[0].document.clone();
        let bearing = r.doc.insert(reference.clone(), Placement::new(tilt, DVec3::ZERO)).unwrap();
        let output = r.doc.insert(reference, Placement::new(tilt, DVec3::ZERO)).unwrap();
        r.doc.finish_loading();
        r.doc.mate_lock("L", r.a, bearing, false).unwrap();
        hinge(&mut r.doc, "H1", r.a, r.b);
        hinge(&mut r.doc, "H2", bearing, output);
        move_under_mates(&mut r.doc, r.b, Placement::IDENTITY);
        let before = r.doc.assembly().clone();
        let refused = r.doc.mate_universal_joint("U", &cylinder(r.b), &cylinder(output), false).unwrap_err();
        assert_eq!(refused.code, RefusalCode::Invalid, "{name}: {refused:?}");
        assert!(refused.message.contains("shafts at right angles"), "{name}: {refused:?}");
        assert_eq!(refused.mates, ["U"], "{name}");
        assert_eq!(&before, r.doc.assembly(), "{name}");
        std::fs::remove_dir_all(r.dir).unwrap();
    }
}
#[test]
fn universal_joint_refuses_a_drag_that_squares_the_shafts() {
    let mut r = rig("universal-joint-squared", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    let tilt = DQuat::from_rotation_x(40f64.to_radians());
    // The bearing is free, so dragging it swings the output shaft with it.
    let bearing = r.doc.insert(reference.clone(), Placement::new(tilt, DVec3::ZERO)).unwrap();
    let output = r.doc.insert(reference, Placement::new(tilt, DVec3::ZERO)).unwrap();
    r.doc.finish_loading();
    hinge(&mut r.doc, "H1", r.a, r.b);
    hinge(&mut r.doc, "H2", bearing, output);
    move_under_mates(&mut r.doc, r.b, Placement::IDENTITY);
    r.doc.mate_universal_joint("U", &cylinder(r.b), &cylinder(output), false).unwrap();
    bounded(&mut r.doc, "U");
    let before = r.doc.assembly().clone();
    r.doc.begin_drag(occurrence(bearing)).unwrap();
    let square = Placement::new(DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2), DVec3::ZERO);
    let refused = r.doc.preview_drag(square).unwrap_err();
    assert!(refused.message.contains("shafts at right angles"), "{refused:?}");
    assert_eq!(refused.mates, ["U"]);
    r.doc.commit_drag().unwrap();
    assert_eq!(&before, r.doc.assembly());
    bounded(&mut r.doc, "U");
    std::fs::remove_dir_all(r.dir).unwrap();
}

fn datum_at(path: &soliddraft_assembly::OccurrencePath, plane: &str) -> EndpointSelector {
    EndpointSelector { path: path.clone(), face: FaceSelector::Plane(plane.into()) }
}
fn world(doc: &AssemblyDocument, path: &soliddraft_assembly::OccurrencePath) -> Placement {
    doc.table().world(doc.table().find(path).unwrap())
}

/// Forming a sub-assembly around one end of a joint that couples two parts leaves the joint
/// working: the formed sub-assembly is rigid and turns as the part in it did, by the closed
/// form of the Universal Joint and by the ratio of a Gear.
#[test]
fn a_mechanical_mate_reads_a_part_inside_a_rigid_sub_assembly() {
    let mut r = rig("mechanical-inside", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    let bend = 40f64.to_radians();
    let tilt = DQuat::from_rotation_x(bend);
    let bearing = r.doc.insert(reference.clone(), Placement::new(tilt, DVec3::ZERO)).unwrap();
    let output = r.doc.insert(reference, Placement::new(tilt, DVec3::ZERO)).unwrap();
    r.doc.finish_loading();
    r.doc.mate_lock("L", r.a, bearing, false).unwrap();
    hinge(&mut r.doc, "H1", r.a, r.b);
    hinge(&mut r.doc, "H2", bearing, output);
    move_under_mates(&mut r.doc, r.b, Placement::IDENTITY);
    r.doc.mate_universal_joint("U", &cylinder(r.b), &cylinder(output), false).unwrap();
    r.doc.save(None).unwrap();
    let request = soliddraft_assembly::FormRequest {
        paths: vec![occurrence(output)],
        path: r.dir.join("output.dwasm"),
        origin: occurrence(output),
    };
    let formed = r.doc.form_subassembly(&request).unwrap().migration.component;
    let inside = occurrence(formed).child(soliddraft_assembly::Step::component(output));
    let axis = tilt * DVec3::Z;
    let start = world(&r.doc, &inside).rotation;
    for degrees in [30.0f64, 70.0] {
        let input = degrees.to_radians();
        move_under_mates(&mut r.doc, r.b, Placement::new(DQuat::from_rotation_z(input), DVec3::ZERO));
        let turned = DQuat::from_axis_angle(axis, input.sin().atan2(input.cos() * bend.cos())) * start;
        let found = world(&r.doc, &inside).rotation;
        assert!(found.angle_between(turned) < 1e-7, "{degrees}: {found:?} against {turned:?}");
    }
    r.doc.delete_mate("U").unwrap();
    let start = world(&r.doc, &inside).rotation;
    r.doc.mate_gear("G", ["H1", "H2"], [2.0, 1.0], false, false).unwrap();
    let from = 70f64.to_radians();
    move_under_mates(&mut r.doc, r.b, Placement::new(DQuat::from_rotation_z(from + 0.6), DVec3::ZERO));
    let turned = DQuat::from_axis_angle(axis, -0.3) * start;
    let found = world(&r.doc, &inside).rotation;
    assert!(found.angle_between(turned) < 1e-7, "{found:?} against {turned:?}");

    // A rack measured from the part inside it: 40 mm a turn.
    r.doc.delete_mate("G").unwrap();
    let reference = r.doc.assembly().sources[0].document.clone();
    let rack = r.doc.insert(reference, Placement::IDENTITY).unwrap();
    r.doc.finish_loading();
    for plane in ["Right plane", "Top plane"] {
        r.doc.mate_parallel(plane, &datum(r.a, plane), &datum(rack, plane), Alignment::Aligned, false).unwrap();
    }
    let slides = datum(rack, "Right plane");
    r.doc.mate_rack_and_pinion("R", "H1", &slides, Some(inside), 40.0, true, false).unwrap();
    let quarter = DQuat::from_rotation_z(from + 0.6 + std::f64::consts::FRAC_PI_2);
    move_under_mates(&mut r.doc, r.b, Placement::new(quarter, DVec3::ZERO));
    assert!((r.doc.assembly().component(rack).unwrap().placement.translation.x + 10.0).abs() < 1e-8);
    std::fs::remove_dir_all(&r.dir).unwrap();
}

/// Nothing in the root holds a flexible sub-assembly, whose own Origin mate holds `a`. What the
/// root drives in it turns `b` on `a`, and the sub-assembly stays where it is, bit for bit, by a
/// value and by a drag. A mate that needs it elsewhere moves it that far and no further.
#[test]
fn a_flexible_sub_assembly_stays_put_while_a_part_in_it_can_move() {
    let mut r = rig("frame-stays", Profile::Circle);
    hinge(&mut r.doc, "H", r.a, r.b);
    r.doc.save(None).unwrap();
    let file = r.dir.join("parent.dwasm");
    let mut doc = AssemblyDocument::new_with("Parent", options());
    doc.save(Some(&file)).unwrap();
    let reference = |to: &Path| {
        let identity = identify_file(to).unwrap();
        let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
        reference.set_path(&file, to);
        reference
    };
    let ground = doc.insert(reference(&r.dir.join("part.dwprt")), Placement::IDENTITY).unwrap();
    let home = Placement::translation(DVec3::new(100.0, 50.0, 21.0));
    let sub = doc.insert(reference(&r.file), home).unwrap();
    doc.finish_loading();
    doc.mate_origin("Ground", ground, true, false).unwrap();
    doc.set_flexible(&occurrence(sub), true).unwrap();
    let [a, b] = [r.a, r.b].map(|c| occurrence(sub).child(soliddraft_assembly::Step::component(c)));
    let right = datum(ground, "Right plane");
    let top = datum(ground, "Top plane");
    let turned = |doc: &AssemblyDocument, at: DVec3, degrees: f64| {
        let (a, b) = (world(doc, &a), world(doc, &b));
        assert_eq!(a, Placement::translation(at), "{degrees}: the sub-assembly's frame moved");
        assert!((b.rotation * DVec3::X).distance(DQuat::from_rotation_z(degrees.to_radians()) * DVec3::X) < 1e-8);
        assert!(b.translation.distance(at) < 1e-8, "{degrees}: {b:?}");
    };
    doc.mate_angle("Drive", &right, &datum_at(&b, "Right plane"), &top, 60.0, false).unwrap();
    turned(&doc, home.translation, 60.0);
    for degrees in [90.0, 100.0, 150.0, -120.0] {
        doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(degrees))]).unwrap();
        turned(&doc, home.translation, degrees);
    }
    doc.mate_distance("Height", &top, &datum_at(&a, "Top plane"), "21 mm", Alignment::Aligned, false).unwrap();
    doc.edit_mates(&[
        ("Height".into(), MateEdit::Distance("28 mm".into())),
        ("Drive".into(), MateEdit::Degrees(-30.0)),
    ])
    .unwrap();
    let raised = world(&doc, &a);
    assert!(raised.translation.distance(DVec3::new(100.0, 50.0, 28.0)) < 1e-8, "{raised:?}");
    assert!(raised.rotation.angle_between(DQuat::IDENTITY) < 1e-8, "{raised:?}");
    doc.delete_mate("Drive").unwrap();
    doc.delete_mate("Height").unwrap();

    // A root part locked to `b` carries it round; the frame stays again.
    let link = doc.insert(reference(&r.dir.join("part.dwprt")), Placement::translation(raised.translation)).unwrap();
    doc.finish_loading();
    doc.mate_lock("Link", link, b.clone(), false).unwrap();
    let held = world(&doc, &a);
    let from = doc.assembly().component(link).unwrap().placement;
    move_under_mates(&mut doc, link, Placement::new(DQuat::from_rotation_z(0.8) * from.rotation, from.translation));
    assert_eq!(world(&doc, &a), held);
    let link = doc.assembly().component(link).unwrap().placement;
    assert!(link.rotation.angle_between(DQuat::from_rotation_z(0.8) * from.rotation) < 1e-7, "{link:?}");
    std::fs::remove_dir_all(&r.dir).unwrap();
}

/// A pointer holds one point of a part. The hinge turns it towards the pointer, wherever the
/// rest is solved, as one undo step; what is held whole says that it is.
#[test]
fn a_pulled_part_turns_on_its_hinge_here_and_away_from_the_window() {
    use soliddraft_assembly::{Freedom, Pull};
    let mut r = rig("pull", Profile::Circle);
    hinge(&mut r.doc, "Hinge", r.a, r.b);
    let (path, depth) = (occurrence(r.b), r.doc.undo_depth());
    let grip = DVec3::new(4.0, 0.0, 5.0);
    let start = world(&r.doc, &path);
    let quarter = start.apply(DVec3::new(0.0, 90.0, 5.0));
    let mut ends = Vec::new();
    for beside in [false, true] {
        r.doc.begin_drag(path.clone()).unwrap();
        if beside {
            r.doc.drag_beside();
        }
        for part in [0.3, 0.7, 1.0] {
            r.doc.pull_drag(Pull::point(grip, start.apply(grip).lerp(quarter, part))).unwrap();
            wait_motion(&mut r.doc);
        }
        assert_eq!(r.doc.pulls().freedom, Some(Freedom::Asked));
        assert_eq!(r.doc.undo_depth(), depth, "nothing is kept before the release");
        r.doc.commit_drag().unwrap();
        wait_motion(&mut r.doc);
        assert!(!r.doc.dragging());
        assert_eq!(r.doc.undo_depth(), depth + 1);
        let end = world(&r.doc, &path);
        assert!((end.rotation * DVec3::X).dot(start.rotation * DVec3::Y) > 0.9999, "{end:?}");
        assert!(end.translation.distance(start.translation) < 1e-6, "it stays on its pin");
        bounded(&mut r.doc, "Hinge");
        ends.push(end);
        assert!(r.doc.undo());
        assert_eq!(world(&r.doc, &path), start);
    }
    assert!(ends[0].rotation.dot(ends[1].rotation).abs() > 1.0 - 1e-9, "{ends:?}");
    // Just opened, the parts are read away from the window too, for the first step and the last.
    r.doc.save(None).unwrap();
    let mut opened = AssemblyDocument::open(&r.file, options()).unwrap();
    opened.finish_loading();
    assert!(opened.solve_reads_parts());
    opened.begin_drag(path.clone()).unwrap();
    opened.drag_beside();
    opened.pull_drag(Pull::point(grip, quarter)).unwrap();
    assert_eq!((world(&opened, &path), opened.pulls().freedom), (start, None), "it does not wait for the answer");
    wait_motion(&mut opened);
    opened.commit_drag().unwrap();
    assert_eq!((opened.parts_rebuilt_for_proofs(), opened.solve_reads_parts()), (0, false));
    let end = world(&opened, &path);
    assert!(end.rotation.dot(ends[0].rotation).abs() > 1.0 - 1e-9, "{end:?}");
    r.doc.begin_drag(occurrence(r.a)).unwrap();
    r.doc.pull_drag(Pull::point(DVec3::ZERO, DVec3::X * 30.0)).unwrap();
    assert_eq!(r.doc.pulls().freedom, Some(Freedom::None));
    r.doc.cancel_drag();
    // What can turn but not go up is held only against that.
    r.doc.begin_drag(path.clone()).unwrap();
    r.doc.pull_drag(Pull::turn(DVec3::ZERO, start.rotation, [DVec3::ZERO; 2], [DVec3::X, DVec3::ZERO])).unwrap();
    assert_eq!(r.doc.pulls().freedom, Some(Freedom::Other));
    r.doc.cancel_drag();
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A drag is solved with the parts its mates reach. They end where a solve from the saved file puts
/// them, whatever way the drag took and wherever it was solved, and nothing else moves at all.
#[test]
fn a_drag_solves_the_parts_it_can_move_and_leaves_the_others() {
    use soliddraft_assembly::Pull;
    let mut r = rig("mechanism", Profile::Circle);
    let reference = r.doc.assembly().sources[0].document.clone();
    let [c, d, e] = [0.9, 0.2, 1.3].map(|turn| {
        let at = Placement::new(DQuat::from_rotation_z(turn), DVec3::new(1.0, 2.0, 5.0));
        r.doc.insert(reference.clone(), at).unwrap()
    });
    r.doc.finish_loading();
    for (name, part) in [("H1", r.b), ("H2", c), ("H3", d), ("H4", e)] {
        hinge(&mut r.doc, name, r.a, part);
    }
    r.doc.mate_gear("G", ["H1", "H2"], [2.0, 1.0], false, false).unwrap();
    r.doc.mate_gear("Other", ["H3", "H4"], [1.0, 1.0], false, false).unwrap();
    r.doc.save(None).unwrap();
    let grip = DVec3::new(4.0, 0.0, 5.0);
    let parts = [r.a, r.b, c, d, e].map(occurrence);
    let start: Vec<Placement> = parts.iter().map(|p| world(&r.doc, p)).collect();
    let to = |turn: f64| Pull::point(grip, DQuat::from_rotation_z(turn) * start[1].apply(grip));
    let mut ends = Vec::new();
    for (steps, beside) in [(1, false), (9, false), (9, true)] {
        let mut doc = AssemblyDocument::open(&r.file, options()).unwrap();
        doc.finish_loading();
        doc.begin_drag(parts[1].clone()).unwrap();
        if beside {
            doc.drag_beside();
        }
        for step in 1..=steps {
            doc.pull_drag(to(0.9 * f64::from(step) / f64::from(steps))).unwrap();
            wait_motion(&mut doc);
        }
        doc.commit_drag().unwrap();
        wait_motion(&mut doc);
        assert!(doc.solver().diagnostics.is_empty(), "{:?}", doc.solver());
        ends.push(parts.iter().map(|p| world(&doc, p)).collect::<Vec<_>>());
    }
    for end in &ends {
        let turned = |i: usize| (start[i].rotation.inverse() * end[i].rotation).to_euler(glam::EulerRot::XYZ).2;
        assert!((turned(1) - 0.9).abs() < 1e-6 && (turned(2) + 0.45).abs() < 1e-6, "{} {}", turned(1), turned(2));
        for still in [0, 3, 4] {
            assert_eq!(end[still], start[still], "part {still} is no part of it");
        }
    }
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A drag that was let go is kept, whatever comes before its last step is solved: another drag, an
/// edit, an undo, which takes back the drag alone, or a save.
#[test]
fn a_released_drag_is_never_lost() {
    use soliddraft_assembly::Pull;
    let mut r = rig("released", Profile::Circle);
    hinge(&mut r.doc, "Hinge", r.a, r.b);
    let (path, depth) = (occurrence(r.b), r.doc.undo_depth());
    let start = world(&r.doc, &path);
    let let_go = |doc: &mut AssemblyDocument| {
        doc.begin_drag(path.clone()).unwrap();
        doc.drag_beside();
        for turn in [0.2, 0.9] {
            let turn = [DVec3::Z * turn, DVec3::ZERO];
            doc.pull_drag(Pull::turn(DVec3::ZERO, start.rotation, [DVec3::ZERO; 2], turn)).unwrap();
        }
        doc.commit_drag().unwrap();
        assert!(doc.drag_released() && doc.is_dirty());
    };
    let turned = |at: Placement| at.rotation.angle_between(start.rotation);
    let_go(&mut r.doc);
    r.doc.cancel_drag();
    assert_eq!((r.doc.undo_depth(), r.doc.drag_released()), (depth + 1, false));
    assert!((turned(world(&r.doc, &path)) - 0.9).abs() < 1e-6);
    assert!(r.doc.undo());

    let_go(&mut r.doc);
    assert!(r.doc.undo());
    assert_eq!((r.doc.undo_depth(), world(&r.doc, &path)), (depth, start));

    let_go(&mut r.doc);
    r.doc.begin_drag(path.clone()).unwrap();
    assert!((turned(world(&r.doc, &path)) - 0.9).abs() < 1e-6);
    r.doc.cancel_drag();
    assert_eq!(r.doc.undo_depth(), depth + 1);
    assert!(r.doc.undo());

    let_go(&mut r.doc);
    r.doc.save(None).unwrap();
    assert!(!r.doc.is_dirty());
    let opened = AssemblyDocument::open(&r.file, options()).unwrap();
    assert!((turned(world(&opened, &path)) - 0.9).abs() < 1e-6);
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A turn goes the way it is asked, however wide: between stops past half a turn, all the way round
/// with what is geared to it, and never back from a stop it is held at. Here and away from the
/// window.
#[test]
fn a_wide_turn_goes_the_way_it_is_asked() {
    use soliddraft_assembly::Pull;
    let mut r = rig("wide-turn", Profile::Circle);
    hinge(&mut r.doc, "Hinge", r.a, r.b);
    let path = occurrence(r.b);
    let angle = |doc: &AssemblyDocument| {
        let x = world(doc, &path).rotation * DVec3::X;
        x.y.atan2(x.x).to_degrees()
    };
    let turn = |doc: &mut AssemblyDocument, degrees: f64, beside: bool| {
        let from = world(doc, &path).rotation;
        doc.begin_drag(path.clone()).unwrap();
        if beside {
            doc.drag_beside();
        }
        let by = [DVec3::Z * degrees.to_radians(), DVec3::ZERO];
        doc.pull_drag(Pull::turn(DVec3::ZERO, from, [DVec3::ZERO; 2], by)).unwrap();
        doc.commit_drag().unwrap();
        wait_motion(doc);
    };
    let first = angle(&r.doc);
    turn(&mut r.doc, -140.0 - first, false);
    assert!((angle(&r.doc) + 140.0).abs() < 1e-6, "{}", angle(&r.doc));
    r.doc.edit_mates(&[("Hinge".into(), MateEdit::AngleLimits([-150.0, 150.0]))]).unwrap();
    for beside in [false, true] {
        turn(&mut r.doc, 240.0, beside);
        assert!((angle(&r.doc) - 100.0).abs() < 1e-4, "{}", angle(&r.doc));
        turn(&mut r.doc, 500.0, beside);
        assert!((angle(&r.doc) - 150.0).abs() < 1e-3, "it stays at its stop: {}", angle(&r.doc));
        turn(&mut r.doc, -290.0, beside);
        assert!((angle(&r.doc) + 140.0).abs() < 1e-3, "{}", angle(&r.doc));
    }
    std::fs::remove_dir_all(r.dir).unwrap();
    let mut r = rig("wide-screw", Profile::Circle);
    r.doc.mate_concentric("C", &cylinder(r.a), &cylinder(r.b), Alignment::Aligned, false, false).unwrap();
    r.doc.mate_screw("S", "C", 8.0, false, false).unwrap();
    let begun = world(&r.doc, &path).translation.z;
    for (n, beside) in [(1, false), (2, true)] {
        turn(&mut r.doc, 360.0, beside);
        let risen = world(&r.doc, &path).translation.z - begun;
        assert!((risen - 8.0 * f64::from(n)).abs() < 1e-4, "{n} turns took it up {risen}");
    }
    std::fs::remove_dir_all(r.dir).unwrap();
}
