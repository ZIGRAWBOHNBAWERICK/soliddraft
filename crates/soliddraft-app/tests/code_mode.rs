//! Code mode on the agreed parts: C1 the bolted flange, C2 the bearing block and C5 the
//! scripts that must fail. The browser runs the same scripts in `ci/browser-script.mjs`.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::script;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

const FLANGE: &str = include_str!("scripts/c1-flange.ts");
const BLOCK: &str = include_str!("scripts/c2-block.ts");

fn state() -> AppState {
    // The app is its own script engine, and this process is the test runner.
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()))
}

fn ran(state: &mut AppState, source: &str) -> Value {
    script::run(&mut state.doc, source, "").unwrap_or_else(|failure| panic!("{failure}")).0
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

/// Volume and mass as a run reports them, asked by a script that changes nothing.
fn measured(state: &mut AppState) -> (Value, Value) {
    let report = ran(state, "part.measure_part();");
    (report["volume_mm3"].clone(), report["mass_g"].clone())
}

#[test]
fn c1_a_bolted_flange_builds_from_a_loop_as_one_undo_step() {
    let mut state = state();
    let (report, snapshot) = script::run(&mut state.doc, FLANGE, "c1-flange.ts").unwrap();
    assert_eq!(report["volume_mm3"], json!(74_587.69), "{report}");
    let mass = report["mass_g"].as_f64().unwrap();
    assert!((mass - 585.5).abs() < 0.05, "{mass}");
    assert_eq!(report["printed"], json!(["6 bolt holes"]));
    assert_eq!(report["clashes"], json!([]));
    if let Ok(folder) = std::env::var("SOLIDDRAFT_SCRIPT_PICTURES") {
        std::fs::write(std::path::Path::new(&folder).join("c1.png"), snapshot.as_ref().unwrap()).unwrap();
    }
    assert!(snapshot.unwrap().starts_with(b"\x89PNG"));
    assert_eq!((state.doc.undo_depth(), state.doc.undo_label()), (1, Some("Run c1-flange.ts")));

    let eight = ran(&mut state, &FLANGE.replace("\"bolts\", 6", "\"bolts\", 8"));
    assert_eq!(eight["volume_mm3"], json!(73_060.88), "{eight}");
    assert_eq!(state.doc.undo_depth(), 2);
    let holes = tool(&mut state, "model_summary", json!({}))["features"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(holes["holes"], json!(8));

    state.doc.undo().unwrap();
    assert_eq!(measured(&mut state).0, json!(74_587.69));
    state.doc.undo().unwrap();
    assert!(state.doc.features.is_empty());
}

#[test]
fn c1_and_c2_match_the_same_parts_built_by_commands() {
    let mut flange = state();
    let circle = |d: f64| json!([{ "shape": "circle", "center": [0, 0, 0], "diameter": d }]);
    tool(&mut flange, "sketch", json!({ "plane": "top", "shapes": circle(100.0) }));
    tool(&mut flange, "extrude", json!({ "sketch": "Sketch1", "depth": 12, "flip": false }));
    let top = "Boss-Extrude1 · End cap";
    tool(&mut flange, "hole", json!({ "face": top, "points": [[0, 0, 12]], "diameter": 40 }));
    let points: Vec<Value> = (0..6)
        .map(|i| f64::from(i) * std::f64::consts::TAU / 6.0)
        .map(|a| json!([37.5 * a.cos(), 37.5 * a.sin(), 12]))
        .collect();
    tool(&mut flange, "hole", json!({ "face": top, "points": points, "diameter": 9 }));
    tool(&mut flange, "set_material", json!({ "material": "Steel", "density_kg_m3": 7850 }));
    let mut scripted = state();
    ran(&mut scripted, FLANGE);
    assert_eq!(measured(&mut flange), measured(&mut scripted));

    let mut block = state();
    let shape = json!([{ "shape": "rectangle", "center": [0, 0, 0], "width": 100, "height": 60 }]);
    tool(&mut block, "sketch", json!({ "plane": "top", "shapes": shape }));
    tool(&mut block, "extrude", json!({ "sketch": "Sketch1", "depth": 40, "flip": false }));
    let edges = |state: &mut AppState, feature: &str, keep: &dyn Fn(&Value) -> bool| -> Vec<Value> {
        let feature = tool(state, "feature", json!({ "name": feature }));
        let edges = feature["edges"].as_array().unwrap().iter();
        edges.filter(|e| keep(e)).map(|e| e["name"].clone()).collect()
    };
    let upright = edges(&mut block, "Boss-Extrude1", &|e| e["midpoint"][2] == json!(20.0));
    tool(&mut block, "fillet", json!({ "edges": upright, "radius": 6 }));
    let hole = tool(&mut block, "hole", json!({ "face": top, "points": [[0, 0, 40]], "diameter": 30 }));
    let rims = edges(&mut block, hole["made"][0].as_str().unwrap(), &|e| e["midpoint"][2] != json!(20.0));
    tool(&mut block, "chamfer", json!({ "edges": rims, "distance": 1 }));
    let mut scripted = state();
    ran(&mut scripted, BLOCK);
    assert_eq!(measured(&mut block).0, measured(&mut scripted).0);
}

#[test]
fn c2_the_bore_keeps_its_chamfers_when_the_block_grows() {
    let mut state = state();
    let report = ran(&mut state, BLOCK);
    assert_eq!(report["volume_mm3"], json!(210_393.22), "{report}");
    assert_eq!(report["printed"], json!(["2 bore edges"]));

    // The same change made in the app, on the features the script made.
    tool(&mut state, "edit_extrude", json!({ "feature": "Block", "depth": 50, "flip": false }));
    let (grown, _) = measured(&mut state);
    assert_eq!(grown, json!(263_015.61));
    // The same question finds the chamfered bore: two rims at the faces, two at the wall.
    let found = ran(
        &mut state,
        "print(part.edges({ feature: 'Bore' }).length, part.edges({ feature: 'Block', side: 'top', curve: 'circle' }).length);",
    );
    assert_eq!(found["printed"], json!(["2 5"]), "{found}");

    let taller = ran(&mut state, &BLOCK.replace("\"height\", 40", "\"height\", 50"));
    assert_eq!(taller["volume_mm3"], json!(263_015.61), "{taller}");
    assert_eq!(taller["printed"], json!(["2 bore edges"]));
}

#[test]
fn c2_a_pin_too_large_is_reported_as_a_clash() {
    let mut state = state();
    ran(&mut state, BLOCK);
    let report = ran(&mut state, include_str!("scripts/c2-pin.ts"));
    assert_eq!(report["bodies"].as_array().unwrap().len(), 2, "{report}");
    assert_eq!(report["not_compared"], json!([]));
    let clashes = report["clashes"].as_array().unwrap();
    assert_eq!(clashes.len(), 1, "{report}");
    // A ring from 15 to 15.1 mm, less the two chamfers' share of it.
    let shared = clashes[0]["volume_mm3"].as_f64().unwrap();
    assert!((shared - 360.28).abs() < 0.02, "{shared}");
}

#[test]
fn c5_bad_scripts_say_why_and_leave_the_part_and_its_file_alone() {
    let mut state = state();
    let built = ran(&mut state, include_str!("scripts/c4-plate.ts"));
    assert_eq!(built["volume_mm3"], json!(80_360.28), "{built}");
    let folder = std::env::temp_dir().join(format!("soliddraft-code-mode-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("plate.dwprt");
    tool(&mut state, "save", json!({ "path": file }));
    let saved = std::fs::read(&file).unwrap();
    let before = (state.doc.undo_depth(), state.doc.revision(), tool(&mut state, "model_summary", json!({})));

    for (source, line, says) in [
        (include_str!("scripts/c5-fillet.ts"), 2, "radius"),
        (include_str!("scripts/c5-loop.ts"), 3, "ran for more than 5 seconds"),
        (include_str!("scripts/c5-memory.ts"), 4, "more than 64 MB of memory"),
        (include_str!("scripts/c5-network.ts"), 3, "can't use the network"),
        (include_str!("scripts/c5-file.ts"), 3, "can't read or write files"),
    ] {
        let failure = script::run(&mut state.doc, source, "").expect_err(source);
        assert!(failure.message.contains(says), "{failure}");
        assert_eq!(failure.line, Some(line), "{failure}");
        assert_eq!(state.doc.undo_depth(), before.0);
        assert_eq!(state.doc.revision(), before.1);
        assert!(!state.doc.dirty);
        assert_eq!(std::fs::read(&file).unwrap(), saved);
    }
    assert_eq!(tool(&mut state, "model_summary", json!({})), before.2);
    assert_eq!(measured(&mut state).0, json!(80_360.28));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_script_can_catch_a_failed_command_but_not_leave_a_feature_broken() {
    let mut state = state();
    ran(&mut state, include_str!("scripts/c4-plate.ts"));
    let source = "const edges = part.edges({ feature: 'Plate', along: 'z' });
        for (const radius of [90, 3]) {
          try { part.fillet({ edges, radius }); print(radius); break; } catch { print('no'); }
        }";
    let retried = ran(&mut state, source);
    assert_eq!(retried["printed"], json!(["no", "3"]));
    assert_eq!(retried["added"], json!(["Fillet2"]));
    let failure = script::run(&mut state.doc, "\npart.delete_feature({ feature: 'Cut-Extrude1' });", "").unwrap_err();
    assert_eq!(failure.line, Some(2), "{failure}");
    assert!(failure.message.contains("Fillet1 no longer builds"), "{failure}");
}

#[test]
fn sizes_make_named_values_within_their_limits() {
    let mut state = state();
    let report = ran(&mut state, FLANGE);
    let bolts = json!({ "name": "bolts", "value": 6, "min": 3, "max": 12, "label": "Bolt holes", "line": 2 });
    assert_eq!(report["sizes"], json!([bolts]), "{report}");
    let values = tool(&mut state, "model_summary", json!({}))["values"].clone();
    assert!(values.as_array().unwrap().iter().any(|v| v["name"] == "bolts"), "{values}");

    let before = (state.doc.undo_depth(), state.doc.features.len());
    for (source, line, says) in [
        (FLANGE.replace("\"bolts\", 6", "\"bolts\", 20"), 2, "Bolt holes must be between 3 and 12, not 20."),
        ("\nsize('wall', 1, { min: 2 });".into(), 2, "wall must be at least 2, not 1."),
        ("size('wall', 1, { max: 0.5 });".into(), 1, "wall must be at most 0.5, not 1."),
        ("size('wall', 1, { min: 3, max: 2 });".into(), 1, "wrong way round"),
        ("size('wall', 1);\nsize('wall', 2);".into(), 2, "declared twice"),
        ("size('wall', 1 + 1);".into(), 1, "Write a size's name and number in the call itself"),
        ("globalThis['size']('wall', 1);".into(), 1, "Write a size's name and number in the call itself"),
        ("size('wall', 40, { min: NaN, max: 50 });".into(), 1, "The min of a size must be a number"),
        ("size('wall', 40, { max: Infinity });".into(), 1, "The max of a size must be a number"),
        (
            "part.start_over();\npart.set_material({ material: 'Steel', density_kg_m3: 7850 });\nsize('wall', 1);"
                .into(),
            3,
            "at the top of the script",
        ),
        ("version(2);\nsize('wall', 1);".into(), 1, "Update SolidDraft to run it."),
        ("size('wall', 1);\nversion(1);".into(), 2, "Put version(1) on the script's first line"),
    ] {
        let failure = script::run(&mut state.doc, &source, "").expect_err(&source);
        assert!(failure.message.contains(says), "{source}: {failure}");
        assert_eq!(failure.line, Some(line), "{source}: {failure}");
        assert_eq!((state.doc.undo_depth(), state.doc.features.len()), before);
    }
    assert_eq!(ran(&mut state, "version(1);\nprint(size('wall', -2.5));")["printed"], json!(["-2.5"]));
}

/// The last digit binary arithmetic leaves behind changes nothing a script asks for: a
/// drill point of 118 degrees, a whole turn, and a size at its limit and among its choices.
#[test]
fn a_number_a_script_works_out_is_read_as_the_one_it_meant() {
    let script = |limit: &str, tip: &str, turn: &str| {
        format!(
            "size('wall', 0.3, {{ choices: [{limit}], min: {limit}, max: {limit} }});
part.sketch({{ plane: 'top', shapes: [{{ shape: 'rectangle', center: [0, 0, 0], width: 60, height: 40 }}] }});
part.extrude({{ sketch: 'previous', depth: 20, flip: false }});
part.hole({{ face: part.face({{ feature: 'Boss-Extrude1', side: 'top' }}), points: [[0, 0, 20]], diameter: 6,
    depth: 12, tip_angle: {tip} }});
part.sketch({{ plane: 'front', shapes: [{{ shape: 'rectangle', center: [80, 0, 10], width: 10, height: 10 }}] }});
part.revolve({{ sketch: 'previous', axis_origin: [0, 0, 0], axis_direction: [0, 0, 1], angle_deg: {turn}, merge: false }});"
        )
    };
    let typed = ran(&mut state(), &script("0.3", "118", "360"));
    let worked =
        ran(&mut state(), &script("0.1 * 3", "118 * Math.PI / 180 / (Math.PI / 180)", "360 * (1 + Number.EPSILON)"));
    assert_eq!(worked["volume_mm3"], typed["volume_mm3"], "{worked}");
}

#[test]
fn starting_over_leaves_nothing_of_the_part_before() {
    let mut state = state();
    ran(&mut state, FLANGE);
    let plate = ran(&mut state, include_str!("scripts/c4-plate.ts"));
    assert_eq!((&plate["volume_mm3"], &plate["mass_g"]), (&json!(80_360.28), &Value::Null), "{plate}");
    assert!(state.doc.features.iter().all(|f| !f.via_assistant));
    state.doc.undo().unwrap();
    assert_eq!(measured(&mut state).0, json!(74_587.69));
}

#[test]
fn the_assistant_gets_a_card_and_an_mcp_client_a_picture() {
    let mut state = state();
    let caller = Caller::Mcp { client: "test".into() };
    let input = json!({ "script": FLANGE, "summary": "Flange" });
    let out = call_checked(&mut AppTools { state: &mut state }, "run_script", input, &caller);
    assert!(!out.is_error && out.image.is_some_and(|png| png.starts_with("iVBORw0KGgo")), "{}", out.content);
    assert_eq!(state.doc.undo_label(), Some("Run script: Flange"));
    // The same tool declares functions, and refuses to do both or neither.
    let declared = tool(&mut state, "run_script", json!({ "functions": ["hole"] }));
    assert!(declared["functions"].as_str().unwrap().contains("hole(input: {"), "{declared}");
    for input in [json!({}), json!({ "script": "print(1);", "functions": [] })] {
        assert!(call_checked(&mut AppTools { state: &mut state }, "run_script", input, &caller).is_error);
    }
    let refused =
        call_checked(&mut AppTools { state: &mut state }, "run_script", json!({ "script": "\nfetch('x')" }), &caller);
    assert!(
        refused.is_error
            && refused.content.starts_with("Line 2: ")
            && refused.content.ends_with("The part is unchanged.")
    );

    use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
    let (mut doc, mut book) = (Document::new("Part1", soliddraft_app::startup::kernel()), ProposalBook::default());
    let assistant = Caller::Assistant { prompt: "a flange".into(), model: "test".into() };
    let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Assistant, drawing: None };
    let card = call_checked(&mut tools, "run_script", json!({ "script": FLANGE }), &assistant);
    let card: Value = serde_json::from_str(&card.content).unwrap();
    assert_eq!((&card["status"], &card["volume_mm3"]), (&json!("pending"), &json!(74_587.69)));
    assert!(doc.features.is_empty());
    book.apply(&mut doc, card["proposal_id"].as_str().unwrap()).unwrap();
    assert_eq!((doc.features.len(), doc.undo_depth()), (4, 1));
}

/// A plate 60 by 40 by 10 called Plate, from nothing.
const PLATE: &str = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 60, height: 40 }] });
part.rename({ feature: part.extrude({ sketch: 'previous', depth: 10, flip: false }).feature!, name: 'Plate' });
";

/// Runs a script beside the window, as Run script does, and waits for what it came to.
fn beside(state: &mut AppState, source: &str) -> Value {
    script::start(state, "test.ts", source);
    finish(state)
}

fn finish(state: &mut AppState) -> Value {
    while script::poll(state) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    state.script.last.take().expect("the script came to something")
}

fn assistant(script: &str, summary: &str) -> (Caller, Value) {
    (
        Caller::Assistant { prompt: "do it".into(), model: "test".into() },
        json!({ "script": script, "summary": summary }),
    )
}

#[test]
fn a_script_card_is_refused_once_the_part_has_changed() {
    use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
    let changes: [(&str, &str); 3] = [
        (
            "part.start_over();",
            "part.sketch({ plane: 'top', shapes: [{ shape: 'circle', center: [0, 0, 0], diameter: 5 }] });",
        ),
        (
            "part.fillet({ edges: part.edges({ feature: 'Plate', along: 'z' }), radius: 3 });",
            "part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 80, height: 8 }] });
             part.cut({ sketch: 'previous', through_all: true, depth: 1, flip: true });",
        ),
        // One that rebuilds nothing.
        (
            "part.set_material({ material: 'A', density_kg_m3: 7850 });",
            "part.set_material({ material: 'B', density_kg_m3: 2700 });",
        ),
    ];
    for (proposed, change) in changes {
        let mut state = state();
        ran(&mut state, PLATE);
        let mut book = ProposalBook::default();
        let (caller, input) = assistant(proposed, "");
        let mut tools =
            CommandTools { doc: &mut state.doc, book: &mut book, surface: Surface::Assistant, drawing: None };
        let card = call_checked(&mut tools, "run_script", input, &caller);
        assert!(!card.is_error, "{}", card.content);
        ran(&mut state, change);
        let before = (tool(&mut state, "model_summary", json!({})), state.doc.undo_depth());
        let refused = book.apply(&mut state.doc, "P1").unwrap_err();
        assert!(refused.contains("P1 is out of date"), "{refused}");
        assert_eq!((tool(&mut state, "model_summary", json!({})), state.doc.undo_depth()), before);
        assert!(book.get("P1").unwrap().pending());
    }
}

#[test]
fn each_piece_of_a_split_face_has_its_own_name() {
    let mut state = state();
    let slot = "part.sketch({ plane: part.face({ feature: 'Plate', side: 'top' }), shapes: [{ shape: 'rectangle', center: [0, 0, 10], width: 10, height: 60 }] });
part.cut({ sketch: 'previous', through_all: false, depth: 4, flip: false });
const pieces = part.faces({ feature: 'Plate', side: 'top' });
print(pieces.join('|'));
const around = pieces.map((face) => part.edges({ face }));
print(around.map((edges) => edges.length).join(), new Set(around.flat()).size);
";
    let split = ran(&mut state, &format!("{PLATE}{slot}"));
    assert_eq!(split["printed"], json!(["Plate · End cap|Plate · End cap (2)", "4,4 8"]), "{split}");
    let why = script::run(&mut state.doc, "part.face({ feature: 'Plate', side: 'top' });", "").unwrap_err();
    assert!(why.message.ends_with("Plate · End cap, Plate · End cap (2)."), "{why}");
    // What a command does to the second piece happens on the second piece.
    let volume = split["volume_mm3"].as_f64().unwrap();
    let second = ran(
        &mut state,
        "const second = () => part.faces({ feature: 'Plate', side: 'top' })[1];
const x = () => part.feature({ name: 'Plate' }).faces.find((face) => face.name === second())!.centroid![0];
part.fillet({ edges: part.edges({ face: second(), along: 'y' }), radius: 1 });
print(x());
part.sketch({ plane: second(), shapes: [{ shape: 'circle', center: [x(), 0, 10], diameter: 6 }] });
part.cut({ sketch: 'previous', through_all: false, depth: 2, flip: false });",
    );
    assert_eq!(second["printed"], json!(["-17.5"]), "{second}");
    // Two edges 40 mm long lose a corner of radius 1, and the pocket is 2 mm deep.
    let taken = 80.0 * (1.0 - std::f64::consts::FRAC_PI_4) + std::f64::consts::PI * 9.0 * 2.0;
    assert!((volume - second["volume_mm3"].as_f64().unwrap() - taken).abs() < 0.02, "{second}");
}

#[test]
fn a_line_across_a_flat_face_is_one_of_its_edges() {
    let mut state = state();
    let source = format!(
        "{PLATE}part.imprint({{ path: {{ start: [0, -30, 10], end: [0, 30, 10] }}, direction: [0, 0, -1], faces: ['Plate · End cap'] }});
print(part.edges({{ side: 'top' }}).length, part.faces({{ side: 'top' }}).map((face) => part.edges({{ face }}).length).join());
print(part.edges({{ side: 'top', along: 'y' }}).length);"
    );
    let report = ran(&mut state, &source);
    assert_eq!(report["printed"], json!(["7 4,4", "3"]), "{report}");
}

#[test]
fn starting_over_takes_every_material_and_every_body_with_it() {
    let mut state = state();
    let cube = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 10, height: 10 }] });
part.extrude({ sketch: 'previous', depth: 10, flip: false });
";
    ran(&mut state, &format!("{cube}part.set_material({{ material: 'A', density_kg_m3: 7850, body: 'Solid body' }});"));
    let second = ran(&mut state, &format!("{cube}part.set_material({{ material: 'B', density_kg_m3: 2700 }});"));
    assert_eq!((&second["mass_g"], &second["bodies"][0]["material"]), (&json!(2.7), &json!("B")), "{second}");

    // The same script names its bodies the same way each time.
    let two = format!(
        "{cube}part.sketch({{ plane: 'top', shapes: [{{ shape: 'circle', center: [40, 0, 0], diameter: 10 }}] }});
part.extrude({{ sketch: 'previous', depth: 5, flip: false, merge: false }});
part.set_material({{ material: 'C', density_kg_m3: 1000, body: 'Body 2' }});"
    );
    for _ in 0..3 {
        let report = ran(&mut state, &two);
        let names: Vec<&str> = report["bodies"].as_array().unwrap().iter().filter_map(|b| b["name"].as_str()).collect();
        assert_eq!(names, ["Body 1", "Body 2"], "{report}");
    }
    // Undo brings the bodies back, and a name the user gave one stays with it.
    state.doc.undo().unwrap();
    assert_eq!(state.doc.model().live_bodies().len(), 2);
    state.doc.set_body_name(1, "Pin");
    assert_eq!(ran(&mut state, &two)["bodies"][1]["name"], json!("Pin"));
}

#[test]
fn a_command_that_failed_leaves_no_gap_in_the_body_names() {
    let mut state = state();
    let source = format!(
        "{PLATE}part.sketch({{ plane: 'top', shapes: [{{ shape: 'circle', center: [100, 0, 0], diameter: 10 }}] }});
let failed = false;
try {{ part.extrude({{ sketch: 'previous', depth: 5, flip: false, merge: false, up_to_next: true }}); }} catch {{ failed = true; }}
part.extrude({{ sketch: 'previous', depth: 5, flip: false, merge: false }});
part.set_material({{ material: 'C', density_kg_m3: 1000, body: part.measure_part().bodies.at(-1)!.name }});
print(failed);"
    );
    let report = ran(&mut state, &source);
    assert_eq!(report["printed"], json!(["true"]), "{report}");
    assert_eq!(report["bodies"][1]["name"], json!("Body 2"), "{report}");
    assert_eq!(measured(&mut state).0, report["volume_mm3"]);
}

#[test]
fn a_script_reads_the_part_an_edit_is_still_building() {
    use soliddraft_app::document::{Command, FeatureKind};
    let mut state = state();
    ran(&mut state, PLATE);
    let plate = state.doc.features.iter().find(|f| f.name == "Plate").unwrap();
    let FeatureKind::Extrude(mut params) = plate.kind.clone() else { panic!("the plate is an extrude") };
    params.depth = 50.0;
    state.doc.apply_interactive(Command::EditExtrude { id: plate.id, params }).unwrap();
    assert!(state.doc.model().is_dirty(), "the edit is still building");
    let report = ran(&mut state, "print(part.measure_part().volume_mm3);");
    assert_eq!((&report["printed"], &report["volume_mm3"]), (&json!(["120000"]), &json!(120_000.0)), "{report}");
}

#[test]
fn an_edge_of_any_body_names_its_faces() {
    let mut state = state();
    ran(&mut state, BLOCK);
    ran(&mut state, include_str!("scripts/c2-pin.ts"));
    let source = "for (const name of ['Block', part.model_summary().features.at(-1)!.name]) {
  const { faces, edges } = part.feature({ name });
  print(edges.length > 0 && edges.every((edge) => edge.faces.length > 0), faces.some((face) => face.surface === 'cylinder'));
}";
    let report = ran(&mut state, source);
    assert_eq!(report["printed"][1], json!("true true"), "{report}");
    assert!(report["printed"][0].as_str().unwrap().starts_with("true"), "{report}");
}

#[test]
fn a_script_beside_the_window_applies_is_cancelled_or_finds_the_part_changed() {
    let mut state = state();
    let report = beside(&mut state, FLANGE);
    assert_eq!(report["volume_mm3"], json!(74_587.69), "{report}");
    assert_eq!((state.doc.undo_depth(), state.doc.undo_label()), (1, Some("Run test.ts")));

    // Built-in functions that never end are stopped like any loop.
    let endless = "part.measure_part();\nnew Array(4294967295).sort();";
    let began = std::time::Instant::now();
    let report = beside(&mut state, endless);
    assert!(report["failed"].as_str().unwrap().contains("ran for more than 5 seconds"), "{report}");
    assert!(began.elapsed() < std::time::Duration::from_secs(20), "{:?}", began.elapsed());

    script::start(&mut state, "test.ts", endless);
    assert!(script::poll(&mut state));
    script::start(&mut state, "second.ts", FLANGE);
    let report = state.script.last.take().unwrap();
    assert!(report["failed"].as_str().unwrap().contains("still running"), "{report}");
    ran(&mut state, "part.rename({ feature: part.model_summary().features[1].name, name: 'Disc 2' });");
    let report = finish(&mut state);
    assert!(report["failed"].as_str().unwrap().contains("The part changed"), "{report}");
    assert_eq!(state.doc.undo_depth(), 2);
}

#[test]
fn the_assistants_script_runs_beside_the_window_and_stops_with_its_answer() {
    use soliddraft_app::chat::ChatState;
    use soliddraft_assistant::{MockProvider, MockTurn};
    let mut state = state();
    let turns = |script: &str| {
        let provider = MockProvider::new(vec![
            MockTurn::tools(
                "",
                vec![("run_script", json!({ "functions": ["hole"] })), ("run_script", json!({ "script": script }))],
            ),
            MockTurn::text("Done."),
        ]);
        ChatState::connected(std::sync::Arc::new(provider))
    };
    state.chat = turns(FLANGE);
    state.chat.draft = "a flange".into();
    state.send_chat();
    state.wait_assistant();
    assert!(state.doc.features.is_empty());
    state.apply_proposal("P1");
    assert_eq!((measured(&mut state).0, state.doc.undo_depth()), (json!(74_587.69), 1));

    state.chat = turns("new Array(4294967295).sort();");
    state.chat.draft = "never".into();
    state.send_chat();
    while !script::poll(&mut state) {
        state.poll_assistant();
    }
    state.stop_chat();
    assert!(!state.chat.busy() && !script::poll(&mut state));
}

#[test]
fn a_deep_script_is_refused_and_the_app_goes_on() {
    let mut state = state();
    ran(&mut state, PLATE);
    let deep = format!("const a = {}1{};", "(".repeat(2000), ")".repeat(2000));
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state: &mut state }, "run_script", json!({ "script": deep }), &caller);
    assert!(out.is_error && out.content.starts_with("Line 1: This is nested too deeply"), "{}", out.content);
    assert_eq!(measured(&mut state).0, json!(24_000.0));
}

/// A part made of sheet metal, folded and unfolded by a script.
#[test]
fn a_script_folds_a_sheet_and_reads_its_flat_pattern() {
    let mut state = state();
    let source = "part.start_over();
part.sketch({ plane: 'top', shapes: [{ shape: 'rectangle', center: [0, 0, 0], width: 60, height: 40 }] });
const flange = part.base_flange({ sketch: 'previous', thickness: 2, radius: 2 }).feature!;
const [top, right] = (['top', 'right'] as const).map((side) => part.face({ feature: flange, side }));
part.edge_flange({ between: [top, right], length: 20 });
const { bends, holes, thickness, size: across } = part.flat_pattern();
print(bends.length, holes.length, bends[0].angle, thickness, across.map((s) => s.toFixed(2)).join('x'));";
    let report = ran(&mut state, source);
    // Two outside lengths of 60 and 20, less 4 at each side of the corner, plus the bend at K 0.44.
    let flat = 60.0 + 20.0 - 8.0 + std::f64::consts::FRAC_PI_2 * (2.0 + 0.44 * 2.0);
    assert_eq!(report["printed"], json!([format!("1 0 90 2 {flat:.2}x40.00")]), "{report}");
}

/// Compares the committed declarations with the command list.
/// `soliddraft script types crates/soliddraft-app/tests/scripts/part.d.ts` writes the file.
#[test]
fn the_declarations_match_the_command_list() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scripts/part.d.ts");
    let committed = std::fs::read_to_string(path).unwrap();
    for line in script::functions::declarations().split('\n') {
        eprintln!("DTS|{line}");
    }
    assert!(
        committed == script::functions::declarations(),
        "part.d.ts is out of date: run `soliddraft script types crates/soliddraft-app/tests/scripts/part.d.ts`"
    );
}

#[test]
fn a_run_on_an_approximate_part_says_its_numbers_are_estimates() {
    use soliddraft_kernel_api::{Extrude, Kernel, OpTag, Plane, Profile, StepOptions};

    // A disc with one rim vertex 0.1 mm off its rim opens within tolerances.
    let kernel = soliddraft_kernel_catallax::CatallaxKernel::new();
    let circle = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
    let profile = kernel.create_body_from_profile(&OpTag::new("p"), &circle).unwrap().body;
    let extrude = Extrude { distance: 6.0, direction: None };
    let exact = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
    let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
    let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
    assert_ne!(moved, step);
    let path = std::env::temp_dir().join(format!("soliddraft-run-estimate-{}.step", std::process::id()));
    std::fs::write(&path, moved).unwrap();

    let mut state = state();
    let preview = tool(&mut state, "preview_import", json!({ "path": path }));
    tool(&mut state, "import_step", json!({ "path": path, "preview_token": preview["token"] }));
    let report = ran(&mut state, "part.measure_part();");
    let said = report["estimate"].as_str().unwrap_or_default();
    assert!(said.starts_with("estimate"), "{report}");
    assert_eq!(report["bodies"][0]["estimate"], said, "{report}");
    std::fs::remove_file(path).unwrap();
}
