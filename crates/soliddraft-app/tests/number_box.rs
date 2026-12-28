//! The number box: a tool's main value is typed at one spot in every bar, with the same keys.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Event, Key, Modifiers, Rect, Vec2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use ribbon::App;
use soliddraft_app::document::{FeatureKind, Selection};
use soliddraft_app::sketch::{ConstraintKind, DistanceKind, P2, PointRef};
use soliddraft_app::state::{DimEdit, EditorParams};

const SIZES: [Vec2; 2] = [vec2(1280.0, 720.0), vec2(1440.0, 900.0)];

fn press(app: &mut App, key: Key) {
    app.key_press(key);
    app.run_steps(4);
}

fn type_in(app: &mut App, text: &str) {
    app.event(Event::Text(text.into()));
    app.run_steps(4);
}

/// The number box in the bar over the view: where it is, and that it holds the keyboard with
/// its whole number selected.
fn number_box(app: &App, name: &str) -> Rect {
    let field = app.get_by_label(name);
    assert!(field.is_focused(), "{name} takes the keyboard when its tool opens");
    let id = app.ctx.memory(|m| m.focused()).unwrap();
    let selected = egui::text_edit::TextEditState::load(&app.ctx, id).and_then(|state| state.cursor.char_range());
    assert!(selected.is_some_and(|range| !range.is_empty()), "{name}: typing replaces the number");
    field.rect()
}

/// The sketch's box still holds what was typed, and says why it is not taken.
fn number_is_refused(app: &App, typed: &str) {
    let field = app.get_by_label("Dimension value");
    assert!(field.is_focused());
    assert_eq!(field.accesskit_node().value().as_deref(), Some(typed));
    assert!(ribbon::painted(app).iter().any(|p| p.text.starts_with("Enter a length")));
}

/// Opens Extrude on the sketch.
fn extrude(app: &mut App) {
    let id = app.state().state.doc.features[0].id;
    app.state_mut().state.doc.selection = Some(Selection::Feature(id));
    ribbon::run_command(app, "extrude");
    app.run_steps(6);
}

fn made(app: &App) -> f64 {
    assert!(app.state().state.editor.is_none(), "Enter accepted the form");
    match &app.state().state.doc.features.last().unwrap().kind {
        FeatureKind::Extrude(p) => {
            assert!(p.draft.is_none(), "Enter ticks no box");
            p.depth
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_number_is_typed_at_one_spot_with_the_same_keys() {
    let case = ribbon::case("number-box");
    let mut spots = Vec::new();
    for size in SIZES {
        let mut app = ribbon::app_at(ribbon::sketch(), size, 1.0);
        app.run_steps(6);
        case.run(&mut app, |app| {
            extrude(app);
            spots.push(number_box(app, "Depth number box").center());
            case.frame(app, &format!("extrude-{}", size.x));
            // Typing replaces the number, and Enter is OK.
            type_in(app, "25");
            press(app, Key::Enter);
            assert_eq!(made(app), 25.0);
            ribbon::run_command(app, "undo");
            app.run_steps(6);

            // The number may bring its unit, or be a sum. OK takes nothing else for it: neither
            // a part of what was typed nor the number from before.
            for (typed, depth) in [("1in", 25.4), ("10*3", 30.0)] {
                extrude(app);
                type_in(app, typed);
                press(app, Key::Enter);
                assert_eq!(made(app), depth, "{typed}");
                ribbon::run_command(app, "undo");
                app.run_steps(6);
            }
            extrude(app);
            type_in(app, "12z");
            let panel = ribbon::feature_panel(app);
            let ok = ribbon::control(app, "OK", panel).rect.center();
            ribbon::click_at(app, ok);
            app.run_steps(4);
            assert!(app.state().state.editor.is_some(), "OK waits for a number");
            assert!(ribbon::painted(app).iter().any(|p| p.text.starts_with("Enter a length")), "and says so");
            case.frame(app, &format!("no-number-{}", size.x));
            press(app, Key::Escape);
            assert!(app.state().state.editor.is_none());

            // Tab goes on past the panel's own Depth, to a tick box, where Enter is OK too.
            extrude(app);
            type_in(app, "12");
            press(app, Key::Tab);
            assert!(!app.get_by_label("Depth value").is_focused(), "the same value is not typed twice");
            press(app, Key::Enter);
            assert_eq!(made(app), 12.0);
            ribbon::run_command(app, "undo");
            app.run_steps(6);

            // Escape cancels at once, from the box.
            extrude(app);
            type_in(app, "40");
            press(app, Key::Escape);
            assert!(app.state().state.editor.is_none());
            assert_eq!(app.state().state.doc.features.len(), 1);

            // A sketch dimension is typed at the same spot.
            let id = app.state().state.doc.features[0].id;
            app.state_mut().state.push(soliddraft_app::state::AppAction::EditSketch(id));
            app.run_steps(6);
            let session = app.state_mut().state.sketch.as_mut().expect("the sketch is open");
            let line = session.sketch.drawn().find(|e| e.is_line()).expect("a line").id;
            let held = session.sketch.constraints.iter().find_map(|c| Some((c.id, c.value()?)));
            let (constraint, value) = held.unwrap_or_else(|| {
                let kind = ConstraintKind::Distance {
                    a: PointRef::new(line, 0),
                    b: PointRef::new(line, 1),
                    kind: DistanceKind::Aligned,
                    value: 60.0,
                    label: P2::new(30.0, -10.0),
                };
                (session.sketch.constrain(kind), 60.0)
            });
            session.dim_edit = Some(DimEdit::new(constraint, value));
            app.run_steps(4);
            spots.push(number_box(app, "Dimension value").center());
            case.frame(app, &format!("dimension-{}", size.x));
            type_in(app, "7x");
            press(app, Key::Enter);
            number_is_refused(app, "7x");
            app.key_press_modifiers(Modifiers::COMMAND, Key::A);
            type_in(app, "77");
            press(app, Key::Tab);
            assert!(app.get_by_label("Dimension value").is_focused(), "Tab stays with the one value");
            press(app, Key::Enter);
            let session = app.state().state.sketch.as_ref().expect("Enter leaves the sketch open");
            assert_eq!(session.sketch.constraint(constraint).and_then(|c| c.value()), Some(77.0));
        });
    }
    // The mate's box, which mate_by_picking.rs types in, is laid out by the same bar.
    // A long name in the box moves its digits inside it; the box itself, 208 wide, stays.
    let one = |spot: &egui::Pos2| (spot.y - spots[0].y).abs() < 2.0 && (spot.x - spots[0].x).abs() < 60.0;
    assert!(spots.iter().all(one), "one spot: {spots:?}");
}

/// Every feature form that has a main value shows it in the box and in the panel.
#[test]
fn a_form_and_its_number_box_hold_one_value() {
    let case = ribbon::case("number-box-forms");
    for (id, name, panel) in [
        ("fillet", "Radius number box", "Radius value"),
        ("chamfer", "Distance number box", "Distance value"),
        ("shell", "Thickness number box", "Wall thickness value"),
        ("draft", "Angle number box", "Angle value"),
        ("linear_pattern", "Spacing number box", "Spacing value"),
        ("reference_plane", "Offset number box", "Offset value"),
    ] {
        let mut app = ribbon::app_at(ribbon::plate(), SIZES[0], 1.0);
        app.run_steps(6);
        case.run(&mut app, |app| {
            ribbon::run_command(app, id);
            app.run_steps(6);
            number_box(app, name);
            type_in(app, "3");
            let held = app.get_by_label(panel).accesskit_node().value().unwrap_or_default();
            assert_eq!(held.parse::<f64>().ok(), Some(3.0), "{id}: the panel's field follows, {held:?}");
            app.key_press_modifiers(Modifiers::NONE, Key::Escape);
            app.run_steps(4);
            assert!(!matches!(
                app.state().state.editor.as_ref().map(|e| &e.params),
                Some(EditorParams::Fillet(_) | EditorParams::Shell(_))
            ));
        });
    }
}
