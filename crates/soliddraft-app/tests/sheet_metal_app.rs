//! Sheet metal in the app (ROADMAP 8.3): agreed part S1 built and edited through the
//! ribbon, its forms and a viewport pick, S5 sized by a bend table typed into the form,
//! and each flat pattern exported as DXF. Then what the forms must not do to a part: change
//! it when a box is ticked or a field tabbed through, or offer what the part cannot take.

#[path = "support/ui.rs"]
mod ribbon;

use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, Selection};
use soliddraft_app::state::{AppAction, EditorParams};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_model::sheet_metal::{BendMeasure, SheetSettings};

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

/// Clicks a box or a button of the form, scrolling the panel to it first.
fn press_in_form(app: &mut App, label: &str) {
    app.get_by_role_and_label(Role::Button, label).scroll_to_me();
    app.run_steps(24);
    app.get_by_role_and_label(Role::Button, label).click();
    app.run_steps(8);
}

/// Unfolds a section of the form that starts folded.
fn unfold(app: &mut App, section: &str) {
    let header = format!("Unfold {section}");
    app.get_by_label(&header).scroll_to_me();
    app.run_steps(24);
    app.get_by_label(&header).click();
    app.run_steps(8);
}

fn tick(app: &mut App, label: &str) {
    app.get_by_label(label).scroll_to_me();
    app.run_steps(24);
    app.get_by_label(label).click();
    app.run_steps(8);
}

fn disabled(app: &App, label: &str) -> bool {
    app.get_by_label(label).accesskit_node().is_disabled()
}

fn edit_feature(app: &mut App, name: &str) {
    select_feature(app, name);
    ribbon::run_command(app, "edit_feature");
}

/// The form's sheet, for a base flange.
fn form_sheet(app: &App) -> SheetSettings {
    match app.state().state.editor.as_ref().map(|e| &e.params) {
        Some(EditorParams::BaseFlange(flange)) => flange.sheet.clone(),
        other => panic!("not the base flange's form: {other:?}"),
    }
}

/// The flat pattern, every line and number of it.
fn pattern(app: &App) -> String {
    format!("{:?}", app.state().state.doc.model().flat_pattern().expect("a base flange").expect("it unfolds"))
}

/// The name of the edge with its middle at `middle`.
fn edge(doc: &Document, middle: [f32; 3]) -> String {
    let near = |e: &&soliddraft_app::document::NamedEdge| e.midpoint.distance(middle.into()) < 0.01;
    let edge = doc.edges.iter().find(near).expect("an edge there");
    format!("{} · {}", doc.feature(edge.feature).unwrap().name, edge.label)
}

/// A rectangle from the origin as a base flange 2 mm thick with a 2 mm radius, and a
/// flange 20 mm long from the middle of the upper edge along its near side.
fn flanged_plate(width: f64, height: f64, flange: Value) -> Document {
    let mut doc = ribbon::blank();
    let shape = json!({"shape":"rectangle","center":[width / 2.0, height / 2.0, 0.0],"width":width,"height":height});
    call(&mut doc, "sketch", json!({"plane":"top","shapes":[shape]}));
    call(&mut doc, "base_flange", json!({"sketch":"Sketch1","thickness":2,"radius":2}));
    let mut line = json!({"edge":edge(&doc, [(width / 2.0) as f32, 0.0, 2.0]),"length":20});
    line.as_object_mut().unwrap().extend(flange.as_object().unwrap().clone());
    call(&mut doc, "edge_flange", line);
    doc
}

/// A channel: 40, 60 and 40 mm lines bent into a strip 150 wide, 3 thick, radius 3.
fn channel(table: Value) -> Document {
    let mut doc = ribbon::blank();
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let lines: Vec<Value> = [[[0.0, 40.0], [0.0, 0.0]], [[0.0, 0.0], [60.0, 0.0]], [[60.0, 0.0], [60.0, 40.0]]]
        .iter()
        .map(|[a, b]| json!({"tool":"add","kind":{"type":"line","a":at(*a),"b":at(*b)},"construction":false}))
        .collect();
    call(&mut doc, "sketch_geometry", json!({"plane":"front","operations":lines}));
    let sheet = json!({"sketch":"Sketch1","thickness":3,"radius":3,"width":150,"bend_table":table});
    call(&mut doc, "base_flange", sheet);
    doc
}

#[test]
fn tabbing_through_the_bend_table_and_the_sheet_s_fields_keeps_the_flat_size() {
    let case = ribbon::case("sheet-metal-tab");
    let mut doc = ribbon::blank();
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let lines: Vec<Value> = [[[0.0, 0.0], [40.0, 0.0]], [[40.0, 0.0], [90.0, 40.0]]]
        .iter()
        .map(|[a, b]| json!({"tool":"add","kind":{"type":"line","a":at(*a),"b":at(*b)},"construction":false}))
        .collect();
    call(&mut doc, "sketch_geometry", json!({"plane":"front","operations":lines}));
    // A radius beyond what the table's field once took, beside the bend's own row.
    let angle = 40.0_f64.atan2(50.0).to_degrees();
    let angle = (angle * 1e9).round() / 1e9;
    let rows = json!([
        {"thickness":1.5189,"radius":1.5189,"angle":angle,"value":1.234567},
        {"thickness":1.5189,"radius":1500,"angle":90,"value":2}
    ]);
    let sheet = json!({"sketch":"Sketch1","thickness":1.5189,"radius":1.5189,"width":50.12345,
        "bend_table":{"rows":rows}});
    call(&mut doc, "base_flange", sheet);
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        let before = pattern(app);
        edit_feature(app, "Base-Flange1");
        let held = app.state().state.editor.as_ref().unwrap().params.clone();
        let count = app.query_all_by_role(Role::SpinButton).count();
        assert!(count >= 12, "thickness, radius, K factor, width and two rows: {count}");
        for index in 0..count {
            app.query_all_by_role(Role::SpinButton).nth(index).unwrap().scroll_to_me();
            app.run_steps(24);
            app.query_all_by_role(Role::SpinButton).nth(index).unwrap().focus();
            app.run_steps(3);
            app.key_press(egui::Key::Tab);
            app.run_steps(3);
        }
        assert_eq!(app.state().state.editor.as_ref().unwrap().params, held);
        ok(app);
        assert_eq!(pattern(app), before);
    });
}

#[test]
fn switching_what_a_bend_table_measures_converts_its_rows() {
    let case = ribbon::case("sheet-metal-measure");
    let row = json!({"thickness":3,"radius":3,"angle":90,"value":5.214});
    let doc = channel(json!({"measure":"deduction","rows":[row]}));
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        flat_is(app, 129.572, 150.0);
        let before = flat_size(app);
        edit_feature(app, "Base-Flange1");
        press_in_form(app, "Allowance");
        let table = form_sheet(app).table.unwrap();
        assert_eq!(table.measure, BendMeasure::Allowance);
        assert!((table.rows[0].value - 6.786).abs() < 1e-9, "{table:?}");
        ok(app);
        assert_eq!(flat_size(app), before);
        edit_feature(app, "Base-Flange1");
        press_in_form(app, "Deduction");
        assert!((form_sheet(app).table.unwrap().rows[0].value - 5.214).abs() < 1e-9);

        // Past square this allowance has no deduction, so the table keeps its allowances.
        press_in_form(app, "Allowance");
        set(app, "Bend 1 angle value", "135");
        set(app, "Bend 1 allowance value", "20");
        assert!(app.get_by_role_and_label(Role::Button, "Deduction").accesskit_node().is_disabled());
    });
}

#[test]
fn setting_the_width_unchanged_cuts_no_slit() {
    let case = ribbon::case("sheet-metal-width");
    // Lengths whose drawn edge, in single precision, comes out a hair short.
    for (width, offset) in [(2000.1, 0.0), (40.0005, 0.0), (1023.7, 3.3)] {
        let doc = flanged_plate(width, 30.0, json!({"offset":offset}));
        let mut app = ribbon::app(doc);
        case.run(&mut app, |app| {
            let before = pattern(app);
            edit_feature(app, "Edge-Flange1");
            unfold(app, "Position");
            tick(app, "Set width");
            ok(app);
            assert_eq!(pattern(app), before, "{width} from {offset}");
        });
    }
}

#[test]
fn setting_a_relief_size_adds_no_notch() {
    let case = ribbon::case("sheet-metal-relief");
    // On the edge and narrower than it: no relief, so no size to set.
    let doc = flanged_plate(60.0, 40.0, json!({"setback":0,"offset":10,"width":20}));
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        edit_feature(app, "Edge-Flange1");
        unfold(app, "Bend and relief");
        app.get_by_label("Set relief size").scroll_to_me();
        app.run_steps(24);
        assert!(disabled(app, "Set relief size"));
    });
    // Whole edge on the edge, and narrower with the usual setback: the size in use.
    for flange in [json!({"setback":0}), json!({"offset":10,"width":20})] {
        let mut app = ribbon::app(flanged_plate(60.0, 40.0, flange.clone()));
        case.run(&mut app, |app| {
            let before = pattern(app);
            edit_feature(app, "Edge-Flange1");
            unfold(app, "Bend and relief");
            tick(app, "Set relief size");
            ok(app);
            assert_eq!(pattern(app), before, "{flange}");
        });
    }
}

#[test]
fn add_row_never_repeats_a_bend_the_table_lists() {
    let case = ribbon::case("sheet-metal-add-row");
    // A typing slip: a deduction longer than the bend, so the row gives no flat length.
    let row = json!({"thickness":3,"radius":3,"angle":90,"value":50});
    let mut app = ribbon::app(channel(json!({"rows":[row]})));
    case.run(&mut app, |app| {
        edit_feature(app, "Base-Flange1");
        for _ in 0..11 {
            press_in_form(app, "Add row");
        }
        let table = form_sheet(app).table.unwrap();
        let mut angles: Vec<f64> = table.rows.iter().map(|r| r.angle_deg).collect();
        let listed = angles.len();
        angles.sort_by(f64::total_cmp);
        angles.dedup();
        assert_eq!(angles.len(), listed, "{table:?}");
        assert_eq!(form_sheet(app).problem(), None);
    });
}

#[test]
fn base_flange_is_off_for_a_body_with_a_solid() {
    let case = ribbon::case("sheet-metal-second-solid");
    let mut doc = ribbon::plate();
    let shape = json!({"shape":"rectangle","center":[0,0,0],"width":20,"height":10});
    call(&mut doc, "sketch", json!({"plane":"front","shapes":[shape]}));
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        let tile = ribbon::reveal_command(app, "base_flange");
        assert!(!tile.enabled);
        let hint = ribbon::tooltip(app, tile.rect);
        assert!(hint.contains("first solid feature of its body"), "{hint}");
    });
}
