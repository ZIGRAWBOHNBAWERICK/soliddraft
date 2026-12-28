//! Whole journeys through the choices a user makes most, each with an answer worked out by hand:
//! which way, how many, from where, and what is left out. A single wrong sign shows.

#[path = "support/drawn_part.rs"]
mod drawn_part;

use drawn_part::{Part, TOP, folder, rectangle};
use serde_json::{Value, json};
use std::f64::consts::PI;

/// The part holds `volume` and its middle is at `centre`.
fn is(part: &Part, what: &str, volume: f64, centre: [f64; 3]) {
    part.holds(what, volume);
    let found = part.centre();
    let near = found.iter().zip(centre).all(|(a, b)| (a - b).abs() < 1e-6 * volume.cbrt().max(10.0));
    assert!(near, "{what}: its middle is at {found:?}, not {centre:?}");
}

fn cube_at(x: f64, y: f64) -> Part {
    let mut part = Part::new();
    part.draw("top", 0.0, rectangle(x, y, 0.0, 10.0, 10.0));
    part.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    part
}

#[test]
fn bodies_go_the_way_that_was_chosen() {
    let mut part = Part::new();
    part.draw("top", 0.0, rectangle(0.0, 0.0, 0.0, 10.0, 10.0));
    part.call("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": true }));
    is(&part, "extruded down", 600.0, [0.0, 0.0, -3.0]);

    let mut part = Part::new();
    part.call("reference_plane", json!({ "plane": "top", "offset": -7 }));
    part.draw("Plane1", 0.0, rectangle(0.0, 0.0, -7.0, 10.0, 10.0));
    part.call("extrude", json!({ "sketch": "Sketch1", "depth": 3, "flip": false }));
    is(&part, "from a plane below", 300.0, [0.0, 0.0, -5.5]);

    for (above, volume, middle) in [(true, 600.0, 7.0), (false, 400.0, 2.0)] {
        let mut part = cube_at(0.0, 0.0);
        part.call("split", json!({ "point": [0, 0, 4], "normal": [0, 0, 1], "keep_above": above }));
        is(&part, "one side of a split", volume, [0.0, 0.0, middle]);
    }
    let mut part = cube_at(0.0, 0.0);
    part.call("offset", json!({ "distance": -1 }));
    is(&part, "every face moved in by 1", 512.0, [0.0, 0.0, 5.0]);

    for (operation, volume, middle) in [("join", 7_000.0, 7.5), ("cut", 3_000.0, -2.5), ("common", 1_000.0, 7.5)] {
        let mut part = Part::block(20.0, 20.0, 10.0);
        part.draw("top", 0.0, rectangle(15.0, 0.0, 0.0, 20.0, 20.0));
        part.call("extrude", json!({ "sketch": "Sketch2", "depth": 10, "flip": false, "merge": false }));
        part.call("combine", json!({ "body": "Boss-Extrude1", "with": "Boss-Extrude2", "operation": operation }));
        is(&part, operation, volume, [middle, 0.0, 5.0]);
    }
}

#[test]
fn copies_stand_where_they_were_asked_for() {
    let mut row = cube_at(0.0, 0.0);
    row.call("linear_pattern", json!({ "direction": [1, 0, 0], "spacing": 15, "count": 4 }));
    is(&row, "a row of four", 4_000.0, [22.5, 0.0, 5.0]);
    // Copies of a whole body cannot be left out, and the refusal names that.
    let mut row = cube_at(0.0, 0.0);
    let gap = json!({ "direction": [1, 0, 0], "spacing": 15, "count": 4, "skip": [[1, 0]] });
    assert!(row.refused("linear_pattern", gap).contains("left out"));
    row.holds("the block after the refusal", 1_000.0);

    // Holes at (-30, -20), (-10, -20), (-30, 0) and (10, 0) in a plate about the origin.
    let mut grid = Part::block(80.0, 60.0, 10.0);
    grid.call("hole", json!({ "face": TOP, "points": [[-30, -20, 10]], "diameter": 8 }));
    let rows = json!({
        "source": "Hole1", "direction": [1, 0, 0], "spacing": 20, "count": 3,
        "second_direction": [0, 1, 0], "second_spacing": 20, "second_count": 2, "skip": [[2, 0], [1, 1]],
    });
    grid.call("linear_pattern", rows);
    let hole = PI * 16.0 * 10.0;
    let left = 48_000.0 - 4.0 * hole;
    is(&grid, "a grid of holes without two", left, [60.0 * hole / left, 40.0 * hole / left, 5.0]);

    let mut ring = cube_at(30.0, 0.0);
    let turn = json!({ "axis_origin": [0, 0, 0], "axis_direction": [0, 0, 1], "count": 3, "angle": 90 });
    ring.call("circular_pattern", turn);
    is(&ring, "three quarters of a ring", 3_000.0, [0.0, 10.0, 5.0]);

    let mut image = cube_at(20.0, 5.0);
    image.call("mirror", json!({ "plane": "right", "keep_original": false }));
    is(&image, "only the mirror image", 1_000.0, [-20.0, 5.0, 5.0]);

    // Two holes of a row of three are left when the middle one is skipped.
    let mut plate = Part::block(60.0, 20.0, 10.0);
    plate.call("hole", json!({ "face": TOP, "points": [[-20, 0, 10]], "diameter": 8 }));
    let row = json!({ "source": "Hole1", "direction": [1, 0, 0], "spacing": 20, "count": 3, "skip": [[1, 0]] });
    plate.call("linear_pattern", row);
    is(&plate, "a plate with two holes", 12_000.0 - 2.0 * PI * 16.0 * 10.0, [0.0, 0.0, 5.0]);
}

#[test]
fn turned_and_drawn_out_bodies_have_their_size() {
    // A 10 by 5 section whose middle is 15 from the axis. The middle of a part turn lies nearer
    // to the axis than that of a thin arc of the same angle, by this factor.
    let section = 2.0 / 3.0 * (8_000.0 - 1_000.0) / (400.0 - 100.0);
    for angle in [40.0_f64, 90.0, 200.0, 300.0, 360.0] {
        let mut part = Part::new();
        part.draw("top", 0.0, rectangle(15.0, 0.0, 0.0, 10.0, 5.0));
        let axis = json!({
            "sketch": "Sketch1", "axis_origin": [0, 0, 0], "axis_direction": [0, 1, 0], "angle_deg": angle,
        });
        part.call("revolve", axis);
        let half = angle.to_radians() / 2.0;
        part.holds("a part turn", 50.0 * 15.0 * 2.0 * half);
        let [x, y, z] = part.centre();
        let from_axis = section * (half.sin() / half).abs();
        assert!(
            (x.hypot(z) - from_axis).abs() < 1e-5 && y.abs() < 1e-6,
            "{angle}: {x} {y} {z}, {from_axis} from the axis"
        );
    }
    // A half cylinder of radius 6 taken out of the bottom of a block.
    let mut block = Part::block(40.0, 40.0, 20.0);
    block.draw("top", 0.0, rectangle(3.0, 0.0, 0.0, 6.0, 10.0));
    let axis = json!({
        "sketch": "Sketch2", "axis_origin": [0, 0, 0], "axis_direction": [0, 1, 0], "angle_deg": 360, "cut": true,
    });
    block.call("revolve", axis);
    block.holds("a turned cut", 32_000.0 - PI * 36.0 / 2.0 * 10.0);

    let mut frustum = Part::new();
    frustum.draw("top", 0.0, rectangle(0.0, 0.0, 0.0, 20.0, 20.0));
    frustum.draw("top", 12.0, rectangle(0.0, 0.0, 12.0, 10.0, 10.0));
    frustum.call("loft", json!({ "profiles": ["Sketch1", "Sketch2"], "shape": "ruled" }));
    is(&frustum, "between two squares", 2_800.0, [0.0, 0.0, 3.0 * 1_100.0 / 700.0]);
}

/// A 10 by 2 bar swept 20 up while it turns by 30 degrees, each way.
#[test]
fn a_twist_turns_the_way_its_sign_says() {
    for twist in [30.0_f64, -30.0] {
        let mut bar = Part::new();
        bar.draw("top", 0.0, rectangle(0.0, 0.0, 0.0, 10.0, 2.0));
        bar.call("sweep", json!({ "sketch": "Sketch1", "start": [0, 0, 0], "end": [0, 0, 20], "twist_deg": twist }));
        let volume = bar.volume();
        assert!((volume - 400.0).abs() < 0.5, "{volume}");
        let (sin, cos) = twist.to_radians().sin_cos();
        let corner = [5.0 * cos - sin, 5.0 * sin + cos];
        let top = bar.0.doc.meshes.values().flat_map(|m| m.positions.iter()).filter(|p| (p.z - 20.0).abs() < 1e-3);
        let near = top.map(|p| (f64::from(p.x) - corner[0]).hypot(f64::from(p.y) - corner[1])).fold(f64::MAX, f64::min);
        assert!(near < 0.01, "twisted by {twist}, no corner within {near} of {corner:?}");
    }
}

#[test]
fn formulas_follow_ordinary_arithmetic() {
    let mut part = Part::block(10.0, 10.0, 1.0);
    part.call("set_value", json!({ "name": "a", "expression": "10 mm" }));
    part.call("set_value", json!({ "name": "d", "expression": "a" }));
    part.call("drive", json!({ "feature": "Boss-Extrude1", "parameter": "depth", "expression": "d" }));
    for (formula, value) in [
        ("a - 3 mm - 2 mm", 5.0),
        ("a - (3 mm - 2 mm)", 9.0),
        ("a + 2 mm * 3", 16.0),
        ("(a + 2 mm) * 3", 36.0),
        ("a / 2 / 5", 1.0),
        ("a * 6 / 4 * 2", 30.0),
        ("a - 2 mm * 3 + 1 mm", 5.0),
        ("-a + 12 mm", 2.0),
        ("1 in", 25.4),
        ("2 cm + a", 30.0),
    ] {
        part.call("set_value", json!({ "name": "d", "expression": formula }));
        part.holds(formula, 100.0 * value);
    }
    // A formula follows what it names, and a circle of names is refused.
    part.call("set_value", json!({ "name": "d", "expression": "a / 2" }));
    part.call("set_value", json!({ "name": "a", "expression": "14 mm" }));
    part.holds("half of a changed value", 700.0);
    part.refused("set_value", json!({ "name": "a", "expression": "d * 2" }));
    part.holds("after the refusal", 700.0);
}

/// A base with a sub-assembly of two coloured pins, turned a quarter, and a pin left out.
#[test]
fn a_nested_assembly_is_packed_and_exported_as_it_stands() {
    use soliddraft_kernel_api::StepContent;
    let folder = folder("journeys-rig");
    let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let mut pin = Part::block(4.0, 4.0, 10.0);
    pin.call("set_material", json!({ "material": "steel-generic" }));
    pin.call("save", json!({ "path": at("pin.dwprt") }));
    let insert = |rig: &mut Part, file: &str, translation: [f64; 3], turned: bool| {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let rotation = if turned { [0.0, 0.0, half, half] } else { [0.0, 0.0, 0.0, 1.0] };
        let placement = json!({ "translation": translation, "rotation": rotation });
        let done = rig.call("insert_component", json!({ "paths": [at(file)], "placement": placement }));
        done["inserted"].as_str().unwrap().to_owned()
    };
    let mut pair = pin;
    pair.call("make_assembly", json!({}));
    insert(&mut pair, "pin.dwprt", [20.0, 0.0, 0.0], false);
    pair.call("assembly_save", json!({ "path": at("pair.dwasm") }));

    let mut rig = Part::block(60.0, 40.0, 5.0);
    rig.call("save", json!({ "path": at("base.dwprt") }));
    rig.call("make_assembly", json!({}));
    insert(&mut rig, "pair.dwasm", [5.0, 0.0, 5.0], true);
    let spare = insert(&mut rig, "pin.dwprt", [-20.0, 0.0, 5.0], false);
    let doc = &mut rig.0.assembly.session.as_mut().unwrap().doc;
    doc.set_suppressed(&[spare.parse().unwrap()], true).unwrap();
    rig.call("assembly_save", json!({ "path": at("rig.dwasm") }));

    let doc = &mut rig.0.assembly.session.as_mut().unwrap().doc;
    let source = soliddraft_assembly::KernelSource::new(soliddraft_app::startup::kernel());
    let written = soliddraft_assembly::write_step(doc, &source).unwrap();
    let read = soliddraft_app::startup::kernel().read_step_structure(&written.bytes).unwrap();
    let named = |name: &str| read.definitions.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("no {name}"));
    let StepContent::Assembly(top) = &read.definitions[read.root].content else { panic!("the root is an assembly") };
    assert_eq!(top.len(), 2, "the pin that was left out is not in the file");
    let placed = top.iter().find(|c| read.definitions[c.definition].name == "pair").unwrap();
    assert!(placed.translation_mm.iter().zip([5.0, 0.0, 5.0]).all(|(a, b)| (a - b).abs() < 1e-9), "{placed:?}");
    let [x, y, z, w] = placed.rotation;
    assert!(x.abs() + y.abs() < 1e-9 && (z * w - 0.5).abs() < 1e-9, "a quarter turn: {placed:?}");
    let StepContent::Assembly(pins) = &named("pair").content else { panic!("the pair is an assembly") };
    assert_eq!(pins.len(), 2);

    for (extra, name) in [
        (json!({ "prefix": "P-" }), "P-pin.dwprt"),
        (json!({ "suffix": "-B" }), "pin-B.dwprt"),
        (json!({ "prefix": "P-", "suffix": "-B" }), "P-pin-B.dwprt"),
        (json!({}), "pin.dwprt"),
    ] {
        let to = folder.join(format!("packed {}", name.trim_end_matches(".dwprt")));
        let mut input = extra;
        input["folder"] = json!(to.to_string_lossy());
        rig.call("assembly_pack_and_go", input);
        let files = files_under(&to);
        assert!(files.iter().any(|f| f == name), "{name} is not among {files:?}");
        assert_eq!(files.iter().filter(|f| f.ends_with(".dwprt")).count(), 2, "{files:?}");
        assert_eq!(files.iter().filter(|f| f.ends_with(".dwasm")).count(), 2, "{files:?}");
        let root = files.iter().find(|f| f.contains("rig")).unwrap();
        let mut again = Part::new();
        again.call("open", json!({ "path": path_of(&to, root) }));
        let parts = again.0.assembly.session.as_ref().unwrap().doc.placed_occurrences();
        assert!(parts.len() >= 4, "the packed copy opens with its parts");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

fn walk(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let entries = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
    entries.flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] }).collect()
}

fn files_under(folder: &std::path::Path) -> Vec<String> {
    walk(folder).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

fn path_of(folder: &std::path::Path, name: &str) -> String {
    let found = walk(folder).into_iter().find(|p| p.file_name().unwrap() == name).unwrap();
    found.to_string_lossy().into_owned()
}

/// Every tool that offers a fixed choice refuses another and names those it has, and every tool
/// refuses an input it does not know.
#[test]
fn tools_refuse_what_they_do_not_have() {
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_assistant::tools::{ToolHost, validate};
    let mut part = Part::block(10.0, 10.0, 10.0);
    let specs = AppTools { state: &mut part.0 }.tools();
    assert!(specs.len() > 100, "{} tools", specs.len());
    let mut choices = 0;
    for spec in &specs {
        assert!(validate(&spec.input_schema, &json!({ "no such input": 1 })).is_err(), "{}", spec.name);
        for (name, schema) in spec.input_schema["properties"].as_object().into_iter().flatten() {
            let offered = std::iter::once(schema).chain(schema["anyOf"].as_array().into_iter().flatten());
            for options in offered.filter_map(|s| s["enum"].as_array()) {
                let wrong = validate(schema, &json!("no such choice")).unwrap_err();
                let named = options.iter().filter_map(Value::as_str).all(|o| wrong.contains(o));
                assert!(named, "{} {name}: {wrong}", spec.name);
                choices += 1;
            }
        }
    }
    assert!(choices > 10, "{choices} choices were tried");
    let refusal = part.refused("combine", json!({ "with": "Boss-Extrude1", "operation": "glue" }));
    assert!(refusal.contains("join") && refusal.contains("common"), "{refusal}");
}

#[test]
fn a_file_opened_again_is_first_in_the_recent_files_and_there_once() {
    use soliddraft_app::file;
    let folder = folder("journeys-recent");
    file::set_config_dir(Some(folder.join("config")));
    std::fs::create_dir_all(folder.join("config")).unwrap();
    let paths = ["one.dwprt", "two.dwprt", "three.dwprt"].map(|n| folder.join(n));
    for path in &paths {
        std::fs::write(path, b"part").unwrap();
        file::remember(path);
    }
    file::remember(&paths[0]);
    file::finish_recent();
    let names: Vec<_> = file::recent().iter().map(|p| p.file_name().unwrap().to_owned()).collect();
    assert_eq!(names, ["one.dwprt", "three.dwprt", "two.dwprt"]);
    std::fs::remove_file(&paths[2]).unwrap();
    assert_eq!(file::recent().len(), 2, "a file that is gone is not offered");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn cancel_in_preferences_takes_every_change_back() {
    use soliddraft_app::commands::KeyChord;
    use soliddraft_app::navigation::NavigationSettings;
    use soliddraft_app::preferences::{Change, Preferences};
    use soliddraft_app::settings::InstallKind;
    let folder = folder("journeys-preferences");
    soliddraft_app::file::set_config_dir(Some(folder.clone()));
    let navigation = NavigationSettings::new(InstallKind::Existing);
    let mut shown = Preferences::new(&navigation, Default::default(), Default::default());
    let (grid, keys, draft) = (shown.grid, shown.shortcuts.clone(), shown.draft.clone());
    shown.grid.fixed_mm += 1.0;
    shown.grid.follow_zoom = !shown.grid.follow_zoom;
    shown.draft.camera.orbit_sensitivity *= 2.0;
    shown.shortcuts.assign("fillet", KeyChord::parse("Ctrl+Shift+F9").unwrap()).unwrap();
    shown.cancel_and_close();
    assert!(shown.grid == grid && shown.shortcuts == keys && shown.draft == draft, "all as it was");
    let changes = shown.take_changes();
    assert!(changes.iter().any(|c| matches!(c, Change::Grid { style, .. } if *style == grid)), "{changes:?}");
    assert!(changes.iter().any(|c| matches!(c, Change::Navigation(s) if *s == draft)), "{changes:?}");
    assert!(changes.iter().any(|c| matches!(c, Change::Shortcuts(s) if *s == keys)), "{changes:?}");
    std::fs::remove_dir_all(folder).unwrap();
}
