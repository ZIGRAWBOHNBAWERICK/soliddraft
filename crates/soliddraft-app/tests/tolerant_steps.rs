//! Every step on an imported part that is known only within a tolerance: the same commands, names,
//! colours, undo and saving as on any other part, with volumes worked out by hand.

use std::f64::consts::PI;
use std::sync::Arc;

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Command, Document, FeatureKind, FeatureStatus};
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{BodyAccuracy, FaceInfo, OpKind, StepOptions, SurfaceKind, Vec3, drawing};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{AppearanceTarget, DirectFaceFeature, DirectFaceOperation};

/// A 20 x 16 x 6 mm block with a 6 mm bore down its middle, one corner written 0.003 mm high.
const BLOCK: &str = include_str!("data/bored-block.step");
const PUBLIC_B: &str = include_str!("data/ow-public-spline-b.step");
const WHOLE: f64 = 20.0 * 16.0 * 6.0 - 54.0 * PI;

struct Part {
    doc: Document,
    book: ProposalBook,
}

impl Part {
    fn opened(name: &str, source: &str) -> Self {
        let part = Self::read(name, "import_step", source);
        part.tolerant();
        part
    }

    fn read(name: &str, tool: &str, source: &str) -> Self {
        let format = if tool == "import_iges" { "iges" } else { "step" };
        let own = (std::process::id(), std::thread::current().id());
        let path = std::env::temp_dir().join(format!("soliddraft-steps-{name}-{own:?}.{format}"));
        std::fs::write(&path, source).unwrap();
        let mut part =
            Self { doc: Document::new(name, soliddraft_app::startup::kernel()), book: ProposalBook::default() };
        let preview = part.call("preview_import", json!({ "path": path, "format": format })).unwrap();
        part.ok(tool, json!({ "path": path, "preview_token": preview["token"] }));
        std::fs::remove_file(path).unwrap();
        part
    }

    /// The 20 x 16 x 6 mm block, made here with one round fitted within a stated tolerance.
    fn fitted() -> Self {
        let kernel = Arc::new(CatallaxKernel::with_numerical_stand_in(&[OpKind::Fillet]));
        let mut part = Self { doc: Document::new("fitted round", kernel), book: ProposalBook::default() };
        let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 20, "height": 16 });
        part.ok("sketch", json!({ "plane": "top", "shapes": [block] }));
        part.ok("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
        let edge = part.edge(Vec3::new(10.0, 0.0, 6.0));
        part.ok("fillet", json!({ "edges": [edge], "radius": 2 }));
        assert!(
            matches!(
                part.doc.kernel().body_accuracy(part.body()).unwrap(),
                BodyAccuracy::Approximate { tolerance_mm } if tolerance_mm == "0.01"
            ),
            "the fitted round is known within a tolerance"
        );
        part
    }

    /// The 20 x 16 x 6 mm block, made here.
    fn made() -> Self {
        let doc = Document::new("made", soliddraft_app::startup::kernel());
        let mut part = Self { doc, book: ProposalBook::default() };
        let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 20, "height": 16 });
        part.ok("sketch", json!({ "plane": "top", "shapes": [block] }));
        part.ok("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
        part
    }

    /// The block made here, read back from both kinds of file, and the bored one within a tolerance.
    fn from_everywhere() -> Vec<(&'static str, Self)> {
        let made = Self::made();
        let (kernel, body) = (made.doc.kernel(), made.body());
        let step = kernel.export_step(body, &StepOptions::default()).unwrap().text;
        let iges = kernel.export_iges(&[body], &Default::default()).unwrap().text;
        let read = [Self::read("exact", "import_step", &step), Self::read("exact", "import_iges", &iges)];
        for part in &read {
            assert_eq!(part.doc.kernel().body_accuracy(part.body()).unwrap(), BodyAccuracy::Exact);
        }
        let [step, iges] = read;
        vec![("made", made), ("STEP", step), ("IGES", iges), ("bored", Self::opened("bored", BLOCK))]
    }

    fn drill(&mut self, at: [f64; 2], diameter: f64) -> Result<Value, String> {
        let top = self.face(Vec3::Z);
        self.call("hole", json!({ "face": top, "points": [[at[0], at[1], 6]], "diameter": diameter }))
    }

    fn undo_to(&mut self, depth: usize) {
        while self.doc.undo_depth() > depth {
            self.doc.undo().unwrap();
        }
    }

    fn call(&mut self, name: &str, input: Value) -> Result<Value, String> {
        let mut tools = CommandTools { doc: &mut self.doc, book: &mut self.book, surface: Surface::Mcp, drawing: None };
        let out = tools.call(name, input, &Caller::Mcp { client: "tolerant steps".into() });
        if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap_or(Value::Null)) }
    }

    fn ok(&mut self, name: &str, input: Value) {
        if let Err(why) = self.call(name, input.clone()) {
            panic!("{name} {input}: {why}");
        }
        self.sound(name);
    }

    fn sound(&self, after: &str) {
        for feature in &self.doc.features {
            assert_eq!(feature.status, FeatureStatus::Ok, "{after}: {}", feature.name);
        }
    }

    fn body(&self) -> soliddraft_kernel_api::BodyId {
        self.doc.display_body().expect("the part has a body")
    }

    fn tolerant(&self) {
        assert_eq!(self.doc.kernel().body_accuracy(self.body()).unwrap(), BodyAccuracy::Tolerant);
    }

    fn volume(&self) -> f64 {
        let mass = self.doc.kernel().mass_properties(self.body()).unwrap();
        let exact = self.doc.kernel().body_accuracy(self.body()).unwrap() == BodyAccuracy::Exact;
        assert!(exact || mass.estimate().is_some(), "a tolerant part's numbers are estimates");
        mass.volume.without_mark()
    }

    /// The step made the volume it should, on a part that is still one known within a tolerance.
    fn is(&self, step: &str, expected: f64) {
        self.tolerant();
        self.weighs(step, expected);
    }

    /// The same of a part that a step built within a tolerance the engine states as a length.
    fn weighs(&self, step: &str, expected: f64) {
        assert_ne!(self.doc.kernel().body_accuracy(self.body()).unwrap(), BodyAccuracy::Exact, "{step}");
        let volume = self.volume();
        assert!((volume - expected).abs() < 2e-3, "{step}: {volume} is not {expected}");
        let topology = self.doc.kernel().topology(self.body()).unwrap();
        for face in &topology.faces {
            assert!(self.doc.named_face(face.id).is_some(), "{step}: a face without a name: {face:?}");
        }
        assert!(self.doc.meshes.values().all(|mesh| mesh.triangle_count() > 0), "{step} is drawn");
    }

    fn faces(&self) -> Vec<FaceInfo> {
        self.doc.kernel().topology(self.body()).unwrap().faces
    }

    /// The name of the largest flat face that looks this way.
    fn face(&self, normal: Vec3) -> String {
        let faces = self.faces();
        let flat = faces.iter().filter(|face| face.normal.is_some_and(|n| n.distance(normal) < 1e-6));
        let largest = flat.max_by(|a, b| a.area.total_cmp(&b.area)).expect("a face that looks this way");
        self.doc.any_face_ref(largest.id).unwrap().label
    }

    /// The name of the edge whose middle is here.
    fn edge(&self, middle: Vec3) -> String {
        let topology = self.doc.kernel().topology(self.body()).unwrap();
        let away = |at: Vec3| at.distance(middle);
        let edge = topology.edges.iter().min_by(|a, b| away(a.midpoint).total_cmp(&away(b.midpoint))).unwrap();
        assert!(away(edge.midpoint) < 0.01, "no edge at {middle:?}: {edge:?}");
        let named = self.doc.edges.iter().find(|named| named.id == edge.id).expect("the edge has a name");
        format!("{} · {}", self.doc.feature(named.feature).unwrap().name, named.label)
    }

    fn reopened(&mut self) -> Self {
        let path = std::env::temp_dir().join(format!(
            "soliddraft-steps-{}-{:?}.dwprt",
            std::process::id(),
            std::thread::current().id()
        ));
        soliddraft_app::file::save(&mut self.doc, &path).unwrap();
        let doc = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
        std::fs::remove_file(path).unwrap();
        let part = Self { doc, book: ProposalBook::default() };
        part.sound("reopened");
        part
    }

    /// Every face's name with where it is.
    fn names(&self) -> Vec<(String, [i64; 3])> {
        let place = |at: Vec3| [at.x, at.y, at.z].map(|v| (v * 1e3).round() as i64);
        let name = |face: &FaceInfo| {
            let named = self.doc.named_face(face.id).unwrap();
            (format!("{} {}", named.feature, named.label), place(face.centroid))
        };
        let mut names: Vec<_> = self.faces().iter().map(name).collect();
        names.sort();
        names
    }
}

#[test]
fn every_step_goes_on_from_a_tolerant_part_and_from_each_other() {
    let mut part = Part::opened("chain", BLOCK);
    part.is("import", WHOLE);
    let top = part.face(Vec3::Z);
    let painted = part.faces().into_iter().find(|f| f.normal == Some(Vec3::Z)).unwrap().id;
    let face = part.doc.any_face_ref(painted).unwrap();
    let red = Srgb::new(200, 20, 20);
    let colour = Appearance::new("red".to_owned(), "Red".to_owned(), red);
    part.doc.set_appearance(AppearanceTarget::Face { face }, Some(colour)).unwrap();

    let boss = json!({ "shape": "circle", "center": [7, 3, 6], "diameter": 3 });
    part.ok("sketch", json!({ "plane": top, "shapes": [boss] }));
    part.ok("extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
    let mut expected = WHOLE + 11.25 * PI;
    part.is("boss", expected);

    let pocket = json!({ "shape": "rectangle", "center": [-6.5, 3, 6], "width": 4, "height": 3 });
    part.ok("sketch", json!({ "plane": top, "shapes": [pocket] }));
    part.ok("cut", json!({ "sketch": "Sketch2", "through_all": false, "depth": 2, "flip": false }));
    expected -= 24.0;
    part.is("cut", expected);

    // A stepped, blind hole: 2 mm wide and 4 deep, with 3 mm wide and 1 deep at its mouth.
    let stepped = json!({ "face": top, "points": [[7, -5.5, 6]], "diameter": 2, "depth": 4,
        "counterbore": { "diameter": 3, "depth": 1 } });
    part.ok("hole", stepped);
    expected -= 3.0 * PI + 2.25 * PI;
    part.is("hole", expected);

    let edge = part.edge(Vec3::new(0.0, 8.0, 6.0));
    part.ok("fillet", json!({ "edges": [edge], "radius": 1 }));
    expected -= (1.0 - PI / 4.0) * 20.0;
    part.is("fillet", expected);

    let edge = part.edge(Vec3::new(0.0, 8.0, 0.0));
    part.ok("chamfer", json!({ "edges": [edge], "distance": 1 }));
    expected -= 10.0;
    part.is("chamfer", expected);

    let row = json!({ "source": "Boss-Extrude1", "direction": [0, -1, 0], "spacing": 4, "count": 2 });
    part.ok("linear_pattern", row);
    expected += 11.25 * PI;
    part.is("pattern", expected);

    // The colour stayed on the face it was given to.
    let table = part.doc.model().appearance_table(None);
    let coloured: Vec<_> = part.faces().into_iter().filter(|face| table.of(face.id).base_color == red).collect();
    assert!(table.lost.is_empty());
    assert!(coloured.len() == 1 && coloured[0].normal == Some(Vec3::Z), "{coloured:?}");

    let right = part.face(Vec3::X);
    part.ok("mirror", json!({ "plane": right, "keep_original": true }));
    expected *= 2.0;
    part.is("mirror", expected);

    // It opens again as it was saved, with every name on the same face.
    let mut reopened = part.reopened();
    reopened.is("reopened", expected);
    assert_eq!(reopened.names(), part.names());

    // A change to an early step runs through the later ones.
    reopened.ok("edit_cut", json!({ "feature": "Cut-Extrude1", "through_all": false, "depth": 3, "flip": false }));
    reopened.is("edited", expected - 24.0);
    reopened.doc.undo().unwrap();
    reopened.is("undone", expected);

    // And each step is undone by itself.
    for back in [expected / 2.0, expected / 2.0 - 11.25 * PI] {
        part.doc.undo().unwrap();
        part.sound("undo");
        part.is("undo", back);
    }
}

/// A slot that parts the block leaves one body in two pieces, which is measured, drawn, cut
/// through, written and gone on from as one.
#[test]
fn a_part_cut_in_two_goes_on_as_one_body() {
    let mut part = Part::opened("parted", BLOCK);
    let top = part.face(Vec3::Z);
    let slot = json!({ "shape": "rectangle", "center": [-5, 0, 6], "width": 1, "height": 30 });
    part.ok("sketch", json!({ "plane": top, "shapes": [slot] }));
    part.ok("cut", json!({ "sketch": "Sketch1", "through_all": true, "depth": 1, "flip": false }));
    let mut expected = WHOLE - 96.0;
    part.is("slot", expected);
    let kernel = part.doc.kernel();
    assert_eq!(kernel.pieces(part.body()).unwrap(), 2);

    let front = drawing::ViewSpec::standard(drawing::StandardView::Front);
    assert!(!kernel.view_curves(part.body(), &front).unwrap().curves.is_empty());
    let across = drawing::section::SectionSpec { view: front, origin: Vec3::new(0.0, 5.0, 3.0), along: None };
    let section = kernel.section_view(part.body(), &across).unwrap();
    // 19 x 6 mm of material at y = 5, clear of the bore.
    let area: f64 = section.region_areas(&front.frame().unwrap()).iter().sum();
    assert!((area - 114.0).abs() < 0.05, "{area}");
    let step = kernel.export_step(part.body(), &StepOptions::default()).unwrap();
    assert!(step.report.tolerant && step.report.solids == 2, "{:?}", step.report);

    // One hole from the side through both pieces and the gap between them.
    let side = part.face(Vec3::X);
    part.ok("hole", json!({ "face": side, "points": [[10, 5, 3]], "diameter": 2 }));
    expected -= 19.0 * PI;
    part.is("hole", expected);
    assert_eq!(part.doc.kernel().pieces(part.body()).unwrap(), 2);
    assert_eq!(part.reopened().names(), part.names());
}

/// What a picture needs of a view's visible lines: they reach as far each way as the part does,
/// and none of them just stops. Each end meets another line, or the line goes on out of sight,
/// as a contour does that turns behind its own face.
fn the_outline_is_whole(part: &Part, view: drawing::StandardView, seen: &drawing::ViewCurves, label: &str) {
    let frame = drawing::ViewSpec::standard(view).frame().unwrap();
    let sampled = |visible: bool| -> Vec<(drawing::CurveSource, Vec<Vec3>)> {
        let seen = seen.curves.iter().filter(|curve| curve.visible == visible);
        seen.map(|curve| (curve.source, curve.curve.sample(1e-3))).collect()
    };
    let (shown, hidden) = (sampled(true), sampled(false));
    let lines: Vec<&Vec<Vec3>> = shown.iter().map(|(_, line)| line).collect();
    let across = |points: &mut dyn Iterator<Item = Vec3>| {
        points.map(|p| frame.project(p)).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [b[0].min(p.u), b[1].min(p.v), b[2].max(p.u), b[3].max(p.v)]
        })
    };
    let mesh = part.doc.kernel().tessellate(part.body(), &Default::default()).unwrap();
    let body = across(&mut mesh.positions.iter().map(|p| Vec3::new(p[0].into(), p[1].into(), p[2].into())));
    let drawn = across(&mut lines.iter().flat_map(|line| line.iter()).copied());
    for (side, (body, drawn)) in body.iter().zip(drawn).enumerate() {
        assert!((body - drawn).abs() < 0.05, "{label} {view:?}: side {side} is drawn to {drawn}, the part to {body}");
    }
    let on_sheet = |p: Vec3| {
        let p = frame.project(p);
        (p.u, p.v)
    };
    let from = |p: (f64, f64), a: (f64, f64), b: (f64, f64)| {
        let (du, dv) = (b.0 - a.0, b.1 - a.1);
        let long = du * du + dv * dv;
        let along = if long > 0.0 { (((p.0 - a.0) * du + (p.1 - a.1) * dv) / long).clamp(0.0, 1.0) } else { 0.0 };
        (p.0 - a.0 - du * along).hypot(p.1 - a.1 - dv * along)
    };
    for (i, line) in lines.iter().enumerate() {
        let (first, last) = (line[0], line[line.len() - 1]);
        if first.distance(last) < 1e-6 {
            continue;
        }
        for end in [first, last].map(on_sheet) {
            let passes = |other: &[Vec3]| other.windows(2).any(|w| from(end, on_sheet(w[0]), on_sheet(w[1])) < 0.05);
            let met = lines.iter().enumerate().any(|(other, line)| other != i && passes(line));
            let goes_on = hidden.iter().any(|(source, line)| *source == shown[i].0 && passes(line));
            assert!(met || goes_on, "{label} {view:?}: line {i} stops at {end:?}");
        }
    }
}

/// A fillet or a hole asked for by a face or an edge of one body is made on that body,
/// whichever body is active.
#[test]
fn a_step_joins_the_body_it_is_made_on() {
    for (from, mut part) in Part::from_everywhere() {
        let (top, bottom, edge) = (part.face(Vec3::Z), part.face(-Vec3::Z), part.edge(Vec3::new(0.0, 8.0, 6.0)));
        let apart = json!([{ "shape": "circle", "center": [100, 100, 0], "diameter": 10 }]);
        part.ok("sketch", json!({ "plane": "top", "shapes": apart }));
        let sketch = last_sketch(&part);
        part.ok("extrude", json!({ "sketch": sketch, "depth": 5, "flip": false, "merge": false }));
        let bodies = |part: &Part| -> Vec<f64> {
            let kernel = part.doc.kernel();
            let volume = |body| kernel.mass_properties(body).unwrap().volume.without_mark();
            part.doc.model().live_bodies().into_iter().map(|(_, body)| volume(body)).collect()
        };
        let between = part.call("measure", json!({ "a": top, "b": bottom })).unwrap();
        assert_eq!(between["distance_mm"], 6.0, "{from}");
        let before = bodies(&part);
        part.ok("hole", json!({ "face": top, "points": [[-6.5, 0, 6]], "diameter": 3 }));
        part.ok("fillet", json!({ "edges": [edge], "radius": 1 }));
        let after = bodies(&part);
        assert_eq!(after.len(), 2, "{from}");
        assert!(after[0] < before[0] - 40.0 && (after[1] - before[1]).abs() < 1e-3, "{from}: {before:?} {after:?}");
    }
}

/// A cut, a hole or a pattern placed beside the part would build and change nothing, so it is
/// refused with where it went wrong, wherever the part came from.
#[test]
fn what_takes_nothing_from_the_part_is_refused_wherever_it_came_from() {
    for (from, mut part) in Part::from_everywhere() {
        let top = part.face(Vec3::Z);
        let beside = json!([{ "shape": "circle", "center": [200, 200, 6], "diameter": 5 }]);
        part.ok("sketch", json!({ "plane": top, "shapes": beside }));
        let sketch = last_sketch(&part);
        let (volume, depth) = (part.volume(), part.doc.undo_depth());
        let far = json!([200, 200, 6]);
        for (tool, input, says) in [
            ("cut", json!({ "sketch": sketch, "through_all": true, "depth": 1, "flip": false }), "does not meet"),
            ("hole", json!({ "face": top, "points": [far], "diameter": 2 }), "does not meet"),
        ] {
            let why = part.call(tool, input).expect_err(&format!("{from}: {tool} beside the part"));
            let why = soliddraft_app::geometry_message::for_user(&why);
            assert!(why.contains(says), "{from}: {tool}: {why}");
            assert_eq!((part.doc.undo_depth(), part.volume()), (depth, volume), "{from}: {tool}");
        }
    }
}

/// A drawing of an opened spline or a form box keeps the engine's clean visible outlines and
/// what they cost: the sampled whole-curve view, not a screen preview.
#[test]
fn a_spline_and_a_form_box_draw_solid_outlines_in_each_view_fast() {
    let doc = Document::new("form box", soliddraft_app::startup::kernel());
    let mut form = Part { doc, book: ProposalBook::default() };
    form.ok("form", json!({ "box": { "size": [10, 10, 10] } }));
    for (label, part) in [("public spline", Part::opened("public-spline-b", PUBLIC_B)), ("form box", form)] {
        let expected = if label == "public spline" { [5usize, 4, 9, 7] } else { [4, 6, 4, 12] };
        let started = std::time::Instant::now();
        let mut counts = Vec::new();
        for view in [
            drawing::StandardView::Front,
            drawing::StandardView::Top,
            drawing::StandardView::Left,
            drawing::StandardView::Isometric,
        ] {
            let seen = part.doc.kernel().view_curves(part.body(), &drawing::ViewSpec::standard(view)).unwrap();
            let visible = seen.curves.iter().filter(|curve| curve.visible).count();
            counts.push(visible);
            assert!(!seen.unproved, "{label} {view:?}: a drawing view is not a screen preview");
            assert!(
                seen.curves.iter().all(|curve| !curve.uncertain),
                "{label} {view:?}: a clean outline has no uncertain curve: {:?}",
                seen.curves
            );
            assert!(
                seen.approximate.iter().any(|code| code == "app.approximate-body"),
                "{label} {view:?}: a view of a body within a tolerance is an estimate: {:?}",
                seen.approximate
            );
            assert!(
                seen.approximate.iter().any(|code| code == "app.view-sampled"),
                "{label} {view:?}: the view is sampled from the body's mesh: {:?}",
                seen.approximate
            );
            the_outline_is_whole(&part, view, &seen, label);
        }
        assert_eq!(counts, expected, "{label}: visible whole curves");
        let elapsed = started.elapsed();
        assert!(elapsed < std::time::Duration::from_secs(2), "{label} views took {elapsed:?}");
    }
}

/// A wall goes round the outside, the floor and the bore. A part grown by 1 mm has every point 1 mm
/// further out, so it is round about each edge, each corner and each rim of the bore.
#[test]
fn an_opened_part_is_hollowed_and_grown() {
    let mut part = Part::opened("walls", BLOCK);
    let top = part.face(Vec3::Z);
    let depth = part.doc.undo_depth();
    part.ok("shell", json!({ "open_faces": [top], "thickness": 1 }));
    part.is("hollow", WHOLE - (18.0 * 14.0 - 16.0 * PI) * 5.0);
    assert_eq!(part.reopened().names(), part.names());
    part.undo_to(depth);
    part.ok("offset", json!({ "distance": 1 }));
    let block = 1920.0 + 1072.0 + 168.0 * PI / 4.0 + 4.0 * PI / 3.0;
    let bore = 4.0 * PI * 6.0 + 2.0 * PI * (29.0 / 3.0 - 1.5 * PI);
    part.is("grown", block - bore);
}

/// What needs a shape known exactly, and a hole or a round with no room, says so in plain
/// words and leaves the part as it was.
#[test]
fn what_cannot_be_done_on_a_tolerant_part_says_so() {
    let mut part = Part::opened("refused", BLOCK);
    let top = part.face(Vec3::Z);
    let edge = part.edge(Vec3::new(0.0, 8.0, 6.0));
    let depth = part.doc.undo_depth();
    for (tool, input, says) in [
        ("shell", json!({ "open_faces": [top], "thickness": 7 }), "too thick"),
        ("hole", json!({ "face": top, "points": [[40, 0, 6]], "diameter": 2 }), "does not meet the part"),
        ("fillet", json!({ "edges": [edge], "radius": 30 }), "radius"),
    ] {
        let why = part.call(tool, input).expect_err(tool);
        let why = soliddraft_app::geometry_message::for_user(&why);
        assert!(why.contains(says), "{tool}: {why}");
        assert!(!why.contains("tolerant.") && !why.contains("kernel"), "{tool}: {why}");
        assert_eq!(part.doc.undo_depth(), depth, "{tool} left the part changed");
    }
    part.is("refusals", WHOLE);
}

/// Thicken names a face it cannot work on, and up to next says what it did not meet instead of
/// suggesting a depth.
#[test]
fn thicken_and_up_to_next_refusals_name_the_face() {
    let mut part = Part::opened("words", BLOCK);
    let round = part.faces().into_iter().find(|face| face.normal.is_none()).expect("the bore").id;
    let round = part.doc.any_face_ref(round).unwrap().label;
    let why = part.call("thicken", json!({ "faces": [round], "thickness": 1, "side": "front" })).expect_err("round");
    let why = soliddraft_app::geometry_message::for_user(&why);
    assert!(
        why.contains("Thicken cannot add a wall to a curved face or a flat face written as a spline sheet"),
        "{why}"
    );
    assert!(why.contains("use another feature, or a part whose flat faces are exact planes"), "{why}");
    assert!(
        !why.contains("pick a flat face") && !why.contains("smaller thickness") && !why.contains("one planar face"),
        "{why}"
    );

    // A part whose six flat faces are all written as spline sheets, as in public 00006623: every one
    // gives the same truthful refusal, with no impossible "pick a flat face" next step.
    let mut sheets = Part::opened("sheet box", include_str!("data/sheet-box.step"));
    let flats: Vec<_> =
        sheets.faces().into_iter().filter(|face| face.surface == SurfaceKind::Plane && face.normal.is_some()).collect();
    assert_eq!(flats.len(), 6);
    for face in flats {
        let label = sheets.doc.any_face_ref(face.id).unwrap().label;
        let why = sheets
            .call("thicken", json!({ "faces": [label], "thickness": 1, "side": "front" }))
            .expect_err("spline flat");
        let why = soliddraft_app::geometry_message::for_user(&why);
        assert!(
            why.contains("Thicken cannot add a wall to a curved face or a flat face written as a spline sheet"),
            "{why}"
        );
        assert!(why.contains("use another feature, or a part whose flat faces are exact planes"), "{why}");
        assert!(!why.contains("pick a flat face") && !why.contains("smaller thickness"), "{why}");
    }

    part.ok(
        "sketch",
        json!({ "plane": "top", "offset": 10, "shapes": [{ "shape": "circle", "center": [40.0, 0.0, 10.0], "diameter": 2 }] }),
    );
    let sketch = part.doc.features.last().unwrap().name.clone();
    let why = part
        .call("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_next": true }))
        .expect_err("no next face");
    let why = soliddraft_app::geometry_message::for_user(&why);
    assert!(why.contains("The extrusion does not meet a next face all the way round"), "{why}");
    assert!(why.contains("pick a face limit or give it a depth"), "{why}");
    assert!(!why.contains("another depth"), "{why}");
}

/// A flat face of an opened part is a loft section at either end of the profile list, and the
/// loft joins the part it was built on.
#[test]
fn an_opened_flat_face_is_a_loft_section_at_either_end() {
    // The rectangles taper linearly over 3 mm: height * (A0 + A1 + sqrt(A0*A1)) is not the
    // ruled loft's volume; integrating (16 - 8s)(6 - 2s) gives 3 * (96 - 40 + 16/3).
    let one_section = 3.0 * (16.0 * 6.0 - 40.0 + 16.0 / 3.0);
    for face_first in [true, false] {
        let mut part = Part::opened("loft face", BLOCK);
        let face = part.face(Vec3::X);
        part.ok(
            "sketch",
            json!({ "plane": "right", "offset": 13, "shapes": [
                { "shape": "rectangle", "center": [0, 3], "width": 8, "height": 4 }
            ] }),
        );
        let sketch = part.doc.features.last().unwrap().name.clone();
        let profiles = if face_first { json!([face, sketch]) } else { json!([sketch, face]) };
        part.ok("loft", json!({ "profiles": profiles, "shape": "ruled" }));
        part.is("loft from a face", WHOLE + one_section);
        assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid);
        // The face the loft started from is gone from the part; naming it again keeps it.
        let loft = part.doc.features.last().unwrap().name.clone();
        part.ok("edit_loft", json!({ "feature": loft, "profiles": profiles, "shape": "smooth" }));
        part.is("the same loft edited", WHOLE + one_section);
    }
}

/// A circle has one start, so the other outline turns to meet it, whichever of the two is
/// named first. With the face's own start kept, the sides twisted until they crossed.
#[test]
fn a_circle_and_a_flat_face_loft_in_either_order() {
    for (from, mut part) in Part::from_everywhere() {
        let top = part.face(Vec3::Z);
        part.ok(
            "sketch",
            json!({ "plane": top, "offset": 5, "shapes": [{ "shape": "circle", "center": [0, 0], "diameter": 8 }] }),
        );
        let circle = last_sketch(&part);
        let before = part.volume();
        let mut grown = Vec::new();
        for profiles in [json!([top, circle]), json!([circle, top])] {
            let started = std::time::Instant::now();
            part.ok("loft", json!({ "profiles": profiles, "shape": "ruled" }));
            eprintln!("TIME {from} {profiles}: {:?}", started.elapsed());
            assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid, "{from}");
            grown.push(part.volume() - before);
            part.doc.undo().unwrap();
        }
        // More than the cylinder on the circle, less than the prism on the face.
        assert!(grown[0] > 5.0 * 16.0 * std::f64::consts::PI && grown[0] < 5.0 * 320.0, "{from}: {grown:?}");
        assert!((grown[0] - grown[1]).abs() < 1e-2, "{from}: {grown:?}");
    }
}

/// An opened box whose edges are rounded is hollowed by the app's own shell command.
#[test]
fn an_opened_rounded_box_is_hollowed_through_the_app_command() {
    let mut part = Part::opened("rounded hollow", BLOCK);
    let corner = part.edge(Vec3::new(10.0, 8.0, 3.0));
    part.ok("fillet", json!({ "edges": [corner], "radius": 2 }));
    let before = part.volume();
    let top = part.face(Vec3::Z);
    part.ok("shell", json!({ "open_faces": [top], "thickness": 1 }));
    part.tolerant();
    let after = part.volume();
    assert!(after < before - 500.0 && after > 0.0, "hollowed {before} to {after}");
    assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid);
    let reopened = part.reopened();
    assert!((reopened.volume() - after).abs() < 2e-3, "{} vs {after}", reopened.volume());
    assert_eq!(reopened.names(), part.names());
}

fn apply_styled(
    part: &mut Part,
    ids: &[soliddraft_kernel_api::EdgeId],
    radius: f64,
    style: soliddraft_kernel_api::FilletStyle,
) {
    let edges = ids.iter().map(|&id| part.doc.edge_ref(id).expect("an edge ref on a held part")).collect();
    let command = Command::AddFillet { params: soliddraft_app::document::FilletParams { edges, radius, style } };
    let id = part
        .doc
        .apply_form(command)
        .unwrap_or_else(|error| panic!("styled fillet: {}", soliddraft_app::geometry_message::for_user(&error)))
        .expect("the fillet adds a feature");
    assert_eq!(part.doc.feature(id).unwrap().status, FeatureStatus::Ok);
    part.sound("styled fillet");
}

fn styled_fillet(part: &mut Part, middles: &[Vec3], radius: f64, style: soliddraft_kernel_api::FilletStyle) {
    let topology = part.doc.kernel().topology(part.body()).unwrap();
    let ids: Vec<_> = middles
        .iter()
        .map(|&middle| {
            let away = |at: Vec3| at.distance(middle);
            let edge = topology.edges.iter().min_by(|a, b| away(a.midpoint).total_cmp(&away(b.midpoint))).unwrap();
            assert!(away(edge.midpoint) < 0.01, "no edge at {middle:?}");
            edge.id
        })
        .collect();
    apply_styled(part, &ids, radius, style);
}

fn styled_corner(part: &mut Part, corner: Vec3, radius: f64, style: soliddraft_kernel_api::FilletStyle) {
    let topology = part.doc.kernel().topology(part.body()).unwrap();
    let away = |at: Vec3| at.distance(corner);
    let vertex = topology.vertices.iter().min_by(|a, b| away(a.position).total_cmp(&away(b.position))).unwrap();
    assert!(away(vertex.position) < 0.01, "no corner at {corner:?}");
    let ids: Vec<_> =
        topology.edges.iter().filter(|edge| edge.vertices.contains(&vertex.id)).map(|edge| edge.id).collect();
    assert_eq!(ids.len(), 3, "corner at {corner:?} has {} edges", ids.len());
    apply_styled(part, &ids, radius, style);
}

fn held(part: &Part, step: &str) {
    let accuracy = part.doc.kernel().body_accuracy(part.body()).unwrap();
    assert!(matches!(accuracy, BodyAccuracy::Tolerant | BodyAccuracy::Approximate { .. }), "{step}: {accuracy:?}");
    assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid, "{step}");
}

/// Wrapping, imprinting, smooth rounds, a corner of smooth rounds and a variable round all
/// build on an opened part and on a part fitted within a tolerance.
#[test]
fn smooth_rounds_variable_rounds_wrap_and_imprint_build_on_held_parts() {
    use soliddraft_kernel_api::{FilletStyle, SetbackFit};
    for opened in [true, false] {
        let label = if opened { "opened" } else { "fitted round" };
        let make = || if opened { Part::opened("held", BLOCK) } else { Part::fitted() };

        let mut part = make();
        let top = part.face(Vec3::Z);
        wrap_sketch(&mut part);
        let sketch = last_sketch(&part);
        part.ok("wrap", json!({ "sketch": sketch, "face": top, "mode": "emboss", "height": 1 }));
        held(&part, &format!("{label} wrap"));

        let mut part = make();
        part.ok("imprint", json!({ "path": { "start": [-5, -8, 6], "end": [-5, 8, 6] } }));
        held(&part, &format!("{label} imprint path"));

        let mut part = make();
        second_body(&mut part);
        let tool = part.doc.model().live_bodies().into_iter().find(|(key, _)| *key != 0).map(|(key, _)| key).unwrap();
        part.ok("imprint", json!({ "tool_body": tool }));
        held(&part, &format!("{label} imprint body"));

        let mut part = make();
        styled_fillet(&mut part, &[Vec3::new(0.0, 8.0, 0.0)], 1.0, FilletStyle::CurvatureContinuous);
        held(&part, &format!("{label} smooth round"));

        let mut part = make();
        styled_fillet(
            &mut part,
            &[Vec3::new(-10.0, 0.0, 6.0)],
            1.0,
            FilletStyle::Variable { end_radius: 2.0, reverse: false },
        );
        held(&part, &format!("{label} variable round"));

        let mut part = make();
        styled_corner(
            &mut part,
            Vec3::new(-10.0, 8.0, 6.0),
            1.0,
            FilletStyle::CurvatureContinuousSetback { setback: 1.5, fit: SetbackFit::Keep },
        );
        held(&part, &format!("{label} smooth corner"));

        let mut part = make();
        styled_corner(&mut part, Vec3::new(-10.0, 8.0, 6.0), 1.0, FilletStyle::CurvatureContinuousCorner);
        held(&part, &format!("{label} smooth corner patch"));
    }
}

/// A step that would leave a wall or a gap with no thickness is refused, with the same words on a
/// part made here, on one read from either kind of file and on one known within a tolerance. One
/// that stays a hair clear of it is made.
#[test]
fn a_part_that_would_touch_itself_is_refused_wherever_it_came_from() {
    for (from, mut part) in Part::from_everywhere() {
        let bored = from == "bored";
        if !bored {
            part.drill([0.0, 0.0], 6.0).unwrap();
        }
        let before = part.volume();
        assert!((before - WHOLE).abs() < 2e-3, "{from}: {before}");
        let depth = part.doc.undo_depth();
        let refused = |part: &mut Part, what: &str, answer: Result<Value, String>| {
            let why = answer.err().unwrap_or_else(|| panic!("{from}: {what} was made"));
            let why = soliddraft_app::geometry_message::for_user(&why);
            assert!(why.contains("touch itself"), "{from}: {what}: {why}");
            part.undo_to(depth);
            assert_eq!(part.volume(), before, "{from}: {what} left the part changed");
        };
        // On the seam of the bore, which is an edge already, beside it, and at the side.
        for (at, what) in [([4.0, 0.0], "a bore at a seam"), ([0.0, 4.0], "a bore at a bore"), ([9.0, -5.0], "a side")]
        {
            let answer = part.drill(at, 2.0);
            refused(&mut part, what, answer);
        }
        let top = part.face(Vec3::Z);
        let pin = |x: f64| json!([{ "shape": "circle", "center": [x, 5.5, 6], "diameter": 2 }]);
        part.ok("sketch", json!({ "plane": top, "shapes": pin(-7.0) }));
        let first = part.doc.features.last().unwrap().name.clone();
        part.ok("extrude", json!({ "sketch": first, "depth": 3, "flip": false }));
        part.ok("sketch", json!({ "plane": top, "shapes": pin(-5.0) }));
        let second = part.doc.features.last().unwrap().name.clone();
        let answer = part.call("extrude", json!({ "sketch": second, "depth": 3, "flip": false }));
        refused(&mut part, "two bosses side by side", answer);

        part.drill([4.02, 0.0], 2.0).unwrap();
        let volume = part.volume();
        assert!((volume - (before - 6.0 * PI)).abs() < 2e-3, "{from}: a thin wall leaves {volume}");
        assert!(part.names().iter().all(|(name, _)| !name.is_empty()));
    }
}

/// A round or a bevel larger than the face beside its edge is refused alike, and an exact import
/// stays exact: the way within a tolerance is for what has no exact construction, not for what
/// does not fit.
/// A bevel as wide as that face leaves nothing of it. It is taken wherever the part came from,
/// and is the wedge that is left.
#[test]
fn a_size_that_does_not_fit_is_refused_wherever_the_part_came_from() {
    for (from, mut part) in Part::from_everywhere() {
        let before = (part.volume(), part.doc.kernel().body_accuracy(part.body()).unwrap());
        let edge = part.edge(Vec3::new(0.0, 8.0, 6.0));
        let depth = part.doc.undo_depth();
        for (tool, key, size, says) in [
            ("fillet", "radius", 7.0, "radius"),
            ("fillet", "radius", 16.0, "radius"),
            ("chamfer", "distance", 6.0, "chamfer"),
            ("chamfer", "distance", 7.0, "chamfer"),
            ("chamfer", "distance", 16.0, "chamfer"),
        ] {
            let answer = part.call(tool, json!({ "edges": [edge], key: size }));
            if tool == "chamfer" && size == 6.0 {
                // Of the 360 mm³ under the bevel the bore had this much: 2 (y - 2) √(9 - y²) from
                // y = 2 to y = 3.
                let bored = 10.0 * 5f64.sqrt() / 3.0 - 9.0 * PI + 4.0 * 5f64.sqrt() + 18.0 * (2.0f64 / 3.0).asin();
                let had = if from == "bored" { bored } else { 0.0 };
                answer.unwrap_or_else(|why| panic!("{from}: {tool} {size}: {why}"));
                let volume = part.volume();
                assert!((volume - (before.0 - 360.0 + had)).abs() < 2e-3, "{from}: {tool} {size} leaves {volume}");
                part.undo_to(depth);
                continue;
            }
            let why = answer.err().unwrap_or_else(|| panic!("{from}: {tool} {size} was made"));
            let why = soliddraft_app::geometry_message::for_user(&why).to_lowercase();
            assert!(why.contains(says) && !why.contains("kernel"), "{from}: {tool} {size}: {why}");
            assert_eq!(part.doc.undo_depth(), depth, "{from}: {tool} {size}");
        }
        assert_eq!(part.volume(), before.0, "{from}");
        // The largest that fits takes up the side to its last bit.
        for (tool, key, size, cut) in
            [("fillet", "radius", 6.0, 36.0 * (1.0 - PI / 4.0)), ("chamfer", "distance", 5.5, 5.5 * 5.5 / 2.0)]
        {
            part.ok(tool, json!({ "edges": [edge], key: size }));
            let volume = part.volume();
            // The bore reaches 5 mm from the side, so a wide strip meets it on the bored block.
            if from != "bored" {
                assert!((volume - (before.0 - 20.0 * cut)).abs() < 2e-3, "{from}: {tool} {size} leaves {volume}");
            }
            assert_eq!(part.doc.kernel().body_accuracy(part.body()).unwrap(), before.1, "{from}: {tool} {size}");
            part.undo_to(depth);
        }
    }
}

/// A bevel that ends on a curved wall has no exact construction. An exact import takes it within a
/// tolerance, from either kind of file, and goes on from there.
#[test]
fn an_exact_import_goes_on_within_a_tolerance_from_either_kind_of_file() {
    let doc = Document::new("bitten", soliddraft_app::startup::kernel());
    let mut made = Part { doc, book: ProposalBook::default() };
    let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
    made.ok("sketch", json!({ "plane": "top", "shapes": [block] }));
    made.ok("extrude", json!({ "sketch": "Sketch1", "depth": 20, "flip": false }));
    let bite = json!({ "shape": "circle", "center": [20, 5, 0], "diameter": 16 });
    made.ok("sketch", json!({ "plane": "top", "shapes": [bite] }));
    made.ok("cut", json!({ "sketch": "Sketch2", "through_all": true, "depth": 1, "flip": true }));
    let (kernel, body, whole) = (made.doc.kernel(), made.body(), made.volume());
    let step = kernel.export_step(body, &StepOptions::default()).unwrap().text;
    let iges = kernel.export_iges(&[body], &Default::default()).unwrap().text;
    // The edge runs 25 mm from its corner to the middle of the bite, and the bevel takes a slice of
    // it at each depth from the side, up to the wall.
    let slices = 100_000;
    let removed: f64 = (0..slices)
        .map(|i| (f64::from(i) + 0.5) * 1.5 / f64::from(slices))
        .map(|deep| (1.5 - deep) * (25.0 - (64.0 - deep * deep).sqrt()) * 1.5 / f64::from(slices))
        .sum();
    for (tool, text) in [("import_step", step), ("import_iges", iges)] {
        let mut part = Part::read("bitten", tool, &text);
        assert_eq!(part.doc.kernel().body_accuracy(part.body()).unwrap(), BodyAccuracy::Exact);
        let edge = part.edge(Vec3::new(20.0, -11.5, 20.0));
        part.ok("chamfer", json!({ "edges": [edge], "distance": 1.5 }));
        part.weighs(tool, whole - removed);
        let top = part.face(Vec3::Z);
        part.ok("hole", json!({ "face": top, "points": [[-10, -10, 20]], "diameter": 4 }));
        part.weighs(tool, whole - removed - 80.0 * PI);
        assert_eq!(part.reopened().names(), part.names(), "{tool}");
    }
}

/// A round larger than a low wall is made where the wall goes on smoothly behind its far side: the
/// ball rolls on over the joint, onto the older round above it.
#[test]
fn a_round_rolls_on_over_a_smooth_joint() {
    let mut part = Part::opened("rolled", BLOCK);
    let edge = part.edge(Vec3::new(0.0, 8.0, 6.0));
    part.ok("fillet", json!({ "edges": [edge], "radius": 4.5 }));
    let before = part.volume();
    // 1.5 mm of the wall are left. A 2 mm ball on the base touches the older round, whose axis is
    // 4.5 mm in from the wall and 1.5 mm up, from the inside: their axes are 2.5 mm apart.
    let edge = part.edge(Vec3::new(0.0, 8.0, 0.0));
    part.ok("fillet", json!({ "edges": [edge], "radius": 2 }));
    let (y, z) = (3.5 + (2.5f64 * 2.5 - 0.5 * 0.5).sqrt(), 2.0);
    let way = (z - 1.5f64).atan2(y - 3.5);
    let touch = [y + 2.0 * way.cos(), z + 2.0 * way.sin()];
    // What lies between the corner, the wall, the older round and the ball, slice by slice.
    let slices = 200_000;
    let deep = |i: i32| y + (f64::from(i) + 0.5) * (8.0 - y) / f64::from(slices);
    let removed: f64 = (0..slices)
        .map(|i| {
            let at = deep(i);
            let half = (4.0 - (at - y).powi(2)).max(0.0).sqrt();
            // Past the place they touch, all goes up to the older round but what is in the ball.
            let above = 1.5 + (4.5 * 4.5 - (at - 3.5f64).powi(2)).max(0.0).sqrt();
            if at <= touch[0] { z - half } else { above - 2.0 * half }
        })
        .sum::<f64>()
        * (8.0 - y)
        / f64::from(slices);
    part.is("rolled", before - 20.0 * removed);
}

/// A bevel with two distances takes the first from the face the part says is first, on any part.
#[test]
fn a_bevel_with_two_distances_has_each_on_its_own_face() {
    for (from, part) in Part::from_everywhere() {
        let (kernel, body) = (part.doc.kernel(), part.body());
        let topology = kernel.topology(body).unwrap();
        let edge = topology.edges.iter().find(|edge| edge.midpoint.distance(Vec3::new(0.0, -8.0, 6.0)) < 0.01).unwrap();
        let up = |face: &&FaceInfo| face.normal.is_some_and(|n| n.distance(Vec3::Z) < 1e-6);
        let top = topology.faces.iter().find(up).unwrap();
        let first = kernel.chamfer_first_face(body, edge.id).unwrap() == top.id;
        let tag = soliddraft_kernel_api::OpTag::new("bevel");
        let made = kernel.chamfer_distances(&tag, body, &[edge.id], 1.0, Some(3.0)).unwrap().body;
        let left = kernel.topology(made).unwrap().faces.iter().find(up).unwrap().area;
        let taken = if first { 20.0 } else { 60.0 };
        assert!((top.area - left - taken).abs() < 0.02, "{from}: {} off {}", top.area - left, top.area);
    }
}

/// The 20 x 16 x 6 mm block with its bore from everywhere: made here, read from either kind of file
/// and known within a tolerance.
fn bored_from_everywhere() -> Vec<(&'static str, Part)> {
    let mut parts = Part::from_everywhere();
    for (from, part) in &mut parts {
        if *from != "bored" {
            part.drill([0.0, 0.0], 6.0).unwrap();
        }
    }
    parts
}

impl Part {
    /// Cuts shapes into the top, through or to a depth.
    fn cut(&mut self, shapes: Value, depth: Option<f64>) -> Result<Value, String> {
        self.ok("sketch", json!({ "plane": "top", "offset": 6, "shapes": shapes }));
        let sketch = self.doc.features.last().unwrap().name.clone();
        let (through, depth) = (depth.is_none(), depth.unwrap_or(1.0));
        self.call("cut", json!({ "sketch": sketch, "through_all": through, "depth": depth, "flip": false }))
    }
}

/// Two pieces that touch along a line stay two pieces, wherever the part came from. That contact
/// says nothing of any other: a hole that touches the bore is refused as on a part without it.
#[test]
fn a_contact_that_was_there_hides_no_new_one() {
    for (from, mut part) in bored_from_everywhere() {
        // What is left of the corner touches the rest along the line x = 7, y = 5.
        for at in [[8.5, 3.5, 6.0], [5.5, 6.5, 6.0]] {
            let square = json!([{ "shape": "rectangle", "center": at, "width": 3, "height": 3 }]);
            part.cut(square, None).unwrap_or_else(|why| panic!("{from}: {why}"));
        }
        let (before, depth) = (part.volume(), part.doc.undo_depth());
        assert!((before - (WHOLE - 108.0)).abs() < 2e-3, "{from}: {before}");
        assert_eq!(part.doc.kernel().pieces(part.body()).unwrap(), 2, "{from}");
        for at in [[4.0, 0.0, 6.0], [0.0, 4.0, 6.0], [0.0, -4.0, 6.0]] {
            for deep in [None, Some(3.0)] {
                let answer = part.cut(json!([{ "shape": "circle", "center": at, "diameter": 2 }]), deep);
                let why = answer.err().unwrap_or_else(|| panic!("{from}: {at:?} {deep:?} was made"));
                assert!(soliddraft_app::geometry_message::for_user(&why).contains("touch itself"), "{from}: {why}");
                part.undo_to(depth);
                assert_eq!(part.volume(), before, "{from}: {at:?} {deep:?} left the part changed");
            }
        }
        part.cut(json!([{ "shape": "circle", "center": [-4.02, 0, 6], "diameter": 2 }]), None).unwrap();
        assert!((part.volume() - (before - 6.0 * PI)).abs() < 2e-3, "{from}: {}", part.volume());
        // The contact stays with the pieces through a copy of the part.
        let side = part.face(-Vec3::Y);
        part.ok("mirror", json!({ "plane": side, "keep_original": true }));
        assert!((part.volume() - 2.0 * (before - 6.0 * PI)).abs() < 4e-3, "{from}: {}", part.volume());
    }
}

/// A round or a bevel that runs past the end of a face is made wherever some of the face beside
/// its edge is left, from every source, and is never wrong: it goes along its own edge and no
/// further. One larger than the face is refused.
#[test]
fn a_size_that_runs_past_part_of_a_face_is_refused_wherever_the_part_came_from() {
    for (from, mut part) in bored_from_everywhere() {
        // A notch 2 mm deep parts the edge at y = 8 in two.
        let notch = json!([{ "shape": "rectangle", "center": [0, 7, 6], "width": 2, "height": 4 }]);
        part.cut(notch, Some(2.0)).unwrap_or_else(|why| panic!("{from}: {why}"));
        let (before, depth) = (part.volume(), part.doc.undo_depth());
        assert!((before - (WHOLE - 12.0)).abs() < 2e-3, "{from}: {before}");
        let halves = [-5.5, 5.5].map(|x| part.edge(Vec3::new(x, 8.0, 6.0)));
        for edges in [&halves[..1], &halves[..]] {
            for (tool, key, says) in [("fillet", "radius", "radius"), ("chamfer", "distance", "chamfer")] {
                let share = if tool == "fillet" { 1.0 - PI / 4.0 } else { 0.5 };
                let taken = |size: f64| edges.len() as f64 * 9.0 * size * size * share;
                for size in [2.5, 5.0, 7.0] {
                    let answer = part.call(tool, json!({ "edges": edges, key: size }));
                    if size < 6.0 {
                        answer.unwrap_or_else(|why| panic!("{from}: {tool} {size}: {why}"));
                        let expected = before - taken(size);
                        let volume = part.volume();
                        assert!((volume - expected).abs() < 2e-3, "{tool} {size} leaves {volume} for {expected}");
                        part.undo_to(depth);
                        continue;
                    }
                    let why = answer.err().unwrap_or_else(|| panic!("{from}: {tool} {size} on {edges:?} was made"));
                    let why = soliddraft_app::geometry_message::for_user(&why).to_lowercase();
                    assert!(why.contains(says) && !why.contains("kernel"), "{from}: {tool} {size}: {why}");
                    assert_eq!((part.doc.undo_depth(), part.volume()), (depth, before), "{from}: {tool} {size}");
                }
                part.ok(tool, json!({ "edges": edges, key: 1.5 }));
                let expected = before - taken(1.5);
                assert!((part.volume() - expected).abs() < 2e-3, "{from}: {tool} {} for {expected}", part.volume());
                part.undo_to(depth);
            }
        }
    }
}

/// A round or a bevel whose edge ends at a standing wall ends there, and lays bare a little more of
/// that wall. A part known within a tolerance may refuse it where the wall stands flush with the
/// side, but never makes it wrong.
#[test]
fn a_strip_ends_at_a_wall_that_stands_on_its_edge() {
    for (from, mut part) in bored_from_everywhere() {
        let block = json!({ "shape": "rectangle", "center": [7, 0, 6], "width": 6, "height": 16 });
        part.ok("sketch", json!({ "plane": "top", "offset": 6, "shapes": [block] }));
        let sketch = part.doc.features.last().unwrap().name.clone();
        part.ok("extrude", json!({ "sketch": sketch, "depth": 5, "flip": false }));
        let (before, depth) = (part.volume(), part.doc.undo_depth());
        assert!((before - (WHOLE + 480.0)).abs() < 2e-3, "{from}: {before}");
        let edge = part.edge(Vec3::new(-3.0, 8.0, 6.0));
        for (tool, key, share) in [("fillet", "radius", 1.0 - PI / 4.0), ("chamfer", "distance", 0.5)] {
            let answer = part.call(tool, json!({ "edges": [edge], key: 1 }));
            let expected = match &answer {
                Ok(_) => before - 14.0 * share,
                Err(_) => before,
            };
            assert!(answer.is_ok() || from == "bored", "{from}: {tool}: {answer:?}");
            assert!((part.volume() - expected).abs() < 2e-3, "{from}: {tool} {} for {expected}", part.volume());
            part.undo_to(depth);
        }
    }
}

/// A strip may cross a hole in a face beside its edge, which is no far side of that face.
#[test]
fn a_round_crosses_a_hole_beside_its_edge() {
    for (at, wide) in [([5.0, -6.5], 2.0), ([5.0, -7.2], 1.0)] {
        let mut part = Part::opened("crossed", BLOCK);
        part.drill(at, wide).unwrap();
        let before = part.volume();
        let edge = part.edge(Vec3::new(0.0, -8.0, 6.0));
        part.ok("fillet", json!({ "edges": [edge], "radius": 1 }));
        // What the hole had taken of the strip already, slice by slice along y.
        let slices = 200_000;
        let twice: f64 = (0..slices)
            .map(|i| {
                let y = -8.0 + (f64::from(i) + 0.5) / f64::from(slices);
                let across = 2.0 * (wide * wide / 4.0 - (y - at[1]).powi(2)).max(0.0).sqrt();
                across * (1.0 - (1.0 - (y + 7.0).powi(2)).sqrt())
            })
            .sum::<f64>()
            / f64::from(slices);
        part.is("crossed", before - 20.0 * (1.0 - PI / 4.0) + twice);
    }
}

/// The file with its one part placed by an assembly, once for each of `places`: where it goes, its
/// axis and its first direction.
fn placed(text: &str, places: &[[[f64; 3]; 3]]) -> String {
    let number = |kind: &str| -> u64 {
        let line = text.lines().find(|line| line.contains(kind)).unwrap_or_else(|| panic!("no {kind}"));
        line[1..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    };
    let shape = number("=ADVANCED_BREP_SHAPE_REPRESENTATION(");
    let (part, context) = (number("=PRODUCT_DEFINITION("), number("GEOMETRIC_REPRESENTATION_CONTEXT("));
    let (of, stage) = (number("=PRODUCT_CONTEXT("), number("=PRODUCT_DEFINITION_CONTEXT("));
    let frame = |n: u64, [at, axis, first]: [[f64; 3]; 3]| {
        let list = |v: [f64; 3]| format!("({:?},{:?},{:?})", v[0], v[1], v[2]);
        format!(
            "#{n}=AXIS2_PLACEMENT_3D('',#{},#{},#{});\n#{}=CARTESIAN_POINT('',{});\n#{}=DIRECTION('',{});\n#{}=DIRECTION('',{});\n",
            n + 1,
            n + 2,
            n + 3,
            n + 1,
            list(at),
            n + 2,
            list(axis),
            n + 3,
            list(first)
        )
    };
    let (mut more, mut items) = (frame(90000, HERE), "#90000".to_owned());
    for (place, n) in places.iter().zip((91000..).step_by(100)) {
        more += &frame(n, *place);
        items += &format!(",#{n}");
        more += &format!(
            "#{}=NEXT_ASSEMBLY_USAGE_OCCURRENCE('{n}','','',#90012,#{part},$);\n\
             #{}=PRODUCT_DEFINITION_SHAPE('','',#{});\n\
             #{}=ITEM_DEFINED_TRANSFORMATION('','',#90000,#{n});\n\
             #{}=(REPRESENTATION_RELATIONSHIP('','',#{shape},#90014) \
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{}) SHAPE_REPRESENTATION_RELATIONSHIP());\n\
             #{}=CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{},#{});\n",
            n + 10,
            n + 11,
            n + 10,
            n + 12,
            n + 13,
            n + 12,
            n + 14,
            n + 13,
            n + 11
        );
    }
    more += &format!(
        "#90010=PRODUCT('all','all','',(#{of}));\n\
         #90011=PRODUCT_DEFINITION_FORMATION('','',#90010);\n\
         #90012=PRODUCT_DEFINITION('design','',#90011,#{stage});\n\
         #90013=PRODUCT_DEFINITION_SHAPE('','',#90012);\n\
         #90014=SHAPE_REPRESENTATION('all',({items}),#{context});\n\
         #90015=SHAPE_DEFINITION_REPRESENTATION(#90013,#90014);\n"
    );
    let end = text.rfind("ENDSEC;").unwrap();
    format!("{}{more}{}", &text[..end], &text[end..])
}

/// Where a file writes its part, and two other places for it.
const HERE: [[f64; 3]; 3] = [[0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
const MOVED: [[f64; 3]; 3] = [[100.0, 30.0, 7.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
const TURNED: [[f64; 3]; 3] = [[-60.0, 5.0, 40.0], [0.0, 1.0, 0.0], [0.6, 0.0, 0.8]];

/// A file that places its part elsewhere, turned or twice comes in with each body where the file
/// puts it. Each is drilled, and the part opens again as it was saved.
#[test]
fn a_part_its_file_places_is_drilled_saved_and_opened_as_it_was() {
    let made = Part::made();
    let exact = made.doc.kernel().export_step(made.body(), &StepOptions::default()).unwrap().text;
    for (from, text, whole) in [("exact", exact.as_str(), 1920.0), ("within a tolerance", BLOCK, WHOLE)] {
        for places in [&[MOVED][..], &[TURNED], &[HERE, MOVED], &[TURNED, MOVED]] {
            let what = format!("{from}, {places:?}");
            let mut part = Part::read("placed", "import_step", &placed(text, places));
            part.sound(&what);
            let bodies = part.doc.model().live_bodies();
            assert_eq!(bodies.len(), places.len(), "{what}");
            for ((key, _), [at, axis, first]) in bodies.into_iter().zip(places) {
                let (at, axis, first) = (Vec3::from(*at), Vec3::from(*axis), Vec3::from(*first));
                part.doc.select_body(key);
                // The middle of the block is 3 mm up its axis.
                let bounds = part.doc.kernel().topology(part.body()).unwrap().bbox;
                let middle = (bounds.min + bounds.max) * 0.5;
                assert!(middle.distance(at + axis * 3.0) < 0.01, "{what}: {middle:?}");
                let (top, point) = (part.face(axis), at + axis * 6.0 + first * 7.0);
                let hole = json!({ "face": top, "points": [[point.x, point.y, point.z]], "diameter": 2 });
                part.ok("hole", hole);
                assert!((part.volume() - (whole - 6.0 * PI)).abs() < 3e-3, "{what}: {}", part.volume());
            }
            let shown = |part: &Part| -> Vec<(u32, [i64; 6], i64, usize)> {
                let bodies = part.doc.model().live_bodies().into_iter();
                bodies
                    .map(|(key, body)| {
                        let kernel = part.doc.kernel();
                        let topology = kernel.topology(body).unwrap();
                        let (min, max) = (topology.bbox.min, topology.bbox.max);
                        let volume = kernel.mass_properties(body).unwrap().volume.without_mark();
                        let place = [min.x, min.y, min.z, max.x, max.y, max.z].map(|v| (v * 1e4).round() as i64);
                        (key, place, (volume * 1e3).round() as i64, topology.faces.len())
                    })
                    .collect()
            };
            let reopened = part.reopened();
            assert_eq!(shown(&reopened), shown(&part), "{what}");
            assert!(reopened.doc.model().import_notes().is_empty(), "{what}: nothing to say of it");
        }
    }
}

/// A plane or a sheet cuts an opened part in two, and the part keeps the side asked for. A plane
/// through the middle of the bored block leaves half of it, however it leans.
#[test]
fn an_opened_part_is_split() {
    let mut part = Part::opened("split", BLOCK);
    let depth = part.doc.undo_depth();
    // Beyond the bore the block is 6 x 16 x 6 mm.
    let end = 576.0;
    for (above, expected) in [(true, end), (false, WHOLE - end)] {
        part.ok("split", json!({ "point": [4, 0, 0], "normal": [1, 0, 0], "keep_above": above }));
        part.is("split", expected);
        assert_eq!(part.reopened().names(), part.names());
        part.undo_to(depth);
    }
    part.ok("split", json!({ "point": [0, 0, 3], "normal": [1, 2, 4], "keep_above": true }));
    part.is("leaning", WHOLE / 2.0);
    let mut reopened = part.reopened();
    reopened.is("reopened", WHOLE / 2.0);
    assert_eq!(reopened.names(), part.names());
    // The half goes on: a hole beside the bore.
    reopened.drill([6.5, 5.0], 1.0).unwrap();
    part.undo_to(depth);
    let path = json!({ "start": [4, -20, 0], "segments": [{ "kind": "line", "to": [4, 20, 0] }] });
    let mut halves = [true, false].map(|above| {
        part.ok("split", json!({ "path": path, "direction": [0, 0, 1], "keep_above": above }));
        part.tolerant();
        let volume = part.volume();
        part.undo_to(depth);
        volume
    });
    halves.sort_by(f64::total_cmp);
    for (half, expected) in halves.iter().zip([end, WHOLE - end]) {
        assert!((half - expected).abs() < 2e-3, "sheet: {half} is not {expected}");
    }
    let why = part.call("split", json!({ "point": [40, 0, 0], "normal": [1, 0, 0], "keep_above": true }));
    let why = soliddraft_app::geometry_message::for_user(&why.expect_err("nothing is there"));
    assert!(!why.contains("tolerant.") && !why.contains("kernel"), "{why}");
    assert_eq!(part.doc.undo_depth(), depth);
    part.is("refused", WHOLE);
}

/// A boss comes down to a face of an opened part and a cut goes up to one, flat or round.
#[test]
fn an_opened_part_is_extruded_up_to_a_face() {
    let mut part = Part::opened("upto", BLOCK);
    let (top, bottom, side) = (part.face(Vec3::Z), part.face(-Vec3::Z), part.face(Vec3::X));
    let depth = part.doc.undo_depth();
    let circle = |at: [f64; 3]| json!([{ "shape": "circle", "center": at, "diameter": 2 }]);

    part.ok("sketch", json!({ "plane": "top", "offset": 10, "shapes": circle([6.0, 0.0, 10.0]) }));
    let sketch = part.doc.features.last().unwrap().name.clone();
    part.ok("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_face": top }));
    part.is("boss", WHOLE + 4.0 * PI);
    assert_eq!(part.reopened().names(), part.names());
    part.undo_to(depth);

    part.ok("sketch", json!({ "plane": top, "shapes": circle([6.0, 0.0, 6.0]) }));
    let sketch = part.doc.features.last().unwrap().name.clone();
    part.ok("cut", json!({ "sketch": sketch, "through_all": false, "depth": 1, "flip": false, "up_to_face": bottom }));
    part.is("through", WHOLE - 6.0 * PI);
    part.undo_to(depth);

    // From the side to the bore: each line of the round profile ends where it meets the bore.
    let bore = part.faces().iter().find(|face| face.normal.is_none()).expect("the bore").id;
    let bore = part.doc.any_face_ref(bore).unwrap().label;
    part.ok("sketch", json!({ "plane": side, "shapes": circle([10.0, 0.0, 3.0]) }));
    let sketch = part.doc.features.last().unwrap().name.clone();
    part.ok("cut", json!({ "sketch": sketch, "through_all": false, "depth": 1, "flip": false, "up_to_face": bore }));
    // 10 mm of each line less where the bore is, slice by slice across the profile.
    let slices = 200_000;
    let removed: f64 = (0..slices)
        .map(|i| {
            let y = -1.0 + 2.0 * (f64::from(i) + 0.5) / f64::from(slices);
            2.0 * (1.0 - y * y).sqrt() * (10.0 - (9.0 - y * y).sqrt()) * 2.0 / f64::from(slices)
        })
        .sum();
    part.is("to the bore", WHOLE - removed);
    let reopened = part.reopened();
    reopened.is("reopened", WHOLE - removed);
    assert_eq!(reopened.names(), part.names());
    part.undo_to(depth);

    // A profile that goes past the face has no end there.
    part.ok("sketch", json!({ "plane": "top", "offset": 10, "shapes": circle([10.0, 0.0, 10.0]) }));
    let sketch = part.doc.features.last().unwrap().name.clone();
    let before = part.doc.undo_depth();
    let why = part.call("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_face": top }));
    let why = soliddraft_app::geometry_message::for_user(&why.expect_err("half of it misses"));
    assert!(!why.contains("features.") && !why.contains("tolerant") && !why.contains("kernel"), "{why}");
    assert_eq!(part.doc.undo_depth(), before);
}

/// A flat face of an opened part thickens alone, and an extrusion or cut goes up to the next
/// face it meets.
#[test]
fn an_opened_part_is_thickened_flat_and_extruded_up_to_next() {
    let mut part = Part::opened("thicken", BLOCK);
    let side = part.face(Vec3::X);
    part.ok("thicken", json!({ "faces": [side], "thickness": 1, "side": "front" }));
    part.is("thickened", 16.0 * 6.0);
    assert_eq!(part.reopened().names(), part.names());

    let mut part = Part::opened("next", BLOCK);
    let top = part.face(Vec3::Z);
    let circle = json!([{ "shape": "circle", "center": [6.0, 0.0, 10.0], "diameter": 2 }]);
    part.ok("sketch", json!({ "plane": "top", "offset": 10, "shapes": circle }));
    let sketch = part.doc.features.last().unwrap().name.clone();
    part.ok("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_next": true }));
    part.is("up to next boss", WHOLE + 4.0 * PI);
    assert_eq!(part.reopened().names(), part.names());

    part.ok(
        "sketch",
        json!({ "plane": top, "shapes": [{ "shape": "circle", "center": [6.0, 0.0, 6.0], "diameter": 2 }] }),
    );
    let sketch = part.doc.features.last().unwrap().name.clone();
    part.ok("cut", json!({ "sketch": sketch, "through_all": false, "depth": 1, "flip": false, "up_to_next": true }));
    part.is("up to next cut", WHOLE + 4.0 * PI - 6.0 * PI);
    let reopened = part.reopened();
    assert_eq!(reopened.names(), part.names());
}

/// A flat face of an opened part with four straight edges fills again and keeps the body.
#[test]
fn an_opened_part_fills_a_flat_face_again() {
    let mut part = Part::opened("fill", BLOCK);
    let side = part.face(Vec3::X);
    part.ok("fill", json!({ "face": side }));
    part.is("filled", WHOLE);
    assert_eq!(part.reopened().names(), part.names());
}

/// One modelling command offered on a part: its setup, then the command itself.
struct Offered {
    name: &'static str,
    prep: fn(&mut Part),
    offer: fn(&mut Part) -> Result<Value, String>,
}

fn last_sketch(part: &Part) -> String {
    part.doc.features.iter().rev().find(|f| f.is_sketch()).expect("a sketch").name.clone()
}

fn no_prep(_: &mut Part) {}

fn top_small_sketch(part: &mut Part) {
    let top = part.face(Vec3::Z);
    part.ok("sketch", json!({ "plane": top, "shapes": [{ "shape": "circle", "center": [5, 0, 6], "diameter": 3 }] }));
}

fn top_cut_sketch(part: &mut Part) {
    let top = part.face(Vec3::Z);
    part.ok(
        "sketch",
        json!({ "plane": top, "shapes": [{ "shape": "rectangle", "center": [-6.5, 0, 6], "width": 4, "height": 3 }] }),
    );
}

fn above_sketch(part: &mut Part) {
    part.ok(
        "sketch",
        json!({ "plane": "top", "offset": 10, "shapes": [{ "shape": "circle", "center": [5, 0, 10], "diameter": 3 }] }),
    );
}

fn revolve_sketch(part: &mut Part) {
    part.ok(
        "sketch",
        json!({ "plane": "top", "shapes": [{ "shape": "rectangle", "center": [9, 6, 0], "width": 6, "height": 12 }] }),
    );
}

fn sweep_sketch(part: &mut Part) {
    part.ok(
        "sketch",
        json!({ "plane": "top", "shapes": [{ "shape": "rectangle", "center": [5, 0, 0], "width": 4, "height": 2 }] }),
    );
}

fn loft_sketches(part: &mut Part) {
    for z in [10, 12, 14] {
        part.ok(
            "sketch",
            json!({ "plane": "top", "offset": z, "shapes": [
                { "shape": "rectangle", "center": [5, 0, z], "width": 3, "height": 3 }
            ] }),
        );
    }
}

fn wrap_sketch(part: &mut Part) {
    let top = part.face(Vec3::Z);
    part.ok(
        "sketch",
        json!({ "plane": top, "shapes": [{ "shape": "rectangle", "center": [-6, 0, 6], "width": 3, "height": 2 }] }),
    );
}

fn second_body(part: &mut Part) {
    part.doc.new_body();
    part.ok(
        "sketch",
        json!({ "plane": "top", "offset": 3, "shapes": [
                { "shape": "rectangle", "center": [6, 0, 3], "width": 4, "height": 4 }
            ] }),
    );
    let sketch = last_sketch(part);
    part.ok("extrude", json!({ "sketch": sketch, "depth": 4, "flip": false }));
    part.doc.select_body(0);
    part.doc.selection = None;
}

/// Every modelling command is offered on an opened part and on a part whose round was
/// fitted within a tolerance. Each answer is recorded; a refusal names a geometric reason
/// and never a kind of body, and leaves the part unchanged.
#[test]
fn every_modelling_command_is_offered_on_an_opened_part_and_on_a_fitted_round() {
    let offers = vec![
        Offered {
            name: "sketch on a face",
            prep: no_prep,
            offer: |part| {
                let top = part.face(Vec3::Z);
                part.call(
                    "sketch",
                    json!({ "plane": top, "shapes": [{ "shape": "rectangle", "center": [5, 0, 6], "width": 4, "height": 4 }] }),
                )
            },
        },
        Offered {
            name: "extrude boss",
            prep: top_small_sketch,
            offer: |part| {
                let sketch = last_sketch(part);
                part.call("extrude", json!({ "sketch": sketch, "depth": 3, "flip": false }))
            },
        },
        Offered {
            name: "extrude cut",
            prep: top_cut_sketch,
            offer: |part| {
                let sketch = last_sketch(part);
                part.call("cut", json!({ "sketch": sketch, "through_all": false, "depth": 2, "flip": false }))
            },
        },
        Offered {
            name: "extrude up to a face",
            prep: above_sketch,
            offer: |part| {
                let top = part.face(Vec3::Z);
                let sketch = last_sketch(part);
                part.call("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_face": top }))
            },
        },
        Offered {
            name: "extrude up to next",
            prep: above_sketch,
            offer: |part| {
                let sketch = last_sketch(part);
                part.call("extrude", json!({ "sketch": sketch, "depth": 1, "flip": true, "up_to_next": true }))
            },
        },
        Offered {
            name: "revolve",
            prep: revolve_sketch,
            offer: |part| {
                let sketch = last_sketch(part);
                part.call(
                    "revolve",
                    json!({ "sketch": sketch, "axis_origin": [0, 0, 0], "axis_direction": [0, 1, 0], "angle_deg": 180 }),
                )
            },
        },
        Offered {
            name: "sweep",
            prep: sweep_sketch,
            offer: |part| {
                let sketch = last_sketch(part);
                part.call("sweep", json!({ "sketch": sketch, "start": [0, 0, 0], "end": [0, 0, 10] }))
            },
        },
        Offered {
            name: "loft from sketches",
            prep: loft_sketches,
            offer: |part| {
                let mut profiles: Vec<String> =
                    part.doc.features.iter().filter(|f| f.is_sketch()).map(|f| f.name.clone()).collect();
                profiles = profiles.split_off(profiles.len().saturating_sub(3));
                part.call("loft", json!({ "profiles": profiles, "shape": "ruled" }))
            },
        },
        Offered {
            name: "loft from a face",
            prep: above_sketch,
            offer: |part| {
                let top = part.face(Vec3::Z);
                let sketch = last_sketch(part);
                part.call("loft", json!({ "profiles": [top, sketch], "shape": "ruled" }))
            },
        },
        Offered {
            name: "form",
            prep: no_prep,
            offer: |part| part.call("form", json!({ "box": { "size": [10, 10, 10] } })),
        },
        Offered {
            name: "bend",
            prep: no_prep,
            offer: |part| {
                part.call("bend", json!({ "point": [0, 20, 0], "axis": [0, 0, 1], "toward": [0, -1, 0], "radius": 20 }))
            },
        },
        Offered {
            name: "twist",
            prep: no_prep,
            offer: |part| {
                part.call("twist", json!({ "point": [0, 0, 0], "axis": [0, 0, 1], "angle": 15, "length": 100 }))
            },
        },
        Offered {
            name: "hole",
            prep: no_prep,
            offer: |part| {
                let top = part.face(Vec3::Z);
                part.call("hole", json!({ "face": top, "points": [[5, 0, 6]], "diameter": 2, "depth": 3 }))
            },
        },
        Offered {
            name: "slot",
            prep: no_prep,
            offer: |part| {
                let top = part.face(Vec3::Z);
                part.call("slot", json!({ "plane": top, "start": [-5, 5], "end": [5, 5], "width": 2, "depth": 2 }))
            },
        },
        Offered {
            name: "fillet",
            prep: no_prep,
            offer: |part| {
                let edge = part.edge(Vec3::new(0.0, 8.0, 0.0));
                part.call("fillet", json!({ "edges": [edge], "radius": 1 }))
            },
        },
        Offered {
            name: "chamfer",
            prep: no_prep,
            offer: |part| {
                let edge = part.edge(Vec3::new(0.0, 8.0, 0.0));
                part.call("chamfer", json!({ "edges": [edge], "distance": 1 }))
            },
        },
        Offered {
            name: "linear pattern",
            prep: no_prep,
            offer: |part| part.call("linear_pattern", json!({ "direction": [0, 1, 0], "spacing": 30, "count": 2 })),
        },
        Offered {
            name: "circular pattern",
            prep: no_prep,
            offer: |part| {
                part.call(
                    "circular_pattern",
                    json!({ "axis_origin": [0, 0, 0], "axis_direction": [0, 0, 1], "count": 2, "angle": 90 }),
                )
            },
        },
        Offered {
            name: "mirror",
            prep: no_prep,
            offer: |part| {
                let right = part.face(Vec3::X);
                part.call("mirror", json!({ "plane": right, "keep_original": true }))
            },
        },
        Offered {
            name: "shell open faces",
            prep: no_prep,
            offer: |part| {
                let top = part.face(Vec3::Z);
                part.call("shell", json!({ "open_faces": [top], "thickness": 1 }))
            },
        },
        Offered {
            name: "shell all faces closed",
            prep: no_prep,
            offer: |part| part.call("shell", json!({ "open_faces": [], "thickness": 1 })),
        },
        Offered { name: "offset", prep: no_prep, offer: |part| part.call("offset", json!({ "distance": 1 })) },
        Offered {
            name: "thicken",
            prep: no_prep,
            offer: |part| {
                let top = part.face(Vec3::Z);
                part.call("thicken", json!({ "faces": [top], "thickness": 1, "side": "front" }))
            },
        },
        Offered {
            name: "draft",
            prep: no_prep,
            offer: |part| {
                let (right, top) = (part.face(Vec3::X), part.face(Vec3::Z));
                part.call("draft", json!({ "faces": [right], "neutral": top, "angle": 3, "reverse": false }))
            },
        },
        Offered {
            name: "wrap",
            prep: wrap_sketch,
            offer: |part| {
                let top = part.face(Vec3::Z);
                let sketch = last_sketch(part);
                part.call("wrap", json!({ "sketch": sketch, "face": top, "mode": "emboss", "height": 1 }))
            },
        },
        Offered {
            name: "fill face",
            prep: no_prep,
            offer: |part| {
                let side = part.face(-Vec3::X);
                part.call("fill", json!({ "face": side }))
            },
        },
        Offered {
            name: "fill path",
            prep: no_prep,
            offer: |part| {
                let path = json!({ "start": [0, 0, 10], "segments": [
                    { "kind": "line", "to": [4, 0, 10] },
                    { "kind": "line", "to": [4, 4, 10] },
                    { "kind": "line", "to": [0, 4, 10] },
                    { "kind": "line", "to": [0, 0, 10] }
                ] });
                part.call("fill", json!({ "path": path }))
            },
        },
        Offered {
            name: "split plane",
            prep: no_prep,
            offer: |part| part.call("split", json!({ "point": [0, 0, 3], "normal": [0, 0, 1], "keep_above": true })),
        },
        Offered {
            name: "imprint body",
            prep: second_body,
            offer: |part| {
                let tool =
                    part.doc.model().live_bodies().into_iter().find(|(key, _)| *key != 0).map(|(key, _)| key).unwrap();
                part.call("imprint", json!({ "tool_body": tool }))
            },
        },
        Offered {
            name: "imprint path",
            prep: no_prep,
            offer: |part| part.call("imprint", json!({ "path": { "start": [-5, -8, 6], "end": [-5, 8, 6] } })),
        },
        Offered {
            name: "combine join",
            prep: second_body,
            offer: |part| {
                let body = part.doc.features.iter().find(|f| f.body_key == 0).unwrap().name.clone();
                let with = part.doc.features.iter().rev().find(|f| f.body_key != 0).unwrap().name.clone();
                part.call("combine", json!({ "body": body, "with": with, "operation": "join" }))
            },
        },
        Offered {
            name: "direct face offset",
            prep: no_prep,
            offer: |part| {
                let side = part.faces().into_iter().find(|f| f.normal == Some(Vec3::X)).expect("a side face");
                let face = part.doc.any_face_ref(side.id);
                let edit = DirectFaceOperation::Offset { distance: 1.0 };
                let command = Command::AddFeature(FeatureKind::DirectFace(DirectFaceFeature { face, edit }));
                part.doc
                    .apply_form(command)
                    .map(|_| Value::Null)
                    .map_err(|error| soliddraft_app::geometry_message::for_user(&error))
            },
        },
        Offered {
            name: "lattice",
            prep: no_prep,
            offer: |part| {
                part.call(
                    "lattice",
                    json!({ "cell": "cubic", "cell_size": 5, "radius": 1, "accuracy": 0.5, "min_detail": 0.5 }),
                )
            },
        },
        Offered {
            name: "gyroid",
            prep: no_prep,
            offer: |part| {
                part.call(
                    "gyroid",
                    json!({ "kind": "network", "period": 10, "level": 0, "accuracy": 0.5, "min_detail": 0.5 }),
                )
            },
        },
        Offered {
            name: "extend surface",
            prep: no_prep,
            offer: |part| part.call("extend_surface", json!({ "along_v": false, "target": 1.25 })),
        },
    ];
    let mut results = std::collections::BTreeMap::new();
    let mut refusals: std::collections::BTreeMap<(String, String), String> = std::collections::BTreeMap::new();
    for (label, mut part) in [("opened", Part::opened("offered-opened", BLOCK)), ("fitted round", Part::fitted())] {
        part.sound(label);
        let base_depth = part.doc.undo_depth();
        let base_volume = part.volume();
        println!("--- {label} ---");
        for offer in &offers {
            part.undo_to(base_depth);
            part.doc.select_body(0);
            part.doc.selection = None;
            (offer.prep)(&mut part);
            let depth = part.doc.undo_depth();
            let before = part.volume();
            match (offer.offer)(&mut part) {
                Ok(_) => {
                    part.sound(offer.name);
                    println!("{}: built", offer.name);
                    results.insert((label, offer.name), true);
                }
                Err(why) => {
                    let shown = soliddraft_app::geometry_message::for_user(&why);
                    println!("{}: refused: {shown}", offer.name);
                    let lower = shown.to_lowercase();
                    for kind in ["tolerant", "exact body", "approximate", "opened", "numerical", "kind of body"] {
                        assert!(!lower.contains(kind), "{label}, {}: kind wording in refusal: {shown}", offer.name);
                    }
                    assert!(!shown.trim().is_empty(), "{label}, {}: empty refusal", offer.name);
                    refusals.insert((label.to_string(), offer.name.to_string()), shown.clone());
                    assert_eq!(part.doc.undo_depth(), depth, "{label}, {}: refusal changed the part", offer.name);
                    let after = part.volume();
                    assert!(
                        (after - before).abs() <= 1e-6 * before.abs().max(1.0),
                        "{label}, {}: refusal changed the body",
                        offer.name
                    );
                    results.insert((label, offer.name), false);
                }
            }
        }
        part.undo_to(base_depth);
        part.doc.select_body(0);
        part.doc.selection = None;
        assert!((part.volume() - base_volume).abs() <= 1e-6 * base_volume.abs().max(1.0), "{label}: not reset");
        let export = part
            .doc
            .kernel()
            .export_step(part.body(), &StepOptions { product_name: format!("{label} part"), tolerance: 1e-7 })
            .unwrap();
        let product = format!("PRODUCT('{label} part','{label} part'");
        assert!(export.text.contains(&product), "{label}: STEP lost its product name");
        assert!(!export.text.contains("tolerant body-local geometry"), "{label}: STEP wrote a body-kind phrase");
    }
    fn refusal<'a>(
        refusals: &'a std::collections::BTreeMap<(String, String), String>,
        label: &str,
        name: &str,
    ) -> &'a str {
        refusals
            .get(&(label.to_string(), name.to_string()))
            .map(String::as_str)
            .unwrap_or_else(|| panic!("{label}: {name}"))
    }
    let said = refusal(&refusals, "opened", "loft from a face");
    assert!(said.contains("matching closed regions"), "opened, loft from a face: wrong cause: {said}");
    assert!(!said.contains("known only within a tolerance"), "opened, loft from a face: {said}");
    let said = refusal(&refusals, "fitted round", "loft from a face");
    assert!(!said.contains("known only within a tolerance"), "fitted round, loft from a face: {said}");
    let said = refusal(&refusals, "fitted round", "draft");
    assert!(said.contains("draft before rounding"), "fitted round, draft: true next step lost: {said}");
    assert!(
        !said.contains("pick a flat face") && !said.contains("smaller angle"),
        "fitted round, draft: false cause: {said}"
    );
    for name in ["lattice", "gyroid"] {
        let said = refusal(&refusals, "opened", name);
        assert!(
            said.contains("lattice or gyroid") && said.contains("does not meet its curve exactly"),
            "opened, {name}: wrong cause: {said}"
        );
    }
    let extend = refusal(&refusals, "opened", "extend surface");
    assert!(extend.contains("solid body has no surface to extend"), "opened, extend surface: wrong cause: {extend}");
    // What already worked on an opened part before this job still does.
    for name in [
        "sketch on a face",
        "extrude boss",
        "extrude cut",
        "extrude up to a face",
        "hole",
        "fillet",
        "chamfer",
        "mirror",
        "shell open faces",
        "offset",
        "split plane",
        "combine join",
        "direct face offset",
    ] {
        assert_eq!(results.get(&("opened", name)), Some(&true), "opened: {name}");
    }
    for label in ["opened", "fitted round"] {
        for name in
            ["bend", "twist", "extrude up to next", "thicken", "fill face", "wrap", "imprint body", "imprint path"]
        {
            assert_eq!(results.get(&(label, name)), Some(&true), "{label}: {name}");
        }
    }
}

/// One new tool on one opened part, on its largest flat face or its longest straight edges.
/// `None` where the part offers nothing to use it on.
fn new_tool(part: &mut Part, tool: &str) -> Option<Result<(), String>> {
    use soliddraft_kernel_api::{CurveKind, FilletStyle};
    let topology = part.doc.kernel().topology(part.body()).unwrap();
    let size = topology.bbox.diagonal();
    if let Some(style) = match tool {
        "smooth round" => Some(FilletStyle::CurvatureContinuous),
        "variable round" => Some(FilletStyle::Variable { end_radius: size * 0.012, reverse: false }),
        "corner round" => Some(FilletStyle::CurvatureContinuousCorner),
        _ => None,
    } {
        let mut straight: Vec<_> = topology.edges.iter().filter(|edge| edge.curve == CurveKind::Line).collect();
        straight.sort_by(|a, b| b.length.total_cmp(&a.length));
        let ids: Vec<_> = if tool == "corner round" {
            let at = topology.vertices.iter().find_map(|vertex| {
                let three: Vec<_> = straight.iter().filter(|edge| edge.vertices.contains(&vertex.id)).collect();
                (three.len() == 3).then(|| three.iter().map(|edge| edge.id).collect::<Vec<_>>())
            });
            at?
        } else {
            vec![straight.first()?.id]
        };
        let edges = ids.iter().map(|&id| part.doc.edge_ref(id).expect("an edge ref")).collect();
        let params = soliddraft_app::document::FilletParams { edges, radius: size * 0.008, style };
        return Some(part.doc.apply_form(Command::AddFillet { params }).map(|_| ()));
    }
    let face = part
        .faces()
        .into_iter()
        .filter(|face| face.surface == SurfaceKind::Plane && face.normal.is_some())
        // A loft from a face takes its holes along, and the sketch here has none.
        .filter(|face| {
            tool != "loft from a face" || part.doc.kernel().face_loops(part.body(), face.id).unwrap().len() == 1
        })
        .max_by(|a, b| a.area.total_cmp(&b.area))?;
    let label = part.doc.any_face_ref(face.id).unwrap().label;
    let shown = part.call("feature", json!({ "name": "Import1" })).unwrap();
    let frame =
        shown["faces"].as_array().unwrap().iter().find(|f| f["name"] == label.as_str()).unwrap()["sketch_frame"]
            .clone();
    let axis = |name: &str| {
        let v: Vec<f64> = frame[name].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        Vec3::new(v[0], v[1], v[2])
    };
    let (origin, u, v) = (axis("origin"), axis("u"), axis("v"));
    let middle = [(face.centroid - origin).dot(u), (face.centroid - origin).dot(v)];
    let wide = face.area.sqrt() * 0.2;
    if tool == "imprint path" {
        // Well inside the face: a face's centroid may lie in a hole of it, the middle of one
        // of its triangles may not.
        let (centre, wide) = roomiest(part, face.id);
        let corner = |a: f64, b: f64| {
            let p = centre + u * (a * wide) + v * (b * wide * 0.5);
            json!([p.x, p.y, p.z])
        };
        let corners = [corner(-0.5, -0.5), corner(0.5, -0.5), corner(0.5, 0.5), corner(-0.5, 0.5)];
        let to: Vec<Value> = [1, 2, 3, 0].map(|i: usize| json!({ "kind": "line", "to": corners[i] })).to_vec();
        return Some(part.call("imprint", json!({ "path": { "start": corners[0], "segments": to } })).map(|_| ()));
    }
    let offset = if tool == "wrap" { 0.5 } else { 3.0 };
    let shape = json!({ "shape": "rectangle", "center": middle, "width": wide, "height": wide * 0.5 });
    part.ok("sketch", json!({ "plane": label, "offset": offset, "shapes": [shape] }));
    let sketch = last_sketch(part);
    Some(
        match tool {
            "loft from a face" => part.call("loft", json!({ "profiles": [label, sketch], "shape": "ruled" })),
            _ => part.call("wrap", json!({ "sketch": sketch, "face": label, "mode": "emboss", "height": wide * 0.1 })),
        }
        .map(|_| ()),
    )
}

/// Two steps the check of these parts found refused: a closed path typed to four places on a
/// slanted face of 00000058, and a radius that changes along a straight edge of 00000196 where
/// one radius builds.
#[test]
fn a_typed_path_is_imprinted_and_a_radius_changes_where_one_radius_builds() {
    use soliddraft_kernel_api::FilletStyle;
    let mut part = Part::read("00000058", "import_step", include_str!("data/abc-00000058.step"));
    let corners = [[-3.3915, 21.9, 4.9712], [-3.3915, 20.1, 4.9712], [-2.6085, 20.1, 5.4212], [-2.6085, 21.9, 5.4212]];
    let to = [1, 2, 3, 0].map(|i: usize| json!({ "kind": "line", "to": corners[i] }));
    let (faces, volume) = (part.faces().len(), part.volume());
    part.ok("imprint", json!({ "path": { "start": corners[0], "segments": to } }));
    assert_eq!(part.faces().len(), faces + 1);
    assert!((part.volume() - volume).abs() < 2e-3);
    assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid);

    let mut part = Part::read("00000196", "import_step", include_str!("data/abc-00000196.step"));
    let named = |edge| part.doc.named_edge(edge).is_some_and(|named| named.label == "Edge 20");
    let edge = part.doc.edges.iter().find(|edge| named(edge.id)).expect("Edge 20").id;
    let edges = vec![part.doc.edge_ref(edge).expect("an edge ref")];
    let (volume, depth) = (part.volume(), part.doc.undo_depth());
    for style in [FilletStyle::Circular, FilletStyle::Variable { end_radius: 0.17, reverse: false }] {
        let params = soliddraft_app::document::FilletParams { edges: edges.clone(), radius: 0.106, style };
        part.doc.apply_form(Command::AddFillet { params }).unwrap_or_else(|why| panic!("{style:?}: {why}"));
        assert!(part.doc.features.iter().all(|feature| feature.status == FeatureStatus::Ok), "{style:?}");
        assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid, "{style:?}");
        assert_ne!(part.volume(), volume, "{style:?}");
        part.undo_to(depth);
    }
}

/// The middle of the circle inside the triangle of `face`'s mesh that holds the widest one, and
/// a width a rectangle half as high keeps inside it.
fn roomiest(part: &Part, face: soliddraft_kernel_api::FaceId) -> (Vec3, f64) {
    let mesh = part.doc.kernel().tessellate(part.body(), &Default::default()).unwrap();
    let corner = |at: u32| {
        let p = mesh.positions[at as usize];
        Vec3::new(p[0].into(), p[1].into(), p[2].into())
    };
    let circles = mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.triangle_faces).filter(|(_, of)| **of == face);
    let (centre, radius) = circles
        .map(|(triangle, _)| {
            let [a, b, c] = triangle.map(corner);
            let [opposite_a, opposite_b, opposite_c] = [b.distance(c), c.distance(a), a.distance(b)];
            let around = opposite_a + opposite_b + opposite_c;
            let centre = (a * opposite_a + b * opposite_b + c * opposite_c) * (1.0 / around);
            (centre, (b - a).cross(c - a).length() / around)
        })
        .max_by(|one, other| one.1.total_cmp(&other.1))
        .expect("the face has triangles");
    (centre, radius * 1.5)
}

/// The tools opened parts gained, on six public parts (ABC dataset, chunk 0000): each either
/// makes a sound solid or says why in plain words and leaves the part as it was.
#[test]
fn the_new_tools_work_on_six_opened_public_parts_or_say_why() {
    let parts = [
        ("00000024", include_str!("data/abc-00000024.step")),
        ("00000058", include_str!("data/abc-00000058.step")),
        ("00000139", include_str!("data/abc-00000139.step")),
        ("00000196", include_str!("data/abc-00000196.step")),
        ("00000280", include_str!("data/abc-00000280.step")),
        ("00000387", include_str!("data/abc-00000387.step")),
    ];
    // How many of the six each tool builds on today. An engine cure may only raise them.
    let at_least = [
        ("loft from a face", 3),
        ("wrap", 6),
        ("imprint path", 6),
        ("smooth round", 3),
        ("variable round", 2),
        ("corner round", 0),
    ];
    for (tool, least) in at_least {
        let mut built = 0;
        for (name, source) in parts {
            let mut part = Part::read(name, "import_step", source);
            let before = part.names();
            let volume = part.volume();
            let Some(done) = new_tool(&mut part, tool) else { continue };
            let broken = part.doc.features.iter().any(|feature| feature.status != FeatureStatus::Ok);
            match done {
                Ok(()) if !broken => {
                    assert!(part.doc.kernel().validate(part.body()).unwrap().manifold_solid, "{name}: {tool}");
                    assert!(part.volume() > 0.0, "{name}: {tool}");
                    println!("{tool} on {name}: built");
                    built += 1;
                }
                done => {
                    let why = soliddraft_app::geometry_message::for_user(&done.err().unwrap_or_default());
                    println!("{tool} on {name}: {why}");
                    for word in ["kernel", "segment", "loop ", "tolerant.", "topology.", "{"] {
                        assert!(!why.contains(word), "{name}: {tool} speaks of the engine: {why}");
                    }
                    if !broken {
                        assert_eq!(part.names(), before, "{name}: {tool} changed the part and refused");
                        assert!((part.volume() - volume).abs() < 1e-6, "{name}: {tool}");
                    }
                }
            }
        }
        assert!(built >= least, "{tool} builds on {built} of the six, not {least}");
    }
}
