//! The P1 bracket's saved views through STEP, and a tolerance changed in the imported
//! file's own records.
//!
//! The bracket is exported with its fourteen items and two saved views. The file draws
//! the callouts it has a drawing for in each view and names the rest. A new part opens
//! the file and has the items on their faces and both views with their cameras.
//!
//! A file as a customer sends it carries records no reader here knows: a document
//! reference and a review group on the product. The part imported from it has its
//! flatness tightened from 0.05 to 0.02 mm, is saved and reopened, and updates the
//! imported file: two records go, two come, and every other line of the file is the
//! same, the customer's records among them. With nothing changed the file written is the
//! imported file byte for byte.
//!
//! The update is refused, and nothing is written, when the file could not then state
//! what the part states: a tolerance the file draws, a tolerance on a face that carries
//! another item's drawing, a part whose shape changed after the import, a part with a
//! second imported file, an item added or changed in more than its value.
//!
//! Set `SOLIDDRAFT_PMI_PROOF_DIR` to keep the STEP files, for the checks in other
//! readers (`ci/check-step-pmi.py`, `ci/check-step-patch.py`, the NIST STEP File
//! Analyzer).

#[path = "support/bracket_pmi.rs"]
mod bracket;

use std::collections::BTreeSet;
use std::path::Path;

use bracket::{annotate, build, call, state};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_model::file::saved_view::SavedView;

const BORE_ITEMS: [&str; 3] = ["Bore diameter", "Bore finish", "Bore position"];
/// The items a STEP file draws a callout for: datums, position tolerances, a finish and
/// a diameter with a fit.
const DRAWN: [&str; 7] =
    ["Datum A", "Datum B", "Datum C", "Bore diameter", "Bore finish", "Bore position", "Hole position"];
const NOT_DRAWN: [&str; 7] =
    ["Boss diameter", "Boss height", "Hole diameter", "Slot", "Slot height", "Flatness of A", "Perpendicularity of B"];

fn bore_pose() -> Value {
    json!({"target": [30, 25, 7.5], "distance": 95, "yaw": -0.9, "pitch": 0.62, "fov_y": 0.6632251,
           "orthographic": false})
}

/// The app's own top view of the bracket, as a parallel projection.
fn top_pose() -> Value {
    json!({"target": [30, 20, 12.5], "distance": 160, "yaw": -std::f64::consts::FRAC_PI_2,
           "pitch": std::f64::consts::FRAC_PI_2, "fov_y": 0.6632251, "orthographic": true})
}

/// A refused call's reason.
fn refused(state: &mut AppState, tool: &str, arguments: Value) -> String {
    let out = call_checked(&mut AppTools { state }, tool, arguments, &Caller::Mcp { client: "pmi-step-update".into() });
    assert!(out.is_error, "{tool} was not refused: {}", out.content);
    out.content
}

fn import(state: &mut AppState, path: &Path) -> Value {
    let preview = call(state, "preview_import", json!({"path": path}));
    let zz = std::fs::read(path).unwrap();
    eprintln!(
        "ZZ {path:?} {:?} features {} preview {preview}",
        state.doc.kernel().source_solids(soliddraft_kernel_api::ImportFormat::Step, &zz),
        state.doc.features.len()
    );
    call(state, "import_step", json!({"path": path, "preview_token": preview["token"]}))
}

fn lines(file: &str) -> BTreeSet<&str> {
    file.lines().collect()
}

/// The file with the records a customer's system adds: a document reference and a
/// review group on the product. No reader here knows them.
fn as_received(file: &str) -> String {
    let highest: u64 =
        file.lines().filter_map(|line| line.strip_prefix('#')?.split('=').next()?.parse().ok()).max().unwrap();
    let product = file
        .lines()
        .find(|line| line.contains("=PRODUCT_DEFINITION("))
        .and_then(|line| line.split('=').next())
        .expect("the file has a product definition");
    let (a, b, c, d, e) = (highest + 1, highest + 2, highest + 3, highest + 4, highest + 5);
    let added = format!(
        "#{a}=DOCUMENT('DRW-7','Inspection drawing','',#{b});\n\
         #{b}=DOCUMENT_TYPE('configuration controlled document version');\n\
         #{c}=APPLIED_DOCUMENT_REFERENCE(#{a},'review',({product}));\n\
         #{d}=APPLIED_GROUP_ASSIGNMENT(#{e},({product}));\n\
         #{e}=GROUP('Supplier review','kept as written');\n"
    );
    assert!(file.contains("ENDSEC;\nEND-ISO"), "the file ends its data section as expected");
    file.replacen("ENDSEC;\nEND-ISO", &format!("{added}ENDSEC;\nEND-ISO"), 1)
}

fn tolerance(name: &str, characteristic: &str, value: &str, face: &str) -> Value {
    let mut item = json!({"kind": "tolerance", "name": name, "characteristic": characteristic, "value": value,
                          "faces": [face], "replaces": name});
    if characteristic == "position" {
        item["diameter_zone"] = json!(true);
        item["datums"] = json!(["A", "B", "C"]);
    }
    item
}

#[test]
fn the_bracket_keeps_its_views_through_step_and_updates_its_imported_file() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-step-update-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();

    // The bracket, its fourteen items and two saved views, into a STEP file.
    let mut first = state("P1 bracket");
    build(&mut first);
    annotate(&mut first);
    let every = call(&mut first, "pmi_views", json!({}))["in_view"].clone();
    call(
        &mut first,
        "pmi_views",
        json!({"action": "save", "name": "Bore", "items": BORE_ITEMS, "camera": bore_pose()}),
    );
    call(
        &mut first,
        "pmi_views",
        json!({"action": "save", "name": "Everything from above", "items": every, "camera": top_pose()}),
    );
    let step = dir.join("p1-bracket-views.step");
    let exported = call(&mut first, "export_step", json!({"path": step}));
    assert_eq!(
        exported["manufacturing_information"],
        json!({"items": 14, "views": [
            {"name": "Bore", "drawn": BORE_ITEMS},
            {"name": "Everything from above", "drawn": DRAWN, "not_drawn": NOT_DRAWN},
        ]}),
        "{exported}"
    );
    let saved = first.doc.saved_views().to_vec();

    let mut beside = state("Bracket with a missing item");
    beside.doc.set_saved_views(vec![SavedView {
        name: "Former bore".into(),
        camera: saved[0].camera,
        visible_pmi_ids: ["Bore finish".into()].into(),
    }]);
    import(&mut beside, &step);
    let listed = call(&mut beside, "pmi_views", json!({"action": "show", "name": "Bore"}));
    assert_eq!(listed["views"][0]["missing"], json!(["Bore finish"]));
    assert_eq!(listed["in_view"], json!(["Bore diameter", "Bore finish 2", "Bore position"]));

    // A new part opens the file: the items, and both views with their cameras. A view
    // shows the items the file draws in it.
    let mut second = state("Imported bracket");
    let imported = import(&mut second, &step);
    assert_eq!(imported["manufacturing_information"]["summary"], "14 manufacturing items read", "{imported}");
    let views = second.doc.saved_views().to_vec();
    assert_eq!(views.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Bore", "Everything from above"]);
    assert_eq!(views[0].visible_pmi_ids, BORE_ITEMS.map(str::to_owned).into());
    assert_eq!(views[1].visible_pmi_ids, DRAWN.map(str::to_owned).into());
    for (back, sent) in views.iter().zip(&saved) {
        let (now, then) = (back.camera, sent.camera);
        for (now, then) in now.target.iter().zip(then.target) {
            assert!((now - then).abs() < 1e-3, "{}: target {now} is not {then}", back.name);
        }
        for (now, then) in
            [(now.distance, then.distance), (now.yaw, then.yaw), (now.pitch, then.pitch), (now.fov_y, then.fov_y)]
        {
            assert!((now - then).abs() < 1e-4, "{}: {now} is not {then}", back.name);
        }
        assert_eq!(now.orthographic, then.orthographic, "{}", back.name);
    }
    // Showing a view from the file shows its items and no others.
    let shown = call(&mut second, "pmi_views", json!({"action": "show", "name": "Bore"}));
    assert_eq!(shown["in_view"], json!(BORE_ITEMS), "{shown}");
    assert_eq!(shown["views"][0]["missing"], json!([]));

    // Both views of this file draw on the faces of its tolerances: datum A's drawing is
    // on the face the flatness controls. The flatness cannot be written into this file,
    // and the reason names the drawing.
    let f = bracket::faces(&second, 30.0);
    call(&mut second, "pmi_add", tolerance("Flatness of A", "flatness", "0.02", &f.a));
    let never = dir.join("never-written.step");
    let reason = refused(&mut second, "pmi_update_step", json!({"path": never}));
    assert!(
        reason.contains(
            "Flatness of A was not written into the imported file: the file's drawing of Datum A is tied to this \
             tolerance or to its face and may still show the old value"
        ) && reason.contains("Export a new STEP file instead."),
        "{reason}"
    );
    assert!(!never.exists(), "a refused update writes nothing");
    call(&mut second, "undo", json!({}));

    // The file as a customer sends it: the bracket with its bore view, and records of
    // the customer's own. It goes into a part of its own.
    call(&mut first, "pmi_views", json!({"action": "remove", "name": "Everything from above"}));
    let sent = dir.join("p1-bracket-bore-view.step");
    call(&mut first, "export_step", json!({"path": sent}));
    let received_text = as_received(&std::fs::read_to_string(&sent).unwrap());
    let received = dir.join("p1-bracket-received.step");
    std::fs::write(&received, &received_text).unwrap();
    let mut part = state("Received bracket");
    let imported = import(&mut part, &received);
    assert_eq!(imported["manufacturing_information"]["summary"], "14 manufacturing items read", "{imported}");

    // Nothing changed: every item is traced to its record, and the file written is the
    // imported file byte for byte.
    let unchanged = dir.join("p1-bracket-received-unchanged.step");
    let plan = call(&mut part, "pmi_update_step", json!({"path": unchanged}));
    assert_eq!(plan["file"], "p1-bracket-received.step");
    assert_eq!(plan["changes"], json!([]));
    let records = plan["items"].clone();
    assert_eq!(records.as_array().unwrap().len(), 14, "{records}");
    // A slot is three records: its length, its width and its end radius.
    for row in records.as_array().unwrap() {
        let stated = row["records"].as_array().unwrap().len();
        assert_eq!(stated, if row["name"] == "Slot" { 3 } else { 1 }, "{row}");
    }
    let record_of = |name: &str| -> String {
        let row = records.as_array().unwrap().iter().find(|row| row["name"] == name).unwrap();
        row["records"][0].as_str().unwrap().to_owned()
    };
    assert!(
        received_text.contains(&format!("{}=FLATNESS_TOLERANCE('Flatness of A'", record_of("Flatness of A"))),
        "the flatness is traced to its own record: {records}"
    );
    assert_eq!(std::fs::read(&unchanged).unwrap(), received_text.as_bytes(), "no change, the same bytes");

    // The flatness is tightened. Saved and reopened, the part still traces every item
    // to the same record of the file it holds.
    let f = bracket::faces(&part, 30.0);
    call(&mut part, "pmi_add", tolerance("Flatness of A", "flatness", "0.02", &f.a));
    let native = dir.join("received-bracket.dwprt");
    call(&mut part, "save", json!({"path": native}));
    let mut reopened = state("Reopened bracket");
    call(&mut reopened, "open", json!({"path": native}));
    let plan = call(&mut reopened, "pmi_update_step", json!({}));
    assert_eq!(plan["items"], records, "the records are the same after the reopen");
    assert_eq!(
        plan["changes"],
        json!([{"item": "Flatness of A", "record": record_of("Flatness of A"), "from": "0.05", "to": "0.02"}])
    );
    let patched = dir.join("p1-bracket-received-flatness-0.02.step");
    let written = call(&mut reopened, "pmi_update_step", json!({"path": patched}));
    assert_eq!(written["written"], json!(patched));
    let patched_text = std::fs::read_to_string(&patched).unwrap();

    // Two records went and two came: the tolerance and its value. Every other line is
    // the same, the customer's records among them.
    let (old, new) = (lines(&received_text), lines(&patched_text));
    let gone: Vec<&&str> = old.difference(&new).collect();
    let came: Vec<&&str> = new.difference(&old).collect();
    assert_eq!((gone.len(), came.len()), (2, 2), "gone {gone:?}, came {came:?}");
    let flatness = format!("{}=FLATNESS_TOLERANCE('Flatness of A'", record_of("Flatness of A"));
    assert!(gone.iter().any(|line| line.starts_with(&flatness)) && came.iter().any(|line| line.starts_with(&flatness)));
    assert!(gone.iter().any(|line| line.contains("LENGTH_MEASURE(0.05)")), "{gone:?}");
    assert!(came.iter().any(|line| line.contains("LENGTH_MEASURE(0.02)")), "{came:?}");
    for kind in
        ["=DOCUMENT(", "=DOCUMENT_TYPE(", "=APPLIED_DOCUMENT_REFERENCE(", "=APPLIED_GROUP_ASSIGNMENT(", "=GROUP("]
    {
        let line = received_text.lines().find(|line| line.contains(kind)).unwrap();
        assert!(patched_text.lines().any(|other| other == line), "{line} is in the updated file as it was");
    }
    // The old value's record went with it: the file has as many records as before, and
    // the new value has a number no record of the file had.
    assert_eq!(received_text.lines().count(), patched_text.lines().count());
    let highest: u64 =
        received_text.lines().filter_map(|line| line.strip_prefix('#')?.split('=').next()?.parse().ok()).max().unwrap();
    assert!(came.iter().any(|line| line.starts_with(&format!("#{}=", highest + 1))), "{came:?}");

    // The updated file reads back with the new value on the same face, and its view.
    let mut check = state("Updated file");
    let imported = import(&mut check, &patched);
    assert_eq!(imported["manufacturing_information"]["summary"], "14 manufacturing items read", "{imported}");
    let listed = call(&mut check, "pmi_list", json!({}));
    let row = listed["items"].as_array().unwrap().iter().find(|row| row["name"] == "Flatness of A").unwrap();
    assert_eq!(row["callout"], "Flatness 0.02", "{row}");
    assert_eq!(check.doc.saved_views().len(), 1);
    assert_eq!(call(&mut check, "pmi_update_step", json!({}))["changes"], json!([]));

    // The file's view draws on the bore: its diameter, its finish and its position. The
    // position's value is not written: a drawing on its face may still show the old one.
    // The reason names the first such drawing the file's reader met. Nothing is written.
    call(&mut reopened, "pmi_add", tolerance("Bore position", "position", "0.02", &f.bore));
    let reason = refused(&mut reopened, "pmi_update_step", json!({"path": never}));
    assert!(
        reason.contains("Bore position was not written into the imported file: the file's drawing of Bore ")
            && reason.contains("is tied to this tolerance or to its face and may still show the old value")
            && reason.contains("Export a new STEP file instead."),
        "{reason}"
    );
    assert!(!never.exists(), "a refused update writes nothing");
    call(&mut reopened, "undo", json!({}));

    // An item changed in more than its value, and an item the file does not have.
    call(
        &mut reopened,
        "pmi_add",
        json!({"kind": "tolerance", "name": "Flatness of A", "characteristic": "flatness",
        "value": "0.02", "faces": [f.b], "replaces": "Flatness of A"}),
    );
    let reason = refused(&mut reopened, "pmi_update_step", json!({"path": never}));
    assert!(
        reason.contains("Flatness of A differs from the imported file in more than its tolerance value"),
        "{reason}"
    );
    call(&mut reopened, "undo", json!({}));
    call(
        &mut reopened,
        "pmi_add",
        json!({"kind": "finish", "name": "Boss finish", "faces": [f.boss], "roughness": "Ra 3.2"}),
    );
    let reason = refused(&mut reopened, "pmi_update_step", json!({"path": never}));
    assert!(reason.contains("Boss finish is not in the imported file"), "{reason}");
    call(&mut reopened, "undo", json!({}));

    // A sketch and a parting plane leave the body as the file has it. A cut does not: the
    // file's geometry is no longer the part's.
    call(&mut reopened, "parting_plane", json!({}));
    call(
        &mut reopened,
        "sketch",
        json!({"plane": "top", "offset": -1, "shapes": [{"shape": "circle", "center": [30, 36, -1], "diameter": 3}]}),
    );
    assert_eq!(call(&mut reopened, "pmi_update_step", json!({}))["changes"].as_array().unwrap().len(), 1);
    call(&mut reopened, "cut", json!({"sketch": "Sketch1", "depth": 7, "through_all": false, "flip": true}));
    let reason = refused(&mut reopened, "pmi_update_step", json!({"path": never}));
    assert!(
        reason.contains("Cut-Extrude1 changed the part's shape after the import")
            && reason.contains("Export a new STEP file instead."),
        "{reason}"
    );
    // An ordinary export still writes the part as it is now.
    let later = dir.join("received-bracket-with-hole.step");
    let exported = call(&mut reopened, "export_step", json!({"path": later}));
    assert_eq!(exported["manufacturing_information"]["items"], 14, "{exported}");
    call(&mut reopened, "undo", json!({}));
    call(&mut reopened, "undo", json!({}));

    // A second imported file in the part: there is no one file to update.
    import(&mut reopened, &step);
    let reason = refused(&mut reopened, "pmi_update_step", json!({"path": never}));
    assert!(reason.contains("The part holds more than one imported STEP file"), "{reason}");

    // A part that was never imported has no file to update.
    let reason = refused(&mut first, "pmi_update_step", json!({"path": never}));
    assert!(reason.contains("This part was not imported from a STEP file"), "{reason}");
    assert!(!never.exists());
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn updating_step_refuses_to_restore_a_suppressed_or_deleted_source_body() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/import/two-blocks-5um.step");
    let output = std::env::temp_dir().join(format!("soliddraft-pmi-missing-solid-{}.step", std::process::id()));
    let mut part = state("Two imported blocks");
    import(&mut part, &fixture);
    let reason = refused(&mut part, "pmi_update_step", json!({"path": output}));
    assert!(reason.contains("The part has no one body to compare with the file."), "{reason}");
    for feature in ["Import1", "Import2"] {
        call(&mut part, "suppress", json!({"feature": feature, "suppressed": true}));
        let reason = refused(&mut part, "pmi_update_step", json!({"path": output}));
        assert!(reason.contains(&format!("{feature} is suppressed. Export a new STEP file instead.")), "{reason}");
        assert!(!output.exists());
        call(&mut part, "undo", json!({}));
    }
    call(&mut part, "delete_feature", json!({"feature": "Import1"}));
    let reason = refused(&mut part, "pmi_update_step", json!({"path": output}));
    assert!(
        reason.contains("The part no longer has the same bodies as the imported file. Export a new STEP file instead."),
        "{reason}"
    );
    assert!(!output.exists());
}
