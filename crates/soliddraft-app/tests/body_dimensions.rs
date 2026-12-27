//! Selecting the solid body shows every dimension that builds it, driven through
//! egui_kittest against the real wgpu pipeline: the tree row and a double-click on the
//! part select the body, a double-click on a shown dimension edits it, and clearing the
//! selection hides them. Frames are written to `target/body-dimensions/` for review.
//!
//! Skips itself when no GPU adapter is available (plain CI runners).

#[path = "support/ui.rs"]
mod ui;

use egui::{Key, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::document::{Command, Document, ExtrudeParams, PlaneKind, Selection, SketchPlane};
use soliddraft_app::state::AppAction;
use soliddraft_app::viewport::dimensions::DimensionTarget;
use soliddraft_sketch::{P2, Sketch};

fn gpu_available() -> bool {
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    !pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all())).is_empty()
}

type App<'a> = Harness<'a, SolidDraftApp>;

fn harness(doc: Document) -> App<'static> {
    let mut doc = Some(doc);
    Harness::builder()
        .with_size(vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(move |cc| SolidDraftApp::new(cc, doc.take().unwrap(), Automation::default()))
}

fn save(harness: &mut App<'_>, name: &str) {
    let dir = ui::target_dir().join("body-dimensions");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.png"));
    harness.render().expect("render").save(&path).expect("save png");
    eprintln!("wrote {}", path.display());
}

/// Waits out egui's triple-click window first, so an earlier click does not turn the
/// pair into a triple-click.
fn double_click(harness: &mut App<'_>, pos: Pos2) {
    ui::render_steps::settle_display(harness);
    harness.hover_at(pos);
    harness.run_steps(40);
    for pressed in [true, false, true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        harness.step();
    }
    harness.run_steps(4);
}

fn shown(harness: &App<'_>) -> Vec<(DimensionTarget, String)> {
    harness.state().state.viewport.dimensions.iter().map(|d| (d.target, d.tip.clone())).collect()
}

/// Every line segment the frame painted, with its stroke colour.
fn painted_lines(harness: &App<'_>) -> Vec<([Pos2; 2], egui::Color32)> {
    fn walk(shape: &egui::Shape, found: &mut Vec<([Pos2; 2], egui::Color32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, found)),
            egui::Shape::LineSegment { points, stroke } => found.push((*points, stroke.color)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &harness.output().shapes {
        walk(&clipped.shape, &mut found);
    }
    found
}

/// The WCAG contrast ratio of two opaque colours.
fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let luminance = |c: egui::Color32| {
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn the_selected_body_shows_its_feature_dimensions() {
    if !gpu_available() {
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let _case = ui::case("body-feature-dimensions");
    let mut harness = harness(soliddraft_app::startup::demo_document());
    harness.state_mut().state.show_tree(false);
    harness.run_steps(5);
    harness.key_press(Key::Z);
    harness.run_steps(30);
    assert!(shown(&harness).is_empty(), "nothing is selected, so no dimension shows");

    if !harness.state().state.tree_shown() {
        harness.key_press(Key::F9);
        harness.run_steps(6);
    }
    harness.get_by_label("Solid body").click();
    harness.run_steps(6);
    assert_eq!(harness.state().state.doc.selection, Some(Selection::Body));
    save(&mut harness, "demo-body-selected");
    // The dimension lines show on the light scene. They were drawn in the interface's
    // light ink, so on a white backdrop only the value boxes could be seen.
    let lines = painted_lines(&harness);
    let state = &harness.state().state;
    let depths: Vec<[Pos2; 2]> = state
        .viewport
        .dimensions
        .iter()
        .filter_map(|d| d.witness)
        .map(|ends| ends.map(|p| state.viewport.camera.project(p, state.viewport.rect).expect("on screen")))
        .collect();
    assert_eq!(depths.len(), 3, "each extrude's depth has a dimension line");
    for [from, to] in depths {
        let color = lines
            .iter()
            .find(|(points, _)| points[0].distance(from) < 1.0 && points[1].distance(to) < 1.0)
            .map(|(_, color)| *color)
            .unwrap_or_else(|| panic!("no dimension line from {from:?} to {to:?}"));
        let ratio = contrast(color, egui::Color32::WHITE);
        assert!(ratio >= 3.0, "the dimension line {color:?} has contrast {ratio:.2} on the light scene");
    }
    let dims = shown(&harness);
    // Three extrudes: width, height and depth twice, then a circle's diameter and depth.
    assert_eq!(dims.len(), 8, "{dims:?}");
    let ids: Vec<_> = harness.state().state.doc.features.iter().map(|f| f.id).collect();
    for id in &ids {
        assert!(dims.iter().any(|(t, tip)| *t == DimensionTarget::Feature(*id) && tip.ends_with("Depth")));
    }

    // A double-click on the boss's depth opens its in-place value editor.
    let boss = ids[2];
    let depth = harness
        .state()
        .state
        .viewport
        .dimensions
        .iter()
        .find(|d| d.target == DimensionTarget::Feature(boss) && d.tip.ends_with("Depth"))
        .unwrap()
        .rect
        .center();
    double_click(&mut harness, depth);
    assert!(
        harness.state().state.dimension_edit.is_some(),
        "the double-click opens the boss's Depth value editor in the viewport"
    );
    harness.key_press(Key::Escape);
    harness.run_steps(4);
    assert!(harness.state().state.dimension_edit.is_none(), "Escape closes the in-place value editor");

    // Clearing the selection hides the dimensions.
    harness.state_mut().state.push(AppAction::Select(None));
    harness.run_steps(4);
    assert!(shown(&harness).is_empty());
    save(&mut harness, "demo-cleared");

    // A double-click on the part selects the feature that made the face and shows its
    // own dimensions only, as Instant3D does. The Solid body row keeps the whole set.
    let state = &harness.state().state;
    let plate_top = state.viewport.camera.project(glam::Vec3::new(40.0, -30.0, 10.0), state.viewport.rect).unwrap();
    double_click(&mut harness, plate_top);
    let Some(Selection::Feature(plate)) = harness.state().state.doc.selection else {
        panic!("the double-click selects a feature, not {:?}", harness.state().state.doc.selection)
    };
    let dims = shown(&harness);
    assert_eq!(dims.len(), 3, "the plate's width, height and depth: {dims:?}");
    assert!(dims.iter().all(|(t, _)| *t == DimensionTarget::Feature(plate)), "{dims:?}");
    save(&mut harness, "demo-feature-dimensions");
    harness.get_by_label("Solid body").click();
    harness.run_steps(6);
    assert_eq!(harness.state().state.doc.selection, Some(Selection::Body));
    assert_eq!(shown(&harness).len(), 8);

    // A double-click on a tree row does the same for its feature.
    let name = harness.state().state.doc.feature(boss).unwrap().name.clone();
    let row = harness.get_by_label(&name).rect().center();
    double_click(&mut harness, row);
    assert_eq!(harness.state().state.doc.selection, Some(Selection::Feature(boss)));
    let dims = shown(&harness);
    assert!(!dims.is_empty() && dims.iter().all(|(t, _)| *t == DimensionTarget::Feature(boss)), "{dims:?}");
    assert!(harness.state().state.rename.is_none(), "a double-click shows dimensions, it does not rename");
}

#[test]
fn a_sketch_dimension_of_the_body_is_typed_where_it_is() {
    if !gpu_available() {
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let _case = ui::case("body-sketch-dimensions");
    let mut doc = soliddraft_app::startup::new_document();
    let sketch_id = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
        .unwrap()
        .unwrap();
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(10.0, 5.0), 80.0, 50.0).unwrap();
    soliddraft_sketch::solve::solve(&mut sketch, None, false);
    doc.apply(Command::EditSketch { id: sketch_id, sketch }).unwrap();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { sketch: Some(sketch_id), depth: 15.0, ..Default::default() },
        via_assistant: false,
    })
    .unwrap();
    doc.selection = None;
    let mut harness = harness(doc);
    harness.run_steps(5);
    harness.key_press(Key::Z);
    harness.run_steps(30);
    harness.state_mut().state.push(AppAction::Select(Some(Selection::Body)));
    harness.run_steps(6);
    save(&mut harness, "sketch-body-selected");
    let dims = harness.state().state.viewport.dimensions.clone();
    let sketch_dims: Vec<_> = dims
        .iter()
        .filter(|d| matches!(d.target, DimensionTarget::Sketch { sketch, .. } if sketch == sketch_id))
        .collect();
    assert_eq!(sketch_dims.len(), 2, "the rectangle's width and height: {dims:?}");
    assert_eq!(dims.len(), 3, "and the extrude's depth: {dims:?}");

    let DimensionTarget::Sketch { constraint, .. } = sketch_dims[0].target else { unreachable!() };
    double_click(&mut harness, sketch_dims[0].rect.center());
    save(&mut harness, "sketch-dimension-editing");
    let state = &harness.state().state;
    assert!(state.sketch.is_none(), "the sketch is not opened");
    let edit = state.dimension_edit.as_ref().expect("the value is typed where it is");
    let feature = soliddraft_model::FeatureId(sketch_id as u32);
    let input = soliddraft_model::values::Input::Dimension { feature, constraint };
    assert_eq!(edit.values.iter().map(|typed| &typed.input).collect::<Vec<_>>(), [&input]);
}

/// A feature's own dimensions leave out a sketch that only happens to be shown: the
/// double-clicked plate keeps its three, with an unrelated sketch drawn beside it.
#[test]
fn a_shown_sketch_stays_out_of_another_features_dimensions() {
    if !gpu_available() {
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let _case = ui::case("body-feature-dimensions-shown-sketch");
    let mut doc = soliddraft_app::startup::demo_document();
    let sketch_id = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
        .unwrap()
        .unwrap();
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(-150.0, 0.0), 40.0, 30.0).unwrap();
    soliddraft_sketch::solve::solve(&mut sketch, None, false);
    doc.apply(Command::EditSketch { id: sketch_id, sketch }).unwrap();
    doc.selection = None;
    let mut harness = harness(doc);
    harness.state_mut().state.show_tree(false);
    harness.run_steps(5);
    soliddraft_app::tree_visibility::toggle(
        &mut harness.state_mut().state,
        soliddraft_app::document::ViewItem::Feature(sketch_id),
    );
    harness.key_press(Key::Z);
    harness.run_steps(30);
    assert!(
        soliddraft_app::tree_visibility::visible(&harness.state().state).sketches.contains(&sketch_id),
        "the free sketch is shown"
    );

    let state = &harness.state().state;
    let plate_top = state.viewport.camera.project(glam::Vec3::new(40.0, -30.0, 10.0), state.viewport.rect).unwrap();
    double_click(&mut harness, plate_top);
    let Some(Selection::Feature(plate)) = harness.state().state.doc.selection else {
        panic!("the double-click selects a feature, not {:?}", harness.state().state.doc.selection)
    };
    save(&mut harness, "plate-dimensions-beside-a-shown-sketch");
    let dims = shown(&harness);
    assert!(dims.iter().all(|(t, _)| *t == DimensionTarget::Feature(plate)), "only the plate's: {dims:?}");
    assert_eq!(dims.len(), 3, "{dims:?}");
}
