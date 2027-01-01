//! SolidDraft assemblies.
//!
//! An assembly places parts and other assemblies. They stay separate files: the
//! assembly references each by id with a pinned revision, and keeps display copies of
//! what it shows so it opens without them. The crate holds:
//!
//! - **The schema** ([`schema`]): sources, components with stable ids and rigid f64
//!   placements, patterns stored as generators, sparse overrides by occurrence path,
//!   and a reserved list of display states.
//! - **Configurations and exploded views** ([`configuration`]): named states of the
//!   assembly, and steps that move occurrences apart for display.
//! - **Mates** ([`mates`]): driven relationships between components, solved from proven
//!   plane equations through one transaction.
//! - **The timeline** ([`timeline`]): mates driven, explode steps played and the viewer moved
//!   over time, and where they all are at any time of it.
//! - **Interference** ([`interference`]): Interference Detection and Clearance
//!   Verification between placed parts, proven on certified meshes.
//! - **Fasteners** ([`fasteners`]): the standard screw for each picked hole, and putting
//!   them in, mated.
//! - **Reports**: the bill of materials ([`bom`]) and the mass properties of the whole
//!   assembly ([`mass`]).
//! - **Paths** ([`path`]): component, pattern and source ids, and occurrence paths made
//!   of them, never of names.
//! - **The file** ([`file`]): `.dwasm` in the document envelope, `placements.bin` for
//!   large assemblies ([`bulk`]), and `cache/refs` display copies ([`mesh`]).
//! - **The definition store** ([`store`]): one entry per document, configuration and
//!   revision, with its loading state.
//! - **The occurrence table** ([`occurrence`]): one row per placed part or
//!   sub-assembly, flat, with f64 world placements, bounds and flags.
//! - **Loading** ([`load`]): structure first, display meshes and reference freshness
//!   in the background, with fallbacks when a copy is missing ([`source`]).
//! - **The open document** ([`document`]): edits with undo, Rebuild of pinned
//!   references, saving with display copies, and exact bodies on demand.
//! - **The scene** ([`scene`]): instances grouped by definition for instanced draws,
//!   and what an id-buffer texel names.
//! - **The hierarchy** ([`bvh`]): boxes over occurrences for rays, regions and the
//!   camera's view.
//! - **Sub-assemblies** ([`subassembly`]): forming chosen parts into a new assembly file
//!   that keeps their references, mates and freedoms.
//! - **Part operations** ([`part_ops`]): Replace, mirror and pattern components, and
//!   opposite-hand files that follow their sources.
//! - **Surfaces** ([`surface`]): the materials and textures of an imported mesh.
//! - **Mesh reference bodies** ([`reference_mesh`]): imported meshes an assembly places
//!   and shows, with no exact solid (`.dwmsh`).
//!
//! The schema is documented in `docs/assemblies.md`.

mod binary;
pub mod bom;
pub mod bulk;
pub mod bvh;
pub mod configuration;
mod configure;
pub mod cuts;
pub mod document;
pub mod fasteners;
pub mod file;
pub mod interference;
pub mod load;
pub mod mass;
pub mod mates;
mod measure;
pub mod members;
pub mod mesh;
pub mod occurrence;
pub mod pack;
pub mod part_ops;
pub mod path;
pub mod placement;
pub mod reference_mesh;
pub mod scene;
pub mod schema;
pub mod simulation;
pub mod solids;
pub mod source;
pub mod step;
pub mod store;
pub mod subassembly;
pub mod surface;
pub mod timeline;
mod worked_out;

pub use binary::BinaryError;
pub use bom::{Bom, BomLine, BomView};
pub use configuration::{ComponentState, ConfigState, Configuration, Configurations, ExplodeStep, MateState, Shows};
pub use configure::{PlacedOccurrence, Reconfigured, component_path};
pub use cuts::files::HeldChange;
pub use cuts::parts::{PartsWrite, SharedPart, SharedParts, WritePlan};
pub use cuts::shape::{CutPartState, CutRole, Reached};
pub use cuts::{
    AssemblyCut, CutInto, CutKind, CutProfile, CutScope, CutStart, LastHole, NewCut, RoundEdge, StartFace, WrittenPart,
    hole_sizes,
};
pub use document::{
    AssemblyDocument, AssemblySnapshot, Changes, EditError, ExactInput, LookedBelow, Opening, RebuildReport, RefChange,
    Selection, ShownConfiguration, SourceReport, look_below,
};
pub use file::{AssemblyPackage, CopyReader, FileError, RefCopy, TruthEntries};
pub use interference::{
    AssemblyCheck, AssemblyChecked, CLASH_MM, CheckCode, CheckProgress, CheckRefusal, CheckReport, CheckRequest,
    CheckScope, CheckStage, CheckedPart, ClearanceOutcome, Contact, DistanceBounds, FacePair, HoleAlignmentReport,
    HoleAlignmentRequest, HoleAxis, HoleOutcome, HolePair, MotionClash, MotionClashes, Outcome, PairResult,
    SkippedPart, left_out,
};
pub use load::{LoadError, LoadEvent, OpenOptions};
pub use mass::{MassReport, NamedPart, PartMass};
pub use mates::controller::DrivableMate;
pub use mates::{
    Aim, Alignment, BoundedProof, ControllerPosition, EndView, EndpointSelector, Entity, FaceEndpoint, FaceSelector,
    FreeMotion, Freedom, GeneratorChoice, Mate, MateEdit, MateEntry, MateId, MateRefusal, MateValue, Mechanism,
    PartEndpoint, PartPlane, PathOptions, PlaneMeasurement, PlaneProof, ProofIdentity, Pull, Pulls, RefusalCode,
    SlotConstraint, SlotInput, SolverState, SolverStatus, Steer, StoredPiece, StoredSpline, StoredSupport, StoredTurn,
    SupportProof, WidthConstraint, WidthInput, controller_values,
};
pub use mates::{Kinematics, Motion, Relative, SlideCoupling, Stop, mate_axis};
pub use mates::{PairMate, PickKind, Reach, Reference, flips, mates_for, nearest_alignment, sided};
pub use members::{HeldMember, MemberFiles};
pub use mesh::{DisplayMesh, MeshBounds, MeshFace, SharedMesh};
pub use occurrence::{Counts, Flags, OccurrenceIndex, OccurrenceTable};
pub use pack::{
    Folders, HeldFiles, Pack, PackError, PackReport, PackRequest, PackSource, PackedFile, gather, pack_and_go, pack_zip,
};
pub use part_ops::{
    DiskFiles, FollowSource, Hand, MirrorAxis, MirrorChoice, MirrorPlane, Mirrored, PlannedCopy, Publish, Replaced,
    TurnedInside, mirrored_placement,
};
pub use path::{ComponentId, OccurrencePath, PatternId, SourceId, Step};
pub use placement::{Aabb, Placement};
pub use scene::{Draw, Instance, Light, LitFace, Picked, Scene};
pub use schema::{
    Assembly, AssemblyDisplay, AssemblyPmi, AssemblyPmiItem, Component, Direction, OccurrenceAppearance,
    OppositeAssembly, Override, Pattern, PatternRule, Source, Units,
};
pub use schema::{CollisionChoice, CollisionShape};
pub use simulation::{SimExtra, SimJoint, SimLink, SimRef, Simulation};
pub use solids::{
    PlacedSolids, SolidJob, SolidLook, SolidPart, SolidPlan, SolidReport, SolidsWanted, StepSolid, fitting_distance,
    millimetres, solid_from_step, solids_from_mesh,
};
pub use source::{DisplaySource, FileSource, KernelSource};
pub use step::{BuiltPart, StepDocuments, StepImport, StepPlan, StepWritten, build_part, part_copy, write_step};
pub use store::{Definition, DefinitionIndex, DefinitionKey, DefinitionStore, Freshness, LoadState};
pub use subassembly::{FormCode, FormPlan, FormRefusal, FormRequest, FormStatus, Formed, Migration};
pub use timeline::beside::{MotionBasis, MotionSolved};
pub use timeline::{CameraKey, ExplodeSpan, Moment, MotionKey, MotionTrack, Timeline, TimelineEdit};
pub use worked_out::{Unsettled, WorkedOut};

pub use interference::motion::{
    MotionAnswer, MotionFace, MotionHost, MotionReply, MotionReport, MotionRig, MotionTask,
};
