//! Phase 6 command cases. Dimensions and profiles follow the linked kernel evidence.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Command, Document, EndKind, ExtrudeParams, FeatureKind, FeatureStatus};
use soliddraft_app::geometry_message::for_user;
use soliddraft_app::import::{Preview, Review, commit};
use soliddraft_assistant::{Caller, ToolHost, ToolOutput};
use soliddraft_kernel_api::{BodyAccuracy, BodyKind, FaceId, ShapeEdit, SurfaceKind};

fn blank() -> Document {
    Document::new("Shapes", soliddraft_app::startup::kernel())
}

fn invoke(doc: &mut Document, verb: &str, input: Value) -> ToolOutput {
    CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None }.call(
        verb,
        input,
        &Caller::Mcp { client: "shape cases".into() },
    )
}

fn apply(doc: &mut Document, verb: &str, input: Value) {
    let answer = invoke(doc, verb, input);
    assert!(!answer.is_error, "{verb}: {}", answer.content);
    let reply: Value = serde_json::from_str(&answer.content).unwrap();
    assert_eq!(reply["status"], "applied", "{verb}: {reply}");
}

fn refused(doc: &mut Document, verb: &str, input: Value, message: &str) {
    let before = doc.model().part_json();
    let answer = invoke(doc, verb, input);
    assert!(answer.is_error && answer.content.contains(message), "{verb}: {}", answer.content);
    assert!(!answer.content.contains("features.") && !answer.content.contains("Catallax"), "{}", answer.content);
    assert_eq!(doc.model().part_json(), before);
}

fn rectangle(doc: &mut Document, width: f64, height: f64, centre: [f64; 3]) {
    apply(
        doc,
        "sketch",
        json!({"plane":"top","offset":centre[2],"shapes":[
        {"shape":"rectangle","center":centre,"width":width,"height":height}]}),
    );
}

fn extrude(doc: &mut Document, depth: f64) {
    let name = doc.features.last().unwrap().name.clone();
    apply(doc, "extrude", json!({"sketch":name,"depth":depth,"flip":false}));
}

fn checked(doc: &Document, kind: BodyKind) -> BodyAccuracy {
    let body = doc.display_body().expect("the edit must reach the viewport");
    let kernel = doc.kernel();
    let check = kernel.validate(body).unwrap();
    assert!(check.valid, "{:?}", check.issues);
    assert_eq!(check.kind, kind);
    let topology = kernel.topology(body).unwrap();
    assert_eq!(topology.kind, kind);
    assert!(!topology.faces.is_empty());
    kernel.body_accuracy(body).unwrap()
}

#[test]
fn profile_sweeps_and_screw_motion() {
    for (plane, centre, start, segments, fitted) in [
        (
            "top",
            [0, 0, 0],
            [0, 0, 0],
            json!([
            {"kind":"line","to":[0,0,4]},
            {"kind":"arc","centre":[0,5,4],"axis":[-1,0,0],"turn":"quarter"},
            {"kind":"line","to":[0,9,9]}]),
            false,
        ),
        (
            "front",
            [8, 0, 0],
            [8, 0, 0],
            json!([
            {"kind":"helix","centre":[0,0,0],"axis":[0,0,1],"angle":720,"rise":3}]),
            true,
        ),
    ] {
        let mut doc = blank();
        apply(
            &mut doc,
            "sketch",
            json!({"plane":plane,"shapes":[{"shape":"circle","center":centre,"diameter":if fitted {1} else {2}}]}),
        );
        apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":start,"segments":segments}));
        assert_eq!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), fitted);
    }
}

#[test]
fn spline_sketch_sweeps_as_a_closed_profile() {
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"top","operations":[
            {"tool":"add","kind":{"type":"spline","mode":"control","points":[
                {"u":0,"v":0},{"u":1,"v":2},{"u":3,"v":2},{"u":4,"v":0}]},"construction":false},
            {"tool":"add","kind":{"type":"line","a":{"u":4,"v":0},"b":{"u":0,"v":0}},"construction":false}
        ]}),
    );
    apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":[0,0,0],"end":[0,0,3]}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
}

/// A quadratic spline guide through `via`, as Catallax's guided loft cases draw them.
fn arch(from: [f64; 3], via: [f64; 3], to: [f64; 3]) -> Value {
    json!({"start":from,"segments":[{"kind":"spline","degree":2,"control_points":[from,via,to],
        "weights":[1,1,1],"knots":[0,0,0,1,1,1]}]})
}

fn volume(doc: &Document) -> f64 {
    doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark()
}

/// ROADMAP 6.8: the agreed lofts build with and without guide rails. These are Catallax's
/// guided loft cases: a straight rail through corresponding corners of similar squares
/// gives the frustum, and arched rails swell the sides of a square loft to 72 mm³ where
/// the plain prism holds 40. A guided loft is fitted; without rails it is exact again.
#[test]
fn loft_rail_edit_preserves_the_unguided_path() {
    let mut doc = blank();
    for (size, z) in [(2.0, 0.0), (4.0, 10.0)] {
        rectangle(&mut doc, size, size, [0.0, 0.0, z]);
    }
    let profiles = ["Sketch1", "Sketch2"];
    apply(&mut doc, "loft", json!({"profiles":profiles}));
    let before = volume(&doc);
    assert!((before - 280.0 / 3.0).abs() < 1e-7, "the plain frustum: {before}");
    let rail = json!({"start":[1,-1,0],"end":[2,-2,10]});
    for (rails, guided) in [(json!([rail]), true), (json!([]), false)] {
        apply(&mut doc, "edit_loft", json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":rails}));
        assert_eq!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), guided);
        assert!((volume(&doc) - before).abs() < if guided { 0.05 } else { 1e-9 });
    }

    // Equal squares: the plain loft is the prism, and arched rails swell it.
    let mut doc = blank();
    for z in [0.0, 10.0] {
        rectangle(&mut doc, 2.0, 2.0, [0.0, 0.0, z]);
    }
    apply(&mut doc, "loft", json!({"profiles":profiles}));
    assert!((volume(&doc) - 40.0).abs() < 1e-7, "the plain prism: {}", volume(&doc));
    let one = json!([arch([1.0, -1.0, 0.0], [2.0, -2.0, 2.0], [1.0, -1.0, 10.0])]);
    apply(&mut doc, "edit_loft", json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":one}));
    assert!((volume(&doc) - 72.0).abs() < 0.2, "one arched rail: {}", volume(&doc));
    let two = json!([
        arch([1.0, -1.0, 0.0], [2.0, -2.0, 5.0], [1.0, -1.0, 10.0]),
        arch([-1.0, 1.0, 0.0], [-2.0, 2.0, 5.0], [-1.0, 1.0, 10.0]),
    ]);
    apply(&mut doc, "edit_loft", json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":two}));
    assert!((volume(&doc) - 72.0).abs() < 0.2, "two arched rails: {}", volume(&doc));
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    let path = std::env::temp_dir().join(format!("guided-loft-{}.dwprt", std::process::id()));
    assert!(!invoke(&mut doc, "save", json!({"path":path})).is_error);
    let mut reopened = blank();
    assert!(!invoke(&mut reopened, "open", json!({"path":path})).is_error);
    assert_eq!(doc.features[2].kind, reopened.features[2].kind);
    assert!((volume(&reopened) - volume(&doc)).abs() < 1e-9);
    std::fs::remove_file(path).unwrap();
}

/// ROADMAP 6.8, Catallax's agreed guided loft list (P16): three to sixteen guides warp
/// each station. Four guides up the corners of two equal squares bulge through
/// (±1.5, ±1.5, 5) and swell the 40 mm³ prism to 72 (case 8). Three straight guides up a
/// column of three squares keep the 16000 mm³ prism (case 10). Seventeen guides, and two
/// from one corner, are refused in plain words and leave the part as it was.
#[test]
fn three_or_more_guides_warp_each_station() {
    let mut doc = blank();
    for z in [0.0, 10.0] {
        rectangle(&mut doc, 2.0, 2.0, [0.0, 0.0, z]);
    }
    let profiles = ["Sketch1", "Sketch2"];
    let corners = [[1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0]];
    let four: Vec<Value> =
        corners.iter().map(|&[x, y]| arch([x, y, 0.0], [2.0 * x, 2.0 * y, 5.0], [x, y, 10.0])).collect();
    apply(&mut doc, "loft", json!({"profiles":profiles,"rails":four}));
    assert!((volume(&doc) - 72.0).abs() < 0.2, "four arched guides: {}", volume(&doc));
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    let straight = |[x, y]: [f64; 2]| json!({"start":[x, y, 0.0],"end":[x, y, 10.0]});
    let seventeen: Vec<Value> = (0..17).map(|_| straight([1.0, -1.0])).collect();
    let edit = |rails: Value| json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":rails});
    refused(&mut doc, "edit_loft", edit(json!(seventeen)), "Use sixteen guides or fewer");
    let twins = json!([straight([1.0, -1.0]), straight([1.0, -1.0]), straight([-1.0, 1.0])]);
    refused(&mut doc, "edit_loft", edit(twins), "Start each guide at a different point");

    let mut doc = blank();
    for z in [0.0, 20.0, 40.0] {
        rectangle(&mut doc, 20.0, 20.0, [0.0, 0.0, z]);
    }
    let column = |[x, y]: [f64; 2]| json!({"start":[x, y, 0.0],"end":[x, y, 40.0]});
    let three = json!([column([10.0, -10.0]), column([10.0, 10.0]), column([-10.0, 10.0])]);
    apply(&mut doc, "loft", json!({"profiles":["Sketch1","Sketch2","Sketch3"],"rails":three}));
    assert!((volume(&doc) - 16000.0).abs() < 1.0, "three guides up a column: {}", volume(&doc));
    let reopened = saved_and_reopened(&mut doc, "three-guides");
    assert_eq!(doc.features.last().unwrap().kind, reopened.features.last().unwrap().kind);
    assert!((volume(&reopened) - volume(&doc)).abs() < 1e-9);
}

/// ROADMAP 6.8: ellipses loft like circles. Similar ellipses, 8 by 4 mm at z = 0 and
/// 4 by 2 mm at z = 10, make the frustum of an elliptic cone, 140π/3 mm³.
#[test]
fn ellipses_loft_into_an_elliptic_frustum() {
    let mut doc = blank();
    for (offset, a, b) in [(0.0, 4.0, 2.0), (10.0, 2.0, 1.0)] {
        apply(
            &mut doc,
            "sketch_geometry",
            json!({"plane":"top","offset":offset,"operations":[{"tool":"add","kind":{"type":"ellipse",
                "center":{"u":0,"v":0},"major":{"u":a,"v":0},"minor":{"u":0,"v":b}},"construction":false}]}),
        );
    }
    apply(&mut doc, "loft", json!({"profiles":["Sketch1","Sketch2"]}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    let frustum = 140.0 * std::f64::consts::PI / 3.0;
    assert!((volume(&doc) - frustum).abs() < 1e-6 * frustum, "{} != {frustum}", volume(&doc));
}

/// ROADMAP 6.9, Catallax's P17 sector cut: a wall revolved from the (r, z) section below
/// has an exit cone z = 18 - r, 3 mm above the cone under it, for r from 6 to 13. An
/// annular sector between radii 10 and 12.5, on the rays through (±3, -4), cut up from
/// z = -10 to the exit cone removes 3 mm of wall under the whole sector. Its corners are
/// exact binary fractions, as Catallax's sector cases are exact rationals.
#[test]
fn a_sector_cut_up_to_a_revolved_cone_removes_the_wall_under_it() {
    let section = [
        [17.0, -10.0],
        [17.0, 7.0],
        [13.0, 7.0],
        [13.0, 5.0],
        [6.0, 12.0],
        [6.0, 14.0],
        [3.0, 14.0],
        [3.0, 10.0],
        [5.0, 10.0],
        [15.0, 0.0],
        [15.0, -10.0],
    ];
    let mut doc = blank();
    let lines: Vec<Value> = (0..section.len())
        .map(|i| {
            let ([a, b], [c, d]) = (section[i], section[(i + 1) % section.len()]);
            json!({"tool":"add","kind":{"type":"line","a":{"u":a,"v":b},"b":{"u":c,"v":d}},"construction":false})
        })
        .collect();
    apply(&mut doc, "sketch_geometry", json!({"plane":"front","operations":lines}));
    apply(
        &mut doc,
        "revolve",
        json!({"sketch":"Sketch1","axis_origin":[0,0,0],"axis_direction":[0,0,1],"angle_deg":360}),
    );
    // Pappus: 2π times the section's first moment about the axis.
    let moment: f64 = (0..section.len())
        .map(|i| {
            let ([r0, z0], [r1, z1]) = (section[i], section[(i + 1) % section.len()]);
            (r0 + r1) * (r0 * z1 - r1 * z0) / 6.0
        })
        .sum();
    let wall = 2.0 * std::f64::consts::PI * moment.abs();
    assert!((volume(&doc) - wall).abs() < 1e-6 * wall, "{} != {wall}", volume(&doc));

    let body = doc.display_body().unwrap();
    let exit = doc
        .kernel()
        .topology(body)
        .unwrap()
        .faces
        .into_iter()
        .find(|face| face.surface == SurfaceKind::Cone && (face.bbox.max.x - 13.0).abs() < 0.1)
        .expect("the exit cone")
        .id;
    let exit = doc.faces.iter().find(|face| face.id == exit).unwrap();
    let exit = format!("{} · {}", doc.feature(exit.feature).unwrap().name, exit.label);
    let (inner, outer) = ([6.0, -8.0], [7.5, -10.0]);
    let at = |[u, v]: [f64; 2]| json!({"u":u,"v":v});
    let add = |kind: Value| json!({"tool":"add","kind":kind,"construction":false});
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"top","offset":-10,"operations":[
            add(json!({"type":"arc","center":at([0.0, 0.0]),"start":at([-outer[0], outer[1]]),"end":at(outer)})),
            add(json!({"type":"line","a":at(outer),"b":at(inner)})),
            add(json!({"type":"arc","center":at([0.0, 0.0]),"start":at([-inner[0], inner[1]]),"end":at(inner)})),
            add(json!({"type":"line","a":at([-inner[0], inner[1]]),"b":at([-outer[0], outer[1]])})),
        ]}),
    );
    apply(&mut doc, "cut", json!({"sketch":"Sketch2","through_all":false,"depth":1,"flip":true,"up_to_face":exit}));
    let theta = 2.0 * (3.0_f64 / 4.0).atan();
    let removed = 3.0 * theta / 2.0 * (12.5 * 12.5 - 10.0 * 10.0);
    assert!((volume(&doc) - (wall - removed)).abs() < 1e-6 * wall, "{} != {}", volume(&doc), wall - removed);
}

#[test]
fn extent_and_taper_examples() {
    for angle in [-45, 45] {
        let mut doc = blank();
        apply(
            &mut doc,
            "sketch",
            json!({"plane":"top","shapes":[
            {"shape":"rectangle","center":[20,15,0],"width":40,"height":30},
            {"shape":"circle","center":[20,15,0],"diameter":10}]}),
        );
        apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":2,"flip":false,"taper":angle}));
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
        let volume = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
        assert_eq!(volume < 2.0 * (1200.0 - 25.0 * std::f64::consts::PI), angle > 0);
    }
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":20}]}));
    extrude(&mut doc, 10.0);
    let face = doc.faces.iter().find(|face| face.surface == SurfaceKind::Cylinder).unwrap();
    let stop = format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label);
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"front","shapes":[{"shape":"rectangle","center":[0,0,5],"width":2,"height":2}]}),
    );
    apply(&mut doc, "cut", json!({"sketch":"Sketch2","depth":1,"flip":false,"through_all":false,"up_to_face":stop}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
}

/// A sketch on the Top plane from these lines, counter-clockwise arcs, circles and ellipses.
fn outline(doc: &mut Document, kinds: Vec<Value>) -> String {
    let operations: Vec<Value> =
        kinds.into_iter().map(|kind| json!({"tool":"add","kind":kind,"construction":false})).collect();
    apply(doc, "sketch_geometry", json!({"plane":"top","operations":operations}));
    doc.features.last().unwrap().name.clone()
}

fn uv([u, v]: [f64; 2]) -> Value {
    json!({"u":u,"v":v})
}

fn segment(a: [f64; 2], b: [f64; 2]) -> Value {
    json!({"type":"line","a":uv(a),"b":uv(b)})
}

fn arc(center: [f64; 2], start: [f64; 2], end: [f64; 2]) -> Value {
    json!({"type":"arc","center":uv(center),"start":uv(start),"end":uv(end)})
}

/// Simpson's rule on `n` panels.
fn simpson(f: impl Fn(f64) -> f64, a: f64, b: f64, n: usize) -> f64 {
    let h = (b - a) / n as f64;
    let mut sum = f(a) + f(b);
    for i in 1..n {
        sum += f(a + i as f64 * h) * if i % 2 == 1 { 4.0 } else { 2.0 };
    }
    sum * h / 3.0
}

fn tangent(degrees: f64) -> f64 {
    degrees.to_radians().tan()
}

/// Sets an extrusion's sharp taper through its form, as the Taper field does.
fn taper_to(doc: &mut Document, name: &str, degrees: f64) {
    let id = doc.features.iter().find(|f| f.name == name).unwrap().id;
    let Some(FeatureKind::Extrude(mut params)) = doc.feature(id).map(|f| f.kind.clone()) else {
        panic!("{name} is not an extrusion")
    };
    params.choices.taper = Some(degrees);
    doc.apply_form(Command::EditExtrude { id, params }).unwrap();
}

/// Checks an exact tapered body's volume against `expected`.
fn exact_taper(doc: &Document, expected: f64, case: &str) {
    assert_eq!(checked(doc, BodyKind::Solid), BodyAccuracy::Exact, "{case}");
    assert!((volume(doc) - expected).abs() < 1e-6, "{case}: {} != {expected}", volume(doc));
}

/// Catallax's agreed T1 slot, 10 by 4: two lines and two half circles of radius 2.
fn slot() -> Vec<Value> {
    vec![
        segment([-3.0, -2.0], [3.0, -2.0]),
        arc([3.0, 0.0], [3.0, -2.0], [3.0, 2.0]),
        segment([3.0, 2.0], [-3.0, 2.0]),
        arc([-3.0, 0.0], [-3.0, 2.0], [-3.0, -2.0]),
    ]
}

/// At height z the slot keeps its straight length 6 and its half circles have radius
/// 2 - z tan(angle).
fn slot_volume(depth: f64, degrees: f64) -> f64 {
    simpson(
        |z| {
            let r = 2.0 - z * tangent(degrees);
            12.0 * r + std::f64::consts::PI * r * r
        },
        0.0,
        depth,
        4000,
    )
}

/// ROADMAP 6.9, Catallax's agreed taper T1: a slot's lines taper to planes and its half
/// circles to cones of the draft angle, and the agreed edits of angle, depth and direction
/// rebuild it. Each volume is a Simpson rule of the exact section area.
#[test]
fn the_agreed_slot_tapers_exactly_and_edits() {
    let mut doc = blank();
    let sketch = outline(&mut doc, slot());
    apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":5}));
    exact_taper(&doc, slot_volume(10.0, 5.0), "T1");
    taper_to(&mut doc, "Boss-Extrude1", 3.0);
    exact_taper(&doc, slot_volume(10.0, 3.0), "T1 at 3 degrees");
    taper_to(&mut doc, "Boss-Extrude1", 5.0);
    apply(&mut doc, "edit_extrude", json!({"feature":"Boss-Extrude1","depth":6,"flip":false}));
    exact_taper(&doc, slot_volume(6.0, 5.0), "T1 6 deep");
    apply(&mut doc, "edit_extrude", json!({"feature":"Boss-Extrude1","depth":10,"flip":true}));
    exact_taper(&doc, slot_volume(10.0, 5.0), "T1 the other way");
    let reopened = saved_and_reopened(&mut doc, "tapered-slot");
    assert!((volume(&reopened) - volume(&doc)).abs() < 1e-9);
}

/// T4: the same slot tapered outward.
#[test]
fn the_agreed_slot_tapers_outward() {
    let mut doc = blank();
    let sketch = outline(&mut doc, slot());
    apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":-5}));
    exact_taper(&doc, slot_volume(10.0, -5.0), "T4");
}

/// T2: a D of radius 5 meets its diameter at two sharp corners, whose seams are the
/// exact curves where the drafted plane and cone meet. At height z the flat moves to
/// y = d and the round to radius 5 - d, d = z tan(angle).
#[test]
fn the_agreed_d_shape_tapers_to_sharp_corners() {
    for degrees in [5.0, -5.0] {
        let mut doc = blank();
        let sketch =
            outline(&mut doc, vec![segment([-5.0, 0.0], [5.0, 0.0]), arc([0.0, 0.0], [5.0, 0.0], [-5.0, 0.0])]);
        apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":degrees}));
        let section = |z: f64| {
            let d = z * tangent(degrees);
            let r = 5.0 - d;
            r * r * (d / r).acos() - d * (r * r - d * d).sqrt()
        };
        exact_taper(&doc, simpson(section, 0.0, 10.0, 4000), &format!("T2 at {degrees} degrees"));
    }
}

/// T3: a rounded rectangle 20 by 12 with corners of radius 3 and a hole of diameter 6
/// that widens as the outside narrows.
#[test]
fn the_agreed_rounded_rectangle_tapers_with_its_hole() {
    for degrees in [5.0, -5.0] {
        let mut doc = blank();
        let sketch = outline(
            &mut doc,
            vec![
                segment([-7.0, -6.0], [7.0, -6.0]),
                arc([7.0, -3.0], [7.0, -6.0], [10.0, -3.0]),
                segment([10.0, -3.0], [10.0, 3.0]),
                arc([7.0, 3.0], [10.0, 3.0], [7.0, 6.0]),
                segment([7.0, 6.0], [-7.0, 6.0]),
                arc([-7.0, 3.0], [-7.0, 6.0], [-10.0, 3.0]),
                segment([-10.0, 3.0], [-10.0, -3.0]),
                arc([-7.0, -3.0], [-10.0, -3.0], [-7.0, -6.0]),
                json!({"type":"circle","center":uv([0.0, 0.0]),"radius":3}),
            ],
        );
        apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":degrees}));
        let section = |z: f64| {
            let d = z * tangent(degrees);
            let (a, b, round, hole) = (10.0 - d, 6.0 - d, 3.0 - d, 3.0 + d);
            4.0 * a * b - (4.0 - std::f64::consts::PI) * round * round - std::f64::consts::PI * hole * hole
        };
        exact_taper(&doc, simpson(section, 0.0, 10.0, 4000), &format!("T3 at {degrees} degrees"));
    }
}

/// The area of the region under the cubic arch from (0, 0) over controls (0, 4) and
/// (4, 4) to (4, 0), closed by its base, with every wall moved in by `d` (out for a
/// negative `d`) and sharp corners kept: the region is convex, so that is the
/// intersection of its supporting half-planes moved in by `d`, here clipped from a box
/// at 4000 points along the arch.
fn arch_section(d: f64) -> f64 {
    let arch = |u: f64| {
        let p = [[0.0, 0.0], [0.0, 4.0], [4.0, 4.0], [4.0, 0.0]];
        let s = 1.0 - u;
        let b = [s * s * s, 3.0 * s * s * u, 3.0 * s * u * u, u * u * u];
        let t = [3.0 * s * s, 6.0 * s * u, 3.0 * u * u];
        let point: [f64; 2] = [0, 1].map(|k| (0..4).map(|i| b[i] * p[i][k]).sum());
        let tangent: [f64; 2] = [0, 1].map(|k| (0..3).map(|i| t[i] * (p[i + 1][k] - p[i][k])).sum());
        (point, tangent)
    };
    let mut polygon: Vec<[f64; 2]> = vec![[-10.0, -10.0], [14.0, -10.0], [14.0, 14.0], [-10.0, 14.0]];
    let clip = |polygon: &mut Vec<[f64; 2]>, point: [f64; 2], inward: [f64; 2]| {
        let side = |q: &[f64; 2]| (q[0] - point[0]) * inward[0] + (q[1] - point[1]) * inward[1] - d;
        let mut kept = Vec::with_capacity(polygon.len() + 1);
        for i in 0..polygon.len() {
            let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
            let (sa, sb) = (side(&a), side(&b));
            if sa >= 0.0 {
                kept.push(a);
            }
            if (sa >= 0.0) != (sb >= 0.0) {
                let t = sa / (sa - sb);
                kept.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
        *polygon = kept;
    };
    clip(&mut polygon, [0.0, 0.0], [0.0, 1.0]);
    for i in 0..=4000 {
        let (point, tangent) = arch(i as f64 / 4000.0);
        let length = tangent[0].hypot(tangent[1]);
        // Going from (0, 0) over the top to (4, 0), the region is on the right.
        clip(&mut polygon, point, [tangent[1] / length, -tangent[0] / length]);
    }
    let mut area = 0.0;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        area += a[0] * b[1] - a[1] * b[0];
    }
    area.abs() / 2.0
}

/// ROADMAP 6.9, Catallax's agreed tapers T5 and T6: an ellipse or a Bézier curve has no
/// exact tapered wall, so each wall is fitted within the 0.01 mm tolerance and the body is
/// approximate. Its volume may differ from the true drafted solid's by that tolerance
/// times the wall area.
#[test]
fn the_agreed_tapers_of_an_ellipse_and_an_arch_build_within_the_tolerance() {
    let fitted = |doc: &Document, ideal: f64, wall: f64, case: &str| {
        assert!(matches!(checked(doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), "{case}");
        let allowed = 0.01 * wall;
        assert!((volume(doc) - ideal).abs() <= allowed, "{case}: {} != {ideal} within {allowed}", volume(doc));
    };
    // T5: a full ellipse 8 by 4. Moved in by d its area is A - P d + pi d^2 (Steiner),
    // while d stays below the least radius of curvature, 1.
    let perimeter =
        simpson(|t: f64| (16.0 * t.sin().powi(2) + 4.0 * t.cos().powi(2)).sqrt(), 0.0, std::f64::consts::TAU, 20_000);
    let mut doc = blank();
    let ellipse = json!({"type":"ellipse","center":uv([0.0, 0.0]),"major":uv([4.0, 0.0]),"minor":uv([0.0, 2.0])});
    let sketch = outline(&mut doc, vec![ellipse]);
    apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":5}));
    for (depth, degrees) in [(10.0, 5.0), (10.0, 3.0), (6.0, 5.0), (10.0, -5.0)] {
        taper_to(&mut doc, "Boss-Extrude1", degrees);
        apply(&mut doc, "edit_extrude", json!({"feature":"Boss-Extrude1","depth":depth,"flip":false}));
        let t = tangent(degrees);
        let pi = std::f64::consts::PI;
        let ideal = 8.0 * pi * depth - perimeter * t * depth * depth / 2.0 + pi * t * t * depth * depth * depth / 3.0;
        fitted(&doc, ideal, perimeter * depth * 1.01, &format!("T5 {depth} deep at {degrees} degrees"));
    }

    // T6: the cubic arch and its base line, meeting at two sharp corners.
    let arch_length = simpson(
        |u: f64| {
            let s = 1.0 - u;
            let (x, y) = (12.0 * s * u + 12.0 * u * u, 12.0 * s * s - 12.0 * u * u);
            x.hypot(y)
        },
        0.0,
        1.0,
        4000,
    );
    for degrees in [5.0, -5.0] {
        let mut doc = blank();
        let arch = json!({"type":"spline","mode":"control","points":[uv([0.0, 0.0]),uv([0.0, 4.0]),uv([4.0, 4.0]),uv([4.0, 0.0])]});
        let sketch = outline(&mut doc, vec![arch, segment([4.0, 0.0], [0.0, 0.0])]);
        apply(&mut doc, "extrude", json!({"sketch":sketch,"depth":10,"flip":false,"taper":degrees}));
        let ideal = simpson(|z| arch_section(z * tangent(degrees)), 0.0, 10.0, 200);
        fitted(&doc, ideal, (arch_length + 4.0) * 10.0 * 1.01, &format!("T6 at {degrees} degrees"));
    }
}

/// The integral of `f` over a rectangle by 48-point Gauss-Legendre quadrature each way.
fn integral(f: impl Fn(f64, f64) -> f64, [x0, x1]: [f64; 2], [y0, y1]: [f64; 2]) -> f64 {
    const N: usize = 48;
    let mut rule = Vec::with_capacity(N);
    for i in 0..N {
        let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (N as f64 + 0.5)).cos();
        let mut slope = 0.0;
        for _ in 0..100 {
            let (mut p0, mut p1) = (1.0, x);
            for k in 2..=N {
                let k = k as f64;
                (p0, p1) = (p1, ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k);
            }
            slope = N as f64 * (x * p1 - p0) / (x * x - 1.0);
            let step = p1 / slope;
            x -= step;
            if step.abs() < 1e-16 {
                break;
            }
        }
        rule.push((x, 2.0 / ((1.0 - x * x) * slope * slope)));
    }
    let (hx, cx) = ((x1 - x0) / 2.0, (x1 + x0) / 2.0);
    let (hy, cy) = ((y1 - y0) / 2.0, (y1 + y0) / 2.0);
    let mut sum = 0.0;
    for &(u, wu) in &rule {
        for &(v, wv) in &rule {
            sum += wu * wv * f(cx + hx * u, cy + hy * v);
        }
    }
    sum * hx * hy
}

/// ROADMAP 6.9: extrusions stop on the curved faces of the agreed analytic examples, and a
/// sharp taper runs through all, through the extrude and cut commands.
#[test]
fn extrusions_stop_on_curved_faces_and_tapers_run_through_all() {
    // A dome of radius 20, revolved from a quarter disc in the Front plane.
    let mut doc = blank();
    let point = |u: f64, v: f64| json!({"u":u,"v":v});
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"front","operations":[
            {"tool":"add","kind":{"type":"line","a":point(0.0, 20.0),"b":point(0.0, 0.0)},"construction":false},
            {"tool":"add","kind":{"type":"line","a":point(0.0, 0.0),"b":point(20.0, 0.0)},"construction":false},
            {"tool":"add","kind":{"type":"arc","center":point(0.0, 0.0),"start":point(20.0, 0.0),"end":point(0.0, 20.0)},
                "construction":false}
        ]}),
    );
    apply(
        &mut doc,
        "revolve",
        json!({"sketch":"Sketch1","axis_origin":[0,0,0],"axis_direction":[0,0,1],"angle_deg":360}),
    );
    let dome = volume(&doc);
    let face = doc.faces.iter().find(|face| face.surface == SurfaceKind::Sphere).unwrap();
    let stop = format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label);
    rectangle(&mut doc, 6.0, 6.0, [0.0, 5.0, 30.0]);
    apply(&mut doc, "extrude", json!({"sketch":"Sketch2","depth":1,"flip":true,"up_to_face":stop}));
    let gap = integral(|x, y| 30.0 - (400.0 - x * x - y * y).sqrt(), [-3.0, 3.0], [2.0, 8.0]);
    assert!((volume(&doc) - dome - gap).abs() < 1e-6 * dome, "{} is not {}", volume(&doc), dome + gap);
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);

    // A column from 20 mm down to the top of a ring's tube, where z = sqrt(100 - (r - 30)²).
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[30,0,0],"diameter":20}]}));
    apply(
        &mut doc,
        "revolve",
        json!({"sketch":"Sketch1","axis_origin":[0,0,0],"axis_direction":[0,0,1],"angle_deg":360}),
    );
    let ring = volume(&doc);
    let face = doc.faces.iter().find(|face| face.surface == SurfaceKind::Torus).unwrap();
    let stop = format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label);
    rectangle(&mut doc, 2.0, 2.0, [0.0, 35.0, 20.0]);
    apply(&mut doc, "extrude", json!({"sketch":"Sketch2","depth":1,"flip":true,"up_to_face":stop}));
    let gap = integral(|x, y| 20.0 - (100.0 - (x.hypot(y) - 30.0).powi(2)).sqrt(), [-1.0, 1.0], [34.0, 36.0]);
    assert!((volume(&doc) - ring - gap).abs() < 1e-6 * ring, "{} is not {}", volume(&doc), ring + gap);
    checked(&doc, BodyKind::Solid);

    // A sharp taper of 45 degrees cut through all of a 20 mm block: a frustum from a
    // 50 mm square at the top to a 10 mm square at the bottom.
    let mut doc = blank();
    rectangle(&mut doc, 80.0, 80.0, [0.0, 0.0, 0.0]);
    extrude(&mut doc, 20.0);
    let block = volume(&doc);
    rectangle(&mut doc, 50.0, 50.0, [0.0, 0.0, 20.0]);
    apply(&mut doc, "cut", json!({"sketch":"Sketch2","depth":1,"flip":false,"through_all":true,"taper":45}));
    let frustum = 20.0 / 3.0 * (2500.0 + 100.0 + 500.0);
    assert!((block - volume(&doc) - frustum).abs() < 1e-6 * block, "{} removed", block - volume(&doc));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
}

/// The first face of the built body, other than a plane, whose box `pick` accepts.
fn curved_face(doc: &Document, pick: impl Fn(&soliddraft_kernel_api::Aabb) -> bool) -> FaceId {
    doc.kernel()
        .topology(doc.display_body().unwrap())
        .unwrap()
        .faces
        .into_iter()
        .find(|face| face.surface != SurfaceKind::Plane && pick(&face.bbox))
        .expect("the stop face")
        .id
}

/// Extrudes the last sketch up to `face`, against the sketch normal when `flip`, through the
/// extrude form's OK. With Merge result on, the new solid joins the body along the face, which
/// then holds `joined`, or is refused in plain words and the part stays as it was. With it off,
/// the new solid is a body of its own. Returns that body's volume.
fn post_up_to(doc: &mut Document, face: FaceId, flip: bool, joined: Option<f64>) -> f64 {
    let sketch = doc.features.last().unwrap().id;
    let end = EndKind::UpToFace(Some(doc.any_face_ref(face).expect("the face is named")));
    let params =
        |merge| ExtrudeParams { sketch: Some(sketch), depth: 1.0, flip, end: end.clone(), merge, ..Default::default() };
    let before = doc.model().geometry_hash();
    let join = doc.apply_form(Command::AddExtrude { params: params(true), via_assistant: false });
    if let Some(wanted) = joined {
        let id = join.unwrap().unwrap();
        assert_eq!(doc.feature(id).unwrap().status, FeatureStatus::Ok);
        let body = doc.display_body().unwrap();
        assert_eq!(doc.model().live_bodies().len(), 1, "the post joined the body");
        let volume = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((volume - wanted).abs() < 1e-4 * wanted, "joined: {volume} != {wanted}");
        doc.undo().unwrap();
    } else {
        let error = join.expect_err("joined");
        assert!(for_user(&error).contains("turn Merge result off"), "{error}");
    }
    assert_eq!(doc.model().geometry_hash(), before, "the join left a trace");
    let id = doc.apply_form(Command::AddExtrude { params: params(false), via_assistant: false }).unwrap().unwrap();
    assert_eq!(doc.feature(id).unwrap().status, FeatureStatus::Ok);
    let bodies = doc.model().live_bodies();
    assert_eq!(bodies.len(), 2, "the post is a body of its own");
    let check = doc.kernel().validate(bodies[1].1).unwrap();
    assert!(check.valid && check.kind == BodyKind::Solid, "{:?}", check.issues);
    doc.kernel().mass_properties(bodies[1].1).unwrap().volume.without_mark()
}

/// ROADMAP 6.9, the first agreed spline up-to example (P17): a round post runs down to the
/// roof of a Bézier extrusion. The quadratic from (0, 0) over (2, 4) to (4, 0) in the Front
/// plane, extruded 4, has the roof z = 2 - (x - 2)² / 2, and a unit circle about x = 2 from
/// z = 3 holds 9π/8 mm³ above it.
#[test]
fn an_extrusion_stops_on_a_bezier_extrusion_roof() {
    let point = |u: f64, v: f64| json!({"u":u,"v":v});
    let add = |kind: Value| json!({"tool":"add","kind":kind,"construction":false});
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"front","operations":[
            add(json!({"type":"spline","mode":"control","points":[point(0.0, 0.0),point(2.0, 4.0),point(4.0, 0.0)]})),
            add(json!({"type":"line","a":point(4.0, 0.0),"b":point(0.0, 0.0)})),
        ]}),
    );
    extrude(&mut doc, 4.0);
    let roof = curved_face(&doc, |_| true);
    let bbox = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
    let middle = (bbox.min.y + bbox.max.y) / 2.0;
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","offset":3,"shapes":[{"shape":"circle","center":[2,middle,3],"diameter":2}]}),
    );
    let expected = 9.0 * std::f64::consts::PI / 8.0;
    // Under the roof lie 4 x 2/3 x 4 x 2.
    let post = post_up_to(&mut doc, roof, true, Some(64.0 / 3.0 + expected));
    assert!((post - expected).abs() < 1e-4 * expected, "the post: {post} != {expected}");
    let reopened = saved_and_reopened(&mut doc, "spline-stop");
    let bodies = reopened.model().live_bodies();
    assert_eq!(bodies.len(), 2);
    assert!((reopened.kernel().mass_properties(bodies[1].1).unwrap().volume.without_mark() - post).abs() < 1e-9);
}

/// ROADMAP 6.9, the second agreed spline up-to example (P17): a 4 by 4 post from x = 30 runs
/// back to the side of a ruled loft from a 20 mm square at z = 0 to a diamond through
/// (±10, 0) and (0, ±10) at z = 20. With v = z / 20 the side meets the post at
/// x = 10 - 10uv, where u = (y + 10 - 10v) / (20 - 10v) for one of the two equal twists and
/// the same with -y for the other; the post is symmetric in y, so it holds the same volume
/// either way.
#[test]
fn an_extrusion_stops_on_a_twisted_loft_side() {
    let point = |u: f64, v: f64| json!({"u":u,"v":v});
    let add = |kind: Value| json!({"tool":"add","kind":kind,"construction":false});
    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [0.0, 0.0, 0.0]);
    let diamond = [[10.0, 0.0], [0.0, 10.0], [-10.0, 0.0], [0.0, -10.0]];
    let lines: Vec<Value> = (0..4)
        .map(|i| {
            let ([a, b], [c, d]) = (diamond[i], diamond[(i + 1) % 4]);
            add(json!({"type":"line","a":point(a, b),"b":point(c, d)}))
        })
        .collect();
    apply(&mut doc, "sketch_geometry", json!({"plane":"top","offset":20,"operations":lines}));
    apply(&mut doc, "loft", json!({"profiles":["Sketch1","Sketch2"],"shape":"ruled"}));
    // Each section blends the two loops linearly, so the prismoidal rule is exact: the middle
    // section is a 250 mm² quadrilateral.
    let loft = volume(&doc);
    let prismoid = 20.0 / 6.0 * (400.0 + 4.0 * 250.0 + 200.0);
    assert!((loft - prismoid).abs() < 1e-4 * prismoid, "the loft: {loft} != {prismoid}");
    let side = curved_face(&doc, |b| b.max.x > 9.9 && b.min.y < -9.9 && b.max.y > 9.9);
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"right","offset":30,"shapes":[{"shape":"rectangle","center":[30,0,10],"width":4,"height":4}]}),
    );
    let post = post_up_to(&mut doc, side, true, None);
    let hit = |y: f64, z: f64| {
        let v = z / 20.0;
        let u = (y + 10.0 - 10.0 * v) / (20.0 - 10.0 * v);
        10.0 - 10.0 * u * v
    };
    let expected = integral(|y, z| 30.0 - hit(y, z), [-2.0, 2.0], [8.0, 12.0]);
    // The post's end is a trimmed piece of the side, which has no proven measure. The post is
    // exact, but its volume is an estimate and says how far it may be off.
    let mass = doc.kernel().mass_properties(doc.model().live_bodies()[1].1).unwrap();
    let stated = mass.estimate().and_then(|estimate| estimate.volume_error).expect("an estimate");
    assert_eq!(
        (mass.volume.without_mark(), doc.kernel().body_accuracy(doc.model().live_bodies()[1].1)),
        (post, Ok(BodyAccuracy::Exact))
    );
    assert!((post - expected).abs() <= stated * expected && stated < 3e-3, "{post} != {expected} within {stated}");
}
#[test]
fn changing_the_retained_side_in_the_property_panel() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};

    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [0.0; 3]);
    extrude(&mut doc, 10.0);
    let mut state = AppState::new(doc);
    let edit = ShapeEdit::Split { point: [0.0, 0.0, 3.0], normal: [0.0, 0.0, 1.0], keep_above: true };
    state.editor = Some(FeatureEditor::new(None, EditorParams::Shape(edit), None));
    let mut install_fonts = true;
    let mut panel = Harness::builder().with_size(egui::vec2(450.0, 760.0)).build_ui_state(
        move |ui, state| {
            if install_fonts {
                install_fonts = false;
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
            } else {
                soliddraft_app::feature_panel::show(ui, state);
            }
        },
        state,
    );
    panel.run_steps(3);
    panel.get_by_label("Keep below").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::Split { keep_above: false, .. })
    ));
}

#[test]
fn split_then_imprint_rebuilds_with_the_same_tool() {
    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [10.0, 10.0, 0.0]);
    extrude(&mut doc, 10.0);
    apply(&mut doc, "split", json!({"point":[0,0,5],"normal":[0,0,1],"keep_above":true}));
    let target = doc.active_body;
    doc.new_body();
    let tool = doc.active_body;
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","offset":-10,"shapes":[{"shape":"circle","center":[10,10,-10],"diameter":6}]}),
    );
    extrude(&mut doc, 30.0);
    doc.select_body(target);
    apply(&mut doc, "imprint", json!({"tool_body":tool}));
    for (z, above) in [(5, true), (7, false)] {
        if !above {
            apply(&mut doc, "split", json!({"feature":"Split1","point":[0,0,z],"normal":[0,0,1],"keep_above":above}));
        }
        let body = doc.display_body().unwrap();
        assert_eq!(doc.kernel().topology(body).unwrap().faces.len(), 8);
        assert!(doc.model().live_bodies().iter().any(|(key, _)| *key == tool));
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    }
}

#[test]
fn bends_and_twists_go_through_the_feature_editor() {
    for (verb, size, y, depth, inputs) in [
        ("bend", [30.0, 2.0], 20.0, 20.0, json!({"point":[0,0,0],"axis":[0,0,1],"toward":[0,1,0],"radius":20})),
        ("twist", [10.0, 10.0], 0.0, 100.0, json!({"point":[0,0,0],"axis":[0,0,1],"angle":15,"length":100})),
    ] {
        let mut doc = blank();
        rectangle(&mut doc, size[0], size[1], [0.0, y, 0.0]);
        extrude(&mut doc, depth);
        let mut invalid = inputs.clone();
        invalid["axis"] = json!([0, 0, 0]);
        refused(&mut doc, verb, invalid, "nonzero direction");
        apply(&mut doc, verb, inputs);
        assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    }
}

#[test]
fn spline_sheet_extensions_and_signed_offsets() {
    let square = include_str!("data/surface-square.step");
    let sheet = square.replace("#9=PLANE('',#8);", "#36=CARTESIAN_POINT('',(0.,1.5,0.));
#37=CARTESIAN_POINT('',(1.,0.,0.));
#38=CARTESIAN_POINT('',(1.,1.5,0.1));
#39=CARTESIAN_POINT('',(1.,3.,0.));
#40=CARTESIAN_POINT('',(2.,1.5,0.));
#9=B_SPLINE_SURFACE_WITH_KNOTS('',2,2,((#1,#36,#4),(#37,#38,#39),(#2,#40,#3)),.UNSPECIFIED.,.F.,.F.,.U.,(3,3),(3,3),(0.,1.),(0.,1.),.UNSPECIFIED.);");
    let mut doc = blank();
    let source = Preview::from_bytes(&doc, "surface.step", sheet.into_bytes()).unwrap();
    commit(&mut doc, &source, &Review::default()).unwrap();
    refused(&mut doc, "extend_surface", json!({"along_v":false,"target":0.5}), "Choose a boundary");
    apply(&mut doc, "extend_surface", json!({"along_v":false,"target":1.25}));
    checked(&doc, BodyKind::Sheet);
    let size = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
    assert!(size.max.x > 2.0);
    doc.undo().unwrap();
    for distance in [-0.1, 0.1] {
        apply(&mut doc, "offset", json!({"distance":distance}));
        assert!(matches!(checked(&doc, BodyKind::Sheet), BodyAccuracy::Approximate { .. }));
        let bbox = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
        assert_eq!(bbox.min.z > 0.0, distance > 0.0);
        doc.undo().unwrap();
    }
}

/// A guide or a twist turns the profile along one line, arc or spline. Both save and reopen,
/// edit like any other sweep input, and leave a plain sweep exact.
#[test]
fn guided_and_twisted_sweeps_build_edit_and_reopen() {
    let mut doc = blank();
    rectangle(&mut doc, 4.0, 2.0, [0.0, 0.0, 0.0]);
    apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":[0,0,0],"end":[0,0,20]}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    let plain = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
    assert!((plain - 160.0).abs() < 1e-6, "{plain}");
    let sweep = |doc: &Document| match &doc.features[1].kind {
        soliddraft_app::document::FeatureKind::Sweep(s) => s.clone(),
        other => panic!("not a sweep: {other:?}"),
    };

    // A quarter twist keeps the section's area at every height, so the volume holds.
    apply(&mut doc, "edit_sweep", json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],"twist_deg":90}));
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    assert_eq!(sweep(&doc).twist_deg, 90.0);
    let twisted = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
    assert!((twisted - plain).abs() < 0.5, "{twisted}");
    let names: Vec<String> = doc.faces.iter().map(|face| face.label.clone()).collect();
    assert!(
        names.iter().any(|name| name.contains("Start")) && names.iter().any(|name| name.contains("End")),
        "{names:?}"
    );

    // A guide that leans a quarter turn round the path turns the profile with it.
    apply(
        &mut doc,
        "edit_sweep",
        json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],"twist_deg":0,
            "guide":{"start":[6,0,0],"end":[0,6,20]}}),
    );
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    let guided = sweep(&doc);
    assert_eq!((guided.twist_deg, guided.guide.as_ref().map(|g| g.segments.len())), (0.0, Some(1)));
    let topology = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    let top = topology.faces.iter().filter(|face| face.centroid.z > 19.99).count();
    assert!(top >= 1, "the end cap is at the top");

    // Saved and reopened, the guide and the twist come back and the part rebuilds the same.
    apply(&mut doc, "edit_sweep", json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],"twist_deg":-45}));
    let before = sweep(&doc);
    let bytes = doc.model().to_bytes().unwrap();
    let reopened = soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
    let Some(soliddraft_model::FeatureKind::Sweep(saved)) = reopened.features().get(1).map(|f| f.kind.clone()) else {
        panic!("the reopened part has its sweep");
    };
    assert_eq!(saved, before);
    assert_eq!(reopened.geometry_hash(), doc.model().geometry_hash());

    // Clearing both gives back the exact sweep.
    apply(
        &mut doc,
        "edit_sweep",
        json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],"twist_deg":0,"clear_guide":true}),
    );
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    assert_eq!(sweep(&doc), soliddraft_model::SweepFeature::along(sweep(&doc).sketch, sweep(&doc).path));
    let again = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
    assert!((again - plain).abs() < 1e-9);
}

/// What a guide or twist cannot follow says what to use instead, and the part stays as it was.
#[test]
fn turned_sweeps_that_cannot_build_yet_leave_the_part() {
    let mut doc = blank();
    rectangle(&mut doc, 4.0, 2.0, [0.0, 0.0, 0.0]);
    apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":[0,0,0],"end":[0,0,20]}));
    for input in [
        // Two pieces of path.
        json!({"feature":"Sweep1","start":[0,0,0],"twist_deg":30,
            "segments":[{"kind":"line","to":[0,0,10]},{"kind":"line","to":[0,0,20]}]}),
        // A guide of two pieces.
        json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],
            "guide":{"start":[6,0,0],"segments":[{"kind":"line","to":[6,0,10]},{"kind":"line","to":[6,0,20]}]}}),
    ] {
        refused(&mut doc, "edit_sweep", input, "use a single line, arc or spline");
    }
    refused(
        &mut doc,
        "edit_sweep",
        json!({"feature":"Sweep1","start":[0,0,0],"end":[0,0,20],"guide":{"start":[0,0,0],"end":[0,6,20]}}),
        "Start the guide away from the path",
    );
    let mut screw = blank();
    apply(&mut screw, "sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[8,0,0],"diameter":1}]}));
    apply(
        &mut screw,
        "sweep",
        json!({"sketch":"Sketch1","start":[8,0,0],
            "segments":[{"kind":"helix","centre":[0,0,0],"axis":[0,0,1],"angle":720,"rise":3}]}),
    );
    refused(
        &mut screw,
        "edit_sweep",
        json!({"feature":"Sweep1","start":[8,0,0],"twist_deg":10,
            "segments":[{"kind":"helix","centre":[0,0,0],"axis":[0,0,1],"angle":720,"rise":3}]}),
        "along one line, arc or spline",
    );
}

/// Catallax's P8 part through the app: a 50 x 50 x 4 plate, an R8 boss 20 high, an
/// eight-turn round thread on the boss and a five-turn spring rising from inside the plate.
/// The spring's rise is then edited from 15 to 17.5 mm, as in Catallax's P8 checkpoint edit,
/// and the edited part saves and reopens unchanged.
#[test]
fn p8_threaded_boss_and_spring_build_edit_and_reopen() {
    let mut doc = blank();
    rectangle(&mut doc, 50.0, 50.0, [0.0, 0.0, 0.0]);
    extrude(&mut doc, 4.0);
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","offset":4,"shapes":[{"shape":"circle","center":[0,0,4],"diameter":16}]}),
    );
    extrude(&mut doc, 20.0);
    let base = doc.kernel().topology(doc.display_body().unwrap()).unwrap().faces.len();
    let screw = |sketch: &str, centre: [f64; 3], radius: f64, turns: f64, rise: f64| {
        json!({"sketch":sketch,"start":[centre[0] + radius, 0, centre[2]],
            "segments":[{"kind":"helix","id":"turns","centre":centre,"axis":[0,0,1],"angle":turns * 360.0,"rise":rise}]})
    };
    let faces_of = |doc: &Document, name: &str| {
        let id = doc.features.iter().find(|feature| feature.name == name).expect("the feature is in the tree").id;
        doc.faces.iter().filter(|face| face.feature == id).count()
    };
    let all_built = |doc: &Document| doc.features.iter().all(|f| f.status == FeatureStatus::Ok);

    // The thread: a 1.2 mm round section centred on the boss wall, pitch 1.5 mm.
    apply(&mut doc, "sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[8,0,7],"diameter":1.2}]}));
    apply(&mut doc, "sweep", screw("Sketch3", [0.0, 0.0, 7.0], 8.0, 8.0, 12.0));
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    assert_eq!(doc.model().live_bodies().len(), 1, "the thread joins the boss");
    let threaded = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    assert!(threaded.faces.len() > base + 100, "the thread adds its wall patches: {}", threaded.faces.len());
    assert!(faces_of(&doc, "Sweep1") > 100, "the thread's patches name the sweep: {}", faces_of(&doc, "Sweep1"));
    assert!(faces_of(&doc, "Boss-Extrude2") >= 3, "the boss keeps its faces");

    // The spring: a 2 mm round section, five turns rising 15 mm from inside the plate.
    apply(&mut doc, "sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[17,0,2.5],"diameter":2}]}));
    apply(&mut doc, "sweep", screw("Sketch4", [0.0, 0.0, 2.5], 17.0, 5.0, 15.0));
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    assert!(all_built(&doc));
    assert_eq!(doc.model().live_bodies().len(), 1, "the spring joins the plate");
    let part = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    assert!(part.faces.len() > threaded.faces.len() + 100, "the spring adds its wall patches: {}", part.faces.len());
    assert!(faces_of(&doc, "Sweep2") > 100, "the spring's patches name the sweep: {}", faces_of(&doc, "Sweep2"));
    // The spring reaches 2.5 + 15 + 1 mm, so the boss top at 24 mm stays the highest point.
    assert!((part.bbox.max.z - 24.0).abs() < 0.05, "{:?}", part.bbox);

    // The checkpoint's edit: the spring's rise from 15 to 17.5 mm.
    let before = doc.model().geometry_hash();
    let mut edited = screw("Sketch4", [0.0, 0.0, 2.5], 17.0, 5.0, 17.5);
    edited.as_object_mut().unwrap().remove("sketch");
    edited["feature"] = json!("Sweep2");
    apply(&mut doc, "edit_sweep", edited);
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    assert!(all_built(&doc));
    assert_ne!(doc.model().geometry_hash(), before, "the edit changes the spring");

    let bytes = doc.model().to_bytes().unwrap();
    let reopened = soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap();
    assert_eq!(reopened.geometry_hash(), doc.model().geometry_hash());
}

/// Curved and spline profiles along 3D curves: a round profile twisted along a spline
/// path and one kept facing a guide along an arc build within the part's tolerance and
/// keep their start where the sketch lies. A spline-edged profile sweeps exactly along a
/// line; turned, it is refused.
#[test]
fn curved_and_spline_profiles_turn_along_spline_and_arc_paths() {
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":2}]}));
    apply(
        &mut doc,
        "sweep",
        json!({"sketch":"Sketch1","start":[0,0,0],"twist_deg":45,"segments":[{"kind":"spline","degree":3,
            "control_points":[[0,0,0],[2,0,10],[2,2,20],[0,2,30]],"weights":[1,1,1,1],"knots":[0,0,0,0,1,1,1,1]}]}),
    );
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    let topology = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    assert!(topology.bbox.min.z.abs() < 0.05 && (topology.bbox.max.z - 30.0).abs() < 1.1, "{:?}", topology.bbox);

    // A round profile on the front plane, kept facing a guide that runs 4 mm above the path
    // round the same quarter arc.
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[0,0,1],"diameter":2}]}));
    apply(
        &mut doc,
        "sweep",
        json!({"sketch":"Sketch1","start":[0,0,0],
            "segments":[{"kind":"arc","centre":[0,0,20],"axis":[1,0,0],"turn":"quarter"}],
            "guide":{"start":[0,0,4],"segments":[{"kind":"arc","centre":[0,0,20],"axis":[1,0,0],"turn":"quarter"}]}}),
    );
    assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    let topology = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    // The profile's points lie 18 to 20 mm from the arc's axis, so the quarter turn ends
    // with them at most 20 mm along Y and up to Z 20.
    assert!(
        (topology.bbox.max.y - 20.0).abs() < 0.05 && (topology.bbox.max.z - 20.0).abs() < 0.05,
        "{:?}",
        topology.bbox
    );

    // A profile with a spline edge sweeps exactly along a line.
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"front","operations":[
            {"tool":"add","kind":{"type":"spline","mode":"control","points":[
                {"u":-1,"v":0},{"u":-1,"v":1.5},{"u":1,"v":1.5},{"u":1,"v":0}]},"construction":false},
            {"tool":"add","kind":{"type":"line","a":{"u":1,"v":0},"b":{"u":-1,"v":0}},"construction":false}
        ]}),
    );
    apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":[0,0,0],"end":[0,20,0]}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    // Turned, its spline wall is refused.
    refused(&mut doc, "edit_sweep", json!({"feature":"Sweep1","start":[0,0,0],"end":[0,20,0],"twist_deg":30}), ", so ");
}

fn saved_and_reopened(doc: &mut Document, name: &str) -> Document {
    let path = std::env::temp_dir().join(format!("{name}-{}.dwprt", std::process::id()));
    assert!(!invoke(doc, "save", json!({"path":path})).is_error);
    let mut reopened = blank();
    assert!(!invoke(&mut reopened, "open", json!({"path":path})).is_error);
    std::fs::remove_file(path).unwrap();
    reopened
}

fn face_count(doc: &Document) -> usize {
    doc.kernel().topology(doc.display_body().unwrap()).unwrap().faces.len()
}

/// The full label of the face of `feature` whose label is `label`, or the first one
/// that is not a cap when `label` is empty.
fn face_label(doc: &Document, feature: &str, label: &str) -> String {
    let id = doc.features.iter().find(|f| f.name == feature).unwrap().id;
    let face = doc
        .faces
        .iter()
        .find(|f| f.feature == id && if label.is_empty() { !f.label.contains("cap") } else { f.label == label })
        .unwrap_or_else(|| panic!("{feature} has no face {label:?}"));
    format!("{feature} · {}", face.label)
}

/// ROADMAP 6.10: Catallax's agreed surface tool examples (P19) through the commands.
/// A1: an open line across a 20 by 20 by 10 block's top divides it where it lies, keeps
/// the volume and follows an edit; a cut that stops inside the face is refused. A line
/// projected along -z divides every face its sheet meets, or only the faces picked.
#[test]
fn a_path_imprints_where_it_lies_and_projects_onto_chosen_faces() {
    let block = || {
        let mut doc = blank();
        rectangle(&mut doc, 20.0, 20.0, [10.0, 10.0, 0.0]);
        extrude(&mut doc, 10.0);
        doc
    };
    let mut doc = block();
    apply(&mut doc, "imprint", json!({"path":{"start":[5,0,10],"end":[5,20,10]}}));
    assert_eq!(face_count(&doc), 7, "the top in two");
    assert!((volume(&doc) - 4000.0).abs() < 1e-6);
    let imprint = doc.features.last().unwrap().name.clone();
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":{"start":[12,0,10],"end":[5,20,10]}}));
    assert_eq!(face_count(&doc), 7);
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    refused(
        &mut doc,
        "imprint",
        json!({"path":{"start":[5,5,10],"end":[15,5,10]}}),
        "The imprint must close or reach the edge of the face",
    );

    let mut doc = block();
    let line = json!({"start":[-5,5,20],"end":[25,5,20]});
    apply(&mut doc, "imprint", json!({"path":line,"direction":[0,0,-1]}));
    assert_eq!(face_count(&doc), 10, "the top, the bottom and both ends in two");

    let mut doc = block();
    let top = face_label(&doc, "Boss-Extrude1", "End cap");
    refused(&mut doc, "imprint", json!({"path":line,"faces":[top]}), "direction");
    apply(&mut doc, "imprint", json!({"path":line,"direction":[0,0,-1],"faces":[top]}));
    assert_eq!(face_count(&doc), 7, "only the top in two");
    // An edit that leaves the faces out keeps the ones picked.
    let imprint = doc.features.last().unwrap().name.clone();
    let moved = json!({"start":[-5,12,20],"end":[25,8,20]});
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":moved,"direction":[0,0,-1]}));
    assert_eq!(face_count(&doc), 7);
    assert!((volume(&doc) - 4000.0).abs() < 1e-6);
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    let read = invoke(&mut doc, "feature", json!({"name":imprint}));
    let read: Value = serde_json::from_str(&read.content).unwrap();
    assert_eq!(read["type"], "imprint", "{read}");
    assert_eq!(read["picked_faces"], json!([top]), "{read}");
    let reopened = saved_and_reopened(&mut doc, "path-imprint");
    assert_eq!(reopened.features.last().unwrap().kind, doc.features.last().unwrap().kind);
    assert_eq!(face_count(&reopened), 7);

    // B1: a line projected across a round bar cuts its wall where the sheet meets it, on
    // both sides, and leaves the caps the sheet also crosses.
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":20}]}));
    extrude(&mut doc, 40.0);
    let wall = face_label(&doc, "Boss-Extrude1", "");
    apply(
        &mut doc,
        "imprint",
        json!({"path":{"start":[-3,20,-5],"end":[-3,20,45]},"direction":[0,-1,0],"faces":[wall]}),
    );
    assert_eq!(face_count(&doc), 4, "the wall in two");
    assert!((volume(&doc) - 4000.0 * std::f64::consts::PI).abs() < 1e-6);
}

/// ROADMAP 6.10, Catallax's C1: a block split by the sheet a half arc sweeps along z.
/// Above, the side the sheet's normal faces, is the part inside the circle; the two
/// sides sum to the block, and moving the arc follows the edit.
#[test]
fn a_block_splits_by_the_sheet_a_path_sweeps() {
    // Catallax's C1 paths: half arcs about (10, centre_y, 5), clockwise seen from above.
    let arc = |centre_y: f64, radius: f64| {
        json!({"start":[10.0 - radius,centre_y,5],"segments":[
            {"kind":"arc","centre":[10,centre_y,5],"axis":[0,0,-1],"turn":"half"}]})
    };
    // The block's part inside a circle that reaches y = 10 from below, times 10 mm.
    let inside = |centre_y: f64, radius: f64| {
        let half = 10.0_f64;
        10.0 * (half * (radius * radius - half * half).sqrt()
            + radius * radius * (half / radius).asin()
            + 2.0 * half * centre_y)
    };
    let mut sides = Vec::new();
    for keep_above in [true, false] {
        let mut doc = blank();
        rectangle(&mut doc, 20.0, 20.0, [10.0, 10.0, 0.0]);
        extrude(&mut doc, 10.0);
        apply(&mut doc, "split", json!({"path":arc(-5.0, 15.0),"direction":[0,0,1],"keep_above":keep_above}));
        assert_eq!(face_count(&doc), 6);
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
        sides.push(volume(&doc));
        if !keep_above {
            let split = doc.features.last().unwrap().name.clone();
            apply(
                &mut doc,
                "split",
                json!({"feature":split,"path":arc(-15.0, 25.0),"direction":[0,0,1],"keep_above":false}),
            );
            assert!((volume(&doc) - (4000.0 - inside(-15.0, 25.0))).abs() < 1e-6);
            let reopened = saved_and_reopened(&mut doc, "sheet-split");
            assert_eq!(reopened.features.last().unwrap().kind, doc.features.last().unwrap().kind);
            assert!((volume(&reopened) - volume(&doc)).abs() < 1e-9);
        }
    }
    assert!((sides[0] - inside(-5.0, 15.0)).abs() < 1e-6, "{} != {}", sides[0], inside(-5.0, 15.0));
    assert!((sides[0] + sides[1] - 4000.0).abs() < 1e-6);
    // A sheet that ends inside the body does not cut through and is refused.
    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [10.0, 10.0, 0.0]);
    extrude(&mut doc, 10.0);
    refused(
        &mut doc,
        "split",
        json!({"path":{"start":[-5,10,5],"end":[10,10,5]},"direction":[0,0,1],"keep_above":true}),
        "cuts all the way through",
    );
}

#[test]
fn split_and_imprint_switch_to_a_path_in_the_property_panel() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};

    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [0.0; 3]);
    extrude(&mut doc, 10.0);
    let mut state = AppState::new(doc);
    let edit = ShapeEdit::Split { point: [0.0, 0.0, 3.0], normal: [0.0, 0.0, 1.0], keep_above: true };
    state.editor = Some(FeatureEditor::new(None, EditorParams::Shape(edit), None));
    let mut install_fonts = true;
    let mut panel = Harness::builder().with_size(egui::vec2(450.0, 900.0)).build_ui_state(
        move |ui, state| {
            if install_fonts {
                install_fonts = false;
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
            } else {
                soliddraft_app::feature_panel::show(ui, state);
            }
        },
        state,
    );
    panel.run_steps(3);
    panel.get_by_label("Cut with a path").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::SplitBySheet { keep_above: true, direction: [0.0, 0.0, 1.0], .. })
    ));
    panel.get_by_label("Keep below").click();
    panel.run_steps(3);
    panel.get_by_label("Cut with a plane").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::Split { keep_above: false, .. })
    ));
    panel.state_mut().editor.as_mut().unwrap().params =
        EditorParams::Shape(ShapeEdit::Imprint { tool: panel.state().doc.active_body });
    panel.run_steps(3);
    panel.get_by_label("Imprint a path").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::ImprintPath { direction: Some(_), .. })
    ));
    panel.get_by_label("Project along a direction").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::ImprintPath { direction: None, .. })
    ));
}

/// A closed path of lines through `corners` and back to the first, as the `fill` verb takes it.
fn closed_lines(corners: &[[f64; 3]]) -> Value {
    let segments: Vec<Value> =
        corners[1..].iter().chain(&corners[..1]).map(|to| json!({"kind":"line","to":to})).collect();
    json!({"start":corners[0],"segments":segments})
}

/// The area of the bilinear patch through four corners, by a 400 by 400 midpoint rule on
/// the cross product of its partial derivatives.
fn bilinear_area([a, b, c, d]: [[f64; 3]; 4]) -> f64 {
    let n = 400;
    let mut sum = 0.0;
    for i in 0..n {
        for j in 0..n {
            let (u, v) = ((i as f64 + 0.5) / n as f64, (j as f64 + 0.5) / n as f64);
            let du: [f64; 3] = std::array::from_fn(|k| (1.0 - v) * (b[k] - a[k]) + v * (c[k] - d[k]));
            let dv: [f64; 3] = std::array::from_fn(|k| (1.0 - u) * (d[k] - a[k]) + u * (c[k] - b[k]));
            let cross = [du[1] * dv[2] - du[2] * dv[1], du[2] * dv[0] - du[0] * dv[2], du[0] * dv[1] - du[1] * dv[0]];
            sum += cross.iter().map(|x| x * x).sum::<f64>().sqrt();
        }
    }
    sum / (n * n) as f64
}

fn area(doc: &Document) -> f64 {
    doc.kernel().topology(doc.display_body().unwrap()).unwrap().faces.iter().map(|face| face.area).sum()
}

/// ROADMAP 6.10, Catallax's agreed fills F1 to F3 through the Fill command: each closed path
/// fills with a sheet of exact patches in a body of its own, and the agreed edits rebuild it.
#[test]
fn the_agreed_paths_fill_with_sheets_and_edit() {
    // F1: a twisted quad of four lines fills with one bilinear patch; the edit raises a corner.
    let quad = |z: f64| [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, z], [0.0, 10.0, 0.0]];
    let mut doc = blank();
    apply(&mut doc, "fill", json!({"path":closed_lines(&quad(5.0))}));
    assert_eq!(checked(&doc, BodyKind::Sheet), BodyAccuracy::Exact);
    assert_eq!(face_count(&doc), 1);
    for z in [5.0, 8.0] {
        if z != 5.0 {
            apply(&mut doc, "fill", json!({"feature":"Fill1","path":closed_lines(&quad(z))}));
        }
        let expected = bilinear_area(quad(z));
        assert!((area(&doc) - expected).abs() < 1e-4 * expected, "F1 at {z}: {} != {expected}", area(&doc));
    }
    let reopened = saved_and_reopened(&mut doc, "filled-quad");
    assert!((area(&reopened) - area(&doc)).abs() < 1e-9);

    // F2: three quarter circles of radius 10 that bound a sphere's octant fill with three
    // patches.
    let mut doc = blank();
    let quarter = |axis: [f64; 3]| json!({"kind":"arc","centre":[0,0,0],"axis":axis,"turn":"quarter"});
    let octant = [quarter([0.0, 0.0, 1.0]), quarter([1.0, 0.0, 0.0]), quarter([0.0, 1.0, 0.0])];
    apply(&mut doc, "fill", json!({"path":{"start":[10,0,0],"segments":octant}}));
    checked(&doc, BodyKind::Sheet);
    assert_eq!(face_count(&doc), 3);

    // F3: a non-planar pentagon of lines fills with five patches, one from each side; the
    // edit adds a sixth side.
    let mut doc = blank();
    let mut corners = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [13.0, 9.0, 4.0], [5.0, 15.0, 0.0], [-3.0, 9.0, 4.0]];
    apply(&mut doc, "fill", json!({"path":closed_lines(&corners)}));
    assert_eq!(face_count(&doc), 5);
    corners.rotate_left(1);
    corners.insert(0, [4.0, -4.0, 2.0]);
    apply(&mut doc, "fill", json!({"feature":"Fill1","path":closed_lines(&corners)}));
    assert_eq!(face_count(&doc), 6);
    checked(&doc, BodyKind::Sheet);

    // A path that stays open, or turns half a circle in one arc, is refused by name.
    let open = json!({"start":[0,0,0],"segments":[
        {"kind":"line","to":[10,0,0]},{"kind":"line","to":[10,10,0]},{"kind":"line","to":[0,10,0]}]});
    refused(&mut doc, "fill", json!({"path":open}), "end where it starts");
    let half = json!({"start":[10,0,0],"segments":[
        {"kind":"arc","centre":[0,0,0],"axis":[0,0,1],"turn":"half"},{"kind":"line","to":[0,-5,0]},
        {"kind":"line","to":[10,0,0]}]});
    refused(&mut doc, "fill", json!({"path":half}), "quarter turn");
}

/// F4: a box 10 by 20 by 30 with its top face left out and filled again keeps its six faces
/// and its volume, exactly.
#[test]
fn a_box_top_fills_again_and_keeps_its_volume() {
    let mut doc = blank();
    rectangle(&mut doc, 10.0, 20.0, [5.0, 10.0, 0.0]);
    extrude(&mut doc, 30.0);
    let top = face_label(&doc, "Boss-Extrude1", "End cap");
    apply(&mut doc, "fill", json!({"face":top}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    assert_eq!(face_count(&doc), 6);
    assert!((volume(&doc) - 6000.0).abs() < 1e-9, "{}", volume(&doc));
    refused(
        &mut doc,
        "fill",
        json!({"feature":"Fill1","path":closed_lines(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])}),
        "keeps its kind",
    );
}

/// A new Fill switches between a path and a face; a made one keeps its kind.
#[test]
fn fill_switches_between_a_path_and_a_face_in_the_property_panel() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};

    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [0.0; 3]);
    extrude(&mut doc, 10.0);
    apply(
        &mut doc,
        "fill",
        json!({"path":closed_lines(&[[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 2.0], [0.0, 10.0, 0.0]])}),
    );
    let made = doc.features.iter().find(|f| f.name == "Fill1").unwrap().id;
    let mut state = AppState::new(doc);
    let edit = ShapeEdit::Fill { path: closed_path() };
    state.editor = Some(FeatureEditor::new(None, EditorParams::Shape(edit), None));
    let mut install_fonts = true;
    let mut panel = Harness::builder().with_size(egui::vec2(450.0, 900.0)).build_ui_state(
        move |ui, state| {
            if install_fonts {
                install_fonts = false;
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
            } else {
                soliddraft_app::feature_panel::show(ui, state);
            }
        },
        state,
    );
    panel.run_steps(3);
    panel.get_by_label("Fill a face").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::FillFace { face: None })
    ));
    panel.get_by_label("Fill a path").click();
    panel.run_steps(3);
    assert!(matches!(panel.state().editor.as_ref().unwrap().params, EditorParams::Shape(ShapeEdit::Fill { .. })));

    // Editing a fill in the tree offers no switch.
    panel.state_mut().editor =
        Some(FeatureEditor::new(Some(made), EditorParams::Shape(ShapeEdit::Fill { path: closed_path() }), None));
    panel.run_steps(3);
    assert!(panel.query_by_label("Fill a face").is_none());
}

/// A closed square path in model coordinates.
fn closed_path() -> soliddraft_kernel_api::Sweep {
    let corners = [[10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 0.0]];
    soliddraft_kernel_api::Sweep {
        start: [0.0; 3],
        segments: corners
            .iter()
            .enumerate()
            .map(|(i, to)| soliddraft_kernel_api::PathSegment::Line {
                id: format!("side{i}"),
                to: *to,
                corner_axis: None,
            })
            .collect(),
        orientation: soliddraft_kernel_api::SweepOrientation::Fixed,
        offset: None,
    }
}

/// A rod of `radius` on the top plane, 40 long up the z axis.
fn rod(doc: &mut Document, radius: f64) -> String {
    let circle = json!({"shape":"circle","center":[0,0,0],"diameter":2.0 * radius});
    apply(doc, "sketch", json!({"plane":"top","shapes":[circle]}));
    extrude(doc, 40.0);
    face_label(doc, "Boss-Extrude1", "")
}

/// The last sketch's name.
fn last_sketch(doc: &Document) -> String {
    doc.features.last().unwrap().name.clone()
}

/// A fitted wrap: an approximate solid whose volume is within 0.01 mm of the true wrapped
/// solid's over `area`, the area of its fitted walls and cap.
fn wrapped(doc: &Document, ideal: f64, area: f64, case: &str) {
    assert!(matches!(checked(doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), "{case}");
    let allowed = 0.01 * area;
    assert!((volume(doc) - ideal).abs() <= allowed, "{case}: {} != {ideal} within {allowed}", volume(doc));
}

/// A rod 40 across with a rectangle 10 round it and 6 along it sketched on a plane that
/// touches it, and the names of the rod's wall and the sketch.
fn rod_and_label(doc: &mut Document) -> (String, String) {
    let wall = rod(doc, 20.0);
    let rectangle = json!({"shape":"rectangle","center":[20,0,20],"width":10,"height":6});
    apply(doc, "sketch", json!({"plane":"right","offset":20,"shapes":[rectangle]}));
    (wall, last_sketch(doc))
}

/// ROADMAP 6.10: Catallax's agreed wraps (W1 to W4). On a round face arc length becomes an
/// angle in radians, so the wrap is fitted within 0.01 mm. A region of area A raised or
/// sunk by h on a radius R adds or takes A h (1 + h / 2R) away from the axis and
/// A h (1 - h / 2R) toward it. W1: a rectangle 10 round a 40 mm rod and 6 along it,
/// scribed, which divides the wall and keeps the volume.
#[test]
fn the_agreed_rectangle_scribes_onto_a_rod() {
    let mut doc = blank();
    let (wall, sketch) = rod_and_label(&mut doc);
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":wall,"mode":"scribe"}));
    wrapped(&doc, std::f64::consts::PI * 400.0 * 40.0, 2.0 * 60.0 + 32.0, "W1 scribe");
    assert!(face_count(&doc) > 3, "the scribe divides the rod's wall");
}

/// W1 raised and sunk: a sketch across the rod's axis does not wrap onto it. The rectangle
/// embossed by 1, then edited to a deboss by 1 and an emboss by 2, and reopened. A scribe
/// takes no height.
#[test]
fn the_agreed_rectangle_embosses_and_debosses_onto_a_rod() {
    let rod = std::f64::consts::PI * 400.0 * 40.0;
    let mut doc = blank();
    let (wall, sketch) = rod_and_label(&mut doc);
    let across = json!({"shape":"rectangle","center":[0,15,10],"width":6,"height":4});
    apply(&mut doc, "sketch", json!({"plane":"top","offset":10,"shapes":[across]}));
    let across = last_sketch(&doc);
    refused(
        &mut doc,
        "wrap",
        json!({"sketch":across,"face":wall,"mode":"emboss","height":1}),
        "Sketch on a plane parallel to the flat face, or to the round face's axis",
    );
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":wall,"mode":"emboss","height":1}));
    wrapped(&doc, rod + 61.5, 2.0 * 60.0 + 32.0, "W1 emboss 1");
    for (mode, height, change) in [("deboss", 1.0, -58.5), ("emboss", 2.0, 126.0)] {
        let edit = json!({"feature":"Wrap1","sketch":sketch,"face":wall,"mode":mode,"height":height});
        apply(&mut doc, "wrap", edit);
        wrapped(&doc, rod + change, 2.0 * 60.0 + 32.0 * height, &format!("W1 {mode} {height}"));
    }
    let reopened = saved_and_reopened(&mut doc, "wrap-w1");
    wrapped(&reopened, rod + 126.0, 2.0 * 60.0 + 64.0, "W1 reopened");
    refused(
        &mut doc,
        "wrap",
        json!({"feature":"Wrap1","sketch":sketch,"face":wall,"mode":"scribe","height":1}),
        "A scribe has no",
    );
}

/// W2: a slot 12 round the rod and 4 along it, with half circle ends, embossed by 1.
#[test]
fn the_agreed_slot_embosses_onto_a_rod() {
    let pi = std::f64::consts::PI;
    let mut doc = blank();
    let wall = rod(&mut doc, 20.0);
    let slot = json!({"shape":"slot","start":[20,-4,20],"end":[20,4,20],"width":4});
    apply(&mut doc, "sketch", json!({"plane":"right","offset":20,"shapes":[slot]}));
    let sketch = last_sketch(&doc);
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":wall,"mode":"emboss","height":1}));
    let area = 32.0 + 4.0 * pi;
    wrapped(&doc, pi * 400.0 * 40.0 + area * 1.025, 2.0 * area + 30.0, "W2 slot");
}

/// W3: a parallelogram whose slanted sides wrap to helices, scribed and embossed by 1.
#[test]
fn the_agreed_parallelogram_wraps_with_helical_sides() {
    let rod_volume = std::f64::consts::PI * 400.0 * 40.0;
    let mut doc = blank();
    let wall = rod(&mut doc, 20.0);
    let corners = [[-5.0, 23.0], [3.0, 23.0], [5.0, 17.0], [-3.0, 17.0]];
    let sides: Vec<Value> = (0..4).map(|i| segment(corners[i], corners[(i + 1) % 4])).collect();
    let operations: Vec<Value> =
        sides.into_iter().map(|kind| json!({"tool":"add","kind":kind,"construction":false})).collect();
    apply(&mut doc, "sketch_geometry", json!({"plane":"right","offset":20,"operations":operations}));
    let sketch = last_sketch(&doc);
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":wall,"mode":"emboss","height":1}));
    wrapped(&doc, rod_volume + 48.0 * 1.025, 2.0 * 48.0 + 30.0, "W3 emboss 1");
    apply(&mut doc, "wrap", json!({"feature":"Wrap1","sketch":sketch,"face":wall,"mode":"scribe"}));
    wrapped(&doc, rod_volume, 2.0 * 48.0 + 30.0, "W3 scribe");
}

/// W4: a rectangle debossed by 1 into the wall of a 30 mm bore through a 50 mm tube. The
/// deboss runs away from the bore's axis, so it takes A h (1 + h / 2R).
#[test]
fn the_agreed_rectangle_debosses_inside_a_bore() {
    let pi = std::f64::consts::PI;
    let mut doc = blank();
    rod(&mut doc, 25.0);
    let bore = json!({"shape":"circle","center":[0,0,40],"diameter":30});
    apply(&mut doc, "sketch", json!({"plane":"top","offset":40,"shapes":[bore]}));
    let sketch = last_sketch(&doc);
    apply(&mut doc, "cut", json!({"sketch":sketch,"through_all":true,"depth":1,"flip":false}));
    let wall = face_label(&doc, "Cut-Extrude1", "");
    let rectangle = json!({"shape":"rectangle","center":[15,0,20],"width":10,"height":6});
    apply(&mut doc, "sketch", json!({"plane":"right","offset":15,"shapes":[rectangle]}));
    let sketch = last_sketch(&doc);
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":wall,"mode":"deboss","height":1}));
    let tube = pi * (625.0 - 225.0) * 40.0;
    wrapped(&doc, tube - 60.0 * (1.0 + 1.0 / 30.0), 2.0 * 60.0 + 32.0, "W4 bore");
}

/// On a flat face the wrap is exact: a rectangle 6 by 10 sketched 6 below a block's top
/// moves onto it and embosses by 1 or debosses by 2, and a scribe divides the top in two.
#[test]
fn a_wrap_onto_a_flat_face_is_exact() {
    let mut doc = blank();
    rectangle(&mut doc, 40.0, 40.0, [20.0, 20.0, 0.0]);
    extrude(&mut doc, 10.0);
    let top = face_label(&doc, "Boss-Extrude1", "End cap");
    rectangle(&mut doc, 6.0, 10.0, [20.0, 20.0, 4.0]);
    let sketch = last_sketch(&doc);
    apply(&mut doc, "wrap", json!({"sketch":sketch,"face":top,"mode":"emboss","height":1}));
    for (mode, height, ideal) in [("emboss", 1.0, 16060.0), ("deboss", 2.0, 15880.0)] {
        apply(&mut doc, "wrap", json!({"feature":"Wrap1","sketch":sketch,"face":top,"mode":mode,"height":height}));
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact, "{mode}");
        assert!((volume(&doc) - ideal).abs() < 1e-6, "{mode}: {}", volume(&doc));
    }
    apply(&mut doc, "wrap", json!({"feature":"Wrap1","sketch":sketch,"face":top,"mode":"scribe"}));
    assert!((volume(&doc) - 16000.0).abs() < 1e-6);
    assert_eq!(face_count(&doc), 7, "the scribe divides the top");
    let reopened = saved_and_reopened(&mut doc, "wrap-flat");
    assert_eq!(face_count(&reopened), 7);
}

/// A wrap's form offers emboss, deboss and scribe, and a scribe has no height to type.
#[test]
fn the_wrap_form_hides_the_height_of_a_scribe() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};

    let mut doc = blank();
    rectangle(&mut doc, 40.0, 40.0, [20.0, 20.0, 0.0]);
    extrude(&mut doc, 10.0);
    rectangle(&mut doc, 6.0, 10.0, [20.0, 20.0, 4.0]);
    let sketch = doc.features.last().unwrap().id;
    let mut state = AppState::new(doc);
    let wrap = soliddraft_model::WrapFeature {
        sketch: soliddraft_model::FeatureId(sketch as u32),
        face: None,
        mode: soliddraft_kernel_api::WrapMode::Emboss,
        height: 1.0,
    };
    state.editor = Some(FeatureEditor::new(None, EditorParams::Wrap(wrap), None));
    let mut install_fonts = true;
    let mut panel = Harness::builder().with_size(egui::vec2(450.0, 900.0)).build_ui_state(
        move |ui, state| {
            if install_fonts {
                install_fonts = false;
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
            } else {
                soliddraft_app::feature_panel::show(ui, state);
            }
        },
        state,
    );
    panel.run_steps(3);
    assert!(panel.query_by_label("Height value").is_some());
    panel.get_by_label("Wrap mode").click();
    panel.run_steps(5);
    panel.get_by_label("Scribe").click();
    panel.run_steps(3);
    let EditorParams::Wrap(w) = &panel.state().editor.as_ref().unwrap().params else { panic!("the wrap form") };
    assert_eq!(w.mode, soliddraft_kernel_api::WrapMode::Scribe);
    assert!(panel.query_by_label("Height value").is_none(), "a scribe has no height");
}
