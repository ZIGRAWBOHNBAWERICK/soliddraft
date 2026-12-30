//! The SolidDraft part document.
//!
//! A part is an ordered list of [`Feature`]s: sketches, extrusions that add or cut
//! material, fillets and chamfers. The document stores only their definitions and
//! rebuilds them through the app-owned [`Kernel`](soliddraft_kernel_api::Kernel) trait,
//! so it works on any backend.
//!
//! - **Commands.** Every change is a [`Command`] run by [`Document::execute`], one undo
//!   entry each; [`Document::undo`] and [`Document::redo`] walk the stack. The ribbon,
//!   the assistant and scripts all go through the same commands.
//! - **Rebuild.** A command rebuilds only from the first feature it changed, and every
//!   feature build is kept by its exact inputs (see [`rebuild`]), so a rename builds
//!   nothing and undo, redo or a value put back reuse the earlier bodies. Suppressed
//!   features and features below the rollback bar pass the body through unchanged.
//! - **Persistent references.** Features name faces and edges by origin, never by kernel
//!   id (see [`reference`]). A reference that no longer resolves to exactly one matching
//!   entity stops its feature with [`FeatureStatus::RepairNeeded`] instead of guessing.
//! - **Materials and appearances.** A part's material and the appearances of the part,
//!   its features' faces and single faces, each scoped to configurations, with copies
//!   of what they use (see [`materials`]). Mass comes from the material's density.
//! - **Manufacturing information.** Datums, dimensions with limits, geometric
//!   tolerances and surface textures on persistently named faces, and the part's
//!   notes (see [`pmi`]). A dimension's size is measured on the body, never stored.
//! - **Files.** [`Document::save`] and [`Document::open`] read and write the versioned
//!   native format (see [`file`]); a saved file round-trips exactly. What the user shows
//!   and hides travels with the part, outside its truth (see [`view`]).
//!
//! Units are millimetres and degrees.

mod blend_reach;
mod carry;
mod command;
pub mod configs;
pub mod context;
mod derived;
pub mod display;
mod document;
mod evaluate;
mod exact;
mod feature;
pub mod file;
mod form;
mod hole_faces;
pub mod hole_stack;
pub mod hole_wizard;
pub mod import_record;
mod inputs;
pub mod interview;
pub mod materials;
mod opposite;
pub mod pairing;
pub mod params;
pub mod plastic;
pub mod pmi;
pub mod query;
pub mod rebuild;
pub mod reference;
pub mod repeats;
mod script;
pub mod sheet_metal;
mod sketch_links;
pub mod slot;
mod source;
mod thin;
pub mod thread;
mod tilted_start;
pub mod tracked;
mod value_expr;
pub mod values;
pub mod view;

/// Why a part of several bodies cannot be put in one file or drawing: `done` is what the user
/// asked for, as in "exported" or "drawn".
pub fn one_body(done: &str, instead: &str) -> String {
    soliddraft_kernel_api::cannot(format!("Only one body can be {done} at a time and this part has several"), instead)
}

pub use blend_reach::builds_at;
pub use command::{Command, CommandError, Executed};
pub use context::{AssemblyDatum, ContextFace};
pub use document::{
    AT_LIMIT_FACE, AT_START_FACE, BLENDS_MEET, BuiltSketch, Document, FITS_BETWEEN, FaceLabel, FeatureStatus,
    RUNS_INTO, feature_of_tag,
};
pub use evaluate::{plane_on_face, shell_refusal};
pub use feature::with_feature_names;
pub use feature::{
    BlendFeature, BuiltinShape, Contour, DatumAxis, DatumPlane, DirectFaceFeature, DirectFaceOperation, DraftFeature,
    EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, ExtrudeStart, Feature, FeatureId, FeatureKind, FieldGrade,
    GyroidFeature, HoleFeature, ImportStepFeature, InheritedName, LatticeFeature, LoftFeature, LoftProfile,
    MirrorFeature, OffsetFeature, PatternFeature, PatternRow, PatternSpec, PlaneRef, ProfileSource, PullRef,
    RevolveFeature, ScanFeature, ShapeEdit, ShellFeature, ShellOpenings, SketchFeature, SketchPlane, SweepFeature,
    ThickenFeature, ThinFeature, ThinSide, WrapFeature, sha256_hex,
};
pub use file::{FileError, StepHead};
pub use form::FormFeature;
pub use materials::{
    AppearanceAssignment, AppearanceTable, AppearanceTarget, LostAppearance, MassError, MaterialAssignment,
    PartDisplay, PartMaterials,
};
pub use opposite::OppositeHand;
pub use reference::{
    Candidate, EdgeFingerprint, EdgePiece, EdgeRef, FaceFingerprint, FaceRef, Generator, NamedFace, NamingError,
    ReferenceSlot, RepairNeeded, RepairReason, SourceFace, SourceFaces, VertexPiece, VertexRef, face_refs,
};
pub use script::{Contents, Due, Outcome, PartScript, START_OVER, ScriptCall, Settled, WholePart};
pub use sketch_links::{LinkSource, place_link, project_context, project_curve, project_point};
pub use soliddraft_document::StatedName;
pub use source::{SourceBytes, Sources, by_hash, read_kept};
pub use thread::ShaftThread;
pub use value_expr::{
    Expression, FORMULA_FUNCTIONS, ValueTable, formula_error_code, names as expression_names, typed_number,
};

/// The sketch types features are built from.
pub use soliddraft_sketch as sketch;
