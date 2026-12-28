//! Dimension measurement: values come from the exact 3D curves of the referenced
//! entities, projected into the view for projected dimensions, so a diameter is read
//! from the circle, never from line work.

use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{DimensionSide, Point2, Vec3, dimension_side};

use kurbo::{BezPath, ParamCurve, PathEl, Shape};

use crate::annotation::{
    Anchor, Attach, DimType, DimValue, Dimension, DimensionKind, DimensionSet, LinearOrientation, SetKind,
};
use crate::ids::ViewId;
use crate::part::{Entity, PartIndex, Resolution};
use crate::project::{CircleInfo, ViewTransform};
use crate::view::View;

/// One anchor's geometry for measuring: the entity's exact curve (or, for a face, its
/// fingerprint point) and where on it the anchor attaches.
#[derive(Clone, Debug)]
pub struct AnchorGeometry<'a> {
    /// The edge's curve, or `None` for a face or vertex.
    pub curve: Option<&'a Curve3>,
    /// A point on the entity when there is no curve.
    pub point: Vec3,
    /// Where it attaches.
    pub attach: Attach,
}

/// The model point an anchor stands for. `across` is the view direction an extension
/// line runs in; [`Attach::Min`] and [`Attach::Max`] pick the extreme points of a curve
/// along it.
pub fn anchor_point(a: &AnchorGeometry, xf: &ViewTransform, across: Point2) -> Vec3 {
    let Some(curve) = a.curve else {
        return match a.attach {
            Attach::Point { at } => at,
            _ => a.point,
        };
    };
    match a.attach {
        Attach::Start => curve.start(),
        Attach::End => curve.end(),
        Attach::Mid | Attach::Silhouette | Attach::OnFace { .. } => curve.point_at(0.5),
        Attach::EdgeParameter { t } => curve.point_at(t),
        Attach::Beside { t, off } => curve.point_at(t) + off,
        Attach::Centre => match curve {
            Curve3::Arc { center, .. } | Curve3::Circle { center, .. } => *center,
            _ => curve.point_at(0.5),
        },
        Attach::Min | Attach::Max => {
            let key = |p: &Vec3| {
                let q = xf.vector(*p);
                q.u * across.u + q.v * across.v
            };
            let samples = curve.sample(0.0);
            let pick = if matches!(a.attach, Attach::Max) {
                samples.into_iter().max_by(|p, q| key(p).total_cmp(&key(q)))
            } else {
                samples.into_iter().min_by(|p, q| key(p).total_cmp(&key(q)))
            };
            pick.unwrap_or_else(|| curve.point_at(0.5))
        }
        Attach::Point { at } => at,
    }
}

fn measurable(anchor: &AnchorGeometry<'_>) -> bool {
    anchor.curve.is_some() || matches!(anchor.attach, Attach::Point { .. })
}

fn model_curve<'a>(
    index: &'a PartIndex<'_>,
    xf: &ViewTransform,
    entity: &crate::EntityRef,
) -> Option<(&'a Curve3, std::borrow::Cow<'a, Curve3>)> {
    let Resolution::Found(Entity::Edge(id)) = index.resolve(entity) else { return None };
    let curve = index.edge_curve(id)?;
    let unfolded = match xf.leg_turn(entity.section_leg) {
        Some(turn) => std::borrow::Cow::Owned(turn.curve(curve)),
        None if entity.section_leg == 0 => std::borrow::Cow::Borrowed(curve),
        None => return None,
    };
    Some((curve, unfolded))
}

pub(crate) fn resolve_model_pick(index: &PartIndex, xf: &ViewTransform, anchor: &Anchor) -> Option<Vec3> {
    let (original, curve) = model_curve(index, xf, &anchor.entity)?;
    let geometry = crate::update::anchor_geometry(xf, anchor, Some(original), Some(&curve));
    let at = anchor_point(&geometry, xf, Point2::default());
    (!anchor.attach.breaks_with_edge() || xf.retains(at)).then_some(at)
}

/// Refines a curve pick to its model point and maps it back to the drawing.
pub fn place_model_pick(
    index: &PartIndex,
    xf: &ViewTransform,
    anchor: &mut Anchor,
    drawn: &crate::Curve2,
    at: Option<Point2>,
) -> bool {
    if anchor.attach == Attach::Mid && !xf.breaks.is_empty() {
        let Some(t) = interior_model_pick(index, xf, drawn, at.unwrap_or(anchor.cached)) else { return false };
        anchor.attach = Attach::EdgeParameter { t };
    }
    let Some(at) = resolve_model_pick(index, xf, anchor) else { return false };
    anchor.cached = xf.point(at);
    true
}

fn interior_model_pick(index: &PartIndex, xf: &ViewTransform, drawn: &crate::Curve2, at: Point2) -> Option<f64> {
    let Resolution::Found(Entity::Edge(edge)) = index.resolve(&drawn.source) else { return None };
    let curve = index.edge_curve(edge)?;
    let xf = xf.in_leg(drawn.source.section_leg);
    crate::project::parameter_on_drawn_edge(&xf, curve, at, drawn.path.segments())
}

/// Places a leader on the drawn curve, including a face-backed silhouette. Without `index`
/// the place on the face is found when the note is next read.
pub fn retained_leader(
    drawn: &crate::Curve2,
    xf: &ViewTransform,
    index: Option<&PartIndex>,
    at: Point2,
) -> Option<Anchor> {
    let cached = crate::project::nearest_drawn_point(at, drawn.path.segments())?;
    let attach = if drawn.kind == crate::CurveKind::Edge {
        Attach::EdgeParameter { t: interior_model_pick(index?, xf, drawn, cached)? }
    } else {
        let xf = xf.in_leg(drawn.source.section_leg);
        let seen = xf.unproject(cached);
        let place = index.and_then(|index| match index.resolve(&drawn.source) {
            Resolution::Found(Entity::Face(face)) => index.place_on_face(face, seen, xf.frame.direction),
            _ => None,
        });
        place.map_or(Attach::Point { at: seen }, |at| Attach::OnFace { at })
    };
    Some(Anchor { entity: drawn.source.clone(), attach, cached })
}

/// The direction extension lines of a dimension run in, in the view: across the
/// measuring direction.
pub fn extension_direction(kind: &DimensionKind, a: Point2, b: Point2) -> Point2 {
    match kind {
        DimensionKind::Linear { orientation: LinearOrientation::Horizontal } => Point2::new(0.0, 1.0),
        DimensionKind::Linear { orientation: LinearOrientation::Vertical } => Point2::new(1.0, 0.0),
        _ => {
            let (dx, dy) = (b.u - a.u, b.v - a.v);
            let len = dx.hypot(dy);
            if len > 0.0 { Point2::new(-dy / len, dx / len) } else { Point2::new(0.0, 1.0) }
        }
    }
}

/// Measures a dimension of kind `kind` and type `dim_type` from its anchors in a view
/// with transform `xf`. `None` when the anchors do not fit the kind, such as a diameter
/// on a line.
pub fn measure(kind: &DimensionKind, dim_type: DimType, anchors: &[AnchorGeometry], xf: &ViewTransform) -> Option<f64> {
    match kind {
        DimensionKind::Linear { orientation } => {
            if !anchors.iter().all(measurable) {
                return None;
            }
            let (p, q) = match anchors {
                [one] => {
                    let c = one.curve?;
                    (c.start(), c.end())
                }
                [a, b, ..] => {
                    let across = extension_direction(kind, Point2::default(), Point2::default());
                    (anchor_point(a, xf, across), anchor_point(b, xf, across))
                }
                [] => return None,
            };
            let d = q - p;
            let frame = &xf.frame;
            Some(match (orientation, dim_type) {
                (LinearOrientation::Horizontal, _) => d.dot(frame.right).abs(),
                (LinearOrientation::Vertical, _) => d.dot(frame.up).abs(),
                (LinearOrientation::Aligned, DimType::Projected) => d.dot(frame.right).hypot(d.dot(frame.up)),
                (LinearOrientation::Aligned, DimType::True) => d.length(),
            })
        }
        DimensionKind::Diameter | DimensionKind::Radius => {
            let radius = match anchors.first()?.curve? {
                Curve3::Arc { radius, .. } | Curve3::Circle { radius, .. } => *radius,
                _ => return None,
            };
            Some(if matches!(kind, DimensionKind::Diameter) { 2.0 * radius } else { radius })
        }
        DimensionKind::Angular => {
            let dir = |a: &AnchorGeometry| {
                let c = a.curve?;
                let v = xf.vector(c.end() - c.start());
                let len = v.u.hypot(v.v);
                (len > 0.0).then(|| Point2::new(v.u / len, v.v / len))
            };
            let (a, b) = (dir(anchors.first()?)?, dir(anchors.get(1)?)?);
            Some(acute_angle(a.u * b.u + a.v * b.v))
        }
        DimensionKind::Chamfer => chamfer(anchors, xf).map(|(size, _)| size),
        DimensionKind::Ordinate => None,
    }
}

fn edge_ends(anchors: &[AnchorGeometry], xf: &ViewTransform) -> Option<[Vec3; 4]> {
    let [a, b, c, d] = anchors else { return None };
    if !anchors.iter().all(|g| matches!(g.curve, Some(Curve3::Line { .. }))) {
        return None;
    }
    Some([a, b, c, d].map(|g| anchor_point(g, xf, Point2::default())))
}

fn acute_angle(cos: f64) -> f64 {
    cos.abs().min(1.0).acos().to_degrees()
}

/// The projected ends of two straight model edges, in anchor order.
pub(crate) fn projected_edge_ends(anchors: &[AnchorGeometry], xf: &ViewTransform) -> Option<[Point2; 4]> {
    Some(edge_ends(anchors, xf)?.map(|p| xf.point(p)))
}

/// The retained pieces of a projected centreline, from two edge endpoints per side.
pub fn centreline_segments(points: [Point2; 4], gap: Option<crate::BreakGap>) -> impl Iterator<Item = [Point2; 2]> {
    centreline(points.map(|p| gap.map_or(p, |gap| gap.unshift(p))))
        .into_iter()
        .flat_map(move |[a, b]| gap.map_or([[a, b], [b, b]], |gap| gap.trace_flat(a, b)))
        .filter(|[a, b]| a != b)
}

/// The chamfer leg normal to the adjacent edge and the angle to that edge.
/// Both edges must share a model vertex and lie in the profile plane.
pub fn chamfer(anchors: &[AnchorGeometry], xf: &ViewTransform) -> Option<(f64, f64)> {
    let [a, b, c, d] = edge_ends(anchors, xf)?;
    if ![a, b].into_iter().any(|p| [c, d].into_iter().any(|q| p.distance(q) <= 1e-6)) {
        return None;
    }
    let (bevel, side) = (b - a, d - c);
    if [bevel, side].into_iter().any(|v| v.dot(xf.frame.direction).abs() > 1e-6) {
        return None;
    }
    let normal = bevel.cross(side).length() / side.length();
    let along = bevel.dot(side).abs() / side.length();
    (normal.is_finite() && normal > 1e-6 && along > 1e-6).then(|| (normal, normal.atan2(along).to_degrees()))
}

/// The centreline of two distinct parallel segments, spanning their shared length.
pub fn centreline([a, b, c, d]: [Point2; 4]) -> Option<[Point2; 2]> {
    let span = kurbo::Vec2::new(b.u - a.u, b.v - a.v);
    let other = kurbo::Vec2::new(d.u - c.u, d.v - c.v);
    if span.length() <= 1e-6 || other.length() <= 1e-6 {
        return None;
    }
    let axis = span / span.length();
    let offset = kurbo::Vec2::new(c.u - a.u, c.v - a.v);
    let gap = axis.cross(offset);
    if gap.abs() <= 1e-6 || axis.cross(other / other.length()).abs() > 1e-6 {
        return None;
    }
    let c = axis.dot(offset);
    let d = c + axis.dot(other);
    let (start, end) = (c.min(d).max(0.0), c.max(d).min(span.length()));
    if end - start <= 1e-6 {
        return None;
    }
    let mid = kurbo::Vec2::new(-axis.y, axis.x) * (gap / 2.0);
    Some([start - 2.0, end + 2.0].map(|t| {
        let p = mid + axis * t;
        Point2::new(a.u + p.x, a.v + p.y)
    }))
}

/// The distances of a dimension set from its anchors' geometry, one per anchor after the
/// first, along the set's direction in the view: from anchor 0 for ordinate and baseline
/// sets, from the previous anchor for a chain. `None` with fewer than two anchors.
pub fn measure_set(set: &DimensionSet, anchors: &[AnchorGeometry], xf: &ViewTransform) -> Option<Vec<f64>> {
    if anchors.len() < 2 || !anchors.iter().all(measurable) {
        return None;
    }
    let (axis, across) = match set.orientation {
        LinearOrientation::Vertical => (xf.frame.up, Point2::new(1.0, 0.0)),
        _ => (xf.frame.right, Point2::new(0.0, 1.0)),
    };
    let at: Vec<f64> = anchors.iter().map(|g| anchor_point(g, xf, across).dot(axis)).collect();
    Some(match set.kind {
        SetKind::Chain => at.windows(2).map(|w| (w[1] - w[0]).abs()).collect(),
        SetKind::Ordinate | SetKind::Baseline => at[1..].iter().map(|c| (c - at[0]).abs()).collect(),
    })
}

/// A value at a precision, without a negative zero: `format_value(10.0, 0)` is "10".
pub fn format_value(value: f64, precision: u8) -> String {
    let s = format!("{value:.*}", usize::from(precision));
    if s.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') {
        s.trim_start_matches('-').to_owned()
    } else {
        s
    }
}

/// The displayed value of a dimension, without prefix or tolerance: what "changed"
/// compares.
pub fn value_text(d: &Dimension) -> String {
    match &d.value {
        DimValue::Measured { value } => {
            let size = format_value(*value, d.precision);
            d.chamfer_angle.map_or_else(
                || size.clone(),
                |angle| format!("{size} × {}°", format_value(angle, precision_for(angle))),
            )
        }
        DimValue::Driving { parameter } => format!("{}.{}", parameter.feature, parameter.name),
    }
}

/// The full text of a dimension in the ISO style: see [`display_text`].
pub fn dimension_text(d: &Dimension) -> String {
    display_text(d, &crate::library::style("iso").symbols)
}

/// Decimal places that show `value` exactly when it is a whole number or has one or two
/// decimals, otherwise two.
pub fn precision_for(value: f64) -> u8 {
    for p in 0..2u8 {
        let k = 10f64.powi(i32::from(p));
        if ((value * k).round() - value * k).abs() < 1e-6 {
            return p;
        }
    }
    2
}

/// What a view curve is, geometrically, in view millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveShape {
    /// A straight segment.
    Line {
        /// Start.
        a: Point2,
        /// End.
        b: Point2,
    },
    /// A full circle.
    Circle {
        /// Centre.
        centre: Point2,
        /// Radius.
        radius: f64,
    },
    /// A circular arc.
    Arc {
        /// Centre.
        centre: Point2,
        /// Radius.
        radius: f64,
        /// Start.
        a: Point2,
        /// End.
        b: Point2,
    },
    /// Anything else, by its ends.
    Other {
        /// Start.
        a: Point2,
        /// End.
        b: Point2,
    },
}

impl CurveShape {
    /// Where the curve starts.
    pub fn start(&self) -> Point2 {
        match *self {
            CurveShape::Line { a, .. } | CurveShape::Arc { a, .. } | CurveShape::Other { a, .. } => a,
            CurveShape::Circle { centre, radius } => Point2::new(centre.u + radius, centre.v),
        }
    }

    /// Where the curve ends.
    pub fn end(&self) -> Point2 {
        match *self {
            CurveShape::Line { b, .. } | CurveShape::Arc { b, .. } | CurveShape::Other { b, .. } => b,
            CurveShape::Circle { centre, radius } => Point2::new(centre.u + radius, centre.v),
        }
    }

    /// The middle of the curve, or a round's centre.
    pub fn mid(&self) -> Point2 {
        let (a, b) = (self.start(), self.end());
        match *self {
            CurveShape::Circle { centre, .. } => centre,
            _ => Point2::new((a.u + b.u) / 2.0, (a.v + b.v) / 2.0),
        }
    }

    /// True for circles and arcs.
    pub fn is_round(&self) -> bool {
        matches!(self, CurveShape::Circle { .. } | CurveShape::Arc { .. })
    }
}

fn pt(p: kurbo::Point) -> Point2 {
    Point2::new(p.x, p.y)
}

/// Classifies a path: a single straight segment is a line, a closed path of curves a
/// circle, an open path of curves whose points lie at one distance from a centre an arc.
pub fn shape_of(path: &BezPath) -> CurveShape {
    let els = path.elements();
    let first = match els.first() {
        Some(PathEl::MoveTo(p)) => *p,
        _ => return CurveShape::Other { a: Point2::new(0.0, 0.0), b: Point2::new(0.0, 0.0) },
    };
    if els.len() == 2
        && let PathEl::LineTo(b) = els[1]
    {
        return CurveShape::Line { a: pt(first), b: pt(b) };
    }
    let closed = els.iter().any(|e| matches!(e, PathEl::ClosePath));
    let curved = els.iter().any(|e| matches!(e, PathEl::CurveTo(..) | PathEl::QuadTo(..)));
    let bbox = path.bounding_box();
    let centre = bbox.center();
    let mut last = first;
    for e in els {
        match e {
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => last = *p,
            _ => {}
        }
    }
    if curved && closed && (bbox.width() - bbox.height()).abs() < 1e-3 * bbox.width().max(1.0) {
        return CurveShape::Circle { centre: pt(centre), radius: bbox.width() / 2.0 };
    }
    if curved && !closed {
        // An arc: fit a centre from three points.
        let samples: Vec<kurbo::Point> =
            path.segments().flat_map(|s| [s.eval(0.0), s.eval(0.5), s.eval(1.0)]).collect();
        if samples.len() >= 3
            && let Some(c) = circumcentre(samples[0], samples[samples.len() / 2], samples[samples.len() - 1])
        {
            let r = c.distance(samples[0]);
            if samples.iter().all(|p| (c.distance(*p) - r).abs() < 1e-3 * r.max(1.0)) {
                return CurveShape::Arc { centre: pt(c), radius: r, a: pt(first), b: pt(last) };
            }
        }
    }
    if !curved && els.len() > 2 && !closed {
        // A sampled curve: treat as an arc when it is one, otherwise by its ends.
        let pts: Vec<kurbo::Point> = els
            .iter()
            .filter_map(|e| match e {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect();
        if pts.len() >= 3
            && let Some(c) = circumcentre(pts[0], pts[pts.len() / 2], pts[pts.len() - 1])
        {
            let r = c.distance(pts[0]);
            if r.is_finite() && pts.iter().all(|p| (c.distance(*p) - r).abs() < 1e-2 * r.max(1.0)) {
                return CurveShape::Arc { centre: pt(c), radius: r, a: pt(first), b: pt(last) };
            }
        }
    }
    CurveShape::Other { a: pt(first), b: pt(last) }
}

fn circumcentre(a: kurbo::Point, b: kurbo::Point, c: kurbo::Point) -> Option<kurbo::Point> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-9 {
        return None;
    }
    let (a2, b2, c2) = (a.x * a.x + a.y * a.y, b.x * b.x + b.y * b.y, c.x * c.x + c.y * c.y);
    let ux = (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d;
    let uy = (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d;
    Some(kurbo::Point::new(ux, uy))
}

/// One Smart dimension pick: a curve of a view, or one of its ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// The view.
    pub view: ViewId,
    /// Index of the curve in the view's geometry.
    pub curve: usize,
    /// `Some` when the click landed on an end of the curve: which one.
    pub end: Option<Attach>,
    /// Click position in view millimetres.
    pub at: Option<Point2>,
}

/// What Smart dimension proposes from its picks, before placement decides the
/// orientation.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    /// The view.
    pub view: ViewId,
    /// What it would measure.
    pub kind: DimensionKind,
    /// Its anchors so far.
    pub anchors: Vec<Anchor>,
    /// For a linear proposal between two points: the two points in view millimetres.
    pub points: Vec<Point2>,
    model_points: Option<Vec<Point2>>,
    /// Radius in view millimetres for diameter and radius dimensions.
    pub radius: f64,
    /// Angle in degrees for angular dimensions.
    pub angle: f64,
    /// Centre of the round for diameter and radius dimensions.
    pub centre: Point2,
    /// Whether the proposal is complete or wants another pick.
    pub complete: bool,
}

impl Proposal {
    /// The distance at the selected orientation, in model millimetres.
    pub fn distance(&self, orientation: LinearOrientation, scale: f64) -> f64 {
        let points = self.model_points.as_ref().unwrap_or(&self.points);
        linear_value(orientation, points[0], points[1], scale)
    }
}

fn anchor(curve: &crate::Curve2, attach: Attach, at: Point2) -> Anchor {
    Anchor { entity: curve.source.clone(), attach, cached: at }
}

/// Uses a complete edge's exact circle metadata across visibility fragments.
pub fn shape_of_curve(curve: &crate::Curve2, circles: &[CircleInfo]) -> CurveShape {
    if let Some(circle) = circles.iter().find(|c| c.entity.same_projected_entity(&curve.source)) {
        return CurveShape::Circle { centre: circle.centre, radius: circle.radius };
    }
    shape_of(&curve.path)
}

/// The selected end in view millimetres.
pub fn endpoint(curve: &crate::Curve2, shape: CurveShape, attach: Attach) -> Point2 {
    endpoint_at(curve.ends, shape, attach)
}

fn endpoint_at(ends: Option<[Point2; 2]>, shape: CurveShape, attach: Attach) -> Point2 {
    if attach == Attach::Start {
        ends.map_or_else(|| shape.start(), |p| p[0])
    } else {
        ends.map_or_else(|| shape.end(), |p| p[1])
    }
}

/// Reads one or two picks the way SolidWorks does: a line gives its length, a circle a
/// diameter, an arc a radius, two parallel lines a distance, two other lines an angle,
/// a round and a line the distance from the centre, two ends a point-to-point distance.
pub fn propose(view: &View, picks: &[Pick], circles: &[CircleInfo]) -> Option<Proposal> {
    propose_from(view.id, picks, |pick| {
        let curve = view.geometry.curves.get(pick.curve)?;
        Some((curve, shape_of_curve(curve, circles), curve.ends))
    })
}

/// Makes a proposal from the original model edges, then places its anchors on the view.
pub fn propose_model(view: &View, picks: &[Pick], index: &PartIndex, xf: &ViewTransform) -> Option<Proposal> {
    let flat = xf.unbroken();
    let mut proposal = propose_from(view.id, picks, |pick| {
        let c = view.geometry.curves.get(pick.curve)?;
        let (_, curve) = model_curve(index, xf, &c.source)?;
        let shape = shape_of(&crate::project::path_of(&curve, &flat));
        let ends = [curve.start(), curve.end()].map(|p| flat.precise_point(p));
        Some((c, shape, Some(ends)))
    })?;
    let mut model = Vec::with_capacity(proposal.anchors.len());
    for (i, anchor) in proposal.anchors.iter_mut().enumerate() {
        if anchor.attach == Attach::Mid && !xf.breaks.is_empty() {
            let pick = picks.get(i)?;
            let drawn = view.geometry.curves.get(pick.curve)?;
            let at = pick.at.unwrap_or_else(|| shape_of(&drawn.path).mid());
            anchor.attach = Attach::EdgeParameter { t: interior_model_pick(index, xf, drawn, at)? };
        }
        let point = resolve_model_pick(index, xf, anchor)?;
        anchor.cached = xf.point(point);
        model.push(point);
    }
    if !proposal.points.is_empty() {
        proposal.model_points = Some(model.iter().map(|p| flat.precise_point(*p)).collect());
        proposal.points = proposal.anchors.iter().map(|a| a.cached).collect();
    }
    if let [at] = model.as_slice() {
        proposal.centre = xf.point(*at);
    }
    Some(proposal)
}

fn propose_from<'a>(
    view: ViewId,
    picks: &[Pick],
    curve: impl Fn(&Pick) -> Option<(&'a crate::Curve2, CurveShape, Option<[Point2; 2]>)>,
) -> Option<Proposal> {
    let (first, s1, ends1) = curve(picks.first()?)?;
    let base = Proposal {
        view,
        kind: DimensionKind::Linear { orientation: LinearOrientation::Horizontal },
        anchors: Vec::new(),
        points: Vec::new(),
        model_points: None,
        radius: 0.0,
        angle: 0.0,
        centre: Point2::new(0.0, 0.0),
        complete: true,
    };
    if picks.len() == 1 {
        let p = &picks[0];
        return Some(match (s1, p.end) {
            (CurveShape::Circle { centre, radius }, _) => Proposal {
                kind: DimensionKind::Diameter,
                anchors: vec![anchor(first, Attach::Centre, centre)],
                radius,
                centre,
                ..base
            },
            (CurveShape::Arc { centre, radius, .. }, None) => Proposal {
                kind: DimensionKind::Radius,
                anchors: vec![anchor(first, Attach::Centre, centre)],
                radius,
                centre,
                ..base
            },
            (shape @ (CurveShape::Line { .. } | CurveShape::Other { .. }), None) => {
                let a = endpoint_at(ends1, shape, Attach::Start);
                let b = endpoint_at(ends1, shape, Attach::End);
                Proposal {
                    anchors: vec![anchor(first, Attach::Start, a), anchor(first, Attach::End, b)],
                    points: vec![a, b],
                    ..base
                }
            }
            (shape, Some(end)) => {
                let at = endpoint_at(ends1, shape, end);
                Proposal { anchors: vec![anchor(first, end, at)], points: vec![at], complete: false, ..base }
            }
        });
    }
    let (second, s2, ends2) = curve(picks.get(1)?)?;
    let (p1, p2) = (&picks[0], &picks[1]);
    // Two ends, or an end and a curve: point to point or point to the curve's reference.
    let point_of = |pick: &Pick, shape: CurveShape, ends: Option<[Point2; 2]>| -> (Attach, Point2) {
        if let CurveShape::Circle { centre, .. } = shape {
            return (Attach::Centre, centre);
        }
        match pick.end {
            Some(end) => (end, endpoint_at(ends, shape, end)),
            None => match shape {
                CurveShape::Circle { centre, .. } | CurveShape::Arc { centre, .. } => (Attach::Centre, centre),
                _ => (Attach::Mid, shape.mid()),
            },
        }
    };
    if let (CurveShape::Line { a: a1, b: b1 }, CurveShape::Line { a: a2, b: b2 }) = (s1, s2)
        && p1.end.is_none()
        && p2.end.is_none()
    {
        let d1 = kurbo::Vec2::new(b1.u - a1.u, b1.v - a1.v);
        let d2 = kurbo::Vec2::new(b2.u - a2.u, b2.v - a2.v);
        let cross = d1.x * d2.y - d1.y * d2.x;
        if cross.abs() < 1e-6 * d1.length() * d2.length() {
            // Parallel: the distance between them, measured across.
            let m1 = s1.mid();
            let m2 = s2.mid();
            return Some(Proposal {
                anchors: vec![anchor(first, Attach::Mid, m1), anchor(second, Attach::Mid, m2)],
                points: vec![m1, m2],
                ..base
            });
        }
        let angle = acute_angle(d1.dot(d2) / (d1.length() * d2.length()));
        return Some(Proposal {
            kind: DimensionKind::Angular,
            anchors: vec![anchor(first, Attach::Mid, s1.mid()), anchor(second, Attach::Mid, s2.mid())],
            points: vec![s1.mid(), s2.mid()],
            angle,
            ..base
        });
    }
    let (at1, q1) = point_of(p1, s1, ends1);
    let (at2, q2) = point_of(p2, s2, ends2);
    Some(Proposal { anchors: vec![anchor(first, at1, q1), anchor(second, at2, q2)], points: vec![q1, q2], ..base })
}

/// The orientation a placement gives a linear dimension between two points: above or
/// below the span measures horizontally, beside it vertically, between them or off a corner
/// along the line, as [`dimension_side`] reads it.
pub fn orientation_for(points: &[Point2], placement: Point2) -> LinearOrientation {
    let [a, b] = [points[0], points[1]];
    let (du, dv) = ((b.u - a.u).abs(), (b.v - a.v).abs());
    if dv < 1e-6 {
        return LinearOrientation::Horizontal;
    }
    if du < 1e-6 {
        return LinearOrientation::Vertical;
    }
    match dimension_side([a.u, a.v], [b.u, b.v], [placement.u, placement.v]) {
        DimensionSide::Across => LinearOrientation::Horizontal,
        DimensionSide::Up => LinearOrientation::Vertical,
        DimensionSide::Along => LinearOrientation::Aligned,
    }
}

/// The measured value of a linear dimension between two view points, in model units.
pub fn linear_value(orientation: LinearOrientation, a: Point2, b: Point2, scale: f64) -> f64 {
    let d = match orientation {
        LinearOrientation::Horizontal => (b.u - a.u).abs(),
        LinearOrientation::Vertical => (b.v - a.v).abs(),
        LinearOrientation::Aligned => ((b.u - a.u).powi(2) + (b.v - a.v).powi(2)).sqrt(),
    };
    d / scale
}

/// The text a dimension shows in a dimension style: `<DIM>` in its text replaced by
/// the value with the style's prefix, suffix and tolerance, in parentheses when the
/// style marks reference dimensions so.
pub fn display_text(dim: &Dimension, symbols: &crate::library::Symbols) -> String {
    let value = match &dim.value {
        crate::DimValue::Measured { value } => *value,
        crate::DimValue::Driving { .. } => 0.0,
    };
    let number = format_value(value, dim.precision);
    let prefix = match dim.kind {
        DimensionKind::Diameter => symbols.diameter.as_str(),
        DimensionKind::Radius => symbols.radius.as_str(),
        _ => "",
    };
    let suffix = match dim.kind {
        DimensionKind::Angular => symbols.degree.as_str(),
        _ => "",
    };
    let core = format!("{prefix}{number}{suffix}");
    let with_tol = match dim.tolerance {
        crate::Tolerance::None | crate::Tolerance::Basic => core,
        crate::Tolerance::Fit { class } => format!("{core} {class}"),
        crate::Tolerance::Symmetric { value } => {
            format!("{core} ±{}", format_value(value, dim.precision.max(1)))
        }
        crate::Tolerance::Deviation { upper, lower } => {
            // Each with its own sign, and one of nothing is written 0, with no decimals (ISO 129-1).
            let deviation = |value: f64| match value {
                0.0 => "0".to_owned(),
                v if v > 0.0 => format!("+{}", format_value(v, dim.precision.max(1))),
                v => format_value(v, dim.precision.max(1)),
            };
            format!("{core} {}/{}", deviation(upper), deviation(lower))
        }
        crate::Tolerance::Limits { upper, lower } => {
            format!(
                "{} / {}",
                format_value(value + upper, dim.precision.max(1)),
                format_value(value + lower, dim.precision.max(1))
            )
        }
    };
    let with_tol = if let Some(angle) = dim.chamfer_angle {
        format!("{with_tol} {} {}{}", symbols.times, format_value(angle, precision_for(angle)), symbols.degree)
    } else {
        with_tol
    };
    let text = if dim.text.is_empty() { Dimension::VALUE_TEXT.to_owned() } else { dim.text.clone() };
    let text = text.replace(Dimension::VALUE_TEXT, &with_tol);
    if symbols.reference_parentheses && !dim.requirement && matches!(dim.value, crate::DimValue::Measured { .. }) {
        format!("({text})")
    } else {
        text
    }
}

/// The radius, in model millimetres, of a round edge.
pub fn radius_of(curve: &Curve3) -> Option<f64> {
    match curve {
        Curve3::Circle { radius, .. } | Curve3::Arc { radius, .. } => Some(*radius),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::Tolerance;
    use soliddraft_kernel_api::drawing::{StandardView, ViewSpec};

    fn xf() -> ViewTransform {
        ViewTransform::new(ViewSpec::standard(StandardView::Front).frame().unwrap(), 0.5, Point2::new(0.0, 0.0))
    }

    #[test]
    fn chamfer_uses_the_model_leg_and_rejects_a_projected_false_corner() {
        let bevel = Curve3::Line { a: Vec3::ZERO, b: Vec3::new(6.0, 0.0, 6.0) };
        let ends = |side: Curve3| {
            let anchors = [
                AnchorGeometry { curve: Some(&bevel), point: Vec3::ZERO, attach: Attach::Start },
                AnchorGeometry { curve: Some(&bevel), point: Vec3::ZERO, attach: Attach::End },
                AnchorGeometry { curve: Some(&side), point: Vec3::ZERO, attach: Attach::Start },
                AnchorGeometry { curve: Some(&side), point: Vec3::ZERO, attach: Attach::End },
            ];
            chamfer(&anchors, &xf())
        };
        let (size, angle) = ends(Curve3::Line { a: Vec3::ZERO, b: Vec3::new(-20.0, 0.0, 0.0) }).unwrap();
        assert!((size - 6.0).abs() < 1e-9);
        assert!((angle - 45.0).abs() < 1e-9);
        assert_eq!(ends(Curve3::Line { a: Vec3::Y, b: Vec3::new(-20.0, 1.0, 0.0) }), None);
        assert_eq!(ends(Curve3::Line { a: Vec3::ZERO, b: Vec3::new(-20.0, 1.0, 0.0) }), None);
    }

    #[test]
    fn centreline_spans_the_shared_length_of_parallel_edges() {
        let p = Point2::new;
        assert_eq!(
            centreline([p(0.0, 0.0), p(15.0, 0.0), p(20.0, 6.0), p(5.0, 6.0)]),
            Some([p(3.0, 3.0), p(17.0, 3.0)])
        );
        assert_eq!(centreline([p(0.0, 0.0), p(15.0, 0.0), p(20.0, 6.0), p(16.0, 6.0)]), None);
        assert_eq!(centreline([p(0.0, 0.0), p(15.0, 0.0), p(10.0, 6.0), p(5.0, 7.0)]), None);
    }

    #[test]
    fn linear_dimensions_measure_model_lengths_along_the_view() {
        let a = Curve3::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(0.0, 0.0, 60.0) };
        let b = Curve3::Line { a: Vec3::new(120.0, 5.0, 0.0), b: Vec3::new(120.0, 5.0, 10.0) };
        let anchors = [
            AnchorGeometry { curve: Some(&a), point: Vec3::ZERO, attach: Attach::Start },
            AnchorGeometry { curve: Some(&b), point: Vec3::ZERO, attach: Attach::End },
        ];
        let h = DimensionKind::Linear { orientation: LinearOrientation::Horizontal };
        let v = DimensionKind::Linear { orientation: LinearOrientation::Vertical };
        let aligned = DimensionKind::Linear { orientation: LinearOrientation::Aligned };
        assert_eq!(measure(&h, DimType::Projected, &anchors, &xf()), Some(120.0), "the view's scale does not matter");
        assert_eq!(measure(&v, DimType::Projected, &anchors, &xf()), Some(10.0));
        let projected = measure(&aligned, DimType::Projected, &anchors, &xf()).unwrap();
        let true_length = measure(&aligned, DimType::True, &anchors, &xf()).unwrap();
        assert!((projected - 120.0f64.hypot(10.0)).abs() < 1e-9 && true_length > projected);
        assert_eq!(measure(&v, DimType::Projected, &anchors[1..], &xf()), Some(10.0), "one edge gives its length");
    }

    #[test]
    fn diameters_come_from_the_circle() {
        let c = Curve3::Circle { center: Vec3::new(70.0, 45.0, 30.0), normal: Vec3::Z, radius: 12.0 };
        let anchors = [AnchorGeometry { curve: Some(&c), point: Vec3::ZERO, attach: Attach::Centre }];
        assert_eq!(measure(&DimensionKind::Diameter, DimType::Projected, &anchors, &xf()), Some(24.0));
        assert_eq!(measure(&DimensionKind::Radius, DimType::Projected, &anchors, &xf()), Some(12.0));
        let max = anchor_point(&anchors[0].clone(), &xf(), Point2::new(1.0, 0.0));
        let right = AnchorGeometry { attach: Attach::Max, ..anchors[0].clone() };
        assert!(anchor_point(&right, &xf(), Point2::new(1.0, 0.0)).distance(Vec3::new(82.0, 45.0, 30.0)) < 1e-6);
        assert_eq!(max, Vec3::new(70.0, 45.0, 30.0));
    }

    #[test]
    fn values_format_at_their_precision() {
        assert_eq!(format_value(10.0, 0), "10");
        assert_eq!(format_value(-0.0001, 2), "0.00");
        assert_eq!(format_value(12.345, 1), "12.3");
        assert_eq!(
            (precision_for(10.0), precision_for(4.5), precision_for(1.25), precision_for(1.0 / 3.0)),
            (0, 1, 2, 2)
        );
        let mut d = Dimension::measured(DimensionKind::Diameter, 9.0, 0);
        d.text = "4X <DIM> THRU".into();
        assert_eq!(dimension_text(&d), "4X Ø9 THRU");
        d.tolerance = Tolerance::Symmetric { value: 0.1 };
        assert_eq!(dimension_text(&d), "4X Ø9 ±0.1 THRU");
    }
}
