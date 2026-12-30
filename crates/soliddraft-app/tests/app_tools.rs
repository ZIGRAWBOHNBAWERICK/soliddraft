//! Every command with a tool runs without a window, as the MCP server and `soliddraft
//! run` run it, and does to the undo stacks what its registry row says (`Undo`). One
//! session on the sample bracket calls each tool in turn, the drawing ones on a drawing
//! the session makes, saves and opens again. A command waiting for Catallax may refuse,
//! but then it changes nothing.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::command_tools::{Surface, board_bracket, tool_specs};
use soliddraft_app::commands::{self, Undo};
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::DocumentId;
use std::collections::BTreeSet;
use std::path::PathBuf;

#[path = "support/configuration_tools.rs"]
mod configuration_tools;

/// The undo depths of the open documents, with identities for replacement.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Depths {
    part: usize,
    drawing: Option<usize>,
    assembly: Option<(DocumentId, usize)>,
    part_id: DocumentId,
}

fn depths(st: &AppState) -> Depths {
    Depths {
        part: st.doc.undo_depth(),
        drawing: st.drawing.session.as_ref().map(|s| s.doc.undo_depth()),
        assembly: st.assembly.session.as_ref().map(|s| (s.doc.id(), s.doc.undo_depth())),
        part_id: st.doc.model().id(),
    }
}

/// Whether the change in depths is what `undo` says a command does.
fn undoes_as_said(undo: Undo, before: Depths, after: Depths) -> bool {
    let drawing = |d: Depths| d.drawing.unwrap_or(0);
    let assembly = |d: Depths| d.assembly.map(|(_, depth)| depth).unwrap_or(0);
    let same_assembly = before.assembly.map(|(id, _)| id) == after.assembly.map(|(id, _)| id);
    let part_moved = after.part as isize - before.part as isize;
    let drawing_moved = drawing(after) as isize - drawing(before) as isize;
    let assembly_moved = assembly(after) as isize - if same_assembly { assembly(before) as isize } else { 0 };
    let same_drawing = before.drawing.is_some() == after.drawing.is_some();
    match undo {
        Undo::None => before == after,
        Undo::Step => {
            same_drawing && matches!((part_moved, drawing_moved, assembly_moved), (1, 0, 0) | (0, 1, 0) | (0, 0, 1))
        }
        Undo::Steps => same_assembly && same_drawing && part_moved == 0 && assembly_moved == 0 && drawing_moved >= 1,
        Undo::Moves => {
            same_assembly && same_drawing && (part_moved.abs() + drawing_moved.abs() + assembly_moved.abs()) == 1
        }
        // A raw journal command: its own op says.
        Undo::Carried => true,
        // Opening a document replaces its history; the other documents stay put.
        Undo::Replaces => {
            let same_part = before.part == after.part && before.part_id == after.part_id;
            (before.assembly == after.assembly
                && ((after.part == 0 && before.part_id != after.part_id && before.drawing == after.drawing)
                    || (after.drawing == Some(0) && before.drawing != Some(0) && same_part)
                    || (after.drawing.is_none() && before.drawing.is_some() && same_part)))
                || (same_part
                    && before.drawing == after.drawing
                    && after.assembly.is_some_and(|(_, depth)| depth == 0)
                    && before.assembly != after.assembly)
        }
    }
}

struct Session {
    state: AppState,
    ran: BTreeSet<String>,
    dir: PathBuf,
}

impl Session {
    /// Calls a tool and checks it ran, and changed the undo stacks as its row says.
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let row = commands::get(name).unwrap_or_else(|| panic!("{name} is not a registry command"));
        let before = depths(&self.state);
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, arguments.clone(), &caller);
        let after = depths(&self.state);
        self.ran.insert(name.to_owned());
        assert!(!out.is_error, "{name} {arguments}: {}", out.content);
        assert!(
            // This one goes to another document, whose own steps are then counted.
            name == "show_document" || undoes_as_said(row.undo, before, after),
            "{name}: its row says {:?}, and the undo depths went from {before:?} to {after:?}",
            row.undo
        );
        serde_json::from_str(&out.content).unwrap()
    }

    fn path(&self, name: &str) -> Value {
        json!(self.dir.join(name))
    }

    fn drawing(&mut self) -> Value {
        self.call("model_summary", json!({}))["drawing"].clone()
    }
}

#[test]
fn assembly_drawing_bom_shares_only_the_part_filename() {
    let dir = std::env::temp_dir().join(format!("soliddraft-drawing-bom-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("private")).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };
    let part = dir.join("private/bracket.dwprt");
    s.call("save", json!({ "path": part }));
    let id = soliddraft_document::identify_file(&part).unwrap();
    let root = dir.join("rig.dwasm");
    soliddraft_assembly::AssemblyDocument::new("Rig").save(Some(&root)).unwrap();
    let mut rig = soliddraft_assembly::AssemblyDocument::open(&root, Default::default()).unwrap();
    let reference = soliddraft_document::DocRef::new(id.id, id.kind, part.to_str().unwrap(), id.revision);
    rig.insert(reference, soliddraft_assembly::Placement::IDENTITY).unwrap();
    rig.save(None).unwrap();
    s.call("open", json!({ "path": root }));

    let drawn = s.call("assembly_make_drawing", json!({}));
    let path = dir.join("rig.dwdrw");
    s.call("drawing_save", json!({ "path": path }));
    let (mut reopened, _) = soliddraft_drawing::file::read(&path).unwrap();
    let saved = &reopened.sheets[0].tables[0].bom[0].file;
    let reported = &drawn["drawing"]["sheets"][0]["tables"][0]["bom"][0]["file"];
    assert_eq!((saved.as_str(), reported.as_str()), ("bracket.dwprt", Some("bracket.dwprt")));
    assert!(!drawn.to_string().contains(part.to_str().unwrap()));

    reopened.sheets[0].tables[0].bom[0].file = r"C:\Users\example\bracket.dwprt".into();
    let shared = serde_json::to_value(&reopened).unwrap();
    assert_eq!(shared["sheets"][0]["tables"][0]["bom"][0]["file"], "bracket.dwprt");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_robot_finding_keeps_the_part_name_it_is_about() {
    let dir = std::env::temp_dir().join(format!("soliddraft-robot-words-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };
    // A name that holds a word the app keeps from the user in messages of its own.
    let part = dir.join("waterproof cover.dwprt");
    s.call("save", json!({ "path": part }));
    let id = soliddraft_document::identify_file(&part).unwrap();
    let root = dir.join("rig.dwasm");
    soliddraft_assembly::AssemblyDocument::new("Rig").save(Some(&root)).unwrap();
    let mut rig = soliddraft_assembly::AssemblyDocument::open(&root, Default::default()).unwrap();
    let reference = soliddraft_document::DocRef::new(id.id, id.kind, part.to_str().unwrap(), id.revision);
    rig.insert(reference, soliddraft_assembly::Placement::IDENTITY).unwrap();
    rig.save(None).unwrap();
    s.call("open", json!({ "path": root }));

    let robot = s.call("assembly_robot", json!({}));
    let checks = robot["robot"]["checks"].to_string();
    assert!(checks.contains("waterproof"), "{checks}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fixed_part_no_mate_reads_lists_no_free_motion() {
    let dir = std::env::temp_dir().join(format!("soliddraft-fixed-motions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };
    s.call("save", json!({ "path": s.path("bracket.dwprt") }));
    let made = s.call("make_assembly", json!({}));
    let path = made["assembly"]["components"][0]["path"].as_str().unwrap().to_owned();
    // The first component starts fixed, so it is floated first.
    for (fixed, motions) in [(false, 6), (true, 0)] {
        let answer = s.call("assembly_set_fixed", json!({ "paths": [path], "fixed": fixed }));
        let free = &answer["assembly"]["occurrences"][path.as_str()]["free"];
        assert_eq!(free.as_array().map(Vec::len), Some(motions), "fixed {fixed}: {free}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn assembly_drawing_uses_accepted_placements_while_exploded() {
    let dir = std::env::temp_dir().join(format!("soliddraft-drawing-accepted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };
    let part = s.path("bracket.dwprt");
    let assembly = s.path("brackets.dwasm");
    let drawing = s.path("brackets.dwdrw");
    s.call("save", json!({ "path": part }));
    let inserted = s.call("make_assembly", json!({}));
    let mover = inserted["assembly"]["components"][0]["path"].as_str().unwrap();
    s.call("assembly_set_fixed", json!({ "paths": [mover], "fixed": false }));
    s.call("assembly_explode_step", json!({ "paths": [mover], "direction": [1, 0, 0], "distance": 75 }));
    s.call("assembly_save", json!({ "path": assembly }));
    s.call("open", json!({ "path": assembly }));
    s.call("assembly_explode", json!({ "exploded": true }));

    let doc = &mut s.state.assembly.session.as_mut().unwrap().doc;
    let exact = soliddraft_app::assembly_files::drawing::exact_parts(doc, Default::default()).unwrap();
    assert!(doc.is_exploded());
    let model = exact.model();
    assert_eq!(model.parts.len(), 1);
    assert_eq!(model.exploded[0].translation.x, 75.0);
    assert_eq!(model.parts[0].placement.translation.x, 0.0);

    doc.begin_drag(mover.parse().unwrap()).unwrap();
    let preview = soliddraft_assembly::Placement::translation(glam::DVec3::X * 40.0);
    doc.preview_drag(preview).unwrap();
    let exact = soliddraft_app::assembly_files::drawing::exact_parts(doc, Default::default()).unwrap();
    assert!(doc.dragging());
    assert_eq!(exact.model().parts[0].placement.translation.x, 0.0);
    assert_eq!(exact.model().exploded[0].translation.x, 75.0);
    doc.cancel_drag();
    doc.set_exploded(true).unwrap();

    let made = s.call("assembly_make_drawing", json!({ "exploded": false }));
    let front = made["drawing"]["sheets"][0]["views"][1]["id"].clone();
    s.call("drawing_save", json!({ "path": drawing }));
    s.call("drawing_close", json!({}));
    s.call("open", json!({ "path": drawing }));
    s.call("drawing_rebuild", json!({}));
    let derived = s.call("drawing_projected", json!({ "view": front, "direction": "right" }));
    assert!(derived["placed"].is_string(), "{derived}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_tool_runs_without_a_window_and_undoes_as_its_row_says() {
    let dir = std::env::temp_dir().join(format!("soliddraft-app-tools-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };

    // Reading the part.
    s.call("model_summary", json!({}));
    s.call("feature", json!({ "name": "Boss-Extrude1" }));
    s.call("selection", json!({}));
    s.call("measure", json!({ "a": "Boss-Extrude1 · Start cap", "b": "Boss-Extrude1 · End cap" }));
    // Manufacturing information: one undo step each, and the part ends as it began.
    s.call("pmi_add", json!({ "kind": "datum", "faces": ["Boss-Extrude1 · Start cap"] }));
    s.call("pmi_notes", json!({ "general_tolerance": "ISO 2768-m" }));
    let listed = s.call("pmi_list", json!({}));
    assert_eq!(listed["items"][0]["callout"], "Datum A", "{listed}");
    assert_eq!(listed["notes"]["general_tolerance"], "ISO 2768-m", "{listed}");
    // The datum as a QIF inspection requirement.
    let qif = s.call("export_qif", json!({ "path": s.path("part.qif") }));
    assert_eq!((&qif["requirements"], &qif["left_out"]), (&json!(1), &json!([])), "{qif}");
    assert!(std::fs::read_to_string(s.dir.join("part.qif")).unwrap().contains("<DatumLabel>A</DatumLabel>"));
    // A saved view keeps the camera and the items in view by name.
    let views = s.call("pmi_views", json!({ "action": "save", "name": "Datums" }));
    assert_eq!(views["views"][0]["items"], json!(["Datum A"]));
    assert_eq!(s.call("pmi_views", json!({ "action": "show", "name": "Datums" }))["shown"], "Datums");
    assert_eq!(s.call("pmi_views", json!({ "action": "remove", "name": "Datums" }))["views"], json!([]));
    s.call("pmi_remove", json!({ "name": "Datum A" }));
    s.call("pmi_notes", json!({ "general_tolerance": "" }));
    // The part as a 3D PDF: with no saved view it gets one isometric view.
    let pdf = s.call("export_3d_pdf", json!({ "path": s.path("part-3d.pdf") }));
    assert_eq!((&pdf["units"], &pdf["views"][0]["name"]), (&json!("mm"), &json!("Isometric")), "{pdf}");
    assert!(std::fs::read(s.dir.join("part-3d.pdf")).unwrap().starts_with(b"%PDF-1.7"));
    // A stack takes a dimension at the value the part measures, with its limits.
    s.call(
        "pmi_add",
        json!({ "kind": "distance", "name": "Thickness", "from_faces": ["Boss-Extrude1 · Start cap"],
                "to_faces": ["Boss-Extrude1 · End cap"], "tolerance": "\u{b1}0.1" }),
    );
    let stack = s.call("pmi_stack", json!({ "links": [{ "name": "Thickness" }] }));
    assert_eq!(stack["total"], json!({ "nominal_mm": 10.0, "min_mm": 9.9, "max_mm": 10.1 }), "{stack}");
    s.call("pmi_remove", json!({ "name": "Thickness" }));
    // Recognition and the interview read the part; an answer is one undo step.
    let recognised = s.call("pmi_recognise", json!({}));
    assert!(recognised["features"].is_array(), "{recognised}");
    let asked = s.call("pmi_interview", json!({}));
    assert!(asked["questions"].as_array().unwrap().iter().any(|q| q["id"] == "general tolerance"), "{asked}");
    s.call("pmi_answer", json!({ "accept": ["general tolerance"] }));
    assert_eq!(s.call("pmi_list", json!({}))["notes"]["general_tolerance"], "ISO 2768-mK");
    s.call("undo", json!({}));
    assert_eq!(s.call("pmi_list", json!({}))["items"], json!([]));
    let mass = s.call("mass_properties", json!({ "name": "Boss-Extrude1" }));
    assert!((mass["volume_mm3"].as_f64().unwrap() - 120.0 * 90.0 * 10.0).abs() < 1.0, "{mass}");

    // Export before the session adds fillets outside IGES coverage.
    let path = s.path("bracket.iges");
    s.call("export_iges", json!({ "path": path }));
    assert!(dir.join("bracket.iges").is_file());

    // The verbs, each as one undo step.
    s.call("reference_plane", json!({"plane": "top", "offset": 2}));
    s.call("edit_reference_plane", json!({"feature": "Plane1", "plane": "top", "offset": 3}));
    let circle = json!({ "shape": "circle", "center": [20, 70, 10], "diameter": 8 });
    s.call("sketch", json!({ "plane": "Boss-Extrude1 · End cap", "shapes": [circle] }));
    s.call("cut", json!({ "sketch": "Sketch5", "through_all": true, "depth": 1, "flip": false }));
    let hexagon =
        json!({ "tool": "polygon", "center": { "u": 100, "v": 70 }, "vertex": { "u": 106, "v": 70 }, "sides": 6 });
    s.call("sketch_geometry", json!({ "plane": "top", "operations": [hexagon] }));
    s.call("extrude", json!({ "sketch": "Sketch6", "depth": 5, "flip": false }));
    // Catallax does not yet draft a body with a hole or a bored boss, so those are suppressed
    // around the draft, and the draft comes before the fillet.
    s.call("suppress", json!({ "feature": "Cut-Extrude2", "suppressed": true }));
    s.call("suppress", json!({ "feature": "Cut-Extrude1", "suppressed": true }));
    s.call("suppress", json!({ "feature": "Boss-Extrude3", "suppressed": true }));
    let draft = json!({ "faces": ["Boss-Extrude1 · Side of line 3"], "neutral": "top", "angle": 2, "reverse": false });
    s.call("draft", draft);
    s.call("edit_draft", json!({ "feature": "Draft1", "angle": 3 }));
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    s.call("suppress", json!({ "feature": "Boss-Extrude3", "suppressed": false }));
    s.call("suppress", json!({ "feature": "Cut-Extrude1", "suppressed": false }));
    s.call("suppress", json!({ "feature": "Cut-Extrude2", "suppressed": false }));
    s.call("fillet", json!({ "edges": ["Boss-Extrude2 · Edge 1"], "radius": 2 }));
    // A vertical corner at the plate's back: a flat bevel ending on the plate's top and bottom.
    // A rim would make a cone, which the drawing below is slow to mesh.
    s.call("chamfer", json!({ "edges": ["Boss-Extrude1 · Edge 10"], "distance": 1 }));
    s.call("edit_fillet", json!({ "feature": "Fillet1", "radius": 3 }));
    s.call("edit_chamfer", json!({ "feature": "Chamfer1", "distance": 2 }));
    // The other Catallax features, each undone so the part below stays as it was.
    s.call("hole", json!({ "face": "Boss-Extrude1 · End cap", "points": [[40, 30, 10]], "diameter": 5 }));
    s.call("edit_hole", json!({ "feature": "Hole1", "diameter": 6 }));
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    s.call("linear_pattern", json!({ "direction": [0, 0, 1], "spacing": 100, "count": 2 }));
    s.call("edit_pattern", json!({ "feature": "LPattern1", "count": 2, "step": 110 }));
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    let axis = json!({ "axis_origin": [-10, -10, 0], "axis_direction": [0, 0, 1], "count": 2, "angle": 90 });
    s.call("circular_pattern", axis);
    s.call("undo", json!({}));
    s.call("mirror", json!({ "plane": "Boss-Extrude1 · Side of line 4", "keep_original": true }));
    s.call("edit_mirror", json!({ "feature": "Mirror1", "keep_original": false }));
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    s.call(
        "slot",
        json!({ "plane": "Boss-Extrude1 · End cap", "start": [40, 60], "end": [70, 60], "width": 6,
                "kind": "recess", "depth": 2 }),
    );
    s.call("undo", json!({}));
    s.call("edit_extrude", json!({ "feature": "Boss-Extrude4", "depth": 6, "flip": false }));
    s.call("edit_cut", json!({ "feature": "Cut-Extrude2", "through_all": true, "depth": 1, "flip": false }));
    s.call("suppress", json!({ "feature": "Boss-Extrude4", "suppressed": true }));
    s.call("delete_feature", json!({ "feature": "Boss-Extrude4" }));
    s.call("set_material", json!({ "material": "steel-generic" }));
    s.call("undo", json!({}));
    soliddraft_app::script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let script = "part.set_material({ material: 'steel-generic' }); print(part.edges({ side: 'top' }).length > 0);";
    let report = s.call("run_script", json!({ "script": script }));
    assert_eq!((&report["status"], &report["printed"]), (&json!("applied"), &json!(["true"])), "{report}");
    s.call("undo", json!({}));
    s.call("rename", json!({ "feature": "Cut-Extrude2", "name": "Hole" }));
    s.call("rename_plane", json!({ "plane": "right", "name": "Side" }));
    // The boss, not the plate: the plate's rectangle is centred, so a new size moves its edges
    // off the wall's, and Catallax refuses the fillet along a wall standing in from the plate's
    // edge (`fillet.unsupported-overflow`).
    s.call("edit_dimension", json!({ "sketch": "Sketch3", "dimension": 1, "value": 26 }));
    s.call("rollback", json!({ "before": "Hole" }));
    s.call("roll_to_end", json!({}));
    let lines = json!([
        { "op": "sketch", "plane": "Boss-Extrude1 · End cap", "shapes": [{ "shape": "circle", "center": [20, 20, 10], "diameter": 6 }] },
        { "op": "cut", "sketch": "previous", "through_all": true, "depth": 1, "flip": false },
    ]);
    let proposal = s.call("propose", json!({ "summary": "A Ø6 hole", "commands": lines }));
    s.call("apply", json!({ "proposal_id": proposal["proposal_id"] }));
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    s.call("document_command", json!({ "command_json": r#"{"op":"app_undo"}"# }));
    s.call("document_command", json!({ "command_json": r#"{"op":"app_redo"}"# }));

    // Files.
    for (tool, file) in [
        ("export_step", "part.step"),
        ("export_stl", "part.stl"),
        ("export_3mf", "part.3mf"),
        ("export_obj", "part.obj"),
        ("export_render", "part.png"),
        ("save", "part.dwprt"),
        ("save_as", "copy.dwprt"),
    ] {
        let path = s.path(file);
        s.call(tool, json!({ "path": path }));
        assert!(dir.join(file).is_file(), "{tool} wrote no {file}");
    }

    // The drawing.
    s.call("make_drawing", json!({ "template": "iso-a3" }));
    s.call("drawing_show_part", json!({}));
    s.call("show_drawing", json!({}));
    let drawing = s.drawing();
    assert_eq!(drawing["active"], true, "{drawing}");
    let views = drawing["sheets"][0]["views"].as_array().unwrap().clone();
    for v in &views {
        let count = |label: &str| v["accuracy"][label].as_u64().unwrap();
        let labelled = count("exact") + count("polygon") + count("approximate");
        assert_eq!(labelled, v["curves"].as_u64().unwrap(), "every curve carries one label: {v}");
    }
    assert!(views.iter().any(|v| v["accuracy"]["exact"].as_u64() > Some(0)), "whole lines stay exact: {drawing}");
    let name = |v: &Value| v["name"].as_str().unwrap().to_owned();
    let child = views.iter().find(|v| v["aligned"] == true).map(name).expect("an aligned projected view");
    let first = name(&views[0]);
    let section = s.call(
        "drawing_section",
        json!({ "view": first, "through": [70, 45, 0], "direction": "vertical", "flip": false }),
    );
    assert_eq!(section["placed"], "Section A-A", "{section}");
    let placed = &section["drawing"]["sheets"][0]["views"][views.len()];
    assert_eq!(placed["kind"], "section", "{placed}");
    assert_eq!(
        (placed["parent"].as_str(), placed["preview"].as_bool(), placed["up_to_date"].as_bool()),
        (Some(first.as_str()), Some(false), Some(true)),
        "{placed}"
    );
    let folded = s.call("drawing_projected", json!({ "view": first, "direction": "down_right" }));
    let made = &folded["drawing"]["sheets"][0]["views"][views.len() + 1];
    assert_eq!((made["kind"].as_str(), made["parent"].as_str()), (Some("projected"), Some(first.as_str())), "{made}");
    let detail = s.call("drawing_detail", json!({ "view": first, "center": [70, 45, 0], "radius": 8, "factor": 2 }));
    assert_eq!(detail["placed"], "Detail B", "{detail}");
    s.call("drawing_hidden_lines", json!({ "view": first, "shown": false }));
    s.call("drawing_tangent_edges", json!({ "view": first, "tangent": "visible" }));
    s.call("drawing_crop", json!({ "view": first, "crop": [-30, -30, 30, 30] }));
    s.call("drawing_crop", json!({ "view": first, "crop": null }));
    s.call("drawing_break_alignment", json!({ "view": child }));
    s.call("drawing_align", json!({ "view": child }));
    let mark = s.drawing()["sheets"][0]["annotations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "Centre mark")
        .map(|a| a["id"].clone())
        .expect("the new drawing has centre marks");
    s.call("drawing_delete", json!({ "view": null, "annotation": mark }));
    s.call("drawing_auto_centre_marks", json!({ "view": null }));
    s.call("drawing_model_items", json!({}));
    s.call("drawing_add_sheet", json!({}));
    s.call("drawing_rebuild", json!({}));
    s.call("drawing_auto_update", json!({ "on": true }));
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    s.call("drawing_command", json!({ "command_json": r#"{"op":"undo"}"# }));
    s.call("drawing_command", json!({ "command_json": r#"{"op":"redo"}"# }));
    let drawing_file = s.path("part.dwdrw");
    s.call("drawing_save", json!({ "path": drawing_file }));
    for (tool, file) in
        [("drawing_export_pdf", "sheet.pdf"), ("drawing_export_dxf", "sheet.dxf"), ("drawing_export_svg", "sheet.svg")]
    {
        let path = s.path(file);
        let written = s.call(tool, json!({ "path": path }));
        assert!(dir.join(file).is_file(), "{tool} wrote no {file}");
        let count = |label: &str| written["accuracy"][label].as_u64().unwrap();
        let (exact, polygon, approximate) = (count("exact"), count("polygon"), count("approximate"));
        // The PDF writes every sheet; the others write the active sheet, which is the
        // added empty one here. Written views are Catallax's curves, not mesh polylines.
        if written["views"].as_u64().unwrap() > 0 {
            assert!(exact > 0 && polygon == 0, "{tool} reports what it wrote as exact: {written}");
        } else {
            assert_eq!((exact, polygon, approximate), (0, 0, 0), "{tool} wrote no view: {written}");
        }
    }
    let (part, copy) = (s.path("part.dwprt"), s.path("copy.dwprt"));
    s.call("drawing_repair_reference", json!({ "path": part }));
    s.call("drawing_replace_model", json!({ "path": copy }));
    let iso = views.iter().map(name).find(|n| n != &first && n != &child).unwrap();
    s.call("drawing_delete", json!({ "view": iso, "annotation": null }));
    // The changes since the save go with the drawing.
    s.call("drawing_close", json!({}));
    s.call("open", json!({ "path": drawing_file }));
    let reopened = s.drawing();
    assert_eq!(reopened["sheets"].as_array().unwrap().len(), 2, "the saved drawing has the added sheet: {reopened}");
    s.call("drawing_close", json!({}));
    s.call("new_part", json!({}));
    assert!(s.state.doc.features.is_empty());
    s.call("sketch", json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,0,0],"width":40,"height":30}]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":12,"flip":false}));
    // One action writes the STEP file and a drawing of it as PDF and DXF, and opens the
    // drawing.
    let package = dir.join("plate-package.step");
    let written = s.call("manufacturing_package", json!({ "path": package }));
    for extension in ["step", "pdf", "dxf"] {
        assert!(package.with_extension(extension).is_file(), "{extension} is written: {written}");
    }
    assert_eq!(written["drawing"]["not_in_file"], json!([]), "{written}");
    let counts = &written["drawing"]["accuracy"];
    assert!(counts["exact"].as_u64().is_some_and(|n| n > 0), "{written}");
    assert_eq!(counts["approximate"], 0, "{written}");
    s.call("drawing_close", json!({}));
    let area = s.call("measure_entity", json!({"entity":"Boss-Extrude1 · End cap"}));
    assert_eq!(area["quantity"], "face_area");
    assert_eq!(area["value"], 1200.0);
    assert_eq!(area["unit"], "mm2");
    s.call("track", json!({"name":"plate_area","entity":"Boss-Extrude1 · End cap","check":"> 1000"}));
    let values = s.call("model_summary", json!({}))["values"].clone();
    assert_eq!(values[0]["name"], "plate_area");
    assert_eq!(values[0]["tracked"]["check"]["state"], "pass");
    s.call("undo", json!({}));
    assert!(s.call("model_summary", json!({}))["values"].as_array().unwrap().is_empty());
    s.call("set_value", json!({"name":"part_depth","expression":"12"}));
    s.call("drive", json!({"feature":"Boss-Extrude1","parameter":"depth","expression":"part_depth"}));
    s.call("rename_value", json!({"name":"part_depth","to":"plate_depth"}));
    configuration_tools::exercise(&mut s);
    s.call("shell", json!({"open_faces":["Boss-Extrude1 · End cap"],"thickness":2}));
    s.call("edit_shell", json!({"feature":"Shell1","thickness":1.5}));
    s.call("new_part", json!({}));
    assert!(s.state.doc.features.is_empty());
    // Revolve on a fresh part exercises both verbs without changing the bracket.
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[
            {"shape":"rectangle", "center":[9,6,0], "width":6, "height":12}
        ]}),
    );
    let revolved = s.call(
        "revolve",
        json!({"sketch":"Sketch1", "axis_origin":[0,0,0],
        "axis_direction":[0,1,0], "angle_deg":180}),
    );
    assert!(!revolved.is_null(), "revolve must succeed");
    let edited = s.call("edit_revolve", json!({"feature":"Revolve1", "angle_deg":360}));
    assert!(!edited.is_null(), "edit_revolve must succeed");
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    // Sweep and its edit each add one undo step on a fresh part.
    s.call("new_part", json!({}));
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[
            {"shape":"rectangle", "center":[0,0,0], "width":4, "height":2}
        ]}),
    );
    let swept = s.call("sweep", json!({"sketch":"Sketch1", "start":[0,0,0], "end":[2,1,3]}));
    assert!(!swept.is_null(), "sweep must succeed");
    let edited = s.call("edit_sweep", json!({"feature":"Sweep1", "start":[0,0,0], "end":[2,1,6]}));
    assert!(!edited.is_null(), "edit_sweep must succeed");
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    // The terminal lattice and its edit each add one undo step.
    s.call("new_part", json!({}));
    s.call(
        "sketch",
        json!({"plane":"top", "offset":-2.5, "shapes":[
            {"shape":"rectangle", "center":[0,0,-2.5], "width":25, "height":15}
        ]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":10, "flip":false}));
    let lattice =
        s.call("lattice", json!({"cell":"cubic", "cell_size":5, "radius":1, "accuracy":0.5, "min_detail":0.5}));
    assert!(!lattice.is_null(), "lattice must succeed");
    let edited = s.call("edit_lattice", json!({"feature":"Lattice1", "radius":2.25}));
    assert!(!edited.is_null(), "edit_lattice must succeed");
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    // The terminal gyroid and its edit do the same.
    let gyroid = s.call("gyroid", json!({"kind":"network", "period":10, "level":0, "accuracy":0.5, "min_detail":0.5}));
    assert!(!gyroid.is_null(), "gyroid must succeed");
    let edited = s.call("edit_gyroid", json!({"feature":"Gyroid1", "level":-0.5}));
    assert!(!edited.is_null(), "edit_gyroid must succeed");
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    // A freeform shape and a pull of its cage are one undo step each.
    s.call("new_part", json!({}));
    s.call("form", json!({"box":{"size":[40, 30, 20]}}));
    s.call("edit_form", json!({"feature":"Form1", "changes":[{"action":"move", "faces":[6], "by":[0, 0, 5]}]}));
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    // D0 of the graded-field design: its grade, its moments and its mass stand-in.
    s.call("new_part", json!({}));
    s.call(
        "sketch",
        json!({"plane":"top", "offset":20, "shapes":[
            {"shape":"rectangle", "center":[0,0,20], "width":6, "height":6}
        ]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":10, "flip":false}));
    s.call("lattice", json!({"cell":"cubic", "cell_size":100, "radius":1, "accuracy":0.1, "min_detail":0.1}));
    s.call("grade_field", json!({"feature":"Lattice1", "axis":"z", "from":20, "to":30, "start":1, "end":2}));
    let mass = s.call("field_mass", json!({}));
    assert_eq!(mass["field_mass"]["scope"], "original-field-definition", "{mass}");
    let stand_in = s.path("stand-in.step");
    s.call("export_stand_in", json!({ "path": stand_in }));
    assert!(dir.join("stand-in.step").is_file(), "export_stand_in wrote no stand-in.step");
    s.call("open", json!({ "path": part }));
    assert!(s.state.doc.features.iter().any(|f| f.name == "Hole"), "the saved part opens with its features");

    // Assembly tools use a small block and keep their own undo history.
    s.call("new_part", json!({}));
    s.call(
        "sketch",
        json!({ "plane": "top", "shapes": [{
        "shape": "rectangle", "center": [0,0,0], "width": 40, "height": 30
    }] }),
    );
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    let linked_part = s.path("linked.dwprt");
    s.call("save", json!({ "path": linked_part }));
    let made = s.call("make_assembly", json!({}));
    assert_eq!(made["assembly"]["components"].as_array().unwrap().len(), 1);
    s.call("assembly_show_part", json!({}));
    s.call("rename", json!({ "feature": "Boss-Extrude1", "name": "Linked block" }));
    s.call("save", json!({ "path": linked_part }));
    s.call("show_assembly", json!({}));
    let updated = s.call("assembly_update", json!({}));
    assert_eq!(updated["updated"], 1);
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    let assembly_file = s.path("rig.dwasm");
    s.call("assembly_save", json!({ "path": assembly_file }));
    s.call("open", json!({ "path": assembly_file }));
    assert_eq!(s.call("model_summary", json!({}))["assembly"]["active"], true);

    // Mates between two parts, each change one assembly undo step.
    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    s.call(
        "sketch",
        json!({ "plane": "top", "shapes": [{
        "shape": "rectangle", "center": [0,0,0], "width": 20, "height": 10
    }] }),
    );
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
    let second = s.path("second.dwprt");
    s.call("save", json!({ "path": second }));
    s.call("show_assembly", json!({}));
    let placement = json!({ "translation": [10, 10, 30], "rotation": [0, 0, 0, 1] });
    let inserted = s.call("insert_component", json!({ "paths": [second], "placement": placement }));
    let parts: Vec<u64> = inserted["assembly"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap().parse().unwrap())
        .collect();
    let top = json!({ "component": parts[0], "feature": "Linked block", "generator": "end_cap" });
    let bottom = json!({ "component": parts[1], "feature": "Boss-Extrude1", "generator": "start_cap" });
    let gap = s.call("assembly_measure_planes", json!({ "a": top, "b": bottom }));
    assert_eq!(gap["measurement"]["rational"], "20");
    s.call("assembly_mate_origin", json!({ "name": "O", "component": parts[0], "align_axes": true }));
    let z = json!({ "name": "Z", "a": top, "b": bottom, "distance": "5 mm", "alignment": "opposed" });
    let mated = s.call("assembly_mate_distance", z);
    assert_eq!(mated["assembly"]["components"][1]["translation"], json!([10.0, 10.0, 15.0]));
    s.call("assembly_set_value", json!({ "name": "gap", "expression": "1.2 cm" }));
    s.call("assembly_rename_value", json!({ "name": "gap", "to": "clearance" }));
    let drive = json!({ "mate": "Z", "parameter": "distance", "expression": "clearance" });
    let driven = s.call("assembly_drive_mate", drive);
    assert_eq!(driven["assembly"]["components"][1]["translation"], json!([10.0, 10.0, 22.0]));
    s.call("assembly_edit_mate", json!({ "mate": "O", "align_axes": false }));
    s.call("assembly_delete_mate", json!({ "mate": "Z" }));
    s.call(
        "assembly_drag",
        json!({"path": parts[1].to_string(), "placement":{"translation":[11,10,22], "rotation":[0,0,0,1]}}),
    );
    s.call("undo", json!({}));
    let reference = json!({ "component": parts[0], "plane": "Right plane" });
    s.call(
        "assembly_mate_angle",
        json!({ "name": "A", "a": top, "b": bottom, "reference": reference, "degrees": 180 }),
    );
    s.call("assembly_delete_mate", json!({ "mate": "A" }));
    s.call(
        "assembly_mate_limit_angle",
        json!({ "name": "LA", "a": top, "b": bottom, "reference": reference, "min_degrees": -180, "max_degrees": 180 }),
    );
    s.call("assembly_delete_mate", json!({ "mate": "LA" }));
    s.call("assembly_physical_dynamics", json!({ "phase": "poll" }));
    // The B1 families, each added and taken away again.
    let cap = |c: u64, feature: &str, g: &str| json!({ "component": c, "feature": feature, "generator": g });
    let side = json!({ "component": parts[1], "feature": "Boss-Extrude1", "generator": "side", "normal": [1, 0, 0] });
    s.call("assembly_mate_parallel", json!({ "name": "P", "a": top, "b": bottom, "alignment": "opposed" }));
    s.call("assembly_delete_mate", json!({ "mate": "P" }));
    let groove = [cap(parts[0], "Linked block", "end_cap"), cap(parts[0], "Linked block", "start_cap")];
    let tab = [cap(parts[1], "Boss-Extrude1", "start_cap"), cap(parts[1], "Boss-Extrude1", "end_cap")];
    s.call("assembly_mate_width", json!({ "name": "W", "groove": groove, "tab": tab, "alignment": "opposed" }));
    s.call("assembly_delete_mate", json!({ "mate": "W" }));
    s.call("assembly_mate_perpendicular", json!({ "name": "R", "a": top, "b": side }));
    s.call("assembly_delete_mate", json!({ "mate": "R" }));
    s.call("assembly_mate_lock", json!({ "name": "L", "a": parts[0], "b": parts[1] }));
    s.call("assembly_delete_mate", json!({ "mate": "L" }));
    let c = json!({ "name": "C", "a": top, "b": bottom, "alignment": "opposed" });
    let touching = s.call("assembly_mate_coincident", c);
    assert_eq!(touching["assembly"]["components"][1]["translation"], json!([10.0, 10.0, 10.0]));
    // Interference and clearance checks read the two parts and change nothing.
    let checked = s.call("assembly_check_interference", json!({}));
    assert_eq!(
        (checked["report"]["kind"].as_str(), checked["report"]["pairs"].as_u64()),
        (Some("interference"), Some(1))
    );
    let clearance = s.call("assembly_check_clearance", json!({ "clearance": "0.5 mm" }));
    assert_eq!(clearance["report"]["clearance_mm"], 0.5);
    let holes = s.call("assembly_check_hole_alignment", json!({ "max_deviation": "0.5 mm" }));
    assert_eq!(holes["report"]["parts"], 2);
    assert_eq!(holes["report"]["holes"], json!([]));
    // The B2 families, on two pins: each added and taken away again.
    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    s.call("sketch", json!({ "plane": "top", "shapes": [{ "shape": "circle", "center": [0, 0, 0], "diameter": 8 }] }));
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 30, "flip": false }));
    let pin = s.path("pin.dwprt");
    s.call("save", json!({ "path": pin }));
    s.call("show_assembly", json!({}));
    s.call("insert_component", json!({ "paths": [pin] }));
    let pins = s.call("insert_component", json!({ "paths": [pin] }));
    let pins: Vec<u64> = pins["assembly"]["components"].as_array().unwrap()[2..]
        .iter()
        .map(|c| c["path"].as_str().unwrap().parse().unwrap())
        .collect();
    let shaft = |c: u64| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side" });
    let concentric = json!({ "name": "CC", "a": shaft(pins[0]), "b": shaft(pins[1]), "lock_rotation": true });
    let held = s.call("assembly_mate_concentric", concentric);
    let row = held["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "CC").unwrap().clone();
    assert_eq!((row["kind"].as_str(), row["lock_rotation"].as_bool()), (Some("concentric"), Some(true)));
    assert_eq!(row["a"]["support"]["kind"], "axis");
    s.call("assembly_edit_mate", json!({ "mate": "CC", "lock_rotation": false }));
    s.call("assembly_delete_mate", json!({ "mate": "CC" }));
    let tangent = json!({ "name": "T", "a": top, "b": shaft(pins[0]), "alignment": "opposed" });
    s.call("assembly_mate_tangent", tangent);
    s.call("assembly_delete_mate", json!({ "mate": "T" }));
    let hinge = json!({
        "name": "H",
        "axes": [shaft(pins[0]), shaft(pins[1])],
        "planes": [cap(pins[0], "Boss-Extrude1", "end_cap"), cap(pins[1], "Boss-Extrude1", "start_cap")],
        "plane_alignment": "opposed",
    });
    s.call("assembly_mate_hinge", hinge);
    s.call("assembly_delete_mate", json!({ "mate": "H" }));
    let third = s.call("insert_component", json!({"paths":[pin]}));
    let third = third["inserted"].as_str().unwrap().parse::<u32>().unwrap();
    s.call("assembly_mate_concentric", json!({"name":"C1","a":shaft(pins[0]),"b":shaft(pins[1])}));
    s.call("assembly_mate_concentric", json!({"name":"C2","a":shaft(pins[0]),"b":shaft(third as u64)}));
    s.call("assembly_mate_gear", json!({"name":"G","joint_a":"C1","joint_b":"C2","ratio":[2,1]}));
    s.call("assembly_delete_mate", json!({"mate":"G"}));
    s.call(
        "assembly_mate_rack_and_pinion",
        json!({"name":"RP","joint":"C1","rack":bottom,"reference":parts[0],"travel_per_turn":40}),
    );
    s.call("assembly_delete_mate", json!({"mate":"RP"}));
    s.call("assembly_mate_screw", json!({"name":"SC","joint":"C1","pitch":8}));
    s.call("assembly_delete_mate", json!({"mate":"SC"}));
    let joint = s
        .call("assembly_mate_universal_joint", json!({"name":"U","input":shaft(pins[1]),"output":shaft(third as u64)}));
    let row = joint["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "U").unwrap().clone();
    assert_eq!((row["kind"].as_str(), row["mechanism"].as_str()), (Some("universal_joint"), Some("universal_joint")));
    s.call("assembly_delete_mate", json!({"mate":"U"}));
    s.call("assembly_delete_mate", json!({"mate":"C2"}));
    s.call("assembly_delete_mate", json!({"mate":"C1"}));
    s.state.assembly.session.as_mut().unwrap().doc.delete(&[soliddraft_assembly::ComponentId(third)]).unwrap();
    // The B4 families: each added, edited where it has something to edit, and taken away.
    let below = cap(pins[0], "Boss-Extrude1", "start_cap");
    let mirror = json!({ "component": parts[0], "plane": "Top plane" });
    let symmetric = json!({ "name": "S", "a": bottom, "b": below, "plane": mirror, "alignment": "opposed" });
    s.call("assembly_mate_symmetric", symmetric);
    s.call("assembly_delete_mate", json!({ "mate": "S" }));
    let coupler = json!({ "name": "K", "a": bottom, "b": shaft(pins[0]), "ratio": [1, 2] });
    let coupled = s.call("assembly_mate_linear_coupler", coupler);
    let row = coupled["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "K").unwrap().clone();
    assert_eq!((row["kind"].as_str(), &row["ratio"]), (Some("linear_coupler"), &json!([1.0, 2.0])));
    s.call("assembly_edit_mate", json!({ "mate": "K", "reverse": true }));
    s.call("assembly_delete_mate", json!({ "mate": "K" }));
    let limit = json!({ "name": "LD", "a": top, "b": bottom, "min": "0 mm", "max": "50 mm", "alignment": "opposed" });
    s.call("assembly_mate_limit_distance", limit);
    s.call("assembly_edit_mate", json!({ "mate": "LD", "max": "60 mm" }));
    s.call("assembly_delete_mate", json!({ "mate": "LD" }));
    let profile = json!({ "name": "PC", "a": top, "b": bottom, "alignment": "opposed", "distance": "0 mm" });
    let centred = s.call("assembly_mate_profile_center", profile);
    let row = centred["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "PC").unwrap().clone();
    assert_eq!(row["b"]["support"]["kind"], "profile");
    s.call("assembly_delete_mate", json!({ "mate": "PC" }));
    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 30 });
    s.call("sketch", json!({ "plane": "top", "shapes": [block] }));
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    let slot = json!({ "shape": "slot", "start": [-11, 0, 0], "end": [11, 0, 0], "width": 8 });
    s.call("sketch", json!({ "plane": "top", "shapes": [slot] }));
    s.call("cut", json!({ "sketch": "Sketch2", "through_all": true, "depth": 10, "flip": true }));
    let slotted = s.path("slotted.dwprt");
    s.call("save", json!({ "path": slotted }));
    s.call("show_assembly", json!({}));
    let placed = s.call("insert_component", json!({ "paths": [slotted] }));
    let slotted =
        placed["assembly"]["components"].as_array().unwrap().last().unwrap()["path"].as_str().unwrap().to_owned();
    let wall = json!({
        "component": slotted.parse::<u64>().unwrap(),
        "feature": "Cut-Extrude1",
        "generator": "side",
        "normal": [0, 1, 0],
    });
    let slot = json!({ "name": "SL", "slot": wall.clone(), "pin": shaft(pins[1]), "mode": "center" });
    let slotted = s.call("assembly_mate_slot", slot);
    let row = slotted["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "SL").unwrap().clone();
    assert_eq!(
        (row["slot"]["support"]["kind"].as_str(), row["position"]["mode"].as_str()),
        (Some("slot"), Some("center"))
    );
    s.call("assembly_delete_mate", json!({ "mate": "SL" }));
    // Path and Cam on the slotted plate's outline: a corner runs along it, a pin rides it.
    let plate = json!({ "component": wall["component"], "feature": "Boss-Extrude1", "generator": "end_cap" });
    let corner = json!({
        "component": parts[1],
        "vertex": ["Boss-Extrude1 · Start cap", "Boss-Extrude1 · Side of line 2", "Boss-Extrude1 · Side of line 3"],
    });
    let before = depths(&s.state);
    for flipped in [false, true] {
        let result = call_checked(
            &mut AppTools { state: &mut s.state },
            "assembly_mate_path",
            json!({"name":"PA","path":plate,"point":corner,"mode":"distance","distance":"-1 mm","flipped":flipped}),
            &Caller::Mcp { client: "path-distance".into() },
        );
        assert!(result.is_error && result.content.contains("-1 mm"), "{}", result.content);
        assert_eq!(depths(&s.state), before);
    }
    let pathed = s.call("assembly_mate_path", json!({ "name": "PA", "path": plate, "point": corner }));
    let row = pathed["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "PA").unwrap().clone();
    assert_eq!((row["kind"].as_str(), row["path"]["support"]["kind"].as_str()), (Some("path"), Some("outline")));
    s.call("assembly_delete_mate", json!({ "mate": "PA" }));
    // A Path held halfway round, then driven by the Mate Controller between two positions.
    let held = json!({ "name": "PH", "path": plate, "point": corner, "mode": "percent", "percent": 50 });
    let held = s.call("assembly_mate_path", held);
    let row = held["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "PH").unwrap().clone();
    assert_eq!((row["position"]["mode"].as_str(), row["position"]["percent"].as_f64()), (Some("percent"), Some(50.0)));
    s.call("assembly_mate_controller", json!({ "action": "set", "mates": ["PH"] }));
    s.call("assembly_mate_controller", json!({ "action": "save", "position": "Half" }));
    s.call("assembly_mate_controller", json!({ "action": "apply", "values": [25] }));
    let saved = s.call("assembly_mate_controller", json!({ "action": "save", "position": "Quarter" }));
    assert_eq!(saved["positions"][1]["values"], json!([25.0]));
    s.call("assembly_mate_controller", json!({ "action": "apply", "position": "Half" }));
    // The same mate over time. Only the keys change the assembly.
    let keys = json!([{ "time": 0, "value": 50 }, { "time": 0.2, "value": 25 }]);
    let set = s.call("assembly_timeline", json!({ "action": "set", "mate": "PH", "keys": keys }));
    assert_eq!((set["length"].as_f64(), set["tracks"][0]["mate"].as_str()), (Some(0.2), Some("PH")));
    let held = depths(&s.state);
    let asked = s.call("assembly_timeline", json!({ "action": "at", "times": [0, 0.1, 0.2] }));
    assert_eq!(asked["moments"][1]["values"]["PH"].as_f64(), Some(37.5));
    let seen = s.call("assembly_timeline", json!({ "action": "view", "time": 0.1 }));
    assert_eq!(seen["moment"], asked["moments"][1]);
    s.call("assembly_timeline", json!({ "action": "end_view" }));
    assert_eq!(depths(&s.state), held);
    s.call("assembly_delete_mate", json!({ "mate": "PH" }));
    let shown = s.call("assembly_mate_controller", json!({ "action": "show" }));
    assert_eq!(shown["mates"], json!([]));
    assert_eq!(s.call("assembly_timeline", json!({ "action": "show" }))["tracks"], json!([]));
    // Back to the pose before the held Path: its eight steps undone.
    for _ in 0..8 {
        s.call("undo", json!({}));
    }
    let cammed = s.call("assembly_mate_cam", json!({ "name": "CM", "cam": plate, "follower": shaft(pins[1]) }));
    let row = cammed["assembly"]["mates"].as_array().unwrap().iter().find(|m| m["name"] == "CM").unwrap().clone();
    // The pin stands inside the plate's outline, so it rides the outline from inside.
    assert_eq!((row["kind"].as_str(), row["outside"].as_bool()), (Some("cam"), Some(false)));
    s.call("assembly_delete_mate", json!({ "mate": "CM" }));

    // Configurations and the exploded view: each change one step, the display none.
    s.call("assembly_configurations", json!({}));
    s.call("assembly_add_configuration", json!({ "name": "Open" }));
    s.call("assembly_rename_configuration", json!({ "name": "Open", "to": "Wide" }));
    s.call("assembly_activate_configuration", json!({ "name": "Wide" }));
    s.call("assembly_activate_configuration", json!({ "name": "Default" }));
    s.call("assembly_delete_configuration", json!({ "name": "Wide" }));
    // A placement names its part's configuration, and goes back to the saved one.
    let shown =
        s.call("assembly_component_configuration", json!({ "component": parts[1], "configuration": "Default" }));
    assert_eq!(
        shown["component"],
        json!({ "id": parts[1], "configuration": "Default", "configurations": ["Default"] })
    );
    s.call("assembly_component_configuration", json!({ "component": parts[1] }));
    let mover = parts[1].to_string();
    let step = s.call("assembly_explode_step", json!({ "paths": [mover], "direction": [0, 0, 1], "distance": 30 }));
    let step = step["added"].as_u64().unwrap();
    s.call("assembly_edit_explode_step", json!({ "step": step, "distance": 40 }));
    let shown = s.call("assembly_explode", json!({ "exploded": true }));
    assert_eq!(shown["configurations"]["explode"]["shown"], true);
    s.call("assembly_explode", json!({ "exploded": false }));
    // The step and the camera on the timeline, set together; a view takes the window's camera along.
    let key = |time, yaw| json!({ "time": time, "target": [0, 0, 0], "distance": 600, "yaw": yaw, "pitch": 30 });
    let both = json!({
        "action": "set", "explode": [{ "step": step, "start": 1, "length": 1 }], "camera": [key(0, -60), key(3, 30)],
    });
    let set = s.call("assembly_timeline", both);
    assert_eq!((set["length"].as_f64(), &set["explode"][0]["in_active_configuration"]), (Some(3.0), &json!(true)));
    let height = |moment: &serde_json::Value| {
        let part = moment["parts"].as_array().unwrap().iter().find(|p| p["path"] == mover.as_str()).unwrap().clone();
        part["placement"]["translation"].as_array().map_or(0.0, |t| t[2].as_f64().unwrap())
    };
    let start = s.call("assembly_timeline", json!({ "action": "at", "times": [0] }));
    let seen = s.call("assembly_timeline", json!({ "action": "view", "time": 1.5 }))["moment"].clone();
    assert!((height(&seen) - height(&start["moments"][0]) - 20.0).abs() < 1e-9, "{seen}");
    assert_eq!(seen["camera"]["yaw"], -15.0);
    let camera = &s.state.assembly.session.as_ref().unwrap().viewport.camera;
    assert!((camera.yaw.to_degrees() + 15.0).abs() < 1e-3 && camera.distance == 600.0);
    // The file for Blender says the same whether a view of the timeline is on screen or not.
    let shown_file = s.path("shown.glb");
    s.call("assembly_export_glb", json!({ "path": shown_file }));
    s.call("assembly_timeline", json!({ "action": "end_view" }));
    let written = s.call("assembly_export_glb", json!({ "path": s.path("rig.glb") }));
    assert_eq!((written["seconds"].as_f64(), written["camera"].as_str()), (Some(3.0), Some("Camera")), "{written}");
    let said = written["done"].as_str().unwrap();
    assert!(said.starts_with("Set the camera and length in Blender."), "{said}");
    assert!(said.contains("set the end frame to 72 (3 s at 24 frames a second)"), "{said}");
    assert!(said.contains("View > Cameras > Set Active Object as Camera"), "{said}");
    let read = |path: &serde_json::Value| std::fs::read(path.as_str().unwrap()).unwrap();
    assert_eq!(read(&s.path("rig.glb")), read(&shown_file));
    s.call("assembly_delete_explode_step", json!({ "step": step }));
    s.call("assembly_auto_explode", json!({ "distance": 20 }));
    s.call("undo", json!({}));
    // The reports read the assembly, and a component goes again as one step.
    s.call("assembly_mass_properties", json!({}));
    s.call("assembly_bom", json!({ "view": "all" }));
    // Replace, mirror and pattern a new pin, then take each back.
    let pin = s.call("insert_component", json!({ "paths": [s.path("pin.dwprt")] }))["inserted"].clone();
    // It floats; the MCP command and the assistant's tool fix and float it.
    let held = |answer: serde_json::Value| answer["assembly"]["occurrences"][pin.as_str().unwrap()]["fixed"].clone();
    assert_eq!(held(s.call("assembly_set_fixed", json!({ "paths": [pin], "fixed": true }))), true);
    assert_eq!(held(s.call("assembly_parts", json!({ "action": "float", "paths": [pin] }))), false);
    assert_eq!(held(s.call("assembly_parts", json!({ "action": "fix", "paths": [pin] }))), true);
    // It is left out and taken back, by both.
    let out =
        |answer: serde_json::Value| answer["assembly"]["occurrences"][pin.as_str().unwrap()]["suppressed"].clone();
    assert_eq!(out(s.call("assembly_set_suppressed", json!({ "paths": [pin], "suppressed": true }))), true);
    assert_eq!(out(s.call("assembly_parts", json!({ "action": "unsuppress", "paths": [pin] }))), false);
    assert_eq!(out(s.call("assembly_parts", json!({ "action": "suppress", "paths": [pin] }))), true);
    for _ in 0..6 {
        s.call("undo", json!({}));
    }
    let with = json!({ "path": pin, "with": s.path("pin.dwprt") });
    assert_eq!(s.call("assembly_replace", with)["unresolved_mates"], json!([]));
    let mirrored = s.call("assembly_mirror", json!({ "paths": [pin], "plane": "right" }));
    assert_eq!(mirrored["added"].as_array().unwrap().len(), 1);
    let line = json!({ "paths": [pin], "kind": "linear", "direction": [0, 1, 0], "spacing": 40, "count": 3 });
    let pattern = s.call("assembly_pattern", line)["pattern"].clone();
    s.call("assembly_delete_pattern", json!({ "pattern_id": pattern }));
    // The assistant's one tool does the same: replace takes one path.
    let with = json!({ "action": "replace", "paths": [pin], "with": s.path("pin.dwprt") });
    assert_eq!(s.call("assembly_parts", with)["replaced"], json!([pin.as_str().unwrap().parse::<u32>().unwrap()]));
    for _ in 0..6 {
        s.call("undo", json!({}));
    }
    s.call("assembly_export_bom", json!({ "path": s.path("bom.csv") }));
    let extra = s.call("insert_component", json!({ "paths": [s.path("pin.dwprt")] }));
    s.call("assembly_delete_component", json!({ "paths": [extra["inserted"]] }));
    s.call("assembly_save", json!({ "path": assembly_file }));
    // The files it writes: robots, a drawing with its BOM, and a packed copy.
    let urdf = s.call("assembly_export_urdf", json!({ "path": s.path("robot/rig.urdf") }));
    assert!(urdf["exported"]["links"].as_array().unwrap().len() >= 3);
    s.call("assembly_export_usd", json!({ "path": s.path("robot/rig.usda") }));
    let step = s.call("assembly_export_step", json!({ "path": s.path("rig.step") }));
    assert_eq!(step["problems"], json!([]), "{step}");
    // The same model in the other two formats, and the collision shape chosen for a part.
    let robot = s.call("assembly_robot", json!({}));
    let part = robot["robot"]["links"][1]["parts"][0].clone();
    assert_eq!(part["collision"]["chosen"], serde_json::Value::Null, "{part}");
    s.call("assembly_set_collision", json!({ "part": part["path"], "shape": "sphere" }));
    let robot = s.call("assembly_robot", json!({}));
    assert_eq!(robot["robot"]["links"][1]["parts"][0]["collision"]["used"], "sphere");
    s.call("undo", json!({}));
    s.call("assembly_export_mjcf", json!({ "path": s.path("robot/rig.xml") }));
    s.call("assembly_export_sdf", json!({ "path": s.path("robot/rig.sdf") }));
    let at = s.call("model_summary", json!({}))["assembly"]["components"][1]["translation"].clone();
    let drawn = s.call("assembly_make_drawing", json!({}));
    assert!(!drawn["drawing"]["sheets"][0]["tables"][0]["bom"].as_array().unwrap().is_empty());
    // Views derived from its front view, every part drawn by its kernel, and a PDF of them.
    let front = drawn["drawing"]["sheets"][0]["views"][1]["id"].clone();
    let cut =
        s.call("drawing_section", json!({ "view": front, "through": at, "direction": "vertical", "flip": false }));
    assert_eq!(cut["placed"], "Section A-A", "{cut}");
    s.call("drawing_projected", json!({ "view": front, "direction": "right" }));
    let detail = s.call("drawing_detail", json!({ "view": front, "center": at, "radius": 10, "factor": 2 }));
    assert_eq!(detail["placed"], "Detail B", "{detail}");
    let pdf = s.call("drawing_export_pdf", json!({ "path": s.path("rig.pdf") }));
    assert_eq!((pdf["views"].as_u64(), pdf["method"].as_str()), (Some(5), Some("catallax")), "{pdf}");
    s.call("show_assembly", json!({}));
    let expected = BTreeSet::from(["linked.dwprt", "pin.dwprt", "rig.dwasm", "second.dwprt", "slotted.dwprt"]);
    let packed = s.call("assembly_pack_and_go", json!({ "folder": s.path("packed") }));
    assert_eq!(packed["packed"]["files"].as_array().unwrap().len(), expected.len());
    let zipped = s.call("assembly_pack_and_go", json!({ "zip": s.path("packed.zip") }));
    let reported = zipped["packed"]["files"].as_array().unwrap();
    assert_eq!(reported.len(), expected.len());
    assert_eq!(reported.iter().map(|file| file["to"].as_str().unwrap()).collect::<BTreeSet<_>>(), expected);
    let mut archive = zip::ZipArchive::new(std::fs::File::open(s.dir.join("packed.zip")).unwrap()).unwrap();
    assert_eq!(archive.len(), expected.len());
    for name in expected {
        assert!(archive.by_name(name).is_ok(), "missing or invalid ZIP entry {name}");
    }

    // The second part moves into a file of its own, placed where it was, in one undo step.
    let at = parts[1].to_string();
    let module = s.path("module.dwasm");
    let formed = s.call("assembly_form_subassembly", json!({ "paths": [at], "path": module, "origin": at }));
    assert_eq!(formed["formed"]["migration"]["occurrences"][0]["from"], json!(at));
    let placed = formed["formed"]["migration"]["component"].to_string();
    let flexible = s.call("assembly_set_flexible", json!({ "path": placed, "flexible": true }));
    assert_eq!(flexible["assembly"]["occurrences"][&placed]["flexible"], true);

    // A scene file opens as a new assembly of mesh bodies.
    let stl = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/fixtures/scene-import/sand3d-bracket/bracket.stl");
    let scene = s.call("import_scene", json!({ "path": stl, "out": s.path("bracket.dwasm") }));
    assert_eq!(scene["assembly"]["occurrences"]["2"]["kind"], "mesh");
    assert_eq!(scene["assembly"]["occurrences"]["2"]["name"], "plate");

    // The assembly exported above opens again as an assembly.
    let back = s.call("import_step_assembly", json!({ "path": s.path("rig.step"), "out": s.path("back.dwasm") }));
    assert_eq!(back["occurrences"], step["occurrences"], "{back}");

    // Cuts and hole series on two stacked plates, each change one step.
    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    s.call("sketch", json!({ "plane": "top", "shapes": [square] }));
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    let slab = s.path("slab.dwprt");
    s.call("save", json!({ "path": slab }));
    let made = s.call("make_assembly", json!({}));
    let upper = made["assembly"]["components"][0]["path"].clone();
    let below = json!({ "translation": [0, 0, -10], "rotation": [0, 0, 0, 1] });
    s.call("insert_component", json!({ "paths": [slab], "placement": below }));
    s.call("assembly_save", json!({ "path": s.path("stack.dwasm") }));
    let series = json!({ "path": upper, "point": [10, 5, 10], "size": "M6", "into": "assembly" });
    let series = s.call("assembly_hole_series", series)["cut_id"].clone();
    let cut = s.call("assembly_cut", json!({ "path": upper, "point": [-10, 0, 10], "diameter": 6 }))["cut_id"].clone();
    s.call("assembly_suppress_cut", json!({ "cut_id": cut, "suppressed": true }));
    s.call("assembly_delete_cut", json!({ "cut_id": cut }));
    // A screw goes through the series' own hole into its thread.
    let holes = json!([{ "path": upper, "face": "Hole series 1 · Hole 1 wall" }]);
    let screws = s.call("assembly_screws", json!({ "holes": holes }));
    assert_eq!(screws["placed"][0]["screw"], "Hexagon head screw M6 x 16", "{screws}");
    assert_eq!(screws["placed"][0]["held_by"], "thread", "{screws}");
    s.call("undo", json!({}));
    // The holes go into the part files only with the part closed in its tab.
    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    s.call("show_document", json!({ "name": "stack.dwasm" }));
    let written = s.call("assembly_write_holes", json!({ "cut_id": series }));
    assert_eq!(written["files"], json!([slab]), "{written}");

    s.call("assembly_show_part", json!({}));
    s.call("new_part", json!({}));
    std::fs::write(s.dir.join("source.step"), include_bytes!("../../../ci/fixtures/import/block-seam-4um.step"))
        .unwrap();
    let source = s.path("source.step");
    let preview = s.call("preview_import", json!({"path": source}));
    let imported = s.call("import_step", json!({"path": source, "preview_token": preview["token"]}));
    assert_eq!(imported["features"][0]["type"], "import_step");
    s.call("undo", json!({}));
    s.call("redo", json!({}));
    // The imported part states what its file states: the update writes the file's own bytes.
    let same = s.call("pmi_update_step", json!({ "path": s.path("same.step") }));
    assert_eq!(same["changes"], json!([]));
    assert_eq!(
        std::fs::read(s.dir.join("same.step")).unwrap(),
        include_bytes!("../../../ci/fixtures/import/block-seam-4um.step")
    );

    s.call("new_part", json!({}));
    let source = s.path("approximate.step");
    std::fs::write(s.dir.join("approximate.step"), include_bytes!("data/native-tolerant-vertex.step")).unwrap();
    let preview = s.call("preview_import", json!({"path": source}));
    s.call("import_step", json!({"path": source, "preview_token": preview["token"]}));
    let mass = s.call("mass_properties", json!({"name": "Import1"}));
    assert!(mass["estimate"].as_str().is_some_and(|words| words.starts_with("estimate, within about")), "{mass}");
    assert_eq!(s.call("model_summary", json!({}))["body"]["estimate"], mass["estimate"]);

    s.call("new_part", json!({}));
    let source = s.path("rounded.step");
    std::fs::write(s.dir.join("rounded.step"), crate::command_reachability::rounded_block()).unwrap();
    let preview = s.call("preview_import", json!({"path": source}));
    s.call("import_step", json!({"path": source, "preview_token": preview["token"]}));
    assert!(s.call("mass_properties", json!({"name": "Import1"})).get("estimate").is_some());
    s.call("make_exact", json!({"feature": "Import1"}));
    assert!(s.call("mass_properties", json!({"name": "Import1"})).get("estimate").is_none());

    s.call("new_part", json!({}));
    std::fs::write(s.dir.join("source.igs"), include_bytes!("../../../ci/fixtures/import/occt-box.igs")).unwrap();
    let source = s.path("source.igs");
    let preview = s.call("preview_import", json!({"path": source, "format": "iges"}));
    let imported = s.call("import_iges", json!({"path": source, "preview_token": preview["token"]}));
    assert_eq!(imported["features"][0]["type"], "import_iges");
    assert_eq!(imported["features"][0]["record"]["source"]["sha256"], preview["source_sha256"]);
    let mass = s.call("mass_properties", json!({"name": "Import1"}));
    assert_eq!(mass["volume_mm3"], 30.0);
    assert!(mass.get("estimate").is_none(), "an exact part is not an estimate: {mass}");
    s.call("undo", json!({}));
    assert!(s.state.doc.features.is_empty());
    s.call("redo", json!({}));
    let redone = s.call("model_summary", json!({}));
    assert_eq!(redone["features"], imported["features"]);

    let replacement = s.path("replacement.igs");
    std::fs::write(s.dir.join("replacement.igs"), include_bytes!("../../../ci/fixtures/import/occt-box.igs")).unwrap();
    let preview = s.call("preview_import", json!({"path": replacement, "format": "iges", "feature": "Import1"}));
    let replaced = s.call(
        "replace_import",
        json!({"path": replacement, "format": "iges", "feature": "Import1", "preview_token": preview["token"]}),
    );
    assert_eq!(replaced["features"][0]["id"], imported["features"][0]["id"]);
    assert_eq!(replaced["features"][0]["source_name"], "replacement.igs");
    s.call("undo", json!({}));
    assert_eq!(s.call("model_summary", json!({}))["features"], imported["features"]);
    s.call("redo", json!({}));
    assert_eq!(s.call("model_summary", json!({}))["features"], replaced["features"]);

    s.call("new_part", json!({}));
    let source = s.path("tetrahedron.obj");
    std::fs::write(s.dir.join("tetrahedron.obj"), include_bytes!("../../../ci/fixtures/import/tetrahedron.obj"))
        .unwrap();
    let preview = s.call("preview_import", json!({"path": source, "format": "mesh"}));
    let imported = s.call("import_mesh", json!({"path": source, "format": "mesh", "preview_token": preview["token"]}));
    assert_eq!(imported["features"][0]["type"], "import_mesh");
    let mass = s.call("mass_properties", json!({"name": "Import1"}));
    assert_eq!(mass["volume_mm3"], json!(166.67));
    s.call("undo", json!({}));
    assert!(s.state.doc.features.is_empty());
    s.call("redo", json!({}));
    assert_eq!(s.call("model_summary", json!({}))["features"], imported["features"]);

    s.call("new_part", json!({}));
    let block = json!({"shape":"rectangle","center":[0,0,0],"width":10,"height":8});
    s.call("sketch", json!({"plane":"top","shapes":[block]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":6,"flip":false}));
    s.call("offset", json!({"distance":-1}));
    assert_eq!(s.call("mass_properties", json!({"name":"Offset1"}))["volume_mm3"], 192.0);
    s.call("edit_offset", json!({"feature":"Offset1","distance":-0.5}));
    assert_eq!(s.call("mass_properties", json!({"name":"Offset1"}))["volume_mm3"], 315.0);

    s.call("new_part", json!({}));
    let block = json!({"shape":"rectangle","center":[0,0,0],"width":10,"height":8});
    s.call("sketch", json!({"plane":"top","shapes":[block]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":6,"flip":false}));
    s.call("thicken", json!({"faces":["Boss-Extrude1 · End cap"],"thickness":2,"side":"front"}));
    assert_eq!(s.call("mass_properties", json!({"name":"Thicken1"}))["volume_mm3"], 160.0);
    s.call("edit_thicken", json!({"feature":"Thicken1","thickness":1,"side":"back"}));
    assert_eq!(s.call("mass_properties", json!({"name":"Thicken1"}))["volume_mm3"], 80.0);

    s.call("new_part", json!({}));
    for z in [0, 4, 8] {
        s.call(
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[{"shape":"rectangle","center":[0,0,z],"width":2,"height":2}]}),
        );
    }
    assert!(!s.call("loft", json!({"profiles":["Sketch1","Sketch2"],"shape":"ruled"})).is_null());
    assert!(
        !s.call("edit_loft", json!({"feature":"Loft1","profiles":["Sketch1","Sketch3"],"shape":"smooth"})).is_null()
    );

    for (verb, center, width, height, depth, edit) in [
        ("bend", [0, 20, 0], 30, 2, 20, json!({"point":[0,0,0],"axis":[0,0,1],"toward":[0,1,0],"radius":20})),
        ("twist", [0, 0, 0], 10, 10, 100, json!({"point":[0,0,0],"axis":[0,0,1],"angle":15,"length":100})),
        ("split", [10, 10, 0], 20, 20, 10, json!({"point":[0,0,5],"normal":[0,0,1],"keep_above":true})),
    ] {
        s.call("new_part", json!({}));
        let shape = json!({"shape":"rectangle","center":center,"width":width,"height":height});
        s.call("sketch", json!({"plane":"top","shapes":[shape]}));
        s.call("extrude", json!({"sketch":"Sketch1","depth":depth,"flip":false}));
        s.call(verb, edit);
    }
    s.call("save_as_script", json!({}));
    s.call("undo", json!({}));
    let target = s.state.doc.active_body;
    s.state.doc.new_body();
    let tool = s.state.doc.active_body;
    s.call(
        "sketch",
        json!({"plane":"top","offset":-10,"shapes":[{"shape":"circle","center":[10,10,-10],"diameter":6}]}),
    );
    s.call("extrude", json!({"sketch":"Sketch2","depth":30,"flip":false}));
    s.state.doc.select_body(target);
    s.call("imprint", json!({"tool_body":tool}));

    s.call("new_part", json!({}));
    let patch = include_str!("data/surface-square.step").replace(
        "#9=PLANE('',#8);",
        "#9=B_SPLINE_SURFACE_WITH_KNOTS('',1,1,((#1,#4),(#2,#3)),.UNSPECIFIED.,.F.,.F.,.U.,(2,2),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.);",
    );
    std::fs::write(s.dir.join("sheet.step"), patch).unwrap();
    let source = s.path("sheet.step");
    let preview = s.call("preview_import", json!({"path":source}));
    s.call("import_step", json!({"path":source,"preview_token":preview["token"]}));
    s.call("extend_surface", json!({"along_v":false,"target":1.25}));

    s.call("new_part", json!({}));
    s.call("sketch", json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,0,0],"width":20,"height":20}]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
    s.call(
        "sketch",
        json!({"plane":"top","offset":4,"shapes":[{"shape":"rectangle","center":[0,0,4],"width":6,"height":10}]}),
    );
    s.call("wrap", json!({"sketch":"Sketch2","face":"Boss-Extrude1 · End cap","mode":"emboss","height":1}));
    assert_eq!(s.call("mass_properties", json!({"name":"Wrap1"}))["volume_mm3"], 4060.0);
    let square = json!({"start":[0,0,0],"segments":[
        {"kind":"line","to":[10,0,0]},{"kind":"line","to":[10,10,3]},{"kind":"line","to":[0,10,0]},{"kind":"line","to":[0,0,0]}]});
    assert!(!s.call("fill", json!({"path":square})).is_null());

    // A shaft with a thread mark, and a head of its own joined to it.
    s.call("new_part", json!({}));
    s.call("sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":8}]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":30,"flip":false}));
    let edges = s.call("feature", json!({"name":"Boss-Extrude1"}))["edges"].clone();
    let end = edges.as_array().unwrap().iter().find(|e| e["midpoint"][2] == json!(30.0)).unwrap()["name"].clone();
    s.call("thread", json!({"edge":end,"size":8}));
    s.call("sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":13}]}));
    s.call("extrude", json!({"sketch":"Sketch2","depth":5,"flip":true,"merge":false}));
    s.call("combine", json!({"body":"Boss-Extrude1","with":"Boss-Extrude2","operation":"join"}));
    assert_eq!(s.state.doc.model().live_bodies().len(), 1);

    // A moulded plate with one of each plastic feature.
    s.call("new_part", json!({}));
    s.call("parting_plane", json!({"plane":"top"}));
    let plate = json!({"shape":"rectangle","center":[0,0,0],"width":60,"height":40});
    s.call("sketch", json!({"plane":"Parting-Plane1","shapes":[plate]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":2,"flip":true,"taper":1}));
    let top = "Boss-Extrude1 · Start cap";
    s.call("lip", json!({"start":top,"width":1,"height":1.5}));
    s.call("boss", json!({"start":top,"points":[[10,0]],"diameter":6,"height":8}));
    // Low enough for the lip at its one end; the boss takes in the other.
    s.call("rib", json!({"start":top,"from":[-20,0],"to":[-5,0],"height":1.2}));
    let place = json!({"point":[0,10],"angle":90});
    s.call("snap_hook", json!({"start":top,"places":[place],"width":5,"thickness":1.2,"length":8,"catch":0.6}));
    let check = s.call("draft_check", json!({}));
    assert_eq!(check["listed"].as_array().map(Vec::len), Some(1), "{check}");

    s.call("new_part", json!({}));
    let plate = json!({"shape":"rectangle","center":[25,20,0],"width":50,"height":40});
    s.call("sketch", json!({"plane":"top","shapes":[plate]}));
    s.call("base_flange", json!({"sketch":"Sketch1","thickness":2,"radius":2}));
    let faces = s.call("feature", json!({"name":"Base-Flange1"}))["faces"].clone();
    let rim = faces.as_array().unwrap().iter().find(|f| f["normal"] == json!([1.0, 0.0, 0.0])).unwrap()["name"].clone();
    s.call("edge_flange", json!({"between":["Base-Flange1 · End cap", rim],"length":30}));
    s.call("edit_edge_flange", json!({"feature":"Edge-Flange1","length":40}));
    s.call("edit_base_flange", json!({"feature":"Base-Flange1","k_factor":0.5}));
    let flat = s.call("flat_pattern", json!({}));
    assert_eq!(flat["size"], json!([86.712389, 40.0]), "{flat}");
    let exported = s.call("export_flat_dxf", json!({"path":s.path("flat.dxf")}));
    assert!((exported["size"][0].as_f64().unwrap() - 86.712389).abs() < 1e-6, "{exported}");
    assert!(std::fs::read_to_string(dir.join("flat.dxf")).unwrap().contains("BEND_UP"));
    // Its drawing shows the flat pattern, and another view with its bend table.    s.call("save", json!({"path":s.path("flat.dwprt")}));
    s.call("make_drawing", json!({"template":"iso-a3"}));
    let drawn = s.call("drawing_flat_pattern", json!({"component":null,"bend_table":true}));
    let tables = drawn["drawing"]["sheets"][0]["bend_tables"].clone();
    assert_eq!(tables.as_array().map(Vec::len), Some(1), "{drawn}");

    let tools: BTreeSet<String> = tool_specs(Surface::Mcp).into_iter().map(|t| t.name).collect();
    let missed: Vec<_> = tools.difference(&s.ran).collect();
    assert!(missed.is_empty(), "this test calls no {missed:?}; add each to it");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editing_and_inspection_measure_only_on_request_and_keep_body_results_separate() {
    use soliddraft_app::document::{Document, Selection};
    use soliddraft_kernel_catallax::CatallaxKernel;
    use std::sync::Arc;

    let kernel = Arc::new(CatallaxKernel::with_operation_log());
    let mut session = Session {
        state: AppState::new(Document::new("lazy mass", kernel.clone())),
        ran: BTreeSet::new(),
        dir: std::env::temp_dir(),
    };
    session.call(
        "sketch",
        json!({
            "plane":"top",
            "shapes":[{"shape":"rectangle","center":[0,0,0],"width":40,"height":30}]
        }),
    );
    session.call("extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
    let feature = session.state.doc.features[1].id;
    session.state.doc.describe(Selection::Feature(feature)).unwrap();
    let summary = session.call("model_summary", json!({}));
    assert!(summary["body"]["volume_mm3"].is_null(), "{summary}");
    let evidence = kernel.take_diagnostics().unwrap();
    assert!(
        evidence["calls"].as_array().unwrap().iter().all(|call| call["operation"] != "mass_properties"),
        "{evidence}"
    );

    let measured = session.call("mass_properties", json!({"name":"Boss-Extrude1"}));
    assert_eq!(measured["volume_mm3"], 12000.0);
    let summary = session.call("model_summary", json!({}));
    assert_eq!(summary["body"]["volume_mm3"], 12000.0);
    let description = session.state.doc.describe(Selection::Feature(feature)).unwrap();
    assert!(description.details.iter().any(|(key, _)| key == "Volume"));

    session.call("edit_extrude", json!({"feature":"Boss-Extrude1","depth":20,"flip":false}));
    let summary = session.call("model_summary", json!({}));
    assert!(summary["body"]["volume_mm3"].is_null(), "new body must not inherit old measurements: {summary}");
    session.call("undo", json!({}));
    let summary = session.call("model_summary", json!({}));
    assert_eq!(summary["body"]["volume_mm3"], 12000.0);
    session.call("redo", json!({}));
    let summary = session.call("model_summary", json!({}));
    assert!(summary["body"]["volume_mm3"].is_null(), "{summary}");
    let measured = session.call("mass_properties", json!({"name":"Boss-Extrude1"}));
    assert_eq!(measured["volume_mm3"], 24000.0);
}

fn offset_session() -> Session {
    Session {
        state: AppState::new(soliddraft_app::startup::new_document()),
        ran: BTreeSet::new(),
        dir: std::env::temp_dir(),
    }
}

fn assembly_with_origin_block(dir: PathBuf) -> (Session, Value, u64) {
    let mut s = offset_session();
    s.dir = dir;
    std::fs::create_dir_all(&s.dir).unwrap();
    s.call("sketch", json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,0,0],"width":20,"height":10}]}));
    s.call("extrude", json!({"sketch":"Sketch1","depth":6,"flip":false}));
    let part = s.path("controller-block.dwprt");
    s.call("save", json!({"path":part}));
    let made = s.call("make_assembly", json!({}));
    let base: u64 = made["assembly"]["components"][0]["path"].as_str().unwrap().parse().unwrap();
    s.call("assembly_mate_origin", json!({"name":"Fixed","component":base,"align_axes":true}));
    (s, part, base)
}

#[test]
fn physical_dynamics_only_reports_an_accepted_push() {
    let dir = std::env::temp_dir().join(format!("soliddraft-fixed-push-{}", DocumentId::new()));
    let (mut s, part, _) = assembly_with_origin_block(dir);
    let inserted =
        s.call("insert_component", json!({"paths":[part],"placement":{"translation":[-30,0,0],"rotation":[0,0,0,1]}}));
    s.call("assembly_physical_dynamics", json!({"phase":"begin","path":inserted["inserted"]}));
    s.call(
        "assembly_physical_dynamics",
        json!({"phase":"update","placement":{"translation":[0,0,0],"rotation":[0,0,0,1]}}),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let reached = loop {
        let report = s.call("assembly_physical_dynamics", json!({"phase":"poll"}));
        if report["pending"] == false {
            break report;
        }
        assert!(std::time::Instant::now() < deadline, "the collision worker did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(reached["motion"]["stopped"], true, "{reached}");
    assert!(reached["motion"]["error"].is_null(), "{reached}");
    assert!(reached["motion"]["pushed"].is_null(), "{reached}");
    let shown = soliddraft_app::assembly::shown(&s.state);
    assert_eq!(shown["components"][0]["translation"], json!([0.0, 0.0, 0.0]));
    s.call("assembly_physical_dynamics", json!({"phase":"cancel"}));
    std::fs::remove_dir_all(s.dir).unwrap();
}

#[test]
fn mate_controller_animation_keeps_driver_identity_when_reordered() {
    use soliddraft_app::mates::{MateAction, apply};
    use std::time::Duration;

    let browser_fixtures = std::env::var_os("SOLIDDRAFT_CONTROLLER_BROWSER_FIXTURES");
    let dir = browser_fixtures.as_ref().map_or_else(
        || std::env::temp_dir().join(format!("soliddraft-controller-{}", DocumentId::new())),
        PathBuf::from,
    );
    let (mut s, part, base) = assembly_with_origin_block(dir);
    let top = json!({"component":base,"feature":"Boss-Extrude1","generator":"end_cap"});
    for (name, distance) in [("D1", "10 mm"), ("D2", "20 mm")] {
        let inserted = s.call("insert_component", json!({"paths":[part]}));
        let id: u64 = inserted["inserted"].as_str().unwrap().parse().unwrap();
        let bottom = json!({"component":id,"feature":"Boss-Extrude1","generator":"start_cap"});
        s.call(
            "assembly_mate_distance",
            json!({"name":name,"a":top,"b":bottom,"distance":distance,"alignment":"opposed"}),
        );
    }
    s.call("assembly_mate_controller", json!({"action":"set","mates":["D1","D2"]}));
    s.call("assembly_mate_controller", json!({"action":"save","position":"Low"}));
    s.call("assembly_mate_controller", json!({"action":"apply","values":[30,40]}));
    if browser_fixtures.is_some() {
        s.call("assembly_save", json!({"path":s.path("controller-rig.dwasm")}));
    }
    apply(&mut s.state, MateAction::ControllerAnimate("Low".into()));
    assert!(s.state.assembly.session.as_mut().unwrap().animate().unwrap());
    s.state.assembly.mate.controller_mates = "D2, D1".into();
    apply(&mut s.state, MateAction::ControllerSet);
    let session = s.state.assembly.session.as_mut().unwrap();
    let animation = session.animation.as_mut().unwrap();
    animation.seconds = 4.0;
    animation.started = web_time::Instant::now() - Duration::from_secs(3);
    // A window that fell behind goes on frame by frame.
    while session.animation.as_ref().unwrap().shown < 2.0 - 1e-9 {
        assert!(session.animate().unwrap());
    }
    let shown = soliddraft_app::assembly::shown(&s.state);
    assert!((shown["components"][1]["translation"][2].as_f64().unwrap() - 26.0).abs() < 0.1, "{shown}");
    assert!((shown["components"][2]["translation"][2].as_f64().unwrap() - 36.0).abs() < 0.1, "{shown}");
    let session = s.state.assembly.session.as_mut().unwrap();
    session.animation.as_mut().unwrap().started = web_time::Instant::now() - Duration::from_secs(5);
    while session.animate().unwrap() {}
    let values = soliddraft_assembly::controller_values(&session.doc);
    assert_eq!((values["D1"], values["D2"]), (10.0, 20.0));

    s.call("assembly_mate_controller", json!({"action":"apply","values":[40,30]}));
    apply(&mut s.state, MateAction::ControllerAnimate("Low".into()));
    s.call("assembly_mate_controller", json!({"action":"apply","values":[35,25]}));
    let session = s.state.assembly.session.as_mut().unwrap();
    assert!(!session.animate().unwrap());
    let values = soliddraft_assembly::controller_values(&session.doc);
    assert_eq!((values["D1"], values["D2"]), (25.0, 35.0));
    if browser_fixtures.is_none() {
        std::fs::remove_dir_all(s.dir).unwrap();
    }
}

#[test]
fn datum_offset_survives_dimension_edits_and_save_reopen() {
    let mut s = offset_session();
    s.dir = s.dir.join(format!("soliddraft-datum-offset-{}", std::process::id()));
    std::fs::create_dir_all(&s.dir).unwrap();
    s.call(
        "sketch",
        json!({
            "plane": "front", "offset": -6,
            "shapes": [{"shape": "circle", "center": [30, 6, 18], "diameter": 6}]
        }),
    );
    s.call("extrude", json!({"sketch": "Sketch1", "depth": 7, "flip": false}));
    let mass = s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap();
    assert!((mass.volume - 63.0 * std::f64::consts::PI).abs() < 0.005);
    assert!((mass.centroid.y - 2.5).abs() < 1e-6);

    s.call("edit_dimension", json!({"sketch": "Sketch1", "dimension": 1, "value": 8}));
    let path = s.path("offset.dwprt");
    s.call("save", json!({"path": path}));
    s.call("new_part", json!({}));
    s.call("open", json!({"path": path}));
    s.call("edit_dimension", json!({"sketch": "Sketch1", "dimension": 1, "value": 10}));
    let mass = s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap();
    assert!((mass.volume - 175.0 * std::f64::consts::PI).abs() < 0.005);
    assert!((mass.centroid.x - 30.0).abs() < 1e-6);
    assert!((mass.centroid.y - 2.5).abs() < 1e-6);
    assert!((mass.centroid.z - 18.0).abs() < 1e-6);
    std::fs::remove_dir_all(&s.dir).unwrap();
}

#[test]
fn geometry_sketch_datum_offset_moves_the_solid_along_the_normal() {
    let mut s = offset_session();
    s.call(
        "sketch_geometry",
        json!({
            "plane": "right", "offset": 3,
            "operations": [{"tool": "polygon", "center": {"u": 0, "v": 0},
                            "vertex": {"u": 2, "v": 0}, "sides": 4}]
        }),
    );
    s.call("extrude", json!({"sketch": "Sketch1", "depth": 2, "flip": false}));
    let mass = s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap();
    assert!((mass.volume - 16.0).abs() < 0.005);
    assert!((mass.centroid.x - 4.0).abs() < 1e-6);
    assert!(mass.centroid.y.abs() < 1e-6);
    assert!(mass.centroid.z.abs() < 1e-6);
}

#[test]
fn invalid_datum_offsets_leave_the_part_and_history_unchanged() {
    let mut s = offset_session();
    s.call(
        "sketch",
        json!({"plane": "top", "shapes": [{"shape": "rectangle", "center": [5, 5, 0], "width": 10, "height": 10}]}),
    );
    s.call("extrude", json!({"sketch": "Sketch1", "depth": 5, "flip": false}));
    let before = depths(&s.state);
    let body = s.state.doc.display_body().unwrap();
    for (tool, arguments) in [
        (
            "sketch",
            json!({"plane": "Boss-Extrude1 · End cap", "offset": 1,
                   "shapes": [{"shape": "circle", "center": [5, 5, 5], "diameter": 2}]}),
        ),
        (
            "sketch_geometry",
            json!({"plane": "Boss-Extrude1 · End cap", "offset": soliddraft_app::command_tools::MAX_LENGTH_MM + 1.0,
                   "operations": [{"tool": "polygon", "center": {"u": 0, "v": 0},
                                   "vertex": {"u": 2, "v": 0}, "sides": 4}]}),
        ),
    ] {
        let out = call_checked(
            &mut AppTools { state: &mut s.state },
            tool,
            arguments,
            &Caller::Mcp { client: "test".into() },
        );
        assert!(out.is_error, "{}", out.content);
        assert_eq!(depths(&s.state), before);
        assert_eq!(s.state.doc.display_body(), Some(body));
    }
}

#[test]
fn face_offsets_follow_the_normal_and_upstream_edits() {
    for (face, offset, z, depth, removed, edited_z) in [
        ("End cap", 3.0, 8.0, 5.0, 32.0, 10.0),
        ("End cap", -2.0, 3.0, 1.0, 16.0, 5.0),
        ("Start cap", 2.0, -2.0, 4.0, 32.0, -2.0),
    ] {
        let mut s = offset_session();
        s.call(
            "sketch",
            json!({"plane":"top", "shapes":[
                {"shape":"rectangle", "center":[5,5,0], "width":10, "height":10}
            ]}),
        );
        s.call("extrude", json!({"sketch":"Sketch1", "depth":5, "flip":false}));
        s.call(
            "sketch",
            json!({"plane":format!("Boss-Extrude1 · {face}"), "offset":offset, "shapes":[
                {"shape":"rectangle", "center":[5,5,z], "width":4, "height":4}
            ]}),
        );
        let saved: Value = serde_json::from_str(&s.state.doc.model().part_json()).unwrap();
        assert_eq!(saved["features"][2]["kind"]["plane"]["on"], "face_offset");
        assert_eq!(saved["features"][2]["kind"]["plane"]["offset"], offset);
        s.call("cut", json!({"sketch":"Sketch2", "depth":depth, "through_all":false, "flip":false}));
        let volume =
            || s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap().volume.without_mark();
        assert!((volume() - (500.0 - removed)).abs() < 0.005);
        s.call("edit_extrude", json!({"feature":"Boss-Extrude1", "depth":7, "flip":false}));
        let sketch = s.state.doc.features.iter().find(|f| f.name == "Sketch2").unwrap();
        assert!((sketch.plane.unwrap().origin.z - edited_z).abs() < 1e-9);
        s.call("undo", json!({}));
        let sketch = s.state.doc.features.iter().find(|f| f.name == "Sketch2").unwrap();
        assert!((sketch.plane.unwrap().origin.z - z).abs() < 1e-9);
        s.call("redo", json!({}));
        let sketch = s.state.doc.features.iter().find(|f| f.name == "Sketch2").unwrap();
        assert!((sketch.plane.unwrap().origin.z - edited_z).abs() < 1e-9);
        let bytes = s.state.doc.model().to_bytes().unwrap();
        let model = soliddraft_model::Document::from_bytes(&bytes, s.state.doc.kernel().clone()).unwrap();
        let reopened = soliddraft_app::document::Document::from_model(model);
        let sketch = reopened.features.iter().find(|f| f.name == "Sketch2").unwrap();
        assert!((sketch.plane.unwrap().origin.z - edited_z).abs() < 1e-9);
    }
}

#[test]
fn geometry_sketch_face_offset_uses_local_coordinates() {
    let mut s = offset_session();
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[
            {"shape":"rectangle", "center":[5,5,0], "width":10, "height":10}
        ]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":5, "flip":false}));
    s.call(
        "sketch_geometry",
        json!({"plane":"Boss-Extrude1 · End cap", "offset":3,
        "operations":[{"tool":"polygon", "center":{"u":5,"v":5},
                       "vertex":{"u":7,"v":5},"sides":4}]}),
    );
    s.call("cut", json!({"sketch":"Sketch2", "depth":5, "through_all":false, "flip":false}));
    let mass = s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap();
    assert!((mass.volume - 484.0).abs() < 0.005);
}

#[test]
fn repairing_a_face_offset_preserves_its_distance() {
    use soliddraft_app::document::{Command, EntityRef, FeatureStatus, SketchPlane};

    let mut s = offset_session();
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[
            {"shape":"rectangle", "center":[5,5,0], "width":10, "height":10}
        ]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":5, "flip":false}));
    s.call(
        "sketch",
        json!({"plane":"Boss-Extrude1 · End cap", "shapes":[
            {"shape":"rectangle", "center":[5,5,5], "width":4, "height":4}
        ]}),
    );
    s.call("extrude", json!({"sketch":"Sketch2", "depth":3, "flip":false}));
    s.call(
        "sketch_geometry",
        json!({"plane":"Boss-Extrude2 · End cap", "offset":2,
        "operations":[{"tool":"polygon", "center":{"u":5,"v":5},
                       "vertex":{"u":6,"v":5},"sides":4}]}),
    );
    let doc = &mut s.state.doc;
    let boss = doc.features.iter().find(|f| f.name == "Boss-Extrude2").unwrap().id;
    let sketch = doc.features.iter().find(|f| f.name == "Sketch3").unwrap().id;
    doc.apply(Command::Suppress { id: boss, suppressed: true }).unwrap();
    assert!(matches!(doc.feature(sketch).unwrap().status, FeatureStatus::NeedsRepair(_)));
    let top = doc.faces.iter().find(|f| f.label == "End cap").unwrap().id;
    let replacement = EntityRef::Face(doc.face_ref(top).unwrap());
    doc.apply(Command::Repair { id: sketch, index: 0, replacement }).unwrap();
    assert_eq!(doc.feature(sketch).unwrap().status, FeatureStatus::Ok);
    assert_eq!(doc.feature(sketch).unwrap().plane.unwrap().origin.z, 7.0);
    let soliddraft_app::document::FeatureKind::Sketch(s) = &doc.feature(sketch).unwrap().kind else { panic!() };
    assert!(matches!(s.plane, SketchPlane::FaceOffset { offset: 2.0, .. }));
    doc.undo().unwrap();
    assert!(matches!(doc.feature(sketch).unwrap().status, FeatureStatus::NeedsRepair(_)));
    doc.redo().unwrap();
    assert_eq!(doc.feature(sketch).unwrap().plane.unwrap().origin.z, 7.0);
}

#[test]
fn reference_planes_follow_edits_renames_visibility_and_reopening() {
    use soliddraft_app::document::{Command, FeatureKind, FeatureStatus, Selection, ViewItem};
    use soliddraft_app::tree_visibility;
    let mut s = offset_session();
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[{"shape":"rectangle", "center":[5,5,0], "width":10, "height":10}]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":5, "flip":false}));
    s.call("reference_plane", json!({"plane":"Boss-Extrude1 · End cap", "offset":3}));
    s.call("reference_plane", json!({"plane":"Plane1", "offset":-2}));
    s.call("sketch_geometry", json!({"plane":"Plane2", "operations":[{"tool":"polygon", "center":{"u":5,"v":5}, "vertex":{"u":6,"v":5},"sides":4}]}));
    let plane1 = s.state.doc.features.iter().find(|f| f.name == "Plane1").unwrap().id;
    let plane2 = s.state.doc.features.iter().find(|f| f.name == "Plane2").unwrap().id;
    let sketch = s.state.doc.features.iter().find(|f| f.name == "Sketch2").unwrap().id;
    let z = |s: &Session, id| s.state.doc.feature(id).unwrap().plane.unwrap().origin.z;
    assert_eq!(z(&s, plane1), 8.0);
    assert_eq!(z(&s, sketch), 6.0);
    s.call("edit_extrude", json!({"feature":"Boss-Extrude1", "depth":7, "flip":false}));
    assert_eq!(z(&s, sketch), 8.0);
    s.call("rename", json!({"feature":"Plane1", "name":"Upper plane"}));
    assert_eq!(z(&s, sketch), 8.0);
    s.call("edit_reference_plane", json!({"feature":"Upper plane", "plane":"Boss-Extrude1 · End cap", "offset":4}));
    assert_eq!(z(&s, sketch), 9.0);
    s.call("undo", json!({}));
    assert_eq!(z(&s, sketch), 8.0);
    s.call("redo", json!({}));
    assert_eq!(z(&s, sketch), 9.0);
    s.state.doc.selection = Some(Selection::Feature(plane2));
    tree_visibility::toggle(&mut s.state, ViewItem::Feature(plane2));
    assert!(!tree_visibility::shown(&s.state, ViewItem::Feature(plane2)));
    assert!(tree_visibility::visible(&s.state).body);
    assert!(tree_visibility::shown(&s.state, ViewItem::Feature(plane1)));
    let body = s.state.doc.features.iter().find(|f| f.name == "Boss-Extrude1").unwrap().id;
    s.state.doc.set_view_choice(ViewItem::Feature(body), Some(false));
    tree_visibility::toggle(&mut s.state, ViewItem::Feature(plane2));
    assert!(!tree_visibility::visible(&s.state).body);
    s.state.doc.set_view_choice(ViewItem::Feature(body), None);
    tree_visibility::toggle(&mut s.state, ViewItem::Feature(plane2));
    let bytes = s.state.doc.model().to_bytes().unwrap();
    let model = soliddraft_model::Document::from_bytes(&bytes, s.state.doc.kernel().clone()).unwrap();
    s.state.doc = soliddraft_app::document::Document::from_model(model);
    assert_eq!(s.state.doc.view_choice(ViewItem::Feature(plane2)), Some(false));
    assert_eq!(z(&s, sketch), 9.0);
    assert!(matches!(s.state.doc.feature(plane1).unwrap().kind, FeatureKind::ReferencePlane(_)));
    s.call("suppress", json!({"feature":"Upper plane", "suppressed":true}));
    assert!(matches!(s.state.doc.feature(plane2).unwrap().status, FeatureStatus::NeedsRepair(_)));
    assert!(matches!(s.state.doc.feature(sketch).unwrap().status, FeatureStatus::NeedsRepair(_)));
    s.call("suppress", json!({"feature":"Upper plane", "suppressed":false}));
    assert_eq!(z(&s, sketch), 9.0);
    s.call("suppress", json!({"feature":"Plane2", "suppressed":true}));
    s.state
        .doc
        .apply(Command::Repair {
            id: sketch,
            index: 0,
            replacement: soliddraft_app::document::EntityRef::Plane {
                plane: soliddraft_model::SketchPlane::Feature {
                    feature: soliddraft_model::FeatureId(plane1 as u32),
                    offset: 0.0,
                },
                label: "Upper plane".into(),
            },
        })
        .unwrap();
    assert_eq!(z(&s, sketch), 11.0);
    s.call("undo", json!({}));
    assert!(matches!(s.state.doc.feature(sketch).unwrap().status, FeatureStatus::NeedsRepair(_)));
    s.call("suppress", json!({"feature":"Plane2", "suppressed":false}));
    s.state.doc.apply(Command::DeleteFeature(plane1)).unwrap();
    assert!(matches!(s.state.doc.feature(plane2).unwrap().status, FeatureStatus::NeedsRepair(_)));
    assert!(s.state.doc.feature(plane2).unwrap().plane.is_none());
    s.state
        .doc
        .apply(Command::Repair {
            id: plane2,
            index: 0,
            replacement: soliddraft_app::document::EntityRef::Plane {
                plane: soliddraft_model::SketchPlane::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 0.0 },
                label: "Top plane".into(),
            },
        })
        .unwrap();
    assert_eq!(z(&s, sketch), -2.0);
    s.call("undo", json!({}));
    assert!(matches!(s.state.doc.feature(plane2).unwrap().status, FeatureStatus::NeedsRepair(_)));
    s.call("redo", json!({}));
    assert_eq!(z(&s, sketch), -2.0);
    s.call("undo", json!({}));
    assert!(matches!(s.state.doc.feature(plane2).unwrap().status, FeatureStatus::NeedsRepair(_)));
    s.call("undo", json!({}));
    assert_eq!(z(&s, sketch), 9.0);
}

#[test]
fn reference_planes_drive_mirrors_and_reject_invalid_sources() {
    let mut s = offset_session();
    s.call(
        "sketch",
        json!({"plane":"top", "shapes":[{"shape":"rectangle", "center":[5,5,0], "width":10, "height":10}]}),
    );
    s.call("extrude", json!({"sketch":"Sketch1", "depth":5, "flip":false}));
    s.call("reference_plane", json!({"plane":"right", "offset":10}));
    s.call("mirror", json!({"plane":"Plane1", "keep_original":false}));
    let mass = |s: &Session| s.state.doc.kernel().mass_properties(s.state.doc.display_body().unwrap()).unwrap();
    assert!((mass(&s).centroid.x - 15.0).abs() < 1e-6);
    s.call("edit_reference_plane", json!({"feature":"Plane1", "plane":"right", "offset":12}));
    assert!((mass(&s).centroid.x - 19.0).abs() < 1e-6);
    for arguments in [
        json!({"feature":"Plane1", "plane":"Plane1", "offset":1}),
        json!({"feature":"Plane1", "plane":"right", "offset":1e10}),
        json!({"feature":"Plane1", "plane":"missing", "offset":1}),
    ] {
        let before = depths(&s.state);
        let bytes = s.state.doc.model().part_json();
        let out = call_checked(
            &mut AppTools { state: &mut s.state },
            "edit_reference_plane",
            arguments,
            &Caller::Mcp { client: "test".into() },
        );
        assert!(out.is_error, "{}", out.content);
        assert_eq!(before, depths(&s.state));
        assert_eq!(bytes, s.state.doc.model().part_json());
    }
    let plane = s.state.doc.features.iter().find(|f| f.name == "Plane1").unwrap().id;
    let before = depths(&s.state);
    let bytes = s.state.doc.model().part_json();
    let invalid = s.state.doc.apply(soliddraft_app::document::Command::EditFeature {
        id: plane,
        kind: soliddraft_app::document::FeatureKind::ReferencePlane(soliddraft_model::SketchPlane::Feature {
            feature: soliddraft_model::FeatureId(999_999),
            offset: 0.0,
        }),
    });
    assert!(invalid.is_err());
    assert_eq!(before, depths(&s.state));
    assert_eq!(bytes, s.state.doc.model().part_json());
    let mirror = s.state.doc.features.iter().find(|f| f.name == "Mirror1").unwrap().id;
    s.state.doc.apply(soliddraft_app::document::Command::DeleteFeature(plane)).unwrap();
    assert!(matches!(
        s.state.doc.feature(mirror).unwrap().status,
        soliddraft_app::document::FeatureStatus::NeedsRepair(_)
    ));
    s.state
        .doc
        .apply(soliddraft_app::document::Command::Repair {
            id: mirror,
            index: 0,
            replacement: soliddraft_app::document::EntityRef::Plane {
                plane: soliddraft_model::SketchPlane::Datum { datum: soliddraft_model::DatumPlane::Right, offset: 0.0 },
                label: "Right plane".into(),
            },
        })
        .unwrap();
    assert!((mass(&s).centroid.x + 5.0).abs() < 1e-6);
    s.call("undo", json!({}));
    assert!(matches!(
        s.state.doc.feature(mirror).unwrap().status,
        soliddraft_app::document::FeatureStatus::NeedsRepair(_)
    ));
    s.call("redo", json!({}));
    assert!((mass(&s).centroid.x + 5.0).abs() < 1e-6);
    s.call("undo", json!({}));
    s.call("undo", json!({}));
    assert!((mass(&s).centroid.x - 19.0).abs() < 1e-6);
}

#[test]
fn reference_planes_reserve_origin_plane_aliases() {
    let mut s = offset_session();
    s.call("rename_plane", json!({"plane":"top", "name":"Plane1 plane"}));
    s.call("reference_plane", json!({"plane":"front", "offset":-6}));
    assert_eq!(s.state.doc.features[0].name, "Plane2");
    s.call("sketch_geometry", json!({"plane":"Plane2", "operations":[{"tool":"polygon", "center":{"u":0,"v":0}, "vertex":{"u":1,"v":0},"sides":4}]}));
    assert_eq!(s.state.doc.features[1].plane.unwrap().origin.y, 6.0);
    let out = call_checked(
        &mut AppTools { state: &mut s.state },
        "rename",
        json!({"feature":"Plane2","name":"Top plane"}),
        &Caller::Mcp { client: "test".into() },
    );
    assert!(out.is_error, "{}", out.content);
    assert_eq!(s.state.doc.features[0].name, "Plane2");
}

#[test]
fn reference_planes_repair_messages_follow_suppressed_source_renames() {
    let mut s = offset_session();
    s.call("reference_plane", json!({"plane":"top", "offset":3}));
    s.call("reference_plane", json!({"plane":"Plane1", "offset":2}));
    s.call("suppress", json!({"feature":"Plane1", "suppressed":true}));
    let before = s.call("feature", json!({"name":"Plane2"}));
    assert!(before["status"].as_str().unwrap().contains("Plane1"), "{before}");
    s.call("rename", json!({"feature":"Plane1", "name":"Raised plane"}));
    let after = s.call("feature", json!({"name":"Plane2"}));
    assert_eq!(after["status"], "needs repair: Raised plane no longer resolves");
    let id = s.state.doc.features.iter().find(|f| f.name == "Plane2").unwrap().id;
    assert!(
        matches!(s.state.doc.model().status(soliddraft_model::FeatureId(id as u32)), Some(soliddraft_model::FeatureStatus::RepairNeeded(items)) if items[0].message.contains("Raised plane"))
    );
}

#[test]
fn canonical_drawing_commands_keep_the_linked_part() {
    use soliddraft_app::drawing::{self, NewDrawing};
    use soliddraft_drawing::{AlignAxis, Break, Command, HalfSection};
    use soliddraft_kernel_api::Vec3;
    let mut state = AppState::new(board_bracket());
    state.drawing.session = Some(drawing::create_drawing(&state, &NewDrawing::new()).unwrap());
    let before = state.drawing.session.as_ref().unwrap().doc.drawing.clone();
    let original = state.doc.model().id();
    state.doc = board_bracket();
    assert_ne!(state.doc.model().id(), original);
    let front = before.sheets[0].views[0].id;
    let caller = Caller::Mcp { client: "drawing-parts".into() };
    for command in [
        Command::SetViewBreaks {
            view: front,
            breaks: vec![Break {
                from: Vec3::new(30.0, 0.0, 0.0),
                to: Vec3::new(70.0, 0.0, 0.0),
                axis: AlignAxis::Horizontal,
            }],
        },
        Command::SetHalfSection {
            view: front,
            half: Some(HalfSection { axis: [Vec3::new(0.0, 45.0, 5.0), Vec3::new(120.0, 45.0, 5.0)], flip: false }),
        },
    ] {
        let input = json!({"op": "execute", "command": command}).to_string();
        let result = call_checked(
            &mut AppTools { state: &mut state },
            "drawing_command",
            json!({"command_json": input}),
            &caller,
        );
        assert!(
            result.is_error && result.content.contains("The open part is not the one this drawing shows"),
            "{}",
            result.content
        );
        assert_eq!(state.drawing.session.as_ref().unwrap().doc.drawing, before);
    }
}

/// A coarsely drawn disc imported beside exact bodies. Each face's numbers come from the
/// real face and are marked by the face's own body, in Details and to the assistant.
#[test]
fn an_imported_faces_numbers_are_measured_and_marked_by_its_own_body() {
    use soliddraft_app::document::{Command, ExtrudeParams, Selection};
    use soliddraft_kernel_api::{Extrude, Kernel, OpTag, Plane, Profile, StepOptions};

    let dir = std::env::temp_dir().join(format!("soliddraft-face-numbers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // One rim vertex 0.1 mm off its rim opens within tolerances and draws with long chords.
    let kernel = soliddraft_kernel_catallax::CatallaxKernel::new();
    let circle = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
    let profile = kernel.create_body_from_profile(&OpTag::new("p"), &circle).unwrap().body;
    let extrude = Extrude { distance: 6.0, direction: None };
    let exact = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
    let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
    let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
    assert_ne!(moved, step);
    std::fs::write(dir.join("disc.step"), moved).unwrap();

    let mut s = Session { state: AppState::new(board_bracket()), ran: BTreeSet::new(), dir: dir.clone() };
    s.call("new_part", json!({}));
    let source = s.path("disc.step");
    let preview = s.call("preview_import", json!({"path": source}));
    s.call("import_step", json!({"path": source, "preview_token": preview["token"]}));

    // The proposal reads the active body's volume, here the disc's.
    s.call("mass_properties", json!({"name": "Import1"}));
    let lines = json!([{ "op": "set_value", "name": "spare", "expression": "1" }]);
    let proposal = s.call("propose", json!({ "summary": "A spare value", "commands": lines }));
    assert!(proposal.to_string().contains("volume_after_mm3 are estimates"), "{proposal}");

    // An exact body of its own, active beside the imported one.
    let block = ExtrudeParams { merge: false, ..Default::default() };
    s.state.doc.apply(Command::AddExtrude { params: block, via_assistant: false }).unwrap();
    let rows = |s: &Session, imported: bool| -> Vec<(String, String)> {
        let doc = &s.state.doc;
        let faces = doc.faces.iter().filter(|face| face.imported_key.is_some() == imported);
        let details = faces.map(|face| doc.describe(Selection::Face(face.id)).unwrap().details);
        details.flatten().filter(|(key, _)| key == "Area" || key == "Centroid").collect()
    };
    let disc = rows(&s, true);
    assert!(disc.iter().any(|(_, value)| value == "377.0 mm² (estimate)"), "{disc:?}");
    assert!(disc.iter().all(|(_, value)| value.ends_with("(estimate)")), "{disc:?}");
    let block = rows(&s, false);
    assert!(!block.is_empty() && block.iter().all(|(_, value)| !value.contains("estimate")), "{block:?}");

    for feature in s.state.doc.features.iter().map(|f| (f.name.clone(), f.name == "Import1")).collect::<Vec<_>>() {
        let answered = s.call("feature", json!({ "name": feature.0 }));
        for face in answered["faces"].as_array().into_iter().flatten() {
            assert_eq!(face["estimate"].is_string(), feature.1, "{answered}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A plate with 12 rows of 12 holes. A mesh proved over all its faces takes more work than
/// a display may spend, so its faces were once unknown and the saved part opened empty.
#[test]
fn a_plate_with_many_holes_opens_with_its_body() {
    let dir = std::env::temp_dir().join(format!("soliddraft-many-holes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let empty = || AppState::new(soliddraft_app::document::Document::new("Plate", soliddraft_app::startup::kernel()));
    let mut s = Session { state: empty(), ran: BTreeSet::new(), dir: dir.clone() };
    let mut shapes = vec![json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 125, "height": 125 })];
    shapes.extend(
        (0..144).map(
            |i| json!({ "shape": "circle", "center": [10 * (i % 12) - 55, 10 * (i / 12) - 55, 0], "diameter": 5 }),
        ),
    );
    s.call("sketch", json!({ "plane": "top", "shapes": shapes }));
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 8, "flip": false }));
    let path = s.path("plate.dwprt");
    s.call("save", json!({ "path": path }));

    let mut s = Session { state: empty(), ran: BTreeSet::new(), dir: dir.clone() };
    s.call("open", json!({ "path": path }));
    let doc = &s.state.doc;
    let body = doc.display_body().expect("the opened part has its body");
    assert_eq!(doc.display_failure(), None);
    assert_eq!(doc.faces.len(), 150);
    assert!(doc.triangle_count() > 0, "nothing is drawn");
    let volume = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
    let expected = 8.0 * (125.0 * 125.0 - 144.0 * std::f64::consts::PI * 2.5 * 2.5);
    assert!((volume - expected).abs() < 1e-6 * expected, "{volume}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A simulator on the live link turns a hinge by its id, reads the pose back and leaves
/// the assembly as it was; a web page's request gets nothing.
#[test]
fn the_live_link_shows_a_simulators_pose_and_leaves_the_assembly_alone() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("soliddraft-live-link-{}", DocumentId::new()));
    let mut s = offset_session();
    s.dir = dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    s.call("sketch", json!({ "plane": "top", "shapes": [{ "shape": "circle", "center": [5, 0, 0], "diameter": 8 }] }));
    s.call("extrude", json!({ "sketch": "Sketch1", "depth": 30, "flip": false }));
    let pin = s.path("pin.dwprt");
    s.call("save", json!({ "path": pin }));
    let made = s.call("make_assembly", json!({}));
    let first: u64 = made["assembly"]["components"][0]["path"].as_str().unwrap().parse().unwrap();
    s.call("assembly_mate_origin", json!({ "name": "Fixed", "component": first, "align_axes": true }));
    let second = s.call("insert_component", json!({ "paths": [pin] }));
    let second: u64 = second["inserted"].as_str().unwrap().parse().unwrap();
    let shaft = |c: u64| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side" });
    let cap = |c: u64, end: &str| json!({ "component": c, "feature": "Boss-Extrude1", "generator": end });
    let hinge = json!({
        "name": "H",
        "axes": [shaft(first), shaft(second)],
        "planes": [cap(first, "end_cap"), cap(second, "start_cap")],
        "plane_alignment": "opposed",
    });
    s.call("assembly_mate_hinge", hinge);

    // Where the viewport draws the parts, and where the assembly has them.
    let places = |s: &Session| s.state.assembly.session.as_ref().unwrap().doc.table().worlds().to_vec();
    let accepted = |s: &Session| s.state.assembly.session.as_ref().unwrap().doc.accepted_worlds().into_owned();
    let (rest, before) = (places(&s), depths(&s.state));
    // Where the tools say the parts are placed.
    let written = |s: &mut Session| {
        let listed = s.call("assembly_robot", json!({}))["assembly"]["components"].clone();
        let of = |key: &str| listed.as_array().unwrap().iter().map(|c| c[key].clone()).collect::<Vec<_>>();
        (of("translation"), of("rotation"))
    };
    let as_built = written(&mut s);
    s.state.set_live_link(true, None).unwrap();
    let address = s.state.live_link.as_ref().unwrap().address();
    assert!(address.ip().is_loopback());

    // The simulator sends a line only when the test hands it one, so what the test sees
    // between two lines is what the first of them left.
    let (say, said) = channel::<Value>();
    let (told, heard) = channel::<Value>();
    let simulator = std::thread::spawn(move || {
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        for line in said {
            writeln!(writer, "{line}").unwrap();
            let mut answer = String::new();
            reader.read_line(&mut answer).unwrap();
            told.send(serde_json::from_str::<Value>(&answer).unwrap()).unwrap();
        }
    });
    let ask = |s: &mut Session, line: Value| {
        say.send(line).unwrap();
        loop {
            s.state.service_live_link();
            if let Ok(answer) = heard.recv_timeout(Duration::from_millis(5)) {
                break answer;
            }
            assert!(!simulator.is_finished(), "the simulator stopped");
        }
    };
    let robot = ask(&mut s, json!({ "op": "robot" }));
    assert_eq!(robot["links"].as_array().unwrap().len(), 3, "{robot}");
    let joint = robot["joints"].as_array().unwrap().iter().find(|j| j["motion"] == "turning").unwrap().clone();
    assert_eq!(joint["position"], json!([0.0]), "{robot}");
    let id = joint["id"].as_str().unwrap().to_owned();
    let refused = ask(&mut s, json!({ "op": "move", "joints": { "joint:99~100": 1.0 } }));
    assert!(refused["error"].as_str().unwrap().contains("no joint"), "{refused}");
    assert_eq!(places(&s), rest);
    let moved = ask(&mut s, json!({ "op": "move", "joints": { id: 1.0 } }));
    // The link has turned one radian from where the assembly has it.
    let child = joint["child"].as_str().unwrap();
    let link = robot["links"].as_array().unwrap().iter().find(|l| l["id"] == child).unwrap();
    let turned = (0..4).map(|i| {
        link["pose"]["rotation"][i].as_f64().unwrap() * moved["links"][child]["rotation"][i].as_f64().unwrap()
    });
    let angle = 2.0 * turned.sum::<f64>().abs().min(1.0).acos();
    assert!((angle - 1.0).abs() < 1e-6, "{angle} {robot} {moved}");
    assert_ne!(places(&s), rest, "the pose is not shown");
    assert_eq!((accepted(&s), depths(&s.state)), (rest.clone(), before));
    assert_eq!(written(&mut s), as_built);
    assert_ne!(places(&s), rest, "the pose is still shown");

    // Hanging up.
    drop(say);
    simulator.join().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while places(&s) != rest {
        s.state.service_live_link();
        assert!(std::time::Instant::now() < deadline, "the assembled positions did not come back");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(depths(&s.state), before);

    let mut page = TcpStream::connect(address).unwrap();
    page.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(page, "POST / HTTP/1.1\r\nHost: x\r\n\r\n{{\"op\":\"robot\"}}\n").unwrap();
    let mut answer = Vec::new();
    // Closed at once with nothing said: an end of the stream, or a reset.
    if let Err(e) = page.read_to_end(&mut answer) {
        assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "the connection stays open: {e}");
    }
    assert!(answer.is_empty(), "{answer:?}");
    s.state.set_live_link(false, None).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
