//! Assemblies in the app: File > New assembly, Insert component with two part files,
//! moving one by typed placement with undo, saving, and reopening the file to the same
//! components; Make assembly from the open part; and the same flow in the real window,
//! with the parts dropped on it and one picked in the viewport. The window test writes
//! its frames to `target/assembly-test/` and skips itself when no GPU adapter is
//! available (plain CI runners); the others need no GPU.

use egui::{PointerButton, vec2};
use egui_dock::DockState;
use egui_kittest::Harness;
use glam::{DQuat, DVec3};
use soliddraft_app::app::{Automation, SolidDraftApp, Tab};
use soliddraft_app::assembly::{self, AssemblyAction, AssemblySession};
use soliddraft_app::document::{Command, Document, ExtrudeParams, PlaneKind, ProfileKind};
use soliddraft_app::file;
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_assembly::{Freshness, LoadState, OccurrencePath, Placement};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The hang guard every test shares: a wait this long means stuck, not slow.
const HANG: Duration = Duration::from_secs(600);

/// One test at a time touches the recent-files list and the GPU.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> std::sync::MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-assembly-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    file::set_config_dir(Some(dir.join("config")));
    dir
}

/// A block `w` by `d` on the top plane, `h` tall, saved at `path`.
fn part(path: &Path, w: f64, d: f64, h: f64) -> PathBuf {
    let mut doc = soliddraft_app::startup::new_document();
    let params = ExtrudeParams {
        sketch: None,
        profile: ProfileKind::Rectangle { width: w, height: d },
        plane: PlaneKind::Top,
        depth: h,
        flip: false,
        end: Default::default(),
        draft: None,
        ..Default::default()
    };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    file::save(&mut doc, path).unwrap();
    path.to_path_buf()
}

fn session(state: &mut AppState) -> &mut AssemblySession {
    state.assembly.session.as_mut().expect("an open assembly")
}

/// The root's components as (label, local placement), in tree order.
fn components(s: &AssemblySession) -> Vec<(String, Placement)> {
    s.components().into_iter().map(|r| (s.doc.label(r), s.doc.table().local(r))).collect()
}

fn path_of(s: &AssemblySession, i: usize) -> OccurrencePath {
    s.doc.table().path(s.components()[i])
}

/// Runs frames until the opened assembly is shown.
fn wait_open(state: &mut AppState, dock: &mut DockState<Tab>, ctx: &egui::Context) {
    let started = Instant::now();
    while state.assembly.opening.is_some() {
        assert!(started.elapsed() < HANG, "the assembly did not open");
        assembly::frame(state, dock, ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    session(state).doc.finish_loading();
    assembly::frame(state, dock, ctx);
}

fn close(a: Placement, b: Placement) -> bool {
    a.translation.distance(b.translation) < 1e-9 && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-12
}

#[test]
fn new_assembly_supersedes_an_uncollected_open_without_losing_edits_or_undo() {
    let _turn = turn();
    let dir = folder("superseded-open");
    let old = dir.join("a.dwasm");
    soliddraft_assembly::AssemblyDocument::new("A").save(Some(&old)).unwrap();
    let block = part(&dir.join("parts/block.dwprt"), 10.0, 10.0, 10.0);
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let ctx = egui::Context::default();
    assembly::apply(&mut state, &mut dock, AssemblyAction::Open(old));
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    let id = session(&mut state).doc.id();
    assembly::apply(&mut state, &mut dock, AssemblyAction::Insert(Some(vec![block])));
    wait_open(&mut state, &mut dock, &ctx);
    let current = session(&mut state);
    assert_eq!(current.doc.id(), id);
    assert_eq!(current.doc.assembly().components.len(), 1);
    assert!(current.doc.undo(), "B's undo history must survive A's completion");
    assert!(current.doc.assembly().components.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_assembly_is_made_from_two_parts_saved_and_reopened() {
    let _turn = turn();
    let dir = folder("flow");
    let block = part(&dir.join("parts/block.dwprt"), 40.0, 30.0, 10.0);
    let pin = part(&dir.join("parts/pin.dwprt"), 10.0, 10.0, 60.0);
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let ctx = egui::Context::default();

    // File > New assembly opens an empty one in a tab beside the part.
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assert!(state.assembly.is_active() && dock.find_tab(&Tab::Assembly).is_some());
    assert!(session(&mut state).components().is_empty());

    // Insert component: both parts, the second beside the first.
    assembly::apply(&mut state, &mut dock, AssemblyAction::Insert(Some(vec![block.clone(), pin.clone()])));
    let s = session(&mut state);
    s.doc.finish_loading();
    assembly::frame(&mut state, &mut dock, &ctx);
    let s = session(&mut state);
    let placed = components(s);
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert!(placed[0].0.starts_with("block<") && placed[1].0.starts_with("pin<"), "{placed:?}");
    assert!(
        s.doc
            .store()
            .iter()
            .filter(|(_, d)| d.kind == soliddraft_document::DocKind::Part)
            .all(|(_, d)| d.state == LoadState::DisplayReady)
    );
    assert!(
        s.doc.store().iter().all(|(_, d)| d.freshness != Freshness::Missing),
        "an unsaved assembly has no folder to look in, so it does not call its parts missing"
    );
    let rows = s.components();
    let (a, b) = (s.doc.table().bounds(rows[0]), s.doc.table().bounds(rows[1]));
    assert!(a.max.x < b.min.x, "the pin sits beside the block: {a:?} {b:?}");
    assert_eq!(s.selected.as_ref(), Some(&path_of(s, 1)), "the last inserted is selected");
    assert!(s.doc.is_dirty());

    // Typed placement: up 5 mm and a quarter turn about z, one undo step. The first one in
    // is fixed, so it is floated first.
    let first = path_of(s, 0);
    assembly::apply(&mut state, &mut dock, AssemblyAction::SetFixed(Some(first.clone()), false));
    let moved = Placement::new(DQuat::from_rotation_z(90f64.to_radians()), DVec3::new(0.0, 0.0, 5.0));
    assembly::apply(&mut state, &mut dock, AssemblyAction::Place(first.clone(), moved));
    assert!(close(components(session(&mut state))[0].1, moved));
    assembly::apply(&mut state, &mut dock, AssemblyAction::Undo);
    assert!(close(components(session(&mut state))[0].1, Placement::IDENTITY));
    assembly::apply(&mut state, &mut dock, AssemblyAction::Redo);
    assert!(close(components(session(&mut state))[0].1, moved));

    // Save: the references become relative to the assembly's folder.
    let file = dir.join("rig.dwasm");
    assembly::apply(&mut state, &mut dock, AssemblyAction::Save(Some(file.clone())));
    let s = session(&mut state);
    assert!(file.is_file() && !s.doc.is_dirty(), "{:?}", state.note.as_ref().map(|n| n.text.clone()));
    let saved = components(session(&mut state));
    let paths: Vec<String> =
        session(&mut state).doc.assembly().sources.iter().map(|s| s.document.path.clone()).collect();
    assert_eq!(paths, ["parts/block.dwprt", "parts/pin.dwprt"]);
    assert_eq!(
        file::recent().first().and_then(|p| p.file_name().map(|n| n.to_owned())),
        file.file_name().map(Into::into)
    );

    // Reopen, as File > Open does: the same components at the same placements, shown
    // from the file's own copies.
    state.assembly.session = None;
    assembly::apply(&mut state, &mut dock, AssemblyAction::Open(file.clone()));
    wait_open(&mut state, &mut dock, &ctx);
    let s = session(&mut state);
    let reopened = components(s);
    assert_eq!(reopened.len(), 2);
    for ((l0, p0), (l1, p1)) in saved.iter().zip(&reopened) {
        assert_eq!(l0, l1);
        assert!(close(*p0, *p1), "{l0}: {p0:?} {p1:?}");
    }
    assert_eq!(s.doc.path(), Some(file.as_path()));
    assert!(!s.doc.is_dirty());
    assert_eq!(s.doc.table().counts().parts, 2);
    let ready = s.doc.store().iter().filter(|(_, d)| d.state == LoadState::DisplayReady).count();
    assert_eq!(ready, 2, "both parts show from the saved copies");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn make_assembly_places_the_open_part() {
    let _turn = turn();
    let dir = folder("from-part");
    let block = part(&dir.join("parts/block.dwprt"), 40.0, 30.0, 10.0);

    // An unsaved part is refused: the assembly would have no file to reference.
    let mut state = AppState::new(soliddraft_app::startup::demo_document());
    let mut dock = DockState::new(vec![Tab::Viewport]);
    assembly::apply(&mut state, &mut dock, AssemblyAction::FromPart);
    assert!(state.assembly.session.is_none());
    assert!(state.note.as_ref().is_some_and(|n| n.text.contains("Save the part")));

    let doc: Document = file::open(&block, soliddraft_app::startup::kernel(), None).unwrap();
    state.doc = doc;
    assembly::apply(&mut state, &mut dock, AssemblyAction::FromPart);
    let s = session(&mut state);
    s.doc.finish_loading();
    assert_eq!(s.doc.assembly().name, "block assembly");
    let placed = components(s);
    assert_eq!(placed.len(), 1);
    assert!(placed[0].0.starts_with("block<") && close(placed[0].1, Placement::IDENTITY), "{placed:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The browser has no folder: the parts arrive as files handed to the page, by name and
/// bytes, and the assembly is opened again from its bytes with them. Here the files exist
/// only as bytes; the folder they were made in is gone before the assembly sees them.
#[test]
fn an_assembly_of_files_handed_over_saves_and_reopens_without_their_folder() {
    let _turn = turn();
    let dir = folder("handed-over");
    let files: Vec<(String, Vec<u8>)> = [("block.dwprt", 40.0, 30.0, 10.0), ("pin.dwprt", 10.0, 10.0, 60.0)]
        .into_iter()
        .map(|(name, w, d, h)| {
            let path = part(&dir.join("parts").join(name), w, d, h);
            (name.to_owned(), std::fs::read(path).unwrap())
        })
        .collect();
    std::fs::remove_dir_all(dir.join("parts")).unwrap();
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let ctx = egui::Context::default();

    // Inserted from their bytes, with no assembly open first: the note says to start one.
    assembly::insert_bytes(&mut state, files.clone());
    assert!(state.assembly.session.is_none() && state.assembly.held.is_empty());
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::insert_bytes(&mut state, files.clone());
    session(&mut state).doc.finish_loading();
    assembly::frame(&mut state, &mut dock, &ctx);
    let s = session(&mut state);
    let placed = components(s);
    assert_eq!(placed.len(), 2, "{placed:?} {:?}", state.note.as_ref().map(|n| n.text.clone()));
    let s = session(&mut state);
    assert!(placed[0].0.starts_with("block<") && placed[1].0.starts_with("pin<"), "{placed:?}");
    assert!(
        s.doc
            .store()
            .iter()
            .filter(|(_, d)| d.kind == soliddraft_document::DocKind::Part)
            .all(|(_, d)| d.state == LoadState::DisplayReady)
    );
    let paths: Vec<String> = s.doc.assembly().sources.iter().map(|s| s.document.path.clone()).collect();
    assert_eq!(paths, ["block.dwprt", "pin.dwprt"], "a file handed over is referenced by its name");
    assert_eq!(state.assembly.held.len(), 2);

    // A move, then a save: the file's bytes, as the browser downloads them.
    let first = path_of(session(&mut state), 0);
    let moved = Placement::translation(DVec3::new(0.0, 0.0, 5.0));
    assembly::apply(&mut state, &mut dock, AssemblyAction::SetFixed(Some(first.clone()), false));
    assembly::apply(&mut state, &mut dock, AssemblyAction::Place(first, moved));
    let file = dir.join("rig.dwasm");
    assembly::apply(&mut state, &mut dock, AssemblyAction::Save(Some(file.clone())));
    let bytes = std::fs::read(&file).unwrap();
    let saved = components(session(&mut state));

    // Opened again from its bytes, with the parts handed over beside it, as File > Open
    // takes several files in the browser: found, current, at the saved placements.
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    assembly::hold_all(&mut state, &files);
    assembly::open_bytes(&mut state, "rig.dwasm", bytes.clone());
    wait_open(&mut state, &mut dock, &ctx);
    let reopened = components(session(&mut state));
    assert_eq!(reopened.len(), 2);
    for ((l0, p0), (l1, p1)) in saved.iter().zip(&reopened) {
        assert_eq!(l0, l1);
        assert!(close(*p0, *p1), "{l0}: {p0:?} {p1:?}");
    }
    let shown = assembly::shown(&state);
    assert_eq!(shown["open"], true);
    assert_eq!(shown["name"], "Assembly1");
    assert_eq!(shown["dirty"], false);
    assert_eq!(shown["components"].as_array().map(Vec::len), Some(2));
    for c in shown["components"].as_array().unwrap() {
        assert_eq!(c["state"], "DisplayReady", "{c}");
        assert_eq!(c["freshness"], "current", "{c}");
        assert!(c["warning"].is_null(), "{c}");
    }
    assert_eq!(shown["components"][0]["translation"], serde_json::json!([0.0, 0.0, 5.0]));
    assert_eq!(shown["held"], serde_json::json!(["block.dwprt", "pin.dwprt"]));

    // Opened alone: still drawn from the copies the file keeps, each part said to be
    // missing.
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    assembly::open_bytes(&mut state, "rig.dwasm", bytes);
    wait_open(&mut state, &mut dock, &ctx);
    let shown = assembly::shown(&state);
    for c in shown["components"].as_array().unwrap() {
        assert_eq!(c["state"], "DisplayReady", "{c}");
        assert_eq!(c["freshness"], "missing", "{c}");
        assert_eq!(c["warning"], "The file cannot be found; the assembly shows its copy", "{c}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Frames are all that follows an Insert component in the window, the browser's included. A
/// sub-assembly handed to a new assembly while nothing loads, and the parts inside it, are
/// still each given a status.
#[test]
fn a_held_sub_assembly_inserted_while_nothing_loads_is_checked_with_its_parts() {
    let _turn = turn();
    let dir = folder("held-sub");
    let block = part(&dir.join("parts/block.dwprt"), 40.0, 30.0, 10.0);
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let ctx = egui::Context::default();
    let saved = dir.join("child.dwasm");
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::apply(&mut state, &mut dock, AssemblyAction::Insert(Some(vec![block.clone()])));
    assembly::apply(&mut state, &mut dock, AssemblyAction::Save(Some(saved.clone())));
    let child = ("child.dwasm".to_owned(), std::fs::read(saved).unwrap());
    let block = ("block.dwprt".to_owned(), std::fs::read(block).unwrap());
    std::fs::remove_dir_all(dir.join("parts")).unwrap();

    // With the child's part held for it, and with the child alone.
    for (held, inside) in [(vec![block], "current"), (Vec::new(), "missing")] {
        let mut state = AppState::new(soliddraft_app::startup::new_document());
        assembly::hold_all(&mut state, &held);
        assembly::apply(&mut state, &mut dock, AssemblyAction::New);
        assembly::frame(&mut state, &mut dock, &ctx);
        assert!(!session(&mut state).doc.is_loading());

        assembly::insert_bytes(&mut state, vec![child.clone()]);
        let started = Instant::now();
        loop {
            assembly::frame(&mut state, &mut dock, &ctx);
            if !session(&mut state).doc.is_loading() {
                break;
            }
            assert!(started.elapsed() < HANG, "the assembly did not load");
            std::thread::sleep(Duration::from_millis(5));
        }
        let shown = assembly::shown(&state);
        let placed = &shown["components"][0];
        assert_eq!(placed["freshness"], "current", "{shown}");
        assert_eq!(placed["components"][0]["freshness"], inside, "{shown}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A parent assembly and the child assembly it places, uploaded together with the child
/// listed first, as a browser hands over files in whatever order they were picked.
/// Neither opens on its own: the visitor chooses, and the parent opens with the child and
/// its parts held for it.
#[test]
fn uploaded_assemblies_open_the_one_chosen() {
    let _turn = turn();
    let dir = folder("chosen");
    let parts: Vec<(String, Vec<u8>)> = [("block.dwprt", 40.0, 30.0, 10.0), ("pin.dwprt", 10.0, 10.0, 60.0)]
        .into_iter()
        .map(|(name, w, d, h)| {
            let path = part(&dir.join("parts").join(name), w, d, h);
            (name.to_owned(), std::fs::read(path).unwrap())
        })
        .collect();
    std::fs::remove_dir_all(dir.join("parts")).unwrap();
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let ctx = egui::Context::default();
    let saved = |state: &mut AppState, dock: &mut DockState<Tab>, name: &str| {
        let file = dir.join(name);
        assembly::apply(state, dock, AssemblyAction::Save(Some(file.clone())));
        (name.to_owned(), std::fs::read(file).unwrap())
    };

    // The child places both parts; the parent places the child.
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::insert_bytes(&mut state, parts.clone());
    session(&mut state).doc.finish_loading();
    assembly::frame(&mut state, &mut dock, &ctx);
    let child = saved(&mut state, &mut dock, "child.dwasm");
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    assembly::hold_all(&mut state, &parts);
    assembly::apply(&mut state, &mut dock, AssemblyAction::New);
    assembly::insert_bytes(&mut state, vec![child.clone()]);
    session(&mut state).doc.finish_loading();
    assembly::frame(&mut state, &mut dock, &ctx);
    assert_eq!(components(session(&mut state)).len(), 1);
    let parent = saved(&mut state, &mut dock, "parent.dwasm");

    // The child first: nothing opens, and both assemblies are offered.
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    let upload = vec![child, parent, parts[0].clone(), parts[1].clone()];
    assembly::open_uploaded(&mut state, upload);
    assert!(state.assembly.session.is_none() && state.assembly.opening.is_none());
    let shown = assembly::shown(&state);
    assert_eq!(shown["choosing"], serde_json::json!(["child.dwasm", "parent.dwasm"]));
    assert_eq!(shown["held"], serde_json::json!([]));

    // A name that is not one of them changes nothing.
    assembly::open_choice(&mut state, "block.dwprt");
    assert!(state.assembly.opening.is_none() && state.assembly.choice.is_some());

    // The parent chosen: it opens, with the child and the parts held for it.
    assembly::open_choice(&mut state, "parent.dwasm");
    wait_open(&mut state, &mut dock, &ctx);
    let shown = assembly::shown(&state);
    assert_eq!(shown["file"], "parent.dwasm");
    assert_eq!(shown["choosing"], serde_json::json!([]));
    assert_eq!(shown["held"], serde_json::json!(["child.dwasm", "block.dwprt", "pin.dwprt"]));
    let placed = shown["components"].as_array().unwrap();
    assert_eq!(placed.len(), 1, "{shown}");
    assert_eq!(placed[0]["freshness"], "current", "{shown}");
    assert!(placed[0]["warning"].is_null(), "{shown}");
    // The child has no mesh of its own; its two parts are found and drawn.
    assert_eq!(placed[0]["state"], "MetadataOnly", "{shown}");
    let inside = placed[0]["components"].as_array().unwrap();
    assert_eq!(inside.len(), 2, "{shown}");
    for c in inside {
        assert_eq!(c["state"], "DisplayReady", "{c}");
        assert_eq!(c["freshness"], "current", "{c}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn gpu_available() -> bool {
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    !pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all())).is_empty()
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/assembly-test");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

type App<'a> = Harness<'a, SolidDraftApp>;

fn save_frame(harness: &mut App<'_>, name: &str) {
    let image = harness.render().expect("render");
    let path = out_dir().join(format!("{name}.png"));
    image.save(&path).expect("save png");
    eprintln!("wrote {}", path.display());
}

/// A file dropped on the window, as the windowing layer hands it over.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// Steps the window until the open assembly has loaded every part and drawn it.
fn settle(harness: &mut App<'_>) {
    let started = Instant::now();
    loop {
        harness.run_steps(4);
        let st = &harness.state().state;
        let loaded = st.assembly.opening.is_none()
            && st.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading() && s.doc.store().len() > 1);
        if loaded {
            break;
        }
        assert!(started.elapsed() < HANG, "the assembly did not load");
    }
    harness.run_steps(12);
}

#[test]
fn the_window_builds_an_assembly_from_dropped_parts() {
    use egui_kittest::kittest::Queryable;

    let _turn = turn();
    if !gpu_available() {
        eprintln!("skipping: no GPU adapter");
        return;
    }
    let dir = folder("window");
    let block = part(&dir.join("parts/block.dwprt"), 60.0, 40.0, 12.0);
    let pin = part(&dir.join("parts/pin.dwprt"), 12.0, 12.0, 50.0);
    let mut harness: App<'static> = Harness::builder()
        .with_size(vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::demo_document(), Automation::default()));
    harness.run_steps(3);

    // File > New assembly, then both parts dropped on the window.
    harness.state_mut().state.run_command(soliddraft_app::commands::get("new_assembly").unwrap());
    harness.run_steps(3);
    assert!(harness.state().state.assembly.is_active());
    for f in [&block, &pin] {
        harness.input_mut().dropped_files.push(Arc::new(Dropped(f.clone())));
    }
    settle(&mut harness);
    let st = &harness.state().state;
    let s = st.assembly.session.as_ref().unwrap();
    let names: Vec<String> = components(s).into_iter().map(|(l, _)| l).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names[0].starts_with("block<") && names[1].starts_with("pin<"), "{names:?}");
    assert!(harness.query_by_label("Components (2)").is_some());
    assert!(harness.query_by_label("Mates (0)").is_some());
    assert!(harness.query_by_label("Assembly features (0)").is_some());
    assert!(harness.query_by_label("Solid Bodies (1)").is_none());
    assert!(harness.query_by_label("Origin, planes and axes").is_none());
    save_frame(&mut harness, "1-inserted");

    // A click on the block in the viewport selects it.
    let (point, rect) = {
        let s = harness.state().state.assembly.session.as_ref().unwrap();
        let b = s.doc.table().bounds(s.components()[0]);
        let top = DVec3::new(b.center().x, b.center().y, b.max.z);
        (s.viewport.camera.project(top.as_vec3(), s.viewport.rect).unwrap(), s.viewport.rect)
    };
    assert!(rect.contains(point), "{point:?} in {rect:?}");
    harness.hover_at(point);
    harness.run_steps(6);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(3);
    let first = {
        let s = harness.state().state.assembly.session.as_ref().unwrap();
        let first = s.doc.table().path(s.components()[0]);
        assert_eq!(s.selected.as_ref(), Some(&first), "the click picked the block");
        assert!(s.draft.as_ref().is_some_and(|d| d.path == first), "the property panel edits its placement");
        first
    };

    // Typed placement: lift the block, then save with Ctrl+S's command.
    let lifted = Placement::translation(DVec3::new(0.0, 0.0, 30.0));
    let floated = AssemblyAction::SetFixed(Some(first.clone()), false);
    harness.state_mut().state.push(AppAction::Assembly(floated));
    harness.state_mut().state.push(AppAction::Assembly(AssemblyAction::Place(first, lifted)));
    harness.run_steps(6);
    save_frame(&mut harness, "2-placed");
    let file = dir.join("window.dwasm");
    harness.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(file.clone()))));
    harness.run_steps(3);
    assert!(file.is_file());

    // Close the tab's session and open the file again through File > Open.
    harness.state_mut().state.assembly.session = None;
    harness.state_mut().state.push(AppAction::Open(Some(file.clone())));
    settle(&mut harness);
    let st = &harness.state().state;
    assert!(st.assembly.is_active());
    let s = st.assembly.session.as_ref().unwrap();
    let back = components(s);
    assert_eq!(back.len(), 2);
    assert!(close(back[0].1, lifted), "{back:?}");
    assert!(back[1].0.starts_with("pin<"));
    save_frame(&mut harness, "3-reopened");

    // Open the source part separately and return to the same assembly.
    let pin_row = harness.get_by_label(&back[1].0).rect().center();
    harness.hover_at(pin_row);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: pin_row,
            button: PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
    }
    assert!(harness.query_by_label("Configuration: Default").is_some());
    assert!(harness.query_by_label("Display state: Default").is_some());
    assert!(harness.query_by_label("Edit part in context").is_some());
    harness.get_by_label("Open part").click();
    harness.run_steps(8);
    assert!(!harness.state().state.assembly.is_active());
    assert_eq!(harness.state().state.doc.path.as_deref(), Some(pin.as_path()));
    assert!(harness.query_by_label("Solid Bodies (1)").is_some());
    assert!(harness.query_by_label("Mates (0)").is_none());
    assert!(harness.query_by_label("Assembly tab").is_none());
    harness.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
    harness.run_steps(8);
    assert!(harness.state().state.assembly.is_active());
    assert!(harness.query_by_label("Components (2)").is_some());
    drop(harness);
    let _ = std::fs::remove_dir_all(dir);
}

/// The Robot export window stores a typed value on a joint as one undo step, shows it, and
/// turns the live link on and off.
#[test]
fn the_robot_window_keeps_a_typed_value_and_switches_the_live_link() {
    use egui_kittest::kittest::{NodeT, Queryable};
    use serde_json::json;
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_assistant::Caller;
    use soliddraft_assistant::tools::call_checked;

    let _turn = turn();
    if !gpu_available() {
        eprintln!("skipping: no GPU adapter");
        return;
    }
    let dir = folder("robot-window");
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);

    // Two pins, one hinged on the other.
    let tool = |h: &mut App<'static>, name: &str, input: serde_json::Value| {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut h.state_mut().state }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str::<serde_json::Value>(&out.content).unwrap_or_default()
    };
    let circle = json!({ "shape": "circle", "center": [0, 0, 0], "diameter": 8 });
    tool(&mut h, "sketch", json!({ "plane": "top", "shapes": [circle] }));
    tool(&mut h, "extrude", json!({ "sketch": "Sketch1", "depth": 30, "flip": false }));
    let pin = dir.join("pin.dwprt");
    tool(&mut h, "save", json!({ "path": pin }));
    let made = tool(&mut h, "make_assembly", json!({}));
    let first: u64 = made["assembly"]["components"][0]["path"].as_str().unwrap().parse().unwrap();
    tool(&mut h, "assembly_mate_origin", json!({ "name": "Fixed", "component": first, "align_axes": true }));
    let second = tool(&mut h, "insert_component", json!({ "paths": [pin] }));
    let second: u64 = second["inserted"].as_str().unwrap().parse().unwrap();
    let face = |c: u64, which: &str| json!({ "component": c, "feature": "Boss-Extrude1", "generator": which });
    let hinge = json!({
        "name": "H",
        "axes": [face(first, "side"), face(second, "side")],
        "planes": [face(first, "end_cap"), face(second, "start_cap")],
        "plane_alignment": "opposed",
    });
    tool(&mut h, "assembly_mate_hinge", hinge);
    h.state_mut().state.run_command(soliddraft_app::commands::get("assembly_robot_export").unwrap());
    h.run_steps(8);

    let doc = |h: &App<'static>| {
        let s = h.state().state.assembly.session.as_ref().unwrap();
        (s.doc.undo_depth(), s.doc.assembly().simulation.clone())
    };
    let (depth, values) = doc(&h);
    assert!(values.is_empty());
    // The one joint that moves.
    let cell = "effort of ";
    h.get_by_label_contains(cell).focus();
    h.run_steps(2);
    h.get_by_label_contains(cell).type_text("12.5");
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    let (after, values) = doc(&h);
    assert_eq!((after, values.joints.len(), values.joints[0].effort), (depth + 1, 1, Some(12.5)));
    assert_eq!(h.get_by_label_contains(cell).accesskit_node().value().as_deref(), Some("12.5"));

    h.get_by_label("Live link").click();
    h.run_steps(4);
    let address = h.state().state.live_link.as_ref().expect("the link is on").address();
    assert!(h.query_by_label_contains(&address.to_string()).is_some(), "the address is not shown");
    h.get_by_label("friction of pin_4").scroll_to_me();
    h.run_steps(8);
    save_frame(&mut h, "robot-window");

    // A pose moves the picture and not the selection's placement fields.
    let path: OccurrencePath = second.to_string().parse().unwrap();
    h.state_mut().state.assembly.session.as_mut().unwrap().selected = Some(path.clone());
    h.run_steps(2);
    let field = |h: &App<'static>| h.state().state.assembly.session.as_ref().unwrap().draft.as_ref().unwrap().source;
    let assembled = field(&h);
    let away = Placement::translation(DVec3::X * 50.0);
    h.state_mut().state.assembly.session.as_mut().unwrap().doc.show_pose(&[(path, away)]);
    h.run_steps(2);
    let s = h.state().state.assembly.session.as_ref().unwrap();
    assert_eq!(s.doc.table().local(s.selected_row().unwrap()), away, "the pose is not shown");
    assert_eq!(field(&h), assembled);

    h.get_by_label("Live link").click();
    h.run_steps(4);
    assert!(h.state().state.live_link.is_none());
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}
