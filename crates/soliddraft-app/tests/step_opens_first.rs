//! Someone else's STEP file shows first. An assembly opens at once as an unsaved document with
//! nothing asked and nothing written, says what deserves a word in one notice, once for the
//! file, takes edits and checks while it is unsaved, and puts its parts in files at its first
//! save. Precision then measures it, imported or not.

#[path = "support/ui.rs"]
mod ribbon;

use std::path::{Path, PathBuf};

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::behind::Shown;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::state::AppAction;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::{StepComponent, StepContent, StepDefinition, StepStructure};

fn kernel() -> std::sync::Arc<dyn soliddraft_kernel_api::Kernel> {
    soliddraft_app::startup::kernel()
}

fn step_of(profile: ProfileKind, depth: f64) -> String {
    let mut doc = Document::new("Source", kernel());
    let params = ExtrudeParams { profile, depth, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    String::from_utf8(doc.model().export(soliddraft_exchange::Format::Step).unwrap().bytes).unwrap()
}

/// A disc of 20 x 6 mm with one point of its upper rim written 0.1 mm outside it, so it
/// opens but not exactly.
fn loose_disc() -> Vec<u8> {
    let step = step_of(ProfileKind::Circle { diameter: 20.0 }, 6.0);
    let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
    assert_ne!(moved, step);
    moved.into_bytes()
}

/// Discs one on another, one sunk 2 mm into the first, one far off, and an exact plate the
/// first stands on.
fn stack() -> Vec<u8> {
    let part = |name: &str, step: Vec<u8>| StepDefinition {
        name: name.into(),
        part_number: name.into(),
        content: StepContent::Part { step, colour: None },
    };
    let at = |name: &str, definition: usize, x: f64, z: f64| StepComponent {
        name: name.into(),
        definition,
        translation_mm: [x, 0.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let plate = step_of(ProfileKind::Rectangle { width: 80.0, height: 60.0 }, 5.0).into_bytes();
    let placed = vec![
        at("Plate", 1, 0.0, -5.0),
        at("Low", 0, 0.0, 0.0),
        at("On", 0, 0.0, 6.0),
        at("Sunk", 0, 12.0, 4.0),
        at("Far", 0, 200.0, 0.0),
    ];
    let definitions = vec![
        part("Disc", loose_disc()),
        part("Plate", plate),
        StepDefinition { name: "Stack".into(), part_number: "S".into(), content: StepContent::Assembly(placed) },
    ];
    kernel().write_step_structure(&StepStructure { root: 2, definitions, problems: Vec::new() }).unwrap()
}

fn call(app: &mut ribbon::App, name: &str, arguments: Value) -> Value {
    let state = &mut app.state_mut().state;
    let out = call_checked(&mut AppTools { state }, name, arguments, &Caller::Mcp { client: "test".into() });
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

fn files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match path.is_dir() {
            true if name == "config" => {}
            true => found.extend(files(&path).into_iter().map(|below| format!("{name}/{below}"))),
            false if name.ends_with(".dwprt") || name.ends_with(".dwasm") || name.ends_with(".stp") => found.push(name),
            false => {}
        }
    }
    found.sort();
    found
}

/// Flat surfaces 180 mm square, not a solid.
fn skin() -> Vec<u8> {
    let step = include_str!("data/surface-square.step");
    let corners = [("0.,0.", "-90.,-90."), ("2.,0.", "90.,-90."), ("2.,3.", "90.,90."), ("0.,3.", "-90.,90.")];
    let point = |at: &str| format!("CARTESIAN_POINT('',({at},0.))");
    corners.iter().fold(step.to_owned(), |step, (from, to)| step.replacen(&point(from), &point(to), 1)).into_bytes()
}

/// Opens a file, which may take the place of an assembly already open: a STEP file is then
/// the one without a file of its own.
fn open(app: &mut ribbon::App, path: &Path) {
    let own = path.extension().is_some_and(|e| e == "dwasm").then_some(path);
    app.state_mut().state.push(AppAction::Open(Some(path.to_owned())));
    app.run_steps(3);
    ribbon::until(app, "the file to open", |app| {
        let assembly = &app.state().state.assembly;
        assembly.opening.is_none()
            && assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading() && s.doc.path() == own)
    });
    app.run_steps(4);
}

fn says(app: &ribbon::App, text: &str) -> bool {
    app.query_all_by_label_contains(text).next().is_some()
}

fn press(app: &mut ribbon::App, label: &str) {
    let rect = app.get_by_role_and_label(Role::Button, label).rect();
    ribbon::click_at(app, rect.center());
    app.run_steps(4);
}

const NOTICE: &str = "1 of 2 parts is close, not exact";

#[test]
fn an_assembly_opens_unsaved_is_worked_on_and_gets_its_files_at_the_first_save() {
    let case = ribbon::case("step-opens-first");
    let input: PathBuf = case.path("stack.stp");
    let dir = input.parent().unwrap().to_owned();
    std::fs::write(&input, stack()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    case.frame(&mut app, "opened");
    let doc = |app: &ribbon::App| app.state().state.assembly.session.as_ref().unwrap().doc.path().map(Path::to_owned);
    assert_eq!(doc(&app), None);
    assert_eq!(files(&dir), ["stack.stp"], "nothing is written before a save");

    // One notice, which blocks nothing: the check runs with it on screen.
    assert!(says(&app, NOTICE));
    let report = call(&mut app, "assembly_check_interference", json!({}))["report"].take();
    assert_eq!((&report["skipped"], &report["complete"]), (&json!([]), &json!(true)), "{report}");
    let found = |a: &str, b: &str| {
        let row = report["results"].as_array().unwrap().iter().find(|r| {
            let names = [r["a_label"].as_str().unwrap(), r["b_label"].as_str().unwrap()];
            names.iter().any(|n| n.contains(a)) && names.iter().any(|n| n.contains(b))
        });
        row.map(|r| (r["outcome"].as_str().unwrap().to_owned(), r["about"] == true))
    };
    assert_eq!(found("Low", "On"), Some(("touching".into(), true)), "{report}");
    assert_eq!(found("Low", "Sunk"), Some(("interferes".into(), true)), "{report}");
    assert_eq!(found("Plate", "Low"), Some(("touching".into(), true)), "{report}");
    assert_eq!(found("Low", "Far"), None, "a clear pair is counted, not listed");
    let sunk = report["results"].as_array().unwrap().iter().find(|r| r["outcome"] == "interferes").unwrap();
    let depth = sunk["depth_mm"]["lo"].as_f64().unwrap()..=sunk["depth_mm"]["hi"].as_f64().unwrap();
    assert!(depth.contains(&2.0) && depth.end() - depth.start() < 0.5, "{sunk}");
    press(&mut app, "OK");
    assert!(!says(&app, NOTICE));

    // It is edited, and a part is taken out, before it has a file.
    assert_eq!(app.state().state.assembly.session.as_ref().unwrap().components().len(), 5);
    let push = |app: &mut ribbon::App, action: AssemblyAction| {
        app.state_mut().state.push(AppAction::Assembly(action));
        app.run_steps(4);
    };
    let plate = {
        let s = app.state().state.assembly.session.as_ref().unwrap();
        s.doc.table().path(s.components()[0])
    };
    push(&mut app, AssemblyAction::Delete(Some(plate)));
    let out = dir.join("mine/stack.dwasm");
    push(&mut app, AssemblyAction::Save(Some(out.clone())));
    let written = ["mine/stack.dwasm", "mine/stack.parts/Disc.dwprt", "mine/stack.parts/Plate.dwprt", "stack.stp"];
    assert_eq!(files(&dir), written, "undo may still bring the plate back, so it has its file");
    assert_eq!(doc(&app).as_deref(), Some(out.as_path()));
    push(&mut app, AssemblyAction::Undo);
    push(&mut app, AssemblyAction::Save(None));
    assert_eq!(files(&dir), written, "a later save makes no second folder");
    drop(app);

    // What was saved opens whole in a fresh window, and nothing is missing or said again.
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &out);
    {
        let s = app.state().state.assembly.session.as_ref().unwrap();
        assert_eq!(s.components().len(), 5);
        let missing = s.doc.store().iter().any(|(_, d)| d.freshness == soliddraft_assembly::Freshness::Missing);
        assert!(!missing && !says(&app, "not found"));
    }
    open(&mut app, &input);
    assert_eq!(doc(&app), None);
    assert!(!says(&app, NOTICE), "a file is told about once");

    // It has never been saved, so another file takes its place only once that is answered, and so
    // does closing the window.
    let shut = |app: &mut ribbon::App| {
        let input = app.input_mut();
        input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.push(egui::ViewportEvent::Close);
        app.run_steps(4);
    };
    let ask = |app: &mut ribbon::App| {
        app.state_mut().state.push(AppAction::Open(Some(out.clone())));
        app.run_steps(4);
    };
    for close in [&ask as &dyn Fn(&mut ribbon::App), &shut] {
        close(&mut app);
        assert!(says(&app, "It has not been saved yet"));
        press(&mut app, "Cancel");
        let assembly = &app.state().state.assembly;
        assert!(assembly.opening.is_none() && assembly.session.is_some());
        assert_eq!(doc(&app), None);
    }
    // A file that went missing is told about.
    std::fs::remove_file(dir.join("mine/stack.parts/Disc.dwprt")).unwrap();
    ask(&mut app);
    case.frame(&mut app, "asked");
    press(&mut app, "Discard");
    ribbon::until(&mut app, "the saved one", |app| {
        app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading() && s.doc.path().is_some())
    });
    ribbon::until(&mut app, "the notice", |app| says(app, "was not found"));
    case.frame(&mut app, "missing");
}

/// Someone else's part and a surface that goes right through it, and through an exact part: the
/// surface has no corner near either.
#[test]
fn a_surface_through_a_part_is_a_clash_and_never_a_clean_check() {
    let case = ribbon::case("step-surface-through");
    let input = case.path("skin.stp");
    let part = |name: &str, step: Vec<u8>| StepDefinition {
        name: name.into(),
        part_number: name.into(),
        content: StepContent::Part { step, colour: None },
    };
    let at = |name: &str, definition: usize, x: f64, z: f64| StepComponent {
        name: name.into(),
        definition,
        translation_mm: [x, 0.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let plate = step_of(ProfileKind::Rectangle { width: 20.0, height: 16.0 }, 12.0).into_bytes();
    let placed =
        vec![at("Disc", 0, 0.0, 0.0), at("Skin", 1, 7.0, 3.0), at("Block", 2, 50.0, 0.0), at("On", 1, 0.0, 12.0)];
    let content = StepContent::Assembly(placed);
    let definitions = vec![
        part("Disc", loose_disc()),
        part("Skin", skin()),
        part("Block", plate),
        StepDefinition { name: "Cut".into(), part_number: "C".into(), content },
    ];
    let step = kernel().write_step_structure(&StepStructure { root: 3, definitions, problems: Vec::new() }).unwrap();
    std::fs::write(&input, step).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    case.frame(&mut app, "opened");
    let report = call(&mut app, "assembly_check_interference", json!({}))["report"].take();
    assert_eq!(report["skipped"], json!([]), "{report}");
    let rows = report["results"].as_array().unwrap();
    let row = |a: &str, b: &str| {
        let named = |r: &Value, of: &str| ["a_label", "b_label"].iter().any(|l| r[l].as_str().unwrap().contains(of));
        rows.iter().find(|r| named(r, a) && named(r, b)).unwrap_or_else(|| panic!("no {a} and {b}: {report}"))
    };
    assert_eq!(row("Disc", "Skin")["outcome"], "interferes", "{report}");
    assert_eq!(row("Block", "Skin")["outcome"], "interferes", "{report}");
    assert_eq!(row("Block", "On")["outcome"], "touching", "{report}");
}

#[test]
fn a_save_that_fails_leaves_no_file_and_the_assembly_unsaved() {
    let case = ribbon::case("step-save-fails");
    let input = case.path("stack.stp");
    let dir = input.parent().unwrap().to_owned();
    std::fs::write(&input, stack()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    // A folder stands where the assembly's file goes.
    let out = dir.join("taken.dwasm");
    std::fs::create_dir(&out).unwrap();
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(out.clone()))));
    app.run_steps(4);
    assert!(!dir.join("taken.parts").exists());
    assert!(app.state().state.assembly.session.as_ref().unwrap().doc.path().is_none());
    // Nothing was lost: it saves elsewhere.
    let out = dir.join("good.dwasm");
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(out.clone()))));
    app.run_steps(4);
    assert!(out.is_file() && dir.join("good.parts/Disc.dwprt").is_file());
}

#[test]
fn a_part_of_someone_else_shows_at_once_and_says_so_once() {
    let case = ribbon::case("step-part-opens-first");
    let input = case.path("disc.stp");
    std::fs::write(&input, loose_disc()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    for told in [true, false] {
        app.state_mut().state.push(AppAction::NewPart);
        app.run_steps(4);
        app.state_mut().state.push(AppAction::Open(Some(input.clone())));
        app.run_steps(3);
        ribbon::until(&mut app, "the part to open", |app| {
            let doc = &app.state().state.doc;
            doc.display_body().is_some() && !doc.proof_pending()
        });
        app.run_steps(4);
        assert!(app.state().state.import_dialog.is_none(), "nothing to answer");
        assert_eq!(says(&app, "This part is close, not exact"), told);
    }

    // What the part is read by says how closely its faces meet, with nothing asked.
    app.get_all_by_label("Props").next().expect("the Props tab").click();
    app.run_steps(4);
    case.frame(&mut app, "properties");
    assert!(says(&app, "Largest gap: About 0.1 mm between its faces."));

    // Precision: one press, and one sentence with the worst place, where the rim is off.
    ribbon::switch_workspace(&mut app, "inspect");
    let window = ribbon::window(&app);
    ribbon::click_button(&mut app, "Precision", window);
    ribbon::until(&mut app, "the measurement", |app| says(app, "its faces meet to within"));
    case.frame(&mut app, "measured");
    assert!(says(&app, "This part is not exact: its faces meet to within about 0.1"));
    assert!(says(&app, "Worst place: the edge between"));
    assert!(says(&app, "Volume ") && says(&app, "Area "));
}

#[test]
fn precision_measures_an_assembly_part_by_part_and_can_be_cancelled() {
    let case = ribbon::case("assembly-precision");
    let input = case.path("stack.stp");
    std::fs::write(&input, stack()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    press(&mut app, "OK");
    ribbon::run_command(&mut app, "check");
    if app.query_by_role_and_label(Role::Button, "Cancel").is_some() {
        press(&mut app, "Cancel");
        // It may end just before the press.
        if !says(&app, "parts is exact") {
            assert!(says(&app, "Cancelled."));
            press(&mut app, "Measure again");
        }
    }
    ribbon::until(&mut app, "the measurement", |app| says(app, "parts is exact"));
    case.frame(&mut app, "measured");
    assert!(says(&app, "1 of 2 parts is exact. The least precise is Disc: its faces meet to within about 0.1"));
    // An edit leaves the answer up and says it is of an earlier state.
    let first = {
        let s = app.state().state.assembly.session.as_ref().unwrap();
        s.doc.table().path(s.components()[0])
    };
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Delete(Some(first))));
    app.run_steps(6);
    assert!(says(&app, "The assembly has changed. These results are of it as it was."));
    app.state_mut().state.push(AppAction::BringUpToDate(Shown::Precision));
    app.run_steps(4);
    ribbon::until(&mut app, "the new measurement", |app| says(app, "Disc is not exact: its faces meet to within"));
    assert!(!says(&app, "These results are of it as it was."));
}

#[test]
fn precision_says_a_part_made_here_is_exact_and_which_steps_two_methods_build() {
    let case = ribbon::case("part-precision");
    let mut app = ribbon::app(ribbon::plate());
    let before = app.state().state.doc.model().part_json();
    ribbon::run_command(&mut app, "check");
    ribbon::until(&mut app, "the measurement", |app| says(app, "This part is exact."));
    assert!(says(&app, "Volume 48000.0 mm³ from the exact shape"));
    press(&mut app, "Details");
    ribbon::until(&mut app, "the second method", |app| says(app, "1 of 1 steps were built a second way too."));
    case.frame(&mut app, "measured");
    assert_eq!(app.state().state.doc.model().part_json(), before, "it measures and changes nothing");
    app.state_mut().state.push(AppAction::Undo);
    app.run_steps(5);
    assert!(says(&app, "This report is of the part as it was."));
    app.state_mut().state.push(AppAction::Redo);
    app.step();
    // A part that is still building is not measured, and the report stays.
    ribbon::until(&mut app, "the redone part", |app| app.state().state.doc.proof_state().current_proved_model());
    app.state_mut().state.push(AppAction::BringUpToDate(Shown::Precision));
    app.run_steps(4);
    ribbon::until(&mut app, "the new measurement", |app| says(app, "This part is exact."));
    assert!(!says(&app, "This report is of the part as it was."));
}

/// Opened parts that are close, not exact, hide each other in its views. Those views are the
/// drawing's own: it is up to date as it is made, until the assembly changes, and an update
/// brings it back.
#[test]
fn a_drawing_of_an_opened_assembly_is_out_of_date_only_after_a_change() {
    let case = ribbon::case("step-drawing");
    let input = case.path("stack.stp");
    let dir = input.parent().unwrap().to_owned();
    std::fs::write(&input, stack()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(dir.join("stack.dwasm")))));
    app.run_steps(4);
    let session = |app: &ribbon::App| app.state().state.drawing.session.as_ref().unwrap().is_up_to_date();
    let told = |app: &ribbon::App| soliddraft_app::behind::notice(&app.state().state, Shown::Drawing).map(|n| n.head);

    let made = call(&mut app, "assembly_make_drawing", json!({}));
    app.run_steps(4);
    case.frame(&mut app, "made");
    assert!(session(&app), "{:?}", told(&app));
    assert_eq!(told(&app), None);
    let hid = |app: &ribbon::App| {
        let drawing = &app.state().state.drawing.session.as_ref().unwrap().doc.drawing;
        drawing.sheets[0].views.iter().all(|v| v.geometry.curves.iter().any(|curve| !curve.visible))
    };
    assert!(hid(&app), "the parts hide each other in every view");
    let front = made["drawing"]["sheets"][0]["views"][1]["id"].clone();
    let across = json!({ "view": front, "through": [0, 0, 3], "direction": "vertical", "flip": false });
    call(&mut app, "drawing_section", across);
    assert!(session(&app) && hid(&app), "nor is a section through them out of date");
    call(&mut app, "drawing_export_svg", json!({ "path": dir.join("stack.svg") }));

    call(&mut app, "show_assembly", json!({}));
    let first = {
        let s = app.state().state.assembly.session.as_ref().unwrap();
        s.doc.table().path(s.components()[0])
    };
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Delete(Some(first))));
    app.run_steps(6);
    assert!(told(&app).is_some(), "a part was taken out of the assembly");
    call(&mut app, "drawing_rebuild", json!({}));
    app.run_steps(4);
    case.frame(&mut app, "updated");
    assert!(session(&app), "{:?}", told(&app));
    assert!(told(&app).is_none_or(|head| !head.contains("out of date")), "{:?}", told(&app));
}

/// The drawing's forms are among its properties, in a sheet that starts closed: the commands that
/// open one, or that place what is typed in one, open the sheet with it.
#[test]
fn a_drawing_command_brings_its_form_into_view() {
    let case = ribbon::case("drawing-forms");
    let mut app = ribbon::app(ribbon::plate());
    call(&mut app, "make_drawing", json!({ "template": "iso-a3" }));
    app.run_steps(4);
    let forms = [
        ("drawing_revision_table", "Add revision"),
        ("drawing_title_block", "Approved by width"),
        ("drawing_gdt", "Characteristic"),
        ("drawing_datum", "Letter"),
        ("drawing_surface_finish", "Material removed"),
        ("drawing_revision_symbol", "Revision field"),
        ("drawing_broken_out", "Broken-out depth"),
    ];
    for (command, field) in forms {
        app.state_mut().state.options_details = false;
        app.run_steps(2);
        ribbon::run_command(&mut app, command);
        assert!(says(&app, field), "{command}: {field}");
    }
    case.frame(&mut app, "broken-out");
}

/// Mass props shows the volume, the area, the centre and how far off they may be, with its pane
/// closed before: of the part when nothing is selected, of its body, and of a feature. The
/// assistant and a script read the same numbers and words.
#[test]
fn mass_props_shows_what_it_measured_of_the_part_its_body_or_a_feature() {
    use soliddraft_app::document::Selection;
    use soliddraft_app::panels::Pane;
    let case = ribbon::case("mass-props");
    let shown = |app: &mut ribbon::App, what: &str| {
        app.state_mut().state.close_pane(Pane::Props);
        app.run_steps(2);
        assert!(!app.state().state.properties_shown(), "{what}");
        ribbon::run_command(app, "mass_properties");
        ribbon::until(app, "the mass properties", |app| says(app, " mm³"));
        app.run_steps(2);
        case.frame(app, what);
        assert!(app.state().state.pane_shown(Pane::Props), "{what}");
    };
    // 60 x 40 x 20 mm: 48000 mm³ and 2 (2400 + 1200 + 800) mm², with its middle at half its height.
    for what in ["part", "body", "feature"] {
        let mut app = ribbon::app(ribbon::plate());
        let feature = app.state().state.doc.features.last().unwrap().id;
        app.state_mut().state.doc.selection = match what {
            "part" => None,
            "body" => Some(Selection::Body),
            _ => Some(Selection::Feature(feature)),
        };
        shown(&mut app, what);
        for row in ["48000 mm³", "8800 mm²", "0, 0, 10 mm", "none, the shape is exact"] {
            assert!(app.query_by_label(row).is_some(), "{what}: {row}");
        }
        let read = call(&mut app, "mass_properties", json!({}));
        assert_eq!((&read["volume_mm3"], &read["area_mm2"]), (&json!(48000.0), &json!(8800.0)));
        assert_eq!(read["centre_of_mass"], json!([0.0, 0.0, 10.0]));
        assert_eq!(read["mass_error"], "none, the shape is exact");
    }

    // A disc whose rim is 0.1 mm off its wall: 600 pi mm³, as near as it says.
    let input = case.path("disc.stp");
    std::fs::write(&input, loose_disc()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    app.state_mut().state.push(AppAction::Open(Some(input)));
    app.run_steps(3);
    ribbon::until(&mut app, "the part to open", |app| {
        let doc = &app.state().state.doc;
        doc.display_body().is_some() && !doc.proof_pending()
    });
    app.run_steps(4);
    shown(&mut app, "opened");
    let read = call(&mut app, "mass_properties", json!({}));
    let error = read["mass_error"].as_str().unwrap();
    let percent: f64 = error.trim_start_matches("within about ").trim_end_matches('%').parse().unwrap();
    let volume = read["volume_mm3"].as_f64().unwrap();
    let true_volume = 600.0 * std::f64::consts::PI;
    assert!((volume - true_volume).abs() <= percent / 100.0 * true_volume, "{volume} within {percent}%");
    assert!(app.query_by_label(error).is_some(), "{error}");
    assert!(says(&app, &format!("{volume} mm³ (estimate, within about {percent}%)")), "{volume} {error}");
}

/// Every panel of the assembly shows when its command runs with the options sheet and the Props
/// pane closed, in place of the one before it. Closed by hand and asked for again, it shows again.
#[test]
fn an_assembly_command_brings_its_panel_into_view() {
    let case = ribbon::case("assembly-panels");
    let input = case.path("stack.stp");
    std::fs::write(&input, stack()).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    open(&mut app, &input);
    press(&mut app, "OK");
    {
        let s = app.state_mut().state.assembly.session.as_mut().unwrap();
        let paths: Vec<_> = s.components().iter().map(|r| s.doc.table().path(*r)).collect();
        (s.selected, s.chosen) = (Some(paths[1].clone()), paths[1..3].to_vec());
    }
    let panels = [
        ("assembly_form_subassembly", "Subassembly file"),
        ("assembly_interference", "Check"),
        ("assembly_form_subassembly", "Subassembly file"),
        ("assembly_bom", "Bill of materials"),
        ("assembly_form_subassembly", "Subassembly file"),
    ];
    for (command, field) in panels {
        for again in [false, true] {
            ribbon::run_command(&mut app, command);
            assert!(app.state().state.properties_shown(), "{command}: its panel is in a closed sheet");
            assert!(says(&app, field), "{command}, again {again}: {field}");
            if command == "assembly_form_subassembly" {
                case.frame(&mut app, command);
            }
            let lit = |app: &ribbon::App| (soliddraft_app::commands::get(command).unwrap().active)(&app.state().state);
            let tile = command != "assembly_form_subassembly";
            assert_eq!(lit(&app), tile, "{command}: its tile is lit while its panel shows");
            press(&mut app, "Close options");
            assert!(!lit(&app), "{command}: its tile went out with its panel");
        }
    }
    // The sheet ends above the Motion panel, whose controls stay in reach.
    ribbon::run_command(&mut app, "assembly_bom");
    ribbon::run_command(&mut app, "assembly_motion");
    app.run_steps(4);
    case.frame(&mut app, "motion");
    let motion = egui::PanelState::load(&app.ctx, "motion_panel".into()).expect("the Motion panel").outer_rect;
    let sheet = app.get_by_label("Close options").rect();
    let area = app.ctx.memory(|m| m.area_rect(egui::Id::new("document_options_details"))).expect("the sheet");
    assert!(area.contains(sheet.center()) && !area.intersects(motion.shrink(1.0)), "{area:?} over {motion:?}");
    // With no part chosen it says what to do.
    let s = app.state_mut().state.assembly.session.as_mut().unwrap();
    (s.selected, s.chosen) = (None, Vec::new());
    ribbon::run_command(&mut app, "assembly_form_subassembly");
    assert!(says(&app, "Choose the parts in the tree"));
}

/// Two parts that have changed as often, one shown after the other in one window: the second is
/// drawn as it is in a window of its own, with its own shadow.
#[test]
fn a_part_shown_after_another_has_its_own_shadow() {
    let case = ribbon::case("own-shadow");
    // A disc whose body is the second its kernel made.
    let mut disc = Document::new("Disc", kernel());
    for profile in [ProfileKind::Rectangle { width: 9.0, height: 9.0 }, ProfileKind::Circle { diameter: 20.0 }] {
        if disc.can_undo() {
            disc.undo().unwrap();
        }
        let params = ExtrudeParams { profile, depth: 30.0, ..Default::default() };
        disc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    }
    let picture = |app: &mut ribbon::App, name: &str| {
        // A Mac shows and frames a new body from its GPU first, a hair larger than its mesh, and
        // a closer view asks for a finer mesh. The second fit frames the mesh the view ends on.
        for _ in 0..2 {
            ribbon::run_command(app, "zoom_fit");
            app.run_steps(60);
            ribbon::until(app, "the mesh this view ends on", |app| {
                let quality = app.state().state.doc.display_quality();
                !quality.pending() && quality.shown() == Some(quality.wanted())
            });
        }
        case.frame(app, name);
        let camera = &app.state().state.viewport.camera;
        ((camera.target, camera.distance), app.render().unwrap())
    };
    let mut alone = ribbon::app(disc);
    let (alone_view, expected) = picture(&mut alone, "alone");
    let mut after = ribbon::app(ribbon::plate());
    picture(&mut after, "before");
    // The same part with the same meshes, so that nothing but the window can differ.
    let mut disc = std::mem::replace(&mut alone.state_mut().state.doc, ribbon::blank());
    let plate = &after.state().state.doc;
    assert_ne!(plate.display_body(), disc.display_body());
    disc.mesh_version = plate.mesh_version;
    let version = disc.mesh_version;
    after.state_mut().state.doc = disc;
    let (after_view, shown) = picture(&mut after, "after");
    assert_eq!(after.state().state.doc.mesh_version, version, "the disc was meshed again");
    assert_eq!(after_view, alone_view, "the two windows look at it from elsewhere");
    let view = after.state().state.viewport.rect.shrink(4.0);
    let off = |x: u32, y: u32| (0..3).any(|c| shown.get_pixel(x, y)[c].abs_diff(expected.get_pixel(x, y)[c]) > 8);
    let wrong = (view.top() as u32..view.bottom() as u32)
        .flat_map(|y| (view.left() as u32..view.right() as u32).map(move |x| (x, y)))
        .filter(|(x, y)| off(*x, *y))
        .count();
    assert!(wrong < 50, "{wrong} pixels are not the disc's own picture");
}
