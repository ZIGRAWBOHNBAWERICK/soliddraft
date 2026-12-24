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

    // A change after which the script does not run.
    ran(&mut state, SHAFT);
    let why = tried(&mut state, "delete_feature", json!({ "feature": "Shoulder" }));
    assert!(why.is_err() || text(&state) != SHAFT);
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
    let settle = |state: &mut AppState| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        script::poll(state);
        while script::poll(state) || !state.doc.model().in_step() || !checked(state) {
            assert!(std::time::Instant::now() < until, "still not in step");
            state.doc.poll_proof();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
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

fn checked(state: &AppState) -> bool {
    state.doc.model().script().is_some_and(soliddraft_model::PartScript::checked)
}
