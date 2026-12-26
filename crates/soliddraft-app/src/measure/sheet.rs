//! Measuring on a drawing: the lines of a view at the model's size. Two lines of one view
//! read as they are drawn there. Lines of two views read on the part, or on paper when the
//! part is not open.

use super::answer::{self, Answer};
use super::session::Pick;
use super::thing::{self, Stand, Thing};
use crate::document::Selection;
use crate::drawing::DrawingSession;
use crate::state::AppState;
use egui::{Pos2, Rect};
use soliddraft_drawing::measure::{CurveShape, endpoint, shape_of_curve};
use soliddraft_drawing::{Accuracy, Attach, ViewId, display, project};
use soliddraft_kernel_api::{EdgeId, Form, MeasuredEntity, MeasuredShape, Point2, Vec3, VertexId};

/// How far a view drawn from a mesh may be from the part, in model millimetres.
const DRAWN_MM: f64 = 0.01;
/// How closely a curve of a view is followed, in model millimetres.
const FOLLOWED_MM: f64 = 1e-4;

/// Sheet millimetres of a view's curve, from the model millimetres it is measured in.
struct Frame {
    scale: f64,
    origin: Point2,
}

fn frame_of(s: &DrawingSession, view: ViewId, paper: bool) -> Option<Frame> {
    let v = s.doc.drawing.view(view)?;
    let scale = project::view_scale(&s.doc.drawing, view).ok().filter(|k| *k > 0.0)?;
    Some(if paper { Frame { scale: 1.0, origin: v.position } } else { Frame { scale, origin: Point2::new(0.0, 0.0) } })
}

/// A curve of a view, or its end, as a thing. On `paper` it is measured in sheet
/// millimetres where it is printed.
pub(super) fn thing(
    state: &AppState,
    view: ViewId,
    curve: usize,
    end: Option<Attach>,
    paper: bool,
) -> Result<Thing, String> {
    let gone = || "This line is no longer on the sheet".to_owned();
    let s = state.drawing.session.as_ref().ok_or_else(gone)?;
    let v = s.doc.drawing.view(view).ok_or_else(gone)?;
    let c = v.geometry.curves.get(curve).ok_or_else(gone)?;
    let frame = frame_of(s, view, paper).ok_or_else(gone)?;
    let at = |p: Point2| Vec3::new((p.u + frame.origin.u) / frame.scale, (p.v + frame.origin.v) / frame.scale, 0.0);
    let circles = s.doc.circles.get(&view).map(Vec::as_slice).unwrap_or_default();
    let drawn = shape_of_curve(c, circles);
    let edge = MeasuredEntity::Edge(EdgeId::from_raw(0));
    // A circle starts where its path happens to begin, which is no corner.
    let end = end.filter(|_| !matches!(drawn, CurveShape::Circle { .. }));
    let (mut shape, entity, title) = match (end, drawn) {
        (Some(end @ (Attach::Start | Attach::End)), _) => {
            let entity = MeasuredEntity::Vertex(VertexId::from_raw(0));
            (MeasuredShape::point(at(endpoint(c, drawn, end))), entity, "end")
        }
        (_, CurveShape::Line { a, b }) => (MeasuredShape::line(at(a), at(b)).ok_or_else(gone)?, edge, "line"),
        (_, CurveShape::Circle { centre, radius }) => {
            (MeasuredShape::arc(at(centre), Vec3::Z, Vec3::X, radius / frame.scale, 0.0, 360.0), edge, "circle")
        }
        (_, CurveShape::Arc { .. } | CurveShape::Other { .. }) => {
            let followed = display::flatten(&c.path, FOLLOWED_MM * frame.scale);
            let points: Vec<_> = followed.iter().flatten().map(|p| at(Point2::new(p.x, p.y))).collect();
            let form = match drawn {
                CurveShape::Arc { centre, radius, .. } => {
                    Form::Circle { centre: at(centre), normal: Vec3::Z, radius: radius / frame.scale }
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
    // A circle seen face-on keeps its edge's own centre and radius, whatever curve draws it.
    let known = matches!(drawn, CurveShape::Circle { .. })
        && circles.iter().any(|circle| circle.entity.same_projected_entity(&c.source));
    if c.accuracy != Accuracy::Exact && !known || v.geometry.unproved {
        (shape.proven, shape.tolerance) = (false, DRAWN_MM);
    }
    Ok(Thing::drawn(shape, entity, title.into()))
}

/// The answer to two picks on the sheet.
pub(super) fn pair(state: &AppState, a: &Thing, b: &Thing) -> Result<Answer, String> {
    let nothing = || "There is nothing to measure".to_owned();
    let s = state.drawing.session.as_ref().ok_or_else(nothing)?;
    let [Pick::Sheet { view, curve, end }, Pick::Sheet { view: other, curve: second, end: at }] =
        &state.measure.picks[..]
    else {
        return Err(nothing());
    };
    let broken = |id| s.doc.drawing.view(id).is_some_and(|v| !v.geometry.breaks.is_empty());
    let still = Stand::default();
    if view == other && !broken(*view) {
        let mut answer = answer::pair((a, still), (b, still), true, true).ok_or_else(nothing)?;
        // Only straight lines have a direction in the plane of the sheet.
        if ![a, b].iter().all(|t| matches!(t.shape.form, Form::Line { .. })) {
            answer.lines.retain(|line| line.label != "Angle");
        }
        return Ok(answer);
    }
    // A view's break leaves a stretch out, and two views have no plane in common: the part
    // itself knows the distance.
    let on_part = |view: &ViewId, curve: &usize, end: &Option<Attach>| {
        let edge = s.edge_on_part(&state.doc, *view, *curve).filter(|_| end.is_none())?;
        thing::of_part(&state.doc, Selection::Edge(edge), false, None).ok()
    };
    if let (Some(a), Some(b)) = (on_part(view, curve, end), on_part(other, second, at)) {
        let mut answer = answer::pair((&a, still), (&b, still), true, false).ok_or_else(nothing)?;
        // The points are in the part's space, not on the sheet.
        answer.ends = None;
        let measured = "Measured on the part, across both views";
        answer.note = Some(answer.note.map_or(measured.into(), |note| format!("{note}. {measured}")));
        return Ok(answer);
    }
    if view == other {
        return Err("This view has a break. Measure these in a view without one".into());
    }
    let a = thing(state, *view, *curve, *end, true)?;
    let b = thing(state, *other, *second, *at, true)?;
    let mut answer = answer::pair((&a, still), (&b, still), true, true).ok_or_else(nothing)?;
    answer.ends = None;
    answer.lines.truncate(1);
    answer.note = Some("On paper: these are in different views".into());
    Ok(answer)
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
    super::session::update(state, false);
    let Some(s) = &state.drawing.session else { return };
    let camera = s.camera;
    let views: Vec<_> = state
        .measure
        .picks
        .iter()
        .map(|pick| {
            let Pick::Sheet { view, .. } = pick else { return None };
            Some((frame_of(s, *view, false)?.scale, s.doc.drawing.view(*view)?.position))
        })
        .collect();
    // Each thing is painted in its own view; the distance is in the first one's.
    let onto = move |view: Option<(f64, Point2)>, p: Vec3| {
        let (scale, origin) = view?;
        Some(camera.to_screen(rect, Point2::new(p.x * scale + origin.u, p.y * scale + origin.v)))
    };
    super::card::show_each(ui, state, rect, |i, p| onto(views.get(i).copied().flatten(), p));
}
