//! V6 batch 1 through the production command route: the flat assembly of the design report
//! (base A, pin B, C and F) is built by MCP calls, formed into `modules/pack.dwasm`, saved
//! and reopened. File bytes are compared by hash, which the scenario runner cannot do.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

struct Rig {
    state: AppState,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn side(component: u64, normal: [f64; 3]) -> Value {
    json!({ "component": component, "feature": "Boss-Extrude1", "generator": "side", "normal": normal })
}

fn cap(component: u64, generator: &str) -> Value {
    json!({ "component": component, "feature": "Boss-Extrude1", "generator": generator })
}

fn sha(path: &Path) -> String {
    soliddraft_document::ContentHash::of_bytes(&std::fs::read(path).unwrap()).to_string()
}

impl Rig {
    fn call(&mut self, name: &str, arguments: Value) -> Result<Value, Value> {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, arguments, &caller);
        let text: Value = serde_json::from_str(&out.content).unwrap_or(Value::String(out.content.clone()));
        if out.is_error { Err(text) } else { Ok(text) }
    }

    fn ok(&mut self, name: &str, arguments: Value) -> Value {
        self.call(name, arguments.clone()).unwrap_or_else(|e| panic!("{name} {arguments}: {e}"))
    }

    fn assembly(&mut self) -> Value {
        self.ok("model_summary", json!({}))["assembly"].clone()
    }

    fn part(&mut self, file: &Path, width: f64, height: f64, depth: f64) {
        let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": height });
        self.ok("sketch", json!({ "plane": "top", "shapes": [shape] }));
        self.ok("extrude", json!({ "sketch": "Sketch1", "depth": depth, "flip": false }));
        self.ok("save", json!({ "path": file }));
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join("work").join(name)
    }

    fn form(&self) -> Value {
        json!({ "paths": ["4", "5", "6"], "path": self.file("modules/pack.dwasm"), "origin": "4" })
    }
}

/// Steps 1 to 23: the flat root T0, saved, with F selected as its insertion left it.
fn flat(name: &str) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-subassembly-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("work/parts")).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut r = Rig { state: AppState::new(soliddraft_app::startup::new_document()), dir };
    let work = r.dir.join("work");
    build(&mut r, &work);
    r
}

/// Builds and saves the flat root T0 and its parts in `work`.
fn build(r: &mut Rig, work: &Path) {
    let (base, pin, root) = (work.join("parts/base.dwprt"), work.join("parts/pin.dwprt"), work.join("root.dwasm"));
    r.ok("new_part", json!({}));
    r.part(&base, 40.0, 30.0, 10.0);
    r.ok("make_assembly", json!({}));
    r.ok("assembly_save", json!({ "path": root }));
    r.ok("new_part", json!({}));
    r.part(&pin, 20.0, 10.0, 6.0);
    r.ok("show_assembly", json!({}));
    for (t, q) in [([10, 10, 22], [0, 0, 0, 1]), ([10, 10, 31], [0, 0, 0, 1]), ([60, -20, 7], [0, 0, 1, 0])] {
        r.ok("insert_component", json!({ "paths": [pin], "placement": { "translation": t, "rotation": q } }));
    }
    r.ok("assembly_mate_origin", json!({ "name": "O", "component": 2, "align_axes": true }));
    let (x, y) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let mates = [
        ("Xab", side(2, x), side(4, x), "0 mm", "aligned"),
        ("Yab", side(2, y), side(4, y), "0 mm", "aligned"),
        ("Zab", cap(2, "end_cap"), cap(4, "start_cap"), "12 mm", "opposed"),
        ("Xbc", side(4, x), side(5, x), "0 mm", "aligned"),
        ("Ybc", side(4, y), side(5, y), "0 mm", "aligned"),
        ("Zbc", cap(4, "end_cap"), cap(5, "start_cap"), "3 mm", "opposed"),
    ];
    for (name, a, b, d, alignment) in mates {
        let arguments = json!({ "name": name, "a": a, "b": b, "distance": d, "alignment": alignment });
        r.ok("assembly_mate_distance", arguments);
    }
    r.ok("assembly_set_value", json!({ "name": "gap", "expression": "12 mm" }));
    r.ok("assembly_drive_mate", json!({ "mate": "Zab", "parameter": "distance", "expression": "gap" }));
    r.ok("assembly_save", json!({ "path": root }));
}

/// The world translation of the occurrence at `path`.
fn at(assembly: &Value, path: &str) -> Value {
    assembly["occurrences"][path]["world"]["translation"].clone()
}

/// Steps 24 and 27 to 29: Form changes the open root and writes only the new file; the
/// selection follows F; saving writes the root; both files reopen as formed.
#[test]
fn form_publishes_one_new_file_and_changes_the_root_in_memory() {
    let mut r = flat("form");
    let (root, base, pin, pack) =
        (r.file("root.dwasm"), r.file("parts/base.dwprt"), r.file("parts/pin.dwprt"), r.file("modules/pack.dwasm"));
    let t0 = r.assembly();
    let hashes = (sha(&root), sha(&base), sha(&pin));

    let formed = r.ok("assembly_form_subassembly", r.form());
    assert_eq!(formed["selected"], "16/6", "F stays selected, at its nested path");
    let assembly = formed["assembly"].clone();
    assert_eq!((sha(&root), sha(&base), sha(&pin)), hashes, "Form writes no file but the new one");
    assert!(pack.is_file());
    assert_eq!(formed["formed"]["migration"]["child_revision"], formed["child"]["revision"]);
    assert_eq!(assembly["undo"], "Form subassembly");
    assert_eq!(assembly["dirty"], true);
    assert_eq!(
        assembly["accepted_state"]["undo"]["depth"],
        t0["accepted_state"]["undo"]["depth"].as_u64().unwrap() + 1
    );
    for (before, after) in [("4", "16/4"), ("5", "16/5"), ("6", "16/6")] {
        assert_eq!(at(&assembly, after), at(&t0, before), "{before} stays where it was");
        assert_eq!(assembly["occurrences"][after]["pinned"], t0["occurrences"][before]["pinned"]);
    }
    assert!(assembly["occurrences"].get("4").is_none());
    assert_eq!(assembly["values"], t0["values"]);
    assert_eq!(assembly["solver"]["remaining_dof"], 0, "the new sub-assembly is rigid");
    assert_eq!(formed["formed"]["status"]["child"]["remaining_dof"], 12);
    let pack_bytes = sha(&pack);

    // A second Form to the same file is refused whole, and keeps what is there.
    r.ok("undo", json!({}));
    let before = r.assembly()["accepted_state"].clone();
    let refused = r.call("assembly_form_subassembly", r.form()).expect_err("the file is taken");
    assert_eq!(
        (refused["refused"].as_str(), refused["cause"].as_str()),
        (Some("destination_exists"), Some("pack.dwasm"))
    );
    assert_eq!(r.assembly()["accepted_state"], before);
    assert_eq!(sha(&pack), pack_bytes);
    r.ok("redo", json!({}));
    assert_eq!(r.assembly()["revision"], assembly["revision"]);
    assert_eq!(sha(&pack), pack_bytes, "redo writes nothing");

    let saved = r.ok("assembly_save", json!({ "path": root }))["assembly"].clone();
    assert_eq!(saved["dirty"], false);
    assert_ne!(sha(&root), hashes.0);
    assert_eq!((sha(&base), sha(&pin), sha(&pack)), (hashes.1.clone(), hashes.2.clone(), pack_bytes.clone()));

    let reopened = r.ok("open", json!({ "path": root }))["assembly"].clone();
    assert_eq!(reopened["accepted_state"]["truth"], saved["accepted_state"]["truth"]);
    assert_eq!(reopened["accepted_state"]["undo"]["depth"], 0);
    for path in ["2", "16/4", "16/5", "16/6"] {
        assert_eq!(at(&reopened, path), at(&saved, path), "{path}");
    }
    assert!(reopened["mates"].as_array().unwrap().iter().all(|m| m["status"] == "ok"), "{}", reopened["mates"]);

    let alone = r.ok("open", json!({ "path": pack }))["assembly"].clone();
    assert_eq!(alone["solver"]["remaining_dof"], 12);
    assert_eq!(at(&alone, "4"), json!([0.0, 0.0, 0.0]));
    assert_eq!(at(&alone, "5"), json!([0.0, 0.0, 9.0]));
    assert_eq!(alone["values"], json!([]));
    assert_eq!((sha(&base), sha(&pin), sha(&pack)), (hashes.1, hashes.2, pack_bytes));
}

/// Steps 31 to 46: a part edit reaches the root only through the sub-assembly. The root's
/// Update leaves the nested part alone and says so; the new file accepts it and is saved;
/// then the root accepts the new file. No Update writes a file, and each file is written
/// only by its own Save.
#[test]
fn a_part_edit_reaches_the_root_through_its_sub_assembly() {
    let mut r = flat("update");
    let (root, pin, pack) = (r.file("root.dwasm"), r.file("parts/pin.dwprt"), r.file("modules/pack.dwasm"));
    r.ok("assembly_form_subassembly", r.form());
    r.ok("assembly_save", json!({ "path": root }));
    let (t1, s0) = (sha(&root), sha(&pack));

    r.ok("open", json!({ "path": pin }));
    r.ok("edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 8, "flip": false }));
    r.ok("save", json!({ "path": pin }));
    assert_eq!((sha(&root), sha(&pack)), (t1.clone(), s0.clone()), "a part save writes no assembly");

    r.ok("open", json!({ "path": root }));
    let first = r.ok("assembly_update", json!({}));
    assert_eq!(first["updated"], 0);
    let holders: Vec<&str> =
        first["nested_newer"].as_array().unwrap().iter().map(|n| n["holder"].as_str().unwrap()).collect();
    assert_eq!(holders, ["16", "16", "16"], "the root names the sub-assembly that must update first");
    assert_eq!(first["assembly"]["accepted_state"]["undo"]["depth"], 0, "nothing was accepted");
    assert_eq!(at(&first["assembly"], "16/5"), json!([10.0, 10.0, 31.0]));
    assert_eq!(sha(&root), t1);

    r.ok("open", json!({ "path": pack }));
    let child = r.ok("assembly_update", json!({}))["assembly"].clone();
    assert_eq!(at(&child, "5"), json!([0.0, 0.0, 11.0]));
    assert_eq!((sha(&root), sha(&pack)), (t1.clone(), s0.clone()), "Update writes no file");
    r.ok("assembly_save", json!({ "path": pack }));
    let s1 = sha(&pack);
    assert_ne!(s1, s0);
    assert_eq!(sha(&root), t1, "saving the sub-assembly leaves the root's file alone");

    r.ok("open", json!({ "path": root }));
    let updated = r.ok("assembly_update", json!({}));
    assert_eq!(updated["updated"], 1);
    assert_eq!(updated["nested_newer"], json!([]));
    let assembly = &updated["assembly"];
    assert_eq!(at(assembly, "16/4"), json!([10.0, 10.0, 22.0]));
    assert_eq!(at(assembly, "16/5"), json!([10.0, 10.0, 33.0]));
    assert_eq!(at(assembly, "16/6"), json!([60.0, -20.0, 7.0]));
    assert_eq!(assembly["solver"]["remaining_dof"], 0);
    assert_eq!((sha(&root), sha(&pack)), (t1.clone(), s1.clone()), "Update writes no file");
    r.ok("assembly_save", json!({ "path": root }));
    assert_ne!(sha(&root), t1);
    assert_eq!(sha(&pack), s1, "saving the root leaves the sub-assembly's file alone");
}

/// The same edit seen from the session that keeps the root open: the root is not reopened,
/// so its nested parts' status must be refreshed in place, without accepting, solving or
/// recording anything.
#[test]
fn a_kept_session_sees_a_nested_part_move_on() {
    let mut r = flat("kept");
    let (root, pin) = (r.file("root.dwasm"), r.file("parts/pin.dwprt"));
    r.ok("assembly_form_subassembly", r.form());
    r.ok("assembly_save", json!({ "path": root }));
    let before = r.assembly();
    assert_eq!(before["occurrences"]["16/4"]["status"], "current");

    r.ok("open", json!({ "path": pin }));
    r.ok("edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 8, "flip": false }));
    r.ok("save", json!({ "path": pin }));
    let shown = r.ok("show_assembly", json!({}))["assembly"].clone();
    for path in ["16/4", "16/5", "16/6"] {
        assert_eq!(shown["occurrences"][path]["status"], "newer_available", "{path}");
    }
    assert_eq!(shown["occurrences"]["16"]["status"], "current");
    assert_eq!(shown["accepted_state"], before["accepted_state"], "a status refresh accepts nothing");

    let update = r.ok("assembly_update", json!({}));
    assert_eq!(update["updated"], 0);
    let holders: Vec<&str> =
        update["nested_newer"].as_array().unwrap().iter().map(|n| n["holder"].as_str().unwrap()).collect();
    assert_eq!(holders, ["16", "16", "16"]);
    assert_eq!(update["assembly"]["accepted_state"], before["accepted_state"], "nothing accepted, solved or recorded");
    assert_eq!(at(&update["assembly"], "16/5"), json!([10.0, 10.0, 31.0]));
}

/// N1 over MCP: with the sub-assembly's file gone, the root opens from its copies and its
/// Update is a typed refusal naming the file, changing nothing.
#[test]
fn a_missing_sub_assembly_refuses_update_by_name() {
    let mut r = flat("missing");
    let (root, pack) = (r.file("root.dwasm"), r.file("modules/pack.dwasm"));
    r.ok("assembly_form_subassembly", r.form());
    r.ok("assembly_save", json!({ "path": root }));
    let parked = r.dir.join("holding/pack.dwasm");
    std::fs::create_dir_all(parked.parent().unwrap()).unwrap();
    std::fs::rename(&pack, &parked).unwrap();
    let opened = r.ok("open", json!({ "path": root }))["assembly"].clone();
    assert_eq!(opened["occurrences"]["16"]["status"], "missing");
    assert_eq!(at(&opened, "16/5"), json!([10.0, 10.0, 31.0]), "shown from the root's copies");
    let refusal = r.call("assembly_update", json!({})).expect_err("the sub-assembly is missing");
    assert_eq!(
        (refusal["refused"].as_str(), refusal["cause"].as_str()),
        (Some("missing_reference"), Some("modules/pack.dwasm"))
    );
    assert_eq!(r.assembly()["accepted_state"], opened["accepted_state"]);
    assert!(!pack.exists());
}

/// A Form panel opened on one assembly does not apply to another opened in its place, even
/// one with the same occurrence paths: replacing the open assembly closes the panel, and
/// neither document, its history nor any file changes.
#[test]
fn a_pending_form_does_not_follow_a_different_assembly() {
    use soliddraft_app::subassembly::{FormAction, apply};
    let mut r = flat("switch");
    let other = r.dir.join("other");
    build(&mut r, &other);
    let (a, b) = (r.file("root.dwasm"), other.join("root.dwasm"));
    let (a_bytes, b_bytes) = (sha(&a), sha(&b));
    for route in ["open", "window"] {
        r.ok("open", json!({ "path": a }));
        let s = r.state.assembly.session.as_mut().unwrap();
        s.chosen = ["4", "5", "6"].iter().map(|p| p.parse().unwrap()).collect();
        apply(&mut r.state, FormAction::Open);
        r.state.assembly.form.file = "modules/pack.dwasm".into();
        assert!(r.state.assembly.form.open);

        // B replaces A, by the tool or as File > Open does once it has read B.
        match route {
            "open" => drop(r.ok("open", json!({ "path": b }))),
            _ => {
                let mut doc = soliddraft_assembly::AssemblyDocument::open(&b, Default::default()).unwrap();
                doc.finish_loading();
                let scene = soliddraft_assembly::Scene::new(&mut doc);
                soliddraft_app::assembly::show_opened(&mut r.state, doc, scene);
            }
        }
        let before = r.assembly()["accepted_state"].clone();
        assert!(!r.state.assembly.form.open, "{route}: replacing the assembly closes the panel");
        apply(&mut r.state, FormAction::Apply);
        assert_eq!(r.assembly()["accepted_state"], before, "{route}: B is untouched");
        for root in [&a, &b] {
            assert!(!root.with_file_name("modules").exists(), "{route}: no file was formed beside {}", root.display());
        }
        assert_eq!((sha(&a), sha(&b)), (a_bytes.clone(), b_bytes.clone()), "{route}");
    }
}

/// Parts inside a sub-assembly form into a new sub-assembly inside it. The world poses,
/// mates, values, configurations, hidden override and bill stay true; the container file
/// changes, undo puts it back, and save and reopen keep both.
#[test]
fn parts_inside_a_subassembly_form_into_one_inside_it() {
    let mut r = flat("nested-form");
    let (root, pack) = (r.file("root.dwasm"), r.file("modules/pack.dwasm"));
    r.ok("assembly_form_subassembly", r.form());
    r.ok("assembly_save", json!({ "path": root }));
    assert!(pack.exists());

    let hidden: soliddraft_assembly::OccurrencePath = "16/4".parse().unwrap();
    r.state.assembly.session.as_mut().unwrap().doc.set_hidden(&[hidden], true).unwrap();
    r.ok("assembly_add_configuration", json!({ "name": "Other" }));
    let before = r.assembly();
    let before_truth = before["accepted_state"]["truth"].clone();
    let (root_before, pack_before) = (sha(&root), sha(&pack));
    let poses: Vec<Value> = ["16/4", "16/5", "16/6"].iter().map(|p| at(&before, p)).collect();
    let bill_before = r.ok("assembly_bom", json!({}))["lines"].clone();
    let mass_before = r.ok("assembly_mass_properties", json!({}))["mass_properties"].clone();

    let inner = r.file("modules/inner.dwasm");
    let request = json!({ "paths": ["16/4", "16/5"], "path": inner, "origin": "16/4" });
    let formed = r.ok("assembly_form_subassembly", request.clone());
    let component = formed["formed"]["migration"]["component"].as_u64().unwrap();
    let inner_path = format!("16/{component}");
    let made = r.assembly();
    assert!(inner.is_file(), "the new file is written at Form");
    assert_eq!(sha(&root), root_before, "the root file waits for Save");
    let pack_after = sha(&pack);
    assert_ne!(pack_after, pack_before, "the sub-assembly file holds the new file");

    let moved = [format!("{inner_path}/4"), format!("{inner_path}/5")];
    for (old, new) in ["16/4", "16/5"].iter().zip(&moved) {
        assert_eq!(at(&made, new), at(&before, old), "{old} stays where it was");
        assert!(made["occurrences"].get(*old).is_none(), "{old} moved");
    }
    assert_eq!(at(&made, "16/6"), poses[2], "the part left behind stays");
    assert_eq!(made["solver"]["remaining_dof"], before["solver"]["remaining_dof"]);
    assert_eq!(made["values"], before["values"]);
    let bill_shape = |bill: &Value| -> Vec<Value> {
        bill.as_array()
            .unwrap()
            .iter()
            .map(|l| json!({ "name": l["name"], "part_number": l["part_number"], "quantity": l["quantity"] }))
            .collect()
    };
    assert_eq!(
        bill_shape(&r.ok("assembly_bom", json!({}))["lines"]),
        bill_shape(&bill_before),
        "the bill of materials is true"
    );
    let mass_made = r.ok("assembly_mass_properties", json!({}))["mass_properties"].clone();
    assert_eq!(mass_made["volume_mm3"], mass_before["volume_mm3"], "the parts still hold the same material");
    let overrides = made["accepted_state"]["truth"]["overrides"].as_array().cloned().unwrap_or_default();
    assert!(
        overrides.iter().any(|o| o["path"] == json!(format!("{inner_path}/4"))),
        "the hidden override follows the part: {overrides:?}"
    );
    let configurations = made["accepted_state"]["truth"]["configurations"].as_array().cloned().unwrap_or_default();
    assert!(
        configurations.iter().any(|c| {
            c["state"]["overrides"]
                .as_array()
                .is_some_and(|list| list.iter().any(|o| o["path"] == json!(format!("{inner_path}/4"))))
        }),
        "the other configuration's override follows too: {configurations:?}"
    );
    assert!(made["mates"].as_array().unwrap().iter().all(|m| m["status"] == "ok"), "{}", made["mates"]);

    // Undo puts the root and the container file back as they were; redo returns them.
    r.ok("undo", json!({}));
    let undone = r.assembly();
    assert_eq!(undone["accepted_state"]["truth"], before_truth, "undo restores the root truth");
    assert_eq!(sha(&pack), pack_before, "undo restores the container file");
    r.ok("redo", json!({}));
    let redone = r.assembly();
    assert_eq!(redone["accepted_state"]["truth"], made["accepted_state"]["truth"]);
    assert_eq!(sha(&pack), pack_after, "redo restores the container file again");

    // Save, reopen, and every file is true on its own too.
    r.ok("assembly_save", json!({ "path": root }));
    let reopened = r.ok("open", json!({ "path": root }))["assembly"].clone();
    assert_eq!(reopened["accepted_state"]["truth"], made["accepted_state"]["truth"]);
    for (old, new) in ["16/4", "16/5"].iter().zip(&moved) {
        assert_eq!(at(&reopened, new), at(&before, old), "{old} after reopen");
    }
    assert!(reopened["mates"].as_array().unwrap().iter().all(|m| m["status"] == "ok"));
    let child = r.ok("open", json!({ "path": inner }))["assembly"].clone();
    assert_eq!(at(&child, "4"), json!([0.0, 0.0, 0.0]), "the origin part is at the new file's origin");
    assert!(child["occurrences"].get("5").is_some(), "the second part is in the new file");
    assert!(child["mates"].as_array().unwrap().iter().all(|m| m["status"] == "ok"), "{child}");
    assert_eq!(child["solver"]["remaining_dof"], 6);

    // Parts of different sub-assemblies cannot be formed together, and it says what to choose.
    r.ok("open", json!({ "path": root }));
    let wrong = json!({ "paths": ["16/6", &moved[1]], "path": r.file("modules/wrong.dwasm"), "origin": "16/6" });
    let refused = r.call("assembly_form_subassembly", wrong).expect_err("two sub-assemblies");
    assert_eq!(refused["refused"], "invalid", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("one sub-assembly"), "{refused}");
    assert!(!r.file("modules/wrong.dwasm").exists());
}

/// Forming inside a sub-assembly that is also placed at another depth rewrites every file that
/// places it, and a mate into the other place follows.
#[test]
fn forming_inside_a_subassembly_placed_twice_keeps_every_place_and_mate() {
    let mut r = flat("form-twice");
    let (root, base, pack) = (r.file("root.dwasm"), r.file("parts/base.dwprt"), r.file("modules/pack.dwasm"));
    r.ok("assembly_form_subassembly", r.form());
    r.ok("assembly_save", json!({ "path": root }));
    let insert = |r: &mut Rig, file: &Path, x: i32, z: i32| {
        let placement = json!({ "translation": [x, 0, z], "rotation": [0, 0, 0, 1] });
        let placed = r.ok("insert_component", json!({ "paths": [file], "placement": placement }));
        placed["inserted"].as_str().unwrap().to_owned()
    };
    let (outer, top) = (r.file("modules/outer.dwasm"), r.file("top.dwasm"));
    r.ok("open", json!({ "path": base }));
    r.ok("make_assembly", json!({}));
    let within = insert(&mut r, &pack, 0, 40);
    r.ok("assembly_save", json!({ "path": outer }));
    r.ok("open", json!({ "path": base }));
    r.ok("make_assembly", json!({}));
    let direct = insert(&mut r, &pack, 0, 30);
    let through = insert(&mut r, &outer, 120, 0);
    let mate = json!({ "name": "direct", "a": cap(2, "end_cap"),
        "b": { "component": format!("{direct}/4"), "feature": "Boss-Extrude1", "generator": "start_cap" },
        "distance": "20 mm", "alignment": "opposed" });
    r.ok("assembly_mate_distance", mate);
    r.ok("assembly_save", json!({ "path": top }));
    let before = r.assembly();

    let deep = format!("{through}/{within}");
    let request = json!({ "paths": [format!("{deep}/4"), format!("{deep}/5")],
        "path": r.file("modules/inner.dwasm"), "origin": format!("{deep}/4") });
    let formed = r.ok("assembly_form_subassembly", request);
    let component = formed["formed"]["migration"]["component"].as_u64().unwrap();
    r.ok("assembly_save", json!({ "path": top }));

    let reopened = r.ok("open", json!({ "path": top }))["assembly"].clone();
    for held in reopened["components"].as_array().unwrap() {
        assert_eq!(held["status"], "current", "{}", reopened["components"]);
    }
    assert!(reopened["mates"].as_array().unwrap().iter().all(|m| m["status"] == "ok"), "{}", reopened["mates"]);
    for place in [&direct, &deep] {
        for part in [4, 5] {
            let now = at(&reopened, &format!("{place}/{component}/{part}"));
            assert_eq!(now, at(&before, &format!("{place}/{part}")), "{place}/{part} stays where it was");
        }
    }
}
