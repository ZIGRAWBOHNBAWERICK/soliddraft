//! Pulling a freeform shape by hand in the rendered app: from the box it starts as, by the face,
//! by the handle and by a typed number, with faces added, a loop, a mirror, Escape and undo, to a
//! finished body that opens again on the same cage.

use std::collections::BTreeSet;

use egui::{Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use glam::Vec3;
use soliddraft_app::app::EditorAction;
use soliddraft_app::form::{FormEditor, Item, View};
use soliddraft_app::state::AppAction;

#[path = "support/ui.rs"]
mod ribbon;
#[path = "support/ux_tools.rs"]
mod ux_tools;

use ribbon::App;
use ux_tools::{Case, STANDARD, launch, settle};

fn form(app: &mut App) -> &mut FormEditor {
    app.state_mut().state.form().expect("the shape is open")
}

/// Where each point of the cage is, by its id.
fn place(form: &FormEditor, id: u32) -> Vec3 {
    let point = form.cage().points()[form.cage().point_index(id).expect("a point of the cage")];
    Vec3::from(point.map(|v| v.to_f64() as f32))
}

fn corners(form: &FormEditor, face: u32) -> [Vec3; 4] {
    let index = form.cage().face_index(face).expect("a face of the cage");
    form.cage().faces()[index].map(|p| place(form, form.cage().point_ids()[p as usize]))
}

fn middle(form: &FormEditor, face: u32) -> Vec3 {
    corners(form, face).into_iter().sum::<Vec3>() / 4.0
}

/// The face whose middle is furthest along `way`.
fn furthest(form: &FormEditor, way: Vec3) -> u32 {
    let faces = form.cage().face_ids().iter().copied();
    faces.max_by(|a, b| middle(form, *a).dot(way).total_cmp(&middle(form, *b).dot(way))).unwrap()
}

/// How far the body goes on an axis.
fn size(app: &mut App, axis: usize) -> f64 {
    let [low, high] = form(app).body().expect("the body is drawn")[axis];
    high - low
}

fn close(got: f64, wanted: f64, what: &str) {
    assert!((got - wanted).abs() < 0.002, "{what}: {got}, not {wanted}");
}

/// A drag with `modifiers` held; `during` sees the app with the button still down.
fn drag(app: &mut App, from: Pos2, to: Pos2, modifiers: Modifiers, during: impl FnOnce(&mut App)) {
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    app.event(egui::Event::ModifiersChanged(modifiers));
    app.hover_at(from);
    app.run_steps(3);
    app.event(press(from, true));
    app.step();
    for i in 1..=10 {
        app.hover_at(from + (to - from) * (i as f32 / 10.0));
        app.step();
    }
    during(app);
    app.event(press(to, false));
    app.step();
    app.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    settle(app);
}

/// A pinch: two fingers from `from` to `to`, the first of them the one egui takes for the pointer.
fn pinch(app: &mut App, from: [Pos2; 2], to: [Pos2; 2]) {
    let touch = |phase, finger: usize, pos| egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(finger as u64),
        phase,
        pos,
        force: None,
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.event(touch(egui::TouchPhase::Start, 0, from[0]));
    app.event(egui::Event::PointerMoved(from[0]));
    app.event(button(from[0], true));
    app.step();
    // The first finger has moved a little before the second comes down.
    let first = from[0].lerp(to[0], 0.2);
    app.event(touch(egui::TouchPhase::Move, 0, first));
    app.event(egui::Event::PointerMoved(first));
    app.step();
    app.event(touch(egui::TouchPhase::Start, 1, from[1]));
    app.step();
    for i in 3..=10 {
        for finger in [0, 1] {
            let pos = from[finger].lerp(to[finger], i as f32 / 10.0);
            app.event(touch(egui::TouchPhase::Move, finger, pos));
            if finger == 0 {
                app.event(egui::Event::PointerMoved(pos));
            }
        }
        app.step();
    }
    app.event(touch(egui::TouchPhase::End, 1, to[1]));
    app.step();
    app.event(touch(egui::TouchPhase::End, 0, to[0]));
    app.event(button(to[0], false));
    app.event(egui::Event::PointerGone);
    app.step();
    settle(app);
}

fn picks(items: impl IntoIterator<Item = Item>) -> BTreeSet<Item> {
    items.into_iter().collect()
}

#[test]
fn a_box_is_pulled_grown_mirrored_and_finished() {
    let mut case = Case::new("freeform");
    let mut app = launch(ribbon::blank(), STANDARD);
    case.run(&mut app, |case, app| {
        ribbon::run_command(app, "freeform");
        settle(app);
        assert_eq!(form(app).cage().faces().len(), 24);
        for axis in 0..3 {
            close(size(app, axis), 60.0, "the body is as large as it says");
        }
        case.frame(app, "1-start");

        // A face goes straight out with the pointer, and Escape puts it back.
        let start = form(app).cage().clone();
        let face = furthest(form(app), Vec3::new(0.3, -1.0, 0.4));
        let from = middle(form(app), face);
        let (press, out) = (ux_tools::screen(app, from), ux_tools::screen(app, from - Vec3::Y * 12.0));
        drag(app, press, out, Modifiers::NONE, |app| {
            let now = middle(form(app), face);
            assert!((now - from + Vec3::Y * 12.0).length() < 0.6, "the face follows the pointer: {from} to {now}");
            app.key_press(Key::Escape);
            app.step();
            assert_eq!(form(app).cage(), &start, "Escape puts the shape back");
        });
        assert_eq!(form(app).cage(), &start, "letting go after Escape does nothing");
        assert_eq!(form(app).picks(), &picks([Item::Face(face)]));

        // Pulled again, then the number is typed.
        drag(app, press, out, Modifiers::NONE, |_| {});
        assert_ne!(form(app).cage(), &start);
        case.frame(app, "2-pulled");
        ribbon::type_field(app, "Pull by", "15");
        settle(app);
        close(f64::from(from.y - middle(form(app), face).y), 15.0, "the typed pull");
        assert!(form(app).crossing().is_empty(), "a whole shape has no red faces");

        // Pushed right through the shape, the faces that meet there turn red.
        ribbon::type_field(app, "Pull by", "-90");
        settle(app);
        assert!(!form(app).crossing().is_empty(), "the shape says where it passes through itself");
        case.frame(app, "2-crossing");
        ribbon::type_field(app, "Pull by", "15");
        settle(app);
        assert!(form(app).crossing().is_empty());
        ux_tools::undo(app);
        assert_eq!(form(app).cage(), &start, "the pull and its number are one step");
        ux_tools::redo(app);
        close(f64::from(from.y - middle(form(app), face).y), 15.0, "redone");
        ux_tools::undo(app);

        // Alt, or Ctrl, while pulling adds faces.
        for key in [Modifiers::ALT, Modifiers::COMMAND] {
            drag(app, press, out, key, |app| {
                assert_eq!(form(app).cage().faces().len(), 28, "four new faces behind the pulled one");
            });
            case.frame(app, "3-grown");
            ux_tools::undo(app);
            assert_eq!(form(app).cage(), &start);
        }

        // A mirror, and a point moved by the handle on both sides.
        app.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Mirror X").click();
        app.run_steps(8);
        settle(app);
        assert_eq!(form(app).cage().mirrors().len(), 1);
        let corner = |form: &FormEditor| {
            let ids = form.cage().point_ids().iter().copied();
            ids.max_by(|a, b| {
                let far = |id| place(form, id).dot(Vec3::new(1.0, -1.1, 1.2));
                far(*a).total_cmp(&far(*b))
            })
            .unwrap()
        };
        let id = corner(form(app));
        let at = place(form(app), id);
        let point = ux_tools::screen(app, at);
        ribbon::click_at(app, point);
        settle(app);
        assert_eq!(form(app).picks(), &picks([Item::Point(id)]));
        // Along the X arrow, from its middle.
        let along = (ux_tools::screen(app, at + Vec3::X) - point).normalized();
        drag(app, point + along * 45.0, point + along * 75.0, Modifiers::NONE, |_| {});
        let moved = place(form(app), id) - at;
        assert!(moved.x > 1.0 && moved.y == 0.0 && moved.z == 0.0, "the arrow moves along X alone: {moved}");
        ribbon::type_field(app, "Move along X by", "10");
        settle(app);
        let (low, high) = form(app)
            .cage()
            .points()
            .iter()
            .fold((0.0f64, 0.0f64), |(low, high), p| (low.min(p[0].to_f64()), high.max(p[0].to_f64())));
        close(high + low, 0.0, "the other side did the same");
        case.frame(app, "4-mirror");
        // The palest pick and the handle stay when a picture is taken of the smooth body.
        ribbon::click_at(app, app.get_by_label("Smooth").rect().center());
        settle(app);
        assert_eq!(form(app).view(), View::Smooth);
        case.frame(app, "5-smooth");
        ribbon::click_at(app, app.get_by_label("Both").rect().center());
        settle(app);

        // A double-click takes a loop, and a loop is added across an edge.
        app.key_press(Key::Escape);
        settle(app);
        assert!(form(app).picks().is_empty(), "Escape lets go of the picks and keeps the shape open");
        let edge = |form: &FormEditor| {
            let up = corners(form, furthest(form, Vec3::new(0.3, -1.0, -0.4)));
            // The upright side nearest the viewer's right.
            let ends = (0..4).map(|k| (up[k], up[(k + 1) % 4]));
            ends.filter(|(a, b)| (a.x - b.x).abs() < 1.0).min_by(|a, b| a.0.x.total_cmp(&b.0.x)).unwrap()
        };
        let (a, b) = edge(form(app));
        let on_edge = ux_tools::screen(app, a.lerp(b, 0.35));
        ribbon::double_click_at(app, on_edge);
        settle(app);
        let loop_ = form(app).picks().len();
        assert!(loop_ >= 8 && form(app).picks().iter().all(|p| matches!(p, Item::Edge(_))), "a loop: {loop_}");
        case.frame(app, "6-loop");
        let faces = form(app).cage().faces().len();
        ribbon::click_button(app, "Add loop", ribbon::feature_panel(app));
        app.hover_at(on_edge);
        app.run_steps(4);
        case.frame(app, "7-add-loop");
        ribbon::click_at(app, on_edge);
        settle(app);
        assert_eq!(form(app).cage().faces().len(), faces + 8, "the loop goes all the way round");
        app.key_press(Key::Escape);
        settle(app);

        // The overall size.
        ribbon::type_field(app, "Overall size Z", "90");
        settle(app);
        close(size(app, 2), 90.0, "the typed size");

        // Finished, it is a body; opened again it is the same cage.
        let cage = form(app).cage().clone();
        ribbon::click_button(app, "Finish", ribbon::feature_panel(app));
        settle(app);
        ux_tools::rebuilt(app);
        assert!(app.state_mut().state.form().is_none(), "Finish closes the shape");
        assert!(app.state().state.doc.display_body().is_some(), "the part has the body");
        case.frame(app, "8-finished");
        let id = app.state().state.doc.features.last().unwrap().id;
        app.state_mut().state.push(AppAction::Editor(EditorAction::EditFeature(id)));
        settle(app);
        assert_eq!(form(app).cage(), &cage);
        // Cancel leaves the part as it was.
        let top = furthest(form(app), Vec3::Z);
        let from = middle(form(app), top);
        let press = ux_tools::screen(app, from);
        drag(app, press, press - vec2(0.0, 40.0), Modifiers::NONE, |_| {});
        assert_ne!(form(app).cage(), &cage);
        ribbon::click_button(app, "Cancel", ribbon::feature_panel(app));
        settle(app);
        app.state_mut().state.push(AppAction::Editor(EditorAction::EditFeature(id)));
        settle(app);
        assert_eq!(form(app).cage(), &cage);
    });
}

#[test]
fn numbers_and_pulls_do_what_they_say() {
    let mut app = launch(ribbon::plate(), STANDARD);
    ribbon::run_command(&mut app, "freeform");
    settle(&mut app);
    let start = form(&mut app).cage().clone();

    // Two fingers move the view and leave the shape alone.
    let middle_of_view = ux_tools::viewport(&app).center();
    let apart = |by: f32| [middle_of_view - vec2(by, 0.0), middle_of_view + vec2(by, 0.0)];
    let distance = app.state().state.viewport.camera.distance;
    pinch(&mut app, apart(40.0), apart(120.0));
    assert_eq!(form(&mut app).cage(), &start, "a pinch pulls nothing");
    assert!(form(&mut app).picks().is_empty(), "and picks nothing");
    let closer = app.state().state.viewport.camera.distance;
    assert!(closer < distance * 0.7, "it brings the view closer: {distance} to {closer}");
    pinch(&mut app, apart(120.0), apart(40.0));

    // Faces that look opposite ways go apart, each along its own normal.
    let facing = |form: &FormEditor, way: Vec3| {
        let ids = form.cage().face_ids().to_vec();
        let edge = middle(form, furthest(form, way)).dot(way);
        ids.into_iter().filter(|id| (middle(form, *id).dot(way) - edge).abs() < 0.01).collect::<Vec<u32>>()
    };
    let front = facing(form(&mut app), -Vec3::Y);
    let back = facing(form(&mut app), Vec3::Y);
    assert_eq!((front.len(), back.len()), (4, 4));
    form(&mut app).pick(front.iter().chain(&back).map(|id| Item::Face(*id)), false);
    settle(&mut app);
    let (from, far) = (middle(form(&mut app), front[0]), middle(form(&mut app), back[0]));
    let nearest = furthest(form(&mut app), Vec3::new(0.3, -1.0, 0.4));
    assert!(front.contains(&nearest));
    let held = middle(form(&mut app), nearest);
    let (press, out) = (ux_tools::screen(&app, held), ux_tools::screen(&app, held - Vec3::Y * 12.0));
    drag(&mut app, press, out, Modifiers::NONE, |_| {});
    ribbon::type_field(&mut app, "Pull by", "15");
    settle(&mut app);
    close(f64::from(from.y - middle(form(&mut app), front[0]).y), 15.0, "the front goes forward");
    close(f64::from(middle(form(&mut app), back[0]).y - far.y), 15.0, "and the back goes back");
    ux_tools::undo(&mut app);
    assert_eq!(form(&mut app).cage(), &start);

    // A percentage counts to its last digit.
    let all: Vec<Item> = form(&mut app).cage().face_ids().iter().map(|id| Item::Face(*id)).collect();
    let middle_of_shape = ux_tools::screen(&app, Vec3::ZERO);
    for turn in 0..24 {
        // The square that scales evenly stands clear of the arrows, wherever they point.
        form(&mut app).pick(all.clone(), false);
        settle(&mut app);
        let way = egui::Vec2::angled(turn as f32 * std::f32::consts::TAU / 24.0);
        ribbon::click_at(&mut app, middle_of_shape + way * 32.0);
        settle(&mut app);
        if app.query_by_label("Scale evenly by").is_some() {
            break;
        }
    }
    ribbon::type_field(&mut app, "Scale evenly by", "33.35");
    settle(&mut app);
    close(size(&mut app, 0), 20.01, "33.35 % of 60 mm");
    ux_tools::undo(&mut app);

    // A number that cannot be done stays to be put right, and Finish waits for it.
    app.state_mut().state.push(AppAction::Editor(EditorAction::Cancel));
    settle(&mut app);
    ribbon::run_command(&mut app, "freeform");
    settle(&mut app);
    app.get_by_role_and_label(egui::accesskit::Role::RadioButton, "Ring").click();
    app.run_steps(8);
    settle(&mut app);
    let ring = form(&mut app).cage().clone();
    ribbon::type_field(&mut app, "Start: Width", "90");
    settle(&mut app);
    assert_eq!(form(&mut app).cage(), &ring);
    assert!(form(&mut app).refusal().is_some_and(|why| why.contains("half the outside")));
    let features = app.state().state.doc.features.len();
    let panel = ribbon::feature_panel(&app);
    ribbon::click_button(&mut app, "Finish", panel);
    settle(&mut app);
    assert_eq!(app.state().state.doc.features.len(), features, "nothing was saved in its place");
    ribbon::type_field(&mut app, "Start: Width", "30");
    settle(&mut app);
    assert!(form(&mut app).refusal().is_none());
    assert_ne!(form(&mut app).cage(), &ring);
}

/// The freeform shape a part starts with, open.
fn opened() -> App {
    let mut app = launch(ribbon::plate(), STANDARD);
    ribbon::run_command(&mut app, "freeform");
    settle(&mut app);
    app
}

/// Escape in a field puts its number back, in the panel and beside the handle.
#[test]
fn a_number_given_up_changes_nothing() {
    let mut app = opened();
    let start = form(&mut app).cage().clone();
    let give_up = |app: &mut App, label: &str| {
        ribbon::click_at(app, app.get_by_label(label).rect().center());
        app.key_press_modifiers(Modifiers::COMMAND, Key::A);
        app.get_by_label(label).type_text("500");
        app.run_steps(3);
        app.key_press(Key::Escape);
        settle(app);
    };
    for label in ["Overall size X", "Start: Length X", "Start: Faces along X"] {
        give_up(&mut app, label);
        assert_eq!(form(&mut app).cage(), &start, "{label} was given up");
    }
    let face = furthest(form(&mut app), Vec3::new(0.3, -1.0, 0.4));
    let from = middle(form(&mut app), face);
    let (press, out) = (ux_tools::screen(&app, from), ux_tools::screen(&app, from - Vec3::Y * 12.0));
    drag(&mut app, press, out, Modifiers::NONE, |_| {});
    let pulled = form(&mut app).cage().clone();
    assert_ne!(pulled, start);
    give_up(&mut app, "Pull by");
    assert_eq!(form(&mut app).cage(), &pulled, "the pull stays as far as it was");
}

/// A number typed for a pull counts whatever the hand does next, though the field still has the
/// keyboard when that ends the pull.
#[test]
fn a_typed_number_counts_before_anything_takes_the_place_of_its_pull() {
    let mut app = opened();
    let start = form(&mut app).cage().clone();
    let face = furthest(form(&mut app), Vec3::new(0.3, -1.0, 0.4));
    let from = middle(form(&mut app), face);
    let write = |app: &mut App, label: &str, text: &str| {
        ribbon::click_at(app, app.get_by_label(label).rect().center());
        app.key_press_modifiers(Modifiers::COMMAND, Key::A);
        app.get_by_label(label).type_text(text);
        app.run_steps(3);
    };
    // One press and its letting go in one frame, as a slow page has them.
    let tap = |app: &mut App, at: Pos2, modifiers: Modifiers| {
        app.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            app.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers });
        }
        app.step();
        settle(app);
    };
    let label = |app: &App, name: &str| app.get_by_label(name).rect().center();
    for next in ["another face", "the picked face", "empty space", "Add loop", "Pull out", "Mirror Z", "On the face"] {
        form(&mut app).pick([], false);
        settle(&mut app);
        let (press, out) = (ux_tools::screen(&app, from), ux_tools::screen(&app, from - Vec3::Y * 12.0));
        drag(&mut app, press, out, Modifiers::NONE, |_| {});
        assert_ne!(form(&mut app).cage(), &start);
        write(&mut app, "Pull by", "25");
        let at = match next {
            "another face" => {
                let top = furthest(form(&mut app), Vec3::new(0.3, -0.4, 1.0));
                let on_top = middle(form(&mut app), top);
                ux_tools::screen(&app, on_top)
            }
            "the picked face" => {
                let on_it = middle(form(&mut app), face);
                ux_tools::screen(&app, on_it) + vec2(9.0, 7.0)
            }
            "empty space" => ux_tools::viewport(&app).left_bottom() + vec2(60.0, -90.0),
            name => label(&app, name),
        };
        tap(&mut app, at, Modifiers::NONE);
        close(f64::from(from.y - middle(form(&mut app), face).y), 25.0, next);
        app.key_press(Key::Escape);
        settle(&mut app);
        while form(&mut app).cage() != &start {
            ux_tools::undo(&mut app);
        }
    }

    // A sum counts as its number. Text that is none leaves the pull as it was and says so.
    for (text, wanted) in [("10 + 15", Some(25.0)), ("10 +", None)] {
        form(&mut app).pick([], false);
        settle(&mut app);
        let (press, out) = (ux_tools::screen(&app, from), ux_tools::screen(&app, from - Vec3::Y * 12.0));
        drag(&mut app, press, out, Modifiers::NONE, |_| {});
        let pulled = f64::from(from.y - middle(form(&mut app), face).y);
        write(&mut app, "Pull by", text);
        let top = furthest(form(&mut app), Vec3::new(0.3, -0.4, 1.0));
        let on_top = middle(form(&mut app), top);
        let at = ux_tools::screen(&app, on_top);
        tap(&mut app, at, Modifiers::NONE);
        close(f64::from(from.y - middle(form(&mut app), face).y), wanted.unwrap_or(pulled), text);
        let refusal = form(&mut app).refusal().map(str::to_owned);
        assert_eq!(refusal.is_some(), wanted.is_none(), "{text}: {refusal:?}");
        while form(&mut app).cage() != &start {
            ux_tools::undo(&mut app);
        }
    }

    // The place of a point and the size of the start go the same way.
    let id = {
        let form = form(&mut app);
        let far = |id: u32| place(form, id).dot(Vec3::new(1.0, -1.1, 1.2));
        form.cage().point_ids().iter().copied().max_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap()
    };
    form(&mut app).pick([Item::Point(id)], false);
    settle(&mut app);
    write(&mut app, "Point X", "44");
    let top = furthest(form(&mut app), Vec3::new(0.3, -0.4, 1.0));
    let on_top = middle(form(&mut app), top);
    let at = ux_tools::screen(&app, on_top);
    tap(&mut app, at, Modifiers::NONE);
    close(f64::from(place(form(&mut app), id).x), 44.0, "the point went where it was told");

    let mut app = opened();
    for (field, text) in [("Start: Length X", "80"), ("Start: Faces along Y", "3")] {
        write(&mut app, field, text);
    }
    let at = label(&app, "Mirror X");
    tap(&mut app, at, Modifiers::NONE);
    close(size(&mut app, 0), 80.0, "the start is as long as was typed");
    assert_eq!((form(&mut app).cage().faces().len(), form(&mut app).cage().mirrors().len()), (32, 1));
}

/// A redo during a pull lets go of the pull first, so no half of it is kept.
#[test]
fn a_redo_ends_a_pull_before_it_runs() {
    let mut app = opened();
    let start = form(&mut app).cage().clone();
    let face = furthest(form(&mut app), Vec3::new(0.3, -1.0, 0.4));
    let from = middle(form(&mut app), face);
    let (press, out) = (ux_tools::screen(&app, from), ux_tools::screen(&app, from - Vec3::Y * 12.0));
    drag(&mut app, press, out, Modifiers::NONE, |_| {});
    let pulled = form(&mut app).cage().clone();
    ux_tools::undo(&mut app);
    assert_eq!(form(&mut app).cage(), &start);
    let top = furthest(form(&mut app), Vec3::new(0.3, -0.4, 1.0));
    let at = middle(form(&mut app), top);
    let (press, up) = (ux_tools::screen(&app, at), ux_tools::screen(&app, at + Vec3::Z * 12.0));
    drag(&mut app, press, up, Modifiers::NONE, |app| {
        assert_ne!(form(app).cage(), &start);
        app.state_mut().state.push(AppAction::Redo);
        app.run_steps(2);
        assert_eq!(form(app).cage(), &pulled, "only what was taken back comes again");
    });
    assert_eq!(form(&mut app).cage(), &pulled);
    ux_tools::undo(&mut app);
    assert_eq!(form(&mut app).cage(), &start, "one step back is the shape before the first pull");
}

/// A loop across a picked edge makes two edges of it. The pick goes with the edge, and the next
/// pull works at once.
#[test]
fn a_pick_goes_with_the_edge_it_was_on() {
    let mut app = opened();
    let start = form(&mut app).cage().clone();
    let face = furthest(form(&mut app), Vec3::new(0.3, -1.0, 0.4));
    let up = corners(form(&mut app), face);
    let side = (0..4).map(|k| (up[k], up[(k + 1) % 4])).find(|(a, b)| (a.x - b.x).abs() < 1.0).unwrap();
    let on_edge = ux_tools::screen(&app, side.0.lerp(side.1, 0.35));
    ribbon::click_at(&mut app, on_edge);
    settle(&mut app);
    assert!(matches!(form(&mut app).picks().first(), Some(Item::Edge(_))), "an edge is picked");
    let panel = ribbon::feature_panel(&app);
    ribbon::click_button(&mut app, "Add loop", panel);
    app.hover_at(on_edge);
    app.run_steps(4);
    ribbon::click_at(&mut app, on_edge);
    settle(&mut app);
    assert_ne!(form(&mut app).cage(), &start, "the loop is there");
    app.key_press(Key::Escape);
    settle(&mut app);
    assert!(form(&mut app).picks().is_empty(), "the edge is gone, and the pick with it");
    // Shift adds a face to what is picked, which an edge that is gone would keep from moving.
    let cage = form(&mut app).cage().clone();
    let top = furthest(form(&mut app), Vec3::new(0.3, -0.4, 1.0));
    form(&mut app).pick([Item::Face(top)], true);
    settle(&mut app);
    let at = middle(form(&mut app), top);
    let (press, up) = (ux_tools::screen(&app, at), ux_tools::screen(&app, at + Vec3::Z * 12.0));
    drag(&mut app, press, up, Modifiers::NONE, |_| {});
    assert!(form(&mut app).refusal().is_none());
    assert_ne!(form(&mut app).cage(), &cage, "the face is pulled");
}

/// The box Freeform starts from cannot be joined to this plate today. Finish still keeps it,
/// beside the plate, and says so.
#[test]
fn finish_keeps_a_shape_that_cannot_be_joined_to_the_part() {
    use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
    use soliddraft_assistant::{Caller, ToolHost};

    let mut doc = ribbon::blank();
    let rectangle = serde_json::json!({"shape":"rectangle","center":[0,0,0],"width":80,"height":50});
    for (tool, input) in [
        ("sketch", serde_json::json!({"plane":"top","shapes":[rectangle]})),
        ("extrude", serde_json::json!({"sketch":"Sketch1","depth":10,"flip":false})),
    ] {
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let result = tools.call(tool, input, &Caller::Mcp { client: "form test".into() });
        assert!(!result.is_error, "{tool}: {}", result.content);
    }
    let mut app = launch(doc, STANDARD);
    ribbon::run_command(&mut app, "freeform");
    settle(&mut app);
    let panel = ribbon::feature_panel(&app);
    ribbon::click_button(&mut app, "Finish", panel);
    settle(&mut app);
    assert!(app.state_mut().state.form().is_none(), "Finish closes the shape");
    let state = &app.state().state;
    assert_eq!(state.doc.features.last().unwrap().name, "Form1");
    assert_eq!(state.doc.model().live_bodies().len(), 2);
    assert_eq!(state.note.as_ref().expect("a note").text, soliddraft_app::document::KEPT_APART);
}
