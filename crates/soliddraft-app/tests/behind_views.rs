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
use soliddraft_app::renders::{Shot, export};
use soliddraft_app::state::AppAction;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::DocumentId;
use std::path::{Path, PathBuf};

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
            && state.assembly.session.as_ref().is_none_or(|s| !s.doc.is_loading() && !s.doc.check_pending())
    });
    app.run_steps(4);
}

/// Makes and saves a block 10 mm high in the active part tab.
fn part(app: &mut ribbon::App, file: &Path, width: f64) {
    tool(app, "new_part", json!({}));
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": 20 });
    tool(app, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    tool(app, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    tool(app, "save", json!({ "path": file }));
}

/// Makes and saves an assembly of the active part, with the document in `beside` next to it.
fn assembly(app: &mut ribbon::App, file: &Path, beside: Option<&Path>) {
    tool(app, "make_assembly", json!({}));
    tool(app, "assembly_save", json!({ "path": file }));
    if let Some(beside) = beside {
        tool(app, "insert_component", json!({ "paths": [beside], "placement": { "translation": [60, 0, 0] } }));
        tool(app, "assembly_save", json!({ "path": file }));
    }
}

/// A saved block 10 mm high in an assembly with a bolt beside it, and a drawing of that.
fn rig(app: &mut ribbon::App, case: &ribbon::Case) -> PathBuf {
    let files = ["bolt.dwprt", "block.dwprt", "rig.dwasm"].map(|name| case.path(name));
    part(app, &files[0], 8.0);
    part(app, &files[1], 40.0);
    assembly(app, &files[2], Some(&files[0]));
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

const BEHIND: &str = "block has changed. The assembly shows it as it was.";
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
    let other = another_part(&mut app);
    assert_ne!(other, block);
    for shown in CHAIN {
        assert!(text(&app, shown).starts_with("block has changed. "), "{shown:?}: {}", text(&app, shown));
    }
    act(&mut app, AssemblyAction::Show);
    app.get_by_role_and_label(Role::Label, BEHIND);
    case.frame(&mut app, "assembly-behind");
    // The exploded view is of the same parts.
    tool(&mut app, "assembly_auto_explode", json!({}));
    tool(&mut app, "assembly_explode", json!({ "exploded": true }));
    settle(&mut app);
    app.get_by_role_and_label(Role::Label, BEHIND);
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
    assert_eq!(text(&app, Shown::Assembly), "Updated to the changed block", "its own undo is still offered");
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
    let update = app.get_by_role_and_label(Role::Label, BEHIND).rect();
    ribbon::click_button(&mut app, "Update", update);
    settle(&mut app);
    assert!(
        text(&app, Shown::Assembly).contains("Not updated: Fillet1 in block failed. "),
        "{}",
        text(&app, Shown::Assembly)
    );
    assert_eq!(height(&app), 10.0);
    case.frame(&mut app, "refused");

    // Put right in its own tab, it can be: the refusal is over.
    act(&mut app, AssemblyAction::ShowPart);
    push(&mut app, AppAction::Undo);
    push(&mut app, AppAction::BringPartForward(other));
    act(&mut app, AssemblyAction::Show);
    assert_eq!(text(&app, Shown::Assembly), BEHIND);
    push(&mut app, AppAction::BringUpToDate(Shown::Assembly));
    assert_eq!(height(&app), 25.0);
    // The saved assembly now shows what no file has, and offers to save it.
    tool(&mut app, "assembly_save", json!({ "path": case.path("rig.dwasm") }));
    push(&mut app, AppAction::CloseNotice(Shown::Assembly));
    let notice = said(&app, Shown::Assembly).unwrap();
    assert_eq!(notice.text(), "block is not saved. The assembly shows changes that its file does not have.");
    push(&mut app, notice.buttons[0].1.clone());
    assert_eq!(said(&app, Shown::Assembly), None);
}

/// Adds a part in a tab of its own, which comes to the front.
fn another_part(app: &mut ribbon::App) -> DocumentId {
    app.get_by_label("New tab").click();
    app.run_steps(5);
    app.get_by_label("New part (.dwprt)").click();
    settle(app);
    app.state().state.doc.model().id()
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
    app.get_by_role_and_label(Role::Label, BEHIND);
}

fn picture(app: &mut ribbon::App, path: &Path) -> Vec<u8> {
    let shot = Shot { size: [320, 240], ..Shot::default() };
    export(&mut app.state_mut().state, &shot, path).unwrap();
    std::fs::read(path).unwrap()
}

/// A file written from an old state belongs to its document: no other names it or writes it, and
/// Update leaves it alone once someone else changed it.
#[test]
fn an_old_file_is_written_over_only_for_its_own_document_and_as_it_was_written() {
    let case = ribbon::case("behind-files");
    let mut app = ribbon::app(ribbon::blank());
    rig(&mut app, &case);
    deepen(&mut app, 15.0);
    act(&mut app, AssemblyAction::Show);
    let png = case.path("rig.png");
    let old = picture(&mut app, &png);
    let named = format!("{BEHIND} So does rig.png, which Update writes again.");
    assert_eq!(text(&app, Shown::Assembly), named);

    act(&mut app, AssemblyAction::ShowPart);
    another_part(&mut app);
    part(&mut app, &case.path("other.dwprt"), 90.0);
    assembly(&mut app, &case.path("other.dwasm"), None);
    act(&mut app, AssemblyAction::Show);
    assert_eq!(said(&app, Shown::Assembly), None);
    act(&mut app, AssemblyAction::Update);
    assert_eq!(std::fs::read(&png).unwrap(), old, "another assembly's Update leaves it");

    tool(&mut app, "open", json!({ "path": case.path("rig.dwasm") }));
    settle(&mut app);
    assert_eq!(text(&app, Shown::Assembly), named);
    std::fs::write(&png, b"the user's own work").unwrap();
    push(&mut app, AppAction::BringUpToDate(Shown::Assembly));
    assert_eq!(height(&app), 15.0);
    assert_eq!(std::fs::read(&png).unwrap(), b"the user's own work");
    let left = "Updated to the changed block. rig.png has changed since it was written, so Update left it alone.";
    assert_eq!(text(&app, Shown::Assembly), left);
    case.frame(&mut app, "left-alone");
    // Only the user can say that it may go.
    push(&mut app, AppAction::WriteOver(Shown::Assembly));
    ribbon::until(&mut app, "the picture is written", |app| !soliddraft_app::renders::exporting(&app.state().state));
    assert_eq!(text(&app, Shown::Assembly), "Updated to the changed block");
    let new = std::fs::read(&png).unwrap();
    assert!(new.starts_with(b"\x89PNG") && new != old);
}

/// The copy changed last stands for a part open in two tabs; the other says that it is older. A
/// report stays with the copy it is of.
#[test]
fn a_part_open_in_two_tabs_is_one_part() {
    let case = ribbon::case("behind-two-tabs");
    let mut app = ribbon::app(ribbon::blank());
    let file = rig(&mut app, &case);
    act(&mut app, AssemblyAction::ShowPart);
    let block = app.state().state.doc.model().id();
    // A second copy of the file, which Open itself does not make of an unchanged one.
    let kernel = app.state().state.doc.kernel().clone();
    let copy = soliddraft_app::file::open_in_window(&file, kernel, None).unwrap();
    let window = app.state_mut();
    window.open_parts.park_active(&mut window.state, copy);
    app.run_steps(6);
    deepen(&mut app, 25.0);
    tool(&mut app, "save", json!({ "path": file }));
    app.state_mut().state.assembly.session.as_mut().unwrap().assume_quick();
    act(&mut app, AssemblyAction::Show);
    assert_eq!(height(&app), 25.0);

    act(&mut app, AssemblyAction::ShowPart);
    push(&mut app, AppAction::Precision);
    ribbon::until(&mut app, "the measurement", |app| app.query_by_label("This part is exact.").is_some());
    push(&mut app, AppAction::BringPartForward(block));
    let older = "block was changed in another tab. This tab shows it as it was.";
    assert_eq!(text(&app, Shown::Part), older);
    // The app looks at the files every two seconds, and finds what the other tab saved.
    let looked = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < looked {
        app.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(text(&app, Shown::Part), older);
    assert_eq!(text(&app, Shown::Precision), "This report is of block. The part in front is block.");
    case.frame(&mut app, "older-tab");
    app.state_mut().state.assembly.session.as_mut().unwrap().assume_quick();
    act(&mut app, AssemblyAction::Show);
    assert_eq!(height(&app), 25.0, "the old copy in front is no edit");
    let show = said(&app, Shown::Part).unwrap().buttons[0].1.clone();
    push(&mut app, show);
    assert_eq!(said(&app, Shown::Part), None);
    assert_eq!(said(&app, Shown::Precision), None);
}

/// A part inside a sub-assembly: the banner, the status line, Update and the files all say the
/// same.
#[test]
fn a_part_inside_a_subassembly_has_one_answer() {
    let case = ribbon::case("behind-inside");
    let mut app = ribbon::app(ribbon::blank());
    let [block, sub, bolt, rig] = ["block.dwprt", "sub.dwasm", "bolt.dwprt", "rig.dwasm"].map(|name| case.path(name));
    part(&mut app, &block, 40.0);
    assembly(&mut app, &sub, None);
    part(&mut app, &bolt, 8.0);
    assembly(&mut app, &rig, Some(&sub));
    act(&mut app, AssemblyAction::ShowPart);
    push(&mut app, AppAction::Open(Some(block.clone())));
    deepen(&mut app, 25.0);
    tool(&mut app, "save", json!({ "path": block }));
    app.state_mut().state.assembly.session.as_mut().unwrap().assume_quick();
    act(&mut app, AssemblyAction::Show);
    let inside = "block has changed. The assembly shows it as it was. It is in sub: open that, update it and save it.";
    assert_eq!(text(&app, Shown::Assembly), inside);
    act(&mut app, AssemblyAction::Update);
    let note = app.state().state.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(note.starts_with("block has changed. ") && note.contains("It is in sub: "), "{note}");
    picture(&mut app, &case.path("rig.png"));
    assert_eq!(text(&app, Shown::Assembly), format!("{inside} So does rig.png."));
}

/// Files changed outside the app: below a drawing whose assembly is closed, below an open
/// assembly, and one that was missing when Update was refused.
#[test]
fn a_change_made_on_the_disk_is_noticed() {
    let case = ribbon::case("behind-disk");
    let mut app = ribbon::app(ribbon::blank());
    let block = rig(&mut app, &case);
    let sheet = case.path("rig.dwdrw");
    tool(&mut app, "drawing_save", json!({ "path": sheet }));
    let was = std::fs::read(&block).unwrap();
    deepen(&mut app, 25.0);
    let now = app.state().state.doc.model().to_bytes().unwrap();
    drop(app);

    let mut app = ribbon::app(ribbon::blank());
    tool(&mut app, "open", json!({ "path": sheet }));
    settle(&mut app);
    // The drawing opened its assembly, which the user closes.
    let close = |label: &str| label.starts_with("Close ") && label.ends_with(".dwasm");
    app.query_all_by(|node| node.label().is_some_and(|label| close(&label))).next().expect("Close on its tab").click();
    settle(&mut app);
    assert!(app.state().state.assembly.session.is_none());
    assert_eq!(said(&app, Shown::Drawing), None);
    // The files have been looked at once by now, so what follows is a change.
    for _ in 0..2 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        app.run_steps(5);
    }
    std::fs::write(&block, &now).unwrap();
    let behind = "block has changed. The drawing shows it as it was.";
    ribbon::until(&mut app, "the drawing says so", |app| text(app, Shown::Drawing) == behind);
    case.frame(&mut app, "closed-assembly");
    push(&mut app, AppAction::BringUpToDate(Shown::Drawing));
    ribbon::until(&mut app, "the drawing is brought along", |app| {
        said(app, Shown::Drawing).is_some_and(|n| n.tone == Tone::Updated)
    });
    settle(&mut app);
    assert_eq!(height(&app), 25.0);

    act(&mut app, AssemblyAction::Show);
    std::fs::write(&block, &was).unwrap();
    ribbon::until(&mut app, "the assembly says so", |app| text(app, Shown::Assembly) == BEHIND);
    let (bolt, away) = (case.path("bolt.dwprt"), case.path("away.txt"));
    std::fs::rename(&bolt, &away).unwrap();
    push(&mut app, AppAction::BringUpToDate(Shown::Assembly));
    assert!(text(&app, Shown::Assembly).starts_with("block has changed. Not updated: "));
    std::fs::rename(&away, &bolt).unwrap();
    ribbon::until(&mut app, "the refusal is over", |app| text(app, Shown::Assembly) == BEHIND);
}
