//! A hole series through a three-plate stack made through the tools: what each plate gets,
//! the bill, the mass and the drawing in each configuration, a section, a STEP file, and the
//! assistant's card for a plain cut. The plate is 40 x 40 x 10.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kurbo::{PathEl, Point};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::chat::ChatState;
use soliddraft_app::state::AppState;
use soliddraft_assistant::tools::call_checked;
use soliddraft_assistant::{Caller, MockProvider, MockTurn};

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, input.clone(), &caller);
    assert!(!out.is_error, "{name} {input}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

fn volume(state: &mut AppState) -> f64 {
    let report = tool(state, "assembly_mass_properties", json!({}))["mass_properties"].clone();
    report["volume_mm3"].as_f64().expect("a volume")
}

fn bill(state: &mut AppState) -> Vec<(String, u64)> {
    let lines = tool(state, "assembly_bom", json!({}))["lines"].clone();
    let mut rows: Vec<_> = lines
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["name"].as_str().unwrap().to_owned(), l["quantity"].as_u64().unwrap()))
        .collect();
    rows.sort();
    rows
}

/// Whether the top view of a new drawing of the saved assembly has a circle of each
/// diameter about (10, 5) on the plate.
fn drawn(state: &mut AppState, file: &Path, diameters: [f64; 2]) -> [bool; 2] {
    tool(state, "assembly_make_drawing", json!({ "views": ["top"] }));
    tool(state, "drawing_save", json!({ "path": file }));
    let (drawing, _) = soliddraft_drawing::file::read(file).unwrap();
    tool(state, "drawing_close", json!({}));
    tool(state, "show_assembly", json!({}));
    let curves = &drawing.sheets[0].views[0].geometry.curves;
    let points: Vec<Vec<Point>> = curves
        .iter()
        .map(|c| {
            let mut points = Vec::new();
            kurbo::flatten(c.path.iter(), 1e-4, |el| {
                if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                    points.push(p);
                }
            });
            points
        })
        .collect();
    // The plates' outline is the widest thing in the view: it gives the scale and centre.
    let all = points.iter().flatten();
    let (low, high) = all.fold((Point::new(f64::MAX, f64::MAX), Point::new(f64::MIN, f64::MIN)), |(low, high), p| {
        (Point::new(low.x.min(p.x), low.y.min(p.y)), Point::new(high.x.max(p.x), high.y.max(p.y)))
    });
    let scale = (high.x - low.x) / 40.0;
    let centre = Point::new((low.x + high.x) / 2.0 + 10.0 * scale, (low.y + high.y) / 2.0 + 5.0 * scale);
    diameters.map(|d| {
        let on = |p: &Point| (p.distance(centre) / scale - d / 2.0).abs() < 0.05;
        points.iter().any(|curve| curve.len() > 4 && curve.iter().all(on))
    })
}

/// How far the straight upright lines of a section across the hole at (10, 5) are from the
/// middle of the plates.
fn sectioned(state: &mut AppState, file: &Path) -> Vec<f64> {
    let made = tool(state, "assembly_make_drawing", json!({ "views": ["front"] }));
    let front = made["drawing"]["sheets"][0]["views"][0]["id"].clone();
    let across = json!({ "view": front, "through": [10, 5, 15], "direction": "vertical", "flip": false });
    tool(state, "drawing_section", across);
    tool(state, "drawing_save", json!({ "path": file }));
    let (drawing, _) = soliddraft_drawing::file::read(file).unwrap();
    tool(state, "drawing_close", json!({}));
    tool(state, "show_assembly", json!({}));
    let section = drawing.sheets[0].views.last().unwrap();
    let mut upright = Vec::new();
    for curve in &section.geometry.curves {
        let mut points = Vec::new();
        kurbo::flatten(curve.path.iter(), 1e-4, |el| {
            if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                points.push(p);
            }
        });
        if points.len() > 1 && points.iter().all(|p| (p.x - points[0].x).abs() < 1e-6) {
            upright.push(points[0].x);
        }
    }
    let (low, high) = upright.iter().fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
    let (middle, scale) = ((low + high) / 2.0, (high - low) / 40.0);
    let mut out: Vec<f64> = upright.iter().map(|x| ((x - middle).abs() / scale * 10.0).round() / 10.0).collect();
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

#[test]
fn a_hole_series_through_three_plates_shows_in_each_configuration_and_its_drawing() {
    let dir: PathBuf = std::env::temp_dir().join(format!("soliddraft-app-cuts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let provider = Arc::new(MockProvider::new(Vec::new()));
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    state.chat = ChatState::connected(provider.clone());
    let part = dir.join("plate.dwprt");
    tool(&mut state, "new_part", json!({}));
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
    tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    tool(&mut state, "save", json!({ "path": part }));
    tool(&mut state, "make_assembly", json!({}));
    let mut top = String::new();
    for z in [10, 20] {
        let placement = json!({ "translation": [0, 0, z], "rotation": [0, 0, 0, 1] });
        let placed = tool(&mut state, "insert_component", json!({ "paths": [part], "placement": placement }));
        top = placed["inserted"].as_str().unwrap().to_owned();
    }
    let root = dir.join("stack.dwasm");
    tool(&mut state, "assembly_add_configuration", json!({ "name": "Plain" }));

    let series = json!({ "path": top, "point": [10, 5, 30], "size": "M6", "into": "assembly" });
    let made = tool(&mut state, "assembly_hole_series", series);
    let roles: Vec<&str> = made["parts"].as_array().unwrap().iter().filter_map(|p| p["role"].as_str()).collect();
    assert_eq!(roles, ["clearance", "clearance", "tapped"], "{made}");
    let cut = 3.0 * 16000.0 - PI / 4.0 * 10.0 * (2.0 * 6.6 * 6.6 + 25.0);
    assert!((volume(&mut state) - cut).abs() < 0.5);
    assert_eq!(bill(&mut state), [("plate (M6 clearance)".into(), 2), ("plate (M6 tapped)".into(), 1)]);
    tool(&mut state, "assembly_save", json!({ "path": root }));
    assert_eq!(drawn(&mut state, &dir.join("cut.dwdrw"), [6.6, 5.0]), [true, true]);

    tool(&mut state, "assembly_activate_configuration", json!({ "name": "Plain" }));
    tool(&mut state, "assembly_save", json!({ "path": root }));
    assert!((volume(&mut state) - 3.0 * 16000.0).abs() < 0.5);
    assert_eq!(bill(&mut state), [("plate".into(), 3)]);
    assert_eq!(drawn(&mut state, &dir.join("plain.dwdrw"), [6.6, 5.0]), [false, false]);

    // The assistant's cut waits on a card; applied, it is one undo step.
    let cut = json!({ "action": "cut", "cut": { "path": top, "point": [0, 0, 30], "diameter": 8 } });
    provider.push(vec![MockTurn::tools("", vec![("assembly_parts", cut)]), MockTurn::text("Done.")]);
    state.chat.draft = "bore the middle of the stack".into();
    state.send_chat();
    state.wait_assistant();
    let card = state.chat.book.proposals.last().expect("a card").clone();
    let said = |what: &str| card.rows.iter().find(|(named, _)| named == what).map(|(_, said)| said.as_str());
    assert_eq!(said("Starts on").map(|s| s.ends_with(", at (0, 0, 10) in that part")), Some(true), "{:?}", card.rows);
    assert_eq!((said("Cut"), said("Depth")), (Some("8 mm round"), Some("through everything")));
    assert_eq!(said("Parts").map(|s| s.split(", ").count()), Some(3), "{:?}", card.rows);
    assert_eq!(said("Goes in"), Some("This assembly"));
    assert_eq!(said("Configurations"), Some("This one; the others leave it out"));
    assert!((volume(&mut state) - 3.0 * 16000.0).abs() < 0.5, "nothing changes until it is applied");
    state.apply_proposal(&card.id);
    let bored = 3.0 * 16000.0 - 3.0 * PI / 4.0 * 64.0 * 10.0;
    assert!((volume(&mut state) - bored).abs() < 0.5);
    tool(&mut state, "undo", json!({}));
    assert!((volume(&mut state) - 3.0 * 16000.0).abs() < 0.5);

    // A section across the holes shows each plate's own, and a STEP file read back has them.
    tool(&mut state, "assembly_activate_configuration", json!({ "name": "Default" }));
    tool(&mut state, "assembly_save", json!({ "path": root }));
    let lines = sectioned(&mut state, &dir.join("section.dwdrw"));
    for edge in [1.7, 8.3, 2.5, 7.5, 20.0] {
        assert!(lines.contains(&edge), "no line at {edge}: {lines:?}");
    }
    let step = tool(&mut state, "assembly_export_step", json!({ "path": dir.join("stack.step") }));
    assert_eq!(step["problems"], json!([]), "{step}");
    let back = json!({ "path": dir.join("stack.step"), "out": dir.join("back.dwasm") });
    tool(&mut state, "import_step_assembly", back);
    let cut = 3.0 * 16000.0 - PI / 4.0 * 10.0 * (2.0 * 6.6 * 6.6 + 25.0);
    assert!((volume(&mut state) - cut).abs() < 0.5, "{}", volume(&mut state));
    let _ = std::fs::remove_dir_all(dir);
}
/// A hole series goes through parts inside a sub-assembly: it asks the same question about a
/// part another assembly uses (a new configuration here), writes the part file and the
/// sub-assembly file, and undo puts both back. Save and reopen keep the holes.
#[test]
fn a_hole_series_writes_into_parts_inside_a_subassembly() {
    let dir: PathBuf = std::env::temp_dir().join(format!("soliddraft-app-nested-cuts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let provider = Arc::new(MockProvider::new(Vec::new()));
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    state.chat = ChatState::connected(provider.clone());
    let plate = dir.join("plate.dwprt");
    tool(&mut state, "new_part", json!({}));
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
    tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    tool(&mut state, "save", json!({ "path": plate }));

    // A sub-assembly with two stacked plates.
    let sub = dir.join("sub.dwasm");
    tool(&mut state, "make_assembly", json!({}));
    tool(
        &mut state,
        "insert_component",
        json!({ "paths": [plate], "placement": { "translation": [0, 0, 10], "rotation": [0, 0, 0, 1] } }),
    );
    tool(&mut state, "assembly_save", json!({ "path": sub }));
    assert!((volume(&mut state) - 32000.0).abs() < 1.0);

    // Another assembly places the plate directly, so the part is used elsewhere.
    let other = dir.join("other.dwasm");
    tool(&mut state, "open", json!({ "path": plate }));
    tool(&mut state, "make_assembly", json!({}));
    tool(&mut state, "assembly_save", json!({ "path": other }));
    assert!((volume(&mut state) - 16000.0).abs() < 1.0);

    // The root assembly places the sub-assembly at the origin.
    let root = dir.join("root.dwasm");
    let dummy = dir.join("dummy.dwprt");
    tool(&mut state, "new_part", json!({}));
    let small = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 5, "height": 5 });
    tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [small] }));
    tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
    tool(&mut state, "save", json!({ "path": dummy }));
    tool(&mut state, "make_assembly", json!({}));
    let summary = tool(&mut state, "model_summary", json!({}));
    let dummy_path = summary["assembly"]["occurrences"]
        .as_object()
        .unwrap()
        .values()
        .find(|v| v["kind"] == "part" && !v["path"].as_str().unwrap().contains('/'))
        .and_then(|v| v["path"].as_str())
        .expect("the dummy part")
        .to_owned();
    tool(&mut state, "assembly_delete_component", json!({ "paths": [dummy_path] }));
    tool(
        &mut state,
        "insert_component",
        json!({ "paths": [sub], "placement": { "translation": [0, 0, 0], "rotation": [0, 0, 0, 1] } }),
    );
    tool(&mut state, "assembly_save", json!({ "path": root }));
    assert!((volume(&mut state) - 32000.0).abs() < 1.0);

    let summary = tool(&mut state, "model_summary", json!({}));
    let mut nested: Vec<(String, f64)> = summary["assembly"]["occurrences"]
        .as_object()
        .unwrap()
        .values()
        .filter(|v| v["kind"] == "part" && v["path"].as_str().unwrap().contains('/'))
        .map(|v| (v["path"].as_str().unwrap().to_owned(), v["world"]["translation"][2].as_f64().unwrap()))
        .collect();
    nested.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(nested.len(), 2, "{summary}");
    let paths: Vec<String> = nested.iter().map(|(path, _)| path.clone()).collect();
    let top = nested.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0.clone();
    assert!((nested.iter().map(|(_, z)| *z).fold(f64::MIN, f64::max) - 10.0).abs() < 1e-6);

    let before_plate = std::fs::read(&plate).unwrap();
    let before_sub = std::fs::read(&sub).unwrap();
    let made = tool(
        &mut state,
        "assembly_hole_series",
        json!({ "path": top, "point": [10, 5, 20], "parts": paths, "size": "M6", "into": "parts" }),
    );
    let files: std::collections::BTreeSet<PathBuf> =
        made["files"].as_array().unwrap().iter().map(|v| PathBuf::from(v.as_str().unwrap())).collect();
    assert_eq!(files, std::collections::BTreeSet::from([plate.clone(), sub.clone()]), "{made}");
    let after_plate = std::fs::read(&plate).unwrap();
    let after_sub = std::fs::read(&sub).unwrap();
    assert_ne!(after_plate, before_plate);
    assert_ne!(after_sub, before_sub);
    let cut = 2.0 * 16000.0 - PI / 4.0 * 10.0 * (6.6 * 6.6 + 25.0);
    assert!((volume(&mut state) - cut).abs() < 0.5, "{}", volume(&mut state));

    tool(&mut state, "undo", json!({}));
    assert!((volume(&mut state) - 32000.0).abs() < 1.0);
    assert_eq!(std::fs::read(&plate).unwrap(), before_plate);
    assert_eq!(std::fs::read(&sub).unwrap(), before_sub);
    tool(&mut state, "redo", json!({}));
    assert!((volume(&mut state) - cut).abs() < 0.5, "{}", volume(&mut state));
    assert_eq!(std::fs::read(&plate).unwrap(), after_plate);
    assert_eq!(std::fs::read(&sub).unwrap(), after_sub);

    tool(&mut state, "assembly_save", json!({ "path": root }));
    // The other assembly shows the plate's own configuration, with no holes.
    tool(&mut state, "open", json!({ "path": other }));
    assert!((volume(&mut state) - 16000.0).abs() < 1.0);
    // The root keeps the written holes and their paths.
    tool(&mut state, "open", json!({ "path": root }));
    assert!((volume(&mut state) - cut).abs() < 0.5, "{}", volume(&mut state));
    let summary = tool(&mut state, "model_summary", json!({}));
    let cut_json = &summary["assembly"]["cuts"][0];
    assert_eq!(cut_json["into_parts"], true, "{summary}");
    let result_paths: std::collections::BTreeSet<String> =
        cut_json["results"].as_array().unwrap().iter().filter_map(|r| r["path"].as_str().map(str::to_owned)).collect();
    assert_eq!(result_paths, paths.iter().cloned().collect(), "{summary}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Holes into a plate two sub-assemblies deep. The assembly's own sub-assembly files are no
/// other users of it, and a copy saved for another assembly's sake reaches the file that
/// places it.
#[test]
fn a_hole_series_two_subassemblies_deep_asks_only_about_other_assemblies() {
    let dir: PathBuf = std::env::temp_dir().join(format!("soliddraft-app-deep-cuts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    let [one, two, three] = ["p1", "p2", "p3"].map(|name| dir.join(format!("{name}.dwprt")));
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    for part in [&one, &two, &three] {
        tool(&mut state, "new_part", json!({}));
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
        tool(&mut state, "save", json!({ "path": part }));
    }
    let insert = |state: &mut AppState, file: &Path, z: i32| {
        let placement = json!({ "translation": [0, 0, z], "rotation": [0, 0, 0, 1] });
        let placed = tool(state, "insert_component", json!({ "paths": [file], "placement": placement }));
        placed["inserted"].as_str().unwrap().to_owned()
    };
    let first = |state: &mut AppState| {
        let summary = tool(state, "model_summary", json!({}));
        let occurrences = summary["assembly"]["occurrences"].as_object().unwrap();
        occurrences.keys().find(|path| !path.contains('/')).unwrap().clone()
    };
    let (inner, mid, root) = (dir.join("inner.dwasm"), dir.join("mid.dwasm"), dir.join("root.dwasm"));
    tool(&mut state, "open", json!({ "path": two }));
    tool(&mut state, "make_assembly", json!({}));
    tool(&mut state, "assembly_save", json!({ "path": inner }));
    tool(&mut state, "open", json!({ "path": one }));
    tool(&mut state, "make_assembly", json!({}));
    let held = first(&mut state);
    insert(&mut state, &inner, 0);
    tool(&mut state, "assembly_delete_component", json!({ "paths": [held] }));
    tool(&mut state, "assembly_save", json!({ "path": mid }));
    tool(&mut state, "open", json!({ "path": one }));
    tool(&mut state, "make_assembly", json!({}));
    let bottom = first(&mut state);
    insert(&mut state, &mid, 5);
    let top = insert(&mut state, &three, 10);
    tool(&mut state, "assembly_save", json!({ "path": root }));
    let summary = tool(&mut state, "model_summary", json!({}));
    let occurrences = summary["assembly"]["occurrences"].as_object().unwrap();
    let deep = occurrences.values().find(|v| v["kind"] == "part" && v["path"].as_str().unwrap().contains('/'));
    let deep = deep.unwrap()["path"].as_str().unwrap().to_owned();
    let holed = 24000.0 - PI / 4.0 * 5.0 * (2.0 * 6.6 * 6.6 + 25.0);
    let series = json!({ "path": top, "point": [10, 5, 15], "parts": [bottom, deep, top], "size": "M6",
        "into": "parts", "used_elsewhere": "save_copy" });
    let copy = dir.join("p2 (holes).dwprt");

    // Only this assembly's own sub-assembly places p2: nothing is copied.
    tool(&mut state, "assembly_hole_series", series.clone());
    assert!(!copy.exists(), "p2 is used nowhere else");
    assert!((volume(&mut state) - holed).abs() < 0.5, "{}", volume(&mut state));
    tool(&mut state, "undo", json!({}));

    tool(&mut state, "open", json!({ "path": two }));
    tool(&mut state, "make_assembly", json!({}));
    tool(&mut state, "assembly_save", json!({ "path": dir.join("other.dwasm") }));
    // The part tab lets go of p2, which is written.
    tool(&mut state, "new_part", json!({}));
    tool(&mut state, "open", json!({ "path": root }));
    let before = [&two, &inner, &mid].map(|file| std::fs::read(file).unwrap());
    let made = tool(&mut state, "assembly_hole_series", series);
    assert!(copy.exists(), "{made}");
    assert_eq!(std::fs::read(&two).unwrap(), before[0], "the other assembly's plate is as it was");
    assert_ne!(std::fs::read(&inner).unwrap(), before[1], "the sub-assembly places the copy");
    assert_ne!(std::fs::read(&mid).unwrap(), before[2], "and the one above follows");
    assert!((volume(&mut state) - holed).abs() < 0.5, "{}", volume(&mut state));
    tool(&mut state, "assembly_save", json!({ "path": root }));
    tool(&mut state, "open", json!({ "path": root }));
    assert!((volume(&mut state) - holed).abs() < 0.5, "{}", volume(&mut state));
    let _ = std::fs::remove_dir_all(dir);
}

/// Holes into a plate under a sub-assembly that another assembly holds too. That other assembly
/// keeps its plate unless the user writes anyway, whichever file holds the sub-assembly there.
#[test]
fn a_hole_series_leaves_a_sub_assembly_another_assembly_holds() {
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    let holed = 16000.0 - PI / 4.0 * 5.0 * (6.6 * 6.6 + 25.0);
    let drilled = 8000.0 - PI / 4.0 * 5.0 * 6.6 * 6.6;
    for (through_mid, answer) in [
        (false, None),
        (false, Some("new_configuration")),
        (false, Some("write_anyway")),
        (false, Some("save_copy")),
        (true, None),
        (true, Some("save_copy")),
    ] {
        let dir: PathBuf = std::env::temp_dir().join(format!("soliddraft-app-held-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(soliddraft_app::startup::new_document());
        let [one, two] = ["p1", "p2"].map(|name| dir.join(format!("{name}.dwprt")));
        for part in [&one, &two] {
            tool(&mut state, "new_part", json!({}));
            tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
            tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
            tool(&mut state, "save", json!({ "path": part }));
        }
        let [sub, mid, other, root] = ["s", "mid", "other", "root"].map(|name| dir.join(format!("{name}.dwasm")));
        // A new assembly at `path` that holds `file` alone.
        let holding = |state: &mut AppState, path: &Path, file: &Path| {
            tool(state, "open", json!({ "path": file }));
            tool(state, "make_assembly", json!({}));
            if file.extension().is_some_and(|e| e == "dwasm") {
                let summary = tool(state, "model_summary", json!({}));
                let held = summary["assembly"]["occurrences"].as_object().unwrap().keys().next().unwrap().clone();
                tool(state, "insert_component", json!({ "paths": [file] }));
                tool(state, "assembly_delete_component", json!({ "paths": [held] }));
            }
            tool(state, "assembly_save", json!({ "path": path }));
        };
        tool(&mut state, "open", json!({ "path": two }));
        tool(&mut state, "make_assembly", json!({}));
        tool(&mut state, "assembly_save", json!({ "path": sub }));
        let insert = |state: &mut AppState, file: &Path, z: i32| {
            let placement = json!({ "translation": [0, 0, z], "rotation": [0, 0, 0, 1] });
            tool(state, "insert_component", json!({ "paths": [file], "placement": placement }));
        };
        let above = |state: &mut AppState, path: &Path, child: &Path| {
            tool(state, "open", json!({ "path": one }));
            tool(state, "make_assembly", json!({}));
            let summary = tool(state, "model_summary", json!({}));
            let held = summary["assembly"]["occurrences"].as_object().unwrap().keys().next().unwrap().clone();
            insert(state, child, 0);
            tool(state, "assembly_delete_component", json!({ "paths": [held] }));
            tool(state, "assembly_save", json!({ "path": path }));
        };
        above(&mut state, &mid, &sub);
        above(&mut state, &other, if through_mid { &mid } else { &sub });
        tool(&mut state, "open", json!({ "path": one }));
        tool(&mut state, "make_assembly", json!({}));
        insert(&mut state, &mid, 5);
        tool(&mut state, "assembly_save", json!({ "path": root }));
        // The part tab lets go of p2, which is written.
        tool(&mut state, "new_part", json!({}));
        tool(&mut state, "open", json!({ "path": root }));
        let summary = tool(&mut state, "model_summary", json!({}));
        let parts: Vec<&serde_json::Value> =
            summary["assembly"]["occurrences"].as_object().unwrap().values().filter(|v| v["kind"] == "part").collect();
        let deep = parts.iter().find(|v| v["path"].as_str().unwrap().contains('/')).unwrap()["path"].clone();
        let flat = parts.iter().find(|v| !v["path"].as_str().unwrap().contains('/')).unwrap()["path"].clone();

        let files = [&one, &two, &sub, &mid, &other];
        let before = files.map(|file| std::fs::read(file).unwrap());
        let mut series =
            json!({ "path": deep, "point": [10, 5, 10], "parts": [deep, flat], "size": "M6", "into": "parts" });
        if let Some(answer) = answer {
            series["used_elsewhere"] = json!(answer);
        }
        let made = tool(&mut state, "assembly_hole_series", series);
        assert!((volume(&mut state) - holed).abs() < 0.5, "{answer:?}: {} {made}", volume(&mut state));
        let anyway = answer == Some("write_anyway");
        assert_eq!(std::fs::read(&sub).unwrap() == before[2], !anyway, "{answer:?}: {made}");
        assert_eq!(dir.join("s (holes).dwasm").exists(), !anyway, "{answer:?}: {made}");
        assert_eq!(std::fs::read(&other).unwrap(), before[4], "{answer:?}: {made}");

        tool(&mut state, "undo", json!({}));
        assert!((volume(&mut state) - 16000.0).abs() < 1.0, "{answer:?}: {}", volume(&mut state));
        assert_eq!(files.map(|file| std::fs::read(file).unwrap()), before, "{answer:?}");
        assert!(!dir.join("s (holes).dwasm").exists(), "{answer:?}");
        tool(&mut state, "redo", json!({}));
        assert!((volume(&mut state) - holed).abs() < 0.5, "{answer:?}: {}", volume(&mut state));
        tool(&mut state, "assembly_save", json!({ "path": root }));

        tool(&mut state, "open", json!({ "path": other }));
        let summary = tool(&mut state, "model_summary", json!({}));
        let stale = summary["assembly"]["components"].as_array().unwrap().iter().any(|c| c["status"] != "current");
        if stale {
            tool(&mut state, "assembly_update", json!({}));
        }
        let wanted = if anyway { drilled } else { 8000.0 };
        assert!((volume(&mut state) - wanted).abs() < 0.5, "{through_mid} {answer:?}: {}", volume(&mut state));
        tool(&mut state, "open", json!({ "path": root }));
        assert!((volume(&mut state) - holed).abs() < 0.5, "{answer:?}: {}", volume(&mut state));
        let _ = std::fs::remove_dir_all(dir);
    }
}
