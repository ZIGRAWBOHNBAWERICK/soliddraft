//! Work is not dropped or hidden on the way to something else: a part keeps its body when New
//! part leaves it mid-sketch, a drawing with unsaved changes is replaced only after an answer,
//! a kept part is asked about at quit, and what the user asks for comes to the front.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Modifiers, Rect};
use egui_kittest::kittest::Queryable;
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::document::{Command, FeatureStatus};
use soliddraft_app::drawing::DrawingAction;
use soliddraft_app::state::AppAction;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

fn tool(app: &mut App, name: &str, input: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, input, &caller);
    app.run_steps(6);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap_or(Value::String(out.content))
}

fn run(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    app.run_steps(20);
}

fn blank() -> App {
    ribbon::app(soliddraft_app::startup::new_document())
}

/// A 60 by 40 by 10 plate, drawn and extruded.
fn plate(app: &mut App) {
    let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 40 });
    tool(app, "sketch", json!({ "plane": "top", "shapes": [square] }));
    tool(app, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
}

fn title(app: &App) -> String {
    let state = app.state();
    soliddraft_app::tabs::list(&state.state)[0].title.clone()
}

fn asked(app: &App) -> bool {
    app.query_by_label("Discard").is_some()
}

/// Answers the unsaved-changes question, its button told from the top bar's Save by sitting
/// on the question's row.
fn answer(app: &mut App, label: &str) {
    let row = app.get_by_label("Discard").rect().center().y;
    let button: Rect = app
        .get_all_by_role_and_label(egui::accesskit::Role::Button, label)
        .map(|n| n.rect())
        .find(|r| (r.center().y - row).abs() < 2.0)
        .unwrap_or_else(|| panic!("no {label} beside Discard"));
    ribbon::click_at(app, button.center());
    app.run_steps(20);
}

fn sheet(app: &App) -> String {
    app.state().state.drawing.session.as_ref().expect("a drawing").doc.drawing.sheets[0].name.clone()
}

/// An edit to the open drawing that no file has.
fn edit_drawing(app: &mut App) {
    let session = app.state_mut().state.drawing.session.as_mut().expect("a drawing");
    session.doc.drawing.sheets[0].name = "Unsaved edit".into();
    session.doc.dirty = true;
}

#[test]
fn new_part_leaves_the_old_one_whole_whatever_was_open_on_it() {
    let case = ribbon::case("unsaved-new-part");
    for open in ["sketch", "form"] {
        let mut app = blank();
        case.run(&mut app, |app| {
            plate(app);
            let (sketch, extrude) = (app.state().state.doc.features[0].id, app.state().state.doc.features[1].id);
            let name = title(app);
            let ortho = app.state().state.viewport.camera.orthographic;
            if open == "sketch" {
                run(app, AppAction::EditSketch(sketch));
            } else {
                run(app, AppAction::Editor(soliddraft_app::app::EditorAction::EditFeature(extrude)));
            }
            app.key_press_modifiers(Modifiers::COMMAND, Key::N);
            app.run_steps(30);
            assert_eq!(app.state().state.tabs.parts().count() + 1, 2);
            app.get_by_label(&name).click();
            app.run_steps(40);
            let state = &app.state().state;
            assert!(state.doc.display_body().is_some(), "{open}: the body is there");
            assert!(state.doc.features.iter().all(|f| f.status == FeatureStatus::Ok), "{open}");
            assert_eq!(state.viewport.camera.orthographic, ortho, "{open}");
            assert!(state.sketch.is_none() && state.editor.is_none(), "{open}");
        });
    }
}

/// The same file goes to its tab, whichever way it is handed over, and a new drawing takes a tab beside.
#[test]
fn no_drawing_takes_the_place_of_one_with_unsaved_changes() {
    let case = ribbon::case("unsaved-drawing");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        tool(app, "save", json!({ "path": case.path("plate.dwprt") }));
        run(app, AppAction::Drawing(DrawingAction::MakeDrawing));
        run(app, AppAction::Drawing(DrawingAction::CreateDrawing));
        let file = case.path("plate.dwdrw");
        run(app, AppAction::Drawing(DrawingAction::Save(Some(file.clone()))));
        let bytes = std::fs::read(&file).expect("the drawing is saved");
        edit_drawing(app);
        let open = |app: &App| soliddraft_app::tabs::list(&app.state().state).len();
        let before = open(app);
        for way in [AppAction::OpenBytes { name: "other.dwdrw".into(), bytes }, AppAction::Open(Some(file.clone()))] {
            run(app, way);
            assert_eq!((open(app), sheet(app).as_str()), (before, "Unsaved edit"));
            let note = app.state().state.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
            assert_eq!(note, "plate.dwdrw is open already, with changes that are not saved");
        }
        run(app, AppAction::Drawing(DrawingAction::MakeDrawing));
        run(app, AppAction::Drawing(DrawingAction::CreateDrawing));
        assert!(!asked(app));
        assert_eq!(open(app), before + 1);
        assert_ne!(sheet(app), "Unsaved edit");
    });
}

#[test]
fn opening_a_component_shows_the_open_part_with_its_unsaved_edit() {
    let case = ribbon::case("unsaved-component");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        let part = case.path("plate.dwprt");
        tool(app, "save", json!({ "path": part }));
        tool(app, "make_assembly", json!({}));
        let placed = tool(app, "insert_component", json!({ "paths": [part] }));
        let path: soliddraft_assembly::OccurrencePath = placed["inserted"].as_str().unwrap().parse().unwrap();
        let id = app.state().state.doc.features[1].id;
        app.state_mut().state.doc.apply(Command::Rename { id, name: "Edited".into() }).unwrap();
        for action in [AppAction::Open(Some(part.clone())), AppAction::OpenComponentPart(path)] {
            run(app, action);
            assert_eq!(app.state().state.tabs.parts().count(), 0, "it has one tab");
            assert!(app.state().state.doc.dirty && !app.state().state.assembly.is_active());
        }
    });
}

#[test]
fn an_uploaded_part_comes_in_front_of_a_drawing() {
    let case = ribbon::case("unsaved-upload");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        let part = case.path("plate.dwprt");
        tool(app, "save", json!({ "path": part }));
        run(app, AppAction::Drawing(DrawingAction::MakeDrawing));
        run(app, AppAction::Drawing(DrawingAction::CreateDrawing));
        assert!(app.state().state.drawing.is_active());
        let bytes = std::fs::read(&part).unwrap();
        run(app, AppAction::OpenBytes { name: "other.dwprt".into(), bytes });
        assert!(!app.state().state.drawing.is_active(), "the part is what was asked for");
    });
}

#[test]
fn discarding_the_last_part_tab_drops_the_part_beside_an_assembly() {
    let case = ribbon::case("unsaved-last-tab");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        run(app, AppAction::Assembly(AssemblyAction::New));
        let name = title(app);
        app.get_by_label(&format!("Close {name}")).click();
        app.run_steps(10);
        answer(app, "Discard");
        assert!(app.state().state.doc.features.is_empty(), "what was discarded is gone");
        assert!(app.query_by_label(&format!("Close {name}")).is_none(), "and so is its tab");
        run(app, AppAction::NewPart);
        assert_eq!(app.state().state.tabs.parts().count() + 1, 1, "no tab keeps the discarded part");
    });
}

/// Closes the window, and says whether it stays open to ask about unsaved work.
fn asked_at_quit(app: &mut App) -> bool {
    let root = egui::ViewportId::ROOT;
    app.input_mut().viewports.entry(root).or_default().events.push(egui::ViewportEvent::Close);
    app.step();
    let stays = app.output().viewport_output[&root].commands.contains(&egui::ViewportCommand::CancelClose);
    app.input_mut().viewports.entry(root).or_default().events.clear();
    app.run_steps(10);
    stays && asked(app)
}

#[test]
fn quitting_asks_about_a_part_waiting_in_its_tab() {
    let case = ribbon::case("unsaved-quit");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        run(app, AppAction::NewPart);
        assert!(asked_at_quit(app), "the kept part is asked about");
    });
}

#[test]
fn quitting_asks_about_a_drawing_that_was_not_saved() {
    let case = ribbon::case("unsaved-quit-drawing");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        tool(app, "save", json!({ "path": case.path("plate.dwprt") }));
        assert!(!asked_at_quit(app), "a saved part needs no question");
        run(app, AppAction::Drawing(DrawingAction::MakeDrawing));
        run(app, AppAction::Drawing(DrawingAction::CreateDrawing));
        assert!(asked_at_quit(app), "the drawing is asked about");
    });
}

#[test]
fn a_rows_status_mark_has_one_tooltip() {
    let case = ribbon::case("unsaved-status-mark");
    let mut app = blank();
    case.run(&mut app, |app| {
        plate(app);
        let extrude = app.state().state.doc.features[1].id;
        let name = "A very long name for the base plate of the bracket";
        app.state_mut().state.doc.apply(Command::Rename { id: extrude, name: name.into() }).unwrap();
        app.state_mut().state.show_tree(true);
        run(app, AppAction::Command(Command::Rollback(Some(1))));
        let texts = |app: &App| ribbon::painted(app).iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        let mut before = texts(app);
        let mark = app.get_by_label_contains("status: Inactive").rect();
        app.hover_at(mark.center());
        app.run_steps(120);
        let mut appeared = texts(app);
        appeared.retain(|t| match before.iter().position(|b| b == t) {
            Some(i) => {
                before.remove(i);
                false
            }
            None => true,
        });
        assert_eq!(appeared, ["Inactive: This feature is suppressed or past the rollback bar."]);
    });
}

#[test]
fn no_window_opens_over_the_menu_bar_of_a_small_screen() {
    let case = ribbon::case("unsaved-windows");
    for size in [egui::vec2(1280.0, 720.0), egui::vec2(1024.0, 640.0)] {
        let mut app = ribbon::app_at(soliddraft_app::startup::new_document(), size, 1.0);
        case.run(&mut app, |app| {
            plate(app);
            let state = &mut app.state_mut().state;
            (state.show_shortcuts, state.show_about, state.show_design_properties) = (true, true, true);
            state.show_customize_bar = true;
            app.run_steps(30);
            for name in ["Keyboard shortcuts", "About SolidDraft", "Design properties", "Customize app bar"] {
                let titles: Vec<Rect> =
                    ribbon::painted(app).into_iter().filter(|p| p.text == name).map(|p| p.rect).collect();
                assert!(!titles.is_empty(), "{name} is open");
                for at in titles {
                    assert!(at.top() >= soliddraft_app::theme::MENU_HEIGHT, "{name} at {at:?} on {size:?}");
                }
            }
        });
    }
}
