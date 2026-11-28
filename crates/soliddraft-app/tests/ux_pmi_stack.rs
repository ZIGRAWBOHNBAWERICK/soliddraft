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
use soliddraft_app::document::Document;
use soliddraft_assistant::{Caller, tools::call_checked};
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
        let boxed = app.get_by_label("Stack dimensions").rect();
        ribbon::click_at(app, boxed.left_center() + vec2(9.0, 0.0));
        app.run_steps(6);
        assert!(app.state().state.pmi.stacking, "the section is open");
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
