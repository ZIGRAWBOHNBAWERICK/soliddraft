//! How long one step of a drag and one frame of a motion take in a large assembly: a chain, a
//! gear train, closed loops, loose parts and a rigid sub-assembly. Run it in a release build:
//!
//! ```sh
//! DRAG_SPEED_OUT=<folder> cargo test --release -p soliddraft-assembly --test suite drag_speed:: -- --ignored --nocapture
//! ```
//!
//! The folder gets where every part ends, to compare two builds, and the assemblies, to open in the
//! app.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_assembly::{
    Aim, Alignment, Assembly, AssemblyDocument, AssemblyPackage, Component, ComponentId, EndpointSelector,
    FaceSelector, GeneratorChoice, KernelSource, MotionKey, OccurrencePath, OpenOptions, Placement, Pull, SourceId,
};
use soliddraft_document::{CacheOnlyStore, DocRef, DocumentId, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

const STEPS: usize = 12;

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}
fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    }
}

/// A block of this width and height, or a disc.
fn part(path: &Path, size: Option<[f64; 2]>) {
    let mut doc = Document::new("Part", kernel());
    let mut sketch = Sketch::new();
    match size {
        Some([w, h]) => {
            sketch.rectangle(P2::new(0.0, 0.0), w, h).unwrap();
        }
        None => {
            sketch.circle_at(P2::new(0.0, 0.0), 10.0).unwrap();
        }
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let add = |doc: &mut Document, kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created
    };
    let feature = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch })).unwrap();
    add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    doc.save(path).unwrap();
}

fn datum(component: ComponentId, plane: &str) -> EndpointSelector {
    EndpointSelector { path: component.into(), face: FaceSelector::Plane(plane.into()) }
}
/// An upright edge of a block: the corner between its right side and its back, or the one opposite.
fn corner(path: impl Into<OccurrencePath>, far: bool) -> EndpointSelector {
    let sides = if far { [2, 3] } else { [4, 1] };
    let face = FaceSelector::Edge(sides.map(|line| format!("Boss-Extrude1 · Side of line {line}")));
    EndpointSelector { path: path.into(), face }
}
fn wall(component: ComponentId) -> EndpointSelector {
    let (feature, generator) = ("Boss-Extrude1".into(), GeneratorChoice::Side);
    EndpointSelector { path: component.into(), face: FaceSelector::Generator { feature, generator, normal: None } }
}
fn reference(file: &Path, part: &Path) -> DocRef {
    let known = identify_file(part).unwrap();
    let mut reference = DocRef::new(known.id, known.kind, "", known.revision);
    reference.set_path(file, part);
    reference
}

/// An assembly in the making: a small one, mated by the commands a person has, and copies of its
/// components and mates.
struct Bench {
    dir: PathBuf,
    file: PathBuf,
    doc: AssemblyDocument,
    truth: Assembly,
}

impl Bench {
    fn new(dir: &Path, name: &str) -> Bench {
        let file = dir.join(format!("{name}.dwasm"));
        let mut doc = AssemblyDocument::new_with(name, options());
        doc.save(Some(&file)).unwrap();
        let truth = doc.assembly().clone();
        Bench { dir: dir.to_owned(), file, doc, truth }
    }

    fn insert(&mut self, part: &str, at: Placement) -> ComponentId {
        let id = self.doc.insert(reference(&self.file, &self.dir.join(part)), at).unwrap();
        self.doc.finish_loading();
        id
    }

    fn ground(&mut self, part: &str) -> ComponentId {
        let id = self.insert(part, Placement::IDENTITY);
        self.doc.set_fixed(&[id], false).unwrap();
        self.doc.mate_origin("Ground", id, true, false).unwrap();
        id
    }

    fn hinge(&mut self, name: &str, [a, b]: [(ComponentId, bool); 2]) {
        let planes = [datum(a.0, "Top plane"), datum(b.0, "Top plane")];
        let axes = [corner(a.0, a.1), corner(b.0, b.1)];
        let [p, q] = &planes;
        let [x, y] = &axes;
        let along = Alignment::Aligned;
        self.doc.mate_hinge(name, [x, y], [p, q], along, along, false).unwrap();
    }

    /// Goes on from the small assembly as it is mated now.
    fn copy(&mut self) {
        self.truth = self.doc.assembly().clone();
    }

    fn source(&self, component: ComponentId) -> SourceId {
        self.doc.assembly().component(component).unwrap().source
    }

    fn component(&mut self, source: SourceId, at: Placement) -> ComponentId {
        let id = ComponentId(self.truth.next_id);
        self.truth.next_id += 1;
        self.truth.components.push(Component::new(id, source, at));
        id
    }

    /// The mate of the small assembly called `name` again, between other components. `change` sees
    /// its JSON.
    fn mate(&mut self, name: &str, onto: &[(ComponentId, ComponentId)], change: impl FnOnce(&mut Value)) -> u32 {
        let mates = serde_json::to_value(&self.doc.assembly().mates).unwrap();
        let mut mate = mates.as_array().unwrap().iter().find(|m| m["name"] == name).unwrap().clone();
        let onto: Vec<(Value, Value)> = onto.iter().map(|(a, b)| (path(*a), path(*b))).collect();
        repath(&mut mate, &onto);
        let id = self.truth.next_id;
        self.truth.next_id += 1;
        mate["id"] = json!(id);
        mate["name"] = json!(format!("{name} {id}"));
        change(&mut mate);
        self.truth.mates.push(serde_json::from_value(mate).unwrap());
        id
    }

    fn open(self) -> AssemblyDocument {
        let bytes = self.truth.to_bytes(DocumentId::new(), None, &[]).unwrap();
        let package = AssemblyPackage::from_bytes(bytes).unwrap();
        let mut doc = AssemblyDocument::open_package(package, Some(&self.file), options()).unwrap();
        doc.finish_loading();
        let status = doc.solver();
        assert!(status.diagnostics.is_empty(), "{:?}", status.diagnostics);
        doc
    }

    /// Where the edge `far` of a block runs, in the block: what the hinge called `name` read at `end`.
    fn read(&self, name: &str, end: usize) -> DVec3 {
        let mates = serde_json::to_value(&self.doc.assembly().mates).unwrap();
        let mate = mates.as_array().unwrap().iter().find(|m| m["name"] == name).unwrap();
        let through: [f64; 3] = serde_json::from_value(mate["axes"][end]["support"]["through"].clone()).unwrap();
        DVec3::new(through[0], through[1], 0.0)
    }
}

fn path(component: ComponentId) -> Value {
    serde_json::to_value(OccurrencePath::from(component)).unwrap()
}

fn repath(at: &mut Value, onto: &[(Value, Value)]) {
    match at {
        Value::Object(map) => {
            for (key, value) in map {
                match onto.iter().find(|(from, _)| key == "path" && *from == *value) {
                    Some((_, to)) => *value = to.clone(),
                    None => repath(value, onto),
                }
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|value| repath(value, onto)),
        _ => {}
    }
}

/// What is dragged and how: the point `grip` of `held` goes round `about`, by `turn` radians a step.
struct Case {
    name: String,
    doc: AssemblyDocument,
    held: OccurrencePath,
    grip: DVec3,
    about: DVec3,
    turn: f64,
    /// A mate to drive in degrees, from and to where.
    drive: Option<(String, [f64; 2])>,
}

fn turned(by: f64) -> DQuat {
    DQuat::from_rotation_z(by)
}

/// Links hinged end to end in a zigzag, the first of them held.
fn chain(dir: &Path, count: usize) -> Case {
    let mut b = Bench::new(dir, "chain");
    let first = b.ground("small.dwprt");
    let next = b.insert("small.dwprt", Placement::new(turned(0.4), DVec3::new(30.0, 20.0, 0.0)));
    b.hinge("Pin", [(first, true), (next, false)]);
    let (right, top) = (datum(first, "Right plane"), datum(first, "Top plane"));
    b.doc.mate_angle("Drive", &right, &datum(next, "Right plane"), &top, 20.0, false).unwrap();
    b.copy();
    let (p, q) = (b.read("Pin", 0), b.read("Pin", 1));
    let link = |by: f64| {
        let turn = turned(by);
        Placement::new(turn, p - turn * q)
    };
    b.truth.mates.retain(|m| m.known().is_none_or(|m| m.name() != "Drive"));
    let source = b.source(next);
    let mut last = next;
    let mut at = b.doc.assembly().component(next).unwrap().placement;
    for i in 2..count {
        at = at.compose(&link(if i % 2 == 0 { -0.7 } else { 0.7 }));
        let made = b.component(source, at);
        b.mate("Pin", &[(first, last), (next, made)], |_| {});
        last = made;
    }
    let held = at.apply(p);
    let doc = b.open();
    Case {
        name: format!("chain {count}"),
        doc,
        held: last.into(),
        grip: p,
        about: held - DVec3::new(40.0, 0.0, 0.0),
        turn: 0.05,
        drive: None,
    }
}

/// Gears in a row, each turning on the ground and meshing with the next.
fn gears(dir: &Path, count: usize) -> Case {
    let mut b = Bench::new(dir, "gears");
    let ground = b.ground("disc.dwprt");
    let [one, two] = [0, 1].map(|_| b.insert("disc.dwprt", Placement::IDENTITY));
    for (name, gear) in [("Shaft A", one), ("Shaft B", two)] {
        let (x, y) = (wall(ground), wall(gear));
        let (p, q) = (datum(ground, "Top plane"), datum(gear, "Top plane"));
        let along = Alignment::Aligned;
        b.doc.mate_hinge(name, [&x, &y], [&p, &q], along, along, false).unwrap();
    }
    b.doc.mate_gear("Mesh", ["Shaft A", "Shaft B"], [1.0, 1.0], false, false).unwrap();
    b.copy();
    let id = |b: &Bench, name: &str| b.truth.known_mates().find(|m| m.name() == name).unwrap().id().0;
    let source = b.source(one);
    let (mut last, mut shaft) = (two, id(&b, "Shaft B"));
    for _ in 3..count {
        let made = b.component(source, Placement::IDENTITY);
        let own = b.mate("Shaft B", &[(two, made)], |_| {});
        b.mate("Mesh", &[(one, last), (two, made)], |m| m["joints"] = json!([shaft, own]));
        (last, shaft) = (made, own);
    }
    let grip = DVec3::new(4.0, 0.0, 5.0);
    Case {
        name: format!("gear train {count}"),
        doc: b.open(),
        held: one.into(),
        grip,
        about: DVec3::Z * 5.0,
        turn: 0.07,
        drive: None,
    }
}

/// Four-bar linkages on one ground. With `drive` the first one's crank has an angle.
fn loops(dir: &Path, count: usize, drive: bool) -> Case {
    let mut b = Bench::new(dir, "loops");
    let ground = b.ground("large.dwprt");
    let at = |by: f64, x: f64, y: f64| Placement::new(turned(by), DVec3::new(x, y, 0.0));
    let crank = b.insert("small.dwprt", at(1.0, -40.0, 0.0));
    let coupler = b.insert("large.dwprt", at(0.1, 0.0, 50.0));
    let rocker = b.insert("large.dwprt", at(1.3, 40.0, 60.0));
    b.hinge("A", [(ground, false), (crank, false)]);
    b.hinge("B", [(crank, true), (coupler, false)]);
    b.hinge("C", [(coupler, true), (rocker, true)]);
    b.hinge("D", [(ground, true), (rocker, false)]);
    let (right, top) = (datum(ground, "Right plane"), datum(ground, "Top plane"));
    if drive {
        b.doc.mate_angle("Drive", &right, &datum(crank, "Right plane"), &top, 60.0, false).unwrap();
    }
    b.copy();
    let bars = [crank, coupler, rocker];
    for _ in 1..count.div_ceil(3) {
        let mut onto = Vec::new();
        for bar in bars {
            let (source, at) = (b.source(bar), b.doc.assembly().component(bar).unwrap().placement);
            onto.push((bar, b.component(source, at)));
        }
        for pin in ["A", "B", "C", "D"] {
            b.mate(pin, &onto, |_| {});
        }
    }
    let (about, grip) = (b.read("A", 0), b.read("B", 0));
    Case {
        name: format!("closed loops {}", b.truth.components.len()),
        doc: b.open(),
        held: crank.into(),
        grip,
        about,
        turn: 0.05,
        drive: drive.then(|| ("Drive".into(), [60.0, 120.0])),
    }
}

/// Parts with no mate at all.
fn loose(dir: &Path, count: usize) -> Case {
    let mut b = Bench::new(dir, "loose");
    let first = b.insert("small.dwprt", Placement::IDENTITY);
    b.doc.set_fixed(&[first], false).unwrap();
    b.copy();
    let source = b.source(first);
    for i in 1..count {
        b.component(source, Placement::translation(DVec3::new(50.0 * (i % 20) as f64, 40.0 * (i / 20) as f64, 0.0)));
    }
    let doc = b.open();
    let about = DVec3::new(-30.0, 0.0, 0.0);
    Case {
        name: format!("loose parts {count}"),
        doc,
        held: first.into(),
        grip: DVec3::ZERO,
        about,
        turn: 0.1,
        drive: None,
    }
}

/// A rigid sub-assembly of many parts, turning on a pin through one of them.
fn rigid(dir: &Path, count: usize) -> Case {
    let inner = loose(dir, count);
    let mut inside = inner.doc;
    let file = dir.join("inside.dwasm");
    inside.save(Some(&file)).unwrap();
    let mut b = Bench::new(dir, "rigid");
    let ground = b.ground("small.dwprt");
    let sub = b.insert("inside.dwasm", Placement::translation(DVec3::new(20.0, 10.0, 0.0)));
    let part = OccurrencePath::root().child(soliddraft_assembly::Step::component(sub));
    let held: OccurrencePath = format!("{part}/{}", inner.held).parse().unwrap();
    let (x, y) = (corner(ground, true), corner(held.clone(), false));
    let p = datum(ground, "Top plane");
    let q = EndpointSelector { path: held.clone(), face: FaceSelector::Plane("Top plane".into()) };
    let along = Alignment::Aligned;
    b.doc.mate_hinge("Pin", [&x, &y], [&p, &q], along, along, false).unwrap();
    let (about, grip) = (b.read("Pin", 0), -b.read("Pin", 1));
    Case { name: format!("rigid sub-assembly {count}"), doc: b.doc, held, grip, about, turn: 0.05, drive: None }
}

fn world(doc: &AssemblyDocument, path: &OccurrencePath) -> Placement {
    doc.table().world(doc.table().find(path).unwrap())
}

struct Times<'a> {
    out: Option<&'a Path>,
    rows: Vec<Value>,
}

impl Times<'_> {
    fn note(&mut self, what: &str, mut ms: Vec<f64>) {
        ms.sort_by(f64::total_cmp);
        let (middle, most) = (ms[ms.len() / 2], ms[ms.len() - 1]);
        println!("{what:<52} middle {middle:>9.3} ms   most {most:>9.3} ms");
        self.rows.push(json!({ "what": what, "middle": middle, "most": most }));
        self.keep("times.json", &json!(self.rows));
    }

    fn keep(&self, name: &str, value: &Value) {
        if let Some(out) = self.out {
            std::fs::write(out.join(name), serde_json::to_vec_pretty(value).unwrap()).unwrap();
        }
    }

    fn places(&self, name: &str, doc: &AssemblyDocument) {
        let table = doc.table();
        let rows = (1..table.len() as u32).map(soliddraft_assembly::OccurrenceIndex);
        let places: Vec<Value> = rows.map(|row| json!([table.path(row), table.world(row)])).collect();
        self.keep(&format!("{}.json", name.replace(' ', "-")), &json!(places));
    }

    fn drag(&mut self, case: &mut Case) {
        let start = world(&case.doc, &case.held).apply(case.grip);
        let to = |step: usize| {
            let by = turned(case.turn * step as f64);
            Pull::point(case.grip, case.about + by * (start - case.about))
        };
        self.places(&format!("{} start", case.name), &case.doc);
        case.doc.begin_drag(case.held.clone()).unwrap();
        let mut steps = Vec::new();
        for step in 1..=STEPS {
            let t = Instant::now();
            case.doc.pull_drag(to(step)).unwrap();
            steps.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let Aim::Point(end) = to(STEPS).to else { unreachable!("a pull at a point") };
        let left = world(&case.doc, &case.held).apply(case.grip).distance(DVec3::from_array(end));
        println!("{}: the point held ends {left:.2e} mm from the pointer", case.name);
        self.note(&format!("{}: one step", case.name), steps);
        self.places(&case.name, &case.doc);
        let t = Instant::now();
        case.doc.commit_drag().unwrap();
        self.note(&format!("{}: letting go", case.name), vec![t.elapsed().as_secs_f64() * 1e3]);
        assert!(case.doc.solver().diagnostics.is_empty());
        assert!(case.doc.undo());
        // As the window has it: asked for once a frame and solved beside it.
        case.doc.begin_drag(case.held.clone()).unwrap();
        case.doc.drag_beside();
        let mut steps = Vec::new();
        for step in 1..=STEPS {
            let t = Instant::now();
            case.doc.pull_drag(to(step)).unwrap();
            while case.doc.drag_pending() {
                case.doc.poll_drag();
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
            steps.push(t.elapsed().as_secs_f64() * 1e3);
        }
        self.note(&format!("{}: one step beside the window", case.name), steps);
        case.doc.cancel_drag();
        // A quick hand: to and fro, as far in one step as in all of those.
        case.doc.begin_drag(case.held.clone()).unwrap();
        let mut steps = Vec::new();
        for step in [STEPS, 0, STEPS, 2 * STEPS, STEPS] {
            let t = Instant::now();
            case.doc.pull_drag(to(step)).unwrap();
            steps.push(t.elapsed().as_secs_f64() * 1e3);
        }
        self.note(&format!("{}: one long step", case.name), steps);
        case.doc.cancel_drag();
        // As the view asks: under the pointer, seen from above and a little beside, to and fro.
        case.doc.begin_drag(case.held.clone()).unwrap();
        let mut steps = Vec::new();
        for k in 1..=5 * STEPS {
            let round = (k % (4 * STEPS)) as f64 / STEPS as f64;
            let by = turned(case.turn * 2.0 * STEPS as f64 * if round < 2.0 { round } else { 4.0 - round });
            let at = case.about + by * (start - case.about);
            let eye = start + DVec3::new(-60.0, -40.0, 400.0);
            let t = Instant::now();
            case.doc.pull_drag(Pull::line(case.grip, [eye, (at - eye).normalize(), -DVec3::Z])).unwrap();
            steps.push(t.elapsed().as_secs_f64() * 1e3);
        }
        self.note(&format!("{}: one step to and fro", case.name), steps);
        case.doc.cancel_drag();
    }

    fn play(&mut self, case: &mut Case) {
        let Some((mate, [from, to])) = case.drive.take() else { return };
        case.doc.set_motion_keys(&mate, &[(0.0, from), (1.0, to)]).unwrap();
        let keys: &[MotionKey] = case.doc.timeline().motion_keys();
        assert_eq!(keys.len(), 2);
        let mut frames = Vec::new();
        for k in 0..STEPS {
            let t = Instant::now();
            case.doc.show_at(k as f64 / 30.0).unwrap();
            frames.push(t.elapsed().as_secs_f64() * 1e3);
        }
        self.note(&format!("{}: one frame of a motion", case.name), frames);
        self.places(&format!("{} played", case.name), &case.doc);
    }
}

#[test]
#[ignore = "measures for minutes; run it in a release build"]
fn drag_speed() {
    let out = std::env::var_os("DRAG_SPEED_OUT").map(PathBuf::from);
    let only = std::env::var("DRAG_SPEED_ONLY").unwrap_or_default();
    let scratch = std::env::temp_dir().join(format!("soliddraft-drag-speed-{}", std::process::id()));
    let dir = out.as_ref().map_or(scratch.clone(), |out| out.join("assemblies"));
    std::fs::create_dir_all(&dir).unwrap();
    part(&dir.join("small.dwprt"), Some([40.0, 30.0]));
    part(&dir.join("large.dwprt"), Some([80.0, 60.0]));
    part(&dir.join("disc.dwprt"), None);
    let mut times = Times { out: out.as_deref(), rows: Vec::new() };
    for count in [200, 1000] {
        type Make = fn(&Path, usize) -> Case;
        let cases: [(&str, Make); 6] = [
            ("chain", chain),
            ("gears", gears),
            ("loops", |dir, count| loops(dir, count, false)),
            ("driven", |dir, count| loops(dir, count, true)),
            ("loose", loose),
            ("rigid", rigid),
        ];
        for (name, make) in cases {
            if !format!("{name} {count}").contains(&only) {
                continue;
            }
            let t = Instant::now();
            let mut case = make(&dir, count);
            println!("{name} {count}: made in {:.1} s", t.elapsed().as_secs_f64());
            if case.drive.is_none() {
                times.drag(&mut case);
            }
            times.play(&mut case);
            if out.is_some() {
                case.doc.save(Some(&dir.join(format!("{name}-{count}.dwasm")))).unwrap();
            }
        }
    }
    if out.is_none() {
        std::fs::remove_dir_all(scratch).unwrap();
    }
}
