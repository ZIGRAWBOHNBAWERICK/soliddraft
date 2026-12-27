//! Offset spline curves (ROADMAP 6.10): the examples O1 to O7 the owner agreed on 18
//! December 2026, through the app's Imprint, Split and Sweep commands with an offset path.
//! Each example but O5 builds on a 40 x 30 x 10 block, is checked, and follows one edit.
//!
//! The checks read the part as the app shows it: the faces of the block's top, the
//! curves the imprints and splits leave there, each sampled along its exact curve and
//! measured in plan against the path as drawn, the volume and the STEP file.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::{Document, NamedFace};
use soliddraft_app::geometry_message::for_user;
use soliddraft_assistant::{Caller, ToolHost, ToolOutput};
use soliddraft_kernel_api::{BodyAccuracy, BodyKind, FaceInfo, FaceRole, SurfaceKind, TessellationParams, Topology};

type P = [f64; 3];

fn blank() -> Document {
    Document::new("Offset paths", soliddraft_app::startup::kernel())
}

fn invoke(doc: &mut Document, verb: &str, input: Value) -> ToolOutput {
    CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None }.call(
        verb,
        input,
        &Caller::Mcp { client: "offset paths".into() },
    )
}

fn apply(doc: &mut Document, verb: &str, input: Value) {
    let answer = invoke(doc, verb, input);
    assert!(!answer.is_error, "{verb}: {}", answer.content);
    let reply: Value = serde_json::from_str(&answer.content).unwrap();
    assert_eq!(reply["status"], "applied", "{verb}: {reply}");
}

/// Asks for an edit the agreed answer refuses: the user reads `message` and the part
/// stays as it was.
fn refused(doc: &mut Document, verb: &str, input: Value, message: &str) {
    let before = doc.model().part_json();
    let answer = invoke(doc, verb, input);
    assert!(answer.is_error && for_user(&answer.content).contains(message), "{verb}: {}", answer.content);
    assert!(!answer.content.contains("offset.") && !answer.content.contains("Catallax"), "{}", answer.content);
    assert_eq!(doc.model().part_json(), before);
}

fn topology(doc: &Document) -> Topology {
    doc.kernel().topology(doc.display_body().expect("the edit must reach the viewport")).unwrap()
}

/// The body is a valid solid built exactly.
fn checked(doc: &Document) {
    let body = doc.display_body().expect("the edit must reach the viewport");
    let check = doc.kernel().validate(body).unwrap();
    assert!(check.valid, "{:?}", check.issues);
    assert_eq!(check.kind, BodyKind::Solid);
    assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
}

fn volume(doc: &Document) -> f64 {
    doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark()
}

/// The part writes as one STEP solid within tolerance.
fn exported(doc: &Document) {
    let export = doc.kernel().export_step(doc.display_body().unwrap(), &Default::default()).unwrap();
    assert!(export.report.within_tolerance);
    assert_eq!(export.report.solids, 1);
}

fn saved_and_reopened(doc: &mut Document, name: &str) -> Document {
    let path = std::env::temp_dir().join(format!("offset-{name}-{}.dwprt", std::process::id()));
    assert!(!invoke(doc, "save", json!({"path":path})).is_error);
    let mut reopened = blank();
    assert!(!invoke(&mut reopened, "open", json!({"path":path})).is_error);
    std::fs::remove_file(path).unwrap();
    assert!(reopened.model().part_json().contains("soliddraft-part/11"), "a part with an offset path is format 11");
    reopened
}

/// The 40 x 30 x 10 block from the origin.
fn block() -> Document {
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","shapes":[{"shape":"rectangle","center":[20.0, 15.0, 0.0],"width":40,"height":30}]}),
    );
    apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":10,"flip":false}));
    doc
}

/// One piece of a path drawn here: a line to a point, one cubic Bézier span through the
/// last three of its controls, or a quarter turn counterclockwise about +z.
#[derive(Clone)]
enum Piece {
    Line(P),
    Cubic([P; 3]),
    Quarter { centre: P },
}

#[derive(Clone)]
struct Path {
    start: P,
    pieces: Vec<Piece>,
}

impl Path {
    /// The path as the Imprint and Split commands take it.
    fn json(&self) -> Value {
        let mut from = self.start;
        let segments: Vec<Value> = self
            .pieces
            .iter()
            .map(|piece| {
                let segment = match piece {
                    Piece::Line(to) => json!({"kind":"line","to":to}),
                    Piece::Cubic(c) => json!({"kind":"spline","degree":3,"control_points":[from, c[0], c[1], c[2]],
                        "weights":[1, 1, 1, 1],"knots":[0, 0, 0, 0, 1, 1, 1, 1]}),
                    Piece::Quarter { centre } => {
                        json!({"kind":"arc","centre":centre,"axis":[0, 0, 1],"turn":"quarter"})
                    }
                };
                from = *self.dense_piece(piece, from, 1).last().unwrap();
                segment
            })
            .collect();
        json!({"start":self.start,"segments":segments})
    }

    /// The path moved `distance` square to +z.
    fn offset(&self, distance: f64) -> Value {
        let mut path = self.json();
        path["offset"] = json!({"distance":distance,"direction":[0, 0, 1]});
        path
    }

    /// `n` points along a piece that starts at `from`, ending at its end.
    fn dense_piece(&self, piece: &Piece, from: P, n: usize) -> Vec<P> {
        (1..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                match piece {
                    Piece::Line(to) => std::array::from_fn(|k| from[k] + t * (to[k] - from[k])),
                    Piece::Cubic([b, c, d]) => {
                        let s = 1.0 - t;
                        std::array::from_fn(|k| {
                            s * s * s * from[k] + 3.0 * s * s * t * b[k] + 3.0 * s * t * t * c[k] + t * t * t * d[k]
                        })
                    }
                    Piece::Quarter { centre } => {
                        let (sin, cos) = (std::f64::consts::FRAC_PI_2 * t).sin_cos();
                        let (u, v) = (from[0] - centre[0], from[1] - centre[1]);
                        [centre[0] + cos * u - sin * v, centre[1] + sin * u + cos * v, from[2]]
                    }
                }
            })
            .collect()
    }

    /// The path as a polyline of `n` points a piece.
    fn dense(&self, n: usize) -> Vec<P> {
        let mut points = vec![self.start];
        for piece in &self.pieces {
            let from = *points.last().unwrap();
            points.extend(self.dense_piece(piece, from, n));
        }
        points
    }
}

/// The plan distance from `p` to a polyline, signed positive on the polyline's right seen
/// from +z, the side a positive offset moves to.
fn plan_offset(polyline: &[P], p: P) -> f64 {
    let (mut best, mut side) = (f64::INFINITY, 1.0);
    for w in polyline.windows(2) {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let r = [p[0] - w[0][0], p[1] - w[0][1]];
        let l = d[0] * d[0] + d[1] * d[1];
        let s = if l > 0.0 { ((r[0] * d[0] + r[1] * d[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
        let gap = (r[0] - s * d[0]).hypot(r[1] - s * d[1]);
        if gap < best {
            best = gap;
            side = if d[0] * r[1] - d[1] * r[0] < 0.0 { 1.0 } else { -1.0 };
        }
    }
    best * side
}

/// The fitted offset is within 1/1000 mm of the true one.
const WITHIN: f64 = 1.1e-3;

/// The curves an imprint or a split leaves inside the block's top, as the signed plan
/// distance of each from `source`: every sampled point of a curve lies that far from the
/// path as drawn, at the top's height. Sorted, with repeats.
fn top_curves(doc: &Document, source: &Path) -> Vec<f64> {
    let dense = source.dense(2000);
    let body = doc.display_body().unwrap();
    let polylines = doc.kernel().rendering_edges(body, &TessellationParams::default()).unwrap();
    // Boxes round curved edges are padded by 0.01 mm.
    let rim = |lo: f64, hi: f64, at: &[f64]| hi - lo < 0.03 && at.iter().any(|a| ((lo + hi) / 2.0 - a).abs() < 0.02);
    let mut distances: Vec<f64> = topology(doc)
        .edges
        .iter()
        .filter(|e| (e.bbox.min.z - 10.0).abs() < 0.02 && (e.bbox.max.z - 10.0).abs() < 0.02)
        .filter(|e| !rim(e.bbox.min.x, e.bbox.max.x, &[0.0, 40.0]) && !rim(e.bbox.min.y, e.bbox.max.y, &[0.0, 30.0]))
        .map(|e| {
            let line = polylines.iter().find(|p| p.edge == e.id).expect("every edge is drawn");
            let gaps: Vec<f64> = line.points.iter().map(|p| plan_offset(&dense, [p.x, p.y, p.z])).collect();
            let middle = gaps[gaps.len() / 2];
            for (p, gap) in line.points.iter().zip(&gaps) {
                assert!((gap - middle).abs() <= WITHIN, "{gap} against {middle} at {p:?}");
                assert!((p.z - 10.0).abs() < 1e-9, "{p:?} on the top");
            }
            middle
        })
        .collect();
    distances.sort_by(f64::total_cmp);
    distances
}

/// `curves` holds a curve at each of `expected`, and none elsewhere.
fn at_distances(curves: &[f64], expected: &[f64]) {
    for curve in curves {
        assert!(expected.iter().any(|e| (curve - e).abs() <= WITHIN), "a curve at {curve}: {curves:?}");
    }
    for e in expected {
        assert!(curves.iter().any(|curve| (curve - e).abs() <= WITHIN), "no curve at {e}: {curves:?}");
    }
}

/// The faces of the block's top.
fn top_faces(doc: &Document) -> Vec<FaceInfo> {
    topology(doc)
        .faces
        .into_iter()
        .filter(|f| {
            f.surface == SurfaceKind::Plane
                && f.normal.is_some_and(|n| n.z > 0.999)
                && (f.centroid.z - 10.0).abs() < 1e-6
        })
        .collect()
}

/// The names of the block's top faces, as a command takes them.
fn top_names(doc: &Document) -> Vec<String> {
    let mut names: Vec<String> = doc
        .faces
        .iter()
        .filter(|f: &&NamedFace| f.surface == SurfaceKind::Plane && (f64::from(f.centroid.z) - 10.0).abs() < 1e-4)
        .map(|f| format!("{} · {}", doc.feature(f.feature).unwrap().name, f.label))
        .collect();
    names.dedup();
    names
}

/// Imprints `paths` on the block's top, where they lie, as Imprint1, Imprint2 and so on.
fn imprinted(paths: &[Value]) -> Document {
    let mut doc = block();
    for path in paths {
        apply(&mut doc, "imprint", json!({"path":path}));
    }
    doc
}

/// Edits the imprint `feature` to take `path`.
fn reimprint(doc: &mut Document, feature: &str, path: Value) {
    apply(doc, "imprint", json!({"feature":feature,"path":path}));
}

/// The top divided into `pieces`, the block's other faces whole, its volume kept, and
/// the part written to STEP.
fn divided(doc: &Document, pieces: usize) {
    checked(doc);
    assert_eq!(top_faces(doc).len(), pieces);
    assert_eq!(topology(doc).faces.len(), 5 + pieces);
    assert!((volume(doc) - 12_000.0).abs() < 1e-6, "{}", volume(doc));
    exported(doc);
}

/// O1: an open cubic spline across the top, edge to edge and level at its ends; it and
/// its offsets by 3 either way are imprinted: a band of width 6 round the spline. The
/// edit takes the distance from 3 to 2.
#[test]
fn o1_a_band_round_a_spline_divides_the_top_and_follows_an_edit() {
    let path = Path {
        start: [0.0, 12.0, 10.0],
        pieces: vec![Piece::Cubic([[15.0, 12.0, 10.0], [25.0, 20.0, 10.0], [40.0, 20.0, 10.0]])],
    };
    let mut doc = imprinted(&[path.json(), path.offset(3.0), path.offset(-3.0)]);
    divided(&doc, 4);
    at_distances(&top_curves(&doc, &path), &[-3.0, 0.0, 3.0]);
    reimprint(&mut doc, "Imprint2", path.offset(2.0));
    reimprint(&mut doc, "Imprint3", path.offset(-2.0));
    divided(&doc, 4);
    at_distances(&top_curves(&doc, &path), &[-2.0, 0.0, 2.0]);
    let reopened = saved_and_reopened(&mut doc, "o1");
    assert_eq!(top_faces(&reopened).len(), 4);
    at_distances(&top_curves(&reopened, &path), &[-2.0, 0.0, 2.0]);
}

/// O2: a smooth path of a line, a tangent cubic, a tangent quarter arc and a line. Only
/// its offsets by 2 either way are imprinted; the edit takes them to 5/2.
#[test]
fn o2_a_smooth_mixed_path_offsets_both_ways_and_follows_an_edit() {
    let path = Path {
        start: [0.0, 8.0, 10.0],
        pieces: vec![
            Piece::Line([8.0, 8.0, 10.0]),
            Piece::Cubic([[13.0, 8.0, 10.0], [18.0, 14.0, 10.0], [24.0, 14.0, 10.0]]),
            Piece::Quarter { centre: [24.0, 24.0, 10.0] },
            Piece::Line([34.0, 30.0, 10.0]),
        ],
    };
    let mut doc = imprinted(&[path.offset(2.0), path.offset(-2.0)]);
    divided(&doc, 3);
    at_distances(&top_curves(&doc, &path), &[-2.0, 2.0]);
    reimprint(&mut doc, "Imprint1", path.offset(2.5));
    reimprint(&mut doc, "Imprint2", path.offset(-2.5));
    divided(&doc, 3);
    at_distances(&top_curves(&doc, &path), &[-2.5, 2.5]);
}

/// O3: a line, then a spline leaving it at a corner. Outside the corner the offset gains
/// an arc about it; inside, both offsets stop where they cross. The edit moves the corner
/// from x = 15 to 18.
#[test]
fn o3_corners_round_outside_and_trim_inside() {
    let path = |corner: f64| Path {
        start: [0.0, 10.0, 10.0],
        pieces: vec![
            Piece::Line([corner, 10.0, 10.0]),
            Piece::Cubic([[corner + 3.0, 16.0, 10.0], [28.0, 20.0, 10.0], [40.0, 20.0, 10.0]]),
        ],
    };
    let mut doc = imprinted(&[path(15.0).json(), path(15.0).offset(3.0), path(15.0).offset(-3.0)]);
    for corner in [15.0, 18.0] {
        if corner == 18.0 {
            reimprint(&mut doc, "Imprint1", path(corner).json());
            reimprint(&mut doc, "Imprint2", path(corner).offset(3.0));
            reimprint(&mut doc, "Imprint3", path(corner).offset(-3.0));
        }
        divided(&doc, 4);
        at_distances(&top_curves(&doc, &path(corner)), &[-3.0, 0.0, 3.0]);
        // The line turns left into the spline, so its right side, the positive offset, is
        // outside: an arc of radius 3 about the corner. Inside, the offset line at y = 13
        // ends short of the corner.
        let body = doc.display_body().unwrap();
        let polylines = doc.kernel().rendering_edges(body, &TessellationParams::default()).unwrap();
        let arc = polylines.iter().any(|line| {
            line.points.len() > 2
                && line.points.iter().all(|p| ((p.x - corner).hypot(p.y - 10.0) - 3.0).abs() <= WITHIN && p.y < 10.0)
        });
        assert!(arc, "an arc of radius 3 about the corner");
        let trimmed = polylines
            .iter()
            .filter(|line| line.points.iter().all(|p| (p.y - 13.0).abs() <= WITHIN && (p.z - 10.0).abs() < 1e-9))
            .map(|line| line.points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max))
            .collect::<Vec<_>>();
        assert!(!trimmed.is_empty() && trimmed.iter().all(|end| *end < corner), "{trimmed:?}");
    }
}

/// O4: a closed loop of four cubic splines near a circle of radius 8, offset outward and
/// inward; all three loops imprinted. The ring between the offsets holds 2 s L of the
/// loop's length L. The edit takes the distance from 2 to 3.
#[test]
fn o4_a_closed_loop_offsets_to_closed_loops_and_follows_an_edit() {
    let path = Path {
        start: [20.0, 7.0, 10.0],
        pieces: vec![
            Piece::Cubic([[24.4, 7.0, 10.0], [28.0, 10.6, 10.0], [28.0, 15.0, 10.0]]),
            Piece::Cubic([[28.0, 19.4, 10.0], [24.4, 23.0, 10.0], [20.0, 23.0, 10.0]]),
            Piece::Cubic([[15.6, 23.0, 10.0], [12.0, 19.4, 10.0], [12.0, 15.0, 10.0]]),
            Piece::Cubic([[12.0, 10.6, 10.0], [15.6, 7.0, 10.0], [20.0, 7.0, 10.0]]),
        ],
    };
    let length: f64 = path.dense(4000).windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
    let mut doc = imprinted(&[path.json(), path.offset(2.0), path.offset(-2.0)]);
    for distance in [2.0, 3.0] {
        if distance == 3.0 {
            reimprint(&mut doc, "Imprint2", path.offset(3.0));
            reimprint(&mut doc, "Imprint3", path.offset(-3.0));
        }
        divided(&doc, 4);
        // The loop runs counterclockwise, so a positive offset is outward.
        at_distances(&top_curves(&doc, &path), &[-distance, 0.0, distance]);
        // The block's top keeps its outline; the inward offset bounds a disc; the two
        // rings lie between.
        let mut top = top_faces(&doc);
        top.sort_by(|a, b| (a.bbox.max.x - a.bbox.min.x).total_cmp(&(b.bbox.max.x - b.bbox.min.x)));
        let ring = top[1].area + top[2].area;
        assert!((ring - 2.0 * distance * length).abs() < 0.01, "{ring} against {}", 2.0 * distance * length);
    }
}

/// O5: a cubic rising from z = 2, offset 4 square to z, with a 1 mm square profile swept
/// along the offset keeping its direction. Split and Imprint read only the shadow of a
/// path along their direction, so a sweep is the command that keeps the offset's heights.
/// The edit takes the rise from 6 to 9, and the part reopens.
#[test]
fn o5_a_rising_spline_offsets_square_to_the_direction_and_follows_an_edit() {
    let path = |rise: f64| Path {
        start: [0.0, 10.0, 2.0],
        pieces: vec![Piece::Cubic([[10.0, 10.0, 2.0], [40.0, 22.0, rise], [50.0, 22.0, rise]])],
    };
    let mut doc = blank();
    let square = json!({"shape":"rectangle","center":[0, 10, 2],"width":1,"height":1});
    apply(&mut doc, "sketch", json!({"plane":"right","shapes":[square]}));
    let sweep = |rise: f64, name: (&str, &str)| {
        let path = path(rise).offset(4.0);
        json!({name.0:name.1,"start":path["start"],"segments":path["segments"],"orientation":"fixed",
            "offset":path["offset"]})
    };
    apply(&mut doc, "sweep", sweep(6.0, ("sketch", "Sketch1")));
    follows_offset(&doc, &path(6.0), 4.0);
    apply(&mut doc, "edit_sweep", sweep(9.0, ("feature", "Sweep1")));
    follows_offset(&doc, &path(9.0), 4.0);
    let reopened = saved_and_reopened(&mut doc, "o5");
    follows_offset(&reopened, &path(9.0), 4.0);
}

/// The sweep of a 1 mm square centred on the start of `source`, a single cubic leaving
/// and reaching x = const square to x, along its offset by `distance` square to z. The true
/// offset moves each point of the path `distance` along the unit vector of T x z, which
/// is level: in plan the offset lies `distance` from the path, and it keeps the path's
/// heights. Each sampled point of an edge a corner of the square traces, carried back by
/// that corner, lies within the fit of the true offset. The body holds the square's area
/// times the offset's run along x.
fn follows_offset(doc: &Document, source: &Path, distance: f64) {
    checked(doc);
    let normal = |from: P, to: P| {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let length = dx.hypot(dy);
        [distance * dy / length, -distance * dx / length]
    };
    let dense = source.dense(4000);
    let Piece::Cubic([first, second, _]) = source.pieces[0] else { panic!("one cubic") };
    let start = source.start;
    let [nx, ny] = normal(start, first);
    let begins: P = [start[0] + nx, start[1] + ny, start[2]];
    let mut offset = vec![begins];
    offset.extend(dense.windows(2).map(|w| {
        let [nx, ny] = normal(w[0], w[1]);
        [(w[0][0] + w[1][0]) / 2.0 + nx, (w[0][1] + w[1][1]) / 2.0 + ny, (w[0][2] + w[1][2]) / 2.0]
    }));
    let end = *dense.last().unwrap();
    let [nx, ny] = normal(second, end);
    offset.push([end[0] + nx, end[1] + ny, end[2]]);
    let run = offset.last().unwrap()[0] - begins[0];
    let caps = [start[0], start[0] + run];
    let corners: Vec<P> = [(-0.5, -0.5), (-0.5, 0.5), (0.5, -0.5), (0.5, 0.5)]
        .map(|(y, z)| [start[0], start[1] + y, start[2] + z])
        .into();
    let body = doc.display_body().unwrap();
    let polylines = doc.kernel().rendering_edges(body, &TessellationParams::default()).unwrap();
    let mut traced = 0;
    for edge in topology(doc).edges {
        let (lo, hi) = (edge.bbox.min.x, edge.bbox.max.x);
        if hi - lo < 0.03 && caps.iter().any(|x| ((lo + hi) / 2.0 - x).abs() < 0.02) {
            continue;
        }
        traced += 1;
        let line = polylines.iter().find(|p| p.edge == edge.id).expect("every edge is drawn");
        for p in &line.points {
            let gap = corners
                .iter()
                .map(|c| gap_3d(&offset, [p.x - c[0] + begins[0], p.y - c[1] + begins[1], p.z - c[2] + begins[2]]))
                .fold(f64::INFINITY, f64::min);
            assert!(gap <= WITHIN, "{p:?} is {gap} from the offset");
        }
    }
    assert!(traced >= 4, "each corner traces the offset");
    assert!((volume(doc) - run).abs() < 1e-3, "{} against {run}", volume(doc));
}

/// The distance from `p` to a polyline.
fn gap_3d(polyline: &[P], p: P) -> f64 {
    polyline
        .windows(2)
        .map(|w| {
            let d: P = std::array::from_fn(|k| w[1][k] - w[0][k]);
            let r: P = std::array::from_fn(|k| p[k] - w[0][k]);
            let l: f64 = d.iter().map(|v| v * v).sum();
            let s = if l > 0.0 { (r.iter().zip(&d).map(|(a, b)| a * b).sum::<f64>() / l).clamp(0.0, 1.0) } else { 0.0 };
            (0..3).map(|k| (r[k] - s * d[k]).powi(2)).sum::<f64>().sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

/// O6: an offset past the tightest bend, and one along the path's own direction, refuse
/// in plain words, and so does a distance too small for the offset's fit.
#[test]
fn o6_offsets_that_cannot_build_refuse_in_plain_words() {
    let mut doc = block();
    let tight = json!({"start":[10, 0, 0],"segments":[{"kind":"spline","degree":2,
        "control_points":[[10, 0, 0], [10, 10, 0], [0, 10, 0]],"weights":[1, 1, 1],"knots":[0, 0, 0, 1, 1, 1]}]});
    let with = |path: &Value, distance: f64| {
        let mut path = path.clone();
        path["offset"] = json!({"distance":distance,"direction":[0, 0, 1]});
        path
    };
    let top = top_names(&doc);
    let imprint = |path: Value| json!({"path":path,"direction":[0, 0, 1],"faces":top});
    refused(&mut doc, "imprint", imprint(with(&tight, -8.0)), "past the tightest bend");
    let along = json!({"start":[20, 15, 0],"end":[20, 15, 10]});
    refused(
        &mut doc,
        "split",
        json!({"path":with(&along, 1.0),"direction":[1, 0, 0],"keep_above":true}),
        "plane normal",
    );
    refused(&mut doc, "imprint", imprint(with(&tight, 0.0005)), "more than 0.001 mm");
}

/// O7: a curved wall cut from the block by two splits. The path enters straight, bends
/// along a cubic and leaves straight; the block is split by the sheet of its offset by 3
/// (keeping below) and by -3 (keeping above). Each split leaves one cut face per piece of
/// its offset, the wall's top is bounded by curves 3 either side of the path, and the
/// wall holds 2 s L of the path's length inside the block, times its height. The edit
/// takes the distance to 5/2.
#[test]
fn o7_two_splits_cut_a_curved_wall_and_follow_an_edit() {
    let path = Path {
        start: [-5.0, 12.0, 10.0],
        pieces: vec![
            Piece::Line([5.0, 12.0, 10.0]),
            Piece::Cubic([[15.0, 12.0, 10.0], [25.0, 16.0, 10.0], [35.0, 16.0, 10.0]]),
            Piece::Line([45.0, 16.0, 10.0]),
        ],
    };
    // Inside the block the path runs from x = 0 to x = 40, where it is straight.
    let inside: f64 = path
        .dense(4000)
        .windows(2)
        .filter(|w| w[0][0] >= 0.0 && w[1][0] <= 40.0)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let mut doc = block();
    let split = |distance: f64, keep_above: bool| json!({"path":path.offset(distance),"direction":[0, 0, 1],"keep_above":keep_above});
    apply(&mut doc, "split", split(3.0, false));
    apply(&mut doc, "split", split(-3.0, true));
    for distance in [3.0, 2.5] {
        if distance == 2.5 {
            let mut edit = split(2.5, false);
            edit["feature"] = json!("Split1");
            apply(&mut doc, "split", edit);
            let mut edit = split(-2.5, true);
            edit["feature"] = json!("Split2");
            apply(&mut doc, "split", edit);
        }
        let body = doc.display_body().unwrap();
        let check = doc.kernel().validate(body).unwrap();
        assert!(check.valid && check.kind == BodyKind::Solid, "{:?}", check.issues);
        let faces = topology(&doc).faces;
        let mut cuts = std::collections::BTreeMap::new();
        for face in &faces {
            for origin in face.origins.iter().filter(|o| o.role == FaceRole::Cut) {
                *cuts.entry(format!("{:?}", origin.tag)).or_insert(0) += 1;
            }
        }
        assert_eq!(cuts.len(), 2, "{cuts:?}");
        assert!(cuts.values().all(|n| *n >= 3), "a line in, the spans of the bend, a line out: {cuts:?}");
        assert_eq!(faces.len(), 4 + cuts.values().sum::<usize>());
        at_distances(&top_curves(&doc, &path), &[-distance, distance]);
        let wall = 2.0 * distance * inside * 10.0;
        assert!((volume(&doc) - wall).abs() < 0.01 * wall, "{} against {wall}", volume(&doc));
    }
}

fn offset_of(state: &soliddraft_app::state::AppState) -> Option<soliddraft_kernel_api::PathOffset> {
    use soliddraft_app::state::EditorParams;
    use soliddraft_kernel_api::ShapeEdit;
    match &state.editor.as_ref().expect("the form stays open").params {
        EditorParams::Shape(ShapeEdit::SplitBySheet { path, .. } | ShapeEdit::ImprintPath { path, .. }) => path.offset,
        other => panic!("a split or an imprint by a path: {other:?}"),
    }
}

/// Split and Imprint offer Offset the path in the property panel. Turned on, the offset
/// starts 1 mm to the path's right, measured square to the feature's own direction, and
/// shows its distance and plane normal; turned off, the path is used as drawn.
#[test]
fn split_and_imprint_offer_an_offset_in_the_property_panel() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};
    use soliddraft_kernel_api::{PathOffset, ShapeEdit, Sweep};

    let path = Sweep::line([-5.0, 12.0, 10.0], [45.0, 12.0, 10.0], "travel");
    for edit in [
        ShapeEdit::SplitBySheet { path: path.clone(), direction: [0.0, 1.0, 0.0], keep_above: false },
        ShapeEdit::ImprintPath { path: path.clone(), direction: Some([0.0, 1.0, 0.0]), faces: Vec::new() },
    ] {
        let mut state = AppState::new(block());
        state.editor = Some(FeatureEditor::new(None, EditorParams::Shape(edit), None));
        let mut install_fonts = true;
        let mut panel = Harness::builder().with_size(egui::vec2(450.0, 1200.0)).build_ui_state(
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
        assert_eq!(offset_of(panel.state()), None);
        assert!(panel.query_all_by_label("offset distance value").next().is_none());
        panel.get_by_label("Offset the path").click();
        panel.run_steps(3);
        assert_eq!(offset_of(panel.state()), Some(PathOffset { distance: 1.0, direction: [0.0, 1.0, 0.0] }));
        panel.get_by_label("offset distance value");
        for axis in ["X", "Y", "Z"] {
            panel.get_by_label(&format!("offset normal {axis} value"));
        }
        panel.get_by_label("Offset the path").click();
        panel.run_steps(3);
        assert_eq!(offset_of(panel.state()), None);
    }
}
