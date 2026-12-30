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
const REFUSAL: &str =
    "This IGES file uses a transform that changes lengths or angles. It cannot be imported without changing the shape.";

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
