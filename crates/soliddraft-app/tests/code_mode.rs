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

    let eight = ran(&mut state, &FLANGE.replace("bolts: number = 6", "bolts: number = 8"));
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
    tool(&mut block, "chamfer", json!({ "edges": rims, "distance": 1, "other_distance": null }));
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

    let taller = ran(&mut state, &BLOCK.replace("height: number = 40", "height: number = 50"));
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
    let retried = ran(
        &mut state,
        "const edges = part.edges({ feature: 'Plate', side: 'top', along: 'x' });\nfor (const radius of [90, 2]) {\n  try { part.fillet({ edges, radius }); print(radius); break; } catch { print('no'); }\n}",
    );
    assert_eq!(retried["printed"], json!(["no", "2"]));
    assert_eq!(retried["added"].as_array().unwrap().len(), 1);
    let failure = script::run(&mut state.doc, "\npart.edit_extrude({ feature: 'Plate', depth: 1, flip: false });", "")
        .unwrap_err();
    assert_eq!(failure.line, Some(2), "{failure}");
    assert!(failure.message.contains("no longer builds"), "{failure}");
}

#[test]
fn the_assistant_gets_a_card_and_an_mcp_client_a_picture() {
    let mut state = state();
    let caller = Caller::Mcp { client: "test".into() };
    let input = json!({ "script": FLANGE, "summary": "Flange" });
    let out = call_checked(&mut AppTools { state: &mut state }, "run_script", input, &caller);
    assert!(!out.is_error && out.image.is_some_and(|png| png.starts_with("iVBORw0KGgo")), "{}", out.content);
    assert_eq!(state.doc.undo_label(), Some("Run script: Flange"));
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

/// Compares the committed declarations with the command list. Off until the assembly
/// branches that are open now have merged, since each adds commands: then remove
/// `#[ignore]`. `soliddraft script types docs/part-script.d.ts` writes the file.
#[test]
#[ignore = "switched on once the open assembly branches have merged"]
fn the_declarations_match_the_command_list() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/part-script.d.ts");
    let committed = std::fs::read_to_string(path).unwrap();
    assert!(
        committed == script::functions::declarations(),
        "docs/part-script.d.ts is out of date: run `soliddraft script types docs/part-script.d.ts`"
    );
}
