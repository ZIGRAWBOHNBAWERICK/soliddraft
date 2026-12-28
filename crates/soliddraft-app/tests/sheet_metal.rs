//! Sheet metal (ROADMAP 8.3): the five parts agreed on 23 December 2026, built, edited,
//! saved and reopened by command, with their formed volumes and flat sizes.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::Document;
use soliddraft_app::geometry_message::for_user;
use soliddraft_assistant::tools::call_checked;
use soliddraft_assistant::{Caller, ToolOutput};
use soliddraft_kernel_api::{BodyAccuracy, BodyKind};
use soliddraft_model::sheet_metal::{BendMeasure, FlatCurve};
use std::f64::consts::PI;

fn blank() -> Document {
    Document::new("Sheet metal", soliddraft_app::startup::kernel())
}

/// Runs a tool as `soliddraft run` and the MCP server do, arguments checked first.
fn invoke(doc: &mut Document, tool: &str, input: Value) -> ToolOutput {
    let mut tools = CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None };
    call_checked(&mut tools, tool, input, &Caller::Mcp { client: "sheet metal".into() })
}

fn call(doc: &mut Document, tool: &str, input: Value) -> Value {
    let answer = invoke(doc, tool, input);
    assert!(!answer.is_error, "{tool}: {}", answer.content);
    // Every flat pattern these tests ask for is also written as DXF and read back.
    if tool == "flat_pattern" {
        dxf_reopens(doc);
    }
    serde_json::from_str(&answer.content).unwrap()
}

/// Asks for a change that is refused: the user reads `message` and the part stays as it was.
fn refused(doc: &mut Document, tool: &str, input: Value, message: &str) {
    let before = doc.model().part_json();
    let answer = invoke(doc, tool, input);
    assert!(answer.is_error && for_user(&answer.content).contains(message), "{tool}: {}", answer.content);
    assert_eq!(doc.model().part_json(), before);
}

/// A rectangle from the origin on the Top plane, as a base flange.
fn plate(width: f64, height: f64, sheet: Value) -> Document {
    let mut doc = blank();
    let shape = json!({"shape":"rectangle","center":[width / 2.0, height / 2.0, 0.0],"width":width,"height":height});
    call(&mut doc, "sketch", json!({"plane":"top","shapes":[shape]}));
    let mut flange = json!({"sketch":"Sketch1"});
    flange.as_object_mut().unwrap().extend(sheet.as_object().unwrap().clone());
    call(&mut doc, "base_flange", flange);
    doc
}

/// An open chain of lines on the Front plane, as a base flange.
fn strip(points: &[[f64; 2]], sheet: Value) -> Document {
    let mut doc = blank();
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let lines: Vec<Value> = points
        .windows(2)
        .map(|w| json!({"tool":"add","kind":{"type":"line","a":at(w[0]),"b":at(w[1])},"construction":false}))
        .collect();
    call(&mut doc, "sketch_geometry", json!({"plane":"front","operations":lines}));
    let mut flange = json!({"sketch":"Sketch1"});
    flange.as_object_mut().unwrap().extend(sheet.as_object().unwrap().clone());
    call(&mut doc, "base_flange", flange);
    doc
}

/// The name of the edge with its middle at `middle`.
fn edge(doc: &Document, middle: [f32; 3]) -> String {
    let near = |e: &&soliddraft_app::document::NamedEdge| e.midpoint.distance(middle.into()) < 0.01;
    let edge = doc.edges.iter().find(near).unwrap_or_else(|| {
        panic!("no edge at {middle:?}: {:?}", doc.edges.iter().map(|e| e.midpoint).collect::<Vec<_>>())
    });
    format!("{} · {}", doc.feature(edge.feature).unwrap().name, edge.label)
}

/// The name of the flat face facing `normal` with its middle nearest `near`.
fn face(doc: &Document, normal: [f64; 3], near: [f32; 3]) -> String {
    let faces =
        doc.faces.iter().filter(|f| doc.face_plane(f.id).is_some_and(|p| p.normal.distance(normal.into()) < 1e-6));
    let face = faces.min_by(|a, b| {
        let away = |f: &soliddraft_app::document::NamedFace| f.centroid.distance(near.into());
        away(a).total_cmp(&away(b))
    });
    let face = face.expect("a face that way");
    format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label)
}

fn volume(doc: &Document) -> f64 {
    let body = doc.display_body().expect("a formed body");
    let check = doc.kernel().validate(body).unwrap();
    assert!(check.valid && check.kind == BodyKind::Solid, "{:?}", check.issues);
    assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
    doc.kernel().mass_properties(body).unwrap().volume.without_mark()
}

#[track_caller]
fn close(found: f64, agreed: f64, within: f64) {
    assert!((found - agreed).abs() <= within, "{found} is not {agreed}");
}

/// One entity of a DXF file: its type, its layer and the numbers its group codes give.
struct Drawn {
    kind: String,
    layer: String,
    numbers: std::collections::HashMap<i32, f64>,
}

impl Drawn {
    fn point(&self, code: i32) -> [f64; 2] {
        [self.numbers[&code], self.numbers[&(code + 10)]]
    }
}

/// The entities of a DXF file, read from its group codes by this test alone, so the file
/// is not judged by the library that wrote it.
fn entities(dxf: &[u8]) -> Vec<Drawn> {
    let text = std::str::from_utf8(dxf).expect("an ASCII DXF");
    assert!(text.contains("$INSUNITS\r\n 70\r\n     4\r\n"), "the file says its numbers are millimetres");
    let mut lines = text.lines().map(str::trim);
    let mut pairs = std::iter::from_fn(move || Some((lines.next()?.parse::<i32>().unwrap(), lines.next()?)));
    assert!(pairs.any(|pair| pair == (2, "ENTITIES")));
    let mut found: Vec<Drawn> = Vec::new();
    for (code, value) in pairs.take_while(|pair| *pair != (0, "ENDSEC")) {
        match (code, found.last_mut()) {
            (0, _) => found.push(Drawn { kind: value.into(), layer: String::new(), numbers: Default::default() }),
            (8, Some(entity)) => entity.layer = value.into(),
            (10..=59, Some(entity)) => {
                entity.numbers.insert(code, value.parse().unwrap());
            }
            _ => {}
        }
    }
    found
}

/// The part's flat pattern, written as DXF and read back, holds the same outline, holes
/// and bend lines at full size, each on its layer.
#[track_caller]
fn dxf_reopens(doc: &Document) {
    let pattern = doc.model().flat_pattern().expect("a base flange").unwrap();
    let mut read = entities(&soliddraft_drawing::export::flat::flat_dxf(&pattern).unwrap());
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-6;
    let at = |p: &soliddraft_model::sketch::P2| [p.u, p.v];
    let mut take = |layer: &str, kind: &str, same: &dyn Fn(&Drawn) -> bool| {
        let found = read.iter().position(|e| e.layer == layer && e.kind == kind && same(e));
        read.swap_remove(found.unwrap_or_else(|| panic!("no such {kind} on {layer}")));
    };
    let joins = |e: &Drawn, a: [f64; 2], b: [f64; 2]| {
        near(e.point(10), a) && near(e.point(11), b) || near(e.point(10), b) && near(e.point(11), a)
    };
    let curves: Vec<&FlatCurve> = pattern.outline.iter().chain(pattern.holes.iter().flatten()).collect();
    for curve in &curves {
        match curve {
            FlatCurve::Line { from, to } => take("OUTLINE", "LINE", &|e| joins(e, at(from), at(to))),
            FlatCurve::Arc { center, radius, from, to, clockwise } => {
                let (start, end) = if *clockwise { (to, from) } else { (from, to) };
                let on = |degrees: f64| {
                    let (sin, cos) = degrees.to_radians().sin_cos();
                    [center.u + radius * cos, center.v + radius * sin]
                };
                take("OUTLINE", "ARC", &|e| {
                    near(e.point(10), at(center))
                        && near(on(e.numbers[&50]), at(start))
                        && near(on(e.numbers[&51]), at(end))
                });
            }
            FlatCurve::Circle { center, radius } => {
                take("OUTLINE", "CIRCLE", &|e| near(e.point(10), at(center)) && (e.numbers[&40] - radius).abs() < 1e-6)
            }
            FlatCurve::Spline { .. } => {}
        }
    }
    for bend in &pattern.bends {
        let layer = if bend.up { "BEND_UP" } else { "BEND_DOWN" };
        take(layer, "LINE", &|e| joins(e, at(&bend.from), at(&bend.to)));
    }
    // A spline goes out as short lines that run from one of its ends to the other. They
    // are looked for last, when only they are left.
    for curve in curves {
        let FlatCurve::Spline { points, .. } = curve else { continue };
        let (mut here, end) = (at(&points[0]), at(points.last().unwrap()));
        let mut steps = 0;
        while !near(here, end) {
            let next = read.iter().position(|e| {
                e.layer == "OUTLINE" && e.kind == "LINE" && (near(e.point(10), here) || near(e.point(11), here))
            });
            let line = read.swap_remove(next.unwrap_or_else(|| panic!("the spline's lines break off at {here:?}")));
            here = if near(line.point(10), here) { line.point(11) } else { line.point(10) };
            steps += 1;
        }
        assert!(steps > 8, "a curve in {steps} lines");
    }
    assert!(read.is_empty(), "the DXF holds more than the pattern");
}

/// Checks the formed volume and the flat size, saves, reopens and checks both again.
/// Returns the flat pattern.
#[track_caller]
fn agreed(doc: &mut Document, formed: f64, flat: [f64; 2]) -> Value {
    let pattern = call(doc, "flat_pattern", json!({}));
    close(volume(doc), formed, 0.01);
    for i in 0..2 {
        close(pattern["size"][i].as_f64().unwrap(), flat[i], 0.0006);
    }
    let path = std::env::temp_dir().join(format!("sheet-{}-{formed}.dwprt", std::process::id()));
    call(doc, "save", json!({"path":path}));
    let mut reopened = blank();
    call(&mut reopened, "open", json!({"path":path}));
    std::fs::remove_file(path).unwrap();
    assert_eq!(reopened.model().part_json(), doc.model().part_json());
    assert_eq!(call(&mut reopened, "flat_pattern", json!({})), pattern);
    close(volume(&reopened), formed, 0.01);
    pattern
}

/// Each bend as its direction and how far its line lies along the pattern's axis `axis`.
fn bend_lines(pattern: &Value, axis: usize) -> Vec<(String, f64)> {
    let bends = pattern["bends"].as_array().unwrap();
    bends
        .iter()
        .map(|b| {
            assert_eq!(b["from"][axis], b["to"][axis]);
            (b["direction"].as_str().unwrap().to_owned(), b["from"][axis].as_f64().unwrap())
        })
        .collect()
}

#[test]
fn s1_angle_bracket() {
    let mut doc = plate(50.0, 40.0, json!({"thickness":2,"radius":2}));
    let fold = edge(&doc, [50.0, 20.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":fold,"length":30}));
    let base = face(&doc, [0.0, 0.0, 1.0], [20.0, 20.0, 2.0]);
    let leg = face(&doc, [1.0, 0.0, 0.0], [50.0, 20.0, 18.0]);
    refused(
        &mut doc,
        "hole",
        json!({"face":base,"points":[[45.0, 20.0, 2.0]],"diameter":6.6}),
        "This hole crosses a bend. Keep holes on the flat parts of the sheet.",
    );
    call(&mut doc, "hole", json!({"face":base,"points":[[12.0, 20.0, 2.0],[30.0, 20.0, 2.0]],"diameter":6.6}));
    call(&mut doc, "hole", json!({"face":leg,"points":[[50.0, 10.0, 18.0],[50.0, 30.0, 18.0]],"diameter":6.6}));
    let pattern = agreed(&mut doc, 5863.296, [76.524, 40.0]);
    assert_eq!(pattern["outline"].as_array().unwrap().len(), 4, "{pattern:#}");
    assert_eq!(pattern["bends"][0]["angle"], 90.0);
    assert_eq!(pattern["bends"][0]["radius"], 2.0);
    let [(up, line)] = &bend_lines(&pattern, 0)[..] else { panic!("one bend: {pattern:#}") };
    assert_eq!(up, "up");
    close(*line, 48.262, 0.0006);
    // The two holes of the short leg lie 18 mm up it: 14 past the bend.
    let holes = pattern["holes"].as_array().unwrap();
    assert!(holes.len() == 4 && holes.iter().all(|h| h[0]["type"] == "circle" && h[0]["radius"] == 3.3), "{holes:?}");
    let far = holes.iter().map(|h| h[0]["center"][0].as_f64().unwrap()).fold(0.0, f64::max);
    close(far, 46.0 + 4.524 + 14.0, 0.0006);

    call(&mut doc, "edit_base_flange", json!({"feature":"Base-Flange1","thickness":2.5}));
    let formed = 71.0 * 40.0 * 2.5 + PI / 4.0 * (4.5_f64.powi(2) - 4.0) * 40.0 - 4.0 * PI * 3.3_f64.powi(2) * 2.5;
    agreed(&mut doc, formed, [75.869, 40.0]);

    // A rounded corner and a cut on the flat parts are in the pattern, and a cut over the
    // bend is refused.
    let corner = edge(&doc, [0.0, 0.0, 1.25]);
    call(&mut doc, "fillet", json!({"edges":[corner],"radius":5}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    let arcs = pattern["outline"].as_array().unwrap().iter().filter(|c| c["type"] == "arc" && c["radius"] == 5.0);
    assert_eq!(arcs.count(), 1, "{pattern:#}");
    let window = json!({"shape":"rectangle","center":[45.0, 20.0, 10.0],"width":10,"height":10});
    call(&mut doc, "sketch", json!({"plane":"top","offset":10,"shapes":[window]}));
    let cut = json!({"sketch":"Sketch2","through_all":true,"depth":10,"flip":false});
    refused(&mut doc, "cut", cut, "This cut crosses a bend. Keep cuts on the flat parts of the sheet.");
}

#[test]
fn s2_offset_bracket() {
    let sheet = json!({"thickness":1.5,"radius":1.5,"k_factor":0.45,"width":25,"flip":true});
    let mut doc = strip(&[[0.0, 1.5], [28.5, 1.5], [28.5, 20.0], [58.5, 20.0]], sheet);
    let pattern = agreed(&mut doc, 2815.072, [74.833, 25.0]);
    let lines = bend_lines(&pattern, 0);
    assert_eq!((lines[0].0.as_str(), lines[1].0.as_str()), ("up", "down"), "{pattern:#}");
    close(lines[0].1, 28.708, 0.0006);
    close(lines[1].1, 46.125, 0.0006);

    // The same bracket from a plate and two edge flanges.
    let mut doc = plate(30.0, 25.0, json!({"thickness":1.5,"radius":1.5,"k_factor":0.45}));
    let first = edge(&doc, [30.0, 12.5, 1.5]);
    call(&mut doc, "edge_flange", json!({"edge":first,"length":20}));
    let second = edge(&doc, [30.0, 12.5, 20.0]);
    call(&mut doc, "edge_flange", json!({"edge":second,"length":30}));
    let again = agreed(&mut doc, 2815.072, [74.833, 25.0]);
    assert_eq!(bend_lines(&again, 0), lines);
}

#[test]
fn s3_open_tray() {
    let mut doc = plate(120.0, 80.0, json!({"thickness":1,"radius":1,"k_factor":0.4}));
    for y in [0.0, 80.0] {
        let long = edge(&doc, [60.0, y, 1.0]);
        let relief = json!({"width":3,"depth":3});
        call(&mut doc, "edge_flange", json!({"edge":long,"length":25,"offset":3,"width":114,"relief":relief}));
    }
    for x in [0.0, 120.0] {
        let short = edge(&doc, [x, 40.0, 1.0]);
        call(&mut doc, "edge_flange", json!({"edge":short,"length":25}));
    }
    let pattern = agreed(&mut doc, 18345.929, [166.398, 126.398]);
    let outline = pattern["outline"].as_array().unwrap();
    assert!(outline.len() == 12 && outline.iter().all(|c| c["type"] == "line"), "{pattern:#}");
    assert_eq!(pattern["bends"].as_array().unwrap().len(), 4);
}

#[test]
fn s4_sensor_mount() {
    let mut doc = plate(80.0, 60.0, json!({"thickness":1.5,"radius":1.5,"k_factor":0.45}));
    let front = edge(&doc, [40.0, 60.0, 1.5]);
    let tab = json!({"edge":front,"length":25,"length_from":"flat","angle":45,"offset":20,"width":40,"setback":5,
        "relief":{"width":2,"depth":6}});
    call(&mut doc, "edge_flange", tab);
    let pattern = agreed(&mut doc, 8470.029, [80.0, 81.708]);
    close(bend_lines(&pattern, 1)[0].1, 55.854, 0.0006);
    assert_eq!(pattern["bends"][0]["angle"], 45.0);
}

#[test]
fn s5_channel_from_a_bend_table() {
    let table = |value: f64| json!({"rows":[{"thickness":3,"radius":3,"angle":90,"value":value}]});
    let sheet = json!({"thickness":3,"radius":3,"width":150,"bend_table":table(5.0)});
    let mut doc = strip(&[[0.0, 40.0], [0.0, 0.0], [60.0, 0.0], [60.0, 40.0]], sheet);
    agreed(&mut doc, 58561.725, [130.0, 150.0]);
    call(&mut doc, "edit_base_flange", json!({"feature":"Base-Flange1","bend_table":table(5.2)}));
    agreed(&mut doc, 58561.725, [129.6, 150.0]);

    // A bend the table does not list has no flat length to give.
    let mut other = table(5.0);
    other["rows"][0]["radius"] = json!(4);
    call(&mut doc, "edit_base_flange", json!({"feature":"Base-Flange1","bend_table":other}));
    refused(
        &mut doc,
        "flat_pattern",
        json!({}),
        "The bend table has no row for 3 mm thick, 3 mm inside radius and 90°.",
    );
    call(&mut doc, "edit_base_flange", json!({"feature":"Base-Flange1","clear_bend_table":true}));
    agreed(&mut doc, 58561.725, [129.572, 150.0]);

    // An older version cannot read the flanges, so an older tag is refused.
    let saved = doc.model().part_json();
    assert!(saved.contains("soliddraft-part/13"));
    // Format 12 holds opposite-hand parts and no flanges.
    for tag in ["soliddraft-part/12", "soliddraft-part/11"] {
        let older = saved.replace("soliddraft-part/13", tag);
        let Err(error) = soliddraft_model::Document::from_part_json(&older, doc.kernel().clone()) else {
            panic!("{tag} carried a base flange")
        };
        assert!(error.to_string().contains("sheet metal flanges require soliddraft-part/13"), "{error}");
    }
}

/// The opposite hand of a part with flanges of several kinds: the file holds both, the
/// shape is the mirror image, and so is the flat pattern. Mirrored twice it is the source's.
#[test]
fn an_opposite_hand_unfolds_as_the_mirror_image() {
    let mut doc = plate(80.0, 60.0, json!({"thickness":1.5,"radius":1.5,"k_factor":0.45}));
    // A tab up at 45° near one end, a flange down on the next side and one on its end.
    let front = edge(&doc, [40.0, 60.0, 1.5]);
    call(&mut doc, "edge_flange", json!({"edge":front,"length":25,"angle":45,"offset":10,"width":30}));
    let side = edge(&doc, [80.0, 30.0, 0.0]);
    call(&mut doc, "edge_flange", json!({"edge":side,"length":20,"offset":5,"width":35}));
    let base = face(&doc, [0.0, 0.0, 1.0], [40.0, 20.0, 1.5]);
    call(&mut doc, "hole", json!({"face":base,"points":[[20.0, 15.0, 1.5]],"diameter":6}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    let formed = volume(&doc);
    let kernel = doc.kernel().clone();

    let opposite = |bytes: &[u8]| {
        let made = soliddraft_model::Document::opposite_hand(bytes, kernel.clone(), "source.dwprt", None).unwrap();
        assert!(made.part_json().contains("soliddraft-part/13"));
        let bytes = made.to_bytes().unwrap();
        let back = soliddraft_model::Document::from_bytes(&bytes, kernel.clone()).unwrap();
        assert!(back.opposite_of().is_some() && !back.edited_since_made());
        let flat = back.flat_pattern().expect("a base flange").unwrap();
        let mass = kernel.mass_properties(back.body().unwrap()).unwrap();
        close(mass.volume.without_mark(), formed, 0.01);
        (bytes, flat, mass.centroid.x)
    };
    let source = doc.model().flat_pattern().unwrap().unwrap();
    let middle = kernel.mass_properties(doc.model().body().unwrap()).unwrap().centroid.x;
    let (bytes, once, x) = opposite(&doc.model().to_bytes().unwrap());
    close(x, -middle, 1e-6);
    assert_eq!(once.outline.len(), source.outline.len());
    for i in 0..2 {
        close(once.size[i], source.size[i], 1e-6);
    }
    // Each bend line is where the source's is, seen in a mirror, and folds the same way.
    assert_eq!(once.bends.len(), 2);
    for (a, b) in once.bends.iter().zip(&source.bends) {
        assert_eq!((a.up, a.angle_deg, a.radius), (b.up, b.angle_deg, b.radius));
        let ends = [(a.from, b.to), (a.to, b.from)];
        for (found, wanted) in ends {
            close(found.u, source.size[0] - wanted.u, 1e-6);
            close(found.v, wanted.v, 1e-6);
        }
    }
    let centre = |flat: &soliddraft_model::sheet_metal::FlatPattern| match &flat.holes[0][..] {
        [soliddraft_model::sheet_metal::FlatCurve::Circle { center, .. }] => *center,
        other => panic!("one round hole: {other:?}"),
    };
    close(centre(&once).u, source.size[0] - centre(&source).u, 1e-6);
    close(centre(&once).v, centre(&source).v, 1e-6);
    let (_, twice, x) = opposite(&bytes);
    close(x, middle, 1e-6);
    close(centre(&twice).u, centre(&source).u, 1e-6);
    assert_eq!(pattern["bends"].as_array().unwrap().len(), 2);
}

/// Beyond the five parts: what a flange works out for itself, and the shapes that would
/// give a wrong pattern, which are refused.
#[test]
fn a_spline_cut_is_in_the_dxf() {
    let mut doc = plate(60.0, 40.0, json!({"thickness":2,"radius":2}));
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let line = |a, b| json!({"tool":"add","kind":{"type":"line","a":at(a),"b":at(b)},"construction":false});
    let points = [[10.0, 10.0], [20.0, 18.0], [30.0, 6.0], [40.0, 14.0]].map(at);
    let spline = json!({"tool":"add","kind":{"type":"spline","mode":"control","points":points},"construction":false});
    let outline =
        [spline, line([40.0, 14.0], [40.0, 30.0]), line([40.0, 30.0], [10.0, 30.0]), line([10.0, 30.0], [10.0, 10.0])];
    call(&mut doc, "sketch_geometry", json!({"plane":"top","offset":10,"operations":outline}));
    call(&mut doc, "cut", json!({"sketch":"Sketch2","through_all":true,"depth":10,"flip":false}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    let holes = pattern["holes"].as_array().unwrap();
    assert!(holes.len() == 1 && holes[0].as_array().unwrap().iter().any(|c| c["type"] == "spline"), "{pattern:#}");
}

/// Turning a bend table on must leave the part's flat size alone, whatever its bends:
/// square, open, past square, of another radius and in an open strip.
#[test]
fn a_table_made_from_the_k_factor_keeps_the_flat_pattern() {
    let take_over = |doc: &mut Document, shapes: usize, measure: BendMeasure| {
        let before = call(doc, "flat_pattern", json!({}));
        let (_, base) = doc.model().base_flange().expect("a base flange");
        let bends = doc.model().bend_shapes(base);
        assert_eq!(bends.len(), shapes, "{bends:?}");
        let table = base.sheet.table_from_k_factor(&bends);
        assert_eq!(table.measure, measure);
        let row = |r: &soliddraft_model::sheet_metal::BendRow| json!({"thickness":r.thickness,"radius":r.radius,"angle":r.angle_deg,"value":r.value});
        let rows: Vec<Value> = table.rows.iter().map(row).collect();
        let feature = json!({"feature":"Base-Flange1","bend_table":{"measure":table.measure,"rows":rows}});
        call(doc, "edit_base_flange", feature);
        let after = call(doc, "flat_pattern", json!({}));
        for i in 0..2 {
            close(after["size"][i].as_f64().unwrap(), before["size"][i].as_f64().unwrap(), 1e-6);
        }
        assert_eq!(after["bends"].as_array().unwrap().len(), before["bends"].as_array().unwrap().len());
    };

    let mut doc = plate(80.0, 60.0, json!({"thickness":2,"radius":2}));
    for (middle, settings) in [
        ([40.0, 60.0, 2.0], json!({"length":20,"offset":10,"width":50})),
        ([40.0, 0.0, 2.0], json!({"length":20,"offset":10,"width":50,"angle":45})),
        ([80.0, 30.0, 2.0], json!({"length":20,"offset":10,"width":30,"angle":170})),
        ([0.0, 30.0, 2.0], json!({"length":20,"offset":10,"width":30,"radius":4})),
    ] {
        let mut flange = json!({"edge":edge(&doc, middle)});
        flange.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
        call(&mut doc, "edge_flange", flange);
    }
    // A bend past square that its outside lengths cannot express as a deduction.
    take_over(&mut doc, 4, BendMeasure::Allowance);

    let sheet = json!({"thickness":1,"radius":1,"width":30});
    let mut doc = strip(&[[0.0, 0.0], [40.0, 0.0], [60.0, 20.0], [60.0, 50.0]], sheet);
    take_over(&mut doc, 1, BendMeasure::Deduction);
}

#[test]
fn flanges_the_pattern_can_and_cannot_unfold() {
    // Reliefs sized from the sheet, and a countersink, which is cut at its smaller size.
    let mut doc = plate(80.0, 60.0, json!({"thickness":2,"radius":2}));
    let front = edge(&doc, [40.0, 60.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":front,"length":20,"offset":20,"width":40}));
    let top = face(&doc, [0.0, 0.0, 1.0], [40.0, 20.0, 2.0]);
    let sink = json!({"diameter":7,"angle":90});
    call(&mut doc, "hole", json!({"face":top,"points":[[20.0, 20.0, 2.0]],"diameter":4,"countersink":sink}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    assert_eq!(pattern["size"], json!([80.0, 76.523893]));
    assert_eq!(pattern["holes"], json!([[{"type":"circle","center":[20.0, 20.0],"radius":2.0}]]));
    let notch = |c: &Value| c["from"] == json!([18.0, 54.0]) || c["to"] == json!([18.0, 54.0]);
    assert_eq!(pattern["outline"].as_array().unwrap().iter().filter(|c| notch(c)).count(), 2, "{pattern:#}");

    // A flange welded to its neighbour, and one beside the bend that made its panel.
    let side = edge(&doc, [80.0, 30.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":side,"length":20}));
    let back = edge(&doc, [38.0, 0.0, 2.0]);
    refused(&mut doc, "edge_flange", json!({"edge":back,"length":20}), "This edge ends at another bend.");

    // Material no flange made would be missing from the pattern.
    call(&mut doc, "mirror", json!({"plane":"right","keep_original":true}));
    refused(&mut doc, "flat_pattern", json!({}), "This part has material that no flange made");

    // Level again after two 45° bends, and a square flange on the end.
    let sheet = json!({"thickness":1.2,"radius":0.8,"width":30});
    let mut doc = strip(&[[0.0, 0.0], [20.0, 0.0], [33.3, 13.3], [60.0, 13.3]], sheet);
    let end = edge(&doc, [60.0, -15.0, 14.5]);
    call(&mut doc, "edge_flange", json!({"edge":end,"length":15}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    assert_eq!(pattern["size"], json!([78.361479, 30.0]));

    let mut doc = plate(80.0, 60.0, json!({"thickness":1.5,"radius":1.5}));
    let front = edge(&doc, [40.0, 60.0, 1.5]);
    call(&mut doc, "edge_flange", json!({"edge":front,"length":25,"angle":45}));
    let tilted = doc.edges.iter().filter(|e| (e.length - 80.0).abs() < 1e-6);
    let tilted = tilted.max_by(|a, b| a.midpoint.z.total_cmp(&b.midpoint.z)).unwrap().midpoint;
    let tilted = edge(&doc, tilted.to_array());
    refused(&mut doc, "edge_flange", json!({"edge":tilted,"length":25}), "pick such an edge");
}

/// A plate 2 thick from straight lines on the Top plane, with its bends at radius 2.
fn corners(points: &[[f64; 2]]) -> Document {
    let mut doc = blank();
    let at = |p: [f64; 2]| json!({"u":p[0],"v":p[1]});
    let lines: Vec<Value> = (0..points.len())
        .map(|i| {
            let (a, b) = (at(points[i]), at(points[(i + 1) % points.len()]));
            json!({"tool":"add","kind":{"type":"line","a":a,"b":b},"construction":false})
        })
        .collect();
    call(&mut doc, "sketch_geometry", json!({"plane":"top","operations":lines}));
    call(&mut doc, "base_flange", json!({"sketch":"Sketch1","thickness":2,"radius":2}));
    doc
}

/// An L-shaped plate, with inner edges at x = 30 and y = 30.
fn ell() -> Document {
    corners(&[[0.0, 0.0], [60.0, 0.0], [60.0, 30.0], [30.0, 30.0], [30.0, 60.0], [0.0, 60.0]])
}

#[track_caller]
fn has_corner(pattern: &Value, at: [f64; 2]) {
    let found = pattern["outline"].as_array().unwrap().iter().any(|c| c["from"] == json!(at) || c["to"] == json!(at));
    assert!(found, "no corner at {at:?}: {pattern:#}");
}

/// A rectangle drawn by hand lands on sizes with many decimals. It unfolds like any
/// other: one outline of four sides, no holes.
#[test]
fn a_sheet_drawn_by_hand_unfolds() {
    for (center, width, height) in [
        ([0.284_713_9, -0.135_268_4], 80.006_067_3, 49.999_794_1),
        ([0.497_512_4, 0.124_378_1], 79.601_990_2, 59.701_492_5),
        ([-0.398_009_9, 0.248_756_2], 80.597_014_9, 49.751_243_8),
        ([0.133_334_1, -0.266_668_7], 99.466_665_4, 59.733_331_3),
    ] {
        let mut doc = blank();
        let at = [center[0], center[1], 0.0];
        let shape = json!({"shape":"rectangle","center":at,"width":width,"height":height});
        call(&mut doc, "sketch", json!({"plane":"top","shapes":[shape]}));
        call(&mut doc, "base_flange", json!({"sketch":"Sketch1","thickness":1,"radius":1}));
        let right = [(center[0] + width / 2.0) as f32, center[1] as f32, 1.0];
        let fold = edge(&doc, right);
        call(&mut doc, "edge_flange", json!({"edge":fold,"length":20}));
        let answer = invoke(&mut doc, "flat_pattern", json!({}));
        assert!(!answer.is_error, "{width} × {height} at {center:?}: {}", answer.content);
        let pattern: Value = serde_json::from_str(&answer.content).unwrap();
        assert_eq!(pattern["outline"].as_array().unwrap().len(), 4, "{pattern:#}");
        assert_eq!(pattern["holes"], json!([]), "{width} × {height}");
    }
}

/// So does a sheet whose edge a cut drawn by hand made shorter. The cut takes the far right
/// corner, and the flange goes on all that is left of the right edge: six sides.
#[test]
fn an_edge_left_by_a_cut_drawn_by_hand_takes_a_flange() {
    for (center, width, height) in [
        ([75.575_407_4, 50.930_503_2], 32.464_138_7, 35.197_048),
        ([81.918_190_9, 52.311_584_7], 36.715_752_3, 27.259_061_4),
        ([76.708_139_3, 49.965_631_2], 29.656_023_4, 38.024_262_1),
    ] {
        let mut doc = plate(80.0, 50.0, json!({"thickness":1,"radius":1}));
        let at = [center[0], center[1], 1.0];
        let shape = json!({"shape":"rectangle","center":at,"width":width,"height":height});
        call(&mut doc, "sketch", json!({"plane":"top","offset":1,"shapes":[shape]}));
        call(&mut doc, "cut", json!({"sketch":"Sketch2","depth":5,"flip":false,"through_all":true}));
        let end = center[1] - height / 2.0;
        let fold = edge(&doc, [80.0, (end / 2.0) as f32, 1.0]);
        call(&mut doc, "edge_flange", json!({"edge":fold,"length":20}));
        let pattern = call(&mut doc, "flat_pattern", json!({}));
        assert_eq!(pattern["outline"].as_array().unwrap().len(), 6, "{pattern:#}");
    }
}

#[test]
fn a_bend_is_not_cut_from_sheet_that_has_a_gap() {
    const HOLE: &str = "This hole crosses a bend. Keep holes on the flat parts of the sheet.";
    let holed = |x: f64, diameter: f64| {
        let mut doc = plate(50.0, 40.0, json!({"thickness":2,"radius":2}));
        let top = face(&doc, [0.0, 0.0, 1.0], [25.0, 20.0, 2.0]);
        call(&mut doc, "hole", json!({"face":top,"points":[[x, 20.0, 2.0]],"diameter":diameter}));
        let end = edge(&doc, [50.0, 20.0, 2.0]);
        (doc, json!({"edge":end,"length":30}))
    };
    // Partly under the bend, and wholly under it.
    for (x, diameter) in [(45.0, 6.6), (48.0, 2.0)] {
        let (mut doc, flange) = holed(x, diameter);
        refused(&mut doc, "edge_flange", flange, HOLE);
    }
    // Clear of the bend until an edit makes the bend longer.
    let (mut doc, flange) = holed(43.0, 4.0);
    call(&mut doc, "edge_flange", flange);
    refused(&mut doc, "edit_base_flange", json!({"feature":"Base-Flange1","radius":6}), HOLE);

    // An edge longer than the sheet behind it would have the bend add the difference.
    let mut doc = corners(&[[10.0, 0.0], [70.0, 0.0], [80.0, 60.0], [0.0, 60.0]]);
    let front = edge(&doc, [40.0, 60.0, 2.0]);
    refused(&mut doc, "edge_flange", json!({"edge":front,"length":20}), "The sheet behind this edge does not fill");
}

#[test]
fn flanges_that_unfold_onto_each_other_are_named() {
    let mut doc = ell();
    let inner = edge(&doc, [30.0, 45.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":inner,"length":30,"width":25}));
    let other = edge(&doc, [45.0, 30.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":other,"length":30,"offset":5}));
    let message = "Edge-Flange2 overlaps Edge-Flange1 in the flat pattern, so the blank cannot be cut.";
    refused(&mut doc, "flat_pattern", json!({}), message);
}

#[test]
fn a_flange_gets_a_relief_where_the_sheet_carries_on_past_its_edge() {
    // Rounded front corners: a relief at each end, outside the straight edge.
    let rounded = || {
        let mut doc = plate(80.0, 60.0, json!({"thickness":2,"radius":2}));
        let at = [edge(&doc, [0.0, 60.0, 1.0]), edge(&doc, [80.0, 60.0, 1.0])];
        call(&mut doc, "fillet", json!({"edges":at,"radius":5}));
        doc
    };
    let mut doc = rounded();
    let front = edge(&doc, [40.0, 60.0, 2.0]);
    call(&mut doc, "edge_flange", json!({"edge":front,"length":20}));
    let pattern = call(&mut doc, "flat_pattern", json!({}));
    assert_eq!(pattern["size"], json!([80.0, 76.523893]));
    for corner in [[3.0, 54.0], [5.0, 54.0], [75.0, 54.0], [77.0, 54.0]] {
        has_corner(&pattern, corner);
    }

    // An inner corner, where a shallow flange reaches past the edge and so does its relief.
    for (angle, out) in [(90.0, 30.0), (30.0, 33.6)] {
        let mut doc = ell();
        let inner = edge(&doc, [45.0, 30.0, 2.0]);
        call(&mut doc, "edge_flange", json!({"edge":inner,"length":20,"angle":angle}));
        let pattern = call(&mut doc, "flat_pattern", json!({}));
        has_corner(&pattern, [28.0, out]);
    }

    // A block standing across the flange's end is above any relief, so none can free it.
    let mut doc = rounded();
    let block = json!({"shape":"rectangle","center":[4.0, 55.0, 2.0],"width":6,"height":6});
    call(&mut doc, "sketch", json!({"plane":"top","offset":2,"shapes":[block]}));
    call(&mut doc, "extrude", json!({"sketch":"Sketch2","depth":20,"flip":false}));
    let front = edge(&doc, [40.0, 60.0, 2.0]);
    refused(&mut doc, "edge_flange", json!({"edge":front,"length":20}), "A relief cannot separate this flange");
}

#[test]
fn a_relief_that_cuts_the_part_apart_is_refused() {
    let mut doc = plate(80.0, 40.0, json!({"thickness":2,"radius":2}));
    let front = edge(&doc, [40.0, 40.0, 2.0]);
    let flange = json!({"edge":front,"length":20,"offset":20,"width":40,"relief":{"width":2,"depth":45}});
    refused(&mut doc, "edge_flange", flange, "cuts the part into pieces");
}
