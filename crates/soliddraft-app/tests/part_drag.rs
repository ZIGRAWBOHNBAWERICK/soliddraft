//! Moving parts of an assembly with the pointer, through the real window.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use glam::{DVec3, Vec3};
use ribbon::{App, render_steps};
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::state::AppAction;
use soliddraft_assembly::{OccurrencePath, Placement};

/// An assembly of `part` twice, the first fixed and the second 75 mm along x and free.
fn pair(app: &mut App, part: std::path::PathBuf) {
    render_steps::set_eager(app, true);
    act(app, AssemblyAction::New);
    act(app, AssemblyAction::Insert(Some(vec![part.clone(), part])));
    ribbon::until(app, "the parts to load", |app| {
        let session = app.state().state.assembly.session.as_ref();
        session.is_some_and(|s| !s.doc.is_loading() && s.components().len() == 2)
    });
    let aside = Placement::translation(DVec3::new(75.0, 0.0, 0.0));
    let second = component(app, 1);
    act(app, AssemblyAction::Place(second, aside));
    act(app, AssemblyAction::ZoomFit);
    app.run_steps(40);
}

fn act(app: &mut App, action: AssemblyAction) {
    app.state_mut().state.push(AppAction::Assembly(action));
    app.run_steps(4);
}

fn session(app: &App) -> &AssemblySession {
    app.state().state.assembly.session.as_ref().unwrap()
}

fn component(app: &App, at: usize) -> OccurrencePath {
    let s = session(app);
    s.doc.table().path(s.components()[at])
}

fn placed(app: &App, at: usize) -> Placement {
    let s = session(app);
    s.doc.table().world(s.components()[at])
}

fn on_screen(app: &App, point: DVec3) -> Pos2 {
    let view = &session(app).viewport;
    view.camera.project(point.as_vec3(), view.rect).unwrap()
}

fn button(app: &mut App, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    app.event(egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers });
    app.step();
}

/// Presses at `from` and moves to `to` in a few steps, without letting go.
fn drag(app: &mut App, from: Pos2, to: Pos2, modifiers: Modifiers) {
    app.event(egui::Event::ModifiersChanged(modifiers));
    app.hover_at(from);
    app.run_steps(12);
    button(app, from, true, modifiers);
    app.run_steps(3);
    for i in 1..=8 {
        app.event(egui::Event::PointerMoved(from.lerp(to, i as f32 / 8.0)));
        app.run_steps(4);
    }
    settle(app);
}

fn release(app: &mut App, at: Pos2) {
    app.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    button(app, at, false, Modifiers::NONE);
    settle(app);
    app.run_steps(4);
}

/// Waits for what is solved beside the window.
fn settle(app: &mut App) {
    ribbon::until(app, "the drag to be solved", |app| !session(app).doc.drag_pending());
    app.run_steps(2);
}

fn said(app: &App) -> String {
    app.state().state.note.as_ref().map(|n| n.text.clone()).unwrap_or_default()
}

fn with_pair(name: &str, run: impl FnOnce(&mut App, &ribbon::Case)) {
    let case = ribbon::case(name);
    let part = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &part).unwrap();
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        pair(app, part);
        run(app, &case);
    });
}

/// The point taken hold of stays under the pointer, a drag is one undo step, and a click, a fixed
/// part and Escape move nothing.
#[test]
fn a_part_follows_the_pointer_that_took_hold_of_it() {
    with_pair("part-drag", |app, case| {
        app.state_mut().state.navigation.preset_id = "fusion".into();
        let start = placed(app, 1);
        let depth = session(app).doc.undo_depth();
        let grip = DVec3::new(12.0, 5.0, 20.0);
        let from = on_screen(app, start.apply(grip));
        let to = from + vec2(90.0, -70.0);
        drag(app, from, to, Modifiers::NONE);
        case.frame(app, "held");
        assert_eq!(session(app).doc.undo_depth(), depth, "nothing is kept before the release");
        assert_eq!(session(app).selected, Some(component(app, 1)), "what is held is selected");
        release(app, to);
        let end = placed(app, 1);
        assert!(on_screen(app, end.apply(grip)).distance(to) < 1.5, "{end:?}");
        assert_eq!(end.rotation, start.rotation, "it does not turn");
        assert_eq!(session(app).doc.undo_depth(), depth + 1);
        act(app, AssemblyAction::Undo);
        assert_eq!(placed(app, 1), start);

        // Alt turns it about its middle.
        drag(app, from, from + vec2(100.0, 0.0), Modifiers::ALT);
        release(app, from + vec2(100.0, 0.0));
        let turned = placed(app, 1);
        let middle = DVec3::new(0.0, 0.0, 10.0);
        assert!(turned.rotation.angle_between(start.rotation) > 0.9, "{turned:?}");
        assert!(turned.apply(middle).distance(start.apply(middle)) < 1e-6);
        assert_eq!(session(app).doc.undo_depth(), depth + 1);
        act(app, AssemblyAction::Undo);

        // Escape puts it back, and nothing follows the button still down.
        drag(app, from, to, Modifiers::NONE);
        assert_ne!(placed(app, 1), start);
        app.key_press(Key::Escape);
        app.run_steps(3);
        assert_eq!(placed(app, 1), start);
        app.event(egui::Event::PointerMoved(from));
        app.run_steps(4);
        release(app, from);
        assert_eq!((placed(app, 1), session(app).doc.undo_depth()), (start, depth));

        // A click is a click, on a part or beside them.
        let fixed = on_screen(app, DVec3::new(0.0, 5.0, 20.0));
        ribbon::click_at(app, fixed);
        app.run_steps(4);
        assert_eq!(session(app).selected, Some(component(app, 0)));
        assert_eq!(session(app).doc.undo_depth(), depth);

        // While Measure is open a face is for measuring.
        app.state_mut().state.measure.open = true;
        drag(app, from, to, Modifiers::NONE);
        release(app, to);
        assert_eq!((placed(app, 1), session(app).doc.undo_depth()), (start, depth));
        app.state_mut().state.measure.open = false;
        app.run_steps(2);

        // The first part went in fixed. It stays, says so and leaves the view alone.
        let eye = session(app).viewport.camera.eye();
        drag(app, fixed, fixed + vec2(60.0, 0.0), Modifiers::NONE);
        release(app, fixed + vec2(60.0, 0.0));
        assert!(said(app).ends_with("is fixed. Float it to move it."), "{}", said(app));
        assert_eq!(session(app).viewport.camera.eye(), eye);
        assert_eq!(session(app).doc.undo_depth(), depth);
    });
}

/// Where dragging with the left button turns the view it still does, on a part too. The part
/// selected is the one that moves.
#[test]
fn a_left_drag_that_turns_the_view_keeps_doing_so() {
    with_pair("part-drag-orbit", |app, _| {
        app.state_mut().state.navigation.preset_id = "legacy_soliddraft".into();
        act(app, AssemblyAction::Select(None));
        let start = placed(app, 1);
        let top = DVec3::new(12.0, 5.0, 20.0);
        let eye = |app: &App| session(app).viewport.camera.eye();
        let before: Vec3 = eye(app);
        let from = on_screen(app, start.apply(top));
        drag(app, from, from + vec2(50.0, 10.0), Modifiers::NONE);
        release(app, from + vec2(50.0, 10.0));
        assert_eq!(placed(app, 1), start);
        let turned = eye(app);
        assert!(turned.distance(before) > 1.0, "the view turned");

        let from = on_screen(app, start.apply(top));
        ribbon::click_at(app, from);
        app.run_steps(6);
        drag(app, from, from + vec2(50.0, 10.0), Modifiers::NONE);
        release(app, from + vec2(50.0, 10.0));
        assert_ne!(placed(app, 1), start, "the selected part moves");
        assert_eq!(eye(app), turned, "and the view stays");
        // Shift with the left button moves the view, whatever is under it.
        let (moved, from) = (placed(app, 1), on_screen(app, placed(app, 1).apply(top)));
        drag(app, from, from + vec2(40.0, 0.0), Modifiers::SHIFT);
        release(app, from + vec2(40.0, 0.0));
        assert_eq!(placed(app, 1), moved);
        assert_ne!(eye(app), turned);
    });
}

/// A press at `from` that is still held, with two fingers down.
fn touch(app: &mut App, id: u64, phase: egui::TouchPhase, pos: Pos2) {
    let (device_id, id) = (egui::TouchDeviceId(1), egui::TouchId(id));
    app.event(egui::Event::Touch { device_id, id, phase, pos, force: None });
}

/// Two fingers are the view's, though the first goes on as the button: a part under them stays, and
/// one a finger was moving goes back.
#[test]
fn two_fingers_on_a_part_leave_it() {
    with_pair("part-drag-touch", |app, _| {
        app.state_mut().state.navigation.preset_id = "fusion".into();
        let (start, depth) = (placed(app, 1), session(app).doc.undo_depth());
        let from = on_screen(app, start.apply(DVec3::new(12.0, 5.0, 20.0)));
        for moved_first in [false, true] {
            app.hover_at(from);
            app.run_steps(12);
            touch(app, 1, egui::TouchPhase::Start, from);
            button(app, from, true, Modifiers::NONE);
            app.run_steps(3);
            if moved_first {
                touch(app, 1, egui::TouchPhase::Move, from + vec2(40.0, 0.0));
                app.event(egui::Event::PointerMoved(from + vec2(40.0, 0.0)));
                app.run_steps(6);
                settle(app);
                assert_ne!(placed(app, 1), start);
            }
            touch(app, 2, egui::TouchPhase::Start, from + vec2(80.0, 60.0));
            app.run_steps(2);
            for n in 1..=6 {
                let at = from + vec2(40.0 + 8.0 * n as f32, 0.0);
                touch(app, 1, egui::TouchPhase::Move, at);
                app.event(egui::Event::PointerMoved(at));
                app.run_steps(2);
            }
            touch(app, 2, egui::TouchPhase::End, from + vec2(80.0, 60.0));
            touch(app, 1, egui::TouchPhase::End, from);
            release(app, from);
            assert_eq!((placed(app, 1), session(app).doc.undo_depth()), (start, depth));
        }
    });
}

/// Move puts a handle on the part. An arrow goes along its axis alone, and its field takes a
/// number, each as one undo step.
#[test]
fn the_handle_moves_along_one_axis_and_takes_a_number() {
    with_pair("part-handle", |app, case| {
        app.state_mut().state.navigation.preset_id = "fusion".into();
        let start = placed(app, 1);
        let depth = session(app).doc.undo_depth();
        let second = component(app, 1);
        act(app, AssemblyAction::Select(Some(second)));
        act(app, AssemblyAction::Move);
        app.run_steps(6);
        case.frame(app, "shown");
        let middle = start.apply(DVec3::new(0.0, 0.0, 10.0));
        let (o, x) = (on_screen(app, middle), on_screen(app, middle + DVec3::X * 20.0));
        let along = (x - o).normalized();
        let from = o + along * 60.0;
        let to = from + along * 80.0;
        drag(app, from, to, Modifiers::NONE);
        case.frame(app, "arrow");
        app.state_mut().state.push(AppAction::SetTheme(soliddraft_app::theme::Mode::Dark));
        app.run_steps(4);
        case.frame(app, "arrow-dark");
        app.state_mut().state.push(AppAction::SetTheme(soliddraft_app::theme::Mode::Light));
        app.run_steps(4);
        release(app, to);
        let end = placed(app, 1);
        let went = end.translation - start.translation;
        assert!(went.x > 5.0 && went.y == 0.0 && went.z == 0.0, "{went}");
        assert_eq!(end.rotation, start.rotation);
        assert_eq!(session(app).doc.undo_depth(), depth + 1);

        // The number is from where the arrow was first taken. The drag gave the box the keyboard.
        assert!(app.get_by_label("Move along X by").is_focused());
        app.event(egui::Event::Text("25".into()));
        app.run_steps(2);
        app.key_press(Key::Enter);
        app.run_steps(6);
        settle(app);
        case.frame(app, "typed");
        assert_eq!(placed(app, 1).translation, start.translation + DVec3::X * 25.0);
        assert_eq!(session(app).doc.undo_depth(), depth + 2);
        // Escape puts the part back and the number with it.
        let grab = on_screen(app, placed(app, 1).apply(DVec3::new(0.0, 0.0, 10.0))) + along * 60.0;
        drag(app, grab, grab + along * 50.0, Modifiers::NONE);
        assert_ne!(placed(app, 1).translation, start.translation + DVec3::X * 25.0);
        app.key_press(Key::Escape);
        app.run_steps(4);
        release(app, grab);
        assert_eq!(placed(app, 1).translation, start.translation + DVec3::X * 25.0);
        // The box keeps the keyboard, so it shows the digits alone.
        assert_eq!(number(app, "Move along X by"), "25");
        act(app, AssemblyAction::Undo);
        act(app, AssemblyAction::Undo);
        assert_eq!((placed(app, 1), number(app, "Move along X by")), (start, "0 mm".to_owned()));
        act(app, AssemblyAction::Select(None));
        app.run_steps(4);
        assert!(app.query_by_label("Move along X by").is_none(), "it goes with the selection");
    });
}

/// What the field `name` says.
fn number(app: &App, name: &str) -> String {
    use egui_kittest::kittest::NodeT;
    app.get_by_label(name).accesskit_node().value().unwrap_or_default()
}

fn typed(app: &mut App, name: &str, value: &str) {
    app.get_by_label(name).focus();
    app.run_steps(2);
    app.get_by_label(name).type_text(value);
    app.run_steps(2);
    app.key_press(Key::Enter);
    app.run_steps(6);
    ribbon::until(app, "the move to be kept", |app| !session(app).doc.dragging());
    app.run_steps(2);
}

/// On a part of a rigid sub-assembly the handle moves the sub-assembly, by as much as the pointer
/// went or as was typed, however often the pointer is heard of.
#[test]
fn the_handle_on_a_part_of_a_sub_assembly_moves_it_as_far_as_asked() {
    with_pair("part-handle-inside", |app, case| {
        app.state_mut().state.navigation.preset_id = "fusion".into();
        let inside = case.path("pair.dwasm");
        act(app, AssemblyAction::Save(Some(inside.clone())));
        act(app, AssemblyAction::New);
        act(app, AssemblyAction::Insert(Some(vec![inside])));
        ribbon::until(app, "the pair to load", |app| {
            let s = session(app);
            !s.doc.is_loading() && s.components().len() == 1
        });
        act(app, AssemblyAction::SetFixed(Some(component(app, 0)), false));
        act(app, AssemblyAction::ZoomFit);
        app.run_steps(40);
        let start = placed(app, 0);
        let leaf = |app: &App| {
            let table = session(app).doc.table();
            table.children(session(app).components()[0]).nth(1).unwrap()
        };
        let part = session(app).doc.table().path(leaf(app));
        act(app, AssemblyAction::Select(Some(part)));
        act(app, AssemblyAction::Move);
        app.run_steps(6);
        let middle = session(app).doc.table().world(leaf(app)).apply(DVec3::new(0.0, 0.0, 10.0));
        let (o, x) = (on_screen(app, middle), on_screen(app, middle + DVec3::X * 20.0));
        let along = (x - o).normalized();
        let from = o + along * 60.0;
        let to = from + along * 60.0;
        drag(app, from, to, Modifiers::NONE);
        let far = placed(app, 0).translation.x - start.translation.x;
        // What was under the pointer on the arrow still is.
        let (mut near, mut beyond) = (0.0, 40.0);
        for _ in 0..40 {
            let half = f64::midpoint(near, beyond);
            if (on_screen(app, middle + DVec3::X * half) - o).length() < 60.0 { near = half } else { beyond = half }
        }
        let now = on_screen(app, middle + DVec3::X * (near + far));
        assert!(now.distance(to) < 1.5, "it went {far} mm, which is at {now} and not {to}");
        for n in 0..10 {
            app.event(egui::Event::PointerMoved(to + vec2(0.2 * (n % 2) as f32, 0.0)));
            app.run_steps(2);
        }
        settle(app);
        let still = placed(app, 0).translation.x - start.translation.x;
        assert!((still - far).abs() < 0.5, "it runs away under a still pointer: {far} to {still}");
        release(app, to);
        for (say, goes) in [("25", 25.0), ("25", 25.0), ("-10", -10.0)] {
            typed(app, "Move along X by", say);
            let went = placed(app, 0).translation - start.translation;
            assert!(went.distance(DVec3::X * goes) < 1e-9, "{say}: {went}");
            assert_eq!(number(app, "Move along X by"), format!("{say} mm"));
        }
    });
}

/// A part with no mates that collision detection stops is not said to be held by mates.
#[test]
fn a_part_stopped_by_another_says_that_it_is_in_the_way() {
    with_pair("part-handle-contact", |app, _| {
        app.state_mut().state.navigation.preset_id = "fusion".into();
        app.state_mut().state.assembly.collision_drag = true;
        let start = placed(app, 1);
        let second = component(app, 1);
        act(app, AssemblyAction::Select(Some(second)));
        act(app, AssemblyAction::Move);
        app.run_steps(6);
        let middle = start.apply(DVec3::new(0.0, 0.0, 10.0));
        let (o, x) = (on_screen(app, middle), on_screen(app, middle + DVec3::X * 20.0));
        ribbon::click_at(app, o + (x - o).normalized() * 60.0);
        app.run_steps(4);
        typed(app, "Move along X by", "-70");
        let met = placed(app, 1);
        assert!(met.translation.x < start.translation.x - 1.0 && met.translation.x > 10.0, "{met:?}");
        assert!(said(app).ends_with("stops at another part"), "{}", said(app));
        typed(app, "Move along X by", "-70");
        assert!(placed(app, 1).translation.distance(met.translation) < 0.01, "{:?}", placed(app, 1));
        assert!(said(app).ends_with("stops at another part"), "{}", said(app));
    });
}
