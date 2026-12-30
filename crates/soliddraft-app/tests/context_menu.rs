//! Right-click picking and commands through the real Edit Suite frame.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::{By, NodeT, Queryable};
use glam::Vec3;
use ribbon::{App, render_steps};
use soliddraft_app::{
    assembly::AssemblyAction,
    document::{Command, Document, FeatureId, FeatureKind, PlaneKind, Reference, Selection, SketchPlane, ViewItem},
    mates::MateAction,
    sketch::P2,
    sketcher::Frame,
    state::{AppAction, EditorParams, Tool},
    viewport::scenes::Scene,
};

fn set_frame(case: &ribbon::Case, frame: &str) {
    std::fs::write(case.path("config/settings.json"), format!(r#"{{"frame_layout":"{frame}"}}"#)).unwrap();
}

fn right_click(app: &mut App, pos: Pos2, model: bool) {
    if model {
        render_steps::await_pick(app, pos);
    } else {
        app.hover_at(pos);
        app.run_steps(3);
    }
    for pressed in [true, false] {
        app.event(egui::Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        app.step();
    }
    app.run_steps(3);
}

fn tree_row(app: &mut App, name: &str) -> Pos2 {
    let visible =
        app.query_all_by_label(name).any(|node| node.accesskit_node().role() == egui::accesskit::Role::Button);
    if !visible {
        ribbon::run_command(app, "toggle_tree");
        app.run_steps(12);
    }
    ribbon::control(app, name, ribbon::window(app)).rect.center()
}

fn menu_command(app: &mut App, id: &str) {
    let command = soliddraft_app::commands::get(id).unwrap();
    let state = &app.state().state;
    let label = command.label_in(state);
    choose(app, &label);
}

/// Clicks a row of the open menu, or of the submenu beside it.
fn choose(app: &mut App, label: &str) {
    // The popup follows same-named property buttons in the accessibility tree.
    let point =
        app.query_all_by_label(label).last().unwrap_or_else(|| panic!("missing menu command {label}")).rect().center();
    ribbon::click_at(app, point);
    app.run_steps(6);
}

/// Rests the pointer on a row until the menu beside it is open.
fn open_beside(app: &mut App, label: &str) {
    let point = app.get_by_label(MENU).get_by_label(label).rect().center();
    app.hover_at(point);
    app.run_steps(8);
}

const MENU: &str = "Right-click menu";

/// The open menu's rows, top to bottom.
fn rows(app: &App) -> Vec<String> {
    let rows = app.get_by_label(MENU).query_all(By::new().role(egui::accesskit::Role::Button));
    rows.filter_map(|node| node.accesskit_node().label()).collect()
}

/// A right-click opens one menu and leaves out commands that mean nothing here.
fn one_menu(app: &App) {
    assert!(app.query_all_by_label("Quick commands").next().is_none(), "no ring beside the menu");
    assert!(app.query_all_by_label("Isolate").next().is_none(), "one body has no others to hide");
}

fn dismiss(app: &mut App) {
    app.key_press(Key::Escape);
    app.run_steps(4);
    assert!(app.query_all_by_label(MENU).next().is_none());
}

/// The menu's Measure row opens Measure, whatever was right-clicked.
fn measure_from_menu(app: &mut App) {
    choose(app, "Measure");
    assert!(app.state().state.measure.open, "the row opens Measure");
}

fn close_measure(app: &mut App) {
    app.state_mut().state.measure.toggle();
    app.run_steps(4);
}

fn world(app: &App, point: Vec3) -> Pos2 {
    let st = &app.state().state;
    st.viewport.camera.project(point, st.viewport.rect).unwrap()
}

#[test]
fn secondary_pick_targets_the_face_edge_feature_body_and_empty_space() {
    let case = ribbon::case("context-model");
    set_frame(&case, "edit_suite");
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        assert!(app.state().state.tree_shown(), "the feature tree starts open");
        let feature = app.state().state.doc.features[0].id;
        let name = app.state().state.doc.features[0].name.clone();
        let face = world(app, Vec3::new(0.0, 0.0, 20.0));
        right_click(app, face, true);
        assert!(matches!(app.state().state.doc.selection, Some(Selection::Face(_))));
        one_menu(app);
        assert_eq!(
            rows(app),
            [
                "Start sketch",
                "Use in a sketch",
                "Normal to",
                "Offset plane…",
                "Measure",
                "Appearance",
                "Edit feature",
                "Suppress",
                "More feature actions",
                "Hide body",
                "More body actions",
            ]
        );
        case.frame(app, "face");
        open_beside(app, "More body actions");
        app.get_by_label("Export STEP…");
        case.frame(app, "face-body");
        menu_command(app, "suppress");
        app.run_steps(6);
        assert!(app.state().state.doc.feature(feature).unwrap().suppressed);

        let row = tree_row(app, &name);
        right_click(app, row, false);
        assert_eq!(app.state().state.doc.selection, Some(Selection::Feature(feature)));
        one_menu(app);
        assert_eq!(rows(app)[0], "Edit feature");
        assert_eq!(rows(app).last().unwrap(), "Delete feature");
        case.frame(app, "row");
        menu_command(app, "suppress");
        app.run_steps(6);
        assert!(!app.state().state.doc.feature(feature).unwrap().suppressed);

        let edge = world(app, Vec3::new(30.0, 0.0, 20.0));
        right_click(app, edge, true);
        assert!(matches!(app.state().state.doc.selection, Some(Selection::Edge(_))));
        assert_eq!(rows(app)[..2], ["Fillet", "Chamfer"]);
        case.frame(app, "edge");
        measure_from_menu(app);
        let length = app.state().state.measure.answer().expect("the edge clicked is measured").text(false);
        assert!(length.starts_with("Length: "), "{length}");
        close_measure(app);

        let row = tree_row(app, "Solid body");
        right_click(app, row, false);
        assert_eq!(app.state().state.doc.selection, Some(Selection::Body));
        assert_eq!(rows(app)[0], "Hide body");
        choose(app, "Body material");
        app.run_steps(6);
        assert_eq!(app.state().state.doc.selection, Some(Selection::Body));
        app.key_press(Key::Escape);
        app.run_steps(6);

        let empty = app.state().state.viewport.rect.left_bottom() + egui::vec2(45.0, -50.0);
        right_click(app, empty, true);
        assert_eq!(app.state().state.doc.selection, None, "empty space clears the old target");
        assert_eq!(
            rows(app),
            [
                "Start sketch",
                "Zoom to fit",
                "View",
                "Display style",
                "Scene",
                "Origin planes",
                "Origin axes",
                "Show all dimensions",
                "Mouse buttons…",
            ]
        );
        case.frame(app, "empty");
        open_beside(app, "Scene");
        case.frame(app, "empty-scene");
        menu_command(app, "scene_graphite");
        app.run_steps(5);
        assert_eq!(app.state().state.viewport.scene, Some(Scene::Graphite));
        assert!(app.query_all_by_label(MENU).next().is_none(), "a command closes the menu");
        right_click(app, empty, true);
        dismiss(app);
    });
}

/// A plane's menu is the same wherever it is right-clicked, and its first row opens a sketch
/// on that plane at once.
#[test]
fn a_plane_offers_a_sketch_first_in_the_viewport_and_the_tree() {
    let case = ribbon::case("context-plane");
    let mut doc = ribbon::plate();
    doc.apply(Command::AddFeature(FeatureKind::ReferencePlane(soliddraft_model::SketchPlane::Datum {
        datum: soliddraft_model::DatumPlane::Front,
        offset: 45.0,
    })))
    .unwrap();
    let id = doc.features.last().unwrap().id;
    doc.selection = None;
    let mut app = ribbon::app(doc);
    // A part with a body hides its origin planes until they are asked for.
    app.state_mut().state.viewport.references.keep_origin_planes = true;
    case.run(&mut app, |app| {
        let origin = ["Start sketch", "Normal to", "Offset plane…", "Hide plane"];
        let right = Selection::Reference(Reference::Plane(PlaneKind::Right));
        let at = world(app, Vec3::new(0.0, -44.0, 40.0));
        right_click(app, at, true);
        assert_eq!(app.state().state.doc.selection, Some(right));
        assert_eq!(rows(app), origin);
        case.frame(app, "viewport");
        choose(app, "Normal to");
        let heading = app.state().state.viewport.camera.heading();
        assert!(heading.dot(Vec3::X).abs() > 0.99, "the view faces the Right plane: {heading}");
        ribbon::run_command(app, "view_isometric");
        app.run_steps(30);

        let origin_group = tree_row(app, "Origin, planes and axes");
        ribbon::click_at(app, origin_group);
        app.run_steps(4);
        let row = tree_row(app, "Right plane");
        right_click(app, row, false);
        assert_eq!(rows(app), origin, "the tree offers the same menu");
        case.frame(app, "tree");
        choose(app, "Hide plane");
        let shown =
            |app: &App| soliddraft_app::tree_visibility::shown(&app.state().state, ViewItem::Plane(PlaneKind::Right));
        assert!(!shown(app));
        right_click(app, row, false);
        choose(app, "Show plane");
        assert!(shown(app));

        right_click(app, row, false);
        choose(app, "Offset plane…");
        let editor = app.state().state.editor.as_ref().expect("the plane form opens");
        assert!(matches!(
            editor.params,
            EditorParams::ReferencePlane(soliddraft_model::SketchPlane::Datum {
                datum: soliddraft_model::DatumPlane::Right,
                ..
            })
        ));
        app.key_press(Key::Escape);
        app.run_steps(6);

        let name = app.state().state.doc.feature(id).unwrap().name.clone();
        let row = tree_row(app, &name);
        right_click(app, row, false);
        assert_eq!(
            rows(app),
            [
                "Start sketch",
                "Normal to",
                "Offset plane…",
                "Hide plane",
                "Edit plane",
                "Rename",
                "Suppress",
                "Roll back to here",
                "Delete plane",
            ]
        );
        case.frame(app, "feature");
        // The keyboard starts on the first row.
        app.key_press(Key::Enter);
        app.run_steps(20);
        let sketch = app.state().state.sketch.as_ref().expect("the sketch opens at once").feature;
        let FeatureKind::Sketch(sketch) = &app.state().state.doc.feature(sketch).unwrap().kind else { panic!() };
        assert_eq!(sketch.plane, SketchPlane::Feature { feature: id, offset: 0.0 });
    });
}

fn sketch_point(app: &App, point: P2) -> Pos2 {
    let st = &app.state().state;
    let session = st.sketch.as_ref().unwrap();
    Frame { plane: session.plane, camera: &st.viewport.camera, rect: st.viewport.rect }.screen(point).unwrap()
}

#[test]
fn sketch_right_click_ends_the_chain_before_offering_entity_or_empty_menus() {
    let case = ribbon::case("context-sketch");
    set_frame(&case, "edit_suite");
    let mut doc = ribbon::blank();
    let id = doc
        .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
        .unwrap()
        .unwrap();
    let mut app = ribbon::app(doc);
    app.state_mut().state.push(AppAction::EditSketch(id));
    app.run_steps(20);
    ribbon::run_command(&mut app, "sketch_line");
    case.run(&mut app, |app| {
        for point in [P2::new(-20.0, -10.0), P2::new(20.0, -10.0)] {
            let at = sketch_point(app, point);
            ribbon::click_at(app, at);
        }
        let revision = app.state().state.doc.revision();
        let empty = sketch_point(app, P2::new(-25.0, 25.0));
        right_click(app, empty, false);
        let s = app.state().state.sketch.as_ref().unwrap();
        assert_eq!(s.tool, Tool::Line);
        assert!(s.pending.is_empty() && s.chain_from.is_none());
        assert_eq!(s.sketch.drawn().count(), 1);
        assert_eq!(app.state().state.doc.revision(), revision);
        assert!(app.query_all_by_label(MENU).next().is_none());
        right_click(app, empty, false);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Select);
        assert!(app.query_all_by_label(MENU).next().is_none());

        let line = sketch_point(app, P2::new(0.0, -10.0));
        right_click(app, line, false);
        assert_eq!(
            rows(app),
            [
                "Smart Dimension",
                "Make horizontal",
                "Make vertical",
                "Fix",
                "Construction",
                "Normal to",
                "Zoom to fit",
                "Sketch dimensions",
                "Close sketch",
                "Delete",
            ]
        );
        assert_eq!(app.state().state.sketch.as_ref().unwrap().selection.len(), 1);
        case.frame(app, "line");
        menu_command(app, "delete");
        app.run_steps(5);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().sketch.drawn().count(), 0);

        right_click(app, empty, false);
        assert_eq!(rows(app)[..2], ["Close sketch", "Line"]);
        case.frame(app, "empty-sketch");
        dismiss(app);
        assert!(app.state().state.sketch.is_some(), "Escape closes the menu without closing the sketch");
    });
}

#[test]
fn secondary_pick_waits_for_the_camera_and_viewport_that_were_clicked() {
    for change in ["camera", "resize"] {
        let case = ribbon::case(&format!("context-stale-{change}"));
        set_frame(&case, "edit_suite");
        let mut doc = ribbon::plate();
        doc.selection = None;
        let mut app = ribbon::app(doc);
        case.run(&mut app, |app| {
            let at = world(app, Vec3::new(0.0, 0.0, 20.0));
            render_steps::await_pick(app, at);
            let state = &app.state().state;
            let old_sample = state.viewport.pick_sample();
            let old_target = soliddraft_app::viewport::pick::selection(&state.doc, state.viewport.hover.unwrap());
            assert!(matches!(old_target, Some(Selection::Face(_))));

            if change == "camera" {
                ribbon::run_command(app, "view_front");
            } else {
                app.set_size(ribbon::WINDOW + egui::vec2(180.0, 0.0));
                app.run_steps(3);
            }
            let state = &app.state().state;
            assert_eq!(state.viewport.pick_sample().revision, old_sample.revision, "the model did not change");
            assert_ne!(state.viewport.pick_view(state.viewport.rect, app.ctx.pixels_per_point()), old_sample.seen);
            right_click(app, at, false);
            assert_eq!(app.state().state.doc.selection, None, "a stale {change} sample must not select the old entity");
            assert!(!egui::Popup::is_any_open(&app.ctx), "an unknown target must not open an empty-space menu");

            render_steps::await_pick(app, at);
            assert!(egui::Popup::is_any_open(&app.ctx), "the pending click opens after its current sample arrives");
            if change == "camera" {
                assert_ne!(app.state().state.doc.selection, old_target, "the old face is no longer under the pointer");
            }
            case.frame(app, "resolved");
            dismiss(app);
        });
    }
}

/// A plane feature `offset` in front of the Front plane.
fn front_plane(doc: &mut Document, offset: f64) -> FeatureId {
    let datum = soliddraft_model::DatumPlane::Front;
    let plane = soliddraft_model::SketchPlane::Datum { datum, offset };
    doc.apply(Command::AddFeature(FeatureKind::ReferencePlane(plane))).unwrap().unwrap()
}

/// A plane's outline as the view draws it: around `centre`, `half` each way along `u` and `v`.
fn outline(app: &App, centre: Vec3, u: Vec3, v: Vec3, half: f32) -> [Pos2; 4] {
    let (u, v) = (u * half, v * half);
    [centre - u - v, centre + u - v, centre + u + v, centre - u + v].map(|corner| world(app, corner))
}

fn distance_to_outline(corners: &[Pos2; 4], at: Pos2) -> f32 {
    let side = |i: usize| {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let along = b - a;
        let t = ((at - a).dot(along) / along.length_sq()).clamp(0.0, 1.0);
        at.distance(a + along * t)
    };
    (0..4).map(side).fold(f32::MAX, f32::min)
}

fn inside(corners: &[Pos2; 4], at: Pos2) -> bool {
    let turns = || (0..4).map(|i| (corners[(i + 1) % 4] - corners[i]).rot90().dot(at - corners[i]));
    turns().all(|turn| turn > 0.0) || turns().all(|turn| turn < 0.0)
}

/// A point on a side of `on`, inside `within` and clear of its outline and of the part.
fn crossing(app: &App, on: &[Pos2; 4], within: &[Pos2; 4]) -> Option<Pos2> {
    let part: Vec<Pos2> = (0..8)
        .map(|i| {
            let side = |bit: usize, a: f32, b: f32| if i & bit == 0 { a } else { b };
            world(app, Vec3::new(side(1, -30.0, 30.0), side(2, -20.0, 20.0), side(4, 0.0, 20.0)))
        })
        .collect();
    let mut part_box = egui::Rect::NOTHING;
    part.into_iter().for_each(|corner| part_box.extend_with(corner));
    let view = app.state().state.viewport.rect.shrink(60.0);
    let points: Vec<Pos2> = (0..4)
        .flat_map(|i| (1..200).map(move |step| (i, step as f32 / 200.0)))
        .map(|(i, t)| on[i] + (on[(i + 1) % 4] - on[i]) * t)
        .filter(|&at| {
            view.contains(at)
                && !part_box.expand(12.0).contains(at)
                && inside(within, at)
                && distance_to_outline(within, at) > 12.0
        })
        .collect();
    points.get(points.len() / 2).copied()
}

/// The selected plane takes a right-click anywhere on it, but not one on another plane's
/// outline.
#[test]
fn a_plane_outline_beats_the_selected_planes_inside() {
    let case = ribbon::case("context-plane-overlap");
    let mut doc = ribbon::plate();
    let [near, far] = [30.0, 45.0].map(|offset| front_plane(&mut doc, offset));
    doc.selection = None;
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        let guide = |app: &App, id| {
            let doc = &app.state().state.doc;
            let plane: soliddraft_kernel_api::Plane = doc.feature(id).unwrap().plane.unwrap();
            let v = |p: soliddraft_kernel_api::Vec3| Vec3::new(p.x as f32, p.y as f32, p.z as f32);
            let (origin, x, y) = (v(plane.origin), v(plane.x_dir), v(plane.normal).cross(v(plane.x_dir)));
            let (lo, hi) = doc.bounds().unwrap();
            let relative = (lo + hi) * 0.5 - origin;
            let centre = origin + x * relative.dot(x) + y * relative.dot(y);
            outline(app, centre, x, y, (hi - lo).length() * 0.625)
        };
        let [selected, other] = [near, far].map(|id| guide(app, id));
        let at = crossing(app, &other, &selected).expect("the outlines cross");
        app.state_mut().state.doc.selection = Some(Selection::Feature(near));
        app.run_steps(4);
        right_click(app, at, true);
        assert_eq!(app.state().state.doc.selection, Some(Selection::Feature(far)), "the outline under the pointer");
    });
}

/// A suppressed or rolled-back plane has nothing to sketch on, face or show.
#[test]
fn a_plane_that_is_not_built_offers_only_what_works_on_it() {
    for rolled_back in [false, true] {
        let case = ribbon::case(&format!("context-plane-unbuilt-{rolled_back}"));
        let mut doc = ribbon::plate();
        let id = front_plane(&mut doc, 45.0);
        let off = if rolled_back { Command::Rollback(Some(1)) } else { Command::Suppress { id, suppressed: true } };
        doc.apply(off).unwrap();
        doc.selection = None;
        let name = doc.feature(id).unwrap().name.clone();
        if rolled_back {
            let plane = SketchPlane::Feature { feature: id, offset: 0.0 };
            let why = doc.apply(Command::AddSketch { plane }).unwrap_err();
            assert_eq!(why, format!("The new feature must come after {name}, which it reads"));
        }
        let mut app = ribbon::app(doc);
        case.run(&mut app, |app| {
            let row = tree_row(app, &name);
            right_click(app, row, false);
            let toggle = if rolled_back { "Suppress" } else { "Unsuppress" };
            assert_eq!(rows(app), ["Edit plane", "Rename", toggle, "Roll back to here", "Delete plane"]);
            case.frame(app, "menu");
            dismiss(app);

            // The ribbon's Sketch asks for another plane.
            let features = app.state().state.doc.features.len();
            ribbon::run_command(app, "sketch");
            app.run_steps(8);
            assert_eq!(app.state().state.doc.features.len(), features, "no broken sketch is added");
            let editor = app.state().state.editor.as_ref().expect("the plane picker opens");
            assert!(matches!(editor.params, EditorParams::PickPlane));
        });
    }
}

#[test]
fn the_colour_panel_stays_while_its_picker_is_dragged() {
    let case = ribbon::case("context-appearance");
    let part = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &part).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::New));
        app.run_steps(4);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Insert(Some(vec![part]))));
        ribbon::until(app, "the component to load", |app| {
            let session = app.state().state.assembly.session.as_ref();
            session.is_some_and(|s| !s.doc.is_loading() && !s.components().is_empty())
        });
        app.run_steps(12);
        let session = app.state().state.assembly.session.as_ref().unwrap();
        let name = session.doc.tree_label(session.components()[0]);
        let row = tree_row(app, &name);
        right_click(app, row, false);
        open_beside(app, "Colour");
        let apply = app.get_by_label("Apply colour").rect().center();
        let parent = app.get_by_label(MENU).get_by_label("Hide").rect().center();
        case.frame(app, "picker");

        let press = |app: &mut App, pos: Pos2, pressed: bool| {
            let button = PointerButton::Primary;
            app.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
            app.run_steps(2);
        };
        let start = pos2(apply.x, apply.y - 60.0);
        app.hover_at(start);
        app.run_steps(3);
        press(app, start, true);
        for step in 1..=10 {
            app.hover_at(start + (parent - start) * (step as f32 / 10.0));
            app.run_steps(2);
            assert!(app.query_by_label("Apply colour").is_some(), "the panel closed at drag step {step}");
        }
        press(app, parent, false);
        app.run_steps(4);
        assert!(app.query_by_label("Apply colour").is_some(), "letting go keeps the picked colour within reach");
        app.hover_at(apply);
        app.run_steps(4);
        choose(app, "Apply colour");
        let session = app.state().state.assembly.session.as_ref().unwrap();
        assert_eq!(session.doc.assembly().appearances.len(), 1, "the colour is applied");

        // Without a drag, resting on another row still shuts the panel.
        right_click(app, row, false);
        open_beside(app, "Colour");
        app.hover_at(app.get_by_label(MENU).get_by_label("Hide").rect().center() + vec2(-4.0, 0.0));
        app.run_steps(8);
        assert!(app.query_by_label("Apply colour").is_none());
    });
}

/// The label of the button the keyboard is on.
fn focused(app: &App) -> String {
    let mut buttons = app.query_all(By::new().role(egui::accesskit::Role::Button));
    buttons
        .find(|node| node.accesskit_node().is_focused())
        .and_then(|node| node.accesskit_node().label())
        .unwrap_or_default()
}

#[test]
fn the_arrow_keys_go_into_a_submenu_and_back() {
    let case = ribbon::case("context-arrows");
    let mut doc = ribbon::plate();
    doc.selection = None;
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        let face = world(app, Vec3::new(0.0, 0.0, 20.0));
        right_click(app, face, true);
        let press = |app: &mut App, key: Key| {
            app.key_press(key);
            app.run_steps(4);
            focused(app)
        };
        assert_eq!(press(app, Key::ArrowUp), "More body actions", "up from the first row wraps to the last");
        assert_eq!(press(app, Key::ArrowDown), "Start sketch");
        assert_eq!(press(app, Key::ArrowLeft), "Start sketch", "the keyboard stays in the menu");
        for _ in 0..8 {
            press(app, Key::ArrowDown);
        }
        assert_eq!(focused(app), "More feature actions");
        assert_eq!(press(app, Key::ArrowRight), "Roll back to here");
        assert_eq!(press(app, Key::ArrowDown), "Rename");
        assert_eq!(press(app, Key::ArrowDown), "Delete feature");
        case.frame(app, "submenu");
        assert_eq!(press(app, Key::ArrowDown), "Roll back to here", "the submenu keeps the keyboard");
        assert_eq!(press(app, Key::ArrowLeft), "More feature actions");
        assert!(app.query_all_by_label("Delete feature").next().is_none(), "the submenu closed");

        // Enter opens a submenu and goes into it too.
        assert_eq!(press(app, Key::Enter), "Roll back to here");
        press(app, Key::ArrowDown);
        press(app, Key::Enter);
        assert!(app.state().state.rename.is_some(), "Rename was chosen with the keyboard");
    });
}

/// An assembly of `part` twice, the second 75 mm along x and free to move, in front.
fn pair(app: &mut App, part: std::path::PathBuf) {
    // The view's meshes go to the renderer with the frame that takes them.
    render_steps::set_eager(app, true);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::New));
    app.run_steps(4);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Insert(Some(vec![part.clone(), part]))));
    ribbon::until(app, "the parts to load", |app| {
        let session = app.state().state.assembly.session.as_ref();
        session.is_some_and(|s| !s.doc.is_loading() && s.components().len() == 2)
    });
    let second = component(app, 1).0;
    let aside = soliddraft_assembly::Placement::translation(glam::DVec3::new(75.0, 0.0, 0.0));
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Place(second, aside)));
    app.run_steps(4);
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    app.run_steps(40);
}

fn session(app: &App) -> &soliddraft_app::assembly::AssemblySession {
    app.state().state.assembly.session.as_ref().unwrap()
}

fn component(app: &App, at: usize) -> (soliddraft_assembly::OccurrencePath, String) {
    let s = session(app);
    let row = s.components()[at];
    (s.doc.table().path(row), s.doc.tree_label(row))
}

/// A right-click in the assembly's view, once the id buffer has answered under the pointer.
fn right_click_part(app: &mut App, world: Vec3) {
    let view = &session(app).viewport;
    let at = view.camera.project(world, view.rect).unwrap();
    app.hover_at(at);
    app.run_steps(12);
    right_click(app, at, false);
    app.run_steps(6);
}

/// The view and the tree offer the same for a part; a flat face adds the sketch, which opens
/// on that face with the part edited in place.
#[test]
fn a_part_in_an_assembly_has_one_menu_and_sketches_on_the_face_clicked() {
    let case = ribbon::case("context-assembly");
    let part = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &part).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        pair(app, part);
        let (second, name) = component(app, 1);
        let of_part = [
            "Edit part",
            "Open part",
            "Mate",
            "Move",
            "Fix",
            "Measure",
            "Hide",
            "Isolate",
            "Suppress",
            "Colour",
            "Replace…",
            "More part actions",
            "Delete",
        ];
        let row = tree_row(app, &name);
        right_click(app, row, false);
        assert_eq!(rows(app), of_part);
        case.frame(app, "tree");
        measure_from_menu(app);
        close_measure(app);

        let top = Vec3::new(75.0, 5.0, 20.0);
        right_click_part(app, top);
        assert_eq!(session(app).selected.as_ref(), Some(&second), "the part under the pointer is selected");
        assert_eq!(rows(app)[0], "Start sketch");
        assert_eq!(rows(app)[1..], of_part);
        case.frame(app, "face");

        choose(app, "Suppress");
        assert_eq!(session(app).doc.suppressed(), std::slice::from_ref(&second));
        let row = tree_row(app, &name);
        right_click(app, row, false);
        assert!(!rows(app).iter().any(|row| row == "Hide"), "there is nothing of it to hide");
        case.frame(app, "suppressed");
        choose(app, "Unsuppress");
        assert!(session(app).doc.suppressed().is_empty());
        app.run_steps(12);

        right_click_part(app, top);
        choose(app, "Isolate");
        assert_eq!(session(app).doc.hidden(), [component(app, 0).0]);
        case.frame(app, "isolated");
        let corner = session(app).viewport.rect.left_bottom() + vec2(60.0, -60.0);
        app.hover_at(corner);
        app.run_steps(12);
        right_click(app, corner, false);
        app.run_steps(6);
        assert_eq!(session(app).selected, None, "empty space lets go of the part");
        assert_eq!(
            rows(app),
            [
                "Insert part…",
                "Zoom to fit",
                "View",
                "Display style",
                "Scene",
                "Measure",
                "Show all parts",
                "Mouse buttons…"
            ]
        );
        case.frame(app, "empty");
        choose(app, "Show all parts");
        assert!(session(app).doc.hidden().is_empty());

        // The first part went in fixed: it says why it does not move.
        let row = tree_row(app, &component(app, 0).1);
        right_click(app, row, false);
        let held = app.get_by_label(MENU).get_by_label("Move").accesskit_node().is_disabled();
        assert!(held, "a fixed part does not move");
        assert_eq!(rows(app)[4], "Float");
        dismiss(app);
        right_click_part(app, top);
        choose(app, "Move");
        app.run_steps(8);
        assert!(app.get_by_label("Placement X").is_focused(), "the first field takes the keyboard");
        case.frame(app, "move");
        app.key_press(Key::Escape);
        app.run_steps(4);
        ribbon::close_options(app);

        // Mate starts with the face clicked, once.
        right_click_part(app, top);
        choose(app, "Mate");
        app.run_steps(4);
        assert!(app.state().state.assembly.mate.a.is_some(), "the face clicked is the first pick");
        for _ in 0..2 {
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Mate(MateAction::Toggle)));
            app.run_steps(4);
        }
        let mate = &app.state().state.assembly.mate;
        assert!(mate.open && mate.a.is_none(), "closing Mate lets go of the face");
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Mate(MateAction::Toggle)));
        app.run_steps(4);

        right_click_part(app, top);
        choose(app, "Start sketch");
        ribbon::until(app, "the sketch on the face", |app| app.state().state.sketch.is_some());
        let state = &app.state().state;
        assert_eq!(state.assembly.in_context.as_ref().map(|c| c.path.clone()), Some(second));
        let sketch = state.sketch.as_ref().unwrap();
        assert_eq!((sketch.plane.origin.z, sketch.plane.normal.z), (20.0, 1.0), "on the face clicked");
        app.run_steps(30);
        case.frame(app, "sketch");

        // That sketch is still open: a second one is refused now, not started when it closes.
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
        app.run_steps(20);
        right_click_part(app, top);
        choose(app, "Start sketch");
        ribbon::until(app, "the part to be edited", |app| app.state().state.assembly.in_context.is_some());
        app.run_steps(30);
        assert!(app.state().state.assembly.sketch_on.is_none(), "no sketch waits");
    });
}

/// An assembly with a pattern of its own, and in it, 150 mm along x, a sub-assembly whose
/// file has a pattern too: a block and its copy 75 mm along x.
fn patterns_at_two_levels(app: &mut App, case: &ribbon::Case) {
    render_steps::set_eager(app, true);
    let block = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &block).unwrap();
    let inner = case.path("inner.dwasm");
    let insert = |app: &mut App, file: std::path::PathBuf, placed: usize| {
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Insert(Some(vec![file]))));
        ribbon::until(app, "the file to load", |app| {
            let session = app.state().state.assembly.session.as_ref();
            session.is_some_and(|s| !s.doc.is_loading() && s.components().len() == placed)
        });
    };
    for (file, direction) in [(&inner, [1.0, 0.0, 0.0]), (&case.path("outer.dwasm"), [0.0, 1.0, 0.0])] {
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::New));
        app.run_steps(4);
        insert(app, block.clone(), 1);
        let seed = component(app, 0).0.steps()[0].component;
        let rule = soliddraft_assembly::PatternRule::Linear { direction, spacing: 75.0, count: 2, second: None };
        let doc = &mut app.state_mut().state.assembly.session.as_mut().unwrap().doc;
        doc.put_pattern(None, vec![seed], rule, Vec::new()).unwrap();
        doc.finish_loading();
        if file != &inner {
            insert(app, inner.clone(), 3);
            let sub = sub_assembly(app);
            let aside = soliddraft_assembly::Placement::translation(glam::DVec3::new(150.0, 0.0, 0.0));
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Place(sub, aside)));
            app.run_steps(4);
        }
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Save(Some(file.clone()))));
        app.run_steps(4);
    }
    app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    app.run_steps(40);
}

/// The one component that is a sub-assembly.
fn sub_assembly(app: &App) -> soliddraft_assembly::OccurrencePath {
    let table = session(app).doc.table();
    let row = session(app).components().into_iter().find(|r| table.flags(*r).has(soliddraft_assembly::Flags::ASSEMBLY));
    table.path(row.expect("a sub-assembly"))
}

fn left_click_part(app: &mut App, world: Vec3) {
    let view = &session(app).viewport;
    let at = view.camera.project(world, view.rect).unwrap();
    app.hover_at(at);
    app.run_steps(12);
    ribbon::click_at(app, at);
    app.run_steps(8);
}

/// Left and right clicks agree on what is chosen, and every row acts on all of it or is left
/// out.
#[test]
fn the_assembly_menu_acts_on_what_is_chosen() {
    let case = ribbon::case("context-chosen");
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        patterns_at_two_levels(app, &case);
        let sub = sub_assembly(app);
        let label = |app: &App, path: &soliddraft_assembly::OccurrencePath| {
            let doc = &session(app).doc;
            doc.tree_label(doc.table().find(path).unwrap())
        };
        let sub_name = label(app, &sub);
        let has = |app: &App, row: &str| rows(app).iter().any(|r| r == row);

        // The copy inside the sub-assembly is of that file's pattern, not of this assembly's.
        let nested = Vec3::new(225.0, 5.0, 20.0);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Select(None)));
        app.run_steps(4);
        right_click_part(app, nested);
        let copy = session(app).selected.clone().unwrap();
        assert!(copy.steps().len() == 2 && copy.steps()[1].member.is_some(), "{copy}");
        assert!(!has(app, "Edit pattern"), "{:?}", rows(app));
        assert!(has(app, &format!("Select {sub_name}")), "{:?}", rows(app));
        dismiss(app);
        right_click_part(app, Vec3::new(5.0, 80.0, 20.0));
        assert!(has(app, "Edit pattern"), "the assembly's own copy has its pattern: {:?}", rows(app));
        dismiss(app);

        // A click selects the sub-assembly, and a right-click on it keeps it.
        left_click_part(app, nested);
        assert_eq!(session(app).selected.as_ref(), Some(&sub));
        right_click_part(app, nested);
        assert_eq!(session(app).selected.as_ref(), Some(&sub), "a right-click lets go of the sub-assembly");
        // The menu is not the tree: it says which of the two parts of that name it is.
        let part = session(app).doc.listed_names([&copy]).remove(0);
        assert_ne!(part, label(app, &copy));
        assert_eq!(rows(app)[..3], ["Start sketch".to_owned(), format!("Edit {part}"), format!("Open {part}")]);
        assert!(["Make flexible", "Fix", "Replace…", "Delete"].iter().all(|row| has(app, row)), "{:?}", rows(app));
        case.frame(app, "sub-assembly");
        choose(app, "Hide");
        assert_eq!(session(app).doc.hidden(), std::slice::from_ref(&sub), "all of it is hidden");
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ShowAll));
        app.run_steps(4);

        // Two chosen: only what takes both, and it takes both.
        let first = component(app, 0).0;
        for path in [None, Some(first.clone())] {
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Select(path)));
        }
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Choose(sub.clone())));
        app.run_steps(4);
        right_click_part(app, nested);
        let both = ["Mate", "Fix", "Measure", "Hide", "Isolate", "Suppress", "Colour", "More part actions", "Delete"];
        assert_eq!(rows(app), both);
        case.frame(app, "two-chosen");
        open_beside(app, "Colour");
        choose(app, "Apply colour");
        let painted: Vec<_> = session(app).doc.assembly().appearances.iter().map(|a| a.path.clone()).collect();
        assert_eq!(painted, [first, sub.clone()]);

        // Fixed, it holds its parts: the row that cannot run names what to float.
        let doc = &mut app.state_mut().state.assembly.session.as_mut().unwrap().doc;
        doc.set_fixed(&[sub.steps()[0].component], true).unwrap();
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Select(Some(copy))));
        app.run_steps(4);
        let why = soliddraft_app::commands::get("assembly_move").unwrap().hint_now(&app.state().state);
        assert!(why.as_ref().is_some_and(|why| why.contains(&sub_name)), "{why:?}");

        // Suppressed, there is nothing of it to show alone or hide.
        let doc = &mut app.state_mut().state.assembly.session.as_mut().unwrap().doc;
        doc.set_suppressed(std::slice::from_ref(&sub), true).unwrap();
        app.run_steps(12);
        let row = tree_row(app, &sub_name);
        right_click(app, row, false);
        assert!(!has(app, "Isolate") && !has(app, "Hide") && has(app, "Delete"), "{:?}", rows(app));
        assert!(has(app, "Unsuppress"), "{:?}", rows(app));
        dismiss(app);
    });
}

/// A right-click on the sheet opens the menu of the view or the paper under it.
#[test]
fn the_sheet_has_the_menus_of_its_tree() {
    use soliddraft_app::drawing::{DrawingAction, DrawingSel, DrawingTool};
    let case = ribbon::case("context-sheet");
    let part = case.path("block.dwprt");
    let mut doc = ribbon::plate();
    soliddraft_app::file::save(&mut doc, &part).unwrap();
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        for action in [DrawingAction::MakeDrawing, DrawingAction::CreateDrawing] {
            app.state_mut().state.push(AppAction::Drawing(action));
            app.run_steps(20);
        }
        let (view, paper) = {
            let s = app.state().state.drawing.session.as_ref().unwrap();
            let to_screen = |u, v| s.camera.to_screen(s.canvas_rect, soliddraft_kernel_api::Point2::new(u, v));
            let v = &s.sheet().views[0];
            // Between the view's lines, not on one.
            (to_screen(v.position.u + 3.0, v.position.v + 3.0), to_screen(8.0, 8.0))
        };
        right_click(app, view, false);
        let selection = app.state().state.drawing.session.as_ref().unwrap().selection;
        assert!(matches!(selection, Some(DrawingSel::View(_))), "{selection:?}");
        assert_eq!(rows(app)[..5], ["Projected view", "Section view", "Detail view", "Smart Dimension", "Measure"]);
        assert_eq!(rows(app).last().unwrap(), "Delete");
        case.frame(app, "view");
        choose(app, "Projected view");
        assert!(matches!(app.state().state.drawing.session.as_ref().unwrap().tool, DrawingTool::PlaceView(_)));
        right_click(app, paper, false);
        assert!(app.query_all_by_label(MENU).next().is_none(), "the first right-click puts the tool down");
        assert_eq!(app.state().state.drawing.session.as_ref().unwrap().tool, DrawingTool::Select);
        right_click(app, paper, false);
        assert_eq!(rows(app)[..3], ["Smart Dimension", "Measure", "Note"]);
        case.frame(app, "paper");
        measure_from_menu(app);
    });
}

/// A number over the view is a field: it takes a number or a formula, and Escape leaves it.
#[test]
fn a_value_over_the_view_can_be_typed_over() {
    let case = ribbon::case("context-values");
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        let id = app.state().state.doc.features[0].id;
        app.state_mut().state.push(AppAction::Select(Some(Selection::Feature(id))));
        app.run_steps(8);
        let depth = |app: &App| app.state().state.doc.model().values_table().groups[0].rows[2].values[0];
        assert_eq!(depth(app), Some(20.0));
        let write = |app: &mut App, text: &str, end: Key| {
            let field = app.get_by_role_and_label(egui::accesskit::Role::TextInput, "Depth").rect().center();
            ribbon::click_at(app, field);
            app.event(egui::Event::Text(text.to_owned()));
            app.run_steps(3);
            case.frame(app, &format!("typing-{}", text.len()));
            app.key_press(end);
            app.run_steps(10);
        };
        write(app, "35", Key::Enter);
        assert_eq!(depth(app), Some(35.0), "the number typed replaces the one shown");
        write(app, "12", Key::Escape);
        assert_eq!(depth(app), Some(35.0), "Escape leaves the part as it was");
        assert_eq!(app.state().state.doc.selection, Some(Selection::Feature(id)), "and the feature selected");
        write(app, "=20+5", Key::Enter);
        assert_eq!(depth(app), Some(25.0));
        write(app, "35", Key::Enter);
        assert_eq!(depth(app), Some(35.0), "the number typed replaces the whole formula");
        app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        app.run_steps(10);
        assert_eq!(depth(app), Some(25.0), "each value is one undo step");

        // A click elsewhere takes the field away with the selection, not what was typed.
        let field = app.get_by_role_and_label(egui::accesskit::Role::TextInput, "Depth").rect().center();
        ribbon::click_at(app, field);
        app.event(egui::Event::Text("12".to_owned()));
        app.run_steps(3);
        let away = app.state().state.viewport.rect.left_bottom() + vec2(60.0, -90.0);
        app.hover_at(away);
        app.run_steps(6);
        ribbon::click_at(app, away);
        app.run_steps(12);
        assert_eq!(app.state().state.doc.selection, None);
        assert_eq!(depth(app), Some(12.0), "leaving the field applies it");
        assert!(!app.state().state.values.has_keyboard(), "no field that is gone holds the keyboard");
    });
}
