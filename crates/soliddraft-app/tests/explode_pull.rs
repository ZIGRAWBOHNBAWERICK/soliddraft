//! In the exploded view's panel, pulling an arrow on the chosen part moves it along that
//! axis by as far as it is pulled; pulling again lengthens the same step.

use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::configurations::ConfigureAction;
use soliddraft_app::state::AppAction;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

fn tool(app: &mut App, name: &str, input: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, input, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

/// Presses at `from`, moves to `to` in a few frames and lets go.
fn drag(app: &mut App, from: Pos2, to: Pos2) {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    };
    app.hover_at(from);
    app.run_steps(3);
    app.event(button(from, true));
    app.step();
    for i in 1..=6 {
        app.hover_at(from + (to - from) * (i as f32 / 6.0));
        app.step();
    }
    app.event(button(to, false));
    app.run_steps(6);
}

fn steps(app: &App) -> Vec<([f64; 3], f64)> {
    let session = app.state().state.assembly.session.as_ref().expect("an assembly");
    session.doc.assembly().explode.iter().map(|step| (step.direction, step.distance)).collect()
}

#[test]
fn pulling_an_arrow_explodes_the_chosen_part() {
    let case = ribbon::case("explode-pull");
    let file = std::env::temp_dir().join(format!("soliddraft-explode-pull-{}.dwprt", std::process::id()));
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        tool(app, "save", json!({ "path": file }));
        tool(app, "make_assembly", json!({}));
        let placement = json!({ "translation": [0, 0, 20], "rotation": [0, 0, 0, 1] });
        let placed = tool(app, "insert_component", json!({ "paths": [file], "placement": placement }));
        let path = placed["inserted"].as_str().expect("a path").parse().expect("an occurrence");
        let state = &mut app.state_mut().state;
        state.push(AppAction::Assembly(AssemblyAction::Select(Some(path))));
        state.push(AppAction::Assembly(AssemblyAction::Configure(ConfigureAction::Toggle)));
        app.run_steps(30);
        for _ in 0..2 {
            let tip = app.get_by_label("Explode along Z").rect().center();
            drag(app, tip, tip - vec2(0.0, 60.0));
        }
        let [(direction, distance)] = steps(app)[..] else { panic!("one step: {:?}", steps(app)) };
        assert_eq!(direction, [0.0, 0.0, 1.0]);
        assert!(distance > 10.0, "{distance}");
    });
    let _ = std::fs::remove_file(&file);
}
