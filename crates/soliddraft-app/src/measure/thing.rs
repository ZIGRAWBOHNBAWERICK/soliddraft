//! What was picked, as it is measured and painted: a face, edge or corner of the part, of a
//! component of the assembly, or a line of a drawing view.
//!
//! A pick is the face or edge on screen now, and any can be measured, named or not. Its lasting
//! name ([`Lasting`]) is what keeps it over a change of the part: the kernel numbers every
//! face anew. One without a name is let go of then.

use super::answer::Space;
use crate::document::{DisplayMesh, Document, PickEntry, Selection};
use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{
    BodyId, Form, Kernel, KernelResult, MeasuredEntity, MeasuredShape, MeasuredThing, Measurement, PlacedBody,
    PlacedEntity, Trust, Vec3,
};
use soliddraft_model::{EdgeRef, FaceRef, VertexRef};
use std::sync::Arc;

/// How far a display mesh is taken to be from the part, in millimetres. No number states it:
/// what is only drawn is trusted as [`Trust::Drawn`].
const DRAWN_MM: f64 = 0.05;

/// Samples this close follow a line or an arc for its length.
const CLOSE_MM: f64 = 2e-4;

/// A thing's own sizes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Sizes {
    pub length: Option<Measurement>,
    pub area: Option<Measurement>,
    pub radius: Option<Measurement>,
    /// It is a point: a corner, or the middle of an edge, whose length this then has too.
    pub point: bool,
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
    /// The space its shape is in.
    pub space: Space,
    /// What its numbers alone would hide.
    pub remark: Option<&'static str>,
}

/// Where a thing stands: turned by the quaternion [x, y, z, w], then moved.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
    let (mut value, mut short) = (0.0, 0.0);
    for part in parts.filter(|part| *part > 0.0) {
        value += part;
        short += 8.0 / 3.0 * shape.within * shape.within / part;
    }
    let close = shape.trust == Trust::Proven && shape.within <= CLOSE_MM;
    let error = short + 2.0 * shape.tolerance + value * 1e-12;
    let trust = if close { Trust::Proven } else { Trust::Drawn };
    trust.number(value, value - error, value + error)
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
                outline = shape.rim();
                let area = |[a, b, c]: &[Vec3; 3]| (*b - *a).cross(*c - *a).length() / 2.0;
                let area = shape.samples.iter().map(area).sum::<f64>();
                sizes.area = Some(Trust::Drawn.number(area, area, area));
            }
            MeasuredEntity::Edge(_) => {
                outline = shape.samples.iter().map(|t| [t[0], t[1]]).collect();
                sizes.length = Some(sum(&shape, shape.samples.iter().map(|t| t[0].distance(t[1]))));
            }
            MeasuredEntity::Vertex(_) => {
                outline = Vec::new();
                sizes.point = true;
            }
        }
        sizes.radius = shape.form.radius().map(|value| {
            // The form is the thing's own, to a double's last digits.
            let error = shape.tolerance + value * 1e-12;
            shape.trust.number(value, value - error, value + error)
        });
        Self { title, shape, source: None, sizes, outline, space: Space::Model, remark: None }
    }

    /// The thing where it stands, for reading a pair with its kernel.
    pub fn placed(&self, stand: Stand) -> MeasuredThing<'_> {
        let at = |body| PlacedBody { body, translation: stand.translation, rotation: stand.rotation };
        MeasuredThing {
            shape: self.shape.placed(stand.rotation, stand.translation),
            source: self
                .source
                .as_ref()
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
        let mut thing = Thing::drawn(at.shape(), entity, format!("{title} midpoint"));
        thing.sizes.length = of_part(doc, selection, false, near)?.sizes.length;
        return Ok(thing);
    }
    // The body on screen is the kernel's own only once the part has finished building.
    let found = settled(doc).then(|| entity_of(doc, selection)).flatten();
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

/// Whether what is drawn is the part's finished body, whose faces the kernel knows.
pub(super) fn settled(doc: &Document) -> bool {
    !doc.proof_pending() && doc.proof_state().current_proved_model()
}

/// The part's own name for a face, edge or corner, which finds it again after a change.
#[derive(Clone, Debug)]
pub(super) enum Lasting {
    Face(FaceRef),
    Edge(EdgeRef),
    Corner(VertexRef),
}

impl Lasting {
    /// The name of a selection of a finished part, when it has one.
    pub fn of(doc: &Document, selection: Selection) -> Option<Self> {
        let (_, entity) = entity_of(doc, selection)?;
        let part = doc.model();
        match entity {
            MeasuredEntity::Face(id) => part.face_ref(id).ok().map(Self::Face),
            MeasuredEntity::Edge(id) => part.edge_ref(id).ok().map(Self::Edge),
            MeasuredEntity::Vertex(id) => part.vertex_ref(id).ok().map(Self::Corner),
        }
    }

    /// What has the name in the finished part now, when one thing of one body does.
    pub fn find(&self, doc: &Document) -> Option<Selection> {
        let part = doc.model();
        let mut found = part.live_bodies().into_iter().filter_map(|(_, body)| match self {
            Self::Face(name) => part.resolve_face(name, body).ok().map(Selection::Face),
            Self::Edge(name) => part.resolve_edge(name, body).ok().map(Selection::Edge),
            Self::Corner(name) => {
                part.resolve_vertex(name, body).ok().and_then(|id| doc.corner_key(id)).map(Selection::Vertex)
            }
        });
        found.next().filter(|_| found.next().is_none())
    }
}

/// The kernel's body and entity for a selection.
pub(super) fn entity_of(doc: &Document, selection: Selection) -> Option<(BodyId, MeasuredEntity)> {
    match selection {
        Selection::Face(face) => Some((doc.named_face(face)?.body, MeasuredEntity::Face(face))),
        Selection::Edge(edge) => {
            let holds = |body: &BodyId| doc.kernel().topology(*body).is_ok_and(|t| t.edge(edge).is_some());
            let shown = doc.display_body().into_iter().chain(doc.meshes.keys().copied());
            Some((shown.into_iter().find(holds)?, MeasuredEntity::Edge(edge)))
        }
        // The body whose corner of that number is drawn right there: the picture of a corner is
        // its vertex to the bit.
        Selection::Vertex(key) => {
            let drawn = doc.vertex_position(key)?;
            let bodies = doc.display_body().into_iter().chain(doc.meshes.keys().copied());
            bodies.into_iter().find_map(|body| {
                let topology = doc.kernel().topology(body).ok()?;
                let (vertex, at) = *crate::document::corners(&topology).get(key.index as usize)?;
                (at == drawn).then_some((body, MeasuredEntity::Vertex(vertex)))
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
        trust: Trust::Drawn,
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
