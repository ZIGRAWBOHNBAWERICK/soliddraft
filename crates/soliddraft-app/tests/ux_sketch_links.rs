//! Sketching on a face keeps the part in view, on a dark scene too, and the part's edges
//! and outlines can be projected onto the sketch: Convert entities and Silhouette edges
//! pick the part in the viewport, and what they make is linked to it. Frames land under
//! `target/ux-tools/<case>/`.

use soliddraft_app::document::{Command, Document, ExtrudeParams, PlaneKind, SketchPlane};
use soliddraft_app::state::{AppAction, Tool};
use soliddraft_app::viewport::scenes::Scene;
use soliddraft_sketch::{EntityKind, P2, Sketch};

#[path = "support/ui.rs"]
mod ribbon;
#[path = "support/ux_tools.rs"]
mod ux_tools;

use ribbon::App;
use ux_tools::{Case, STANDARD, launch, pointer_to_chrome, rebuilt, settle};

/// A 60 x 40 plate 10 mm thick on the Top plane, with a boss 20 mm across and 15 mm tall
/// standing on its middle.
fn plate_and_boss() -> Document {
    let mut doc = ribbon::blank();
    let mut profile = |offset: f64, draw: &dyn Fn(&mut Sketch), depth: f64| {
        let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset };
        let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
        let mut sketch = Sketch::new();
        draw(&mut sketch);
        doc.apply(Command::EditSketch { id, sketch }).unwrap();
        let params = ExtrudeParams { sketch: Some(id), depth, ..Default::default() };
        doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    };
    profile(0.0, &|s| drop(s.rectangle(P2::ZERO, 60.0, 40.0).unwrap()), 10.0);
    profile(10.0, &|s| drop(s.circle_at(P2::ZERO, 20.0).unwrap()), 15.0);
    doc
}

fn run(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    settle(app);
    rebuilt(app);
    settle(app);
}

/// Clicks a point of the part once the id buffer under it is current.
fn click_part(app: &mut App, world: glam::Vec3) -> egui::Pos2 {
    let point = ux_tools::screen(app, world);
    ribbon::render_steps::await_pick(app, point);
    ribbon::render_steps::rendered(app, |app| ribbon::click_at(app, point));
    settle(app);
    rebuilt(app);
    settle(app);
    point
}

fn open_sketch(app: &App) -> &soliddraft_app::state::SketchSession {
    app.state().state.sketch.as_ref().expect("a sketch is open")
}

#[test]
fn a_face_sketch_keeps_the_part_in_view_and_projects_its_edges_and_outlines() {
    let mut case = Case::new("sketch-links");
    let mut app = launch(plate_and_boss(), STANDARD);
    case.run(&mut app, |case, app| {
        rebuilt(app);
        run(app, AppAction::SetScene(Scene::Graphite));
        // The plate's top face, picked and then sketched on: the sketch opens on it.
        click_part(app, glam::Vec3::new(20.0, 12.0, 10.0));
        run(app, AppAction::StartSketch);
        let plane = open_sketch(app).plane;
        assert!(plane.normal.z > 0.999 && (plane.origin.z - 10.0).abs() < 1e-9, "on the plate's top: {plane:?}");
        pointer_to_chrome(app);
        let frame = case.frame(app, "face-sketch-dark-scene");
        // The sheet used to cover the plate and the scene round it in its own flat colour.
        // Now the dark scene shows through it beside the plate, and the plate stands out.
        let pixel = |world: glam::Vec3| {
            let at = ux_tools::screen(app, world);
            frame.get_pixel(at.x as u32, at.y as u32).0
        };
        let (plate, beside) = (pixel(glam::Vec3::new(20.0, 12.0, 10.0)), pixel(glam::Vec3::new(45.0, 12.0, 10.0)));
        let sheet = soliddraft_app::theme::edit_suite::SKETCH_SHEET.to_array();
        let apart = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(apart(beside, sheet) >= 60, "the scene shows through the sheet: {beside:?} against {sheet:?}");
        assert!(apart(plate, beside) >= 40, "the plate stands out: {plate:?} against {beside:?}");

        // Convert entities: a click on the boss's top face projects its rim.
        run(app, AppAction::SketchTool(Tool::Convert));
        click_part(app, glam::Vec3::new(5.0, 2.0, 25.0));
        let sketch = &open_sketch(app).sketch;
        assert_eq!(sketch.links.len(), 1, "one edge linked: {:?}", sketch.links);
        let rim = sketch.entity(sketch.links[0].entities[0]).unwrap();
        let EntityKind::Circle { center, radius } = rim.kind else { panic!("the rim seen from above: {rim:?}") };
        assert!(center.dist(P2::ZERO) < 1e-6 && (radius - 10.0).abs() < 1e-6, "{center:?} {radius}");
        pointer_to_chrome(app);
        case.frame(app, "rim-converted");
        run(app, AppAction::ExitSketch);

        // Silhouette edges on the Front plane: the boss's wall is two upright lines.
        run(app, AppAction::StartSketchOn(SketchPlane::Reference { plane: PlaneKind::Front, offset: 0.0 }));
        run(app, AppAction::SketchTool(Tool::Silhouette));
        click_part(app, glam::Vec3::new(0.0, -10.0, 18.0));
        let sketch = &open_sketch(app).sketch;
        assert_eq!(sketch.links.len(), 1, "one outline linked: {:?}", sketch.links);
        let lines: Vec<f64> = sketch.links[0]
            .entities
            .iter()
            .filter_map(|id| match sketch.entity(*id)?.kind {
                EntityKind::Line { a, b } if (a.u - b.u).abs() < 1e-6 => Some(a.dist(b)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2, "two upright lines: {:?}", sketch.links[0]);
        assert!(lines.iter().all(|l| (l - 15.0).abs() < 1e-6), "{lines:?}");
        pointer_to_chrome(app);
        case.frame(app, "wall-silhouette");
        run(app, AppAction::ExitSketch);

        // Use in a sketch on the plate's top: its outer edges and the boss's footprint,
        // one region with a hole, ready to extrude.
        run(app, AppAction::SetView(soliddraft_app::viewport::camera::StandardView::Isometric));
        click_part(app, glam::Vec3::new(20.0, 12.0, 10.0));
        run(app, AppAction::UseInSketch);
        let session = open_sketch(app);
        assert!((session.plane.origin.z - 10.0).abs() < 1e-9, "on the plate's top: {:?}", session.plane);
        assert_eq!(session.sketch.links.len(), 5, "four sides and the footprint: {:?}", session.sketch.links);
        let regions = session.sketch.regions().expect("the projected edges close");
        assert_eq!((regions.len(), regions[0].holes.len()), (1, 1), "{regions:?}");
        pointer_to_chrome(app);
        case.frame(app, "face-used-in-sketch");
    });
}
