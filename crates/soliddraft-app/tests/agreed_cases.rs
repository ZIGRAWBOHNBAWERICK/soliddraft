//! The rest of Catallax's two Phase 6 lists that the owner agreed on 17 December 2026,
//! through the app's commands: the guided lofts of ROADMAP 6.8 (P16) and the surface tool
//! examples of ROADMAP 6.10 (P19). Cases 1, 2, 8 and 10 of the loft list, and A1, B1 and
//! C1 of the surface list, are in `sweeps_shapes.rs`. Each loft builds with and
//! without its guides; each surface example builds and follows one edit.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, NamedFace};
use soliddraft_assistant::{Caller, ToolHost, ToolOutput};
use soliddraft_kernel_api::{Aabb, BodyAccuracy, BodyKind, EdgeInfo, SurfaceKind, Topology};

fn blank() -> Document {
    Document::new("Agreed cases", soliddraft_app::startup::kernel())
}

fn invoke(doc: &mut Document, verb: &str, input: Value) -> ToolOutput {
    CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None }.call(
        verb,
        input,
        &Caller::Mcp { client: "agreed cases".into() },
    )
}

fn apply(doc: &mut Document, verb: &str, input: Value) {
    let answer = invoke(doc, verb, input);
    assert!(!answer.is_error, "{verb}: {}", answer.content);
    let reply: Value = serde_json::from_str(&answer.content).unwrap();
    assert_eq!(reply["status"], "applied", "{verb}: {reply}");
}

fn last_feature(doc: &Document) -> String {
    doc.features.last().unwrap().name.clone()
}

fn topology(doc: &Document) -> Topology {
    doc.kernel().topology(doc.display_body().expect("the edit must reach the viewport")).unwrap()
}

fn face_count(doc: &Document) -> usize {
    topology(doc).faces.len()
}

fn bounds(doc: &Document) -> Aabb {
    topology(doc).bbox
}

/// The body is a valid solid; returns how exactly it was built.
fn checked(doc: &Document) -> BodyAccuracy {
    let body = doc.display_body().expect("the edit must reach the viewport");
    let check = doc.kernel().validate(body).unwrap();
    assert!(check.valid, "{:?}", check.issues);
    assert_eq!(check.kind, BodyKind::Solid);
    doc.kernel().body_accuracy(body).unwrap()
}

fn volume(doc: &Document) -> f64 {
    doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark()
}

/// The part is on screen, and its display mesh closes: the volume its triangles enclose
/// is the body's within 1%.
fn displayed(doc: &Document) {
    assert_eq!(doc.display_failure(), None);
    let mesh = &doc.meshes[&doc.display_body().expect("the edit must reach the viewport")];
    assert!(!mesh.indices.is_empty());
    let enclosed = mesh
        .indices
        .chunks(3)
        .map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize].as_dvec3());
            a.dot(b.cross(c))
        })
        .sum::<f64>()
        / 6.0;
    assert!((enclosed - volume(doc)).abs() < 0.01 * volume(doc), "{enclosed} against {}", volume(doc));
}

fn saved_and_reopened(doc: &mut Document, name: &str) -> Document {
    let path = std::env::temp_dir().join(format!("agreed-{name}-{}.dwprt", std::process::id()));
    assert!(!invoke(doc, "save", json!({"path":path})).is_error);
    let mut reopened = blank();
    assert!(!invoke(&mut reopened, "open", json!({"path":path})).is_error);
    std::fs::remove_file(path).unwrap();
    reopened
}

/// The names of the faces `pick` chooses, as a command takes them.
fn faces_named(doc: &Document, pick: impl Fn(&NamedFace) -> bool) -> Vec<String> {
    let mut names: Vec<String> = doc
        .faces
        .iter()
        .filter(|f| pick(f))
        .map(|f| format!("{} · {}", doc.feature(f.feature).unwrap().name, f.label))
        .collect();
    names.dedup();
    assert!(!names.is_empty(), "no face matches");
    names
}

/// The name of the one edge `pick` chooses.
fn edge_named(doc: &Document, pick: impl Fn(&EdgeInfo) -> bool) -> String {
    let topology = topology(doc);
    let found: Vec<&EdgeInfo> = topology.edges.iter().filter(|e| pick(e)).collect();
    assert_eq!(found.len(), 1, "{found:?}");
    let named = doc.named_edge(found[0].id).expect("every edge has a name");
    format!("{} · {}", doc.feature(named.feature).unwrap().name, named.label)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// A bound of a box the kernel pads by 0.01 mm round a curved face.
fn padded(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

/// A block from (0, 0, 0) to (`x`, `y`, `z`).
fn block(x: f64, y: f64, z: f64) -> Document {
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","shapes":[{"shape":"rectangle","center":[x / 2.0, y / 2.0, 0.0],"width":x,"height":y}]}),
    );
    apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":z,"flip":false}));
    doc
}

fn uv(p: [f64; 2]) -> Value {
    json!({"u":p[0],"v":p[1]})
}

fn line(a: [f64; 2], b: [f64; 2]) -> Value {
    json!({"tool":"add","kind":{"type":"line","a":uv(a),"b":uv(b)},"construction":false})
}

/// A counterclockwise arc about `center` from `start` to `end`.
fn arc(center: [f64; 2], start: [f64; 2], end: [f64; 2]) -> Value {
    json!({"tool":"add","kind":{"type":"arc","center":uv(center),"start":uv(start),"end":uv(end)},"construction":false})
}

/// A spline with these control points: one Bézier span for four of them.
fn controls(points: &[[f64; 2]]) -> Value {
    let points: Vec<Value> = points.iter().map(|p| uv(*p)).collect();
    json!({"tool":"add","kind":{"type":"spline","mode":"control","points":points},"construction":false})
}

fn sketch(doc: &mut Document, plane: &str, offset: f64, operations: Vec<Value>) {
    apply(doc, "sketch_geometry", json!({"plane":plane,"offset":offset,"operations":operations}));
}

/// A closed chain of lines through `corners` on a plane.
fn polygon(doc: &mut Document, plane: &str, offset: f64, corners: &[[f64; 2]]) {
    let n = corners.len();
    sketch(doc, plane, offset, (0..n).map(|i| line(corners[i], corners[(i + 1) % n])).collect());
}

fn straight(from: [f64; 3], to: [f64; 3]) -> Value {
    json!({"start":from,"end":to})
}

/// A quadratic Bézier guide with `via` as its middle control point.
fn arch(from: [f64; 3], via: [f64; 3], to: [f64; 3]) -> Value {
    spline_path(&[from, via, to])
}

/// One Bézier span through these control points.
fn spline_path(points: &[[f64; 3]]) -> Value {
    let degree = points.len() - 1;
    let knots: Vec<f64> = (0..2 * points.len()).map(|i| if i < points.len() { 0.0 } else { 1.0 }).collect();
    json!({"start":points[0],"segments":[{"kind":"spline","degree":degree,"control_points":points,
        "weights":vec![1.0; points.len()],"knots":knots}]})
}

/// Lofts `profiles` without guides, then edits the loft to take `rails`. Returns the two
/// volumes. The guided loft is fitted, and without guides it is exact again.
fn plain_then_guided(doc: &mut Document, profiles: &[&str], rails: Vec<Value>) -> (f64, f64) {
    apply(doc, "loft", json!({"profiles":profiles}));
    assert_eq!(checked(doc), BodyAccuracy::Exact);
    let plain = volume(doc);
    let edit = |rails: Value| json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":rails});
    apply(doc, "edit_loft", edit(json!(rails)));
    assert!(matches!(checked(doc), BodyAccuracy::Approximate { .. }));
    let guided = volume(doc);
    apply(doc, "edit_loft", edit(json!([])));
    assert_eq!(checked(doc), BodyAccuracy::Exact);
    assert!((volume(doc) - plain).abs() < 1e-9);
    apply(doc, "edit_loft", edit(json!(rails)));
    (plain, guided)
}

/// P16 case 3: two guides through opposite corners of two equal squares meet the upper
/// square a quarter turn round. The guides decide which corners pair, so the loft turns
/// with them: the corners of each station follow the arches, and the volume is
/// 20 ∫ ((1 + 2t − 2t²)² + (2t − 1)²) dt = 128/3 mm³. Without guides the squares pair
/// untwisted: the prism of 40.
#[test]
fn p16_two_guides_turn_and_size_a_twisted_loft() {
    let mut doc = blank();
    for z in [0.0, 10.0] {
        polygon(&mut doc, "top", z, &[[1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0]]);
    }
    let rails = vec![
        arch([1.0, -1.0, 0.0], [2.0, 0.0, 5.0], [1.0, 1.0, 10.0]),
        arch([-1.0, 1.0, 0.0], [-2.0, 0.0, 5.0], [-1.0, -1.0, 10.0]),
    ];
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], rails);
    assert!((plain - 40.0).abs() < 1e-7, "{plain}");
    assert!((guided - 128.0 / 3.0).abs() < 0.2, "{guided}");
    let reopened = saved_and_reopened(&mut doc, "twisted");
    assert!((volume(&reopened) - guided).abs() < 1e-9);
}

/// P16 case 4: one quarter-turn arc guide, centred at (-4, 0, 5), bulges a loft between
/// two circles of radius 1. The station at height z is the circle of radius
/// sqrt(50 − (z − 5)²) − 4, so the volume is π (1130/3 − 100π).
#[test]
fn p16_an_arc_guide_bulges_a_loft_between_circles() {
    let mut doc = blank();
    for z in [0.0, 10.0] {
        apply(
            &mut doc,
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[{"shape":"circle","center":[0.0, 0.0, z],"diameter":2}]}),
        );
    }
    let rail = json!({"start":[1,0,0],"segments":[{"kind":"arc","centre":[-4,0,5],"axis":[0,-1,0],"turn":"quarter"}]});
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], vec![rail]);
    let pi = std::f64::consts::PI;
    assert!((plain - 10.0 * pi).abs() < 1e-6, "{plain}");
    assert!((guided - pi * (1130.0 / 3.0 - 100.0 * pi)).abs() < 0.5, "{guided}");
}

/// P16 case 5: half discs of radius 10 at y = 0 and 5 at y = 30, flat side on x = 0,
/// guided over the flat side's top and along the rim at z = 0. Both guides follow the
/// plain loft, the half frustum of 875π mm³.
#[test]
fn p16_two_straight_guides_follow_a_half_frustum() {
    let mut doc = blank();
    for (y, r) in [(0.0, 10.0), (30.0, 5.0)] {
        // The front plane's normal is -y, so y = 30 is offset -30.
        sketch(&mut doc, "front", -y, vec![arc([0.0, 0.0], [0.0, -r], [0.0, r]), line([0.0, r], [0.0, -r])]);
    }
    let rails = vec![straight([0.0, 0.0, 10.0], [0.0, 30.0, 5.0]), straight([10.0, 0.0, 0.0], [5.0, 30.0, 0.0])];
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], rails);
    let expected = 875.0 * std::f64::consts::PI;
    assert!((plain - expected).abs() < 1e-3, "{plain}");
    assert!((guided - expected).abs() < expected * 0.003, "{guided}");
}

/// The Bézier of degree five through six points at parameters `t`, solving the Bernstein
/// system.
fn quintic_through(points: &[[f64; 3]; 6], t: &[f64; 6]) -> Vec<[f64; 3]> {
    let binomial = [1.0, 5.0, 10.0, 10.0, 5.0, 1.0];
    let mut rows: Vec<[f64; 9]> = (0..6)
        .map(|i| {
            let mut row = [0.0; 9];
            for (j, b) in binomial.iter().enumerate() {
                row[j] = b * t[i].powi(j as i32) * (1.0 - t[i]).powi(5 - j as i32);
            }
            row[6..].copy_from_slice(&points[i]);
            row
        })
        .collect();
    for column in 0..6 {
        let pivot = (column..6).max_by(|&a, &b| rows[a][column].abs().total_cmp(&rows[b][column].abs())).unwrap();
        rows.swap(column, pivot);
        let lead = rows[column][column];
        rows[column] = rows[column].map(|v| v / lead);
        for r in 0..6 {
            if r != column {
                let factor = rows[r][column];
                let pivot_row = rows[column];
                for (value, p) in rows[r].iter_mut().zip(pivot_row) {
                    *value -= factor * p;
                }
            }
        }
    }
    rows.iter().map(|row| [row[6], row[7], row[8]]).collect()
}

/// P16 case 6: six half-nose sections on the planes y = 0 to 128, each a line along its
/// flat bottom z = 10, a cubic over its top and a line down its inner side on x = 0,
/// guided by quintics through the sections' points, over the top in x = 0 and along the
/// bottom corner in z = 10. Each guide lies in a plane the plain loft keeps, so each
/// station is sized along the planes and not turned: no point of the guided loft passes
/// x = 0 or z = 10.
#[test]
fn p16_a_half_nose_on_two_guides_keeps_its_flat_sides() {
    let ys = [0.0, 30.0, 60.0, 90.0, 115.0, 128.0];
    let widths = [21.0, 19.5, 16.5, 12.5, 8.5, 5.5];
    let heights = [40.0, 39.0, 36.0, 31.0, 23.0, 18.0];
    let mut doc = blank();
    for i in 0..6 {
        let (w, h) = (widths[i], heights[i]);
        // Decimals as a person types them, as in Catallax's case.
        let decimal = |v: f64| (v * 1e6).round() / 1e6;
        let rise = decimal(10.0 + 0.55 * (h - 10.0));
        sketch(
            &mut doc,
            "front",
            -ys[i],
            vec![
                line([0.0, 10.0], [w, 10.0]),
                controls(&[[w, 10.0], [w, rise], [decimal(0.55 * w), h], [0.0, h]]),
                line([0.0, h], [0.0, 10.0]),
            ],
        );
    }
    let t = ys.map(|y| y / 128.0);
    let guide = |at: &dyn Fn(usize) -> [f64; 3]| {
        let points: [[f64; 3]; 6] = std::array::from_fn(at);
        spline_path(&quintic_through(&points, &t))
    };
    let rails = vec![guide(&|i| [0.0, ys[i], heights[i]]), guide(&|i| [widths[i], ys[i], 10.0])];
    let profiles: Vec<String> = (1..=6).map(|i| format!("Sketch{i}")).collect();
    let profiles: Vec<&str> = profiles.iter().map(String::as_str).collect();
    let (plain, guided) = plain_then_guided(&mut doc, &profiles, rails);
    assert!(plain > 0.0 && guided > 0.0);
    // The mesh on screen, whose single-precision points sit within 1e-5 mm of the body.
    let mesh = doc.kernel().tessellate(doc.display_body().unwrap(), &Default::default()).unwrap();
    let low = |axis: usize| mesh.positions.iter().map(|p| f64::from(p[axis])).fold(f64::INFINITY, f64::min);
    assert!(low(0) >= -1e-4, "the inner side leaves x = 0: {}", low(0));
    assert!(low(2) >= 10.0 - 1e-4, "the bottom leaves z = 10: {}", low(2));
}

/// P16 case 7: a rectangle across y = 0 and a trapezoid across z = 0. Their corresponding
/// corners join along lines off any plane, so the exact loft has no proof for them and
/// the loft is fitted. A straight guide through the corresponding points (0, 0, 10) and
/// (0, 10, 0) is that loft's own edge. Both hold
/// ∫ over x in [-2, 2] of (20 (22.5 + 1.25 x) − 100) / 2 = 700 mm³.
#[test]
fn p16_sections_at_right_angles_build_with_and_without_a_guide() {
    let mut doc = blank();
    polygon(&mut doc, "front", 0.0, &[[-2.0, 10.0], [2.0, 10.0], [2.0, 20.0], [-2.0, 20.0]]);
    polygon(&mut doc, "top", 0.0, &[[-2.0, 10.0], [2.0, 10.0], [2.0, 25.0], [-2.0, 20.0]]);
    apply(&mut doc, "loft", json!({"profiles":["Sketch1","Sketch2"]}));
    assert!(matches!(checked(&doc), BodyAccuracy::Approximate { .. }));
    assert!((volume(&doc) - 700.0).abs() < 0.1, "{}", volume(&doc));
    let rail = straight([0.0, 0.0, 10.0], [0.0, 10.0, 0.0]);
    apply(
        &mut doc,
        "edit_loft",
        json!({"feature":"Loft1","profiles":["Sketch1","Sketch2"],"shape":"ruled","rails":[rail]}),
    );
    assert!(matches!(checked(&doc), BodyAccuracy::Approximate { .. }));
    assert!((volume(&doc) - 700.0).abs() < 0.1, "{}", volume(&doc));
    let reopened = saved_and_reopened(&mut doc, "right-angles");
    assert!((volume(&reopened) - 700.0).abs() < 0.1);
}

/// P16 case 9: six straight guides from rational points of a circle of radius 5 at z = 0
/// to the points above them on a circle of radius 10 at z = 10. Each station is the
/// frustum's own circle: 1750π/3 mm³.
#[test]
fn p16_six_guides_round_a_circle_frustum() {
    let mut doc = blank();
    for (z, d) in [(0.0, 10.0), (10.0, 20.0)] {
        apply(
            &mut doc,
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[{"shape":"circle","center":[0.0, 0.0, z],"diameter":d}]}),
        );
    }
    let points = [[5.0, 0.0], [3.0, 4.0], [-3.0, 4.0], [-5.0, 0.0], [-3.0, -4.0], [3.0, -4.0]];
    let rails = points.iter().map(|&[x, y]| straight([x, y, 0.0], [2.0 * x, 2.0 * y, 10.0])).collect();
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], rails);
    let expected = 1750.0 * std::f64::consts::PI / 3.0;
    assert!((plain - expected).abs() < 1e-3, "{plain}");
    assert!((guided - expected).abs() < 2.0, "{guided}");
}

/// P16 case 11: triangles (10, 0), (0, 10), (-10, 0) at z = 0, 20 and 40 with straight
/// guides up their corners keep the prism of 4000 mm³.
#[test]
fn p16_three_guides_up_a_column_of_triangles_keep_the_prism() {
    let mut doc = blank();
    for z in [0.0, 20.0, 40.0] {
        polygon(&mut doc, "top", z, &[[10.0, 0.0], [0.0, 10.0], [-10.0, 0.0]]);
    }
    let rails = [[10.0, 0.0], [0.0, 10.0], [-10.0, 0.0]].iter().map(|&[x, y]| straight([x, y, 0.0], [x, y, 40.0]));
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2", "Sketch3"], rails.collect());
    assert!((plain - 4000.0).abs() < 1e-6, "{plain}");
    assert!((guided - 4000.0).abs() < 1.0, "{guided}");
}

/// Simpson's rule on [0, 1].
fn simpson(f: &dyn Fn(f64) -> f64) -> f64 {
    let n = 400;
    let h = 1.0 / f64::from(n);
    (0..=n)
        .map(|i| {
            let weight = if i == 0 || i == n {
                1.0
            } else if i % 2 == 1 {
                4.0
            } else {
                2.0
            };
            weight * f(f64::from(i) * h)
        })
        .sum::<f64>()
        * h
        / 3.0
}

/// P16 case 12: the chord from (10, 0) to (0, 10) at z = 0 and the quarter arc between the
/// same points at z = 40, each closed by the radii, with straight guides up the three
/// corners. The guided loft is the plain one; at height 40v its section is bounded by the
/// radii and (1 − v) C(u) + v A(u), the chord C and the arc A at one parameter, where A is
/// the rational quadratic with middle weight sqrt(1/2).
#[test]
fn p16_three_guides_join_a_chord_to_a_quarter_arc() {
    let mut doc = blank();
    sketch(
        &mut doc,
        "top",
        0.0,
        vec![line([10.0, 0.0], [0.0, 10.0]), line([0.0, 10.0], [0.0, 0.0]), line([0.0, 0.0], [10.0, 0.0])],
    );
    sketch(
        &mut doc,
        "top",
        40.0,
        vec![arc([0.0, 0.0], [10.0, 0.0], [0.0, 10.0]), line([0.0, 10.0], [0.0, 0.0]), line([0.0, 0.0], [10.0, 0.0])],
    );
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let quarter = |u: f64| {
        let (a, b, c) = ((1.0 - u) * (1.0 - u), 2.0 * w * u * (1.0 - u), u * u);
        let weight = a + b + c;
        [(10.0 * a + 10.0 * b) / weight, (10.0 * b + 10.0 * c) / weight]
    };
    let section = |v: f64, u: f64| {
        let a = quarter(u);
        [(1.0 - v) * 10.0 * (1.0 - u) + v * a[0], (1.0 - v) * 10.0 * u + v * a[1]]
    };
    let area = |v: f64| {
        simpson(&|u: f64| {
            let h = 1e-6;
            let p = section(v, u);
            let (lo, hi) = (section(v, (u - h).max(0.0)), section(v, (u + h).min(1.0)));
            let span = (u + h).min(1.0) - (u - h).max(0.0);
            let d = [(hi[0] - lo[0]) / span, (hi[1] - lo[1]) / span];
            (p[0] * d[1] - p[1] * d[0]) / 2.0
        })
    };
    let expected = 40.0 * simpson(&area);
    let rails = [[10.0, 0.0], [0.0, 10.0], [0.0, 0.0]].iter().map(|&[x, y]| straight([x, y, 0.0], [x, y, 40.0]));
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], rails.collect());
    assert!((plain - expected).abs() < 0.5, "{plain} against {expected}");
    assert!((guided - expected).abs() < 0.5, "{guided} against {expected}");
}

/// A cubic quarter arc of radius `r` as solidcore draws it: (r, 0), (r, kr), (kr, r), (0, r).
fn cubic_quarter(r: f64) -> [[f64; 2]; 4] {
    let k = 0.5522847498 * r;
    [[r, 0.0], [r, k], [k, r], [0.0, r]]
}

fn bezier_at(p: &[[f64; 2]; 4], t: f64) -> [f64; 2] {
    let s = 1.0 - t;
    let b = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    std::array::from_fn(|axis| p.iter().zip(b).map(|(p, b)| p[axis] * b).sum())
}

/// P16 cases 13 and 14: quarter discs of radius 5 at z = 0 and 10 at z = 10, each arc one
/// cubic span, with `count` guides from the arcs' points at equal parameters. The guides
/// are straight up the wall except the one at `bulging`, which passes 1.3 times as far out
/// half way up. The plain loft is the frustum 70A/3 of the lower area A, and the bulge
/// only adds volume.
fn guides_on_quarter_arcs(count: usize, bulging: usize) {
    let mut doc = blank();
    for (z, r) in [(0.0, 5.0), (10.0, 10.0)] {
        let p = cubic_quarter(r);
        sketch(&mut doc, "top", z, vec![controls(&p), line([0.0, r], [0.0, 0.0]), line([0.0, 0.0], [r, 0.0])]);
    }
    let (lower, upper) = (cubic_quarter(5.0), cubic_quarter(10.0));
    let rails = (0..count)
        .map(|i| {
            let t = i as f64 / (count - 1) as f64;
            let ([ax, ay], [bx, by]) = (bezier_at(&lower, t), bezier_at(&upper, t));
            let (a, b) = ([ax, ay, 0.0], [bx, by, 10.0]);
            if i == bulging {
                let apex = [0.65 * (a[0] + b[0]), 0.65 * (a[1] + b[1]), 5.0];
                let via: [f64; 3] = std::array::from_fn(|k| 2.0 * apex[k] - 0.5 * (a[k] + b[k]));
                arch(a, via, b)
            } else {
                straight(a, b)
            }
        })
        .collect();
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2"], rails);
    let area = simpson(&|t: f64| {
        let h = 1e-6;
        let p = bezier_at(&lower, t);
        let (lo, hi) = (bezier_at(&lower, (t - h).max(0.0)), bezier_at(&lower, (t + h).min(1.0)));
        let span = (t + h).min(1.0) - (t - h).max(0.0);
        (p[0] * (hi[1] - lo[1]) - p[1] * (hi[0] - lo[0])) / span / 2.0
    });
    assert!((plain - 70.0 * area / 3.0).abs() < 1e-3, "{plain} against {}", 70.0 * area / 3.0);
    assert!(guided > plain, "{guided} against the plain {plain}");
}

#[test]
fn p16_eleven_guides_on_quarter_arcs_one_bulging() {
    guides_on_quarter_arcs(11, 5);
}

#[test]
fn p16_sixteen_guides_on_quarter_arcs_one_bulging() {
    guides_on_quarter_arcs(16, 8);
}

/// The quadratic through three points, passing the middle one at parameter 12/35, where a
/// guide from x = 30 to x = 380 meets x = 150.
fn through(p: [[f64; 3]; 3]) -> Value {
    let t = 12.0 / 35.0;
    let s = 1.0 - t;
    let via: [f64; 3] = std::array::from_fn(|k| (p[1][k] - s * s * p[0][k] - t * t * p[2][k]) / (2.0 * t * s));
    arch(p[0], via, p[2])
}

/// P16 case 15: a fuselage of sections across x = 30, 150 and 380, centred at heights 0, 5
/// and 5: an ellipse 22 by 20 and circles of radius 40 and 10. Four quadratic guides pass
/// through the sections' quarter points along +y, over the top, along -y and under the
/// bottom. Corresponding points interpolate linearly between parallel sections, so the
/// plain loft holds Σ h/6 (A0 + 4Am + A1) = 276200π mm³.
#[test]
fn p16_four_guides_follow_a_fuselage_of_ellipses() {
    let at = [(30.0, 0.0, 22.0, 20.0), (150.0, 5.0, 40.0, 40.0), (380.0, 5.0, 10.0, 10.0)];
    let mut doc = blank();
    for &(x, z, a, b) in &at {
        // The right plane's u is y and its v is z.
        let kind = if a == b {
            json!({"type":"circle","center":uv([0.0, z]),"radius":a})
        } else {
            json!({"type":"ellipse","center":uv([0.0, z]),"major":uv([a, z]),"minor":uv([0.0, z + b])})
        };
        sketch(&mut doc, "right", x, vec![json!({"tool":"add","kind":kind,"construction":false})]);
    }
    let quarter = |dy: f64, dz: f64| -> [[f64; 3]; 3] {
        std::array::from_fn(|i| {
            let (x, z, a, b) = at[i];
            [x, dy * a, z + dz * b]
        })
    };
    let rails = vec![
        through(quarter(1.0, 0.0)),
        through(quarter(0.0, 1.0)),
        through(quarter(-1.0, 0.0)),
        through(quarter(0.0, -1.0)),
    ];
    let (plain, guided) = plain_then_guided(&mut doc, &["Sketch1", "Sketch2", "Sketch3"], rails);
    let expected = 276_200.0 * std::f64::consts::PI;
    assert!((plain - expected).abs() < expected * 1e-6, "{plain}");
    // The guides pass through the quarter points as curves, so the guided loft swells
    // past the ruled one between the sections.
    assert!(guided > plain, "{guided} against the plain {plain}");
}

/// P19 A2: a two-segment path across a 20 by 20 by 10 block's top and down its right side
/// divides both faces where it lies, keeps the volume, and follows its corner.
#[test]
fn p19_a_path_over_an_edge_divides_both_faces() {
    let mut doc = block(20.0, 20.0, 10.0);
    let path = |corner: [f64; 3]| json!({"start":[0,10,10],"segments":[{"kind":"line","to":corner},{"kind":"line","to":[20,10,0]}]});
    apply(&mut doc, "imprint", json!({"path":path([20.0, 10.0, 10.0])}));
    assert_eq!(face_count(&doc), 8, "the top and the side in two");
    let imprint = last_feature(&doc);
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":path([20.0, 14.0, 10.0])}));
    assert_eq!(face_count(&doc), 8);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    assert!(near(volume(&doc), 4000.0));
}

/// P19 A3: an open cubic spline from the top's left edge to its right edge divides it,
/// keeps the volume, and follows a moved control point.
#[test]
fn p19_an_open_spline_on_the_top_divides_it() {
    let mut doc = block(20.0, 20.0, 10.0);
    let path = |control: [f64; 3]| spline_path(&[[0.0, 5.0, 10.0], control, [13.0, 20.0, 10.0], [20.0, 15.0, 10.0]]);
    apply(&mut doc, "imprint", json!({"path":path([7.0, 0.0, 10.0])}));
    assert_eq!(face_count(&doc), 7, "the top in two");
    let imprint = last_feature(&doc);
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":path([7.0, 2.0, 10.0])}));
    assert_eq!(face_count(&doc), 7);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    assert!(near(volume(&doc), 4000.0));
}

/// P19 B2: a line projected down across the top of a 40 by 20 by 20 block and the 6 mm
/// round on its front edge divides both, keeps 16000 − 40 (36 − 9π) mm³, and follows the
/// line when it moves.
#[test]
fn p19_a_line_projected_across_a_round_divides_the_top_and_the_round() {
    let mut doc = block(40.0, 20.0, 20.0);
    let edge = edge_named(&doc, |e| near(e.bbox.min.y, 0.0) && near(e.bbox.max.y, 0.0) && near(e.bbox.min.z, 20.0));
    apply(&mut doc, "fillet", json!({"edges":[edge],"radius":6}));
    let top = faces_named(&doc, |f| f.surface == SurfaceKind::Plane && near(f64::from(f.centroid.z), 20.0));
    let round = faces_named(&doc, |f| f.surface == SurfaceKind::Cylinder);
    let faces: Vec<String> = top.into_iter().chain(round).collect();
    let path = |from: [f64; 3], to: [f64; 3]| json!({"start":from,"end":to});
    apply(
        &mut doc,
        "imprint",
        json!({"path":path([10.0, -5.0, 30.0], [30.0, 25.0, 30.0]),"direction":[0,0,-1],"faces":faces}),
    );
    assert_eq!(face_count(&doc), 9, "the top and the round in two");
    let imprint = last_feature(&doc);
    apply(
        &mut doc,
        "imprint",
        json!({"feature":imprint,"path":path([16.0, -5.0, 30.0], [36.0, 25.0, 30.0]),"direction":[0,0,-1]}),
    );
    assert_eq!(face_count(&doc), 9);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    let expected = 16000.0 - 40.0 * (36.0 - 9.0 * std::f64::consts::PI);
    assert!((volume(&doc) - expected).abs() < 1e-6, "{}", volume(&doc));
    let reopened = saved_and_reopened(&mut doc, "round-imprint");
    assert_eq!(face_count(&reopened), 9);
}

/// P19 B3: a dome of radius 10, revolved from a quarter disc. A line projected down
/// across it, then a circle, divide it in three; the circle's radius goes from 4 to 5.
#[test]
fn p19_a_line_and_a_circle_projected_onto_a_dome_divide_it_in_three() {
    let mut doc = blank();
    sketch(
        &mut doc,
        "front",
        0.0,
        vec![arc([0.0, 0.0], [10.0, 0.0], [0.0, 10.0]), line([0.0, 10.0], [0.0, 0.0]), line([0.0, 0.0], [10.0, 0.0])],
    );
    apply(
        &mut doc,
        "revolve",
        json!({"sketch":"Sketch1","axis_origin":[0,0,0],"axis_direction":[0,0,1],"angle_deg":360}),
    );
    assert_eq!(face_count(&doc), 2, "the dome and its base");
    let dome = |doc: &Document| faces_named(doc, |f| f.surface == SurfaceKind::Sphere);
    let across = json!({"start":[-15,6,20],"end":[15,6,20]});
    let faces = dome(&doc);
    apply(&mut doc, "imprint", json!({"path":across,"direction":[0,0,-1],"faces":faces}));
    assert_eq!(face_count(&doc), 3);
    let circle = |r: f64| {
        let half = json!({"kind":"arc","centre":[0,0,20],"axis":[0,0,1],"turn":"half"});
        json!({"start":[r,0.0,20.0],"segments":[half, half]})
    };
    let faces = dome(&doc);
    apply(&mut doc, "imprint", json!({"path":circle(4.0),"direction":[0,0,-1],"faces":faces}));
    assert_eq!(face_count(&doc), 4, "the dome in three");
    let imprint = last_feature(&doc);
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":circle(5.0),"direction":[0,0,-1]}));
    assert_eq!(face_count(&doc), 4);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    assert!((volume(&doc) - 2000.0 * std::f64::consts::PI / 3.0).abs() < 1e-6, "{}", volume(&doc));
}

/// P19 B4: a boss of radius 10 and height 10 with a 3 mm round on its top rim. A line
/// through the axis, projected down onto the round, cuts its band along two meridians;
/// turning the line follows.
#[test]
fn p19_a_line_through_the_axis_divides_a_rounded_rim() {
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":20}]}));
    apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
    let rim = edge_named(&doc, |e| padded(e.bbox.min.z, 10.0) && padded(e.bbox.max.z, 10.0));
    apply(&mut doc, "fillet", json!({"edges":[rim],"radius":3}));
    let before = volume(&doc);
    let round = faces_named(&doc, |f| f.surface == SurfaceKind::Torus);
    let across = |[x, y]: [f64; 2]| json!({"start":[-x,-y,20.0],"end":[x,y,20.0]});
    apply(&mut doc, "imprint", json!({"path":across([15.0, 0.0]),"direction":[0,0,-1],"faces":round}));
    assert_eq!(face_count(&doc), 5, "the band in two");
    let imprint = last_feature(&doc);
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":across([12.0, 9.0]),"direction":[0,0,-1]}));
    assert_eq!(face_count(&doc), 5);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    assert!((volume(&doc) - before).abs() < 1e-6, "{} against {before}", volume(&doc));
}

/// The cubic spline a block's B5 and C2 sheets sweep, with `control` as its second
/// control point.
fn wave(control: [f64; 3]) -> Value {
    spline_path(&[[-5.0, 6.0, 5.0], control, [15.0, 6.0, 5.0], [25.0, 14.0, 5.0]])
}

/// P19 B5: a line projected down onto the spline face a split leaves on a block divides
/// it from its top edge to its bottom edge, and follows the line.
#[test]
fn p19_a_line_projected_onto_a_spline_face_divides_it() {
    let mut doc = block(20.0, 20.0, 10.0);
    apply(&mut doc, "split", json!({"path":wave([5.0, 14.0, 5.0]),"direction":[0,0,1],"keep_above":true}));
    assert_eq!(face_count(&doc), 6);
    let cut = faces_named(&doc, |f| f.surface == SurfaceKind::Spline);
    let across = |x: f64| json!({"start":[x,-5.0,20.0],"end":[x,25.0,20.0]});
    apply(&mut doc, "imprint", json!({"path":across(10.0),"direction":[0,0,-1],"faces":cut}));
    assert_eq!(face_count(&doc), 7, "the spline face in two");
    let imprint = last_feature(&doc);
    apply(&mut doc, "imprint", json!({"feature":imprint,"path":across(8.0),"direction":[0,0,-1]}));
    assert_eq!(face_count(&doc), 7);
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
}

/// P19 C2: a block split by the sheet a cubic spline sweeps along z. Above, the side the
/// sheet's normal faces, keeps y = 0; below keeps y = 20. Moving a control point follows.
#[test]
fn p19_a_spline_sheet_splits_a_block() {
    for keep_above in [true, false] {
        let mut doc = block(20.0, 20.0, 10.0);
        apply(&mut doc, "split", json!({"path":wave([5.0, 14.0, 5.0]),"direction":[0,0,1],"keep_above":keep_above}));
        assert_eq!(face_count(&doc), 6);
        assert_eq!(checked(&doc), BodyAccuracy::Exact);
        let bbox = bounds(&doc);
        if keep_above {
            assert!(padded(bbox.min.y, 0.0) && bbox.max.y < 19.0, "{bbox:?}");
        } else {
            assert!(padded(bbox.max.y, 20.0) && bbox.min.y > 1.0, "{bbox:?}");
            let split = last_feature(&doc);
            apply(
                &mut doc,
                "split",
                json!({"feature":split,"path":wave([5.0, 18.0, 5.0]),"direction":[0,0,1],"keep_above":false}),
            );
            assert_eq!(face_count(&doc), 6);
            let reopened = saved_and_reopened(&mut doc, "spline-split");
            assert_eq!(face_count(&reopened), 6);
        }
    }
}

/// P19 C3: a round bar of radius 5 along x from 0 to 40, split by the cylinder of radius
/// 22 an arc in the xz plane sweeps along y. The two sides make up the bar's 1000π mm³,
/// and each shows on screen with a display mesh that closes. The side below is the lens
/// inside the cylinder, whose piece of the bar's cylinder crosses that cylinder's seam
/// inside the face; moving the arc's centre down shrinks it.
#[test]
fn p19_a_cylinder_across_a_round_bar_splits_it() {
    let path = |z: f64| json!({"start":[-2.0,0.0,z],"segments":[{"kind":"arc","centre":[20.0,0.0,z],"axis":[0,1,0],"turn":"half"}]});
    let mut sides = Vec::new();
    for keep_above in [true, false] {
        let mut doc = blank();
        sketch(
            &mut doc,
            "right",
            0.0,
            vec![
                json!({"tool":"add","kind":{"type":"circle","center":uv([0.0, 0.0]),"radius":5},"construction":false}),
            ],
        );
        apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":40,"flip":false}));
        apply(&mut doc, "split", json!({"path":path(-20.0),"direction":[0,1,0],"keep_above":keep_above}));
        assert_eq!(checked(&doc), BodyAccuracy::Exact);
        displayed(&doc);
        sides.push(volume(&doc));
        if !keep_above {
            let split = last_feature(&doc);
            apply(
                &mut doc,
                "split",
                json!({"feature":split,"path":path(-21.0),"direction":[0,1,0],"keep_above":false}),
            );
            assert_eq!(checked(&doc), BodyAccuracy::Exact);
            displayed(&doc);
            assert!(volume(&doc) < sides[1], "a lower arc leaves less of the bar inside it");
            let reopened = saved_and_reopened(&mut doc, "bar-below");
            displayed(&reopened);
        }
    }
    assert!((sides[0] + sides[1] - 1000.0 * std::f64::consts::PI).abs() < 1e-6, "{sides:?}");
}

/// P19 C4: a 40 by 20 by 10 slab split by a wavy sheet that dips into its top twice: two
/// lenses above the sheet, the rest below. Each dip is a quadratic span, lowest at
/// 7 + depth/2. Deepening the dips from 2 to 0 follows.
#[test]
fn p19_a_wavy_sheet_cuts_two_lenses_from_a_slab() {
    let path = |depth: f64| {
        let dip = |from: f64, to: f64| {
            json!({"kind":"spline","degree":2,"control_points":[[from,10.0,14.0],[(from + to) / 2.0,10.0,depth],[to,10.0,14.0]],
                "weights":[1,1,1],"knots":[0,0,0,1,1,1]})
        };
        json!({"start":[-5.0,10.0,14.0],"segments":[dip(-5.0, 20.0), dip(20.0, 45.0)]})
    };
    let mut doc = block(40.0, 20.0, 10.0);
    apply(&mut doc, "split", json!({"path":path(2.0),"direction":[0,1,0],"keep_above":true}));
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    let bbox = bounds(&doc);
    assert!(padded(bbox.min.z, 8.0) && padded(bbox.max.z, 10.0), "two lenses over z = 8: {bbox:?}");
    let mut doc = block(40.0, 20.0, 10.0);
    apply(&mut doc, "split", json!({"path":path(2.0),"direction":[0,1,0],"keep_above":false}));
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
    assert!(padded(bounds(&doc).min.z, 0.0) && padded(bounds(&doc).max.z, 10.0));
    let split = last_feature(&doc);
    apply(&mut doc, "split", json!({"feature":split,"path":path(0.0),"direction":[0,1,0],"keep_above":false}));
    assert_eq!(checked(&doc), BodyAccuracy::Exact);
}
