//! The Motion panel in the real window: a crank press is driven, played, taken apart and looked
//! at all from the panel's own controls, each part against the press's closed form.

#[path = "support/ui.rs"]
mod ribbon;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{PointerButton, Pos2, vec2};
use egui_kittest::kittest::Queryable;
use glam::{DQuat, DVec3, Vec3};
use ribbon::App;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::state::AppAction;
use soliddraft_app::timeline::Draft;
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, KernelSource, OpenOptions, Placement,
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
fn press(dir: &Path) -> PathBuf {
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

/// Where the button `name` is, of all that is called so.
fn middle(app: &App, name: &str) -> Pos2 {
    app.get_by_role_and_label(egui::accesskit::Role::Button, name).rect().center()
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
    let file = press(&case.path(""));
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

        // The motion plays on through them, each lit, the one between two pictures too.
        click(app, "Go to the start");
        assert!(coloured(app).is_empty());
        click(app, "Play");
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
        assert!(app.query_by_label_contains("The motion has changed since").is_none());
        enter(app, "Time", "4.5");
        near(drawn(app, 7).z, 40.0, "the cover");
        let yaw = session(app).viewport.camera.yaw.to_degrees().rem_euclid(360.0);
        assert!((yaw - (170.0 + 70.0 / 6.0)).abs() < 0.01, "the view is at {yaw}");

        // A key dragged is one step, and undone the motion is as it was.
        let end = middle(app, "Drive at 4 s: 540°");
        let second = (end.x - middle(app, "Drive at 0 s: 180°").x) / 4.0;
        drag(app, end, second);
        assert_eq!((keys(app), depth(app)), (vec![(0.0, 180.0), (5.0, 540.0)], 6));
        app.get_by_label_contains("The motion has changed since");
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
