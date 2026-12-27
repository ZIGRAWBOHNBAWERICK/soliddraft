//! The freeform feature through the application's commands: a cage edit that the cut and
//! round after it follow, names that outlast an added loop, saving, undo and scripts.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, FeatureKind};
use soliddraft_app::script;
use soliddraft_assistant::{Caller, ToolHost};

fn call(doc: &mut Document, name: &str, input: Value) -> Value {
    let mut book = ProposalBook::default();
    let result = CommandTools { doc, book: &mut book, surface: Surface::Mcp, drawing: None }.call(
        name,
        input,
        &Caller::Mcp { client: "form test".into() },
    );
    assert!(!result.is_error, "{name}: {}", result.content);
    serde_json::from_str(&result.content).unwrap()
}

fn volume(doc: &Document) -> f64 {
    doc.kernel().mass_properties(doc.display_body().expect("a solid")).unwrap().volume
}

fn sound(doc: &mut Document) {
    let summary = call(doc, "model_summary", json!({}));
    for feature in summary["features"].as_array().unwrap() {
        assert_eq!(feature["status"], "ok", "{summary}");
    }
}

/// The number of the cage face whose four points all lie at `at` along `axis`.
fn face_at(cage: &Value, axis: usize, at: &str) -> u64 {
    let faces = cage["faces"].as_array().unwrap();
    let flat = |face: &Value| {
        face.as_array().unwrap().iter().all(|p| cage["points"][p.as_u64().unwrap() as usize][axis] == at)
    };
    let index = faces.iter().position(flat).expect("a face there");
    cage["face_ids"][index].as_u64().unwrap()
}

/// The numbers of two cage points that differ only along z.
fn upright_edge(cage: &Value) -> [u64; 2] {
    let points = cage["points"].as_array().unwrap();
    let top = (1..points.len()).find(|&i| points[i][0] == points[0][0] && points[i][1] == points[0][1]).unwrap();
    [cage["point_ids"][0].as_u64().unwrap(), cage["point_ids"][top].as_u64().unwrap()]
}

fn cage(doc: &mut Document) -> Value {
    call(doc, "feature", json!({"name":"Form1"}))["cage"].clone()
}

fn face_names(doc: &mut Document) -> Vec<String> {
    let feature = call(doc, "feature", json!({"name":"Form1"}));
    feature["faces"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_cage_edit_carries_the_cut_and_round_after_it_and_names_outlast_a_loop() {
    let mut doc = Document::new("Form", soliddraft_app::startup::kernel());
    call(&mut doc, "form", json!({"box":{"size":[40,30,20]}}));
    assert!((volume(&doc) - 24_000.0).abs() < 1e-6);
    let square = json!({"shape":"rectangle","center":[0,0,10],"width":10,"height":10});
    call(&mut doc, "sketch", json!({"plane":"top","offset":10,"shapes":[square]}));
    call(&mut doc, "cut", json!({"sketch":"Sketch1","through_all":true,"depth":1,"flip":false}));
    let feature = call(&mut doc, "feature", json!({"name":"Form1"}));
    let upright = |edge: &&Value| {
        edge["length_mm"].as_f64().unwrap() == 20.0 && edge["midpoint"][0] == 20.0 && edge["midpoint"][1] == 15.0
    };
    let edge = feature["edges"].as_array().unwrap().iter().find(upright).expect("the corner edge");
    call(&mut doc, "fillet", json!({"edges":[edge["name"]],"radius":2}));
    let round = |length: f64| (4.0 - std::f64::consts::PI) * length;
    let before = 24_000.0 - 2_000.0 - round(20.0);
    assert!((volume(&doc) - before).abs() < 0.01, "{}", volume(&doc));

    let top = face_at(&cage(&mut doc), 2, "10");
    let raise = json!({"action":"move","faces":[top],"by":[0,0,10]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[raise]}));
    sound(&mut doc);
    let after = 36_000.0 - 2_000.0 - round(30.0);
    assert!((volume(&doc) - after).abs() < 0.01, "{}", volume(&doc));

    let path = std::env::temp_dir().join(format!("form-{}.dwprt", soliddraft_document::DocumentId::new()));
    call(&mut doc, "save", json!({"path":path}));
    let mut opened = Document::new("Reopened", soliddraft_app::startup::kernel());
    call(&mut opened, "open", json!({"path":path}));
    std::fs::remove_file(path).unwrap();
    assert_eq!(opened.model().truth()["format"], soliddraft_model::file::FORM_FORMAT);
    assert_eq!(opened.model().truth(), doc.model().truth());
    sound(&mut opened);
    assert!((volume(&opened) - after).abs() < 0.01);

    call(&mut doc, "undo", json!({}));
    assert!((volume(&doc) - before).abs() < 0.01);

    let names = face_names(&mut doc);
    let cage_before = cage(&mut doc);
    let split = json!({"action":"add_loop","edges":[upright_edge(&cage_before)]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[split]}));
    assert_eq!(cage(&mut doc)["faces"].as_array().unwrap().len(), 10);
    let kept = face_names(&mut doc);
    assert!(names.iter().all(|name| kept.contains(name)), "{names:?} {kept:?}");
}

#[test]
fn a_script_makes_a_ring_and_sets_its_size() {
    // The app is its own script engine, and this process is the test runner.
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut doc = Document::new("Ring", soliddraft_app::startup::kernel());
    let source = "part.form({ ring: { diameter: 80, width: 20, height: 10, around: 12 }, mirror: ['x', 'y'] });\n\
                  part.edit_form({ feature: 'Form1', changes: [{ action: 'resize', size: [null, null, 16] }] });";
    script::run(&mut doc, source, "").unwrap_or_else(|failure| panic!("{failure}"));
    assert!(matches!(doc.features[0].kind, FeatureKind::Form(_)));
    let bounds = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
    // The box round a body is padded by the display's tolerance.
    assert!((bounds.max.z - bounds.min.z - 16.0).abs() < 0.05, "{bounds:?}");

    // A tool whose names came with an older format leaves the part at the freeform one.
    call(&mut doc, "parting_plane", json!({}));
    assert_eq!(doc.model().truth()["format"], soliddraft_model::file::FORM_FORMAT);
    let bytes = doc.model().to_bytes().unwrap();
    soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
}

/// The six planned parts' cages, which the cage lane's tests keep, build, save and reopen.
#[test]
fn the_planned_cages_build_and_reopen() {
    let cages: Value = serde_json::from_str(include_str!("../../soliddraft-form/tests/data/cages.json")).unwrap();
    for (name, shape) in cages.as_object().unwrap() {
        let (points, faces) = (shape["points"].as_array().unwrap(), shape["faces"].as_array().unwrap());
        let numbers = |count: usize| (1..=count).collect::<Vec<_>>();
        let written: Vec<Vec<String>> =
            points.iter().map(|p| p.as_array().unwrap().iter().map(Value::to_string).collect()).collect();
        let cage = json!({"form":1, "points":written, "point_ids":numbers(points.len()), "faces":faces,
            "face_ids":numbers(faces.len()), "next_id":points.len().max(faces.len()) + 1});
        let mut doc = Document::new(name, soliddraft_app::startup::kernel());
        call(&mut doc, "form", json!({"cage":cage}));
        sound(&mut doc);
        assert!(volume(&doc) > 0.0, "{name}");
        let bytes = doc.model().to_bytes().unwrap();
        let opened = soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
        assert!(opened.status(opened.features()[0].id).is_some_and(|s| s.is_ok()), "{name}");
        let body = opened.live_bodies()[0].1;
        let reopened = opened.kernel().mass_properties(body).unwrap().volume;
        assert!((reopened - volume(&doc)).abs() < 1e-6, "{name}");
    }
}
