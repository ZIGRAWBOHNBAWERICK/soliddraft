//! The part as an interactive 3D PDF: its body, its saved views and, in each view, the
//! callouts of the items the view shows.
//!
//! The body is tessellated at the document's export accuracy. A preview mesh is never
//! written for an exact body. An imported body that is not exact is written from the mesh
//! its exports use, and the export says so. Each saved view becomes a named camera.
//! Each item a view shows is drawn as framed text on a sheet in front of the part as
//! that view sees it, with a leader that ends on the item's own face: a flat face in
//! its middle, a round face where it comes nearest the eye. A view of the PDF shows its
//! own callouts and hides the others'. Lengths are millimetres.

use serde::Serialize;
use soliddraft_exchange::pdf3d::{self, lettering};
use soliddraft_kernel_api::pmi::{PmiItem, PmiKind};
use soliddraft_kernel_api::{FaceId, Mesh};

use crate::document::Document;
use crate::file::saved_view::{SavedCamera, SavedView};

/// What one view of the 3D PDF shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pdf3dView {
    /// The view's name.
    pub name: String,
    /// A parallel rather than a perspective view.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub parallel: bool,
    /// The items drawn in the view, in the part's order.
    pub callouts: Vec<String>,
    /// The items the view names that are not drawn, with the reason.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_drawn: Vec<(String, String)>,
}

/// A part's interactive 3D PDF and what is in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pdf3dExport {
    /// The file.
    pub bytes: Vec<u8>,
    /// How many triangles the body has.
    pub triangles: usize,
    /// The greatest distance between the triangles and the part, in millimetres. For an
    /// approximate part it is the greatest found, and no bound; `None` where that could
    /// not be measured.
    pub chord_height_mm: Option<f64>,
    /// True for a part that is not exact.
    pub approximate: bool,
    /// The low and high corners of the body's bounds, in millimetres.
    pub bounds_mm: ([f32; 3], [f32; 3]),
    /// The views, in the reader's menu order. The first is shown on opening.
    pub views: Vec<Pdf3dView>,
}

/// The face an item's leader ends on: the feature a distance locates, the first face of
/// anything else.
fn leader_face(item: &PmiItem<FaceId>) -> Option<FaceId> {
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

type Point = [f64; 3];

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Whether `point` lies on the triangle, within what single precision keeps of a mesh.
fn on_triangle(point: Point, [a, b, c]: [Point; 3]) -> bool {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(point, a));
    let normal = cross(ab, ac);
    let area = dot(normal, normal).sqrt();
    if area < 1e-12 || (dot(ap, normal) / area).abs() > 1e-3 {
        return false;
    }
    let (d00, d01, d11, d20, d21) = (dot(ab, ab), dot(ab, ac), dot(ac, ac), dot(ap, ab), dot(ap, ac));
    let scale = d00 * d11 - d01 * d01;
    let (v, w) = ((d11 * d20 - d01 * d21) / scale, (d00 * d21 - d01 * d20) / scale);
    v >= -1e-6 && w >= -1e-6 && v + w <= 1.0 + 1e-6
}

/// Where on a face of the mesh a leader ends: a point of the face itself. A flat face
/// is pointed at in its middle when the middle is on it, and not in a hole through it.
/// A round face is pointed at where it comes nearest the eye.
fn leader_point(mesh: &Mesh, face: FaceId, eye: [f32; 3]) -> Option<[f32; 3]> {
    let corner = |index: u32| mesh.positions[index as usize].map(f64::from);
    let triangles: Vec<[Point; 3]> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&mesh.triangle_faces)
        .filter(|(_, of)| **of == face)
        .map(|(corners, _)| [corner(corners[0]), corner(corners[1]), corner(corners[2])])
        .collect();
    let (mut area, mut middle, mut normal) = (0.0, [0.0; 3], [0.0; 3]);
    for [a, b, c] in &triangles {
        let doubled = cross(sub(*b, *a), sub(*c, *a));
        let size = dot(doubled, doubled).sqrt() / 2.0;
        area += size;
        for i in 0..3 {
            middle[i] += size * (a[i] + b[i] + c[i]) / 3.0;
            normal[i] += doubled[i] / 2.0;
        }
    }
    if area <= 0.0 {
        return None;
    }
    let middle = middle.map(|sum| sum / area);
    // Every triangle of a flat face faces the same way, so their normals add up to
    // the face's whole area.
    let flat = dot(normal, normal).sqrt() > 0.9999 * area;
    if flat && triangles.iter().any(|triangle| on_triangle(middle, *triangle)) {
        return Some(middle.map(|x| x as f32));
    }
    let towards = if flat { middle } else { eye.map(f64::from) };
    let distance = |point: &Point| dot(sub(*point, towards), sub(*point, towards));
    triangles.iter().flatten().min_by(|a, b| distance(a).total_cmp(&distance(b))).map(|point| point.map(|x| x as f32))
}

/// The view a part without saved views is given: every item, from the app's own
/// isometric direction, far enough to see the whole part.
fn isometric(bounds: ([f32; 3], [f32; 3]), items: impl Iterator<Item = String>) -> SavedView {
    let (low, high) = bounds;
    let fov_y = 0.663_225_1_f32;
    let radius = (0..3).map(|i| (high[i] - low[i]).powi(2)).sum::<f32>().sqrt() / 2.0;
    SavedView {
        name: "Isometric".to_owned(),
        camera: SavedCamera {
            target: std::array::from_fn(|i| (low[i] + high[i]) / 2.0),
            distance: (radius / (fov_y / 2.0).sin()).max(1.0) * 1.1,
            yaw: -std::f32::consts::FRAC_PI_4,
            pitch: 35.264_f32.to_radians(),
            fov_y,
            orthographic: false,
        },
        visible_pmi_ids: items.collect(),
    }
}

impl Document {
    /// The part as an interactive 3D PDF with its saved views and their callouts. A
    /// part with no saved view gets one isometric view of every item. The error says
    /// why there is no file: nothing is left out silently, and an item a view names
    /// that cannot be drawn is named in the view's report.
    pub fn pdf3d(&self) -> Result<Pdf3dExport, String> {
        if self.live_bodies().len() > 1 {
            return Err(crate::one_body("exported", "combine them first"));
        }
        if self.is_dirty() {
            return Err("the current part has not been rebuilt; wait for its rebuild before exporting".into());
        }
        if self.active_field().is_some() {
            return Err("field parts export as meshes; use labelled STL".into());
        }
        let body = self.built_body()?;
        let tolerance = self.settings.export;
        tolerance.check()?;
        soliddraft_exchange::drawn_whole(self.kernel().as_ref(), body).map_err(|error| self.export_refusal(&error))?;
        let sampled = self.kernel().sampled_mesh(body, &tolerance.params()).map_err(|error| error.to_string())?;
        let approximate = sampled.is_some();
        let (mesh, chord_height_mm) = match sampled {
            Some(sampled) => {
                soliddraft_exchange::closes(&sampled).map_err(|error| self.export_refusal(&error))?;
                (sampled.mesh, sampled.stray_mm)
            }
            None => (
                self.kernel().tessellate(body, &tolerance.params()).map_err(|error| error.to_string())?,
                Some(tolerance.chord_height),
            ),
        };
        if (mesh.unproved && !approximate) || mesh.triangle_faces.len() != mesh.triangle_count() {
            return Err(
                "The part has only a preview mesh, with no stated accuracy, so there is no 3D PDF of it.".into()
            );
        }
        let mut triangles: Vec<[u32; 3]> = mesh.indices.as_chunks::<3>().0.to_vec();
        if approximate {
            // A sampled mesh can hold a sliver whose corners meet once written as f32.
            let at = |index: u32| mesh.positions[index as usize].map(f64::from);
            triangles.retain(|t| {
                let [a, b, c] = t.map(at);
                let across = cross(sub(b, a), sub(c, a));
                dot(across, across) > 0.0
            });
        }
        let mut bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for position in &mesh.positions {
            for (i, at) in position.iter().enumerate() {
                bounds.0[i] = bounds.0[i].min(*at);
                bounds.1[i] = bounds.1[i].max(*at);
            }
        }
        let rows = self.pmi_rows();
        let saved = match self.saved_views() {
            [] => vec![isometric(bounds, rows.iter().map(|row| row.item.id.clone()))],
            views => views.to_vec(),
        };

        // Each view's camera, and each item it shows as a label with its point.
        struct Planned {
            name: String,
            callouts: Vec<(String, lettering::Drawn)>,
            facing: [f32; 3],
            width_mm: f32,
        }
        let cameras: Vec<_> = saved.iter().map(|view| view.camera.to_step()).collect();
        let mut views = Vec::with_capacity(saved.len());
        let mut planned = Vec::with_capacity(saved.len());
        let mut reports = Vec::with_capacity(saved.len());
        for (view, camera) in saved.iter().zip(&cameras) {
            let eye = camera.eye.map(|x| x as f32);
            let target: [f32; 3] =
                std::array::from_fn(|i| (camera.eye[i] + camera.direction[i] * camera.distance) as f32);
            let pdf_view = pdf3d::View {
                name: &view.name,
                eye_mm: eye,
                target_mm: target,
                up: camera.up.map(|x| x as f32),
                fov_degrees: view.camera.fov_y.to_degrees(),
                parallel_height_mm: (!camera.perspective).then_some(camera.window[1] as f32),
            };
            let mut report = Pdf3dView {
                name: view.name.clone(),
                parallel: !camera.perspective,
                callouts: Vec::new(),
                not_drawn: Vec::new(),
            };
            let mut labels = Vec::new();
            let mut texts = Vec::new();
            for row in rows.iter().filter(|row| view.visible_pmi_ids.contains(&row.item.id)) {
                let point = row
                    .applies()
                    .then(|| row.on_body.as_ref().and_then(leader_face))
                    .flatten()
                    .and_then(|face| leader_point(&mesh, face, eye));
                match point {
                    Some(anchor) => {
                        report.callouts.push(row.item.id.clone());
                        texts.push((row.callout(), anchor));
                    }
                    None => {
                        let reason = row.problem.clone().unwrap_or_else(|| "It is on no face of the body.".to_owned());
                        report.not_drawn.push((row.item.id.clone(), reason));
                    }
                }
            }
            for id in view.visible_pmi_ids.iter().filter(|id| !rows.iter().any(|row| row.item.id == **id)) {
                report.not_drawn.push((id.clone(), "It is not in the part.".to_owned()));
            }
            for (text, anchor) in &texts {
                labels.push(lettering::Label { text, anchor: *anchor });
            }
            let layout = lettering::callouts(&pdf_view, bounds, &labels).map_err(|(index, missing)| {
                match report.callouts.get(index) {
                    Some(item) => {
                        format!(
                            "{item}: a 3D PDF has no lettering for `{}`, so the file was not written.",
                            missing.character
                        )
                    }
                    None => format!("{}: its camera sees nothing, so the file was not written.", view.name),
                }
            })?;
            planned.push(Planned {
                name: view.name.clone(),
                // A name is a node of the PDF's model tree: the item, and the view that shows it.
                callouts: report.callouts.iter().cloned().zip(layout.drawn).collect(),
                facing: layout.sheet.facing(),
                // A stroke a tenth of a capital wide, as technical lettering is drawn.
                width_mm: layout.capital_mm / 10.0,
            });
            views.push(pdf_view);
            reports.push(report);
        }
        let names: Vec<Vec<String>> = planned
            .iter()
            .map(|view| view.callouts.iter().map(|(item, _)| format!("{item} ({})", view.name)).collect())
            .collect();
        let shown: Vec<[usize; 1]> = (0..planned.len()).map(|index| [index]).collect();
        let mut callouts = Vec::new();
        for (index, view) in planned.iter().enumerate() {
            for ((_, drawn), name) in view.callouts.iter().zip(&names[index]) {
                callouts.push(pdf3d::Callout {
                    name,
                    strokes: &drawn.strokes,
                    facing: view.facing,
                    width_mm: view.width_mm,
                    views: &shown[index],
                });
            }
        }
        let scene =
            pdf3d::Scene { positions_mm: &mesh.positions, triangles: &triangles, views: &views, callouts: &callouts };
        let bytes = pdf3d::encode(&scene).map_err(|error| match error {
            pdf3d::Error::InvalidView(index) => format!(
                "{}: a 3D PDF needs every view to have its own name and a camera that looks somewhere.",
                saved[index].name
            ),
            pdf3d::Error::InvalidCallout(index) => {
                format!("{}: its callout could not be drawn, so the file was not written.", callouts[index].name)
            }
            other => other.to_string(),
        })?;
        Ok(Pdf3dExport {
            bytes,
            triangles: triangles.len(),
            chord_height_mm,
            approximate,
            bounds_mm: bounds,
            views: reports,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leader_ends_on_its_face_and_not_in_a_hole() {
        // Face 1: a flat square. Face 2: a flat frame, a square with its middle cut out,
        // as four quads. Face 3: two triangles at a ridge, not flat.
        let mut mesh = Mesh::default();
        let mut quad = |corners: [[f32; 3]; 4], face: u64| {
            let first = mesh.positions.len() as u32;
            mesh.positions.extend(corners);
            mesh.indices.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
            mesh.triangle_faces.extend([FaceId::from_raw(face), FaceId::from_raw(face)]);
        };
        quad([[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0]], 1);
        for (x0, x1, y0, y1) in [(0.0, 6.0, 0.0, 2.0), (0.0, 6.0, 4.0, 6.0), (0.0, 2.0, 2.0, 4.0), (4.0, 6.0, 2.0, 4.0)]
        {
            quad([[x0, y0, 5.0], [x1, y0, 5.0], [x1, y1, 5.0], [x0, y1, 5.0]], 2);
        }
        quad([[0.0, 0.0, 9.0], [1.0, 0.0, 10.0], [1.0, 1.0, 10.0], [0.0, 1.0, 9.0]], 3);
        quad([[1.0, 0.0, 10.0], [2.0, 0.0, 9.0], [2.0, 1.0, 9.0], [1.0, 1.0, 10.0]], 3);
        let eye = [2.0, 0.5, 30.0];
        assert_eq!(leader_point(&mesh, FaceId::from_raw(1), eye), Some([1.0, 1.0, 0.0]));
        // The frame's middle is in its hole: the leader ends on a corner of the frame.
        let on_frame = leader_point(&mesh, FaceId::from_raw(2), eye).unwrap();
        assert!(
            on_frame[2] == 5.0 && !(2.0 < on_frame[0] && on_frame[0] < 4.0 && 2.0 < on_frame[1] && on_frame[1] < 4.0)
        );
        assert!(mesh.positions.contains(&on_frame));
        // The ridge is nearest the eye along its top.
        assert_eq!(leader_point(&mesh, FaceId::from_raw(3), eye).map(|point| point[2]), Some(10.0));
        assert_eq!(leader_point(&mesh, FaceId::from_raw(4), eye), None);
    }
}
