//! The assembly's mass properties and bill of materials, on one rig that places a
//! sub-assembly twice, against numbers worked out by hand.

use serde_json::{Value, json};
use soliddraft_app::app::Tab;
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, apply};
use soliddraft_app::command_tools::board_bracket;
use soliddraft_app::document::Command;
use soliddraft_app::state::AppState;
use soliddraft_assembly::{AssemblyDocument, BomView, KernelSource, OccurrencePath};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_kernel_api::MassEstimate;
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

impl Session {
    fn new(tag: &str) -> Session {
        let dir = std::env::temp_dir().join(format!("soliddraft-assembly-reports-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Session { state: AppState::new(board_bracket()), dir }
    }

    /// A peg, a post of two pegs 20 apart and a plate, as files; the plate is left open.
    fn parts(&mut self) -> [String; 3] {
        let peg = self.block("peg.dwprt", [10.0, 10.0, 20.0], 2000.0, None);
        self.call("make_assembly", json!({}));
        self.insert(&peg, [20.0, 0.0, 0.0], false);
        let post = self.path("post.dwasm");
        self.call("assembly_save", json!({ "path": post }));
        [peg, post, self.block("base.dwprt", [100.0, 50.0, 10.0], 8000.0, None)]
    }

    /// `rig.dwasm`: the assembly made of the first file, with the others inserted. Returns
    /// each one's path in it.
    fn rig(&mut self, files: &[&str]) -> Vec<String> {
        self.call("assembly_show_part", json!({}));
        self.call("open", json!({ "path": files[0] }));
        self.call("make_assembly", json!({}));
        let first = self.state.assembly.session.as_ref().unwrap().doc.placed_occurrences()[0].path.to_string();
        let mut placed = vec![first];
        for (i, file) in files.iter().enumerate().skip(1) {
            placed.push(self.insert(file, [60.0 * i as f64, 0.0, 0.0], false));
        }
        self.call("assembly_save", json!({ "path": self.path("rig.dwasm") }));
        placed
    }

    /// Suppresses one peg in the post at `post`.
    fn suppress_a_peg(&mut self, post: &str) {
        let doc = &mut self.state.assembly.session.as_mut().unwrap().doc;
        let under = format!("{post}/");
        let peg = doc.placed_occurrences().into_iter().find(|o| o.path.to_string().starts_with(&under)).unwrap().path;
        doc.set_suppressed(&[peg], true).unwrap();
    }
}

#[test]
fn delete_takes_the_component_that_was_selected_last() {
    let mut s = Session::new("delete-selected");
    let [peg, _, plate] = s.parts();
    let plate_at: OccurrencePath = s.rig(&[&plate])[0].parse().unwrap();
    let mut dock = egui_dock::DockState::new(vec![Tab::Assembly]);
    let remaining = |s: &mut Session| {
        let doc = &s.state.assembly.session.as_ref().unwrap().doc;
        doc.placed_occurrences().iter().map(|o| o.path.clone()).collect::<Vec<_>>()
    };

    // A click on the plate, then an inserted peg is what is selected.
    apply(&mut s.state, &mut dock, AssemblyAction::Select(Some(plate_at.clone())));
    s.insert(&peg, [40.0, 0.0, 0.0], false);
    apply(&mut s.state, &mut dock, AssemblyAction::Delete(None));
    assert_eq!(remaining(&mut s), std::slice::from_ref(&plate_at));

    // Ctrl-click the plate and the peg, then the peg again: only the plate is selected.
    let peg_at: OccurrencePath = s.insert(&peg, [40.0, 0.0, 0.0], false).parse().unwrap();
    apply(&mut s.state, &mut dock, AssemblyAction::Select(None));
    for path in [&plate_at, &peg_at, &peg_at] {
        apply(&mut s.state, &mut dock, AssemblyAction::Choose(path.clone()));
    }
    apply(&mut s.state, &mut dock, AssemblyAction::Delete(None));
    assert_eq!(remaining(&mut s), [peg_at]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn a_subassembly_row_keeps_its_number_when_the_row_beside_it_is_deleted() {
    let mut s = Session::new("variant");
    let [_, post, plate] = s.parts();
    let placed = s.rig(&[&plate, &post, &post]);
    s.suppress_a_peg(&placed[2]);
    let rows =
        ["1,base,base,base.dwprt,1", "2,post,post,post.dwasm,1", "3,post,post,post.dwasm,1", "3.1,peg,peg,peg.dwprt,1"];
    assert_eq!(s.csv("top"), rows[..3]);
    s.call("assembly_delete_component", json!({ "paths": [placed[1]] }));
    assert_eq!(s.csv("all"), [rows[0], rows[2], rows[3]]);
    s.call("undo", json!({}));
    assert_eq!(s.csv("top"), rows[..3]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn suppressing_a_part_in_one_copy_of_a_subassembly_moves_no_other_number() {
    let mut s = Session::new("suppress-copy");
    let [peg, post, plate] = s.parts();
    let placed = s.rig(&[&plate, &post, &post, &peg]);
    let (base, one, loose) = ("1,base,base,base.dwprt,1", "2,post,post,post.dwasm,1", "3,peg,peg,peg.dwprt,1");
    assert_eq!(s.csv("top"), [base, "2,post,post,post.dwasm,2", loose]);
    s.suppress_a_peg(&placed[2]);
    assert_eq!(s.csv("top"), [base, one, loose, "4,post,post,post.dwasm,1"]);
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn a_surface_body_leaves_the_solids_of_its_part_counted() {
    let mut s = Session::new("surface");
    let surface = include_str!("data/surface-square.step");
    let block = include_str!("../../../ci/fixtures/import/block-seam-4um.step");
    let second = surface.split("DATA;\n").nth(1).unwrap().split("ENDSEC;").next().unwrap().replace('#', "#900");
    let both = block.replace("ENDSEC;\nEND-ISO-10303-21;", &format!("{second}ENDSEC;\nEND-ISO-10303-21;"));
    let mut files = Vec::new();
    for (name, source) in [("both", both.as_str()), ("sheet", surface)] {
        s.call("assembly_show_part", json!({}));
        s.call("new_part", json!({}));
        let bytes = source.as_bytes().to_vec();
        let preview = soliddraft_app::import::Preview::from_bytes(&s.state.doc, "both.step", bytes).unwrap();
        soliddraft_app::import::commit(&mut s.state.doc, &preview, &Default::default()).unwrap();
        let mut material = Material::new("test", "Test");
        material.density_kg_m3 = Some(1000.0);
        s.state.doc.set_material(Some(material), None).unwrap();
        files.push(s.path(&format!("{name}.dwprt")));
        s.call("save", json!({ "path": files.last().unwrap() }));
    }
    let placed = s.rig(&[&files[0], &files[1]]);
    let report = s.call("assembly_mass_properties", json!({}))["mass_properties"].clone();
    assert_eq!(report["parts"], 1, "{report}");
    assert!(report["volume_mm3"].as_f64().unwrap() > 0.0, "{report}");
    assert_eq!(report["left_out"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(report["left_out"][0]["why"], "it has no solid body", "{report}");
    // A drawing shows the block; the surface beside it has no hidden lines and is left out.
    s.call("assembly_delete_component", json!({ "paths": [placed[1]] }));
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    let drawn = s.call("assembly_make_drawing", json!({ "views": ["top"] }));
    assert_eq!(drawn["drawing"]["sheets"][0]["tables"][0]["bom"].as_array().unwrap().len(), 1, "{drawn}");
    let _ = std::fs::remove_dir_all(&s.dir);
}

#[test]
fn a_subassembly_that_cannot_be_read_is_named_in_the_mass_report_and_the_bill() {
    let mut s = Session::new("unread");
    let [_, post, plate] = s.parts();
    s.rig(&[&plate, &post]);
    // The rig without its stored copy of the post, and no post file: nothing to read.
    let sub = AssemblyDocument::open(std::path::Path::new(&post), Default::default()).unwrap().id().to_string();
    let mut from = zip::ZipArchive::new(std::fs::File::open(s.path("rig.dwasm")).unwrap()).unwrap();
    let mut stripped = zip::ZipWriter::new(std::fs::File::create(s.path("stripped.dwasm")).unwrap());
    for i in 0..from.len() {
        let entry = from.by_index_raw(i).unwrap();
        if !entry.name().unwrap().contains(&sub) {
            stripped.raw_copy_file(entry).unwrap();
        }
    }
    stripped.finish().unwrap();
    std::fs::remove_file(&post).unwrap();

    let mut doc = AssemblyDocument::open(std::path::Path::new(&s.path("stripped.dwasm")), Default::default()).unwrap();
    let source = KernelSource::new(soliddraft_app::startup::kernel());
    let report = doc.mass_report(&source, &|k, b| k.mass_properties(b).map_err(|e| e.to_string()));
    let left_out: Vec<&str> = report.left_out.iter().map(|n| n.name.as_str()).collect();
    assert_eq!((report.parts, left_out.len()), (1, 1), "{report:?}");
    assert!(left_out[0].starts_with("post"), "{report:?}");
    for view in BomView::ALL {
        let notes = doc.bom(view).notes;
        assert!(notes.len() == 1 && notes[0].starts_with("post"), "{view:?}: {notes:?}");
    }
    let _ = std::fs::remove_dir_all(&s.dir);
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
    assert!(report.get("estimate").is_none() && mass.get("estimate").is_none(), "{report}");

    // With the plate an estimate within 2%, so are the totals, by its share of each.
    let doc = &mut s.state.assembly.session.as_mut().unwrap().doc;
    let source = KernelSource::new(soliddraft_app::startup::kernel());
    let estimated = doc.mass_report(&source, &|kernel, body| {
        let mut found = kernel.mass_properties(body).map_err(|e| e.to_string())?;
        if found.volume > 10_000.0 {
            found.volume = found.volume.marked(MassEstimate { volume_error: Some(0.02) });
        }
        Ok(found)
    });
    assert_eq!(estimated.approximate.len(), 1, "{estimated:?}");
    let off = |estimate: Option<MassEstimate>| estimate.and_then(|e| e.volume_error).unwrap();
    assert!((off(estimated.volume_mm3.estimate()) - 0.02 * 50.0 / 60.0).abs() < 1e-9, "{estimated:?}");
    assert!((off(estimated.mass.unwrap().kg.estimate()) - 0.02 * 0.4 / 0.42).abs() < 1e-9, "{estimated:?}");
    assert_eq!(estimated.volume_mm3.estimate().unwrap().words(), "estimate, within about 2%");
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
