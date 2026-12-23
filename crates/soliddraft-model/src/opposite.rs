//! Opposite-hand parts: a part that is the mirror image of another and follows it.
//!
//! The opposite hand is its own part file. It holds the source's features followed by one
//! Mirror feature per body, and a record of where it came from. When the source changes,
//! the file is made again from it; a part the user has edited since is left alone.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::Kernel;

use crate::configs::DEFAULT_ROW;
use crate::feature::{DatumPlane, Feature, FeatureId, FeatureKind, MirrorFeature, PlaneRef};
use crate::{Command, Document, FeatureStatus};

/// The ids of the Mirror features, far above any the source has used, so the mirrored
/// faces keep their names while the source gains features.
const MIRROR_IDS: u32 = 1 << 30;
/// How far apart the ids of an opposite hand and of its own opposite hand are.
const MIRROR_RANGE: u32 = 1 << 20;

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

/// The hash of a part's truth without the opposite-hand record.
pub(crate) fn unrecorded_hash(mut truth: Value) -> ContentHash {
    if let Some(map) = truth.as_object_mut() {
        map.remove("opposite_of");
        map.remove("format");
    }
    soliddraft_document::manifest::semantic_hash(DocKind::Part, &truth)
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
        unrecorded_hash(self.truth())
    }

    /// The opposite hand of the part in `source`, a part file's bytes: its features
    /// mirrored across the Right plane, under `id` (a new one when `None`). `path` is
    /// where the source is, as seen from the new part's folder. Every configuration of the
    /// part is mirrored, each with the bodies it has. Refused when the part has no body, or
    /// a body that cannot be mirrored.
    pub fn opposite_hand(
        source: &[u8],
        kernel: Arc<dyn Kernel>,
        path: impl Into<String>,
        id: Option<DocumentId>,
    ) -> Result<Document, String> {
        let said = |e: crate::CommandError| e.to_string();
        let mut doc = Document::from_bytes(source, kernel).map_err(|e| e.to_string())?;
        let (document, revision) = (doc.id, doc.semantic_hash());
        doc.id = id.unwrap_or_default();
        doc.opposite_of = None;
        doc.held_rollback = None;
        // What is below the rollback bar is not part of the shape the source shows.
        let below: Vec<FeatureId> = doc.features[doc.active_count()..].iter().map(|f| f.id).collect();
        for id in below.into_iter().rev() {
            doc.execute(Command::DeleteFeature { id }).map_err(said)?;
        }
        doc.rollback = None;
        let shown = doc.active_configuration().cloned().unwrap_or_else(|| ConfigurationId(DEFAULT_ROW.into()));
        let mut bodies: Vec<(ConfigurationId, String, BTreeSet<u32>)> = Vec::new();
        for (configuration, name) in doc.configuration_names() {
            doc.show_configuration(&configuration)?;
            let live = doc.live_bodies().into_iter().map(|(body, _)| body).collect();
            bodies.push((configuration, name, live));
        }
        doc.show_configuration(&shown)?;
        let all: BTreeSet<u32> = bodies.iter().flat_map(|(_, _, live)| live.iter().copied()).collect();
        if all.is_empty() {
            return Err("the part has no body to mirror".into());
        }
        let mut mirrors: Vec<(u32, FeatureId)> = Vec::new();
        for body in all {
            let id = doc.mirror_id(body);
            let taken = |name: &str| doc.features.iter().any(|f| f.name == name);
            let mut names =
                std::iter::once("Opposite hand".to_owned()).chain((2..).map(|n| format!("Opposite hand {n}")));
            let feature = Feature {
                body,
                id,
                name: names.find(|name| !taken(name)).expect("some name is free"),
                kind: FeatureKind::Mirror(MirrorFeature {
                    plane: PlaneRef::Datum { datum: DatumPlane::Right, offset: 0.0 },
                    keep_original: false,
                }),
                suppressed: false,
                via_assistant: false,
            };
            let position = doc.features.len();
            doc.execute(Command::InsertFeature { feature, position }).map_err(said)?;
            mirrors.push((body, id));
        }
        // A configuration without a body has nothing for that body's Mirror to work on.
        let default = bodies.first().map(|(_, _, live)| live.clone()).unwrap_or_default();
        for (_, name, live) in &bodies {
            for (body, id) in &mirrors {
                let off = !live.contains(body);
                if off != (name != DEFAULT_ROW && !default.contains(body)) {
                    let edit = crate::configs::Edit::Suppress {
                        configuration: name.clone(),
                        feature: *id,
                        suppressed: Some(off),
                    };
                    doc.execute(Command::EditParameters { edit }).map_err(said)?;
                }
            }
        }
        for (configuration, name, live) in &bodies {
            doc.show_configuration(configuration)?;
            let of = if bodies.len() > 1 { format!("configuration {name}: ") } else { String::new() };
            for (_, mirror) in mirrors.iter().filter(|(body, _)| live.contains(body)) {
                match doc.status(*mirror) {
                    Some(FeatureStatus::Ok) => {}
                    Some(FeatureStatus::Failed(why)) => return Err(format!("{of}{why}")),
                    _ => return Err(format!("{of}this part's shape cannot be mirrored")),
                }
            }
        }
        doc.show_configuration(&shown)?;
        // Manufacturing information names the faces as they were before the mirror.
        doc.pmi = Default::default();
        doc.undo.clear();
        doc.redo.clear();
        let generated = doc.unrecorded_hash();
        doc.opposite_of = Some(OppositeHand { document, path: path.into(), revision, generated });
        // A file that would not open again is never handed out.
        Document::from_part_json_unbuilt(&doc.part_json(), doc.kernel.clone()).map_err(|e| e.to_string())?;
        Ok(doc)
    }

    /// The id of the Mirror feature of `body`: the same while the source gains features. A
    /// source that is an opposite hand itself has the first range, so its own takes the next.
    fn mirror_id(&self, body: u32) -> FeatureId {
        let used: BTreeSet<u32> = self.features.iter().map(|f| f.id.0).collect();
        (0..)
            .map(|range| MIRROR_IDS + range * MIRROR_RANGE + body % MIRROR_RANGE)
            .find(|id| !used.contains(id))
            .map(FeatureId)
            .expect("some id is free")
    }
}
