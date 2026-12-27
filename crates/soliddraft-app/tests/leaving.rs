//! An open form with work in it is never thrown away without asking: whichever command would close
//! it, its tab, the window or another document, and whichever form it is. Autosave keeps it, so a
//! crash or a reload brings it back as it was.

use egui::Key;
use egui_kittest::kittest::Queryable;
use soliddraft_app::app::{BodyAction, EditorAction, ProfileAction};
use soliddraft_app::commands;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::leaving::Answer;
use soliddraft_app::state::{AppAction, EditorParams};
use soliddraft_document::AutosavePolicy;
use soliddraft_form::Cage;

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::{App, app_unrendered, blank, plate};

fn push(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    app.run_steps(4);
}

/// Opens a freeform shape on the part and makes it taller.
fn shape(app: &mut App) -> Cage {
    push(app, AppAction::Body(BodyAction::StartFreeform));
    assert!(!app.state().state.form_holds_work(), "a shape nobody touched holds nothing");
    app.run_steps(10);
    ribbon::type_field(app, "Start: Length Z", "90");
    app.run_steps(10);
    assert!(app.state().state.form_holds_work());
    cage(app).expect("the shape is open")
}

fn cage(app: &mut App) -> Option<Cage> {
    app.state_mut().state.form().map(|form| form.cage().clone())
}

fn answer(app: &mut App, label: &str) {
    // The question stands in the middle of the window; the form's own Finish is at its side.
    let middle = app.ctx.content_rect().center();
    let buttons = app.get_all_by_role_and_label(egui::accesskit::Role::Button, label).map(|n| n.rect().center());
    let at = buttons.min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle))).unwrap();
    ribbon::click_at(app, at);
    app.run_steps(6);
}

fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-leaving-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn no_command_closes_a_form_that_holds_work_without_asking() {
    let mut app = app_unrendered(plate(), egui::vec2(1440.0, 900.0), 1.0);
    let kept = shape(&mut app);
    let mut asked = Vec::new();
    for command in commands::all() {
        let Some(action) = command.action_now(&app.state().state) else { continue };
        // These end the form on purpose, or open a window of the system's before anything else.
        match action {
            AppAction::Editor(EditorAction::Commit | EditorAction::Cancel)
            | AppAction::ImportStep(_)
            | AppAction::ImportIges(_)
            | AppAction::ImportMesh(_)
            | AppAction::ImportScan(_)
            | AppAction::ImportScene(_)
            | AppAction::RunScript
            | AppAction::SaveAsScript
            | AppAction::Export { .. }
            | AppAction::ExportFlatDxf { .. }
            | AppAction::ManufacturingPackage
            | AppAction::Assembly(_)
            | AppAction::Quit => continue,
            _ => {}
        }
        push(&mut app, action);
        let state = &mut app.state_mut().state;
        if state.leaving.take().is_some() {
            asked.push(command.id);
        }
        assert_eq!(state.form().map(|form| form.cage().clone()).as_ref(), Some(&kept), "{} lost the shape", command.id);
        // The next command starts from the part again.
        state.start = None;
        state.assembly.active = false;
        state.drawing.active = false;
        app.run_steps(1);
    }
    for id in ["sketch", "extrude", "fillet", "new_part", "open", "save"] {
        assert!(asked.contains(&id), "{id} should have asked: {asked:?}");
    }
}

#[test]
fn the_answer_finishes_gives_up_or_stays() {
    let mut app = app_unrendered(blank(), egui::vec2(1440.0, 900.0), 1.0);
    let kept = shape(&mut app);

    // The key that starts an extrusion asks, and Escape stays in the shape.
    app.key_press(Key::E);
    app.run_steps(4);
    assert!(app.query_by_label("Finish Freeform first?").is_some());
    app.key_press(Key::Escape);
    app.run_steps(4);
    assert!(app.query_by_label("Finish Freeform first?").is_none());
    assert_eq!(cage(&mut app).as_ref(), Some(&kept));

    push(&mut app, AppAction::StartSketch);
    answer(&mut app, "Keep editing");
    assert_eq!(cage(&mut app).as_ref(), Some(&kept));

    // Finish makes the body and then does what was asked.
    push(&mut app, AppAction::StartSketch);
    answer(&mut app, "Finish");
    let state = &app.state().state;
    assert_eq!(state.doc.features.len(), 1, "the shape is in the part");
    assert!(matches!(state.editor.as_ref().map(|form| &form.params), Some(EditorParams::PickPlane)));

    // The same goes for a form of any other feature, once something in it was changed.
    push(&mut app, AppAction::Editor(EditorAction::Cancel));
    push(&mut app, AppAction::Body(BodyAction::StartSlot));
    push(&mut app, AppAction::Body(BodyAction::StartOffset));
    assert!(app.state().state.leaving.is_none(), "a form nobody touched gives way");
    push(&mut app, AppAction::Body(BodyAction::StartSlot));
    if let Some(EditorParams::Slot(slot)) = app.state_mut().state.editor.as_mut().map(|form| &mut form.params) {
        slot.flip = !slot.flip;
    }
    push(&mut app, AppAction::Profile(ProfileAction::Extrude));
    assert!(app.query_by_label("Finish Slot first?").is_some());
    answer(&mut app, "Discard");
    let state = &app.state().state;
    assert_eq!(state.doc.features.len(), 1);
    assert!(!matches!(state.editor.as_ref().map(|form| &form.params), Some(EditorParams::Slot(_))));
}

#[test]
fn tabs_and_files_ask_before_they_take_the_place_of_a_form() {
    let dir = folder("files");
    let file = dir.join("Other.dwprt");
    let mut other = plate();
    soliddraft_app::file::save(&mut other, &file).unwrap();
    let mut app = app_unrendered(blank(), egui::vec2(1440.0, 900.0), 1.0);
    let kept = shape(&mut app);

    // A part that was read meanwhile waits for the answer, and is let go with "Keep editing".
    push(&mut app, AppAction::Open(Some(file.clone())));
    assert_eq!(cage(&mut app).as_ref(), Some(&kept));
    answer(&mut app, "Keep editing");
    assert_eq!((cage(&mut app).as_ref(), app.state().open_parts.total()), (Some(&kept), 1));

    // A new tab, then back: finished on the way out, the shape is in the part that waits.
    push(&mut app, AppAction::NewPartTab);
    answer(&mut app, "Finish");
    assert_eq!(app.state().open_parts.total(), 2);
    assert!(app.state().state.doc.features.is_empty());
    let first = app.state().open_parts.before[0].doc.model().id();
    let kept = shape(&mut app);
    push(&mut app, AppAction::BringPartForward(first));
    assert_eq!(cage(&mut app).as_ref(), Some(&kept));
    answer(&mut app, "Discard");
    assert_eq!(app.state().state.doc.features.len(), 1, "the first part, with its shape");

    // Quitting asks too, about the part the form is on.
    let kept = shape(&mut app);
    let root = egui::ViewportId::ROOT;
    app.input_mut().viewports.entry(root).or_default().events.push(egui::ViewportEvent::Close);
    app.step();
    let commands = &app.output().viewport_output[&root].commands;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
    app.input_mut().viewports.entry(root).or_default().events.clear();
    app.run_steps(4);
    assert!(app.state().state.closing.is_some());
    assert_eq!(cage(&mut app).as_ref(), Some(&kept));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_crash_gives_an_open_shape_back() {
    let dir = folder("crash");
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let root = dir.join("recovery");
    // The part itself is saved: only the open shape is not.
    let mut part = Document::new("Handle", soliddraft_app::startup::kernel());
    let profile = ProfileKind::Rectangle { width: 40.0, height: 30.0 };
    let params = ExtrudeParams { profile, depth: 10.0, ..Default::default() };
    part.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    soliddraft_app::file::save(&mut part, &dir.join("Handle.dwprt")).unwrap();
    let mut app = app_unrendered(part, egui::vec2(1440.0, 900.0), 1.0);
    app.state_mut().start_recovery(&root, AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 });
    let kept = shape(&mut app);
    app.run_steps(4);
    app.state_mut().state.recovery.as_mut().unwrap().flush();
    // Dropped without closing, as a crash leaves it.
    drop(app);

    let mut app = app_unrendered(blank(), egui::vec2(1440.0, 900.0), 1.0);
    app.state_mut().start_recovery(&root, AutosavePolicy::default());
    let offers = &app.state().state.recovery.as_ref().unwrap().offers;
    assert_eq!(offers.len(), 1, "the shape is offered although the part's file is up to date");
    let copy = offers[0].file.clone();
    push(&mut app, AppAction::RestoreRecovery(copy));
    assert_eq!(app.state().state.doc.features.len(), 1);
    assert_eq!(cage(&mut app).as_ref(), Some(&kept), "the shape is open as it was left");
    assert!(app.state().state.form_holds_work(), "and still asks before it is thrown away");
    push(&mut app, AppAction::Leave(Answer::Keep));
    soliddraft_app::file::set_config_dir(None);
    std::fs::remove_dir_all(dir).unwrap();
}
