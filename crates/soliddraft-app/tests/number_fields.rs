//! A number field that is only looked at, or tabbed through, never changes the value it
//! holds, in any form, panel or table. Every value here has more digits than its field
//! shows, or lies outside the field's range.

#[path = "support/ui.rs"]
mod ribbon;

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use ribbon::App;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::assembly_cuts::CutAction;
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Command, Document, PlaneKind, Selection, SketchPlane};
use soliddraft_app::panels::Pane;
use soliddraft_app::sketch::{Constraint, ConstraintKind, DistanceKind, P2, PointRef, Sketch};
use soliddraft_app::state::{AppAction, AppState, SketchSel};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_materials::Material;

const DEPTH: f64 = 12.345_678_9;
const BORE: f64 = 6.123_456_789;
const DENSITY: f64 = 2_710.123_456;
const DIMENSION: f64 = 25.123_456_789;
const PLACED: f64 = 60.123_456_789;
const WIDE: f64 = 8.123_456_789;
const HIGH: f64 = 6.987_654_321;
const CUT: f64 = 5.123_456_789;
const MOVED: f64 = 1.234_567_89;

fn call(doc: &mut Document, tool: &str, input: Value) {
    let mut tools = CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None };
    let answer = call_checked(&mut tools, tool, input, &Caller::Mcp { client: "numbers".into() });
    assert!(!answer.is_error, "{tool}: {}", answer.content);
}

fn tool(state: &mut AppState, name: &str, input: Value) {
    let answer = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "numbers".into() });
    assert!(!answer.is_error, "{name}: {}", answer.content);
}

/// Gives every number field in the window the keyboard in turn and leaves it with Tab,
/// typing nothing. Returns how many fields there were.
fn tab_through(app: &mut App) -> usize {
    let count = app.query_all_by_role(Role::SpinButton).count();
    for index in 0..count {
        let field = app.query_all_by_role(Role::SpinButton).nth(index).expect("the fields stay");
        field.scroll_to_me();
        app.run_steps(24);
        app.query_all_by_role(Role::SpinButton).nth(index).expect("the fields stay").focus();
        app.run_steps(3);
        assert!(app.ctx.memory(|m| m.focused()).is_some(), "field {index} took no keyboard");
        app.key_press(egui::Key::Tab);
        app.run_steps(3);
    }
    count
}

fn edit_feature(app: &mut App, name: &str) {
    let state = &mut app.state_mut().state;
    let id = state.doc.features.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).id;
    state.push(AppAction::Select(Some(Selection::Feature(id))));
    app.run_steps(4);
    ribbon::run_command(app, "edit_feature");
}

/// Opens `name`'s form, tabs through it, accepts it, and checks that the part holds what
/// it held.
fn form_keeps(app: &mut App, name: &str, fields: usize) {
    edit_feature(app, name);
    let held = app.state().state.editor.as_ref().expect("the form opens").params.clone();
    let part = app.state().state.doc.model().part_json();
    assert!(tab_through(app) >= fields, "{name}'s form shows its number fields");
    assert_eq!(app.state().state.editor.as_ref().expect("still open").params, held, "{name}");
    let panel = ribbon::feature_panel(app);
    ribbon::click_button(app, "OK", panel);
    app.run_steps(8);
    assert!(app.state().state.editor.is_none(), "{name}'s form closes");
    assert_eq!(app.state().state.doc.model().part_json(), part, "{name}");
}

#[test]
fn tabbing_through_forms_and_panels_keeps_every_value() {
    let case = ribbon::case("number-fields");
    let mut doc = ribbon::blank();
    let shape = json!({"shape":"rectangle","center":[0,0,0],"width":40,"height":30});
    call(&mut doc, "sketch", json!({"plane":"top","shapes":[shape]}));
    call(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":DEPTH,"flip":false}));
    let face = doc.faces.iter().find(|f| doc.face_plane(f.id).is_some_and(|p| p.normal.z > 0.9)).expect("a top face");
    let face = format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label);
    call(&mut doc, "hole", json!({"face":face,"points":[[0.0, 0.0, DEPTH]],"diameter":BORE,"depth":5}));
    let custom = Material { density_kg_m3: Some(DENSITY), ..Material::new("test-alloy", "Test alloy") };
    doc.set_material(Some(custom), None).unwrap();
    // A sketch with one dimension, apart from the solid.
    let plane = SketchPlane::Reference { plane: PlaneKind::Front, offset: 0.0 };
    let sketch = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut drawing = Sketch::new();
    let line = drawing
        .add(soliddraft_app::sketch::EntityKind::Line { a: P2::new(0.0, 30.0), b: P2::new(DIMENSION, 30.0) }, false);
    let dimension = drawing.constrain(ConstraintKind::Distance {
        a: PointRef::new(line, 0),
        b: PointRef::new(line, 1),
        kind: DistanceKind::Aligned,
        value: DIMENSION,
        label: P2::new(10.0, 36.0),
    });
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();

    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        form_keeps(app, "Boss-Extrude1", 1);
        form_keeps(app, "Hole1", 2);

        // Material density in Physical analysis.
        app.get_by_label("Physical analysis").click();
        app.run_steps(8);
        assert!(tab_through(app) >= 1);
        // A density read back from the field's text would count as one typed over it.
        app.get_by_label("Density from the material, Test alloy.");
        app.get_by_label("× Close").click();
        app.run_steps(8);

        // A typed value still counts.
        edit_feature(app, "Boss-Extrude1");
        ribbon::type_field(app, "Depth value", "12.35");
        assert!(format!("{:?}", app.state().state.editor.as_ref().unwrap().params).contains("depth: 12.35,"));
        app.key_press(egui::Key::Escape);
        app.run_steps(4);
        assert!(app.state().state.editor.is_none(), "the form closed");

        // The sketch dimension in its property panel.
        app.state_mut().state.push(AppAction::EditSketch(sketch));
        app.run_steps(8);
        app.state_mut().state.sketch.as_mut().expect("the sketch is open").selection =
            vec![SketchSel::Constraint(dimension)];
        app.run_steps(4);
        ribbon::show_pane(app, Pane::Props);
        assert!(tab_through(app) >= 1);
        let held = app.state().state.sketch.as_ref().unwrap().sketch.constraint(dimension).and_then(Constraint::value);
        assert_eq!(held, Some(DIMENSION));
    });
}

#[test]
fn tabbing_through_the_assembly_cut_panel_keeps_the_cut() {
    let case = ribbon::case("number-fields-cut");
    let (part, assembly) = (case.path("plate.dwprt"), case.path("cut.dwasm"));
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        let state = &mut app.state_mut().state;
        let shape = json!({"shape":"rectangle","center":[0,0,0],"width":40,"height":40});
        tool(state, "sketch", json!({"plane":"top","shapes":[shape]}));
        tool(state, "extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
        tool(state, "save", json!({"path":part}));
        tool(state, "make_assembly", json!({}));
        tool(state, "assembly_save", json!({"path":assembly}));
        let session = state.assembly.session.as_ref().unwrap();
        let first = session.doc.table().path(*session.components().last().unwrap()).to_string();
        let cut = json!({"path":first,"point":[0,0,10],"width":WIDE,"height":HIGH,"depth":CUT});
        tool(state, "assembly_cut", cut);
        state.push(AppAction::Assembly(AssemblyAction::Show));
        ribbon::until(app, "the parts load", |app| {
            app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
        let cut = |app: &App| {
            let session = app.state().state.assembly.session.as_ref().unwrap();
            session.doc.assembly().cuts.first().expect("the cut").clone()
        };
        let made = cut(app);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Cuts(CutAction::Edit(made.id))));
        app.run_steps(8);

        // The position and the distances from two edges, then the width, height and depth.
        assert_eq!(app.query_all_by_role(Role::SpinButton).count(), 7, "the panel's fields show");
        app.query_all_by_role(Role::SpinButton).next().unwrap().focus();
        app.run_steps(3);
        app.event(egui::Event::Text(MOVED.to_string()));
        app.run_steps(3);
        app.key_press(egui::Key::Tab);
        app.run_steps(3);
        tab_through(app);
        app.get_by_label("Apply").scroll_to_me();
        app.run_steps(24);
        app.get_by_label("Apply").click();
        app.run_steps(8);

        let kept = cut(app);
        assert_eq!(kept.kind, made.kind);
        let moved = |i: usize| kept.start.point[i] - made.start.point[i];
        let moved = (0..3).map(|i| moved(i) * moved(i)).sum::<f64>().sqrt();
        assert!((moved - MOVED).abs() < 1e-12, "{moved}");
    });
}

#[test]
fn tabbing_through_a_component_s_placement_moves_nothing() {
    let case = ribbon::case("number-fields-placement");
    let (part, assembly) = (case.path("block.dwprt"), case.path("rig.dwasm"));
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        let state = &mut app.state_mut().state;
        let shape = json!({"shape":"rectangle","center":[0,0,0],"width":20,"height":10});
        tool(state, "sketch", json!({"plane":"top","shapes":[shape]}));
        tool(state, "extrude", json!({"sketch":"Sketch1","depth":6,"flip":false}));
        tool(state, "save", json!({"path":part}));
        tool(state, "make_assembly", json!({}));
        tool(state, "assembly_save", json!({"path":assembly}));
        let placement = json!({"translation":[PLACED,0,0],"rotation":[0,0,0,1]});
        tool(state, "insert_component", json!({"paths":[part],"placement":placement}));
        state.push(AppAction::Assembly(AssemblyAction::Show));
        ribbon::until(app, "the parts load", |app| {
            app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
        let last = *app.state().state.assembly.session.as_ref().unwrap().components().last().unwrap();
        let session = app.state().state.assembly.session.as_ref().unwrap();
        let path = session.doc.table().path(last);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Select(Some(path.clone()))));
        app.run_steps(8);
        // The placement fields are in the options' details.
        if app.query_by_label("Placement X").is_none() {
            app.get_by_label("Assembly options").click();
            app.run_steps(8);
        }
        let revision = |app: &App| app.state().state.assembly.session.as_ref().unwrap().doc.revision();
        let before = revision(app);
        assert!(app.query_by_label("Placement X").is_some(), "the placement fields show");
        assert!(tab_through(app) >= 6);
        assert_eq!(revision(app), before, "no placement was written");
        let session = app.state().state.assembly.session.as_ref().unwrap();
        let row = session.doc.table().find(&path).unwrap();
        assert_eq!(session.doc.table().world(row).translation.x, PLACED);
    });
}
