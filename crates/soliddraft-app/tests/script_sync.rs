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
    let sum: f64 = bodies.iter().map(|(_, body)| kernel.mass_properties(*body).unwrap().volume.without_mark()).sum();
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

/// A script mirrors the whole body and, later, one hole; the app's own mirrors are lines of it.
#[test]
fn a_script_mirrors_the_whole_body_and_chosen_features() {
    let mut state = state();
    // Half a block mirrored whole, then a second hole mirrored alone.
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [15, 0, 0], width: 30, height: 40 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.hole({ face: 'Boss-Extrude1 · End cap', points: [[21, -10, 20]], diameter: 8 });
part.mirror({ plane: 'right', keep_original: true });
part.hole({ face: 'Boss-Extrude1 · End cap', points: [[10, 8, 20]], diameter: 6 });
part.mirror({ plane: 'right', keep_original: true, features: ['Hole2'] });
";
    ran(&mut state, source);
    let pi = std::f64::consts::PI;
    let expected = 48_000.0 - 2.0 * pi * 16.0 * 20.0 - 2.0 * pi * 9.0 * 20.0;
    assert_eq!(volume(&state), (expected * 100.0).round() / 100.0);
    assert_eq!(tool(&mut state, "feature", json!({ "name": "Mirror2" }))["features"], json!(["Hole2"]));
    // A mirrored feature is added beside its original.
    let refused = tried(&mut state, "edit_mirror", json!({ "feature": "Mirror2", "keep_original": false }));
    assert!(refused.unwrap_err().contains("keep_original true"));
    // Hole1 already has its image, from the mirrored body, so the edit is refused and changes nothing.
    let twice = tried(
        &mut state,
        "edit_mirror",
        json!({ "feature": "Mirror2", "keep_original": true, "features": ["Hole1", "Hole2"] }),
    );
    let twice = twice.unwrap_err();
    assert!(twice.contains("image of Hole1 changes nothing"), "{twice}");
    // An edit made in the app is written back, and the script still makes the part.
    tool(&mut state, "mirror", json!({ "plane": "front", "keep_original": true, "features": ["Hole2"] }));
    assert!(text(&state).contains("features: [\"Hole2\"]"), "{}", text(&state));
    assert_eq!(volume(&state), ((expected - pi * 9.0 * 20.0) * 100.0).round() / 100.0);
    check(&state);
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

    // The page sends a copy with the first edit and none after it. A copy has no history.
    set_depth(&mut state, "Journal", 45.0);
    let bytes = state.doc.model().due().unwrap().part.to_bytes().unwrap();
    let answer = worker.run(&bytes, &job).unwrap();
    assert_eq!(answer["source"], json!(SHAFT.replace("depth: 50", "depth: 48")), "{answer}");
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

/// A block whose two holes follow its height.
const FOLLOW: &str = "part.start_over();
const h = 10;
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 100, height: 60 }] });
part.extrude({ sketch: 'previous', depth: h, flip: false });
part.hole({ face: part.face({ feature: 'Boss-Extrude1', side: 'front' }), points: [[-30, -30, h / 2], [30, -30, h / 2]], diameter: 5, depth: 5 });
";

fn hole(state: &AppState) -> soliddraft_model::HoleFeature {
    let mut holes = state.doc.features.iter().filter_map(|f| match &f.kind {
        FeatureKind::Hole(hole) => Some(hole.clone()),
        _ => None,
    });
    holes.next_back().expect("a hole")
}

fn edit_hole(state: &mut AppState, change: impl FnOnce(&mut soliddraft_model::HoleFeature)) {
    let mut kind = hole(state);
    change(&mut kind);
    let id = state.doc.features.iter().rfind(|f| matches!(f.kind, FeatureKind::Hole(_))).unwrap().id;
    state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Hole(kind) }).unwrap();
}

fn points(state: &AppState) -> Vec<(f64, f64)> {
    hole(state).points.iter().map(|p| (p.u, p.v)).collect()
}

/// A box that keeps no script, for another tab.
fn boxed() -> Document {
    let mut doc = state().doc;
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::ZERO, 40.0, 30.0).unwrap();
    doc.apply(Command::EditSketch { id, sketch }).unwrap();
    let params = ExtrudeParams { sketch: Some(id), depth: 7.0, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    doc
}

/// Finding 1: what waits for a part runs on that part, as it was, or not at all.
#[test]
fn a_script_that_waits_runs_on_its_own_part_only() {
    type Ask = fn(&mut AppState);
    let panel: Ask = |state| {
        state.script.panel.draft = SHAFT.replace("depth: 1.3", "depth: 1.4");
        script::panel::run(state);
    };
    let file: Ask = |state| script::start(state, "ask.ts", SHAFT);
    for ask in [panel, file] {
        let mut state = state();
        ran(&mut state, SHAFT);
        set_depth(&mut state, "Shoulder", 48.0);
        until_job(&mut state);
        ask(&mut state);
        let shaft = std::mem::replace(&mut state.doc, boxed());
        let before = (ids(&state), volume(&state), state.doc.undo_depth());
        settle(&mut state);
        assert_eq!((ids(&state), volume(&state), state.doc.undo_depth()), before);
        assert!(state.doc.model().script().is_none());
        assert!(failed(&state).unwrap().contains("Another part was opened"), "{:?}", failed(&state));
        // Back in its own tab, the edit is written and nothing else runs.
        state.doc = shaft;
        settle(&mut state);
        assert_eq!(text(&state), SHAFT.replace("depth: 50", "depth: 48"));
        check(&state);

        // One more edit before it could run: it would take that away.
        set_depth(&mut state, "Shoulder", 47.0);
        until_job(&mut state);
        ask(&mut state);
        set_depth(&mut state, "Journal", 45.0);
        settle(&mut state);
        assert!(state.note.as_ref().unwrap().text.contains("changed before the script could run"));
        assert_eq!((depth(&state, "Shoulder"), depth(&state, "Journal")), (47.0, 45.0));
        check(&state);
    }

    // The text that waited does not say the edit it waited for.
    let mut state = state();
    ran(&mut state, SHAFT);
    set_depth(&mut state, "Shoulder", 48.0);
    until_job(&mut state);
    let typed = SHAFT.replace("depth: 1.3", "depth: 1.4");
    state.script.panel.draft.clone_from(&typed);
    script::panel::run(&mut state);
    settle(&mut state);
    assert_eq!((depth(&state, "Shoulder"), &state.script.panel.draft), (48.0, &typed));
    assert!(failed(&state).unwrap().contains("last change of the part"), "{:?}", failed(&state));
    // The user has been told, and may say so again.
    script::panel::run(&mut state);
    settle(&mut state);
    assert_eq!((text(&state), depth(&state, "Shoulder")), (typed, 50.0));
}

/// Finding 2: a part that is closed and opened while its script catches up ends as the one
/// that stayed open.
#[test]
fn saved_edits_follow_one_by_one_after_the_part_is_opened() {
    let two = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 'abcdabcdabcdabcdabcd'.length, flip: false, merge: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [30, 0, 0], diameter: 12 }] });
part.extrude({ sketch: 'previous', depth: 25, flip: false, merge: false });
";
    type Edits = fn(&mut AppState);
    let cases: [(&str, Edits, bool); 5] = [
        (FOLLOW, |state| edit_hole(state, |hole| hole.diameter = 6.0), false),
        (FOLLOW, |state| edit_hole(state, |hole| hole.points.push(P2::new(5.0, 5.0))), false),
        (FOLLOW, |state| edit_hole(state, |hole| hole.points.truncate(1)), false),
        (
            FOLLOW,
            |state| {
                edit_hole(state, |hole| hole.diameter = 6.0);
                let red = soliddraft_materials::Srgb::new(196, 48, 40);
                let red = soliddraft_materials::Appearance::new("red", "Red", red);
                state.doc.set_appearance(soliddraft_model::AppearanceTarget::Part, Some(red)).unwrap();
                edit_hole(state, |hole| hole.points[1].u = 31.0);
            },
            false,
        ),
        (two, |state| set_depth(state, "Boss-Extrude2", 40.0), true),
    ];
    for (source, more, refused) in cases {
        let mut state = state();
        ran(&mut state, source);
        set_depth(&mut state, "Boss-Extrude1", 20.5);
        more(&mut state);
        let mut opened = reopened(&state);
        assert_eq!((facts(&opened), text(&opened)), (facts(&state), text(&state)));
        let mut twice = reopened(&opened);
        for state in [&mut state, &mut opened, &mut twice] {
            settle(state);
            check(state);
            assert_eq!(failed(state).is_some(), refused, "{:?}", failed(state));
        }
        let end = |state: &AppState| (facts(state), text(state), ids(state), failed(state));
        assert_eq!(end(&opened), end(&state));
        assert_eq!(end(&twice), end(&state));
        // Each is a step that can be undone, as it was.
        while opened.doc.undo_depth() > 0 {
            opened.doc.undo().unwrap();
            // The file does not hold that a colour was a step of its own.
            while state.doc.undo().unwrap().contains("appearance") {}
            settle(&mut opened);
            settle(&mut state);
            assert_eq!((facts(&opened), text(&opened)), (facts(&state), text(&state)));
        }
        assert_eq!(text(&opened), source);
    }
}

/// A file of a development build holds the described part and no steps.
#[test]
fn a_part_saved_with_all_its_edits_as_one_still_opens() {
    let mut state = state();
    ran(&mut state, SHAFT);
    set_depth(&mut state, "Shoulder", 48.0);
    let mut part: Value = serde_json::from_str(&state.doc.model().part_json()).unwrap();
    let edits = part.as_object_mut().unwrap().remove("unsaid_edits").unwrap();
    part["script"]["described"] = edits[0]["before"].clone();
    let kernel = soliddraft_app::startup::kernel();
    let model = soliddraft_model::Document::from_part_json(&part.to_string(), kernel).unwrap();
    let mut opened = self::state();
    opened.doc = Document::from_model(model);
    settle(&mut opened);
    assert_eq!((text(&opened), failed(&opened)), (SHAFT.replace("depth: 50", "depth: 48"), None));
}

/// Finding 3: an edit made while the one before it is being written ends as the same edit made
/// a moment later.
#[test]
fn an_edit_of_a_list_during_a_write_is_the_edit_it_was() {
    let minus = FOLLOW.replace("h / 2", "h - 5");
    type Change = fn(&mut soliddraft_model::HoleFeature);
    let changes: [(Change, &[(f64, f64)]); 6] = [
        (|hole| hole.points.push(P2::new(5.0, 5.0)), &[(-30.0, 0.0), (30.0, 0.0), (5.0, 5.0)]),
        (|hole| hole.points.insert(1, P2::new(5.0, 5.0)), &[(-30.0, 0.0), (5.0, 5.0), (30.0, 0.0)]),
        (
            |hole| {
                hole.points.remove(0);
            },
            &[(30.0, 0.0)],
        ),
        // One goes and a new one comes at the height the others had.
        (
            |hole| {
                hole.points.remove(0);
                hole.points.push(P2::new(0.0, 5.0));
            },
            &[(30.0, 0.0), (0.0, 5.0)],
        ),
        (|hole| hole.points[0].u = -31.0, &[(-31.0, 0.0), (30.0, 0.0)]),
        (|hole| hole.diameter = 6.0, &[(-30.0, 0.0), (30.0, 0.0)]),
    ];
    for (source, height) in [(FOLLOW, 10.0), (minus.as_str(), 15.0)] {
        for (change, wanted) in changes {
            let mut state = state();
            ran(&mut state, source);
            set_depth(&mut state, "Boss-Extrude1", 20.0);
            until_job(&mut state);
            edit_hole(&mut state, change);
            settle(&mut state);
            // A height of 0 stands for the one the script works out.
            let wanted: Vec<(f64, f64)> =
                wanted.iter().map(|(u, v)| (*u, if *v == 0.0 { height } else { *v })).collect();
            assert_eq!((points(&state), failed(&state)), (wanted.clone(), None), "{}", text(&state));
            check(&state);
            // It can be undone and done again without another word.
            for _ in 0..2 {
                state.doc.undo().unwrap();
                settle(&mut state);
                assert_eq!(points(&state), [(-30.0, height), (30.0, height)]);
                state.doc.redo().unwrap();
                settle(&mut state);
                assert_eq!((points(&state), failed(&state)), (wanted.clone(), None));
            }
        }
    }
}

/// Finding 6: what was undone while the script caught up is redone as it was, and nothing is
/// called taken back.
#[test]
fn a_redo_after_a_write_takes_nothing_back() {
    let changes: [fn(&mut soliddraft_model::HoleFeature); 2] =
        [|hole| hole.diameter = 6.0, |hole| hole.points.push(P2::new(5.0, 5.0))];
    for change in changes {
        let mut state = state();
        ran(&mut state, FOLLOW);
        set_depth(&mut state, "Boss-Extrude1", 20.0);
        until_job(&mut state);
        edit_hole(&mut state, change);
        edit_hole(&mut state, |hole| hole.points[0].u = -20.0);
        state.doc.undo_interactive().unwrap();
        state.doc.undo_interactive().unwrap();
        settle(&mut state);
        assert_eq!(points(&state), [(-30.0, 10.0), (30.0, 10.0)]);
        state.doc.redo_interactive().unwrap();
        state.doc.redo_interactive().unwrap();
        // The followed heights are there at once, not after a correction.
        assert_eq!(points(&state)[..2], [(-20.0, 10.0), (30.0, 10.0)]);
        settle(&mut state);
        assert_eq!((points(&state)[..2].to_vec(), failed(&state)), (vec![(-20.0, 10.0), (30.0, 10.0)], None));
        assert!(sync::said(&state).0.is_empty());
        check(&state);
    }
}

/// What the script adds by itself never takes the place of what the user adds meanwhile: ids,
/// names and bodies of both stay apart.
#[test]
fn what_the_script_and_the_user_add_at_once_stay_apart() {
    let source = "const n = size('n', 2);
part.start_over();
for (let i = 0; i < n; i++) {
  part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [i * 30, 0], diameter: 10 }] });
  part.extrude({ sketch: 'previous', depth: 20, flip: false, merge: false });
}
";
    let mut state = state();
    ran(&mut state, source);
    state.doc.apply(Command::SetValue { name: "n".into(), expression: "3".into() }).unwrap();
    until_job(&mut state);
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let id = state.doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 60.0), 20.0, 20.0).unwrap();
    state.doc.apply(Command::EditSketch { id, sketch }).unwrap();
    let params = ExtrudeParams { sketch: Some(id), depth: 7.0, merge: false, ..Default::default() };
    let own = state.doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
    let red = soliddraft_materials::Appearance::new("red", "Red", soliddraft_materials::Srgb::new(196, 48, 40));
    let body = state.doc.model().features().last().unwrap().body;
    state.doc.set_appearance(soliddraft_model::AppearanceTarget::Body { body }, Some(red)).unwrap();
    settle(&mut state);
    assert_eq!(failed(&state), None, "{}", text(&state));
    assert_eq!(state.doc.features.len(), 8);
    let last = state.doc.model().features().last().unwrap().clone();
    assert_eq!(u64::from(last.id.0), own);
    let bodies: std::collections::BTreeSet<u32> = state.doc.model().features().iter().map(|f| f.body).collect();
    assert_eq!(bodies.len(), 4, "{bodies:?}");
    let shown: Vec<_> = state.doc.model().materials().appearances.iter().map(|a| a.target.clone()).collect();
    assert_eq!(shown, [soliddraft_model::AppearanceTarget::Body { body: last.body }]);
    check(&state);
}

/// Finding 4: a line that sets a value stands before what reads it, whichever came first.
#[test]
fn values_are_written_before_what_reads_them() {
    let mut state = plate();
    script::save_as_script(&mut state.doc).unwrap();
    let plate = feature(&state, "Plate");
    let input = soliddraft_model::values::Input::Depth { feature: soliddraft_model::FeatureId(plate as u32) };
    let follow = |state: &mut AppState, command: Command| {
        state.doc.apply(command).unwrap();
        settle(state);
        assert_eq!(failed(state), None, "{}", text(state));
        check(state);
    };
    let value = |name: &str, text: &str| Command::SetValue { name: name.into(), expression: text.into() };
    follow(&mut state, value("wall", "12"));
    follow(&mut state, Command::Drive { input: input.clone(), expression: "wall".into() });
    assert_eq!(depth(&state, "Plate"), 12.0);
    // A size the script declares, and then a value a command sets, called something else.
    follow(&mut state, Command::RenameValue { name: "thickness".into(), to: "t".into() });
    assert!(text(&state).contains("size(\"t\", 10)"), "{}", text(&state));
    follow(&mut state, Command::RenameValue { name: "wall".into(), to: "skin".into() });
    assert!(!text(&state).contains("wall") && text(&state).contains("\"skin\""), "{}", text(&state));
    // One that is there already comes to read one that is set after it, and a third.
    follow(&mut state, value("extra", "t / 5"));
    follow(&mut state, value("more", "1"));
    follow(&mut state, value("skin", "t + extra"));
    assert_eq!(depth(&state, "Plate"), 12.0);
    follow(&mut state, value("extra", "t / 5 + more"));
    assert_eq!(depth(&state, "Plate"), 13.0);
    // All of it at once, and two edits during one write.
    state.doc.apply(value("base", "9")).unwrap();
    until_job(&mut state);
    state.doc.apply(Command::Drive { input: input.clone(), expression: "base * 2".into() }).unwrap();
    state.doc.apply(Command::RenameValue { name: "base".into(), to: "foot".into() }).unwrap();
    settle(&mut state);
    assert_eq!((failed(&state), depth(&state, "Plate")), (None, 18.0), "{}", text(&state));
    check(&state);
    for wanted in [18.0, 13.0, 13.0, 12.0] {
        state.doc.undo().unwrap();
        settle(&mut state);
        assert_eq!(depth(&state, "Plate"), wanted);
        check(&state);
    }
}

const HAND: &str = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 100, height: 100 }] });
part.extrude({ sketch: 'previous', depth: 20, flip: false });
part.sketch({ plane: 'top', offset: 20, shapes: [{ shape: 'circle', center: [-30, -30, 20], diameter: 8 }] });
part.cut({ sketch: 'previous', depth: 10, flip: false, through_all: true });
part.linear_pattern({ source: 'Cut-Extrude1', direction: [1, 0, 0], spacing: 20, count: 3, second_direction: [0, 1, 0], second_spacing: 20, second_count: 2 });
part.hole({
  face: part.face({ feature: 'Boss-Extrude1', side: 'top' }),
  points: [[-30, 30, 20], [0, 30, 20]],
  diameter: 6,
  depth: 12,
  counterbore: { diameter: 11, depth: 4 },
});
";

/// Turns the second row of the last pattern on or off.
fn second_row(state: &mut AppState, row: Option<u32>) {
    let pattern = |f: &soliddraft_app::document::Feature| match &f.kind {
        FeatureKind::Pattern(pattern) => Some((f.id, pattern.clone())),
        _ => None,
    };
    let (id, mut pattern) = state.doc.features.iter().rev().find_map(pattern).expect("a pattern");
    let soliddraft_model::PatternSpec::Linear { second, .. } = &mut pattern.layout else { panic!("a linear one") };
    *second = row.map(|count| soliddraft_model::PatternRow {
        direction: soliddraft_kernel_api::Vec3::new(0.0, 1.0, 0.0),
        spacing: 20.0,
        count,
    });
    state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Pattern(pattern) }).unwrap();
}

/// Finding 5: fields of one call that change together are written together.
#[test]
fn two_fields_of_a_call_change_at_once() {
    use soliddraft_kernel_api::HoleHead;
    let mut state = state();
    ran(&mut state, HAND);
    let sink = HoleHead::Countersink { diameter: 11.0, angle_deg: 90.0 };
    edit_hole(&mut state, |hole| (hole.head, hole.wizard) = (Some(sink), None));
    settle(&mut state);
    assert_eq!((failed(&state), hole(&state).head), (None, Some(sink)), "{}", text(&state));
    assert!(text(&state).contains("  depth: 12,\n  countersink: {") && !text(&state).contains("counterbore"));
    check(&state);
    edit_hole(&mut state, |hole| {
        (hole.head, hole.diameter) = (None, 7.0);
        hole.points.remove(1);
        hole.points.push(P2::new(30.0, 30.0));
    });
    settle(&mut state);
    assert_eq!((failed(&state), hole(&state).head), (None, None), "{}", text(&state));
    check(&state);
    for row in [None, Some(3)] {
        second_row(&mut state, row);
        settle(&mut state);
        assert_eq!((failed(&state), text(&state).contains("second")), (None, row.is_some()), "{}", text(&state));
        check(&state);
    }
}

/// Finding 7: a client's call that changes a part made by a script holds no frame while the
/// script is written. It is answered with what came of that, and the next one starts then.
#[test]
fn a_call_waits_for_the_script_and_the_window_does_not() {
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0], diameter: 10 }] });
part.extrude({ sketch: 'previous', depth: 'four'.length, flip: false });
";
    let mut state = state();
    ran(&mut state, source);
    state.script.write_takes = std::time::Duration::from_millis(1500);
    let url = state.start_mcp(0, None).unwrap();
    let client = std::thread::spawn(move || {
        let (mut client, _) = soliddraft_assistant::mcp::HttpClient::connect(&url, "test").unwrap();
        let mut call = |name: &str, input: Value| {
            let began = std::time::Instant::now();
            (client.call_tool(name, input).unwrap(), began.elapsed())
        };
        [
            call("edit_dimension", json!({ "sketch": "Sketch1", "dimension": 1, "value": 12 })),
            // The depth is worked out, so this one is refused, and its answer says why.
            call("edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 9, "flip": false })),
            call("run_script", json!({ "script": "print(part.measure_part().bodies.length);" })),
            call("model_summary", json!({})),
        ]
    });
    let (mut longest, began) = (std::time::Duration::ZERO, std::time::Instant::now());
    while !client.is_finished() {
        let frame = std::time::Instant::now();
        script::poll(&mut state);
        state.service_mcp();
        state.doc.poll_proof();
        longest = longest.max(frame.elapsed());
        assert!(began.elapsed() < std::time::Duration::from_secs(100));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let answers = client.join().unwrap();
    let least = std::time::Duration::from_millis(1500);
    assert!(longest < least / 2, "a frame took {longest:?}");
    let (edited, took) = &answers[0];
    assert!(edited["isError"] == false && *took >= least, "{edited} {took:?}");
    let (refused, took) = &answers[1];
    let why = refused["content"][0]["text"].as_str().unwrap();
    assert!(refused["isError"] == true && *took >= least, "{refused} {took:?}");
    assert!(why.contains("worked out") && why.contains("taken back"), "{why}");
    assert_eq!(answers[2].0["structuredContent"]["printed"], json!(["1"]), "{}", answers[2].0);
    assert_eq!(answers[3].0["isError"], false, "{}", answers[3].0);
    assert_eq!(text(&state), source.replace("diameter: 10", "diameter: 12"));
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

    fn pick<T: Clone>(&mut self, of: &[T]) -> Option<T> {
        of.get(self.roll(of.len())).cloned()
    }
}

/// What an edit asked for, and how to see that it is there.
struct Wish {
    /// What it is about. A later wish about the same takes its place.
    about: Vec<String>,
    /// The feature it is about, for what the app says of it.
    name: String,
    holds: Holds,
}

type Holds = Box<dyn Fn(&AppState) -> bool>;

fn wish(about: impl Into<String>, name: &str, holds: impl Fn(&AppState) -> bool + 'static) -> Option<Wish> {
    Some(Wish { about: vec![about.into()], name: name.to_owned(), holds: Box::new(holds) })
}

fn numbered(state: &AppState, id: u64) -> Option<soliddraft_model::Feature> {
    state.doc.model().feature(soliddraft_model::FeatureId(id as u32)).cloned()
}

fn hole_of(state: &AppState, id: u64) -> Option<soliddraft_model::HoleFeature> {
    match numbered(state, id)?.kind {
        soliddraft_model::FeatureKind::Hole(hole) => Some(hole),
        _ => None,
    }
}

/// One random edit: what it was, and what it asked for when it was done.
fn random_edit(state: &mut AppState, dice: &mut Dice, step: usize, fillets: bool) -> (String, Option<Wish>) {
    use soliddraft_materials::{Appearance, Srgb};
    let doc = &mut state.doc;
    let any = dice.pick(&doc.features).map(|f| (f.id, f.name.clone(), f.suppressed));
    let holes: Vec<u64> =
        doc.features.iter().filter(|f| matches!(f.kind, FeatureKind::Hole(_))).map(|f| f.id).collect();
    let contents = doc.model().contents();
    let sizes = contents.values.parameter_names(&contents.features);
    let values: Vec<String> = contents.values.globals().map(|(name, _)| name.to_owned()).collect();
    let cell = |name: &str, text: String| Command::SetValueCell {
        configuration: "Default".into(),
        name: name.to_owned(),
        expression: Some(text),
    };
    let same = |a: f64, b: f64| (a - b).abs() < 1e-5;
    match (dice.roll(18), any) {
        (0..=3, _) => {
            let Some(size) = dice.pick(&sizes) else { return ("nothing".into(), None) };
            let factor = [0.9, 1.1, 1.05, 0.95][dice.roll(4)];
            let new = if size.unit == soliddraft_model::params::Unit::Count {
                size.stored + 1.0
            } else {
                (size.stored * factor * 100.0).round() / 100.0
            };
            let done = doc.apply(cell(&size.name, new.to_string())).is_ok();
            let (input, name) = (size.input.clone(), size.name.clone());
            let about = format!("{input:?}");
            let owner = doc.model().feature(input.feature()).map(|f| f.name.clone()).unwrap_or_default();
            let holds = move |state: &AppState| {
                let contents = state.doc.model().contents();
                let sizes = contents.values.parameter_names(&contents.features);
                sizes.iter().any(|size| size.input == input && same(size.stored, new))
            };
            (format!("{name} = {new}: {done}"), done.then(|| wish(about, &owner, holds)).flatten())
        }
        (4, Some((id, name, _))) => {
            let new = format!("Step {step}");
            let done = doc.apply(Command::Rename { id, name: new.clone() }).is_ok();
            let is = new.clone();
            let holds = move |state: &AppState| numbered(state, id).is_some_and(|f| f.name == is);
            (
                format!("rename {name} to {new}: {done}"),
                done.then(|| wish(format!("name {id}"), &name, holds)).flatten(),
            )
        }
        (5, Some((id, name, suppressed))) => {
            let done = doc.apply(Command::Suppress { id, suppressed: !suppressed }).is_ok();
            let holds = move |state: &AppState| numbered(state, id).is_some_and(|f| f.suppressed != suppressed);
            (format!("suppress {name}: {done}"), done.then(|| wish(format!("suppress {id}"), &name, holds)).flatten())
        }
        (6, Some((id, name, _))) if doc.features.len() > 3 => {
            let done = doc.apply(Command::DeleteFeature(id)).is_ok();
            let holds = move |state: &AppState| numbered(state, id).is_none();
            (format!("delete {name}: {done}"), done.then(|| wish(format!("delete {id}"), &name, holds)).flatten())
        }
        (7, _) if fillets => {
            let edges = doc.model().find_edges(&Default::default());
            let edge = dice.pick(&edges).and_then(|edge| doc.edge_ref(edge));
            let params = FilletParams { edges: edge.into_iter().collect(), radius: 0.4, style: Default::default() };
            let made = doc.apply(Command::AddFillet { params }).ok().flatten();
            let holds = move |state: &AppState| made.is_some_and(|id| numbered(state, id).is_some());
            (format!("fillet: {}", made.is_some()), made.and_then(|id| wish(format!("add {id}"), "Fillet", holds)))
        }
        (8, _) => {
            // A named value, by a number or from one there is.
            let name = format!("v{step}");
            let text = match dice.pick(&values) {
                Some(other) if dice.roll(2) == 0 => format!("{other} * 2"),
                _ => format!("{}", 5 + dice.roll(10)),
            };
            let done = doc.apply(Command::SetValue { name: name.clone(), expression: text.clone() }).is_ok();
            let is = name.clone();
            let holds = move |state: &AppState| state.doc.model().values().has_global(&is);
            (
                format!("value {name} = {text}: {done}"),
                done.then(|| wish(format!("value {name}"), &name, holds)).flatten(),
            )
        }
        (9, _) => {
            // A size comes to follow a value, at the size it has.
            let lengths: Vec<_> =
                sizes.iter().filter(|size| size.unit == soliddraft_model::params::Unit::Length).cloned().collect();
            let (Some(size), Some(value)) = (dice.pick(&lengths), dice.pick(&values)) else {
                return ("nothing".into(), None);
            };
            let text = format!("{} + {value} - {value}", size.stored);
            let command = Command::Drive { input: size.input.clone(), expression: text.clone() };
            let done = doc.apply(command).is_ok();
            let (input, name) = (size.input.clone(), size.name.clone());
            let holds = move |state: &AppState| state.doc.model().values().driver(&input).is_some();
            (
                format!("{name} follows {text}: {done}"),
                done.then(|| wish(format!("{:?}", size.input), &name, holds)).flatten(),
            )
        }
        (10, _) => {
            let Some(name) = dice.pick(&values) else { return ("nothing".into(), None) };
            let new = format!("w{step}");
            let done = doc.apply(Command::RenameValue { name: name.clone(), to: new.clone() }).is_ok();
            let (is, was) = (new.clone(), name.clone());
            let holds = move |state: &AppState| {
                let values = state.doc.model().values();
                values.has_global(&is) && !values.has_global(&was)
            };
            let about = vec![format!("value {new}"), format!("value {name}")];
            let text = format!("rename value {name} to {new}: {done}");
            (text, done.then(|| Wish { about, name, holds: Box::new(holds) }))
        }
        (11..=14, _) if !holes.is_empty() => {
            // The points of a hole grow, shrink and change places, or two of its fields change.
            let id = holes[dice.roll(holes.len())];
            let hole = move |state: &AppState| hole_of(state, id);
            let mut kind = hole_of(state, id).expect("a hole");
            let name = numbered(state, id).unwrap().name;
            let at = dice.roll(kind.points.len());
            let near = move |a: P2, b: P2| same(a.u, b.u) && same(a.v, b.v);
            let (what, holds): (&str, Holds) = match dice.roll(5) {
                0 if kind.sketch.is_none() => {
                    let new = P2::new(kind.points[at].u + 1.5, kind.points[at].v);
                    kind.points.insert(at, new);
                    (
                        "one more point",
                        Box::new(move |s| hole(s).is_some_and(|h| h.points.iter().any(|p| near(*p, new)))),
                    )
                }
                1 if kind.sketch.is_none() && kind.points.len() > 1 => {
                    kind.points.remove(at);
                    let count = kind.points.len();
                    ("one point less", Box::new(move |s| hole(s).is_some_and(|h| h.points.len() == count)))
                }
                2 if kind.sketch.is_none() => {
                    let new = P2::new(kind.points[at].u, kind.points[at].v + 1.0);
                    kind.points.remove(at);
                    kind.points.push(new);
                    (
                        "another point",
                        Box::new(move |s| hole(s).is_some_and(|h| h.points.iter().any(|p| near(*p, new)))),
                    )
                }
                3 => {
                    use soliddraft_kernel_api::HoleHead;
                    let wide = kind.diameter + 3.0;
                    let head = match kind.head {
                        None => Some(HoleHead::Counterbore { diameter: wide, depth: 1.0 }),
                        Some(HoleHead::Counterbore { .. }) => {
                            Some(HoleHead::Countersink { diameter: wide, angle_deg: 90.0 })
                        }
                        _ => None,
                    };
                    (kind.head, kind.wizard) = (head, None);
                    ("another head", Box::new(move |s| hole(s).is_some_and(|h| h.head.is_some() == head.is_some())))
                }
                _ => {
                    let new = kind.diameter + 0.25;
                    (kind.diameter, kind.wizard) = (new, None);
                    kind.depth = soliddraft_kernel_api::HoleDepth::Blind { depth: 3.0 };
                    ("two fields", Box::new(move |s| hole(s).is_some_and(|h| same(h.diameter, new))))
                }
            };
            let done = state.doc.apply(Command::EditFeature { id, kind: FeatureKind::Hole(kind) }).is_ok();
            let of = |size: &str| format!("Parameter {{ feature: FeatureId({id}), parameter: {size} }}");
            let about = match what {
                "another head" => vec![of("HeadDiameter"), of("HeadDepth"), of("HeadAngle"), format!("head {id}")],
                "two fields" => vec![of("Diameter"), of("Depth")],
                _ => vec![format!("points {id}")],
            };
            let wish = done.then(|| Wish { about, name: name.clone(), holds });
            (format!("{name}, {what}: {done}"), wish)
        }
        (15, _) => {
            let patterns = |f: &soliddraft_app::document::Feature| match &f.kind {
                FeatureKind::Pattern(p) => match p.layout {
                    soliddraft_model::PatternSpec::Linear { second, .. } => {
                        Some((f.id, f.name.clone(), second.is_some()))
                    }
                    _ => None,
                },
                _ => None,
            };
            let Some((id, name, on)) = doc.features.iter().rev().find_map(patterns) else {
                return ("nothing".into(), None);
            };
            second_row(state, (!on).then_some(2));
            let holds = move |state: &AppState| match numbered(state, id).map(|f| f.kind) {
                Some(soliddraft_model::FeatureKind::Pattern(p)) => match p.layout {
                    soliddraft_model::PatternSpec::Linear { second, .. } => second.is_some() != on,
                    _ => false,
                },
                _ => false,
            };
            (format!("second row of {name}: {}", !on), wish(format!("row {id}"), &name, holds))
        }
        _ => {
            let red = Appearance::new("red", "Red", Srgb::new(196, 48, 40));
            doc.set_appearance(soliddraft_model::AppearanceTarget::Part, Some(red)).unwrap();
            ("colour".to_owned(), None)
        }
    }
}

/// What the app has said since the last rest, read each frame as the user would.
#[derive(Default)]
struct Heard {
    now: (Vec<String>, Vec<String>),
    refused: Vec<String>,
    told: Vec<String>,
}

impl Heard {
    fn frame(&mut self, state: &mut AppState) -> bool {
        let runs = script::poll(state);
        state.doc.poll_proof();
        let (refused, told) = sync::said(state);
        let new = |now: &[String], was: &[String]| now.strip_prefix(was).unwrap_or(now).to_vec();
        self.refused.extend(new(refused, &self.now.0));
        self.told.extend(new(told, &self.now.1));
        self.now = (refused.to_vec(), told.to_vec());
        std::thread::sleep(std::time::Duration::from_millis(1));
        runs
    }

    fn settle(&mut self, state: &mut AppState) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(600);
        while self.frame(state) || !state.doc.model().in_step() || state.doc.proof_pending() {
            assert!(std::time::Instant::now() < until, "still not in step");
        }
    }

    /// How many edits were taken back, or went with one that was.
    fn refusals(&self) -> usize {
        let lost = |why: &String| why.split_once("went too: ").map_or(0, |(_, list)| list.split(", ").count());
        self.refused.iter().map(|why| usize::from(why.contains("taken back")) + lost(why)).sum()
    }
}

/// The part's script makes the part from nothing, and all that was asked for since the last
/// rest is there, or the app has said why it is not.
fn at_rest(state: &AppState, wishes: &[Wish], heard: &Heard, say: &dyn Fn() -> String) {
    assert!(state.doc.model().in_step(), "{}", say());
    let mut again = self::state();
    let ran = script::run(&mut again.doc, &text(state), "part.ts");
    assert!(ran.is_ok(), "{ran:?} {}", say());
    similar(&facts(&again), &facts(state), say);
    let told = heard.told.join(" ");
    let last = |i: usize| {
        let same = |later: &Wish| later.about.iter().any(|about| wishes[i].about.contains(about));
        !wishes[i + 1..].iter().any(same)
    };
    // What is about a feature that was deleted since went with it.
    let missing: Vec<&str> = (0..wishes.len())
        .filter(|i| last(*i) && !(wishes[*i].holds)(state))
        .filter(|i| !told.contains(&wishes[*i].name) && !told.contains(" more changed too"))
        .filter(|i| {
            let deleted = |later: &Wish| later.about[0].starts_with("delete ") && (later.holds)(state);
            !wishes[i + 1..].iter().any(deleted)
        })
        .map(|i| wishes[i].about[0].as_str())
        .collect();
    assert!(missing.len() <= heard.refusals(), "{missing:?} is not there, and nothing says so. {}", say());
}

/// Random edits, undo, redo, Run, another tab, save and reopen, at any moment of a write that
/// takes long. `SOLIDDRAFT_SCRIPT_ROUNDS` runs more rounds, from `SOLIDDRAFT_SCRIPT_FIRST` on.
/// Without `fillets` it adds none.
fn random_edits(part: impl Fn() -> AppState, seed: u64, fillets: bool) {
    let number = |name: &str| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok());
    let first = number("SOLIDDRAFT_SCRIPT_FIRST").unwrap_or(0);
    for round in first..first + number("SOLIDDRAFT_SCRIPT_ROUNDS").unwrap_or(1) {
        let mut dice = Dice((seed + round * 1000).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut state = part();
        // The part as it was made. Undo goes no further back.
        let mut start = state.doc.undo_depth();
        let (mut wishes, mut undone): (Vec<Wish>, Vec<Wish>) = Default::default();
        let mut did: Vec<String> = Vec::new();
        // A text that runs or waits to is no part of a file.
        let mut runs = false;
        let mut heard = Heard::default();
        for step in 0..24 {
            state.script.write_takes = std::time::Duration::from_millis([0, 20, 120][dice.roll(3)]);
            let say = |state: &AppState, did: &[String]| {
                format!("seed {seed} round {round}: {did:#?}\n{:?}\n{}", sync::said(state), text(state))
            };
            let what = match dice.roll(8) {
                0 => {
                    let done = state.doc.undo_depth() > start && state.doc.undo().is_ok();
                    if done && let Some(wish) = wishes.pop() {
                        undone.push(wish);
                    }
                    format!("undo: {done}")
                }
                1 => {
                    let done = state.doc.redo().is_ok();
                    if done && let Some(wish) = undone.pop() {
                        wishes.push(wish);
                    }
                    format!("redo: {done}")
                }
                2 if dice.roll(2) == 0 => {
                    // Run in the panel, with a text that makes the same part.
                    state.script.panel.draft = format!("{}// Run {step}\n", text(&state));
                    script::panel::run(&mut state);
                    runs = true;
                    "run".to_owned()
                }
                3 if dice.roll(2) == 0 => {
                    let other = boxed();
                    let own = std::mem::replace(&mut state.doc, other);
                    let before = (ids(&state), state.doc.undo_depth());
                    for _ in 0..dice.roll(40) {
                        heard.frame(&mut state);
                    }
                    assert_eq!((ids(&state), state.doc.undo_depth()), before, "{}", did.join("\n"));
                    state.doc = own;
                    "another tab and back".to_owned()
                }
                _ => {
                    let (what, wish) = random_edit(&mut state, &mut dice, step, fillets);
                    if let Some(wish) = wish {
                        wishes.push(wish);
                        undone.clear();
                    }
                    what
                }
            };
            println!("{step}: {what}");
            did.push(what);
            if dice.roll(3) > 0 && step < 23 {
                // Some way into the write.
                for _ in 0..dice.roll(60) {
                    heard.frame(&mut state);
                }
                if !runs && dice.roll(4) == 0 {
                    // Closed and opened, it goes on as the one that stays open does.
                    let mut opened = reopened(&state);
                    settle(&mut opened);
                    heard.settle(&mut state);
                    did.push("save during the write and reopen".into());
                    assert_eq!((ids(&opened), text(&opened)), (ids(&state), text(&state)), "{}", say(&state, &did));
                    similar(&facts(&opened), &facts(&state), &|| say(&state, &did));
                    at_rest(&state, &wishes, &heard, &|| say(&state, &did));
                    (wishes, undone, heard.refused, heard.told) = Default::default();
                }
                continue;
            }
            heard.settle(&mut state);
            runs = false;
            heard.refused.iter().for_each(|why| println!("refused: {why}"));
            at_rest(&state, &wishes, &heard, &|| say(&state, &did));
            (wishes, undone, heard.refused, heard.told) = Default::default();
            did.push("rest".into());
            if dice.roll(5) == 0 {
                let before = (ids(&state), facts(&state));
                state = reopened(&state);
                start = 0;
                assert!(state.doc.model().in_step(), "{}", say(&state, &did));
                assert_eq!((ids(&state), facts(&state)), before);
                did.push("save and reopen".into());
            }
        }
        // Back to the start and forth again. An edit and the one that took it back leave a step
        // between them that no script says until it is gone back to.
        let (end, beyond) = ((ids(&state), facts(&state)), state.doc.model().redo_depth());
        while state.doc.undo_depth() > start {
            state.doc.undo().unwrap();
            heard.settle(&mut state);
        }
        while state.doc.model().redo_depth() > beyond {
            state.doc.redo().unwrap();
            if dice.roll(2) == 0 {
                heard.settle(&mut state);
            }
        }
        heard.settle(&mut state);
        assert_eq!(ids(&state), end.0, "seed {seed} round {round}: {did:#?}");
        similar(&facts(&state), &end.1, &|| format!("there and back, seed {seed} round {round}: {did:#?}"));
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

const SHEET: &str = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 60, height: 40 }] });
part.base_flange({ sketch: 'previous', thickness: 2, radius: 2 });
part.edge_flange({ between: [part.face({ feature: 'Base-Flange1', side: 'top' }), part.face({ feature: 'Base-Flange1', side: 'right' })], length: 20 });
part.sketch({ plane: 'top', offset: 2, shapes: [{ shape: 'circle', center: [-10, 0, 2], diameter: 8 }] });
part.cut({ sketch: 'previous', depth: 10, flip: false, through_all: true });
";

const BODIES: &str = "const wide = size('wide', 40);
part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0], width: wide, height: 30 }] });
part.extrude({ sketch: 'previous', depth: wide / 4, flip: false });
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [wide * 2, 0], width: 20, height: 20 }] });
part.extrude({ sketch: 'previous', depth: 15, flip: false, merge: false });
part.set_value({ name: 'rim', expression: 'wide / 20' });
part.fillet({ edges: part.edges({ feature: 'Boss-Extrude2', along: 'z' }), radius: 2 });
part.drive({ feature: 'Fillet1', parameter: 'radius', expression: 'rim' });
";

#[test]
fn random_edits_of_holes_that_follow_a_height_keep_part_and_script_the_same() {
    random_edits(scripted(FOLLOW), 6, true);
}

#[test]
fn random_edits_of_a_script_written_by_hand_keep_part_and_script_the_same() {
    random_edits(scripted(HAND), 7, false);
}

#[test]
fn random_edits_of_sheet_metal_keep_part_and_script_the_same() {
    random_edits(scripted(SHEET), 8, false);
}

#[test]
fn random_edits_of_two_bodies_with_values_keep_part_and_script_the_same() {
    random_edits(scripted(BODIES), 9, true);
}
