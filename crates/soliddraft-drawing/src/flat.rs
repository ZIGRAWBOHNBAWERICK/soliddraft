//! A view of a sheet metal part's flat pattern.
//!
//! The pattern is the model's own, the one its DXF is written from, laid in the plane
//! and seen from above. Every line of it carries the body edge it was unrolled from and
//! every bend line the faces of its bend, so what a drawing puts on a flat view is on
//! named entities, as on any other view. [`Unfolded`] is those entities in the plane;
//! [`PartIndex::in_view`] is the index a flat view's annotations are resolved and
//! measured with. The view writes its own bend notes, so they follow the part.

use std::collections::HashMap;
use std::sync::Arc;

use soliddraft_kernel_api::drawing::{Curve3, CurveSource, StandardView, ViewCurve, ViewCurves, ViewSpec};
use soliddraft_kernel_api::{EdgeId, FaceId, Point2, Vec3};
use soliddraft_model::sheet_metal::{FlatCurve, FlatNames, FlatPattern};
use soliddraft_model::sketch::P2;

use crate::annotation::{
    Anchor, Annotation, AnnotationKind, AnnotationState, Attach, DimValue, Dimension, DimensionKind, LinearOrientation,
    StyleOverrides,
};
use crate::display::text_width;
use crate::entity::EntityRef;
use crate::ids::AnnotationId;
use crate::part::{Part, PartIndex, round};
use crate::project::{self, Projected, ViewContext, ViewTransform};
use crate::sheet::BendTableRow;
use crate::view::{CurveKind, View, ViewGeometry, ViewLabel};
use crate::{Drawing, DrawingError, library};

/// The part a flat view is made from has no flange.
pub(crate) const NO_PATTERN: &str = "This part has no base flange, so it has no flat pattern.";

/// Ids of lines that no body edge names: bend lines, above any a kernel gives.
const UNNAMED: u64 = 1 << 62;

/// How far above its bend line a bend note starts, in view millimetres.
const NOTE_GAP: f64 = 1.0;

/// The height the text of a flat view with no pattern is measured at.
const WHY_HEIGHT: f64 = 3.5;

/// One line a sheet is bent along.
#[derive(Clone, Debug)]
pub(crate) struct FlatBend {
    pub id: EdgeId,
    /// The faces of the bend, the upper side first.
    pub faces: Vec<FaceId>,
    pub line: Curve3,
    pub up: bool,
    pub angle_deg: f64,
    pub radius: f64,
    pub allowance: f64,
    /// The bend's own name, from its upper face.
    pub name: Option<EntityRef>,
}

/// A flat pattern's entities, in the plane.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unfolded {
    /// Why there is no pattern, for people.
    pub why: Option<String>,
    /// Every line of the outline and the holes, by the edge that names it.
    pub lines: Vec<(EdgeId, Curve3)>,
    /// Every body edge behind those lines, to the one that names its line.
    pub edges: HashMap<EdgeId, EdgeId>,
    pub bends: Vec<FlatBend>,
}

fn point(p: P2) -> Vec3 {
    Vec3::new(p.u, p.v, 0.0)
}

/// A piece of the pattern as a model curve in the plane. A line runs from its left or
/// lower end, so which end is its start never depends on how the outline was walked.
fn curve(piece: &FlatCurve) -> Curve3 {
    match piece {
        FlatCurve::Line { from, to } => {
            let backwards = if (from.u - to.u).abs() > 1e-6 { from.u > to.u } else { from.v > to.v };
            let (a, b) = if backwards { (to, from) } else { (from, to) };
            Curve3::Line { a: point(*a), b: point(*b) }
        }
        FlatCurve::Arc { center, radius, from, to, clockwise } => {
            let (start, end) = if *clockwise { (to, from) } else { (from, to) };
            let angle = |p: &P2| (*p - *center).angle().to_degrees();
            let start_deg = angle(start);
            let turn = (angle(end) - start_deg).rem_euclid(360.0);
            Curve3::Arc {
                center: point(*center),
                normal: Vec3::Z,
                x_axis: Vec3::X,
                radius: *radius,
                start_deg,
                end_deg: start_deg + if turn > 0.0 { turn } else { 360.0 },
            }
        }
        FlatCurve::Circle { center, radius } => {
            Curve3::Circle { center: point(*center), normal: Vec3::Z, radius: *radius }
        }
        FlatCurve::Spline { degree, knots, points, weights } => Curve3::Nurbs {
            degree: *degree,
            knots: knots.clone(),
            points: points.iter().map(|p| point(*p)).collect(),
            weights: weights.clone(),
        },
    }
}

/// The flat pattern of the part `component` names, in the plane, with its names.
pub(crate) fn unfold(part: &Part, index: &PartIndex, component: &str) -> Unfolded {
    match part.namer.and_then(|namer| namer.flat_pattern(component)) {
        Some(Ok((pattern, names))) => Unfolded::new(index, &pattern, &names),
        Some(Err(why)) => Unfolded { why: Some(why), ..Default::default() },
        None => Unfolded { why: Some(NO_PATTERN.to_owned()), ..Default::default() },
    }
}

impl Unfolded {
    fn new(index: &PartIndex, pattern: &FlatPattern, names: &FlatNames) -> Unfolded {
        let mut out = Unfolded::default();
        let mut unnamed = UNNAMED;
        let holes = pattern.holes.iter().flatten().zip(names.holes.iter().flatten());
        for (piece, edges) in pattern.outline.iter().zip(&names.outline).chain(holes) {
            // The first edge that does not already name another line.
            let id = edges.iter().copied().find(|edge| !out.edges.contains_key(edge)).unwrap_or_else(|| {
                unnamed += 1;
                EdgeId::from_raw(unnamed)
            });
            out.edges.insert(id, id);
            for edge in edges {
                out.edges.entry(*edge).or_insert(id);
            }
            out.lines.push((id, curve(piece)));
        }
        for (bend, faces) in pattern.bends.iter().zip(&names.bends) {
            unnamed += 1;
            let id = EdgeId::from_raw(unnamed);
            let name = faces.first().and_then(|face| index.face_ref(*face)).map(|mut name| {
                name.kernel_hint = Some(id.raw());
                name
            });
            out.bends.push(FlatBend {
                id,
                faces: faces.clone(),
                line: curve(&FlatCurve::Line { from: bend.from, to: bend.to }),
                up: bend.up,
                angle_deg: bend.angle_deg,
                radius: bend.radius,
                allowance: bend.allowance,
                name,
            });
        }
        out
    }

    pub(crate) fn bend(&self, id: EdgeId) -> Option<&FlatBend> {
        self.bends.iter().find(|bend| bend.id == id)
    }

    /// The bend a face of the body belongs to.
    pub(crate) fn bend_of(&self, face: FaceId) -> Option<&FlatBend> {
        self.bends.iter().find(|bend| bend.faces.contains(&face))
    }

    fn view_curves(&self, spec: &ViewSpec) -> Result<ViewCurves, DrawingError> {
        let frame = spec.frame().ok_or(DrawingError::BadRequest("a flat view is seen from above".into()))?;
        let lines = self.lines.iter().map(|(id, line)| (*id, line));
        let bends = self.bends.iter().map(|bend| (bend.id, &bend.line));
        let curves =
            lines.chain(bends).map(|(id, curve)| ViewCurve::new(curve.clone(), CurveSource::Edge(id), true)).collect();
        let mut curves = ViewCurves::new(curves, &frame);
        // Unrolled from the body's exact edges.
        curves.catallax = true;
        Ok(curves)
    }

    /// The bend notes, along their lines and reading from the bottom or the right.
    fn notes(&self, xf: &ViewTransform) -> Vec<ViewLabel> {
        self.bends
            .iter()
            .map(|bend| {
                let (a, b) = (bend.line.start(), bend.line.end());
                let along = xf.vector(b - a);
                let mut angle = along.v.atan2(along.u).to_degrees();
                if angle > 90.0 + 1e-6 || angle <= -90.0 + 1e-6 {
                    angle += if angle > 0.0 { -180.0 } else { 180.0 };
                }
                let (sin, cos) = angle.to_radians().sin_cos();
                let middle = xf.point((a + b) * 0.5);
                let at = Point2::new(round(middle.u - sin * NOTE_GAP), round(middle.v + cos * NOTE_GAP));
                let direction = if bend.up { "UP" } else { "DOWN" };
                let text = format!("{direction} {}° R{}", number(bend.angle_deg), number(bend.radius));
                ViewLabel { at, angle: round(angle), text }
            })
            .collect()
    }
}

/// A bend's angle or radius: at most two decimals, no trailing zeros.
pub(crate) fn number(value: f64) -> String {
    let text = crate::measure::format_value(value, 2);
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

/// The line work of a flat view of `component`, and its entities.
pub(crate) fn compute(
    part: &Part,
    index: &PartIndex,
    view: &View,
    component: &str,
    scale: f64,
    projection: Option<ViewTransform>,
) -> Result<ViewContext, DrawingError> {
    let unfolded = Arc::new(unfold(part, index, component));
    let spec = ViewSpec::standard(StandardView::Top);
    let curves = unfolded.view_curves(&spec)?;
    let xf = match projection {
        Some(xf) => xf,
        None => project::view_transform(&curves, &spec, scale, view)?,
    };
    let flat = index.unfolded(unfolded.clone());
    let mut projected = project::project(&flat, &curves, &xf, part.digest.as_str(), false);
    for curve in &mut projected.geometry.curves {
        let bend = curve.source.kernel_hint.and_then(|id| unfolded.bend(EdgeId::from_raw(id)));
        if let Some(bend) = bend {
            curve.kind = if bend.up { CurveKind::BendUp } else { CurveKind::BendDown };
        }
    }
    projected.geometry.labels = unfolded.notes(&xf);
    if let Some(why) = &unfolded.why {
        say(&mut projected, why);
    }
    Ok(ViewContext { id: view.id, curves, xf, pictorial: false, projected, unfolded: Some(unfolded) })
}

impl ViewContext {
    /// The rows of a bend table listing this view, or why it cannot have one.
    pub fn bend_rows(&self) -> Result<Vec<BendTableRow>, String> {
        let unfolded = self.unfolded.as_ref().ok_or("A bend table needs a flat pattern view")?;
        if let Some(why) = &unfolded.why {
            return Err(why.clone());
        }
        if unfolded.bends.is_empty() {
            return Err("The flat pattern has no bends, so there is nothing for a bend table to list".into());
        }
        let rows = unfolded.bends.iter();
        Ok(rows
            .map(|bend| {
                // Just inside the line's start, clear of the outline and of the note.
                let (a, b) = (bend.line.start(), bend.line.end());
                let at = self.xf.point(a + (b - a) * 0.12);
                BendTableRow {
                    tag_at: Point2::new(round(at.u / self.xf.scale), round(at.v / self.xf.scale)),
                    up: bend.up,
                    angle_deg: round(bend.angle_deg),
                    radius: round(bend.radius),
                    allowance: round(bend.allowance),
                }
            })
            .collect())
    }
}

/// How far a size dimension stands outside the pattern, in sheet millimetres.
const SIZE_OFFSET: f64 = 10.0;
/// The height of a dimension's value above its line, with the gap under it.
const SIZE_TEXT: f64 = 5.0;
/// The height the view's caption takes below it.
const CAPTION: f64 = 9.0;

/// What a flat pattern view takes on the sheet beyond its lines, in sheet millimetres,
/// left, below, right and above: its two size dimensions and its caption. Whatever
/// places the view looks for room for all of it.
pub(crate) const ROOM: [f64; 4] = [SIZE_OFFSET + SIZE_TEXT, CAPTION, 0.0, SIZE_OFFSET + SIZE_TEXT];

/// The pattern's size across and up as dimensions of the flat view `ctx`, each between
/// the straight edges that bound it, so they follow the part. A side bounded by a curve
/// alone gets none.
pub(crate) fn size_dimensions(drawing: &Drawing, part: &Part, index: &PartIndex, ctx: &ViewContext) -> Vec<Annotation> {
    let index = index.in_view(ctx);
    let symbols =
        drawing.sheet_of(ctx.id).map(|sheet| &library::template(sheet.template.as_str()).style_file().symbols);
    let Some(symbols) = symbols else { return Vec::new() };
    let [x0, y0, x1, y1] = ctx.projected.geometry.bbox;
    let mut made: Vec<Annotation> = Vec::new();
    for across in [true, false] {
        let orientation = if across { LinearOrientation::Horizontal } else { LinearOrientation::Vertical };
        let along = |p: Point2| if across { p.u } else { p.v };
        let low_high = if across { [x0, x1] } else { [y0, y1] };
        // The straight edge lying along each side, named by the longest there.
        let edge_at = |side: f64| {
            let ids = index.edges().filter_map(|(id, curve)| {
                let Curve3::Line { a, b } = curve else { return None };
                if ctx.unfolded.as_ref().is_some_and(|flat| flat.bend(id).is_some()) {
                    return None;
                }
                let on = |p: &Vec3| (along(ctx.xf.point(*p)) - side).abs() < 1e-3;
                (on(a) && on(b)).then(|| (id, curve.point_at(0.5), a.distance(*b)))
            });
            ids.max_by(|a, b| a.2.total_cmp(&b.2))
        };
        let (Some(low), Some(high)) = (edge_at(low_high[0]), edge_at(low_high[1])) else { continue };
        let anchor = |(id, at, _): (EdgeId, Vec3, f64)| {
            let entity = index.edge_ref(id)?;
            Some(Anchor { entity, attach: Attach::Mid, cached: ctx.xf.point(at) })
        };
        let (Some(a), Some(b)) = (anchor(low), anchor(high)) else { continue };
        // Above and to the left: the view's caption is below it.
        let placement = if across {
            Point2::new(round((x0 + x1) / 2.0), round(y1 + SIZE_OFFSET))
        } else {
            Point2::new(round(x0 - SIZE_OFFSET), round((y0 + y1) / 2.0))
        };
        let mut annotation = Annotation {
            id: AnnotationId(drawing.next_annotation_id().0 + made.len() as u32),
            view: ctx.id,
            body: AnnotationKind::Dimension(Dimension::measured(DimensionKind::Linear { orientation }, 0.0, 0)),
            anchors: vec![a, b],
            placement,
            style: StyleOverrides::default(),
            state: AnnotationState::Ok,
            source: None,
        };
        crate::update::re_resolve(&mut annotation, &index, ctx, symbols, part, None);
        if matches!(annotation.state, AnnotationState::Dangling { .. }) {
            continue;
        }
        if let AnnotationKind::Dimension(dimension) = &mut annotation.body
            && let DimValue::Measured { value } = dimension.value
        {
            dimension.precision = crate::measure::precision_for(value);
        }
        // The first value measured, not a change to accept.
        annotation.state = AnnotationState::Ok;
        made.push(annotation);
    }
    made
}

/// Writes `why` where the pattern would be.
fn say(projected: &mut Projected, why: &str) {
    let ViewGeometry { labels, bbox, .. } = &mut projected.geometry;
    let half = text_width(why, WHY_HEIGHT) / 2.0;
    labels.push(ViewLabel { at: Point2::new(0.0, 0.0), angle: 0.0, text: why.to_owned() });
    *bbox = [round(-half), 0.0, round(half), WHY_HEIGHT];
}
