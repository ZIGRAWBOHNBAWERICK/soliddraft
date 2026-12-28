//! What must never break, on small parts whose sizes a formula gives: each ordinary feature,
//! and the files a part is saved, reopened and exported in. The merge test runs all of it.

use std::f64::consts::{PI, TAU};
use std::io::{Cursor, Read};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::state::AppState;
use soliddraft_app::viewport::pick::hit_point;
use soliddraft_app::viewport::render::Picked;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_kernel_api::drawing::{StandardView, ViewSpec};

const TOP: &str = "Boss-Extrude1 · End cap";

struct Part(AppState);

impl Part {
    fn new() -> Part {
        Part(AppState::new(Document::new("Part1", soliddraft_app::startup::kernel())))
    }

    /// A block of `x` by `y` by `z` on the top plane, about the origin.
    fn block(x: f64, y: f64, z: f64) -> Part {
        let mut part = Part::new();
        let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": x, "height": y });
        part.call("sketch", json!({ "plane": "top", "shapes": [shape] }));
        part.call("extrude", json!({ "sketch": "Sketch1", "depth": z, "flip": false }));
        part
    }

    fn call(&mut self, name: &str, input: Value) -> Value {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.0 }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str(&out.content).unwrap()
    }

    /// The upright edges of the first extrusion, by name.
    fn upright(&mut self, height: f64) -> Vec<Value> {
        let feature = self.call("feature", json!({ "name": "Boss-Extrude1" }));
        let edges = feature["edges"].as_array().unwrap().iter();
        edges.filter(|e| e["midpoint"][2] == json!(height / 2.0)).map(|e| e["name"].clone()).collect()
    }

    fn volume(&self) -> f64 {
        let model = self.0.doc.model();
        let bodies = model.solid_bodies();
        bodies.iter().map(|b| model.kernel().mass_properties(*b).unwrap().volume.without_mark()).sum()
    }

    fn holds(&self, what: &str, expected: f64) {
        let found = self.volume();
        assert!((found - expected).abs() < 1e-6 * expected, "{what}: {found} mm³, the formula says {expected}");
    }
}

/// A hole of radius `r`, `depth` deep to its full width, with a drill point of 118°.
fn drilled(r: f64, depth: f64) -> f64 {
    PI * r * r * depth + PI * r.powi(3) / (3.0 * 59_f64.to_radians().tan())
}

#[test]
fn holes_take_what_their_sizes_say() {
    for (what, hole, taken) in [
        ("through", json!({ "diameter": 10 }), PI * 25.0 * 20.0),
        ("blind and flat", json!({ "diameter": 6, "depth": 8 }), PI * 9.0 * 8.0),
        ("blind with a drill point", json!({ "diameter": 6, "depth": 8, "tip_angle": 118 }), drilled(3.0, 8.0)),
        (
            "counterbored",
            json!({ "diameter": 6, "counterbore": { "diameter": 11, "depth": 6 } }),
            PI * 9.0 * 14.0 + PI * 30.25 * 6.0,
        ),
        // The cone goes from 12 mm wide to 6 mm wide in 3 mm.
        (
            "countersunk",
            json!({ "diameter": 6, "countersink": { "diameter": 12, "angle": 90 } }),
            PI * 9.0 * 17.0 + PI * (36.0 + 18.0 + 9.0),
        ),
    ] {
        let mut part = Part::block(40.0, 30.0, 20.0);
        let mut hole = hole;
        hole["face"] = json!(TOP);
        hole["points"] = json!([[8, 5, 20]]);
        part.call("hole", hole);
        part.holds(what, 24_000.0 - taken);
        // Away from the middle, so the centre of the part says where the hole is.
        let model = part.0.doc.model();
        let centre = model.kernel().mass_properties(model.solid_bodies()[0]).unwrap().centroid;
        let left = 24_000.0 - taken;
        assert!((centre.x + 8.0 * taken / left).abs() < 1e-6, "{what}: {centre:?}");
        assert!((centre.y + 5.0 * taken / left).abs() < 1e-6, "{what}: {centre:?}");
    }
}

#[test]
fn edges_walls_and_slopes_take_what_their_sizes_say() {
    let mut round = Part::block(20.0, 20.0, 20.0);
    let edges = round.upright(20.0);
    assert_eq!(edges.len(), 4);
    round.call("fillet", json!({ "edges": edges, "radius": 5 }));
    round.holds("four rounds", 8_000.0 - 4.0 * (1.0 - PI / 4.0) * 25.0 * 20.0);

    let mut bevel = Part::block(20.0, 20.0, 20.0);
    let edges = bevel.upright(20.0);
    bevel.call("chamfer", json!({ "edges": edges, "distance": 3 }));
    bevel.holds("four bevels", 8_000.0 - 4.0 * 4.5 * 20.0);

    let mut hollow = Part::block(20.0, 20.0, 20.0);
    hollow.call("shell", json!({ "open_faces": [TOP], "thickness": 2 }));
    hollow.holds("a hollow", 8_000.0 - 16.0 * 16.0 * 18.0);

    // Two opposite sides lean in as they rise, turning about the bottom.
    let mut sloped = Part::block(20.0, 20.0, 20.0);
    let sides = json!(["Boss-Extrude1 · Side of line 2", "Boss-Extrude1 · Side of line 4"]);
    sloped.call("draft", json!({ "faces": sides, "neutral": "top", "angle": 3, "reverse": false }));
    sloped.holds("two slopes", 8_000.0 - 20.0 * 20.0 * 20.0 * 3_f64.to_radians().tan());
}

#[test]
fn turned_copied_and_cut_shapes_have_their_volume() {
    // 10 mm by 5 mm, its middle 15 mm from the axis, turned three quarters of the way.
    let mut turned = Part::new();
    let shape = json!({ "shape": "rectangle", "center": [15, 0, 0], "width": 10, "height": 5 });
    turned.call("sketch", json!({ "plane": "top", "shapes": [shape] }));
    let axis = json!({ "sketch": "Sketch1", "axis_origin": [0, 0, 0], "axis_direction": [0, 1, 0], "angle_deg": 270 });
    turned.call("revolve", axis);
    turned.holds("three quarters of a ring", 50.0 * TAU * 15.0 * 0.75);

    let mut row = Part::block(10.0, 10.0, 10.0);
    row.call("linear_pattern", json!({ "direction": [1, 0, 0], "spacing": 15, "count": 4 }));
    row.holds("a row of four", 4_000.0);

    let mut pair = Part::new();
    let shape = json!({ "shape": "rectangle", "center": [20, 0, 0], "width": 10, "height": 10 });
    pair.call("sketch", json!({ "plane": "top", "shapes": [shape] }));
    pair.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    pair.call("mirror", json!({ "plane": "right", "keep_original": true }));
    pair.holds("a block and its mirror image", 2_000.0);

    let mut cut = Part::block(40.0, 30.0, 20.0);
    let shape = json!({ "shape": "circle", "center": [0, 0, 20], "diameter": 12 });
    cut.call("sketch", json!({ "plane": TOP, "shapes": [shape] }));
    cut.call("cut", json!({ "sketch": "Sketch2", "through_all": false, "depth": 6, "flip": false }));
    cut.holds("a round pocket", 24_000.0 - PI * 36.0 * 6.0);
    cut.call("undo", json!({}));
    cut.holds("the pocket undone", 24_000.0);
    cut.call("redo", json!({}));
    cut.holds("the pocket back again", 24_000.0 - PI * 36.0 * 6.0);
}

/// The volume a closed mesh encloses. Fails when an edge has no partner running the other way.
fn enclosed(triangles: &[[[f64; 3]; 3]]) -> f64 {
    let mut open = std::collections::BTreeMap::new();
    let key = |p: [f64; 3]| p.map(|v| (v + 0.0).to_bits());
    let mut six = 0.0;
    for t in triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *open.entry((key(a), key(b))).or_insert(0) += 1;
            *open.entry((key(b), key(a))).or_insert(0) -= 1;
        }
        let [a, b, c] = *t;
        six += a[0] * (b[1] * c[2] - b[2] * c[1])
            + a[1] * (b[2] * c[0] - b[0] * c[2])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
    }
    assert!(!triangles.is_empty() && open.values().all(|n| *n == 0), "the mesh is open");
    six / 6.0
}

fn stl(bytes: &[u8]) -> Vec<[[f64; 3]; 3]> {
    let float = |at: usize| f64::from(f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + 50 * count);
    (0..count).map(|t| [0, 1, 2].map(|c| [0, 1, 2].map(|k| float(84 + 50 * t + 12 + 12 * c + 4 * k)))).collect()
}

/// The triangles of a 3MF file, in the unit it states.
fn three_mf(bytes: &[u8]) -> (String, Vec<[[f64; 3]; 3]>) {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut xml).unwrap();
    let value =
        |tag: &str, name: &str| tag.split(&format!(" {name}=\"")).nth(1).unwrap().split('"').next().unwrap().to_owned();
    let tags = |name: &str| {
        xml.split(&format!("<{name} "))
            .skip(1)
            .map(|t| format!(" {}", t.split('>').next().unwrap()))
            .collect::<Vec<_>>()
    };
    let points: Vec<[f64; 3]> =
        tags("vertex").iter().map(|t| ["x", "y", "z"].map(|n| value(t, n).parse().unwrap())).collect();
    let triangles = tags("triangle")
        .into_iter()
        .map(|t| ["v1", "v2", "v3"].map(|n| points[value(&t, n).parse::<usize>().unwrap()]));
    (value(&tags("model")[0], "unit"), triangles.collect())
}

/// A block with a round, a bore and a blind hole, and its volume.
fn drilled_block() -> (Part, f64) {
    let mut part = Part::block(40.0, 30.0, 20.0);
    let edge = part.upright(20.0)[0].clone();
    part.call("fillet", json!({ "edges": [edge], "radius": 5 }));
    part.call("hole", json!({ "face": TOP, "points": [[8, 5, 20]], "diameter": 10 }));
    part.call("hole", json!({ "face": TOP, "points": [[-8, -5, 20]], "diameter": 6, "depth": 8, "tip_angle": 118 }));
    let expected = 24_000.0 - (1.0 - PI / 4.0) * 25.0 * 20.0 - PI * 25.0 * 20.0 - drilled(3.0, 8.0);
    part.holds("the part", expected);
    (part, expected)
}

fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("soliddraft-must-hold-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn a_part_is_the_same_when_opened_again_and_as_a_mesh() {
    let (mut part, expected) = drilled_block();
    let folder = folder("files");
    let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
    part.call("save", json!({ "path": at("part.dwprt") }));
    let mut again = Part::new();
    again.call("open", json!({ "path": at("part.dwprt") }));
    again.holds("the part reopened", expected);
    let names = |part: &Part| part.0.doc.features.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&again), names(&part));

    // Facets lie inside a round and outside a hole, each within the chord they were asked for.
    let close = |what: &str, found: f64| {
        assert!((found - expected).abs() < 0.002 * expected, "{what}: {found} mm³ against {expected}");
    };
    part.call("export_stl", json!({ "path": at("part.stl") }));
    close("STL", enclosed(&stl(&std::fs::read(at("part.stl")).unwrap())));
    part.call("export_3mf", json!({ "path": at("part.3mf") }));
    let (unit, triangles) = three_mf(&std::fs::read(at("part.3mf")).unwrap());
    assert_eq!(unit, "millimeter");
    close("3MF", enclosed(&triangles));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_part_is_the_same_when_read_from_its_step_file() {
    let (mut part, expected) = drilled_block();
    let folder = folder("step");
    let path = folder.join("part.step").to_string_lossy().into_owned();
    part.call("export_step", json!({ "path": path }));
    let mut read = Part::new();
    let preview = read.call("preview_import", json!({ "path": path }));
    read.call("import_step", json!({ "path": path, "preview_token": preview["token"] }));
    read.holds("the part read from its STEP file", expected);
    std::fs::remove_dir_all(folder).unwrap();
}

/// A lid over a base: the mate holds the gap it says, turned the way it was, and a second lid
/// sunk 2 mm into the base is reported with the volume the two share.
#[test]
fn parts_keep_their_distance_and_a_clash_is_told_with_its_volume() {
    let folder = folder("rig");
    let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
    Part::block(20.0, 10.0, 6.0).call("save", json!({ "path": at("lid.dwprt") }));
    let mut rig = Part::block(40.0, 30.0, 10.0);
    rig.call("save", json!({ "path": at("base.dwprt") }));
    rig.call("make_assembly", json!({}));
    let insert = |rig: &mut Part, x: f64, z: f64| {
        let placement = json!({ "translation": [x, 7, z], "rotation": [0, 0, 0, 1] });
        rig.call("insert_component", json!({ "paths": [at("lid.dwprt")], "placement": placement }));
    };
    let placed = |rig: &Part| -> Vec<[f64; 3]> {
        let parts = rig.0.assembly.session.as_ref().unwrap().doc.placed_occurrences();
        assert!(
            parts.iter().all(|p| p.placement.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-9),
            "none is turned"
        );
        parts.iter().map(|p| p.placement.translation.to_array()).collect()
    };
    let near = |found: Vec<[f64; 3]>, expected: &[[f64; 3]]| {
        assert_eq!(found.len(), expected.len());
        for (a, b) in found.iter().zip(expected) {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9), "{found:?} against {expected:?}");
        }
    };
    insert(&mut rig, 3.0, 30.0);
    let side =
        |component: u32, cap: &str| json!({ "component": component, "feature": "Boss-Extrude1", "generator": cap });
    let gap = json!({
        "name": "Gap", "a": side(2, "end_cap"), "b": side(4, "start_cap"), "distance": "5 mm", "alignment": "opposed",
    });
    rig.call("assembly_mate_distance", gap);
    near(placed(&rig), &[[0.0; 3], [3.0, 7.0, 15.0]]);
    let clear = rig.call("assembly_check_interference", json!({}))["report"].clone();
    assert_eq!((&clear["complete"], &clear["interferes"]), (&json!(true), &json!(0)), "{clear}");

    insert(&mut rig, 0.0, 8.0);
    rig.call("assembly_save", json!({ "path": at("rig.dwasm") }));
    let mut again = Part::new();
    again.call("open", json!({ "path": at("rig.dwasm") }));
    near(placed(&again), &[[0.0; 3], [3.0, 7.0, 15.0], [0.0, 7.0, 8.0]]);
    let clash = again.call("assembly_check_interference", json!({}))["report"].clone();
    assert_eq!((&clash["complete"], &clash["interferes"]), (&json!(true), &json!(1)), "{clash}");
    let shared = clash["results"].as_array().unwrap().iter().find(|r| r["outcome"] == "interferes").unwrap();
    let volume = shared["overlap_mm3"]["value"].as_f64().unwrap();
    assert!((volume - 20.0 * 10.0 * 2.0).abs() < 1e-6, "{shared}");
    std::fs::remove_dir_all(folder).unwrap();
}

/// A bored block from the front: its outline is drawn solid and the bore behind it is not.
#[test]
fn a_drawing_shows_what_is_in_front_and_hides_what_is_behind() {
    let mut part = Part::block(40.0, 30.0, 20.0);
    part.call("hole", json!({ "face": TOP, "points": [[0, 0, 20]], "diameter": 10 }));
    let model = part.0.doc.model();
    let view = model.kernel().view_curves(model.solid_bodies()[0], &ViewSpec::standard(StandardView::Front)).unwrap();
    // Each straight line as [left, right, bottom, top].
    let lines = |visible: bool| -> Vec<[f64; 4]> {
        let ends = view.curves.iter().filter(|c| c.visible == visible).map(|c| (c.curve.start(), c.curve.end()));
        ends.map(|(a, b)| [a.x.min(b.x), a.x.max(b.x), a.z.min(b.z), a.z.max(b.z)]).collect()
    };
    let has = |lines: &[[f64; 4]], line: [f64; 4]| {
        lines.iter().any(|l| l.iter().zip(line).all(|(a, b)| (a - b).abs() < 1e-6))
    };
    let (seen, hidden) = (lines(true), lines(false));
    for side in [[-20.0, -20.0, 0.0, 20.0], [20.0, 20.0, 0.0, 20.0], [-20.0, 20.0, 0.0, 0.0], [-20.0, 20.0, 20.0, 20.0]]
    {
        assert!(has(&seen, side), "the outline lacks {side:?}: {seen:?}");
    }
    for bore in [[-5.0, -5.0, 0.0, 20.0], [5.0, 5.0, 0.0, 20.0]] {
        assert!(has(&hidden, bore) && !has(&seen, bore), "the bore {bore:?}: seen {seen:?}, hidden {hidden:?}");
    }
}

/// A part changed after its drawing was made: the drawing says so on every view until rebuilt.
#[test]
fn a_drawing_of_a_changed_part_says_it_is_old() {
    let folder = folder("sheet");
    let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let mut part = Part::block(40.0, 30.0, 20.0);
    part.call("save", json!({ "path": at("part.dwprt") }));
    part.call("make_drawing", json!({ "template": "iso-a3" }));
    let old = |part: &Part| part.0.drawing.session.as_ref().unwrap().doc.stale_views().len();
    let views = part.0.drawing.session.as_ref().unwrap().doc.drawing.sheets[0].views.len();
    assert!(views >= 3 && old(&part) == 0, "{} of {views} are old", old(&part));
    part.call("drawing_save", json!({ "path": at("part.dwdrw") }));
    part.call("edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 25, "flip": false }));
    part.call("save", json!({ "path": at("part.dwprt") }));
    let mut again = Part::new();
    again.call("open", json!({ "path": at("part.dwdrw") }));
    assert_eq!(old(&again), views);
    again.call("drawing_rebuild", json!({}));
    assert_eq!(old(&again), 0);
    std::fs::remove_dir_all(folder).unwrap();
}

/// The pointer over a round bar takes the side towards the eye.
#[test]
fn a_pick_on_a_round_face_lands_on_the_near_side() {
    let mut part = Part::new();
    let shape = json!({ "shape": "circle", "center": [0, 0, 0], "diameter": 20 });
    part.call("sketch", json!({ "plane": "top", "shapes": [shape] }));
    part.call("extrude", json!({ "sketch": "Sketch1", "depth": 30, "flip": false }));
    let doc = &part.0.doc;
    let faces: std::collections::BTreeSet<u32> =
        doc.meshes.values().flat_map(|m| m.face_picks.iter().copied()).collect();
    for from in [1.0, -1.0] {
        let (eye, along) = (glam::vec3(100.0 * from, 0.5, 10.0), glam::vec3(-from, 0.0, 0.0));
        let hits: Vec<_> = faces.iter().filter_map(|f| hit_point(doc, Picked::Face(*f), eye, along)).collect();
        assert_eq!(hits.len(), 1, "only the round face is on the line");
        assert!((hits[0].x - 10.0 * from).abs() < 0.05, "{:?}", hits[0]);
    }
}

#[test]
fn inches_and_feet_are_what_the_standard_says() {
    use soliddraft_app::state::DisplayUnit;
    let size = |unit: DisplayUnit| unit.mm_per_unit();
    assert_eq!((size(DisplayUnit::In), size(DisplayUnit::Ft), size(DisplayUnit::Cm)), (25.4, 304.8, 10.0));
}

/// Two faces that nearly look the same way are laid the same way; two that look at each other meet.
#[test]
fn a_mate_does_not_turn_a_part_over() {
    use soliddraft_assembly::{Alignment, PairMate, PickKind, Reference, nearest_alignment};
    let face = |y: f64, z: f64| Reference {
        kind: PickKind::Plane,
        direction: Some(glam::dvec3(0.0, y, z)),
        at: glam::DVec3::ZERO,
        face: true,
        outward: Some(true),
    };
    let up = face(0.0, 1.0);
    assert_eq!(nearest_alignment(PairMate::Coincident, &up, &face(0.6, 0.8)), Alignment::Aligned);
    assert_eq!(nearest_alignment(PairMate::Coincident, &up, &face(0.6, -0.8)), Alignment::Opposed);
}
