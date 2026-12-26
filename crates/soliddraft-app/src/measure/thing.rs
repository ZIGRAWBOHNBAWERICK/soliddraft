//! What was picked, as it is measured and painted: a face, edge or corner of the part, of a
//! component of the assembly, or a line of a drawing view.
//!
//! A pick needs no lasting name. It is the face or edge on screen now. Only Track this asks
//! for a name, because a tracked row has to find its source again after a rebuild.

use crate::document::{DisplayMesh, Document, PickEntry, Selection};
use soliddraft_kernel_api::{
    BodyId, Certainty, Form, Kernel, KernelResult, MeasuredEntity, MeasuredShape, MeasuredThing, Measurement,
    PlacedBody, PlacedEntity, Vec3,
};
use std::collections::HashMap;
use std::sync::Arc;

/// How far a display mesh may be from the part, when nothing states it, in millimetres.
const DRAWN_MM: f64 = 0.05;

/// Samples this close follow a line or an arc for its length.
const CLOSE_MM: f64 = 2e-4;

/// A thing's own sizes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sizes {
    pub length: Option<Measurement>,
    pub area: Option<Measurement>,
    pub radius: Option<Measurement>,
    /// Where a corner is.
    pub point: Option<Vec3>,
}

/// One picked thing in its own frame.
#[derive(Clone)]
pub(crate) struct Thing {
    pub title: String,
    pub shape: MeasuredShape,
    /// The kernel, body and entity it was read from, when one holds it.
    pub source: Option<(Arc<dyn Kernel>, BodyId, MeasuredEntity)>,
    pub sizes: Sizes,
    /// Its rim or run, to paint.
    pub outline: Vec<[Vec3; 2]>,
}

/// Where a thing stands: turned by the quaternion [x, y, z, w], then moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stand {
    pub rotation: [f64; 4],
    pub translation: [f64; 3],
}

impl Default for Stand {
    fn default() -> Self {
        Self { rotation: [0.0, 0.0, 0.0, 1.0], translation: [0.0; 3] }
    }
}

/// A size added up from the samples: an estimate, unless they are the thing itself. A run of
/// chords is short of an arc they follow within w by 8/3 w² a chord.
fn sum(shape: &MeasuredShape, parts: impl Iterator<Item = f64>) -> Measurement {
    let close = shape.proven && shape.tolerance == 0.0 && shape.within <= CLOSE_MM;
    let (mut value, mut short) = (0.0, 0.0);
    for part in parts.filter(|part| *part > 0.0) {
        value += part;
        short += 8.0 / 3.0 * shape.within * shape.within / part;
    }
    let error = if close { short + value * 1e-12 } else { 0.0 };
    let certainty = if close { Certainty::Bounded } else { Certainty::Approximate };
    Measurement { value, lo: value - error, hi: value + error, certainty }
}

/// The sides of the samples no other sample shares: the rim of a face.
fn rim(samples: &[[Vec3; 3]]) -> Vec<[Vec3; 2]> {
    let key = |p: Vec3| [p.x, p.y, p.z].map(|c| (c * 1e5).round() as i64);
    let mut sides: HashMap<[[i64; 3]; 2], (u32, [Vec3; 2])> = HashMap::new();
    for [a, b, c] in samples {
        for side in [[*a, *b], [*b, *c], [*c, *a]] {
            let mut ends = side.map(key);
            ends.sort_unstable();
            if ends[0] != ends[1] {
                sides.entry(ends).or_insert((0, side)).0 += 1;
            }
        }
    }
    sides.into_values().filter(|(count, _)| *count == 1).map(|(_, side)| side).collect()
}

impl Thing {
    /// The thing `entity` names on `body`.
    pub fn of(kernel: &Arc<dyn Kernel>, body: BodyId, entity: MeasuredEntity, title: String) -> KernelResult<Self> {
        let shape = kernel.measured_shape(body, entity, false)?;
        let mut thing = Self::drawn(shape, entity, title);
        // The kernel's own sizes, where it gives them.
        match entity {
            MeasuredEntity::Edge(edge) => {
                if let Ok(length) = kernel.edge_length(body, edge) {
                    thing.sizes.length = Some(length);
                }
            }
            MeasuredEntity::Face(face) => {
                if let Ok(area) = kernel.face_area(body, face) {
                    thing.sizes.area = Some(area);
                }
            }
            MeasuredEntity::Vertex(_) => {}
        }
        thing.source = Some((kernel.clone(), body, entity));
        Ok(thing)
    }

    /// The same from its shape alone, its sizes added up from the samples.
    pub fn drawn(shape: MeasuredShape, entity: MeasuredEntity, title: String) -> Self {
        let mut sizes = Sizes::default();
        let outline;
        match entity {
            MeasuredEntity::Face(_) => {
                outline = rim(&shape.samples);
                let area = |[a, b, c]: &[Vec3; 3]| (*b - *a).cross(*c - *a).length() / 2.0;
                let sampled = MeasuredShape { proven: false, ..shape.clone() };
                sizes.area = Some(sum(&sampled, shape.samples.iter().map(area)));
            }
            MeasuredEntity::Edge(_) => {
                outline = shape.samples.iter().map(|t| [t[0], t[1]]).collect();
                sizes.length = Some(sum(&shape, shape.samples.iter().map(|t| t[0].distance(t[1]))));
            }
            MeasuredEntity::Vertex(_) => {
                outline = Vec::new();
                sizes.point = shape.samples.first().map(|t| t[0]);
            }
        }
        sizes.radius = shape.form.radius().map(|value| {
            // The form is the thing's own, to a double's last digits.
            let error = shape.tolerance + value * 1e-12;
            let certainty =
                if shape.proven && shape.tolerance == 0.0 { Certainty::Bounded } else { Certainty::Approximate };
            Measurement { value, lo: value - error, hi: value + error, certainty }
        });
        Self { title, shape, source: None, sizes, outline }
    }

    /// The thing where it stands, for reading a pair. `exact` leaves the kernel out when
    /// false, as while a part is dragged.
    pub fn placed(&self, stand: Stand, exact: bool) -> MeasuredThing<'_> {
        let at = |body| PlacedBody { body, translation: stand.translation, rotation: stand.rotation };
        MeasuredThing {
            shape: self.shape.placed(stand.rotation, stand.translation),
            source: self
                .source
                .as_ref()
                .filter(|_| exact)
                .map(|(kernel, body, entity)| (&**kernel, PlacedEntity { at: at(*body), entity: *entity })),
        }
    }
}

/// A selection of the part as a thing. `near` is where it was clicked.
pub(crate) fn of_part(
    doc: &Document,
    selection: Selection,
    midpoint: bool,
    near: Option<Vec3>,
) -> Result<Thing, String> {
    let title = doc.describe(selection).map(|i| i.title).unwrap_or_default();
    if midpoint {
        let at = super::hover::midpoint_of(doc, selection).ok_or("This edge has no single midpoint")?;
        let entity = MeasuredEntity::Vertex(soliddraft_kernel_api::VertexId::from_raw(0));
        let mut thing = Thing::drawn(MeasuredShape::point(at), entity, format!("{title} midpoint"));
        thing.sizes.length = of_part(doc, selection, false, near)?.sizes.length;
        return Ok(thing);
    }
    // The body on screen is the kernel's own only once the part has finished building.
    let settled = !doc.proof_pending() && doc.proof_state().current_proved_model();
    let found = settled.then(|| entity_of(doc, selection)).flatten();
    let kernel: Arc<dyn Kernel> = doc.kernel().clone();
    let exact = found.and_then(|(body, entity)| Thing::of(&kernel, body, entity, title.clone()).ok());
    let mut thing = match exact {
        Some(thing) => thing,
        None => drawn_part(doc, selection, title).ok_or("There is nothing to measure here")?,
    };
    if !matches!(thing.shape.form, Form::Point(_)) {
        thing.shape.near = near;
    }
    Ok(thing)
}

/// The kernel's body and entity for a selection.
fn entity_of(doc: &Document, selection: Selection) -> Option<(BodyId, MeasuredEntity)> {
    match selection {
        Selection::Face(face) => Some((doc.named_face(face)?.body, MeasuredEntity::Face(face))),
        Selection::Edge(edge) => {
            let holds = |body: &BodyId| doc.kernel().topology(*body).is_ok_and(|t| t.edge(edge).is_some());
            let shown = doc.display_body().into_iter().chain(doc.meshes.keys().copied());
            Some((shown.into_iter().find(holds)?, MeasuredEntity::Edge(edge)))
        }
        Selection::Vertex(key) => {
            let p = doc.vertex_position(key)?;
            let at = Vec3::new(f64::from(p.x), f64::from(p.y), f64::from(p.z));
            let bodies = doc.display_body().into_iter().chain(doc.meshes.keys().copied());
            bodies.into_iter().find_map(|body| {
                let topology = doc.kernel().topology(body).ok()?;
                let nearest = topology
                    .vertices
                    .iter()
                    .min_by(|a, b| a.position.distance(at).total_cmp(&b.position.distance(at)))?;
                (nearest.position.distance(at) < 1e-3).then_some((body, MeasuredEntity::Vertex(nearest.id)))
            })
        }
        _ => None,
    }
}

fn wide(p: glam::Vec3) -> Vec3 {
    Vec3::new(f64::from(p.x), f64::from(p.y), f64::from(p.z))
}

/// A selection by what the viewport draws of it.
fn drawn_part(doc: &Document, selection: Selection, title: String) -> Option<Thing> {
    let shown = || doc.provisional_mesh().into_iter().chain(doc.meshes.values().cloned());
    let (samples, entity): (Vec<_>, _) = match selection {
        Selection::Face(face) => {
            let pick = doc.pick_of_face(face)?;
            let own = |mesh: &DisplayMesh| -> Vec<[Vec3; 3]> {
                let corners = mesh.indices.as_chunks::<3>().0.iter();
                let own = corners.filter(|t| mesh.face_picks[t[0] as usize] == pick);
                own.map(|t| t.map(|i| wide(mesh.positions[i as usize]))).collect()
            };
            (shown().flat_map(|mesh| own(&mesh)).collect(), MeasuredEntity::Face(face))
        }
        Selection::Edge(edge) => {
            let pick = doc.pick_of_edge(edge)?;
            let own = |mesh: &DisplayMesh| -> Vec<[Vec3; 3]> {
                let own = mesh.edges.iter().filter(|e| e.pick == pick);
                own.flat_map(|e| e.segments.as_chunks::<2>().0).map(|[a, b]| [wide(*a), wide(*b), wide(*b)]).collect()
            };
            (shown().flat_map(|mesh| own(&mesh)).collect(), MeasuredEntity::Edge(edge))
        }
        Selection::Vertex(key) => {
            let at = wide(doc.vertex_position(key)?);
            (vec![[at; 3]], MeasuredEntity::Vertex(soliddraft_kernel_api::VertexId::from_raw(0)))
        }
        _ => return None,
    };
    if samples.is_empty() {
        return None;
    }
    Some(Thing::drawn(drawn_shape(samples, entity), entity, title))
}

/// A shape known only by what is drawn: flat samples lie on a plane, one run on a line.
pub(crate) fn drawn_shape(samples: Vec<[Vec3; 3]>, entity: MeasuredEntity) -> MeasuredShape {
    let normal = |[a, b, c]: &[Vec3; 3]| (*b - *a).cross(*c - *a).normalized();
    let first = samples[0][0];
    let size = samples.iter().flatten().fold(0.0_f64, |far, p| far.max(p.distance(first)));
    let level = size * 1e-5;
    let form = match entity {
        MeasuredEntity::Face(_) => samples
            .iter()
            .filter_map(normal)
            .next()
            .filter(|n| samples.iter().flatten().all(|p| (*p - first).dot(*n).abs() <= level))
            .map(|normal| Form::Plane { point: first, normal }),
        MeasuredEntity::Edge(_) => samples
            .last()
            .and_then(|last| (last[1] - first).normalized())
            .filter(|d| samples.iter().flatten().all(|p| (*p - first).cross(*d).length() <= level))
            .map(|direction| Form::Line { point: first, direction }),
        MeasuredEntity::Vertex(_) => Some(Form::Point(first)),
    };
    let flat = form.is_some();
    MeasuredShape {
        samples,
        // Drawn coordinates are kept in 32 bits.
        within: if flat { size * f64::from(f32::EPSILON) } else { DRAWN_MM },
        tolerance: size * f64::from(f32::EPSILON),
        proven: false,
        form: form.unwrap_or(Form::Other),
        near: None,
    }
}

/// What a click on the part's viewport named.
pub(crate) fn clicked(doc: &Document, pick: u32) -> Option<Selection> {
    Some(match doc.pick(pick)? {
        PickEntry::Face(_, face) => Selection::Face(face),
        PickEntry::Edge(_, edge) => Selection::Edge(edge),
        PickEntry::Vertex(key, _) => Selection::Vertex(key),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::FaceId;

    #[test]
    fn a_drawn_face_has_its_rim_its_plane_and_its_area() {
        let v = Vec3::new;
        let square = vec![[v(0., 0., 1.), v(4., 0., 1.), v(4., 3., 1.)], [v(0., 0., 1.), v(4., 3., 1.), v(0., 3., 1.)]];
        let entity = MeasuredEntity::Face(FaceId::from_raw(1));
        let thing = Thing::drawn(drawn_shape(square, entity), entity, "Face".into());
        assert_eq!(thing.outline.len(), 4, "the diagonal is shared");
        assert!((thing.sizes.area.unwrap().value - 12.0).abs() < 1e-12);
        assert!(matches!(thing.shape.form, Form::Plane { .. }));
    }
}
