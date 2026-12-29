//! How a selected face stands under its tolerances, on the P1 bracket: through the tools,
//! in the Manufacturing information panel, and again after an edit of the bore.
//!
//! As annotated, the bracket states no design sizes, so nothing passes. Once the user
//! states them the bore reads in tolerance, and an edit that takes it out shows at once.

#[path = "support/bracket_pmi.rs"]
mod bracket;

use std::cell::RefCell;

use bracket::{annotate, build, call, faces, state};
use egui_kittest::kittest::{NodeT, Queryable, by};
use serde_json::{Value, json};
use soliddraft_app::document::Selection;
use soliddraft_app::pmi::panel;
use soliddraft_app::state::AppState;
use soliddraft_kernel_api::FaceId;

/// The face's standing as `pmi_list` reports it.
fn standing(state: &mut AppState, face: &str) -> Value {
    let listed = call(state, "pmi_list", json!({ "face": face }));
    assert_eq!(listed["face_status"]["face"], face);
    listed["face_status"]["status"].clone()
}

/// Each control as (item, what, member, outcome).
fn controls(standing: &Value) -> Vec<(String, String, Option<u64>, String)> {
    standing["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let text = |key: &str| c[key].as_str().unwrap().to_owned();
            (text("item"), text("what"), c["member"].as_u64(), text("outcome"))
        })
        .collect()
}

fn id_of(state: &AppState, name: &str) -> FaceId {
    state
        .doc
        .faces
        .iter()
        .find(|face| format!("{} \u{b7} {}", state.doc.feature(face.feature).unwrap().name, face.label) == name)
        .unwrap_or_else(|| panic!("no face named {name}"))
        .id
}

/// Every text the panel shows with `face` selected.
fn panel_texts(state: AppState, face: FaceId) -> (AppState, Vec<String>) {
    let state = RefCell::new(state);
    {
        let mut s = state.borrow_mut();
        s.pmi.open = true;
        s.doc.selection = Some(Selection::Face(face));
    }
    let texts = {
        let mut installed = false;
        let mut app = egui_kittest::Harness::builder().with_size(egui::vec2(720.0, 1400.0)).build_ui(|ui| {
            if installed {
                panel::show(ui, &mut state.borrow_mut());
            } else {
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
                installed = true;
            }
        });
        app.run_steps(4);
        app.query_all(by())
            .flat_map(|n| {
                let node = n.accesskit_node();
                [node.label(), node.value()]
            })
            .flatten()
            .collect::<Vec<String>>()
    };
    (state.into_inner(), texts)
}

fn shows(texts: &[String], wanted: &str) -> bool {
    texts.iter().any(|text| text == wanted)
}

#[test]
fn the_bore_reads_its_standing_through_the_tools_the_panel_and_an_edit() {
    let mut s = state("P1 bracket");
    build(&mut s);
    annotate(&mut s);
    let f = faces(&s, 30.0);

    // As annotated nothing passes: the fit has no limits the part knows, and no design
    // position is stated. The finish on the same face is not a tolerance.
    let found = standing(&mut s, &f.bore);
    assert_eq!(found["outcome"], "not_determined", "{found}");
    assert_eq!(
        controls(&found),
        [
            ("Bore diameter".to_owned(), "Diameter".to_owned(), None, "not_determined".to_owned()),
            ("Bore position".to_owned(), "Position".to_owned(), None, "not_determined".to_owned()),
        ]
    );
    assert_eq!(found["controls"][0]["reason"], "The fit class has no known numerical limits.");
    assert!(found["controls"][1]["reason"].as_str().unwrap().starts_with("No design position is stated."));

    // A hole of the pattern reads its own member of each control.
    let found = standing(&mut s, &f.holes[1]);
    assert_eq!(
        controls(&found),
        [
            ("Hole diameter".to_owned(), "Diameter".to_owned(), Some(2), "not_determined".to_owned()),
            ("Hole position".to_owned(), "Position".to_owned(), Some(2), "not_determined".to_owned()),
        ]
    );
    assert!(found["controls"][0]["reason"].as_str().unwrap().starts_with("No design size is stated."));
    // A slot flat carries two controls, each read on its own.
    let found = standing(&mut s, &f.slot_low);
    assert_eq!(
        controls(&found),
        [
            ("Slot".to_owned(), "Slot width".to_owned(), None, "not_determined".to_owned()),
            ("Slot height".to_owned(), "Distance".to_owned(), None, "not_determined".to_owned()),
        ]
    );
    // A face no tolerance names has no outcome at all: datum C only locates.
    let found = standing(&mut s, &f.c);
    assert!(found.get("outcome").is_none() && found["controls"].as_array().is_some_and(Vec::is_empty), "{found}");

    // The user states the design: a bore of 8 +0.1/0, 25 mm from B and 30 mm from C.
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "diameter", "name": "Bore diameter", "replaces": "Bore diameter", "faces": [f.bore],
               "tolerance": "+0.1/0", "design_size": "8"}),
    );
    for (name, datum, size) in [("Bore from B", &f.b, "25"), ("Bore from C", &f.c, "30")] {
        call(
            &mut s,
            "pmi_add",
            json!({"kind": "distance", "name": name, "from_faces": [datum], "to_faces": [f.bore],
                   "tolerance": "basic", "design_size": size}),
        );
    }
    let found = standing(&mut s, &f.bore);
    assert_eq!(found["outcome"], "in_tolerance", "{found}");
    let size = &found["controls"][0];
    assert_eq!(
        (size["measured_mm"].as_f64(), size["lower_mm"].as_f64(), size["upper_mm"].as_f64()),
        (Some(8.0), Some(8.0), Some(8.1))
    );
    let position = &found["controls"][1];
    assert_eq!((position["measured_mm"].as_f64(), position["upper_mm"].as_f64()), (Some(0.0), Some(0.05)));
    // The tool reports what the part itself works out.
    let bore = id_of(&s, &f.bore);
    assert_eq!(serde_json::to_value(s.doc.model().face_tolerance(bore)).unwrap(), found);

    // The panel shows the same for the selected face.
    let (mut s, texts) = panel_texts(s, bore);
    for wanted in [
        "In tolerance",
        "Bore diameter, Diameter: In tolerance, 8 in 8 to 8.1 mm",
        "Bore position, Position: In tolerance, 0 in 0 to 0.05 mm",
    ] {
        assert!(shows(&texts, wanted), "the panel shows {wanted:?}: {texts:?}");
    }
    assert!(!shows(&texts, "Out of tolerance") && !shows(&texts, "Not determined"));

    // The bore is edited to 10 mm: its size is out, its position still in, and the face is out.
    call(&mut s, "drive", json!({"sketch": "Sketch4", "dimension": 1, "expression": "10"}));
    let f = faces(&s, 30.0);
    let found = standing(&mut s, &f.bore);
    assert_eq!(found["outcome"], "out_of_tolerance", "{found}");
    assert_eq!(found["controls"][0]["measured_mm"].as_f64(), Some(10.0));
    assert_eq!(found["controls"][1]["outcome"], "in_tolerance");
    let bore = id_of(&s, &f.bore);
    let (mut s, texts) = panel_texts(s, bore);
    for wanted in [
        "Out of tolerance",
        "Bore diameter, Diameter: Out of tolerance, 10 in 8 to 8.1 mm",
        "Bore position, Position: In tolerance, 0 in 0 to 0.05 mm",
    ] {
        assert!(shows(&texts, wanted), "the panel shows {wanted:?}: {texts:?}");
    }

    // The design sizes are part of the part: saved and reopened, the face reads the same.
    let dir = std::env::temp_dir().join(format!("soliddraft-pmi-face-status-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join("bracket-status.dwprt");
    call(&mut s, "save", json!({ "path": part }));
    let mut reopened = state("Reopened bracket");
    call(&mut reopened, "open", json!({ "path": part }));
    let f = faces(&reopened, 30.0);
    assert_eq!(standing(&mut reopened, &f.bore), found);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The callout, the nominal values and the measured ones of an item, as `pmi_list` gives them.
fn listed(state: &mut AppState, name: &str) -> (String, Value, Value) {
    let all = call(state, "pmi_list", json!({}));
    let item = all["items"].as_array().unwrap().iter().find(|item| item["name"] == name).unwrap().clone();
    (item["callout"].as_str().unwrap().to_owned(), item["nominal_mm"].clone(), item["measured_mm"].clone())
}

/// A stated design size is the nominal wherever the requirement is read: 8 mm of bore under
/// 7.95 +0.1/0 is judged, called out and inspected from 7.95 to 8.05.
#[test]
fn a_stated_design_size_is_the_nominal_in_the_pane_the_callout_step_and_qif() {
    use soliddraft_kernel_api::pmi::PmiKind;

    let mut s = state("P1 bracket");
    build(&mut s);
    annotate(&mut s);
    let f = faces(&s, 30.0);
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "diameter", "name": "Bore diameter", "replaces": "Bore diameter", "faces": [f.bore],
               "tolerance": "+0.1/0", "design_size": "7.95"}),
    );
    // A distance, and the width of a slot by the basic dimension between its flats.
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "distance", "name": "Boss height", "replaces": "Boss height", "from_faces": [f.a],
               "to_faces": [f.boss_top], "tolerance": "\u{b1}0.1", "design_size": "15.05"}),
    );
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "distance", "name": "Slot design width", "from_faces": [f.slot_low],
               "to_faces": [f.slot_high], "tolerance": "basic", "design_size": "6.02"}),
    );
    // The design position of the bore, which its position tolerance is located by.
    call(
        &mut s,
        "pmi_add",
        json!({"kind": "distance", "name": "Bore from B", "from_faces": [f.b], "to_faces": [f.bore],
               "tolerance": "basic", "design_size": "25.01"}),
    );

    let found = standing(&mut s, &f.bore);
    let size = &found["controls"][0];
    let limits = [&size["measured_mm"], &size["lower_mm"], &size["upper_mm"]].map(|v| v.as_f64().unwrap());
    assert!(limits.iter().zip([8.0, 7.95, 8.05]).all(|(a, b)| (a - b).abs() < 1e-9), "{found}");
    assert_eq!(listed(&mut s, "Bore diameter"), ("\u{d8}7.95 +0.1/0".into(), json!([7.95]), json!([8.0])));
    assert_eq!(listed(&mut s, "Boss height"), ("15.05 \u{b1}0.1".into(), json!([15.05]), json!([15.0])));
    assert_eq!(
        listed(&mut s, "Slot"),
        ("20\u{d7}6.02 +0.1/0 R3".into(), json!([20.0, 6.02, 3.0]), json!([20.0, 6.0, 3.0]))
    );
    // What states nothing stays as it is measured.
    assert_eq!(listed(&mut s, "Boss diameter"), ("\u{d8}16 \u{b1}0.1".into(), Value::Null, json!([16.0])));
    let bore = id_of(&s, &f.bore);
    let (mut s, texts) = panel_texts(s, bore);
    for wanted in [
        "Bore diameter, Diameter: In tolerance, 8 in 7.95 to 8.05 mm",
        "\u{d8}7.95 +0.1/0",
        "Measured: 8 mm",
        "Located: 25.01 from B (measured 25), 30 from C",
    ] {
        assert!(shows(&texts, wanted), "the panel shows {wanted:?}: {texts:?}");
    }

    let dir = std::env::temp_dir().join(format!("soliddraft-pmi-nominal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let step = dir.join("bracket.step");
    call(&mut s, "export_step", json!({ "path": step }));
    let text = std::fs::read_to_string(&step).unwrap();
    let read = s.doc.kernel().read_step_pmi(text.as_bytes()).unwrap();
    let nominal = |name: &str| match &read.pmi.item(name).unwrap_or_else(|| panic!("{name}")).kind {
        PmiKind::Size { nominal, .. } | PmiKind::Location { nominal, .. } => *nominal,
        other => panic!("{other:?}"),
    };
    assert_eq!(nominal("Bore diameter"), Some(7.95));
    assert_eq!(nominal("Boss height"), Some(15.05));
    assert_eq!(nominal("Slot design width"), Some(6.02));
    assert_eq!(nominal("Bore position/1 from B"), Some(25.01));
    assert_eq!(nominal("Boss diameter"), Some(16.0), "measured");
    assert!(text.contains(r"DIM\\w15.05\X2\00B1\X0\0.1"), "the distance in words");
    assert!(!text.contains(r"DIM\\w15\X2"), "and not the measured one");

    // Read into a new part, the file asks for the same sizes and leaves the others to the body.
    let mut again = state("Received bracket");
    let preview = call(&mut again, "preview_import", json!({ "path": step }));
    call(&mut again, "import_step", json!({"path": step, "decline": [], "preview_token": preview["token"]}));
    for name in ["Bore diameter", "Boss height", "Slot", "Boss diameter"] {
        assert_eq!(listed(&mut again, name), listed(&mut s, name), "{name}");
    }

    let qif = dir.join("bracket.qif");
    call(&mut s, "export_qif", json!({ "path": qif }));
    let qif = std::fs::read_to_string(&qif).unwrap();
    for wanted in ["<TargetValue>7.95</TargetValue>", "<MinValue>7.95</MinValue>", "<MaxValue>8.05</MaxValue>"] {
        assert!(qif.contains(wanted), "{wanted} in {qif}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
