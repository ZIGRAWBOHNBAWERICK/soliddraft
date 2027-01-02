//! What the app asks of the kernel to import a STEP, IGES or mesh file, and what it gets back.
//!
//! The source bytes are immutable and addressed by their sha256. A body is derived from the source
//! alone, and never written over it. Numbers are decimal strings in millimetres.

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

/// The file an import record was made for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairSource {
    /// The file name as imported.
    pub name: String,
    /// The sha256 of the file bytes, in lowercase hex.
    pub sha256: String,
}

/// The hash of the repaired copy of a file.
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

/// The record of one import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairRecord {
    /// The versioned record format, or the one of a mesh.
    pub format: String,
    /// The source file.
    pub source: RepairSource,
    /// The repaired copy, where one was made of an IGES file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derivative: Option<RepairDerivative>,
    /// The repaired faces' deviations from the source.
    #[serde(default)]
    pub face_tolerances: Vec<FaceTolerance>,
    /// Kernel admission controls and evidence for a tolerant STEP import. It describes
    /// this reading of the file and is never saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerant: Option<SharedJson>,
    /// The IGES repair route's record, with the trim gaps and movements it measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iges_repair: Option<serde_json::Value>,
}

impl RepairRecord {
    /// The largest distance, in millimetres, a repair may have moved a face. `None` without a
    /// repair that moved one.
    pub fn largest_movement_mm(&self) -> Option<f64> {
        let faces = self.face_tolerances.iter().map(|f| &f.deviation_upper_mm);
        faces.filter_map(|mm| mm.parse().ok()).filter(|mm| *mm > 0.0).reduce(f64::max)
    }

    /// Whether the import had to repair anything to close the body.
    pub fn was_repaired(&self) -> bool {
        self.largest_repair_mm().is_some()
            || self.derivative.is_some()
            || self.iges_repair.as_ref().is_some_and(|record| {
                record["components"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| part["outcome"].as_str() == Some("repaired")))
            })
    }

    /// The largest distance, in millimetres, any repair moved geometry or closed a trim gap.
    pub fn largest_repair_mm(&self) -> Option<f64> {
        let mut largest = self.largest_movement_mm();
        let Some(record) = &self.iges_repair else { return largest };
        let mut any = |mm: &serde_json::Value| {
            if let Some(mm) = mm.as_str().and_then(|text| text.parse::<f64>().ok()).filter(|mm| *mm > 0.0) {
                largest = Some(largest.map_or(mm, |have| have.max(mm)));
            }
        };
        for part in record["components"].as_array().into_iter().flatten() {
            for moved in part["movements"].as_array().into_iter().flatten() {
                any(&moved["displacement_upper_mm"]);
            }
            for gap in part["gaps"].as_array().into_iter().flatten() {
                any(&gap["distance_upper_mm"]);
            }
        }
        largest
    }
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
    /// Whether the body was exact when its part was saved, so that it comes back the same.
    /// `None` for a new import. An exact body is proven where the file has it and moved after
    /// that; any other is read where `pose` puts it.
    pub was_exact: Option<bool>,
    /// Whether the user asked for the exact body, which may take long. A body that cannot be
    /// made exact is refused with the reason when it is new, and comes back as it was read when
    /// its part is opened again.
    pub prove: bool,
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
    /// Whether the body is not exact only because proving it takes longer than opening it.
    /// [`ImportStepRequest::prove`] asks for that.
    pub proof_left: bool,
}

/// What an import gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportStepResult {
    /// The solids that were built. Separate solids stay separate bodies.
    pub bodies: Vec<ImportedBody>,
    /// What the file is and what was measured of it.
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
    /// The new file's solid that has faces of the selected one and of no other, when the import
    /// selects one.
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
    /// Each import that selects a solid has its partner in the new file.
    Verified {
        /// The digest of the old file.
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
