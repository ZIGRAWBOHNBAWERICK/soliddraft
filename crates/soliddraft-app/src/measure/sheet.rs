//! Measuring on a drawing. A line of a view stands for an edge of the part, and the part is
//! what is measured: a view shows an edge only as long as it looks from there. Where the edge
//! cannot be read, because the part is not open, has moved on, or the line is no edge of it,
//! the view itself is measured and every number says so.

use super::answer::{Answer, Space};
use super::session::Pick;
use super::thing::{self, Thing};
use crate::document::Selection;
use crate::drawing::DrawingSession;
use crate::state::AppState;
use egui::{Pos2, Rect};
use soliddraft_document::DocKind;
use soliddraft_drawing::measure::{CurveShape, endpoint, shape_of_curve};
use soliddraft_drawing::project::{self, ViewTransform};
use soliddraft_drawing::{Accuracy, Attach, Drawing, View, ViewId, ViewKind, display};
use soliddraft_kernel_api::{
    EdgeId, EdgeInfo, Form, MeasuredEntity, MeasuredShape, Point2, Topology, Trust, Vec3, VertexId,
};
use std::sync::Arc;

/// How closely a curve of a view is followed, in model millimetres.
const FOLLOWED_MM: f64 = 1e-4;
/// How far a point of a view may be from where it belongs, in view millimetres: its
/// coordinates are kept to four places.
const PLACED_MM: f64 = 1e-4;
/// How far a line's end may be from the corner it stands for, in view millimetres.
const CORNER_MM: f64 = 1e-3;

/// What a number read off a view leaves out.
pub(super) const IN_VIEW: &str = "Read from this view: what runs towards you is left out";

/// Where a view draws a point of the model, in view millimetres.
fn drawn_at(s: &DrawingSession, view: ViewId, leg: u8, p: Vec3) -> Option<Point2> {
    let place = s.doc.transforms.get(&view).copied().or(s.doc.drawing.view(view)?.geometry.transform)?;
    Some(place.point(place.point_on_leg(leg, p)))
}

/// Whether a view, or one it is made from, has part of the model cut away.
fn is_cut(drawing: &Drawing, view: ViewId) -> bool {
    let up = |v: &&View| v.parent().and_then(|parent| drawing.view(parent));
    std::iter::successors(drawing.view(view), up)
        .take(17)
        .any(|v| matches!(v.kind, ViewKind::Section { .. }) || v.half.is_some() || !v.broken_out.is_empty())
}

/// Of the edges a view draws over one another where it draws `edge`, the one in front: a
/// block's upper rim hides its lower one from above, and it is the upper one that is seen.
fn in_front(topology: &Topology, edge: EdgeId, place: &ViewTransform) -> Option<EdgeId> {
    let near = |a: f64, b: f64| (a - b).abs() <= CORNER_MM;
    let at = |p: Vec3| place.point(p);
    // Where it is drawn: its ends, and the box around it as it looks from there.
    let drawn = |e: &EdgeInfo| {
        let ends: Vec<_> = e.vertices.iter().filter_map(|v| Some(at(topology.vertex(*v)?.position))).collect();
        let (low, high) = (e.bbox.min, e.bbox.max);
        let corners = (0..8).map(|i| {
            let pick = |bit: u8, a: f64, b: f64| if i & bit == 0 { a } else { b };
            at(Vec3::new(pick(1, low.x, high.x), pick(2, low.y, high.y), pick(4, low.z, high.z)))
        });
        let around = corners.fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, p| {
            [b[0].min(p.u), b[1].min(p.v), b[2].max(p.u), b[3].max(p.v)]
        });
        (ends, around)
    };
    let own = topology.edge(edge)?;
    let (ends, around) = drawn(own);
    let same = |e: &&EdgeInfo| {
        let (others, box_) = drawn(e);
        e.curve == own.curve
            && others.len() == ends.len()
            && around.iter().zip(box_).all(|(a, b)| near(*a, b))
            && ends.iter().all(|p| others.iter().any(|q| near(p.u, q.u) && near(p.v, q.v)))
    };
    let depth = |e: &EdgeInfo| place.frame.depth(e.bbox.center());
    let front = topology.edges.iter().filter(same).max_by(|a, b| depth(a).total_cmp(&depth(b)))?;
    Some(if depth(front) > depth(own) + CORNER_MM { front.id } else { edge })
}

/// The edge of the open part a line stands for, or the corner its picked end does.
fn on_part(state: &AppState, view: ViewId, curve: usize, end: Option<Attach>) -> Option<Thing> {
    let (s, doc) = (state.drawing.session.as_ref()?, &state.doc);
    let named = s.edge_on_part(doc, view, curve)?;
    let c = s.doc.drawing.view(view)?.geometry.curves.get(curve)?;
    let (body, _) = thing::entity_of(doc, Selection::Edge(named))?;
    let topology = doc.kernel().topology(body).ok()?;
    let place = s.doc.transforms.get(&view).copied().or(s.doc.drawing.view(view)?.geometry.transform);
    let front = place.filter(|_| c.visible && !is_cut(&s.doc.drawing, view));
    let id = front.and_then(|place| in_front(&topology, named, &place)).unwrap_or(named);
    let edge = Selection::Edge(id);
    let corners: Vec<_> = topology.edge(id)?.vertices.iter().filter_map(|v| topology.vertex(*v)).collect();
    let circles = s.doc.circles.get(&view).map(Vec::as_slice).unwrap_or_default();
    let shape = shape_of_curve(c, circles);
    let corner_at = |end: Attach| {
        let at = endpoint(c, shape, end);
        let near = |p: Vec3| {
            let q = drawn_at(s, view, c.source.section_leg, p)?;
            Some((q.u - at.u).hypot(q.v - at.v)).filter(|d| *d <= CORNER_MM)
        };
        let near = corners.iter().filter_map(|v| Some((near(v.position)?, *v)));
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, v)| v)
    };
    // Where the view cuts or hides the line on its way, its end is no corner of the part. Nor is
    // the place a circle starts.
    let end = end.filter(|end| matches!(end, Attach::Start | Attach::End) && corners.len() == 2);
    if let Some(corner) = end.and_then(corner_at) {
        let kernel = doc.kernel().clone();
        return Thing::of(&kernel, body, MeasuredEntity::Vertex(corner.id), "Corner".into()).ok();
    }
    let mut thing = thing::of_part(doc, edge, false, None).ok()?;
    let whole = [Attach::Start, Attach::End].into_iter().all(|end| corner_at(end).is_some());
    if matches!(shape, CurveShape::Line { .. }) && !whole {
        thing.remark = Some("The whole edge. The view shows part of it");
    }
    Some(thing)
}

/// A line of a view, or its end, as it is drawn there, at the model's size.
fn in_view(state: &AppState, view: ViewId, curve: usize, end: Option<Attach>) -> Result<Thing, String> {
    let gone = || "This line is no longer on the sheet".to_owned();
    let s = state.drawing.session.as_ref().ok_or_else(gone)?;
    let v = s.doc.drawing.view(view).ok_or_else(gone)?;
    let c = v.geometry.curves.get(curve).ok_or_else(gone)?;
    let scale = project::view_scale(&s.doc.drawing, view).ok().filter(|k| *k > 0.0).ok_or_else(gone)?;
    let at = |p: Point2| Vec3::new(p.u / scale, p.v / scale, 0.0);
    let circles = s.doc.circles.get(&view).map(Vec::as_slice).unwrap_or_default();
    let drawn = shape_of_curve(c, circles);
    let edge = MeasuredEntity::Edge(EdgeId::from_raw(0));
    let runs = display::flatten(&c.path, FOLLOWED_MM * scale);
    let whole = runs.iter().filter(|run| run.len() > 1).count() <= 1;
    // A circle starts where its path happens to begin, which is no corner.
    let end = end.filter(|_| !matches!(drawn, CurveShape::Circle { .. }));
    let (mut shape, entity, title) = match (end, drawn) {
        (Some(end @ (Attach::Start | Attach::End)), _) => {
            let entity = MeasuredEntity::Vertex(VertexId::from_raw(0));
            (MeasuredShape::point(at(endpoint(c, drawn, end))), entity, "end")
        }
        // The gap between its pieces is no part of it.
        _ if !whole => return Err(format!("This line is drawn in pieces. {}", why_not(state, view))),
        (_, CurveShape::Line { a, b }) => (MeasuredShape::line(at(a), at(b)).ok_or_else(gone)?, edge, "line"),
        (_, CurveShape::Circle { centre, radius }) => {
            (MeasuredShape::arc(at(centre), Vec3::Z, Vec3::X, radius / scale, 0.0, 360.0), edge, "circle")
        }
        (_, CurveShape::Arc { .. } | CurveShape::Other { .. }) => {
            let points: Vec<_> = runs.iter().flatten().map(|p| at(Point2::new(p.x, p.y))).collect();
            let form = match drawn {
                CurveShape::Arc { centre, radius, .. } => {
                    Form::Circle { centre: at(centre), normal: Vec3::Z, radius: radius / scale }
                }
                _ => Form::Other,
            };
            let samples = MeasuredShape::segments(&points);
            let first = *points.first().ok_or_else(gone)?;
            (
                MeasuredShape { samples, within: FOLLOWED_MM, form, near: None, ..MeasuredShape::point(first) },
                edge,
                "curve",
            )
        }
    };
    shape.tolerance = PLACED_MM / scale;
    // A circle seen face-on keeps its edge's own centre and radius, whatever curve draws it.
    let known = matches!(drawn, CurveShape::Circle { .. })
        && circles.iter().any(|circle| circle.entity.same_projected_entity(&c.source));
    if c.accuracy != Accuracy::Exact && !known || v.geometry.unproved {
        shape.trust = Trust::Drawn;
    }
    let mut thing = Thing::drawn(shape, entity, title.into());
    (thing.space, thing.remark) = (Space::View, Some(IN_VIEW));
    Ok(thing)
}

/// A line of a view as the thing to measure: the part's own edge or corner where it can be
/// read, else what the view shows.
pub(super) fn thing(state: &AppState, view: ViewId, curve: usize, end: Option<Attach>) -> Result<Thing, String> {
    on_part(state, view, curve, end).map_or_else(|| in_view(state, view, curve, end), Ok)
}

/// What to do so that the part itself can be measured behind the lines of `view`.
fn why_not(state: &AppState, view: ViewId) -> &'static str {
    let Some(s) = &state.drawing.session else { return "" };
    let digest = s.doc.drawing.view(view).map(|v| v.geometry.source_digest.as_str());
    if s.doc.drawing.model.kind == DocKind::Assembly {
        "Measure it in the assembly"
    } else if !s.model_is(state.doc.model().id()) {
        "Open the part to measure it"
    } else if digest != Some(crate::drawing::part::digest(&state.doc).as_str()) {
        "Rebuild the drawing to measure it"
    } else {
        "It is no edge of the part. Pick an edge"
    }
}

/// The picks of a sheet as things of one space, or why they have none. Two views have no
/// plane in common and a break leaves a stretch out: only the part knows a distance there.
pub(super) fn together(state: &AppState, things: Vec<Arc<Thing>>) -> Result<Vec<Arc<Thing>>, String> {
    if things.iter().all(|thing| thing.space == Space::Model) {
        return Ok(things);
    }
    let [Pick::Sheet { view, curve, end }, Pick::Sheet { view: other, curve: second, end: at }] =
        &state.measure.picks[..]
    else {
        // Where a view draws a corner says nothing of where it is on the part.
        if things.iter().any(|thing| thing.sizes.point) {
            return Err("Click a second line or corner of this view for the distance between them".into());
        }
        return Ok(things);
    };
    if view != other {
        let unread = if things[0].space == Space::View { view } else { other };
        return Err(format!("These are in different views. {}", why_not(state, *unread)));
    }
    let session = state.drawing.session.as_ref();
    if session.and_then(|s| s.doc.drawing.view(*view)).is_none_or(|v| !v.geometry.breaks.is_empty()) {
        return Err(format!("This view has a break. {}", why_not(state, *view)));
    }
    let flat = |curve: usize, end: Option<Attach>| in_view(state, *view, curve, end).map(Arc::new);
    Ok(vec![flat(*curve, *end)?, flat(*second, *at)?])
}

/// Says when an answer spans two views, which only the part could give.
pub(super) fn finish(answer: &mut Answer, picks: &[Pick]) {
    if let [Pick::Sheet { view, .. }, Pick::Sheet { view: other, .. }] = picks
        && view != other
    {
        answer.remark = Some("Measured on the part, across both views".into());
    }
}

/// Runs after the sheet each frame while Measure is open. `hit` is the view line under the
/// pointer and its end, when the pointer is on one.
pub(crate) fn frame(
    ui: &mut egui::Ui,
    state: &mut AppState,
    rect: Rect,
    hit: Option<(ViewId, usize, Option<Attach>)>,
    clicked: Option<Pos2>,
) {
    if let Some(at) = clicked {
        match hit {
            Some((view, curve, end)) => state.measure.pick(Pick::Sheet { view, curve, end }, Some(at)),
            None => state.measure.clear(),
        }
    }
    super::session::update(state, ui.ctx(), false);
    let Some(s) = &state.drawing.session else { return };
    let camera = s.camera;
    // Each thing is painted in its own view, and the distance in the first one's.
    let views: Vec<_> = state
        .measure
        .picks
        .iter()
        .map(|pick| {
            let Pick::Sheet { view, curve, .. } = pick else { return None };
            let v = s.doc.drawing.view(*view)?;
            let leg = v.geometry.curves.get(*curve)?.source.section_leg;
            let place = s.doc.transforms.get(view).copied().or(v.geometry.transform);
            Some((project::view_scale(&s.doc.drawing, *view).ok()?, v.position, place, leg))
        })
        .collect();
    let onto = move |view: usize, space: Space, p: Vec3| {
        let (scale, origin, place, leg) = views.get(view).copied().flatten()?;
        let at = match space {
            Space::View => Point2::new(p.x * scale, p.y * scale),
            Space::Model => place?.point(place?.point_on_leg(leg, p)),
        };
        Some(camera.to_screen(rect, Point2::new(at.u + origin.u, at.v + origin.v)))
    };
    super::card::show_each(ui, state, rect, onto);
}
