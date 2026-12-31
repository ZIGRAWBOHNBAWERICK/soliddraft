//! Fillet and Chamfer accept a picked face, and a kernel refusal leaves the part usable.
//! Driven through egui_kittest against the real wgpu pipeline and the real Catallax
//! kernel, with the gestures a user makes: pick in the viewport, press the ribbon
//! command, press OK.
//!
//! The box carries the positive cases and the refuse-then-retry recovery. The extruded
//! slot is the captain's body: Catallax rounds its whole top boundary and one straight top
//! edge, and the viewport draws both. It still refuses a chamfer of that boundary and a
//! radius too large for the slot, so it also carries the refusal cases: the panel must
//! retain the typed diagnostic behind its explanation, the part must stay usable, and no red failed feature
//! may block the next pick.
//!
//! Asserts a renderer exists: an acceptance run that skips is not acceptance.

use egui::{Key, Modifiers, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::document::{
    Command, Document, EdgeRef, ExtrudeParams, FeatureKind, FeatureStatus, PlaneKind, ProfileKind, Selection,
    SketchPlane,
};
use soliddraft_app::state::{EditorParams, NoteKind};
use soliddraft_kernel_api::{EdgeId, FaceId, OpTag, StepOptions};
use soliddraft_sketch::P2;

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::render_steps;

type App = Harness<'static, SolidDraftApp>;

/// The rendered harnesses share one adapter; one test at a time.
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn oblique_fillet_mass_properties_appear_in_the_window() {
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_app::state::{AppAction, AppState};
    use soliddraft_assistant::{Caller, tools::call_checked};
    use soliddraft_kernel_api::Kernel;
    let _gpu = gpu();
    let scenario: serde_json::Value =
        serde_json::from_str(include_str!("../../../ci/scenarios/oblique-cylinder-fillet.json")).unwrap();
    let kernel = std::sync::Arc::new(soliddraft_kernel_catallax::CatallaxKernel::with_diagnostics(20_000_000));
    let mut state = AppState::new(Document::new("Oblique rim", kernel.clone()));
    for step in scenario["steps"].as_array().unwrap().iter().take(5) {
        let out = call_checked(
            &mut AppTools { state: &mut state },
            step["tool"].as_str().unwrap(),
            step["arguments"].clone(),
            &Caller::Mcp { client: "fillet-test".into() },
        );
        assert!(!out.is_error, "{}", out.content);
    }
    let mut material = soliddraft_materials::Material::new("fixture", "Fixture material");
    material.density_kg_m3 = Some(2700.0);
    let command = soliddraft_model::Command::SetMaterial {
        material: Some(material),
        default_appearance: None,
        scope: soliddraft_document::ConfigScope::All,
    };
    state.doc.run_journal_command(serde_json::json!({"op":"execute","command":command})).unwrap();
    let id = state.doc.features.last().unwrap().id;
    state.doc.selection = Some(Selection::Feature(id));
    let mut app = harness(state.doc);
    app.run_steps(4);
    ribbon::open_options(&mut app);
    app.state_mut().state.push(AppAction::MeasureMassProperties);
    app.run_steps(4);
    let camera_while_pending = if app.query_by_label("Calculating mass properties...").is_some() {
        app.render().unwrap().save(proof_folder().join("mass-pending.png")).unwrap();
        app.key_press(Key::T);
        app.run_steps(4);
        assert_eq!(app.state().state.viewport.camera.view_name, "Top");
        assert!(
            kernel.cached_mass_properties(app.state().state.doc.display_body().unwrap()).is_none(),
            "the camera command completed before the pending measurement"
        );
        "Top".to_owned()
    } else {
        assert!(
            kernel.cached_mass_properties(app.state().state.doc.display_body().unwrap()).is_some(),
            "mass properties were neither pending nor computed"
        );
        "computed".to_owned()
    };
    let start = std::time::Instant::now();
    let mut diagnostics = serde_json::json!({"calls":[],"questions":[]});
    loop {
        collect_kernel_diagnostics(&kernel, &mut diagnostics);
        if let Some(refused) = diagnostics["calls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|call| call["operation"] == "mass_properties" && call["status"] == "refused")
        {
            std::fs::write(proof_folder().join("kernel.json"), serde_json::to_vec_pretty(&diagnostics).unwrap())
                .unwrap();
            panic!("mass properties refused: {}", refused["error"]);
        }
        let state = &app.state().state;
        assert!(
            !state.note.as_ref().is_some_and(|n| n.kind == NoteKind::Error),
            "{}",
            state.note.as_ref().map_or("", |n| n.text.as_str())
        );
        if state.doc.kernel().cached_mass_properties(state.doc.feature(id).unwrap().body.unwrap()).is_some() {
            break;
        }
        assert!(start.elapsed().as_secs() < 600, "mass properties did not arrive");
        std::thread::sleep(std::time::Duration::from_millis(10));
        app.run_steps(1);
    }
    app.run_steps(2);
    app.get_by_label("Volume");
    let mass = app.state().state.doc.mass_properties(id).unwrap();
    assert!(mass.volume > 600.0 && mass.volume < 200.0 * std::f64::consts::PI);
    assert!(mass.inertia.is_some());
    let hundredths = (mass.volume.without_mark() * 100.0).round() / 100.0;
    app.get_by_label(&format!("{hundredths} mm³"));
    app.get_by_label("Mass");
    let kg = mass.volume * 2700e-9;
    app.get_by_label(&format!("{kg:.6} kg"));
    let folder = proof_folder();
    app.render().unwrap().save(folder.join("mass-result.png")).unwrap();
    let exported = call_checked(
        &mut AppTools { state: &mut app.state_mut().state },
        "export_step",
        serde_json::json!({"path":folder.join("oblique.step")}),
        &Caller::Mcp { client: "fillet-test".into() },
    );
    assert!(!exported.is_error, "{}", exported.content);
    let mut properties = serde_json::json!({
        "area":mass.area,"mass_kg":kg.without_mark(),"centroid":mass.centroid,
        "inertia":mass.inertia,"camera_while_pending":camera_while_pending
    });
    mass.volume.write(&mut properties, "volume");
    std::fs::write(folder.join("properties.json"), serde_json::to_vec_pretty(&properties).unwrap()).unwrap();
    collect_kernel_diagnostics(&kernel, &mut diagnostics);
    assert!(
        diagnostics["calls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|call| call["operation"] == "mass_properties" && call["on_capture_thread"] == false)
    );
    std::fs::write(folder.join("kernel.json"), serde_json::to_vec_pretty(&diagnostics).unwrap()).unwrap();
}

fn collect_kernel_diagnostics(kernel: &soliddraft_kernel_catallax::CatallaxKernel, collected: &mut serde_json::Value) {
    let mut chunk = kernel.take_diagnostics().unwrap();
    for key in ["calls", "questions"] {
        collected[key].as_array_mut().unwrap().append(chunk[key].as_array_mut().unwrap());
    }
}

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    let guard = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    assert!(!adapters.is_empty(), "this acceptance test requires a renderer");
    let config = std::env::temp_dir().join(format!("soliddraft-fillet-face-{}", std::process::id()));
    std::fs::create_dir_all(&config).unwrap();
    soliddraft_app::file::set_config_dir(Some(config));
    guard
}

// ---------------------------------------------------------------------------
// The two bodies.

/// A 60 x 40 x 20 plate standing on z = 0: six planar faces, twelve straight edges,
/// and a top boundary the kernel can round (proved by the edge-pick regression test).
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

/// A 50 x 10 slot, 10 deep: line and arc top edges meeting tangentially. Catallax
/// rounds the whole top boundary or one straight top edge, but refuses a chamfer of the
/// boundary, so this is also the body whose refusal must not poison the part.
fn slot_document() -> Document {
    let mut doc = Document::new("Slot", soliddraft_app::startup::kernel());
    let sketch = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
        .unwrap()
        .unwrap();
    let mut drawing = soliddraft_sketch::Sketch::new();
    drawing.slot(P2::new(0.0, 0.0), 50.0, 10.0).unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { sketch: Some(sketch), depth: 10.0, ..Default::default() },
        via_assistant: false,
    })
    .unwrap();
    doc
}

/// The box with a 10 mm hole through it, 1 mm in from the front wall. Catallax cannot
/// yet trim a fillet of the hole's rim against the hole wall.
fn holed_box_document() -> Document {
    let mut doc = Document::new("Holed box", soliddraft_app::startup::kernel());
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams {
            profile: ProfileKind::Rectangle { width: 60.0, height: 40.0 },
            depth: 20.0,
            ..Default::default()
        },
        via_assistant: false,
    })
    .unwrap();
    let sketch = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 20.0 } })
        .unwrap()
        .unwrap();
    let mut drawing = soliddraft_sketch::Sketch::new();
    drawing.circle_at(P2::new(0.0, -14.0), 10.0).unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();
    doc.apply(Command::AddCut { params: soliddraft_app::document::CutParams::new(sketch) }).unwrap();
    doc
}

/// The midpoint of a straight top edge of the slot.
fn straight_top_edge(doc: &Document) -> glam::Vec3 {
    doc.edges
        .iter()
        .find(|e| (e.midpoint.z - 10.0).abs() < 1e-9 && (e.midpoint.y.abs() - 5.0).abs() < 1e-9)
        .map(|e| e.midpoint)
        .expect("a straight top edge of the slot")
}

// ---------------------------------------------------------------------------
// Driving the real app.

fn harness(doc: Document) -> App {
    let mut app = Harness::builder()
        .with_size(vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, doc, Automation::default()));
    app.run_steps(10);
    app.key_press(Key::Z);
    app.run_steps(30);
    app
}

fn button(app: &mut App, label: &str) {
    // With no room for a tool's card, the strip lists it in its group's More menu.
    ribbon::open_more_menu(app, label);
    app.get_all_by_role_and_label(egui::accesskit::Role::Button, label)
        .next()
        .unwrap_or_else(|| panic!("missing button {label}"))
        .click();
    app.run_steps(4);
}

fn click(app: &mut App, point: Pos2) {
    render_steps::rendered(app, |app| {
        let steps = render_steps::await_pick(app, point);
        app.run_steps(4_usize.saturating_sub(steps));
        for pressed in [true, false] {
            app.event(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            });
            app.step();
        }
    });
    app.run_steps(4);
}

/// Clicks a world point in the viewport, as a user picks a face or an edge.
fn click_world(app: &mut App, world: glam::Vec3) {
    let point = {
        let state = &app.state().state;
        state.viewport.camera.project(world, state.viewport.rect).expect("the point is on screen")
    };
    click(app, point);
}

/// Types a value into a panel's millimetre field and leaves it, as a user does before
/// pressing OK.
fn type_field(app: &mut App, label: &str, value: &str) {
    app.get_by_label(label).click();
    app.run_steps(2);
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.get_by_label(label).type_text(value);
    app.run_steps(3);
    // Enter would accept the form: leave the field, as a click elsewhere does.
    app.ctx.memory_mut(|m| m.focused().into_iter().for_each(|id| m.surrender_focus(id)));
    app.run_steps(4);
}

/// The panel's own OK button, labelled with its shortcut ("OK").
fn ok(app: &mut App) {
    app.get_all_by_role_and_label(egui::accesskit::Role::Button, "OK")
        .next()
        .expect("the open panel has an OK button")
        .click();
    app.run_steps(30);
}

// ---------------------------------------------------------------------------
// Reading the contracts the tests assert against.

fn volume(doc: &Document) -> f64 {
    let body = doc.display_body().expect("a body to measure");
    doc.kernel().mass_properties(body).expect("mass properties of the body").volume.without_mark()
}

/// Volume, face count and edge count of the shown body: the shape a refusal must not
/// change.
fn shape(doc: &Document) -> (f64, usize, usize) {
    let body = doc.display_body().expect("a body to measure");
    let topology = doc.kernel().topology(body).expect("topology of the body");
    let volume = doc.kernel().mass_properties(body).expect("mass properties of the body").volume.without_mark();
    (volume, topology.faces.len(), topology.edges.len())
}

/// The edge ids on a face's boundary, from the kernel's own topology: the set a face
/// pick must expand into.
fn face_boundary(doc: &Document, face: FaceId) -> Vec<EdgeId> {
    let body = doc.display_body().expect("a body");
    let topology = doc.kernel().topology(body).expect("topology of the body");
    let mut edges =
        topology.faces.iter().find(|f| f.id == face).expect("the picked face is in the body's topology").edges.clone();
    edges.sort();
    edges
}

/// The panel's edge references resolved on the shown body, in panel order: the same
/// resolution the preview and the commit make.
fn panel_edges(doc: &Document, refs: &[EdgeRef]) -> Vec<EdgeId> {
    let body = doc.display_body().expect("a body");
    refs.iter()
        .map(|r| doc.model().resolve_edge(r, body).unwrap_or_else(|repair| panic!("{}: {}", r.label, repair.message)))
        .collect()
}

/// The typed diagnostic retained behind the interface's explanation.
fn typed_reason(text: &str) -> String {
    let start = ["fillet.", "chamfer."]
        .iter()
        .filter_map(|namespace| text.find(namespace))
        .min()
        .unwrap_or_else(|| panic!("no typed `fillet.` / `chamfer.` reason in {text:?}"));
    let end = text[start..].find(':').map_or(text.len(), |i| start + i);
    text[start..end].to_owned()
}

/// The diagnostic for this edge set and size. The editor and note retain it even
/// when the interface presents a plain explanation.
fn kernel_refusal(doc: &Document, edges: &[EdgeId], size: f64, chamfer: bool) -> String {
    let body = doc.display_body().expect("a body");
    let tag = OpTag::new("contract");
    let refused = if chamfer {
        doc.kernel().chamfer(&tag, body, edges, size).expect_err("the kernel refuses this chamfer")
    } else {
        doc.kernel().fillet(&tag, body, edges, size).expect_err("the kernel refuses this fillet")
    };
    refused.to_string()
}

/// The one built fillet (or chamfer) the positive case expects. A refused earlier
/// attempt may still sit in the tree suppressed, so this names the active one.
fn the_rounding(doc: &Document, chamfer: bool) -> &soliddraft_app::document::Feature {
    let live: Vec<_> = doc
        .features
        .iter()
        .filter(|f| match &f.kind {
            FeatureKind::Chamfer(_) => chamfer,
            FeatureKind::Fillet(_) => !chamfer,
            _ => false,
        })
        .filter(|f| !f.suppressed && f.status != FeatureStatus::Inactive)
        .collect();
    assert_eq!(
        live.len(),
        1,
        "one built {}: {:?}",
        if chamfer { "chamfer" } else { "fillet" },
        doc.features.iter().map(|f| format!("{} {:?}", f.name, f.status)).collect::<Vec<_>>()
    );
    assert_eq!(live[0].status, FeatureStatus::Ok, "{}", live[0].name);
    live[0]
}

/// The refusal left no blocking failure: either the command was rolled back (no feature
/// at all) or the refused feature is suppressed and marked inactive. Both keep
/// `edge_ref`/`face_ref` live, which is what the next pick needs. A red `Error` or
/// `NeedsRepair` feature does neither, and must never be the outcome.
fn assert_no_blocking_failure(doc: &Document, what: &str) {
    let red: Vec<_> = doc
        .features
        .iter()
        .filter(|f| matches!(f.status, FeatureStatus::Error(_) | FeatureStatus::NeedsRepair(_)))
        .map(|f| format!("{} {:?}", f.name, f.status))
        .collect();
    assert!(red.is_empty(), "{what} left a failed feature that blocks every later reference: {red:?}");
    let live: Vec<_> = doc
        .features
        .iter()
        .filter(|f| matches!(f.kind, FeatureKind::Fillet(_) | FeatureKind::Chamfer(_)))
        .filter(|f| !f.suppressed && f.status != FeatureStatus::Inactive)
        .map(|f| format!("{} {:?}", f.name, f.status))
        .collect();
    assert!(live.is_empty(), "{what} left a refused feature active and unmarked: {live:?}");
    assert_eq!(doc.error_count(), 0, "{what} left the part with errors");
}

/// A refused pick must not take the part's names away: the next face pick resolves, has
/// a persistent name, and its own panel fills with the face's boundary edges.
fn assert_picks_still_work(app: &mut App, pick: glam::Vec3, expected_edges: usize, command: &str) {
    {
        let state = &app.state().state;
        assert!(state.editor.is_none(), "the refusal left its panel open");
    }
    click_world(app, pick);
    {
        let state = &app.state().state;
        assert!(
            matches!(state.doc.selection, Some(Selection::Face(_))),
            "the face after a refusal is still picked, not {:?}",
            state.doc.selection
        );
        let Some(Selection::Face(face)) = state.doc.selection else { unreachable!() };
        assert!(state.doc.face_ref(face).is_some(), "a face after a refusal still has a persistent name");
    }
    button(app, command);
    let state = &app.state().state;
    let editor = state.editor.as_ref().expect("the next pick opens a panel");
    assert_eq!(
        editor.edges().len(),
        expected_edges,
        "the next panel shows the picked face's boundary edges, not an empty list: {:?}",
        editor.error
    );
    assert_ne!(editor.error.as_deref(), Some("select at least one edge"), "the part's names went dead");
}

// ---------------------------------------------------------------------------
// The geometry the positive cases assert. Derived from the shape, not from a recording.

/// A w x h x d box whose four top edges are rounded at r: the straight runs lose
/// `r^2 (1 - pi/4)` each, and each of the four corners loses a `r^3 / 3` patch.
fn rounded_box_volume(w: f64, h: f64, d: f64, r: f64) -> f64 {
    let straight = 2.0 * (w - 2.0 * r) + 2.0 * (h - 2.0 * r);
    w * h * d - straight * r * r * (1.0 - std::f64::consts::FRAC_PI_4) - 4.0 * r * r * r / 3.0
}

/// The same box with its four top edges bevelled at distance s: the top s of the body is
/// a stack of rectangles (w - 2z) x (h - 2z), so the cut-off volume is
/// `(w + h) s^2 - 4 s^3 / 3`.
fn bevelled_box_volume(w: f64, h: f64, d: f64, s: f64) -> f64 {
    w * h * d - ((w + h) * s * s - 4.0 * s * s * s / 3.0)
}

/// The size the open panel will apply: the radius of a fillet, the distance of a
/// chamfer. Read from the panel so the tests do not pin the app's defaults.
fn rounding_size(editor: &soliddraft_app::state::FeatureEditor) -> f64 {
    match &editor.params {
        EditorParams::Fillet(p) => p.radius,
        EditorParams::Chamfer(c) => c.distance,
        _ => panic!("not a fillet or chamfer panel"),
    }
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-6 * expected.abs()
}

/// The shown body is the same shape: same volume (to the kernel's precision), same
/// face and edge counts. Body ids may differ when an implementation rebuilds, so only
/// the geometry is compared.
fn same_shape(before: (f64, usize, usize), after: (f64, usize, usize)) -> bool {
    close(after.0, before.0) && after.1 == before.1 && after.2 == before.2
}

// ---------------------------------------------------------------------------
// (1) A face pick is a fillet or chamfer input.

#[test]
fn fillet_a_picked_face_rounds_all_its_edges() {
    let _gpu = gpu();
    let mut app = harness(box_document());
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 20.0));
    let state = &app.state().state;
    let Some(Selection::Face(face)) = state.doc.selection else {
        panic!("the top face is picked, not {:?}", state.doc.selection);
    };
    let expected = face_boundary(&state.doc, face);
    assert_eq!(expected.len(), 4, "a box top face has four boundary edges");
    let before = volume(&state.doc);

    button(&mut app, "Fillet");
    let editor = app.state().state.editor.as_ref().expect("Fillet opens on a face pick");
    assert!(matches!(&editor.params, EditorParams::Fillet(_)), "the Fillet panel opened");
    let radius = rounding_size(editor);
    let mut shown = panel_edges(&app.state().state.doc, editor.edges());
    shown.sort();
    assert_eq!(shown, expected, "the face pick expands into exactly the face's boundary edges");
    assert!(editor.error.is_none(), "the panel previews: {:?}", editor.error);
    assert!(editor.preview.result.is_some(), "the preview shows the rounded body");

    ok(&mut app);
    let state = &app.state().state;
    let note = state.note.as_ref().expect("committing leaves a note");
    assert_eq!(note.kind, NoteKind::Ok, "{}", note.text);
    let fillet = the_rounding(&state.doc, false);
    assert_eq!(state.doc.display_body(), fillet.body, "the rounded body is shown");
    let expected = rounded_box_volume(60.0, 40.0, 20.0, radius);
    assert!(close(volume(&state.doc), expected), "{} not {expected}", volume(&state.doc));
    assert!(volume(&state.doc) < before, "a fillet removes material");
}

#[test]
fn chamfer_a_picked_face_bevels_all_its_edges() {
    let _gpu = gpu();
    let mut app = harness(box_document());
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 20.0));
    let state = &app.state().state;
    let Some(Selection::Face(face)) = state.doc.selection else {
        panic!("the top face is picked, not {:?}", state.doc.selection);
    };
    let expected = face_boundary(&state.doc, face);
    let before = volume(&state.doc);

    button(&mut app, "Chamfer");
    let editor = app.state().state.editor.as_ref().expect("Chamfer opens on a face pick");
    assert!(matches!(&editor.params, EditorParams::Chamfer(_)), "the Chamfer panel opened");
    let distance = rounding_size(editor);
    let mut shown = panel_edges(&app.state().state.doc, editor.edges());
    shown.sort();
    assert_eq!(shown, expected, "the face pick expands into exactly the face's boundary edges");
    assert!(editor.error.is_none(), "the panel previews: {:?}", editor.error);
    assert!(editor.preview.result.is_some(), "the preview shows the bevelled body");

    ok(&mut app);
    let state = &app.state().state;
    let note = state.note.as_ref().expect("committing leaves a note");
    assert_eq!(note.kind, NoteKind::Ok, "{}", note.text);
    let chamfer = the_rounding(&state.doc, true);
    assert_eq!(state.doc.display_body(), chamfer.body, "the bevelled body is shown");
    let expected = bevelled_box_volume(60.0, 40.0, 20.0, distance);
    assert!(close(volume(&state.doc), expected), "{} not {expected}", volume(&state.doc));
    assert!(volume(&state.doc) < before, "a chamfer removes material");
}

// ---------------------------------------------------------------------------
// (1, the other half) Edge picks keep working exactly as they do today.

#[test]
fn fillet_edge_picks_still_round_the_box_top() {
    let _gpu = gpu();
    let mut app = harness(box_document());
    let top: Vec<_> = {
        let doc = &app.state().state.doc;
        doc.edges.iter().filter(|e| (e.midpoint.z - 20.0).abs() < 1e-9).map(|e| e.midpoint).collect()
    };
    assert_eq!(top.len(), 4, "four edges on the box top");
    for (i, midpoint) in top.iter().enumerate() {
        click_world(&mut app, *midpoint);
        let state = &app.state().state;
        if i == 0 {
            assert!(matches!(state.doc.selection, Some(Selection::Edge(_))), "an edge is picked");
            button(&mut app, "Fillet");
        } else {
            assert!(state.editor.is_some(), "the open panel stays up between picks");
        }
    }
    let state = &app.state().state;
    let editor = state.editor.as_ref().expect("Fillet opens on the first edge pick");
    assert_eq!(editor.edges().len(), 4, "four edge picks fill one panel: {:?}", editor.error);
    assert!(editor.error.is_none(), "the panel previews: {:?}", editor.error);
    assert!(editor.preview.result.is_some(), "the preview shows the rounded body");
    let radius = rounding_size(editor);

    ok(&mut app);
    let state = &app.state().state;
    let note = state.note.as_ref().expect("committing leaves a note");
    assert_eq!(note.kind, NoteKind::Ok, "{}", note.text);
    the_rounding(&state.doc, false);
    let expected = rounded_box_volume(60.0, 40.0, 20.0, radius);
    assert!(close(volume(&state.doc), expected), "{} not {expected}", volume(&state.doc));
}

// ---------------------------------------------------------------------------
// The captain's slot: its top edges round as the box's do.

/// The committed fillet replaced the part on screen: an OK note, the rounded body drawn
/// with a mesh, less material, a valid exact body with a STEP export, and a green status.
fn assert_rounded_slot_on_screen(app: &mut App, before: f64) {
    {
        let state = &app.state().state;
        let note = state.note.as_ref().expect("committing leaves a note");
        assert_eq!(note.kind, NoteKind::Ok, "{}", note.text);
        let fillet = the_rounding(&state.doc, false);
        assert_eq!(state.doc.display_body(), fillet.body, "the rounded slot is shown");
        assert_eq!(state.doc.display_failure(), None);
        assert!(state.doc.triangle_count() > 0, "the rounded slot has a display mesh");
        assert!(volume(&state.doc) < before, "a fillet removes material");

        let kernel = state.doc.kernel();
        let body = fillet.body.expect("the fillet built a body");
        assert!(kernel.validate(body).expect("a validity answer").valid, "the rounded slot is valid");
        let step = kernel.export_step(body, &StepOptions::default()).expect("a STEP export").report;
        assert!(step.within_tolerance, "{step:?}");
    }
    assert_eq!(app.state().state.doc.error_count(), 0, "the rounded slot has no failed feature");
    let status = ribbon::status_lines(app);
    assert!(status.iter().any(|line| line == "Rebuild OK"), "{status:?}");
    assert!(!status.iter().any(|line| line == "Display failed"), "{status:?}");
}

#[test]
fn fillet_a_picked_slot_face_rounds_its_whole_top_boundary() {
    let _gpu = gpu();
    let mut app = harness(slot_document());
    let before = volume(&app.state().state.doc);
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 10.0));
    let expected = {
        let state = &app.state().state;
        let Some(Selection::Face(face)) = state.doc.selection else {
            panic!("the slot's top face is picked, not {:?}", state.doc.selection);
        };
        face_boundary(&state.doc, face)
    };
    assert_eq!(expected.len(), 4, "the slot's top face has four boundary edges");

    button(&mut app, "Fillet");
    {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("Fillet opens on the slot's face pick");
        let mut shown = panel_edges(&state.doc, editor.edges());
        shown.sort();
        assert_eq!(shown, expected, "the face pick expands into exactly the face's boundary edges");
        assert!(editor.error.is_none(), "the panel previews: {:?}", editor.error);
        assert!(editor.preview.result.is_some(), "the preview shows the rounded slot");
    }

    ok(&mut app);
    assert_rounded_slot_on_screen(&mut app, before);
}

#[test]
fn fillet_edge_on_the_slot_rounds_the_straight_top_edge() {
    let _gpu = gpu();
    let mut app = harness(slot_document());
    let before = volume(&app.state().state.doc);
    let midpoint = straight_top_edge(&app.state().state.doc);
    click_world(&mut app, midpoint);

    // F is the Fillet shortcut with an edge selected.
    app.key_press(Key::F);
    app.run_steps(4);
    {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("F opens Fillet on an edge pick");
        assert_eq!(editor.edges().len(), 1);
        assert!(editor.error.is_none(), "the panel previews: {:?}", editor.error);
        assert!(editor.preview.result.is_some(), "the preview shows the rounded slot");
    }

    ok(&mut app);
    assert_rounded_slot_on_screen(&mut app, before);
}

fn demo_branch_pick_fillets_and_reopens(label: &str) {
    let _gpu = gpu();
    let mut app = harness(soliddraft_app::startup::demo_document());
    ribbon::run_command(&mut app, "view_back");
    let (edge, midpoint, faces) = {
        let doc = &app.state().state.doc;
        let topology = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
        let edge = topology
            .edges
            .iter()
            .find(|edge| {
                doc.named_edge(edge.id).is_some_and(|name| {
                    format!("{} · {}", doc.feature(name.feature).unwrap().name, name.label) == label
                })
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        assert_eq!(edge.curve, soliddraft_kernel_api::CurveKind::Other, "saved curve classifications must not change");
        let midpoint = glam::vec3(
            ((edge.bbox.min.x + edge.bbox.max.x) * 0.5) as f32,
            ((edge.bbox.min.y + edge.bbox.max.y) * 0.5) as f32,
            ((edge.bbox.min.z + edge.bbox.max.z) * 0.5) as f32,
        );
        (edge.id, midpoint, topology.faces.len())
    };
    click_world(&mut app, midpoint);
    assert_eq!(
        app.state().state.doc.selection,
        Some(Selection::Edge(edge)),
        "{label}: the viewport picked the wrong edge"
    );
    button(&mut app, "Fillet");
    type_field(&mut app, "Radius value", "1");
    let editor = app.state().state.editor.as_ref().expect("Fillet opens on the selected edge");
    assert_eq!(editor.edges().len(), 1);
    assert!(editor.error.is_none(), "{label}: {:?}", editor.error);
    assert!(editor.preview.result.is_some(), "{label}: no fillet preview");
    ok(&mut app);
    let doc = &app.state().state.doc;
    the_rounding(doc, false);
    let rounded_faces = doc.kernel().topology(doc.display_body().unwrap()).unwrap().faces.len();
    assert!(rounded_faces > faces);
    assert!(doc.triangle_count() > 0);
    let saved = doc.model().to_bytes().unwrap();
    let frame = proof_folder().join(format!("demo-{}.png", label.rsplit(' ').next().unwrap()));
    app.render().unwrap().save(frame).unwrap();
    drop(app);
    let reopened =
        soliddraft_app::file::open_bytes("demo-fillet.dwprt", &saved, soliddraft_app::startup::kernel(), None).unwrap();
    the_rounding(&reopened, false);
    assert!(reopened.features.iter().all(|feature| feature.status == FeatureStatus::Ok));
    assert_eq!(reopened.kernel().topology(reopened.display_body().unwrap()).unwrap().faces.len(), rounded_faces);
    // The part was reopened outside a window, so a GPU preview it shows was meshed for the
    // dropped window's renderer. This window must not draw those buffers; the part reaches
    // its checked mesh instead.
    let mut app = harness(reopened);
    app.state_mut().state.doc.finish_display();
    app.run_steps(4);
    let doc = &app.state().state.doc;
    let mesh = &doc.meshes[&doc.display_body().unwrap()];
    assert!(!mesh.is_gpu_preview(), "{label}: the reopened part shows its checked mesh");
    assert!(doc.triangle_count() > 0);
    app.render()
        .unwrap()
        .save(proof_folder().join(format!("demo-{}-reopened.png", label.rsplit(' ').next().unwrap())))
        .unwrap();
}

#[test]
fn demo_edge_6_viewport_pick_fillets_and_reopens() {
    demo_branch_pick_fillets_and_reopens("Boss-Extrude3 · Edge 6");
}

#[test]
fn demo_edge_8_viewport_pick_fillets_and_reopens() {
    demo_branch_pick_fillets_and_reopens("Boss-Extrude3 · Edge 8");
}

/// A face pick takes the face's sharp edges and leaves out its smooth ones, as SolidWorks
/// does. The slot's straight wall meets each round end tangentially along a vertical
/// line, where there is no corner to round, so the pick takes only the wall's top and
/// bottom edges.
#[test]
fn a_slot_wall_pick_leaves_out_its_tangent_edges() {
    let _gpu = gpu();
    let mut app = harness(slot_document());
    click_world(&mut app, glam::Vec3::new(0.0, -5.0, 5.0));
    let sharp = {
        let state = &app.state().state;
        let Some(Selection::Face(face)) = state.doc.selection else {
            panic!("the slot's straight wall is picked, not {:?}", state.doc.selection);
        };
        let boundary = face_boundary(&state.doc, face);
        let topology = state.doc.kernel().topology(state.doc.display_body().unwrap()).unwrap();
        let level = |e: &EdgeId| {
            let bbox = topology.edge(*e).expect("a boundary edge").bbox;
            (bbox.max.z - bbox.min.z).abs() < 1e-9
        };
        assert_eq!(boundary.len(), 4, "the wall has a top, a bottom and two tangent lines: {boundary:?}");
        let sharp: Vec<EdgeId> = boundary.into_iter().filter(level).collect();
        assert_eq!(sharp.len(), 2, "the wall's top and bottom edges");
        sharp
    };

    button(&mut app, "Fillet");
    let state = &app.state().state;
    let editor = state.editor.as_ref().expect("Fillet opens on the wall pick");
    let mut shown = panel_edges(&state.doc, editor.edges());
    shown.sort();
    assert_eq!(shown, sharp, "the wall pick takes its top and bottom edges, not the lines tangent to the round ends");
    assert_eq!(editor.feedback.pick, None);
}

/// The hole's rim at R2 is refused by both fillet constructions: the exact one cannot trim
/// the round against the faces around it (an `intersect.` refusal, which stays the
/// kernel's code), and the general one's trimmed round would cross another boundary
/// (`numerical.invalid-trim` at Catallax 522948f6). The panel gives the general
/// construction's reason, the one that holds, in plain words and without either code.
#[test]
fn a_fillet_both_constructions_refuse_says_so_in_the_panel() {
    let _gpu = gpu();
    let mut app = harness(holed_box_document());
    click_world(&mut app, glam::Vec3::new(-5.0, -14.0, 20.0));
    assert!(
        matches!(app.state().state.doc.selection, Some(Selection::Edge(_))),
        "the hole's rim is picked, not {:?}",
        app.state().state.doc.selection
    );
    button(&mut app, "Fillet");
    type_field(&mut app, "Radius value", "2");
    app.run_steps(30);
    let diagnostic = {
        let editor = app.state().state.editor.as_ref().expect("Fillet opens on the rim pick");
        editor.error.clone().expect("the panel shows the refusal")
    };
    assert!(diagnostic.contains("intersect."), "the exact construction cannot trim: {diagnostic}");
    assert!(
        diagnostic.contains("numerical continuation refused")
            && (diagnostic.contains("hole crosses or touches another boundary")
                || diagnostic.contains("real-domain publication")),
        "nor can the general one: {diagnostic}"
    );
    let shown = "This fillet cannot be made on the selected edges, so reduce the radius or select different edges.";
    assert!(app.query_all_by_label(shown).next().is_some(), "the panel gives the general reason: {diagnostic}");
    assert!(app.query_all_by_label_contains("could not be done with this shape").next().is_none());
    app.render().unwrap().save(proof_folder().join("fillet-trim-refusal.png")).unwrap();
}

/// A 60 x 40 x 10 plate with a 10 mm hole 15 mm from its nearest side: the hole's rim and
/// that side's edge round together until the two rounds meet at 5 mm.
fn plate_with_a_hole() -> Document {
    let mut doc = Document::new("Plate", soliddraft_app::startup::kernel());
    let sketch = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
        .unwrap()
        .unwrap();
    let mut drawing = soliddraft_sketch::Sketch::new();
    drawing.rectangle(P2::new(0.0, 0.0), 60.0, 40.0).unwrap();
    drawing.circle_at(P2::new(10.0, 5.0), 10.0).unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { sketch: Some(sketch), depth: 10.0, ..Default::default() },
        via_assistant: false,
    })
    .unwrap();
    doc
}

/// The plate's top face takes the fillet on all five edges at the size the form opens with.
/// A radius past the one where the rounds meet names both edges, and the radius on the
/// button is one that builds.
#[test]
fn a_plate_and_its_hole_round_together_and_a_radius_is_offered_only_when_it_builds() {
    let _gpu = gpu();
    let mut app = harness(plate_with_a_hole());
    // The hole's edge turns into a torus: at a depth its circle has grown by d, and the
    // outline has shrunk by d, where d integrates to r^2 (1 - pi/4) and d^2 to
    // r^3 (5/3 - pi/2).
    let expected = |r: f64| {
        let pi = std::f64::consts::PI;
        let (first, second) = (r * r * (1.0 - pi / 4.0), r.powi(3) * (5.0 / 3.0 - pi / 2.0));
        24_000.0 - 250.0 * pi - 200.0 * first + 4.0 * second - pi * (10.0 * first + second)
    };
    click_world(&mut app, glam::Vec3::new(-15.0, 0.0, 10.0));
    button(&mut app, "Fillet");
    {
        let editor = app.state().state.editor.as_ref().expect("Fillet opens on a face pick");
        assert_eq!(editor.edges().len(), 5);
        assert_eq!(rounding_size(editor), 4.0, "the size the form opens with");
        assert!(editor.error.is_none() && editor.preview.result.is_some(), "4 mm previews: {:?}", editor.error);
    }
    type_field(&mut app, "Radius value", "30");
    app.run_steps(30);
    let said = app.query_all_by_label_contains("meet each other").next().is_some();
    let why = app.state().state.editor.as_ref().unwrap().error.clone();
    assert!(said, "the panel says which rounds meet: {why:?}");
    app.render().unwrap().save(proof_folder().join("fillet-plate-and-hole-refusal.png")).unwrap();
    button(&mut app, "Apply 4.99 mm radius");
    app.run_steps(30);
    let state = &app.state().state;
    assert!(state.editor.is_none(), "the offered radius built: {:?}", state.note.as_ref().map(|n| &n.text));
    let got = volume(&state.doc);
    assert!(close(got, expected(4.99)), "{got} not {}", expected(4.99));
}

// ---------------------------------------------------------------------------
// (2) and (3) A kernel refusal: the typed reason, and a part that stays usable.

#[test]
fn fillet_edge_refusal_on_the_slot_names_the_kernel_reason_and_leaves_the_part_usable() {
    let _gpu = gpu();
    let mut app = harness(slot_document());
    let before = shape(&app.state().state.doc);
    let midpoint = straight_top_edge(&app.state().state.doc);
    click_world(&mut app, midpoint);

    // F is the Fillet shortcut with an edge selected.
    app.key_press(Key::F);
    app.run_steps(4);
    // r = 20 on a 10 mm wide, 10 mm deep slot: the round cannot fit.
    type_field(&mut app, "Radius value", "20");
    let expected_reason = {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("F opens Fillet on an edge pick");
        assert_eq!(editor.edges().len(), 1);
        let shown = panel_edges(&state.doc, editor.edges());
        let expected_reason = typed_reason(&kernel_refusal(&state.doc, &shown, rounding_size(editor), false));
        let panel_says = editor.error.as_deref().expect("the panel shows the refusal");
        assert_eq!(typed_reason(panel_says), expected_reason, "the panel shows the kernel's reason: {panel_says}");
        expected_reason
    };

    ok(&mut app);
    {
        let state = &app.state().state;
        // A refused OK keeps the form open and says why there, not on the status bar.
        let editor = state.editor.as_ref().expect("a refused OK keeps the form open");
        let said = editor.refusal().expect("the form says why OK was refused");
        assert_eq!(typed_reason(said), expected_reason, "the form names the kernel's reason: {said}");
        assert!(state.note.as_ref().is_none_or(|n| n.kind != NoteKind::Error), "a refusal is no error note");
    }
    app.state_mut().state.push(soliddraft_app::state::AppAction::Editor(soliddraft_app::app::EditorAction::Cancel));
    app.run_steps(4);
    let after = shape(&app.state().state.doc);
    assert!(same_shape(before, after), "a refusal does not change the shown shape: {before:?} -> {after:?}");
    assert_no_blocking_failure(&app.state().state.doc, "the refused fillet");

    assert_picks_still_work(&mut app, glam::Vec3::new(0.0, 0.0, 10.0), 4, "Fillet");
}

#[test]
fn a_chamfer_of_the_slots_face_builds_and_one_too_wide_names_its_reason_and_leaves_the_part_usable() {
    let _gpu = gpu();
    let mut app = harness(slot_document());
    let before = shape(&app.state().state.doc);
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 10.0));
    let expected = {
        let state = &app.state().state;
        let Some(Selection::Face(face)) = state.doc.selection else {
            panic!("the slot's top face is picked, not {:?}", state.doc.selection);
        };
        face_boundary(&state.doc, face)
    };

    button(&mut app, "Chamfer");
    {
        // The size the form opens with leaves a slot narrower by it on every side: from the end
        // radius 5 it cuts 2 r L + pi r^2 at each depth, L being the straight length.
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("Chamfer opens on the slot's face pick");
        let size = rounding_size(editor);
        assert!(editor.error.is_none() && editor.preview.result.is_some(), "{size} mm previews: {:?}", editor.error);
        let (kernel, body) = (state.doc.kernel(), state.doc.display_body().unwrap());
        let made = kernel.chamfer(&OpTag::new("slot"), body, &expected, size).unwrap();
        let got = kernel.mass_properties(made.body).unwrap().volume.without_mark();
        kernel.release(made.body).unwrap();
        let pi = std::f64::consts::PI;
        let (outer, inner) = (5.0, 5.0 - size);
        let straight = (before.0 / 10.0 - pi * 25.0) / 10.0;
        let cut = |r: f64| straight * r * r + pi * r.powi(3) / 3.0;
        let expected = before.0 - before.0 / 10.0 * size + cut(outer) - cut(inner);
        assert!(close(got, expected), "{got} not {expected}");
    }
    // The slot is 10 mm wide.
    type_field(&mut app, "Distance value", "6");
    app.run_steps(4);
    let expected_reason = {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("the form stays open");
        let mut shown = panel_edges(&state.doc, editor.edges());
        shown.sort();
        assert_eq!(shown, expected, "the face pick expands into the face's boundary edges");
        let expected_reason = typed_reason(&kernel_refusal(&state.doc, &shown, rounding_size(editor), true));
        let panel_says = editor.error.as_deref().expect("the panel shows the refusal");
        assert_eq!(typed_reason(panel_says), expected_reason, "the panel shows the kernel's reason: {panel_says}");
        expected_reason
    };

    ok(&mut app);
    {
        let state = &app.state().state;
        // A refused OK keeps the form open and says why there, not on the status bar.
        let editor = state.editor.as_ref().expect("a refused OK keeps the form open");
        let said = editor.refusal().expect("the form says why OK was refused");
        assert_eq!(typed_reason(said), expected_reason, "the form names the kernel's reason: {said}");
        assert!(state.note.as_ref().is_none_or(|n| n.kind != NoteKind::Error), "a refusal is no error note");
    }
    app.state_mut().state.push(soliddraft_app::state::AppAction::Editor(soliddraft_app::app::EditorAction::Cancel));
    app.run_steps(4);
    let after = shape(&app.state().state.doc);
    assert!(same_shape(before, after), "a refusal does not change the shown shape: {before:?} -> {after:?}");
    assert_no_blocking_failure(&app.state().state.doc, "the refused chamfer");
    assert_picks_still_work(&mut app, glam::Vec3::new(0.0, 0.0, 10.0), 4, "Fillet");
}

// ---------------------------------------------------------------------------
// Recovery end to end: after a refusal, the same gesture with a size the kernel
// accepts must build.

#[test]
fn fillet_refusal_then_retry_rounds_the_box_top() {
    let _gpu = gpu();
    let mut app = harness(box_document());
    let before = volume(&app.state().state.doc);
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 20.0));
    button(&mut app, "Fillet");
    {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("Fillet opens on a face pick");
        assert_eq!(editor.edges().len(), 4, "the face pick expands into its boundary edges: {:?}", editor.error);
    }

    // R25 extends beyond the 20 mm wall. R10 now fits with finite strip ends.
    type_field(&mut app, "Radius value", "25");
    let expected_reason = {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("the panel stays open while typing");
        let shown = panel_edges(&state.doc, editor.edges());
        let expected_reason = typed_reason(&kernel_refusal(&state.doc, &shown, rounding_size(editor), false));
        let panel_says = editor.error.as_deref().expect("the panel shows the refusal");
        assert_eq!(typed_reason(panel_says), expected_reason, "the panel shows the kernel's reason: {panel_says}");
        expected_reason
    };
    ok(&mut app);
    {
        let state = &app.state().state;
        // A refused OK keeps the form open and says why there, not on the status bar.
        let editor = state.editor.as_ref().expect("a refused OK keeps the form open");
        let said = editor.refusal().expect("the form says why OK was refused");
        assert_eq!(typed_reason(said), expected_reason, "the form names the kernel's reason: {said}");
        assert!(state.note.as_ref().is_none_or(|n| n.kind != NoteKind::Error), "a refusal is no error note");
    }
    app.state_mut().state.push(soliddraft_app::state::AppAction::Editor(soliddraft_app::app::EditorAction::Cancel));
    app.run_steps(4);
    assert!(close(volume(&app.state().state.doc), before), "a refusal does not change the volume");
    assert_no_blocking_failure(&app.state().state.doc, "the refused fillet");

    // The same gesture again, at a radius that fits, must build with no cleanup first.
    click_world(&mut app, glam::Vec3::new(0.0, 0.0, 20.0));
    button(&mut app, "Fillet");
    let radius = {
        let state = &app.state().state;
        let editor = state.editor.as_ref().expect("the retry opens a panel");
        assert_eq!(editor.edges().len(), 4, "the retry collects the face's boundary edges: {:?}", editor.error);
        rounding_size(editor)
    };
    assert!(radius < 25.0, "the retry uses a smaller radius than the refused one: {radius}");
    ok(&mut app);
    let state = &app.state().state;
    let note = state.note.as_ref().expect("committing leaves a note");
    assert_eq!(note.kind, NoteKind::Ok, "{}", note.text);
    the_rounding(&state.doc, false);
    let expected = rounded_box_volume(60.0, 40.0, 20.0, radius);
    assert!(close(volume(&state.doc), expected), "{} not {expected}", volume(&state.doc));
}

#[test]
fn output_refusals_are_plain_in_the_window() {
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_app::state::AppState;
    use soliddraft_assistant::{Caller, tools::call_checked};
    let _gpu = gpu();
    let scenario: serde_json::Value =
        serde_json::from_str(include_str!("../../../ci/scenarios/oblique-cylinder-fillet.json")).unwrap();
    let mut state = AppState::new(Document::new("Output refusals", soliddraft_app::startup::kernel()));
    for step in scenario["steps"].as_array().unwrap().iter().take(5) {
        let out = call_checked(
            &mut AppTools { state: &mut state },
            step["tool"].as_str().unwrap(),
            step["arguments"].clone(),
            &Caller::Mcp { client: "fillet-test".into() },
        );
        assert!(!out.is_error, "{}", out.content);
    }
    let mut app = harness(state.doc);
    // These diagnostic fixtures exercise presentation; the attempted two-band and trimmed feature paths cannot build yet.
    for (diagnostic, shown, frame) in [
        (
            "export_step failed: step.unsupported-geometry: disagreeing shared-wall seam frames",
            "This shape cannot be written as STEP, so export STL or try a simpler shape.",
            "shared-wall-refusal",
        ),
        (
            "mass_properties failed: measure.unsupported-surface: trimmed rolling band",
            "The mass properties of this body could not be calculated, so try turning off its last feature.",
            "trimmed-band-refusal",
        ),
        (
            "fillet failed in the kernel: intersect.unsupported-pair: surface pair is outside piece 4 coverage",
            "The fillet could not be trimmed where it meets the faces around it. Try a different radius or select \
             different edges.",
            "construction-refusal",
        ),
    ] {
        app.state_mut().state.note(diagnostic, NoteKind::Error);
        app.run_steps(2);
        button(&mut app, "Status details");
        assert!(app.query_all_by_label(shown).next().is_some(), "{shown}");
        assert!(app.query_all_by_label(diagnostic).next().is_none());
        app.render().unwrap().save(proof_folder().join(format!("{frame}.png"))).unwrap();
        app.key_press(Key::Escape);
        app.run_steps(2);
    }
}

fn proof_folder() -> std::path::PathBuf {
    let folder = std::env::var_os("SOLIDDRAFT_TEST_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("soliddraft-oblique-{}", std::process::id())));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn ridealong_edit_suite_chamfer_material_and_accuracy_controls() {
    use soliddraft_app::state::{AppAction, RibbonTab};
    let _gpu = gpu();
    let mut app = harness(box_document());
    app.run_steps(4);
    click_world(&mut app, glam::Vec3::new(0.0, -20.0, 20.0));
    ribbon::run_command(&mut app, "chamfer");
    assert!(!soliddraft_app::commands::get("material").unwrap().is_enabled(&app.state().state));
    app.get_by_label("Two distances").click();
    app.run_steps(4);
    type_field(&mut app, "Distance value", "1");
    // Typed and not left: leaving the field would put its last distance back.
    let second = app.get_by_label("Distance 2 value").rect().center();
    ribbon::click_at(&mut app, second);
    app.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    app.event(egui::Event::Text("-1".into()));
    app.run_steps(4);
    ribbon::run_command(&mut app, "confirm");
    app.run_steps(30);
    assert!(app.state().state.editor.is_some(), "a refused second distance keeps the editor open");
    assert_eq!(app.state().state.doc.features.len(), 1);
    type_field(&mut app, "Distance 2 value", "3");
    assert!(app.state().state.note.as_ref().is_none_or(|note| note.kind != NoteKind::Error));
    app.render().unwrap().save(proof_folder().join("ridealong-chamfer-editor.png")).unwrap();
    ribbon::run_command(&mut app, "confirm");
    app.run_steps(30);
    let state = &app.state().state;
    assert!(state.editor.is_none());
    let FeatureKind::Chamfer(chamfer) = &state.doc.features.last().unwrap().kind else { panic!("chamfer") };
    assert_eq!(chamfer.other_distance, Some(3.0));
    assert!((volume(&state.doc) - (48000.0 - 90.0)).abs() < 1e-6);
    ribbon::run_command(&mut app, "material");
    assert_eq!(app.state().state.doc.selection, Some(Selection::Body));
    app.get_by_label("Part material");
    app.state_mut().state.ribbon_tab = RibbonTab::Inspect;
    app.run_steps(4);
    ribbon::run_command(&mut app, "material");
    app.get_by_label("Part material").click();
    app.run_steps(4);
    app.get_by_label("Steel, generic").click();
    app.run_steps(4);
    app.get_by_label("Density: 7900 kg/m³");
    button(&mut app, "Calculate mass");
    let start = std::time::Instant::now();
    while app.state().state.doc.kernel().cached_mass_properties(app.state().state.doc.display_body().unwrap()).is_none()
    {
        assert!(start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(10));
        app.run_steps(1);
    }
    app.run_steps(4);
    app.get_by_label(&format!("Mass: {:.6} kg", (48000.0 - 90.0) * 7900e-9));
    app.render().unwrap().save(proof_folder().join("ridealong-material.png")).unwrap();
    let face = app.state().state.doc.faces[0].id;
    app.state_mut().state.push(AppAction::Select(Some(Selection::Face(face))));
    app.run_steps(4);
    app.get_by_label("Carrier accuracy");
    app.get_by_label("Exact");
    app.render().unwrap().save(proof_folder().join("ridealong-accuracy.png")).unwrap();
    app.run_steps(4);
}

#[test]
fn ridealong_edit_suite_displays_fitted_face_deviation() {
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_app::state::{AppAction, AppState};
    use soliddraft_assistant::{Caller, tools::call_checked};
    use soliddraft_kernel_api::FaceAccuracy;
    let _gpu = gpu();
    let scenario: serde_json::Value =
        serde_json::from_str(include_str!("../../../ci/scenarios/ring-fillet.json")).unwrap();
    let mut state = AppState::new(Document::new("Fitted face", soliddraft_app::startup::kernel()));
    for step in scenario["steps"].as_array().unwrap().iter().take(5) {
        let out = call_checked(
            &mut AppTools { state: &mut state },
            step["tool"].as_str().unwrap(),
            step["arguments"].clone(),
            &Caller::Mcp { client: "ridealong".into() },
        );
        assert!(!out.is_error, "{}", out.content);
    }
    let (face, bound) = state
        .doc
        .faces
        .iter()
        .find_map(|face| match face.accuracy {
            FaceAccuracy::Fitted { max_deviation_mm } => Some((face.id, max_deviation_mm)),
            _ => None,
        })
        .expect("the ring fillet has a fit bound");
    let mut app = harness(state.doc);
    app.state_mut().state.push(AppAction::Select(Some(Selection::Face(face))));
    app.run_steps(4);
    button(&mut app, "Details");
    app.get_by_label(&format!("Fitted, deviation ≤ {bound:e} mm"));
    app.render().unwrap().save(proof_folder().join("ridealong-fitted-face.png")).unwrap();
}

#[test]
fn ridealong_material_uses_the_visible_configuration() {
    use soliddraft_app::state::AppAction;
    use soliddraft_document::ConfigScope;
    use soliddraft_model::Command as ModelCommand;
    let _gpu = gpu();
    let mut model = soliddraft_model::Document::from_bytes(
        &box_document().model().to_bytes().unwrap(),
        soliddraft_app::startup::kernel(),
    )
    .unwrap();
    let mut base = soliddraft_materials::Material::new("fixture-base", "Base material");
    base.density_kg_m3 = Some(1000.0);
    model
        .execute(ModelCommand::SetMaterial {
            material: Some(base.clone()),
            default_appearance: None,
            scope: ConfigScope::All,
        })
        .unwrap();
    model.execute(ModelCommand::AddConfiguration { name: "Variant".into() }).unwrap();
    model.execute(ModelCommand::ActivateConfiguration { name: "Variant".into() }).unwrap();
    let configuration = model.active_configuration().unwrap().clone();
    let mut variant = soliddraft_materials::Material::new("fixture-variant", "Variant material");
    variant.density_kg_m3 = Some(2000.0);
    model
        .execute(ModelCommand::SetMaterial {
            material: Some(variant),
            default_appearance: None,
            scope: ConfigScope::Only(vec![configuration.clone()]),
        })
        .unwrap();
    let mut app = harness(Document::from_model(model));
    app.state_mut().state.push(AppAction::ShowMaterial);
    app.run_steps(4);
    app.render().unwrap().save(proof_folder().join("ridealong-configuration-material.png")).unwrap();
    app.get_by_label("Density: 2000 kg/m³");
    button(&mut app, "Calculate mass");
    let start = std::time::Instant::now();
    while app.state().state.doc.kernel().cached_mass_properties(app.state().state.doc.display_body().unwrap()).is_none()
    {
        assert!(start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(10));
        app.run_steps(1);
    }
    app.run_steps(4);
    app.get_by_label("Mass: 0.096000 kg");
    app.get_by_label("Part material").click();
    app.run_steps(3);
    app.get_by_label("Steel, generic").click();
    app.run_steps(4);
    let doc = &app.state().state.doc;
    assert_eq!(doc.model().material(Some(&configuration)).unwrap().id.0, "steel-generic");
    assert_eq!(doc.model().material(None).unwrap().id, base.id);
    let expected = doc.model().part_appearance(Some(&configuration)).shading();
    assert_eq!(doc.meshes[&doc.display_body().unwrap()].appearances[0], expected);
    app.get_by_label("Mass: 0.379200 kg");
    for (name, density) in [("Default", 1000), ("Variant", 7900)] {
        app.state_mut()
            .state
            .doc
            .run_journal_command(serde_json::json!({
                "op":"execute", "command":ModelCommand::ActivateConfiguration { name:name.into() },
            }))
            .unwrap();
        app.run_steps(4);
        app.get_by_label(&format!("Density: {density} kg/m³"));
        let doc = &app.state().state.doc;
        let expected = doc.model().part_appearance(doc.model().active_configuration()).shading();
        assert_eq!(doc.meshes[&doc.display_body().unwrap()].appearances[0], expected);
    }
    app.get_by_label("Part material").click();
    app.run_steps(3);
    app.get_by_label("Use inherited material").click();
    app.run_steps(4);
    app.get_by_label("Density: 1000 kg/m³");
    assert!(app.state().state.doc.material_assignment().is_none());
}
