//! Model items: the part's feature dimensions brought into the drawing, each once, in the
//! view that shows it best, as reference dimensions anchored to real edges.
//!
//! The part's definition says what to dimension ([`ModelDimension`]: a width between
//! two planes, a diameter of a circle, a hole callout). The import finds, in each
//! candidate view, the edges that carry those planes or that circle, prefers views where
//! the sketch is seen true shape and the edges are visible, and places the dimension
//! outside the view, stacking parallel dimensions with the shorter ones nearer the view.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{EdgeId, Point2, Vec3};

use crate::annotation::{
    Anchor, Annotation, AnnotationKind, AnnotationState, Attach, Dimension, DimensionKind, LinearOrientation,
    PmiSource, StyleOverrides,
};
use crate::ids::ViewId;
use crate::library::StyleFile;
use crate::measure::{AnchorGeometry, anchor_point, format_value, measure, precision_for};
use crate::part::{Part, PartIndex};
use crate::project::ViewContext;
use crate::{Drawing, DrawingError};

/// A dimension of one of the part's features.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelDimension {
    /// The feature it belongs to, such as `"plate"`.
    pub feature: String,
    /// What it is in the feature, such as `"width"` or `"depth"`.
    pub name: String,
    /// What it measures.
    pub measure: ModelMeasure,
    /// How many identical features it stands for, such as 4 for a pattern of holes.
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

/// What a model dimension measures, in model space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ModelMeasure {
    /// The distance along `axis` between the planes normal to it through `from` and `to`.
    Distance {
        /// Unit direction measured along.
        axis: Vec3,
        /// A point on the first plane.
        from: Vec3,
        /// A point on the second plane.
        to: Vec3,
        /// The normal of the sketch the dimension belongs to, if any: a view looking
        /// along it shows the sketch true shape and is preferred.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sketch_normal: Option<Vec3>,
    },
    /// The distance along `axis` between two points of the model, such as the centres
    /// of two pattern copies.
    PointDistance {
        /// Unit direction measured along.
        axis: Vec3,
        /// The first point.
        from: Vec3,
        /// The second point.
        to: Vec3,
        /// The normal of the sketch the dimension belongs to, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sketch_normal: Option<Vec3>,
    },
    /// The diameter of a circle.
    Diameter {
        /// A point on the circle's axis.
        center: Vec3,
        /// The circle's axis.
        normal: Vec3,
        /// Its radius.
        radius: f64,
    },
    /// The radius of an arc, such as a fillet.
    Radius {
        /// A point on the arc's axis.
        center: Vec3,
        /// The arc's plane normal.
        normal: Vec3,
        /// Its radius.
        radius: f64,
    },
    /// A hole callout on a hole's circle.
    Hole {
        /// The centre of the hole.
        center: Vec3,
        /// The hole's axis.
        normal: Vec3,
        /// The hole's radius.
        radius: f64,
    },
    /// A chamfer: the bevel edge (a, b) and the adjoining edge (c, d) that meet at a
    /// vertex.
    Chamfer {
        /// One end of the bevel edge.
        a: Vec3,
        /// The other end of the bevel edge.
        b: Vec3,
        /// One end of the adjoining edge.
        c: Vec3,
        /// The other end of the adjoining edge.
        d: Vec3,
    },
    /// A round (circular) pattern: count, pitch circle and angle between copies.
    RoundPattern {
        /// A point on the axis.
        center: Vec3,
        /// The axis direction.
        normal: Vec3,
        /// A point of one copy, away from the axis.
        seed: Vec3,
        /// Number of copies, including the original.
        count: u32,
        /// Angle between neighbouring copies, in degrees.
        angle: f64,
    },
    /// An angular size shown as a leader callout at a point of the part.
    Angle {
        /// Where the leader points.
        at: Vec3,
        /// The angle in degrees.
        value: f64,
    },
}

/// What [`import`] did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportReport {
    /// Dimensions placed.
    pub placed: usize,
    /// Duplicates left out.
    pub duplicates: usize,
    /// Dimensions no view could carry, with the reason, as "feature name: reason".
    pub skipped: Vec<String>,
}

/// Lengths below this are zero, relative to the part's size.
const GEOM_TOL: f64 = 1e-6;

/// Distance from the outline to a leader's elbow, in sheet millimetres.
const LEADER_OUTSET: f64 = 4.0;

/// One planned annotation before it is placed.
struct Plan {
    view: ViewId,
    body: PlanBody,
    /// The text, with `<DIM>` standing for the formatted value.
    text: String,
    anchors: Vec<(EdgeId, u8, Attach, Point2)>,
    value: f64,
    precision: u8,
    chamfer_angle: Option<f64>,
    /// For linear dimensions: side (+1 or -1 along the extension direction) and the span.
    side: f64,
    span: f64,
    centre: Point2,
    /// For an aligned dimension, the direction across the measured line in the view.
    across: Option<Point2>,
}

enum PlanBody {
    Dimension(DimensionKind),
    HoleCallout,
    Note { source: PmiSource },
}

/// Brings `part.dimensions` into the views of sheet `sheet`, once each.
pub fn import(
    drawing: &mut Drawing,
    sheet: usize,
    part: &Part,
    index: &PartIndex,
    views: &[ViewContext],
) -> Result<ImportReport, DrawingError> {
    let mut report = ImportReport::default();
    let size = index_size(index);
    let tol = GEOM_TOL * size;
    let mut seen: HashSet<String> = HashSet::new();
    let template = drawing.sheets.get(sheet).map(|s| s.template.as_str()).unwrap_or("");
    let style = crate::library::template(template).style_file();
    let symbols = &style.symbols;
    let times = symbols.times.clone();
    let mut plans = Vec::new();
    for d in &part.dimensions {
        if !seen.insert(dedupe_key(&d.measure)) {
            report.duplicates += 1;
            continue;
        }
        // A flat pattern shows the unfolded sheet, where the part's dimensions are not.
        let candidates: Vec<&ViewContext> = views.iter().filter(|v| v.shows_the_body_square_on()).collect();
        let plan = match &d.measure {
            ModelMeasure::Distance { axis, from, to, sketch_normal } => {
                plan_distance(index, &candidates, *axis, *from, *to, *sketch_normal, false, tol)
            }
            ModelMeasure::PointDistance { axis, from, to, sketch_normal } => {
                plan_distance(index, &candidates, *axis, *from, *to, *sketch_normal, true, tol)
            }
            ModelMeasure::Diameter { center, normal, radius } => {
                plan_arc_or_circle(index, &candidates, *center, *normal, *radius, DimensionKind::Diameter, tol)
            }
            ModelMeasure::Radius { center, normal, radius } => {
                plan_arc_or_circle(index, &candidates, *center, *normal, *radius, DimensionKind::Radius, tol)
            }
            ModelMeasure::Hole { center, normal, radius } => {
                plan_hole(index, &candidates, *center, *normal, *radius, tol, part, symbols)
            }
            ModelMeasure::Chamfer { a, b, c, d } => plan_chamfer(index, &candidates, *a, *b, *c, *d, tol),
            ModelMeasure::RoundPattern { center, normal, seed, count, angle } => {
                plan_round_pattern(index, &candidates, *center, *normal, *seed, *count, *angle, d, symbols, tol)
            }
            ModelMeasure::Angle { at, value } => plan_angle(index, &candidates, *at, *value, d, symbols, tol),
        };
        match plan {
            Ok(mut p) => {
                if d.count > 1 && matches!(&p.body, PlanBody::Dimension(_)) {
                    p.text = format!("{}{} {}", d.count, times, Dimension::VALUE_TEXT);
                }
                plans.push(p);
            }
            Err(why) => report.skipped.push(format!("{} {}: {why}", d.feature, plain_name(&d.name))),
        }
    }
    report.placed = plans.len();
    place(drawing, sheet, index, plans, style);
    Ok(report)
}

/// Brings `part.dimensions` into the views of sheet `sheet`, projecting each view
/// through the kernel first.
pub fn import_part(drawing: &mut Drawing, sheet: usize, part: &Part) -> Result<ImportReport, DrawingError> {
    let index = PartIndex::build(part)?;
    let ids: Vec<_> = drawing.sheets.get(sheet).map(|s| s.views.iter().map(|v| v.id).collect()).unwrap_or_default();
    let contexts =
        ids.into_iter().map(|id| ViewContext::compute(drawing, part, &index, id)).collect::<Result<Vec<_>, _>>()?;
    import(drawing, sheet, part, &index, &contexts)
}

/// The plain words for a size's name in a message.
fn plain_name(name: &str) -> String {
    match name {
        "callout" => "hole callout".to_owned(),
        "pattern" => "pattern".to_owned(),
        "thickness" => "wall thickness".to_owned(),
        other => other.replace('_', " ").to_lowercase(),
    }
}

/// The text a callout or leader note shows for a measure, in the drawing's symbols.
pub fn note_text(m: &ModelMeasure, symbols: &crate::library::Symbols) -> Option<String> {
    match m {
        ModelMeasure::RoundPattern { center, normal, seed, count, angle, .. } => {
            let n = normal.normalized()?;
            let off = *seed - *center;
            let radius = (off - n * off.dot(n)).length();
            let diameter = 2.0 * radius;
            let value = format_value(round_value(diameter), precision_for(diameter));
            let at = format_value(round_value(*angle), precision_for(*angle));
            Some(format!("{count}{} {}{value} {at}{}", symbols.times, symbols.diameter, symbols.degree))
        }
        ModelMeasure::Angle { value, .. } => {
            Some(format!("{}{}", format_value(round_value(*value), precision_for(*value)), symbols.degree))
        }
        _ => None,
    }
}

fn index_size(index: &PartIndex) -> f64 {
    let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut hi = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (_, c) in index.edges() {
        for p in [c.start(), c.end(), c.point_at(0.5)] {
            lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
    }
    (hi - lo).length().max(1.0)
}

fn dedupe_key(m: &ModelMeasure) -> String {
    let r = |v: f64| format!("{:.4}", v + 0.0);
    match m {
        ModelMeasure::Distance { axis, from, to, .. } => {
            let a = canonical_axis(*axis);
            let (s, e) = (from.dot(a), to.dot(a));
            format!("d {} {} {} {} {}", r(a.x), r(a.y), r(a.z), r(s.min(e)), r(s.max(e)))
        }
        ModelMeasure::PointDistance { axis, from, to, .. } => {
            let a = canonical_axis(*axis);
            let (s, e) = (from.dot(a), to.dot(a));
            format!("pd {} {} {} {} {}", r(a.x), r(a.y), r(a.z), r(s.min(e)), r(s.max(e)))
        }
        ModelMeasure::Diameter { center, normal, radius } => {
            let n = canonical_axis(*normal);
            let c = *center - n * center.dot(n);
            format!("o {} {} {} {} {} {} {}", r(n.x), r(n.y), r(n.z), r(c.x), r(c.y), r(c.z), r(*radius))
        }
        ModelMeasure::Radius { center, normal, radius } => {
            let n = canonical_axis(*normal);
            let c = *center - n * center.dot(n);
            format!("r {} {} {} {} {} {} {}", r(n.x), r(n.y), r(n.z), r(c.x), r(c.y), r(c.z), r(*radius))
        }
        ModelMeasure::Hole { center, normal, radius } => {
            let n = canonical_axis(*normal);
            let c = *center - n * center.dot(n);
            format!("h {} {} {} {} {} {} {}", r(n.x), r(n.y), r(n.z), r(c.x), r(c.y), r(c.z), r(*radius))
        }
        ModelMeasure::Chamfer { a, b, c, d } => {
            format!(
                "c {} {} {} {} {} {} {} {} {} {} {} {}",
                r(a.x),
                r(a.y),
                r(a.z),
                r(b.x),
                r(b.y),
                r(b.z),
                r(c.x),
                r(c.y),
                r(c.z),
                r(d.x),
                r(d.y),
                r(d.z)
            )
        }
        ModelMeasure::RoundPattern { center, normal, seed, count, angle } => {
            let n = canonical_axis(*normal);
            format!(
                "rp {} {} {} {} {} {} {} {} {} {} {}",
                r(center.x),
                r(center.y),
                r(center.z),
                r(n.x),
                r(n.y),
                r(n.z),
                r(seed.x),
                r(seed.y),
                r(seed.z),
                count,
                angle
            )
        }
        ModelMeasure::Angle { at, value } => {
            format!("a {} {} {} {}", r(at.x), r(at.y), r(at.z), angle_key(*value))
        }
    }
}

fn angle_key(a: f64) -> String {
    format!("{:.3}", a)
}

/// The axis with its largest component positive, so opposite directions compare equal.
fn canonical_axis(a: Vec3) -> Vec3 {
    let a = a.normalized().unwrap_or(Vec3::Z);
    let big = [a.x, a.y, a.z].into_iter().max_by(|p, q| p.abs().total_cmp(&q.abs())).unwrap_or(1.0);
    if big < 0.0 { -a } else { a }
}

/// The best edge of the body lying in the plane through `p` normal to `axis` and not
/// seen end on in `view`: visible first, then the longest in the view, then the nearest
/// the eye.
pub(crate) fn plane_edge(
    index: &PartIndex,
    view: &ViewContext,
    p: Vec3,
    axis: Vec3,
    tol: f64,
    leg: u8,
    on_feature: impl Fn(&[soliddraft_kernel_api::FaceId]) -> bool,
) -> Option<(EdgeId, bool)> {
    let mut best: Option<((bool, f64, f64), EdgeId)> = None;
    for (id, curve, _) in index.edges_with_faces().filter(|(_, _, faces)| on_feature(faces)) {
        let samples = curve.sample(0.0);
        if !samples.iter().all(|q| (*q - p).dot(axis).abs() <= tol.max(1e-7)) {
            continue;
        }
        let Some(visible) = view.edge_visibility(id, leg) else { continue };
        let (mut lo, mut hi) =
            (Point2::new(f64::INFINITY, f64::INFINITY), Point2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for q in &samples {
            let s = view.xf.vector(view.xf.point_on_leg(leg, *q));
            lo = Point2::new(lo.u.min(s.u), lo.v.min(s.v));
            hi = Point2::new(hi.u.max(s.u), hi.v.max(s.v));
        }
        let extent = (hi.u - lo.u).hypot(hi.v - lo.v);
        if extent <= tol * view.xf.scale {
            continue;
        }
        let depth = view.xf.frame.depth(view.xf.point_on_leg(leg, curve.point_at(0.5)));
        let key = (visible, extent, depth);
        let better = match &best {
            None => true,
            Some((k, _)) if key.0 != k.0 => key.0,
            Some((k, _)) if (key.1 - k.1).abs() > tol => key.1 > k.1,
            Some((k, _)) => key.2 > k.2 + tol,
        };
        if better {
            best = Some((key, id));
        }
    }
    best.map(|(k, id)| (id, k.0))
}

/// An anchor at the model point `p`: a circle centre there when one is, otherwise an
/// end or point of an edge through it. Returns the edge, how it attaches and whether it
/// is visible.
fn point_anchor(index: &PartIndex, view: &ViewContext, p: Vec3, leg: u8, tol: f64) -> Option<(EdgeId, Attach, bool)> {
    let mut best: Option<((bool, u8, f64), EdgeId, Attach)> = None;
    let consider =
        |key: (bool, u8, f64), id: EdgeId, attach: Attach, best: &mut Option<((bool, u8, f64), EdgeId, Attach)>| {
            if best.as_ref().is_none_or(|(k, ..)| key > *k) {
                *best = Some((key, id, attach));
            }
        };
    for (id, curve) in index.edges() {
        let Some(visible) = view.edge_visibility(id, leg) else { continue };
        let attach = match curve {
            Curve3::Circle { center, .. } | Curve3::Arc { center, .. } => {
                if center.distance(p) <= tol.max(1e-7) {
                    Some((Attach::Centre, 2u8))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((attach, rank)) = attach {
            consider((visible, rank, 0.0), id, attach, &mut best);
            continue;
        }
        let t = if curve.start().distance(p) <= tol.max(1e-7) {
            Some(Attach::Start)
        } else if curve.end().distance(p) <= tol.max(1e-7) {
            Some(Attach::End)
        } else {
            None
        };
        if let Some(attach) = t {
            consider((visible, 1u8, 0.0), id, attach, &mut best);
            continue;
        }
        // A point partway along a straight or curved edge.
        if let Some(t) = crate::project::parameter_near(curve, p, None) {
            let near = curve.point_at(t).distance(p);
            if near <= tol.max(1e-7) {
                consider((visible, 0u8, -near), id, Attach::EdgeParameter { t }, &mut best);
            }
        }
    }
    best.map(|(_, id, attach)| {
        let visible = view.edge_visibility(id, leg).unwrap_or(false);
        (id, attach, visible)
    })
}

#[allow(clippy::too_many_arguments)]
fn plan_distance(
    index: &PartIndex,
    views: &[&ViewContext],
    axis: Vec3,
    from: Vec3,
    to: Vec3,
    sketch_normal: Option<Vec3>,
    force_points: bool,
    tol: f64,
) -> Result<Plan, String> {
    let axis = axis.normalized().ok_or("the direction is zero; set a nonzero direction")?;
    let mut best: Option<(i32, Plan)> = None;
    for (order, v) in views.iter().enumerate() {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            let frame = v.xf.in_leg(leg).frame;
            let f = &frame;
            if axis.dot(f.direction).abs() > 1e-6 {
                continue;
            }
            let orientation = if axis.dot(f.right).abs() > 1.0 - 1e-6 {
                LinearOrientation::Horizontal
            } else if axis.dot(f.up).abs() > 1.0 - 1e-6 {
                LinearOrientation::Vertical
            } else {
                LinearOrientation::Aligned
            };
            if orientation == LinearOrientation::Aligned {
                let span = to - from;
                let parallel = span.normalized().is_some_and(|u| u.cross(axis).length() <= 1e-4);
                if span.length() <= 1e-9 || !parallel {
                    continue;
                }
            }
            let point_only = force_points || orientation == LinearOrientation::Aligned;
            let edge_at = |p: Vec3| -> Option<(EdgeId, Attach, bool)> {
                let plane = if point_only {
                    None
                } else {
                    plane_edge(index, v, p, axis, tol, leg, |_| true).map(|(id, visible)| (id, Attach::Mid, visible))
                };
                match plane {
                    Some(plane) => Some(plane),
                    None => point_anchor(index, v, p, leg, tol),
                }
            };
            let (Some((a, aa, va)), Some((b, ab, vb))) = (edge_at(from), edge_at(to)) else {
                continue;
            };
            if a == b {
                continue;
            }
            let kind = DimensionKind::Linear { orientation };
            let across = match orientation {
                LinearOrientation::Horizontal => Point2::new(0.0, 1.0),
                LinearOrientation::Vertical => Point2::new(1.0, 0.0),
                LinearOrientation::Aligned => {
                    let d = Point2::new(axis.dot(f.right), axis.dot(f.up));
                    let len = d.u.hypot(d.v);
                    if len <= 1e-9 {
                        continue;
                    }
                    Point2::new(-d.v / len, d.u / len)
                }
            };
            let curve_of = |id: EdgeId| {
                let original = index.edge_curve(id).expect("indexed");
                v.xf.leg_turn(leg)
                    .map_or(std::borrow::Cow::Borrowed(original), |turn| std::borrow::Cow::Owned(turn.curve(original)))
            };
            let ca = curve_of(a);
            let cb = curve_of(b);
            let lean_of = |c: &Curve3| {
                let q = v.xf.point(model_centre(c));
                q.u * across.u + q.v * across.v
            };
            let mut side = if orientation == LinearOrientation::Aligned || lean_of(&ca) + lean_of(&cb) >= 0.0 {
                1.0
            } else {
                -1.0
            };
            let attach = |c: &Curve3, attach: Attach, side: f64| -> Attach {
                if attach != Attach::Mid {
                    return attach;
                }
                match c {
                    Curve3::Line { .. } => {
                        let (s, e) = (v.xf.point(c.start()), v.xf.point(c.end()));
                        let along = |q: Point2| (q.u * across.u + q.v * across.v) * side;
                        if along(e) > along(s) { Attach::End } else { Attach::Start }
                    }
                    _ => {
                        if side > 0.0 {
                            Attach::Max
                        } else {
                            Attach::Min
                        }
                    }
                }
            };
            let aa = attach(&ca, aa, side);
            let ab = attach(&cb, ab, side);
            let geo = [
                AnchorGeometry { curve: Some(&ca), point: Vec3::ZERO, attach: aa },
                AnchorGeometry { curve: Some(&cb), point: Vec3::ZERO, attach: ab },
            ];
            let Some(value) = measure(&kind, crate::annotation::DimType::Projected, &geo, &v.xf) else {
                continue;
            };
            let pa = v.xf.point(anchor_point(&geo[0], &v.xf, across));
            let pb = v.xf.point(anchor_point(&geo[1], &v.xf, across));
            if orientation == LinearOrientation::Aligned {
                side = if (pa.u * across.u + pa.v * across.v) + (pb.u * across.u + pb.v * across.v) >= 0.0 {
                    1.0
                } else {
                    -1.0
                };
            }
            let true_shape =
                sketch_normal.is_some_and(|n| n.normalized().is_some_and(|n| n.dot(f.direction).abs() > 1.0 - 1e-6));
            let score = 4 * i32::from(true_shape) + i32::from(va) + i32::from(vb);
            let plan = Plan {
                view: v.id,
                body: PlanBody::Dimension(kind),
                text: Dimension::VALUE_TEXT.to_owned(),
                anchors: vec![(a, leg, aa, pa), (b, leg, ab, pb)],
                value,
                precision: precision_for(value),
                chamfer_angle: None,
                side,
                span: value * v.xf.scale,
                centre: Point2::default(),
                across: if orientation == LinearOrientation::Aligned { Some(across) } else { None },
            };
            // Earlier views win ties: the base view comes first.
            let score = score * 100 - order as i32;
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, plan));
            }
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| {
        "no view shows it in true length; add a view square to the faces or points it measures".to_owned()
    })
}

fn model_centre(curve: &Curve3) -> Vec3 {
    match curve {
        Curve3::Arc { center, .. } | Curve3::Circle { center, .. } => *center,
        _ => curve.point_at(0.5),
    }
}

fn plan_arc_or_circle(
    index: &PartIndex,
    views: &[&ViewContext],
    center: Vec3,
    normal: Vec3,
    radius: f64,
    kind: DimensionKind,
    tol: f64,
) -> Result<Plan, String> {
    let n = normal.normalized().ok_or("the axis is zero; set a nonzero axis")?;
    let mut best: Option<((bool, i32, f64), Plan)> = None;
    for (order, v) in views.iter().enumerate() {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            if n.dot(v.xf.in_leg(leg).frame.direction).abs() < 1.0 - 1e-6 {
                continue;
            }
            for (id, curve) in index.edges() {
                let (c, cn, r) = match curve {
                    Curve3::Circle { center, normal, radius } | Curve3::Arc { center, normal, radius, .. } => {
                        (*center, *normal, *radius)
                    }
                    _ => continue,
                };
                let off_axis = (c - center) - n * (c - center).dot(n);
                if (r - radius).abs() > tol.max(1e-7)
                    || cn.cross(n).length() > 1e-6
                    || off_axis.length() > tol.max(1e-7)
                {
                    continue;
                }
                // Visible first, then the earlier view, then the circle nearest the eye.
                let Some(visible) = v.edge_visibility(id, leg) else { continue };
                let c = v.xf.point_on_leg(leg, c);
                if !v.xf.retains(c) {
                    continue;
                }
                let key = (visible, -(order as i32), v.xf.frame.depth(c));
                let better = match &best {
                    None => true,
                    Some((k, _)) if (k.0, k.1) != (key.0, key.1) => (key.0, key.1) > (k.0, k.1),
                    Some((k, _)) => key.2 > k.2 + tol,
                };
                if !better {
                    continue;
                }
                let at = v.xf.point(c);
                let value = if kind == DimensionKind::Diameter { 2.0 * r } else { r };
                let plan = Plan {
                    view: v.id,
                    body: PlanBody::Dimension(kind),
                    text: Dimension::VALUE_TEXT.to_owned(),
                    anchors: vec![(id, leg, Attach::Centre, at)],
                    value,
                    precision: precision_for(value),
                    chamfer_angle: None,
                    side: 1.0,
                    span: 0.0,
                    centre: at,
                    across: None,
                };
                best = Some((key, plan));
            }
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| {
        if kind == DimensionKind::Radius {
            "no view shows the round true shape; add a view looking along the rounded edge".to_owned()
        } else {
            "no view shows the circle face-on; add a view looking along it".to_owned()
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn plan_hole(
    index: &PartIndex,
    views: &[&ViewContext],
    center: Vec3,
    normal: Vec3,
    radius: f64,
    tol: f64,
    part: &Part,
    symbols: &crate::library::Symbols,
) -> Result<Plan, String> {
    let n = normal.normalized().ok_or("the hole has no axis; set its face")?;
    type RoundChoice = ((i32, bool, f64), ViewId, u8, EdgeId, Point2);
    let mut best: Option<RoundChoice> = None;
    for v in views.iter() {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            let frame_dir = v.xf.in_leg(leg).frame.direction;
            let align = (n.dot(frame_dir).abs() * 1e3).round() as i32;
            for (id, curve) in index.edges() {
                let (c, cn, r) = match curve {
                    Curve3::Circle { center, normal, radius } | Curve3::Arc { center, normal, radius, .. } => {
                        (*center, *normal, *radius)
                    }
                    _ => continue,
                };
                let off_axis = (c - center) - n * (c - center).dot(n);
                if (r - radius).abs() > tol.max(1e-7)
                    || cn.cross(n).length() > 1e-6
                    || off_axis.length() > tol.max(1e-7)
                {
                    continue;
                }
                let Some(visible) = v.edge_visibility(id, leg) else { continue };
                let c_leg = v.xf.point_on_leg(leg, c);
                if !v.xf.retains(c_leg) {
                    continue;
                }
                let at = v.xf.point(c_leg);
                let key = (align, visible, v.xf.frame.depth(c_leg));
                let better = match &best {
                    None => true,
                    Some((k, ..)) if (k.0, k.1) != (key.0, key.1) => (key.0, key.1) > (k.0, k.1),
                    Some((k, ..)) => key.2 > k.2 + tol,
                };
                if better && align > 0 {
                    best = Some((key, v.id, leg, id, at));
                }
            }
        }
    }
    let (_, view, leg, edge, at) =
        best.ok_or("no view shows the hole; add a view looking at the face it is drilled in")?;
    let v = views.iter().find(|v| v.id == view).expect("chosen view");
    let mut entity = index.edge_ref(edge).ok_or("the hole's circle has no name in the part")?;
    entity.section_leg = leg;
    let model_radius = radius;
    let circle = crate::project::CircleInfo {
        entity,
        centre: at,
        radius: model_radius * v.xf.in_leg(leg).scale,
        model_centre: center,
        model_radius,
    };
    let text = part
        .namer
        .and_then(|namer| namer.hole_callout(&circle, &v.projected, symbols))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}{}",
                symbols.diameter,
                format_value(round_value(2.0 * model_radius), precision_for(2.0 * model_radius))
            )
        });
    Ok(Plan {
        view,
        body: PlanBody::HoleCallout,
        text,
        anchors: vec![(edge, leg, Attach::Centre, at)],
        value: 0.0,
        precision: 0,
        chamfer_angle: None,
        side: 1.0,
        span: 0.0,
        centre: at,
        across: None,
    })
}

fn line_edge(index: &PartIndex, p: Vec3, q: Vec3, tol: f64) -> Option<EdgeId> {
    let close = |a: Vec3, b: Vec3| a.distance(b) <= tol.max(1e-7);
    index
        .edges()
        .filter_map(|(id, curve)| match curve {
            Curve3::Line { a, b } => ((close(*a, p) && close(*b, q)) || (close(*a, q) && close(*b, p))).then_some(id),
            _ => None,
        })
        .next()
}

#[allow(clippy::too_many_arguments)]
fn plan_chamfer(
    index: &PartIndex,
    views: &[&ViewContext],
    a: Vec3,
    b: Vec3,
    c: Vec3,
    d: Vec3,
    tol: f64,
) -> Result<Plan, String> {
    let (Some(bevel), Some(side)) = (line_edge(index, a, b, tol), line_edge(index, c, d, tol)) else {
        return Err("no view shows both edges of the chamfer true length; add a view square to them".to_owned());
    };
    let mut best: Option<((bool, i32), Plan)> = None;
    for (order, v) in views.iter().enumerate() {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            let frame = v.xf.in_leg(leg).frame;
            let dir_ok = (b - a).dot(frame.direction).abs() <= tol.max(1e-7)
                && (d - c).dot(frame.direction).abs() <= tol.max(1e-7);
            if !dir_ok {
                continue;
            }
            let curves = |id: EdgeId| {
                let original = index.edge_curve(id).expect("indexed");
                v.xf.leg_turn(leg)
                    .map_or(std::borrow::Cow::Borrowed(original), |turn| std::borrow::Cow::Owned(turn.curve(original)))
            };
            let (cb, cs) = (curves(bevel), curves(side));
            let anchors_of = |curve: &Curve3| match curve {
                Curve3::Line { .. } => {
                    let (s, e) = (curve.start(), curve.end());
                    let (ps, pe) = (v.xf.point(s), v.xf.point(e));
                    Some([(Attach::Start, ps), (Attach::End, pe)])
                }
                _ => None,
            };
            let (Some([(ba, bp), (bb, be)]), Some([(sa, sp), (sb, se)])) = (anchors_of(&cb), anchors_of(&cs)) else {
                continue;
            };
            let geo = [
                AnchorGeometry { curve: Some(&cb), point: Vec3::ZERO, attach: ba },
                AnchorGeometry { curve: Some(&cb), point: Vec3::ZERO, attach: bb },
                AnchorGeometry { curve: Some(&cs), point: Vec3::ZERO, attach: sa },
                AnchorGeometry { curve: Some(&cs), point: Vec3::ZERO, attach: sb },
            ];
            let Some((size, angle)) = crate::measure::chamfer(&geo, &v.xf) else { continue };
            if !size.is_finite() || size <= tol {
                continue;
            }
            let visible =
                v.edge_visibility(bevel, leg).unwrap_or(false) && v.edge_visibility(side, leg).unwrap_or(false);
            let key = (visible, -(order as i32));
            if best.as_ref().is_some_and(|(k, _)| key <= *k) {
                continue;
            }
            let plan = Plan {
                view: v.id,
                body: PlanBody::Dimension(DimensionKind::Chamfer),
                text: Dimension::VALUE_TEXT.to_owned(),
                anchors: vec![(bevel, leg, ba, bp), (bevel, leg, bb, be), (side, leg, sa, sp), (side, leg, sb, se)],
                value: size,
                precision: precision_for(size),
                chamfer_angle: Some(angle),
                side: 1.0,
                span: 0.0,
                centre: Point2::default(),
                across: None,
            };
            best = Some((key, plan));
        }
    }
    best.map(|(_, p)| p)
        .ok_or_else(|| "no view shows both edges of the chamfer true length; add a view square to them".to_owned())
}

#[allow(clippy::too_many_arguments)]
fn plan_round_pattern(
    index: &PartIndex,
    views: &[&ViewContext],
    center: Vec3,
    normal: Vec3,
    seed: Vec3,
    count: u32,
    angle: f64,
    d: &ModelDimension,
    symbols: &crate::library::Symbols,
    tol: f64,
) -> Result<Plan, String> {
    let n = normal.normalized().ok_or("the pattern has no axis; set its axis")?;
    let mut best: Option<(i32, Plan)> = None;
    for (order, v) in views.iter().enumerate() {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            let frame_dir = v.xf.in_leg(leg).frame.direction;
            let align = (n.dot(frame_dir).abs() * 1e3).round() as i32;
            let Some((edge, attach, cached)) = anchor_near_point(index, v, seed, leg, tol) else { continue };
            let key = align * 100 - order as i32;
            if best.as_ref().is_none_or(|(k, _)| key > *k) {
                let text = note_text(&ModelMeasure::RoundPattern { center, normal: n, seed, count, angle }, symbols)
                    .ok_or("the round pattern cannot be written")?;
                let plan = Plan {
                    view: v.id,
                    body: PlanBody::Note {
                        source: PmiSource::ModelItem { feature: d.feature.clone(), name: d.name.clone() },
                    },
                    text,
                    anchors: vec![(edge, leg, attach, cached)],
                    value: 0.0,
                    precision: 0,
                    chamfer_angle: None,
                    side: 1.0,
                    span: 0.0,
                    centre: cached,
                    across: None,
                };
                best = Some((key, plan));
            }
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| "no view shows the pattern; add a view looking along its axis".to_owned())
}

fn anchor_near_point(
    index: &PartIndex,
    v: &ViewContext,
    at: Vec3,
    leg: u8,
    tol: f64,
) -> Option<(EdgeId, Attach, Point2)> {
    // Prefer a circle centre at the point, then a vertex or edge through it, then the
    // nearest edge in the view.
    if let Some((id, attach, _)) = point_anchor(index, v, at, leg, tol) {
        let curve = index.edge_curve(id)?;
        let turned =
            v.xf.leg_turn(leg).map_or(std::borrow::Cow::Borrowed(curve), |t| std::borrow::Cow::Owned(t.curve(curve)));
        let geo = AnchorGeometry { curve: Some(&turned), point: Vec3::ZERO, attach };
        let p = v.xf.point(v.xf.point_on_leg(leg, anchor_point(&geo, &v.xf, Point2::default())));
        return Some((id, attach, p));
    }
    let anchor = crate::annotate::view_anchor_near(index, v, at)?;
    let crate::Resolution::Found(crate::Entity::Edge(id)) = index.resolve(&anchor.entity) else { return None };
    Some((id, anchor.attach, anchor.cached))
}

fn plan_angle(
    index: &PartIndex,
    views: &[&ViewContext],
    at: Vec3,
    value: f64,
    d: &ModelDimension,
    symbols: &crate::library::Symbols,
    tol: f64,
) -> Result<Plan, String> {
    let text = note_text(&ModelMeasure::Angle { at, value }, symbols).ok_or("the angle cannot be written")?;
    for v in views {
        for leg in 0..=u8::from(v.xf.has_aligned_legs()) {
            if let Some((edge, attach, cached)) = anchor_near_point(index, v, at, leg, tol) {
                return Ok(Plan {
                    view: v.id,
                    body: PlanBody::Note {
                        source: PmiSource::ModelItem { feature: d.feature.clone(), name: d.name.clone() },
                    },
                    text,
                    anchors: vec![(edge, leg, attach, cached)],
                    value: 0.0,
                    precision: 0,
                    chamfer_angle: None,
                    side: 1.0,
                    span: 0.0,
                    centre: cached,
                    across: None,
                });
            }
        }
    }
    Err("no view shows where the angle is measured; add a view of that face".to_owned())
}

fn text_width(text: &str, height: f64) -> f64 {
    text.lines().map(|l| crate::display::text_width(l, height)).fold(0.0, f64::max)
}

fn display_text_of(p: &Plan) -> String {
    let formatted = format_value(round_value(p.value), p.precision);
    let mut text = if p.text.contains(Dimension::VALUE_TEXT) {
        p.text.replace(Dimension::VALUE_TEXT, &formatted)
    } else {
        p.text.clone()
    };
    if let Some(angle) = p.chamfer_angle {
        text = format!("{text} × {}{}", format_value(round_value(angle), precision_for(angle)), "°");
    }
    text
}

#[derive(Clone, Copy, Debug)]
struct Box2 {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Box2 {
    fn from_center(c: Point2, w: f64, h: f64) -> Self {
        Box2 { x0: c.u - w / 2.0, y0: c.v - h / 2.0, x1: c.u + w / 2.0, y1: c.v + h / 2.0 }
    }
    fn overlaps(&self, o: &Box2) -> bool {
        self.x0 < o.x1 && self.x1 > o.x0 && self.y0 < o.y1 && self.y1 > o.y0
    }
    fn shifted(self, p: Point2) -> Self {
        Box2 { x0: self.x0 + p.u, y0: self.y0 + p.v, x1: self.x1 + p.u, y1: self.y1 + p.v }
    }
}

/// Whether a straight segment crosses or touches a box (Liang-Barsky, boundaries included).
fn segment_hits_box(a: Point2, b: Point2, bx: &Box2) -> bool {
    let (dx, dy) = (b.u - a.u, b.v - a.v);
    let mut t0 = 0.0;
    let mut t1 = 1.0;
    for (p, q) in [(-dx, a.u - bx.x0), (dx, bx.x1 - a.u), (-dy, a.v - bx.y0), (dy, bx.y1 - a.v)] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return false;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    t0 <= t1
}

/// Whether a text box keeps the normal gap clear of every outline/text box and every
/// dimension or leader line.
fn clear_at(b: &Box2, occupied: &[Box2], segments: &[(Point2, Point2)], gap: f64) -> bool {
    let padded = Box2 { x0: b.x0 - gap, y0: b.y0 - gap, x1: b.x1 + gap, y1: b.y1 + gap };
    !occupied.iter().any(|o| o.overlaps(&padded)) && !segments.iter().any(|(a, c)| segment_hits_box(*a, *c, &padded))
}

/// The dimension line, its extension lines and any outside arrow tails of a placed linear
/// dimension, in sheet coordinates.
#[allow(clippy::too_many_arguments)]
fn add_linear_lines(
    out: &mut Vec<(Point2, Point2)>,
    a: Point2,
    b: Point2,
    place: Point2,
    orientation: LinearOrientation,
    style: &StyleFile,
    pos: Point2,
) {
    let sheet = |x: f64, y: f64| Point2::new(x + pos.u, y + pos.v);
    let (du, dv, nu, nv, t) = match orientation {
        LinearOrientation::Horizontal => (1.0, 0.0, 0.0, 1.0, place.v - a.v),
        LinearOrientation::Vertical => (0.0, 1.0, -1.0, 0.0, -(place.u - a.u)),
        LinearOrientation::Aligned => {
            let (dx, dy) = (b.u - a.u, b.v - a.v);
            let len = dx.hypot(dy).max(1e-9);
            let (dux, duy) = (dx / len, dy / len);
            let (nux, nuy) = (-duy, dux);
            let t = (place.u - a.u) * nux + (place.v - a.v) * nuy;
            (dux, duy, nux, nuy, t)
        }
    };
    let (lu, lv) = (a.u + nu * t, a.v + nv * t);
    let s2 = (b.u - a.u) * du + (b.v - a.v) * dv;
    let (sa, sb) = if s2 >= 0.0 { (0.0, s2) } else { (s2, 0.0) };
    let ea = (lu + du * sa, lv + dv * sa);
    let eb = (lu + du * sb, lv + dv * sb);
    out.push((sheet(ea.0, ea.1), sheet(eb.0, eb.1)));
    for q in [a, b] {
        let off = (q.u - a.u) * nu + (q.v - a.v) * nv;
        let diff = t - off;
        let sgn = if diff >= 0.0 { 1.0 } else { -1.0 };
        if diff.abs() > style.lines.extension_gap {
            let st = (q.u + nu * style.lines.extension_gap * sgn, q.v + nv * style.lines.extension_gap * sgn);
            let en = (
                q.u + nu * (diff + style.lines.extension_overshoot * sgn),
                q.v + nv * (diff + style.lines.extension_overshoot * sgn),
            );
            out.push((sheet(st.0, st.1), sheet(en.0, en.1)));
        }
    }
    let arrow = style.arrows.length;
    if sb - sa < arrow * style.lines.inside_min {
        out.push((sheet(ea.0 - du * 2.0 * arrow, ea.1 - dv * 2.0 * arrow), sheet(ea.0, ea.1)));
        out.push((sheet(eb.0, eb.1), sheet(eb.0 + du * 2.0 * arrow, eb.1 + dv * 2.0 * arrow)));
    }
}

/// Places the planned annotations: linear dimensions stacked outside their view, shorter
/// spans nearer the outline, at the style's own offset and spacing, and callouts and
/// leaders outside the view where their text crosses neither another text nor an outline.
fn place(drawing: &mut Drawing, sheet: usize, index: &PartIndex, plans: Vec<Plan>, style: &StyleFile) {
    let th = style.text.height;
    let gap = style.text.gap;
    let shoulder = style.lines.leader_shoulder;

    // Every view outline on the sheet, in sheet coordinates, as something text must
    // stay clear of.
    let mut occupied: Vec<Box2> = Vec::new();
    let mut segments: Vec<(Point2, Point2)> = Vec::new();
    if let Some(sh) = drawing.sheets.get(sheet) {
        for v in &sh.views {
            let [x0, y0, x1, y1] = v.geometry.bbox;
            occupied.push(Box2 {
                x0: x0 + v.position.u,
                y0: y0 + v.position.v,
                x1: x1 + v.position.u,
                y1: y1 + v.position.v,
            });
        }
    }
    let frame = drawing.sheets.get(sheet).map(|sh| {
        let [l, b, r, t] = crate::library::template(sh.template.as_str()).frame();
        Box2 { x0: l + 1.0, y0: b + 1.0, x1: r - 1.0, y1: t - 1.0 }
    });
    let inside = |b: &Box2| frame.as_ref().is_none_or(|f| b.x0 >= f.x0 && b.x1 <= f.x1 && b.y0 >= f.y0 && b.y1 <= f.y1);
    let view_pos =
        |view: ViewId| drawing.sheets.get(sheet).and_then(|s| s.view(view)).map_or(Point2::default(), |v| v.position);
    let view_bbox = |drawing: &Drawing, view: ViewId| drawing.view(view).map(|v| v.geometry.bbox);

    let mut placement: Vec<Point2> = vec![Point2::default(); plans.len()];

    // 1. Linear dimensions, by view, orientation and side.
    let mut stacks: BTreeMap<(ViewId, u8, i8, i16), Vec<usize>> = BTreeMap::new();
    for (i, p) in plans.iter().enumerate() {
        if let PlanBody::Dimension(DimensionKind::Linear { orientation }) = p.body {
            let o = match orientation {
                LinearOrientation::Horizontal => 0,
                LinearOrientation::Vertical => 1,
                LinearOrientation::Aligned => 2,
            };
            let dir = p.across.map_or(0, |a| (a.u * 100.0).round() as i16);
            stacks.entry((p.view, o, p.side as i8, dir)).or_default().push(i);
        }
    }
    let pos_of = |view: ViewId| view_pos(view);
    for ((view, o, side, _dir), mut members) in stacks {
        let Some(bbox) = view_bbox(drawing, view) else { continue };
        members.sort_by(|a, b| plans[*a].span.total_cmp(&plans[*b].span));
        let vpos = pos_of(view);
        for (k, i) in members.into_iter().enumerate() {
            let p = &plans[i];
            let (a, b) = (p.anchors[0].3, p.anchors[1].3);
            let sd = f64::from(side);
            let text = display_text_of(p);
            let tw = text_width(&text, th) + 2.0;
            let mut offset = style.lines.offset + style.lines.spacing * k as f64;
            let mut at;
            let mut box2;
            if let Some(across) = p.across {
                let mid = Point2::new((a.u + b.u) / 2.0, (a.v + b.v) / 2.0);
                let proj = |q: Point2| q.u * across.u + q.v * across.v;
                let centre_proj = proj(mid);
                let corners = [
                    Point2::new(bbox[0], bbox[1]),
                    Point2::new(bbox[2], bbox[1]),
                    Point2::new(bbox[0], bbox[3]),
                    Point2::new(bbox[2], bbox[3]),
                ];
                let (mut min_p, mut max_p) = (f64::INFINITY, f64::NEG_INFINITY);
                for q in corners {
                    let v = proj(q);
                    min_p = min_p.min(v);
                    max_p = max_p.max(v);
                }
                let (du, dv) = (b.u - a.u, b.v - a.v);
                let len = du.hypot(dv).max(1e-9);
                let (cu, cv) = (du.abs() / len, dv.abs() / len);
                let w = cu * tw + cv * (th + 2.0) + 2.0 * gap;
                let h = cv * tw + cu * (th + 2.0) + 2.0 * gap;
                loop {
                    let t = if sd > 0.0 { max_p - centre_proj + offset } else { min_p - centre_proj - offset };
                    at =
                        Point2::new(crate::part::round(mid.u + across.u * t), crate::part::round(mid.v + across.v * t));
                    let centre = Point2::new(at.u + vpos.u, at.v + vpos.v);
                    box2 = Box2::from_center(centre, w, h);
                    if inside(&box2) && !occupied.iter().any(|o| o.overlaps(&box2)) {
                        break;
                    }
                    if offset > style.lines.offset + style.lines.spacing * 80.0 {
                        break;
                    }
                    offset += style.lines.spacing;
                }
                placement[i] = at;
                occupied.push(box2);
                continue;
            }
            loop {
                at = if o == 1 {
                    let edge = if sd > 0.0 { bbox[2] } else { bbox[0] };
                    Point2::new(crate::part::round(edge + sd * offset), crate::part::round((a.v + b.v) / 2.0))
                } else {
                    let edge = if sd > 0.0 { bbox[3] } else { bbox[1] };
                    Point2::new(crate::part::round((a.u + b.u) / 2.0), crate::part::round(edge + sd * offset))
                };
                let (center, w, h) = if o == 1 {
                    let u = at.u - gap - th / 2.0;
                    (Point2::new(u, at.v), th + 2.0, tw)
                } else if style.text.position == "inline" {
                    (at, tw, th + 2.0)
                } else {
                    (Point2::new(at.u, at.v + gap + th / 2.0), tw, th + 2.0)
                };
                box2 = Box2::from_center(Point2::new(center.u + vpos.u, center.v + vpos.v), w, h);
                if inside(&box2) && !occupied.iter().any(|o| o.overlaps(&box2)) {
                    break;
                }
                if offset > style.lines.offset + style.lines.spacing * 80.0 {
                    break;
                }
                offset += style.lines.spacing;
            }
            placement[i] = at;
            occupied.push(box2);
        }
    }
    for (i, p) in plans.iter().enumerate() {
        if let PlanBody::Dimension(DimensionKind::Linear { orientation }) = p.body
            && p.anchors.len() >= 2
        {
            let (a, b) = (p.anchors[0].3, p.anchors[1].3);
            add_linear_lines(&mut segments, a, b, placement[i], orientation, style, view_pos(p.view));
        }
    }

    // 2. Diameters, radii, hole callouts, chamfer dimensions and leader notes.
    let mut free: Vec<usize> = plans
        .iter()
        .enumerate()
        .filter(|(_, p)| !matches!(&p.body, PlanBody::Dimension(DimensionKind::Linear { .. })))
        .map(|(i, _)| i)
        .collect();
    // Keep hole callouts and leaders together by their annotation's preferred side.
    for i in free.drain(..) {
        let p = &plans[i];
        let Some(bbox) = view_bbox(drawing, p.view) else {
            placement[i] = p.centre;
            continue;
        };
        let pos = view_pos(p.view);
        let anchor = match &p.body {
            PlanBody::Dimension(DimensionKind::Chamfer) if p.anchors.len() >= 2 => {
                let (a, b) = (p.anchors[0].3, p.anchors[1].3);
                Point2::new((a.u + b.u) / 2.0, (a.v + b.v) / 2.0)
            }
            _ => p.anchors.first().map_or(p.centre, |a| a.3),
        };
        let note = matches!(&p.body, PlanBody::Note { .. });
        let th = if note { style.text.note_height } else { th };
        let text = display_text_of(p);
        let lines = text.lines().count().max(1) as f64;
        let tw = text_width(&text, th) + 2.0;
        let h = th + (lines - 1.0) * 1.7 * th + 2.0;
        let mid_u = (bbox[0] + bbox[2]) / 2.0;
        let preferred: f64 = if note || anchor.u >= mid_u { 1.0 } else { -1.0 };
        let sides = [preferred, -preferred];
        let step = h + 2.0 * th + 2.0;
        let candidate = |pt: Point2| -> (Box2, Vec<(Point2, Point2)>) {
            let right = pt.u >= anchor.u;
            let sx = if right { 1.0 } else { -1.0 };
            let local = if note {
                Box2 { x0: pt.u, y0: pt.v - h, x1: pt.u + tw, y1: pt.v + 2.0 }
            } else {
                let text_u = pt.u + sx * (shoulder + 1.0);
                let (y0, y1) = (pt.v - h / 2.0, pt.v + h / 2.0);
                if right {
                    Box2 { x0: text_u, y0, x1: text_u + tw, y1 }
                } else {
                    Box2 { x0: text_u - tw, y0, x1: text_u, y1 }
                }
            };
            let shift = |q: Point2| Point2::new(q.u + pos.u, q.v + pos.v);
            let mut leaders = Vec::new();
            match &p.body {
                PlanBody::Note { .. } => {
                    if let Some(a) = p.anchors.first() {
                        let attach =
                            Point2::new(pt.u - if right { 1.0 } else { -1.0 }, pt.v - style.text.note_height / 2.0);
                        leaders.push((shift(a.3), shift(attach)));
                    }
                }
                PlanBody::Dimension(DimensionKind::Chamfer) if p.anchors.len() >= 2 => {
                    let end = Point2::new(pt.u + sx * shoulder, pt.v);
                    leaders.push((shift(anchor), shift(pt)));
                    leaders.push((shift(pt), shift(end)));
                }
                PlanBody::Dimension(DimensionKind::Angular) => {
                    if let Some(a) = p.anchors.first() {
                        leaders.push((shift(a.3), shift(pt)));
                    }
                }
                PlanBody::Dimension(DimensionKind::Diameter | DimensionKind::Radius) | PlanBody::HoleCallout => {
                    if let Some(a) = p.anchors.first() {
                        let end = Point2::new(pt.u + sx * shoulder, pt.v);
                        leaders.push((shift(a.3), shift(pt)));
                        leaders.push((shift(pt), shift(end)));
                    }
                }
                _ => {}
            }
            (local.shifted(pos), leaders)
        };
        type Chosen = (Point2, Box2, Vec<(Point2, Point2)>);
        let mut chosen: Option<Chosen> = None;
        'outer: for extra in 0..12 {
            let outset = LEADER_OUTSET + f64::from(extra) * 6.0;
            for side in sides {
                let edge = if side > 0.0 { bbox[2] } else { bbox[0] };
                let x = edge + side * outset;
                for k in 0..24i32 {
                    let dy = if k == 0 {
                        0.0
                    } else if k % 2 == 1 {
                        step * f64::from((k + 1) / 2)
                    } else {
                        -step * f64::from(k / 2)
                    };
                    let y = anchor.v + dy;
                    let pt = Point2::new(crate::part::round(x), crate::part::round(y));
                    let (box2, leaders) = candidate(pt);
                    if inside(&box2) && clear_at(&box2, &occupied, &segments, gap) {
                        chosen = Some((pt, box2, leaders));
                        break 'outer;
                    }
                }
            }
        }
        if chosen.is_none() {
            let vmid = (bbox[1] + bbox[3]) / 2.0;
            let vpreferred = if anchor.v >= vmid { 1.0 } else { -1.0 };
            let step_x = tw * 0.5 + gap;
            'vertical: for extra in 0..12 {
                let outset = LEADER_OUTSET + f64::from(extra) * 6.0;
                for side in [vpreferred, -vpreferred] {
                    let edge = if side > 0.0 { bbox[3] } else { bbox[1] };
                    let y = edge + side * outset;
                    for k in 0..24i32 {
                        let dx = if k == 0 {
                            0.0
                        } else if k % 2 == 1 {
                            step_x * f64::from((k + 1) / 2)
                        } else {
                            -step_x * f64::from(k / 2)
                        };
                        let x = anchor.u + dx;
                        let pt = Point2::new(crate::part::round(x), crate::part::round(y));
                        let (box2, leaders) = candidate(pt);
                        if inside(&box2) && clear_at(&box2, &occupied, &segments, gap) {
                            chosen = Some((pt, box2, leaders));
                            break 'vertical;
                        }
                    }
                }
            }
        }
        let (pt, box2, leaders) = chosen.unwrap_or_else(|| {
            let side = preferred;
            let edge = if side > 0.0 { bbox[2] } else { bbox[0] };
            let pt = Point2::new(edge + side * LEADER_OUTSET, anchor.v);
            let (box2, leaders) = candidate(pt);
            (pt, box2, leaders)
        });
        placement[i] = pt;
        occupied.push(box2);
        segments.extend(leaders);
    }

    let mut next = drawing.next_annotation_id();
    for (p, at) in plans.into_iter().zip(placement) {
        let anchors: Vec<Anchor> = p
            .anchors
            .iter()
            .filter_map(|(id, leg, attach, cached)| {
                let mut entity = index.edge_ref(*id)?;
                entity.section_leg = *leg;
                Some(Anchor { entity, attach: *attach, cached: *cached })
            })
            .collect();
        let (body, source) = match p.body {
            PlanBody::Dimension(kind) => {
                let mut dimension = Dimension::measured(kind, round_value(p.value), p.precision);
                dimension.text = p.text;
                dimension.chamfer_angle = p.chamfer_angle;
                (AnnotationKind::Dimension(dimension), None)
            }
            PlanBody::HoleCallout => (AnnotationKind::HoleCallout { text: p.text }, None),
            PlanBody::Note { source } => (AnnotationKind::Note { text: p.text, leader: Vec::new() }, Some(source)),
        };
        drawing.sheets[sheet].annotations.push(Annotation {
            id: next,
            view: p.view,
            body,
            anchors,
            placement: at,
            style: StyleOverrides::default(),
            state: AnnotationState::Ok,
            source,
        });
        next = crate::ids::AnnotationId(next.0 + 1);
    }
}

/// Measured values to a nanometre, so files do not carry round-off.
pub(crate) fn round_value(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}
