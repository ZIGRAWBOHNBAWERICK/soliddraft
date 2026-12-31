//! The freeform feature through the application's commands: a cage edit saved, reopened and
//! undone, names that outlast added loops, the file format, and scripts.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, FeatureKind};
use soliddraft_app::script;
use soliddraft_app::state::AppState;
use soliddraft_assistant::tools::call_checked;
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{AppearanceTarget, Command as Edit, Document as Part, FormFeature};

fn kernel() -> std::sync::Arc<dyn soliddraft_kernel_api::Kernel> {
    soliddraft_app::startup::kernel()
}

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
    doc.kernel().mass_properties(doc.display_body().expect("a solid")).unwrap().volume.without_mark()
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

fn cage(doc: &mut Document) -> Value {
    call(doc, "feature", json!({"name":"Form1"}))["cage"].clone()
}

fn face_names(doc: &mut Document) -> Vec<String> {
    let feature = call(doc, "feature", json!({"name":"Form1"}));
    feature["faces"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_owned()).collect()
}

/// Two numbers of cage points that differ only along `axis`.
fn edge_along(cage: &Value, axis: usize) -> [u64; 2] {
    let points = cage["points"].as_array().unwrap();
    let beside = |i: &usize| (0..3).all(|k| (points[*i][k] == points[0][k]) == (k != axis));
    let other = (1..points.len()).find(beside).expect("an edge along the axis");
    [cage["point_ids"][0].as_u64().unwrap(), cage["point_ids"][other].as_u64().unwrap()]
}

#[test]
fn a_cage_edit_is_saved_reopened_and_undone_and_a_loop_keeps_every_name() {
    let mut doc = Document::new("Form", kernel());
    call(&mut doc, "form", json!({"box":{"size":[40,30,20]}}));
    let before = volume(&doc);
    // The smooth body lies well inside the box round it.
    assert!(before > 7_000.0 && before < 9_000.0, "{before}");

    let top = face_at(&cage(&mut doc), 2, "10");
    let raise = json!({"action":"move","faces":[top],"by":[0,0,10]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[raise]}));
    sound(&mut doc);
    let after = volume(&doc);
    assert!(after > before + 1_000.0, "{before} to {after}");

    let path = std::env::temp_dir().join(format!("form-{}.dwprt", soliddraft_document::DocumentId::new()));
    call(&mut doc, "save", json!({"path":path}));
    let mut opened = Document::new("Reopened", kernel());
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
    let split = json!({"action":"add_loop","edges":[edge_along(&cage_before, 2)]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[split]}));
    assert_eq!(cage(&mut doc)["faces"].as_array().unwrap().len(), 10);
    let kept = face_names(&mut doc);
    assert!(names.iter().all(|name| kept.contains(name)), "{names:?} {kept:?}");
}

/// The face at x = 20 and the edge it shares with the face at y = 15, named before a loop, then
/// loops cut across the shape in all three directions: each name finds every piece.
#[test]
fn a_face_and_an_edge_named_before_a_loop_find_every_piece() {
    for axis in 0..3 {
        let mut doc = Document::new("Loops", kernel());
        call(&mut doc, "form", json!({"box":{"size":[40,30,20]}}));
        let named = |doc: &Document, label: &str| {
            let face = doc.faces.iter().find(|f| doc.any_face_ref(f.id).is_some_and(|r| r.label == label));
            face.unwrap_or_else(|| panic!("no {label}")).id
        };
        let (side, other) = (named(&doc, "Form1 · Face 2"), named(&doc, "Form1 · Face 4"));
        let side_ref = doc.any_face_ref(side).unwrap();
        let body = doc.display_body().unwrap();
        let topology = doc.kernel().topology(body).unwrap();
        let between = topology.edges.iter().find(|e| e.faces.contains(&side) && e.faces.contains(&other));
        let edge_ref = doc.model().edge_ref(between.expect("their edge").id).unwrap();

        let split = json!({"action":"add_loop","edges":[edge_along(&cage(&mut doc), axis)]});
        call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[split]}));
        sound(&mut doc);
        let body = doc.display_body().unwrap();
        // A loop crosses a face unless the face is square to it, and the edge when it runs
        // along the edge's direction, z.
        let faces = doc.model().resolve_picked_faces(&side_ref, body).map(|found| found.len());
        assert_eq!(faces.ok(), Some(if axis == 0 { 1 } else { 2 }), "face, loop along {axis}");
        let edges = doc.model().resolve_picked_edges(&edge_ref, body).map(|found| found.len());
        assert_eq!(edges.ok(), Some(if axis == 2 { 2 } else { 1 }), "edge, loop along {axis}");
    }
}

/// A name of a freeform face outlives the shape, and the file says so.
#[test]
fn a_part_that_still_names_a_deleted_shape_keeps_its_format() {
    let mut part = Part::new("Gone", kernel());
    let cage = soliddraft_form::Cage::box_cage([40, 30, 20].map(soliddraft_form::Num::from), [1, 1, 1]).unwrap();
    let kind = soliddraft_model::FeatureKind::Form(FormFeature { cage });
    let add = Edit::AddFeature { kind, name: None, position: None, via_assistant: false };
    let id = part.execute(add).unwrap().created.unwrap();
    let body = part.live_bodies()[0].1;
    let face = part.kernel().topology(body).unwrap().faces[0].id;
    let paint = Edit::SetAppearance {
        target: AppearanceTarget::Face { face: part.face_ref(face).unwrap() },
        appearance: Some(Appearance::new("red".to_owned(), "red".to_owned(), Srgb::new(200, 0, 0))),
        scope: soliddraft_document::ConfigScope::All,
    };
    part.execute(paint).unwrap();
    part.execute(Edit::DeleteFeature { id }).unwrap();
    assert_eq!(part.truth()["format"], soliddraft_model::file::FORM_FORMAT);
    Part::from_bytes(&part.to_bytes().unwrap(), kernel()).unwrap();
}

#[test]
fn numbers_stay_used_and_the_summary_carries_counts() {
    let mut doc = Document::new("Numbers", kernel());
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
}

/// A shape a script made and pulled is pulled again in the app, and the script says so.
#[test]
fn a_cage_pulled_in_the_app_is_written_into_the_script() {
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let box_cage = soliddraft_form::Cage::box_cage([40, 30, 20].map(soliddraft_form::Num::from), [1, 1, 1]).unwrap();
    let whole = format!("part.form({{ cage: {} }});\n", serde_json::to_string(&box_cage).unwrap());
    let cases = [
        // A shape made and then pulled by the script.
        "part.form({ box: { size: [40, 30, 20] } });\n\
         part.edit_form({ feature: 'Form1', changes: [{ action: 'move', faces: [2], by: [1, 0, 0] }] });\n",
        // A size from a named value.
        "const width = size('width', 40);\npart.form({ box: { size: [width, 30, 20] } });\n",
        // A cage written out whole, its keys quoted as JSON has them.
        &whole,
        // A shape with a step after it.
        "part.form({ box: { size: [40, 30, 20] } });\n\
         part.sketch({ plane: 'top', offset: 30, shapes: [{ shape: 'circle', center: [0, 0, 30], diameter: 8 }] });\n",
    ];
    for source in cases {
        let mut state = AppState::new(Document::new("Part1", kernel()));
        let run = |state: &mut AppState, source: &str| {
            script::run(&mut state.doc, source, "part.ts").unwrap_or_else(|failure| panic!("{failure}"));
        };
        run(&mut state, source);
        let pull = |state: &mut AppState| {
            let change = json!({"action":"move","faces":[6],"by":[0,0,5]});
            let input = json!({"feature":"Form1","changes":[change]});
            let caller = Caller::Mcp { client: "form test".into() };
            let out = call_checked(&mut AppTools { state }, "edit_form", input, &caller);
            assert!(!out.is_error, "{source}: {}", out.content);
        };
        let text = |state: &AppState| state.doc.model().script().expect("a script").source.clone();
        let start = volume(&state.doc);
        pull(&mut state);
        let once = volume(&state.doc);
        assert!(once > start + 500.0, "{source}: {start} to {once}");
        pull(&mut state);
        assert!(volume(&state.doc) > once + 500.0);
        // The second pull rewrites what the first wrote and adds no further line.
        let written = text(&state);
        assert!(written.matches("edit_form").count() <= source.matches("edit_form").count() + 1, "{written}");
        let mut again = AppState::new(Document::new("Part1", kernel()));
        run(&mut again, &written);
        assert!((volume(&again.doc) - volume(&state.doc)).abs() < 0.01, "{written}");
        // A loop grows the lists of the cage, and the script still makes the same shape.
        let split = json!({"action":"add_loop","edges":[edge_along(&cage(&mut state.doc), 0)]});
        let input = json!({"feature":"Form1","changes":[split]});
        let caller = Caller::Mcp { client: "form test".into() };
        let out = call_checked(&mut AppTools { state: &mut state }, "edit_form", input, &caller);
        assert!(!out.is_error, "{source}: {}", out.content);
        let written = text(&state);
        let mut again = AppState::new(Document::new("Part1", kernel()));
        run(&mut again, &written);
        assert!((volume(&again.doc) - volume(&state.doc)).abs() < 0.01, "{written}");
    }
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

fn planned_cage(name: &str) -> Value {
    let cages: Value = serde_json::from_str(include_str!("../../soliddraft-form/tests/data/cages.json")).unwrap();
    let shape = &cages[name];
    let (points, faces) = (shape["points"].as_array().unwrap(), shape["faces"].as_array().unwrap());
    let numbers = |count: usize| (1..=count).collect::<Vec<_>>();
    let written: Vec<Vec<String>> =
        points.iter().map(|p| p.as_array().unwrap().iter().map(Value::to_string).collect()).collect();
    json!({"form":1, "points":written, "point_ids":numbers(points.len()), "faces":faces,
        "face_ids":numbers(faces.len()), "next_id":points.len().max(faces.len()) + 1})
}

/// The planned joint is cut flat and drilled to the planned volumes, and the hole's mouth is
/// rounded. Then its cage is pulled, and every step follows with the names it had.
#[test]
fn a_shape_takes_a_cut_a_hole_and_a_round_and_they_follow_its_cage() {
    let mut doc = Document::new("Joint", kernel());
    call(&mut doc, "form", json!({"cage":planned_cage("joint")}));
    let square = json!({"shape":"rectangle","center":[0,0,8],"width":420,"height":420});
    call(&mut doc, "sketch", json!({"plane":"top","offset":8,"shapes":[square]}));
    let sketch = doc.features.last().unwrap().name.clone();
    call(&mut doc, "cut", json!({"sketch":sketch,"through_all":true,"depth":1,"flip":false}));
    assert!((volume(&doc) / 147_520.47 - 1.0).abs() < 1e-6, "{}", volume(&doc));

    let base = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    let base = base.faces.iter().find(|f| f.normal.is_some_and(|n| n.z < -0.999_999)).expect("the flat base").id;
    let base = doc.any_face_ref(base).unwrap().label;
    call(&mut doc, "hole", json!({"face":base,"points":[[20,20,8]],"diameter":12}));
    assert!((volume(&doc) / 139_792.30 - 1.0).abs() < 1e-6, "{}", volume(&doc));
    let hole = doc.features.last().unwrap().name.clone();
    let made = call(&mut doc, "feature", json!({"name":hole}));
    let at_base = |edge: &&Value| edge["midpoint"][2].as_f64().is_some_and(|z| (z - 8.0).abs() < 1e-3);
    let mouth = made["edges"].as_array().unwrap().iter().find(at_base).unwrap_or_else(|| panic!("no mouth: {made}"));
    call(&mut doc, "fillet", json!({"edges":[mouth["name"]],"radius":2}));
    sound(&mut doc);

    let names = |doc: &Document| {
        let mut names: Vec<_> = doc.faces.iter().map(|face| (face.feature, face.label.clone())).collect();
        // A cut can leave a face in one piece or in two, as the shape goes, under one name.
        names.sort();
        names.dedup();
        names
    };
    let (before, rounded) = (names(&doc), volume(&doc));
    let pull = json!({"action":"move","faces":[1],"by":[0,0,2]});
    call(&mut doc, "edit_form", json!({"feature":"Form1","changes":[pull]}));
    sound(&mut doc);
    assert!((volume(&doc) - rounded).abs() > 10.0, "the shape changed");
    assert_eq!(names(&doc), before);
    call(&mut doc, "undo", json!({}));
    assert!((volume(&doc) - rounded).abs() < 1e-6 && names(&doc) == before);
    let opened = Part::from_bytes(&doc.model().to_bytes().unwrap(), kernel()).unwrap();
    let reopened = opened.kernel().mass_properties(opened.live_bodies()[0].1).unwrap().volume.without_mark();
    assert!((reopened - rounded).abs() < 1e-6);
}

/// The planned parts' cages, which the cage lane's tests keep, build to the planned volumes,
/// which were worked out from the cages by a script of the method, and save and reopen.
#[test]
fn the_planned_cages_build_to_their_volumes_and_reopen() {
    let planned = [("palm stone", 225_057.17), ("grip", 101_007.45), ("pod", 203_157.47), ("joint", 160_259.74)];
    for (name, whole) in planned {
        let mut doc = Document::new(name, kernel());
        call(&mut doc, "form", json!({"cage":planned_cage(name)}));
        sound(&mut doc);
        assert!((volume(&doc) / whole - 1.0).abs() < 1e-6, "{name}: {}", volume(&doc));
        let opened = Part::from_bytes(&doc.model().to_bytes().unwrap(), kernel()).unwrap();
        let body = opened.live_bodies()[0].1;
        let reopened = opened.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((reopened - volume(&doc)).abs() < 1e-6, "{name}");
    }
}

/// Runs one of the six planned parts' scripts from its cage to the end, checks that the part
/// is sound, writes STEP, saves and reopens with the same features, sizes, names and accuracy,
/// and gives its volume.
fn scripted(name: &str, source: &str) -> f64 {
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut doc = Document::new(name, kernel());
    script::run(&mut doc, source, "").unwrap_or_else(|failure| panic!("{name}: {failure}"));
    sound(&mut doc);
    let body = doc.display_body().expect("a solid");
    doc.kernel().export_step(body, &Default::default()).unwrap_or_else(|error| panic!("{name}: {error}"));
    let whole = volume(&doc);
    assert_eq!(doc.body_name(0), soliddraft_app::document::BODY_NAME, "{name}");
    let accuracy = doc.kernel_body_accuracy_words(body);
    let names: Vec<_> = doc.faces.iter().map(|face| (face.feature, face.label.clone())).collect();
    let dir = std::env::temp_dir().join(format!("soliddraft-form-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("part.dwprt");
    soliddraft_app::file::save(&mut doc, &path).unwrap();
    let mut reopened = soliddraft_app::file::open(&path, kernel(), None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    sound(&mut reopened);
    assert_eq!(reopened.model().part_json(), doc.model().part_json(), "{name}: the recipe changed on reopen");
    assert_eq!(reopened.body_name(0), soliddraft_app::document::BODY_NAME, "{name}");
    assert_eq!(reopened.kernel_body_accuracy_words(reopened.display_body().expect("a solid")), accuracy, "{name}");
    assert_eq!(
        reopened.faces.iter().map(|face| (face.feature, face.label.clone())).collect::<Vec<_>>(),
        names,
        "{name}: face names changed on reopen"
    );
    let back = volume(&reopened);
    assert!((back - whole).abs() <= 1e-6 * whole.abs().max(1.0), "{name}: {whole} became {back} on reopen");
    whole
}

/// The planned volumes were worked out from the cages, apart from the rounds, which are
/// OpenCASCADE's and are allowed 1 part in 100,000.
fn close(found: f64, planned: f64) {
    assert!((found / planned - 1.0).abs() < 1e-5, "{found} and not {planned}");
}

#[test]
fn the_planned_palm_stone_is_cut_and_rounded() {
    close(scripted("palm stone", include_str!("scripts/form-palm-stone.ts")), 111_836.6);
}

#[test]
fn the_planned_grip_is_cut_drilled_and_rounded() {
    close(scripted("grip", include_str!("scripts/form-grip.ts")), 89_077.2);
}

#[test]
fn the_planned_pod_is_cut_joined_and_rounded() {
    close(scripted("pod", include_str!("scripts/form-pod.ts")), 247_108.7);
}

#[test]
fn the_planned_joint_is_cut_drilled_and_rounded() {
    close(scripted("joint", include_str!("scripts/form-joint.ts")), 139_727.8);
}

#[test]
fn the_planned_mouse_shell_is_cut_and_hollowed_open_below() {
    let material = scripted("mouse", include_str!("scripts/form-mouse.ts"));
    assert!((material / 21_459.5 - 1.0).abs() < 5e-4, "{material}");
}

/// Hollowed and then rounded at its base: the 714,270.4 mm³ inside the rounded outside are the
/// material and the 648.6 ml the bottle holds.
#[test]
fn the_planned_bottle_is_cut_hollowed_and_rounded() {
    let held = 714_270.4 - scripted("bottle", include_str!("scripts/form-bottle.ts"));
    assert!((held / 648_600.0 - 1.0).abs() < 5e-4, "{held}");
}

/// The box Freeform starts from, as far up as `height`: two faces each way, 60 across.
fn start_cage(doc: &Document, height: i32) -> soliddraft_form::Cage {
    use soliddraft_form::{Cage, Edit, Num, Selection};
    let sixty = Num::from(60);
    let cage = Cage::box_cage([sixty; 3], [2; 3]).unwrap();
    let body = soliddraft_kernel_api::form_bounds(&doc.kernel().form_surface(&cage).unwrap());
    let cage = cage.apply(&Edit::Resize { body, to: [Some(sixty); 3] }).unwrap();
    let select = Selection { faces: cage.face_ids().to_vec(), ..Selection::default() };
    cage.apply(&Edit::Move { select, by: [0, 0, height].map(Num::from) }).unwrap()
}

/// Lowered into a plate, the box the app starts from meets faces the engine cannot tell apart
/// from its own, so it cannot be joined there. It is kept as a body of its own, whether it is
/// new or was joined while it stood clear, unless a later step builds on the joined body.
#[test]
fn a_shape_that_cannot_be_joined_is_kept_as_a_body_of_its_own() {
    let mut doc = Document::new("Plate", kernel());
    let rectangle = json!({"shape":"rectangle","center":[0,0,0],"width":80,"height":50});
    call(&mut doc, "sketch", json!({"plane":"top","shapes":[rectangle]}));
    call(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
    call(&mut doc, "hole", json!({"face":"Boss-Extrude1 · End cap","points":[[0,0,10]],"diameter":12}));
    let plate = 80.0 * 50.0 * 10.0 - std::f64::consts::PI * 36.0 * 10.0;
    let volumes = |doc: &Document| -> Vec<f64> {
        let of = |body| doc.kernel().mass_properties(body).unwrap().volume.without_mark();
        doc.model().live_bodies().iter().map(|&(_, body)| of(body)).collect()
    };
    let alone = {
        let mut alone = Document::new("Alone", kernel());
        let cage = start_cage(&alone, 0);
        call(&mut alone, "form", json!({"cage":cage}));
        volume(&alone)
    };
    let apart = |doc: &Document| {
        let found = volumes(doc);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!((found[0] - plate).abs() < 1e-3 && (found[1] - alone).abs() < 0.1, "{found:?}");
    };

    // New, where it cannot be joined.
    let cage = start_cage(&doc, 0);
    call(&mut doc, "form", json!({"cage":cage}));
    assert!(doc.kept_apart());
    apart(&doc);
    call(&mut doc, "undo", json!({}));

    // Joined while it stands clear, then lowered into the plate.
    let cage = start_cage(&doc, 60);
    let faces = cage.face_ids().to_vec();
    call(&mut doc, "form", json!({"cage":cage}));
    assert!(!doc.kept_apart() && volumes(&doc).len() == 1);
    let lower = json!({"feature":"Form1","changes":[{"action":"move","faces":faces,"by":[0,0,-60]}]});
    call(&mut doc, "edit_form", lower.clone());
    assert!(doc.kept_apart());
    apart(&doc);
    call(&mut doc, "undo", json!({}));

    // With a step on the joined body after it, moving the shape away would change what that
    // step works on: the change is refused and the part stays as it was.
    call(&mut doc, "hole", json!({"face":"Boss-Extrude1 · End cap","points":[[25,0,10]],"diameter":6}));
    let joined = volumes(&doc);
    let mut book = ProposalBook::default();
    let refused = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None }.call(
        "edit_form",
        lower,
        &Caller::Mcp { client: "form test".into() },
    );
    assert!(refused.is_error && refused.content.contains("cannot be joined"), "{}", refused.content);
    assert_eq!(volumes(&doc), joined);
}

/// A freeform part is written as STL, 3MF and OBJ like any other. The triangles of the STL
/// enclose the body's volume, and 3MF takes only a closed mesh.
#[test]
fn a_freeform_part_is_written_as_meshes() {
    use soliddraft_exchange::Format;
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut doc = Document::new("Meshes", kernel());
    script::run(&mut doc, include_str!("scripts/form-palm-stone.ts"), "").unwrap_or_else(|failure| panic!("{failure}"));
    let written = |format| doc.model().export_at(format, None).unwrap_or_else(|error| panic!("{error}")).bytes;
    // A binary STL: 80 bytes of header, a count, then 50 bytes for each triangle, a normal
    // and three corners in 32-bit numbers.
    let stl = written(Format::Stl);
    let number = |bytes: &[u8]| f64::from(f32::from_le_bytes(bytes.try_into().unwrap()));
    let enclosed: f64 = stl[84..]
        .as_chunks::<50>()
        .0
        .iter()
        .map(|triangle| {
            let corner = |k: usize| [0, 1, 2].map(|a| number(&triangle[12 + 12 * k + 4 * a..][..4]));
            let [p, q, r] = [corner(0), corner(1), corner(2)];
            let cross = [q[1] * r[2] - q[2] * r[1], q[2] * r[0] - q[0] * r[2], q[0] * r[1] - q[1] * r[0]];
            (p[0] * cross[0] + p[1] * cross[1] + p[2] * cross[2]) / 6.0
        })
        .sum();
    assert!((enclosed / volume(&doc) - 1.0).abs() < 1e-3, "{enclosed} and {}", volume(&doc));
    assert!(!written(Format::ThreeMf).is_empty() && !written(Format::Obj).is_empty());
}
