//! Standard screws put into holes: a plate on a tapped block by clicks in the window, a turned
//! joint of a counterbored part and a flange with washers and nuts, an imported part that is not
//! exact, and the public AS1 STEP assembly of 18 parts. In each the screws are mated, touch what
//! they sit on and clash with nothing, and follow when a part changes.

#[path = "support/ui.rs"]
mod ribbon;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui_kittest::{Harness, kittest::Queryable};
use glam::{DVec3, Vec3};
use ribbon::render_steps;
use serde_json::{Value, json};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::import::{Preview, Review, commit};
use soliddraft_app::screws::{ScrewAction, panel};
use soliddraft_app::script;
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::theme;
use soliddraft_assembly::{EndpointSelector, FaceSelector, OccurrencePath};
use soliddraft_assistant::{Caller, tools::call_checked};

fn state() -> AppState {
    // The app is its own script engine, and this process is the test runner.
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    AppState::new(soliddraft_app::startup::new_document())
}

fn tried(state: &mut AppState, name: &str, input: Value) -> Result<Value, String> {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    tried(state, name, input).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("soliddraft-screws-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Makes a part from a script and saves it.
fn part(state: &mut AppState, file: &Path, source: &str) {
    tool(state, "new_part", json!({}));
    script::build(&mut state.doc, source).unwrap_or_else(|failure| panic!("{}: {failure}", file.display()));
    tool(state, "save", json!({ "path": file }));
}

/// A block 60 x 40 whose thickness is its size, with holes in its top.
fn block(name: &str, thick: f64, holes: &str) -> String {
    format!(
        "version(1);\nconst thick = size(\"thick\", {thick}, {{ label: \"Thickness\" }});\nconst across = size(\"across\", 40, {{ label: \"Between the holes\" }});\npart.start_over({{ name: \"{name}\" }});\npart.sketch({{ plane: \"top\", shapes: [{{ shape: \"rectangle\", center: [0, 0], width: 60, height: 40 }}] }});\npart.extrude({{ sketch: \"previous\", depth: thick, flip: false }});\nconst points = [[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([x, y]) => [x! * across / 2, y! * 12, thick]);\npart.hole({{ face: part.face({{ side: \"top\", surface: \"plane\" }}), points, {holes} }});"
    )
}

/// A plate of 10 with four holes of 6.6 on a block of 30 with four M6 threads 12 deep in 16.
fn plate_on_block(state: &mut AppState, folder: &Path) {
    let (plate, base) = (folder.join("plate.dwprt"), folder.join("base.dwprt"));
    part(state, &plate, &block("Plate", 10.0, "diameter: 6.6"));
    part(state, &base, &block("Base", 30.0, "depth: 16, thread: { size: 6, length: 12 }"));
    tool(state, "make_assembly", json!({}));
    tool(state, "assembly_save", json!({ "path": folder.join("joint.dwasm") }));
    let above = json!({ "translation": [0, 0, 30], "rotation": [0, 0, 0, 1] });
    tool(state, "insert_component", json!({ "paths": [plate], "placement": above }));
}

fn undo(state: &mut AppState) {
    let mut dock = egui_dock::DockState::new(vec![soliddraft_app::app::Tab::Viewport]);
    soliddraft_app::assembly::apply(state, &mut dock, AssemblyAction::Undo);
}

/// Every mate holds.
fn held(state: &mut AppState, mates: usize) -> Value {
    let seen = tool(state, "show_assembly", json!({}));
    let seen = if seen["assembly"].is_null() { seen } else { seen["assembly"].clone() };
    let there = seen["mates"].as_array().unwrap();
    assert_eq!(there.len(), mates, "{}", seen["mates"]);
    for mate in there {
        assert_eq!(mate["status"], json!("ok"), "{mate}");
    }
    seen
}

/// Nothing runs into anything. A thread is a mark, so a screw in its tap drill does, as deep as
/// the thread is: those pairs are left out, by name. Turned parts drawn face to face share
/// slivers of rounding, or more than the check can work out: only what is certain to be shared is
/// a clash.
fn no_clash(state: &mut AppState, threaded: &[(&str, &str)]) {
    let report = tool(state, "assembly_check_interference", json!({}))["report"].clone();
    let clashes = report["results"].as_array().unwrap().iter().filter(|p| p["outcome"] == json!("interferes"));
    for pair in clashes.filter(|p| p["overlap_mm3"]["lo"].as_f64().is_some_and(|shared| shared > 1e-6)) {
        let names = [&pair["a_label"], &pair["b_label"]].map(|n| n.as_str().unwrap_or_default().to_owned());
        let expected = threaded.iter().any(|(a, b)| {
            (names[0].contains(a) && names[1].contains(b)) || (names[0].contains(b) && names[1].contains(a))
        });
        assert!(expected, "{names:?}: {pair}");
    }
}

fn at(seen: &Value, path: &str) -> [f64; 3] {
    let all = seen["components"].as_array().unwrap();
    let one = all.iter().find(|c| c["path"] == json!(path)).unwrap_or_else(|| panic!("no {path}: {seen}"));
    std::array::from_fn(|i| (one["translation"][i].as_f64().unwrap() * 1e6).round() / 1e6)
}

/// By clicks: one rim brings the four holes, the screw offered is M6 x 16 into the thread, and
/// one undo takes the four out again. Then the plate gets thicker and its holes move.
#[test]
fn a_plate_is_screwed_on_a_block_by_one_click_on_a_rim() {
    let case = ribbon::case("screws-in-holes");
    let folder = folder("clicks");
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let automation = Automation { theme: Some(theme::Mode::Light), ..Automation::default() };
    let mut app = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), automation));
    app.run_steps(4);
    plate_on_block(&mut app.state_mut().state, &folder);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
    render_steps::set_eager(&mut app, true);
    app.run_steps(20);
    let session = app.state_mut().state.assembly.session.as_mut().unwrap();
    session.viewport.camera.turn_to("Bench", -40.0, 40.0);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    app.run_steps(60);

    let press = |app: &mut ribbon::App, label: &str| {
        let at = app.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next();
        let at = at.unwrap_or_else(|| panic!("no button {label}")).rect().center();
        ribbon::click_at(app, at);
        app.run_steps(6);
    };
    press(&mut app, "Screws");
    assert!(app.state().state.assembly.screws.open);
    let s = app.state().state.assembly.session.as_ref().unwrap();
    let rim = s.viewport.camera.project(Vec3::new(20.0, -12.0 - 3.3, 40.0), s.viewport.rect).unwrap();
    app.hover_at(rim);
    app.run_steps(8);
    ribbon::click_at(&mut app, rim);
    app.run_steps(8);
    let offered = soliddraft_app::screws::panel::offered(&mut app.state_mut().state);
    assert_eq!(offered, [(4, Ok("Hexagon head screw M6 x 16".to_owned()))]);
    case.frame(&mut app, "1-offered");
    press(&mut app, "Place 4 screws");
    let began = Instant::now();
    while app.state().state.assembly.screws.open {
        assert!(began.elapsed() < Duration::from_secs(300), "the screws were not placed");
        std::thread::sleep(Duration::from_millis(5));
        app.run_steps(1);
    }
    app.run_steps(30);
    case.frame(&mut app, "2-placed");
    let st = &mut app.state_mut().state;
    let seen = held(st, 8);
    assert_eq!(seen["components"].as_array().unwrap().len(), 6);
    let session = st.assembly.session.as_ref().unwrap();
    assert_eq!(session.doc.undo_label(), Some("Place 4 screws"));
    assert_eq!(session.doc.assembly().sources.len(), 3, "four of one screw");
    no_clash(st, &[("screw", "base")]);
    let bill = tool(st, "assembly_bom", json!({}));
    let lines = bill["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l["quantity"] == json!(4)), "{bill}");
    undo(st);
    let session = st.assembly.session.as_ref().unwrap();
    assert_eq!((session.components().len(), session.doc.assembly().mates.len()), (2, 0));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The same joint by the tool, saved and changed: the heads rise with the plate and go where its
/// holes go. A hole that has its screw is not given another.
#[test]
fn the_screws_follow_when_the_plate_changes() {
    let folder = folder("follow");
    let mut state = state();
    plate_on_block(&mut state, &folder);
    let hole = |path: u32| json!([{ "path": path.to_string(), "face": "Hole1 · Hole 1 wall" }]);
    let seen = tool(&mut state, "show_assembly", json!({}));
    let seen = if seen["assembly"].is_null() { seen } else { seen["assembly"].clone() };
    let ids: Vec<u32> = seen["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            c["path"]
                .as_str()
                .map_or_else(|| c["path"][0]["component"].as_u64().unwrap() as u32, |p| p.parse().unwrap())
        })
        .collect();
    // Named from the block below, the screws still go in from above.
    let done = tool(&mut state, "assembly_screws", json!({ "holes": hole(ids[0]), "washer": true, "length": 20 }));
    let placed = done["placed"].as_array().unwrap();
    assert_eq!((placed.len(), &placed[0]["held_by"]), (4, &json!("thread")), "{done}");
    assert_eq!(placed[0]["with"].as_array().unwrap().len(), 1, "{done}");
    let screw = placed[1]["path"].as_str().unwrap().to_owned();
    let before = at(&held(&mut state, 16), &screw);
    assert_eq!((before[0].abs(), before[1].abs(), before[2]), (20.0, 12.0, 41.6));
    let why = tried(&mut state, "assembly_screws", json!({ "holes": hole(ids[0]) })).unwrap_err();
    assert!(why.contains("in this hole already"), "{why}");

    tool(&mut state, "assembly_save", json!({ "path": folder.join("joint.dwasm") }));
    let file = folder.join("plate.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    tool(&mut state, "set_value", json!({ "name": "thick", "expression": "12" }));
    tool(&mut state, "set_value", json!({ "name": "across", "expression": "44" }));
    tool(&mut state, "save", json!({ "path": file }));
    state.assembly.active = true;
    tool(&mut state, "assembly_update", json!({}));
    let after = at(&held(&mut state, 16), &screw);
    assert_eq!((after[0].abs(), after[1].abs(), after[2]), (22.0, 12.0, 43.6));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A counterbored part against a flange, the pair turned off the axes: the socket head fits the
/// counterbore where the hexagon does not, and a washer and a nut close the other side. The
/// holes are a circular pattern of a cut, not a hole feature.
#[test]
fn a_turned_flange_takes_socket_heads_washers_and_nuts() {
    let folder = folder("flange");
    let mut state = state();
    let ring = |name: &str, bore: &str| {
        format!(
            "version(1);\npart.start_over({{ name: \"{name}\" }});\npart.sketch({{ plane: \"top\", shapes: [{{ shape: \"circle\", center: [0, 0], diameter: 90 }}, {{ shape: \"circle\", center: [0, 0], diameter: 30 }}] }});\npart.extrude({{ sketch: \"previous\", depth: 16, flip: false }});\n{bore}\npart.circular_pattern({{ source: seed.feature!, axis_origin: [0, 0, 0], axis_direction: [0, 0, 1], count: 4, angle: 90 }});"
        )
    };
    let bored = "const seed = part.hole({ face: part.face({ side: \"top\", surface: \"plane\" }), points: [[32, 0, 16]], diameter: 9, counterbore: { diameter: 15, depth: 9 } });";
    let plain = "part.sketch({ plane: \"top\", shapes: [{ shape: \"circle\", center: [32, 0], diameter: 9 }] });\nconst seed = part.cut({ sketch: \"previous\", through_all: true, depth: 16, flip: true });";
    let (cap, flange) = (folder.join("cap.dwprt"), folder.join("flange.dwprt"));
    part(&mut state, &cap, &ring("Cap", bored));
    part(&mut state, &flange, &ring("Flange", plain));
    let mut dock = egui_dock::DockState::new(vec![soliddraft_app::app::Tab::Viewport]);
    soliddraft_app::assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    state.assembly.active = true;
    tool(&mut state, "assembly_save", json!({ "path": folder.join("flange.dwasm") }));
    let (turn, half) = (glam::DQuat::from_axis_angle(DVec3::new(1.0, 2.0, 0.5).normalize(), 0.7), DVec3::Z * 16.0);
    for (file, up) in [(&flange, DVec3::ZERO), (&cap, half)] {
        let place = json!({ "translation": (turn * up).to_array(), "rotation": turn.to_array() });
        tool(&mut state, "insert_component", json!({ "paths": [file], "placement": place }));
    }
    let session = state.assembly.session.as_ref().unwrap();
    let paths: Vec<String> = session.components().iter().map(|r| session.doc.table().path(*r).to_string()).collect();
    let holes = json!([{ "path": paths[1], "face": "Hole1 · Hole 1 wall" }]);
    let done = tool(&mut state, "assembly_screws", json!({ "holes": holes, "nut_washer": true }));
    let placed = done["placed"].as_array().unwrap();
    assert_eq!(placed.len(), 4, "{done}");
    // 7 of the cap, 16 of the flange, 1.6, 6.8 and two pitches: 33.9.
    assert_eq!(placed[0]["screw"], json!("Socket head screw M8 x 35"), "{done}");
    assert_eq!((&placed[0]["held_by"], placed[0]["with"].as_array().unwrap().len()), (&json!("nut"), 2), "{done}");
    let seen = held(&mut state, 24);
    // The heads sit on the counterbores' floors, on the axes of their holes.
    for one in placed {
        let [x, y, z] = at(&seen, one["path"].as_str().unwrap());
        let own = turn.inverse() * DVec3::new(x, y, z);
        assert!((own.truncate().length() - 32.0).abs() < 1e-5 && (own.z - 23.0).abs() < 1e-5, "{own}");
    }
    no_clash(&mut state, &[("screw", "nut")]);
    let why = tried(&mut state, "assembly_screws", json!({ "holes": holes, "screw": "bolt", "size": 8 })).unwrap_err();
    assert!(why.contains("in this hole already"), "{why}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A slab whose bottom is at zero, with `cuts` made in its top.
fn slab(state: &mut AppState, folder: &Path, name: &str, [across, deep, thick]: [f64; 3], cuts: &str) {
    let source = format!(
        "version(1);\npart.start_over({{ name: \"{name}\" }});\npart.sketch({{ plane: \"top\", shapes: [{{ shape: \"rectangle\", center: [0, 0], width: {across}, height: {deep} }}] }});\npart.extrude({{ sketch: \"previous\", depth: {thick}, flip: false }});\nconst top = () => part.face({{ side: \"top\", surface: \"plane\" }});\n{cuts}"
    );
    part(state, &folder.join(format!("{name}.dwprt")), &source);
}

/// A new assembly of those slabs, each moved, and their paths in it.
fn stack(state: &mut AppState, folder: &Path, slabs: &[(&str, [f64; 3])]) -> Vec<String> {
    let mut dock = egui_dock::DockState::new(vec![soliddraft_app::app::Tab::Viewport]);
    soliddraft_app::assembly::apply(state, &mut dock, AssemblyAction::New);
    state.assembly.active = true;
    let file = (0..).map(|i| folder.join(format!("stack{i}.dwasm"))).find(|f| !f.exists()).unwrap();
    tool(state, "assembly_save", json!({ "path": file }));
    for (name, at) in slabs {
        let place = json!({ "translation": at, "rotation": [0, 0, 0, 1] });
        tool(state, "insert_component", json!({ "paths": [folder.join(format!("{name}.dwprt"))], "placement": place }));
    }
    let session = state.assembly.session.as_ref().unwrap();
    session.components().iter().map(|r| session.doc.table().path(*r).to_string()).collect()
}

const WALL: &str = "Hole1 · Hole 1 wall";

/// The whole screw is checked where it stands: its head, shank, tip and nut, against the parts and
/// the other screws. Each fault once found is here with a like one that is not it.
#[test]
fn a_screw_has_room_from_its_head_to_its_tip() {
    let folder = folder("room");
    let mut state = state();
    let st = &mut state;
    let hole = |points: &str, what: &str| format!("part.hole({{ face: top(), points: {points}, {what} }});");
    let plate = [40.0, 40.0, 10.0];
    for (name, size, cuts) in [
        ("clear", plate, hole("[[0, 0, 10]]", "diameter: 6.6")),
        ("tap", [40.0, 40.0, 30.0], hole("[[0, 0, 30]]", "diameter: 5, depth: 16")),
        ("near", plate, hole("[[-4.25, 0, 10], [4.25, 0, 10]]", "diameter: 6.6")),
        ("beside", [40.0, 40.0, 30.0], hole("[[-5.5, 0, 30], [5.5, 0, 30]]", "diameter: 5, depth: 16")),
        ("thin", [40.0, 40.0, 8.0], hole("[[0, 0, 8]]", "diameter: 5")),
        (
            "sunk",
            [40.0, 40.0, 30.0],
            hole("[[0, 0, 30]]", "diameter: 5, depth: 20, counterbore: { diameter: 11, depth: 8 }"),
        ),
        (
            "cone",
            [40.0, 40.0, 30.0],
            hole("[[0, 0, 30]]", "diameter: 5, depth: 20, countersink: { diameter: 8, angle: 90 }"),
        ),
        ("thread", [40.0, 40.0, 4.0], hole("[[0, 0, 4]]", "diameter: 5")),
        ("pin", plate, hole("[[0, 0, 10]]", "diameter: 4")),
        (
            "slot",
            [40.0, 40.0, 4.0],
            "part.sketch({ plane: \"top\", shapes: [{ shape: \"rectangle\", center: [0, 0], width: 20, height: 5 }] });\npart.cut({ sketch: \"previous\", through_all: true, depth: 4, flip: true });".to_owned(),
        ),
        ("bored", plate, hole("[[0, 0, 10]]", "diameter: 6.6, counterbore: { diameter: 11, depth: 6 }")),
        ("wide", plate, hole("[[0, 0, 10]]", "diameter: 6.6, counterbore: { diameter: 15, depth: 6 }")),
        ("wall", [10.0, 40.0, 20.0], String::new()),
        ("housing", [70.0, 70.0, 40.0], hole("[[0, 0, 40]]", "diameter: 60")),
        (
            "both",
            plate,
            hole("[[-10, 0, 10]]", "diameter: 6.6")
                + &hole("[[10, 0, 10]]", "diameter: 6.6, counterbore: { diameter: 11, depth: 6 }"),
        ),
    ] {
        slab(st, &folder, name, size, &cuts);
    }
    // The screws put in by naming the hole of these parts, and what is said of those left out.
    let named = |st: &mut AppState, paths: &[&String], more: Value| {
        let holes: Vec<Value> = paths.iter().map(|p| json!({ "path": p, "face": WALL })).collect();
        let mut call = json!({ "holes": holes });
        call.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        tried(st, "assembly_screws", call)
    };
    let screws = |done: &Value| -> Vec<String> {
        done["placed"].as_array().unwrap().iter().map(|s| s["screw"].as_str().unwrap().to_owned()).collect()
    };
    let threads = [("screw", "nut"), ("screw", "tap"), ("screw", "thin"), ("screw", "beside"), ("screw", "sunk")];

    // One line of holes gets one screw, whichever of its holes are named.
    for order in [[0, 1], [1, 0]] {
        let p = stack(st, &folder, &[("tap", [0.0; 3]), ("clear", [0.0, 0.0, 30.0])]);
        let done = named(st, &[&p[order[0]], &p[order[1]]], json!({})).unwrap();
        assert_eq!(screws(&done), ["Hexagon head screw M6 x 16"], "{done}");
        no_clash(st, &threads);
    }
    // Two heads that would overlap: none for the second, or the narrower kind where that fits.
    let p = stack(st, &folder, &[("near", [0.0; 3])]);
    let done = named(st, &[&p[0]], json!({})).unwrap();
    assert_eq!(screws(&done).len(), 1, "{done}");
    assert!(done["left_out"][0]["why"].as_str().unwrap().contains("Another of these screws"), "{done}");
    let p = stack(st, &folder, &[("beside", [0.0; 3])]);
    let done = named(st, &[&p[0]], json!({})).unwrap();
    assert_eq!(screws(&done), ["Hexagon head screw M6 x 6", "Socket head screw M6 x 6"], "{done}");
    no_clash(st, &threads);
    // Two that meet tip to tip in one thread: the second is as short as the first leaves it.
    let p = stack(st, &folder, &[("clear", [0.0; 3]), ("thin", [0.0, 0.0, 10.0]), ("clear", [0.0, 0.0, 18.0])]);
    let done = named(st, &[&p[2], &p[0]], json!({})).unwrap();
    assert_eq!(screws(&done), ["Hexagon head screw M6 x 16", "Hexagon head screw M6 x 12"], "{done}");
    assert!(done["placed"][1]["note"].as_str().unwrap().contains("Only 2 mm"), "{done}");
    no_clash(st, &threads);

    // The thread under a counterbore or a countersink starts below it.
    let p = stack(st, &folder, &[("sunk", [0.0; 3])]);
    let done = named(st, &[&p[0]], json!({})).unwrap();
    assert_eq!(screws(&done), ["Socket head screw M6 x 6"], "{done}");
    assert!((done["placed"][0]["in_thread_mm"].as_f64().unwrap() - 6.0).abs() < 1e-6, "{done}");
    for (name, screw, held) in
        [("sunk", "Hexagon head screw M6 x 25", 7.0), ("cone", "Hexagon head screw M6 x 20", 8.5)]
    {
        let p = stack(st, &folder, &[(name, [0.0; 3]), ("clear", [0.0, 0.0, 30.0])]);
        let done = named(st, &[&p[1]], json!({})).unwrap();
        assert_eq!(screws(&done), [screw], "{done}");
        assert!((done["placed"][0]["in_thread_mm"].as_f64().unwrap() - held).abs() < 1e-6, "{done}");
    }

    // What the axis clears and the shank does not: a narrower hole, a slot, a hole off the line.
    let p = stack(st, &folder, &[("pin", [0.0; 3]), ("thread", [0.0, 0.0, 10.0]), ("clear", [0.0, 0.0, 14.0])]);
    let done = named(st, &[&p[2]], json!({})).unwrap();
    assert_eq!(screws(&done), ["Hexagon head screw M6 x 12"], "{done}");
    no_clash(st, &[("screw", "thread")]);
    let p = stack(st, &folder, &[("tap", [0.0; 3]), ("slot", [0.0, 0.0, 30.0]), ("clear", [0.0, 0.0, 34.0])]);
    let why = named(st, &[&p[2]], json!({})).unwrap_err();
    assert!(why.contains("slot<1>"), "{why}");
    let p = stack(st, &folder, &[("tap", [0.0; 3]), ("clear", [1.0, 0.0, 30.0]), ("clear", [0.0, 0.0, 40.0])]);
    let why = named(st, &[&p[2]], json!({})).unwrap_err();
    assert!(why.contains("1 mm off one line"), "{why}");

    // A washer does not bridge a counterbore, and goes into one with room for it.
    let p = stack(st, &folder, &[("bored", [0.0; 3])]);
    let washer = json!({ "washer": true, "screw": "cap_screw" });
    let why = named(st, &[&p[0]], washer.clone()).unwrap_err();
    assert!(why.contains("bored<1> has no room"), "{why}");
    let p = stack(st, &folder, &[("wide", [0.0; 3])]);
    let done = named(st, &[&p[0]], washer).unwrap();
    let seen = held(st, 6);
    assert_eq!(at(&seen, done["placed"][0]["path"].as_str().unwrap())[2], 5.6, "{done}");
    no_clash(st, &threads);

    // A wall beside the hole leaves room for the narrower head, or for none.
    for (at, fits) in [(10.4, true), (9.9, false)] {
        let p = stack(st, &folder, &[("tap", [0.0; 3]), ("wall", [at, 0.0, 30.0])]);
        match named(st, &[&p[0]], json!({})) {
            Ok(done) => assert!(fits && screws(&done) == ["Socket head screw M6 x 6"], "{done}"),
            Err(why) => assert!(!fits && why.contains("wall<1> leaves no room"), "{why}"),
        }
    }
    // A part round the joint is no part of it.
    let p = stack(st, &folder, &[("tap", [0.0; 3]), ("clear", [0.0, 0.0, 30.0]), ("housing", [0.0, 0.0, 20.0])]);
    let why = named(st, &[&p[2]], json!({})).unwrap_err();
    assert!(why.contains("60 mm wide"), "{why}");
    let done = named(st, &[&p[1]], json!({})).unwrap();
    assert_eq!(screws(&done), ["Hexagon head screw M6 x 16"], "{done}");
    no_clash(st, &threads);

    // Holes a little off one another: the nut is on the screw, and the screw in its thread.
    for (below, x) in [("clear", 0.0), ("tap", 0.25)] {
        let z = if below == "tap" { -30.0 } else { -10.0 };
        let p = stack(st, &folder, &[(below, [0.25, 0.0, z]), ("clear", [0.0; 3])]);
        // From the upper plate's rim, so that the head is on it.
        let holes = json!([{ "path": p[1], "edge": ["Boss-Extrude1 · End cap", WALL] }]);
        let done = tool(st, "assembly_screws", json!({ "holes": holes }));
        let seen = held(st, if below == "tap" { 2 } else { 4 });
        for path in std::iter::once(&done["placed"][0]["path"]).chain(done["placed"][0]["with"].as_array().unwrap()) {
            assert_eq!(at(&seen, path.as_str().unwrap())[0], x, "{done}");
        }
        no_clash(st, &threads);
    }

    // In the panel each kind of screw is a row of its own, and it follows what is shown.
    let click = |st: &mut AppState, path: &str| {
        let mut dock = egui_dock::DockState::new(vec![soliddraft_app::app::Tab::Viewport]);
        for action in [ScrewAction::Close, ScrewAction::Open] {
            soliddraft_app::assembly::apply(st, &mut dock, AssemblyAction::Screws(action));
        }
        let wall = EndpointSelector { path: path.parse().unwrap(), face: FaceSelector::Label(WALL.into()) };
        panel::pick(st, &[wall], -DVec3::Z);
        panel::offered(st)
    };
    let screw = |n: usize, name: &str| (n, Ok(name.to_owned()));
    let p = stack(st, &folder, &[("both", [0.0; 3])]);
    let rows = click(st, &p[0]);
    assert_eq!(rows, [screw(1, "Hexagon head screw M6 x 20"), screw(1, "Socket head screw M6 x 12")]);
    let p = stack(st, &folder, &[("clear", [0.0; 3]), ("clear", [0.0, 0.0, 10.0]), ("clear", [0.0, 0.0, 20.0])]);
    assert_eq!(click(st, &p[2]), [screw(1, "Hexagon head screw M6 x 40")]);
    let middle: [OccurrencePath; 1] = [p[1].parse().unwrap()];
    st.assembly.session.as_mut().unwrap().doc.set_hidden(&middle, true).unwrap();
    assert_eq!(panel::offered(st), [screw(1, "Hexagon head screw M6 x 20")]);
    st.assembly.session.as_mut().unwrap().doc.set_hidden(&middle, false).unwrap();
    assert_eq!(panel::offered(st), [screw(1, "Hexagon head screw M6 x 40")]);
    // The next plate's hole on the same line is that screw's too.
    let next = EndpointSelector { path: p[0].parse().unwrap(), face: FaceSelector::Label(WALL.into()) };
    panel::pick(st, &[next], -DVec3::Z);
    assert_eq!(panel::offered(st), [screw(1, "Hexagon head screw M6 x 40")]);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The bored block with its bore written as a rational spline, as many files write a cylinder.
fn as_spline(source: &str) -> String {
    let (r, w) = (3.0, std::f64::consts::FRAC_1_SQRT_2);
    let round = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0)];
    let (mut points, mut rows) = (String::new(), Vec::new());
    for (row, z) in [6.0, 0.0].into_iter().enumerate() {
        let names: Vec<String> = (0..9).map(|i| format!("#{}", 9000 + row * 10 + i)).collect();
        for (name, (x, y)) in names.iter().zip(round) {
            points += &format!("{name}=CARTESIAN_POINT('',({:?},{:?},{z:?}));\n", f64::from(x) * r, f64::from(y) * r);
        }
        rows.push(format!("({})", names.join(",")));
    }
    let weights = (0..9).map(|i| if i % 2 == 0 { "1.".to_owned() } else { format!("{w:?}") }).collect::<Vec<_>>();
    let weights = format!("({})", weights.join(","));
    let spline = format!(
        "{points}#180=(BOUNDED_SURFACE()B_SPLINE_SURFACE(1,2,({}),.UNSPECIFIED.,.F.,.T.,.F.)B_SPLINE_SURFACE_WITH_KNOTS((2,2),(3,2,2,2,3),(0.,1.),(0.,1.,2.,3.,4.),.UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE(({weights},{weights}))REPRESENTATION_ITEM('')SURFACE());",
        rows.join(",")
    );
    let cylinder = "#180=CYLINDRICAL_SURFACE('',#179,3.);";
    assert!(source.contains(cylinder));
    source.replace(cylinder, &spline)
}

/// Imported parts whose walls are not stated as exact cylinders: a file that is not exact, one
/// whose rim is in two arcs and one that writes the bore as a spline. The bores are read and mated
/// as any other, and the three are bolted together.
#[test]
fn imported_parts_that_are_not_exact_take_screws() {
    let folder = folder("inexact");
    let mut state = state();
    let files = [
        ("whole.dwprt", include_str!("data/bored-block.step").to_owned()),
        ("spline.dwprt", as_spline(include_str!("data/bored-block.step"))),
        ("split.dwprt", include_str!("data/bored-block-split-rim.step").to_owned()),
    ];
    for (name, source) in files {
        tool(&mut state, "new_part", json!({}));
        let preview = Preview::from_bytes(&state.doc, name, source.into_bytes()).unwrap();
        commit(&mut state.doc, &preview, &Review::default()).unwrap();
        let body = state.doc.display_body().unwrap();
        assert_ne!(state.doc.kernel().body_accuracy(body).unwrap(), soliddraft_kernel_api::BodyAccuracy::Exact);
        tool(&mut state, "save", json!({ "path": folder.join(name) }));
    }
    tool(&mut state, "make_assembly", json!({}));
    tool(&mut state, "assembly_save", json!({ "path": folder.join("pair.dwasm") }));
    for (name, z) in [("whole.dwprt", 6), ("spline.dwprt", 12)] {
        let above = json!({ "translation": [0, 0, z], "rotation": [0, 0, 0, 1] });
        tool(&mut state, "insert_component", json!({ "paths": [folder.join(name)], "placement": above }));
    }
    let session = state.assembly.session.as_ref().unwrap();
    let first = session.doc.table().path(session.components()[2]);
    let walls = wall(&mut state, &first);
    assert!(!walls.is_empty());
    let holes = json!([{ "path": first.to_string(), "face": walls[0] }]);
    let done = tool(&mut state, "assembly_screws", json!({ "holes": holes }));
    // A bore of 6 leaves M5 some play: 18 of the blocks, 4.7 of the nut and two pitches.
    assert_eq!(done["placed"][0]["screw"], json!("Hexagon head screw M5 x 25"), "{done}");
    assert_eq!(done["placed"][0]["through"].as_array().unwrap().len(), 3, "{done}");
    held(&mut state, 4);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The labels of the walls and rims by which the holes of the part at `path` can be picked.
fn wall(state: &mut AppState, path: &OccurrencePath) -> Vec<String> {
    let doc = &mut state.assembly.session.as_mut().unwrap().doc;
    let row = doc.table().find(path).unwrap();
    let mesh = doc.store().get(doc.table().definition(row)).mesh.clone().unwrap();
    let faces = mesh.faces.iter().filter_map(|f| serde_json::from_str::<soliddraft_model::FaceRef>(&f.name).ok());
    let (mut out, mut refused) = (Vec::new(), Vec::new());
    for face in faces {
        let label = face.label.clone();
        let end = EndpointSelector { path: path.clone(), face: FaceSelector::Picked(face) };
        match doc.screw_hole(&end, None) {
            Ok(_) if !out.contains(&label) => out.push(label),
            Ok(_) => {}
            Err(why) => refused.push(format!("{label}: {why}")),
        }
    }
    assert!(!out.is_empty(), "{path} has no hole: {refused:?}");
    out
}

/// AS1, the public assembly of 18 parts STEP readers are tried on (OpenCASCADE's copy in
/// pythonocc-demos). Its own bolts are switched off and standard screws go in their holes. It is
/// not kept here: `SOLIDDRAFT_AS1_STEP` names the file, or it is fetched.
#[test]
#[ignore = "fetches a public file"]
fn the_public_step_assembly_takes_standard_screws() {
    let folder = folder("as1");
    let file = std::env::var_os("SOLIDDRAFT_AS1_STEP").map_or_else(
        || {
            let file = folder.join("as1.step");
            let from = "https://raw.githubusercontent.com/tpaviot/pythonocc-demos/02ad16678a01f2047d110331f77c8ceabd34bfb3/assets/models/as1-oc-214.stp";
            let got = std::process::Command::new("curl").args(["-sSfL", "-o"]).arg(&file).arg(from).status().unwrap();
            assert!(got.success());
            file
        },
        PathBuf::from,
    );
    let mut state = state();
    tool(&mut state, "import_step_assembly", json!({ "path": file, "out": folder.join("as1.dwasm") }));
    let session = state.assembly.session.as_ref().unwrap();
    let (doc, table) = (&session.doc, session.doc.table());
    let rows: Vec<_> = (1..table.len() as u32).map(soliddraft_assembly::OccurrenceIndex).collect();
    let named = |what: &str| -> Vec<OccurrencePath> {
        rows.iter().filter(|r| doc.tree_label(**r).starts_with(what)).map(|r| table.path(*r)).collect()
    };
    let (bolts, brackets, plate) = (named("nut-bolt-assembly"), named("l-bracket"), named("plate"));
    let brackets: Vec<_> = brackets
        .into_iter()
        .filter(|p| !table.flags(table.find(p).unwrap()).has(soliddraft_assembly::Flags::ASSEMBLY))
        .collect();
    assert_eq!((bolts.len(), brackets.len(), plate.len()), (6, 2, 1));

    // With its own bolts in, the holes are taken, and say by what.
    let walls = wall(&mut state, &brackets[0]);
    let taken: Vec<String> = walls
        .iter()
        .filter_map(|w| {
            tried(
                &mut state,
                "assembly_screws",
                json!({ "holes": [{ "path": brackets[0].to_string(), "face": w }], "alike": false }),
            )
            .err()
        })
        .collect();
    assert!(taken.iter().any(|why| why.contains("bolt") && why.contains("already")), "{walls:?}: {taken:?}");
    // One went into the bracket's upright, which holds the rod: out again.
    while state.assembly.session.as_ref().unwrap().doc.undo_label().is_some_and(|l| l.starts_with("Place")) {
        undo(&mut state);
    }
    state.assembly.session.as_mut().unwrap().doc.set_suppressed(&bolts, true).unwrap();
    state.assembly.session.as_mut().unwrap().doc.finish_loading();

    let mut screws = Vec::new();
    for bracket in &brackets {
        for w in wall(&mut state, bracket) {
            let call = json!({ "holes": [{ "path": bracket.to_string(), "face": w }], "alike": false });
            let Ok(done) = tried(&mut state, "assembly_screws", call) else { continue };
            for one in done["placed"].as_array().unwrap() {
                if one["through"].as_array().unwrap().len() == 2 {
                    screws.push(one.clone());
                } else {
                    undo(&mut state);
                }
            }
        }
    }
    println!("AS1: {}", serde_json::to_string_pretty(&screws).unwrap());
    assert_eq!(screws.len(), 6);
    assert!(screws.iter().all(|s| s["screw"] == screws[0]["screw"] && s["held_by"] == json!("nut")));
    held(&mut state, 24);
    no_clash(&mut state, &[("screw", "nut")]);
    let save = std::env::var_os("SOLIDDRAFT_SCREWS_KEEP").map_or(folder.clone(), PathBuf::from);
    std::fs::create_dir_all(&save).unwrap();
    tool(&mut state, "assembly_save", json!({ "path": save.join("as1-screws.dwasm") }));
    std::fs::remove_dir_all(&folder).unwrap();
}
