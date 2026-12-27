//! The freeform feature through the application's commands: a cage edit that the cut and
//! round after it follow, names that outlast an added loop, saving, undo and scripts.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Command, Document, FeatureKind};
use soliddraft_app::script;
use soliddraft_app::state::AppState;
use soliddraft_assistant::tools::call_checked;
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_form::{Edit, Num};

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

/// Two numbers of cage points that differ only along `axis`.
fn edge_along(cage: &Value, axis: usize) -> [u64; 2] {
    let points = cage["points"].as_array().unwrap();
    let beside = |i: &usize| (0..3).all(|k| (points[*i][k] == points[0][k]) == (k != axis));
    let other = (1..points.len()).find(beside).expect("an edge along the axis");
    [cage["point_ids"][0].as_u64().unwrap(), cage["point_ids"][other].as_u64().unwrap()]
}

fn statuses(doc: &mut Document) -> Vec<String> {
    let summary = call(doc, "model_summary", json!({}));
    let bad = |f: &&Value| f["status"] != "ok";
    let said = |f: &Value| format!("{}: {}", f["name"].as_str().unwrap(), f["status"].as_str().unwrap());
    summary["features"].as_array().unwrap().iter().filter(bad).map(said).collect()
}

/// A round, a sketch with its cut, a shell's opening and a colour, each made on a box, then
/// loops cut across it in all three directions: each still finds every piece of what it
/// named, so the part keeps its shape.
#[test]
fn what_was_made_on_a_face_outlasts_loops_every_way() {
    let mut lost = Vec::new();
    for made in ["round", "sketch", "opening", "colour"] {
        for axis in 0..3 {
            let mut doc = Document::new("Loops", soliddraft_app::startup::kernel());
            call(&mut doc, "form", json!({"box":{"size":[40,30,20]}}));
            let side = doc
                .faces
                .iter()
                .filter_map(|f| doc.any_face_ref(f.id))
                .find(|r| r.label == "Form1 · Face 2")
                .expect("the side at x = 20");
            match made {
                "round" => {
                    let feature = call(&mut doc, "feature", json!({"name":"Form1"}));
                    let upright = |edge: &&Value| edge["midpoint"][0] == 20.0 && edge["midpoint"][1] == 15.0;
                    let edge = feature["edges"].as_array().unwrap().iter().find(upright).expect("the corner edge");
                    call(&mut doc, "fillet", json!({"edges":[edge["name"]],"radius":2}));
                }
                "sketch" => {
                    let square = json!({"shape":"rectangle","center":[8,6,10],"width":6,"height":4});
                    call(&mut doc, "sketch", json!({"plane":"Form1 · Face 6","shapes":[square]}));
                    call(&mut doc, "cut", json!({"sketch":"Sketch1","through_all":false,"depth":2,"flip":false}));
                }
                "opening" => {
                    call(&mut doc, "shell", json!({"open_faces":["Form1 · Face 5"],"thickness":1}));
                }
                _ => {}
            }
            let before = volume(&doc);
            let across = edge_along(&cage(&mut doc), axis);
            // This loop cuts the rounded edge in two.
            if made == "round" && axis == 2 {
                let_the_loop_cut_the_round(&mut doc, across);
                continue;
            }
            let loop_across = json!({"action":"add_loop","edges":[across],"at":0.25});
            let mut book = ProposalBook::default();
            let edited = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None }.call(
                "edit_form",
                json!({"feature":"Form1","changes":[loop_across]}),
                &Caller::Mcp { client: "form test".into() },
            );
            if edited.is_error {
                lost.push(format!("{made}, loop along {axis}: {}", edited.content));
                continue;
            }
            let wrong = statuses(&mut doc);
            if !wrong.is_empty() {
                lost.push(format!("{made}, loop along {axis}: {wrong:?}"));
                continue;
            }
            if (volume(&doc) - before).abs() > 0.01 {
                lost.push(format!("{made}, loop along {axis}: volume {before} became {}", volume(&doc)));
            }
            // The side is cut by the loops that cross it, and the colour is on both pieces.
            let body = doc.display_body().expect("a solid");
            let pieces = doc.model().resolve_face_pieces(&side, body).map(|faces| faces.len());
            let wanted = if axis == 0 { 1 } else { 2 };
            if made == "colour" && pieces.as_ref().ok() != Some(&wanted) {
                lost.push(format!("{made}, loop along {axis}: {pieces:?} pieces, wanted {wanted}"));
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

/// The loop across the rounded edge. The round's name finds both pieces and asks for no
/// repair. The stand-in's flat faces give the pieces different faces to lie between, which
/// the round cannot be built across, so only the name is checked here.
fn let_the_loop_cut_the_round(doc: &mut Document, across: [u64; 2]) {
    let FeatureKind::Form(form) = &doc.features[0].kind else { panic!("Form1") };
    let edge = across.map(|id| id as u32);
    let looped = form.cage.apply(&Edit::AddLoop { edge, at: Num::parse("0.25").unwrap() }).unwrap();
    let id = doc.features[0].id;
    let kind = FeatureKind::Form(soliddraft_model::FormFeature { cage: looped });
    doc.apply(Command::EditFeature { id, kind }).unwrap();
    let FeatureKind::Fillet(round) = &doc.features[1].kind else { panic!("Fillet1") };
    let body = doc.display_body().expect("the shape");
    let found = doc.model().resolve_picked_edges(&round.edges[0], body).map(|edges| edges.len());
    assert_eq!(found.ok(), Some(2));
    let wrong = statuses(doc);
    assert!(wrong.iter().all(|status| !status.contains("repair")), "{wrong:?}");
}

/// A name of a freeform face outlives the shape, and the file says so.
#[test]
fn a_part_that_still_names_a_deleted_shape_keeps_its_format_and_numbers_stay_used() {
    let mut doc = Document::new("Gone", soliddraft_app::startup::kernel());
    call(&mut doc, "form", json!({"box":{"size":[40,30,20]}}));
    let summary = call(&mut doc, "model_summary", json!({}));
    assert_eq!((&summary["features"][0]["faces"], &summary["features"][0]["cage"]), (&json!(6), &Value::Null));
    let first = cage(&mut doc);
    let split = json!({"action":"add_loop","edges":[edge_along(&first, 0)]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[split]}));
    let used = cage(&mut doc)["next_id"].clone();
    // The first cage takes the looped one's place: its next number does not go back.
    call(&mut doc, "edit_form", json!({"feature":"Form1","cage":first.clone()}));
    assert_eq!(cage(&mut doc)["next_id"], used);
    // Nor is a number given again to something new.
    let mut again = cage(&mut doc);
    again["face_ids"][0] = json!(used.as_u64().unwrap() - 1);
    let mut book = ProposalBook::default();
    let refused = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None }.call(
        "edit_form",
        json!({"feature":"Form1","cage":again}),
        &Caller::Mcp { client: "form test".into() },
    );
    assert!(refused.is_error && refused.content.contains("belonged to something"), "{}", refused.content);

    let feature = call(&mut doc, "feature", json!({"name":"Form1"}));
    call(&mut doc, "fillet", json!({"edges":[feature["edges"][0]["name"]],"radius":2}));
    call(&mut doc, "delete_feature", json!({"feature":"Form1"}));
    assert_eq!(doc.model().truth()["format"], soliddraft_model::file::FORM_FORMAT);
    let bytes = doc.model().to_bytes().unwrap();
    soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
}

/// A shape a script made and pulled is pulled again in the app, and the script says so.
#[test]
fn a_cage_pulled_in_the_app_is_written_into_the_script() {
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let cases = [
        // A shape made and then pulled by the script.
        "part.form({ box: { size: [40, 30, 20] } });\n\
         part.edit_form({ feature: 'Form1', changes: [{ action: 'move', faces: [2], by: [1, 0, 0] }] });\n",
        // A size from a named value.
        "const width = size('width', 40);\npart.form({ box: { size: [width, 30, 20] } });\n",
        // A shape with a cut after it.
        "part.form({ box: { size: [40, 30, 20] } });\n\
         part.sketch({ plane: 'top', offset: 10, shapes: [{ shape: 'circle', center: [0, 0, 10], diameter: 8 }] });\n\
         part.cut({ sketch: 'previous', through_all: true, depth: 1, flip: false });\n",
    ];
    for source in cases {
        let mut state = AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()));
        let run = |state: &mut AppState, source: &str| {
            script::run(&mut state.doc, source, "part.ts").unwrap_or_else(|failure| panic!("{failure}"));
        };
        run(&mut state, source);
        let pull = |state: &mut AppState, by: f64| {
            let change = json!({"action":"move","faces":[6],"by":[0,0,by]});
            let input = json!({"feature":"Form1","changes":[change]});
            let caller = Caller::Mcp { client: "form test".into() };
            let out = call_checked(&mut AppTools { state }, "edit_form", input, &caller);
            assert!(!out.is_error, "{source}: {}", out.content);
        };
        let text = |state: &AppState| state.doc.model().script().expect("a script").source.clone();
        let start = volume(&state.doc);
        pull(&mut state, 5.0);
        let once = volume(&state.doc);
        assert!(once > start + 1000.0, "{source}: {start} to {once}");
        pull(&mut state, 5.0);
        assert!(volume(&state.doc) > once + 1000.0);
        // The second pull rewrites what the first wrote and adds no further line.
        let written = text(&state);
        assert!(written.matches("edit_form").count() <= source.matches("edit_form").count() + 1, "{written}");
        let mut again = AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()));
        run(&mut again, &written);
        assert!((volume(&again.doc) - volume(&state.doc)).abs() < 0.01, "{written}");
    }
}
