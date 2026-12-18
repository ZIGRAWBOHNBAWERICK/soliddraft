//! Sweep paths in model millimetres: lines, circular arcs and rational splines.
//!
//! An arc is saved as its centre, axis and turn, so its end is never a rounded number
//! and a turn outside the three supported ones cannot be saved. The backend derives
//! exact ends. The float methods here are for display and editing only.

use serde::{Deserialize, Serialize};

/// How the profile turns along a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SweepOrientation {
    /// The profile only translates, so it stays parallel to its sketch.
    #[default]
    Fixed,
    /// The profile turns with the path, including at sharp joins.
    FollowPath,
    /// Turn about the helix axis as the section rises.
    Screw,
}

/// How far an arc turns, counterclockwise about its axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcTurn {
    /// 90 degrees.
    #[default]
    Quarter,
    /// 180 degrees.
    Half,
    /// 270 degrees.
    ThreeQuarter,
}

impl ArcTurn {
    /// The turn in degrees.
    pub fn degrees(self) -> f64 {
        match self {
            ArcTurn::Quarter => 90.0,
            ArcTurn::Half => 180.0,
            ArcTurn::ThreeQuarter => 270.0,
        }
    }
}

/// One piece of a sweep path. It starts where the previous piece ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathSegment {
    /// A screw motion in model coordinates.
    Helix {
        /// Stable segment name.
        id: String,
        /// Point on the axis in the start plane.
        centre: [f64; 3],
        /// Positive rotation axis.
        axis: [f64; 3],
        /// Total signed rotation in degrees.
        angle: f64,
        /// Total travel along the axis, in mm.
        rise: f64,
    },
    /// A straight line to `to`.
    Line {
        /// Stable saved identity. The faces this piece makes keep it across edits.
        id: String,
        /// End point.
        to: [f64; 3],
        /// The turn axis where this piece doubles back along the previous one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_axis: Option<[f64; 3]>,
    },
    /// A circular arc about `centre`, counterclockwise about `axis` by `turn`.
    Arc {
        /// Stable saved identity. The faces this piece makes keep it across edits.
        id: String,
        /// Centre of the circle.
        centre: [f64; 3],
        /// Normal of the arc's plane.
        axis: [f64; 3],
        /// How far the arc turns.
        turn: ArcTurn,
        /// The turn axis where this piece doubles back along the previous one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_axis: Option<[f64; 3]>,
    },
    /// A clamped rational B-spline. Its first control point is the path's previous end.
    Spline {
        /// Stable saved identity.
        id: String,
        /// Polynomial degree.
        degree: usize,
        /// Control points in model millimetres, including both ends.
        control_points: Vec<[f64; 3]>,
        /// Positive weight for each control point.
        weights: Vec<f64>,
        /// Nondecreasing knot vector.
        knots: Vec<f64>,
    },
}

impl PathSegment {
    /// The stable saved identity.
    pub fn id(&self) -> &str {
        match self {
            PathSegment::Helix { id, .. }
            | PathSegment::Line { id, .. }
            | PathSegment::Arc { id, .. }
            | PathSegment::Spline { id, .. } => id,
        }
    }

    /// The saved axis of the turn at the join before this piece.
    pub fn corner_axis(&self) -> Option<[f64; 3]> {
        match self {
            PathSegment::Line { corner_axis, .. } | PathSegment::Arc { corner_axis, .. } => *corner_axis,
            PathSegment::Spline { .. } | PathSegment::Helix { .. } => None,
        }
    }

    /// Sets the axis of the turn at the join before this piece.
    pub fn set_corner_axis(&mut self, axis: Option<[f64; 3]>) {
        match self {
            PathSegment::Line { corner_axis, .. } | PathSegment::Arc { corner_axis, .. } => *corner_axis = axis,
            PathSegment::Spline { .. } | PathSegment::Helix { .. } => {}
        }
    }
}

/// A path moved square to a direction by a signed distance. Seen along the direction, it
/// is the plane offset of the path: each point keeps its height along the direction.
/// Outside a corner an arc about the corner joins the two offsets; inside, both stop where
/// they cross.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathOffset {
    /// Signed distance in millimetres. A positive one moves the path to its right as seen
    /// from the tip of `direction`: the side its tangent crossed with `direction` points to.
    pub distance: f64,
    /// The normal of the plane the offset is measured in.
    pub direction: [f64; 3],
}

/// A saved path. The profile stays at its authored placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedSweep")]
pub struct Sweep {
    /// Start of the path.
    pub start: [f64; 3],
    /// The pieces of the path, in order.
    pub segments: Vec<PathSegment>,
    /// How the profile turns along the path.
    pub orientation: SweepOrientation,
    /// Uses the path's offset instead of the path as drawn. Paths saved without one keep
    /// their bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<PathOffset>,
}

/// A saved path. Parts from before chains hold one straight segment.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum SavedSweep {
    Chain {
        start: [f64; 3],
        segments: Vec<PathSegment>,
        #[serde(default)]
        orientation: SweepOrientation,
        #[serde(default)]
        offset: Option<PathOffset>,
    },
    Straight {
        start: [f64; 3],
        end: [f64; 3],
        segment_id: String,
    },
}

impl From<SavedSweep> for Sweep {
    fn from(saved: SavedSweep) -> Self {
        match saved {
            SavedSweep::Chain { start, segments, orientation, offset } => {
                Sweep { start, segments, orientation, offset }
            }
            SavedSweep::Straight { start, end, segment_id } => Sweep::line(start, end, segment_id),
        }
    }
}

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: P) -> f64 {
    dot(a, a).sqrt()
}

fn scale(a: P, k: f64) -> P {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// The point of a clamped rational B-spline at `t`, a parameter between its first and
/// last knots. `None` for a spline whose parts disagree in length.
fn spline_point(degree: usize, control_points: &[P], weights: &[f64], knots: &[f64], t: f64) -> Option<P> {
    let count = control_points.len();
    if degree == 0 || degree >= count || weights.len() != count || knots.len() != count + degree + 1 {
        return None;
    }
    let span = (degree..count).rev().find(|&j| knots[j] <= t).unwrap_or(degree);
    let mut row: Vec<[f64; 4]> = (span - degree..=span)
        .map(|j| {
            let p = control_points[j];
            [p[0] * weights[j], p[1] * weights[j], p[2] * weights[j], weights[j]]
        })
        .collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let k = span - degree + j;
            let width = knots[k + degree + 1 - r] - knots[k];
            let a = if width > 0.0 { (t - knots[k]) / width } else { 0.0 };
            row[j] = std::array::from_fn(|c| (1.0 - a) * row[j - 1][c] + a * row[j][c]);
        }
    }
    let h = row[degree];
    (h[3] > 0.0).then(|| [h[0] / h[3], h[1] / h[3], h[2] / h[3]])
}

/// The point a fraction `t` of the way along one piece that starts at `from`.
fn piece_point(segment: &PathSegment, from: P, t: f64) -> P {
    match segment {
        PathSegment::Line { to, .. } => add(from, scale(sub(*to, from), t)),
        PathSegment::Arc { centre, axis, turn, .. } => {
            let a = sub(from, *centre);
            let unit = scale(*axis, 1.0 / length(*axis));
            let (sin, cos) = (turn.degrees().to_radians() * t).sin_cos();
            add(*centre, add(scale(a, cos), scale(cross(unit, a), sin)))
        }
        PathSegment::Spline { degree, control_points, weights, knots, .. } => {
            let (lo, hi) = (knots.get(*degree).copied(), knots.get(control_points.len()).copied());
            let at = lo.zip(hi).map(|(lo, hi)| lo + (hi - lo) * t);
            at.and_then(|at| spline_point(*degree, control_points, weights, knots, at)).unwrap_or(from)
        }
        PathSegment::Helix { centre, axis, angle, rise, .. } => {
            let norm = length(*axis);
            let unit = if norm > 0.0 { scale(*axis, norm.recip()) } else { [0.0; 3] };
            let start = sub(from, *centre);
            let radial = sub(start, scale(unit, dot(start, unit)));
            let (sin, cos) = (angle.to_radians() * t).sin_cos();
            let rotated = add(scale(radial, cos), scale(cross(unit, radial), sin));
            add(add(from, sub(rotated, radial)), scale(unit, rise * t))
        }
    }
}

/// The ends and tangents of one piece, for display.
struct Span {
    end: P,
    incoming: P,
    outgoing: P,
    length: f64,
}

impl Sweep {
    /// One straight segment. Orientation has no effect on a single line.
    pub fn line(start: [f64; 3], end: [f64; 3], id: impl Into<String>) -> Self {
        let segments = vec![PathSegment::Line { id: id.into(), to: end, corner_axis: None }];
        Sweep { start, segments, orientation: SweepOrientation::Fixed, offset: None }
    }

    fn spans(&self) -> Vec<Span> {
        let mut previous = self.start;
        self.segments
            .iter()
            .map(|segment| {
                let span = match segment {
                    PathSegment::Helix { centre, axis, angle, rise, .. } => {
                        let norm = length(*axis);
                        let unit = if norm > 0.0 { scale(*axis, norm.recip()) } else { [0.0; 3] };
                        let start = sub(previous, *centre);
                        let radial = sub(start, scale(unit, dot(start, unit)));
                        let radians = angle.to_radians();
                        let (sin, cos) = radians.sin_cos();
                        let rotated = add(scale(radial, cos), scale(cross(unit, radial), sin));
                        let travel = scale(unit, *rise);
                        let tangent = |r| add(scale(cross(unit, r), radians), travel);
                        Span {
                            end: add(add(previous, sub(rotated, radial)), travel),
                            incoming: tangent(radial),
                            outgoing: tangent(rotated),
                            length: (length(radial) * radians).hypot(*rise),
                        }
                    }
                    PathSegment::Line { to, .. } => {
                        let delta = sub(*to, previous);
                        Span { end: *to, incoming: delta, outgoing: delta, length: length(delta) }
                    }
                    PathSegment::Spline { degree, control_points, weights, knots, .. } => {
                        let end = control_points.last().copied().unwrap_or(previous);
                        let incoming = control_points.get(1).map(|p| sub(*p, previous)).unwrap_or([0.0; 3]);
                        let outgoing = control_points.iter().rev().nth(1).map(|p| sub(end, *p)).unwrap_or([0.0; 3]);
                        let mut length_mm = 0.0;
                        let mut last = previous;
                        if knots.len() == control_points.len() + degree + 1 {
                            let lo = knots[*degree];
                            let hi = knots[control_points.len()];
                            for i in 1..=64 {
                                let t = lo + (hi - lo) * i as f64 / 64.0;
                                if let Some(point) = spline_point(*degree, control_points, weights, knots, t) {
                                    length_mm += length(sub(point, last));
                                    last = point;
                                }
                            }
                        }
                        Span { end, incoming, outgoing, length: length_mm }
                    }
                    PathSegment::Arc { centre, axis, turn, .. } => {
                        let a = sub(previous, *centre);
                        let unit = scale(*axis, 1.0 / length(*axis));
                        let across = cross(unit, a);
                        let b = match turn {
                            ArcTurn::Quarter => across,
                            ArcTurn::Half => scale(a, -1.0),
                            ArcTurn::ThreeQuarter => scale(across, -1.0),
                        };
                        Span {
                            end: add(*centre, b),
                            incoming: across,
                            outgoing: cross(unit, b),
                            length: length(a) * turn.degrees().to_radians(),
                        }
                    }
                };
                previous = span.end;
                span
            })
            .collect()
    }

    /// Where each piece ends, for display.
    pub fn ends(&self) -> Vec<[f64; 3]> {
        self.spans().into_iter().map(|s| s.end).collect()
    }

    /// Points along the path: its start, then `per_piece` more along each piece, the last
    /// of them at the piece's end. For display, and to find where a loft's guide meets a
    /// profile.
    pub fn points(&self, per_piece: usize) -> Vec<[f64; 3]> {
        let mut points = vec![self.start];
        let mut previous = self.start;
        for (segment, end) in self.segments.iter().zip(self.ends()) {
            points.extend((1..per_piece).map(|i| piece_point(segment, previous, i as f64 / per_piece as f64)));
            points.push(end);
            previous = end;
        }
        points
    }

    /// Where the last piece ends, for display.
    pub fn end(&self) -> [f64; 3] {
        self.ends().last().copied().unwrap_or(self.start)
    }

    /// The path's length, for display.
    pub fn length(&self) -> f64 {
        self.spans().iter().map(|s| s.length).sum()
    }

    /// The direction the path leaves its end in, for display. `None` for an empty path.
    pub fn end_tangent(&self) -> Option<[f64; 3]> {
        self.spans().last().map(|s| s.outgoing)
    }

    /// The direction piece `index` starts in, for display.
    pub fn start_tangent(&self, index: usize) -> Option<[f64; 3]> {
        self.spans().get(index).map(|s| s.incoming)
    }

    /// Whether piece `index` doubles back along the piece before it, so that a profile
    /// turning with the path needs a saved turn axis there.
    pub fn reverses_at(&self, index: usize) -> bool {
        let spans = self.spans();
        let (Some(before), Some(after)) = (index.checked_sub(1).and_then(|i| spans.get(i)), spans.get(index)) else {
            return false;
        };
        let (a, b) = (before.outgoing, after.incoming);
        let scale = length(a) * length(b);
        scale > 0.0 && dot(a, b) < 0.0 && length(cross(a, b)) <= scale * 1e-12
    }

    /// An unused segment identity.
    pub fn next_segment_id(&self) -> String {
        (self.segments.len() + 1..)
            .map(|n| format!("segment{n}"))
            .find(|id| self.segments.iter().all(|s| s.id() != id))
            .expect("a finite path leaves a name unused")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: P, b: P) -> bool {
        length(sub(a, b)) < 1e-9
    }

    #[test]
    fn rational_spline_display_and_saved_parameters_keep_the_path() {
        let path = Sweep {
            start: [0.0; 3],
            orientation: SweepOrientation::Fixed,
            segments: vec![PathSegment::Spline {
                id: "rail".into(),
                degree: 3,
                control_points: vec![[0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0], [0.0, 0.0, 3.0]],
                weights: vec![1.0, 2.0, 2.0, 1.0],
                knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            }],
            offset: None,
        };
        assert_eq!(path.end(), [0.0, 0.0, 3.0]);
        assert!((path.length() - 3.0).abs() < 1e-9);
        assert_eq!(path.start_tangent(0), Some([0.0, 0.0, 1.0]));
        assert_eq!(path.end_tangent(), Some([0.0, 0.0, 1.0]));
        assert_eq!(path.segments[0].id(), "rail");
        assert_eq!(serde_json::from_value::<Sweep>(serde_json::to_value(&path).unwrap()).unwrap(), path);
    }

    #[test]
    fn saved_straight_paths_read_as_one_line_with_their_identity() {
        let saved = r#"{"start":[1,2,3],"end":[1,2,9],"segment_id":"travel"}"#;
        let sweep: Sweep = serde_json::from_str(saved).unwrap();
        assert_eq!(sweep, Sweep::line([1.0, 2.0, 3.0], [1.0, 2.0, 9.0], "travel"));
        let again: Sweep = serde_json::from_str(&serde_json::to_string(&sweep).unwrap()).unwrap();
        assert_eq!(sweep, again);
    }

    #[test]
    fn an_offset_is_saved_only_when_given_and_read_back() {
        let mut path = Sweep::line([0.0; 3], [10.0, 0.0, 0.0], "travel");
        assert!(serde_json::to_value(&path).unwrap().get("offset").is_none());
        path.offset = Some(PathOffset { distance: -2.5, direction: [0.0, 0.0, 1.0] });
        let saved = serde_json::to_value(&path).unwrap();
        assert_eq!(saved["offset"], serde_json::json!({"distance":-2.5,"direction":[0.0, 0.0, 1.0]}));
        assert_eq!(serde_json::from_value::<Sweep>(saved).unwrap(), path);
        let unknown = r#"{"start":[0,0,0],"segments":[],"offset":{"distance":1,"direction":[0,0,1],"tolerance":1}}"#;
        assert!(serde_json::from_str::<Sweep>(unknown).is_err());
    }

    #[test]
    fn unknown_saved_fields_are_refused_rather_than_dropped() {
        let saved = r#"{"start":[0,0,0],"segments":[],"orientation":"fixed","twist":1}"#;
        assert!(serde_json::from_str::<Sweep>(saved).is_err());
    }

    #[test]
    fn arc_ends_and_tangents_follow_the_axis_and_turn() {
        let arc = |turn| Sweep {
            start: [0.0, 0.0, 4.0],
            segments: vec![PathSegment::Arc {
                id: "bend".into(),
                centre: [0.0, 5.0, 4.0],
                axis: [-2.0, 0.0, 0.0],
                turn,
                corner_axis: None,
            }],
            orientation: SweepOrientation::FollowPath,
            offset: None,
        };
        assert!(close(arc(ArcTurn::Quarter).end(), [0.0, 5.0, 9.0]));
        assert!(close(arc(ArcTurn::Half).end(), [0.0, 10.0, 4.0]));
        assert!(close(arc(ArcTurn::ThreeQuarter).end(), [0.0, 5.0, -1.0]));
        let tangent = arc(ArcTurn::Quarter).end_tangent().unwrap();
        assert!(close(scale(tangent, 1.0 / length(tangent)), [0.0, 1.0, 0.0]));
        assert!((arc(ArcTurn::Half).length() - 5.0 * std::f64::consts::PI).abs() < 1e-9);
    }

    #[test]
    fn reversals_are_found_at_joins_only() {
        let line = |id: &str, to| PathSegment::Line { id: id.into(), to, corner_axis: None };
        let chain = Sweep {
            start: [0.0; 3],
            segments: vec![line("a", [0.0, 0.0, 4.0]), line("b", [0.0, 0.0, 1.0]), line("c", [0.0, 3.0, 1.0])],
            orientation: SweepOrientation::FollowPath,
            offset: None,
        };
        assert_eq!((0..4).map(|i| chain.reverses_at(i)).collect::<Vec<_>>(), [false, true, false, false]);
    }

    #[test]
    fn new_identities_never_reuse_a_saved_one() {
        let mut chain = Sweep::line([0.0; 3], [0.0, 0.0, 1.0], "segment2");
        assert_eq!(chain.next_segment_id(), "segment3");
        chain.segments.clear();
        assert_eq!(chain.next_segment_id(), "segment1");
    }
}
