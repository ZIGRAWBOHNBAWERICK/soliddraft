//! A part and its script in step: C3 the stepped shaft, C4 the motor plate, and other parts
//! and edits of the same kinds that neither the cases nor the method were written around.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, ExtrudeParams, FeatureKind, FilletParams, PlaneKind, SketchPlane};
use soliddraft_app::script::{self, sync};
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_model::sketch::{P2, Sketch};

const SHAFT: &str = include_str!("scripts/c3-shaft.ts");
const FLANGE: &str = include_str!("scripts/c1-flange.ts");
const BLOCK: &str = include_str!("scripts/c2-block.ts");

fn state() -> AppState {
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()))
}

fn ran(state: &mut AppState, source: &str) -> Value {
    script::run(&mut state.doc, source, "part.ts").unwrap_or_else(|failure| panic!("{failure}")).0
}

fn tried(state: &mut AppState, name: &str, input: Value) -> Result<Value, String> {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    tried(state, name, input).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn text(state: &AppState) -> String {
    state.doc.model().script().expect("the part keeps its script").source.clone()
}

/// Volume and mass, measured on a copy without its script so that nothing is written.
fn volume(state: &AppState) -> f64 {
    let kernel = state.doc.kernel();
    let bodies = state.doc.model().live_bodies();
    let sum: f64 = bodies.iter().map(|(_, body)| kernel.mass_properties(*body).unwrap().volume).sum();
    (sum * 100.0).round() / 100.0
}

/// The part's script makes the part from nothing.
fn check(state: &AppState) {
    let mut again = self::state();
    ran(&mut again, &text(state));
    assert_eq!(volume(&again), volume(state), "{}", text(state));
    let names = |state: &AppState| state.doc.features.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&again), names(state));
}

fn feature(state: &AppState, name: &str) -> u64 {
    state.doc.features.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).id
}

#[test]
fn c3_a_diameter_changed_in_the_app_changes_in_the_script() {
    let mut state = state();
    let report = ran(&mut state, SHAFT);
    assert_eq!(report["volume_mm3"], json!(47_850.32), "{report}");
    let mass = report["mass_g"].as_f64().unwrap();
    assert!((mass - 47_850.324 * 0.00785).abs() < 0.01, "{mass}");
    assert_eq!(text(&state), SHAFT);

    let ids: Vec<u64> = state.doc.features.iter().map(|f| f.id).collect();
    tool(&mut state, "edit_dimension", json!({ "sketch": "Sketch2", "dimension": 1, "value": 22 }));
    assert_eq!(text(&state), SHAFT.replace("diameter: 20 /*", "diameter: 22 /*"));
    assert_eq!(volume(&state), 50_403.5);
    // What refers to the features from outside, such as an assembly's mates, still does.
    assert_eq!(state.doc.features.iter().map(|f| f.id).collect::<Vec<_>>(), ids);

    // One undo takes both back.
    state.doc.undo().unwrap();
    assert_eq!((text(&state).as_str(), volume(&state)), (SHAFT, 47_850.32));
    state.doc.redo().unwrap();
    assert_eq!(volume(&state), 50_403.5);
    check(&state);

    // The script saved with the part goes on where it was.
    let folder = std::env::temp_dir().join(format!("soliddraft-script-sync-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("shaft.dwprt");
    tool(&mut state, "save", json!({ "path": file }));
    let mut opened = self::state();
    tool(&mut opened, "open", json!({ "path": file }));
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(text(&opened), text(&state));
    tool(&mut opened, "edit_extrude", json!({ "feature": "Shoulder", "depth": 50, "flip": false }));
    assert_eq!(text(&opened), text(&state));
    tool(&mut opened, "edit_cut", json!({ "feature": "Groove", "through_all": false, "depth": 1.6, "flip": true }));
    assert_eq!(text(&opened), text(&state).replace("depth: 1.3", "depth: 1.6"));
}

#[test]
fn c3_a_changed_script_rebuilds_the_part_and_a_bad_one_does_not() {
    let mut state = state();
    ran(&mut state, SHAFT);
    let names = |state: &AppState| state.doc.features.iter().map(|f| (f.id, f.name.clone())).collect::<Vec<_>>();
    let before = names(&state);
    ran(&mut state, &SHAFT.replace("diameter: 20", "diameter: 22"));
    assert_eq!((volume(&state), names(&state)), (50_403.5, before));
    let kept = text(&state);
    let failure = script::run(&mut state.doc, &SHAFT.replace("depth: 40", "depth: -40"), "").unwrap_err();
    assert_eq!(failure.line, Some(16), "{failure}");
    assert_eq!((text(&state), volume(&state)), (kept, 50_403.5));
}

/// The plate as the app's own forms and sketcher make it.
fn plate() -> AppState {
    let mut state = state();
    let doc = &mut state.doc;
    let drawn = |doc: &mut Document, plane: SketchPlane, draw: &dyn Fn(&mut Sketch)| {
        let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
        let mut sketch = Sketch::new();
        draw(&mut sketch);
        doc.apply(Command::EditSketch { id, sketch }).unwrap();
        id
    };
    let top = |doc: &Document| {
        let face = doc.faces.iter().find(|f| f.label == "End cap").unwrap().id;
        doc.face_ref(face).unwrap()
    };
    let base = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let outline = drawn(doc, base, &|s| drop(s.rectangle(P2::ZERO, 120.0, 80.0).unwrap()));
    let params = ExtrudeParams { sketch: Some(outline), depth: 10.0, ..Default::default() };
    let plate = doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
    doc.apply(Command::Rename { id: plate, name: "Plate".into() }).unwrap();
    doc.apply(Command::SetValue { name: "thickness".into(), expression: "10".into() }).unwrap();
    let depth = soliddraft_model::values::Input::Depth { feature: soliddraft_model::FeatureId(plate as u32) };
    doc.apply(Command::Drive { input: depth, expression: "thickness".into() }).unwrap();
    let face = SketchPlane::Face { face: top(doc) };
    let pocket = drawn(doc, face, &|s| drop(s.rectangle(P2::ZERO, 60.0, 40.0).unwrap()));
    let mut cut = soliddraft_app::document::CutParams::new(pocket);
    (cut.through_all, cut.depth) = (false, 6.0);
    let cut = doc.apply(Command::AddCut { params: cut }).unwrap().unwrap();
    let of = soliddraft_model::query::EdgeQuery {
        feature: Some(soliddraft_model::FeatureId(cut as u32)),
        along: Some(soliddraft_model::query::Side::Top),
        ..Default::default()
    };
    let edges = doc.model().find_edges(&of).into_iter().map(|edge| doc.edge_ref(edge).unwrap()).collect();
    let params = FilletParams { edges, radius: 5.0, style: Default::default() };
    doc.apply(Command::AddFillet { params }).unwrap();
    let points = [(-50.0, -30.0), (50.0, -30.0), (-50.0, 30.0), (50.0, 30.0)];
    // The hole form keeps the positions in a sketch of their own.
    let mut positions = Sketch::new();
    for (u, v) in points {
        positions.add(soliddraft_model::sketch::EntityKind::Point { p: P2::new(u, v) }, false);
    }
    let mut hole = soliddraft_app::document::HoleParams { face: Some(top(doc)), diameter: 6.6, ..Default::default() };
    hole.position_sketch = Some(positions.clone());
    hole.ensure_wizard();
    let hole = hole.to_model().unwrap();
    doc.apply(Command::AddHoleWithSketch { sketch: positions, hole }).unwrap();
    state
}

#[test]
fn c4_a_plate_drawn_by_hand_becomes_a_script_with_the_same_steps_and_sizes() {
    let mut state = plate();
    assert_eq!(volume(&state), 80_360.28);
    let steps = |state: &AppState| -> Vec<(u64, String, String)> {
        let step = |f: &soliddraft_app::document::Feature| (f.id, f.name.clone(), f.kind.noun().to_owned());
        state.doc.features.iter().map(step).collect()
    };
    let (before, depth) = (steps(&state), state.doc.undo_depth());
    let script = tool(&mut state, "save_as_script", json!({}))["script"].as_str().unwrap().to_owned();
    assert_eq!((steps(&state), volume(&state), text(&state)), (before.clone(), 80_360.28, script.clone()));
    assert_eq!(state.doc.undo_depth(), depth + 1);
    assert!(script.contains("size(\"thickness\", 10);"), "{script}");
    // The picked edges and no others, whatever comes to the pocket later.
    let corner = "part.edge({ between: [\"Cut-Extrude1 · Side of line 1\", \"Cut-Extrude1 · Side of line 2\"] })";
    assert!(script.contains(corner), "{script}");
    check(&state);

    // 12 thick: by the script, and by the app's own value.
    let mut other = plate();
    script::save_as_script(&mut other.doc).unwrap();
    ran(&mut other, &script.replace("\"thickness\", 10", "\"thickness\", 12"));
    assert_eq!((volume(&other), steps(&other)), (99_286.59, before));
    tool(&mut state, "set_value", json!({ "name": "thickness", "expression": "12" }));
    assert_eq!((volume(&state), text(&state)), (99_286.59, script.replace("\"thickness\", 10", "\"thickness\", 12")));
    check(&state);

    // Undo goes back through the save to the part without a script.
    state.doc.undo().unwrap();
    state.doc.undo().unwrap();
    assert!(state.doc.model().script().is_none());
    assert_eq!(volume(&state), 80_360.28);
}

/// The browser check opens this file. `SOLIDDRAFT_WRITE_PLATE` writes it again.
#[test]
fn c4_the_browser_check_opens_the_same_plate() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scripts/c4-plate-by-hand.dwprt");
    let mut made = plate();
    if std::env::var_os("SOLIDDRAFT_WRITE_PLATE").is_some() {
        std::fs::write(file, made.doc.model().to_bytes().unwrap()).unwrap();
    }
    let mut opened = state();
    tool(&mut opened, "open", json!({ "path": file }));
    assert!(opened.doc.model().script().is_none());
    assert_eq!(script::save_as_script(&mut opened.doc), script::save_as_script(&mut made.doc));
}

#[test]
fn an_edit_changes_what_the_script_works_out_from_the_same_size() {
    let mut state = state();
    ran(&mut state, BLOCK);
    // The block's height is a size, and the bore's place is worked out from it.
    tool(&mut state, "edit_extrude", json!({ "feature": "Block", "depth": 50, "flip": false }));
    assert_eq!(text(&state), BLOCK.replace("\"height\", 40", "\"height\", 50"));
    assert_eq!(volume(&state), 263_015.61);
    assert_eq!(state.doc.undo_depth(), 2);
    check(&state);
}

#[test]
fn an_edit_the_script_cannot_say_is_refused_and_changes_neither() {
    let mut state = state();
    ran(&mut state, FLANGE);
    let before = (text(&state), volume(&state), state.doc.undo_depth());
    let holes = state.doc.features.last().unwrap().name.clone();
    // The holes' places come from a loop.
    let id = feature(&state, &holes);
    let Some(FeatureKind::Hole(mut hole)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!("holes") };
    hole.points[0].u += 1.0;
    state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Hole(hole) }).unwrap();
    let why = sync::follow_now(&mut state.doc).unwrap_err();
    assert!(why.contains("worked out in the script") && why.contains("Change line"), "{why}");
    assert_eq!((text(&state), volume(&state), state.doc.undo_depth()), before);

    // A step the script repeats.
    let posts = "part.start_over();
for (const x of [0, 30]) {
  part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [x, 0, 0], diameter: 10 }] });
  part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });
}
";
    ran(&mut state, posts);
    let why = tried(&mut state, "edit_extrude", json!({ "feature": "Boss-Extrude2", "depth": 25, "flip": false }));
    let why = why.unwrap_err();
    assert!(why.contains("a step the script repeats") && why.contains("line 4"), "{why}");
    assert_eq!(text(&state), posts);

    // A feature moved in the tree: the script sets the order.
    let posts = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [30, 0], diameter: 10 }] });
";
    ran(&mut state, posts);
    let id = feature(&state, "Sketch2");
    state.doc.apply(Command::Reorder { id, index: 0 }).unwrap();
    let why = sync::follow_now(&mut state.doc).unwrap_err();
    assert!(why.contains("order of the features"), "{why}");
    assert_eq!(text(&state), posts);
    check(&state);
}

/// Numbers written in other ways than the feature keeps them, in commands with no special
/// treatment: a slot's length is its two centres, a sketch tool takes a radius, a later line
/// sets a size again.
#[test]
fn the_number_behind_an_edit_is_found_however_it_is_written() {
    let mut state = state();
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [10, 0, 0], width: 100, height: 100 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.slot({ plane: part.face({ feature: 'Boss-Extrude1', side: 'top' }), start: [-20, 0], end: [20, 0], width: 12, depth: 5 });
part.sketch_geometry({ plane: 'top', operations: [
  { tool: 'add', kind: { type: 'circle', center: { u: 100, v: 0 }, radius: 8 }, construction: false },
] });
part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });
part.edit_extrude({ feature: 'Boss-Extrude1', depth: 30, flip: false });
";
    ran(&mut state, source);
    // The later line sets the depth, so that one changes.
    tool(&mut state, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 35, "flip": false }));
    let mut wanted = source.replace("depth: 30", "depth: 35");
    assert_eq!(text(&state), wanted);
    // One side of a square.
    tool(&mut state, "edit_dimension", json!({ "sketch": "Sketch1", "dimension": 2, "value": 90 }));
    wanted = wanted.replace("height: 100", "height: 90");
    assert_eq!(text(&state), wanted);
    // A slot, which has no form of its own in the write-back.
    let slot = feature(&state, "Slot1");
    let Some(FeatureKind::Slot(mut kind)) = state.doc.feature(slot).map(|f| f.kind.clone()) else { panic!("slot") };
    (kind.width, kind.end.u) = (14.0, 26.0);
    state.doc.apply(Command::EditFeature { id: slot, kind: FeatureKind::Slot(kind) }).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    wanted = wanted.replace("end: [20, 0], width: 12", "end: [26, 0], width: 14");
    assert_eq!(text(&state), wanted);
    // A circle drawn by its radius.
    let sketch = feature(&state, "Sketch2");
    let Some(FeatureKind::Sketch(kind)) = state.doc.feature(sketch).map(|f| f.kind.clone()) else { panic!("sketch") };
    let mut drawn = kind.sketch.clone();
    for entity in &mut drawn.entities {
        if let soliddraft_model::sketch::EntityKind::Circle { radius, .. } = &mut entity.kind {
            *radius = 9.5;
        }
    }
    state.doc.apply(Command::EditSketch { id: sketch, sketch: drawn }).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    wanted = wanted.replace("radius: 8", "radius: 9.5");
    assert_eq!(text(&state), wanted);
    check(&state);
}

#[test]
fn features_added_renamed_and_removed_in_the_app_are_lines_of_the_script() {
    let mut state = state();
    ran(&mut state, SHAFT);
    let edge = tool(&mut state, "feature", json!({ "name": "Shoulder" }))["edges"][0]["name"].clone();
    tool(&mut state, "chamfer", json!({ "edges": [edge], "distance": 1 }));
    assert!(text(&state).starts_with(SHAFT.trim_end()), "{}", text(&state));
    assert!(text(&state).contains("part.chamfer("), "{}", text(&state));
    check(&state);
    let with = text(&state);
    tool(&mut state, "edit_chamfer", json!({ "feature": "Chamfer1", "distance": 1.5 }));
    assert_eq!(text(&state), with.replace("distance: 1,", "distance: 1.5,"));

    let id = feature(&state, "Groove");
    state.doc.apply(Command::Rename { id, name: "Ring groove".into() }).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    assert!(text(&state).contains("name: \"Ring groove\""), "{}", text(&state));
    check(&state);

    tool(&mut state, "suppress", json!({ "feature": "Ring groove", "suppressed": true }));
    check(&state);
    tool(&mut state, "suppress", json!({ "feature": "Ring groove", "suppressed": false }));
    check(&state);

    tool(&mut state, "delete_feature", json!({ "feature": "Chamfer1" }));
    assert!(!text(&state).contains("part.chamfer("), "{}", text(&state));
    check(&state);

    // A feature put in between, at the rollback bar.
    let bar = state.doc.features.iter().position(|f| f.name == "Sketch3").unwrap();
    state.doc.apply(Command::Rollback(Some(bar))).unwrap();
    let edge = tool(&mut state, "feature", json!({ "name": "Journal" }))["edges"][0]["name"].clone();
    tool(&mut state, "fillet", json!({ "edges": [edge], "radius": 0.5 }));
    state.doc.apply(Command::Rollback(None)).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    let source = text(&state);
    assert!(source.find("part.fillet(").unwrap() < source.find("offset: 80").unwrap(), "{source}");
    assert!(source.contains("// The groove, 30 from the shoulder.") && source.contains("/* bearing seat */"));
    check(&state);
}

#[test]
fn a_part_file_with_a_script_is_newer_and_older_files_still_open() {
    let mut state = state();
    ran(&mut state, SHAFT);
    let part = state.doc.model().part_json();
    assert!(part.contains("\"format\": \"soliddraft-part/15\""));
    let open = |text: &str| soliddraft_model::Document::from_part_json(text, soliddraft_app::startup::kernel());
    assert!(open(&part.replace("soliddraft-part/15", "soliddraft-part/13")).is_err());
    assert!(open(&part.replace("soliddraft-part/15", "soliddraft-part/16")).is_err());
    let shape = state.doc.model().geometry_hash();
    state.script.panel.open = true;
    state.doc.apply(Command::Rename { id: feature(&state, "Groove"), name: "Groove 2".into() }).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    // Dropping the script leaves the features and the older format.
    let mut plain = plate();
    assert!(!plain.doc.model().part_json().contains("script"));
    script::save_as_script(&mut plain.doc).unwrap();
    assert!(plain.doc.model().part_json().contains("soliddraft-part/15"));
    assert_eq!(state.doc.model().geometry_hash(), shape);
}

/// The window's own way: nothing waits, and the frames bring the two in step.
#[test]
fn the_window_keeps_the_two_in_step_while_it_runs() {
    let mut state = state();
    ran(&mut state, SHAFT);
    settle(&mut state);
    let edit = |state: &mut AppState, name: &str, depth: f64| {
        let id = feature(state, name);
        let Some(FeatureKind::Extrude(mut params)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
        params.depth = depth;
        state.doc.apply_interactive(Command::EditExtrude { id, params }).unwrap();
    };
    // Two edits, the second before the script has answered for the first.
    edit(&mut state, "Journal", 45.0);
    while !script::poll(&mut state) {
        state.doc.poll_proof();
    }
    edit(&mut state, "Shoulder", 48.0);
    settle(&mut state);
    let wanted = SHAFT.replace("depth: 40", "depth: 45").replace("depth: 50", "depth: 48");
    assert_eq!(text(&state), wanted);
    check(&state);

    // A script asked for while the app checks an edit waits for the check.
    edit(&mut state, "Shoulder", 49.0);
    while !script::poll(&mut state) {
        state.doc.poll_proof();
    }
    script::start(&mut state, "ask.ts", "print(part.measure_part().bodies.length);");
    settle(&mut state);
    assert_eq!(state.script.last.as_ref().unwrap()["printed"], json!(["1"]), "{:?}", state.script.last);
    let wanted = wanted.replace("depth: 48", "depth: 49");
    assert_eq!(text(&state), wanted);

    // The panel: a changed text rebuilds the part, a bad one says its line.
    state.script.panel.open = true;
    state.script.panel.discard(&wanted);
    state.script.panel.draft = SHAFT.to_owned();
    script::panel::run(&mut state);
    settle(&mut state);
    assert_eq!((text(&state).as_str(), volume(&state)), (SHAFT, 47_850.32));
    state.script.panel.draft = SHAFT.replace("depth: 1.3", "depth: 0");
    script::panel::run(&mut state);
    settle(&mut state);
    assert!(state.script.panel.edited());
    assert_eq!(state.script.last.as_ref().unwrap()["line"], json!(28));
    assert_eq!((text(&state).as_str(), volume(&state)), (SHAFT, 47_850.32));
}

/// Runs frames until the part and its script are in step, built, and nothing runs. Answers the
/// longest one.
fn settle(state: &mut AppState) -> std::time::Duration {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(240);
    let mut longest = std::time::Duration::ZERO;
    loop {
        let began = std::time::Instant::now();
        let runs = script::poll(state);
        longest = longest.max(began.elapsed());
        if !runs && state.doc.model().in_step() && !state.doc.proof_pending() {
            return longest;
        }
        assert!(std::time::Instant::now() < until, "still not in step");
        state.doc.poll_proof();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Runs frames until the last edit is being written into the script.
fn until_job(state: &mut AppState) {
    while !script::poll(state) {
        state.doc.poll_proof();
    }
}

fn depth(state: &AppState, name: &str) -> f64 {
    match state.doc.feature(feature(state, name)).map(|f| f.kind.clone()) {
        Some(FeatureKind::Extrude(params)) => params.depth,
        other => panic!("{name}: {other:?}"),
    }
}

fn set_depth(state: &mut AppState, name: &str, depth: f64) {
    let id = feature(state, name);
    let Some(FeatureKind::Extrude(mut params)) = state.doc.feature(id).map(|f| f.kind.clone()) else {
        panic!("{name}")
    };
    params.depth = depth;
    state.doc.apply_interactive(Command::EditExtrude { id, params }).unwrap();
}

fn ids(state: &AppState) -> Vec<(u64, String)> {
    state.doc.features.iter().map(|f| (f.id, f.name.clone())).collect()
}

fn failed(state: &AppState) -> Option<String> {
    Some(state.script.last.as_ref()?["failed"].as_str()?.to_owned())
}

/// The part as its file has it, opened again.
fn reopened(state: &AppState) -> AppState {
    let bytes = state.doc.model().to_bytes().unwrap();
    let model = soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
    let mut opened = self::state();
    opened.doc = Document::from_model(model);
    opened
}

fn edges_of(state: &AppState, name: &str) -> Vec<soliddraft_model::EdgeRef> {
    let feature = Some(soliddraft_model::FeatureId(feature(state, name) as u32));
    let of = soliddraft_model::query::EdgeQuery { feature, ..Default::default() };
    state.doc.model().find_edges(&of).into_iter().filter_map(|edge| state.doc.edge_ref(edge)).collect()
}

const POSTS: &str = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [30, 0, 0], diameter: 12 }] });
part.extrude({ sketch: 'previous', depth: 25, flip: false, merge: false });
";

/// A size a formula drove keeps its number when the formula goes.
#[test]
fn a_size_let_go_by_its_formula_stays_as_it_is() {
    for cell in [Some("12"), None] {
        let mut state = plate();
        script::save_as_script(&mut state.doc).unwrap();
        tool(&mut state, "set_value", json!({ "name": "thickness", "expression": "12" }));
        let command = Command::SetValueCell {
            configuration: "Default".into(),
            name: "Plate.Depth".into(),
            expression: cell.map(str::to_owned),
        };
        state.doc.apply(command).unwrap();
        assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
        assert_eq!((depth(&state, "Plate"), volume(&state)), (12.0, 99_286.59));
        assert!(text(&state).contains("depth: 12") && !text(&state).contains("part.drive"), "{}", text(&state));
        check(&state);
        // The value drives nothing now.
        tool(&mut state, "set_value", json!({ "name": "thickness", "expression": "15" }));
        assert_eq!(depth(&state, "Plate"), 12.0);
    }
}

/// A part saved before its last edits are in its script opens with them, and they follow.
#[test]
fn a_part_saved_while_an_edit_is_written_opens_with_the_edit() {
    let mut state = state();
    ran(&mut state, SHAFT);
    set_depth(&mut state, "Journal", 45.0);
    until_job(&mut state);
    set_depth(&mut state, "Shoulder", 48.0);
    let mut opened = reopened(&state);
    assert_eq!((depth(&opened, "Shoulder"), depth(&opened, "Journal")), (48.0, 45.0));
    assert!(!opened.doc.model().in_step() && text(&opened) == SHAFT);
    settle(&mut opened);
    let wanted = SHAFT.replace("depth: 40", "depth: 45").replace("depth: 50", "depth: 48");
    assert_eq!((text(&opened), failed(&opened)), (wanted.clone(), None));
    tool(&mut opened, "edit_cut", json!({ "feature": "Groove", "through_all": false, "depth": 1.6, "flip": true }));
    assert_eq!(text(&opened), wanted.replace("depth: 1.3", "depth: 1.6"));
    assert_eq!(depth(&opened, "Shoulder"), 48.0);
    check(&opened);
    // In step, the file holds the part once.
    let json = opened.doc.model().part_json();
    assert_eq!(
        json.matches("\"Groove\"").count(),
        reopened(&opened).doc.model().part_json().matches("\"Groove\"").count()
    );
    assert!(!json.contains("described"));

    // One that no script says is taken back after the part is opened, and the app says so.
    let mut state = self::state();
    ran(
        &mut state,
        "part.start_over();\nfor (const x of [0, 30]) {\n  part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [x, 0], diameter: 10 }] });\n  part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });\n}\n",
    );
    set_depth(&mut state, "Boss-Extrude1", 25.0);
    let mut opened = reopened(&state);
    settle(&mut opened);
    assert!(failed(&opened).unwrap().contains("a step the script repeats"));
    assert_eq!(depth(&opened, "Boss-Extrude1"), 20.0);
}

#[test]
fn an_edit_right_after_a_redo_is_written_like_any_other() {
    let mut state = state();
    ran(&mut state, SHAFT);
    let params =
        FilletParams { edges: edges_of(&state, "Shoulder")[..1].to_vec(), radius: 1.0, style: Default::default() };
    state.doc.apply_interactive(Command::AddFillet { params }).unwrap();
    settle(&mut state);
    let with = text(&state);
    state.doc.undo().unwrap();
    settle(&mut state);
    assert_eq!(text(&state), SHAFT);
    state.doc.redo().unwrap();
    let id = feature(&state, "Fillet1");
    let Some(FeatureKind::Fillet(mut params)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
    params.radius = 1.5;
    state.doc.apply_interactive(Command::EditFillet { id, params }).unwrap();
    settle(&mut state);
    assert_eq!((text(&state), failed(&state)), (with.replace("radius: 1,", "radius: 1.5,"), None));
    check(&state);
}

/// What a script does not describe stays as it is, whenever it was set, and goes on with its
/// body when a changed script numbers the bodies otherwise.
#[test]
fn colours_and_display_states_stay() {
    use soliddraft_materials::{Appearance, Srgb};
    use soliddraft_model::AppearanceTarget;
    let red = || Some(Appearance::new("review-red", "ReviewRed", Srgb::new(196, 48, 40)));
    let mut state = state();
    ran(&mut state, BLOCK);
    set_depth(&mut state, "Block", 50.0);
    until_job(&mut state);
    state.doc.set_appearance(AppearanceTarget::Body { body: 0 }, red()).unwrap();
    settle(&mut state);
    let shown = |state: &AppState| {
        state.doc.model().materials().appearances.iter().map(|a| a.target.clone()).collect::<Vec<_>>()
    };
    assert_eq!((volume(&state), shown(&state)), (263_015.61, vec![AppearanceTarget::Body { body: 0 }]));
    // Between two edits it holds up neither.
    set_depth(&mut state, "Block", 45.0);
    until_job(&mut state);
    state.doc.set_appearance(AppearanceTarget::Part, red()).unwrap();
    set_depth(&mut state, "Block", 50.0);
    settle(&mut state);
    assert_eq!((volume(&state), shown(&state).len()), (263_015.61, 2));
    for _ in 0..3 {
        state.doc.undo().unwrap();
    }
    assert_eq!((volume(&state), shown(&state).len()), (263_015.61, 1));
    // It is a step of its own.
    state.doc.undo().unwrap();
    assert_eq!((volume(&state), shown(&state)), (263_015.61, vec![]));

    ran(&mut state, POSTS);
    state.doc.set_appearance(AppearanceTarget::Body { body: 1 }, red()).unwrap();
    let more = POSTS.replace("part.start_over();", "part.start_over();\npart.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [90, 0], width: 5, height: 5 }] });\npart.extrude({ sketch: 'previous', depth: 5, flip: false });");
    ran(&mut state, &more);
    assert_eq!(shown(&state), vec![AppearanceTarget::Body { body: 2 }]);
}

#[test]
fn picked_edges_come_and_go_one_by_one() {
    // A fillet lets go of one of four edges.
    let mut state = plate();
    let script = script::save_as_script(&mut state.doc).unwrap();
    let id = feature(&state, "Fillet1");
    let picks = |state: &AppState| {
        let Some(FeatureKind::Fillet(params)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
        params
    };
    let mut params = picks(&state);
    assert_eq!(params.edges.len(), 4);
    let gone = params.edges.remove(1);
    state.doc.apply(Command::EditFillet { id, params }).unwrap();
    let edited = volume(&state);
    assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
    assert_eq!((volume(&state), picks(&state).edges.len()), (edited, 3));
    let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    let (was, now) = (lines(&script), lines(&text(&state)));
    let left: Vec<_> = was.iter().filter(|line| !now.contains(line)).collect();
    assert!(left.len() == 1 && left[0].contains("part.edge(") && now.len() + 1 == was.len(), "{now:#?}");
    check(&state);
    // And takes it again.
    let mut params = picks(&state);
    params.edges.push(gone);
    state.doc.apply(Command::EditFillet { id, params }).unwrap();
    assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
    assert_eq!((volume(&state), text(&state).matches("part.edge(").count()), (80_360.28, 4));
    check(&state);

    // One the script names goes from the list, and the list stays as it is written.
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0], width: 40, height: 30 }] });
part.extrude({ sketch: 'previous', depth: 10, flip: false });
const rim = part.edges({ feature: 'Boss-Extrude1', along: 'z' });
part.fillet({ edges: [rim[0], rim[1]], radius: 2 }); // rims
";
    let mut state = self::state();
    ran(&mut state, source);
    let id = feature(&state, "Fillet1");
    let Some(FeatureKind::Fillet(mut params)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
    params.edges.remove(0);
    state.doc.apply(Command::EditFillet { id, params }).unwrap();
    assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
    assert_eq!(text(&state), source.replace("rim[0], ", ""));

    // A question for all of them becomes the ones that are picked.
    let mut state = self::state();
    ran(&mut state, BLOCK);
    let id = feature(&state, "Fillet1");
    let Some(FeatureKind::Fillet(mut params)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
    params.edges.truncate(2);
    state.doc.apply(Command::EditFillet { id, params }).unwrap();
    assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
    assert!(
        text(&state).contains("part.edge({ between: [") && text(&state).contains("radius: 6 });"),
        "{}",
        text(&state)
    );
    check(&state);
}

#[test]
fn comments_and_what_stands_beside_a_change_stay() {
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 60, height: 40 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.hole({
  face: part.face({ feature: 'Boss-Extrude1', side: 'top' }),
  points: [
    [0, 0], // left hole
    [9, 0, 20], /* in the part's own coordinates */
  ],
  diameter: 6.6, // clearance for M6
  depth: 5,
});
";
    let edited = |change: &dyn Fn(&mut soliddraft_model::HoleFeature)| {
        let mut state = state();
        ran(&mut state, source);
        let id = feature(&state, "Hole1");
        let Some(FeatureKind::Hole(mut hole)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!("hole") };
        change(&mut hole);
        state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Hole(hole) }).unwrap();
        assert_eq!(sync::follow_now(&mut state.doc), Ok(None));
        check(&state);
        text(&state)
    };
    let through = edited(&|hole| hole.depth = soliddraft_kernel_api::HoleDepth::Through);
    assert_eq!(through, source.replace("  depth: 5,\n", ""));
    let more = edited(&|hole| hole.points.push(P2::new(18.0, 0.0)));
    assert_eq!(more, source.replace("coordinates */\n", "coordinates */\n    [18, 0],\n"));
    let moved = edited(&|hole| hole.points[1].v = 3.0);
    assert_eq!(moved, source.replace("[9, 0, 20]", "[9, 3, 20]"));
    let fewer = edited(&|hole| {
        hole.points.remove(0);
        hole.points[0].u = 10.0;
    });
    assert_eq!(fewer, source.replace("[0, 0], //", "//").replace("[9, 0, 20]", "[10, 0, 20]"));
}

/// Mates, colours and drawings name a feature by its id, which stays with the feature.
#[test]
fn features_keep_their_ids_when_the_script_changes() {
    let mut state = state();
    ran(&mut state, SHAFT);
    let before = ids(&state);
    let own = |state: &AppState| -> Vec<(u64, String)> {
        ids(state).into_iter().filter(|(_, name)| !name.starts_with("Sketch") && !name.starts_with("Boss")).collect()
    };
    let named = own(&state);
    let post = "part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [100, 0, 0], diameter: 5 }] });
part.extrude({ sketch: 'previous', depth: 5, flip: false, merge: false });
";
    ran(&mut state, &SHAFT.replace("// The shoulder", &format!("{post}// The shoulder")));
    assert_eq!(own(&state), named);
    // The sketch a feature is made from goes with it, whatever its number is now.
    let sketches: Vec<u64> =
        ids(&state).iter().filter(|(_, name)| name.starts_with("Sketch")).map(|(id, _)| *id).collect();
    assert_eq!(sketches[1..], [before[0].0, before[2].0, before[4].0]);
    assert!(sketches[0] > before[5].0);
    ran(&mut state, SHAFT);
    assert_eq!(ids(&state), before);
    // A size, a new name and another order at once.
    let changed = SHAFT.replace("diameter: 20", "diameter: 22").replace("\"Groove\"", "\"Ring\"");
    ran(&mut state, &changed);
    let same = |(id, name): &(u64, String)| (*id, name.replace("Groove", "Ring"));
    assert_eq!(ids(&state), before.iter().map(same).collect::<Vec<_>>());

    // Features nobody named are known by what they are.
    ran(&mut state, POSTS);
    let before = ids(&state);
    let changed =
        POSTS.replace("part.start_over();\n", &format!("part.start_over();\n{post}")).replace("depth: 25", "depth: 26");
    ran(&mut state, &changed);
    let after: Vec<u64> = ids(&state).iter().map(|(id, _)| *id).collect();
    assert_eq!(after[2..], before.iter().map(|(id, _)| *id).collect::<Vec<_>>());
}

#[test]
fn each_edit_is_a_step_of_its_own() {
    let mut state = state();
    ran(&mut state, SHAFT);
    set_depth(&mut state, "Journal", 45.0);
    until_job(&mut state);
    set_depth(&mut state, "Shoulder", 48.0);
    let id = feature(&state, "Groove");
    state.doc.apply(Command::Rename { id, name: "Ring".into() }).unwrap();
    settle(&mut state);
    let sizes = |state: &AppState| (depth(state, "Shoulder"), depth(state, "Journal"), ids(state)[5].1.clone());
    for wanted in [(48.0, 45.0, "Ring"), (48.0, 45.0, "Groove"), (50.0, 45.0, "Groove"), (50.0, 40.0, "Groove")] {
        assert_eq!(sizes(&state), (wanted.0, wanted.1, wanted.2.to_owned()));
        settle(&mut state);
        check(&state);
        state.doc.undo().unwrap();
    }
    assert!(ids(&state).is_empty());

    // An edit no script says takes no other with it, before or after it.
    let source = "part.start_over();
for (const x of [0, 30]) {
  part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [x, 0, 0], diameter: 10 }] });
  part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });
}
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [60, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 21, flip: false, merge: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [90, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 22, flip: false, merge: false });
";
    let mut state = self::state();
    ran(&mut state, source);
    let steps = state.doc.undo_depth();
    set_depth(&mut state, "Boss-Extrude3", 30.0);
    until_job(&mut state);
    set_depth(&mut state, "Boss-Extrude3", 35.0);
    set_depth(&mut state, "Boss-Extrude1", 25.0);
    set_depth(&mut state, "Boss-Extrude4", 40.0);
    settle(&mut state);
    assert_eq!(text(&state), source.replace("depth: 21", "depth: 35").replace("depth: 22", "depth: 40"));
    assert_eq!((depth(&state, "Boss-Extrude1"), state.doc.undo_depth()), (20.0, steps + 3));
    let why = failed(&state).unwrap();
    assert!(why.contains("Boss-Extrude1") && why.contains("line 4") && !why.contains("Boss-Extrude3"), "{why}");
    check(&state);
}

/// A later edit is kept as the change it is, on top of what the script made of the first.
#[test]
fn a_later_edit_keeps_what_followed_from_an_earlier_one() {
    let source = "part.start_over();
const wide = size('wide', 40);
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0], width: wide, height: 30 }] });
part.extrude({ sketch: 'previous', depth: 10, flip: false });
part.sketch({ plane: 'top', offset: 10, shapes: [{ shape: 'circle', center: [wide / 4, 0], diameter: 8 }] });
part.extrude({ sketch: 'previous', depth: 5, flip: false });
";
    let source = source.replacen(
        "part.start_over();\nconst wide = size('wide', 40);",
        "const wide = size('wide', 40);\npart.start_over();",
        1,
    );
    let mut state = state();
    ran(&mut state, &source);
    state.doc.apply(Command::SetValue { name: "wide".into(), expression: "60".into() }).unwrap();
    until_job(&mut state);
    // The app still shows the circle at 10. Its size changes, and nothing else of it.
    let id = feature(&state, "Sketch2");
    let Some(FeatureKind::Sketch(kind)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
    let mut drawn = kind.sketch.clone();
    let size = drawn.constraints.iter().find(|c| c.is_dimension()).unwrap().id;
    drawn.constraint_mut(size).unwrap().set_value(9.0);
    state.doc.apply(Command::EditSketch { id, sketch: drawn }).unwrap();
    settle(&mut state);
    assert_eq!(
        (text(&state), failed(&state)),
        (source.replace("40", "60").replace("diameter: 8", "diameter: 9"), None)
    );
    check(&state);
}

#[test]
fn a_deleted_feature_takes_nothing_else_along() {
    // The body of an `if` or a loop: what comes next does not take its place.
    for start in ["if (withPost)", "for (const x of [1])", "while (n++ < 1)"] {
        let source = format!(
            "part.start_over();
const withPost = true;
let n = 0;
part.sketch({{ plane: 'top', shapes: [{{ shape: 'circle', center: [0, 0, 0], diameter: 30 }}] }});
part.extrude({{ sketch: 'previous', depth: 20, flip: false }});
part.sketch({{ plane: 'top', shapes: [{{ shape: 'circle', center: [60, 0, 0], diameter: 10 }}] }});
{start}
  part.extrude({{ sketch: 'previous', depth: 10, flip: false, merge: false }});
part.set_material({{ material: 'Steel', density_kg_m3: 7850 }});
"
        );
        let mut state = state();
        ran(&mut state, &source);
        tool(&mut state, "delete_feature", json!({ "feature": "Boss-Extrude2" }));
        assert!(text(&state).contains(&format!("{start}\n  {{}}\npart.set_material(")), "{}", text(&state));
        assert_eq!(state.doc.model().materials().material.len(), 1);
        check(&state);
    }

    // One in the middle goes with its lines, and the others keep their names and ids.
    let mut state = state();
    ran(&mut state, SHAFT);
    let before = ids(&state);
    tool(&mut state, "delete_feature", json!({ "feature": "Journal" }));
    let left = ids(&state);
    assert!(left.iter().all(|own| before.contains(own)) && left.len() < before.len(), "{left:?}");
    assert!(!text(&state).contains("\"Journal\"") && text(&state).contains("// The journal"), "{}", text(&state));
    check(&state);
    assert_eq!(ids(&reopened(&state)), left);

    // The first of two that nobody named: the second is still the second.
    ran(&mut state, POSTS);
    tool(&mut state, "delete_feature", json!({ "feature": "Boss-Extrude1" }));
    assert!(ids(&state).iter().all(|(_, name)| name != "Boss-Extrude1"));
    assert_eq!(depth(&state, "Boss-Extrude2"), 25.0);
    check(&state);
    set_depth(&mut state, "Boss-Extrude2", 27.0);
    settle(&mut state);
    assert!(text(&state).contains("depth: 27"), "{}", text(&state));
    check(&state);
}

#[test]
fn a_moved_point_of_many_does_not_hold_the_window() {
    let many = |count: usize| {
        let points: Vec<String> =
            (0..count).map(|i| format!("[{}, -50, {}]", -90 + 18 * (i as i64 % 10), 10 + 20 * (i / 10))).collect();
        format!(
            "part.start_over();
part.sketch({{ plane: 'top', shapes: [{{ shape: 'rectangle', center: [0, 0, 0], width: 200, height: 100 }}] }});
part.extrude({{ sketch: 'previous', depth: 100, flip: false }});
part.hole({{ face: part.face({{ feature: 'Boss-Extrude1', side: 'front' }}), points: [{}], diameter: 5, depth: 5 }});
",
            points.join(", ")
        )
    };
    let mut state = state();
    let source = many(40);
    let began = std::time::Instant::now();
    ran(&mut state, &source);
    let run = began.elapsed();
    let id = feature(&state, "Hole1");
    let edit = |state: &mut AppState, by: f64| {
        let Some(FeatureKind::Hole(mut hole)) = state.doc.feature(id).map(|f| f.kind.clone()) else { panic!("hole") };
        hole.points[0].v += by;
        state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Hole(hole) }).unwrap();
        while state.doc.proof_pending() {
            state.doc.poll_proof();
        }
    };
    edit(&mut state, 1.0);
    let began = std::time::Instant::now();
    let longest = settle(&mut state);
    let whole = began.elapsed();
    println!("40 holes: the script runs in {run:?}, the edit follows in {whole:?}, the longest frame is {longest:?}");
    assert_eq!((text(&state), failed(&state)), (source.replace("[-90, -50, 10]", "[-90, -50, 11]"), None));
    // Not much more than the run that checks the text.
    assert!(whole < run * 3 && longest * 4 < run, "{whole:?} {longest:?} {run:?}");

    // Cancelled, the change goes back and the app says so.
    let before = (text(&state), volume(&state), state.doc.undo_depth());
    edit(&mut state, 1.0);
    until_job(&mut state);
    script::cancel(&mut state);
    settle(&mut state);
    assert!(failed(&state).unwrap().contains("cancelled"), "{:?}", failed(&state));
    assert_eq!((text(&state), volume(&state), state.doc.undo_depth()), before);
}

/// A line put above others knows a feature by the name it has there.
#[test]
fn a_feature_goes_in_above_the_line_that_renames_its_base() {
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0, 0], diameter: 30 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.sketch({ plane: 'top', offset: 20, shapes: [{ shape: 'circle', center: [0, 0, 20], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 25, flip: false });
";
    let mut state = state();
    ran(&mut state, source);
    let id = feature(&state, "Boss-Extrude1");
    state.doc.apply(Command::Rename { id, name: "Base".into() }).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    let bar = state.doc.features.iter().position(|f| f.name == "Sketch2").unwrap();
    state.doc.apply(Command::Rollback(Some(bar))).unwrap();
    let edge = tool(&mut state, "feature", json!({ "name": "Base" }))["edges"][0]["name"].clone();
    tool(&mut state, "fillet", json!({ "edges": [edge], "radius": 0.5 }));
    state.doc.apply(Command::Rollback(None)).unwrap();
    sync::follow_now(&mut state.doc).unwrap();
    assert!(text(&state).contains("Boss-Extrude1 · "), "{}", text(&state));
    check(&state);
    // So does a change to a line above it.
    tool(&mut state, "edit_fillet", json!({ "feature": "Fillet1", "radius": 0.75 }));
    assert!(text(&state).contains("radius: 0.75"), "{}", text(&state));
    check(&state);
}

#[test]
fn a_feature_on_the_first_of_two_bodies_is_written() {
    let mut state = state();
    let doc = &mut state.doc;
    for x in [0.0, 60.0] {
        let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
        let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
        let mut sketch = Sketch::new();
        sketch.rectangle(P2::new(x, 0.0), 20.0, 20.0).unwrap();
        doc.apply(Command::EditSketch { id, sketch }).unwrap();
        let params = ExtrudeParams { sketch: Some(id), depth: 10.0, merge: x == 0.0, ..Default::default() };
        doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    }
    let edges = edges_of(&state, "Boss-Extrude1")[..1].to_vec();
    state.doc.active_body = 0;
    let params = FilletParams { edges, radius: 1.0, style: Default::default() };
    state.doc.apply(Command::AddFillet { params }).unwrap();
    let bodies = |state: &AppState| state.doc.model().features().iter().map(|f| f.body).collect::<Vec<_>>();
    assert_eq!(bodies(&state), [0, 0, 0, 1, 0]);
    let made = volume(&state);
    script::save_as_script(&mut state.doc).unwrap();
    assert_eq!((bodies(&state), volume(&state)), (vec![0, 0, 0, 1, 0], made));
    check(&state);
}

#[test]
fn a_typed_script_stays_with_its_part() {
    let mut state = state();
    ran(&mut state, SHAFT);
    // Text typed while Run works is still there after it.
    let wider = SHAFT.replace("diameter: 20", "diameter: 22");
    state.script.panel.draft.clone_from(&wider);
    script::panel::run(&mut state);
    let typed = wider.replace("depth: 40", "depth: 41");
    state.script.panel.draft.clone_from(&typed);
    settle(&mut state);
    assert_eq!((text(&state), &state.script.panel.draft), (wider.clone(), &typed));
    assert!(state.script.panel.edited());

    // A text without a command is not a part, and stays.
    state.script.panel.draft = "// part.start_over();\n".into();
    script::panel::run(&mut state);
    settle(&mut state);
    assert!(failed(&state).unwrap().contains("makes nothing"));
    assert_eq!((state.script.panel.draft.as_str(), text(&state)), ("// part.start_over();\n", wider.clone()));

    // Another part shows its own text, and the typed one comes back with its part.
    state.script.panel.draft.clone_from(&typed);
    let mut other = self::state().doc;
    script::run(&mut other, POSTS, "").unwrap();
    let shaft = std::mem::replace(&mut state.doc, other);
    script::panel::run(&mut state);
    settle(&mut state);
    assert_eq!((text(&state).as_str(), state.script.panel.draft.as_str()), (POSTS, POSTS));
    state.doc = shaft;
    script::panel::run(&mut state);
    settle(&mut state);
    assert_eq!(text(&state), typed);
}

/// What else a script works out from an edited size changes too, and the user is told.
#[test]
fn what_follows_from_an_edit_is_told() {
    let source = "part.start_over();
const h = 20;
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: h, flip: false, merge: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [30, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: h, flip: false, merge: false });
";
    let mut state = state();
    ran(&mut state, source);
    let answer = tool(&mut state, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 30, "flip": false }));
    assert!(answer["script_note"].as_str().unwrap().contains("Boss-Extrude2"), "{answer}");
    assert_eq!((depth(&state, "Boss-Extrude2"), text(&state)), (30.0, source.replace("h = 20", "h = 30")));
    // Two features that share a number can't be made different here.
    set_depth(&mut state, "Boss-Extrude2", 35.0);
    settle(&mut state);
    assert!(state.note.as_ref().unwrap().text.contains("Boss-Extrude1"));
    // A count makes more features.
    ran(
        &mut state,
        "const n = size('n', 2);\npart.start_over();\nfor (let i = 0; i < n; i++) {\n  part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [i * 30, 0], diameter: 10 }] });\n  part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });\n}\n",
    );
    let answer = tool(&mut state, "set_value", json!({ "name": "n", "expression": "3" }));
    assert!(answer["script_note"].as_str().unwrap().contains("Boss-Extrude3"), "{answer}");
    assert_eq!(state.doc.features.len(), 6);
    check(&state);
}

/// The browser's way: the kernel worker gets the saved part, with the edit its script does not
/// say yet, and answers with the whole part.
#[test]
fn the_browsers_worker_writes_an_edit_from_the_saved_part() {
    let mut state = state();
    ran(&mut state, SHAFT);
    set_depth(&mut state, "Shoulder", 48.0);
    let bytes = state.doc.model().to_bytes().unwrap();
    let job = json!({ "job": "script", "task": { "task": "follow" }, "assistant": false, "active_body": 0 });
    let job: soliddraft_app::kernel_worker::Job = serde_json::from_value(job).unwrap();
    let mut worker = soliddraft_app::kernel_worker::Host::new(soliddraft_app::startup::kernel());
    let answer = worker.run(&bytes, &job).unwrap();
    assert_eq!(answer["source"], json!(SHAFT.replace("depth: 50", "depth: 48")), "{answer}");
    let made = &answer["made"]["contents"]["features"];
    assert_eq!((made[1]["name"].clone(), made[1]["id"].clone()), (json!("Shoulder"), json!(2)));
    assert_eq!(answer["calls"].as_array().unwrap().len(), answer["called"].as_array().unwrap().len());
}

/// A definition with the names of what it refers to, so that two parts compare.
fn facts(state: &AppState) -> Vec<Value> {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                let aside = ["label", "fingerprint", "next_entity", "next_constraint", "next_pattern", "record"];
                fields.retain(|key, _| !aside.contains(&key.as_str()));
                fields.values_mut().for_each(strip);
                for key in ["edges", "faces"] {
                    if let Some(Value::Array(picks)) = fields.get_mut(key) {
                        picks.sort_by_key(Value::to_string);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            Value::Number(n) => {
                let rounded = (n.as_f64().unwrap() * 1e5).round() / 1e5 + 0.0;
                *value = json!(rounded);
            }
            _ => {}
        }
    }
    let features = state.doc.model().features();
    let names = features.iter().map(|f| (f.id, f.name.clone())).collect();
    let mut all: Vec<Value> = soliddraft_model::with_feature_names(names, || {
        features.iter().map(|f| json!([f.name, f.body, f.suppressed, f.kind])).collect()
    });
    all.iter_mut().for_each(strip);
    let contents = state.doc.model().contents();
    let mut values: Vec<_> = contents
        .values
        .globals()
        .map(|(a, b)| json!([a, b.trim().parse::<f64>().map_or(json!(b), |n| json!(n))]))
        .collect();
    values.sort_by_key(Value::to_string);
    all.extend(values);
    all.push(json!(contents.values.drivers().count()));
    all.push(json!(contents.material.iter().map(|m| (m.body, m.material.0.clone())).collect::<Vec<_>>()));
    all
}

/// The same numbers for a seed on every machine.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % sides.max(1)
    }
}

/// Random edits, undo, redo, save and reopen, some before the script says the last one. The
/// part and its script agree whenever the app is at rest, and an edit is there or the app has
/// said why not. `SOLIDDRAFT_SCRIPT_ROUNDS` runs more of them. Without `fillets` it adds none.
fn random_edits(part: impl Fn() -> AppState, seed: u64, fillets: bool) {
    use soliddraft_materials::{Appearance, Srgb};
    let rounds: u64 = std::env::var("SOLIDDRAFT_SCRIPT_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
    for round in 0..rounds {
        let mut dice = Dice((seed + round * 1000).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut state = part();
        let mut did = Vec::new();
        for step in 0..24 {
            state.script.last = None;
            let doc = &mut state.doc;
            let count = doc.features.len();
            let any = doc.features.get(dice.roll(count)).map(|f| (f.id, f.name.clone(), f.suppressed));
            let mut wanted = None;
            let what = match (dice.roll(12), any) {
                (0..=4, _) => {
                    let contents = doc.model().contents();
                    let sizes = contents.values.parameter_names(&contents.features);
                    let size = &sizes[dice.roll(sizes.len())];
                    let factor = [0.9, 1.1, 1.05, 0.95][dice.roll(4)];
                    let new = if size.unit == soliddraft_model::params::Unit::Count {
                        size.stored + 1.0
                    } else {
                        (size.stored * factor * 100.0).round() / 100.0
                    };
                    let command = Command::SetValueCell {
                        configuration: "Default".into(),
                        name: size.name.clone(),
                        expression: Some(new.to_string()),
                    };
                    let done = doc.apply(command).is_ok();
                    wanted = done.then(|| (size.input.clone(), new));
                    format!("{} = {new}: {done}", size.name)
                }
                (5, Some((id, name, _))) => {
                    let done = doc.apply(Command::Rename { id, name: format!("Step {step}") }).is_ok();
                    format!("rename {name}: {done}")
                }
                (6, Some((id, name, suppressed))) => {
                    let done = doc.apply(Command::Suppress { id, suppressed: !suppressed }).is_ok();
                    format!("suppress {name}: {done}")
                }
                (7, Some((id, name, _))) if count > 3 => {
                    format!("delete {name}: {}", doc.apply(Command::DeleteFeature(id)).is_ok())
                }
                (8, _) if fillets => {
                    let edges = doc.model().find_edges(&Default::default());
                    let edge = edges.get(dice.roll(edges.len())).and_then(|edge| doc.edge_ref(*edge));
                    let params =
                        FilletParams { edges: edge.into_iter().collect(), radius: 0.4, style: Default::default() };
                    format!("fillet: {}", doc.apply(Command::AddFillet { params }).is_ok())
                }
                (9, _) => format!("undo: {}", doc.undo_depth() > 1 && doc.undo().is_ok()),
                (10, _) => format!("redo: {}", doc.redo().is_ok()),
                _ => {
                    let red = Appearance::new("red", "Red", Srgb::new(196, 48, 40));
                    doc.set_appearance(soliddraft_model::AppearanceTarget::Part, Some(red)).unwrap();
                    "colour".to_owned()
                }
            };
            println!("{step}: {what}");
            did.push(what);
            let say =
                |state: &AppState| format!("seed {seed} round {round}: {did:#?}\n{:?}\n{}", failed(state), text(state));
            let rests = dice.roll(3) > 0;
            if !rests && step < 23 {
                script::poll(&mut state);
                if dice.roll(3) == 0 {
                    state = reopened(&state);
                    did.push("save and reopen before it follows".into());
                }
                continue;
            }
            settle(&mut state);
            let said = failed(&state).is_some();
            if let Some((input, new)) = wanted.filter(|_| !said) {
                let contents = state.doc.model().contents();
                let sizes = contents.values.parameter_names(&contents.features);
                let is = sizes.iter().find(|size| size.input == input).map(|size| size.stored);
                assert!(is.is_some_and(|is| (is - new).abs() < 1e-5), "{is:?}, not {new}. {}", say(&state));
            }
            let mut again = self::state();
            let ran = script::run(&mut again.doc, &text(&state), "part.ts");
            assert!(ran.is_ok(), "{ran:?} {}", say(&state));
            similar(&facts(&again), &facts(&state), &|| say(&state));
            if dice.roll(5) == 0 {
                let before = (ids(&state), facts(&state));
                state = reopened(&state);
                assert!(state.doc.model().in_step(), "{}", say(&state));
                assert_eq!((ids(&state), facts(&state)), before);
                did.push("save and reopen".into());
            }
        }
    }
}

fn similar(a: &[Value], b: &[Value], say: &dyn Fn() -> String) {
    fn alike(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(a), Value::Number(b)) => (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 2e-5,
            (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b)),
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| alike(a, b)))
            }
            _ => a == b,
        }
    }
    assert_eq!(a.len(), b.len(), "{}", say());
    for (a, b) in a.iter().zip(b) {
        assert!(alike(a, b), "the script makes {a}\nand the part is {b}\n{}", say());
    }
}

fn scripted(source: &'static str) -> impl Fn() -> AppState {
    move || {
        let mut state = state();
        ran(&mut state, source);
        state
    }
}

#[test]
fn random_edits_of_the_shaft_keep_part_and_script_the_same() {
    random_edits(scripted(SHAFT), 1, true);
}

#[test]
fn random_edits_of_the_block_keep_part_and_script_the_same() {
    random_edits(scripted(BLOCK), 2, true);
}

#[test]
fn random_edits_of_the_flange_keep_part_and_script_the_same() {
    random_edits(scripted(FLANGE), 3, true);
}

#[test]
fn random_edits_of_two_posts_keep_part_and_script_the_same() {
    random_edits(scripted(POSTS), 4, true);
}

#[test]
fn random_edits_of_the_plate_drawn_by_hand_keep_part_and_script_the_same() {
    let plate = || {
        let mut state = plate();
        script::save_as_script(&mut state.doc).unwrap();
        state
    };
    // Measuring this plate with one more fillet takes minutes in a test build.
    random_edits(plate, 5, false);
}
