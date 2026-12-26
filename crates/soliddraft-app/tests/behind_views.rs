//! A part changes, and every view and result made from it says so in one banner, whose button
//! brings it up to date with everything in between. Then what the banner says when it cannot,
//! what is brought along by itself, and the undo of both.

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::assembly_report::ReportAction;
use soliddraft_app::behind::banner::{Notice, Tone};
use soliddraft_app::behind::{Shown, notice};
use soliddraft_app::document::{Command, FilletParams};
use soliddraft_app::interference::InterferenceAction;
use soliddraft_app::state::AppAction;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use std::path::PathBuf;

#[path = "support/ui.rs"]
mod ribbon;

fn tool(app: &mut ribbon::App, name: &str, input: Value) {
    let state = &mut app.state_mut().state;
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    assert!(!out.is_error, "{name}: {}", out.content);
}

fn push(app: &mut ribbon::App, action: AppAction) {
    app.state_mut().state.push(action);
    settle(app);
}

fn act(app: &mut ribbon::App, action: AssemblyAction) {
    push(app, AppAction::Assembly(action));
}

fn settle(app: &mut ribbon::App) {
    app.run_steps(4);
    ribbon::until(app, "the documents rest", |app| {
        let state = &app.state().state;
        !state.doc.proof_pending()
            && state.assembly.drawing_job.is_none()
            && state.assembly.session.as_ref().is_none_or(|s| !s.doc.is_loading())
    });
    app.run_steps(4);
}

/// A saved block 10 mm high in an assembly with a bolt beside it, and a drawing of that.
fn rig(app: &mut ribbon::App, case: &ribbon::Case) -> PathBuf {
    let files = ["bolt.dwprt", "block.dwprt", "rig.dwasm"].map(|name| case.path(name));
    for (file, width) in [(&files[0], 8.0), (&files[1], 40.0)] {
        tool(app, "new_part", json!({}));
        let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": 20 });
        tool(app, "sketch", json!({ "plane": "top", "shapes": [shape] }));
        tool(app, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        tool(app, "save", json!({ "path": file }));
    }
    tool(app, "make_assembly", json!({}));
    tool(app, "assembly_save", json!({ "path": files[2] }));
    tool(app, "insert_component", json!({ "paths": [files[0]], "placement": { "translation": [60, 0, 0] } }));
    tool(app, "assembly_save", json!({ "path": files[2] }));
    tool(app, "assembly_make_drawing", json!({}));
    act(app, AssemblyAction::Interference(InterferenceAction::Check));
    act(app, AssemblyAction::Report(ReportAction::Measure));
    let [_, block, _] = files;
    block
}

fn deepen(app: &mut ribbon::App, depth: f64) {
    act(app, AssemblyAction::ShowPart);
    tool(app, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": depth, "flip": false }));
    settle(app);
}

fn said(app: &ribbon::App, shown: Shown) -> Option<Notice> {
    notice(&app.state().state, shown)
}

fn text(app: &ribbon::App, shown: Shown) -> String {
    said(app, shown).map(|n| n.text()).unwrap_or_default()
}

/// The height of the block as the assembly has it.
fn height(app: &ribbon::App) -> f64 {
    let s = app.state().state.assembly.session.as_ref().unwrap();
    s.doc.table().bounds(s.components()[0]).max.z
}

const CHAIN: [Shown; 5] = [Shown::Assembly, Shown::Drawing, Shown::Interference, Shown::Mass, Shown::Bill];

#[test]
fn every_view_of_a_changed_part_says_so_and_one_click_brings_it_along() {
    let case = ribbon::case("behind-views");
    let mut app = ribbon::app(ribbon::blank());
    rig(&mut app, &case);
    for shown in CHAIN {
        assert_eq!(said(&app, shown), None, "{shown:?}");
    }

    // The edit is in no file, and another part takes the active tab after it.
    deepen(&mut app, 25.0);
    let block = app.state().state.doc.model().id();
    app.get_by_label("New tab").click();
    app.run_steps(5);
    app.get_by_label("New part (.dwprt)").click();
    settle(&mut app);
    assert_ne!(app.state().state.doc.model().id(), block);
    for shown in CHAIN {
        assert!(text(&app, shown).starts_with("block has changed. "), "{shown:?}: {}", text(&app, shown));
    }
    act(&mut app, AssemblyAction::Show);
    app.get_by_role_and_label(Role::Label, "block has changed. The assembly shows it as it was.");
    case.frame(&mut app, "assembly-behind");
    // The exploded view is of the same parts.
    tool(&mut app, "assembly_auto_explode", json!({}));
    tool(&mut app, "assembly_explode", json!({ "exploded": true }));
    settle(&mut app);
    app.get_by_role_and_label(Role::Label, "block has changed. The assembly shows it as it was.");
    push(&mut app, AppAction::BringUpToDate(Shown::Assembly));
    assert_eq!(height(&app), 25.0);
    assert!(app.state().state.assembly.session.as_ref().unwrap().doc.is_exploded(), "the view stays as it was");
    act(&mut app, AssemblyAction::Undo);
    act(&mut app, AssemblyAction::Undo);

    // Update over the drawing brings the assembly along, then the drawing.
    app.query_all_by_label_contains(".dwdrw").next().expect("the drawing's tab").click();
    settle(&mut app);
    assert!(app.state().state.drawing.is_active());
    push(&mut app, AppAction::BringUpToDate(Shown::Drawing));
    assert_eq!(height(&app), 25.0);
    let sheet = app.state().state.drawing.session.as_ref().unwrap();
    assert!(sheet.is_up_to_date());
    assert_eq!(said(&app, Shown::Drawing).map(|n| n.tone), Some(Tone::Updated), "{}", text(&app, Shown::Drawing));
    // Results stay as they were until they are asked for again.
    for shown in [Shown::Interference, Shown::Mass] {
        assert!(text(&app, shown).starts_with("The assembly has changed. "), "{shown:?}: {}", text(&app, shown));
        push(&mut app, AppAction::BringUpToDate(shown));
        assert_eq!(said(&app, shown), None, "{shown:?}");
    }

    // Undone, each shows what it did, and says so again.
    push(&mut app, AppAction::UndoUpdate(Shown::Assembly));
    assert_eq!(height(&app), 10.0);
    for shown in CHAIN {
        assert!(text(&app, shown).starts_with("block has changed. "), "{shown:?}: {}", text(&app, shown));
    }

    // A part that cannot be built cannot be taken in, and the banner says so where it is.
    act(&mut app, AssemblyAction::ShowPart);
    push(&mut app, AppAction::BringPartForward(block));
    break_a_fillet(&mut app);
    act(&mut app, AssemblyAction::Show);
    let update = app.get_by_role_and_label(Role::Label, "block has changed. The assembly shows it as it was.").rect();
    ribbon::click_button(&mut app, "Update", update);
    settle(&mut app);
    assert!(text(&app, Shown::Assembly).contains("Not updated: Fillet1 in "), "{}", text(&app, Shown::Assembly));
    assert_eq!(height(&app), 10.0);
    case.frame(&mut app, "refused");
}

/// Gives the open block a fillet that fits, then makes it too large: a new one that does not fit
/// is not added at all.
fn break_a_fillet(app: &mut ribbon::App) {
    let doc = &app.state().state.doc;
    let edge = doc.edge_ref(doc.edges[0].id).unwrap();
    let mut params = FilletParams { edges: vec![edge], radius: 1.0, style: Default::default() };
    push(app, AppAction::Command(Command::AddFillet { params: params.clone() }));
    let id = app.state().state.doc.features.last().unwrap().id;
    params.radius = 500.0;
    push(app, AppAction::Command(Command::EditFillet { id, params }));
    assert!(app.state().state.failed_feature().is_some(), "the fillet is too large");
}

#[test]
fn a_saved_edit_is_followed_by_itself_and_an_undone_update_is_not_made_again() {
    let case = ribbon::case("behind-follows");
    let mut app = ribbon::app(ribbon::blank());
    let block = rig(&mut app, &case);

    // Not before it is saved, and not while the user has it off.
    deepen(&mut app, 15.0);
    act(&mut app, AssemblyAction::Show);
    assert_eq!(height(&app), 10.0, "an edit that is not saved may never be");
    act(&mut app, AssemblyAction::SetAutoUpdate(false));
    tool(&mut app, "save", json!({ "path": block }));
    settle(&mut app);
    assert_eq!(height(&app), 10.0);
    act(&mut app, AssemblyAction::SetAutoUpdate(true));

    deepen(&mut app, 25.0);
    tool(&mut app, "save", json!({ "path": block }));
    // Whatever the machine, this counts as quick.
    app.state_mut().state.assembly.session.as_mut().unwrap().assume_quick();
    act(&mut app, AssemblyAction::Show);
    assert_eq!(height(&app), 25.0);
    app.get_by_role_and_label(Role::Label, "Updated to the changed block");
    case.frame(&mut app, "followed");
    app.get_by_role_and_label(Role::Button, "Undo update").click();
    settle(&mut app);
    assert_eq!(height(&app), 10.0, "undone, it waits for the button");
    app.get_by_role_and_label(Role::Label, "block has changed. The assembly shows it as it was.");
}
