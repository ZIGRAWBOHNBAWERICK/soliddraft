//! Measure in the part's view: the midpoint a hovered straight edge offers, and the picks.
//!
//! The id buffer says which face, edge or corner is under the pointer. The midpoint comes
//! from the kernel, never from the pick ray or a display polyline; pixel reach only decides
//! whether the pointer is on it.

use super::session::{self, Pick};
use crate::{
    document::{Document, PickEntry, Selection},
    state::AppState,
    theme,
    viewport::{ViewportEvents, render::Picked},
};
use egui::{Pos2, Stroke};
use soliddraft_kernel_api::EdgeId;

/// How close the pointer must be to a midpoint, in points, to aim at it.
const REACH: f32 = 8.0;

/// An edge's midpoint, kept for the shape it was read from.
#[derive(Clone, Debug)]
pub struct Midpoint {
    edge: EdgeId,
    version: (u64, u64),
    point: Option<[f64; 3]>,
}

/// The midpoint of a straight edge of the part.
pub(super) fn midpoint_of(doc: &Document, selection: Selection) -> Option<soliddraft_kernel_api::Vec3> {
    let Selection::Edge(edge) = selection else { return None };
    let bodies = doc.display_body().into_iter().chain(doc.meshes.keys().copied());
    let point = bodies.into_iter().find_map(|body| doc.kernel().edge_midpoint(body, edge).ok())?;
    Some(point.coordinates.map(|c| c.value).into())
}

/// The midpoint of `edge` on the current shape, if the edge has one.
fn midpoint(cache: &mut Vec<Midpoint>, doc: &Document, edge: EdgeId) -> Option<[f64; 3]> {
    if doc.proof_pending() || !doc.proof_state().current_proved_model() {
        return None;
    }
    let version = (doc.revision(), doc.mesh_version);
    cache.retain(|m| m.version == version);
    if let Some(m) = cache.iter().find(|m| m.edge == edge) {
        return m.point;
    }
    let point = midpoint_of(doc, Selection::Edge(edge)).map(Into::into);
    cache.push(Midpoint { edge, version, point });
    point
}

/// "(0, -15, 0) mm", as the hover label shows a point.
pub fn format(p: [f64; 3]) -> String {
    let [x, y, z] = p.map(crate::document::fmt_mm);
    format!("({x}, {y}, {z}) mm")
}

/// Runs after the viewport each frame: aims at the hovered edge's midpoint while Measure is
/// open, takes viewport clicks as picks and shows the answer.
pub fn frame(ui: &mut egui::Ui, st: &mut AppState, events: &ViewportEvents) {
    st.measure.target = None;
    if !session::takes_clicks(st) {
        return;
    }
    let rect = st.viewport.rect;
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| rect.contains(*p));
    if let (Some(Picked::Edge(pick)), Some(pointer)) = (st.viewport.hover, pointer)
        && let Some(PickEntry::Edge(_, edge)) = st.doc.pick(pick)
        && let Some(point) = midpoint(&mut st.measure.midpoints, &st.doc, edge)
        && let Some(at) = st.viewport.camera.project(point.map(|c| c as f32).into(), rect)
        && at.distance(pointer) <= REACH
    {
        st.measure.target = Some((edge, point));
        mark(ui, at, point);
    }
    if let Some(clicked) = events.clicked {
        match clicked.and_then(|p| super::thing::clicked(&st.doc, p.pick())) {
            Some(selection) => {
                let midpoint = st.measure.target.is_some_and(|(edge, _)| selection == Selection::Edge(edge));
                let near = events.clicked_point.map(|p| p.to_array().map(f64::from).into());
                st.measure.pick(Pick::Part { selection, midpoint, near }, pointer);
            }
            None => st.measure.clear(),
        }
    }
    session::update(st, false);
    let camera = st.viewport.camera.clone();
    super::card::show(ui, st, rect, |p| camera.project(p, rect));
}

fn mark(ui: &mut egui::Ui, at: Pos2, point: [f64; 3]) {
    let painter = ui.painter();
    painter.circle(at, 5.0, theme::hud_bg(), Stroke::new(2.0, theme::highlight()));
    painter.circle_filled(at, 1.8, theme::highlight());
    let text = format!("Midpoint {}", format(point));
    let size = egui::vec2(text.len() as f32 * 7.0 + 12.0, 22.0);
    ui.put(
        egui::Rect::from_min_size(at + egui::vec2(10.0, -28.0), size),
        egui::Label::new(egui::RichText::new(text).color(theme::ink()).background_color(theme::hud_bg())),
    );
}
