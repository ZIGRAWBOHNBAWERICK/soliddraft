//! The flat pattern: the finished body's sheet faces unrolled into one plane.
//!
//! The pattern is read off the body, not off the flanges that made it. Each panel's face
//! is laid down where its bends put it, each bend becomes a strip of its allowance, and
//! the edges left over join into the outline and the holes. Both faces of the sheet are
//! unrolled. Where they differ, as at a countersink, the pattern is what is cut right
//! through: the larger outline and the smaller hole.

use serde::Serialize;
use soliddraft_kernel_api::{BodyId, EdgeId, FaceId, Origin, Vec3, drawing::Curve3, drawing::CurveSource};
use soliddraft_sketch::P2;

use super::{BaseFlangeFeature, Sheet, SheetSettings};
use crate::document::Document;
use crate::feature::{Feature, FeatureId, FeatureKind};

/// How far apart two ends may lie and still meet, mm.
const JOIN: f64 = 1e-5;

/// How closely curves are followed when they are measured, mm.
const CHORD: f64 = 1e-3;

const NOT_THROUGH: &str = "The flat pattern shows only cuts that go straight through the sheet. Remove pockets, bosses \
                           and slanted holes to unfold this part.";
const MORE_THAN_SHEET: &str = "This part has material that no flange made, so its flat pattern would leave something \
                               out. Build every bent piece as a flange.";
const NOT_ONE_SHEET: &str = "The sheet's faces no longer join up into one piece, so it cannot be unfolded.";

/// One piece of the pattern's outline or of a hole, in millimetres.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlatCurve {
    /// A straight line.
    Line {
        /// Start.
        from: P2,
        /// End.
        to: P2,
    },
    /// Part of a circle.
    Arc {
        /// Centre.
        center: P2,
        /// Radius.
        radius: f64,
        /// Start.
        from: P2,
        /// End.
        to: P2,
        /// Runs clockwise from start to end.
        clockwise: bool,
    },
    /// A full circle.
    Circle {
        /// Centre.
        center: P2,
        /// Radius.
        radius: f64,
    },
    /// A spline, as [`Curve3::Nurbs`] states it.
    Spline {
        /// Polynomial degree.
        degree: u32,
        /// Full knot vector.
        knots: Vec<f64>,
        /// Control points.
        points: Vec<P2>,
        /// Control point weights; empty when every weight is 1.
        weights: Vec<f64>,
    },
}

/// A line to bend the flat sheet along.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BendLine {
    /// The flange that made the bend.
    pub feature: FeatureId,
    /// Start of the line, in the middle of the bend.
    pub from: P2,
    /// End of the line.
    pub to: P2,
    /// Whether the sheet folds up, towards the viewer of the pattern, or down.
    pub up: bool,
    /// How far it is bent, in degrees.
    pub angle_deg: f64,
    /// The inside radius, mm.
    pub radius: f64,
    /// The length of flat sheet the bend takes up, mm.
    pub allowance: f64,
}

/// A sheet metal part unfolded. The pattern is seen from the base flange's upper side
/// and its lower left corner is at zero.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlatPattern {
    /// Sheet thickness, mm.
    pub thickness: f64,
    /// The pattern's size across and up, mm.
    pub size: [f64; 2],
    /// The outline, as one closed chain.
    pub outline: Vec<FlatCurve>,
    /// Every hole, each one closed chain.
    pub holes: Vec<Vec<FlatCurve>>,
    /// Every bend, in the order the flanges made them.
    pub bends: Vec<BendLine>,
}

/// Which of the body's edges and faces each line of a [`FlatPattern`] came from, so
/// that what a drawing puts on a line stays on a named edge or bend.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlatNames {
    /// The body edges behind each piece of the outline, in the outline's order. A line
    /// that runs on through several faces has several; the one from the earliest panel
    /// comes first.
    pub outline: Vec<Vec<EdgeId>>,
    /// The same for every hole.
    pub holes: Vec<Vec<Vec<EdgeId>>>,
    /// The body faces of each bend, in the order of the bends, the upper side first.
    pub bends: Vec<Vec<FaceId>>,
}

/// The body edges behind a piece of the pattern, each with the panel or bend it was
/// read on.
type Sources = Vec<(usize, EdgeId)>;

/// A piece of the pattern on its way to being joined into a chain.
#[derive(Clone)]
struct Traced {
    curve: FlatCurve,
    sources: Sources,
}

impl FlatCurve {
    fn ends(&self) -> Option<(P2, P2)> {
        match self {
            FlatCurve::Line { from, to } | FlatCurve::Arc { from, to, .. } => Some((*from, *to)),
            FlatCurve::Circle { .. } => None,
            FlatCurve::Spline { points, .. } => Some((*points.first()?, *points.last()?)),
        }
    }

    fn reversed(self) -> Self {
        match self {
            FlatCurve::Line { from, to } => FlatCurve::Line { from: to, to: from },
            FlatCurve::Arc { center, radius, from, to, clockwise } => {
                FlatCurve::Arc { center, radius, from: to, to: from, clockwise: !clockwise }
            }
            FlatCurve::Circle { .. } => self,
            FlatCurve::Spline { degree, knots, mut points, mut weights } => {
                let ends = knots.first().copied().unwrap_or(0.0) + knots.last().copied().unwrap_or(0.0);
                points.reverse();
                weights.reverse();
                FlatCurve::Spline { degree, knots: knots.iter().rev().map(|k| ends - k).collect(), points, weights }
            }
        }
    }

    fn moved(&mut self, by: P2) {
        match self {
            FlatCurve::Line { from, to } => {
                *from = *from + by;
                *to = *to + by;
            }
            FlatCurve::Arc { center, from, to, .. } => {
                *center = *center + by;
                *from = *from + by;
                *to = *to + by;
            }
            FlatCurve::Circle { center, .. } => *center = *center + by,
            FlatCurve::Spline { points, .. } => points.iter_mut().for_each(|p| *p = *p + by),
        }
    }

    /// Twice the area the curve sweeps round zero, positive counter-clockwise.
    fn swept(&self) -> f64 {
        match self {
            FlatCurve::Arc { center, radius, from, to, clockwise } => {
                center.cross(*to - *from) + radius * radius * sweep(*center, *from, *to, *clockwise)
            }
            FlatCurve::Circle { radius, .. } => radius * radius * std::f64::consts::TAU,
            curve => curve.points().windows(2).map(|w| w[0].cross(w[1])).sum(),
        }
    }

    /// Points along the curve, close enough to measure it by.
    fn points(&self) -> Vec<P2> {
        use std::f64::consts::TAU;
        let round = |center: &P2, radius: f64, start: f64, sweep: f64| {
            let steps = ((sweep.abs() / TAU * 256.0).ceil() as usize).max(2);
            (0..=steps)
                .map(|i| *center + P2::from_angle(start + sweep * i as f64 / steps as f64).scale(radius))
                .collect::<Vec<_>>()
        };
        match self {
            FlatCurve::Line { from, to } => vec![*from, *to],
            FlatCurve::Arc { center, radius, from, to, clockwise } => {
                round(center, *radius, (*from - *center).angle(), sweep(*center, *from, *to, *clockwise))
            }
            FlatCurve::Circle { center, radius } => round(center, *radius, 0.0, TAU),
            FlatCurve::Spline { degree, knots, points, weights } => {
                let points = points.iter().map(|p| Vec3::new(p.u, p.v, 0.0)).collect();
                Curve3::Nurbs { degree: *degree, knots: knots.clone(), points, weights: weights.clone() }
                    .sample(CHORD)
                    .into_iter()
                    .map(|p| P2::new(p.x, p.y))
                    .collect()
            }
        }
    }

    /// The curve's own box, as its lowest and highest corners.
    fn bounds(&self) -> (P2, P2) {
        let mut points = self.points();
        if let FlatCurve::Arc { center, radius, .. } | FlatCurve::Circle { center, radius } = self {
            // The outermost points of the circle that lie on the arc.
            let sampled = points.clone();
            for d in [P2::new(1.0, 0.0), P2::new(0.0, 1.0), P2::new(-1.0, 0.0), P2::new(0.0, -1.0)] {
                let top = *center + d.scale(*radius);
                if sampled.windows(2).any(|w| {
                    let (a, b) = ((w[0] - *center).cross(d), d.cross(w[1] - *center));
                    a * b >= 0.0 && (w[0] - *center).dot(d) > 0.0
                }) {
                    points.push(top);
                }
            }
        }
        points.into_iter().fold((P2::new(f64::MAX, f64::MAX), P2::new(f64::MIN, f64::MIN)), |(lo, hi), p| {
            (P2::new(lo.u.min(p.u), lo.v.min(p.v)), P2::new(hi.u.max(p.u), hi.v.max(p.v)))
        })
    }
}

/// The signed angle an arc turns through, in radians.
fn sweep(center: P2, from: P2, to: P2, clockwise: bool) -> f64 {
    use std::f64::consts::TAU;
    let turn = (to - center).angle() - (from - center).angle();
    if clockwise && turn >= 0.0 {
        turn - TAU
    } else if !clockwise && turn <= 0.0 {
        turn + TAU
    } else {
        turn
    }
}

/// Where a panel lies in the pattern: its frame's origin and axes.
#[derive(Clone, Copy)]
struct Laid {
    origin: P2,
    x: P2,
    y: P2,
}

impl Laid {
    fn direction(&self, d: P2) -> P2 {
        self.x.scale(d.u) + self.y.scale(d.v)
    }

    fn point(&self, p: P2) -> P2 {
        self.origin + self.direction(p)
    }
}

/// A closed chain with what it is compared by.
struct Ring {
    curves: Vec<FlatCurve>,
    sources: Vec<Sources>,
    points: Vec<P2>,
    area: f64,
    middle: P2,
}

impl Ring {
    fn new(chain: Vec<Traced>) -> Self {
        let (curves, sources): (Vec<FlatCurve>, Vec<Sources>) =
            chain.into_iter().map(|piece| (piece.curve, piece.sources)).unzip();
        let points: Vec<P2> = curves.iter().flat_map(FlatCurve::points).collect();
        let from = points[0];
        let (mut area, mut middle) = (0.0, P2::ZERO);
        for i in 0..points.len() {
            let (a, b) = (points[i] - from, points[(i + 1) % points.len()] - from);
            let part = a.cross(b) / 2.0;
            area += part;
            middle = middle + (a + b).scale(part / 3.0);
        }
        let middle = if area.abs() > 1e-12 { from + middle.scale(1.0 / area) } else { from };
        let area = curves.iter().map(FlatCurve::swept).sum::<f64>().abs() / 2.0;
        Ring { curves, sources, points, area, middle }
    }

    /// Takes on the edges of `other`'s pieces that lie where this chain's do: the
    /// same line of the sheet's other face.
    fn adopt(&mut self, other: &Ring) {
        for (curve, sources) in self.curves.iter().zip(&mut self.sources) {
            for (theirs, more) in other.curves.iter().zip(&other.sources) {
                if coincide(curve, theirs) {
                    sources.extend(more.iter().copied());
                }
            }
        }
    }

    /// The body edges behind each piece, the earliest panel's first.
    fn names(&self) -> Vec<Vec<EdgeId>> {
        self.sources
            .iter()
            .map(|sources| {
                let mut sources = sources.clone();
                // Stable, so a panel's own face stays before the other face it adopted.
                sources.sort_by_key(|(piece, _)| *piece);
                let mut edges: Vec<EdgeId> = Vec::with_capacity(sources.len());
                for (_, edge) in sources {
                    if !edges.contains(&edge) {
                        edges.push(edge);
                    }
                }
                edges
            })
            .collect()
    }

    fn holds(&self, p: P2) -> bool {
        let mut inside = false;
        for i in 0..self.points.len() {
            let (a, b) = (self.points[i], self.points[(i + 1) % self.points.len()]);
            if (a.v > p.v) != (b.v > p.v) && p.u < a.u + (p.v - a.v) / (b.v - a.v) * (b.u - a.u) {
                inside = !inside;
            }
        }
        inside
    }
}

/// Whether two pieces of the pattern are one line: straight pieces that run along each
/// other, or arcs of one circle between the same ends.
fn coincide(a: &FlatCurve, b: &FlatCurve) -> bool {
    let same = |p: &P2, q: &P2| p.dist(*q) <= JOIN;
    match (a, b) {
        (FlatCurve::Line { from, to }, FlatCurve::Line { from: c, to: d }) => {
            let length = from.dist(*to);
            if length <= JOIN {
                return false;
            }
            let along = (*to - *from).scale(1.0 / length);
            let on = |p: &P2| along.cross(*p - *from).abs() <= JOIN;
            let (s, t) = (along.dot(*c - *from), along.dot(*d - *from));
            on(c) && on(d) && s.max(t).min(length) - s.min(t).max(0.0) > JOIN
        }
        (
            FlatCurve::Arc { center, radius, from, to, .. },
            FlatCurve::Arc { center: c, radius: r, from: f, to: t, .. },
        ) => {
            same(center, c)
                && (radius - r).abs() <= JOIN
                && ((same(from, f) && same(to, t)) || (same(from, t) && same(to, f)))
        }
        (FlatCurve::Circle { center, radius }, FlatCurve::Circle { center: c, radius: r }) => {
            same(center, c) && (radius - r).abs() <= JOIN
        }
        (FlatCurve::Spline { points, .. }, FlatCurve::Spline { points: other, .. }) => {
            points.len() == other.len()
                && (points.iter().zip(other).all(|(p, q)| same(p, q))
                    || points.iter().zip(other.iter().rev()).all(|(p, q)| same(p, q)))
        }
        _ => false,
    }
}

/// One panel or bend laid flat: its edges as short straight runs, and their box.
struct Area {
    sides: Vec<(P2, P2)>,
    low: P2,
    high: P2,
}

/// How far inside its own edge a piece is sampled to see whether another lies there, mm.
const INSIDE: f64 = 1e-3;

/// Whether the boxes round `a0`..`a1` and `b0`..`b1` reach each other.
fn near(a0: P2, a1: P2, b0: P2, b1: P2) -> bool {
    a0.u.min(a1.u) <= b0.u.max(b1.u) + JOIN
        && b0.u.min(b1.u) <= a0.u.max(a1.u) + JOIN
        && a0.v.min(a1.v) <= b0.v.max(b1.v) + JOIN
        && b0.v.min(b1.v) <= a0.v.max(a1.v) + JOIN
}

/// Whether `p` lies within closed chains, counting a hole's inside as outside.
fn within(sides: impl Iterator<Item = (P2, P2)>, p: P2) -> bool {
    sides.filter(|(a, b)| (a.v > p.v) != (b.v > p.v) && p.u < a.u + (p.v - a.v) / (b.v - a.v) * (b.u - a.u)).count() % 2
        == 1
}

impl Area {
    fn new(curves: &[FlatCurve]) -> Self {
        let sides: Vec<(P2, P2)> = curves
            .iter()
            .flat_map(|curve| curve.points().windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>())
            .collect();
        let (low, high) =
            sides.iter().fold((P2::new(f64::MAX, f64::MAX), P2::new(f64::MIN, f64::MIN)), |(lo, hi), (a, _)| {
                (P2::new(lo.u.min(a.u), lo.v.min(a.v)), P2::new(hi.u.max(a.u), hi.v.max(a.v)))
            });
        Area { sides, low, high }
    }

    /// Whether any of `other` lies on any of this piece. Pieces that only touch do not.
    /// Each edge is cut where the other's edges cross or end on it, and each part is
    /// sampled just inside this piece.
    fn covered_by(&self, other: &Area) -> bool {
        self.sides.iter().filter(|(a, b)| near(*a, *b, other.low, other.high)).any(|&(a, b)| {
            let along = b - a;
            let length = a.dist(b);
            if length <= JOIN {
                return false;
            }
            let unit = along.scale(1.0 / length);
            let mut cuts = vec![0.0, length];
            for &(c, d) in other.sides.iter().filter(|(c, d)| near(a, b, *c, *d)) {
                if unit.cross(c - a).abs() <= JOIN {
                    cuts.push(unit.dot(c - a));
                }
                let across = unit.cross(d - c);
                if across.abs() > 1e-12 {
                    cuts.push((c - a).cross(d - c) / across);
                }
            }
            cuts.retain(|at| (0.0..=length).contains(at));
            cuts.sort_by(f64::total_cmp);
            cuts.windows(2).filter(|w| w[1] - w[0] > 10.0 * JOIN).any(|w| {
                let middle = a + unit.scale((w[0] + w[1]) / 2.0);
                // The other piece first: it is most often the small one.
                [INSIDE, -INSIDE]
                    .into_iter()
                    .map(|by| middle + unit.perp().scale(by))
                    .any(|p| within(other.sides.iter().copied(), p) && within(self.sides.iter().copied(), p))
            })
        })
    }
}

/// Two pieces that claim the same sheet, by index.
fn overlapping(pieces: &[Vec<FlatCurve>]) -> Option<(usize, usize)> {
    let areas: Vec<Area> = pieces.iter().map(|curves| Area::new(curves)).collect();
    (0..areas.len()).flat_map(|i| (i + 1..areas.len()).map(move |j| (i, j))).find(|&(i, j)| {
        let (a, b) = (&areas[i], &areas[j]);
        near(a.low, a.high, b.low, b.high) && (a.covered_by(b) || b.covered_by(a))
    })
}

/// Why the pattern cannot be cut: the flange of one of two overlapping pieces, and what
/// it lies on.
fn overlap_refusal(document: &Document, a: FeatureId, b: FeatureId) -> String {
    let (first, then) = if document.index_of(a) <= document.index_of(b) { (a, b) } else { (b, a) };
    let name = |id: FeatureId| document.feature(id).map_or_else(|| id.to_string(), |f| f.name.clone());
    format!(
        "{} overlaps {} in the flat pattern, so the blank cannot be cut. Make the flange shorter or narrower.",
        name(then),
        name(first)
    )
}

/// Joins curves end to end into closed chains.
fn rings(mut loose: Vec<Traced>) -> Result<Vec<Ring>, String> {
    let mut out = Vec::new();
    while let Some(first) = loose.pop() {
        let Some((start, mut at)) = first.curve.ends() else {
            out.push(Ring::new(vec![first]));
            continue;
        };
        let mut chain = vec![first];
        while at.dist(start) > JOIN {
            let next = loose.iter().enumerate().find_map(|(i, c)| {
                let (from, to) = c.curve.ends()?;
                if from.dist(at) <= JOIN { Some((i, false)) } else { (to.dist(at) <= JOIN).then_some((i, true)) }
            });
            let (i, reverse) = next.ok_or(NOT_ONE_SHEET)?;
            let mut piece = loose.swap_remove(i);
            if reverse {
                piece.curve = piece.curve.reversed();
            }
            at = piece.curve.ends().ok_or(NOT_ONE_SHEET)?.1;
            chain.push(piece);
        }
        out.push(Ring::new(simplified(chain)));
    }
    Ok(out)
}

/// The chain with lines that run straight on joined, and arcs that make a whole circle
/// as that circle.
fn simplified(chain: Vec<Traced>) -> Vec<Traced> {
    if let Some(FlatCurve::Arc { center, radius, .. }) = chain.first().map(|piece| &piece.curve) {
        let (c, r) = (*center, *radius);
        let same = |piece: &Traced| {
            matches!(&piece.curve, FlatCurve::Arc { center, radius, .. }
                if center.dist(c) <= JOIN && (radius - r).abs() <= JOIN)
        };
        if chain.iter().all(same) {
            let sources = chain.into_iter().flat_map(|piece| piece.sources).collect();
            return vec![Traced { curve: FlatCurve::Circle { center: c, radius: r }, sources }];
        }
    }
    let straight_on = |a: &FlatCurve, b: &FlatCurve| match (a, b) {
        (FlatCurve::Line { from, to }, FlatCurve::Line { from: next, to: end }) => {
            let (d, e) = ((*to - *from).normalized(), (*end - *next).normalized());
            (d.cross(e).abs() < 1e-7 && d.dot(e) > 0.0).then_some(FlatCurve::Line { from: *from, to: *end })
        }
        _ => None,
    };
    let mut out: Vec<Traced> = Vec::new();
    for piece in chain {
        match out.last().and_then(|last| straight_on(&last.curve, &piece.curve)) {
            Some(joined) => {
                let last = out.last_mut().expect("a joined line has a line before it");
                last.curve = joined;
                last.sources.extend(piece.sources);
            }
            None => out.push(piece),
        }
    }
    if out.len() > 2
        && let Some(joined) = straight_on(&out[out.len() - 1].curve, &out[0].curve)
    {
        out[0].curve = joined;
        let last = out.pop().expect("more than two pieces");
        out[0].sources.extend(last.sources);
    }
    out
}

/// The pattern one face of the sheet gives: `side` 0 is the upper face, 1 the lower.
fn unrolled(
    document: &Document,
    body: BodyId,
    base: FeatureId,
    sheet: &Sheet,
    laid: &[Laid],
    allowances: &[f64],
    side: usize,
) -> Result<Vec<Ring>, String> {
    let kernel = document.kernel();
    let carriers = kernel.face_carriers(body).map_err(|_| NOT_ONE_SHEET)?;
    // The edges of every face some origin made, or why the sheet no longer has it.
    let edges = |skin: &Origin| {
        let mut edges = Vec::new();
        for face in carriers.iter().filter(|face| face.origins.contains(skin)) {
            edges.extend(kernel.face_drawing_loops(body, face.id).map_err(|_| NOT_ONE_SHEET)?.into_iter().flatten());
        }
        if edges.is_empty() { Err(NOT_ONE_SHEET) } else { Ok(edges) }
    };
    let sources = |source: CurveSource, piece: usize| match source {
        CurveSource::Edge(edge) => vec![(piece, edge)],
        _ => Vec::new(),
    };
    let mut pieces: Vec<Vec<Traced>> = Vec::new();
    for (panel, laid) in sheet.panels.iter().zip(laid) {
        let place = |p: Vec3| laid.point(panel.local(p));
        let mut piece: Vec<Traced> = Vec::new();
        for edge in edges(&panel.skins[side])? {
            let (curve, from) = (edge.curve, sources(edge.source, pieces.len()));
            let mut add = |curve| piece.push(Traced { curve, sources: from.clone() });
            match curve {
                Curve3::Line { a, b } => add(FlatCurve::Line { from: place(a), to: place(b) }),
                Curve3::Arc { center, normal, radius, .. } => add(FlatCurve::Arc {
                    center: place(center),
                    radius,
                    from: place(curve.start()),
                    to: place(curve.end()),
                    clockwise: normal.dot(panel.normal) < 0.0,
                }),
                Curve3::Circle { center, radius, .. } => add(FlatCurve::Circle { center: place(center), radius }),
                Curve3::Nurbs { degree, knots, points, weights } => {
                    add(FlatCurve::Spline { degree, knots, points: points.into_iter().map(place).collect(), weights })
                }
                Curve3::Polyline { points } => {
                    points.windows(2).for_each(|w| add(FlatCurve::Line { from: place(w[0]), to: place(w[1]) }));
                }
            }
        }
        pieces.push(piece);
    }
    for (bend, allowance) in sheet.bends.iter().zip(allowances) {
        let (panel, laid) = (&sheet.panels[bend.panels[0]], &laid[bend.panels[0]]);
        // A bend is whole, so each of its edges lies on one end of the bend or runs
        // round it from one end to the other.
        let place = |p: Vec3| {
            let from_start = panel.local(p) - bend.at;
            let past = if from_start.dot(bend.out).abs() <= JOIN { 0.0 } else { *allowance };
            laid.point(bend.at + bend.along.scale(from_start.dot(bend.along)) + bend.out.scale(past))
        };
        let edges = edges(&bend.skins[side])?;
        let at = pieces.len();
        let line = |e: &soliddraft_kernel_api::drawing::ViewCurve| Traced {
            curve: FlatCurve::Line { from: place(e.curve.start()), to: place(e.curve.end()) },
            sources: sources(e.source, at),
        };
        pieces.push(edges.iter().map(line).collect());
    }
    // Panels come first, the base's and then one for each bend, and the bends after them.
    let flanges: Vec<FeatureId> = sheet.bends.iter().map(|bend| bend.feature).collect();
    let owners = [vec![base], flanges.clone(), flanges].concat();
    let shapes: Vec<Vec<FlatCurve>> =
        pieces.iter().map(|piece| piece.iter().map(|p| p.curve.clone()).collect()).collect();
    if let Some((a, b)) = overlapping(&shapes) {
        return Err(overlap_refusal(document, owners[a], owners[b]));
    }
    let mut rings = rings(outside_edges(pieces))?;
    rings.sort_by(|a, b| b.area.total_cmp(&a.area));
    if rings.iter().skip(1).any(|hole| !rings[0].holds(hole.middle)) {
        return Err(NOT_ONE_SHEET.into());
    }
    Ok(rings)
}

/// The edges of the pieces laid side by side, without the ones two pieces share.
fn outside_edges(pieces: Vec<Vec<Traced>>) -> Vec<Traced> {
    let mut out: Vec<(usize, Traced)> = Vec::new();
    for (piece, curves) in pieces.into_iter().enumerate() {
        for traced in curves {
            let shared = out.iter().position(|(other, seen)| match (&seen.curve, &traced.curve) {
                (FlatCurve::Line { from: a, to: b }, FlatCurve::Line { from: c, to: d }) => {
                    *other != piece
                        && ((a.dist(*c) <= JOIN && b.dist(*d) <= JOIN) || (a.dist(*d) <= JOIN && b.dist(*c) <= JOIN))
                }
                _ => false,
            });
            match shared {
                Some(index) => drop(out.swap_remove(index)),
                None => out.push((piece, traced)),
            }
        }
    }
    out.into_iter().map(|(_, traced)| traced).collect()
}

fn unfold(
    document: &Document,
    body: BodyId,
    base: FeatureId,
    sheet: &Sheet,
    settings: &SheetSettings,
) -> Result<(FlatPattern, FlatNames), String> {
    let mut laid = vec![Laid { origin: P2::ZERO, x: P2::new(1.0, 0.0), y: P2::new(0.0, 1.0) }];
    let mut allowances = Vec::new();
    let mut bends = Vec::new();
    for bend in &sheet.bends {
        let allowance = settings.allowance(bend.angle_deg, bend.radius)?;
        let from = laid[bend.panels[0]];
        let (at, along, out) = (from.point(bend.at), from.direction(bend.along), from.direction(bend.out));
        // Every bend adds the next panel.
        laid.push(Laid { origin: at + out.scale(allowance), x: along, y: out });
        allowances.push(allowance);
        let middle = at + out.scale(allowance / 2.0);
        bends.push(BendLine {
            feature: bend.feature,
            from: middle,
            to: middle + along.scale(bend.width),
            up: bend.up,
            angle_deg: bend.angle_deg,
            radius: bend.radius,
            allowance,
        });
    }
    for (i, bend) in sheet.bends.iter().enumerate() {
        eprintln!(
            "TRACE bend {i} at {:?} along {:?} out {:?} width {} allowance {}",
            bend.at, bend.along, bend.out, bend.width, allowances[i]
        );
    }
    for side in 0..2 {
        match unrolled(document, body, base, sheet, &laid, &allowances, side) {
            Ok(rings) => {
                for ring in &rings {
                    let pts: Vec<(f64, f64)> =
                        ring.curves.iter().filter_map(FlatCurve::ends).map(|(a, _)| (a.u, a.v)).collect();
                    eprintln!("TRACE side {side} area {} middle {:?} ends {pts:?}", ring.area, ring.middle);
                }
            }
            Err(why) => eprintln!("TRACE side {side} {why}"),
        }
    }
    let mut upper = unrolled(document, body, base, sheet, &laid, &allowances, 0)?.into_iter();
    let mut lower = unrolled(document, body, base, sheet, &laid, &allowances, 1)?.into_iter();
    let (Some(a), Some(b)) = (upper.next(), lower.next()) else { return Err(NOT_ONE_SHEET.into()) };
    let (mut outer, other) = if a.area >= b.area { (a, b) } else { (b, a) };
    outer.adopt(&other);
    let mut names = FlatNames { outline: outer.names(), ..Default::default() };
    let mut area = outer.area;
    let mut outline = outer.curves;
    let mut below: Vec<Ring> = lower.collect();
    let mut holes = Vec::new();
    for hole in upper {
        // A straight cut has the same middle on both faces, whatever its size.
        let other = below.iter().position(|other| other.middle.dist(hole.middle) <= 1e-3).ok_or(NOT_THROUGH)?;
        let other = below.swap_remove(other);
        let (mut through, other) = if hole.area <= other.area { (hole, other) } else { (other, hole) };
        through.adopt(&other);
        area -= through.area;
        names.holes.push(through.names());
        holes.push(through.curves);
    }
    if !below.is_empty() {
        return Err(NOT_THROUGH.into());
    }
    // The pattern folded up again holds at least the body: more would be a copied flange,
    // or a boss, that the pattern does not show.
    let folded: f64 = sheet
        .bends
        .iter()
        .zip(&allowances)
        .map(|(bend, allowance)| {
            let across = sheet.thickness * (bend.radius + sheet.thickness / 2.0) * bend.angle_deg.to_radians();
            (across - allowance * sheet.thickness) * bend.width
        })
        .sum();
    let most = area * sheet.thickness + folded;
    let formed = document.kernel().mass_properties(body).map_err(|_| NOT_ONE_SHEET)?.volume;
    // Splines are measured along chords.
    if formed > most * (1.0 + 1e-6) + 0.01 {
        return Err(MORE_THAN_SHEET.into());
    }

    let (low, high) = outline
        .iter()
        .map(FlatCurve::bounds)
        .fold((P2::new(f64::MAX, f64::MAX), P2::new(f64::MIN, f64::MIN)), |(lo, hi), (a, b)| {
            (P2::new(lo.u.min(a.u), lo.v.min(a.v)), P2::new(hi.u.max(b.u), hi.v.max(b.v)))
        });
    let by = low.scale(-1.0);
    outline.iter_mut().chain(holes.iter_mut().flatten()).for_each(|curve| curve.moved(by));
    for bend in &mut bends {
        bend.from = bend.from + by;
        bend.to = bend.to + by;
    }
    let carriers = document.kernel().face_carriers(body).map_err(|_| NOT_ONE_SHEET)?;
    names.bends = sheet
        .bends
        .iter()
        .map(|bend| {
            let faces = |skin| carriers.iter().filter(move |face| face.origins.contains(skin)).map(|face| face.id);
            bend.skins.iter().flat_map(faces).collect()
        })
        .collect();
    let size = [high.u - low.u, high.v - low.v];
    Ok((FlatPattern { thickness: sheet.thickness, size, outline, holes, bends }, names))
}

impl Document {
    /// The base flange the part's sheet starts from: none when the part has no flange
    /// above the rollback bar that is not suppressed.
    pub fn base_flange(&self) -> Option<(&Feature, &BaseFlangeFeature)> {
        let active = self.active_count();
        self.features()[..active].iter().filter(|f| !f.suppressed).find_map(|f| match &f.kind {
            FeatureKind::BaseFlange(b) => Some((f, b)),
            _ => None,
        })
    }

    /// The part's flat pattern as its body is now, or why there is none, for people.
    /// `None` for a part with no base flange.
    pub fn flat_pattern(&self) -> Option<Result<FlatPattern, String>> {
        self.flat_pattern_named().map(|found| found.map(|(pattern, _)| pattern))
    }

    /// [`flat_pattern`](Self::flat_pattern) with the body's edges and faces each line
    /// came from.
    pub fn flat_pattern_named(&self) -> Option<Result<(FlatPattern, FlatNames), String>> {
        let (base, flange) = self.base_flange()?;
        let settings = &flange.sheet;
        let end = self.built.len();
        let (Some(sheet), Some(body)) = (self.sheet_in(base.body, end), self.body_at(base.body, end)) else {
            return Some(Err("The base flange has not been built, so there is nothing to unfold.".into()));
        };
        Some(unfold(self, body, base.id, &sheet, settings))
    }
}
