//! The Motion panel in the real window: a crank press is driven, played, taken apart and looked
//! at all from the panel's own controls, each part against the press's closed form.

#[path = "support/ui.rs"]
mod ribbon;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{PointerButton, Pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use glam::{DQuat, DVec3, Vec3};
use ribbon::App;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::state::AppAction;
use soliddraft_app::timeline::{Draft, Item, TimelineAction};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, KernelSource, MateEdit, OpenOptions,
    Placement,
};
use soliddraft_document::{DocRef, identify_file};
use soliddraft_kernel_api::SurfaceKind;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

const CRANK: f64 = 30.0;
const ROD: f64 = 90.0;

/// One extrusion: from what height, how thick, its box by centre and size, or a disc by centre
/// and radius, and Ø8 holes along X.
struct Solid {
    z: f64,
    thick: f64,
    centre: [f64; 2],
    size: Result<[f64; 2], f64>,
    holes: Vec<f64>,
}

fn slab(z: f64, thick: f64, centre: [f64; 2], size: [f64; 2]) -> Solid {
    Solid { z, thick, centre, size: Ok(size), holes: Vec::new() }
}

fn bar(z: f64, holes: &[f64]) -> Solid {
    let (first, last) = (holes[0], holes[holes.len() - 1]);
    Solid { holes: holes.to_vec(), ..slab(z, 5.0, [(first + last) / 2.0, 0.0], [last - first + 20.0, 16.0]) }
}

fn disc(z: f64, thick: f64, centre: [f64; 2], radius: f64) -> Solid {
    Solid { size: Err(radius), ..slab(z, thick, centre, [0.0; 2]) }
}

fn part(path: &Path, solids: &[Solid]) {
    let mut doc = Document::new("Part", soliddraft_app::startup::kernel());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    for s in solids {
        let mut sketch = Sketch::new();
        let [x, y] = s.centre;
        match s.size {
            Ok([w, h]) => drop(sketch.rectangle(P2::new(x, y), w, h).unwrap()),
            Err(radius) => drop(sketch.circle_at(P2::new(x, y), 2.0 * radius).unwrap()),
        }
        for x in &s.holes {
            sketch.circle_at(P2::new(*x, 0.0), 8.0).unwrap();
        }
        solve(&mut sketch, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: s.z };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: s.thick },
            reverse: false,
            options: Default::default(),
        }));
    }
    doc.save(path).unwrap();
}

struct Press {
    dir: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

impl Press {
    fn plane(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Plane(plane.into()) }
    }

    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(self.dir.join(PARTS[i]), soliddraft_app::startup::kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let round = faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder);
        let away = |f: &&soliddraft_kernel_api::FaceInfo| (f.centroid.x - x).abs() + f.centroid.y.abs();
        let hole = round.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    fn pin(&mut self, name: &str, (a, x): (usize, f64), (b, y): (usize, f64)) {
        let axes = [self.hole(a, x), self.hole(b, y)];
        let planes = [self.plane(a, "Top plane"), self.plane(b, "Top plane")];
        let (same, axes, planes) = (Alignment::Aligned, axes.each_ref(), planes.each_ref());
        self.doc.mate_hinge(name, axes, planes, same, same, false).unwrap();
    }
}

const PARTS: [&str; 9] = [
    "Bed.dwprt",
    "Crank.dwprt",
    "Rod.dwprt",
    "Slider.dwprt",
    "Hand wheel.dwprt",
    "Stop.dwprt",
    "Tab.dwprt",
    "Cover.dwprt",
    "Screws.dwprt",
];

fn at(x: f64, y: f64, degrees: f64) -> Placement {
    Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, y, 0.0))
}

/// The crank press of the motion clash tests, with a cover and its screws, saved. Its crank is at
/// 180 degrees; a stop is in the slider's way from 1.676 s to 2.324 s of a turn in 4 s, and a thin
/// tab in that of a pin under the crank from 1.008 s to 1.025 s, between two pictures.
///
/// With `reach` the crank is at 270 degrees and the distance of the slider drives it instead, which
/// the mates let go no further than 120 mm.
fn press(dir: &Path, reach: bool) -> PathBuf {
    let shapes: [(Vec<Solid>, Placement); 9] = [
        (vec![bar(-20.0, &[-80.0, 0.0])], Placement::IDENTITY),
        (vec![bar(5.0, &[0.0, CRANK]), disc(0.0, 5.0, [38.0, 0.0], 0.25)], at(0.0, 0.0, 180.0)),
        (vec![bar(10.0, &[0.0, ROD])], at(-CRANK, 0.0, 0.0)),
        (vec![Solid { holes: vec![0.0], ..slab(15.0, 5.0, [3.0, 0.0], [26.0, 16.0]) }], at(ROD - CRANK, 0.0, 0.0)),
        (vec![bar(5.0, &[0.0])], at(-80.0, 0.0, 0.0)),
        (vec![slab(15.0, 5.0, [136.0, 0.0], [10.0, 16.0])], Placement::IDENTITY),
        (vec![slab(0.0, 4.0, [38.0, 0.0], [6.0, 0.5])], at(0.0, 0.0, 271.5)),
        (vec![slab(25.0, 4.0, [30.0, 48.0], [150.0, 24.0])], Placement::IDENTITY),
        (vec![slab(29.0, 4.0, [-35.0, 48.0], [8.0, 8.0])], Placement::IDENTITY),
    ];
    let file = dir.join("Press.dwasm");
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(soliddraft_app::startup::kernel()))),
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Press", options);
    doc.save(Some(&file)).unwrap();
    let mut ids = Vec::new();
    for ((solids, place), name) in shapes.iter().zip(PARTS) {
        let to = dir.join(name);
        part(&to, solids);
        let known = identify_file(&to).unwrap();
        let mut reference = DocRef::new(known.id, known.kind, "", known.revision);
        reference.set_path(&file, &to);
        ids.push(doc.insert(reference, *place).unwrap());
    }
    doc.finish_loading();
    let mut p = Press { dir: dir.to_owned(), doc, ids };
    p.doc.mate_origin("Ground", p.ids[0], true, false).unwrap();
    p.pin("Crank", (0, 0.0), (1, 0.0));
    p.pin("Big end", (1, CRANK), (2, 0.0));
    p.pin("Small end", (2, ROD), (3, 0.0));
    let rail = [p.plane(0, "Front plane"), p.plane(3, "Front plane")];
    p.doc.mate_coincident("Rail", &rail[0], &rail[1], Alignment::Aligned, false).unwrap();
    p.pin("Wheel", (0, -80.0), (4, 0.0));
    p.doc.mate_gear("Gears", ["Crank", "Wheel"], [1.0, 2.0], false, false).unwrap();
    p.doc.set_fixed(&p.ids[5..], true).unwrap();
    let ends = [p.plane(0, "Right plane"), p.plane(1, "Right plane"), p.plane(0, "Top plane")];
    p.doc.mate_angle("Drive", &ends[0], &ends[1], &ends[2], 180.0, false).unwrap();
    if reach {
        p.doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(-90.0))]).unwrap();
        p.doc.delete_mate("Drive").unwrap();
        let away = format!("{} mm", (ROD * ROD - CRANK * CRANK).sqrt());
        let ends = [p.plane(0, "Right plane"), p.plane(3, "Right plane")];
        p.doc.mate_distance("Reach", &ends[0], &ends[1], &away, Alignment::Aligned, false).unwrap();
    }
    let lid = p.ids[7..].iter().map(|id| (*id).into()).collect();
    p.doc.add_explode_step(lid, DVec3::Z, 80.0).unwrap();
    p.doc.add_explode_step(vec![p.ids[2].into()], DVec3::Z, 40.0).unwrap();
    p.doc.add_explode_step(vec![p.ids[3].into()], DVec3::X, 60.0).unwrap();
    p.doc.save(None).unwrap();
    file
}

fn session(app: &App) -> &AssemblySession {
    app.state().state.assembly.session.as_ref().expect("an open assembly")
}

fn panel(app: &App) -> &Draft {
    &app.state().state.assembly.timeline
}

/// Where the root's component `i` is drawn.
fn drawn(app: &App, i: usize) -> DVec3 {
    let s = session(app);
    s.doc.table().world(s.components()[i]).translation
}

/// Where the slider is when the crank has turned from 180 degrees for `time` at 90 a second.
fn slider(time: f64) -> f64 {
    let (s, c) = (180.0 + 90.0 * time).to_radians().sin_cos();
    CRANK * c + (ROD * ROD - CRANK * CRANK * s * s).sqrt()
}

fn near(found: f64, wanted: f64, what: &str) {
    assert!((found - wanted).abs() < 1e-6, "{what} is {found} and not {wanted}");
}

/// Where the panel's button `name` is. A mate's row in the tree has the mate's name too; the
/// panel and its menu begin at the window's left edge, before the tree.
fn middle(app: &App, name: &str) -> Pos2 {
    let named = app.get_all_by_role_and_label(egui::accesskit::Role::Button, name).map(|n| n.rect().center());
    named.min_by(|a, b| a.x.total_cmp(&b.x)).unwrap()
}

fn click(app: &mut App, name: &str) {
    let point = middle(app, name);
    ribbon::click_at(app, point);
    app.run_steps(5);
}

/// Types a number into one of the panel's fields.
fn enter(app: &mut App, name: &str, value: &str) {
    ribbon::type_field(app, name, value);
    app.run_steps(4);
}

fn drag(app: &mut App, from: Pos2, by: f32) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    app.hover_at(from);
    app.run_steps(3);
    app.event(button(from, true));
    app.run_steps(2);
    for share in [0.3, 0.7, 1.0] {
        app.hover_at(from + vec2(by * share, 0.0));
        app.run_steps(2);
    }
    app.event(button(from + vec2(by, 0.0), false));
    app.run_steps(4);
}

fn solved(app: &mut App) {
    ribbon::until(app, "the motion", |app| {
        let now = session(app).doc.motion_solved();
        now.whole && !now.working
    });
    app.run_steps(2);
}

#[test]
fn a_press_is_driven_played_and_taken_apart_in_the_panel() {
    let case = ribbon::case("motion-panel");
    let file = press(&case.path(""), false);
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1280.0, 800.0), 1.0);
    case.run(&mut app, |app| {
        app.state_mut().state.push(AppAction::Open(Some(file)));
        // The parts' meshes go to the renderer with the frames it draws.
        ribbon::until_rendered(app, "the press", |app| {
            app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
        ribbon::render_steps::rendered(app, |app| app.run_steps(30));
        ribbon::run_command(app, "assembly_motion");
        app.run_steps(4);
        assert!(panel(app).open);
        assert!(app.query_by_label("Export a motion clip").is_none(), "nothing is on the timeline yet");
        let (truth, start) = (session(app).doc.assembly().clone(), session(app).doc.undo_depth());
        let depth = |app: &App| session(app).doc.undo_depth() - start;
        let keys = |app: &App| -> Vec<(f64, f64)> {
            session(app).doc.timeline().motion_keys().iter().map(|k| (k.time, k.value)).collect()
        };

        // A mate is driven from the value it has, then given another at another time.
        click(app, "Drive a mate");
        click(app, "Drive");
        assert_eq!((keys(app), depth(app)), (vec![(0.0, 180.0)], 1));
        enter(app, "Time", "4");
        enter(app, "Drive now", "540");
        assert_eq!((keys(app), depth(app)), (vec![(0.0, 180.0), (4.0, 540.0)], 2));
        solved(app);

        // It plays from picture to picture, and changes nothing.
        click(app, "Go to the start");
        click(app, "Play");
        let mut last = panel(app).shown_at().unwrap();
        while panel(app).time < 1.0 {
            app.step();
            let shown = panel(app).shown_at().unwrap();
            assert!(shown >= last && shown - last < 0.04, "from {last} s to {shown} s");
            near(drawn(app, 3).x, slider(shown), &format!("the slider at {shown} s"));
            last = shown;
        }
        click(app, "Pause");
        assert_eq!(session(app).doc.assembly().components, truth.components);

        // Its clashes are listed, and one takes the time to where it begins.
        click(app, "Find clashes");
        ribbon::until(app, "the clashes", |app| panel(app).clashes.is_some());
        app.run_steps(2);
        app.get_by_label_contains("Clash 1.008 to 1.025 s: Crank");
        let stop = middle_containing(app, "Clash 1.676 to 2.324 s: Slider");
        ribbon::click_at(app, stop);
        app.run_steps(4);
        // As near as the search tells a time.
        assert!((drawn(app, 3).x - 115.0).abs() < 0.01, "the slider meets the stop at {}", drawn(app, 3).x);
        let coloured = |app: &App| {
            let s = session(app);
            let rows = s.components();
            let marked: Vec<usize> = s
                .scene
                .lock()
                .unwrap()
                .marked()
                .iter()
                .map(|r| rows.iter().position(|row| row == r).unwrap())
                .collect();
            marked
        };
        assert_eq!(coloured(app), [3, 5]);
        app.run_steps(4);
        case.frame(app, "clash-1280-light");

        // The motion plays on through them, each lit, the one between two pictures too. A click on
        // one while it plays goes there and plays on.
        click(app, "Go to the start");
        assert!(coloured(app).is_empty());
        click(app, "Play");
        ribbon::click_at(app, stop);
        app.run_steps(2);
        assert!(panel(app).is_playing() && panel(app).time > 1.676, "at {} s", panel(app).time);
        assert_eq!(coloured(app), [3, 5]);
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Timeline(TimelineAction::Seek(0.5))));
        app.run_steps(30);
        let mut lit = std::collections::BTreeSet::new();
        while panel(app).time < 3.0 {
            app.step();
            assert!(panel(app).is_playing(), "it stopped at {} s", panel(app).time);
            lit.extend(panel(app).lit.keys().copied());
        }
        assert_eq!((lit.len(), coloured(app)), (2, Vec::new()));
        click(app, "Pause");

        // The explode steps and the view are timed beside it, and the motion stays solved.
        enter(app, "Time", "4");
        click(app, "Add an explode step");
        click(app, "All, one after the other");
        let look = |app: &mut App, degrees: f32| {
            let s = app.state_mut().state.assembly.session.as_mut().unwrap();
            s.viewport.camera.set_pose("", Vec3::new(20.0, 0.0, 20.0), 420.0, degrees.to_radians(), 0.7);
        };
        look(app, 170.0);
        click(app, "Add the view now");
        enter(app, "Time", "7");
        look(app, -120.0);
        click(app, "Add the view now");
        let line = session(app).doc.timeline().clone();
        let spans: Vec<(f64, f64)> = line.explode.iter().map(|s| (s.start, s.length)).collect();
        assert_eq!(spans, [(4.0, 1.0), (5.0, 1.0), (6.0, 1.0)]);
        let turned: Vec<f64> = line.camera.iter().map(|k| k.yaw.round()).collect();
        assert_eq!((turned, depth(app)), (vec![170.0, 240.0], 5));
        let now = session(app).doc.motion_solved();
        assert!(now.whole && !now.working, "{now:?}");
        assert!(app.query_by_label_contains("The motion has changed").is_none());
        enter(app, "Time", "4.5");
        near(drawn(app, 7).z, 40.0, "the cover");
        let yaw = session(app).viewport.camera.yaw.to_degrees().rem_euclid(360.0);
        assert!((yaw - (170.0 + 70.0 / 6.0)).abs() < 0.01, "the view is at {yaw}");

        // A key dragged is one step, and undone the motion is as it was.
        let end = middle(app, "Drive at 4 s: 540°");
        let second = (end.x - middle(app, "Drive at 0 s: 180°").x) / 4.0;
        drag(app, end, second);
        assert_eq!((keys(app), depth(app)), (vec![(0.0, 180.0), (5.0, 540.0)], 6));
        app.get_by_label_contains("The motion has changed. These results are of it as it was.");
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
        app.run_steps(4);
        assert_eq!(session(app).doc.timeline(), &line);
        solved(app);

        // What is selected goes with Delete, a step included.
        let step = middle_containing(app, "Step 3.");
        ribbon::click_at(app, step);
        app.key_press(egui::Key::Delete);
        app.run_steps(4);
        assert_eq!((session(app).doc.timeline().explode.len(), depth(app)), (2, 6));
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
        app.run_steps(4);

        // The panel for the eye, in both themes and widths.
        enter(app, "Time", "4.5");
        for (width, height) in [(1280.0, 800.0), (1920.0, 1080.0)] {
            app.set_size(vec2(width, height));
            for theme in ["light", "dark"] {
                ribbon::run_command(app, &format!("theme_{theme}"));
                app.run_steps(10);
                case.frame(app, &format!("panel-{width}-{theme}"));
            }
        }
        ribbon::run_command(app, "theme_light");
        app.run_steps(4);

        // The panel's own button opens the export with the motion clip chosen.
        click(app, "Export a motion clip");
        let clip = app.get_by_role_and_label(egui::accesskit::Role::RadioButton, "Motion clip");
        assert_eq!(clip.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
        click(app, "Close");
        assert!(app.query_by_label("Motion clip").is_none(), "the export window is closed");

        // Closed, the parts are where the assembly has them.
        click(app, "Close Motion");
        assert!(!panel(app).open);
        near(drawn(app, 3).x, ROD - CRANK, "the slider");
        near(drawn(app, 7).z, 0.0, "the cover");
    });
}

fn middle_containing(app: &App, name: &str) -> Pos2 {
    app.get_by_label_contains(name).rect().center()
}

/// The press in the panel, with `mate` driven from the value it has to `value` at `time`.
fn driven(app: &mut App, file: PathBuf, mate: &str, time: &str, value: &str) {
    app.state_mut().state.push(AppAction::Open(Some(file)));
    ribbon::until(app, "the press", |app| {
        app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
    });
    ribbon::run_command(app, "assembly_motion");
    app.run_steps(4);
    click(app, "Drive a mate");
    click(app, mate);
    enter(app, "Time", time);
    enter(app, &format!("{mate} now"), value);
}

fn pointer(app: &App, pos: Pos2, pressed: bool) {
    let (button, modifiers) = (PointerButton::Primary, Default::default());
    app.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
}

fn undo(app: &mut App) {
    app.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    app.run_steps(4);
}

/// The time stays under the pointer: it neither runs off while the ruler is held near its end nor
/// creeps with each click there.
#[test]
fn the_ruler_stays_under_the_pointer() {
    let case = ribbon::case("motion-panel-ruler");
    let file = press(&case.path(""), false);
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1280.0, 800.0), 1.0);
    case.run(&mut app, |app| {
        driven(app, file, "Drive", "4", "540");
        solved(app);
        let ruler = app.get_by_label("Timeline").rect();
        for share in [0.95, 0.99] {
            let at = egui::pos2(ruler.left() + share * ruler.width(), ruler.center().y);
            app.hover_at(at);
            app.run_steps(2);
            pointer(app, at, true);
            app.run_steps(2);
            app.hover_at(at + vec2(1.0, 0.0));
            app.run_steps(4);
            let first = panel(app).time;
            app.run_steps(40);
            assert_eq!(panel(app).time, first, "held at {share} of the ruler");
            pointer(app, at, false);
            app.run_steps(4);
            assert!((4.5..=5.2).contains(&panel(app).time), "{} s at {share}", panel(app).time);
            for _ in 0..4 {
                ribbon::click_at(app, at);
                app.run_steps(4);
            }
            assert!((panel(app).time - first).abs() < 0.11, "{first} s crept to {} s", panel(app).time);
        }
        // Beyond its end it goes on, by as much as the pointer went.
        let from = egui::pos2(ruler.left() + 0.5 * ruler.width(), ruler.center().y);
        drag(app, from, 0.6 * ruler.width());
        assert!((5.0..6.5).contains(&panel(app).time), "{} s", panel(app).time);
    });
}

/// Where the mates stop the motion, playing ends, and from there Play begins again.
#[test]
fn a_stopped_motion_plays_again() {
    let case = ribbon::case("motion-panel-stop");
    let file = press(&case.path(""), true);
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1280.0, 800.0), 1.0);
    case.run(&mut app, |app| {
        driven(app, file, "Reach", "2", "200");
        ribbon::until(app, "the motion", |app| {
            let now = session(app).doc.motion_solved();
            now.stops.is_some() && !now.working
        });
        click(app, "Go to the start");
        // From the start, from where it ended, and from past that.
        for past in [false, false, true] {
            if past {
                enter(app, "Time", "1.5");
            }
            click(app, "Play");
            assert!(panel(app).is_playing() && panel(app).time < 0.3, "{} s", panel(app).time);
            ribbon::until(app, "the end", |app| !panel(app).is_playing());
            assert!((0.55..0.65).contains(&panel(app).time), "it ended at {} s", panel(app).time);
        }
    });
}

/// What the panel keeps of the timeline goes when the timeline no longer has it.
#[test]
fn nothing_of_the_panel_outlives_what_it_names() {
    let case = ribbon::case("motion-panel-gone");
    let file = press(&case.path(""), false);
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1280.0, 800.0), 1.0);
    case.run(&mut app, |app| {
        driven(app, file, "Drive", "4", "540");
        solved(app);
        let bar = |app: &App| app.query_by_label("Key time").is_some() || app.query_by_label("Step start").is_some();
        let change = |app: &mut App, change: &dyn Fn(&mut AssemblyDocument)| {
            change(&mut app.state_mut().state.assembly.session.as_mut().unwrap().doc);
            app.run_steps(3);
        };
        let key = "Drive at 4 s: 540°";

        // A key an undo takes away, while the pointer has it: it comes back where it was.
        let at = middle(app, key);
        app.hover_at(at);
        app.run_steps(2);
        pointer(app, at, true);
        app.run_steps(2);
        app.hover_at(at - vec2(150.0, 0.0));
        app.run_steps(3);
        assert!(bar(app) && panel(app).grabbed().is_some());
        undo(app);
        assert!(!bar(app), "the bar has a key that is gone");
        pointer(app, at - vec2(150.0, 0.0), false);
        app.run_steps(3);
        app.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Y);
        app.run_steps(4);
        assert_eq!((middle(app, key), panel(app).grabbed()), (at, None));

        // An explode step deleted elsewhere, and a mate.
        let action = |action| AppAction::Assembly(AssemblyAction::Timeline(action));
        app.state_mut().state.push(action(TimelineAction::AddSteps));
        app.run_steps(4);
        let step = middle_containing(app, "Step 3.");
        ribbon::click_at(app, step);
        app.run_steps(3);
        let Some(Item::Step(id)) = panel(app).selected else { panic!("{:?}", panel(app).selected) };
        change(app, &|doc| doc.delete_explode_step(id).unwrap());
        assert_eq!((panel(app).selected, bar(app)), (None, false));
        click(app, key);
        assert!(bar(app));
        change(app, &|doc| doc.delete_mate("Drive").unwrap());
        assert_eq!((panel(app).selected, bar(app)), (None, false));
        undo(app);
        solved(app);

        // Delete is for what was selected last, however that was.
        let (cover, keys) = (session(app).components().len(), session(app).doc.timeline().motion_keys().len());
        click(app, key);
        let path = session(app).components().iter().map(|r| session(app).doc.table().path(*r)).next_back();
        // As an insertion, a mirror or a pattern leaves it.
        let s = app.state_mut().state.assembly.session.as_mut().unwrap();
        (s.chosen, s.selected) = (path.iter().cloned().collect(), path);
        app.run_steps(2);
        app.key_press(egui::Key::Delete);
        app.run_steps(4);
        let left = (session(app).components().len(), session(app).doc.timeline().motion_keys().len());
        assert_eq!(left, (cover - 1, keys));
        undo(app);
        click(app, key);
        assert!(session(app).selected.is_none(), "a component and a key are both selected");

        // A refusal stays until something else is done, or undone.
        solved(app);
        let refused = |app: &App| app.query_by_label_contains("There is a key at").is_some();
        for by_hand in [true, false] {
            click(app, key);
            enter(app, "Key time", "0");
            assert!(refused(app));
            if by_hand {
                click(app, "Go to the start")
            } else {
                undo(app)
            }
            assert!(!refused(app), "it stays, by hand {by_hand}");
        }
    });
}

/// In a low window the side column is cut where it ends, not drawn over the panel.
#[test]
fn the_side_column_ends_above_the_panel() {
    let case = ribbon::case("motion-panel-low");
    let file = press(&case.path(""), false);
    let mut app = ribbon::app_at(ribbon::blank(), vec2(853.0, 480.0), 1.0);
    case.run(&mut app, |app| {
        app.state_mut().state.push(AppAction::Open(Some(file)));
        ribbon::until(app, "the press", |app| {
            app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
        ribbon::run_command(app, "assembly_motion");
        app.run_steps(4);
        let id = egui::Id::new("motion_panel");
        let below = egui::PanelState::load(&app.ctx, id).expect("the panel was laid out").outer_rect;
        let over = |app: &App| -> Vec<String> {
            let there = ribbon::painted(app).into_iter().filter(|p| p.rect.bottom() > below.top() + 1.0);
            there.map(|p| p.text).filter(|text| text.contains("istory")).collect()
        };
        assert_eq!(over(app), Vec::<String>::new());
        case.frame(app, "low");
        // The buttons there take their clicks.
        click(app, "Repeat");
        assert!(panel(app).repeat);
    });
}

/// Presses on the part `i` at `grip`, a point in its own frame, and takes it to where `to` is seen.
fn take(app: &mut App, i: usize, grip: DVec3, to: DVec3) -> Pos2 {
    take_with(app, i, grip, to, egui::Modifiers::NONE)
}

fn take_with(app: &mut App, i: usize, grip: DVec3, to: DVec3, modifiers: egui::Modifiers) -> Pos2 {
    let seen = |app: &App, point: DVec3| {
        let view = &session(app).viewport;
        view.camera.project(point.as_vec3(), view.rect).unwrap()
    };
    let s = session(app);
    let from = seen(app, s.doc.table().world(s.components()[i]).apply(grip));
    let to = seen(app, to);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    app.hover_at(from);
    app.run_steps(12);
    app.event(button(from, true));
    app.run_steps(3);
    for n in 1..=12 {
        app.event(egui::Event::PointerMoved(from.lerp(to, n as f32 / 12.0)));
        app.run_steps(4);
        ribbon::until(app, "the drag to be solved", |app| !session(app).doc.drag_pending());
    }
    to
}

fn let_go(app: &mut App, at: Pos2) {
    app.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    app.run_steps(3);
    ribbon::until(app, "the drag to be kept", |app| !session(app).doc.dragging());
    app.run_steps(3);
}

/// The crank of the press is taken with the pointer: it turns under it and takes its rod, its
/// slider and the geared wheel along. The slider, taken where crank and rod lie in line, turns the
/// crank. The same parts read back from STEP have no mates and move freely.
#[test]
fn a_crank_taken_with_the_pointer_takes_its_slider_along() {
    let case = ribbon::case("crank-drag");
    let file = press(&case.path(""), false);
    use soliddraft_app::theme::Mode;
    for size in [vec2(1280.0, 800.0), vec2(1440.0, 900.0)] {
        let mut app = ribbon::app_at(ribbon::blank(), size, 1.0);
        let shot = |app: &mut App, name: &str| {
            for mode in [Mode::Dark, Mode::Light] {
                app.state_mut().state.push(AppAction::SetTheme(mode));
                app.run_steps(4);
                case.frame(app, &format!("{name}-{}-{mode:?}", size.x));
            }
        };
        case.run(&mut app, |app| {
            app.state_mut().state.navigation.preset_id = "fusion".into();
            app.state_mut().state.push(AppAction::Open(Some(file.clone())));
            let loaded = |app: &App| {
                app.state()
                    .state
                    .assembly
                    .session
                    .as_ref()
                    .is_some_and(|s| !s.doc.is_loading() && s.components().len() > 1)
            };
            ribbon::until_rendered(app, "the press", loaded);
            app.state_mut().state.assembly.session.as_mut().unwrap().doc.delete_mate("Drive").unwrap();
            ribbon::render_steps::rendered(app, |app| app.run_steps(30));
            let depth = session(app).doc.undo_depth();
            shot(app, "before");
            // What the pointer is on is read from what was drawn.
            ribbon::render_steps::set_eager(app, true);

            // On the crank's side, clear of the rod above it.
            let grip = DVec3::new(20.0, 8.0, 7.5);
            let at = take(app, 1, grip, DQuat::from_rotation_z(f64::to_radians(250.0)) * grip);
            shot(app, "crank");
            let_go(app, at);
            let turned = |app: &App| {
                let s = session(app);
                let x = s.doc.table().world(s.components()[1]).rotation * DVec3::X;
                x.y.atan2(x.x).to_degrees().rem_euclid(360.0)
            };
            assert!((turned(app) - 250.0).abs() < 0.5, "the crank is at {}", turned(app));
            let (s, c) = turned(app).to_radians().sin_cos();
            near(drawn(app, 3).x, CRANK * c + (ROD * ROD - CRANK * CRANK * s * s).sqrt(), "the slider");
            assert_eq!(session(app).doc.undo_depth(), depth + 1);
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
            app.run_steps(6);
            near(drawn(app, 3).x, ROD - CRANK, "the slider, undone");

            let grip = DVec3::new(10.0, -8.0, 17.5);
            let at = take(app, 3, grip, grip + DVec3::X * 90.0);
            let_go(app, at);
            assert!((drawn(app, 3).x - 90.0).abs() < 0.2, "the slider is at {}", drawn(app, 3).x);
            assert!((turned(app) - 180.0).abs() > 20.0, "it turns the crank: {}", turned(app));
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
            app.run_steps(6);

            // It slides and cannot turn, which is what is said when it is asked to.
            let still = drawn(app, 3);
            app.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
            let at = take_with(app, 3, grip, grip + DVec3::X * 90.0, egui::Modifiers::ALT);
            let_go(app, at);
            app.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            app.run_steps(2);
            assert_eq!(drawn(app, 3), still);
            let said = app.state().state.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
            assert!(said.ends_with("cannot turn that way: its mates hold it"), "{said}");

            // The arc of Move's handle takes a number, and the crank turns by it about its pin.
            let s = session(app);
            let crank = s.doc.table().path(s.components()[1]);
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Select(Some(crank))));
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Move));
            app.run_steps(6);
            let s = session(app);
            let (view, middle) = (&s.viewport, s.doc.table().bounds(s.components()[1]).center());
            let seen = |p: DVec3| view.camera.project(p.as_vec3(), view.rect).unwrap();
            let scale = seen(middle + view.camera.right().as_dvec3()).distance(seen(middle));
            let arc = seen(middle + DVec3::new(1.0, 1.0, 0.0).normalize() * f64::from(50.0 / scale));
            ribbon::click_at(app, arc);
            app.run_steps(4);
            shot(app, "arc");
            app.get_by_label("Turn about Z by").focus();
            app.run_steps(2);
            app.get_by_label("Turn about Z by").type_text("40");
            app.run_steps(2);
            app.key_press(egui::Key::Enter);
            app.run_steps(6);
            ribbon::until(app, "the turn to be kept", |app| !session(app).doc.dragging());
            assert!((turned(app) - 220.0).abs() < 1e-6, "the crank is at {}", turned(app));
            assert_eq!(session(app).doc.undo_depth(), depth + 1);
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
            app.run_steps(6);

            // Dragged, it turns by as much as the pointer goes round where the handle was, however
            // often the pointer is heard of.
            let view = &session(app).viewport;
            let centre = view.camera.project(middle.as_vec3(), view.rect).unwrap();
            let mut ends = Vec::new();
            for events in [1, 4, 48] {
                let round = |n: usize| {
                    let turn = egui::emath::Rot2::from_angle(90_f32.to_radians() * n as f32 / events as f32);
                    centre + turn * (arc - centre)
                };
                let press = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                app.hover_at(arc);
                app.run_steps(4);
                app.event(press(arc, true));
                app.run_steps(3);
                for n in 1..=events {
                    app.event(egui::Event::PointerMoved(round(n)));
                    app.run_steps(2);
                    ribbon::until(app, "the turn to be solved", |app| !session(app).doc.drag_pending());
                }
                let_go(app, round(events));
                ends.push(turned(app));
                app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
                app.run_steps(6);
            }
            assert!(ends.iter().all(|end| ((end - 180.0).abs() - 90.0).abs() < 1.0), "{ends:?}");

            // As another program would send it.
            let call = |app: &mut App, name: &str, input: serde_json::Value| {
                let mut tools = soliddraft_app::app_tools::AppTools { state: &mut app.state_mut().state };
                let who = soliddraft_assistant::Caller::Mcp { client: "drag".into() };
                let out = soliddraft_assistant::tools::call_checked(&mut tools, name, input, &who);
                assert!(!out.is_error, "{name}: {}", out.content);
            };
            let step = case.path(&format!("press-{}.step", size.x));
            call(app, "assembly_export_step", serde_json::json!({ "path": step }));
            let back = case.path(&format!("back-{}.dwasm", size.x));
            call(app, "import_step_assembly", serde_json::json!({ "path": step, "out": back }));
            ribbon::until_rendered(app, "the imported press", loaded);
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
            ribbon::render_steps::rendered(app, |app| app.run_steps(30));
            let rod = (0..session(app).components().len())
                .find(|i| {
                    let s = session(app);
                    s.doc.tree_label(s.components()[*i]).contains("Slider")
                })
                .expect("the slider came back");
            let start = drawn(app, rod);
            let world = session(app).doc.table().world(session(app).components()[rod]);
            let grip = world.inverse().apply(DVec3::new(ROD - CRANK + 10.0, -8.0, 17.5));
            // Another program's parts come in fixed, so a drag says how to free one.
            let to = world.apply(grip) + DVec3::new(0.0, -60.0, 20.0);
            let at = take(app, rod, grip, to);
            let_go(app, at);
            assert_eq!(drawn(app, rod), start);
            let said = app.state().state.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
            assert!(said.ends_with("is fixed. Float it to move it."), "{said}");
            app.state_mut().state.push(AppAction::Assembly(AssemblyAction::SetFixed(None, false)));
            app.run_steps(6);
            let at = take(app, rod, grip, to);
            shot(app, "imported");
            let_go(app, at);
            assert!(drawn(app, rod).distance(start) > 30.0, "it went from {start} to {}", drawn(app, rod));
        });
    }
}
