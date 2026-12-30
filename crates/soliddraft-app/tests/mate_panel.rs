//! G1: a distance mate made in the window, and a Coincident one. Real picks in the id
//! buffer, the Mate panel's fields and buttons, the ribbon's Update, and what the scene
//! then draws. Then the B1 families through the same panel, and its Conflicts list.

use egui::{Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use glam::Vec3;
use serde_json::json;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::mates::{MateAction, MatePick, apply};
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::viewport::camera::StandardView;
use soliddraft_assembly::RefusalCode;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const HANG: Duration = Duration::from_secs(600);

// Each complete case owns the GPU contexts and the process-wide config override.
static GPU: Mutex<()> = Mutex::new(());

fn gpu_lock() -> MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|poison| poison.into_inner())
}

type App<'a> = Harness<'a, SolidDraftApp>;

fn tool(state: &mut AppState, name: &str, arguments: serde_json::Value) {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
}

fn part(state: &mut AppState, file: &Path, width: f64, height: f64, depth: f64) {
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": height });
    tool(state, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    tool(state, "extrude", json!({ "sketch": "Sketch1", "depth": depth, "flip": false }));
    tool(state, "save", json!({ "path": file }));
}

fn assert_recent_case(h: &mut App<'_>, dir: &Path) {
    let saved = dir.join("recent-scope.dwasm");
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(saved.clone()))));
    settle(h);
    assert!(saved.is_file(), "the UI save writes the accepted assembly");
    let saved = std::fs::canonicalize(saved).unwrap();
    soliddraft_app::file::finish_recent();
    let recent: Vec<PathBuf> = serde_json::from_slice(
        &std::fs::read(dir.join("config/recent.json")).expect("the active mate case owns its recent-file list"),
    )
    .unwrap();
    assert!(recent.contains(&saved));
    let dir = std::fs::canonicalize(dir).unwrap();
    assert!(
        recent.iter().all(|path| path.starts_with(&dir)),
        "another mate window changed this case's recent-file configuration: {recent:?}"
    );
}

fn session<'h>(h: &'h App<'_>) -> &'h AssemblySession {
    h.state().state.assembly.session.as_ref().expect("an open assembly")
}

fn settle(h: &mut App<'_>) {
    let until = Instant::now() + HANG;
    loop {
        h.run_steps(4);
        let s = session(h);
        if !s.doc.is_loading() {
            break;
        }
        assert!(Instant::now() < until, "the assembly did not settle");
    }
    h.run_steps(12);
    if !h.state().state.tree_shown() {
        h.key_press(egui::Key::F9);
        h.run_steps(8);
    }
}

fn click_at(h: &mut App<'_>, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(6);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.run_steps(2);
    }
    h.run_steps(3);
}

/// Clicks a button, first scrolling it into view: a button clipped out of the panel takes
/// no click, and egui animates the scroll.
fn button(h: &mut App<'_>, name: &str) {
    use soliddraft_app::mates::Family;
    use soliddraft_assembly::Alignment;
    if Family::ALL.iter().any(|family| family.label() == name) {
        if h.state().state.form_bar.expanded {
            h.get_by_label_contains("More (").click();
            h.run_steps(8);
        }
        let d = &h.state().state.assembly.mate;
        let chosen = d.by_hand || h.query_by_value("Set by the picks").is_none();
        let current = if chosen { d.family.label() } else { "Set by the picks" };
        h.get_by_value(current).click();
        h.run_steps(8);
        if h.query_all_by_role_and_label(egui::accesskit::Role::Button, name).next().is_none() {
            h.get_by_label_contains("More types").click();
            h.run_steps(8);
        }
    }
    if matches!(name, "Opposed" | "Aligned") {
        let aligned = h.state().state.assembly.mate.alignment == Alignment::Aligned;
        if aligned != (name == "Aligned") {
            h.get_by_label("Flip").click();
            h.run_steps(4);
        }
        return;
    }
    let label = if name == "Add mate" { "OK" } else { name };
    if h.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next().is_none()
        && !h.state().state.form_bar.expanded
    {
        h.get_by_label_contains("More (").click();
        h.run_steps(8);
    }
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next().unwrap().scroll_to_me();
    h.run_steps(24);
    let pos = h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next().unwrap().rect().center();
    click_at(h, pos);
    if matches!(name, "Add mate" | "Clear faces") && h.state().state.form_bar.expanded {
        h.get_by_label_contains("More (").click();
        h.run_steps(8);
    }
}

/// Picks again what earlier clicks picked.
fn again(h: &mut App<'_>, picks: [&MatePick; 2]) {
    for pick in picks {
        apply(&mut h.state_mut().state, MateAction::Take(vec![pick.clone()]));
        h.run_steps(4);
    }
}

/// The refusal shown for the drafted mate, before OK and after it alike.
fn refusal(h: &App<'_>) -> RefusalCode {
    let d = &h.state().state.assembly.mate;
    let said = d.error.as_deref().expect("a refusal is said");
    assert!(!said.contains('_') && said.starts_with(char::is_uppercase), "in plain words: {said}");
    d.conflict.as_ref().expect("a refusal fills the Conflicts list").code
}

/// Replaces what a panel field holds, by typing into it.
fn type_into(h: &mut App<'_>, label: &str, text: &str) {
    let d = &mut h.state_mut().state.assembly.mate;
    match label {
        "Mate name" => d.name.clear(),
        "Mate distance" => d.distance.clear(),
        "Mate percent" => d.percent.clear(),
        "Value name" => d.value_name.clear(),
        _ => d.value_expression.clear(),
    }
    let label = if label == "Mate distance"
        && matches!(
            h.state().state.assembly.mate.family,
            soliddraft_app::mates::Family::Distance | soliddraft_app::mates::Family::ProfileCenter
        ) {
        "Mate value"
    } else {
        label
    };
    h.run_steps(2);
    if h.query_by_label(label).is_none() && !h.state().state.form_bar.expanded {
        h.get_by_label_contains("More (").click();
        h.run_steps(8);
    }
    h.get_by_label(label).focus();
    h.run_steps(2);
    h.get_by_label(label).type_text(text);
    h.run_steps(3);
}

fn assert_readout(h: &mut App<'_>, text: &str) {
    if h.state().state.assembly.mate.open && !h.state().state.form_bar.expanded {
        h.get_by_label_contains("More (").click();
        h.run_steps(8);
    }
    h.get_by_value(text).scroll_to_me();
    h.run_steps(24);
    h.get_by_value(text);
}

fn view(h: &mut App<'_>, view: StandardView) {
    let s = h.state_mut().state.assembly.session.as_mut().unwrap();
    s.viewport.camera.set_view(view);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(60);
}

/// Where a point of the assembly lands on screen.
fn screen(h: &App<'_>, world: Vec3) -> Pos2 {
    let s = session(h);
    s.viewport.camera.project(world, s.viewport.rect).unwrap()
}

/// The world z of the scene instance drawn for B, as the renderer gets it.
fn drawn_z(h: &App<'_>) -> f32 {
    drawn(h, 1)[2]
}

/// The world translation of the scene instance drawn for the `i`th component.
fn drawn(h: &App<'_>, i: usize) -> [f32; 3] {
    let s = session(h);
    let row = s.components()[i];
    let scene = s.scene.lock().unwrap();
    let slot = scene.slot(row).expect("the component is drawn") as usize;
    let (m, o) = (scene.instances()[slot].rows, scene.origin());
    [m[0][3] + o.x as f32, m[1][3] + o.y as f32, m[2][3] + o.z as f32]
}

/// Both components upright: the instance the renderer gets, and the occurrence table's
/// pose, keep the world basis.
fn upright(h: &App<'_>) {
    let s = session(h);
    let scene = s.scene.lock().unwrap();
    for row in s.components() {
        let m = scene.instances()[scene.slot(row).expect("drawn") as usize].rows;
        for (i, r) in m.iter().enumerate() {
            for (j, v) in r[..3].iter().enumerate() {
                assert!((v - f32::from(u8::from(i == j))).abs() <= 1e-6, "instance basis {m:?}");
            }
        }
        let q = s.doc.table().world(row).rotation;
        for axis in [glam::DVec3::X, glam::DVec3::Y, glam::DVec3::Z] {
            assert!((q * axis).distance(axis) <= 1e-12, "{q} on {axis}");
        }
    }
}

/// The revision the scene draws for the `i`th component, and the top of its box.
fn shown(h: &App<'_>, i: usize) -> (String, f64) {
    let s = session(h);
    let row = s.components()[i];
    let definition = s.doc.table().definition(row);
    let scene = s.scene.lock().unwrap();
    let slot = scene.slot(row).expect("drawn");
    let draw =
        scene.draws(|_| true).into_iter().find(|d| (d.first_instance..d.first_instance + d.count).contains(&slot));
    assert_eq!(draw.map(|d| d.definition), Some(definition), "the scene draws the table's definition");
    (s.doc.store().get(definition).key.revision.to_string(), s.doc.table().bounds(row).max.z)
}

fn snapshot(h: &mut App<'_>, name: &str) {
    let dir = std::env::var_os("SOLIDDRAFT_MATE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/mate-test"));
    std::fs::create_dir_all(&dir).unwrap();
    h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
}

#[test]
fn pick_drive_update_and_refuse_in_the_window() {
    let _gpu = gpu_lock();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-mate-panel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);

    // The two parts, placed apart so each cap can be clicked: B floats at x = 60.
    let (a, b) = (dir.join("a.dwprt"), dir.join("b.dwprt"));
    {
        let st = &mut h.state_mut().state;
        part(st, &a, 40.0, 30.0, 10.0);
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
        tool(st, "new_part", json!({}));
        part(st, &b, 20.0, 10.0, 6.0);
        tool(st, "show_assembly", json!({}));
        let placement = json!({ "translation": [60, 0, 0], "rotation": [0, 0, 0, 1] });
        tool(st, "insert_component", json!({ "paths": [b], "placement": placement }));
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    settle(&mut h);

    // Open the Mate panel from the ribbon and pick A's top and B's underside.
    button(&mut h, "Mate");
    assert!(h.state().state.assembly.mate.open);
    view(&mut h, StandardView::Top);
    settle(&mut h);
    let at = screen(&h, Vec3::new(-10.0, 0.0, 10.0));
    click_at(&mut h, at);
    settle(&mut h);
    let first = h.state().state.assembly.mate.a.clone().expect("the first pick names a face");
    assert_eq!(first.path.to_string(), "2");
    assert_eq!(first.label, "Boss-Extrude1 · End cap");

    view(&mut h, StandardView::Bottom);
    settle(&mut h);
    let at = screen(&h, Vec3::new(60.0, 0.0, 0.0));
    click_at(&mut h, at);
    settle(&mut h);
    let second = h.state().state.assembly.mate.b.clone().expect("the second pick names a face");
    assert_eq!(second.path.to_string(), "4");
    assert_eq!(second.label, "Boss-Extrude1 · Start cap");

    // The distance mate through the panel, with the supporting mates through commands.
    view(&mut h, StandardView::Isometric);
    button(&mut h, "Distance");
    type_into(&mut h, "Mate name", "Z");
    type_into(&mut h, "Mate distance", "5 mm");
    // B's underside is below A's top, and stays on that side until it is flipped.
    button(&mut h, "Flip");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.error.is_none(), "{:?}", h.state().state.assembly.mate.error);
    assert!(nothing_picked(&h), "the next mate starts with no face");
    {
        let st = &mut h.state_mut().state;
        tool(st, "assembly_mate_origin", json!({ "name": "O", "component": 2, "align_axes": true }));
        for (name, n) in [("X", [1, 0, 0]), ("Y", [0, 1, 0])] {
            let face = |c: u64| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side", "normal": n });
            let arguments =
                json!({ "name": name, "a": face(2), "b": face(4), "distance": "0 mm", "alignment": "aligned" });
            tool(st, "assembly_mate_distance", arguments);
        }
    }
    settle(&mut h);
    assert_readout(&mut h, "Z: 5 mm");
    assert_readout(&mut h, "Fully constrained");
    assert_eq!(drawn_z(&h), 15.0, "B's underside sits 5 mm above A's top");
    snapshot(&mut h, "1-mated");

    // A conflicting mate is refused and the scene stays.
    again(&mut h, [&first, &second]);
    button(&mut h, "Distance");
    type_into(&mut h, "Mate name", "Conflict");
    type_into(&mut h, "Mate distance", "6 mm");
    let revision = session(&h).doc.revision();
    button(&mut h, "Add mate");
    settle(&mut h);
    assert_eq!(refusal(&h), RefusalCode::OverConstrained);
    assert_eq!(session(&h).doc.revision(), revision);
    assert_eq!(drawn_z(&h), 15.0);
    snapshot(&mut h, "2-refused");
    // The refused pair stays to be put right, until another document takes the assembly's place.
    assert!(!nothing_picked(&h));
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ShowPart));
    h.run_steps(4);
    assert!(nothing_picked(&h));
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
    settle(&mut h);

    // A typed value drives it.
    type_into(&mut h, "Value name", "gap");
    type_into(&mut h, "Value expression", "5 mm");
    button(&mut h, "Set value");
    settle(&mut h);
    button(&mut h, "Drive Z");
    settle(&mut h);
    type_into(&mut h, "Value expression", "1.2 cm");
    button(&mut h, "Set value");
    settle(&mut h);
    assert_readout(&mut h, "Z: 12 mm");
    assert_eq!(drawn_z(&h), 22.0);
    snapshot(&mut h, "3-driven");

    // A taller A keeps the accepted pose and says so, until Update.
    {
        let st = &mut h.state_mut().state;
        tool(st, "open", json!({ "path": a }));
        tool(st, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 14, "flip": false }));
        tool(st, "save", json!({ "path": a }));
        tool(st, "show_assembly", json!({}));
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    settle(&mut h);
    assert_readout(&mut h, "The part has changed; Update to use it");
    assert_eq!(drawn_z(&h), 22.0);
    snapshot(&mut h, "4-stale");
    button(&mut h, "Update");
    settle(&mut h);
    assert_eq!(drawn_z(&h), 26.0);
    assert_readout(&mut h, "Z: 12 mm");
    snapshot(&mut h, "5-updated");
    assert_recent_case(&mut h, &dir);
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pick_coincident_update_and_refuse_in_the_window() {
    let _gpu = gpu_lock();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-mate-coincident-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);

    // A, and B over it at [3, 7, 30]; O, Cx and Cy through the commands bring B to
    // [10, 10, 30].
    let (a, b, rig) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    {
        let st = &mut h.state_mut().state;
        part(st, &a, 40.0, 30.0, 10.0);
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": rig }));
        tool(st, "new_part", json!({}));
        part(st, &b, 20.0, 10.0, 6.0);
        tool(st, "show_assembly", json!({}));
        let placement = json!({ "translation": [3, 7, 30], "rotation": [0, 0, 0, 1] });
        tool(st, "insert_component", json!({ "paths": [b], "placement": placement }));
        tool(st, "assembly_mate_origin", json!({ "name": "O", "component": 2, "align_axes": true }));
        for (name, n) in [("Cx", [1, 0, 0]), ("Cy", [0, 1, 0])] {
            let face = |c: u64| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side", "normal": n });
            tool(
                st,
                "assembly_mate_coincident",
                json!({ "name": name, "a": face(2), "b": face(4), "alignment": "aligned" }),
            );
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    settle(&mut h);
    assert_eq!(drawn(&h, 1), [10.0, 10.0, 30.0]);

    // Pick A's top from above and B's underside from below and to the side, past A.
    button(&mut h, "Mate");
    view(&mut h, StandardView::Top);
    settle(&mut h);
    let at = screen(&h, Vec3::new(-10.0, 0.0, 10.0));
    click_at(&mut h, at);
    settle(&mut h);
    let first = h.state().state.assembly.mate.a.clone().expect("the first pick names a face");
    assert_eq!((first.path.to_string().as_str(), first.label.as_str()), ("2", "Boss-Extrude1 · End cap"));
    h.state_mut().state.assembly.session.as_mut().unwrap().viewport.camera.turn_to("Below", 0.0, -45.0);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(60);
    settle(&mut h);
    let at = screen(&h, Vec3::new(18.0, 10.0, 30.0));
    click_at(&mut h, at);
    settle(&mut h);
    let second = h.state().state.assembly.mate.b.clone().expect("the second pick names a face");
    assert_eq!((second.path.to_string().as_str(), second.label.as_str()), ("4", "Boss-Extrude1 · Start cap"));

    // Coincident, opposed, named Cz: it has no distance to type.
    view(&mut h, StandardView::Isometric);
    settle(&mut h);
    button(&mut h, "Coincident");
    button(&mut h, "Opposed");
    assert!(h.query_by_label("Mate distance").is_none(), "a Coincident has no distance");
    type_into(&mut h, "Mate name", "Cz");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.error.is_none(), "{:?}", h.state().state.assembly.mate.error);
    assert_readout(&mut h, "Cz: coincident, opposed, 0 mm apart");
    assert_readout(&mut h, "Fully constrained");
    assert_eq!(drawn(&h, 1), [10.0, 10.0, 10.0], "B's underside on A's top");
    upright(&h);
    let summary = AppTools { state: &mut h.state_mut().state }.summary()["assembly"].clone();
    let cz = &summary["mates"][3];
    assert_eq!((cz["kind"].as_str(), cz["measurement"]["rational"].as_str()), (Some("coincident"), Some("0")));
    assert!(cz.get("distance").is_none(), "{cz}");
    type_into(&mut h, "Value name", "gap");
    assert!(h.query_by_label("Drive Cz").is_none(), "a Coincident has nothing to drive");
    snapshot(&mut h, "coincident-1-mated");

    // Saved and opened again; A rises to 14 mm in its own window. The assembly keeps the
    // accepted A and pose until Update.
    {
        let st = &mut h.state_mut().state;
        tool(st, "assembly_save", json!({ "path": rig }));
        tool(st, "open", json!({ "path": rig }));
        tool(st, "open", json!({ "path": a }));
        tool(st, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 14, "flip": false }));
        tool(st, "save", json!({ "path": a }));
        tool(st, "show_assembly", json!({}));
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    settle(&mut h);
    // Opening the assembly closed its panels.
    button(&mut h, "Mate");
    assert_readout(&mut h, "The part has changed; Update to use it");
    let a10 = shown(&h, 0);
    assert_eq!(a10.1, 10.0);
    assert_eq!(drawn(&h, 1), [10.0, 10.0, 10.0]);
    snapshot(&mut h, "coincident-2-stale");
    button(&mut h, "Update");
    settle(&mut h);
    let a14 = shown(&h, 0);
    assert!(a14.0 != a10.0 && a14.1 == 14.0, "{a14:?}");
    assert_eq!(drawn(&h, 1), [10.0, 10.0, 14.0]);
    assert_readout(&mut h, "Cz: coincident, opposed, 0 mm apart");
    upright(&h);
    snapshot(&mut h, "coincident-3-updated");

    // The caps aligned while Cx and Cy hold B upright: refused, and nothing moves.
    let accepted =
        |h: &mut App<'_>| AppTools { state: &mut h.state_mut().state }.summary()["assembly"]["accepted_state"].clone();
    let before = accepted(&mut h);
    again(&mut h, [&first, &second]);
    button(&mut h, "Aligned");
    type_into(&mut h, "Mate name", "Flip");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert_eq!(refusal(&h), RefusalCode::OverConstrained);
    assert_eq!(accepted(&mut h), before);
    assert_eq!(drawn(&h, 1), [10.0, 10.0, 14.0]);
    assert_eq!(shown(&h, 0), a14);
    snapshot(&mut h, "coincident-4-refused");

    // Undo and Redo of Update take the accepted A and B's pose together.
    assert!(!nothing_picked(&h));
    tool(&mut h.state_mut().state, "undo", json!({}));
    settle(&mut h);
    assert!(nothing_picked(&h), "undo lets go of what was picked before it");
    assert_eq!((shown(&h, 0), drawn(&h, 1)), (a10.clone(), [10.0, 10.0, 10.0]));
    tool(&mut h.state_mut().state, "redo", json!({}));
    settle(&mut h);
    assert_eq!((shown(&h, 0), drawn(&h, 1)), (a14, [10.0, 10.0, 14.0]));
    snapshot(&mut h, "coincident-5-redone");
    assert_recent_case(&mut h, &dir);
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// The persistent names of faces, read from Parallel mates that hold already and are
/// undone: `pairs` of (A's face, B's face, alignment).
fn face_names(st: &mut AppState, pairs: &[(serde_json::Value, serde_json::Value, &str)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, (a, b, alignment)) in pairs.iter().enumerate() {
        let name = format!("Probe{i}");
        tool(st, "assembly_mate_parallel", json!({ "name": name, "a": a, "b": b, "alignment": alignment }));
        let summary = AppTools { state: st }.summary()["assembly"].clone();
        let row = summary["mates"].as_array().unwrap().iter().find(|m| m["name"] == name.as_str()).unwrap().clone();
        out.push((row["a"]["face"].to_string(), row["b"]["face"].to_string()));
        tool(st, "undo", json!({}));
    }
    out
}

fn nothing_picked(h: &App<'_>) -> bool {
    let d = &h.state().state.assembly.mate;
    [&d.a, &d.b, &d.c, &d.d].into_iter().all(Option::is_none)
}

fn pick(h: &mut App<'_>, component: u32, face: &str) {
    let path = soliddraft_assembly::OccurrencePath::root()
        .child(soliddraft_assembly::Step::component(soliddraft_assembly::ComponentId(component)));
    apply(&mut h.state_mut().state, MateAction::Pick(path, face.into()));
    h.run_steps(4);
}

#[test]
fn width_lock_and_conflicts_in_the_window() {
    let _gpu = gpu_lock();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-mate-families-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);

    // A on the origin, and B over it at [3, 7, 30].
    let (a, b, rig) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    let names = {
        let st = &mut h.state_mut().state;
        part(st, &a, 40.0, 30.0, 10.0);
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": rig }));
        tool(st, "new_part", json!({}));
        part(st, &b, 20.0, 10.0, 6.0);
        tool(st, "show_assembly", json!({}));
        let placement = json!({ "translation": [3, 7, 30], "rotation": [0, 0, 0, 1] });
        tool(st, "insert_component", json!({ "paths": [b], "placement": placement }));
        tool(st, "assembly_mate_origin", json!({ "name": "O", "component": 2, "align_axes": true }));
        let side = |c: u64, n: [i32; 3]| json!({ "component": c, "feature": "Boss-Extrude1", "generator": "side", "normal": n });
        let cap = |c: u64, g: &str| json!({ "component": c, "feature": "Boss-Extrude1", "generator": g });
        let names = face_names(
            st,
            &[
                (side(2, [1, 0, 0]), side(4, [1, 0, 0]), "aligned"),
                (side(2, [-1, 0, 0]), side(4, [-1, 0, 0]), "aligned"),
                (cap(2, "end_cap"), cap(4, "start_cap"), "opposed"),
            ],
        );
        st.push(AppAction::Assembly(AssemblyAction::Show));
        names
    };
    settle(&mut h);
    assert_eq!(drawn(&h, 1), [3.0, 7.0, 30.0]);
    view(&mut h, StandardView::Isometric);

    // Width: the groove's two faces on A, the tab's on B, a quarter of the play from the
    // first groove face. A's sides are at x = 20 and -20, B's at 10 and -10.
    button(&mut h, "Mate");
    button(&mut h, "Width");
    for (component, face) in [(2, &names[0].0), (2, &names[1].0), (4, &names[0].1), (4, &names[1].1)] {
        pick(&mut h, component, face);
    }
    {
        let d = &h.state().state.assembly.mate;
        assert!(d.a.is_some() && d.b.is_some() && d.c.is_some() && d.d.is_some(), "four faces fill four slots");
    }
    button(&mut h, "Aligned");
    button(&mut h, "Percent");
    type_into(&mut h, "Mate percent", "25");
    type_into(&mut h, "Mate name", "W");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.error.is_none(), "{:?}", h.state().state.assembly.mate.error);
    assert_readout(&mut h, "W: width, aligned, 25% of the play");
    assert_eq!(drawn(&h, 1), [5.0, 7.0, 30.0], "a quarter of the 20 mm play from A's +x side");
    snapshot(&mut h, "families-1-width");

    // A distance across the groove cannot hold with W: the Conflicts list names both and
    // offers what can be done to W, the mate already in the assembly.
    let accepted =
        |h: &mut App<'_>| AppTools { state: &mut h.state_mut().state }.summary()["assembly"]["accepted_state"].clone();
    let before = accepted(&mut h);
    button(&mut h, "Clear faces");
    button(&mut h, "Distance");
    pick(&mut h, 2, &names[0].0);
    pick(&mut h, 4, &names[0].1);
    type_into(&mut h, "Mate distance", "0 mm");
    type_into(&mut h, "Mate name", "X");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert_eq!(accepted(&mut h), before, "a refusal changes nothing");
    let conflict = h.state().state.assembly.mate.conflict.clone().expect("the refusal fills the Conflicts list");
    assert_eq!(conflict.mates, ["W", "X"]);
    assert_readout(&mut h, "These mates cannot all hold");
    assert_readout(&mut h, "W (width)");
    assert_readout(&mut h, "X (not added)");
    assert!(h.query_by_label("Delete X").is_none(), "X was refused, so there is nothing to delete");
    h.get_by_label("Flip W");
    h.get_by_label("Delete W").scroll_to_me();
    h.run_steps(24);
    snapshot(&mut h, "families-2-conflicts");
    button(&mut h, "Delete W");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.conflict.is_none(), "a success clears the list");
    assert!(h.query_by_value("These mates cannot all hold").is_none());
    assert!(h.query_by_value("W: width, aligned, 25% of the play").is_none());
    button(&mut h, "Add mate");
    settle(&mut h);
    assert_eq!(drawn(&h, 1), [10.0, 7.0, 30.0], "with W gone the distance holds");

    // Parallel and Lock from two picks each.
    button(&mut h, "Clear faces");
    button(&mut h, "Parallel");
    pick(&mut h, 2, &names[2].0);
    pick(&mut h, 4, &names[2].1);
    button(&mut h, "Opposed");
    type_into(&mut h, "Mate name", "P");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert_readout(&mut h, "P: parallel, opposed, 20 mm apart");
    button(&mut h, "Clear faces");
    button(&mut h, "Lock");
    assert!(h.query_by_label("Aligned").is_none(), "a Lock has no alignment");
    pick(&mut h, 2, &names[2].0);
    pick(&mut h, 4, &names[2].1);
    type_into(&mut h, "Mate name", "L");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.error.is_none(), "{:?}", h.state().state.assembly.mate.error);
    assert_readout(&mut h, "L: locked");
    assert_readout(&mut h, "Fully constrained");
    assert_eq!(drawn(&h, 1), [10.0, 7.0, 30.0], "a lock keeps B where it is");
    snapshot(&mut h, "families-3-lock");
    assert_recent_case(&mut h, &dir);
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// The Universal Joint picked in the window between two shafts meeting at 40 degrees, then
/// one later feature on top: the input turned under mates drives the output by the Hooke
/// relation. The rig comes from the mate-universal-joint scenario's own steps.
#[test]
fn universal_joint_picked_in_the_window_drives_the_bent_shaft() {
    let _gpu = gpu_lock();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-mate-universal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("work")).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);

    // The base and both shafts on their hinges, the output's bearing locked at 40 degrees:
    // every scenario step before the Universal Joint.
    let spec: serde_json::Value =
        serde_json::from_str(include_str!("../../../ci/scenarios/mate-universal-joint.json")).unwrap();
    {
        let st = &mut h.state_mut().state;
        for step in spec["steps"].as_array().unwrap() {
            let name = step["tool"].as_str().unwrap();
            if name == "assembly_mate_universal_joint" {
                break;
            }
            let arguments = serde_json::to_string(&step["arguments"]).unwrap().replace("{bundle}", &json_text(&dir));
            tool(st, name, serde_json::from_str(&arguments).unwrap());
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    settle(&mut h);
    let tilt = glam::DQuat::from_rotation_x(40f64.to_radians());
    let output_start = session(&h).doc.assembly().component(soliddraft_assembly::ComponentId(9)).unwrap().placement;
    assert!(output_start.rotation.angle_between(tilt) < 1e-9, "{output_start:?}");

    // Pick each shaft's side at the middle of its axis, seen from the right: from the front
    // the output shaft stands in front of the input.
    button(&mut h, "Mate");
    button(&mut h, "Universal Joint");
    assert_eq!(h.state().state.assembly.mate.family, soliddraft_app::mates::Family::UniversalJoint);
    view(&mut h, StandardView::Right);
    settle(&mut h);
    let input_mid = Vec3::new(10.0, 5.0, 22.0);
    let output_mid = (output_start.translation + tilt * glam::DVec3::new(0.0, 0.0, 22.0)).as_vec3();
    for (at, component) in [(input_mid, 4), (output_mid, 9)] {
        let at = screen(&h, at);
        click_at(&mut h, at);
        settle(&mut h);
        let d = &h.state().state.assembly.mate;
        let picked = [&d.a, &d.b].into_iter().flatten().last().cloned().expect("a pick names a face");
        assert_eq!(picked.path.to_string(), component.to_string(), "{picked:?}");
        assert!(picked.label.starts_with("Boss-Extrude1"), "{picked:?}");
    }
    snapshot(&mut h, "universal-1-picked");
    type_into(&mut h, "Mate name", "U");
    button(&mut h, "Add mate");
    settle(&mut h);
    assert!(h.state().state.assembly.mate.error.is_none(), "{:?}", h.state().state.assembly.mate.error);
    assert_readout(&mut h, "U: universal joint");
    snapshot(&mut h, "universal-2-added");

    // Turn the input 30 degrees under mates: the bent output turns atan(tan 30 / cos 40).
    let turn = glam::DQuat::from_rotation_z(30f64.to_radians());
    let arguments = json!({ "path": "4", "placement": { "translation": [10, 5, 0], "rotation": turn.to_array() } });
    tool(&mut h.state_mut().state, "assembly_drag", arguments);
    settle(&mut h);
    let bend = 40f64.to_radians();
    let follows = 30f64.to_radians().sin().atan2(30f64.to_radians().cos() * bend.cos());
    let expected = glam::DQuat::from_axis_angle(tilt * glam::DVec3::Z, follows) * output_start.rotation;
    let output = session(&h).doc.assembly().component(soliddraft_assembly::ComponentId(9)).unwrap().placement;
    assert!(output.rotation.angle_between(expected) < 1e-7, "{output:?} against {expected:?}");
    view(&mut h, StandardView::Isometric);
    settle(&mut h);
    snapshot(&mut h, "universal-3-driven");
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// A path as JSON string contents, so a Windows path's backslashes stay valid JSON escapes.
fn json_text(path: &std::path::Path) -> String {
    let quoted = serde_json::to_string(path).unwrap();
    quoted[1..quoted.len() - 1].to_owned()
}
