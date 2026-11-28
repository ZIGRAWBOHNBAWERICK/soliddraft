//! The newer kinds of manufacturing information through STEP, driven through the
//! application's tools on a plate that carries a counterbored, a blind and a blind tapped
//! hole, a chamfer read from each side, an edge break, a width, a basic distance and a
//! basic angle, a datum target, a composite and a projected position frame, a knurl and a
//! face note.
//!
//! The plate's file opens in a new part with every item on the same face and reading the
//! same; that part is saved, reopened and exported again. An edit of the chamfer moves what
//! the part measures and leaves the stated edge break bounds alone. A countersunk hole
//! goes out on a plate of its own.
//!
//! Set `SOLIDDRAFT_PMI_PROOF_DIR` to keep the STEP files and the callouts, for the checks
//! in other readers (`ci/check-step-pmi.py`, the NIST STEP File Analyzer).

#[path = "support/bracket_pmi.rs"]
mod bracket;
#[path = "support/plate_pmi.rs"]
mod plate;

use bracket::{call, state};
use serde_json::{Value, json};
use soliddraft_app::state::AppState;
use soliddraft_kernel_api::SurfaceKind;
use soliddraft_kernel_api::pmi::{DimensioningStandard, HoleHeadKind, PmiKind};

use plate::ITEMS;

/// Every item's name and callout, in the part's order, with no item in trouble.
fn callouts(state: &mut AppState) -> Vec<(String, String)> {
    let listed = call(state, "pmi_list", json!({}));
    listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            assert!(row.get("problem").is_none(), "{row}");
            (row["name"].as_str().unwrap().to_owned(), row["callout"].as_str().unwrap().to_owned())
        })
        .collect()
}

/// What the part measures for an item: `measured_mm` or `measured_deg`.
fn measured(state: &mut AppState, name: &str, field: &str) -> f64 {
    let listed = call(state, "pmi_list", json!({}));
    let row = listed["items"].as_array().unwrap().iter().find(|row| row["name"] == name).unwrap().clone();
    row[field][0].as_f64().unwrap_or_else(|| panic!("no {field} in {row}"))
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} is not {expected}");
}

/// Per item, the surface kind and centroid of every face it names.
type Places = Vec<(String, Vec<(SurfaceKind, [i64; 3])>)>;

fn places(state: &AppState) -> Places {
    state
        .doc
        .model()
        .pmi_rows()
        .into_iter()
        .map(|row| {
            let mut faces = Vec::new();
            let _ = row.on_body.expect("the item is on the body").try_map(|id| {
                let face = state.doc.named_face(*id).unwrap();
                let c = face.centroid;
                faces.push((face.surface, [c.x, c.y, c.z].map(|v| (f64::from(v) * 1e3).round() as i64)));
                Ok::<_, ()>(())
            });
            faces.sort_by_key(|face| face.1);
            (row.item.id, faces)
        })
        .collect()
}

fn export(state: &mut AppState, path: &std::path::Path) {
    let result = call(state, "export_step", json!({"path": path}));
    assert_eq!(result["manufacturing_information"], json!({"items": ITEMS}), "{result}");
}

/// What the file states, read back by the kernel: every item and nothing left out.
fn stated(state: &AppState, path: &std::path::Path) -> soliddraft_kernel_api::pmi::StepPmi {
    let read = state.doc.kernel().read_step_pmi(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!((read.pmi.items.len(), &read.skipped), (ITEMS, &Vec::new()));
    assert_eq!(read.pmi.part.standard, Some(DimensioningStandard::AsmeY14_5_2018));
    read
}

fn break_bounds(read: &soliddraft_kernel_api::pmi::StepPmi) -> (String, String) {
    let PmiKind::EdgeBreak { min_mm, max_mm, .. } = &read.pmi.item("Break limit").unwrap().kind else {
        panic!("an edge break");
    };
    (min_mm.to_string(), max_mm.to_string())
}

#[test]
fn the_newer_kinds_travel_in_step_and_come_back_on_their_faces() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-kinds-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();

    let mut first = state("Plate, new kinds");
    plate::build(&mut first);
    plate::annotate(&mut first);
    let listed = callouts(&mut first);
    assert_eq!(listed.len(), ITEMS);
    let text: Vec<Value> = listed.iter().map(|(name, callout)| json!({"name": name, "callout": callout})).collect();
    std::fs::write(dir.join("new-kinds-callouts.json"), serde_json::to_vec_pretty(&text).unwrap()).unwrap();
    let callout = |name: &str| listed.iter().find(|(n, _)| n == name).unwrap().1.as_str();
    assert_eq!(callout("Blind"), "\u{d8}4 DRILL DEEP 7");
    assert_eq!(callout("Blind and tapped"), "\u{d8}4 DRILL DEEP 7\nM5x0.8-6H THREAD DEEP 4.5");
    assert_eq!(callout("Counterbored"), "\u{d8}4 +0.1/0 THRU\nC'BORE \u{d8}10 DEEP 3");
    assert_eq!(callout("Bore pattern"), "Position \u{d8}0.1 (M)|A|B|C\n\u{d8}0.04 (L)|A|B");
    assert_eq!(callout("Projection"), "Position \u{d8}0.15|A \u{24c5}8");
    assert_eq!(callout("Break limit"), "EDGE BREAK 0.5\u{2013}4.5");

    // What the part measures. A chamfer's setback is read along the first side named, so
    // the same bevel reads 2 mm from the top and 4 mm from the side.
    let numbers = |state: &mut AppState| {
        [
            measured(state, "Plate thickness", "measured_mm"),
            measured(state, "Bevel from the top", "measured_mm"),
            measured(state, "Bevel from the side", "measured_mm"),
            measured(state, "Break limit", "measured_mm"),
            measured(state, "Bevel angle", "measured_deg"),
            measured(state, "Basic span", "measured_mm"),
        ]
    };
    let before = numbers(&mut first);
    let [thickness, from_top, from_side, larger, angle, span] = before;
    close(thickness, 10.0);
    close(from_top.min(from_side), 2.0);
    close(from_top.max(from_side), 4.0);
    close(larger, 4.0);
    close(span, 40.0);
    // The angle between the top and the bevel is the obtuse one, never its complement.
    let steep = (from_side / from_top).atan().to_degrees();
    close(angle, 180.0 - steep);
    assert!(angle > 90.0);

    let step = dir.join("new-kinds-pmi.step");
    export(&mut first, &step);
    let original = places(&first);
    // The tool writes what the part itself exports.
    let native = first.doc.model().export(soliddraft_exchange::Format::Step).unwrap();
    assert_eq!(std::fs::read(&step).unwrap(), native.bytes);
    let read = stated(&first, &step);
    assert_eq!(break_bounds(&read), ("0.5".to_owned(), "4.5".to_owned()));

    // A new part opens the file and has every item on the same face, reading the same.
    let mut second = state("Imported plate");
    let preview = call(&mut second, "preview_import", json!({"path": step}));
    let imported =
        call(&mut second, "import_step", json!({"path": step, "decline": [], "preview_token": preview["token"]}));
    assert_eq!(
        imported["manufacturing_information"]["summary"],
        format!("{ITEMS} manufacturing items read"),
        "{}",
        imported["manufacturing_information"]
    );
    assert_eq!(callouts(&mut second), listed);
    assert_eq!(places(&second), original);
    for (ours, theirs) in before.into_iter().zip(numbers(&mut second)) {
        close(theirs, ours);
    }
    let notes = json!({"standard": "asme_y14_5_2018", "general_tolerance": "ISO 2768-m", "material": "6061-T6"});
    assert_eq!(call(&mut second, "pmi_list", json!({}))["notes"], notes);

    // Saved and reopened, it is still all there, and it exports the same again.
    let part = dir.join("imported-plate.dwprt");
    call(&mut second, "save", json!({"path": part}));
    let mut third = state("Reopened plate");
    call(&mut third, "open", json!({"path": part}));
    assert_eq!(callouts(&mut third), listed);
    assert_eq!(places(&third), original);
    let again = dir.join("new-kinds-pmi-reexported.step");
    export(&mut third, &again);
    let reread = stated(&third, &again);
    assert_eq!(break_bounds(&reread), ("0.5".to_owned(), "4.5".to_owned()));

    // An edit of the chamfer: what the part measures follows the geometry, and the edge
    // break keeps the bounds it was given.
    let bounds = first.doc.model().pmi().item("Break limit").unwrap().clone();
    call(&mut first, "edit_chamfer", json!({"feature": "Chamfer1", "distance": 1.5, "other_distance": 3}));
    assert_eq!(first.doc.model().pmi().item("Break limit"), Some(&bounds));
    let [thickness, from_top, from_side, larger, edited_angle, span] = numbers(&mut first);
    close(thickness, 10.0);
    close(from_top.min(from_side), 1.5);
    close(from_top.max(from_side), 3.0);
    close(larger, 3.0);
    close(edited_angle, angle);
    close(span, 40.0);
    let edited = dir.join("new-kinds-pmi-edited.step");
    export(&mut first, &edited);
    assert_eq!(break_bounds(&stated(&first, &edited)), ("0.5".to_owned(), "4.5".to_owned()));
    let _ = std::fs::remove_dir_all(&scratch);
}

const COUNTERSUNK: &str = "\u{d8}4 THRU\nC'SINK \u{d8}8 \u{d7} 90\u{b0}";

/// A countersunk hole goes into its file as one item: the pilot wall, the cone as its
/// head, and the head's diameter and included angle as the part measured them.
#[test]
fn a_countersunk_hole_states_its_head_in_step() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-countersunk-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();

    let mut first = state("Countersunk plate");
    plate::build_countersunk(&mut first);
    plate::annotate_countersunk(&mut first);
    assert_eq!(callouts(&mut first), [("Countersunk".to_owned(), COUNTERSUNK.to_owned())]);
    let step = dir.join("countersunk-pmi.step");
    let result = call(&mut first, "export_step", json!({"path": step}));
    assert_eq!(result["manufacturing_information"], json!({"items": 1}), "{result}");

    let bytes = std::fs::read(&step).unwrap();
    let read = first.doc.kernel().read_step_pmi(&bytes).unwrap();
    assert_eq!((read.pmi.items.len(), &read.skipped), (1, &Vec::new()));
    let PmiKind::Hole { pilot, head: Some(head), through: true, drill_depth: None, thread: None, .. } =
        &read.pmi.items[0].kind
    else {
        panic!("a through hole with a head: {:?}", read.pmi.items[0]);
    };
    assert_eq!((head.kind, pilot.len(), head.faces.len()), (HoleHeadKind::Countersink, 1, 1));
    assert_ne!(pilot, &head.faces, "the head is on its own face");
    let text = String::from_utf8(bytes).unwrap();
    for stated in ["LENGTH_MEASURE(8.)", "PLANE_ANGLE_MEASURE(90.)"] {
        assert!(text.contains(stated), "the file states {stated}");
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

/// The countersunk plate's file in a new part: the body arrives as the file's exact
/// geometry, the hole sits on its pilot and its cone and measures as it did, and a new
/// file of that part states the hole again.
#[test]
fn a_countersunk_hole_comes_back_from_step_on_its_cone() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-countersunk-back-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();
    let mut first = state("Countersunk plate");
    plate::build_countersunk(&mut first);
    plate::annotate_countersunk(&mut first);
    let step = dir.join("countersunk-pmi-sent.step");
    call(&mut first, "export_step", json!({"path": step}));

    let mut second = state("Imported countersunk plate");
    let preview = call(&mut second, "preview_import", json!({"path": step}));
    let imported =
        call(&mut second, "import_step", json!({"path": step, "decline": [], "preview_token": preview["token"]}));
    assert_eq!(imported["manufacturing_information"]["summary"], "1 manufacturing item read");
    assert_eq!(callouts(&mut second), [("Countersunk".to_owned(), COUNTERSUNK.to_owned())]);
    assert_eq!(places(&second), places(&first));
    // The part measures the hole on the imported body: its pilot and its head.
    let listed = call(&mut second, "pmi_list", json!({}));
    let measured = &listed["items"][0]["hole"]["measured"];
    assert!(measured["head"].is_object(), "the head is measured: {}", listed["items"][0]);

    // A new file of the imported part is of its exact body, not an approximation, and
    // states the hole again: the head's diameter and its included angle.
    let again = dir.join("countersunk-pmi-reexported.step");
    let result = call(&mut second, "export_step", json!({"path": again}));
    assert_eq!(result["manufacturing_information"], json!({"items": 1}), "{result}");
    // The report of an approximate or tolerant body says so; an exact one has neither word.
    let evidence = &result["evidence"];
    assert!(evidence.get("approximate").is_none_or(Value::is_null), "{result}");
    assert!(evidence.get("tolerant").is_none_or(|tolerant| tolerant == &json!(false)), "{result}");
    assert_eq!(evidence["within_tolerance"], json!(true), "{result}");
    let bytes = std::fs::read(&again).unwrap();
    let read = second.doc.kernel().read_step_pmi(&bytes).unwrap();
    assert_eq!((read.pmi.items.len(), &read.skipped), (1, &Vec::new()));
    let PmiKind::Hole { pilot, head: Some(head), through: true, .. } = &read.pmi.items[0].kind else {
        panic!("a through hole with a head: {:?}", read.pmi.items[0]);
    };
    assert_eq!((head.kind, pilot.len(), head.faces.len()), (HoleHeadKind::Countersink, 1, 1));
    let text = String::from_utf8(bytes).unwrap();
    for stated in ["LENGTH_MEASURE(8.)", "PLANE_ANGLE_MEASURE(90.)"] {
        assert!(text.contains(stated), "the new file states {stated}");
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
