//! Standard parts: the four generators at their agreed sizes, a size changed afterwards, a
//! splined pair placed in an assembly from the form, and what they build on: a turned cut, the
//! common part of two bodies and a thread mark, by command and written as a script. The
//! browser places the same parts in `ci/browser-script.mjs`.

#[path = "support/ui.rs"]
mod ribbon;

use std::f64::consts::PI;
use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app::Tab;
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{self, AssemblyAction};
use soliddraft_app::document::Document;
use soliddraft_app::generators::{self, sizes};
use soliddraft_app::script;
use soliddraft_app::state::AppState;
use soliddraft_assembly::Placement;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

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

/// Sizes by name, where they differ from the generator's own.
type Sizes<'a> = &'a [(&'a str, f64)];

/// The script of a generator at other sizes than its own.
fn sized(id: &str, values: Sizes) -> String {
    let generator = generators::get(id).unwrap();
    let mut own = generator.sizes();
    for (name, value) in values {
        own.iter_mut().find(|size| size.name == *name).unwrap().value = *value;
    }
    sizes::with_sizes(generator.source, &own).unwrap()
}

fn made(id: &str, values: Sizes) -> (AppState, Value) {
    let mut state = state();
    let source = sized(id, values);
    let ran = script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{id}: {failure}"));
    (state, ran.0)
}

fn volume(state: &AppState) -> f64 {
    let kernel = state.doc.kernel();
    let bodies = state.doc.model().live_bodies();
    bodies.iter().map(|(_, body)| kernel.mass_properties(*body).unwrap().volume).sum()
}

fn close(got: f64, wanted: f64, what: &str) {
    assert!((got - wanted).abs() < 0.01, "{what}: {got}, not {wanted}");
}

/// The area of a splined section: `count` splines `width` wide, from diameter `d` to `major`.
fn splined(count: f64, d: f64, major: f64, width: f64) -> f64 {
    let half = width / 2.0;
    let strip = |r: f64| half * (r * r - half * half).sqrt() + r * r * (half / r).asin();
    PI * d * d / 4.0 + count * (strip(major / 2.0) - strip(d / 2.0))
}

/// A hexagon head and its shank: what the cone leaves of the hexagon, summed over a twelfth.
fn screw(d: f64, flats: f64, height: f64, length: f64) -> f64 {
    let (flat, slope) = (0.95 * flats / 2.0, (PI / 6.0).tan());
    let steps = 20_000;
    let twelfth: f64 = (0..steps)
        .map(|i| {
            let reach = flats / 2.0 / ((f64::from(i) + 0.5) / f64::from(steps) * PI / 6.0).cos();
            // The height is `height` up to `flat` and falls with the slope of the cone after it.
            let top = height + flat * slope;
            let outer = top * (reach * reach - flat * flat) / 2.0 - slope * (reach.powi(3) - flat.powi(3)) / 3.0;
            (height * flat * flat / 2.0 + outer) * PI / 6.0 / f64::from(steps)
        })
        .sum();
    12.0 * twelfth + PI * d * d / 4.0 * length
}

#[test]
fn each_generator_makes_its_agreed_part_and_the_ends_of_its_range() {
    let washer = |hole: f64, outside: f64, thick: f64| PI / 4.0 * (outside * outside - hole * hole) * thick;
    let cases: [(&str, Sizes, f64); 12] = [
        ("bolt", &[], 2277.50),
        ("bolt", &[("diameter", 3.0), ("length", 6.0)], screw(3.0, 5.5, 2.0, 6.0)),
        ("bolt", &[("diameter", 24.0), ("length", 100.0)], screw(24.0, 36.0, 15.0, 100.0)),
        ("washer", &[], 233.03),
        ("washer", &[("diameter", 3.0)], washer(3.2, 7.0, 0.5)),
        ("washer", &[("diameter", 24.0)], washer(25.0, 44.0, 4.0)),
        ("spline_shaft", &[], 23_823.23),
        ("spline_shaft", &[("bore", 23.0)], 40.0 * splined(6.0, 22.9695, 25.635, 5.946)),
        ("spline_shaft", &[("bore", 62.0)], 40.0 * splined(8.0, 61.955, 67.545, 11.915)),
        ("spline_hub", &[], 48_195.09),
        ("spline_hub", &[("bore", 23.0)], 40.0 * (PI * 22.0 * 22.0 - splined(6.0, 23.0105, 26.042, 6.015))),
        ("spline_hub", &[("bore", 62.0)], 40.0 * (PI * 43.0 * 43.0 - splined(8.0, 62.015, 68.06, 12.0215))),
    ];
    for (id, values, wanted) in cases {
        let (mut state, report) = made(id, values);
        close(volume(&state), wanted, &format!("{id} {values:?}"));
        assert_eq!(report["bodies"].as_array().unwrap().len(), 1, "{id}: {report}");
        assert!(state.doc.model().script().is_some(), "{id} keeps its script");
        if values.is_empty() {
            let path = std::env::temp_dir().join(format!("soliddraft-{id}-{}.step", std::process::id()));
            tool(&mut state, "export_step", json!({ "path": path }));
            let step = std::fs::read_to_string(&path).unwrap();
            assert_eq!(step.contains("'M8x1.25-6g'"), id == "bolt", "{id}");
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[test]
fn a_size_changed_afterwards_rebuilds_the_part_with_no_other_edit() {
    let (mut state, _) = made("bolt", &[]);
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "10" }));
    let script = |state: &AppState| state.doc.model().script().unwrap().source.clone();
    assert_eq!(script(&state), sized("bolt", &[("diameter", 10.0)]));
    close(volume(&state), screw(10.0, 16.0, 6.4, 30.0), "M10");
    let threads = |state: &AppState| -> Vec<String> {
        state.doc.model().pmi_rows().iter().filter(|row| row.feature.is_some()).map(|row| row.callout()).collect()
    };
    assert_eq!(threads(&state), ["M10x1.5-6g \u{d7} 30"]);

    // A size the standard does not have is taken back, and says which it has.
    let why = tried(&mut state, "set_value", json!({ "name": "diameter", "expression": "7" })).unwrap_err();
    assert!(why.contains("Thread size must be one of 3, 4, 5"), "{why}");
    assert_eq!(threads(&state), ["M10x1.5-6g \u{d7} 30"]);
    state.doc.undo().unwrap();
    assert_eq!((script(&state), threads(&state)), (sized("bolt", &[]), vec!["M8x1.25-6g \u{d7} 30".to_owned()]));

    // Saved and opened, it is the same part and still follows its sizes.
    let bytes = state.doc.model().to_bytes().unwrap();
    let mut opened = self::state();
    opened.doc =
        soliddraft_app::file::open_bytes("bolt.dwprt", &bytes, soliddraft_app::startup::kernel(), None).unwrap();
    assert_eq!(threads(&opened), threads(&state));
    tool(&mut opened, "set_value", json!({ "name": "length", "expression": "45" }));
    close(volume(&opened), screw(8.0, 13.0, 5.3, 45.0), "M8 x 45");
}

/// Makes the part the form describes and waits until it is placed.
fn place(state: &mut AppState, id: &str, placed: usize) {
    state.generators.panel.pick(generators::get(id).unwrap());
    state.generators.panel.open = true;
    generators::place(state);
    let began = Instant::now();
    while state.assembly.session.as_ref().unwrap().components().len() < placed {
        assert_eq!(state.generators.panel.failed, None, "{id}");
        assert!(began.elapsed() < Duration::from_secs(600), "{id} was not placed");
        script::poll(state);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.generators.panel.open, "the form closes");
}

#[test]
fn a_splined_shaft_and_its_hub_placed_in_an_assembly_fit_without_a_clash() {
    let folder = std::env::temp_dir().join(format!("soliddraft-splined-pair-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut state = state();
    let mut dock = egui_dock::DockState::new(vec![Tab::Viewport]);
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::apply(&mut state, &mut dock, AssemblyAction::Save(Some(folder.join("pair.dwasm"))));
    state.assembly.active = true;
    place(&mut state, "spline_shaft", 1);
    place(&mut state, "spline_hub", 2);
    // Each is an ordinary part in a file of its own, beside the assembly.
    for name in ["Splined shaft.dwprt", "Splined hub.dwprt"] {
        let part = std::fs::read(folder.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let part = soliddraft_model::Document::from_bytes(&part, soliddraft_app::startup::kernel()).unwrap();
        assert!(part.script().is_some_and(|script| script.source.contains("size(\"bore\", 26")), "{name}");
    }
    let hub = {
        let session = state.assembly.session.as_ref().unwrap();
        session.doc.table().path(session.components()[1])
    };
    assembly::apply(&mut state, &mut dock, AssemblyAction::Place(hub.clone(), Placement::IDENTITY));
    let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
    assert_eq!((&report["pairs"], &report["interferes"]), (&json!(1), &json!(0)), "{report}");
    assert_eq!(report["touching_or_undecided"], json!(0), "{report}");

    // Turned by half a spline, the splines run into the hub: the check does look inside.
    let turned = Placement::new(glam::DQuat::from_rotation_z(PI / 6.0), glam::DVec3::ZERO);
    assembly::apply(&mut state, &mut dock, AssemblyAction::Place(hub, turned));
    let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
    assert_eq!(report["interferes"], json!(1), "{report}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The parts list as (part number, name, file, quantity).
fn parts_list(state: &mut AppState) -> Vec<(String, String, String, u32)> {
    let bom = state.assembly.session.as_mut().unwrap().doc.bom(soliddraft_assembly::BomView::Parts);
    bom.lines.into_iter().map(|line| (line.part_number, line.name, line.file, line.quantity)).collect()
}

/// An assembly saved in a folder of its own, with the washer placed as often as said.
fn washers(folder: &std::path::Path, count: usize) -> AppState {
    std::fs::create_dir_all(folder).unwrap();
    let mut state = state();
    let mut dock = egui_dock::DockState::new(vec![Tab::Viewport]);
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::apply(&mut state, &mut dock, AssemblyAction::Save(Some(folder.join("stack.dwasm"))));
    state.assembly.active = true;
    for placed in 1..=count {
        place(&mut state, "washer", placed);
    }
    state
}

fn row(name: &str, file: &str, quantity: u32) -> (String, String, String, u32) {
    (name.to_owned(), name.to_owned(), file.to_owned(), quantity)
}

#[test]
fn the_same_standard_part_placed_twice_is_one_part_of_quantity_two() {
    let folder = std::env::temp_dir().join(format!("soliddraft-two-washers-{}", std::process::id()));
    let mut state = washers(&folder, 2);
    assert_eq!(parts_list(&mut state), [row("Plain washer M8", "Plain washer.dwprt", 2)]);
    // Another size is another part, and the list tells the two apart.
    let size = &mut state.generators.panel.sizes[0];
    size.value = 12.0;
    generators::place(&mut state);
    let began = Instant::now();
    while state.assembly.session.as_ref().unwrap().components().len() < 3 {
        assert!(began.elapsed() < Duration::from_secs(600), "the M12 washer was not placed");
        script::poll(&mut state);
        std::thread::sleep(Duration::from_millis(5));
    }
    let list = [row("Plain washer M8", "Plain washer.dwprt", 2), row("Plain washer M12", "Plain washer (2).dwprt", 1)];
    assert_eq!(parts_list(&mut state), list);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_name_the_parts_list_and_the_drawing_follow_the_size_until_the_user_renames_the_part() {
    let folder = std::env::temp_dir().join(format!("soliddraft-washer-name-{}", std::process::id()));
    let mut state = washers(&folder, 1);
    let file = folder.join("Plain washer.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    assert_eq!(state.doc.name, "Plain washer M8");
    tool(&mut state, "make_drawing", json!({ "template": "iso-a3" }));
    let title = |state: &AppState| state.drawing.session.as_ref().unwrap().doc.drawing.meta.title.clone();
    assert_eq!(title(&state), "Plain washer M8");

    state.drawing.session.as_mut().unwrap().doc.drawing.settings.automatic_update = false;
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "12" }));
    assert_eq!((state.doc.name.as_str(), state.doc.file_name().as_str()), ("Plain washer M12", "Plain washer"));
    assert_eq!(title(&state), "Plain washer M8", "the title waits for the views");
    state.doc.undo().unwrap();
    assert_eq!(state.doc.name, "Plain washer M8");
    state.doc.redo().unwrap();
    tool(&mut state, "save", json!({ "path": file }));
    let drawn = tool(&mut state, "drawing_rebuild", json!({}));
    assert_eq!(title(&state), "Plain washer M12", "{drawn}");
    let sheet = &state.drawing.session.as_ref().unwrap().doc.drawing.sheets[0];
    assert!(!sheet.format_overrides.contains_key("title"), "{drawn}");
    tool(&mut state, "assembly_update", json!({}));
    assert_eq!(parts_list(&mut state), [row("Plain washer M12", "Plain washer.dwprt", 1)]);

    // A file the user calls otherwise is a part the user has named.
    soliddraft_app::file::save(&mut state.doc, &folder.join("Spacer.dwprt")).unwrap();
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "10" }));
    assert_eq!(state.doc.name, "Spacer");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_placed_standard_part_keeps_the_size_it_is_pinned_at() {
    let folder = std::env::temp_dir().join(format!("soliddraft-pinned-washer-{}", std::process::id()));
    let mut state = washers(&folder, 1);
    let file = folder.join("Plain washer.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "12" }));
    tool(&mut state, "save", json!({ "path": file }));
    // Another part placed reads the structure again, with the washer's file a size on.
    state.assembly.active = true;
    place(&mut state, "bolt", 2);
    assert_eq!(parts_list(&mut state)[0], row("Plain washer M8", "Plain washer.dwprt", 1));
    let doc = &state.assembly.session.as_ref().unwrap().doc;
    let washer = doc.table().children(soliddraft_assembly::OccurrenceIndex::ROOT).next().unwrap();
    assert_eq!(doc.label(washer), "Plain washer M8<1>");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_form_makes_a_part_in_a_tab_of_its_own() {
    let case = ribbon::case("standard-part");
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut app = ribbon::app(ribbon::plate());
    let folder = std::env::temp_dir().join(format!("soliddraft-standard-part-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    case.run(&mut app, |app| {
        // A drawing of the plate is on screen: the new part still comes to the front.
        let state = &mut app.state_mut().state;
        tool(state, "save", json!({ "path": folder.join("Ribbon acceptance.dwprt") }));
        tool(state, "make_drawing", json!({ "template": "iso-a3" }));
        tool(state, "show_drawing", json!({}));
        app.run_steps(8);
        assert!(app.state().state.drawing.active);
        ribbon::run_command(app, "standard_part");
        app.run_steps(4);
        ribbon::type_field(app, "Length", "20");
        case.frame(app, "form");
        app.get_by_label("Make part").click();
        ribbon::until(app, "the screw", |app| app.state().state.doc.features.iter().any(|f| f.name == "Shank"));
        app.run_steps(8);
        let state = &app.state().state;
        assert_eq!(state.doc.name, "Hexagon head screw M8 x 20");
        assert!(state.doc.dirty, "it is not saved yet");
        assert!(!state.drawing.active && !state.assembly.active, "the part is in front");
        close(volume(state), screw(8.0, 13.0, 5.3, 20.0), "M8 x 20");
        case.frame(app, "made");
        // The part that was open is still there.
        ribbon::document_tab(app, "Ribbon acceptance");
        app.run_steps(8);
        close(volume(&app.state().state), 48_000.0, "the plate");
    });
}

const HEXAGON: f64 = 13.0;

/// The hexagon of an M8 head and the two shapes that round it: the ring a turned cut takes off,
/// and the cone it has in common with a body of its own.
fn hexagon(state: &mut AppState) {
    let corner = |i: u32| {
        let turn = f64::from(i) * PI / 3.0;
        json!({ "u": HEXAGON / 3f64.sqrt() * turn.cos(), "v": HEXAGON / 3f64.sqrt() * turn.sin() })
    };
    let lines: Vec<Value> = (0..6)
        .map(|i| json!({ "id": i + 1, "kind": { "type": "line", "a": corner(i), "b": corner((i + 1) % 6) } }))
        .collect();
    let source = format!(
        "part.draw({{ plane: 'top', entities: {} }}); part.extrude({{ sketch: 'previous', depth: 5.3, flip: false }});",
        json!(lines)
    );
    script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
    // It goes on without the script, as a part built by hand.
    state.doc.drop_script().unwrap();
}

fn meridian(state: &mut AppState, points: &[[f64; 2]]) -> String {
    let at = |i: usize| json!({ "u": points[i % points.len()][0], "v": points[i % points.len()][1] });
    let lines: Vec<Value> = (0..points.len())
        .map(|i| json!({ "id": i + 1, "kind": { "type": "line", "a": at(i), "b": at(i + 1) } }))
        .collect();
    let source = format!("part.draw({{ plane: 'front', entities: {} }});", json!(lines));
    script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
    state.doc.features.last().unwrap().name.clone()
}

#[test]
fn a_turned_cut_the_common_part_and_a_thread_are_commands_and_script_lines() {
    let head = screw(0.0, HEXAGON, 5.3, 0.0);
    let (flat, outside) = (0.95 * HEXAGON / 2.0, 0.6 * HEXAGON);
    let edge = 5.3 - (outside - flat) * (PI / 6.0).tan();
    let turn = |sketch: &str| json!({ "sketch": sketch, "axis_origin": [0, 0, 0], "axis_direction": [0, 0, 1], "angle_deg": 360 });
    let with = |mut input: Value, key: &str, value: Value| {
        input[key] = value;
        input
    };

    // The ring outside the cone, turned off the hexagon.
    let mut cut = state();
    hexagon(&mut cut);
    let ring = meridian(&mut cut, &[[outside, edge], [outside, 6.0], [flat, 6.0], [flat, 5.3]]);
    tool(&mut cut, "revolve", with(turn(&ring), "cut", json!(true)));
    close(volume(&cut), head, "the turned cut");
    let feature = tool(&mut cut, "feature", json!({ "name": "Cut-Revolve1" }));
    assert_eq!(feature["cut"], json!(true), "{feature}");
    let why =
        tried(&mut cut, "revolve", with(with(turn(&ring), "cut", json!(true)), "merge", json!(false))).unwrap_err();
    assert!(why.contains("takes from the part"), "{why}");

    // The cone as a body of its own, and what the two share.
    let mut common = state();
    hexagon(&mut common);
    let cone = meridian(&mut common, &[[0.0, 0.0], [outside, 0.0], [outside, edge], [flat, 5.3], [0.0, 5.3]]);
    tool(&mut common, "revolve", with(turn(&cone), "merge", json!(false)));
    assert_eq!(common.doc.model().live_bodies().len(), 2);
    let extrusion = common.doc.features[1].name.clone();
    let combined = json!({ "body": extrusion, "with": "Revolve1", "operation": "common" });
    tool(&mut common, "combine", combined);
    assert_eq!(common.doc.model().live_bodies().len(), 1);
    close(volume(&common), head, "the common part");

    // A shank under it with a thread mark from its end.
    let circle = json!([{ "shape": "circle", "center": [0, 0], "diameter": 8 }]);
    tool(&mut common, "sketch", json!({ "plane": "top", "shapes": circle }));
    let sketch = common.doc.features.last().unwrap().name.clone();
    tool(&mut common, "extrude", json!({ "sketch": sketch, "depth": 30, "flip": true }));
    let shank = common.doc.features.last().unwrap().name.clone();
    let edges = tool(&mut common, "feature", json!({ "name": shank }))["edges"].clone();
    let end = edges.as_array().unwrap().iter().find(|e| e["midpoint"][2] == json!(-30.0)).unwrap()["name"].clone();
    tool(&mut common, "thread", json!({ "edge": end, "size": 8, "length": 22 }));
    close(volume(&common), 2277.50, "a thread is a mark");
    tool(&mut common, "thread", json!({ "feature": "Thread1", "size": 8, "pitch": 1, "length": 20 }));
    let thread = tool(&mut common, "feature", json!({ "name": "Thread1" }));
    assert_eq!((&thread["thread"], &thread["length"]), (&json!("M8x1-6g"), &json!(20.0)), "{thread}");
    let why = tried(&mut common, "thread", json!({ "feature": "Thread1", "size": 10 })).unwrap_err();
    assert!(why.contains("this shaft is Ø8"), "{why}");

    // Saved as a script, each is the line a person would write, and makes the same part.
    for (state, lines) in [
        (&mut cut, &["cut: true"][..]),
        (&mut common, &["merge: false", "operation: \"common\"", "part.thread({", "pitch: 1", "between: ["][..]),
    ] {
        let source = script::save_as_script(&mut state.doc).unwrap();
        for line in lines {
            assert!(source.contains(line), "{line}: {source}");
        }
        assert!(!source.contains("part.add("), "{source}");
        let mut again = self::state();
        script::run(&mut again.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
        close(volume(&again), volume(state), "the script's part");
    }
    // An edit of the mark in the app goes into its line.
    tool(&mut common, "thread", json!({ "feature": "Thread1", "size": 8, "pitch": 1, "length": 25 }));
    let source = common.doc.model().script().unwrap().source.clone();
    assert!(source.contains("length: 25"), "{source}");
}
