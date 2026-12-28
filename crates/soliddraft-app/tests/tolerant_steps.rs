//! Every step on an imported part that is known only within a tolerance: the same commands, names,
//! colours, undo and saving as on any other part, with volumes worked out by hand.

use std::f64::consts::PI;

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, FeatureStatus};
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{BodyAccuracy, FaceInfo, StepOptions, Vec3, drawing};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::AppearanceTarget;

/// A 20 x 16 x 6 mm block with a 6 mm bore down its middle, one corner written 0.003 mm high.
const BLOCK: &str = include_str!("data/bored-block.step");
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
        part.ok(tool, json!({ "path": path, "preview_token": preview["token"], "decline": [] }));
        std::fs::remove_file(path).unwrap();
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

/// What still needs an exact body, and a hole or a round with no room, says so in plain words
/// and leaves the part as it was.
#[test]
fn what_cannot_be_done_on_a_tolerant_part_says_so() {
    let mut part = Part::opened("refused", BLOCK);
    let top = part.face(Vec3::Z);
    let edge = part.edge(Vec3::new(0.0, 8.0, 6.0));
    let depth = part.doc.undo_depth();
    for (tool, input, says) in [
        ("shell", json!({ "open_faces": [top], "thickness": 1 }), "use an exact body"),
        ("offset", json!({ "distance": 1 }), "use an exact body"),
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

/// A part the app saved when a hole in an import was a step of its own kind, and left each wall in
/// four, opens with the same shape, names and colours. Every name of a face, a side or a rim that
/// it could keep finds what it named.
#[test]
fn a_part_saved_with_holes_in_an_import_opens_as_it_was() {
    let saved = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/imported-holes-0.11.2.dwprt");
    let doc = soliddraft_app::file::open(saved.as_ref(), soliddraft_app::startup::kernel(), None).unwrap();
    let part = Part { doc, book: ProposalBook::default() };
    part.sound("opened");
    let facts: Value = serde_json::from_str(include_str!("data/imported-holes-0.11.2.json")).unwrap();
    part.is("opened", WHOLE - 2.0 * 6.0 * PI - 2.25 * 6.0 * PI);
    assert!((part.volume() - facts["volume"].as_f64().unwrap()).abs() < 1e-2);

    let mut areas = std::collections::BTreeMap::<String, [f64; 2]>::new();
    for face in facts["faces"].as_array().unwrap() {
        // A wall in four read "wall 1", and one alone reads "wall".
        let name = face["name"].as_str().unwrap().replace(" wall 1", " wall");
        areas.entry(name).or_default()[0] += face["area"].as_f64().unwrap();
    }
    for face in part.faces() {
        let named = part.doc.named_face(face.id).unwrap();
        areas.entry(format!("{}·{}", named.feature, named.label)).or_default()[1] += face.area;
    }
    assert!(areas.values().all(|[then, now]| (then - now).abs() < 0.05), "{areas:?}");

    let model = part.doc.model();
    let table = model.appearance_table(None);
    let coloured = |colour: Srgb| part.faces().into_iter().filter(|f| table.of(f.id).base_color == colour).count();
    assert!(table.lost.is_empty());
    assert_eq!((coloured(Srgb::new(20, 20, 200)), coloured(Srgb::new(200, 20, 20))), (1, 1));

    let topology = part.doc.kernel().topology(part.body()).unwrap();
    for face in facts["faces"].as_array().unwrap().iter().filter(|face| !face["reference"].is_null()) {
        let reference = serde_json::from_value(face["reference"].clone()).unwrap();
        let found = model.resolve_face(&reference, part.body()).unwrap();
        assert!((topology.face(found).unwrap().area - face["area"].as_f64().unwrap()).abs() < 0.01, "{face}");
    }
    for edge in facts["edges"].as_array().unwrap() {
        let reference = serde_json::from_value(edge["reference"].clone()).unwrap();
        let found = model.resolve_edge(&reference, part.body()).unwrap_or_else(|why| panic!("{edge}: {why:?}"));
        let found = topology.edge(found).unwrap();
        let at: [f64; 3] = serde_json::from_value(edge["at"].clone()).unwrap();
        let middle = (found.bbox.min + found.bbox.max) * 0.5;
        let near = if found.vertices.len() < 2 {
            (Vec3::from(at).distance(middle) - found.length / (2.0 * PI)).abs()
        } else {
            Vec3::from(at).distance(found.midpoint)
        };
        assert!(near < 0.03, "{edge} is {found:?}");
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
        part.is(tool, whole - removed);
        let top = part.face(Vec3::Z);
        part.ok("hole", json!({ "face": top, "points": [[-10, -10, 20]], "diameter": 4 }));
        part.is(tool, whole - removed - 80.0 * PI);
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
