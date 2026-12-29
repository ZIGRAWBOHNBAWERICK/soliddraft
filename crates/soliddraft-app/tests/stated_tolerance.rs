//! A part that is not exact shows how far its faces are apart, measured and never taken from the
//! file, in its properties and in the assistant's answers. Where that is more than the file says
//! its points may be off, it says so, with the place and the cause.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, Selection};
use soliddraft_assistant::{Caller, tools::call_checked};

/// A 20 x 16 x 6 mm block with a 6 mm bore down its middle, one corner written 0.003 mm high. The
/// file says its points are within 0.000001 mm. Only flats meet in that corner, and three flats say
/// where they meet.
const BLOCK: &str = include_str!("data/bored-block.step");

struct Part {
    doc: Document,
    book: ProposalBook,
}

impl Part {
    fn new(doc: Document) -> Self {
        Self { doc, book: ProposalBook::default() }
    }

    fn opened(name: &str, source: &str) -> Self {
        let mut part = Self::new(Document::new(name, soliddraft_app::startup::kernel()));
        part.import(name, source);
        part
    }

    fn import(&mut self, name: &str, source: &str) {
        let path = std::env::temp_dir().join(format!("soliddraft-stated-{name}-{}.step", std::process::id()));
        std::fs::write(&path, source).unwrap();
        let preview = self.ok("preview_import", json!({ "path": path, "format": "step" }));
        self.ok("import_step", json!({ "path": path, "preview_token": preview["token"] }));
        std::fs::remove_file(path).unwrap();
    }

    fn reopened(&mut self) -> Self {
        let path =
            std::env::temp_dir().join(format!("soliddraft-stated-{}-{}.dwprt", self.doc.name, std::process::id()));
        soliddraft_app::file::save(&mut self.doc, &path).unwrap();
        let doc = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
        std::fs::remove_file(path).unwrap();
        Self::new(doc)
    }

    fn ok(&mut self, name: &str, input: Value) -> Value {
        let mut tools = CommandTools { doc: &mut self.doc, book: &mut self.book, surface: Surface::Mcp, drawing: None };
        let out = call_checked(&mut tools, name, input, &Caller::Mcp { client: "test".into() });
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str(&out.content).unwrap_or(Value::Null)
    }

    /// Drills a 2 mm hole in the top face, clear of its edges.
    fn drill(&mut self) {
        let top = self.doc.faces.iter().filter(|face| (face.centroid.z - 6.0).abs() < 0.01);
        let top = top.max_by(|a, b| a.area.total_cmp(&b.area)).unwrap().id;
        let top = self.doc.any_face_ref(top).unwrap().label;
        self.ok("hole", json!({ "face": top, "points": [[7, 3, 6]], "diameter": 2 }));
    }

    fn step(&self) -> String {
        let body = self.doc.display_body().unwrap();
        self.doc.kernel().export_step(body, &Default::default()).unwrap().text
    }

    /// The rows the properties of the part's body have about its gaps.
    fn rows(&self) -> [Option<String>; 2] {
        let details = self.doc.describe(Selection::Body).unwrap().details;
        ["Largest gap", "File states"]
            .map(|label| details.iter().find(|(own, _)| own == label).map(|(_, text)| text.clone()))
    }

    /// Says this gap in the properties and to the assistant.
    fn has(&mut self, gap: f64) {
        let [largest, _] = self.rows();
        assert_eq!(largest, Some(format!("About {gap} mm between its faces")));
        let said = self.ok("model_summary", json!({}))["body"]["accuracy"].clone();
        assert_eq!((&said["exact"], &said["largest_gap_mm"]), (&json!(false), &json!(gap)), "{said}");
    }

    /// Says a gap that a step's result was held to: this much, or up to a tenth more.
    fn has_at_most(&mut self, gap: f64) {
        let said = self.ok("model_summary", json!({}))["body"]["accuracy"].clone();
        let told = said["largest_gap_mm"].as_f64().unwrap_or_else(|| panic!("no gap: {said}"));
        assert!(told > gap - 1e-6 && told < 1.1 * gap + 1e-6, "{told} for {gap}");
        self.has(told);
    }

    /// Says the same of a gap that opening the file closed.
    fn had(&mut self, gap: f64) {
        let [largest, _] = self.rows();
        assert_eq!(largest, Some(format!("About {gap} mm in the file, closed when it was opened")));
        let said = self.ok("model_summary", json!({}))["body"]["accuracy"].clone();
        assert_eq!((&said["exact"], &said["largest_gap_mm"]), (&json!(false), &json!(gap)), "{said}");
    }
}

#[test]
fn a_part_says_how_far_its_faces_are_apart_and_goes_on_saying_it() {
    // The corner of the bore's upper rim, which no flats place.
    let rim = block(&[("#79=CARTESIAN_POINT('',(3.,0.,6.));", "#79=CARTESIAN_POINT('',(3.003,0.,6.));")]);
    let mut part = Part::opened("rim", &rim);
    part.has(0.003);
    let [_, why] = part.rows();
    let why = why.expect("it is more than the file says");
    assert!(why.starts_with("0.000001 mm, which is less. The gap is at the end of "), "{why}");
    assert!(why.ends_with("the corner there is not where its faces meet"), "{why}");
    let said = part.ok("model_summary", json!({}))["body"]["accuracy"].clone();
    assert_eq!((&said["file_states_mm"], &said["larger_than_file_states"]), (&json!(1e-6), &json!(true)), "{said}");
    let at: Vec<f64> = serde_json::from_value(said["at"].clone()).unwrap();
    assert!((at[0] - 3.0).abs() < 0.01 && at[1].abs() < 0.01, "at the corner of the rim: {said}");
    let feature = part.doc.features[0].name.clone();
    assert_eq!(part.ok("feature", json!({ "name": feature }))["accuracy"], said);
    assert_eq!(part.ok("mass_properties", json!({ "name": feature }))["accuracy"], said);

    let mut again = part.reopened();
    again.has(0.003);
    assert_eq!(again.rows(), part.rows());

    // A step on it keeps the corner, and what the file said of it.
    part.drill();
    part.has(0.003);
    assert_eq!(part.rows()[1].as_deref().map(|why| why.starts_with("0.000001 mm")), Some(true));

    // A file that carries a number of its own is measured, whatever the number.
    let step = part.step();
    let (before, rest) = step.split_once("recorded_tolerance_mm=").expect("the file carries its tolerance");
    let (_, after) = rest.split_once('\'').unwrap();
    let claimed = format!("{before}recorded_tolerance_mm=0.009'{after}");
    Part::opened("claimed", &claimed).has(0.003);
}

/// Three flats meet in one point, so a corner written off them is put there. The part has no gap
/// then, and says what the file had. What is made of the part and written of it has none.
#[test]
fn a_corner_put_where_its_flats_meet_is_told_and_leaves_no_gap() {
    let mut part = Part::opened("block", BLOCK);
    part.had(0.003);
    let why = "0.000001 mm, which is less. The file leaves its faces that far apart";
    assert_eq!(part.rows()[1].as_deref(), Some(why));
    let mut again = part.reopened();
    again.had(0.003);
    assert_eq!(again.rows(), part.rows());

    part.drill();
    let step = part.step();
    for mut part in [part, Part::opened("written", &step)] {
        let said = part.ok("model_summary", json!({}))["body"]["accuracy"].clone();
        // An exact part says nothing of gaps.
        assert!(said.is_null() || said["largest_gap_mm"].as_f64().is_some_and(|gap| gap < 1e-6), "{said}");
    }
}

#[test]
fn an_edge_that_is_off_one_face_names_it() {
    // The wall of the bore is 0.02 mm wider than the circles it ends at.
    let wide = BLOCK.replacen("CYLINDRICAL_SURFACE('',#179,3.)", "CYLINDRICAL_SURFACE('',#179,3.02)", 1);
    assert_ne!(wide, BLOCK);
    let mut part = Part::opened("wide", &wide);
    part.has(0.02);
    let round = part.doc.faces.iter().find(|face| face.surface == soliddraft_kernel_api::SurfaceKind::Cylinder);
    let round = round.unwrap().label.clone();
    let [_, why] = part.rows();
    let why = why.unwrap();
    assert!(why.contains("that edge does not lie on ") && why.ends_with(&round), "{why}, of {round}");
}

#[test]
fn a_gap_within_what_the_file_states_is_only_shown_and_an_exact_part_shows_none() {
    let loose = BLOCK.replacen("LENGTH_MEASURE(1.E-6)", "LENGTH_MEASURE(0.01)", 1);
    assert_ne!(loose, BLOCK);
    let mut part = Part::opened("loose", &loose);
    part.had(0.003);
    assert_eq!(part.rows()[1], None);

    let mut made = Part::new(Document::new("made", soliddraft_app::startup::kernel()));
    let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 20, "height": 16 });
    made.ok("sketch", json!({ "plane": "top", "shapes": [block] }));
    made.ok("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
    assert_eq!(made.rows(), [None, None]);
    assert_eq!(made.ok("model_summary", json!({}))["body"].get("accuracy"), None);
}

/// The block with its corner where it belongs, and these other changes.
fn block(changes: &[(&str, &str)]) -> String {
    let mut text = BLOCK.replacen("(-10.,-8.,6.003)", "(-10.,-8.,6.)", 1);
    for (from, to) in changes {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text = text.replacen(from, to, 1);
    }
    text
}

/// A spline along an upper edge of the block that runs 0.002 mm over it between 1 and 5
/// hundredths of its length, short of the first place an evenly spread look comes to.
const BUMP: &str = include_str!("data/bumped-edge.step.txt");

/// The corners are right and the curve between them is not. Nothing the display draws shows it for
/// a straight edge. The gap is there after a step, in the file written of that, and after opening
/// that file, which carries a tolerance of its own.
#[test]
fn an_edge_that_leaves_its_faces_between_its_corners_is_seen_after_a_step_and_in_its_file() {
    let line = block(&[("#39=CARTESIAN_POINT('',(-10.,-8.,6.));", "#39=CARTESIAN_POINT('',(-10.,-8.,6.05));")]);
    let round = block(&[("#87=CARTESIAN_POINT('',(0.,0.,6.));", "#87=CARTESIAN_POINT('',(0.,0.,6.02));")]);
    let bump = block(&[("#40=LINE('',#39,#38);\n", BUMP)]);
    for (name, source, gap) in [("line", line, 0.05), ("round", round, 0.02), ("bump", bump, 0.002)] {
        let mut part = Part::opened(name, &source);
        part.has(gap);
        let [_, why] = part.rows();
        let why = why.unwrap_or_else(|| panic!("{name}: it is more than the file says"));
        assert!(why.contains(": that edge does not lie on "), "{name}: {why}");
        let at = |part: &mut Part| -> Vec<f64> {
            serde_json::from_value(part.ok("model_summary", json!({}))["body"]["accuracy"]["at"].clone()).unwrap()
        };
        if name == "bump" {
            let at = at(&mut part);
            assert!((at[0] + 9.4).abs() < 0.1, "the place is where the edge is off: {at:?}");
        }

        part.drill();
        part.has_at_most(gap);
        let after = part.rows()[1].clone().unwrap_or_else(|| panic!("{name}: a step does not make it less"));
        assert!(after.contains(": that edge does not lie on "), "{name}: {after}");
        part.reopened().has_at_most(gap);

        let step = part.step();
        assert!(step.contains("recorded_tolerance_mm="), "{name}");
        Part::opened(name, &step).has_at_most(gap);
    }
}
