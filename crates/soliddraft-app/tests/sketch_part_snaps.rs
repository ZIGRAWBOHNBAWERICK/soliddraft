//! Drawing with the pointer on the edges and corners of the part: they catch, the relation is
//! kept to the edge or corner itself, the sketch follows the part, and what the part loses is
//! reported and can be mended by dragging the point somewhere else.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Modifiers, PointerButton, Pos2, vec2};
use glam::{Vec3, vec3};
use ribbon::App;
use soliddraft_app::document::{Command, Document, ExtrudeParams, FeatureId, PlaneKind, SketchPlane};
use soliddraft_app::sketch::{ConstraintKind, EntityKind, P2, PointRef, Sketch, SolveStatus};
use soliddraft_app::state::{AppAction, SketchSel, SketchSession, Snap, Tool};
use soliddraft_sketch::inference::PART;

/// A closed outline on the plane at `height` over Top, extruded by `depth`.
fn block(doc: &mut Document, corners: &[(f64, f64)], height: f64, depth: f64) -> (FeatureId, FeatureId) {
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: height };
    let sketch = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: outline(corners) }).unwrap();
    let params = ExtrudeParams { sketch: Some(sketch), depth, ..Default::default() };
    (sketch, doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap())
}

fn outline(corners: &[(f64, f64)]) -> Sketch {
    let mut s = Sketch::new();
    let at = |i: usize| P2::new(corners[i % corners.len()].0, corners[i % corners.len()].1);
    let lines: Vec<_> = (0..corners.len()).map(|i| s.add(EntityKind::Line { a: at(i), b: at(i + 1) }, false)).collect();
    for (i, line) in lines.iter().enumerate() {
        let next = lines[(i + 1) % lines.len()];
        s.constrain(ConstraintKind::Coincident { a: PointRef::new(*line, 1), b: PointRef::new(next, 0) });
    }
    s
}

const SKEWED: [(f64, f64); 4] = [(0.0, 0.0), (50.0, 0.0), (40.0, 30.0), (0.0, 30.0)];

/// A wide plate under a skewed block with a round post on it: heights 0 to 5, 5 to 15, 15 to 20.
fn part() -> (Document, FeatureId, FeatureId) {
    let mut doc = ribbon::blank();
    block(&mut doc, &[(-30.0, -20.0), (80.0, -20.0), (80.0, 50.0), (-30.0, 50.0)], 0.0, 5.0);
    let (outline, block) = block(&mut doc, &SKEWED, 5.0, 10.0);
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 15.0 };
    let post = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut s = Sketch::new();
    s.circle_at(P2::new(15.0, 17.0), 10.0).unwrap();
    doc.apply(Command::EditSketch { id: post, sketch: s }).unwrap();
    let params = ExtrudeParams { sketch: Some(post), depth: 5.0, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    (doc, outline, block)
}

fn launch(doc: Document, plane: SketchPlane) -> App {
    let dir = std::env::temp_dir().join(format!("soliddraft-part-snaps-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("config")).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut app = ribbon::app(doc);
    ribbon::close_tree(&mut app);
    act(&mut app, AppAction::StartSketchOn(plane));
    app
}

/// The block's top, as a click on it picks it.
fn top(doc: &Document) -> SketchPlane {
    let t = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    let up = |f: &&soliddraft_kernel_api::FaceInfo| {
        f.normal.is_some_and(|n| n.z > 0.9) && (f.centroid.z - 15.0).abs() < 1e-6
    };
    SketchPlane::Face { face: doc.face_ref(t.faces.iter().find(up).unwrap().id).unwrap() }
}

fn act(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    app.run_steps(30);
    ribbon::until(app, "the rebuild", |a| !a.state().state.doc.proof_pending());
    app.run_steps(4);
}

fn session(app: &App) -> &SketchSession {
    app.state().state.sketch.as_ref().expect("a sketch is open")
}

fn screen(app: &App, world: Vec3) -> Pos2 {
    let view = &app.state().state.viewport;
    let at = view.camera.project(world, view.rect).unwrap();
    assert!(view.rect.contains(at), "{world:?} is in view");
    at
}

/// Points a few pixels off a place of the part, and says what caught.
fn hover(app: &mut App, world: Vec3) -> Vec<Snap> {
    let at = screen(app, world) + vec2(2.0, -2.5);
    app.hover_at(at);
    app.run_steps(4);
    session(app).snaps.clone()
}

fn click(app: &mut App, world: Vec3) -> Vec<Snap> {
    let snaps = hover(app, world);
    let at = screen(app, world) + vec2(2.0, -2.5);
    ribbon::click_at(app, at);
    ribbon::until(app, "the rebuild", |a| !a.state().state.doc.proof_pending());
    app.run_steps(4);
    snaps
}

fn drag(app: &mut App, from: Pos2, to: Pos2) {
    app.hover_at(from);
    app.run_steps(3);
    let press = |pressed, pos| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.event(press(true, from));
    app.step();
    for i in 1..=8 {
        app.hover_at(from + (to - from) * (i as f32 / 8.0));
        app.step();
    }
    app.event(press(false, to));
    app.run_steps(6);
    ribbon::until(app, "the rebuild", |a| !a.state().state.doc.proof_pending());
    app.run_steps(4);
}

/// Where a point of the open sketch is in the part.
fn place(app: &App, point: PointRef) -> Vec3 {
    let s = session(app);
    let p = s.sketch.point(point).unwrap();
    let at = s.plane.to_world(soliddraft_kernel_api::Point2::new(p.u, p.v));
    vec3(at.x as f32, at.y as f32, at.z as f32)
}

fn near(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-4
}

fn on_part(snaps: &[Snap]) -> bool {
    !snaps.is_empty() && snaps.iter().flat_map(Snap::entities).all(|id| id >= PART)
}

fn relations(app: &App) -> Vec<ConstraintKind> {
    session(app).sketch.constraints.iter().map(|c| c.kind.clone()).collect()
}

#[test]
fn a_sketch_on_a_face_catches_the_part_and_follows_it() {
    let (doc, base, _) = part();
    let plane = top(&doc);
    let mut app = launch(doc, plane);
    act(&mut app, AppAction::SketchTool(Tool::Line));

    // A corner, then the middle of the slanted side.
    let snaps = click(&mut app, vec3(50.0, 0.0, 15.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::Point(_)), "{snaps:?}");
    assert!(session(&app).sketch.is_empty(), "a first click draws nothing yet");
    let snaps = click(&mut app, vec3(45.0, 15.0, 15.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::Midpoint(_)), "{snaps:?}");
    app.key_press(Key::Escape);
    app.run_steps(4);
    app.key_press(Key::Escape);
    app.run_steps(4);
    let s = &session(&app).sketch;
    assert_eq!((s.drawn().count(), s.attachments().count()), (1, 2), "{:?}", s.entities);
    assert_eq!(s.status, SolveStatus::FullyDefined);
    let line = s.drawn().next().unwrap().id;
    let ends = |app: &App| [place(app, PointRef::new(line, 0)), place(app, PointRef::new(line, 1))];
    assert!(near(ends(&app)[0], vec3(50.0, 0.0, 15.0)) && near(ends(&app)[1], vec3(45.0, 15.0, 15.0)));

    // A circle round the post's own centre, out to anywhere on the block's left side.
    act(&mut app, AppAction::SketchTool(Tool::Circle));
    let snaps = click(&mut app, vec3(15.0, 17.0, 15.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::Point(p) if p.index == 0), "{snaps:?}");
    let snaps = click(&mut app, vec3(0.0, 21.0, 15.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::On(_)), "{snaps:?}");
    let circle = curve(&app);
    assert!(near(place(&app, PointRef::new(circle, 0)), vec3(15.0, 17.0, 15.0)));
    // Another drawn out to the post's own wall is the post's size, and stays it.
    click(&mut app, vec3(15.0, 17.0, 15.0));
    let snaps = click(&mut app, vec3(20.0, 17.0, 15.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::On(_)), "{snaps:?}");
    assert!(relations(&app).iter().any(|r| matches!(r, ConstraintKind::Equal { .. })), "{:?}", relations(&app));

    // The plate's corner beyond the block shows and catches. What the block hides does not:
    // straight below the block's top there is only the plate.
    act(&mut app, AppAction::SketchTool(Tool::Point));
    assert!(on_part(&hover(&mut app, vec3(80.0, 50.0, 5.0))));
    assert!(hover(&mut app, vec3(25.0, 10.0, 0.0)).is_empty());

    // With the key held nothing of the part catches, and the hint says which key that is.
    assert!(on_part(&hover(&mut app, vec3(40.0, 30.0, 15.0))));
    assert!(ribbon::painted(&app).iter().any(|t| t.text.contains("hold Ctrl to ignore the part")));
    app.event(egui::Event::ModifiersChanged(Modifiers::CTRL));
    assert!(hover(&mut app, vec3(40.0, 30.0, 15.0)).is_empty());
    app.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    assert!(on_part(&hover(&mut app, vec3(40.0, 30.0, 15.0))));

    // One relation goes with Delete, and with it the corner only it named.
    act(&mut app, AppAction::SketchTool(Tool::Select));
    let corner = session(&app).sketch.constraints[0].id;
    app.state_mut().state.sketch.as_mut().unwrap().selection = vec![SketchSel::Constraint(corner)];
    app.key_press(Key::Delete);
    app.run_steps(6);
    ribbon::until(&mut app, "the rebuild", |a| !a.state().state.doc.proof_pending());
    assert_eq!(session(&app).sketch.attachments().count(), 3);
    app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    app.run_steps(6);
    ribbon::until(&mut app, "the rebuild", |a| !a.state().state.doc.proof_pending());
    assert_eq!(session(&app).sketch.attachments().count(), 4);

    // The block grows: the sketch is where it was drawn on it.
    act(&mut app, AppAction::ExitSketch);
    let id = app.state().state.doc.features.last().unwrap().id;
    let wider = outline(&[(-5.0, -4.0), (70.0, -4.0), (58.0, 32.0), (-5.0, 32.0)]);
    act(&mut app, AppAction::Command(Command::EditSketch { id: base, sketch: wider }));
    act(&mut app, AppAction::EditSketch(id));
    assert!(near(ends(&app)[0], vec3(70.0, -4.0, 15.0)), "{:?}", ends(&app));
    assert!(near(ends(&app)[1], vec3(64.0, 14.0, 15.0)), "{:?}", ends(&app));
    // The first circle still passes a place on the left side, which is 5 mm further out.
    let s = session(&app);
    let on = s.sketch.constraints.iter().find_map(|c| match c.kind {
        ConstraintKind::PointOn { point, entity } if entity == circle => Some(point),
        _ => None,
    });
    let rim = place(&app, on.expect("the circle keeps what it was drawn out to"));
    let (centre, radius) = (place(&app, PointRef::new(circle, 0)), s.sketch.entity(circle).unwrap().radius().unwrap());
    assert!((rim.x + 5.0).abs() < 1e-4 && (f64::from(rim.distance(centre)) - radius).abs() < 1e-4, "{rim:?} {radius}");
}

/// The last curve drawn, not the points that keep it in place.
fn curve(app: &App) -> u32 {
    session(app).sketch.drawn().filter(|e| !e.is_point()).last().unwrap().id
}

/// An outline drawn over the part corner by corner is one closed profile, tied to it all round.
#[test]
fn a_line_traced_round_the_part_closes_where_it_began() {
    let (doc, base, _) = part();
    let plane = top(&doc);
    let mut app = launch(doc, plane);
    let trace = |app: &mut App, corners: &[(f32, f32)], height: f32| {
        act(app, AppAction::SketchTool(Tool::Line));
        let before = session(app).sketch.drawn().count();
        for (x, y) in corners.iter().chain(&corners[..1]) {
            let snaps = click(app, vec3(*x, *y, height));
            assert!(matches!(snaps[..], [Snap::Point(_)]), "{x}, {y}: {snaps:?}");
        }
        assert!(session(app).pending.is_empty(), "the outline ends the chain");
        let s = &session(app).sketch;
        assert_eq!(s.drawn().count() - before, corners.len(), "{:?}", s.entities);
        assert_eq!(s.status, SolveStatus::FullyDefined);
    };
    // The block's top, whose corner on the origin ends a chain as the origin always did.
    trace(&mut app, &[(0.0, 0.0), (50.0, 0.0), (40.0, 30.0), (0.0, 30.0)], 15.0);
    assert_eq!(session(&app).sketch.regions().unwrap().len(), 1);
    act(&mut app, AppAction::ExitSketch);
    // The wide plate below it, from a plane over both.
    act(&mut app, AppAction::StartSketchOn(SketchPlane::Reference { plane: PlaneKind::Top, offset: 40.0 }));
    trace(&mut app, &[(80.0, -20.0), (80.0, 50.0), (-30.0, 50.0), (-30.0, -20.0)], 5.0);
    assert_eq!(session(&app).sketch.regions().unwrap().len(), 1);
    act(&mut app, AppAction::ExitSketch);

    // The block changes, and the outline drawn on it is still its outline.
    let traced = app.state().state.doc.features.iter().rev().nth(1).unwrap().id;
    let wider = [(0.0, 0.0), (70.0, 0.0), (58.0, 36.0), (0.0, 36.0)];
    act(&mut app, AppAction::Command(Command::EditSketch { id: base, sketch: outline(&wider) }));
    act(&mut app, AppAction::EditSketch(traced));
    let s = &session(&app).sketch;
    let starts: Vec<Vec3> = s.drawn().map(|e| place(&app, PointRef::new(e.id, 0))).collect();
    let on = |(x, y): &(f64, f64)| starts.iter().any(|p| near(*p, vec3(*x as f32, *y as f32, 15.0)));
    assert!(starts.len() == 4 && wider.iter().all(on), "{starts:?}");
}

/// The part sets the size of its own edge: typed over or not, it is measured and follows.
#[test]
fn a_size_of_an_edge_of_the_part_measures_it() {
    let (doc, base, _) = part();
    let plane = top(&doc);
    let mut app = launch(doc, plane);
    // Something drawn, since leaving a sketch with nothing in it drops it.
    act(&mut app, AppAction::SketchTool(Tool::Point));
    click(&mut app, vec3(28.0, 9.0, 15.0));
    act(&mut app, AppAction::SketchTool(Tool::Dimension));
    for at in [vec3(0.0, 12.0, 15.0), vec3(-12.0, 12.0, 15.0)] {
        click(&mut app, at);
    }
    let measured = |app: &App| {
        let s = &session(app).sketch;
        assert_eq!((s.constraints.len(), &s.status), (1, &SolveStatus::UnderDefined), "{:?}", s.constraints);
        assert!(s.constraints[0].is_reference());
        s.constraints[0].display_value(s).unwrap()
    };
    assert!((measured(&app) - 30.0).abs() < 1e-6);
    assert!(session(&app).dim_edit.is_none(), "there is no value to type");
    act(&mut app, AppAction::ExitSketch);
    let id = app.state().state.doc.features.last().unwrap().id;
    let taller = outline(&[(0.0, 0.0), (50.0, 0.0), (40.0, 36.0), (0.0, 36.0)]);
    act(&mut app, AppAction::Command(Command::EditSketch { id: base, sketch: taller }));
    act(&mut app, AppAction::EditSketch(id));
    assert!((measured(&app) - 36.0).abs() < 1e-6);
}

/// Hiding the part and showing it again reads its edges anew. A line begun before still knows
/// the side it began on.
#[test]
fn a_line_keeps_the_side_it_began_on_while_the_part_is_hidden_and_shown() {
    let (doc, ..) = part();
    let plane = top(&doc);
    let mut app = launch(doc, plane);
    act(&mut app, AppAction::SketchTool(Tool::Line));
    let first = click(&mut app, vec3(48.0, 6.0, 15.0));
    for show in [false, true] {
        act(&mut app, AppAction::SetBodyVisible(show));
        hover(&mut app, vec3(30.0, 10.0, 15.0));
    }
    let second = click(&mut app, vec3(42.0, 24.0, 15.0));
    assert!(on_part(&first) && on_part(&second) && first != second, "{first:?} {second:?}");
    let s = &session(&app).sketch;
    let side = s.attachments().next().unwrap().id;
    assert_eq!(s.attachments().count(), 1);
    assert_eq!(s.constraints.len(), 2, "{:?}", s.constraints);
    for c in &s.constraints {
        assert!(c.entities().contains(&side) && !c.is_dangling(s), "{c:?}");
    }
}

#[test]
fn a_sketch_on_a_plane_takes_edges_seen_through_it_and_directions() {
    let (doc, ..) = part();
    let mut app = launch(doc, SketchPlane::Reference { plane: PlaneKind::Front, offset: 0.0 });
    act(&mut app, AppAction::SketchTool(Tool::Line));
    // Seen from the front: the block's corner stands off the plane, and is taken along it.
    let snaps = click(&mut app, vec3(50.0, 0.0, 15.0));
    assert!(on_part(&snaps), "{snaps:?}");
    let snaps = click(&mut app, vec3(-30.0, -20.0, 5.0));
    assert!(on_part(&snaps) && matches!(snaps[0], Snap::Point(_)), "{snaps:?}");
    app.key_press(Key::Escape);
    app.run_steps(4);
    let line = session(&app).sketch.drawn().last().unwrap().id;
    assert!(near(place(&app, PointRef::new(line, 1)), vec3(-30.0, 0.0, 5.0)), "on the plane, below the corner");

    // From above, a line leaves the slanted side square to it.
    act(&mut app, AppAction::ExitSketch);
    act(&mut app, AppAction::StartSketchOn(SketchPlane::Reference { plane: PlaneKind::Top, offset: 40.0 }));
    act(&mut app, AppAction::SketchTool(Tool::Line));
    let snaps = click(&mut app, vec3(48.0, 6.0, 15.0));
    assert!(matches!(snaps[..], [Snap::On(_)]), "{snaps:?}");
    // The side runs (-1, 3); square to it is (3, 1).
    let snaps = click(&mut app, vec3(66.0, 12.0, 15.0));
    assert!(matches!(snaps[..], [Snap::Perpendicular(_)]), "{snaps:?}");
    assert!(relations(&app).iter().any(|r| matches!(r, ConstraintKind::Perpendicular { .. })));
}

#[test]
fn a_size_to_an_edge_and_a_point_dragged_onto_another_mend_what_the_part_lost() {
    let (doc, _, block) = part();
    // On the plate, so the block can go and leave the sketch its plane.
    let mut app = launch(doc, SketchPlane::Reference { plane: PlaneKind::Top, offset: 30.0 });
    act(&mut app, AppAction::SketchTool(Tool::Line));
    click(&mut app, vec3(40.0, 30.0, 15.0));
    click(&mut app, vec3(60.0, 45.0, 5.0));
    app.key_press(Key::Escape);
    app.run_steps(4);
    let line = session(&app).sketch.drawn().last().unwrap().id;
    // Smart Dimension from the free end to the plate's right side.
    act(&mut app, AppAction::SketchTool(Tool::Dimension));
    let end = screen(&app, place(&app, PointRef::new(line, 1)));
    ribbon::click_at(&mut app, end);
    let side = screen(&app, vec3(80.0, 20.0, 5.0));
    ribbon::click_at(&mut app, side);
    let label = screen(&app, vec3(70.0, 10.0, 5.0));
    ribbon::click_at(&mut app, label);
    app.run_steps(6);
    let size = relations(&app).into_iter().find_map(|r| match r {
        ConstraintKind::PointLineDistance { value, .. } => Some(value),
        _ => None,
    });
    let away = f64::from(80.0 - place(&app, PointRef::new(line, 1)).x);
    assert!(size.is_some_and(|v| (v - away).abs() < 1e-3), "{:?}", relations(&app));
    app.key_press(Key::Escape);
    app.run_steps(4);
    act(&mut app, AppAction::ExitSketch);
    let id = app.state().state.doc.features.last().unwrap().id;
    assert_eq!(app.state().state.doc.repair_count(), 0);

    // The block goes, and the corner the line started on with it.
    act(&mut app, AppAction::Command(Command::Suppress { id: block, suppressed: true }));
    assert_eq!(app.state().state.doc.repair_count(), 1, "the browser counts the sketch");
    act(&mut app, AppAction::EditSketch(id));
    let lost = |app: &App| {
        let s = &session(app).sketch;
        s.constraints.iter().filter(|c| s.lost_its_source(c)).count()
    };
    assert_eq!(lost(&app), 1);
    let start = place(&app, PointRef::new(line, 0));
    assert!(near(start, vec3(40.0, 30.0, 30.0)), "it stays where it was: {start:?}");
    // Dragged onto the plate's far side it is attached there, and nothing is left to mend.
    let (from, to) = (screen(&app, start), screen(&app, vec3(20.0, 50.0, 5.0)));
    drag(&mut app, from, to + vec2(1.0, 2.0));
    assert_eq!(lost(&app), 0, "{:?}", session(&app).sketch.links);
    assert_eq!(app.state().state.doc.repair_count(), 0);
    let now = place(&app, PointRef::new(line, 0));
    assert!((now.y - 50.0).abs() < 1e-4, "{now:?}");
}
