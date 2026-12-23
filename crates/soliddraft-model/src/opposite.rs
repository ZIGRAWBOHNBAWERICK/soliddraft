//! Opposite-hand parts: a part that is the mirror image of another and follows it.
//!
//! The opposite hand is its own part file. It holds the source's features followed by one
//! Mirror feature per body, and a record of where it came from. When the source changes,
//! the file is made again from it; a part the user has edited since is left alone.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use soliddraft_document::{ContentHash, DocumentId};
use soliddraft_kernel_api::Kernel;

use crate::feature::{DatumPlane, Feature, FeatureId, FeatureKind, MirrorFeature, PlaneRef};
use crate::{Document, FeatureStatus};

/// The ids of the Mirror features, far above any the source has used, so the mirrored
/// faces keep their names while the source gains features.
const MIRROR_IDS: u32 = 1 << 30;

/// What a part records of the part it is the opposite hand of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OppositeHand {
    /// The source part.
    pub document: DocumentId,
    /// Where it was, relative to this part's folder.
    pub path: String,
    /// The source's revision this part was made from.
    pub revision: ContentHash,
    /// This part's own revision as it was made, without this record. A different one now
    /// means the part has edits of its own.
    pub generated: ContentHash,
}

impl Document {
    /// What this part is the opposite hand of, if it is one.
    pub fn opposite_of(&self) -> Option<&OppositeHand> {
        self.opposite_of.as_ref()
    }

    /// Whether this opposite-hand part holds anything its source did not give it.
    pub fn edited_since_made(&self) -> bool {
        self.opposite_of.as_ref().is_some_and(|o| o.generated != self.unrecorded_hash())
    }

    fn unrecorded_hash(&self) -> ContentHash {
        let mut truth = self.truth();
        if let Some(map) = truth.as_object_mut() {
            map.remove("opposite_of");
            map.remove("format");
        }
        soliddraft_document::manifest::semantic_hash(soliddraft_document::DocKind::Part, &truth)
    }

    /// The opposite hand of the part in `source`, a part file's bytes: its features
    /// mirrored across the Right plane, under `id` (a new one when `None`). `path` is
    /// where the source is, as seen from the new part's folder. Refused when the part has
    /// no body, or a body that cannot be mirrored.
    pub fn opposite_hand(
        source: &[u8],
        kernel: Arc<dyn Kernel>,
        path: impl Into<String>,
        id: Option<DocumentId>,
    ) -> Result<Document, String> {
        let mut doc = Document::from_bytes(source, kernel).map_err(|e| e.to_string())?;
        let (document, revision) = (doc.id, doc.semantic_hash());
        // What is below the rollback bar is not part of the shape the source shows.
        if let Some(bar) = doc.rollback.take()
            && let Some(at) = doc.features.iter().position(|f| f.id == bar)
        {
            doc.features.truncate(at);
        }
        doc.held_rollback = None;
        let bodies: Vec<u32> = doc.live_bodies().into_iter().map(|(body, _)| body).collect();
        if bodies.is_empty() {
            return Err("the part has no body to mirror".into());
        }
        for (i, body) in bodies.iter().enumerate() {
            doc.features.push(Feature {
                body: *body,
                id: FeatureId(MIRROR_IDS + body),
                name: format!("Opposite hand{}", if i == 0 { String::new() } else { format!(" {}", i + 1) }),
                kind: FeatureKind::Mirror(MirrorFeature {
                    plane: PlaneRef::Datum { datum: DatumPlane::Right, offset: 0.0 },
                    keep_original: false,
                }),
                suppressed: false,
                via_assistant: false,
            });
        }
        doc.next_id = doc.next_id.max(MIRROR_IDS + bodies.iter().max().map_or(0, |b| b + 1));
        // Manufacturing information names the faces as they were before the mirror.
        doc.pmi = Default::default();
        doc.id = id.unwrap_or_else(DocumentId::new);
        doc.undo.clear();
        doc.redo.clear();
        doc.dirty = 0;
        doc.rebuild();
        for body in &bodies {
            let mirror = FeatureId(MIRROR_IDS + body);
            match doc.status(mirror) {
                Some(FeatureStatus::Ok) => {}
                Some(FeatureStatus::Failed(why)) => return Err(why.clone()),
                _ => return Err("this part's shape cannot be mirrored".into()),
            }
        }
        let generated = doc.unrecorded_hash();
        doc.opposite_of = Some(OppositeHand { document, path: path.into(), revision, generated });
        Ok(doc)
    }
}
