//! Cancel stops an edit still building. The part returns to its last accepted state, and
//! the build is stopped part way rather than run to its end. The kernel's own stop, on a
//! cut that runs for minutes, is checked in `soliddraft-kernel-catallax`.

mod gated;
#[path = "support/ui.rs"]
mod ribbon;

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable;
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, ExtrudeParams, FeatureId, FeatureStatus};
use soliddraft_app::state::{AppAction, AppState, NoteKind};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

struct Release(Arc<gated::Gated>);

impl Drop for Release {
    fn drop(&mut self) {
        let mut rules = self.0.rules.lock().unwrap();
        rules.hold = None;
        rules.spin = None;
        rules.hold_export = false;
        self.0.changed.notify_all();
    }
}

/// A 25 mm extrusion, built and accepted, on the gated kernel, and the window on it.
fn extrusion(name: &str) -> (Arc<gated::Gated>, FeatureId, ribbon::App) {
    let kernel = Arc::new(gated::Gated::default());
    let mut doc = Document::new(name, kernel.clone());
    let id = doc
        .apply(Command::AddExtrude {
            params: ExtrudeParams { depth: 25.0, ..Default::default() },
            via_assistant: false,
        })
        .unwrap()
        .unwrap();
    (kernel, id, ribbon::app(doc))
}

/// What the window said last and the state of its document, for a failed assertion.
fn said(app: &ribbon::App) -> String {
    let state = &app.state().state;
    let note = state.note.as_ref().map(|note| note.text.as_str());
    format!(
        "note {note:?}, cancelling {}, pending {}, undo depth {}, worker busy {}",
        state.cancelling,
        state.doc.proof_pending(),
        state.doc.undo_depth(),
        state.doc.worker_busy()
    )
}

/// Clicks Cancel as the pointer does, and lets the window answer. The bar that offers it
/// is placed a few frames after it first appears.
fn cancel(app: &mut ribbon::App) {
    app.run_steps(5);
    let button = app.get_by_label("Cancel build").rect();
    ribbon::click_at(app, button.center());
}

/// The depth edit the dimension box sends, which builds in the background.
fn depth(app: &mut ribbon::App, id: FeatureId, depth: f64) {
    let edit = Command::EditExtrude { id, params: ExtrudeParams { depth, ..Default::default() } };
    app.state_mut().state.push(AppAction::Command(edit));
    app.run_steps(3);
}

/// The desktop says nothing for a build under a second. Past that it says the part is
/// building and offers Cancel, which returns the part to its last accepted state. The
/// held build keeps the window open as long as the test needs.
#[test]
fn the_desktop_offers_cancel_once_a_build_has_run_a_second() {
    let case = ribbon::case("edit-cancel-desktop");
    let (kernel, id, mut app) = extrusion("Cancel on the desktop");
    let accepted = app.state().state.doc.model().geometry_hash();
    let release = Release(kernel.clone());
    kernel.rules.lock().unwrap().hold = Some(30.0);
    let asked = Instant::now();
    depth(&mut app, id, 30.0);
    assert!(app.state().state.doc.proof_pending(), "the held edit builds in the background");
    if asked.elapsed() < Duration::from_millis(500) {
        assert!(app.query_by_label("Cancel build").is_none(), "a build under a second offers no Cancel");
    }
    ribbon::until(&mut app, "Cancel for a build that has run a second", |app| {
        app.query_by_label("Cancel build").is_some()
    });
    assert!(asked.elapsed() >= Duration::from_secs(1));
    app.run_steps(5);
    case.frame(&mut app, "building");

    cancel(&mut app);
    app.run_steps(3);
    assert!(!app.state().state.doc.proof_pending(), "the part waits for a build after Cancel: {}", said(&app));
    let state = &app.state().state;
    assert_eq!(state.doc.model().geometry_hash(), accepted, "Cancel kept the edit");
    let note = state.note.as_ref().map(|note| note.text.as_str());
    assert!(note.is_some_and(|text| text.contains("Cancelled")), "{note:?}");
    assert!(app.query_by_label("Cancel build").is_none(), "Cancel is still offered");
    drop(release);
}

/// A build that would run for minutes is cancelled from the window. The part is as it
/// was, the build is stopped part way through the interrupt its worker runs it under, and
/// the next edit builds as usual instead of waiting behind it.
#[test]
fn cancel_stops_a_long_build_part_way_and_the_next_edit_does_not_wait_for_it() {
    let _case = ribbon::case("edit-cancel-stop");
    let (kernel, id, mut app) = extrusion("Stop a build");
    let accepted = app.state().state.doc.model().geometry_hash();
    let undo_depth = app.state().state.doc.undo_depth();
    let release = Release(kernel.clone());
    kernel.rules.lock().unwrap().spin = Some(30.0);
    depth(&mut app, id, 30.0);
    assert!(app.state().state.doc.proof_pending(), "the long edit builds in the background");
    ribbon::until(&mut app, "Cancel for the long build", |app| app.query_by_label("Cancel build").is_some());
    assert!(app.state().state.doc.worker_busy(), "the long build is not running");
    assert!(kernel.rules.lock().unwrap().spun.is_empty(), "the long build ended before Cancel");

    cancel(&mut app);
    let cancelled = Instant::now();
    app.run_steps(3);
    assert!(!app.state().state.doc.proof_pending(), "the part waits for a build after Cancel: {}", said(&app));
    let doc = &app.state().state.doc;
    assert_eq!(doc.model().geometry_hash(), accepted, "Cancel kept the edit");
    assert_eq!(doc.undo_depth(), undo_depth, "the cancelled edit is still on the undo stack");
    assert_eq!(doc.displayed_revision(), doc.revision(), "the part on screen is not the accepted one");

    // The worker stops the build at once, not after its minute.
    while app.state().state.doc.worker_busy() {
        assert!(cancelled.elapsed() < Duration::from_secs(20), "the cancelled build is still running");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(kernel.rules.lock().unwrap().spun, [true], "the cancelled build was not stopped part way");
    drop(release);

    depth(&mut app, id, 20.0);
    ribbon::until(&mut app, "the 20 mm edit", |app| !app.state().state.doc.proof_pending());
    let doc = &app.state().state.doc;
    assert!(doc.features.iter().all(|feature| feature.status == FeatureStatus::Ok));
    assert_ne!(doc.model().geometry_hash(), accepted, "the 20 mm edit changed nothing");
    assert_eq!(doc.undo_depth(), undo_depth + 1);
}

/// An edit built where it can be cancelled has no work limit, so the part saved after it
/// can hold a feature an ordinary rebuild runs out of work on. Opening that file finishes
/// the feature in the background, and the part is as it was saved.
#[test]
fn a_part_with_a_feature_too_long_to_open_at_once_finishes_in_the_background() {
    let _case = ribbon::case("edit-cancel-long-open");
    let (kernel, _, app) = extrusion("Long to open");
    let saved = app.state().state.doc.model().to_bytes().unwrap();
    let accepted = app.state().state.doc.model().geometry_hash();

    let fresh = Arc::new(gated::Gated::default());
    fresh.rules.lock().unwrap().long = Some(25.0);
    // Opened anywhere but the desktop app the file loses its body, and the save says so.
    let check = app.state().state.doc.model().open_check();
    let problem = check.problem(&saved, fresh.clone()).expect("the loss is noticed");
    assert!(problem.contains("Boss-Extrude1 takes very long to build"), "{problem}");
    assert_eq!(check.problem(&saved, Arc::new(gated::Gated::default())), None);

    let mut doc = soliddraft_app::file::open_bytes("long.dwprt", &saved, fresh, None).unwrap();
    assert!(doc.proof_pending(), "the feature was left failed");
    let asked = Instant::now();
    while doc.poll_proof() {
        assert!(asked.elapsed() < Duration::from_secs(120), "the part never finished opening");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(doc.features.iter().all(|feature| feature.status == FeatureStatus::Ok));
    assert_eq!(doc.model().geometry_hash(), accepted);
    let volume =
        |doc: &Document| doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
    assert_eq!(volume(&doc), volume(&app.state().state.doc));
    drop(kernel);
}

/// A part file of one 25 mm extrusion, and where to save it again.
fn saved_block(case: &ribbon::Case) -> (Vec<u8>, std::path::PathBuf) {
    let mut doc = Document::new("Block", Arc::new(gated::Gated::default()));
    let params = ExtrudeParams { depth: 25.0, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    (doc.model().to_bytes().unwrap(), case.path("block.dwprt"))
}

/// A kernel on which an extrusion `depth` deep builds only where it can be cancelled.
fn too_long(depth: f64) -> Arc<gated::Gated> {
    let kernel = Arc::new(gated::Gated::default());
    kernel.rules.lock().unwrap().long = Some(depth);
    kernel
}

/// The window's part opened from `bytes`, its extrusion still building for as long as
/// the returned guard lives.
fn still_building(bytes: &[u8]) -> (Release, Document) {
    let kernel = too_long(25.0);
    kernel.rules.lock().unwrap().spin = Some(25.0);
    let doc = soliddraft_app::file::open_bytes("block.dwprt", bytes, kernel.clone(), None).unwrap();
    assert!(doc.proof_pending());
    (Release(kernel), doc)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let asked = Instant::now();
    while !done() {
        assert!(asked.elapsed() < Duration::from_secs(120), "never {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What the saved files lose, once every check has ended.
fn lost(state: &mut AppState) -> Vec<String> {
    let mut found = Vec::new();
    wait_until("read the saved file back", || {
        found.extend(state.saved_checks.found());
        !state.saved_checks.running()
    });
    found
}

#[test]
fn a_part_saved_while_it_is_still_building_is_read_back() {
    let case = ribbon::case("edit-cancel-save-building");
    let (bytes, path) = saved_block(&case);
    let (_release, doc) = still_building(&bytes);
    let mut state = AppState::new(doc);
    state.saved_checks.open_on(|| too_long(25.0));
    state.save_part(&path, &Default::default()).unwrap();
    let found = lost(&mut state);
    assert!(found.len() == 1 && found[0].contains("Boss-Extrude1 takes very long"), "{found:?}");

    // MCP in the running window cannot wait for the build, and says the file is unread.
    let caller = Caller::Mcp { client: "test".into() };
    let args = serde_json::json!({ "path": path });
    let said = call_checked(&mut AppTools { state: &mut state }, "save", args, &caller);
    assert!(!said.is_error, "{}", said.content);
    assert!(said.content.to_string().contains("still building"), "{}", said.content);
}

/// Two extrusions, 25 and 40 mm, seen as an editor opened on the second shows them.
fn rolled_back_view() -> Document {
    let mut doc = Document::new("Views", Arc::new(gated::Gated::default()));
    for depth in [25.0, 40.0] {
        let params = ExtrudeParams { depth, ..Default::default() };
        doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    }
    doc.hold_rollback();
    doc.rollback = Some(1);
    doc.rebuild().unwrap();
    doc
}

#[test]
fn a_save_from_a_rolled_back_view_compares_only_what_the_view_shows() {
    let case = ribbon::case("edit-cancel-save-rolled-back");
    let doc = rolled_back_view();
    let mut state = AppState::new(doc);
    let path = case.path("views.dwprt");

    state.saved_checks.open_on(|| Arc::new(gated::Gated::default()));
    state.save_part(&path, &Default::default()).unwrap();
    assert_eq!(lost(&mut state), Vec::<String>::new());

    // A slow feature below the view's bar is still looked for.
    state.saved_checks.open_on(|| too_long(40.0));
    state.save_part(&path, &Default::default()).unwrap();
    let found = lost(&mut state);
    assert!(found.len() == 1 && found[0].contains("Boss-Extrude2 takes very long"), "{found:?}");
}

/// The check outlives the part it was made for, and the window waits for it once before
/// closing, so what it finds is said.
#[test]
fn a_loss_is_said_after_the_part_is_replaced_and_keeps_the_window() {
    let case = ribbon::case("edit-cancel-save-replaced");
    let mut app = ribbon::app(Document::new("Other", Arc::new(gated::Gated::default())));
    // The first extrusion, which the view shows, does not build in the file once let go.
    let check = Arc::new(gated::Gated::default());
    {
        let mut rules = check.rules.lock().unwrap();
        rules.hold = Some(25.0);
        rules.refuse = vec![25.0];
    }
    let _check = Release(check.clone());
    let held = check.clone();
    let state = &mut app.state_mut().state;
    state.saved_checks.open_on(move || held.clone());
    let other = std::mem::replace(&mut state.doc, rolled_back_view());
    state.save_part(&case.path("views.dwprt"), &Default::default()).unwrap();
    state.doc = other;

    let root = egui::ViewportId::ROOT;
    app.input_mut().viewports.entry(root).or_default().events.push(egui::ViewportEvent::Close);
    app.step();
    let commands = &app.output().viewport_output[&root].commands;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
    app.input_mut().viewports.entry(root).or_default().events.clear();

    check.rules.lock().unwrap().hold = None;
    check.changed.notify_all();
    wait_until("said what the file loses", || {
        app.step();
        let commands = &app.output().viewport_output[&root].commands;
        assert!(!commands.contains(&egui::ViewportCommand::Close), "the window closed over the warning");
        app.state().state.note.as_ref().is_some_and(|note| note.kind == NoteKind::Error)
    });
}

/// A file still being written when the window is closed is written first, and then it closes.
#[test]
fn closing_waits_for_the_file_being_written() {
    let case = ribbon::case("edit-cancel-close-export");
    let (bytes, _) = saved_block(&case);
    let kernel = Arc::new(gated::Gated::default());
    let doc = soliddraft_app::file::open_bytes("block.dwprt", &bytes, kernel.clone(), None).unwrap();
    let mut app = ribbon::app(doc);
    wait_until("built", || {
        app.step();
        !app.state().state.doc.proof_pending()
    });
    kernel.rules.lock().unwrap().hold_export = true;
    let _kernel = Release(kernel.clone());
    let file = case.path("block.step");
    let format = soliddraft_exchange::Format::Step;
    app.state_mut().state.push(AppAction::Export { format, path: Some(file.clone()) });
    app.run_steps(3);

    let root = egui::ViewportId::ROOT;
    app.input_mut().viewports.entry(root).or_default().events.push(egui::ViewportEvent::Close);
    app.step();
    let commands = &app.output().viewport_output[&root].commands;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose), "{commands:?}");
    assert!(!file.exists());
    app.input_mut().viewports.entry(root).or_default().events.clear();

    kernel.rules.lock().unwrap().hold_export = false;
    kernel.changed.notify_all();
    wait_until("closed", || {
        app.step();
        app.output().viewport_output[&root].commands.contains(&egui::ViewportCommand::Close)
    });
    assert!(std::fs::read(&file).unwrap().starts_with(b"ISO-10303-21"));
}

#[test]
fn the_browser_says_what_it_could_not_finish_in_the_part_it_saves() {
    let case = ribbon::case("edit-cancel-save-browser");
    let (bytes, path) = saved_block(&case);
    std::fs::write(&path, &bytes).unwrap();
    let mut state = AppState::new(soliddraft_app::file::open(&path, too_long(25.0), None).unwrap());
    state.saved_checks.without_threads();
    state.save_part(&path, &Default::default()).unwrap();
    let found = lost(&mut state);
    assert!(found.len() == 1 && found[0].contains("the browser cannot show it"), "{found:?}");
}

/// The command line and MCP have no frames to take a background build.
#[test]
fn a_part_opened_without_a_window_shows_a_slow_feature_as_failed() {
    let case = ribbon::case("edit-cancel-headless-open");
    let (bytes, path) = saved_block(&case);
    std::fs::write(&path, &bytes).unwrap();
    let doc = soliddraft_app::file::open(&path, too_long(25.0), None).unwrap();
    assert!(!doc.proof_pending());
    assert!(matches!(doc.features[0].status, FeatureStatus::Error(_)), "{:?}", doc.features[0].status);
}

#[test]
fn a_newer_save_stops_the_check_of_the_older_one() {
    let case = ribbon::case("edit-cancel-save-again");
    let (bytes, path) = saved_block(&case);
    let (_release, doc) = still_building(&bytes);
    let check = Arc::new(gated::Gated::default());
    check.rules.lock().unwrap().spin = Some(25.0);
    let _check = Release(check.clone());
    let mut state = AppState::new(doc);
    let kernel = check.clone();
    state.saved_checks.open_on(move || kernel.clone());
    state.save_part(&path, &Default::default()).unwrap();
    wait_until("started the first check", || check.rules.lock().unwrap().holding.is_some());
    state.save_part(&path, &Default::default()).unwrap();
    wait_until("stopped the first check", || check.rules.lock().unwrap().spun.first() == Some(&true));
}

#[test]
fn cancel_stops_the_build_an_open_started() {
    let case = ribbon::case("edit-cancel-open");
    let (bytes, _) = saved_block(&case);
    let (release, mut doc) = still_building(&bytes);
    wait_until("started to build", || release.0.rules.lock().unwrap().holding.is_some());
    doc.cancel_build().unwrap();
    assert!(!doc.proof_pending());
    assert!(!doc.dirty, "nothing the file holds changed");
    assert!(matches!(doc.features[0].status, FeatureStatus::Error(_)), "{:?}", doc.features[0].status);
    wait_until("stopped the build", || release.0.rules.lock().unwrap().spun == [true]);
}
