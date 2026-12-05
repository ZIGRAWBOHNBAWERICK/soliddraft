//! Curves that follow the part: model edges and curved-face outlines projected onto the
//! sketch plane, as SOLIDWORKS's Convert Entities and Silhouette Edges make them.
//!
//! The sketch keeps which entities each projection made and the persistent name of its
//! source as the part model wrote it. The model reads the name on every rebuild, finds
//! the edge or face again and moves the entities to its new projection. The solver holds
//! linked entities where the model put them, so geometry joined to them follows the part.

use crate::{EntityId, Sketch};
use serde::{Deserialize, Serialize};

/// What a link projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLinkKind {
    /// One edge of the part.
    Edge,
    /// The outline of one curved face, seen along the sketch's normal.
    Silhouette,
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

    /// Makes `id` ordinary geometry where it lies now. A link left with no entities goes.
    pub fn unlink(&mut self, id: EntityId) {
        for link in &mut self.links {
            link.entities.retain(|e| *e != id);
        }
        self.links.retain(|l| !l.entities.is_empty());
    }

    /// Links whose source the last rebuild could not find.
    pub fn missing_links(&self) -> impl Iterator<Item = &ModelLink> {
        self.links.iter().filter(|l| l.missing.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EntityKind, P2};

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
            missing: None,
        });
        s.remove_entity(a);
        assert_eq!(s.links[0].entities, [b]);
        s.unlink(b);
        assert!(s.links.is_empty() && !s.is_linked(b));
    }
}
