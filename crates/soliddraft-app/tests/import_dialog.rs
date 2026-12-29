//! The reviewed import's visible buttons run the shared command on real Catallax.

use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use soliddraft_app::{document::Document, import::Preview, state::AppState};

#[path = "support/import_open.rs"]
mod import_open;

const BLOCK: &[u8] = include_bytes!("../../../ci/fixtures/import/block-seam-4um.step");

#[test]
fn certified_preview_cancel_and_accept_keeps_reviewed_bytes() {
    let doc = Document::new("Import test", soliddraft_app::startup::kernel());
    let original_revision = doc.revision();
    let mut state = AppState::new(doc);
    state.import_dialog = Some(Preview::from_bytes(&state.doc, "block-seam-4um.step", BLOCK.to_vec()).unwrap());
    let mut app = Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .build_ui_state(|ui, state| soliddraft_app::import::window(ui.ctx(), state), state);
    app.run_steps(3);
    app.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    app.run_steps(3);
    assert!(app.state().import_dialog.is_none());
    assert_eq!(app.state().doc.revision(), original_revision);
    assert!(app.state().doc.features.is_empty());

    let state = app.state_mut();
    let path = std::env::temp_dir().join(format!("soliddraft-import-ui-binding-{}.step", std::process::id()));
    std::fs::write(&path, BLOCK).unwrap();
    state.import_dialog = Some(Preview::read(&state.doc, &path).unwrap());
    let mut replacement = BLOCK.to_vec();
    replacement.push(b'\n');
    std::fs::write(&path, replacement).unwrap();
    app.run_steps(3);
    app.get_by_role_and_label(egui::accesskit::Role::Button, "Accept").click();
    import_open::settle(&mut app);
    let feature = &app.state().doc.features[0];
    assert_eq!(feature.name, "Import1");
    let soliddraft_app::document::FeatureKind::ImportStep(import) = &feature.kind else { panic!("import feature") };
    assert_eq!(import.source, BLOCK, "the UI commits the bytes it previewed, even after path replacement");
    assert_eq!(feature.status, soliddraft_app::document::FeatureStatus::Ok);
    assert!(app.state().doc.display_body().is_some());
    assert_eq!(
        app.state().doc.kernel().body_accuracy(app.state().doc.display_body().unwrap()).unwrap(),
        soliddraft_kernel_api::BodyAccuracy::Tolerant
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn mcp_refuses_source_substitution_after_preview() {
    use serde_json::{Value, json};
    use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
    use soliddraft_assistant::{Caller, ToolHost};

    fn call(doc: &mut Document, book: &mut ProposalBook, name: &str, input: Value) -> soliddraft_assistant::ToolOutput {
        CommandTools { doc, book, surface: Surface::Mcp, drawing: None }.call(
            name,
            input,
            &Caller::Mcp { client: "review binding test".into() },
        )
    }

    let temporary = std::env::temp_dir().join(format!("soliddraft-import-binding-{}", std::process::id()));
    std::fs::create_dir_all(&temporary).unwrap();
    let path = temporary.join("source.step");
    let mut replacement = BLOCK.to_vec();
    replacement.push(b'\n');
    std::fs::write(&path, BLOCK).unwrap();
    let mut doc = Document::new("Import binding", soliddraft_app::startup::kernel());
    let mut book = ProposalBook::default();
    let before = (doc.revision(), doc.undo_depth());
    let mut token = |doc: &mut Document, book: &mut ProposalBook| {
        let preview = call(doc, book, "preview_import", json!({"path":path}));
        assert!(!preview.is_error, "{}", preview.content);
        serde_json::from_str::<Value>(&preview.content).unwrap()["token"].clone()
    };
    let reviewed = token(&mut doc, &mut book);
    std::fs::write(&path, &replacement).unwrap();
    let answer = call(&mut doc, &mut book, "import_step", json!({"path":path,"preview_token":reviewed}));
    assert!(answer.is_error && answer.content.contains("review"), "{}", answer.content);
    let missing = call(&mut doc, &mut book, "import_step", json!({"path":path}));
    assert!(missing.is_error);
    assert!(doc.features.is_empty(), "a substituted source is not imported");
    assert_eq!((doc.revision(), doc.undo_depth()), before);
    let fresh = token(&mut doc, &mut book);
    let accepted = call(&mut doc, &mut book, "import_step", json!({"path":path,"preview_token":fresh}));
    assert!(!accepted.is_error, "{}", accepted.content);
    let soliddraft_app::document::FeatureKind::ImportStep(import) = &doc.features[0].kind else { panic!("import") };
    assert_eq!(import.source, replacement);
    std::fs::remove_dir_all(temporary).unwrap();
}

/// The real-use pass could not measure, sketch on or round anything of an imported body:
/// its faces were listed as `Body · Face N`, a name no command took, and every edge
/// "cannot be referenced". Imported faces now carry names by their order in the source
/// file. Features that build on them are in `import_features.rs`.
#[test]
fn an_imported_body_has_faces_to_measure_and_sketch_on() {
    use serde_json::{Value, json};
    use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
    use soliddraft_assistant::{Caller, ToolHost};

    fn call(doc: &mut Document, book: &mut ProposalBook, name: &str, input: Value) -> soliddraft_assistant::ToolOutput {
        CommandTools { doc, book, surface: Surface::Mcp, drawing: None }.call(
            name,
            input,
            &Caller::Mcp { client: "imported faces".into() },
        )
    }

    let dir = std::env::temp_dir().join(format!("soliddraft-import-faces-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("block.step");
    std::fs::write(&source, include_bytes!("../../../ci/fixtures/import/block-closed.step")).unwrap();
    let mut doc = Document::new("Imported faces", soliddraft_app::startup::kernel());
    let mut book = ProposalBook::default();
    let preview = call(&mut doc, &mut book, "preview_import", json!({"path":source}));
    let token = serde_json::from_str::<Value>(&preview.content).unwrap()["token"].clone();
    let out = call(&mut doc, &mut book, "import_step", json!({"path":source,"preview_token":token}));
    assert!(!out.is_error, "{}", out.content);

    let feature: Value =
        serde_json::from_str(&call(&mut doc, &mut book, "feature", json!({"name":"Import1"})).content).unwrap();
    let faces: Vec<&str> = feature["faces"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(faces.len(), 6, "{feature}");
    assert!(faces.iter().all(|f| f.starts_with("Import1 · Face ")), "{faces:?}");
    for edge in feature["edges"].as_array().unwrap() {
        for face in edge["faces"].as_array().unwrap() {
            assert!(faces.contains(&face.as_str().unwrap()), "{edge}");
        }
    }
    let top = feature["faces"].as_array().unwrap().iter().find(|f| f["normal"] == json!([0.0, 0.0, 1.0])).unwrap();
    let top = top["name"].as_str().unwrap().to_owned();
    let area = call(&mut doc, &mut book, "measure_entity", json!({"entity":top}));
    assert!(!area.is_error, "{}", area.content);
    assert_eq!(serde_json::from_str::<Value>(&area.content).unwrap()["value"], 1000.0);
    let length = call(&mut doc, &mut book, "measure_entity", json!({"entity":"Import1 · Edge 1"}));
    assert!(!length.is_error, "{}", length.content);

    let circle = json!({"shape":"circle","center":[10,10,10.004],"diameter":4});
    let sketch = call(&mut doc, &mut book, "sketch", json!({"plane":top,"shapes":[circle]}));
    assert!(!sketch.is_error, "{}", sketch.content);

    let saved = dir.join("imported.dwprt");
    soliddraft_app::file::save(&mut doc, &saved).unwrap();
    let mut reopened = soliddraft_app::file::open(&saved, soliddraft_app::startup::kernel(), None).unwrap();
    let sketch: Value =
        serde_json::from_str(&call(&mut reopened, &mut book, "feature", json!({"name":"Sketch1"})).content).unwrap();
    assert_eq!(sketch["status"], "ok", "{sketch}");
    assert_eq!(sketch["plane"], top, "{sketch}");
    std::fs::remove_dir_all(dir).unwrap();
}
