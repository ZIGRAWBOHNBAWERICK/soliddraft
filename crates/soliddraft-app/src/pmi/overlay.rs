//! Manufacturing information in the viewport: each item's callout beside the face it is
//! on, joined to that face by a leader. An item that does not apply has no face and is not
//! drawn, and nothing is moved to another face.

use std::collections::BTreeSet;

use egui::{Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, vec2};
use glam::Vec3;
use soliddraft_kernel_api::pmi::{PmiItem, PmiKind};
use soliddraft_kernel_api::{FaceId, SurfaceKind};
use soliddraft_model::pmi::PmiRow;

use crate::document::Document;
use crate::theme;
use crate::viewport::camera::Camera;

/// What the viewport is given to draw: the part's items and the ones left out of view.
pub struct PmiOverlay {
    /// The part's rows, as the panel lists them.
    pub rows: Vec<PmiRow>,
    /// Items left out of the viewport, by name.
    pub hidden: BTreeSet<String>,
}

/// One callout as the viewport drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownCallout {
    /// The item's name.
    pub item: String,
    /// The text drawn: the item as a drawing writes it.
    pub text: String,
    /// The face the leader ends on.
    pub face: FaceId,
    /// Where on that face, in the part's millimetres.
    pub anchor: Vec3,
    /// The same point on screen.
    pub anchor_at: Pos2,
    /// Where the text sits.
    pub rect: Rect,
}

/// How far from its face a callout sits, in points.
const REACH: f32 = 72.0;

/// The face an item's leader ends on: the feature a distance locates, the first face of
/// anything else.
pub fn leader_face(item: &PmiItem<FaceId>) -> Option<FaceId> {
    if let PmiKind::Location { to, .. } = &item.kind {
        return to.feature.first().copied();
    }
    let mut first = None;
    let _ = item.try_map(|face| {
        first.get_or_insert(*face);
        Ok::<_, ()>(())
    });
    first
}

/// Whether `point` lies on the triangle, within what single precision keeps of a mesh.
fn on_triangle(point: Vec3, [a, b, c]: [Vec3; 3]) -> bool {
    let (ab, ac, ap) = (b - a, c - a, point - a);
    let normal = ab.cross(ac);
    let area = normal.length();
    if area < 1e-9 || (ap.dot(normal) / area).abs() > 1e-3 {
        return false;
    }
    let (d00, d01, d11, d20, d21) = (ab.dot(ab), ab.dot(ac), ac.dot(ac), ap.dot(ab), ap.dot(ac));
    let scale = d00 * d11 - d01 * d01;
    let (v, w) = ((d11 * d20 - d01 * d21) / scale, (d00 * d21 - d01 * d20) / scale);
    v >= -1e-4 && w >= -1e-4 && v + w <= 1.0 + 1e-4
}

/// Where on a face its leader ends: a point of the face itself. A flat face is pointed
/// at in its middle when the middle is on it, and not in a hole through it. A round face
/// is pointed at where it comes nearest the eye, which is a part of it that can be seen.
/// Without the face's mesh to hand, its centroid stands in.
pub fn leader_point(doc: &Document, face: FaceId, eye: Vec3) -> Option<Vec3> {
    let named = doc.named_face(face)?;
    let centroid = Vec3::new(named.centroid.x, named.centroid.y, named.centroid.z);
    let Some(pick) = doc.pick_of_face(face) else { return Some(centroid) };
    let of_face = |mesh: &crate::document::DisplayMesh, index: u32| mesh.face_picks[index as usize] == pick;
    let flat = named.surface == SurfaceKind::Plane;
    if flat
        && doc.meshes.values().any(|mesh| {
            let triangles = mesh.indices.as_chunks::<3>().0.iter().filter(|tri| of_face(mesh, tri[0]));
            triangles.map(|tri| tri.map(|i| mesh.positions[i as usize])).any(|tri| on_triangle(centroid, tri))
        })
    {
        return Some(centroid);
    }
    let towards = if flat { centroid } else { eye };
    let vertices = doc.meshes.values().flat_map(|mesh| {
        mesh.positions.iter().zip(&mesh.face_picks).filter(|(_, face)| **face == pick).map(|(position, _)| *position)
    });
    let nearest = vertices.min_by(|a, b| (*a - towards).length_squared().total_cmp(&(*b - towards).length_squared()));
    Some(nearest.unwrap_or(centroid))
}

fn nearest(rect: Rect, to: Pos2) -> Pos2 {
    Pos2::new(to.x.clamp(rect.left(), rect.right()), to.y.clamp(rect.top(), rect.bottom()))
}

/// Paints the callout of every item in view and returns what was drawn, in the part's
/// order. Every leader is drawn before any text, so no line strikes a callout through.
pub fn paint(
    painter: &egui::Painter,
    camera: &Camera,
    rect: Rect,
    doc: &Document,
    overlay: &PmiOverlay,
    dark: bool,
) -> Vec<ShownCallout> {
    let centre = doc.bounds().map_or(Vec3::ZERO, |(low, high)| (low + high) * 0.5);
    let centre_at = camera.project(centre, rect).unwrap_or(rect.center());
    // The text sits on the heads-up fill, which follows the theme; the leader follows
    // the scene behind it.
    let ink: Color32 = theme::ink();
    let line = theme::dimension_line(dark);
    let font = theme::font(theme::text::LABEL);
    let inside = rect.shrink(6.0);
    let mut shown: Vec<ShownCallout> = Vec::new();
    let mut texts = Vec::new();
    for row in &overlay.rows {
        if overlay.hidden.contains(&row.item.id) || !row.applies() {
            continue;
        }
        let Some(face) = row.on_body.as_ref().and_then(leader_face) else { continue };
        let Some(anchor) = leader_point(doc, face, camera.eye()) else { continue };
        let Some(anchor_at) = camera.project(anchor, rect) else { continue };
        if !rect.contains(anchor_at) {
            continue;
        }
        let text = row.callout();
        let galley = painter.layout_no_wrap(text.clone(), font.clone(), ink);
        // The text sits outward of its face, away from the middle of the part. A face in
        // the middle takes a direction of its own, so such callouts fan out.
        let away = anchor_at - centre_at;
        let away = if away.length() < 12.0 {
            let turn = shown.len() as f32 * 2.4;
            vec2(turn.cos(), -turn.sin())
        } else {
            away.normalized()
        };
        let size = galley.size() + vec2(12.0, 8.0);
        let fit = |place: Rect| {
            place.translate(vec2(
                (inside.left() - place.left()).max(0.0) - (place.right() - inside.right()).max(0.0),
                (inside.top() - place.top()).max(0.0) - (place.bottom() - inside.bottom()).max(0.0),
            ))
        };
        // Step outward until the callout is clear of the ones already placed, then step
        // down or up past whatever is still in its way.
        let clear =
            |place: Rect, shown: &[ShownCallout]| !shown.iter().any(|other| other.rect.expand(3.0).intersects(place));
        let mut place = fit(Rect::from_center_size(anchor_at + away * (REACH + size.x * 0.5), size));
        for step in 1..=6 {
            if clear(place, &shown) {
                break;
            }
            let reach = REACH + step as f32 * (size.y + 6.0);
            place = fit(Rect::from_center_size(anchor_at + away * (reach + size.x * 0.5), size));
        }
        for _ in 0..shown.len() {
            let Some(other) = shown.iter().find(|other| other.rect.expand(3.0).intersects(place)) else { break };
            let below = other.rect.bottom() + 5.0;
            let above = other.rect.top() - 5.0 - size.y;
            let top = if below + size.y <= inside.bottom() && (away.y >= 0.0 || above < inside.top()) {
                below
            } else {
                above
            };
            place = place.translate(vec2(0.0, top - place.top()));
        }
        texts.push(galley);
        shown.push(ShownCallout { item: row.item.id.clone(), text, face, anchor, anchor_at, rect: place });
    }
    for callout in &shown {
        painter.line_segment([callout.anchor_at, nearest(callout.rect, callout.anchor_at)], Stroke::new(1.2, line));
        painter.circle_filled(callout.anchor_at, 2.5, line);
    }
    for (callout, galley) in shown.iter().zip(texts) {
        painter.rect(callout.rect, CornerRadius::same(4), theme::hud_bg(), Stroke::new(1.0, line), StrokeKind::Inside);
        painter.galley(callout.rect.min + vec2(6.0, 4.0), galley, ink);
    }
    shown
}
