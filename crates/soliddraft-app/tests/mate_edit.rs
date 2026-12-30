//! Every kind of mate with a value is changed where the tree lists it: a double-click on its row
//! opens its value, what is typed is shown on the parts and kept by Enter, the row says the new
//! value, and one undo takes it back. The assemblies are those of the mate scenarios.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Shape, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use ribbon::{App, render_steps};
use serde_json::Value;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::state::AppAction;
use soliddraft_assistant::{Caller, tools::call_checked};

/// A scenario, its last step that is run, the mate, what its row says, what is typed over its
/// first number, and what the row says then.
const MATES: [(&str, usize, &str, &str, &str, &str); 14] = [
    (include_str!("../../../ci/scenarios/mate-distance.json"), 17, "Z", "5 mm", "7", "7 mm"),
    (include_str!("../../../ci/scenarios/mate-angle.json"), 14, "A", "30°", "40", "40°"),
    (include_str!("../../../ci/scenarios/mate-bounded.json"), 78, "L", "-10° to 10°", "20", "-10° to 20°"),
    (include_str!("../../../ci/scenarios/mate-limit-distance.json"), 12, "L", "5 to 10 mm", "12", "5 to 12 mm"),
    (include_str!("../../../ci/scenarios/mate-profile-center.json"), 22, "P", "0 mm", "3", "3 mm"),
    (include_str!("../../../ci/scenarios/mate-width.json"), 16, "W", "25%", "40", "40%"),
    (include_str!("../../../ci/scenarios/mate-width.json"), 20, "W", "3 mm", "4", "4 mm"),
    (include_str!("../../../ci/scenarios/mate-slot.json"), 18, "SD", "4 mm", "6", "6 mm"),
    (include_str!("../../../ci/scenarios/mate-remaining.json"), 34, "P", "50%", "25", "25%"),
    (include_str!("../../../ci/scenarios/mate-drag-hinge.json"), 26, "H", "-30° to 30°", "45", "-30° to 45°"),
    (include_str!("../../../ci/scenarios/mate-gear-motion.json"), 19, "G", "2 : 1", "3", "3 : 1"),
    (include_str!("../../../ci/scenarios/mate-linear-coupler.json"), 17, "K", "1 : 2", "3", "3 : 2"),
    (include_str!("../../../ci/scenarios/mate-rack-motion.json"), 20, "R", "40 mm per turn", "50", "50 mm per turn"),
    (include_str!("../../../ci/scenarios/mate-screw-motion.json"), 17, "S", "8 mm per turn", "10", "10 mm per turn"),
];

fn run_steps(app: &mut App, case: &ribbon::Case, scenario: &str, last: usize) {
    let scenario: Value = serde_json::from_str(scenario).unwrap();
    let bundle = serde_json::to_string(&case.path("bundle")).unwrap();
    std::fs::create_dir_all(case.path("bundle").join("work")).unwrap();
    for step in &scenario["steps"].as_array().unwrap()[..=last] {
        let name = step["tool"].as_str().unwrap();
        let arguments = step["arguments"].to_string().replace("{bundle}", bundle.trim_matches('"'));
        let arguments = serde_json::from_str(&arguments).unwrap();
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, arguments, &caller);
        assert_eq!(out.is_error, step.get("refused").is_some(), "{name}: {}", out.content);
    }
}

fn painted(app: &App) -> Vec<String> {
    fn walk(shape: &Shape, found: &mut Vec<String>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
            Shape::Text(text) => found.push(text.galley.text().to_owned()),
            _ => {}
        }
    }
    let mut found = Vec::new();
    app.output().shapes.iter().for_each(|clipped| walk(&clipped.shape, &mut found));
    found
}

#[test]
fn every_mate_with_a_value_is_edited_in_the_tree() {
    for (i, (scenario, last, mate, before, typed, after)) in MATES.into_iter().enumerate() {
        let case = ribbon::case(&format!("mate-edit-{i}-{mate}"));
        let mut app: App = Harness::builder()
            .with_size(vec2(1280.0, 800.0))
            .with_pixels_per_point(1.0)
            .with_step_dt(1.0 / 60.0)
            .renderer(render_steps::renderer())
            .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
        app.run_steps(4);
        run_steps(&mut app, &case, scenario, last);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
        ribbon::until(&mut app, "the assembly", |a| {
            a.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
        app.run_steps(12);
        let says = |app: &App, text: &str| painted(app).iter().any(|painted| painted == text);
        let depth = |app: &App| app.state().state.assembly.session.as_ref().unwrap().doc.undo_depth();
        assert!(says(&app, before), "{mate} says {before}: {:?}", painted(&app));
        let steps = depth(&app);

        let row = app.get_by_role_and_label(egui::accesskit::Role::Button, mate).rect().center();
        if i == 0 {
            app.hover_at(row);
            app.run_steps(4);
            for pressed in [true, false] {
                let button = egui::PointerButton::Secondary;
                app.event(egui::Event::PointerButton { pos: row, button, pressed, modifiers: Default::default() });
                app.step();
            }
            app.run_steps(8);
            case.frame(&mut app, "0-menu");
            let entry = app.get_by_label("Edit mate").rect().center();
            ribbon::click_at(&mut app, entry);
        } else {
            ribbon::double_click_at(&mut app, row);
        }
        app.run_steps(8);
        assert!(app.state().state.assembly.mate.open, "{mate} opens");
        app.event(egui::Event::Text(typed.into()));
        app.run_steps(8);
        let error = app.state().state.assembly.mate.error.clone();
        assert_eq!(error, None, "{mate}");
        case.frame(&mut app, "1-typed");
        app.key_press(Key::Enter);
        app.run_steps(12);
        assert!(!app.state().state.assembly.mate.open, "{mate} closes: {:?}", app.state().state.assembly.mate.error);
        assert!(says(&app, after), "{mate} says {after}: {:?}", painted(&app));
        assert_eq!(depth(&app), steps + 1, "{mate}: one edit is one step");
        app.state_mut().state.push(AppAction::Undo);
        app.run_steps(12);
        assert!(says(&app, before), "{mate} says {before} again");
    }
}
