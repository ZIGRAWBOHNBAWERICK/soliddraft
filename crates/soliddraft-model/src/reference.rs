//! Persistent references: naming faces and edges by where they came from.
//!
//! Kernel ids change on every rebuild, so a feature never stores one. It stores a name
//! made of the feature that generated the face, the part of that feature that made it
//! (its [`Generator`]: a cap, the side swept from a given sketch entity, the blend of a
//! given edge) and an ordinal among faces with the same generator. An edge is named by
//! the two faces it separates.
//!
//! The name stands for an origin. On each rebuild the generating feature says which
//! kernel origin (operation tag and role) each of its names stands for, and the kernel
//! reports every face's origins: the pieces of a split face all keep the origin, and a
//! face merged from several carries all of theirs. A name resolves to the faces that
//! carry its origin, so it survives renames, splits, merges and dimension edits without
//! following history or comparing geometry.
//!
//! The result is checked against a geometric fingerprint taken when the reference was
//! made: the surface or curve type must not change, and a planar face must still face
//! the same way. A face that had no named type then, in an import that another reader has
//! read since, may have the type its file states. Shared generator edges also require the
//! edge and both support faces to retain their recorded fingerprints. Other references use
//! position and size only to rank the candidates offered when a reference breaks.
//!
//! A reference that resolves to no entity, to several, or to one that fails the check
//! does not guess. The feature stops with a [`RepairNeeded`] that says which reference
//! broke, why, and which entities could replace it.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{
    CurveKind, EdgeId, EdgeInfo, FaceAccuracy, FaceCarrier, FaceId, FaceInfo, FaceRole, HolePart, Lookup, Origin,
    SurfaceKind, Topology, Vec3, VertexId,
};
use soliddraft_sketch::EntityId;

use crate::feature::FeatureId;

/// The part of a feature that made a face.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Generator {
    /// An extrusion's cap in the sketch plane.
    StartCap,
    /// An extrusion's cap at its far end.
    EndCap,
    /// A side swept from a sketch entity.
    Side {
        /// The sketch line, arc or circle.
        entity: EntityId,
        /// The saved path piece that carried it, when a sweep's path has several.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<Box<str>>,
    },
    /// A fillet or chamfer face.
    Blend {
        /// Index of the edge in the feature's edge list.
        edge: u32,
    },
    /// A face of a hole.
    Hole {
        /// Index of the hole in the feature's point list.
        placement: u32,
        /// Which face of the hole.
        part: HolePart,
    },
    /// A face of one stage of a stepped hole.
    HoleStage {
        /// Index of the hole in the feature's point list.
        placement: u32,
        /// Which stage.
        stage: crate::hole_stack::StageId,
        /// Which face of the stage.
        part: HolePart,
    },
    /// A face of a slot.
    Slot {
        /// Which face of the slot.
        part: crate::slot::SlotPart,
    },
    /// A face of a pattern's or mirror's copy. Faces of one copy are ranked by the
    /// names of the faces they copy.
    Copy {
        /// Which copy: 1 and up for a pattern, 1 for a mirror image.
        instance: u32,
    },
    /// Any other face a feature made.
    Other,
    /// A face from one immutable imported source. A face of a replacement file that is
    /// the verified partner of an earlier face keeps that face's name.
    Imported {
        /// Hash of the source that first named this face.
        sha256: Box<str>,
    },
    /// An inset wall of a shell, ranked by its source face name.
    ShellWall,
    /// A rounded face where a shell's wall turns round a concave edge, ranked by the
    /// names of the edge's faces. A shell makes it; it is not a fillet.
    ShellRound,
    /// A spherical face where a shell's wall turns round a concave vertex, ranked by
    /// the names of the vertex's faces.
    ShellCorner,
    /// An offset image of a face, ranked by its source face name.
    OffsetFace,
    /// A round where offset images meet at an edge.
    OffsetRound,
    /// A round where offset images meet at a vertex.
    OffsetCorner,
    /// A closing wall along a thickened face's boundary.
    ThickenRim,
    /// A profile end left exposed at a join inside a sweep path.
    PathJoin {
        /// The saved path piece at that join.
        path: Box<str>,
    },
    /// A wall of a thin extrusion, offset from a sketch curve. The curve's own side of
    /// the wall keeps the ordinary [`Generator::Side`] name.
    ThinWall {
        /// The sketch line, arc or circle the wall follows.
        entity: EntityId,
        /// The wall offset the second way, for a wall on both sides of the curve.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        second: bool,
    },
    /// A flat end closing an open thin wall, at the start or end of its chain.
    ThinEnd {
        /// The chain's first or last sketch curve.
        entity: EntityId,
        /// The end at the chain's last curve.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        last: bool,
    },
    /// A face a split leaves on its plane or sheet. Every piece of it answers to this
    /// one name.
    Cut,
    /// The smooth face of a freeform solid that follows one face of its cage.
    Form {
        /// The cage face's lasting number.
        face: u32,
    },
    /// A face of a sheet metal bend or edge flange.
    Sheet {
        /// Which face.
        part: crate::sheet_metal::SheetPart,
        /// Which of the feature's bends, from the start of a bent base flange.
        #[serde(default, skip_serializing_if = "is_zero")]
        index: u32,
    },
    /// A face of a rib, boss, lip or snap hook.
    Plastic {
        /// Which face.
        part: crate::plastic::PlasticPart,
        /// Which of the feature's bosses or hooks, or which side of a lip's outline.
        #[serde(default, skip_serializing_if = "is_zero")]
        index: u32,
    },
}

impl fmt::Display for Generator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Generator::StartCap => f.write_str("Start cap"),
            Generator::EndCap => f.write_str("End cap"),
            Generator::Side { entity, path: None } => write!(f, "Side of {entity}"),
            Generator::Side { entity, path: Some(path) } => write!(f, "Side of {entity} along {path}"),
            Generator::Blend { edge } => write!(f, "Blend of edge {}", edge + 1),
            Generator::Hole { placement, part } => write!(f, "Hole {} {}", placement + 1, part.label().to_lowercase()),
            Generator::HoleStage { placement, stage, part } => match (stage, part) {
                // A countersink stage names its cone already.
                (crate::hole_stack::StageId::Listed(_), HolePart::Countersink) => {
                    write!(f, "Hole {} {} cone", placement + 1, stage.label())
                }
                (_, HolePart::Countersink) => write!(f, "Hole {} {}", placement + 1, stage.label()),
                _ => write!(f, "Hole {} {} {}", placement + 1, stage.label(), part.label().to_lowercase()),
            },
            Generator::Slot { part } => write!(f, "Slot {}", part.label().to_lowercase()),
            Generator::Copy { instance } => write!(f, "Copy {} face", soliddraft_kernel_api::copy_label(*instance)),
            Generator::Form { face } => write!(f, "Face {face}"),
            Generator::Other | Generator::Imported { .. } => f.write_str("Face"),
            Generator::OffsetFace => f.write_str("Offset face"),
            Generator::OffsetRound => f.write_str("Offset round"),
            Generator::OffsetCorner => f.write_str("Offset corner"),
            Generator::ThickenRim => f.write_str("Thicken rim"),
            Generator::ShellWall => f.write_str("Inner wall"),
            Generator::ShellRound => f.write_str("Inner round"),
            Generator::ShellCorner => f.write_str("Inner corner"),
            Generator::PathJoin { path } => write!(f, "Path join at {path}"),
            Generator::ThinWall { entity, second: false } => write!(f, "Thin wall of {entity}"),
            Generator::ThinWall { entity, second: true } => write!(f, "Second thin wall of {entity}"),
            Generator::ThinEnd { entity, last: false } => write!(f, "Thin end at {entity}"),
            Generator::ThinEnd { entity, last: true } => write!(f, "Thin end after {entity}"),
            Generator::Cut => f.write_str("Cut face"),
            Generator::Plastic { part, index: 0 } => f.write_str(part.label()),
            Generator::Plastic { part, index } => write!(f, "{} {}", part.label(), index + 1),
            Generator::Sheet { part, index: 0 } => f.write_str(part.label()),
            Generator::Sheet { part, index } => write!(f, "{} {}", part.label(), index + 1),
        }
    }
}

/// A name a feature defined during a rebuild, with the kernel origin it stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedFace {
    /// The operation and role the kernel reports on the faces this name finds. Valid in
    /// this rebuild only: operation tags are the document's, but a rebuild may rename them.
    pub origin: Origin,
    /// What made it.
    pub generator: Generator,
    /// Its rank among the feature's faces with the same generator.
    pub ordinal: u32,
    /// The kind of surface the face's file states, for a face of an import that another
    /// reader read when the part was saved. That reader may have had no name for it.
    pub stated: Option<SurfaceKind>,
    /// The faces it was made from, for a copy or a wall. They tell it from the feature's other
    /// faces, where `ordinal` counts those there are now.
    pub of: SourceFaces,
    /// How earlier builds knew it, when their name for it was not its alone.
    pub(crate) before: Option<Before>,
}

/// How builds that had one name for all the faces of a mesh, and one for the copies of all the
/// origins of a merged face, knew a face.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Before {
    /// Faces of a feature with the same group had one origin. `None` for a face with its own.
    pub group: Option<Box<str>>,
    /// The number they gave it, if any. Several faces can share it.
    pub ordinal: Option<u32>,
}

impl NamedFace {
    /// A face known by its rank alone.
    pub fn new(origin: Origin, generator: Generator, ordinal: u32) -> Self {
        NamedFace { origin, generator, ordinal, stated: None, of: SourceFaces::default(), before: None }
    }

    /// The number earlier builds knew it by.
    pub(crate) fn earlier(&self) -> Option<u32> {
        self.before.as_ref().map_or(Some(self.ordinal), |before| before.ordinal)
    }

    /// Whether its number is the one earlier builds gave it.
    pub(crate) fn kept(&self) -> bool {
        self.earlier() == Some(self.ordinal)
    }

    /// Its name as the source of another face.
    pub(crate) fn as_source(&self, feature: FeatureId) -> SourceFace {
        let ordinal = if self.of.is_empty() { self.ordinal } else { 0 };
        SourceFace { feature, generator: self.generator.clone(), ordinal, of: self.of.clone() }
    }
}

/// The names of the faces a face was made from. Most faces have none, and every reference
/// carries two or more of these, so an empty list takes one word.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "Vec<SourceFace>", into = "Vec<SourceFace>")]
#[allow(clippy::box_collection, reason = "a boxed slice takes two words")]
pub struct SourceFaces(Option<Box<Vec<SourceFace>>>);

impl SourceFaces {
    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl From<Vec<SourceFace>> for SourceFaces {
    fn from(faces: Vec<SourceFace>) -> Self {
        SourceFaces((!faces.is_empty()).then(|| Box::new(faces)))
    }
}

impl From<SourceFaces> for Vec<SourceFace> {
    fn from(faces: SourceFaces) -> Self {
        faces.0.map(|faces| *faces).unwrap_or_default()
    }
}

/// The name of a face another face was made from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceFace {
    /// The feature that generated it.
    pub feature: FeatureId,
    /// The part of the feature that made it.
    pub generator: Generator,
    /// Rank among the feature's faces with the same generator. Zero when `of` tells it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ordinal: u32,
    /// The faces it was made from in turn.
    #[serde(default, skip_serializing_if = "SourceFaces::is_empty")]
    pub of: SourceFaces,
}

/// What must stay true of a referenced face.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceFingerprint {
    /// Surface type; must not change.
    pub surface: SurfaceKind,
    /// Outward normal of a planar face; must not change direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<Vec3>,
    /// Area centroid when the reference was made; ranks candidates.
    pub centroid: Vec3,
    /// Area when the reference was made; ranks candidates.
    pub area: f64,
}

impl FaceFingerprint {
    /// The fingerprint of a face as it is now.
    pub fn of(face: &FaceInfo) -> Self {
        FaceFingerprint { surface: face.surface, normal: face.normal, centroid: face.centroid, area: face.area }
    }

    /// Why a face of this kind and facing is not the one this fingerprint describes, if it is
    /// not. `stated` is [`NamedFace::stated`]: a fingerprint without a kind also fits that one.
    fn changed(&self, surface: SurfaceKind, normal: Option<Vec3>, stated: Option<SurfaceKind>) -> Option<String> {
        let named_since = self.surface == SurfaceKind::Other && stated == Some(surface);
        if surface != self.surface && !named_since {
            return Some(format!("the face became {:?} instead of {:?}", surface, self.surface));
        }
        match (self.normal, normal) {
            (Some(a), Some(b)) if a.dot(b) < 1.0 - 1e-6 => {
                Some(format!("the face now faces {:?} instead of {:?}", round3(b), round3(a)))
            }
            _ => None,
        }
    }

    /// Which of `faces` this fingerprint was taken from, going by place and size: the one of
    /// the same kind and facing whose centroid is no further than `within` and whose area
    /// differs by no more than its slack, the closest when several are. Each face comes with
    /// its name and that slack. The fingerprint is another reader's and the faces are as their
    /// file states them. `None` when there is none, as when a later feature had changed the
    /// face by then.
    pub(crate) fn taken_from<'a>(&self, faces: &[(&'a str, &FaceInfo, f64)], within: f64) -> Option<&'a str> {
        faces
            .iter()
            .filter(|(_, face, slack)| {
                self.changed(face.surface, face.normal, Some(face.surface)).is_none()
                    && face.centroid.distance(self.centroid) <= within
                    && (face.area - self.area).abs() <= *slack
            })
            .min_by(|(_, a, _), (_, b, _)| self.score(a).total_cmp(&self.score(b)))
            .map(|(name, ..)| *name)
    }

    fn score(&self, face: &FaceInfo) -> f64 {
        let kind = if face.surface == self.surface { 0.0 } else { 1e6 };
        kind + face.centroid.distance(self.centroid) + (face.area - self.area).abs().sqrt()
    }
}

/// What must stay true of a referenced edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeFingerprint {
    /// Curve type; must not change.
    pub curve: CurveKind,
    /// Midpoint when the reference was made; ranks candidates.
    pub midpoint: Vec3,
    /// Length when the reference was made; ranks candidates.
    pub length: f64,
}

impl EdgeFingerprint {
    /// The fingerprint of an edge as it is now.
    pub fn of(edge: &EdgeInfo) -> Self {
        EdgeFingerprint { curve: edge.curve, midpoint: edge.midpoint, length: edge.length }
    }

    fn score(&self, edge: &EdgeInfo) -> f64 {
        let kind = if edge.curve == self.curve { 0.0 } else { 1e6 };
        kind + edge.midpoint.distance(self.midpoint) + (edge.length - self.length).abs()
    }
}

fn round3(v: Vec3) -> [f64; 3] {
    let r = |x: f64| (x * 1000.0).round() / 1000.0 + 0.0;
    [r(v.x), r(v.y), r(v.z)]
}

/// A face, named by origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceRef {
    /// The feature that generated it.
    pub feature: FeatureId,
    /// The part of the feature that made it.
    pub generator: Generator,
    /// Rank among the feature's faces with the same generator when the reference was made. It
    /// finds the face when `of` is empty.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ordinal: u32,
    /// The faces it was made from, which find a copy or a wall whatever its rank becomes. Empty
    /// for other faces, and in references saved before it was kept.
    #[serde(default, skip_serializing_if = "SourceFaces::is_empty")]
    pub of: SourceFaces,
    /// The check.
    pub fingerprint: FaceFingerprint,
    /// What the face was called when the reference was made, such as
    /// "Boss-Extrude1 · End cap", for repair prompts. Resolution never reads it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl FaceRef {
    /// Whether it is the name `face` has, or the number it had in earlier builds.
    pub fn names(&self, face: &NamedFace) -> bool {
        self.generator == face.generator
            && if self.of.is_empty() {
                self.ordinal == face.ordinal || face.earlier() == Some(self.ordinal)
            } else {
                self.of == face.of
            }
    }

    /// Whether both name the same face, however they were taken.
    pub fn same_face(&self, other: &FaceRef) -> bool {
        let same =
            if self.of.is_empty() || other.of.is_empty() { self.ordinal == other.ordinal } else { self.of == other.of };
        same && self.feature == other.feature && self.generator == other.generator
    }

    /// Points it at the same face of feature `new`, where `old` made it or a face it came from.
    pub fn move_feature(&mut self, old: FeatureId, new: FeatureId) {
        fn sources(of: &mut SourceFaces, old: FeatureId, new: FeatureId) {
            for source in of.0.iter_mut().flat_map(|of| of.iter_mut()) {
                if source.feature == old {
                    source.feature = new;
                }
                sources(&mut source.of, old, new);
            }
        }
        if self.feature == old {
            self.feature = new;
        }
        sources(&mut self.of, old, new);
    }
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// An edge, named by the two faces it separates (the same face twice for a seam).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeRef {
    /// The faces on either side.
    pub faces: Box<[FaceRef; 2]>,
    /// The check.
    pub fingerprint: EdgeFingerprint,
    /// Made among several generator edges sharing these faces. Such references require
    /// unchanged fingerprints even when only one candidate remains.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disambiguate: bool,
    /// Which piece this is, when several edges lie between `faces`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<Box<EdgePiece>>,
    /// What the edge was called when the reference was made, for repair prompts.
    /// Resolution never reads it.
    #[serde(default, skip_serializing_if = "str::is_empty")]
    pub label: Box<str>,
}

impl EdgeRef {
    /// Whether both name the same edge, however they were taken: the edge, or the same piece of
    /// it, between the same two faces. Two names that only unchanged measures tell apart are the
    /// same while those are.
    pub fn same_edge(&self, other: &EdgeRef) -> bool {
        let ([a, b], [c, d]) = (&*self.faces, &*other.faces);
        let between = (a.same_face(c) && b.same_face(d)) || (a.same_face(d) && b.same_face(c));
        let ends = |r: &'_ EdgeRef| r.piece.as_ref().map(|piece| piece.ends.clone()).unwrap_or_default();
        let (mine, theirs) = (ends(self), ends(other));
        let within = |some: &[FaceRef], all: &[FaceRef]| some.iter().all(|f| all.iter().any(|g| f.same_face(g)));
        let alike = !self.disambiguate && !other.disambiguate || self.fingerprint == other.fingerprint;
        between && within(&mine, &theirs) && within(&theirs, &mine) && alike
    }
}

/// One of several edges between the same two faces, as a cut or hole that splits an edge
/// leaves it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgePiece {
    /// The other faces that meet at the edge's ends. Each piece ends against different
    /// faces, so they tell the pieces apart. They are the piece's only identity: a place
    /// along the curve is never saved, since after a replacement the same place can hold
    /// a different edge.
    pub ends: Vec<FaceRef>,
}

/// A vertex, named by the faces that meet at it. A vertex is where its faces meet, so it
/// follows them through edits, whatever else those faces lose or are split into. Its position
/// tells it from others only while it has not moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VertexRef {
    /// Every face around the vertex, in the order the kernel listed them when it was named.
    pub faces: Vec<FaceRef>,
    /// Where the vertex was when the reference was made. Resolution reads it last, to find a
    /// vertex that nothing else tells from the others and that is still there.
    pub position: Vec3,
    /// What the vertex was called when the reference was made, for repair prompts.
    /// Resolution never reads it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Which one this is, when several vertices lie where the faces meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<Box<VertexPiece>>,
}

/// One of several vertices where the same faces meet, as a round cut across an edge leaves two.
/// The edges of each run to different faces, and those tell them apart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VertexPiece {
    /// Faces this vertex's edges run to and those of another do not.
    pub toward: Vec<FaceRef>,
    /// Faces another vertex's edges run to and this one's do not.
    pub away: Vec<FaceRef>,
}

/// Which reference of a feature broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "slot", rename_all = "snake_case")]
pub enum ReferenceSlot {
    /// A sketch's plane face.
    SketchPlane,
    /// One of a fillet's or chamfer's edges.
    Edge {
        /// Index in the feature's edge list.
        index: u32,
    },
    /// One of a draft's faces.
    Face {
        /// Index in the feature's face list.
        index: u32,
    },
    /// The face a hole starts on, or the face of a mirror's or draft's plane.
    Plane,
    /// The face an extrusion goes up to.
    Limit,
    /// The face, plane or vertex an extrusion starts at.
    Start,
    /// The face an extrusion's second direction goes up to.
    SecondLimit,
    /// The edge or face a draft reads its pull direction from.
    Pull,
}

impl fmt::Display for ReferenceSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReferenceSlot::SketchPlane => f.write_str("sketch plane"),
            ReferenceSlot::Edge { index } => write!(f, "edge {}", index + 1),
            ReferenceSlot::Face { index } => write!(f, "face {}", index + 1),
            ReferenceSlot::Plane => f.write_str("plane"),
            ReferenceSlot::Limit => f.write_str("end face"),
            ReferenceSlot::Start => f.write_str("start"),
            ReferenceSlot::SecondLimit => f.write_str("Direction 2 end face"),
            ReferenceSlot::Pull => f.write_str("pull direction"),
        }
    }
}

/// Why a reference broke.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum RepairReason {
    /// Nothing in the body matches the name any more.
    Missing,
    /// Several entities match; the reference does not choose among them.
    Ambiguous,
    /// One entity matches but its geometry fails the fingerprint check.
    Mismatch {
        /// What changed.
        detail: String,
    },
}

/// An entity a repair could point a reference at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum Candidate {
    /// A face of the feature's input body.
    Face(FaceId),
    /// An edge of the feature's input body.
    Edge(EdgeId),
}

/// A reference that did not resolve to exactly one matching entity. The feature that
/// holds it is not built until the reference is repaired.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepairNeeded {
    /// Which reference.
    pub slot: ReferenceSlot,
    /// Why.
    pub reason: RepairReason,
    /// The problem, for people.
    pub message: String,
    /// Entities that could replace it, best match first: the several matches when the
    /// name is ambiguous, the nearest by fingerprint otherwise.
    pub candidates: Vec<Candidate>,
}

/// What an entity's handle, such as `face#12`, is to a person: a face.
fn kind(handle: &str) -> &str {
    handle.split('#').next().unwrap_or(handle)
}

/// Why an entity could not be given a persistent name. The words leave out the handle and
/// what the name found; both are kept for whoever debugs it.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum NamingError {
    /// The entity is not in any body of the document's current rebuild.
    #[error("This {} is no longer in the part, so pick it again.", kind(.0))]
    NotInModel(String),
    /// No feature defines a name for any origin the kernel reports on the entity.
    #[error("This {} was made by no feature of the part, so pick another.", kind(.0))]
    NoOrigin(String),
    /// The name would match other entities too, for example a piece of a face that a
    /// later feature split.
    #[error("This {} cannot be told apart from another one beside it, so pick another.", kind(.0))]
    NotUnique(String, String),
}

/// The names a feature gave its faces, and where each is by whatever it is looked up by. That is
/// worked out the first time a name is asked for, and again after a change.
#[derive(Clone, Debug, Default)]
pub(crate) struct Names {
    made: Vec<NamedFace>,
    places: OnceLock<Arc<NamePlaces>>,
}

#[derive(Debug)]
struct NamePlaces {
    origins: Lookup,
    /// By generator and number: the one a name has, and the one earlier builds gave it.
    numbers: Lookup,
    /// By generator and sources.
    sources: Lookup,
    /// The generators that made faces from other faces.
    sourced: HashSet<Generator>,
    /// Whether each name is of the only origin with its generator and sources.
    alone: Vec<bool>,
    /// How many names are numbered together, and how many numbers earlier builds gave them.
    counts: HashMap<Generator, (usize, usize)>,
}

impl From<Vec<NamedFace>> for Names {
    fn from(made: Vec<NamedFace>) -> Self {
        Names { made, places: OnceLock::new() }
    }
}

impl Deref for Names {
    type Target = [NamedFace];

    fn deref(&self) -> &[NamedFace] {
        &self.made
    }
}

impl DerefMut for Names {
    fn deref_mut(&mut self) -> &mut [NamedFace] {
        self.places = OnceLock::new();
        &mut self.made
    }
}

impl Names {
    fn places(&self) -> &NamePlaces {
        self.places.get_or_init(|| {
            let made = || self.made.iter().enumerate();
            let numbered = |ordinal: fn(&NamedFace) -> Option<u32>| {
                made().filter_map(move |(place, name)| Some(((&name.generator, ordinal(name)?), place)))
            };
            let mut same: HashMap<(&Generator, &SourceFaces), (&Origin, bool)> = HashMap::new();
            let mut counts: HashMap<Generator, (usize, usize)> = HashMap::new();
            let mut numbers: HashSet<(&Generator, u32)> = HashSet::new();
            for name in &self.made {
                let (origin, alone) = same.entry((&name.generator, &name.of)).or_insert((&name.origin, true));
                *alone &= **origin == name.origin;
                let (count, earlier) = counts.entry(kind_of(&name.generator)).or_default();
                *count += 1;
                *earlier +=
                    usize::from(name.earlier().is_some_and(|ordinal| numbers.insert((&name.generator, ordinal))));
            }
            let sourced = self.made.iter().filter(|name| !name.of.is_empty()).map(|name| name.generator.clone());
            Arc::new(NamePlaces {
                sourced: sourced.collect(),
                origins: Lookup::new(made().map(|(place, name)| (&name.origin, place))),
                numbers: Lookup::new(numbered(|name| Some(name.ordinal)).chain(numbered(NamedFace::earlier))),
                sources: Lookup::new(made().map(|(place, name)| ((&name.generator, &name.of), place))),
                alone: self.made.iter().map(|name| same[&(&name.generator, &name.of)].1).collect(),
                counts,
            })
        })
    }

    /// The first name of an origin, those with a number earlier builds gave them before the others.
    fn of_origin(&self, origin: &Origin) -> Option<usize> {
        let named = self.places().origins.places(origin).filter(|place| self.made[*place].origin == *origin);
        named.min_by_key(|place| (!self.made[*place].kept(), *place))
    }

    /// The names a reference to a face of this feature holds, as [`FaceRef::names`] says, in order.
    fn held(&self, r: &FaceRef) -> impl Iterator<Item = usize> {
        let by_number = r.of.is_empty().then(|| self.places().numbers.places(&(&r.generator, r.ordinal)));
        let by_sources = (!r.of.is_empty()).then(|| self.places().sources.places(&(&r.generator, &r.of)));
        by_number
            .into_iter()
            .flatten()
            .chain(by_sources.into_iter().flatten())
            .filter(|place| r.names(&self.made[*place]))
    }

    /// Whether no other face of the feature has the same sources as this name. Two can, where a
    /// face of the source body has several names; their numbers tell them apart.
    fn alone(&self, place: usize) -> bool {
        self.places().alone[place]
    }

    /// How many faces are numbered together with number `ordinal` of those `generator` made: a lone
    /// one shows no number. A face that had a name in earlier builds counts the names they gave, so
    /// it is called what it was.
    pub(crate) fn alike(&self, generator: &Generator, ordinal: u32) -> usize {
        // A cage face's number is its own; the count with it says when the name was made.
        if matches!(generator, Generator::Form { .. }) {
            return 1;
        }
        let Some((count, earlier)) = self.places().counts.get(&kind_of(generator)) else { return 0 };
        let numbered = self.places().numbers.places(&(generator, ordinal)).map(|place| &self.made[place]);
        let mut since = numbered.filter(|n| !n.kept() && n.ordinal == ordinal && n.generator == *generator);
        if since.next().is_some() { *count } else { *earlier }
    }
}

/// What faces are numbered by: an import's are numbered together, whichever file first named them.
fn kind_of(generator: &Generator) -> Generator {
    match generator {
        Generator::Imported { .. } | Generator::Other => Generator::Other,
        generator => generator.clone(),
    }
}

/// The names each feature defined in the current rebuild. This is the only way from an origin, a
/// number or a face's sources to a name: a body has as many names as faces, and what is asked of
/// each face must not go through them all.
#[derive(Clone)]
pub(crate) struct NameMap<'a>(BTreeMap<FeatureId, &'a Names>);

/// A name with the feature that gave it and its place among that feature's.
pub(crate) type Maker<'a> = (FeatureId, usize, &'a NamedFace);

impl<'a> FromIterator<(FeatureId, &'a Names)> for NameMap<'a> {
    fn from_iter<T: IntoIterator<Item = (FeatureId, &'a Names)>>(features: T) -> Self {
        NameMap(features.into_iter().collect())
    }
}

impl<'a> NameMap<'a> {
    /// The names a feature gave, or `None` when it is not built yet.
    fn get(&self, feature: FeatureId) -> Option<&'a Names> {
        self.0.get(&feature).copied()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (FeatureId, &'a Names)> {
        self.0.iter().map(|(feature, names)| (*feature, *names))
    }

    /// The name of a face with these origins and the feature that gave it: the earliest feature's,
    /// of the names earlier builds gave too when there is one, so that a face keeps the name it had.
    pub(crate) fn maker<'o>(&self, origins: impl IntoIterator<Item = &'o Origin>) -> Option<Maker<'a>> {
        let named = |origin: &'o Origin| {
            self.iter().filter_map(move |(feature, names)| {
                let place = names.of_origin(origin)?;
                Some((feature, place, &names.made[place]))
            })
        };
        origins.into_iter().flat_map(named).min_by_key(|(feature, place, name)| (!name.kept(), *feature, *place))
    }
}

/// A body as references see it.
pub(crate) struct View<'a> {
    pub topology: &'a Topology,
    /// Its faces by where their middles lie.
    placed: OnceCell<Lookup>,
}

/// A cell of space a face's middle is in, a little larger than [`SAME_PLACE`].
type Cell = [i64; 3];

fn cell(point: Vec3) -> Cell {
    [point.x, point.y, point.z].map(|v| (v / (2.0 * SAME_PLACE)).floor() as i64)
}

impl<'a> View<'a> {
    pub fn new(topology: &'a Topology) -> Self {
        View { topology, placed: OnceCell::new() }
    }

    /// The faces whose middle may be within [`SAME_PLACE`] of `point`, in topology order.
    fn near(&self, point: Vec3) -> Vec<&'a FaceInfo> {
        let placed = self.placed.get_or_init(|| {
            Lookup::new(self.topology.faces.iter().enumerate().map(|(place, face)| (cell(face.centroid), place)))
        });
        let [x, y, z] = cell(point);
        let around = |v: i64| [v.saturating_sub(1), v, v.saturating_add(1)];
        let cells = around(x).into_iter().flat_map(|x| around(y).map(|y| (x, y)));
        let cells = cells.flat_map(|(x, y)| around(z).map(|z| [x, y, z]));
        let mut places: Vec<usize> = cells.flat_map(|cell| placed.places(&cell)).collect();
        places.sort_unstable();
        places.dedup();
        places.into_iter().map(|place| &self.topology.faces[place]).collect()
    }
}

/// A reference that did not resolve.
#[derive(Debug)]
pub(crate) struct Unresolved {
    pub reason: RepairReason,
    pub message: String,
    pub candidates: Candidates,
}

/// What a broken reference could be pointed at. Ranking goes through the whole body, and most of
/// those who ask only want to know that this body has not got it, so it waits for a repair.
#[derive(Debug)]
pub(crate) enum Candidates {
    /// These, in this order.
    Listed(Vec<Candidate>),
    /// The faces most like the fingerprint, of these or of all.
    Faces(Box<FaceFingerprint>, Option<Vec<FaceId>>),
    /// The edges most like the fingerprint, of these or of all.
    Edges(Box<EdgeFingerprint>, Option<Vec<EdgeId>>),
}

impl Candidates {
    fn edges(fingerprint: &EdgeFingerprint, edges: &[&EdgeInfo]) -> Self {
        Candidates::Edges(Box::new(fingerprint.clone()), Some(edges.iter().map(|edge| edge.id).collect()))
    }

    /// How many there are, which takes no ranking.
    pub fn count(&self, view: &View) -> usize {
        match self {
            Candidates::Listed(listed) => listed.len(),
            Candidates::Faces(_, of) => of.as_ref().map_or(view.topology.faces.len(), Vec::len).min(CANDIDATES),
            Candidates::Edges(_, of) => of.as_ref().map_or(view.topology.edges.len(), Vec::len).min(CANDIDATES),
        }
    }

    fn ranked(self, view: &View) -> Vec<Candidate> {
        match self {
            Candidates::Listed(listed) => listed,
            Candidates::Faces(like, Some(of)) => ranked_faces(&like, of.into_iter(), view),
            Candidates::Faces(like, None) => ranked_faces(&like, view.topology.faces.iter().map(|f| f.id), view),
            Candidates::Edges(like, Some(of)) => ranked_edges(&like, of.into_iter(), view),
            Candidates::Edges(like, None) => ranked_edges(&like, view.topology.edges.iter().map(|e| e.id), view),
        }
    }
}

impl Unresolved {
    /// The repair to ask for, with the best candidates in the body the reference was looked up in.
    pub fn into_repair(self, slot: ReferenceSlot, view: &View) -> RepairNeeded {
        RepairNeeded { slot, reason: self.reason, message: self.message, candidates: self.candidates.ranked(view) }
    }
}

const CANDIDATES: usize = 5;

/// How far apart, in millimetres, two planar pieces of one origin may lie and still
/// count as one sketch plane. The pieces of a split face share their surface exactly;
/// this only absorbs the display mesh's round-off in their centroids.
const SAME_PLANE: f64 = 1e-6;

/// Keeps the [`CANDIDATES`] lowest scores, lowest first. Of equal ones the earlier come first.
fn best<T>(scored: &mut Vec<(f64, T)>) {
    let mut kept: Vec<(f64, T)> = Vec::with_capacity(CANDIDATES + 1);
    for one in scored.drain(..) {
        let at = kept.partition_point(|other| other.0.total_cmp(&one.0).is_le());
        if at < CANDIDATES {
            kept.insert(at, one);
            kept.truncate(CANDIDATES);
        }
    }
    *scored = kept;
}

fn ranked_faces(fp: &FaceFingerprint, faces: impl Iterator<Item = FaceId>, view: &View) -> Vec<Candidate> {
    let mut scored: Vec<(f64, FaceId)> =
        faces.filter_map(|id| view.topology.face(id).map(|f| (fp.score(f), id))).collect();
    best(&mut scored);
    scored.into_iter().map(|(_, id)| Candidate::Face(id)).collect()
}

/// How far, in millimetres, a face drawn again may seem to be from where it was.
const SAME_PLACE: f64 = 0.02;

/// The face a saved number meant, when that number now finds another one. A number counts the
/// faces there are, so it can move to another face when the body is edited; then the face the
/// reference was taken from is still where it was, under another number.
fn renumbered(r: &FaceRef, found: &[FaceId], view: &View, names: &NameMap) -> Option<FaceId> {
    if !r.of.is_empty() {
        return None;
    }
    let slack = |area: f64| SAME_PLACE * (1.0 + 4.0 * area.abs().sqrt());
    let there = |face: &&FaceInfo| {
        r.fingerprint.changed(face.surface, face.normal, None).is_none()
            && face.centroid.distance(r.fingerprint.centroid) <= SAME_PLACE
            && (face.area - r.fingerprint.area).abs() <= slack(face.area)
    };
    let made = names.get(r.feature).filter(|made| made.places().sourced.contains(&r.generator))?;
    let another = |origin: &Origin| {
        let mut named = made.places().origins.places(origin).map(|place| &made[place]);
        named.any(|name| name.origin == *origin && name.generator == r.generator && !name.of.is_empty())
    };
    let there: Vec<&FaceInfo> = view.near(r.fingerprint.centroid).into_iter().filter(there).collect();
    if there.is_empty() || there.iter().any(|face| found.contains(&face.id)) {
        return None;
    }
    there.iter().find(|face| face.origins.iter().any(&another)).map(|face| face.id)
}

/// The current faces a face reference names, in topology order. Never empty.
fn face_set(r: &FaceRef, view: &View, names: &NameMap) -> Result<Vec<FaceId>, Unresolved> {
    let missing = |message: String| Unresolved {
        reason: RepairReason::Missing,
        message,
        candidates: Candidates::Faces(Box::new(r.fingerprint.clone()), None),
    };
    if names.get(r.feature).is_none() {
        return Err(missing(format!("{} is not built before this feature", r.feature)));
    }
    let seeds = seeds(r, names);
    if seeds.is_empty() {
        return Err(missing(format!("{} no longer makes its {} #{}", r.feature, r.generator, r.ordinal + 1)));
    }
    let present = faces_from(seeds.iter().map(|seed| &seed.origin), view);
    if present.is_empty() {
        return Err(missing(format!("the {} of {} is gone", r.generator, r.feature)));
    }
    if let Some(meant) = renumbered(r, &present, view, names) {
        let detail = "its faces are numbered in another order now";
        return Err(Unresolved {
            reason: RepairReason::Mismatch { detail: detail.into() },
            message: format!("the {} #{} of {}: {detail}", r.generator, r.ordinal + 1, r.feature),
            candidates: Candidates::Listed(vec![Candidate::Face(meant)]),
        });
    }
    Ok(present)
}

/// The names `r` holds, as its feature defined them in this rebuild: one, unless it is a number
/// an earlier build gave several faces.
fn seeds<'a>(r: &FaceRef, names: &NameMap<'a>) -> Vec<&'a NamedFace> {
    names.get(r.feature).into_iter().flat_map(|made| made.held(r).map(move |place| &made[place])).collect()
}

/// The faces of the body that carry any of these origins, in topology order.
fn faces_from<'o>(origins: impl Iterator<Item = &'o Origin>, view: &View) -> Vec<FaceId> {
    let places: BTreeMap<usize, FaceId> =
        origins.flat_map(|origin| view.topology.faces_from(origin).map(|(place, face)| (place, face.id))).collect();
    places.into_values().collect()
}

/// The one name `r` holds, when its place need not be checked: a number of a face that has
/// sources must be compared with where the face was.
fn sure_seed<'a>(r: &FaceRef, names: &NameMap<'a>) -> Option<&'a NamedFace> {
    let seeds = seeds(r, names);
    let [seed] = seeds.as_slice() else { return None };
    (seed.of.is_empty() || !r.of.is_empty()).then_some(*seed)
}

/// Why `face` is not the one `r` was made on, if it is not.
fn mismatch(r: &FaceRef, face: &FaceInfo, names: &NameMap) -> Option<String> {
    r.fingerprint.changed(face.surface, face.normal, seeds(r, names).iter().find_map(|name| name.stated))
}

/// The one face a reference names.
pub(crate) fn resolve_face(r: &FaceRef, view: &View, names: &NameMap) -> Result<FaceId, Unresolved> {
    let set = face_set(r, view, names)?;
    if set.len() > 1 {
        return Err(Unresolved {
            reason: RepairReason::Ambiguous,
            message: format!("the {} of {} was split into {} faces", r.generator, r.feature, set.len()),
            candidates: Candidates::Faces(Box::new(r.fingerprint.clone()), Some(set)),
        });
    }
    let face = view.topology.face(set[0]).expect("face_set returns faces of the topology");
    if let Some(detail) = mismatch(r, face, names) {
        return Err(Unresolved {
            reason: RepairReason::Mismatch { detail: detail.clone() },
            message: format!("the {} of {}: {detail}", r.generator, r.feature),
            candidates: Candidates::Listed(vec![Candidate::Face(face.id)]),
        });
    }
    Ok(face.id)
}

/// Whether `r` names a face of a freeform shape that loops have cut since the name was made.
fn cut_since(r: &FaceRef, names: &NameMap) -> bool {
    matches!(r.generator, Generator::Form { .. }) && seeds(r, names).len() > 1
}

/// The faces a feature that works on faces takes for `r`: the one it names, or every piece of
/// a freeform face that loops have cut since.
pub(crate) fn resolve_picked(r: &FaceRef, view: &View, names: &NameMap) -> Result<Vec<FaceId>, Unresolved> {
    if cut_since(r, names) { resolve_faces(r, view, names) } else { resolve_face(r, view, names).map(|f| vec![f]) }
}

/// The plane a sketch-plane reference names: the one face it names, or the pieces of a
/// split planar face when they all lie in one plane, since any of them gives the same
/// sketch plane. Returns the first such face in topology order.
pub(crate) fn resolve_plane(r: &FaceRef, view: &View, names: &NameMap) -> Result<FaceId, Unresolved> {
    let set = face_set(r, view, names)?;
    let face = |id: FaceId| view.topology.face(id).expect("face_set returns faces of the topology");
    let first = face(set[0]);
    let mismatch = set.iter().find_map(|id| mismatch(r, face(*id), names));
    let coplanar = first.normal.is_some_and(|n| {
        set.iter().all(|id| {
            let f = face(*id);
            f.normal == Some(n) && (f.centroid - first.centroid).dot(n).abs() <= SAME_PLANE
        })
    });
    match mismatch {
        Some(detail) => Err(Unresolved {
            reason: RepairReason::Mismatch { detail: detail.clone() },
            message: format!("the {} of {}: {detail}", r.generator, r.feature),
            candidates: Candidates::Faces(Box::new(r.fingerprint.clone()), Some(set)),
        }),
        None if set.len() > 1 && !coplanar => Err(Unresolved {
            reason: RepairReason::Ambiguous,
            message: format!(
                "the {} of {} was split into {} faces that do not share a plane",
                r.generator,
                r.feature,
                set.len()
            ),
            candidates: Candidates::Faces(Box::new(r.fingerprint.clone()), Some(set)),
        }),
        None => Ok(first.id),
    }
}

/// The face [`resolve_face`] finds, from exact carriers alone, which need no mesh of the body.
/// `None` when it finds none: the display topology then says why and ranks the candidates.
pub(crate) fn carrier_face(r: &FaceRef, carriers: &[FaceCarrier], names: &NameMap) -> Option<FaceId> {
    let seed = sure_seed(r, names)?;
    let mut pieces = carriers.iter().filter(|f| f.origins.contains(&seed.origin));
    let (first, second) = (pieces.next()?, pieces.next());
    let unchanged = r.fingerprint.changed(first.surface, first.normal, seed.stated).is_none();
    (second.is_none() && unchanged).then_some(first.id)
}

/// Whether some face of a body carries a name `r` holds, from exact carriers alone.
pub(crate) fn carried(r: &FaceRef, carriers: &[FaceCarrier], names: &NameMap) -> bool {
    seeds(r, names).iter().any(|seed| carriers.iter().any(|face| face.origins.contains(&seed.origin)))
}

/// The normal and a point of the plane [`resolve_plane`] would find, from exact carriers
/// alone. `None` leaves the answer to `resolve_plane` and the display topology: a broken
/// reference ranks its repair candidates by area and centroid, and only an axis-aligned
/// plane clear of the origin has an offset that cannot depend on the display centroid.
/// There the topology's snap of that centroid onto the plane cancels exactly, and a
/// tilted plane keeps its round-off, or a plane through the origin its sign of zero.
pub(crate) fn carrier_plane(r: &FaceRef, carriers: &[FaceCarrier], names: &NameMap) -> Option<(FaceId, Vec3, Vec3)> {
    let seed = sure_seed(r, names)?;
    let mut pieces = carriers.iter().filter(|f| f.origins.contains(&seed.origin));
    let first = pieces.next()?;
    let (normal, on_plane) = (first.normal?, first.on_plane?);
    let offset = on_plane.dot(normal);
    let axis_aligned = [normal.x, normal.y, normal.z].iter().filter(|v| **v == 0.0).count() == 2;
    let unchanged = |f: &FaceCarrier| r.fingerprint.changed(f.surface, f.normal, seed.stated).is_none();
    let same_plane = |f: &FaceCarrier| f.normal == Some(normal) && f.on_plane.is_some_and(|p| p.dot(normal) == offset);
    let clean = axis_aligned && offset.abs() > SAME_PLANE && unchanged(first);
    (clean && pieces.all(|f| unchanged(f) && same_plane(f))).then_some((first.id, normal, on_plane))
}

/// Every current face a face reference names, for an assignment that follows a face
/// through later features, such as an appearance: every piece of a split face matches.
/// Only a missing face, or one whose surface type or facing changed, breaks it.
pub(crate) fn resolve_faces(r: &FaceRef, view: &View, names: &NameMap) -> Result<Vec<FaceId>, Unresolved> {
    let set = face_set(r, view, names)?;
    let face = |id: &FaceId| view.topology.face(*id).expect("face_set returns faces of the topology");
    let fits: Vec<FaceId> = set.iter().copied().filter(|id| mismatch(r, face(id), names).is_none()).collect();
    if fits.is_empty() {
        let detail = mismatch(r, face(&set[0]), names).unwrap_or_default();
        return Err(Unresolved {
            reason: RepairReason::Mismatch { detail: detail.clone() },
            message: format!("the {} of {}: {detail}", r.generator, r.feature),
            candidates: Candidates::Faces(Box::new(r.fingerprint.clone()), Some(set)),
        });
    }
    Ok(fits)
}

/// Every current face that carries an origin of a feature's names, in topology order.
pub(crate) fn faces_of_feature(feature: FeatureId, view: &View, names: &NameMap) -> Vec<FaceId> {
    faces_from(names.get(feature).into_iter().flat_map(|made| made.iter()).map(|name| &name.origin), view)
}

fn ranked_edges(fp: &EdgeFingerprint, edges: impl Iterator<Item = EdgeId>, view: &View) -> Vec<Candidate> {
    let mut scored: Vec<(f64, EdgeId)> =
        edges.filter_map(|id| view.topology.edge(id).map(|e| (fp.score(e), id))).collect();
    best(&mut scored);
    scored.into_iter().map(|(_, id)| Candidate::Edge(id)).collect()
}

/// The one edge a reference names: the edge between a face carrying the first name's
/// origin and a face carrying the second's. Faces may have been split or merged, as long
/// as one edge remains, or one edge and both support faces retain their fingerprints.
/// The faces each side of `r` can be, and the edges that lie between them.
fn edges_between<'a>(
    r: &EdgeRef,
    view: &View<'a>,
    names: &NameMap,
) -> Result<(Vec<Vec<FaceId>>, Vec<&'a EdgeInfo>), Unresolved> {
    let sides = [face_set(&r.faces[0], view, names), face_set(&r.faces[1], view, names)];
    let mut sets = Vec::new();
    for (side, fr) in sides.into_iter().zip(r.faces.iter()) {
        let set = side.map_err(|u| Unresolved {
            candidates: Candidates::Edges(Box::new(r.fingerprint.clone()), None),
            message: format!("its face: {}", u.message),
            ..u
        })?;
        let fits: Vec<FaceId> =
            set.iter().copied().filter(|id| mismatch(fr, view.topology.face(*id).unwrap(), names).is_none()).collect();
        if fits.is_empty() {
            let detail = mismatch(fr, view.topology.face(set[0]).unwrap(), names).unwrap_or_default();
            return Err(Unresolved {
                reason: RepairReason::Mismatch { detail: detail.clone() },
                message: format!("its face, the {} of {}: {detail}", fr.generator, fr.feature),
                candidates: Candidates::Edges(Box::new(r.fingerprint.clone()), None),
            });
        }
        sets.push(fits);
    }
    let (a, b) = (&sets[0], &sets[1]);
    let between = |e: &EdgeInfo| match e.faces.as_slice() {
        [p, q] => (a.contains(p) && b.contains(q)) || (a.contains(q) && b.contains(p)),
        _ => false,
    };
    let found: BTreeMap<usize, &EdgeInfo> =
        a.iter().flat_map(|face| view.topology.edges_on(*face)).filter(|(_, edge)| between(edge)).collect();
    Ok((sets, found.into_values().collect()))
}

/// Whether `edge` is the closed circle an arc was part of. Arcs that end at no face but their own
/// two are one circle parted at the seams of its faces, and another build of the same step can
/// leave it whole: a hole in an imported part once had its wall in four. Each arc meant the rim.
fn whole_circle_of(arc: &EdgeFingerprint, edge: &EdgeInfo) -> bool {
    let closed = edge.vertices.len() < 2 && edge.curve == CurveKind::Circle && arc.curve == CurveKind::Circle;
    let centre = (edge.bbox.min + edge.bbox.max) * 0.5;
    let radius = edge.length / std::f64::consts::TAU;
    // Both are measured on what is drawn, which cuts the corners of a circle.
    let drawn = 0.02 + 1e-3 * radius;
    closed && arc.length < edge.length && (arc.midpoint.distance(centre) - radius).abs() <= drawn
}

pub(crate) fn resolve_edge(r: &EdgeRef, view: &View, names: &NameMap) -> Result<EdgeId, Unresolved> {
    let (sets, found) = edges_between(r, view, names)?;
    let label = format!(
        "{} of {} and {} of {}",
        r.faces[0].generator, r.faces[0].feature, r.faces[1].generator, r.faces[1].feature
    );
    if r.disambiguate && !found.is_empty() {
        let same_face = |id: FaceId, side: usize| {
            sets[side].contains(&id)
                && FaceFingerprint::of(view.topology.face(id).unwrap()) == r.faces[side].fingerprint
        };
        let unchanged: Vec<_> = found
            .iter()
            .filter(|edge| {
                EdgeFingerprint::of(edge) == r.fingerprint
                    && match edge.faces.as_slice() {
                        [p, q] => (same_face(*p, 0) && same_face(*q, 1)) || (same_face(*q, 0) && same_face(*p, 1)),
                        _ => false,
                    }
            })
            .collect();
        if let [edge] = unchanged.as_slice() {
            return Ok(edge.id);
        }
        if let [whole] = found.as_slice()
            && r.piece.is_none()
            && whole_circle_of(&r.fingerprint, whole)
        {
            return Ok(whole.id);
        }
        return Err(Unresolved {
            reason: RepairReason::Ambiguous,
            message: "The selected edge or its adjacent faces changed. Pick the edge again.".into(),
            candidates: Candidates::edges(&r.fingerprint, &found),
        });
    }
    match found.as_slice() {
        [] => Err(Unresolved {
            reason: RepairReason::Missing,
            message: format!("no edge is left between the {label}"),
            candidates: Candidates::Edges(Box::new(r.fingerprint.clone()), None),
        }),
        [e] if r.piece.is_none() && e.curve != r.fingerprint.curve => {
            let detail = format!("the edge became {:?} instead of {:?}", e.curve, r.fingerprint.curve);
            Err(Unresolved {
                reason: RepairReason::Mismatch { detail: detail.clone() },
                message: format!("the edge between the {label}: {detail}"),
                candidates: Candidates::Listed(vec![Candidate::Edge(e.id)]),
            })
        }
        [e] if r.piece.is_none() => Ok(e.id),
        candidates => {
            let Some(piece) = r.piece.as_deref() else {
                return Err(Unresolved {
                    reason: RepairReason::Ambiguous,
                    message: format!("{} edges lie between the {label}", candidates.len()),
                    candidates: Candidates::edges(&r.fingerprint, candidates),
                });
            };
            resolve_piece(r, piece, candidates, &label, view, names)
        }
    }
}

/// The edges a feature that works on edges takes for `r`: the one it names, or, where loops
/// have cut a freeform face on either side since the name was made, every edge between the
/// pieces of the one side and the other.
pub(crate) fn resolve_picked_edges(r: &EdgeRef, view: &View, names: &NameMap) -> Result<Vec<EdgeId>, Unresolved> {
    if r.piece.is_none() && !r.disambiguate && r.faces.iter().any(|face| cut_since(face, names)) {
        let (_, found) = edges_between(r, view, names)?;
        if found.len() > 1 && found.iter().all(|edge| edge.curve == r.fingerprint.curve) {
            return Ok(found.iter().map(|edge| edge.id).collect());
        }
    }
    resolve_edge(r, view, names).map(|edge| vec![edge])
}

/// Finds one of several edges between the same two faces by the faces at its ends. A piece
/// is never taken on the strength of being the only edge left, since the cut that made it
/// may be gone, nor by its place along the curve, since a replacement can put a different
/// edge there; either needs repair.
fn resolve_piece(
    r: &EdgeRef,
    piece: &EdgePiece,
    candidates: &[&EdgeInfo],
    label: &str,
    view: &View,
    names: &NameMap,
) -> Result<EdgeId, Unresolved> {
    let ranked = |edges: &[&EdgeInfo]| Candidates::edges(&r.fingerprint, edges);
    let mut left = narrow_by_ends(&piece.ends, candidates.to_vec(), view, names)?;
    if left.is_empty() {
        return Err(Unresolved {
            reason: RepairReason::Missing,
            message: format!("no edge between the {label} ends at the faces it ended at"),
            candidates: ranked(candidates),
        });
    }
    if left.len() > 1 || piece.ends.is_empty() {
        // The end faces no longer single the piece out. Its place along the curve is no
        // identity, so the reference asks for repair and lists the candidates in order.
        order_along(&mut left);
        return Err(Unresolved {
            reason: RepairReason::Ambiguous,
            message: format!("{} edges between the {label} end at the faces it ended at", left.len()),
            candidates: Candidates::Listed(left.iter().map(|edge| Candidate::Edge(edge.id)).collect()),
        });
    }
    match left.as_slice() {
        [e] if e.curve == r.fingerprint.curve => Ok(e.id),
        [e] => {
            let detail = format!("the edge became {:?} instead of {:?}", e.curve, r.fingerprint.curve);
            Err(Unresolved {
                reason: RepairReason::Mismatch { detail: detail.clone() },
                message: format!("the edge between the {label}: {detail}"),
                candidates: Candidates::Listed(vec![Candidate::Edge(e.id)]),
            })
        }
        [] => Err(Unresolved {
            reason: RepairReason::Missing,
            message: format!("no piece is left at its place between the {label}"),
            candidates: ranked(candidates),
        }),
        _ => Err(Unresolved {
            reason: RepairReason::Ambiguous,
            message: format!("{} edges lie between the {label}", left.len()),
            candidates: ranked(&left),
        }),
    }
}

/// The edges among `candidates` that end against every one of `ends`.
fn narrow_by_ends<'a>(
    ends: &[FaceRef],
    candidates: Vec<&'a EdgeInfo>,
    view: &View,
    names: &NameMap,
) -> Result<Vec<&'a EdgeInfo>, Unresolved> {
    if ends.is_empty() {
        return Ok(candidates);
    }
    let sets = ends.iter().map(|face| face_set(face, view, names)).collect::<Result<Vec<_>, _>>()?;
    Ok(candidates
        .into_iter()
        .filter(|edge| {
            let at = end_faces(edge, view);
            sets.iter().all(|set| set.iter().any(|face| at.contains(face)))
        })
        .collect())
}

/// The faces other than an edge's own that meet at its end vertices, in vertex order.
pub(crate) fn end_faces(edge: &EdgeInfo, view: &View) -> Vec<FaceId> {
    let mut faces = Vec::new();
    for vertex in edge.vertices.iter().filter_map(|v| view.topology.vertex(*v)) {
        for face in vertex.edges.iter().filter_map(|e| view.topology.edge(*e)).flat_map(|e| e.faces.iter().copied()) {
            if !edge.faces.contains(&face) && !faces.contains(&face) {
                faces.push(face);
            }
        }
    }
    faces
}

/// Orders edges that lie along one shared curve by where their midpoints fall along the
/// direction the midpoints spread most, then by length.
fn order_along(edges: &mut [&EdgeInfo]) {
    let pick = |f: fn(f64, f64) -> f64| {
        edges.iter().map(|e| e.midpoint).reduce(|a, b| Vec3::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z)))
    };
    let (Some(low), Some(high)) = (pick(f64::min), pick(f64::max)) else { return };
    let axis = high - low;
    edges.sort_by(|a, b| a.midpoint.dot(axis).total_cmp(&b.midpoint.dot(axis)).then(a.length.total_cmp(&b.length)));
}

/// The origin-based name of a face, without checking that it is unique. A face merged
/// from several carries several names; the earliest feature's comes first.
fn origin_name(face: FaceId, view: &View, names: &NameMap) -> Result<FaceRef, NamingError> {
    let info = view.topology.face(face).ok_or_else(|| NamingError::NotInModel(face.to_string()))?;
    let name = names.maker(&info.origins).ok_or_else(|| NamingError::NoOrigin(face.to_string()))?;
    Ok(taken(name, info, names))
}

/// The sources of the one face that `r` finds by its number.
pub(crate) fn sources_by_number(r: &FaceRef, names: &NameMap) -> Option<SourceFaces> {
    if !r.of.is_empty() {
        return None;
    }
    let made = names.get(r.feature)?;
    let mut held = made.held(r);
    let (seed, None) = (held.next()?, held.next()) else { return None };
    (!made[seed].of.is_empty() && made.alone(seed)).then(|| made[seed].of.clone())
}

/// A reference to `face` by one of its names.
fn taken((feature, place, name): Maker, face: &FaceInfo, names: &NameMap) -> FaceRef {
    let alone = names.get(feature).is_some_and(|made| made.alone(place));
    // Its sources find it, so its number is the one earlier builds find it by too.
    let shared = name.before.as_ref().filter(|before| alone && before.group.is_none() && !name.of.is_empty());
    FaceRef {
        feature,
        generator: name.generator.clone(),
        ordinal: shared.and_then(|before| before.ordinal).unwrap_or(name.ordinal),
        of: if alone { name.of.clone() } else { SourceFaces::default() },
        fingerprint: FaceFingerprint::of(face),
        label: String::new(),
    }
}

/// The generator and ordinal of a face with these origins, as [`NameMap::maker`] finds them.
pub(crate) fn origins_label(origins: &[Origin], names: &NameMap) -> Option<(FeatureId, Generator, u32)> {
    names.maker(origins).map(|(feature, _, n)| (feature, n.generator.clone(), n.ordinal))
}

/// The names of an edge's two faces from the construction pair the kernel reports. A
/// merged face carries several origins, and only the pair says which one this edge
/// bounds; [`origin_name`] would take the earliest feature's. Each name keeps the
/// fingerprint of the incident face that carries its origin, whatever the pair's order.
fn construction_names(info: &EdgeInfo, view: &View, names: &NameMap) -> Option<[FaceRef; 2]> {
    let pair = info.construction_origins.as_ref()?;
    let [a, b] = info.faces.as_slice() else { return None };
    let (a, b) = (view.topology.face(*a)?, view.topology.face(*b)?);
    let incident = if a.origins.contains(&pair[0]) && b.origins.contains(&pair[1]) {
        [a, b]
    } else if b.origins.contains(&pair[0]) && a.origins.contains(&pair[1]) {
        [b, a]
    } else {
        return None;
    };
    let named = |side: usize| names.maker([&pair[side]]).map(|name| taken(name, incident[side], names));
    Some([named(0)?, named(1)?])
}

/// A persistent name for a face of the body, checked to resolve back to that face.
pub(crate) fn name_face(face: FaceId, view: &View, names: &NameMap) -> Result<FaceRef, NamingError> {
    let r = origin_name(face, view, names)?;
    match resolve_face(&r, view, names) {
        Ok(back) if back == face => Ok(r),
        Ok(other) => Err(NamingError::NotUnique(face.to_string(), format!("the name finds {other}"))),
        Err(u) => Err(NamingError::NotUnique(face.to_string(), u.message)),
    }
}

/// A persistent name for a planar face to sketch on, checked to resolve back to that
/// face's plane. A piece of a split face can carry a sketch, since all the pieces of
/// its origin share one plane; [`name_face`] refuses it.
pub(crate) fn name_plane(face: FaceId, view: &View, names: &NameMap) -> Result<FaceRef, NamingError> {
    let r = origin_name(face, view, names)?;
    let plane_of = |id: FaceId| view.topology.face(id).and_then(|f| f.normal.map(|n| (n, f.centroid.dot(n))));
    let (Some((n, d)), Ok(back)) = (plane_of(face), resolve_plane(&r, view, names)) else {
        let why =
            if plane_of(face).is_none() { "it is not planar".to_owned() } else { "its name finds no plane".into() };
        return Err(NamingError::NotUnique(face.to_string(), why));
    };
    match plane_of(back) {
        Some((m, e)) if m == n && (e - d).abs() <= SAME_PLANE => Ok(r),
        _ => Err(NamingError::NotUnique(face.to_string(), format!("the name finds {back}"))),
    }
}

/// A persistent name for a face and every piece a later feature splits it into,
/// checked to find that face among them. A piece of a split face names its whole
/// origin, where [`name_face`] refuses it.
pub(crate) fn name_pieces(face: FaceId, view: &View, names: &NameMap) -> Result<FaceRef, NamingError> {
    let r = origin_name(face, view, names)?;
    match resolve_faces(&r, view, names) {
        Ok(found) if found.contains(&face) => Ok(r),
        Ok(_) => Err(NamingError::NotUnique(face.to_string(), "its name finds other faces".into())),
        Err(u) => Err(NamingError::NotUnique(face.to_string(), u.message)),
    }
}

/// A persistent name for an edge of the body, checked to resolve back to that edge.
pub(crate) fn name_edge(edge: EdgeId, view: &View, names: &NameMap) -> Result<EdgeRef, NamingError> {
    let info = view.topology.edge(edge).ok_or_else(|| NamingError::NotInModel(edge.to_string()))?;
    let [a, b] = info.faces.as_slice() else {
        return Err(NamingError::NotUnique(edge.to_string(), format!("it bounds {} faces", info.faces.len())));
    };
    let faces = match construction_names(info, view, names) {
        Some(faces) => faces,
        None => [origin_name(*a, view, names)?, origin_name(*b, view, names)?],
    };
    let mut r = EdgeRef {
        disambiguate: false,
        faces: Box::new(faces),
        fingerprint: EdgeFingerprint::of(info),
        piece: None,
        label: Box::default(),
    };
    let mut resolved = resolve_edge(&r, view, names);
    let supports = [r.faces[0].fingerprint.surface, r.faces[1].fingerprint.surface];
    if info.curve == CurveKind::Line
        && matches!(
            supports,
            [SurfaceKind::Cylinder, SurfaceKind::Cylinder]
                | [SurfaceKind::Cylinder, SurfaceKind::Plane]
                | [SurfaceKind::Plane, SurfaceKind::Cylinder]
        )
        && matches!(&resolved, Err(Unresolved { reason: RepairReason::Ambiguous, .. }))
    {
        r.disambiguate = true;
        resolved = resolve_edge(&r, view, names);
    }
    // Other split edges follow the faces at their ends, never their position along a curve.
    if !r.disambiguate && matches!(&resolved, Err(Unresolved { reason: RepairReason::Ambiguous, .. })) {
        let mut ends: Vec<FaceRef> = Vec::new();
        for face in end_faces(info, view) {
            let named = origin_name(face, view, names)?;
            if !ends.iter().any(|end| end.same_face(&named)) {
                ends.push(named);
            }
        }
        r.piece = Some(Box::new(EdgePiece { ends }));
        resolved = resolve_edge(&r, view, names);
    }
    // A file can give two faces several common edges of any kind, such as both halves of a rim.
    let imported = [a, b].iter().all(|id| {
        view.topology.face(**id).is_some_and(|face| {
            face.accuracy != FaceAccuracy::Exact
                && face.origins.iter().any(|origin| matches!(origin.role, FaceRole::Imported { .. }))
        })
    });
    if (imported
        || matches!(
            supports,
            [SurfaceKind::Cylinder, SurfaceKind::Plane] | [SurfaceKind::Plane, SurfaceKind::Cylinder]
        ))
        && matches!(&resolved, Err(Unresolved { reason: RepairReason::Ambiguous, .. }))
    {
        // Two branches may end against the same faces. Only unchanged geometry
        // distinguishes them; moved supports or edges require another pick.
        r.disambiguate = true;
        r.piece = None;
        resolved = resolve_edge(&r, view, names);
    }
    match resolved {
        Ok(back) if back == edge => Ok(r),
        Ok(other) => Err(NamingError::NotUnique(edge.to_string(), format!("the name finds {other}"))),
        Err(u) => Err(NamingError::NotUnique(edge.to_string(), u.message)),
    }
}

/// The faces around every vertex, read in one pass: asking each vertex for its own would read
/// every edge for every vertex.
type Around = HashMap<VertexId, Vec<FaceId>>;

fn around(view: &View) -> Around {
    let mut out = Around::new();
    for edge in &view.topology.edges {
        for vertex in &edge.vertices {
            let faces = out.entry(*vertex).or_default();
            faces.extend(edge.faces.iter().filter(|face| !faces.contains(face)).copied().collect::<Vec<_>>());
        }
    }
    out
}

/// The faces a vertex's edges run to: those at their other ends that it does not touch itself.
fn beyond(vertex: VertexId, around: &Around, view: &View) -> Vec<FaceId> {
    let edges = view.topology.edges.iter().filter(|edge| edge.vertices.contains(&vertex));
    let ends = edges.flat_map(|edge| &edge.vertices).filter(|end| **end != vertex);
    let mut out: Vec<FaceId> = ends.filter_map(|end| around.get(end)).flatten().copied().collect();
    out.retain(|face| !around[&vertex].contains(face));
    out.sort_unstable();
    out.dedup();
    out
}

/// The vertices that touch every face `r` names, or a piece of it, in topology order.
fn vertices_where(r: &VertexRef, around: &Around, view: &View, names: &NameMap) -> Result<Vec<VertexId>, Unresolved> {
    let mut sets = Vec::with_capacity(r.faces.len());
    for face in &r.faces {
        let set = face_set(face, view, names)?;
        let info = |id: FaceId| view.topology.face(id).expect("face_set returns faces of the topology");
        let fits: Vec<FaceId> = set.iter().copied().filter(|id| mismatch(face, info(*id), names).is_none()).collect();
        if fits.is_empty() {
            let detail = mismatch(face, info(set[0]), names).unwrap_or_default();
            return Err(Unresolved {
                message: format!("the {} of {}: {detail}", face.generator, face.feature),
                reason: RepairReason::Mismatch { detail },
                candidates: Candidates::Listed(Vec::new()),
            });
        }
        sets.push(fits);
    }
    let touches = |id: &VertexId| {
        around.get(id).is_some_and(|at| sets.iter().all(|set| set.iter().any(|face| at.contains(face))))
    };
    Ok(view.topology.vertices.iter().map(|vertex| vertex.id).filter(touches).collect())
}

/// The one of `there` that `r` names by the faces around it, if they single it out.
fn vertex_among(r: &VertexRef, there: &[VertexId], around: &Around, view: &View, names: &NameMap) -> Option<VertexId> {
    let Some(piece) = r.piece.as_deref() else {
        return if let [one] = there { Some(*one) } else { None };
    };
    let beyond: Vec<Vec<FaceId>> = there.iter().map(|vertex| beyond(*vertex, around, view)).collect();
    // A face that is gone tells nothing about any of them.
    let sets = |faces: &[FaceRef]| faces.iter().filter_map(|f| face_set(f, view, names).ok()).collect::<Vec<_>>();
    let runs = |i: usize, set: &Vec<FaceId>| set.iter().any(|face| beyond[i].contains(face));
    let (toward, away) = (sets(&piece.toward), sets(&piece.away));
    let left: Vec<usize> = (0..there.len()).filter(|i| !away.iter().any(|set| runs(*i, set))).collect();
    let told: Vec<_> = toward.iter().filter(|set| (0..there.len()).any(|i| runs(i, set))).collect();
    match left[..] {
        // The others are known by where they run. One alone has nothing to be told from.
        [one] if there.len() > 1 => Some(there[one]),
        _ if told.is_empty() => None,
        _ => match left.iter().filter(|i| told.iter().all(|set| runs(**i, set))).collect::<Vec<_>>()[..] {
            [one] => Some(there[*one]),
            _ => None,
        },
    }
}

/// How far, in millimetres, a vertex may be from where it was and count as not moved.
const SAME_SPOT: f64 = 1e-6;

/// The vertex a reference names: where all its faces meet. Where several lie, it is the one
/// whose edges run to the faces they ran to, or else the one that has not moved.
pub(crate) fn resolve_vertex(r: &VertexRef, view: &View, names: &NameMap) -> Result<VertexId, Unresolved> {
    let around = around(view);
    let there = vertices_where(r, &around, view, names)?;
    let unmoved = || {
        let at =
            |id: &VertexId| view.topology.vertex(*id).is_some_and(|v| v.position.distance(r.position) <= SAME_SPOT);
        match there.iter().copied().filter(at).collect::<Vec<_>>()[..] {
            [one] => Some(one),
            _ => None,
        }
    };
    if let Some(found) = vertex_among(r, &there, &around, view, names).or_else(unmoved) {
        return Ok(found);
    }
    let (reason, what) = match there[..] {
        [] => (RepairReason::Missing, "no vertex"),
        [_] => (RepairReason::Missing, "only another vertex"),
        _ => (RepairReason::Ambiguous, "several vertices"),
    };
    let label = if r.label.is_empty() { "the vertex" } else { r.label.as_str() };
    Err(Unresolved {
        reason,
        message: format!("{what} where {label} meet"),
        candidates: Candidates::Listed(Vec::new()),
    })
}

/// A persistent name for a vertex, checked to single it out by the faces around it. `label`
/// gives what each face is called.
pub(crate) fn name_vertex(
    vertex: VertexId,
    view: &View,
    names: &NameMap,
    label: impl Fn(FaceId) -> String,
) -> Result<VertexRef, NamingError> {
    let missing = || NamingError::NotInModel(vertex.to_string());
    let info = view.topology.vertex(vertex).ok_or_else(missing)?;
    let mut faces: Vec<FaceRef> = Vec::new();
    for face in info.edges.iter().filter_map(|edge| view.topology.edge(*edge)).flat_map(|edge| &edge.faces) {
        let named = FaceRef { label: label(*face), ..origin_name(*face, view, names)? };
        if !faces.iter().any(|other| other.same_face(&named)) {
            faces.push(named);
        }
    }
    let label = faces.iter().map(|f| f.label.clone()).collect::<Vec<_>>().join(" ∩ ");
    let mut r = VertexRef { faces, position: info.position, label, piece: None };
    let refused = |why: String| NamingError::NotUnique(vertex.to_string(), why);
    let around = around(view);
    let there = vertices_where(&r, &around, view, names).map_err(|u| refused(u.message))?;
    if there.len() > 1 {
        let runs = |id: VertexId| -> Vec<FaceRef> {
            beyond(id, &around, view).into_iter().filter_map(|face| origin_name(face, view, names).ok()).collect()
        };
        let own = runs(vertex);
        let others: Vec<Vec<FaceRef>> = there.iter().filter(|id| **id != vertex).map(|id| runs(*id)).collect();
        let has = |list: &[FaceRef], face: &FaceRef| list.iter().any(|other| other.same_face(face));
        let toward = own.iter().filter(|face| others.iter().any(|other| !has(other, face))).cloned().collect();
        let mut away: Vec<FaceRef> = Vec::new();
        for face in others.iter().flatten() {
            if !has(&own, face) && !has(&away, face) {
                away.push(face.clone());
            }
        }
        r.piece = Some(Box::new(VertexPiece { toward, away }));
    }
    match vertex_among(&r, &there, &around, view, names) {
        Some(found) if found == vertex => Ok(r),
        _ => Err(refused("another vertex touches the same faces".into())),
    }
}

/// The generator and ordinal of a face a feature made, for labels.
pub(crate) fn origin_label(face: FaceId, view: &View, names: &NameMap) -> Option<(FeatureId, Generator, u32)> {
    origin_name(face, view, names).ok().map(|r| (r.feature, r.generator, r.ordinal))
}

/// Every face reference in a saved value, in order: plane, limit and draft faces, both
/// faces of each edge reference and the faces of each vertex reference. It reads the
/// value's saved form, so a feature kind added later is covered without a list here to
/// keep up to date.
pub fn face_refs(value: &impl serde::Serialize) -> Vec<FaceRef> {
    let mut out = Vec::new();
    if let Ok(mut value) = serde_json::to_value(value) {
        each_face_ref(&mut value, &mut |face| {
            out.push(face);
            None
        });
    }
    out
}

/// Changes the face references in a saved value to what `change` gives for them. Leaves the value
/// as it is when that is nothing.
pub(crate) fn change_face_refs<T: Serialize + serde::de::DeserializeOwned>(
    value: &mut T,
    mut change: impl FnMut(&FaceRef) -> Option<FaceRef>,
) {
    let Ok(mut saved) = serde_json::to_value(&*value) else { return };
    let mut changed = false;
    each_face_ref(&mut saved, &mut |face| {
        let new = change(&face);
        changed |= new.is_some();
        new
    });
    if changed && let Ok(new) = serde_json::from_value(saved) {
        *value = new;
    }
}

/// Gives `visit` every face reference in a value's saved form, and puts back the one it answers.
fn each_face_ref(value: &mut serde_json::Value, visit: &mut impl FnMut(FaceRef) -> Option<FaceRef>) {
    match value {
        serde_json::Value::Object(object) => {
            let shaped = ["feature", "generator", "fingerprint"].iter().all(|key| object.contains_key(*key));
            if shaped && let Ok(face) = serde_json::from_value::<FaceRef>(serde_json::Value::Object(object.clone())) {
                if let Some(new) = visit(face).and_then(|new| serde_json::to_value(new).ok()) {
                    *value = new;
                }
                return;
            }
            object.values_mut().for_each(|item| each_face_ref(item, visit));
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|item| each_face_ref(item, visit)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::{Aabb, FaceRole, OpTag};

    #[test]
    fn every_face_reference_in_a_definition_is_found() {
        let imported = |ordinal| FaceRef {
            feature: FeatureId(1),
            generator: Generator::Imported { sha256: "old".into() },
            ordinal,
            of: SourceFaces::default(),
            fingerprint: FaceFingerprint {
                surface: SurfaceKind::Plane,
                normal: Some(Vec3::Z),
                centroid: Vec3::ZERO,
                area: 1.0,
            },
            label: "Import1 · Face 3".into(),
        };
        let other = FaceRef { feature: FeatureId(2), generator: Generator::EndCap, ..imported(0) };
        let edge = |a: FaceRef, b: FaceRef| EdgeRef {
            faces: Box::new([a, b]),
            fingerprint: EdgeFingerprint { curve: CurveKind::Line, midpoint: Vec3::ZERO, length: 1.0 },
            disambiguate: false,
            piece: None,
            label: Box::default(),
        };
        let kind = crate::FeatureKind::Fillet(crate::BlendFeature {
            edges: vec![edge(imported(2), other.clone()), edge(other.clone(), imported(7))],
            size: 1.0,
            other_distance: None,
            fillet_style: Default::default(),
        });
        assert_eq!(face_refs(&kind), vec![imported(2), other.clone(), other, imported(7)]);
    }

    fn origin(tag: &str, role: FaceRole) -> Origin {
        Origin { tag: OpTag::new(tag), role }
    }

    fn face(id: u64, z: f64, origins: Vec<Origin>) -> FaceInfo {
        FaceInfo {
            id: FaceId::from_raw(id),
            surface: SurfaceKind::Plane,
            accuracy: soliddraft_kernel_api::FaceAccuracy::Unknown,
            area: 1.0,
            centroid: Vec3::new(id as f64, 0.0, z),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            edges: Vec::new(),
            normal: Some(Vec3::Z),
            origins,
        }
    }

    fn topology(faces: Vec<FaceInfo>) -> Topology {
        Topology {
            kind: soliddraft_kernel_api::BodyKind::Solid,
            faces,
            edges: Vec::new(),
            vertex_count: 0,
            vertices: Vec::new(),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::new(1.0, 1.0, 1.0) },
            display_chord_height: None,
            index: Default::default(),
        }
    }

    fn carrier(id: u64, z: f64, origins: Vec<Origin>) -> FaceCarrier {
        FaceCarrier {
            id: FaceId::from_raw(id),
            surface: SurfaceKind::Plane,
            normal: Some(Vec3::Z),
            on_plane: Some(Vec3::new(3.0, 4.0, z)),
            axis: None,
            origins,
        }
    }

    #[test]
    fn carriers_answer_only_clean_planes_and_leave_the_rest_to_the_topology() {
        let cap = origin("F2.r0.sweep", FaceRole::EndCap);
        let named = Names::from(vec![NamedFace::new(cap.clone(), Generator::EndCap, 0)]);
        let names: NameMap = [(FeatureId(2), &named)].into_iter().collect();
        let r = FaceRef {
            feature: FeatureId(2),
            generator: Generator::EndCap,
            ordinal: 0,
            of: SourceFaces::default(),
            fingerprint: FaceFingerprint::of(&face(1, 10.0, vec![])),
            label: String::new(),
        };
        let plane = |faces: &[FaceCarrier]| carrier_plane(&r, faces, &names).map(|(_, n, p)| (n, p));
        let whole = carrier(1, 10.0, vec![cap.clone()]);
        assert_eq!(plane(std::slice::from_ref(&whole)), whole.normal.zip(whole.on_plane));
        // The pieces of a split face give one plane, whichever comes first.
        let piece = carrier(2, 10.0, vec![cap.clone()]);
        assert_eq!(plane(&[whole.clone(), piece.clone()]), whole.normal.zip(whole.on_plane));
        assert_eq!(plane(&[piece.clone(), whole.clone()]), piece.normal.zip(piece.on_plane));
        // Each of these needs a display area or centroid, or may take its bits from one.
        let refused = [
            ("the origin is gone", vec![carrier(1, 10.0, vec![])]),
            ("pieces lie in two planes", vec![whole.clone(), carrier(2, 12.0, vec![cap.clone()])]),
            ("a plane through the origin", vec![carrier(1, 0.0, vec![cap.clone()])]),
            ("the face turned over", vec![FaceCarrier { normal: Some(-Vec3::Z), ..whole.clone() }]),
            ("the face is curved", vec![FaceCarrier { normal: None, on_plane: None, ..whole.clone() }]),
            ("the surface changed", vec![FaceCarrier { surface: SurfaceKind::Cylinder, ..whole.clone() }]),
            ("a tilted plane", vec![FaceCarrier { normal: Some(Vec3::new(0.0, 0.6, 0.8)), ..whole.clone() }]),
        ];
        for (why, faces) in refused {
            assert_eq!(plane(&faces), None, "{why}");
        }
    }

    /// A reader may have had no name for a face's surface. A reference from then fits the kind
    /// the file states and no other, and one to a face of any other origin fits none: an
    /// elliptic wall is `Other` for good, so it has changed when it is a plane.
    #[test]
    fn only_a_reread_import_brings_the_kind_of_a_reference_up_to_date() {
        let made = origin("F2.import", FaceRole::Imported { key: "#7".into() });
        let wall = |surface| {
            let normal = (surface == SurfaceKind::Plane).then_some(Vec3::Z);
            FaceInfo { surface, normal, ..face(1, 10.0, vec![made.clone()]) }
        };
        let resolved = |stated: Option<SurfaceKind>, now: SurfaceKind| {
            let named = Names::from(vec![NamedFace { stated, ..NamedFace::new(made.clone(), Generator::Other, 0) }]);
            let names: NameMap = [(FeatureId(2), &named)].into_iter().collect();
            let r = FaceRef {
                feature: FeatureId(2),
                generator: Generator::Other,
                ordinal: 0,
                of: SourceFaces::default(),
                fingerprint: FaceFingerprint::of(&wall(SurfaceKind::Other)),
                label: String::new(),
            };
            let body = topology(vec![wall(now)]);
            let view = View::new(&body);
            let found = resolve_face(&r, &view, &names).map_err(|broken| broken.message);
            assert_eq!(found.is_ok(), resolve_faces(&r, &view, &names).is_ok());
            assert_eq!(found.is_ok(), resolve_plane(&r, &view, &names).is_ok());
            let face = &body.faces[0];
            let carrier = FaceCarrier {
                id: face.id,
                surface: face.surface,
                normal: face.normal,
                on_plane: None,
                axis: None,
                origins: face.origins.clone(),
            };
            assert_eq!(found.is_ok(), carrier_face(&r, &[carrier], &names).is_some());
            found
        };
        // The elliptic wall of an extrusion, or of an import whose file states no more.
        let broken = resolved(None, SurfaceKind::Plane).unwrap_err();
        assert!(broken.ends_with("the face became Plane instead of Other"), "{broken}");
        assert!(resolved(None, SurfaceKind::Other).is_ok());
        // The file states a cylinder. What a later feature makes of it is another matter.
        assert!(resolved(Some(SurfaceKind::Cylinder), SurfaceKind::Cylinder).is_ok());
        assert!(resolved(Some(SurfaceKind::Cylinder), SurfaceKind::Other).is_ok());
        assert!(resolved(Some(SurfaceKind::Cylinder), SurfaceKind::Plane).is_err());
    }

    #[test]
    fn names_resolve_by_origin_through_splits_and_merges() {
        let plate = origin("F2.r0.sweep", FaceRole::EndCap);
        let tab = origin("F4.r0.sweep", FaceRole::EndCap);
        let named = Names::from(vec![NamedFace::new(plate.clone(), Generator::EndCap, 0)]);
        let tab_named = Names::from(vec![NamedFace::new(tab.clone(), Generator::EndCap, 0)]);
        let names: NameMap = [(FeatureId(2), &named), (FeatureId(4), &tab_named)].into_iter().collect();
        // The plate's top merged with the tab's: one face with both origins.
        let merged = topology(vec![face(1, 10.0, vec![plate.clone(), tab.clone()]), face(2, 0.0, vec![])]);
        let view = View::new(&merged);
        let r = name_face(FaceId::from_raw(1), &view, &names).unwrap();
        assert_eq!((r.feature, &r.generator), (FeatureId(2), &Generator::EndCap), "the earliest feature names it");
        assert_eq!(resolve_face(&r, &view, &names).unwrap(), FaceId::from_raw(1));
        // A later cut split it into two coplanar pieces: one sketch plane, two faces.
        let split = topology(vec![face(3, 10.0, vec![plate.clone()]), face(4, 10.0, vec![plate.clone(), tab])]);
        let view = View::new(&split);
        assert_eq!(resolve_plane(&r, &view, &names).unwrap(), FaceId::from_raw(3));
        assert!(matches!(resolve_face(&r, &view, &names).unwrap_err().reason, RepairReason::Ambiguous));
        assert_eq!(resolve_faces(&r, &view, &names).unwrap().len(), 2);
        // Pieces in different planes are not one sketch plane.
        let apart = topology(vec![face(3, 10.0, vec![plate.clone()]), face(4, 12.0, vec![plate])]);
        let view = View::new(&apart);
        assert!(matches!(resolve_plane(&r, &view, &names).unwrap_err().reason, RepairReason::Ambiguous));
        // Nothing carries the origin any more.
        let gone = topology(vec![face(5, 10.0, vec![])]);
        let view = View::new(&gone);
        assert!(matches!(resolve_plane(&r, &view, &names).unwrap_err().reason, RepairReason::Missing));
    }

    #[test]
    fn shared_face_pair_names_an_unchanged_generator_but_never_guesses_after_a_move() {
        for curve in [CurveKind::Line, CurveKind::Circle, CurveKind::Spline, CurveKind::Other] {
            let a = origin("F2", FaceRole::Other);
            let b = origin("F4", FaceRole::Other);
            let a_names = Names::from(vec![NamedFace::new(a.clone(), Generator::Other, 0)]);
            let b_names = Names::from(vec![NamedFace::new(b.clone(), Generator::Other, 0)]);
            let names: NameMap = [(FeatureId(2), &a_names), (FeatureId(4), &b_names)].into_iter().collect();
            let mut sides = vec![face(1, 6.0, vec![a]), face(2, 6.0, vec![b])];
            sides[0].surface = SurfaceKind::Cylinder;
            sides[0].normal = None;
            sides[1].normal = Some(Vec3::Y);
            let mut body = topology(sides);
            body.edges = [-4.0, 4.0]
                .into_iter()
                .enumerate()
                .map(|(index, x)| EdgeInfo {
                    id: EdgeId::from_raw(index as u64 + 1),
                    curve,
                    length: 12.0,
                    midpoint: Vec3::new(x, 3.0, 6.0),
                    bbox: Aabb { min: Vec3::new(x, 3.0, 0.0), max: Vec3::new(x, 3.0, 12.0) },
                    faces: vec![FaceId::from_raw(1), FaceId::from_raw(2)],
                    construction_origins: None,
                    vertices: vec![],
                })
                .collect();
            let selected = EdgeId::from_raw(2);
            let reference = name_edge(selected, &View::new(&body), &names).unwrap();
            assert!(reference.disambiguate);
            let saved = serde_json::to_string(&reference).unwrap();
            let reference: EdgeRef = serde_json::from_str(&saved).unwrap();
            assert_eq!(resolve_edge(&reference, &View::new(&body), &names).unwrap(), selected);
            let mut unique = body.clone();
            unique.edges.retain(|edge| edge.id == selected);
            let legacy = if curve == CurveKind::Other {
                // A frozen legacy-format reference, without the optional branch fields.
                serde_json::from_str::<EdgeRef>(
                    r#"{
                    "faces": [
                        {"feature":2,"generator":{"kind":"other"},"fingerprint":{
                            "surface":"cylinder","centroid":[1,0,6],"area":1}},
                        {"feature":4,"generator":{"kind":"other"},"fingerprint":{
                            "surface":"plane","normal":[0,1,0],"centroid":[2,0,6],"area":1}}
                    ],
                    "fingerprint":{"curve":"other","midpoint":[4,3,6],"length":12}
                }"#,
                )
                .unwrap()
            } else {
                name_edge(selected, &View::new(&unique), &names).unwrap()
            };
            assert!(!legacy.disambiguate);
            assert_eq!(legacy.fingerprint.curve, curve);
            assert_eq!(resolve_edge(&legacy, &View::new(&unique), &names).unwrap(), selected);
            for edge in &mut unique.edges {
                edge.midpoint.x += 8.0;
            }
            for face in unique.faces.iter_mut() {
                face.centroid.x += 8.0;
            }
            assert_eq!(
                resolve_edge(&legacy, &View::new(&unique), &names).unwrap(),
                selected,
                "single-edge references retain their existing behavior"
            );
            let mut moved = body.clone();
            for edge in &mut moved.edges {
                edge.midpoint.x += 8.0;
            }
            for face in &mut moved.faces {
                face.centroid.x += 8.0;
            }
            assert!(
                matches!(
                    resolve_edge(&reference, &View::new(&moved), &names).unwrap_err().reason,
                    RepairReason::Ambiguous
                ),
                "a different branch at the old point must not steal the reference"
            );
            let mut lost = moved.clone();
            lost.edges.retain(|edge| edge.id != selected);
            assert!(
                resolve_edge(&reference, &View::new(&lost), &names).is_err(),
                "the surviving opposite branch must not take a missing generator's reference"
            );
            body.edges[0].midpoint = body.edges[1].midpoint;
            assert!(
                matches!(
                    resolve_edge(&reference, &View::new(&body), &names).unwrap_err().reason,
                    RepairReason::Ambiguous
                ),
                "equal fingerprints stay ambiguous"
            );
        }
    }
}
