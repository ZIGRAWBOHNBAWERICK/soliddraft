//! The assembly's mass properties and bill of materials, on one rig that places a
//! sub-assembly twice, against numbers worked out by hand.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::command_tools::board_bracket;
use soliddraft_app::document::Command;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_materials::Material;
use soliddraft_model::configs::Edit;
use std::path::PathBuf;

struct Session {
    state: AppState,
    dir: PathBuf,
}

impl Session {
    fn call(&mut self, name: &str, input: Value) -> Value {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, input.clone(), &caller);
        assert!(!out.is_error, "{name} {input}: {}", out.content);
        serde_json::from_str(&out.content).unwrap()
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// A saved part, left open: a `w` x `d` x `h` block on the top plane, centred on the
    /// origin, of a material of `density` kg/m³.
    fn block(&mut self, name: &str, [w, d, h]: [f64; 3], density: f64, number: Option<&str>) -> String {
        self.call("assembly_show_part", json!({}));
        self.call("new_part", json!({}));
        let rectangle = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": w, "height": d });
        self.call("sketch", json!({ "plane": "top", "shapes": [rectangle] }));
        self.call("extrude", json!({ "sketch": "Sketch1", "depth": h, "flip": false }));
        let mut material = Material::new("test", "Test");
        material.density_kg_m3 = Some(density);
        self.state.doc.set_material(Some(material), None).unwrap();
        if let Some(text) = number {
            let edit =
                Edit::Property { configuration: "Default".into(), name: "Part number".into(), text: text.into() };
            self.state.doc.apply(Command::EditParameters(edit)).unwrap();
        }
        let path = self.path(name);
        self.call("save", json!({ "path": path }));
        path
    }

    fn insert(&mut self, file: &str, translation: [f64; 3], turned: bool) -> String {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let rotation = if turned { [0.0, 0.0, half, half] } else { [0.0, 0.0, 0.0, 1.0] };
        let placement = json!({ "translation": translation, "rotation": rotation });
        let placed = self.call("insert_component", json!({ "paths": [file], "placement": placement }));
        placed["inserted"].as_str().unwrap().to_owned()
    }

    /// The exported CSV of the bill in `view`, its rows without the heading.
    fn csv(&mut self, view: &str) -> Vec<String> {
        let path = self.path(&format!("{view}.csv"));
        self.call("assembly_export_bom", json!({ "path": path, "view": view }));
        let text = std::fs::read_to_string(path).unwrap();
        let mut lines = text.lines().map(str::to_owned);
        assert_eq!(lines.next().as_deref(), Some("Item,Part number,Part,File,Qty"));
        lines.collect()
    }
}

fn close(found: &Value, expected: f64) {
    let found = found.as_f64().unwrap_or_else(|| panic!("{found} is not a number"));
    assert!((found - expected).abs() < 1e-9 * expected.abs().max(1.0), "{found} is not {expected}");
}

/// The imported STL names its one mesh `plate`.
const MESH: &str = "1,plate,plate,plate.dwmsh,1";

#[test]
fn a_rig_with_a_subassembly_used_twice_reports_hand_checked_mass_and_bill() {
    let dir = std::env::temp_dir().join(format!("soliddraft-assembly-reports-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), dir };

    // A post is two pegs 20 apart. A peg is 2,000 mm³ and 4 g, the plate 50,000 mm³ and 400 g.
    let peg = s.block("peg.dwprt", [10.0, 10.0, 20.0], 2000.0, None);
    s.call("make_assembly", json!({}));
    s.insert(&peg, [20.0, 0.0, 0.0], false);
    let post = s.path("post.dwasm");
    s.call("assembly_save", json!({ "path": post }));
    let plate = s.block("base.dwprt", [100.0, 50.0, 10.0], 8000.0, Some("BA-100"));

    // The rig: a mesh reference, the plate, the post twice (one a quarter turned), one
    // more peg that is hidden and one that is suppressed.
    let stl = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/fixtures/scene-import/sand3d-bracket/bracket.stl");
    s.call("import_scene", json!({ "path": stl, "out": s.path("rig.dwasm") }));
    let plate_at = s.insert(&plate, [0.0, 0.0, 0.0], false);
    s.insert(&post, [-10.0, 0.0, 10.0], false);
    s.insert(&post, [40.0, -10.0, 10.0], true);
    let hidden = s.insert(&peg, [-40.0, 0.0, 10.0], false);
    let suppressed = s.insert(&peg, [0.0, 20.0, 10.0], false);
    let doc = &mut s.state.assembly.session.as_mut().unwrap().doc;
    let mesh = doc.placed_occurrences()[0].path.clone();
    doc.set_hidden(&[hidden.parse().unwrap(), mesh], true).unwrap();
    doc.set_suppressed(&[suppressed.parse().unwrap()], true).unwrap();
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));

    // Mass, in the rig's axes: the plate at (0, 0, 5) and five pegs at (±10, 0, 20),
    // (40, ±10, 20) and (-40, 0, 20). The centre is (8/21, 0, 40/7).
    let report = s.call("assembly_mass_properties", json!({}))["mass_properties"].clone();
    assert_eq!(report["parts"], 6, "{report}");
    close(&report["volume_mm3"], 60_000.0);
    let mass = &report["mass"];
    close(&mass["mass_kg"], 0.42);
    for (axis, at) in [8.0 / 21.0, 0.0, 40.0 / 7.0].into_iter().enumerate() {
        close(&mass["centre_mm"][axis], at);
    }
    // About the origin, the boxes and the parallel axes give xx 106.3, yy 375.5,
    // zz 437.8 and xz -3.2 kg·mm²; moved to the centre of mass:
    let (mx2, mz2, mxz) = (0.42 * 64.0 / 441.0, 0.42 * 1600.0 / 49.0, 0.42 * 320.0 / 147.0);
    let inertia = [[106.3 - mz2, 0.0, -3.2 + mxz], [0.0, 375.5 - mz2 - mx2, 0.0], [-3.2 + mxz, 0.0, 437.8 - mx2]];
    for (row, expected) in inertia.iter().enumerate() {
        for (column, value) in expected.iter().enumerate() {
            close(&mass["inertia_kg_mm2"][row][column], *value);
        }
    }
    assert_eq!(report["left_out"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(report["left_out"][0]["name"].as_str().map(|n| n.starts_with("plate")), Some(true), "{report}");

    // The bill: hidden parts count, suppressed ones do not, and the post's two pegs count
    // twice.
    let parts = [MESH, "2,BA-100,base,base.dwprt,1", "3,peg,peg,peg.dwprt,5"];
    let top = [MESH, "2,BA-100,base,base.dwprt,1", "3,post,post,post.dwasm,2", "4,peg,peg,peg.dwprt,1"];
    let all = [top[0], top[1], top[2], "3.1,peg,peg,peg.dwprt,2", top[3]];
    assert_eq!(s.csv("parts"), parts);
    assert_eq!(s.csv("top"), top);
    assert_eq!(s.csv("all"), all);

    // The drawing's table holds the same rows as the CSV.
    let drawn = s.call("assembly_make_drawing", json!({ "bom": "all" }));
    let table: Vec<String> = drawn["drawing"]["sheets"][0]["tables"][0]["bom"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let number = r["number"].as_str().map_or_else(|| r["item"].to_string(), str::to_owned);
            let text = |key: &str| r[key].as_str().unwrap().to_owned();
            format!("{number},{},{},{},{}", text("part_number"), text("name"), text("file"), r["quantity"])
        })
        .collect();
    assert_eq!(table, all);
    s.call("show_assembly", json!({}));

    // Deleting the plate leaves a gap, saved with the file; undo gives its number back.
    s.call("assembly_delete_component", json!({ "paths": [plate_at] }));
    assert_eq!(s.csv("parts"), [MESH, parts[2]]);
    assert_eq!(s.csv("all"), [all[0], all[2], all[3], all[4]]);
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    s.call("open", json!({ "path": s.path("rig.dwasm") }));
    assert_eq!(s.csv("parts"), [MESH, parts[2]], "the numbers are saved");
    s.insert(&plate, [0.0, 0.0, 0.0], false);
    assert_eq!(s.csv("parts"), parts, "the same part takes its old number");
    s.call("undo", json!({}));
    s.call("assembly_delete_component", json!({ "paths": [suppressed] }));
    assert_eq!(s.csv("top"), [MESH, top[2], top[3]]);

    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn undo_after_a_delete_gives_the_rows_their_numbers_back() {
    let dir = std::env::temp_dir().join(format!("soliddraft-assembly-reports-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), dir };
    let a = s.block("a.dwprt", [10.0, 10.0, 10.0], 1000.0, None);
    let b = s.block("b.dwprt", [10.0, 10.0, 10.0], 1000.0, None);
    s.call("assembly_show_part", json!({}));
    s.call("open", json!({ "path": a }));
    s.call("make_assembly", json!({}));
    s.insert(&b, [20.0, 0.0, 0.0], false);
    s.insert(&a, [40.0, 0.0, 0.0], false);
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    let before = s.csv("parts");
    assert_eq!(before, ["1,a,a,a.dwprt,2", "2,b,b,b.dwprt,1"]);
    let first = s.state.assembly.session.as_ref().unwrap().doc.placed_occurrences()[0].path.to_string();
    // Without its first placement `a` comes after `b` in the tree, and keeps item 1.
    s.call("assembly_delete_component", json!({ "paths": [first] }));
    assert_eq!(s.csv("parts"), ["1,a,a,a.dwprt,1", "2,b,b,b.dwprt,1"]);
    s.call("undo", json!({}));
    assert_eq!(s.csv("parts"), before);
    assert!(s.state.assembly.session.as_ref().unwrap().doc.assembly().item_numbers.is_empty());
    let _ = std::fs::remove_dir_all(&s.dir);
}
