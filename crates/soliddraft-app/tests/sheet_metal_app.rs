//! Sheet metal in the app (ROADMAP 8.3): agreed part S1 built and edited through the
//! ribbon, its forms and a viewport pick, S5 sized by a bend table typed into the form,
//! and each flat pattern exported as DXF.

#[path = "support/ui.rs"]
mod ribbon;

use egui_kittest::kittest::Queryable;
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, Selection};
use soliddraft_app::state::{AppAction, EditorParams};
use soliddraft_assistant::{Caller, tools::call_checked};

fn call(doc: &mut Document, tool: &str, input: Value) {
    let mut tools = CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None };
    let answer = call_checked(&mut tools, tool, input, &Caller::Mcp { client: "sheet metal".into() });
    assert!(!answer.is_error, "{tool}: {}", answer.content);
}

/// Presses the ribbon tile of `command`, which must be on.
fn press(app: &mut App, command: &str) {
    let tile = ribbon::reveal_command(app, command);
    assert!(tile.enabled, "{command} is off");
    ribbon::click_at(app, tile.rect.center());
    app.run_steps(8);
}

fn ok(app: &mut App) {
    let panel = ribbon::feature_panel(app);
    ribbon::click_button(app, "OK", panel);
    app.run_steps(8);
    let editor = app.state().state.editor.as_ref();
    assert!(editor.is_none(), "the form stayed open: {:?}", editor.and_then(|e| e.refusal().or(e.error.as_deref())));
}

/// Types into a form's field, scrolling the panel to it first.
fn set(app: &mut App, field: &str, value: &str) {
    app.get_by_label(field).scroll_to_me();
    app.run_steps(24);
    ribbon::type_field(app, field, value);
}

fn select_feature(app: &mut App, name: &str) {
    let state = &mut app.state_mut().state;
    let id = state.doc.features.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).id;
    state.push(AppAction::Select(Some(Selection::Feature(id))));
    app.run_steps(4);
}

fn flat_size(app: &App) -> [f64; 2] {
    app.state().state.doc.model().flat_pattern().expect("a base flange").unwrap().size
}

#[track_caller]
fn flat_is(app: &App, across: f64, up: f64) {
    let size = flat_size(app);
    assert!((size[0] - across).abs() < 6e-4 && (size[1] - up).abs() < 6e-4, "{size:?}, not {across} x {up}");
}

/// Exports the flat pattern as the ribbon's Flat DXF does past its file dialog, and
/// returns the file.
fn export(app: &mut App, case: &ribbon::Case, name: &str) -> String {
    let path = case.path(name);
    app.state_mut().state.push(AppAction::ExportFlatDxf { path: Some(path.clone()) });
    app.run_steps(8);
    std::fs::read_to_string(path).expect("the DXF was written")
}

fn right_click(app: &mut App, point: egui::Pos2) {
    app.hover_at(point);
    app.run_steps(3);
    ribbon::render_steps::rendered(app, |app| {
        ribbon::render_steps::await_pick(app, point);
        for pressed in [true, false] {
            app.event(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Default::default(),
            });
            app.step();
        }
    });
    app.run_steps(8);
}

#[test]
fn an_angle_bracket_is_built_edited_and_exported_in_the_app() {
    let case = ribbon::case("sheet-metal-s1");
    let mut doc = ribbon::blank();
    let shape = json!({"shape":"rectangle","center":[25,20,0],"width":50,"height":40});
    call(&mut doc, "sketch", json!({"plane":"top","shapes":[shape]}));
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        assert!(!ribbon::reveal_command(app, "edge_flange").enabled, "no sheet to fold yet");
        assert!(!ribbon::reveal_command(app, "export_flat_dxf").enabled);

        select_feature(app, "Sketch1");
        press(app, "base_flange");
        set(app, "Thickness value", "2");
        set(app, "Inside radius value", "2");
        case.frame(app, "base-flange-form");
        ok(app);
        assert!(!ribbon::reveal_command(app, "base_flange").enabled, "a part has one base flange");

        // The far end's upper edge, picked in the viewport.
        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        press(app, "edge_flange");
        ribbon::click_world(app, glam::vec3(50.0, 20.0, 2.0));
        set(app, "Length value", "30");
        app.run_steps(8);
        assert!(app.state().state.preview_body().is_some(), "the flange previews");
        case.frame(app, "edge-flange-form");
        ok(app);
        flat_is(app, 76.524, 40.0);

        // Editing the base flange rebuilds the flange with it.
        select_feature(app, "Base-Flange1");
        ribbon::run_command(app, "edit_feature");
        assert!(matches!(app.state().state.editor.as_ref().map(|e| &e.params), Some(EditorParams::BaseFlange(_))));
        set(app, "Thickness value", "2.5");
        ok(app);
        flat_is(app, 75.869, 40.0);

        // The flange's own form opens with what it was given.
        select_feature(app, "Edge-Flange1");
        ribbon::run_command(app, "edit_feature");
        match app.state().state.editor.as_ref().map(|e| &e.params) {
            Some(EditorParams::EdgeFlange(f)) => assert!(f.length == 30.0 && f.edge.is_some(), "{f:?}"),
            other => panic!("not the edge flange's form: {other:?}"),
        }
        ok(app);

        assert!(ribbon::reveal_command(app, "export_flat_dxf").enabled);
        let dxf = export(app, &case, "s1.dxf");
        assert!(dxf.contains("OUTLINE") && dxf.contains("BEND_UP") && dxf.contains("75.86"), "{dxf}");

        // The Edge menu of a sheet metal part offers a flange from the clicked edge: here
        // the plate's far end on the side nearest the view.
        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        let point = {
            let state = &app.state().state;
            state.viewport.camera.project(glam::vec3(25.0, 0.0, 2.5), state.viewport.rect).expect("on screen")
        };
        right_click(app, point);
        case.frame(app, "edge-menu");
        assert!(matches!(app.state().state.doc.selection, Some(Selection::Edge(_))), "the click met an edge");
        let menu = app.get_by_label("Right-click menu");
        menu.get_by_label_contains("Edge flange");
    });
}

#[test]
fn a_channel_is_sized_by_a_bend_table_typed_into_the_form() {
    let case = ribbon::case("sheet-metal-s5");
    let mut doc = ribbon::blank();
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let lines: Vec<Value> = [[[0.0, 40.0], [0.0, 0.0]], [[0.0, 0.0], [60.0, 0.0]], [[60.0, 0.0], [60.0, 40.0]]]
        .iter()
        .map(|[a, b]| json!({"tool":"add","kind":{"type":"line","a":at(*a),"b":at(*b)},"construction":false}))
        .collect();
    call(&mut doc, "sketch_geometry", json!({"plane":"front","operations":lines}));
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        select_feature(app, "Sketch1");
        press(app, "base_flange");
        set(app, "Thickness value", "3");
        set(app, "Inside radius value", "3");
        set(app, "Width value", "150");
        app.get_by_label("Use a bend table").scroll_to_me();
        app.run_steps(24);
        app.get_by_label("Use a bend table").click();
        app.run_steps(8);
        set(app, "Bend 1 deduction value", "5");
        case.frame(app, "bend-table-form");
        ok(app);
        flat_is(app, 130.0, 150.0);

        select_feature(app, "Base-Flange1");
        ribbon::run_command(app, "edit_feature");
        set(app, "Bend 1 deduction value", "5.2");
        ok(app);
        flat_is(app, 129.6, 150.0);

        let dxf = export(app, &case, "s5.dxf");
        assert!(dxf.contains("OUTLINE") && dxf.contains("BEND_UP"));
    });
}
