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

/// Closing or quitting saves a part that waits in its tab without a word lost of the form that is
/// open on the part in front.
#[test]
fn saving_another_tab_asks_about_the_form_in_front() {
    let dir = folder("tabs");
    let file = dir.join("Waiting.dwprt");
    let mut app = app_unrendered(plate(), egui::vec2(1440.0, 900.0), 1.0);
    soliddraft_app::file::save(&mut app.state_mut().state.doc, &file).unwrap();
    let params = ExtrudeParams {
        profile: ProfileKind::Rectangle { width: 5.0, height: 5.0 },
        depth: 40.0,
        ..Default::default()
    };
    app.state_mut().state.doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    let saved = || std::fs::read(&file).unwrap();
    let before = saved();
    push(&mut app, AppAction::NewPartTab);
    let kept = shape(&mut app);
    let ask_to_save = |app: &mut App| {
        app.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        app.step();
        app.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.clear();
        app.run_steps(4);
        assert!(app.query_by_label("Save changes to Waiting.dwprt?").is_some());
        answer(app, "Save");
    };

    ask_to_save(&mut app);
    assert!(app.query_by_label("Finish Freeform first?").is_some());
    answer(&mut app, "Keep editing");
    assert_eq!(cage(&mut app).as_ref(), Some(&kept), "the shape is still open");
    assert!(app.state().state.closing.is_none() && saved() == before, "and nothing was saved or closed");
    assert_eq!(app.state().open_parts.total(), 2);

    ask_to_save(&mut app);
    answer(&mut app, "Finish");
    assert_ne!(saved(), before, "the part that waited is saved");
    let parts = app.state().open_parts.before.iter().chain(&app.state().open_parts.after).map(|part| &part.doc);
    let shapes = parts.chain([&app.state().state.doc]).filter(|part| part.features.iter().any(|f| f.name == "Form1"));
    assert_eq!(shapes.count(), 1, "and the shape is in its own part");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Undo with a changed form open, answered with Finish, keeps what was finished.
#[test]
fn an_undo_does_not_take_a_finished_form_away() {
    let mut app = app_unrendered(blank(), egui::vec2(1440.0, 900.0), 1.0);
    let extrude = ExtrudeParams {
        profile: ProfileKind::Rectangle { width: 40.0, height: 30.0 },
        depth: 10.0,
        ..Default::default()
    };
    let id = app
        .state_mut()
        .state
        .doc
        .apply(Command::AddExtrude { params: extrude, via_assistant: false })
        .unwrap()
        .expect("the extrusion");
    push(&mut app, AppAction::Editor(EditorAction::EditFeature(id)));
    ribbon::type_field(&mut app, "Depth value", "25");
    assert!(app.state().state.form_holds_work());
    push(&mut app, AppAction::Undo);
    answer(&mut app, "Finish");
    app.run_steps(10);
    let state = &app.state().state;
    assert!(state.editor.is_none() && state.leaving.is_none());
    let kind = &state.doc.feature(id).expect("the extrusion").kind;
    assert!(format!("{kind:?}").contains("depth: 25.0"), "{kind:?}");
}

/// After a crash with several things open, every one of them comes back, and none takes the place
/// of another without asking.
#[test]
fn every_copy_a_crash_left_can_be_restored() {
    use soliddraft_app::drawing::document::DrawingDoc;
    use soliddraft_app::recovery::Recovery;
    use soliddraft_document::DocKind;

    let dir = folder("several");
    let root = dir.join("recovery");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 0 };
    let now = std::time::Instant::now();
    // Two sessions that crashed, each with a part and a drawing.
    let mut ids = Vec::new();
    for depth in [10.0, 20.0] {
        let mut part = Document::new(&format!("Part {depth}"), soliddraft_app::startup::kernel());
        let profile = ProfileKind::Rectangle { width: 40.0, height: 30.0 };
        let params = ExtrudeParams { profile, depth, ..Default::default() };
        part.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        let mut drawing = DrawingDoc::new(soliddraft_drawing::fixture::bracket_a3());
        drawing.touch();
        ids.push((part.model().id(), drawing.id));
        let mut session = Recovery::start(&root, policy).unwrap();
        for after in [0, 2] {
            session.tick(&[(&part, None)], None, Some(&drawing), "test", now + std::time::Duration::from_secs(after));
        }
        session.flush();
        drop(session);
    }

    let mut app = app_unrendered(blank(), egui::vec2(1440.0, 900.0), 1.0);
    app.state_mut().start_recovery(&root, AutosavePolicy::default());
    let copies = |app: &App, kind| {
        let offers = &app.state().state.recovery.as_ref().unwrap().offers;
        offers.iter().filter(|copy| copy.record.kind == kind).map(|copy| copy.file.clone()).collect::<Vec<_>>()
    };
    let parts = copies(&app, DocKind::Part);
    assert_eq!((parts.len(), copies(&app, DocKind::Drawing).len()), (2, 2));
    for copy in parts {
        push(&mut app, AppAction::RestoreRecovery(copy));
    }
    let open = &app.state().open_parts;
    let mut found: Vec<_> = open.before.iter().chain(&open.after).map(|part| part.doc.model().id()).collect();
    found.push(app.state().state.doc.model().id());
    assert_eq!(found.len(), 2, "each has a tab, and the blank part gave way");
    assert!(ids.iter().all(|(part, _)| found.contains(part)));

    // One drawing is open at a time, so the second one asks about the first.
    let drawings = copies(&app, DocKind::Drawing);
    push(&mut app, AppAction::RestoreRecovery(drawings[0].clone()));
    let first = app.state().state.drawing.session.as_ref().unwrap().doc.id;
    push(&mut app, AppAction::RestoreRecovery(drawings[1].clone()));
    assert!(app.state().state.closing.is_some());
    assert_eq!(app.state().state.drawing.session.as_ref().unwrap().doc.id, first);
    answer(&mut app, "Cancel");
    assert_eq!(copies(&app, DocKind::Drawing), drawings[1..], "the second is still offered");
    push(&mut app, AppAction::RestoreRecovery(drawings[1].clone()));
    answer(&mut app, "Discard");
    assert_ne!(app.state().state.drawing.session.as_ref().unwrap().doc.id, first);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// No tool puts another part in place of the open one while a form on it holds work, whichever way
/// it comes to do so.
#[test]
fn no_tool_replaces_a_part_with_a_form_at_work() {
    use serde_json::{Value, json};
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_assistant::{Caller, ToolHost};
    let dir = folder("tools");
    let [part, other, drawing] = ["part.dwprt", "other.dwprt", "part.dwdrw"].map(|name| dir.join(name));
    let mut app = app_unrendered(plate(), egui::vec2(1440.0, 900.0), 1.0);
    let call = |app: &mut App, tool: &str, input: Value| {
        let caller = Caller::Mcp { client: "test".into() };
        AppTools { state: &mut app.state_mut().state }.call(tool, input, &caller)
    };
    for (tool, input) in [
        ("save", json!({ "path": part })),
        ("make_drawing", json!({ "template": "iso-a3" })),
        ("drawing_save", json!({ "path": drawing })),
        ("new_part", json!({})),
        ("sketch", json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,0,0],"width":40,"height":30}]})),
        ("extrude", json!({"sketch":"Sketch1","depth":12,"flip":false})),
        ("save", json!({ "path": other })),
        ("drawing_show_part", json!({})),
    ] {
        let out = call(&mut app, tool, input);
        assert!(!out.is_error, "{tool}: {}", out.content);
    }
    // The window finds the drawing's part while no form is open.
    app.run_steps(4);
    let kept = shape(&mut app);
    // With the drawing in front its tools have a part to look for.
    assert!(!call(&mut app, "show_drawing", json!({})).is_error);
    let open = app.state().state.doc.model().id();
    for (tool, input, refused) in [
        ("new_part", json!({}), true),
        ("open", json!({ "path": part }), true),
        ("open", json!({ "path": drawing }), true),
        ("drawing_rebuild", json!({}), true),
        ("drawing_repair_reference", json!({ "path": part }), false),
        ("drawing_replace_model", json!({ "path": part }), false),
    ] {
        let out = call(&mut app, tool, input.clone());
        assert_eq!(out.content.contains("finish or cancel it first"), refused, "{tool} {input}: {}", out.content);
        assert_eq!(app.state().state.doc.model().id(), open, "{tool} replaced the part");
        assert_eq!(cage(&mut app).as_ref(), Some(&kept), "{tool} closed the form");
    }
    // A form with nothing in it goes with its part.
    push(&mut app, AppAction::Editor(EditorAction::Cancel));
    push(&mut app, AppAction::Body(BodyAction::StartFreeform));
    assert!(!call(&mut app, "show_drawing", json!({})).is_error);
    assert!(app.state().state.editor.is_some());
    let out = call(&mut app, "drawing_rebuild", json!({}));
    assert!(!out.is_error, "{}", out.content);
    assert_ne!(app.state().state.doc.model().id(), open);
    assert!(app.state().state.editor.is_none(), "no form is left over another part");
    std::fs::remove_dir_all(dir).unwrap();
}
