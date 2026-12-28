//! Plastic part tools in the app: the agreed housing from a script and changed by commands, a
//! lid with its lip and hooks, and the forms and the draft check as a user works them. The
//! browser makes the same housing in `ci/browser-script.mjs`.

#[path = "support/ui.rs"]
mod ribbon;

use std::f64::consts::PI;

use egui_kittest::kittest::Queryable;
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Document, Selection};
use soliddraft_app::script;
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

const HOUSING: &str = include_str!("scripts/moulded-housing.ts");

fn state() -> AppState {
    // The app is its own script engine, and this process is the test runner.
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()))
}

fn tried(state: &mut AppState, name: &str, input: Value) -> Result<Value, String> {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    tried(state, name, input).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn volume(doc: &Document) -> f64 {
    let kernel = doc.kernel();
    doc.model().live_bodies().iter().map(|(_, body)| kernel.mass_properties(*body).unwrap().volume.without_mark()).sum()
}

#[track_caller]
fn assert_volume(doc: &Document, wanted: f64) {
    let got = volume(doc);
    assert!((got - wanted).abs() < 0.005, "{got}, not {wanted}");
}

/// The integral of a section over its height, exact for sections that lean evenly.
fn over(h: f64, section: impl Fn(f64) -> f64) -> f64 {
    h / 6.0 * (section(0.0) + 4.0 * section(h / 2.0) + section(h))
}

fn cone(d: f64, h: f64, draft: f64) -> f64 {
    let t = draft.to_radians().tan();
    over(h, |z| PI * (d / 2.0 - t * z).powi(2))
}

/// The volume of the agreed housing at 1° with another wall, rib and boss hole.
fn housing(wall: f64, rib: f64, hole: f64) -> f64 {
    let t = 1f64.to_radians().tan();
    // A rounded rectangle, moved in by what the draft takes at `z`.
    let inside = |z: f64, by: f64| {
        let r = 6.0 - by - t * z;
        (100.0 - 2.0 * (by + t * z)) * (60.0 - 2.0 * (by + t * z)) - (4.0 - PI) * r * r
    };
    let depth = 25.0 - wall;
    let shell = over(25.0, |z| inside(z, 0.0)) - over(depth, |z| inside(z, wall));
    let bore = if hole > 0.0 { cone(hole, 12.0, 1.0) } else { 0.0 };
    // The rib grows longer as the walls open above the floor.
    let rib = over(12.0, |h| (rib - 2.0 * t * h) * (60.0 - 2.0 * (wall + t * (depth - h))));
    shell + 4.0 * (cone(6.0, 15.0, 1.0) - bore) + rib
}

#[test]
fn the_agreed_housing_is_scripted_checked_and_changed() {
    let mut state = state();
    script::run(&mut state.doc, HOUSING, "").unwrap_or_else(|failure| panic!("{failure}"));
    assert_volume(&state.doc, 27_591.71);

    let check = tool(&mut state, "draft_check", json!({}));
    assert_eq!((&check["sloped_faces"], &check["passed"], &check["listed"]), (&json!(26), &json!(26), &json!([])));
    let check = tool(&mut state, "draft_check", json!({ "angle": 1.5 }));
    assert_eq!(check["listed"].as_array().unwrap().len(), 26, "{check}");
    assert!(check["summary"].as_str().unwrap().contains("It does not tell which way they lean"), "{check}");
    assert!(check["not_checked"].as_str().unwrap().contains("not which way"), "{check}");
    let part = tool(&mut state, "measure_entity", json!({ "entity": "part", "quantity": "draft" }));
    assert_eq!(part["passed"], 26);
    let boss = tool(&mut state, "measure_entity", json!({ "entity": "Boss1 · Wall", "quantity": "draft" }));
    assert_eq!(boss["draft_deg"], 1.0, "{boss}");

    // One command changes every slope, and the script says it.
    tool(&mut state, "parting_plane", json!({ "draft": 2 }));
    assert_volume(&state.doc, 27_029.56);
    let said = state.doc.model().script().unwrap().source.clone();
    assert!(said.contains("size(\"draft\", 2"), "{said}");
    tool(&mut state, "undo", json!({}));
    assert_volume(&state.doc, 27_591.71);

    // A thicker wall makes a smaller cavity and a thicker rib. Then the rib and the bosses are
    // changed by themselves.
    assert_volume(&state.doc, housing(2.0, 1.2, 2.5));
    tool(&mut state, "parting_plane", json!({ "wall": 3 }));
    assert_volume(&state.doc, housing(3.0, 1.8, 2.5));
    tool(&mut state, "rib", json!({ "feature": "Rib1", "thickness": 1.5, "draft": 1 }));
    assert_volume(&state.doc, housing(3.0, 1.5, 2.5));
    tool(&mut state, "boss", json!({ "feature": "Boss1", "plain": true }));
    assert_volume(&state.doc, housing(3.0, 1.5, 0.0));

    let path = std::env::temp_dir().join(format!("soliddraft-housing-{}.step", std::process::id()));
    tool(&mut state, "export_step", json!({ "path": path }));
    assert!(std::fs::read_to_string(&path).unwrap().contains("CONICAL_SURFACE"));
    std::fs::remove_file(&path).unwrap();

    // Each command says what is missing.
    for (name, input, wanted) in [
        ("rib", json!({ "from": [0, 0], "to": [5, 0], "height": 4 }), "Say where it stands"),
        ("boss", json!({ "start": "parting", "points": [[0, 0]], "diameter": 5 }), "missing `height`"),
        ("lip", json!({ "start": "parting", "width": 1, "height": 1 }), "name a flat face"),
        ("snap_hook", json!({ "feature": "Rib1", "length": 5 }), "Rib1 is not a snap hook"),
    ] {
        let why = tried(&mut state, name, input).unwrap_err();
        assert!(why.contains(wanted), "{name}: {why}");
    }
}

#[test]
fn an_edit_goes_into_the_line_that_says_it_last() {
    let mut state = state();
    let source = r#"part.parting_plane({ plane: "top" });
part.parting_plane({ draft: 2 });
part.sketch({ plane: "top", shapes: [{ shape: "rectangle", center: [0, 0, 0], width: 40, height: 40 }] });
part.extrude({ sketch: "previous", depth: 5, flip: false });
const top = part.face({ feature: "Boss-Extrude1", side: "top" });
part.boss({ start: top, points: [[0, 0]], diameter: 6, height: 8 });
part.boss({ feature: "Boss1", height: 9 });
"#;
    script::run(&mut state.doc, source, "").unwrap_or_else(|failure| panic!("{failure}"));
    assert_volume(&state.doc, 8000.0 + cone(6.0, 9.0, 2.0));
    tool(&mut state, "boss", json!({ "feature": "Boss1", "height": 7, "diameter": 5 }));
    tool(&mut state, "parting_plane", json!({ "draft": 3 }));
    assert_volume(&state.doc, 8000.0 + cone(5.0, 7.0, 3.0));
    let edited = source.replace("diameter: 6", "diameter: 5").replace("height: 9", "height: 7");
    assert_eq!(state.doc.model().script().unwrap().source, edited.replace("draft: 2", "draft: 3"));
}

#[test]
fn a_lid_is_made_by_commands_and_written_as_a_script() {
    let mut state = state();
    let why = tried(&mut state, "rib", json!({ "start": "parting", "from": [0, 0], "to": [5, 0], "height": 4 }));
    assert!(why.unwrap_err().contains("parting_plane"));
    tool(&mut state, "parting_plane", json!({}));
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 100, "height": 60 });
    tool(&mut state, "sketch", json!({ "plane": "Parting-Plane1", "shapes": [shape] }));
    tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 2, "flip": true, "taper": 1 }));
    let inner = "Boss-Extrude1 · Start cap";
    tool(&mut state, "lip", json!({ "start": inner, "width": 1, "height": 1.5 }));
    let t = 1f64.to_radians().tan();
    let plate = over(2.0, |z| (100.0 - 2.0 * t * z) * (60.0 - 2.0 * t * z));
    let ring = over(1.5, |z| (95.8 - 2.0 * t * z) * (55.8 - 2.0 * t * z) - (93.8 + 2.0 * t * z) * (53.8 + 2.0 * t * z));
    assert_volume(&state.doc, plate + ring);

    let places = json!([{ "point": [20, 27.3], "angle": 90 }, { "point": [-20, -27.3], "angle": -90 }]);
    let hook = json!({ "start": inner, "places": places, "width": 6, "thickness": 1.2, "length": 8, "catch": 0.6 });
    tool(&mut state, "snap_hook", hook);
    let hook = tool(&mut state, "feature", json!({ "name": "Snap-Hook1" }));
    assert_eq!(hook["strain_percent"], 1.6875, "{hook}");
    let check = tool(&mut state, "draft_check", json!({}));
    let listed: Vec<&str> = check["listed"].as_array().unwrap().iter().map(|f| f["face"].as_str().unwrap()).collect();
    assert_eq!(listed, ["Snap-Hook1 · Catch", "Snap-Hook1 · Catch 2"], "{check}");

    // Written as a script, it makes the same part with the same commands.
    let (made, kinds) = (volume(&state.doc), state.doc.model().features().to_vec());
    let source = script::save_as_script(&mut state.doc).unwrap();
    for command in ["part.parting_plane(", "part.lip(", "part.snap_hook("] {
        assert!(source.contains(command), "{source}");
    }
    let mut again = Document::new("Again", soliddraft_app::startup::kernel());
    script::run(&mut again, &source, "").unwrap_or_else(|failure| panic!("{failure}\n{source}"));
    assert!((volume(&again) - made).abs() < 1e-6);
    let same = again.model().features().iter().zip(&kinds).all(|(a, b)| (&a.name, &a.kind) == (&b.name, &b.kind));
    assert!(same, "{source}");
}

#[test]
fn an_edit_turns_a_feature_round_and_takes_a_size_back() {
    let mut state = state();
    tool(&mut state, "parting_plane", json!({}));
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    tool(&mut state, "sketch", json!({ "plane": "Parting-Plane1", "shapes": [shape] }));
    tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": true }));
    tool(&mut state, "boss", json!({ "start": "parting", "points": [[0, 0]], "diameter": 6, "height": 8 }));
    let (block, post) = (16_000.0, cone(6.0, 8.0, 1.0));
    assert_volume(&state.doc, block + post);

    // Turned round it lies in the block. Naming the plane again leaves it as it is.
    for (input, wanted) in [
        (json!({ "flip": true }), block),
        (json!({ "start": "parting" }), block),
        (json!({ "height": 8 }), block),
        (json!({ "flip": false }), block + post),
        (json!({ "start": "parting", "flip": true }), block),
        (json!({ "flip": false }), block + post),
    ] {
        let mut line = json!({ "feature": "Boss1" });
        line.as_object_mut().unwrap().extend(input.as_object().unwrap().clone());
        tool(&mut state, "boss", line);
        assert_volume(&state.doc, wanted);
    }
    let top = "Boss-Extrude1 · Start cap";
    let why = tried(&mut state, "boss", json!({ "feature": "Boss1", "start": top, "flip": true })).unwrap_err();
    assert!(why.contains("on the parting plane"), "{why}");
    let line = json!({ "start": top, "from": [-12, 5], "to": [12, 5], "height": 4 });
    tool(&mut state, "rib", line);
    let why = tried(&mut state, "rib", json!({ "feature": "Rib1", "flip": true })).unwrap_err();
    assert!(why.contains("on the parting plane"), "{why}");

    // A lip's own inset, and back to the wall's.
    tool(&mut state, "lip", json!({ "start": top, "width": 1, "height": 1, "inset": 4 }));
    let own = volume(&state.doc);
    assert_eq!(tool(&mut state, "feature", json!({ "name": "Lip1" }))["inset"], 4.0);
    let both = json!({ "feature": "Lip1", "inset": 4, "wall_inset": true });
    assert!(tried(&mut state, "lip", both).unwrap_err().contains("not both"));
    tool(&mut state, "lip", json!({ "feature": "Lip1", "wall_inset": true }));
    assert!(tool(&mut state, "feature", json!({ "name": "Lip1" }))["inset"].is_null());
    assert!(volume(&state.doc) > own, "a ring further out is longer");

    let copies = json!({ "direction": [1, 0, 0], "spacing": 5, "count": 2, "source": "Boss1" });
    assert!(
        tried(&mut state, "linear_pattern", copies)
            .unwrap_err()
            .contains("Boss1 is a plastic part feature and cannot be patterned")
    );
}

fn press(app: &mut App, command: &str) {
    let tile = ribbon::reveal_command(app, command);
    assert!(tile.enabled, "{command} is off");
    ribbon::click_at(app, tile.rect.center());
    app.run_steps(8);
}

fn ok(app: &mut App) {
    let panel = ribbon::feature_panel(app);
    ribbon::click_button(app, "OK", panel);
    app.run_steps(8);
    let editor = app.state().state.editor.as_ref();
    assert!(editor.is_none(), "the form stayed open: {:?}", editor.and_then(|e| e.refusal().or(e.error.as_deref())));
}

fn set(app: &mut App, field: &str, value: &str) {
    app.get_by_label(field).scroll_to_me();
    app.run_steps(24);
    ribbon::type_field(app, field, value);
}

fn tick(app: &mut App, label: &str) {
    app.get_by_label(label).scroll_to_me();
    app.run_steps(24);
    app.get_by_label(label).click();
    app.run_steps(8);
}

fn edit(app: &mut App, name: &str) {
    let state = &mut app.state_mut().state;
    let id = state.doc.features.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).id;
    state.push(AppAction::Select(Some(Selection::Feature(id))));
    app.run_steps(4);
    ribbon::run_command(app, "edit_feature");
}

#[test]
fn a_boss_and_a_rib_are_placed_changed_and_checked_in_the_window() {
    let case = ribbon::case("plastic-parts");
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        assert!(!ribbon::reveal_command(app, "boss").enabled, "no parting plane to build from");
        press(app, "parting_plane");
        set(app, "Draft value", "2");
        case.frame(app, "parting-plane-form");
        ok(app);

        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        press(app, "boss");
        ok_is_refused(app, "Click the flat face");
        ribbon::click_world(app, glam::vec3(15.0, 10.0, 20.0));
        set(app, "Diameter value", "8");
        tick(app, "Screw hole");
        app.run_steps(8);
        assert!(app.state().state.preview_body().is_some(), "the boss previews");
        case.frame(app, "boss-form");
        ok(app);
        let boss = |draft: f64| cone(8.0, 10.0, draft) - cone(3.2, 8.0, draft);
        assert_volume(&app.state().state.doc, 48_000.0 + boss(2.0));

        // With no wall to run into, the rib stops as drawn, with drafted ends.
        press(app, "rib");
        ribbon::click_world(app, glam::vec3(-12.0, -8.0, 20.0));
        case.frame(app, "rib-form");
        ok(app);
        let rib = |draft: f64, foot: f64| {
            let t = draft.to_radians().tan();
            over(10.0, |z| (foot - 2.0 * t * z) * (20.0 - 2.0 * t * z))
        };
        assert_volume(&app.state().state.doc, 48_000.0 + boss(2.0) + rib(2.0, 1.2));

        // The part's draft and wall change both.
        edit(app, "Parting-Plane1");
        set(app, "Draft value", "1");
        set(app, "Wall value", "3");
        ok(app);
        assert_volume(&app.state().state.doc, 48_000.0 + boss(1.0) + rib(1.0, 1.8));

        // The plate's own sides have no draft: they are listed, and a row picks its face.
        ribbon::switch_workspace(app, "inspect");
        press(app, "draft_check");
        app.run_steps(8);
        case.frame(app, "draft-check");
        let listed: Vec<String> = {
            let answer = app.state().state.draft_check.answer().expect("an answer").as_ref().unwrap();
            assert_eq!((answer.angle, answer.sloped().count()), (1.0, 10), "{}", answer.summary());
            answer.listed().map(|f| f.name.clone()).collect()
        };
        assert_eq!(listed.len(), 4, "{listed:?}");
        app.get_by_label(&format!("{}: 0°, not enough draft", listed[0])).click();
        app.run_steps(4);
        assert!(matches!(app.state().state.doc.selection, Some(Selection::Face(_))));

        ribbon::type_field(app, "Least draft value", "1.5");
        let answer = app.state().state.draft_check.answer().expect("an answer").as_ref().unwrap();
        assert_eq!((answer.angle, answer.listed().count()), (1.5, 10), "{}", answer.summary());
        case.frame(app, "draft-check-stricter");
    });
}

fn ok_is_refused(app: &mut App, why: &str) {
    let panel = ribbon::feature_panel(app);
    ribbon::click_button(app, "OK", panel);
    app.run_steps(8);
    let editor = app.state().state.editor.as_ref().expect("the form stays open");
    assert!(editor.refusal().is_some_and(|said| said.contains(why)), "{:?}", editor.refusal());
}
