//! Curves that follow the part: model edges and curved-face outlines projected onto the
//! sketch plane, as SOLIDWORKS's Convert Entities and Silhouette Edges make them.
//!
//! The sketch keeps which entities each projection made and the persistent name of its
//! source as the part model wrote it. The model reads the name on every rebuild, finds
//! the edge or face again and moves the entities to its new projection. The solver holds
//! linked entities where the model put them, so geometry joined to them follows the part.
//!
//! A link can also follow an edge or outline of another component of an assembly, or an
//! axis of the assembly itself. The part has no assembly of its own, so such a link keeps
//! the curves it last read ([`LinkContext`]) and projects those on every rebuild.
//!
//! A link can also be there for relations alone ([`ModelLink::attachment`]): drawing onto an
//! edge or a corner of the part keeps that edge or corner as something relations and
//! dimensions name, as the origin is. It is no part of the drawing: [`Sketch::drawn`] leaves
//! it out, and it goes with the last relation that names it.

use crate::{Constraint, ConstraintKind, Entity, EntityId, EntityKind, ORIGIN, Sketch, SolveStatus};
use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{Vec3, drawing::Curve3};

/// What a link projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLinkKind {
    /// One edge of the part.
    Edge,
    /// The outline of one curved face, seen along the sketch's normal.
    Silhouette,
    /// One corner of the part.
    Corner,
    /// An axis or the origin of the assembly the part was edited in.
    Datum,
}

/// Where a link's curves come from when they are not the part's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkContext {
    /// The assembly's document id, as text.
    pub assembly: String,
    /// The assembly's name when the curves were last read.
    pub assembly_name: String,
    /// This part's own occurrence in the assembly, whose frame the curves are in.
    pub own: String,
    /// The component, by its occurrence path in the assembly; the assembly's own path for
    /// one of its axes.
    pub component: String,
    /// The component's name in the assembly tree when the curves were last read.
    pub component_name: String,
    /// The component's document id, as text. Empty for the assembly's own geometry.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub document: String,
    /// What finds the edge or face by what it is when its name no longer does, as the
    /// part model wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find: Option<serde_json::Value>,
    /// The curves as last read, in this part's frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<Curve3>,
    /// The points as last read, in this part's frame. Their entities follow the curves'.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<Vec3>,
    /// Why the last update could not follow the source. The curves stay as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
}

/// Entities of the sketch that follow one edge or face of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelLink {
    /// The entities the projection made, in the order the source gives its curves.
    pub entities: Vec<EntityId>,
    /// What is projected.
    pub kind: ModelLinkKind,
    /// The persistent name of the edge or face, as the part model wrote it. The sketch
    /// keeps it as written and never reads it.
    pub reference: serde_json::Value,
    /// What the source was called when the link was made, for messages.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The entities are there for relations and dimensions to name, not as drawn geometry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attachment: bool,
    /// The assembly the source is in, when it is not this part's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<LinkContext>>,
    /// Why the last rebuild could not follow the source, when it could not. The entities
    /// then keep the shape and place they last had. Never saved.
    #[serde(skip)]
    pub missing: Option<String>,
}

impl Sketch {
    /// The link that moves `id`, if the entity follows the part.
    pub fn link_of(&self, id: EntityId) -> Option<&ModelLink> {
        self.links.iter().find(|l| l.entities.contains(&id))
    }

    /// True when `id` follows the part.
    pub fn is_linked(&self, id: EntityId) -> bool {
        self.link_of(id).is_some()
    }

    /// Whether `id` is an edge or a corner of the part that only relations name.
    pub fn is_attachment(&self, id: EntityId) -> bool {
        self.link_of(id).is_some_and(|l| l.attachment)
    }

    /// Whether nothing in the sketch can move what `kind` names: the origin, and what follows
    /// the part. A size of such things measures; it cannot drive them.
    pub fn is_held(&self, kind: &ConstraintKind) -> bool {
        let named = Constraint { id: 0, kind: kind.clone() }.entities();
        !named.is_empty() && named.into_iter().all(|id| id == ORIGIN || self.is_linked(id))
    }

    /// The edges and corners of the part that only relations name.
    pub fn attachments(&self) -> impl Iterator<Item = &Entity> {
        self.links.iter().filter(|l| l.attachment).flat_map(|l| &l.entities).filter_map(|id| self.entity(*id))
    }

    /// The entity that stands for `link`'s source, lying at `kind`: the one the sketch has
    /// already, projected or attached, or a new attachment.
    pub fn attach(&mut self, kind: EntityKind, link: ModelLink) -> EntityId {
        let same = |l: &&ModelLink| l.context.is_none() && l.kind == link.kind && l.reference == link.reference;
        if let Some(id) = self.links.iter().find(same).and_then(|l| l.entities.first()) {
            return *id;
        }
        let id = self.add(kind, true);
        self.links.push(ModelLink { entities: vec![id], attachment: true, ..link });
        id
    }

    /// Lets go of the edges and corners of the part that no relation or dimension names.
    pub fn drop_unused_attachments(&mut self) {
        if !self.links.iter().any(|l| l.attachment) {
            return;
        }
        let named: Vec<EntityId> = self.constraints.iter().flat_map(Constraint::entities).collect();
        let unused: Vec<EntityId> = self.attachments().map(|e| e.id).filter(|id| !named.contains(id)).collect();
        self.entities.retain(|e| !unused.contains(&e.id));
        for link in &mut self.links {
            link.entities.retain(|id| !unused.contains(id));
        }
        self.links.retain(|l| !l.entities.is_empty());
    }

    /// Whether a relation or dimension names an edge or corner the part no longer has. It
    /// holds to where that last was.
    pub fn lost_its_source(&self, c: &Constraint) -> bool {
        self.links.iter().any(|l| l.missing.is_some()) && {
            c.entities().iter().any(|id| self.link_of(*id).is_some_and(|l| l.missing.is_some()))
        }
    }

    /// Makes `id` ordinary geometry where it lies now. A link left with no entities goes.
    pub fn unlink(&mut self, id: EntityId) {
        for link in &mut self.links {
            link.entities.retain(|e| *e != id);
        }
        self.links.retain(|l| !l.entities.is_empty());
    }

    /// Cuts links with `cut` and leaves every curve where `shown`, this sketch solved with
    /// them, has it. A link outweighs a dimension or relation it contradicts, which would pull
    /// the freed curve away at the next solve: such a dimension then measures instead of
    /// driving, and such a relation goes.
    pub fn release(&mut self, shown: &Sketch, cut: impl FnOnce(&mut Sketch)) {
        cut(self);
        let held: Vec<EntityId> = self.links.iter().flat_map(|l| l.entities.iter().copied()).collect();
        for e in self.entities.iter_mut().filter(|e| !held.contains(&e.id)) {
            if let Some(at) = shown.entity(e.id) {
                e.kind = at.kind.clone();
            }
        }
        if self.stays_as(shown) {
            return;
        }
        let SolveStatus::OverDefined { conflicting } = &shown.status else { return };
        for id in conflicting {
            if let Some(c) = self.constraint_mut(*id)
                && let Some(measured) = c.kind.as_reference()
            {
                c.kind = measured;
                if self.stays_as(shown) {
                    return;
                }
            }
        }
        self.constraints.retain(|c| c.is_reference() || !conflicting.contains(&c.id));
        self.stays_as(shown);
    }

    /// Whether solving this sketch leaves it as `shown`. Takes the solver's verdict, never the
    /// positions it found.
    fn stays_as(&mut self, shown: &Sketch) -> bool {
        let mut solved = self.clone();
        crate::solve::solve(&mut solved, None, true);
        let stays = solved.entities.iter().all(|e| shown.entity(e.id).is_none_or(|s| within(&e.kind, &s.kind)));
        (self.status, self.free) = (solved.status, solved.free);
        stays
    }

    /// Links whose source the last rebuild could not find.
    pub fn missing_links(&self) -> impl Iterator<Item = &ModelLink> {
        self.links.iter().filter(|l| l.missing.is_some())
    }
}

/// How far, in millimetres, a solve may move a curve that is left where it was.
const STAYS: f64 = 1e-6;

/// Whether two curves of the same entity lie within [`STAYS`] of each other.
fn within(a: &EntityKind, b: &EntityKind) -> bool {
    let [a, b] = [a, b].map(|kind| crate::Entity { id: 0, kind: kind.clone(), construction: false });
    a.point_count() == b.point_count()
        && (0..a.point_count()).all(|i| matches!((a.point(i), b.point(i)), (Some(p), Some(q)) if p.dist(q) <= STAYS))
        && match (a.radius(), b.radius()) {
            (Some(p), Some(q)) => (p - q).abs() <= STAYS,
            (p, q) => p.is_some() == q.is_some(),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DistanceKind, P2, PointRef};

    #[test]
    fn deleting_a_linked_entity_drops_an_emptied_link() {
        let mut s = Sketch::new();
        let a = s.add(EntityKind::Line { a: P2::ZERO, b: P2::new(5.0, 0.0) }, false);
        let b = s.add(EntityKind::Line { a: P2::new(5.0, 0.0), b: P2::new(5.0, 5.0) }, false);
        s.links.push(ModelLink {
            entities: vec![a, b],
            kind: ModelLinkKind::Silhouette,
            reference: serde_json::Value::Null,
            label: String::new(),
            attachment: false,
            context: None,
            missing: None,
        });
        s.remove_entity(a);
        assert_eq!(s.links[0].entities, [b]);
        s.unlink(b);
        assert!(s.links.is_empty() && !s.is_linked(b));
    }

    #[test]
    fn an_edge_kept_for_relations_is_not_drawn_and_goes_with_the_last_of_them() {
        let mut s = Sketch::new();
        let line = s.add(EntityKind::Line { a: P2::new(1.0, 2.0), b: P2::new(5.0, 9.0) }, false);
        let source = |name: &str| ModelLink {
            entities: Vec::new(),
            kind: ModelLinkKind::Edge,
            reference: name.into(),
            label: String::new(),
            attachment: false,
            context: None,
            missing: None,
        };
        let at = EntityKind::Line { a: P2::ZERO, b: P2::new(0.0, 10.0) };
        let edge = s.attach(at.clone(), source("left"));
        assert_eq!(s.attach(at.clone(), source("left")), edge, "one entity for one edge");
        let other = s.attach(at, source("right"));
        let on = s.constrain(ConstraintKind::PointOn { point: PointRef::new(line, 0), entity: edge });
        s.drop_unused_attachments();
        assert!(s.entity(other).is_none() && s.is_attachment(edge));
        assert_eq!(s.drawn().map(|e| e.id).collect::<Vec<_>>(), [line], "the edge is not part of the drawing");
        crate::solve::solve(&mut s, None, true);
        assert!(s.point(PointRef::new(line, 0)).unwrap().u.abs() < 1e-9, "the line's end is on the edge");
        s.remove_constraint(on);
        s.drop_unused_attachments();
        assert!(s.links.is_empty() && s.entity(edge).is_none());
    }

    /// The part sets such a size, in a sketch with nothing drawn too: a value of another size
    /// is a conflict and never shows as if it held.
    #[test]
    fn a_size_of_the_part_measures_and_cannot_drive() {
        let mut s = Sketch::new();
        let source = ModelLink {
            entities: Vec::new(),
            kind: ModelLinkKind::Edge,
            reference: "side".into(),
            label: String::new(),
            attachment: false,
            context: None,
            missing: None,
        };
        let edge = s.attach(EntityKind::Line { a: P2::new(4.0, 0.0), b: P2::new(4.0, 30.0) }, source);
        let (a, b, kind) = (PointRef::new(edge, 0), PointRef::new(edge, 1), DistanceKind::Aligned);
        let size = |value| ConstraintKind::Distance { a, b, kind, value, label: P2::ZERO };
        assert!(s.is_held(&size(30.0)));
        assert!(s.is_held(&ConstraintKind::Distance { a, b: PointRef::ORIGIN, kind, value: 4.0, label: P2::ZERO }));
        let id = s.constrain(size(45.0));
        crate::solve::solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::OverDefined { conflicting: vec![id] });
        s.set_dimension_reference(id, true).unwrap();
        assert_eq!(s.constraint(id).unwrap().display_value(&s), Some(30.0));
        assert_eq!(s.status, SolveStatus::Empty);
        assert!(s.set_dimension_reference(id, false).unwrap_err().contains("The part sets"));
    }
}
