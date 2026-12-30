//! A tolerance stack picked in the Manufacturing information panel, in the real app.
//!
//! On the P1 bracket the slot's height is added and the boss's height subtracted. The
//! panel shows what each adds, with its sign, and the total the hand calculation gives:
//! 18 - 15 = 3, least 17.9 - 15.1 = 2.8, most 18.1 - 14.9 = 3.2. Then the boss's height
//! loses its limits, and the panel shows the reason in place of a total.
//!
//! Frames land under `target/ribbon-acceptance/ux-pmi-stack/`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::kittest::{NodeT, Queryable, by};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, FeatureKind, Selection};
use soliddraft_app::state::AppAction;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::FaceId;
use soliddraft_model::pmi::stack::StackDirection;

#[path = "support/bracket_pmi.rs"]
mod bracket;
#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

const HANG_GUARD: Duration = Duration::from_secs(600);

/// The bracket with its fourteen items, built and annotated through the tools.
fn annotated() -> Document {
    let mut state = bracket::state("P1 bracket");
    bracket::build(&mut state);
    bracket::annotate(&mut state);
    let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
    std::mem::replace(&mut state.doc, Document::new("Empty", kernel))
}

fn settle(app: &mut App) {
    let start = Instant::now();
    while app.state().state.doc.proof_pending() {
        assert!(start.elapsed() < HANG_GUARD, "still rebuilding");
        app.step();
    }
    app.run_steps(20);
}

fn tool(app: &mut App, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "ux-pmi-stack".into() };
    let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap_or(Value::Null)
}

/// Every text on screen: egui gives a label's words as its value.
fn texts(app: &App) -> Vec<String> {
    app.query_all(by())
        .flat_map(|n| {
            let node = n.accesskit_node();
            [node.label(), node.value()]
        })
        .flatten()
        .collect()
}

fn says(app: &App, text: &str) -> bool {
    texts(app).iter().any(|shown| shown == text)
}

fn click_named(app: &mut App, label: &str) {
    let rect = app.get_by_label(label).rect();
    ribbon::click_at(app, rect.center());
    app.run_steps(6);
}

fn face_named(app: &App, name: &str) -> FaceId {
    let doc = &app.state().state.doc;
    doc.faces
        .iter()
        .find(|face| format!("{} \u{b7} {}", doc.feature(face.feature).unwrap().name, face.label) == name)
        .unwrap_or_else(|| panic!("no face named {name}"))
        .id
}

fn boss_depth(app: &mut App, depth: f64) {
    let (id, mut params) = {
        let doc = &app.state().state.doc;
        let boss = doc.features.iter().find(|feature| feature.name == "Boss-Extrude3").expect("the boss");
        let FeatureKind::Extrude(params) = boss.kind.clone() else { panic!("the boss is not an extrusion") };
        (boss.id, params)
    };
    params.depth = depth;
    app.state_mut().state.push(AppAction::Command(Command::EditExtrude { id, params }));
}

#[test]
fn a_person_stacks_two_of_the_bracket_s_dimensions() {
    let case = ribbon::case("ux-pmi-stack");
    // A tall window, so the stack and its total are in the frame with the form above them.
    let mut app = ribbon::app_at(annotated(), vec2(1440.0, 1280.0), 1.0);
    settle(&mut app);
    case.run(&mut app, |app| {
        ribbon::switch_workspace(app, "inspect");
        ribbon::run_command(app, "manufacturing_information");
        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        settle(app);

        // The section lists each size on one feature and each distance, and no other item.
        ribbon::pmi_sections(app, &[]);
        click_named(app, "Unfold Stack");
        assert!(says(app, "Pick the dimensions to add and to subtract."));
        for name in ["Bore diameter", "Boss diameter", "Boss height", "Slot height"] {
            assert!(app.query_by_label(&format!("Add {name}")).is_some(), "{name} can be stacked");
        }
        for name in ["Datum A", "Hole diameter", "Slot", "Bore position", "Flatness of A"] {
            assert!(app.query_by_label(&format!("Add {name}")).is_none(), "{name} is not one linear dimension");
        }

        // The slot's height is added and the boss's height subtracted.
        click_named(app, "Add Slot height");
        click_named(app, "Subtract Boss height");
        assert_eq!(
            app.state().state.pmi.stack,
            [("Slot height".to_owned(), StackDirection::Forward), ("Boss height".to_owned(), StackDirection::Reverse)]
        );
        assert!(says(app, "Slot height: +18 (17.9 to 18.1) mm"), "{:?}", texts(app));
        assert!(says(app, "Boss height: -15 (-15.1 to -14.9) mm"), "{:?}", texts(app));
        assert!(says(app, "Total: 3 (2.8 to 3.2) mm"), "{:?}", texts(app));
        case.frame(app, "01-slot-above-boss");

        // The boss's height loses its limits: a reason, and no total.
        let f = bracket::faces(&app.state().state, 30.0);
        tool(
            app,
            "pmi_add",
            json!({"kind": "distance", "name": "Boss height", "from_faces": [f.a], "to_faces": [f.boss_top],
                   "replaces": "Boss height"}),
        );
        settle(app);
        let reason =
            "Boss height has no limits given as numbers, so the stack has no total. Give it limits: none is assumed.";
        assert!(says(app, reason), "{:?}", texts(app));
        assert!(!texts(app).iter().any(|text| text.starts_with("Total:")), "no number stands in for the total");
        case.frame(app, "02-no-limits-no-total");

        // With its limits back the total is back, and picking the boss's height again
        // takes it out of the stack.
        tool(app, "undo", json!({}));
        settle(app);
        assert!(says(app, "Total: 3 (2.8 to 3.2) mm"));
        click_named(app, "Subtract Boss height");
        assert!(says(app, "Total: 18 (17.9 to 18.1) mm"), "{:?}", texts(app));
        ribbon::click_button(app, "Clear stack", ribbon::window(app));
        app.run_steps(6);
        assert!(app.state().state.pmi.stack.is_empty());
    });
}

#[test]
fn the_stack_and_the_selected_face_follow_an_edit_built_in_the_background() {
    let mut app = ribbon::app_at(annotated(), vec2(1440.0, 2200.0), 1.0);
    settle(&mut app);
    ribbon::switch_workspace(&mut app, "inspect");
    ribbon::run_command(&mut app, "manufacturing_information");
    settle(&mut app);
    ribbon::pmi_sections(&mut app, &["Stack"]);

    let f = bracket::faces(&app.state().state, 30.0);
    tool(
        &mut app,
        "pmi_add",
        json!({"kind": "distance", "name": "Boss height", "from_faces": [f.a], "to_faces": [f.boss_top],
               "tolerance": "\u{b1}0.1", "design_size": "15", "replaces": "Boss height"}),
    );
    // Stated as measured, so it is what the stack follows the edit by.
    tool(
        &mut app,
        "pmi_add",
        json!({"kind": "distance", "name": "Boss rise", "from_faces": [f.a], "to_faces": [f.boss_top],
               "tolerance": "\u{b1}0.1"}),
    );
    settle(&mut app);
    click_named(&mut app, "Add Slot height");
    click_named(&mut app, "Subtract Boss rise");
    assert!(says(&app, "Total: 3 (2.8 to 3.2) mm"), "{:?}", texts(&app));
    let datum = face_named(&app, &f.a);
    app.state_mut().state.push(AppAction::Select(Some(Selection::Face(datum))));
    app.run_steps(6);
    assert!(says(&app, "Boss height, Distance: In tolerance, 15 in 14.9 to 15.1 mm"), "{:?}", texts(&app));

    boss_depth(&mut app, 12.0);
    app.run_steps(1);
    app.state_mut().state.push(AppAction::Select(Some(Selection::Face(datum))));
    app.run_steps(3);
    settle(&mut app);
    assert_eq!(app.state().state.doc.selection, Some(Selection::Face(datum)), "datum A's face is still selected");
    assert!(says(&app, "Boss rise: -17 (-17.1 to -16.9) mm"), "{:?}", texts(&app));
    assert!(says(&app, "Total: 1 (0.8 to 1.2) mm"), "{:?}", texts(&app));
    assert!(!says(&app, "Boss height, Distance: In tolerance, 15 in 14.9 to 15.1 mm"), "{:?}", texts(&app));
    let datum = face_named(&app, &f.a);
    app.state_mut().state.push(AppAction::Select(Some(Selection::Face(datum))));
    app.run_steps(6);
    assert!(says(&app, "Boss height, Distance: Out of tolerance, 17 in 14.9 to 15.1 mm"), "{:?}", texts(&app));
}
