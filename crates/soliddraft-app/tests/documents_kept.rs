//! A document that arrives takes nothing with it: New part and Open keep what was open, give
//! the new one a view of its own, and their keys work whatever document is in front.

use egui::{Key, Modifiers};
use soliddraft_app::assembly::AssemblyAction;
use soliddraft_app::state::AppAction;
use soliddraft_app::viewport::camera::Camera;

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

fn run(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    app.run_steps(12);
}

#[test]
fn new_part_keeps_unsaved_work_and_its_view_from_any_workspace() {
    let case = ribbon::case("documents-kept");
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        let features = app.state().state.doc.features.len();
        app.state_mut().state.viewport.camera.look_along(glam::Vec3::Z);
        app.run_steps(30);
        run(app, AppAction::NewPart);
        assert_eq!(app.state().state.tabs.parts().count() + 1, 2);
        assert!(app.state().state.doc.features.is_empty());
        let fresh = Camera::default().heading();
        assert!(app.state().state.viewport.camera.heading().distance(fresh) < 1e-3, "the last view stayed behind");
        assert_eq!(app.state().state.tabs.parts().next().unwrap().doc.features.len(), features);
        assert!(app.state().state.tabs.parts().next().unwrap().doc.dirty, "nothing was thrown away");

        // From an assembly's tab the key still starts a part, and shows it.
        run(app, AppAction::Assembly(AssemblyAction::New));
        app.key_press_modifiers(Modifiers::COMMAND, Key::N);
        app.run_steps(12);
        assert_eq!(app.state().state.tabs.parts().count() + 1, 3);
        assert!(!app.state().state.assembly.is_active());
    });
}
