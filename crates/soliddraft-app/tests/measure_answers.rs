//! Measure answers any two things clicked, in a part, an assembly and a drawing: real pointer
//! clicks through the id buffer and the sheet, read off the card beside the pointer.

#[path = "support/measure_window.rs"]
mod window;

use egui::{Key, Modifiers, Pos2};
use egui_kittest::kittest::Queryable;
use glam::Vec3;
use serde_json::{Value, json};
use soliddraft_app::{
    app_tools::AppTools,
    assembly::AssemblyAction,
    document::{
        Command, CutParams, Document, ExtrudeParams, FilletParams, PlaneKind, ProfileKind, Selection, SketchPlane,
    },
    drawing::DrawingAction,
    import::{Preview, Review, commit},
    sketch::{EntityKind, P2, Sketch},
    state::{AppAction, AppState},
};
use soliddraft_assembly::{ComponentId, OccurrencePath};
use soliddraft_assistant::{Caller, tools::call_checked};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use window::App;

// Each case owns the GPU contexts and the process-wide config override.
static GPU: Mutex<()> = Mutex::new(());

fn gpu_lock() -> MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn rectangle(a: P2, b: P2) -> Sketch {
    let mut s = Sketch::new();
    let corners = [a, P2::new(b.u, a.v), b, P2::new(a.u, b.v)];
    for i in 0..4 {
        s.add(EntityKind::Line { a: corners[i], b: corners[(i + 1) % 4] }, false);
    }
    s
}

/// A 60 x 40 x 20 block with a slot along x, 10 wide and 8 deep, that parts its top into two
/// faces of one name, and a bore of radius 4 through its front half.
fn slotted_block() -> Document {
    let mut doc = Document::new("Slotted", Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
    let sketch = |doc: &mut Document, plane, sketch| {
        let plane = SketchPlane::Reference { plane, offset: 0.0 };
        let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
        doc.apply(Command::EditSketch { id, sketch }).unwrap();
        id
    };
    let block = sketch(&mut doc, PlaneKind::Top, rectangle(P2::ZERO, P2::new(60.0, 40.0)));
    let params = ExtrudeParams { sketch: Some(block), depth: 20.0, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    let cut = |doc: &mut Document, sketch| {
        let params = CutParams {
            sketch,
            depth: 80.0,
            through_all: true,
            flip: true,
            up_to: None,
            draft: None,
            choices: Default::default(),
        };
        doc.apply(Command::AddCut { params }).unwrap();
    };
    let slot = sketch(&mut doc, PlaneKind::Right, rectangle(P2::new(15.0, 12.0), P2::new(25.0, 30.0)));
    cut(&mut doc, slot);
    let mut circle = Sketch::new();
    circle.add(EntityKind::Circle { center: P2::new(45.0, 7.0), radius: 4.0 }, false);
    let bore = sketch(&mut doc, PlaneKind::Top, circle);
    cut(&mut doc, bore);
    doc.selection = None;
    doc
}

/// What the card says: the lines, then X, Y and Z when they show.
fn answer(h: &App<'_>) -> String {
    let m = &h.state().state.measure;
    let answer = m.answer().unwrap_or_else(|| panic!("no answer: {}", m.bar()));
    answer.text(m.shows_along())
}

/// Runs frames until nothing is worked out beside the window any more.
fn worked_out(h: &mut App<'_>) {
    let until = Instant::now() + window::HANG;
    while h.state().state.measure.is_working() {
        assert!(Instant::now() < until, "the answer never arrived");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn part_click(h: &mut App<'_>, at: [f32; 3]) {
    let pos = window::screen_of(h, Vec3::from(at));
    window::click_at(h, pos);
    h.run_steps(3);
    worked_out(h);
    if h.state().state.measure.answer().is_none() {
        window::snapshot(h, "answers-no-answer");
        panic!("nothing measured at {at:?}, {pos:?}: selected {:?}", h.state().state.doc.selection);
    }
}

fn button(h: &mut App<'_>, name: &str) {
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, name).next().unwrap().click();
    h.run_steps(8);
}

#[test]
fn any_two_things_of_a_part_answer_at_the_pointer() {
    let _gpu = gpu_lock();
    let Some(mut h) = window::window(slotted_block(), "answers-part") else { return };
    window::button(&mut h, "Inspect tab");
    window::button(&mut h, "Measure");
    window::close_details(&mut h);
    h.key_press(Key::Z);
    window::settle(&mut h);
    window::close_details(&mut h);

    // One click on a face: its area. Two halves of one named cap, then the slot's floor: no
    // face here needs a name of its own.
    part_click(&mut h, [15.0, 32.0, 20.0]);
    assert_eq!(answer(&h), "Area: 900 mm²");
    // The one number there is copies from the card, and the click picks nothing under it.
    for (at, copied) in
        [(h.get_by_label("Copy").rect(), "Area: 900 mm²"), (h.get_by_label("900 mm²").rect(), "900 mm²")]
    {
        h.hover_at(at.center());
        h.run_steps(3);
        for pressed in [true, false] {
            let (pos, button) = (at.center(), egui::PointerButton::Primary);
            h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
            h.step();
        }
        let commands = &h.output().platform_output.commands;
        let took = commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == copied));
        assert!(took, "{copied} was not copied");
        h.run_steps(3);
        assert_eq!(h.state().state.measure.picks.len(), 1, "the card took the click");
    }
    part_click(&mut h, [15.0, 7.0, 20.0]);
    assert_eq!(answer(&h), "Distance: 10 mm\nAngle: 0°", "X, Y and Z are off between faces");
    part_click(&mut h, [30.0, 0.0, 9.0]);
    assert_eq!(answer(&h), "Distance: 25 mm\nAngle: 90°", "a third pick replaces the second");
    window::snapshot(&mut h, "answers-part-faces");

    // The switch brings the steps along the axes, and the text goes to the clipboard.
    h.get_by_label("X Y Z").click();
    h.run_steps(3);
    assert_eq!(answer(&h), "Distance: 25 mm\nAngle: 90°\nX: 0 mm\nY: 25 mm\nZ: 0 mm");
    h.event(egui::Event::Copy);
    h.step();
    let copied = h.output().platform_output.commands.iter().any(
        |c| matches!(c, egui::OutputCommand::CopyText(text) if text.contains("Distance: 25 mm") && text.contains("Y: 25 mm")),
    );
    assert!(copied, "Ctrl+C copies what is shown");

    // Escape drops the answer, then closes Measure.
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().state.measure.open && h.state().state.measure.picks.is_empty());
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().state.measure.open);
    window::button(&mut h, "Measure");
    window::close_details(&mut h);

    // Corner to corner shows X, Y and Z unasked.
    part_click(&mut h, [60.0, 0.0, 20.0]);
    assert_eq!(answer(&h), "Point: 60, 0, 20 mm");
    part_click(&mut h, [0.0, 0.0, 20.0]);
    assert_eq!(answer(&h), "Distance: 60 mm\nX: 60 mm\nY: 0 mm\nZ: 0 mm");
    h.key_press(Key::Escape);

    // The bore's rim leads with its diameter, and reads its distance from the top front edge
    // from its side and from its centre.
    part_click(&mut h, [45.0, 11.0, 20.0]);
    assert!(answer(&h).starts_with("Diameter: 8 mm\nRadius: 4 mm\nLength: 25.133 mm"), "{}", answer(&h));
    part_click(&mut h, [20.0, 0.0, 20.0]);
    assert!(answer(&h).starts_with("Distance: 3 mm\nFrom the centre: 7 mm"), "{}", answer(&h));
    window::snapshot(&mut h, "answers-part-rim");
}

fn tool(state: &mut AppState, name: &str, arguments: Value) {
    let out = call_checked(&mut AppTools { state }, name, arguments, &Caller::Mcp { client: "test".into() });
    assert!(!out.is_error, "{name}: {}", out.content);
}

fn load(h: &mut App<'_>) {
    let until = Instant::now() + window::HANG;
    loop {
        h.run_steps(4);
        if !h.state().state.assembly.session.as_ref().expect("an open assembly").doc.is_loading() {
            break;
        }
        assert!(Instant::now() < until, "the assembly did not load");
    }
    h.run_steps(12);
}

fn assembly_click(h: &mut App<'_>, at: [f32; 3]) {
    let s = h.state().state.assembly.session.as_ref().unwrap();
    let pos = s.viewport.camera.project(Vec3::from(at), s.viewport.rect).unwrap();
    click(h, pos);
}

fn click(h: &mut App<'_>, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(6);
    for pressed in [true, false] {
        let button = egui::PointerButton::Primary;
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(4);
    worked_out(h);
}

#[test]
fn components_are_measured_where_they_stand_imported_ones_too() {
    let _gpu = gpu_lock();
    let Some(mut h) = window::window(soliddraft_app::startup::new_document(), "answers-assembly") else { return };
    let dir = std::env::temp_dir().join(format!("soliddraft-measure-answers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b, c) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("c.dwprt"));
    // An imported block of 20 x 16 x 6 mm that is not exact.
    let mut imported = Document::new("Bored", soliddraft_app::startup::kernel());
    let source = include_bytes!("data/bored-block.step").to_vec();
    let preview = Preview::from_bytes(&imported, "bored-block.step", source).unwrap();
    commit(&mut imported, &preview, &Review::default()).unwrap();
    std::fs::write(&c, imported.model().to_bytes().unwrap()).unwrap();
    {
        let st = &mut h.state_mut().state;
        let part = |st: &mut AppState, file, width: f64, height: f64, depth: f64| {
            let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": height });
            tool(st, "sketch", json!({ "plane": "top", "shapes": [shape] }));
            tool(st, "extrude", json!({ "sketch": "Sketch1", "depth": depth, "flip": false }));
            tool(st, "save", json!({ "path": file }));
        };
        part(st, &a, 40.0, 30.0, 10.0);
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
        tool(st, "new_part", json!({}));
        part(st, &b, 20.0, 10.0, 6.0);
        tool(st, "show_assembly", json!({}));
        let half = std::f64::consts::FRAC_1_SQRT_2;
        for (file, translation, rotation) in
            [(&b, [60.0, 0.0, 30.0], [0.0, half, 0.0, half]), (&c, [-50.0, 0.0, 25.0], [0.0, 0.0, 0.0, 1.0])]
        {
            let placement = json!({ "translation": translation, "rotation": rotation });
            tool(st, "insert_component", json!({ "paths": [file], "placement": placement }));
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    load(&mut h);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(8);
    window::button(&mut h, "Inspect tab");
    button(&mut h, "Measure");
    assert!(h.state().state.measure.open, "the assembly's own Measure button");

    let chosen = |h: &App<'_>| h.state().state.assembly.session.as_ref().unwrap().selected.clone();
    let before = chosen(&h);
    // The top of A at z = 10, and B turned a quarter about y: its base looks along -x at
    // x = 60, and its lowest edge is at z = 20.
    assembly_click(&mut h, [-12.0, 8.0, 10.0]);
    assert_eq!(answer(&h), "Area: 1200 mm²");
    assert_eq!(chosen(&h), before, "a pick selects no component");
    let sides = |h: &mut App<'_>, at| {
        assembly_click(h, at);
        answer(h)
    };
    let front = sides(&mut h, [63.0, -5.0, 30.0]);
    assert!(front.ends_with("Angle: 90°"), "{front}");
    let bar = h.get_by_label(&h.state().state.measure.bar()).rect();
    assert!(bar.bottom() <= h.state().state.assembly.session.as_ref().unwrap().viewport.rect.top(), "{bar:?}");
    window::snapshot(&mut h, "answers-assembly");

    // The imported block's top, 6 above its base at z = 25, says about.
    let top = sides(&mut h, [-55.0, -4.0, 31.0]);
    let distance = h.state().state.measure.answer().unwrap().lines[0].value.clone();
    assert!(distance.starts_with("about "), "{top}");
    // Its nearest corner is 20 to the side of A's edge and 21 above its top.
    let expected = (20.0_f64 * 20.0 + 21.0 * 21.0).sqrt();
    let shown: f64 = distance.trim_start_matches("about ").trim_end_matches(" mm").parse().unwrap();
    assert!((shown - expected).abs() < 0.05, "{distance} is not {expected}");
    let note = h.state().state.measure.answer().unwrap().note(false).unwrap();
    assert!(note.starts_with("About: within 0."), "{note}");
    assert!(top.ends_with(&note), "what is copied says how close it is: {top}");

    // A component that moves takes its answer along.
    let path = OccurrencePath::from(ComponentId(4));
    let picks = h.state().state.measure.picks.len();
    assembly_click(&mut h, [63.0, -5.0, 30.0]);
    assert!(h.state().state.assembly.session.as_ref().unwrap().doc.table().find(&path).is_some() && picks == 2);
    let before = answer(&h);
    let mut placement = h.state().state.assembly.session.as_ref().map(|s| {
        let table = s.doc.table();
        table.world(table.find(&path).unwrap())
    });
    placement.as_mut().unwrap().translation.z += 15.0;
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Place(path, placement.unwrap())));
    h.run_steps(6);
    worked_out(&mut h);
    assert_ne!(answer(&h), before, "the answer follows the part");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Picks follow what they were made on over an edit, and go when it goes. A block gets deeper:
/// its two far faces stay picked and are further apart. An edge that is rounded off is gone.
#[test]
fn picks_follow_their_faces_over_an_edit_or_go() {
    let _gpu = gpu_lock();
    let mut doc = Document::new("Block", Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
    let block = |depth: f64| ExtrudeParams {
        profile: ProfileKind::Rectangle { width: 40.0, height: 30.0 },
        depth,
        ..Default::default()
    };
    let id = doc.apply(Command::AddExtrude { params: block(10.0), via_assistant: false }).unwrap().unwrap();
    let Some(mut h) = window::window(doc, "answers-follow") else { return };
    window::button(&mut h, "Inspect tab");
    button(&mut h, "Measure");
    h.key_press(Key::Z);
    window::settle(&mut h);
    // The top face and the front edge of the foot: 10 between their levels.
    part_click(&mut h, [5.0, 5.0, 10.0]);
    part_click(&mut h, [-10.0, -15.0, 0.0]);
    worked_out(&mut h);
    assert!(answer(&h).starts_with("Distance: 10 mm"), "{}", answer(&h));
    let edit = Command::EditExtrude { id, params: block(25.0) };
    h.state_mut().state.doc.apply(edit).unwrap();
    window::settle(&mut h);
    worked_out(&mut h);
    assert_eq!(h.state().state.measure.picks.len(), 2, "both are still there");
    assert!(answer(&h).starts_with("Distance: 25 mm"), "{}", answer(&h));
    // Round that very edge off: it is no more, and nothing takes its place.
    let edge = h.state().state.measure.picks.iter().find_map(|pick| match pick {
        soliddraft_app::measure::Pick::Part { selection: Selection::Edge(edge), .. } => Some(*edge),
        _ => None,
    });
    let doc = &mut h.state_mut().state.doc;
    let edges = vec![doc.model().edge_ref(edge.expect("the edge is still picked")).unwrap()];
    doc.apply(Command::AddFillet { params: FilletParams { edges, radius: 3.0, style: Default::default() } }).unwrap();
    window::settle(&mut h);
    assert!(h.state().state.measure.picks.is_empty(), "{:?}", h.state().state.measure.picks);
}

/// Two sketches on the top plane, each extruded; the second joins or stands alone.
fn sketched(st: &mut AppState, bodies: &[(Value, f64)], joined: bool, to: &std::path::Path) {
    for (i, (shapes, depth)) in bodies.iter().enumerate() {
        tool(st, "sketch", json!({ "plane": "top", "shapes": shapes }));
        let sketch = format!("Sketch{}", i + 1);
        tool(st, "extrude", json!({ "sketch": sketch, "depth": depth, "flip": false, "merge": i == 0 || joined }));
    }
    tool(st, "save", json!({ "path": to }));
}

/// What one click says. Escape drops the answer after it; with nothing picked it would close
/// Measure.
fn pick_words(h: &mut App<'_>, at: [f32; 3], shot: Option<&str>) -> String {
    assembly_click(h, at);
    let said = answer(h);
    if let Some(name) = shot {
        window::snapshot(h, name);
    }
    h.key_press(Key::Escape);
    h.run_steps(3);
    said
}

/// A part of two bodies, a pin with 0.02 around it in a block's hole, and two shafts of which
/// one leans a degree on the other: each click reads the body it is on, and a centre line says
/// what it is between.
#[test]
fn a_click_reads_the_body_under_it_and_askew_axes_say_so() {
    let _gpu = gpu_lock();
    let Some(mut h) = window::window(soliddraft_app::startup::new_document(), "answers-bodies") else { return };
    let dir = std::env::temp_dir().join(format!("soliddraft-measure-bodies-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let round = |diameter: f64| json!({ "shape": "circle", "center": [0, 0, 0], "diameter": diameter });
    let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    {
        let st = &mut h.state_mut().state;
        let file = |name: &str| dir.join(format!("{name}.dwprt"));
        let pinned = [(json!([block, round(10.0)]), 10.0), (json!([round(9.96)]), 10.0)];
        sketched(st, &pinned, false, &file("pinned"));
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
        for (name, diameter, length) in [("short", 6.0, 10.0), ("long", 8.0, 200.0)] {
            tool(st, "new_part", json!({}));
            sketched(st, &[(json!([round(diameter)]), length)], true, &file(name));
        }
        tool(st, "show_assembly", json!({}));
        let half = 0.5_f64.to_radians();
        let leaning = [0.0, -half.sin(), 0.0, half.cos()];
        for (name, x, rotation) in [("short", 60.0, [0.0, 0.0, 0.0, 1.0]), ("long", 80.0, leaning)] {
            let placement = json!({ "translation": [x, 0, 0], "rotation": rotation });
            tool(st, "insert_component", json!({ "paths": [file(name)], "placement": placement }));
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    load(&mut h);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(8);
    window::button(&mut h, "Inspect tab");
    button(&mut h, "Measure");

    // The pin's flat end: a disc of 77.9 mm², not the hole around it.
    let disc = pick_words(&mut h, [0.0, 0.0, 10.0], Some("answers-pin"));
    assert_eq!(disc, "Area: 77.913 mm²", "pi times 4.98 squared");
    assert_eq!(pick_words(&mut h, [15.0, -15.0, 10.0], None), "Area: 1521.460 mm²", "1600 less the hole");

    // The outline has nothing of the part on its far side. A click there still takes the corner.
    let at = |h: &App<'_>, p: [f32; 3]| {
        let s = h.state().state.assembly.session.as_ref().unwrap();
        s.viewport.camera.project(Vec3::from(p), s.viewport.rect).unwrap()
    };
    let (corner, middle) = (at(&h, [-20.0, -20.0, 10.0]), at(&h, [0.0, 0.0, 5.0]));
    click(&mut h, corner + (corner - middle).normalized() * 4.0);
    assert_eq!(answer(&h), "Point: −20, −20, 10 mm");
    h.key_press(Key::Escape);
    h.run_steps(3);

    // One degree is not parallel: the lines meet, far above both shafts.
    let camera = |h: &App<'_>, at: Vec3| {
        let s = h.state().state.assembly.session.as_ref().unwrap();
        (s.viewport.camera.eye() - at).normalize()
    };
    for (x, radius, z) in [(60.0, 3.0, 5.0), (79.0, 4.0, 60.0)] {
        let middle = Vec3::new(x, 0.0, z);
        let to = camera(&h, middle);
        let side = Vec3::new(to.x, to.y, 0.0).normalize() * radius;
        assembly_click(&mut h, (middle + side).to_array());
    }
    let said = answer(&h);
    assert!(said.contains("\nBetween the axis lines: 0 mm\nAngle: 1°"), "{said}");
    assert!(!said.contains("Centre to centre"), "{said}");
    window::snapshot(&mut h, "answers-askew");

    // In inches, copy and all.
    h.state_mut().state.display_unit = soliddraft_app::state::DisplayUnit::In;
    h.run_steps(3);
    worked_out(&mut h);
    let said = answer(&h);
    assert!(said.contains("\nBetween the axis lines: 0 in\nAngle: 1°") && !said.contains("mm"), "{said}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A T from the front, a bar of 60 x 10 on a stem of 30 x 10, extruded 12: from above, the
/// bar's top edge lies over the stem's foot and the bar's two undersides. The line that is seen
/// is the 60 long one, wherever it is clicked, in a section and a detail as well.
#[test]
fn the_edge_in_front_is_measured_wherever_its_line_is_clicked() {
    let _gpu = gpu_lock();
    let mut doc = Document::new("Tee", Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()));
    let plane = SketchPlane::Reference { plane: PlaneKind::Front, offset: 0.0 };
    let sketch = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut tee = Sketch::new();
    let points = [(15., 0.), (45., 0.), (45., 10.), (60., 10.), (60., 20.), (0., 20.), (0., 10.), (15., 10.)]
        .map(|(u, v)| P2::new(u, v));
    for i in 0..points.len() {
        tee.add(EntityKind::Line { a: points[i], b: points[(i + 1) % points.len()] }, false);
    }
    doc.apply(Command::EditSketch { id: sketch, sketch: tee }).unwrap();
    let params = ExtrudeParams { sketch: Some(sketch), depth: 12.0, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    doc.selection = None;
    let body = doc.model().body().unwrap();
    let bbox = doc.kernel().topology(body).unwrap().bbox;
    let Some(mut h) = window::window(doc, "answers-tee") else { return };
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::D);
    h.run_steps(4);
    h.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
    window::settle(&mut h);
    h.state_mut().state.run_command(soliddraft_app::commands::get("drawing_measure").unwrap());
    h.run_steps(4);
    let view = |h: &App<'_>, name: &str| {
        let s = h.state().state.drawing.session.as_ref().unwrap();
        let named = |v: &&soliddraft_drawing::View| {
            soliddraft_drawing::project::view_label_in(&s.doc.drawing, s.sheet(), v) == name
        };
        s.sheet().views.iter().find(named).unwrap_or_else(|| panic!("no {name}")).id
    };
    let click_in = |h: &mut App<'_>, name: &str, p: [f64; 3]| {
        let view = view(h, name);
        let at = h.state().state.drawing.session.as_ref().unwrap().screen_of_model(view, p.into()).unwrap();
        click(h, at);
    };
    let click_at = |h: &mut App<'_>, p: [f64; 3]| click_in(h, "Top view", p);
    let escape = |h: &mut App<'_>| {
        h.key_press(Key::Escape);
        h.run_steps(3);
    };
    for y in [bbox.min.y, bbox.max.y] {
        for x in [5.0, 22.0, 30.0, 52.0] {
            click_at(&mut h, [x, y, 20.0]);
            assert_eq!(answer(&h), "Length: 60 mm", "at {x}, {y}");
            escape(&mut h);
        }
    }
    window::snapshot(&mut h, "answers-tee");
    // From that edge to the far one: at the top of the bar, 12 apart.
    click_at(&mut h, [5.0, bbox.min.y, 20.0]);
    click_at(&mut h, [30.0, bbox.max.y, 20.0]);
    assert_eq!(answer(&h), "Distance: 12 mm\nAngle: 0°");
    escape(&mut h);

    // Magnified, the same line is still the bar's, and the card says the detail shows a part.
    let centre = [5.0, bbox.min.y, 20.0];
    let st = &mut h.state_mut().state;
    tool(st, "drawing_detail", json!({ "view": "Top view", "center": centre, "radius": 4, "factor": 2 }));
    // Cut through the bar, the outline of the cut lies over the same undersides and foot.
    let through = [30.0, (bbox.min.y + bbox.max.y) / 2.0, 15.0];
    let cut = json!({ "view": "Front view", "through": through, "direction": "horizontal", "flip": false });
    tool(st, "drawing_section", cut);
    window::settle(&mut h);
    let labels = {
        let s = h.state().state.drawing.session.as_ref().unwrap();
        let views =
            s.sheet().views.iter().map(|v| soliddraft_drawing::project::view_label_in(&s.doc.drawing, s.sheet(), v));
        views.collect::<Vec<_>>()
    };
    let named = |what: &str| labels.iter().find(|label| label.starts_with(what)).expect("the new view").clone();
    click_in(&mut h, &named("Detail"), [6.0, bbox.min.y, 20.0]);
    assert_eq!(answer(&h), "Length: 60 mm\nThe whole edge. The view shows part of it");
    window::snapshot(&mut h, "answers-tee-detail");
    escape(&mut h);
    for x in [5.0, 30.0] {
        click_in(&mut h, &named("Section"), [x, bbox.min.y, 15.0]);
        assert!(answer(&h).starts_with("Length in this view: 60 mm"), "at {x}: {}", answer(&h));
        escape(&mut h);
    }
    window::snapshot(&mut h, "answers-tee-section");
}

/// What an answer says after `label`: the number, and by how much it may be off.
fn said(answer: &str, label: &str) -> Option<(f64, f64)> {
    let value = answer.lines().find_map(|line| line.strip_prefix(label)?.strip_prefix(": "))?;
    let number = |text: &str| {
        let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '−')).unwrap_or(text.len());
        text[..end].replace('−', "-").parse::<f64>().ok()
    };
    let Some(about) = value.strip_prefix("about ") else { return Some((number(value)?, 0.0)) };
    let within = answer.lines().find_map(|line| line.strip_prefix("About: within "));
    Some((number(about)?, within.and_then(number).unwrap_or(0.05)))
}

/// Checks one row of `data/measure-pairs.json`: each thing alone, then the two of them.
fn check_pair(h: &mut App<'_>, row: &Value, click: &mut dyn FnMut(&mut App<'_>, usize), misses: &mut Vec<String>) {
    let name = row["name"].as_str().unwrap();
    let mut told = String::new();
    let mut expect = |answer: &str, label: &str, truth: f64| {
        // Half the last place shown, and what the answer itself allows for.
        let right = said(answer, label).is_some_and(|(value, within)| (value - truth).abs() <= 6e-4 + within);
        told += &format!("  {label} {:?} of {truth:.4}{}", said(answer, label), if right { "" } else { "  MISS" });
        if !right {
            misses.push(format!("{name}: {label} should be {truth}: {answer:?}"));
        }
    };
    let escape = |h: &mut App<'_>| {
        h.key_press(Key::Escape);
        h.run_steps(3);
    };
    for i in 0..2 {
        click(h, i);
        let (what, size) = (row["sizes"][i][0].as_str().unwrap(), &row["sizes"][i][1]);
        // A corner says where it is.
        expect(&answer(h), what, size.as_f64().or_else(|| size[0].as_f64()).unwrap());
        escape(h);
    }
    click(h, 0);
    click(h, 1);
    let said = answer(h);
    expect(&said, "Distance", row["distance"].as_f64().unwrap());
    if let Some(angle) = row["angle"].as_f64() {
        expect(&said, "Angle", angle);
    }
    let centre = row["centre"].as_array();
    if let Some([label, value]) = centre.map(Vec::as_slice) {
        expect(&said, label.as_str().unwrap(), value.as_f64().unwrap());
    }
    // It says no other number, and none where there is none.
    let labels = ["Distance", "Angle"].into_iter().chain(centre.map(|c| c[0].as_str().unwrap()));
    let known: Vec<_> = labels.chain(["X", "Y", "Z", "About"]).collect();
    if let Some(more) = said.lines().filter_map(|line| line.split_once(": ")).find(|(label, _)| !known.contains(label))
    {
        misses.push(format!("{name}: {more:?} is not asked for: {said:?}"));
    }
    println!("{name}:{told}");
    escape(h);
}

/// Pairs that led to nothing in Measure: shapes at odd angles in an assembly, a leaning boss on
/// a plate, and a leaning block's edges in the views of a drawing. Their true values were worked
/// out from the bare geometry by a program of its own.
///
/// Not on Windows: every step is drawn, and Direct3D's software adapter had drawn 17 of the 24
/// pairs, all right, when the 30 minutes a test may take there were over.
#[test]
#[cfg_attr(windows, ignore = "too long for the software adapter")]
fn pairs_nobody_designed_for_read_their_true_values() {
    let _gpu = gpu_lock();
    let Some(mut h) = window::window(soliddraft_app::startup::new_document(), "answers-pairs") else { return };
    let scene: Value = serde_json::from_str(include_str!("data/measure-pairs.json")).unwrap();
    let dir = std::env::temp_dir().join(format!("soliddraft-measure-pairs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut misses = Vec::new();
    let point =
        |row: &Value, i: usize| -> [f32; 3] { std::array::from_fn(|k| row["clicks"][i][k].as_f64().unwrap() as f32) };
    let parts = scene["parts"].as_array().unwrap();
    let file = |part: &Value| dir.join(format!("{}.dwprt", part["name"].as_str().unwrap()));
    let build = |st: &mut AppState, part: &Value| {
        tool(st, "sketch", json!({ "plane": "top", "shapes": part["shapes"] }));
        let mut extrude = json!({ "sketch": "Sketch1", "depth": part["depth"], "flip": false });
        if !part["taper"].is_null() {
            extrude["taper"] = part["taper"].clone();
        }
        tool(st, "extrude", extrude);
        tool(st, "save", json!({ "path": file(part) }));
    };
    {
        let st = &mut h.state_mut().state;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                tool(st, "new_part", json!({}));
            }
            build(st, part);
            if i == 0 {
                tool(st, "make_assembly", json!({}));
                tool(st, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
            }
        }
        tool(st, "show_assembly", json!({}));
        for part in &parts[1..] {
            let placement = json!({ "translation": part["translation"], "rotation": part["rotation"] });
            tool(st, "insert_component", json!({ "paths": [file(part)], "placement": placement }));
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    load(&mut h);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(8);
    window::button(&mut h, "Inspect tab");
    button(&mut h, "Measure");
    // Close enough to click a face and not the edges round it.
    let close = |h: &mut App<'_>, at: [f32; 3]| {
        let camera = &mut h.state_mut().state.assembly.session.as_mut().unwrap().viewport.camera;
        (camera.target, camera.distance) = (Vec3::from(at), 110.0);
        h.run_steps(4);
        assembly_click(h, at);
    };
    for row in scene["assembly"].as_array().unwrap() {
        check_pair(&mut h, row, &mut |h, i| close(h, point(row, i)), &mut misses);
    }
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(8);
    let first = &scene["assembly"][0];
    assembly_click(&mut h, point(first, 0));
    assembly_click(&mut h, point(first, 1));
    window::snapshot(&mut h, "answers-pairs-assembly");
    drop(h);

    let plate = |st: &mut AppState| {
        let base = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 40 });
        tool(st, "sketch", json!({ "plane": "top", "shapes": [base] }));
        tool(st, "extrude", json!({ "sketch": "Sketch1", "depth": 8, "flip": false }));
        let boss = json!({ "shape": "circle", "center": [12, 6, 8], "diameter": 20 });
        tool(st, "sketch", json!({ "plane": "top", "offset": 8, "shapes": [boss] }));
        tool(st, "extrude", json!({ "sketch": "Sketch2", "depth": 15, "flip": false, "taper": 10 }));
    };
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    plate(&mut state);
    let Some(mut h) = window::window(state.doc, "answers-pairs-part") else { return };
    window::button(&mut h, "Inspect tab");
    window::button(&mut h, "Measure");
    window::close_details(&mut h);
    h.key_press(Key::Z);
    window::settle(&mut h);
    window::close_details(&mut h);
    for row in scene["part"].as_array().unwrap() {
        check_pair(&mut h, row, &mut |h, i| part_click(h, point(row, i)), &mut misses);
    }
    drop(h);

    let mut state = AppState::new(soliddraft_app::startup::new_document());
    build(&mut state, parts.iter().find(|part| part["name"] == "pyramid").unwrap());
    let Some(mut h) = window::window(state.doc, "answers-pairs-drawing") else { return };
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::D);
    h.run_steps(4);
    h.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
    window::settle(&mut h);
    h.state_mut().state.run_command(soliddraft_app::commands::get("drawing_measure").unwrap());
    h.run_steps(4);
    for row in scene["drawing"].as_array().unwrap() {
        let on_sheet = |h: &mut App<'_>, i: usize| {
            let s = h.state().state.drawing.session.as_ref().unwrap();
            let label =
                |v: &soliddraft_drawing::View| soliddraft_drawing::project::view_label_in(&s.doc.drawing, s.sheet(), v);
            let view = s.sheet().views.iter().find(|v| row["views"][i] == label(v)).expect("the view").id;
            let at = s.screen_of_model(view, point(row, i).map(f64::from).into()).unwrap();
            click(h, at);
        };
        check_pair(&mut h, row, &mut |h, i| on_sheet(h, i), &mut misses);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(misses.is_empty(), "{} of the numbers are wrong:\n{}", misses.len(), misses.join("\n"));
}

#[test]
fn lines_of_a_drawing_measure_at_the_models_size() {
    let _gpu = gpu_lock();
    let Some(mut h) = window::window(slotted_block(), "answers-drawing") else { return };
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::D);
    h.run_steps(4);
    h.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
    window::settle(&mut h);
    h.state_mut().state.run_command(soliddraft_app::commands::get("drawing_measure").unwrap());
    h.run_steps(4);
    assert!(h.state().state.measure.open);
    let view = |h: &App<'_>, name: &str| {
        let s = h.state().state.drawing.session.as_ref().unwrap();
        let sheet = s.sheet();
        let named = |v: &&soliddraft_drawing::View| {
            soliddraft_drawing::project::view_label_in(&s.doc.drawing, sheet, v) == name
        };
        sheet.views.iter().find(named).unwrap_or_else(|| panic!("no {name}")).id
    };
    let (top, front) = (view(&h, "Top view"), view(&h, "Front view"));
    let sheet_click = |h: &mut App<'_>, view, p: [f64; 3]| {
        let at = h.state().state.drawing.session.as_ref().unwrap().screen_of_model(view, p.into()).unwrap();
        click(h, at);
    };
    // The block's front and back edges in the top view, 40 apart whatever the sheet's scale.
    sheet_click(&mut h, top, [20.0, 0.0, 20.0]);
    assert_eq!(answer(&h), "Length: 60 mm");
    sheet_click(&mut h, top, [20.0, 40.0, 20.0]);
    assert_eq!(answer(&h), "Distance: 40 mm\nAngle: 0°");
    window::snapshot(&mut h, "answers-drawing");
    h.key_press(Key::Escape);
    h.run_steps(3);
    // The bore, and from it to the front edge.
    sheet_click(&mut h, top, [49.0, 7.0, 20.0]);
    assert!(answer(&h).starts_with("Diameter: 8 mm"), "{}", answer(&h));
    sheet_click(&mut h, top, [20.0, 0.0, 20.0]);
    assert_eq!(answer(&h), "Distance: 3 mm\nFrom the centre: 7 mm\nAngle: 0°");
    // The block's lower front edge in another view: 20 below the rim and 3 beside it.
    sheet_click(&mut h, front, [20.0, 0.0, 0.0]);
    let across = answer(&h);
    assert!(across.starts_with("Distance: 20.224 mm\nFrom the centre: 21.190 mm"), "{across}");
    assert!(across.ends_with("Measured on the part, across both views"), "{across}");
    // The paper stays white in the dark theme, so what is drawn on it stays dark.
    h.state_mut().state.push(AppAction::SetTheme(soliddraft_app::theme::Mode::Dark));
    h.run_steps(4);
    assert!(soliddraft_app::theme::is_dark());
    window::snapshot(&mut h, "answers-drawing-dark");
    h.key_press(Key::Escape);
    h.run_steps(3);

    // A corner is where the part has it, and two corners of two views are as far apart as on the
    // part: 60 along, 20 down.
    sheet_click(&mut h, top, [0.0, 0.0, 20.0]);
    assert_eq!(answer(&h), "Point: 0, 0, 20 mm");
    sheet_click(&mut h, front, [60.0, 0.0, 0.0]);
    let corners = answer(&h);
    assert!(corners.starts_with("Distance: 63.246 mm\nX: 60 mm\nY: 0 mm\nZ: 20 mm"), "{corners}");
    h.key_press(Key::Escape);
    h.run_steps(3);

    // A pictorial view draws every edge short. The part's own length is the answer.
    let pictorial = view(&h, "Isometric view");
    let seen = [([25.0, 0.0, 20.0], "60 mm", 60.0), ([60.0, 0.0, 10.0], "20 mm", 20.0)];
    for (at, length, _) in seen {
        sheet_click(&mut h, pictorial, at);
        assert_eq!(answer(&h), format!("Length: {length}"));
        h.key_press(Key::Escape);
        h.run_steps(3);
    }
    window::snapshot(&mut h, "answers-drawing-isometric");

    // The same view once the part has moved on: only the view can be read, and it says so. An
    // edge along an axis looks sqrt(2/3) as long there.
    let older = |h: &mut App<'_>, id| {
        let session = h.state_mut().state.drawing.session.as_mut().unwrap();
        let views = session.doc.drawing.sheets.iter_mut().flat_map(|sheet| &mut sheet.views);
        views.into_iter().find(|v| v.id == id).unwrap().geometry.source_digest = "older".into();
    };
    for id in [pictorial, top] {
        older(&mut h, id);
    }
    for (at, _, length) in seen {
        sheet_click(&mut h, pictorial, at);
        let said = answer(&h);
        let looks = length * (2.0_f64 / 3.0).sqrt();
        let number = said.strip_prefix("Length in this view: ").unwrap_or_else(|| panic!("{said}"));
        let number = number.trim_start_matches("about ").split(' ').next().unwrap();
        assert!((number.parse::<f64>().unwrap() - looks).abs() < 0.01, "{said} is not {looks}");
        assert!(said.ends_with("what runs towards you is left out"), "{said}");
        h.key_press(Key::Escape);
        h.run_steps(3);
    }
    // Two lines of that view, then one of it and one of another view: those have no distance.
    sheet_click(&mut h, top, [20.0, 0.0, 20.0]);
    sheet_click(&mut h, top, [20.0, 40.0, 20.0]);
    let said = answer(&h);
    assert!(said.starts_with("Distance in this view: ") && said.contains("40 mm\nAngle in this view: "), "{said}");
    sheet_click(&mut h, front, [20.0, 0.0, 0.0]);
    let why = h.state().state.measure.bar();
    assert_eq!(why, "These are in different views. Rebuild the drawing to measure it");
    window::snapshot(&mut h, "answers-drawing-older");
    // A line a break parts in two: the gap between its pieces is no length of the part.
    // The block's upper and lower edges lie over one another here, so every line is parted.
    {
        let session = h.state_mut().state.drawing.session.as_mut().unwrap();
        let mut views = session.doc.drawing.sheets.iter_mut().flat_map(|sheet| &mut sheet.views);
        for curve in &mut views.find(|v| v.id == top).unwrap().geometry.curves {
            curve.path.move_to((500.0, 0.0));
            curve.path.line_to((510.0, 0.0));
        }
    }
    h.key_press(Key::Escape);
    h.run_steps(3);
    sheet_click(&mut h, top, [20.0, 0.0, 20.0]);
    let why = h.state().state.measure.bar();
    assert_eq!(why, "This line is drawn in pieces. Rebuild the drawing to measure it");
    h.key_press(Key::Escape);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().state.measure.open);
}
