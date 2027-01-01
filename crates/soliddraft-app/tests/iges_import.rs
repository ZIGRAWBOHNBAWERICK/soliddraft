//! Corpus IGES files through both frames, the shared review, display and saved part.

#[path = "support/ui.rs"]
mod ribbon;

use egui::Key;
use egui_kittest::kittest::Queryable;
use soliddraft_app::{
    commands,
    document::{Document, FeatureKind, FeatureStatus, PlaneKind, SketchPlane},
    import::{Preview, commit},
    state::AppAction,
};
use soliddraft_kernel_api::ImportFormat;

const BOX: &[u8] = include_bytes!("../../../ci/fixtures/import/occt-box.igs");
const SPHERE: &[u8] = include_bytes!("../../../ci/fixtures/import/occt-sphere.igs");
const STRETCHED: &[u8] = include_bytes!("../../../ci/fixtures/import/stretched-sphere.igs");
const TRIMMED_BOX: &[u8] = include_bytes!("data/occ-trimmed-box.igs");
const TRIMMED_SPHERE: &[u8] = include_bytes!("data/occ-trimmed-sphere.igs");
const TRIMMED_CYLINDER: &[u8] = include_bytes!("data/occ-trimmed-cylinder.igs");
const CONE: &[u8] = include_bytes!("data/sd-occ_faces_cone.igs");
const TUBE: &[u8] = include_bytes!("data/sd-occ_faces_tube.igs");
const RING: &[u8] = include_bytes!("data/sd-occ_faces_ring.igs");
const HALF_BALL: &[u8] = include_bytes!("data/sd-occ_faces_half_ball.igs");
const TWO_BODIES: &[u8] = include_bytes!("data/sd-occ_faces_two_bodies.igs");
const SOLIDS_TWO_BODIES: &[u8] = include_bytes!("data/sd-occ_solids_two_bodies.igs");
const REFUSAL: &str =
    "This IGES file uses a transform that changes lengths or angles. It cannot be imported without changing the shape.";

/// A box written by OpenCASCADE as trimmed parametric faces with type-108 planes opens through
/// Catallax's IGES reader, weighs its 6000 mm³ and opens again from a saved part.
#[test]
fn a_trimmed_plane_iges_box_opens_weighs_and_reopens() {
    let mut doc = Document::new("Trimmed IGES box", soliddraft_app::startup::kernel());
    let preview = Preview::from_source(&doc, "occ-trimmed-box.igs", TRIMMED_BOX.to_vec(), ImportFormat::Iges).unwrap();
    commit(&mut doc, &preview).unwrap();
    let body = doc.display_body().unwrap();
    assert_eq!(doc.kernel().topology(body).unwrap().faces.len(), 6);
    let volume = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
    assert!((volume - 6000.0).abs() < 1e-6, "{volume}");

    let path = std::env::temp_dir().join(format!("sd-trimmed-iges-{}.dwprt", std::process::id()));
    soliddraft_app::file::save(&mut doc, &path).unwrap();
    let reopened = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
    let body = reopened.display_body().unwrap();
    assert_eq!(reopened.kernel().topology(body).unwrap().faces.len(), 6);
    let volume = reopened.kernel().mass_properties(body).unwrap().volume.without_mark();
    assert!((volume - 6000.0).abs() < 1e-6, "{volume}");
    let _ = std::fs::remove_file(&path);
}

/// Loose OpenCASCADE faces of a cone, tube, ring and half ball open with their weights and
/// survive a saved part.
#[test]
fn opencascade_loose_faces_of_cones_tubes_rings_and_half_balls_open_and_reopen() {
    let pi = std::f64::consts::PI;
    for (name, source, volume) in [
        ("cone", CONE, pi * 20.0 * (12.0 * 12.0 + 12.0 * 5.0 + 5.0 * 5.0) / 3.0),
        ("tube", TUBE, pi * (12.0 * 12.0 - 8.0 * 8.0) * 25.0),
        ("ring", RING, 2.0 * pi * pi * 20.0 * 5.0 * 5.0),
        ("half ball", HALF_BALL, 2.0 / 3.0 * pi * 10.0 * 10.0 * 10.0),
    ] {
        let mut doc = Document::new(name, soliddraft_app::startup::kernel());
        let preview = Preview::from_source(&doc, &format!("occ-{name}.igs"), source.to_vec(), ImportFormat::Iges)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        commit(&mut doc, &preview).unwrap_or_else(|error| panic!("{name}: {error}"));
        let body = doc.display_body().unwrap();
        let got = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((got - volume).abs() < 1e-3, "{name}: {got} not {volume}");

        let path = std::env::temp_dir().join(format!("sd-occ-{name}-{}.dwprt", std::process::id()));
        soliddraft_app::file::save(&mut doc, &path).unwrap();
        let reopened = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
        let body = reopened.display_body().unwrap();
        let got = reopened.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((got - volume).abs() < 1e-3, "{name} reopened: {got} not {volume}");
        let _ = std::fs::remove_file(&path);
    }
}

/// An IGES file holding two bodies, written as loose faces or as solid entities, opens both.
#[test]
fn two_bodies_in_one_iges_file_open_as_two_bodies() {
    let pi = std::f64::consts::PI;
    for (name, source) in [("loose faces two bodies", TWO_BODIES), ("solids two bodies", SOLIDS_TWO_BODIES)] {
        let mut doc = Document::new(name, soliddraft_app::startup::kernel());
        let preview = Preview::from_source(&doc, "two-bodies.igs", source.to_vec(), ImportFormat::Iges)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        commit(&mut doc, &preview).unwrap_or_else(|error| panic!("{name}: {error}"));
        let bodies = doc.model().live_bodies();
        assert_eq!(bodies.len(), 2, "{name}");
        let mut volumes: Vec<f64> = bodies
            .into_iter()
            .map(|(_, body)| doc.kernel().mass_properties(body).unwrap().volume.without_mark())
            .collect();
        volumes.sort_by(f64::total_cmp);
        let expected = [pi * 4.0 * 4.0 * 12.0, 20.0 * 10.0 * 5.0];
        for (got, expected) in volumes.into_iter().zip(expected) {
            assert!((got - expected).abs() < 1e-3, "{name}: {got} not {expected}");
        }
    }
}

/// A sphere written as a surface of revolution and a cylinder whose trim turns nearly a full
/// circle open with their volumes and survive a saved part; the cylinder uses the small repair
/// route for written trim constraints.
#[test]
fn a_trimmed_sphere_and_cylinder_open_weigh_and_reopen() {
    for (name, source, volume) in [
        ("sphere", TRIMMED_SPHERE, 4.0 / 3.0 * std::f64::consts::PI * 1000.0),
        ("cylinder", TRIMMED_CYLINDER, std::f64::consts::PI * 12.0 * 12.0 * 25.0),
    ] {
        let mut doc = Document::new(name, soliddraft_app::startup::kernel());
        let preview =
            Preview::from_source(&doc, &format!("occ-trimmed-{name}.igs"), source.to_vec(), ImportFormat::Iges)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
        commit(&mut doc, &preview).unwrap_or_else(|error| panic!("{name}: {error}"));
        let body = doc.display_body().unwrap();
        let got = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((got - volume).abs() < 1e-3, "{name}: {got} not {volume}");
        if name == "cylinder" {
            let feature = doc.features.iter().find(|f| matches!(f.kind, FeatureKind::ImportStep(_))).unwrap();
            let record =
                doc.model().import_record(soliddraft_model::FeatureId(feature.id as u32)).expect("the import record");
            assert!(record.was_repaired(), "the repair route is recorded");
            assert!(record.largest_repair_mm().is_some(), "the largest repair has a size");
            let note = soliddraft_app::import::report::repair_sentence(record).expect("a repair note");
            assert!(note.contains("largest repair was about"), "{note}");
        }

        let path = std::env::temp_dir().join(format!("sd-trimmed-{name}-{}.dwprt", std::process::id()));
        soliddraft_app::file::save(&mut doc, &path).unwrap();
        let reopened = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
        let body = reopened.display_body().unwrap();
        let got = reopened.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((got - volume).abs() < 1e-3, "{name} reopened: {got} not {volume}");
        let _ = std::fs::remove_file(&path);
    }
}

/// The transform of the sphere is a turn with its sines and cosines rounded, and is read as the turn.
#[test]
fn a_rounded_turn_opens_as_the_turn() {
    let mut doc = Document::new("Sphere", soliddraft_app::startup::kernel());
    let preview = Preview::from_source(&doc, "sphere.igs", SPHERE.to_vec(), ImportFormat::Iges).unwrap();
    commit(&mut doc, &preview).unwrap();
    let volume = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
    assert!((volume - 32.0 / 3.0 * std::f64::consts::PI).abs() < 1e-6, "{volume}");
}

#[test]
fn corpus_iges_review_cancel_accept_reopen_and_refusal_in_edit_suite() {
    let case = ribbon::case("iges-import");
    // The extension deliberately disagrees. Reopening must use the saved format.
    let source = case.path("box.step");
    let refused = case.path("stretched.igs");
    std::fs::write(&source, BOX).unwrap();
    std::fs::write(&refused, STRETCHED).unwrap();
    {
        let layout = "edit_suite";
        let mut app = ribbon::app(Document::new("IGES import", soliddraft_app::startup::kernel()));

        app.run_steps(3);
        case.run(&mut app, |app| {
            let command = commands::get("import_iges").unwrap();
            assert!(matches!(command.action_now(&app.state().state), Some(AppAction::ImportIges(None))));
            app.get_by_label("File").click();
            app.run_steps(3);
            app.get_by_label("Import IGES…");
            app.key_press(Key::Escape);
            app.run_steps(3);

            app.state_mut().state.push(AppAction::ImportIges(Some(source.clone())));
            app.run_steps(4);
            app.get_by_label("Adds 1 body to this part. The original file stays unchanged.");
            assert!(app.state().state.doc.features.is_empty());
            app.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
            app.run_steps(3);
            assert!(app.state().state.import_dialog.is_none());
            assert!(app.state().state.doc.features.is_empty());

            app.state_mut().state.push(AppAction::ImportIges(Some(source.clone())));
            app.run_steps(4);
            app.get_by_role_and_label(egui::accesskit::Role::Button, "Accept").click();
            app.run_steps(8);
            ribbon::render_steps::settle_display(app);
            let doc = &app.state().state.doc;
            assert_eq!(doc.features[0].status, FeatureStatus::Ok);
            let FeatureKind::ImportStep(import) = &doc.features[0].kind else { panic!("import feature") };
            assert_eq!(import.format, ImportFormat::Iges);
            assert_eq!(import.source, BOX);
            assert!(doc.meshes.values().any(|mesh| mesh.triangle_count() > 0));
            let body = doc.display_body().unwrap();
            assert_eq!(doc.kernel().topology(body).unwrap().faces.len(), 6);
            assert!((doc.kernel().mass_properties(body).unwrap().volume.without_mark() - 30.0).abs() < 1e-9);
            case.frame(app, &format!("{layout:?}-accepted"));

            let saved = case.path("imported.dwprt");
            app.state_mut().state.push(AppAction::SaveAs(Some(saved.clone())));
            app.run_steps(4);
            app.state_mut().state.push(AppAction::Open(Some(saved)));
            app.run_steps(8);
            ribbon::render_steps::settle_display(app);
            let doc = &app.state().state.doc;
            assert_eq!(doc.features[0].status, FeatureStatus::Ok);
            let FeatureKind::ImportStep(import) = &doc.features[0].kind else { panic!("import feature") };
            assert_eq!(import.format, ImportFormat::Iges);
            assert_eq!(import.source, BOX);
            assert_eq!(import.sha256, soliddraft_model::sha256_hex(BOX));
            let revision = doc.revision();
            let undo = doc.undo_label().map(str::to_owned);
            app.state_mut().state.push(AppAction::ImportIges(Some(refused.clone())));
            app.run_steps(4);
            assert_eq!(app.state().state.note.as_ref().unwrap().text, REFUSAL);
            assert!(app.state().state.import_dialog.is_none());
            assert_eq!(app.state().state.doc.revision(), revision);
            assert_eq!(app.state().state.doc.undo_label().map(str::to_owned), undo);
            assert_eq!(app.state().state.doc.features.len(), 1);
            case.frame(app, &format!("{layout:?}-refused"));

            app.state_mut()
                .state
                .push(AppAction::StartSketchOn(SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 }));
            app.run_steps(4);
            assert!(app.state().state.in_sketch());
            assert!(!(command.shown)(&app.state().state));
            assert!(
                commands::search_here("iges", &app.state().state.commands, commands::Context::of(&app.state().state))
                    .iter()
                    .all(|found| found.command.id != "import_iges")
            );
            assert!(command.action_now(&app.state().state).is_none());
            app.get_by_label("File").click();
            app.run_steps(3);
            assert!(app.query_all_by_label("Import IGES…").next().is_none());
        });
    }
}
