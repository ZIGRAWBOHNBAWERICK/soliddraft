//! What the window says and offers, driven by pointer and keyboard on a part, an assembly and
//! a drawing: nothing waits for work to come, a refusal says what cannot be done and what to
//! do instead, a message too long for the bar opens whole on a click, and the messages before
//! it can be read again. Frames of every step stay in the case's folder at both laptop
//! widths, light and dark.

#[path = "support/ui.rs"]
mod ribbon;
#[path = "support/ux_tools.rs"]
mod ux_tools;

use egui::{Key, PointerButton, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable, by};
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::drawing::{DrawingAction, DrawingSel, DrawingTool};
use soliddraft_app::state::AppAction;
use soliddraft_app::theme::Mode;
use soliddraft_app::viewport::render::DisplayMode;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_drawing::{HiddenLines, ViewId};
use ux_tools::{Case, Look, launch, settle};

/// The laptop widths people work at, light and dark.
const LOOKS: [(&str, Look); 4] = [
    ("1280-light", Look { size: vec2(1280.0, 800.0), pixels_per_point: 1.0, theme: Some(Mode::Light) }),
    ("1280-dark", Look { size: vec2(1280.0, 800.0), pixels_per_point: 1.0, theme: Some(Mode::Dark) }),
    ("1440-light", Look { size: vec2(1440.0, 900.0), pixels_per_point: 1.0, theme: Some(Mode::Light) }),
    ("1440-dark", Look { size: vec2(1440.0, 900.0), pixels_per_point: 1.0, theme: Some(Mode::Dark) }),
];

fn block(doc: &mut Document, width: f64, height: f64, depth: f64) {
    let params = ExtrudeParams { profile: ProfileKind::Rectangle { width, height }, depth, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
}

/// A plate and, as a second body, a post through it.
fn two_bodies() -> Document {
    let mut doc = Document::new("Two bodies", soliddraft_app::startup::kernel());
    block(&mut doc, 80.0, 50.0, 10.0);
    doc.new_body();
    block(&mut doc, 16.0, 16.0, 40.0);
    doc
}

fn tool(app: &mut App, name: &str, input: Value) -> Value {
    let caller = Caller::Mcp { client: "plain-messages".into() };
    let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, input, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap_or(Value::Null)
}

fn click(app: &mut App, label: &str) {
    let node = app.query_all_by_label(label).last().unwrap_or_else(|| panic!("no {label}"));
    node.scroll_to_me();
    app.run_steps(16);
    let rect = app.query_all_by_label(label).last().unwrap().rect();
    ribbon::click_at(app, rect.center());
    settle(app);
}

/// Everything the window says: labels keep their words in the value.
fn texts(app: &App) -> Vec<String> {
    app.query_all(by()).flat_map(|n| [n.accesskit_node().label(), n.accesskit_node().value()]).flatten().collect()
}

fn says(app: &App, words: &str) -> bool {
    texts(app).iter().any(|text| text.contains(words))
}

/// No text on screen puts anything off, and none shows a code or an id.
fn plain(app: &App, place: &str) {
    for text in texts(app).into_iter().chain(ribbon::painted(app).into_iter().map(|p| p.text)) {
        let lower = text.to_lowercase();
        for word in ["coming soon", "(soon)", "unsupported_", "face#", "edge#", "recipe digest", "pinned rev"] {
            assert!(!lower.contains(word), "{place} says {text:?}");
        }
    }
}

fn status(app: &App) -> Rect {
    app.get_by_label("Status details").rect()
}

#[test]
fn a_part_says_what_to_do_and_offers_only_what_works() {
    for (name, look) in LOOKS {
        let mut case = Case::new(&format!("plain-messages/part-{name}"));
        let mut app = launch(two_bodies(), look);
        case.run(&mut app, |case, app| {
            app.set_render_every_step(true);
            // A refusal from the command line: too long for the bar at 1280.
            ribbon::type_command(app, "make_drawing");
            case.frame(app, "refusal-on-the-bar");
            const REFUSAL: &str =
                "Only one body can be drawn at a time and this part has several, so combine them first.";
            let at = status(app).center();
            ribbon::click_at(app, at);
            app.run_steps(6);
            assert!(says(app, REFUSAL), "a click opens the whole message");
            case.frame(app, "refusal-opened");
            app.key_press(Key::Escape);
            app.run_steps(6);
            // The next message does not lose the one before it.
            ribbon::type_command(app, "undo");
            let at = status(app).center();
            ribbon::click_at(app, at);
            app.run_steps(6);
            assert!(says(app, "Last messages") && says(app, REFUSAL), "{:?}", texts(app));
            case.frame(app, "last-messages");
            plain(app, "the status details");
            app.key_press(Key::Escape);
            app.run_steps(4);
            ribbon::type_command(app, "redo");
            settle(app);

            // Every display style in the view bar works.
            click(app, "Display style");
            plain(app, "the display styles");
            case.frame(app, "display-styles");
            click(app, "Hidden edges");
            assert_eq!(app.state().state.viewport.display, DisplayMode::HiddenEdges);
            app.key_press(Key::Escape);
            settle(app);
            case.frame(app, "hidden-edges");

            // Right-click a body: Isolate hides the other and offers all of them back.
            let post = {
                let state = &app.state().state;
                state.viewport.camera.project(glam::Vec3::new(0.0, 0.0, 40.0), state.viewport.rect).unwrap()
            };
            let shown = |app: &App| {
                let doc = &app.state().state.doc;
                let kept = |key: u32| doc.view_choice(soliddraft_app::document::ViewItem::Body(key)) != Some(false);
                doc.model().live_bodies().into_iter().map(|(key, _)| kept(key)).collect::<Vec<_>>()
            };
            for (entry, after) in [("Isolate", vec![false, true]), ("Show all bodies", vec![true, true])] {
                ribbon::render_steps::await_pick(app, post);
                for pressed in [true, false] {
                    let button = PointerButton::Secondary;
                    app.event(egui::Event::PointerButton { pos: post, button, pressed, modifiers: Default::default() });
                    app.step();
                }
                app.run_steps(4);
                let more = app.get_by_label("Right-click menu").get_by_label("More body actions").rect().center();
                app.hover_at(more);
                app.run_steps(8);
                plain(app, "the body menu");
                case.frame(app, &format!("menu-{entry}"));
                click(app, entry);
                assert_eq!(shown(app), after, "{entry}");
                case.frame(app, &format!("after-{entry}"));
            }

            // Preferences lists only categories that have a page.
            ribbon::type_command(app, "settings");
            app.run_steps(4);
            for page in ["Mouse", "Orbit and zoom", "Shortcuts", "Graphics"] {
                click(app, page);
                if page == "Mouse" {
                    click(app, "SOLIDWORKS");
                }
                plain(app, page);
                case.frame(app, &format!("preferences-{page}"));
            }
            click(app, "Cancel");
        });
    }
}

/// Isolate and Show all bodies are one step each under a display state too, however many
/// bodies the part has, and saving one that draws hidden edges says the format it needs.
#[test]
fn isolating_a_body_of_a_display_state_is_one_step() {
    use soliddraft_document::display_state::{DisplayScope, DisplayState};
    let mut doc = two_bodies();
    for _ in 0..3 {
        doc.new_body();
        block(&mut doc, 8.0, 8.0, 60.0);
    }
    let state = DisplayState::new("Inspection".into(), DisplayScope::All, DisplayMode::HiddenEdges);
    let mut states = doc.display_states().clone();
    let id = state.id.clone();
    states.put(state).unwrap();
    states.select(None, Some(id)).unwrap();
    doc.change_display_states(states).unwrap();
    let mut app = launch(doc, LOOKS[0].1);
    settle(&mut app);
    let hidden = |app: &App| app.state().state.doc.display_state().unwrap().view.hidden.len();
    let depth = |app: &App| app.state().state.doc.undo_depth();
    let before = depth(&app);
    app.state_mut().state.push(AppAction::IsolateBody);
    settle(&mut app);
    assert_eq!((hidden(&app), depth(&app)), (4, before + 1));
    app.state_mut().state.push(AppAction::ShowAllBodies);
    settle(&mut app);
    assert_eq!((hidden(&app), depth(&app)), (0, before + 2));
    tool(&mut app, "undo", json!({}));
    settle(&mut app);
    assert_eq!(hidden(&app), 4, "one undo hides them all again");
    tool(&mut app, "undo", json!({}));
    settle(&mut app);
    assert_eq!(hidden(&app), 0, "one undo shows them all again");
}

#[test]
fn an_assembly_has_no_empty_panes_and_shows_its_hidden_edges() {
    for (name, look) in LOOKS {
        let mut case = Case::new(&format!("plain-messages/assembly-{name}"));
        let mut app = launch(ribbon::plate(), look);
        case.run(&mut app, |case, app| {
            app.set_render_every_step(true);
            let dir = case.dir.clone();
            tool(app, "save_as", json!({ "path": dir.join("plate.dwprt") }));
            tool(app, "make_assembly", json!({}));
            tool(app, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
            let placement = json!({ "translation": [0, 0, 60], "rotation": [0, 0, 0, 1] });
            tool(app, "insert_component", json!({ "paths": [dir.join("plate.dwprt")], "placement": placement }));
            for action in [AssemblyAction::Show, AssemblyAction::ZoomFit] {
                app.state_mut().state.push(AppAction::Assembly(action));
            }
            app.run_steps(8);
            while app.state().state.assembly.session.as_ref().unwrap().doc.is_loading() {
                app.run_steps(4);
            }
            settle(app);
            for part_only in ["History", "Section view", "All dimensions"] {
                assert!(app.query_all_by_label(part_only).next().is_none(), "{part_only} belongs to a part");
            }
            plain(app, "the assembly");
            case.frame(app, "assembly");
            click(app, "Display style");
            click(app, "Hidden edges");
            app.key_press(Key::Escape);
            settle(app);
            case.frame(app, "assembly-hidden-edges");
        });
    }
}

#[test]
fn a_drawing_view_can_be_wire_or_cut_faces_only() {
    for (name, look) in LOOKS {
        let mut case = Case::new(&format!("plain-messages/drawing-{name}"));
        let mut app = launch(ribbon::plate(), look);
        case.run(&mut app, |case, app| {
            let face = tool(app, "model_summary", json!({}))["features"][0]["name"].as_str().unwrap().to_owned();
            tool(app, "hole", json!({ "face": format!("{face} · End cap"), "points": [[0, 0, 20]], "diameter": 8 }));
            let made = tool(app, "make_drawing", json!({ "template": "iso-a3" }));
            settle(app);
            let front = made["drawing"]["sheets"][0]["views"][0]["name"].as_str().unwrap_or("Front view").to_owned();
            tool(
                app,
                "drawing_section",
                json!({ "view": front, "through": [0, 0, 10], "direction": "vertical", "flip": false }),
            );
            settle(app);
            let section = |app: &App| {
                let sheet = app.state().state.drawing.session.as_ref().unwrap().sheet().clone();
                sheet.views.into_iter().find(|v| v.letter().is_some()).expect("a section")
            };
            let id: ViewId = section(app).id;
            let ink = |app: &App| {
                let doc = &app.state().state.drawing.session.as_ref().unwrap().doc;
                let list = soliddraft_drawing::display::layout_sheet(&doc.drawing, 0);
                let owned = |i: &&soliddraft_drawing::display::Item| match i {
                    soliddraft_drawing::display::Item::Path(p) => {
                        matches!(p.owner, soliddraft_drawing::display::Owner::Curve(view, _) if view == id)
                    }
                    _ => false,
                };
                list.items.iter().filter(owned).count()
            };
            app.state_mut().state.push(AppAction::Drawing(DrawingAction::Select(Some(DrawingSel::View(id)))));
            settle(app);
            ribbon::show_pane(app, soliddraft_app::panels::Pane::Props);
            settle(app);
            plain(app, "the section's panel");
            let whole = ink(app);
            case.frame(app, "section");
            click(app, "Wireframe");
            assert_eq!(section(app).display.hidden, HiddenLines::Wireframe);
            assert!(ink(app) >= whole);
            case.frame(app, "section-wireframe");
            click(app, "Cut faces only");
            assert!(section(app).display.cut_only);
            assert!(ink(app) < whole, "only the outlines of the cut faces are left");
            case.frame(app, "section-cut-faces");
            tool(app, "undo", json!({}));
            assert!(!section(app).display.cut_only, "the change is one undo step");

            // Redrawing the cutting line takes the choice made in its panel, in one step.
            let redraw = DrawingTool::Section { replace: Some(id) };
            app.state_mut().state.push(AppAction::Drawing(DrawingAction::SetTool(redraw)));
            settle(app);
            click(app, "Slice (cut faces only)");
            let depth = |app: &App| app.state().state.drawing.session.as_ref().unwrap().doc.undo_depth();
            let before = depth(app);
            let parent = section(app).parent().expect("a section has a parent");
            for z in [10.0, 0.0] {
                let session = app.state().state.drawing.session.as_ref().unwrap();
                let at = session.screen_of_model(parent, soliddraft_kernel_api::Vec3::new(6.0, 0.0, z)).unwrap();
                ribbon::click_at(app, at);
                settle(app);
            }
            assert!(section(app).display.cut_only, "the redrawn section is a slice");
            assert_eq!(depth(app), before + 1);
            case.frame(app, "section-redrawn-as-slice");
        });
    }
}
