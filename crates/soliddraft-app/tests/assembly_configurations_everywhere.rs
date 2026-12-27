//! One small assembly with two part configurations and two assembly configurations, run
//! through every assembly tool, against numbers worked out by hand.
//!
//! The plate is 60 x 40 x 5, part number PLT, at 8000 kg/m³: 12000 mm³, 0.096 kg.
//! The block is 20 x 20. Default is 10 tall with a 4 x 4 x 2 pocket in its bottom face,
//! part number BLK-10: 3968 mm³. Tall is 30 tall without the pocket, BLK-30: 12000 mm³.
//! At 2500 kg/m³ they weigh 0.00992 and 0.030 kg. The pin is a 2 mm cube, 0.000008 kg.
//!
//! The assembly places the plate, block A, block B, a pin mated into A's pocket and a
//! second pin on its own above B. In Default both blocks are Default and sit 4 mm in from
//! the plate's ends. Open shows B in Tall, moves A 6 mm and B 10 mm in from the ends, and
//! suppresses the pin in the pocket. Only in Open does B reach the pin above it.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::behind::{Shown, notice};
use soliddraft_app::command_tools::board_bracket;
use soliddraft_app::document::Command;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_materials::Material;
use soliddraft_model::configs::Edit;

struct Session {
    state: AppState,
    dir: PathBuf,
}

impl Session {
    fn new(name: &str) -> Session {
        let folder = format!("soliddraft-configurations-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(folder);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Session { state: AppState::new(board_bracket()), dir }
    }

    fn try_call(&mut self, name: &str, input: Value) -> Result<Value, String> {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, input, &caller);
        if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
    }

    fn call(&mut self, name: &str, input: Value) -> Value {
        self.try_call(name, input.clone()).unwrap_or_else(|e| panic!("{name} {input}: {e}"))
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    fn edit(&mut self, edit: Edit) {
        self.state.doc.apply(Command::EditParameters(edit)).unwrap();
    }

    fn property(&mut self, configuration: &str, number: &str) {
        let configuration = configuration.into();
        self.edit(Edit::Property { configuration, name: "Part number".into(), text: number.into() });
    }

    /// A new part left open: a `w` x `d` x `h` block on the top plane, centred.
    fn block(&mut self, [w, d, h]: [f64; 3], density: f64) {
        self.call("assembly_show_part", json!({}));
        self.call("new_part", json!({}));
        let rectangle = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": w, "height": d });
        self.call("sketch", json!({ "plane": "top", "shapes": [rectangle] }));
        self.call("extrude", json!({ "sketch": "Sketch1", "depth": h, "flip": false }));
        let mut material = Material::new("test", "Test");
        material.density_kg_m3 = Some(density);
        self.state.doc.set_material(Some(material), None).unwrap();
    }

    fn save_part(&mut self, name: &str) -> String {
        let path = self.path(name);
        self.call("save", json!({ "path": path }));
        path
    }

    /// The plate, the two-configuration block and the pin, as files.
    fn parts(&mut self) -> [String; 3] {
        self.block([60.0, 40.0, 5.0], 8000.0);
        self.property("Default", "PLT");
        let plate = self.save_part("plate.dwprt");

        self.block([20.0, 20.0, 10.0], 2500.0);
        let pocket = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 4, "height": 4 });
        self.call("sketch", json!({ "plane": "top", "shapes": [pocket] }));
        self.call("cut", json!({ "sketch": "Sketch2", "through_all": false, "depth": 2, "flip": true }));
        self.property("Default", "BLK-10");
        self.call("add_configuration", json!({ "name": "Tall" }));
        let model = self.state.doc.model();
        let table = model.values_table();
        let mut names = table.groups.iter().flat_map(|g| &g.rows).map(|r| r.name.clone());
        let depth = names.find(|n| n.starts_with("Boss") && n.ends_with(".Depth")).unwrap();
        let cut = model.features().iter().find(|f| f.name.starts_with("Cut")).unwrap().id;
        self.call("set_configuration_value", json!({ "configuration": "Tall", "name": depth, "expression": "30 mm" }));
        self.edit(Edit::Suppress { configuration: "Tall".into(), feature: cut, suppressed: Some(true) });
        self.property("Tall", "BLK-30");
        let block = self.save_part("block.dwprt");

        self.block([2.0, 2.0, 2.0], 1000.0);
        self.property("Default", "PIN");
        let pin = self.save_part("pin.dwprt");
        [plate, block, pin]
    }

    fn insert(&mut self, file: &str, translation: [f64; 3]) -> u64 {
        let placement = json!({ "translation": translation, "rotation": [0, 0, 0, 1] });
        let placed = self.call("insert_component", json!({ "paths": [file], "placement": placement }));
        placed["inserted"].as_str().unwrap().parse().unwrap()
    }

    fn summary(&mut self) -> Value {
        self.call("model_summary", json!({}))["assembly"].clone()
    }

    /// Where the component sits, rounded to a thousandth.
    fn at(&mut self, component: u64) -> [f64; 3] {
        let summary = self.summary();
        let path = component.to_string();
        let row = summary["occurrences"][&path].clone();
        assert!(!row.is_null(), "no occurrence {path}");
        let t = &summary["components"].as_array().unwrap().iter().find(|c| c["path"] == path.as_str()).unwrap()["translation"];
        std::array::from_fn(|i| (t[i].as_f64().unwrap() * 1000.0).round() / 1000.0)
    }

    /// How tall the component is shown.
    fn height(&mut self, component: u64) -> f64 {
        let summary = self.summary();
        let path = component.to_string();
        let rows = summary["components"].as_array().unwrap();
        let bounds = &rows.iter().find(|c| c["path"] == path.as_str()).unwrap()["bounds"];
        ((bounds["max"][2].as_f64().unwrap() - bounds["min"][2].as_f64().unwrap()) * 1000.0).round() / 1000.0
    }

    fn mass(&mut self) -> f64 {
        let report = self.call("assembly_mass_properties", json!({}))["mass_properties"].clone();
        assert_eq!(report["left_out"], json!([]), "{report}");
        (report["mass"]["mass_kg"].as_f64().unwrap() * 1e6).round() / 1e6
    }

    /// The bill of materials as "part number x quantity", in part number order.
    fn bill(&mut self) -> Vec<String> {
        let path = self.path("bom.csv");
        self.call("assembly_export_bom", json!({ "path": path }));
        let text = std::fs::read_to_string(path).unwrap();
        let mut rows: Vec<String> = text
            .lines()
            .skip(1)
            .map(|line| {
                let cells: Vec<&str> = line.split(',').collect();
                format!("{} x {}", cells[1], cells[4])
            })
            .collect();
        rows.sort();
        rows
    }

    /// The pairs that interfere, as component paths.
    fn clashes(&mut self) -> Vec<String> {
        let report = self.call("assembly_check_interference", json!({}))["report"].clone();
        assert_eq!(report["skipped"], json!([]), "{report}");
        assert_eq!(report["complete"], json!(true), "{report}");
        let results = report["results"].as_array().unwrap();
        results
            .iter()
            .filter(|r| r["outcome"] == "interferes")
            .map(|r| format!("{}-{}", r["a"].as_str().unwrap(), r["b"].as_str().unwrap()))
            .collect()
    }

    /// The bill on the open drawing, as "part number x quantity".
    fn drawn_bill(&mut self) -> Vec<String> {
        let drawing = &self.state.drawing.session.as_ref().expect("a drawing is open").doc.drawing;
        let table = drawing.sheets[0].tables.iter().find(|t| !t.bom.is_empty()).expect("a BOM table");
        let mut rows: Vec<String> = table.bom.iter().map(|r| format!("{} x {}", r.part_number, r.quantity)).collect();
        rows.sort();
        rows
    }

    /// The height of the drawing's front view, in model millimetres.
    fn drawn_height(&mut self) -> f64 {
        let drawing = &self.state.drawing.session.as_ref().unwrap().doc.drawing;
        let sheet = &drawing.sheets[0];
        let front = &sheet.views[1];
        let [_, y0, _, y1] = front.geometry.bbox;
        ((y1 - y0) / sheet.scale.factor() * 1000.0).round() / 1000.0
    }

    fn semantic(&self) -> String {
        format!("{}", self.state.assembly.session.as_ref().unwrap().doc.assembly().semantic_hash())
    }
}

/// The height of the STL mesh a URDF export wrote for the link of component `label`.
fn urdf_heights(folder: &Path) -> Vec<f64> {
    let mut heights = Vec::new();
    for entry in walk(folder) {
        if entry.extension().is_some_and(|e| e == "stl") {
            let bytes = std::fs::read(&entry).unwrap();
            let (mut low, mut high) = (f32::MAX, f32::MIN);
            for triangle in bytes[84..].as_chunks::<50>().0 {
                for v in 0..3 {
                    let z = f32::from_le_bytes(triangle[12 + v * 12 + 8..12 + v * 12 + 12].try_into().unwrap());
                    (low, high) = (low.min(z), high.max(z));
                }
            }
            heights.push((f64::from(high - low) * 1000.0).round() / 1000.0);
        }
    }
    heights.sort_by(f64::total_cmp);
    heights
}

fn walk(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { out.extend(walk(&path)) } else { out.push(path) }
    }
    out
}

#[test]
fn every_assembly_tool_uses_the_selected_configurations() {
    let mut s = Session::new("everywhere");
    let [plate_file, block_file, pin_file] = s.parts();

    // Insert.
    s.call("assembly_show_part", json!({}));
    s.call("open", json!({ "path": plate_file }));
    s.call("make_assembly", json!({}));
    let plate = s.summary()["components"][0]["path"].as_str().unwrap().parse::<u64>().unwrap();
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    let a = s.insert(&block_file, [-16.0, -10.0, 5.0]);
    let b = s.insert(&block_file, [16.0, -10.0, 5.0]);
    let pin = s.insert(&pin_file, [-16.0, -10.0, 5.0]);
    let probe = s.insert(&pin_file, [16.0, -10.0, 20.0]);

    // Mates.
    s.call("assembly_mate_origin", json!({ "name": "O", "component": plate, "align_axes": true }));
    let cap = |c: u64, feature: &str, g: &str| json!({ "component": c, "feature": feature, "generator": g });
    let side =
        |c: u64, n: [i32; 3]| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side", "normal": n });
    let coincident = |s: &mut Session, name: &str, x: Value, y: Value, alignment: &str| {
        s.call("assembly_mate_coincident", json!({ "name": name, "a": x, "b": y, "alignment": alignment }));
    };
    let top = cap(plate, "Boss-Extrude1", "end_cap");
    for (name, c) in [("A", a), ("B", b)] {
        coincident(&mut s, &format!("{name}z"), top.clone(), cap(c, "Boss-Extrude1", "start_cap"), "opposed");
        coincident(&mut s, &format!("{name}y"), side(plate, [0, -1, 0]), side(c, [0, -1, 0]), "aligned");
    }
    s.call("assembly_set_value", json!({ "name": "gapB", "expression": "4 mm" }));
    let ax = json!({ "name": "Ax", "a": side(a, [-1, 0, 0]), "b": side(plate, [-1, 0, 0]),
                     "distance": "4 mm", "alignment": "aligned" });
    s.call("assembly_mate_distance", ax);
    let bx = json!({ "name": "Bx", "a": side(b, [1, 0, 0]), "b": side(plate, [1, 0, 0]),
                     "distance": "4 mm", "alignment": "aligned" });
    s.call("assembly_mate_distance", bx);
    s.call("assembly_drive_mate", json!({ "mate": "Bx", "parameter": "distance", "expression": "gapB" }));
    let ceiling = cap(a, "Cut-Extrude1", "end_cap");
    coincident(&mut s, "Pz", ceiling, cap(pin, "Boss-Extrude1", "end_cap"), "opposed");
    assert_eq!(s.at(a), [-16.0, -10.0, 5.0]);
    assert_eq!(s.at(pin), [-16.0, -10.0, 5.0]);
    let start = [s.at(a), s.at(b), s.at(pin), s.at(probe)];

    // The two assembly configurations. Open: B Tall, both blocks moved, the mated pin gone.
    s.call("assembly_add_configuration", json!({ "name": "Open" }));
    s.call("assembly_activate_configuration", json!({ "name": "Open" }));
    s.call("assembly_component_configuration", json!({ "component": b, "configuration": "Tall" }));
    s.call("assembly_edit_mate", json!({ "mate": "Ax", "distance": "6 mm" }));
    s.call("assembly_set_value", json!({ "name": "gapB", "expression": "10 mm" }));
    s.state.assembly.session.as_mut().unwrap().doc.set_suppressed(&[pin.to_string().parse().unwrap()], true).unwrap();
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    let open = s.semantic();

    // Default: drawing, bill, mass, clash, exports.
    let undo = s.summary()["undo"].clone();
    s.call("assembly_activate_configuration", json!({ "name": "Default" }));
    assert_ne!(s.summary()["undo"], undo);
    assert_eq!([s.at(a), s.at(b), s.at(pin), s.at(probe)], start, "Default's positions");
    assert_eq!((s.height(a), s.height(b)), (10.0, 10.0));
    assert_eq!(s.mass(), 0.115856);
    assert_eq!(s.bill(), ["BLK-10 x 2", "PIN x 2", "PLT x 1"]);
    assert_eq!(s.clashes(), Vec::<String>::new());

    // One undo step each way.
    s.call("undo", json!({}));
    assert_eq!(s.semantic(), open, "one undo brings Open back");
    s.call("redo", json!({}));
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    s.call("assembly_make_drawing", json!({}));
    s.call("drawing_save", json!({ "path": s.path("rig.dwdrw") }));
    assert_eq!(s.drawn_bill(), ["BLK-10 x 2", "PIN x 2", "PLT x 1"]);
    let default_height = s.drawn_height();
    assert_eq!(default_height, 22.0, "the plate to the top of the pin above B");

    // Open: everything follows.
    s.call("show_assembly", json!({}));
    s.call("assembly_activate_configuration", json!({ "name": "Open" }));
    assert_eq!(s.at(a), [-14.0, -10.0, 5.0]);
    assert_eq!(s.at(b), [10.0, -10.0, 5.0]);
    assert_eq!((s.height(a), s.height(b)), (10.0, 30.0));
    assert_eq!(s.mass(), 0.135928);
    assert_eq!(s.bill(), ["BLK-10 x 1", "BLK-30 x 1", "PIN x 1", "PLT x 1"]);
    assert_eq!(s.clashes(), [format!("{b}-{probe}")], "only the Tall block reaches the pin above it");
    s.call("assembly_check_clearance", json!({ "clearance": "0.5 mm" }));

    // The suppressed pin's mate holds nothing: its block can lose the pocket unhindered.
    let tall = json!({ "component": a, "configuration": "Tall" });
    assert_eq!(s.call("assembly_component_configuration", tall)["broken_mates"], json!([]));
    s.call("assembly_component_configuration", json!({ "component": a, "configuration": "Default" }));

    // Drawing, rebuilt.
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    s.call("drawing_rebuild", json!({}));
    assert_eq!(s.drawn_bill(), ["BLK-10 x 1", "BLK-30 x 1", "PIN x 1", "PLT x 1"]);
    assert_eq!(s.drawn_height(), 35.0, "the plate to the top of the Tall block");

    // STEP and robot export.
    s.call("show_assembly", json!({}));
    let step = s.path("rig.step");
    s.call("assembly_export_step", json!({ "path": step }));
    let text = std::fs::read_to_string(&step).unwrap();
    for number in ["BLK-10", "BLK-30", "PIN", "PLT"] {
        assert!(text.contains(&format!("PRODUCT('{number}'")), "STEP has no product {number}");
    }
    assert_eq!(text.matches("NEXT_ASSEMBLY_USAGE_OCCURRENCE(").count(), 4, "the suppressed pin is left out");
    s.call("assembly_export_urdf", json!({ "path": s.path("robot/rig.urdf") }));
    assert_eq!(urdf_heights(&s.dir.join("robot")), [2.0, 5.0, 10.0, 30.0]);

    // Exploded view: Open's own, moving what Open shows.
    s.call("assembly_auto_explode", json!({ "distance": 20 }));
    let steps = s.summary()["configured"]["explode"].to_string();
    assert!(!steps.contains(&format!("\"{pin}\"")), "{steps}");
    s.call("assembly_explode", json!({ "exploded": false }));

    // Pack and Go: the copy holds both configurations and switches on its own.
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    s.call("assembly_pack_and_go", json!({ "folder": s.path("packed") }));
    s.call("open", json!({ "path": s.path("packed/rig.dwasm") }));
    assert_eq!(s.mass(), 0.135928);
    s.call("assembly_activate_configuration", json!({ "name": "Default" }));
    assert_eq!((s.mass(), s.height(b)), (0.115856, 10.0));

    // A part configuration that loses a mated face names the mate and keeps the rest.
    let changed = s.call("assembly_component_configuration", json!({ "component": a, "configuration": "Tall" }));
    assert_eq!(changed["broken_mates"], json!(["Pz"]), "{changed}");
    assert_eq!(s.summary()["unresolved_mates"], json!(["Pz"]));
    assert_eq!(s.height(a), 30.0);
    s.call("assembly_component_configuration", json!({ "component": a, "configuration": "Default" }));
    assert_eq!(s.summary()["unresolved_mates"], json!([]));

    // Replace keeps the configuration by name; mirror and pattern take it along.
    s.call("assembly_activate_configuration", json!({ "name": "Open" }));
    let copy = s.path("packed/other.dwprt");
    std::fs::copy(s.path("packed/block.dwprt"), &copy).unwrap();
    s.call("assembly_parts", json!({ "action": "replace", "paths": [b.to_string()], "with": copy }));
    assert_eq!(s.height(b), 30.0, "B stays Tall");
    s.call("assembly_activate_configuration", json!({ "name": "Default" }));
    assert_eq!(s.height(b), 10.0);
    s.call("assembly_activate_configuration", json!({ "name": "Open" }));
    assert_eq!(s.height(b), 30.0);
    let mirrored = s.call("assembly_parts", json!({ "action": "mirror", "paths": [b.to_string()], "plane": "front" }));
    let copy = mirrored["added"][0].as_u64().unwrap();
    assert_eq!(s.height(copy), 30.0);
    let pattern = json!({ "action": "pattern", "paths": [b.to_string()], "kind": "linear",
                          "direction": [0, 0, 1], "spacing": 40, "count": 2 });
    s.call("assembly_parts", pattern);
    assert_eq!(s.bill(), ["BLK-10 x 1", "BLK-30 x 3", "PIN x 1", "PLT x 1"]);

    // The assistant's own tool chooses and switches configurations.
    s.call(
        "assembly_parts",
        json!({ "action": "component_configuration", "paths": [a.to_string()],
                                     "configuration": "Tall" }),
    );
    assert_eq!(s.height(a), 30.0);
    s.call("assembly_parts", json!({ "action": "add_configuration", "configuration": "Third" }));
    s.call("assembly_parts", json!({ "action": "activate_configuration", "configuration": "Default" }));
    assert_eq!(s.height(a), 10.0);
    s.call("assembly_parts", json!({ "action": "activate_configuration", "configuration": "Open" }));
    assert_eq!(s.height(a), 30.0);
    let summary = s.summary();
    let row = summary["components"].as_array().unwrap().iter().find(|c| c["path"] == a.to_string().as_str()).cloned();
    assert_eq!(row.unwrap()["configuration"], "Tall");
    let _ = std::fs::remove_dir_all(&s.dir);
}

/// A sub-assembly's configuration was left with the block 77 mm up, and the mate that puts it on
/// the plate came later. An assembly placing it so has the block on the plate everywhere.
#[test]
fn a_drawing_and_an_export_have_a_sub_assembly_as_its_mates_put_it_now() {
    let mut s = Session::new("placed");
    let [plate_file, block_file, _] = s.parts();
    s.call("assembly_show_part", json!({}));
    s.call("open", json!({ "path": plate_file }));
    s.call("make_assembly", json!({}));
    let plate = s.summary()["components"][0]["path"].as_str().unwrap().parse::<u64>().unwrap();
    let sub = s.path("sub.dwasm");
    s.call("assembly_save", json!({ "path": sub }));
    let a = s.insert(&block_file, [0.0, 0.0, 77.0]);
    s.call("assembly_add_configuration", json!({ "name": "Open" }));
    let cap = |c: u64, g: &str| json!({ "component": c, "feature": "Boss-Extrude1", "generator": g });
    let on = json!({ "name": "On", "a": cap(plate, "end_cap"), "b": cap(a, "start_cap"), "alignment": "opposed" });
    s.call("assembly_mate_coincident", on);
    s.call("assembly_save", json!({ "path": sub }));

    s.call("assembly_show_part", json!({}));
    s.call("make_assembly", json!({}));
    s.call("assembly_save", json!({ "path": s.path("top.dwasm") }));
    let placed = s.insert(&sub, [100.0, 0.0, 0.0]);
    s.call("assembly_component_configuration", json!({ "component": placed, "configuration": "Open" }));
    s.call("assembly_save", json!({ "path": s.path("top.dwasm") }));
    assert_eq!(s.height(placed), 15.0, "the plate and the block on it");
    s.call("assembly_make_drawing", json!({}));
    assert_eq!(s.drawn_height(), 15.0);
    s.call("show_assembly", json!({}));
    let step = s.path("top.step");
    s.call("assembly_export_step", json!({ "path": step }));
    let text = std::fs::read_to_string(&step).unwrap();
    assert!(text.contains("NEXT_ASSEMBLY_USAGE_OCCURRENCE(") && !text.contains("77."), "{text}");
    assert!(notice(&s.state, Shown::Assembly).is_none() && notice(&s.state, Shown::Drawing).is_none());

    // Placed anew while the block is missing: the window, the drawing and the tools say so.
    let block_bytes = std::fs::read(&block_file).unwrap();
    std::fs::remove_file(&block_file).unwrap();
    // Started again: a session keeps the parts it has read.
    s.state = AppState::new(board_bracket());
    s.call("open", json!({ "path": plate_file }));
    s.call("make_assembly", json!({}));
    s.call("assembly_save", json!({ "path": s.path("doubt.dwasm") }));
    let placed = s.insert(&sub, [100.0, 0.0, 0.0]);
    s.call("assembly_component_configuration", json!({ "component": placed, "configuration": "Open" }));
    let said = notice(&s.state, Shown::Assembly).expect("the assembly says it may be out of date");
    assert!(said.head.ends_with("may be out of date") && said.detail.contains("block cannot be read"), "{said:?}");
    std::fs::write(&block_file, block_bytes).unwrap();
    s.state.assembly.session.as_mut().unwrap().doc.rebuild();
    assert!(notice(&s.state, Shown::Assembly).is_none_or(|said| !said.head.contains("out of date")));
    assert_eq!(s.height(placed), 15.0);
    let _ = std::fs::remove_dir_all(&s.dir);
}
