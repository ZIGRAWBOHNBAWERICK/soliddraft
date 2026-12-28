//! Navigation in the real window: the gestures of three presets turn, move and zoom the view
//! and change nothing else. Each gesture's camera trace and frame go to
//! `target/navigation-test/app/`. The other `navigation_` files test every rule without a window.

use egui::{Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use glam::Vec3;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind, Selection};
use soliddraft_app::state::AppAction;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

#[path = "support/render_steps.rs"]
mod render_steps;

use render_steps::rendered;

/// Held for the length of a test: the config directory is global and harnesses take turns
/// on the GPU.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

fn gpu_available() -> bool {
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    !pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all())).is_empty()
}

fn config_dir(name: &str) -> MutexGuard<'static, ()> {
    let guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("soliddraft-nav-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir));
    guard
}

type App = Harness<'static, SolidDraftApp>;

/// The app on `doc`, with the camera fitted. It draws its gestures, so picks read back.
fn gesture_app(doc: Document, preset: &str) -> App {
    let mut app = Harness::builder()
        .with_size(vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, doc, Automation::default()));
    app.run_steps(6);
    use_preset(&mut app, preset);
    app.state_mut().state.push(AppAction::ZoomFit);
    app.run_steps(30);
    app
}

/// Switches the preset through the app's settings path, as the Preferences will.
fn use_preset(app: &mut App, preset: &str) {
    let mut nav = app.state().state.navigation.clone();
    nav.select_preset(preset).unwrap();
    app.state_mut().state.set_navigation(nav).unwrap();
    app.run_steps(1);
}

/// A 60 x 40 x 20 box on the top plane.
fn box_document() -> Document {
    let mut doc = Document::new("Box", soliddraft_app::startup::kernel());
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams {
            profile: ProfileKind::Rectangle { width: 60.0, height: 40.0 },
            depth: 20.0,
            ..Default::default()
        },
        via_assistant: false,
    })
    .unwrap();
    doc
}

/// Yaw, pitch, target and distance.
type Cam = (f32, f32, Vec3, f32);

fn cam(app: &App) -> Cam {
    let c = &app.state().state.viewport.camera;
    (c.yaw, c.pitch, c.target, c.distance)
}

fn viewport(app: &App) -> egui::Rect {
    app.state().state.viewport.rect
}

fn modifiers(app: &App, m: Modifiers) {
    app.event(egui::Event::ModifiersChanged(m));
}

fn press(app: &mut App, button: PointerButton, pos: Pos2, m: Modifiers) {
    rendered(app, |app| {
        app.hover_at(pos);
        app.step();
        modifiers(app, m);
        app.event(egui::Event::PointerButton { pos, button, pressed: true, modifiers: m });
        app.step();
    });
}

fn move_to(app: &mut App, pos: Pos2) {
    rendered(app, |app| {
        app.event(egui::Event::PointerMoved(pos));
        app.step();
    });
}

fn release(app: &mut App, button: PointerButton, pos: Pos2, m: Modifiers) {
    rendered(app, |app| {
        app.event(egui::Event::PointerButton { pos, button, pressed: false, modifiers: m });
        app.step();
        modifiers(app, Modifiers::NONE);
        app.run_steps(2);
    });
}

/// Drags from `from` to `to` in a few moves and lets go.
fn drag(app: &mut App, button: PointerButton, from: Pos2, to: Pos2, m: Modifiers) {
    press(app, button, from, m);
    for i in 1..=4 {
        move_to(app, from + (to - from) * (i as f32 / 4.0));
    }
    release(app, button, to, m);
}

/// Keeps a gesture's camera before and after, and a frame after, for review.
fn trace(app: &mut App, name: &str, before: Cam, after: Cam) {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/navigation-test/app");
    std::fs::create_dir_all(&out).unwrap();
    let row = |c: Cam| serde_json::json!({"yaw": c.0, "pitch": c.1, "target": [c.2.x, c.2.y, c.2.z], "distance": c.3});
    let json = serde_json::json!({"gesture": name, "before": row(before), "after": row(after)});
    std::fs::write(out.join(format!("{name}.json")), serde_json::to_string_pretty(&json).unwrap()).unwrap();
    if let Ok(image) = app.render() {
        let _ = image.save(out.join(format!("{name}.png")));
    }
}

/// Runs a gesture and says what it changed: (turned, panned, zoomed).
fn effect(app: &mut App, name: &str, gesture: impl FnOnce(&mut App)) -> (bool, bool, bool) {
    let before = cam(app);
    gesture(app);
    let after = cam(app);
    trace(app, name, before, after);
    let turned = (after.0 - before.0).abs() > 1e-4 || (after.1 - before.1).abs() > 1e-4;
    let panned = (after.2 - before.2).length() > 1e-3;
    let zoomed = (after.3 - before.3).abs() > 1e-3;
    (turned, panned, zoomed)
}

const ORBIT: (bool, bool, bool) = (true, false, false);
const PAN: (bool, bool, bool) = (false, true, false);

fn modelling_unchanged(app: &App) -> impl Fn(&App, &str) + use<> {
    let s = &app.state().state;
    let before = (s.doc.selection, s.doc.undo_depth(), s.doc.revision(), s.editor.is_some());
    move |app: &App, what: &str| {
        let s = &app.state().state;
        assert_eq!((s.doc.selection, s.doc.undo_depth(), s.doc.revision(), s.editor.is_some()), before, "{what}");
    }
}

fn skip_without_gpu() -> bool {
    if gpu_available() {
        return false;
    }
    eprintln!("skipping: no GPU adapter");
    true
}

fn wheel_event(unit: egui::MouseWheelUnit, dy: f32, m: Modifiers) -> egui::Event {
    egui::Event::MouseWheel { unit, delta: vec2(0.0, dy), phase: egui::TouchPhase::Move, modifiers: m }
}

#[test]
fn fusion_solidworks_onshape_end_to_end() {
    let _guard = config_dir("three-presets");
    if skip_without_gpu() {
        return;
    }
    let mut app = gesture_app(box_document(), "fusion");
    let c = viewport(&app).left_bottom() + vec2(150.0, -150.0);
    let none = Modifiers::NONE;
    let zoom = (false, false, true);
    for (preset, button, m, want) in [
        ("fusion", PointerButton::Middle, Modifiers::SHIFT, ORBIT),
        ("fusion", PointerButton::Middle, none, PAN),
        ("solidworks", PointerButton::Middle, none, ORBIT),
        ("solidworks", PointerButton::Middle, Modifiers::CTRL, PAN),
        ("solidworks", PointerButton::Middle, Modifiers::SHIFT, zoom),
        ("onshape", PointerButton::Secondary, none, ORBIT),
        ("onshape", PointerButton::Middle, none, PAN),
        ("onshape", PointerButton::Secondary, Modifiers::CTRL, PAN),
    ] {
        use_preset(&mut app, preset);
        let unchanged = modelling_unchanged(&app);
        let name = format!("{preset}-{button:?}-{m:?}").replace(['{', '}', ' ', ':', ','], "");
        let got = effect(&mut app, &name, |app| drag(app, button, c, c + vec2(40.0, -30.0), m));
        let got = if want == zoom { (false, false, got.2) } else { got };
        assert_eq!(got, want, "{preset}: {button:?} with {m:?}");
        unchanged(&app, &name);
    }
    // Onshape: a middle double click fits, and N turns normal to a face through normal_to.
    rendered(&mut app, |app| {
        app.event(wheel_event(egui::MouseWheelUnit::Line, -5.0, Modifiers::NONE));
        app.run_steps(3);
    });
    let fit = effect(&mut app, "onshape-middle-double-click", |app| {
        rendered(app, |app| {
            for _ in 0..2 {
                press(app, PointerButton::Middle, c, Modifiers::NONE);
                app.event(egui::Event::PointerButton {
                    pos: c,
                    button: PointerButton::Middle,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                });
                app.step();
            }
        });
        app.run_steps(40);
    });
    assert!(fit.2 || fit.1, "the double click fitted the view");
    let face = {
        let doc = &app.state().state.doc;
        doc.faces.iter().find(|f| (f.centroid.z - 20.0).abs() < 1e-9).unwrap().id
    };
    app.state_mut().state.doc.selection = Some(Selection::Face(face));
    app.key_press(Key::N);
    app.run_steps(60);
    assert!(app.state().state.viewport.camera.direction().dot(Vec3::Z) > 0.999, "N looks along the face");
}
