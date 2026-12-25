//! Bounded repair of an imported STEP or IGES body: what the app asks of the kernel and what it
//! gets back, as the JSON shapes of `catallax-import-proposals/1` and
//! `catallax-import-repair/2`.
//!
//! The source bytes are immutable and addressed by their sha256. The repaired body is
//! derived from the source and the user's decisions; it is never written over the source.
//! Numbers are decimal strings in millimetres.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::OpResult;

/// The parser used for an immutable imported source, also saved with the feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    /// ISO 10303 Part 21. The default for saved imports without a format field.
    #[default]
    Step,
    /// IGES 5.3 manifold solids.
    Iges,
    /// Closed STL or OBJ triangles, in millimetres.
    Mesh,
}

impl ImportFormat {
    /// The source format as shown in the import dialog.
    pub fn label(self) -> &'static str {
        match self {
            Self::Step => "STEP",
            Self::Iges => "IGES",
            Self::Mesh => "mesh solid",
        }
    }

    /// Whether the legacy STEP default may be omitted from a saved feature.
    pub fn is_step(&self) -> bool {
        *self == Self::Step
    }
}

/// The format tag of a change record.
pub const REPAIR_FORMAT: &str = "catallax-import-repair/2";

/// The format tag of a proposal set.
pub const PROPOSALS_FORMAT: &str = "catallax-import-proposals/1";

/// The id of the question about gap `index` of the source with hash `sha256`. It is the
/// key of the saved decision.
pub fn question_id(sha256: &str, index: usize) -> String {
    let prefix: String = sha256.chars().take(12).collect();
    format!("repair:{prefix}:g{index}")
}

/// The gap index a question id names, when it is a question about the source with hash
/// `sha256`.
pub fn question_index(sha256: &str, question: &str) -> Option<usize> {
    let rest = question.strip_prefix("repair:")?;
    let (prefix, index) = rest.split_once(':')?;
    if prefix.chars().count() != 12 || !sha256.starts_with(prefix) {
        return None;
    }
    index.strip_prefix('g')?.parse().ok()
}

/// What the app does with a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// Within policy: applied and recorded without asking.
    Auto,
    /// Shown to the user, who accepts or declines.
    Ask,
}

/// A repair the kernel measured and classified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// Index within the set: `g0`, `g1`, ...
    pub id: String,
    /// The question id, from [`question_id`].
    pub question: String,
    /// The source entities involved, such as `#12`.
    pub entities: Vec<String>,
    /// `seam_close`, `planar_incidence`, `body_gap` or `opening`.
    pub kind: String,
    /// The certified lower bound of the gap, in millimetres.
    pub distance_min_mm: String,
    /// The certified upper bound of the gap, in millimetres.
    pub distance_max_mm: String,
    /// The movement the repair would be allowed, in millimetres.
    pub tolerance_mm: String,
    /// Whether it is applied or asked.
    pub disposition: Disposition,
    /// Why.
    pub reason: String,
}

/// Every measured proposal of one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalSet {
    /// The sha256 of the source bytes, in lowercase hex.
    pub source_sha256: String,
    /// The proposals, in index order.
    pub proposals: Vec<Proposal>,
}

/// The user's answer to one `ask` proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Apply the repair with at most this movement.
    Accept {
        /// The proposal id.
        id: String,
        /// The tolerance, at least the proposal's `distance_max_mm`.
        tolerance_mm: String,
        /// Who approved it.
        approver: String,
    },
    /// Leave the original geometry.
    Decline {
        /// The proposal id.
        id: String,
    },
}

/// How a change was approved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    /// Within the automatic cap.
    Automatic,
    /// The user accepted a proposal.
    User,
    /// The user declined a proposal.
    Declined,
}

/// A box in millimetres, as decimal strings: minimum corner then maximum corner.
pub type DecimalBounds = [[String; 3]; 2];

/// One entry of the change record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairChange {
    /// Index within the record, such as `g0`.
    pub id: String,
    /// The source entities affected.
    pub entities: Vec<String>,
    /// What was done.
    pub kind: String,
    /// The bounds of the affected entities before the change.
    pub bounds_before: DecimalBounds,
    /// The bounds after the change.
    pub bounds_after: DecimalBounds,
    /// The movement measured on the repaired result, in millimetres.
    pub max_movement_mm: String,
    /// The tolerance the change was held to, in millimetres.
    pub tolerance_mm: String,
    /// Why the change was made or asked about.
    pub reason: String,
    /// How it was approved.
    pub approval: Approval,
    /// Who approved it, for a user approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approver: Option<String>,
}

/// The source a change record was made for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairSource {
    /// The file name as imported.
    pub name: String,
    /// The sha256 of the file bytes, in lowercase hex.
    pub sha256: String,
}

/// The hash of a repaired derivative.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairDerivative {
    /// The sha256 of the derivative, in lowercase hex.
    pub sha256: String,
}

/// How far a repaired face lies from its source face, as exact decimal strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaceTolerance {
    /// The source solid.
    pub solid: String,
    /// The source face.
    pub face: String,
    /// Proven lower bound of the whole face's deviation, in millimetres.
    pub deviation_lower_mm: String,
    /// Proven upper bound of the whole face's deviation, in millimetres.
    pub deviation_upper_mm: String,
    /// The approved limit, in millimetres, apart from the deviation attained.
    pub approved_tolerance_mm: String,
    /// The conservative nearest-feature size squared, in square millimetres.
    pub feature_size_squared_mm2: String,
}

/// How an inconsistent planar source was made exactly incident.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanarRepairMethod {
    /// Keep shared vertices and refit planar carriers through their boundary wires.
    RefitPlanes,
    /// Keep carriers and project each shared vertex onto all its incident planes.
    SnapSharedVertices,
}

/// Source interpretation and complete face bounds for one planar incidence repair.
///
/// The source face is its vertex boundary projected onto its declared plane.
/// The measured discrepancy covers the supplied vertices and finite line-carrier
/// pieces separately from geometric deviation against that projected patch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIncidence {
    /// Source solid entity.
    pub solid: String,
    /// Source face entity.
    pub face: String,
    /// Candidate construction, selected deterministically for the solid.
    pub method: PlanarRepairMethod,
    /// Versioned source interpretation, always `projected_vertex_boundary/1`.
    pub source_definition: String,
    /// Lower bound on maximum source-to-projection correspondence displacement.
    pub source_discrepancy_lower_mm: String,
    /// Upper bound over the complete source fan and finite boundary pieces.
    pub source_discrepancy_upper_mm: String,
    /// Whole-face Hausdorff lower bound from the projected source to the result.
    pub geometric_deviation_lower_mm: String,
    /// Whole-face Hausdorff upper bound from the projected source to the result.
    pub geometric_deviation_upper_mm: String,
    /// Direct bound against source constraints, not a sum of the preceding bounds.
    pub source_to_result_upper_mm: String,
    /// Maximum movement of a supplied vertex, separate from face deviation.
    pub vertex_movement_upper_mm: String,
}

/// The change record of one import, including source cleanup certificates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairRecord {
    /// The versioned record format, including source cleanup or mesh admission.
    pub format: String,
    /// The source file.
    pub source: RepairSource,
    /// The repaired derivative, absent when every change was declined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derivative: Option<RepairDerivative>,
    /// Every change, in order.
    pub changes: Vec<RepairChange>,
    /// The repaired faces' deviations from the source.
    #[serde(default)]
    pub face_tolerances: Vec<FaceTolerance>,
    /// Whole-face bounds for repairs of inconsistent source definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_incidence: Vec<SourceIncidence>,
    /// Kernel admission controls and evidence for a tolerant STEP import. It describes
    /// this reading of the file and is never saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerant: Option<SharedJson>,
}

impl RepairRecord {
    /// The reader that made the body.
    pub fn route(&self) -> ImportRoute {
        if self.tolerant.is_some() { ImportRoute::Tolerant } else { ImportRoute::Exact }
    }

    /// The largest distance, in millimetres, the repairs may have moved the body. `None`
    /// without a repair that moved it.
    pub fn largest_movement_mm(&self) -> Option<f64> {
        let changes = self.changes.iter().filter(|c| c.approval != Approval::Declined).map(|c| &c.max_movement_mm);
        let faces = self.face_tolerances.iter().map(|f| &f.deviation_upper_mm);
        let sources = self.source_incidence.iter().map(|s| &s.source_to_result_upper_mm);
        changes.chain(faces).chain(sources).filter_map(|mm| mm.parse().ok()).filter(|mm| *mm > 0.0).reduce(f64::max)
    }
}

/// The reader that makes an imported body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportRoute {
    /// The whole file, exactly, with its repairs.
    #[default]
    Exact,
    /// Each body on its own, within a tolerance where it is not exact.
    Tolerant,
}

/// How a part from before `soliddraft-part/17` numbered a tolerant import's faces, where
/// it did not take their numbers from the file. Both follow the order the file lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarlierNumbering {
    /// In the file's order.
    Listed,
    /// By place in the file's order, sorted as text: 10 comes before 2.
    Text,
}

/// A face as an earlier part numbered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlierFace {
    /// The key the earlier part knew it by, when that can still be told.
    pub key: Option<String>,
    /// The face's number in the file.
    pub source: String,
}

/// A JSON value several records hold at once. A file's tolerant import evidence is the
/// same for each of its bodies and can be many megabytes, so they share one copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedJson(pub Arc<serde_json::Value>);

impl From<serde_json::Value> for SharedJson {
    fn from(value: serde_json::Value) -> Self {
        Self(Arc::new(value))
    }
}

impl std::ops::Deref for SharedJson {
    type Target = serde_json::Value;
    fn deref(&self) -> &serde_json::Value {
        &self.0
    }
}

impl Serialize for SharedJson {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SharedJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_json::Value::deserialize(deserializer).map(Self::from)
    }
}

/// How far from a feature the importer looks for another that might close a gap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportOptions {
    /// The search radius in millimetres, as a decimal string. It must be the same for
    /// the proposal and the import it is answered in.
    pub search_radius_mm: String,
}

impl Default for ImportOptions {
    fn default() -> ImportOptions {
        ImportOptions { search_radius_mm: "1".into() }
    }
}

/// Where an import puts its solid in the part: a turn about the origin, then a move. The numbers
/// are exact and kept as text, a decimal such as `0.5` or a fraction such as `1/3`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPose {
    /// The turn as a quaternion `[w, x, y, z]` of any length but zero.
    pub rotation: [String; 4],
    /// The move, in millimetres.
    pub translation: [String; 3],
}

/// What an import is asked to read.
#[derive(Clone, Copy, Debug)]
pub struct ImportStepRequest<'a> {
    /// One source entity key, bound to these exact source bytes.
    pub source_solid: Option<&'a str>,
    /// The file name, for messages and the change record.
    pub name: &'a str,
    /// The file bytes, unchanged.
    pub source: &'a [u8],
    /// The sha256 of `source`, in lowercase hex.
    pub sha256: &'a str,
    /// The options the proposals were made with.
    pub options: &'a ImportOptions,
    /// The answers saved so far.
    pub decisions: &'a [Decision],
    /// The reader that made this body when its part was saved, which is asked first.
    /// `None` for a new import.
    pub route: Option<ImportRoute>,
    /// Whether the body was exact when its part was saved. An exact body is proven where the
    /// file has it and moved after that; any other is read where `pose` puts it.
    pub was_exact: bool,
    /// How the saved part numbered the body's faces, when not by their numbers in the file.
    pub numbering: Option<EarlierNumbering>,
    /// Where the solid goes in the part. `None` leaves it where the file has it.
    pub pose: Option<&'a ImportPose>,
}

/// One solid of the file, built.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedBody {
    /// The solid's name in the file.
    pub name: String,
    /// The built body.
    pub result: OpResult,
    /// The largest tolerance of the body, or the furthest its repairs moved it, in
    /// millimetres. `None` for an exact body.
    pub tolerance_mm: Option<f64>,
    /// The faces in the order the request's `numbering` gave them. Empty when the request
    /// has none, or when that order cannot be told.
    pub earlier_faces: Vec<EarlierFace>,
}

/// What an import gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportStepResult {
    /// The solids that were built. Separate solids stay separate bodies.
    pub bodies: Vec<ImportedBody>,
    /// Solids not built because a gap in them was declined or is still unanswered.
    /// They are not imported until the gap is resolved.
    pub left_open: Vec<String>,
    /// The change record: automatic repairs, accepted repairs and declined proposals.
    pub record: RepairRecord,
}

/// A request to move every import of one file to new bytes in one transaction.
#[derive(Clone, Copy, Debug)]
pub struct FileReplacementRequest<'a> {
    /// What both files are: STEP, or a mesh.
    pub format: ImportFormat,
    /// The file every listed import reads now.
    pub old_source: &'a [u8],
    /// The sha256 of `old_source`, in lowercase hex.
    pub old_sha256: &'a str,
    /// The replacement file.
    pub new_source: &'a [u8],
    /// The sha256 of `new_source`, in lowercase hex.
    pub new_sha256: &'a str,
    /// The replacement's file name.
    pub new_name: &'a str,
    /// The source solid each import of the old file selects, in import order.
    pub source_solids: &'a [Option<String>],
}

/// What one import of the old file becomes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReplacedImport {
    /// The new file's solid with the same complete faces, when the import selects one.
    pub source_solid: Option<String>,
    /// Old face key to new face key, for each face whose complete definition matches
    /// exactly one face of the new file.
    pub faces: std::collections::BTreeMap<String, String>,
    /// Old face keys without one verified partner, with the reason.
    pub unresolved_faces: std::collections::BTreeMap<String, String>,
}

/// The outcome of a [`FileReplacementRequest`]. Nothing is built into the part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileReplacement {
    /// Each import's solid was verified and the whole file rebuilt.
    Verified {
        /// The digest of the old imports' canonical recipe the correspondence was made on.
        old_recipe_sha256: String,
        /// One entry for each request import, in order.
        imports: Vec<ReplacedImport>,
    },
    /// A selected solid has no verified partner; the part must not change.
    Unresolved {
        /// Why, in words the interface can show.
        reasons: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_question_ids_round_trip() {
        let sha = "1a602addaa4b534ef9427427d5231ba689a811a11159a5f9e7ebc17b3365c32b";
        assert_eq!(question_index(sha, "repair:1a602addaa4b:g0"), Some(0));
        assert_eq!(question_id(sha, 0), "repair:1a602addaa4b:g0");
        assert_eq!(question_index(sha, "repair:1:g0"), None);
        assert_eq!(question_index(sha, "repair:1a602addaa4b:0"), None);
    }
}
