//! Real key presses through every tool: open it and type, go round with Tab, type what is no
//! number, Escape, pick and type, drag and type, Enter. The tools come from the command list
//! and the list of mates, so a new one with numbers and no number box fails here.

#[path = "support/ui.rs"]
mod ribbon;

use egui::accesskit::Role;
use egui::{Event, Id, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::{By, NodeT, Queryable};
use glam::{DVec3, Vec3};
use ribbon::App;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::commands;
use soliddraft_app::document::{Document, PlaneKind, Selection, SketchPlane};
use soliddraft_app::mates::{Family, MateAction};
use soliddraft_app::state::{AppAction, Tool};
use soliddraft_assembly::Placement;

/// Tools with numbers and none that comes first: they take a point, a direction or a path. A
/// freeform shape has a number box once something of it is pulled.
const NO_MAIN_VALUE: [&str; 9] =
    ["freeform", "sweep", "loft", "move_face", "split", "fill", "sketch_move", "sketch_copy", "sketch_mirror"];

fn focused(app: &App) -> Option<Id> {
    app.ctx.memory(|m| m.focused())
}

/// What the widget with the keyboard holds.
fn held(app: &App) -> String {
    let node = app.query_all(By::new()).find(|node| node.is_focused());
    node.and_then(|node| node.accesskit_node().value()).unwrap_or_default()
}

fn press(app: &mut App, modifiers: Modifiers, key: Key) {
    app.key_press_modifiers(modifiers, key);
    app.run_steps(4);
}

fn type_in(app: &mut App, text: &str) {
    app.event(Event::Text(text.into()));
    app.run_steps(4);
}

/// The number box, which has the keyboard with its whole number selected.
fn ready(app: &App) -> Result<Id, String> {
    let id = focused(app).ok_or("nothing has the keyboard")?;
    let at = app.ctx.read_response(id).ok_or("what had the keyboard is gone")?.rect.center();
    let bar = soliddraft_app::options_bar::shown_rect(&app.ctx).ok_or("there is no bar")?;
    let state = egui::text_edit::TextEditState::load(&app.ctx, id);
    let selected = state.and_then(|state| state.cursor.char_range()).map(|range| range.as_sorted_char_range());
    match selected {
        Some(range) if bar.contains(at) && range.start.0 == 0 && range.end.0 > 0 => Ok(id),
        _ => Err(format!("the keyboard is at {at:?} on {:?}, selected {selected:?}", held(app))),
    }
}

fn holds(app: &App, what: &str, number: f64) -> Result<(), String> {
    let text = held(app);
    let read = text.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f64>();
    if read == Ok(number) { Ok(()) } else { Err(format!("{what}: the box holds {text:?}, not {number}")) }
}

fn button(app: &mut App, pos: Pos2, pressed: bool) {
    app.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    app.run_steps(2);
}

struct Driven<'a> {
    open: &'a dyn Fn(&mut App),
    is_open: &'a dyn Fn(&App) -> bool,
    /// Where a pick is made, and where a drag starts.
    pick: &'a dyn Fn(&App) -> (Pos2, Pos2),
    /// A click finishes the tool: it places what was typed.
    placed: bool,
    /// Whether Enter did something the user can see.
    entered: &'a dyn Fn(&App) -> bool,
}

/// Every step of the table on one tool. Says which one went wrong.
fn drive(app: &mut App, tool: &Driven) -> Result<(), String> {
    let still = |app: &App, what: &str| {
        if (tool.is_open)(app) { Ok(()) } else { Err(format!("{what} closed the tool")) }
    };
    (tool.open)(app);
    let field = ready(app).map_err(|why| format!("opened: {why}"))?;
    type_in(app, "3");
    holds(app, "typed", 3.0)?;

    // Tab goes round the form, back to the box, and to nothing else.
    let mut stops = vec![field];
    loop {
        press(app, Modifiers::NONE, Key::Tab);
        still(app, "Tab")?;
        let at = focused(app).ok_or_else(|| format!("Tab {} loses the keyboard", stops.len()))?;
        if at == field {
            break;
        }
        if stops.contains(&at) {
            return Err(format!("Tab never comes back to the number box: {} stops", stops.len()));
        }
        stops.push(at);
    }
    holds(app, "once round", 3.0)?;
    press(app, Modifiers::SHIFT, Key::Tab);
    if focused(app) != stops.last().copied() {
        return Err("Shift+Tab goes elsewhere than Tab came from".into());
    }
    press(app, Modifiers::NONE, Key::Tab);
    ready(app).map_err(|why| format!("back in the box: {why}"))?;
    type_in(app, "2+2");
    press(app, Modifiers::NONE, Key::Tab);
    press(app, Modifiers::SHIFT, Key::Tab);
    // The box shows the sum's value, or the sum itself where the keyboard never left it.
    holds(app, "a sum", 4.0).or_else(|why| if held(app) == "2+2" { Ok(()) } else { Err(why) })?;

    // Text that is no number stays, says so, and counts for nothing.
    press(app, Modifiers::COMMAND, Key::A);
    type_in(app, "3x");
    for key in [Key::Tab, Key::Enter] {
        press(app, Modifiers::NONE, key);
        still(app, "Enter on no number")?;
        if focused(app) != Some(field) || held(app) != "3x" {
            return Err(format!("{key:?} on \"3x\" leaves {:?}", held(app)));
        }
        if !ribbon::painted(app).iter().any(|p| p.text.starts_with("Enter ")) {
            return Err(format!("{key:?} on \"3x\" says nothing"));
        }
    }
    press(app, Modifiers::NONE, Key::Escape);
    if (tool.is_open)(app) {
        return Err("Escape leaves the tool open".into());
    }

    // The keyboard comes back after a pick and after a drag.
    (tool.open)(app);
    let (pick, from) = (tool.pick)(app);
    ribbon::click_at(app, pick);
    app.run_steps(8);
    if tool.placed && !(tool.is_open)(app) {
        return Ok(());
    }
    still(app, "a pick")?;
    ready(app).map_err(|why| format!("after a pick: {why}"))?;
    type_in(app, "5");
    holds(app, "picked and typed", 5.0)?;
    app.hover_at(from);
    app.run_steps(3);
    button(app, from, true);
    for step in 1..=6 {
        app.event(Event::PointerMoved(from + vec2(8.0, 5.0) * step as f32));
        app.run_steps(2);
    }
    button(app, from + vec2(48.0, 30.0), false);
    app.run_steps(8);
    still(app, "a drag")?;
    ready(app).map_err(|why| format!("after a drag: {why}"))?;
    type_in(app, "6");
    holds(app, "dragged and typed", 6.0)?;
    press(app, Modifiers::NONE, Key::Enter);
    app.run_steps(20);
    if (tool.entered)(app) { Ok(()) } else { Err("Enter does nothing".into()) }
}

/// Whether the open tool's details take a number.
fn has_numbers(app: &mut App) -> bool {
    ribbon::open_options(app);
    app.query_all(By::new().role(Role::SpinButton)).next().is_some()
}

/// The plate, and on it a sketch no feature uses.
fn part() -> Document {
    let mut doc = ribbon::plate();
    let sketch = ribbon::sketch();
    let drawing = sketch.features[0].sketch().unwrap().sketch.clone();
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let id = doc.apply(soliddraft_app::document::Command::AddSketch { plane }).unwrap().unwrap();
    doc.apply(soliddraft_app::document::Command::EditSketch { id, sketch: drawing }).unwrap();
    doc
}

fn on_screen(app: &App, world: Vec3) -> Pos2 {
    let view = &app.state().state.viewport;
    view.camera.project(world, view.rect).expect("in view")
}

/// A corner of the view with nothing under it.
fn beside(app: &App) -> Pos2 {
    app.state().state.viewport.rect.left_bottom() + vec2(60.0, -110.0)
}

fn report(driven: &[String], failed: &[String]) {
    println!("driven: {driven:?}");
    assert!(failed.is_empty(), "{} of {} tools:\n{}", failed.len(), driven.len(), failed.join("\n"));
}

#[test]
fn every_feature_is_typed_with_the_same_keys() {
    let case = ribbon::case("tool-keys-features");
    let (mut driven, mut failed, mut plain) = (Vec::new(), Vec::new(), Vec::new());
    let mut app = ribbon::app_unrendered(part(), vec2(1440.0, 900.0), 1.0);
    app.run_steps(6);
    let feature =
        |action: &AppAction| matches!(action, AppAction::Profile(_) | AppAction::Body(_) | AppAction::Hole(_));
    let state = &app.state().state;
    let ids: Vec<&str> = commands::all()
        .iter()
        .filter(|c| c.in_app() && c.action_now(state).as_ref().is_some_and(feature))
        .map(|c| c.id)
        .collect();
    for id in ids {
        let mut app = ribbon::app_unrendered(part(), vec2(1440.0, 900.0), 1.0);
        app.run_steps(6);
        let state = &app.state().state;
        let sketch = Selection::Feature(state.doc.features[1].id);
        let top = state.doc.faces.iter().max_by(|a, b| a.centroid.z.total_cmp(&b.centroid.z)).unwrap().id;
        let edge = state.doc.edges.iter().max_by(|a, b| a.midpoint.z.total_cmp(&b.midpoint.z)).unwrap().id;
        let picks = [Some(sketch), None, Some(Selection::Face(top)), Some(Selection::Edge(edge))];
        case.run(&mut app, |app| {
            let open = |app: &mut App, pick: Option<Selection>| {
                app.state_mut().state.editor = None;
                app.state_mut().state.doc.selection = pick;
                app.run_steps(2);
                ribbon::run_command(app, id);
                app.run_steps(6);
            };
            let is_open = |app: &App| app.state().state.editor.is_some();
            // The selection that gives the form its number, if one does.
            let boxed = picks.into_iter().find(|pick| {
                open(app, *pick);
                ready(app).is_ok()
            });
            let Some(pick) = boxed else {
                let numbers = picks.into_iter().any(|pick| {
                    open(app, pick);
                    is_open(app) && has_numbers(app)
                });
                if numbers && !NO_MAIN_VALUE.contains(&id) {
                    failed.push(format!("{id}: it has numbers and no number box"));
                }
                plain.push(id);
                return;
            };
            app.state_mut().state.editor = None;
            driven.push(id.to_owned());
            let tool = Driven {
                open: &|app| open(app, pick),
                is_open: &is_open,
                pick: &|app| (on_screen(app, Vec3::new(10.0, 5.0, 20.0)), beside(app)),
                placed: false,
                entered: &|app| {
                    let state = &app.state().state;
                    let refused = |e: &soliddraft_app::state::FeatureEditor| {
                        e.refusal().is_some() || e.error.is_some() || e.feedback.pick.is_some()
                    };
                    state.editor.as_ref().is_none_or(refused) || state.note.is_some()
                },
            };
            if let Err(why) = drive(app, &tool) {
                case.frame(app, id);
                failed.push(format!("{id}: {why}"));
            }
        });
    }
    println!("without a number box: {plain:?}");
    assert!(driven.len() >= 20, "{driven:?}");
    report(&driven, &failed);
}

#[test]
fn every_sketch_tool_is_typed_with_the_same_keys() {
    let case = ribbon::case("tool-keys-sketch");
    let (mut driven, mut failed) = (Vec::new(), Vec::new());
    let mut app = ribbon::app_unrendered(ribbon::sketch(), vec2(1440.0, 900.0), 1.0);
    app.run_steps(6);
    let state = &app.state().state;
    let tools: Vec<(&str, Tool)> = commands::all()
        .iter()
        .filter(|c| c.in_app())
        .filter_map(|c| match c.action_now(state) {
            Some(AppAction::SketchTool(tool)) if tool != Tool::Select => Some((c.id, tool)),
            _ => None,
        })
        .collect();
    assert!(tools.len() > 30, "{tools:?}");
    for (id, tool) in tools {
        let mut app = ribbon::app_unrendered(ribbon::sketch(), vec2(1440.0, 900.0), 1.0);
        case.run(&mut app, |app| {
            let sketch = app.state().state.doc.features[0].id;
            let open = |app: &mut App| {
                if !app.state().state.in_sketch() {
                    app.state_mut().state.push(AppAction::EditSketch(sketch));
                    app.run_steps(40);
                }
                ribbon::run_command(app, id);
                app.run_steps(6);
            };
            let is_open = |app: &App| app.state().state.sketch.as_ref().is_some_and(|s| s.tool == tool);
            open(app);
            if ready(app).is_err() && (NO_MAIN_VALUE.contains(&id) || !has_numbers(app)) {
                return;
            }
            press(app, Modifiers::NONE, Key::Escape);
            driven.push(id.to_owned());
            let steps = Driven {
                open: &open,
                is_open: &is_open,
                pick: &|app| (on_screen(app, Vec3::new(30.0, 20.0, 0.0)), beside(app)),
                placed: id == "sketch_text",
                entered: &|app| app.state().state.in_sketch(),
            };
            if let Err(why) = drive(app, &steps) {
                case.frame(app, id);
                failed.push(format!("{id}: {why}"));
            }
        });
    }
    assert!(driven.len() >= 9, "{driven:?}");
    report(&driven, &failed);
}

/// The plate twice, the second beside the first.
fn assembly(app: &mut App, file: std::path::PathBuf) {
    let act = |app: &mut App, action| {
        app.state_mut().state.push(AppAction::Assembly(action));
        app.run_steps(4);
    };
    ribbon::render_steps::set_eager(app, true);
    act(app, AssemblyAction::New);
    act(app, AssemblyAction::Insert(Some(vec![file.clone(), file])));
    ribbon::until(app, "the parts to load", |app| {
        let session = app.state().state.assembly.session.as_ref();
        session.is_some_and(|s| !s.doc.is_loading() && s.components().len() == 2)
    });
    let s = app.state().state.assembly.session.as_ref().unwrap();
    let second = s.doc.table().path(s.components()[1]);
    act(app, AssemblyAction::Place(second, Placement::translation(DVec3::new(75.0, 0.0, 30.0))));
    act(app, AssemblyAction::ZoomFit);
    app.run_steps(40);
}

fn in_assembly(app: &App, world: Vec3) -> Pos2 {
    let view = &app.state().state.assembly.session.as_ref().unwrap().viewport;
    view.camera.project(world, view.rect).expect("in view")
}

/// These hold parts to each other and take no number.
const HELD: [&str; 9] =
    ["Cam", "Coincident", "Concentric", "Lock", "Parallel", "Perpendicular", "Symmetric", "Tangent", "UniversalJoint"];

/// One of four shares of the mates: all of them in one window take ten minutes on a slow machine.
fn mates_are_typed_with_the_same_keys(share: usize) {
    use soliddraft_app::mates::{SlotMode, WidthMode};
    let both = |family| [(family, false), (family, true)];
    let by_percent = |family| matches!(family, Family::Width | Family::Slot | Family::Path);
    let kinds = Family::ALL.into_iter().flat_map(both).filter(|(family, percent)| !percent || by_percent(*family));
    let case = ribbon::case(&format!("tool-keys-mates-{share}"));
    let file = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &file).unwrap();
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1440.0, 900.0), 1.0);
    let (mut driven, mut failed) = (Vec::new(), Vec::new());
    case.run(&mut app, |app| {
        assembly(app, file);
        for (family, percent) in kinds.skip(share).step_by(4) {
            let act = |app: &mut App, action| {
                app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Mate(action)));
                app.run_steps(4);
            };
            let is_open = |app: &App| app.state().state.assembly.mate.open;
            let close = |app: &mut App| {
                if is_open(app) {
                    act(app, MateAction::Clear);
                    act(app, MateAction::Toggle);
                }
            };
            let open = |app: &mut App| {
                close(app);
                act(app, MateAction::Toggle);
                act(app, MateAction::Clear);
                let mate = &mut app.state_mut().state.assembly.mate;
                mate.hinge_limits = true;
                (mate.width_mode, mate.slot_mode) = match percent {
                    true => (WidthMode::Percent, SlotMode::Percent),
                    false => (WidthMode::Dimension, SlotMode::Distance),
                };
                act(app, MateAction::Choose(family));
                app.run_steps(4);
            };
            open(app);
            let name = format!("{family:?}{}", if percent { " by percent" } else { "" });
            let takes_none = ready(app).is_err();
            assert_eq!(takes_none, HELD.contains(&name.as_str()), "{name} takes no number: {takes_none}");
            if takes_none {
                continue;
            }
            driven.push(name.clone());
            close(app);
            let tool = Driven {
                open: &open,
                is_open: &is_open,
                pick: &|app| {
                    let view = app.state().state.assembly.session.as_ref().unwrap().viewport.rect;
                    (in_assembly(app, Vec3::new(5.0, 5.0, 20.0)), view.left_bottom() + vec2(60.0, -110.0))
                },
                placed: false,
                entered: &|app| {
                    let state = &app.state().state;
                    state.assembly.mate.error.is_some() || state.note.is_some()
                },
            };
            if let Err(why) = drive(app, &tool) {
                case.frame(app, &name.replace(' ', "-"));
                failed.push(format!("{name}: {why}"));
            }
            close(app);
        }
    });
    report(&driven, &failed);
}

#[test]
fn the_first_mates_are_typed_with_the_same_keys() {
    mates_are_typed_with_the_same_keys(0);
}

#[test]
fn the_second_mates_are_typed_with_the_same_keys() {
    mates_are_typed_with_the_same_keys(1);
}

#[test]
fn the_third_mates_are_typed_with_the_same_keys() {
    mates_are_typed_with_the_same_keys(2);
}

#[test]
fn the_last_mates_are_typed_with_the_same_keys() {
    mates_are_typed_with_the_same_keys(3);
}

/// Both picks of a mate that takes a number say which part they are on.
#[test]
fn mate_picks_keep_their_part_names_beside_the_number_box() {
    let case = ribbon::case("tool-keys-pick-names");
    let file = case.path("block.dwprt");
    soliddraft_app::file::save(&mut ribbon::plate(), &file).unwrap();
    // A narrower bar holds them whole under More.
    for width in [1440.0, 1920.0] {
        let mut app = ribbon::app_at(ribbon::blank(), vec2(width, 900.0), 1.0);
        case.run(&mut app, |app| {
            assembly(app, file.clone());
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Mate(MateAction::Toggle)));
            app.run_steps(4);
            for face in [Vec3::new(5.0, 5.0, 20.0), Vec3::new(80.0, 5.0, 50.0)] {
                let at = in_assembly(app, face);
                ribbon::click_at(app, at);
                app.run_steps(12);
            }
            let choose = MateAction::Choose(Family::Distance);
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Mate(choose)));
            app.run_steps(8);
            let s = app.state().state.assembly.session.as_ref().unwrap();
            let labels: Vec<String> = s.components().iter().map(|row| s.doc.listed_label(*row)).collect();
            let bar = soliddraft_app::options_bar::shown_rect(&app.ctx).unwrap();
            let words: Vec<String> = ribbon::painted_in(app, bar).into_iter().map(|p| p.text).collect();
            case.frame(app, &format!("picks-{width}"));
            for label in &labels {
                assert!(words.iter().any(|w| w.starts_with(label.as_str())), "{width}: {label} is not in {words:?}");
            }
        });
    }
}
