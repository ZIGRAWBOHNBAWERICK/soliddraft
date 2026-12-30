//! Finding faces, edges, vertices and reference planes, and proving what they support at a
//! pinned revision: a plane, an axis or a point.
//!
//! A proof belongs to a document, a revision and a face. It comes from the part rebuilt on
//! the kernel from that revision's bytes, never from a display copy, so a cached picture
//! can be shown but never proves a mate. Selectors are for commands: what is stored is the
//! part's persistent [`FaceRef`], or the datum or feature id of a reference plane.
//!
//! A reference plane is proved from its definition: a datum plane is exact, and a plane
//! feature is its datum or source plane moved by its stored offset, added in rationals. A
//! plane feature on a face is refused; the face itself can be mated. A face's axis or a
//! point comes from [`Kernel::entity_support`](soliddraft_kernel_api::Kernel::entity_support),
//! which reads the native definition exactly or refuses.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use num_rational::BigRational;
use num_traits::{Signed, Zero};
use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_kernel_api::{
    Axis, BodyId, CurveKind, EdgeId, ExactAxisPlane, ExactRadius, ExactRational, ExactSupport, FaceId, KernelError,
    SupportEntity, SupportSource, SurfaceKind, Topology, VertexId,
};
use soliddraft_model::{
    DatumPlane, Document as PartDocument, EdgeRef, FaceRef, FeatureId, FeatureKind, Generator, RepairNeeded,
    RepairReason, SketchPlane, SourceFaces, VertexRef,
};

use crate::cuts::shape::apply_features;
use crate::document::AssemblyDocument;
use crate::mates::{Entity, MateRefusal, PartPlane, RefusalCode, StoredSupport, datum_normal};
use crate::path::{ComponentId, OccurrencePath};
use crate::schema::Assembly;

/// How many rebuilt parts a document keeps for proofs.
const PARTS_KEPT: usize = 16;

/// Which kind of face a selector asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratorChoice {
    /// An extrusion's cap in the sketch plane.
    StartCap,
    /// An extrusion's cap at its far end.
    EndCap,
    /// A side swept from a sketch entity.
    Side,
}

impl GeneratorChoice {
    fn matches(self, generator: &Generator) -> bool {
        match self {
            GeneratorChoice::StartCap => *generator == Generator::StartCap,
            GeneratorChoice::EndCap => *generator == Generator::EndCap,
            GeneratorChoice::Side => matches!(generator, Generator::Side { .. }),
        }
    }
}

/// How a command names a face. Each finds one face at command time or refuses.
#[derive(Clone, Debug, PartialEq)]
pub enum FaceSelector {
    /// The persistent name a pick carries.
    Picked(FaceRef),
    /// The face's current label, such as "Boss-Extrude1 · End cap".
    Label(String),
    /// A reference plane: a datum plane by its name, such as "Top plane", or a plane
    /// feature by its name.
    Plane(String),
    /// The face a feature's generator made; a side also says which way it looks.
    Generator {
        /// The feature's current name.
        feature: String,
        /// What made the face.
        generator: GeneratorChoice,
        /// The proven outward normal, to tell the sides apart.
        normal: Option<[f64; 3]>,
    },
    /// The persistent name a picked edge carries.
    PickedEdge(EdgeRef),
    /// The one edge between two faces, each named by its current label.
    Edge([String; 2]),
    /// The persistent name a picked vertex carries.
    PickedVertex(VertexRef),
    /// The one vertex where faces meet, each named by its current label.
    Vertex(Vec<String>),
}

/// A face of a part, placed in the root or inside a sub-assembly.
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointSelector {
    /// The part's occurrence.
    pub path: OccurrencePath,
    /// The face.
    pub face: FaceSelector,
}

/// A plane proven on one revision of a part.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlaneProof {
    /// The part.
    pub document: DocumentId,
    /// The revision it was proven on.
    pub revision: ContentHash,
    /// That revision's geometry hash.
    pub geometry: ContentHash,
    /// The plane in the part's frame.
    pub plane: ExactAxisPlane,
    /// The face's label at that revision.
    pub label: String,
}

/// What a face, edge, vertex or reference plane supports, proven on one revision of a part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportProof {
    /// The part.
    pub document: DocumentId,
    /// The revision it was proven on.
    pub revision: ContentHash,
    /// That revision's geometry hash.
    pub geometry: ContentHash,
    /// The plane, axis or point in the part's frame.
    pub support: ExactSupport,
    /// The entity's label at that revision.
    pub label: String,
}

impl SupportProof {
    /// What a mate stores of it for the solver's status: the axis or point, as doubles.
    pub(crate) fn stored(&self) -> Option<StoredSupport> {
        use crate::mates::solver::{nearest, rational};
        let f = |c: &ExactRational| rational(c).map_or(f64::NAN, |r| nearest(&r));
        let r = |r: &Option<ExactRadius>| r.as_ref().map(|r| (f(&r.squared).sqrt(), r.outward));
        match &self.support {
            ExactSupport::Enclosed(support) => Some(StoredSupport::Enclosed { support: support.clone() }),
            ExactSupport::Plane(_) => None,
            ExactSupport::Axis(a) => {
                let (radius, outward) = r(&a.radius).map_or((None, None), |(v, o)| (Some(v), o));
                Some(StoredSupport::Axis {
                    direction: a.direction(),
                    through: a.through.each_ref().map(f),
                    radius,
                    outward: outward.or(a.slope.as_ref().map(|s| s.outward)),
                    slope: a.slope.as_ref().map(|s| f(&s.gain)),
                })
            }
            ExactSupport::Point(p) => {
                let (radius, outward) = r(&p.radius).map_or((None, None), |(v, o)| (Some(v), o));
                Some(StoredSupport::Point { at: p.at.each_ref().map(f), radius, outward })
            }
        }
    }
}

/// A profile proven on one revision of a part: the centre of a planar face's outline, a
/// rectangle, a regular polygon or a circle, or of a circular edge, with its plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProfileProof {
    /// The plane's outward normal, or a circular edge's direction.
    pub normal: [i8; 3],
    /// Where the plane lies along `normal`.
    pub offset: BigRational,
    /// The centre: a circle's, or the average of a polygon's corners.
    pub centre: [BigRational; 3],
    /// A polygon's number of sides; `None` for a circle.
    pub sides: Option<u32>,
    /// A polygon's edge directions, for lining two up: from corners the sketch placed, so
    /// read as doubles.
    pub edges: Vec<[f64; 3]>,
    /// The entity's label at that revision.
    pub label: String,
}

/// A straight slot proven on one revision of a part: two parallel walls closed by two round
/// ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SlotProof {
    /// The direction the round ends' axes run: the first end's cylinder's own.
    pub depth: [i8; 3],
    /// A point on each round end's axis, the one nearer the negative side of the run first.
    pub ends: [[BigRational; 3]; 2],
    /// The round ends' radius squared.
    pub radius_squared: BigRational,
    /// The face's label at that revision.
    pub label: String,
}

/// One piece of an outline: a line or an arc from `from` to the next piece's `from`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OutlinePiece {
    /// Where it starts: a corner of the outline.
    pub from: [BigRational; 3],
    /// For an arc: its centre, its radius squared and whether it turns anticlockwise about
    /// the outline's normal. A whole circle is an arc that starts where it ends.
    pub arc: Option<([BigRational; 3], BigRational, bool)>,
    /// For a spline: its definition, from this corner to the next.
    pub spline: Option<crate::mates::StoredSpline>,
}

/// The outline of a planar face read exactly, as a Path or a Cam reads it: its plane and
/// its pieces in order round it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OutlineProof {
    /// The plane's outward normal, each component -1, 0 or 1.
    pub normal: [i8; 3],
    /// The plane's offset along the normal.
    pub offset: BigRational,
    /// The pieces, round the outline.
    pub pieces: Vec<OutlinePiece>,
    /// The face's label at that revision.
    pub label: String,
}

/// An arc slot read exactly: its walls' common axis, its centre line's radius and its round
/// ends, the slot running anticlockwise about `depth` from the first end to the second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ArcSlotProof {
    /// The axes' direction, each component -1, 0 or 1.
    pub depth: [i8; 3],
    /// A point on the walls' common axis.
    pub centre: [BigRational; 3],
    /// The centre line's radius.
    pub radius: BigRational,
    /// A point on each round end's axis.
    pub ends: [[BigRational; 3]; 2],
    /// The round ends' radius.
    pub end_radius: BigRational,
    /// The face's label at that revision.
    pub label: String,
}

/// What a Profile Center, a Slot, a Path or a Cam reads of a face or edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Shape {
    Profile(ProfileProof),
    Slot(SlotProof),
    ArcSlot(Box<ArcSlotProof>),
    Outline(OutlineProof),
}

/// Which shape to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum ShapeKind {
    Profile,
    Slot,
    Outline,
}

impl StoredSupport {
    /// The shape this stored support asks a proof to read, when it is one.
    pub(crate) fn shape(&self) -> Option<ShapeKind> {
        match self {
            StoredSupport::Profile { .. } => Some(ShapeKind::Profile),
            StoredSupport::Slot { .. } | StoredSupport::ArcSlot { .. } => Some(ShapeKind::Slot),
            StoredSupport::Outline { .. } => Some(ShapeKind::Outline),
            StoredSupport::Enclosed { .. } | StoredSupport::Axis { .. } | StoredSupport::Point { .. } => None,
        }
    }
}

impl Shape {
    /// What a mate stores of it for the solver's status, as doubles.
    pub(crate) fn stored(&self) -> StoredSupport {
        use crate::mates::solver::nearest;
        match self {
            Shape::Profile(p) => {
                StoredSupport::Profile { normal: p.normal, centre: p.centre.each_ref().map(nearest), sides: p.sides }
            }
            Shape::Slot(s) => StoredSupport::Slot {
                depth: s.depth,
                ends: s.ends.each_ref().map(|e| e.each_ref().map(nearest)),
                radius: nearest(&s.radius_squared).sqrt(),
            },
            Shape::ArcSlot(s) => StoredSupport::ArcSlot {
                depth: s.depth,
                centre: s.centre.each_ref().map(nearest),
                radius: nearest(&s.radius),
                ends: s.ends.each_ref().map(|e| e.each_ref().map(nearest)),
                end_radius: nearest(&s.end_radius),
            },
            Shape::Outline(o) => StoredSupport::Outline {
                normal: o.normal,
                offset: nearest(&o.offset),
                pieces: o
                    .pieces
                    .iter()
                    .map(|p| crate::mates::StoredPiece {
                        from: p.from.each_ref().map(nearest),
                        centre: p.arc.as_ref().map(|(c, _, _)| c.each_ref().map(nearest)),
                        radius: p.arc.as_ref().map(|(_, r, _)| nearest(r).sqrt()),
                        anticlockwise: p.arc.as_ref().is_some_and(|(_, _, ccw)| *ccw),
                        spline: p.spline.clone(),
                    })
                    .collect(),
            },
        }
    }
}

/// What a proof is of on its part.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum Proved {
    Face(FeatureId, Generator, u32, SourceFaces),
    Datum(DatumPlane),
    Plane(FeatureId),
    /// An edge or a vertex, by its reference as JSON.
    Named(String),
}

pub(crate) type PartKey = (DocumentId, ContentHash, Option<ConfigurationId>);
type PlaneKey = (DocumentId, ContentHash, Option<ConfigurationId>, Proved);
type ShapeKey = (DocumentId, ContentHash, Option<ConfigurationId>, ShapeKind, String);

/// Proofs and the rebuilt parts behind them. All of it is derived: dropping it changes
/// nothing but how soon the next proof comes.
#[derive(Clone, Default)]
pub(crate) struct Proofs {
    parts: HashMap<PartKey, Arc<Mutex<PartDocument>>>,
    supports: HashMap<PlaneKey, SupportProof>,
    shapes: HashMap<ShapeKey, Shape>,
    /// The round holes of the parts asked for.
    pub bores: crate::fasteners::Bores,
    /// Why a part could not be read, so that a drag does not look for its file at every step.
    /// Forgotten whenever an operation starts: the file may be back.
    pub unread: HashMap<PartKey, MateRefusal>,
    /// The parts that could not be read, by name, in the operation under way. What looks for a
    /// file again does not forget them: the operation puts them in its own result
    /// ([`AssemblyDocument::noting_missed`]).
    pub missed: BTreeSet<String>,
    /// Whether what a mirror was asked to copy has a hand.
    pub hands: HashMap<String, crate::part_ops::Hand>,
    /// How many parts were rebuilt for proofs.
    pub built: usize,
}

/// What was proved, without the rebuilt parts: another copy of the document takes it as its own,
/// since a proof is of a revision, whichever reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Known {
    supports: Vec<(PlaneKey, SupportProof)>,
    shapes: Vec<(ShapeKey, Shape)>,
}

impl Proofs {
    pub(crate) fn known(&self) -> Known {
        Known {
            supports: self.supports.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            shapes: self.shapes.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }

    pub(crate) fn learn(&mut self, known: Known) {
        self.supports.extend(known.supports);
        self.shapes.extend(known.shapes);
    }
}

fn unavailable(message: String) -> MateRefusal {
    MateRefusal::new(RefusalCode::ProofUnavailable, message)
}

fn support_key(id: DocumentId, r: &DocRef, entity: &Entity) -> PlaneKey {
    let what = match entity {
        Entity::Face(face) => Proved::Face(face.feature, face.generator.clone(), face.ordinal, face.of.clone()),
        Entity::Plane(PartPlane::Datum { datum }) => Proved::Datum(*datum),
        Entity::Plane(PartPlane::Feature { feature, .. }) => Proved::Plane(*feature),
        Entity::Edge(edge) => Proved::Named(serde_json::to_string(edge).unwrap_or_default()),
        Entity::Vertex(vertex) => Proved::Named(serde_json::to_string(vertex).unwrap_or_default()),
    };
    (id, r.pinned.clone(), r.configuration.clone(), what)
}

fn shape_key(id: DocumentId, r: &DocRef, entity: &Entity, kind: ShapeKind) -> ShapeKey {
    (id, r.pinned.clone(), r.configuration.clone(), kind, format!("{entity:?}"))
}

impl AssemblyDocument {
    /// Whether `entity` at the revision `r` pins was proved before, as the profile or slot
    /// `kind` when one is given.
    pub(crate) fn is_proved(&self, r: &DocRef, entity: &Entity, kind: Option<ShapeKind>) -> bool {
        r.id.is_some_and(|id| match kind {
            Some(kind) => self.proofs.shapes.contains_key(&shape_key(id, r, entity, kind)),
            None => self.proofs.supports.contains_key(&support_key(id, r, entity)),
        })
    }

    /// What `work` gives, with the parts it could not read. An operation inside another keeps
    /// its own list and adds to the outer one.
    pub(crate) fn noting_missed<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> (T, BTreeSet<String>) {
        let outer = std::mem::take(&mut self.proofs.missed);
        let out = work(self);
        let missed = self.proofs.missed.clone();
        self.proofs.missed.extend(outer);
        (out, missed)
    }

    pub(crate) fn proof_part(&mut self, r: &DocRef) -> Result<Arc<Mutex<PartDocument>>, MateRefusal> {
        let id = r.id.ok_or_else(|| unavailable("the reference has no document id".into()))?;
        let key = (id, r.pinned.clone(), r.configuration.clone());
        if let Some(part) = self.proofs.parts.get(&key) {
            return Ok(part.clone());
        }
        // The part may be rebuilt already, to show it or to cut it.
        if let Some(part) = self.shown_exact(id, r) {
            self.keep_proof_part(key, part.clone());
            return Ok(part);
        }
        if let Some(refusal) = self.proofs.unread.get(&key).cloned() {
            self.proofs.missed.insert(self.source_name(r));
            return Err(refusal);
        }
        let read = self.read_proof_part(r);
        match &read {
            Ok(part) => {
                self.keep_proof_part(key, part.clone());
                self.proofs.built += 1;
            }
            Err(refusal) if refusal.code == RefusalCode::ProofUnavailable => {
                self.proofs.missed.insert(self.source_name(r));
                self.proofs.unread.insert(key, refusal.clone());
            }
            Err(_) => {}
        }
        read
    }

    /// The part `r` pins, rebuilt from its file.
    fn read_proof_part(&self, r: &DocRef) -> Result<Arc<Mutex<PartDocument>>, MateRefusal> {
        // A revision the assembly's cuts made is the pinned file with their features added.
        let (mut file, mut cuts) = (r.clone(), None);
        if let Some(cut) = self.cut_revisions.lock().expect("the revisions lock").get(&r.pinned) {
            file.pinned = cut.pinned.clone();
            cuts = Some(cut.features.clone());
        }
        let bytes = self.revision_bytes(&file).map_err(unavailable)?;
        let display = self.options.display.clone();
        let source = display
            .as_deref()
            .and_then(|d| d.kernel_source())
            .ok_or_else(|| unavailable("planes cannot be read from parts here".into()))?;
        let mut part = source.exact(&bytes, None).map_err(unavailable)?;
        if let Some(c) = &r.configuration {
            if !part.configuration_names().iter().any(|(id, _)| id == c) {
                let message = format!("{} has no configuration {}; choose one it has", r.path, c.0);
                return Err(MateRefusal::new(RefusalCode::UnsupportedConfiguration, message));
            }
            part.show_configuration(c).map_err(unavailable)?;
        }
        if let Some(features) = cuts {
            apply_features(&mut part, &features);
        }
        Ok(Arc::new(Mutex::new(part)))
    }

    pub(crate) fn keep_proof_part(&mut self, key: PartKey, part: Arc<Mutex<PartDocument>>) {
        if self.proofs.parts.len() == PARTS_KEPT {
            self.proofs.parts.clear();
        }
        self.proofs.parts.insert(key, part);
    }

    /// The proof of the plane `entity` lies on, at the revision `r` pins. An axis or a point
    /// is refused as `unsupported_plane`.
    pub(crate) fn prove(&mut self, r: &DocRef, entity: &Entity) -> Result<PlaneProof, MateRefusal> {
        let proof = self.prove_support(r, entity, None)?;
        match proof.support {
            ExactSupport::Plane(plane) => Ok(PlaneProof {
                document: proof.document,
                revision: proof.revision,
                geometry: proof.geometry,
                plane,
                label: proof.label,
            }),
            _ => Err(MateRefusal::new(
                RefusalCode::UnsupportedPlane,
                format!("{}: {} is not planar", r.path, entity.describe()),
            )),
        }
    }

    /// The proof of what `entity` supports at the revision `r` pins: a plane, an axis or a
    /// point. `stored` is what the mate recorded when it was made; a proof whose kind or
    /// direction differs refuses as `dangling_reference`.
    pub(crate) fn prove_support(
        &mut self,
        r: &DocRef,
        entity: &Entity,
        stored: Option<&StoredSupport>,
    ) -> Result<SupportProof, MateRefusal> {
        let id = r.id.ok_or_else(|| unavailable("the reference has no document id".into()))?;
        let key = support_key(id, r, entity);
        let proof = match self.proofs.supports.get(&key) {
            Some(proof) => proof.clone(),
            None => {
                let part = self.proof_part(r)?;
                let part = part.lock().expect("the part lock");
                let proof = match entity {
                    Entity::Plane(plane) => {
                        let p = reference_plane_proof(&part, r, id, plane)?;
                        SupportProof {
                            document: p.document,
                            revision: p.revision,
                            geometry: p.geometry,
                            support: ExactSupport::Plane(p.plane),
                            label: p.label,
                        }
                    }
                    _ => {
                        let (body, found) = on_part(&part, r, entity)?;
                        support_of(&part, r, id, body, found)?
                    }
                };
                drop(part);
                self.proofs.supports.insert(key, proof.clone());
                proof
            }
        };
        if let Entity::Plane(PartPlane::Feature { normal, .. }) = entity
            && !matches!(&proof.support, ExactSupport::Plane(p) if p.normal() == *normal)
        {
            let message = format!("{} now faces another way than when it was mated", proof.label);
            return Err(MateRefusal::new(RefusalCode::DanglingReference, message));
        }
        let changed = match (stored, &proof.support) {
            (None, _) => false,
            (Some(StoredSupport::Axis { direction, .. }), ExactSupport::Axis(a)) => a.direction() != *direction,
            (Some(StoredSupport::Point { .. }), ExactSupport::Point(_)) => false,
            (Some(StoredSupport::Enclosed { support: old }), ExactSupport::Enclosed(new)) => {
                std::mem::discriminant(old.as_ref()) != std::mem::discriminant(new.as_ref())
            }
            (Some(_), _) => true,
        };
        if changed {
            let message = format!("{} now lies another way than when it was mated", entity.describe());
            return Err(MateRefusal::new(RefusalCode::DanglingReference, message));
        }
        Ok(proof)
    }

    /// The axis or point a mate stores for `entity`, proven at the revision `r` pins.
    pub(crate) fn stored_support(&mut self, r: &DocRef, entity: &Entity) -> Result<Option<StoredSupport>, MateRefusal> {
        Ok(self.prove_support(r, entity, None)?.stored())
    }

    /// The profile or slot `entity` bounds at the revision `r` pins. `stored` is what the
    /// mate recorded when it was made; one whose plane or slot now faces another way refuses
    /// as `dangling_reference`.
    pub(crate) fn prove_shape(
        &mut self,
        r: &DocRef,
        entity: &Entity,
        kind: ShapeKind,
        stored: Option<&StoredSupport>,
    ) -> Result<Shape, MateRefusal> {
        let id = r.id.ok_or_else(|| unavailable("the reference has no document id".into()))?;
        let key = shape_key(id, r, entity, kind);
        let shape = match self.proofs.shapes.get(&key) {
            Some(shape) => shape.clone(),
            None => {
                let part = self.proof_part(r)?;
                let part = part.lock().expect("the part lock");
                if let Entity::Plane(_) = entity {
                    let what = match kind {
                        ShapeKind::Profile => "Profile Center reads a planar face or a circular edge",
                        ShapeKind::Slot => "Slot reads a wall or a round end of a straight slot",
                        ShapeKind::Outline => "Path and Cam read a planar face whose outline is the path or the cam",
                    };
                    return Err(MateRefusal::new(
                        RefusalCode::UnsupportedReference,
                        format!("{}: {what}, not a reference plane", r.path),
                    ));
                }
                let (body, found) = on_part(&part, r, entity)?;
                let shape = match kind {
                    ShapeKind::Profile => Shape::Profile(profile_of(&part, r, body, found)?),
                    ShapeKind::Slot => slot_of(&part, r, body, found)?,
                    ShapeKind::Outline => Shape::Outline(outline_of(&part, r, body, found)?),
                };
                drop(part);
                self.proofs.shapes.insert(key, shape.clone());
                shape
            }
        };
        let changed = match (stored, &shape) {
            (Some(StoredSupport::Profile { normal, .. }), Shape::Profile(p)) => p.normal != *normal,
            (Some(StoredSupport::Slot { depth, .. }), Shape::Slot(s)) => s.depth != *depth,
            (Some(StoredSupport::ArcSlot { depth, .. }), Shape::ArcSlot(s)) => s.depth != *depth,
            (Some(StoredSupport::Outline { normal, .. }), Shape::Outline(o)) => o.normal != *normal,
            (None, _) => false,
            (Some(_), _) => true,
        };
        if changed {
            let message = format!("{} now lies another way than when it was mated", entity.describe());
            return Err(MateRefusal::new(RefusalCode::DanglingReference, message));
        }
        Ok(shape)
    }

    /// The persistent name of the face or plane `selector` finds on the part `r` pins.
    pub(crate) fn select(&mut self, r: &DocRef, selector: &FaceSelector) -> Result<Entity, MateRefusal> {
        let id = r.id.ok_or_else(|| unavailable("the reference has no document id".into()))?;
        let part = self.proof_part(r)?;
        let part = part.lock().expect("the part lock");
        if let FaceSelector::Plane(name) = selector {
            let name = name.trim();
            let datum = [DatumPlane::Top, DatumPlane::Front, DatumPlane::Right]
                .into_iter()
                .filter(|d| part.datum_name(*d).eq_ignore_ascii_case(name) || d.label().eq_ignore_ascii_case(name));
            let features = part.features().iter().filter(|f| f.kind.is_plane() && f.name.eq_ignore_ascii_case(name));
            let mut found: Vec<PartPlane> = datum.map(|datum| PartPlane::Datum { datum }).collect();
            for f in features {
                let plane = PartPlane::Feature { feature: f.id, normal: [0; 3] };
                let proof = reference_plane_proof(&part, r, id, &plane)?;
                found.push(PartPlane::Feature { feature: f.id, normal: proof.plane.normal() });
            }
            return match found.len() {
                1 => Ok(Entity::Plane(found.remove(0))),
                0 => {
                    Err(MateRefusal::new(RefusalCode::NoSuchFace, format!("{} has no reference plane {name}", r.path)))
                }
                _ => Err(MateRefusal::new(
                    RefusalCode::AmbiguousReference,
                    format!("{} has several reference planes named {name}", r.path),
                )),
            };
        }
        let bodies: Vec<BodyId> = part.live_bodies().into_iter().map(|(_, body)| body).collect();
        if bodies.is_empty() {
            return Err(unavailable(format!("{} has no body", r.path)));
        }
        let labels: Vec<_> = bodies
            .iter()
            .flat_map(|body| part.face_labels(*body).into_iter().map(|(face, label)| (*body, face, label)))
            .collect();
        // Entities are numbered apart in every body, so what two faces share is on one of them.
        let topologies = || {
            let each = bodies.iter().map(|body| part.kernel().topology(*body));
            each.collect::<Result<Vec<_>, _>>().map_err(|e| unavailable(e.to_string()))
        };
        let labelled = |text: &str| -> Result<FaceId, MateRefusal> {
            let found: Vec<FaceId> = labels
                .iter()
                .filter(|(_, _, l)| l.as_ref().is_some_and(|l| l.text.eq_ignore_ascii_case(text.trim())))
                .map(|(_, f, _)| *f)
                .collect();
            match found[..] {
                [face] => Ok(face),
                [] => Err(MateRefusal::new(RefusalCode::NoSuchFace, format!("{} has no face {text}", r.path))),
                _ => Err(MateRefusal::new(
                    RefusalCode::AmbiguousReference,
                    format!("{} has several faces labelled {text}", r.path),
                )),
            }
        };
        match selector {
            FaceSelector::PickedEdge(edge) => {
                part.find_edge(edge).map_err(repair_refusal)?;
                return Ok(Entity::Edge(edge.clone()));
            }
            FaceSelector::PickedVertex(vertex) => {
                part.find_vertex(vertex).map_err(repair_refusal)?;
                return Ok(Entity::Vertex(vertex.clone()));
            }
            FaceSelector::Edge(between) => {
                let faces = [labelled(&between[0])?, labelled(&between[1])?];
                let found: Vec<EdgeId> = topologies()?
                    .iter()
                    .flat_map(|t| &t.edges)
                    .filter(|e| faces.iter().all(|f| e.faces.contains(f)) && faces[0] != faces[1])
                    .map(|e| e.id)
                    .collect();
                let [edge] = found[..] else {
                    let (code, what) = if found.is_empty() {
                        (RefusalCode::NoSuchFace, "no edge")
                    } else {
                        (RefusalCode::AmbiguousReference, "several edges")
                    };
                    let message = format!("{} has {what} between {} and {}", r.path, between[0], between[1]);
                    return Err(MateRefusal::new(code, message));
                };
                return part
                    .edge_ref(edge)
                    .map(Entity::Edge)
                    .map_err(|e| MateRefusal::new(RefusalCode::AmbiguousReference, e.to_string()));
            }
            FaceSelector::Vertex(around) => {
                let faces = around.iter().map(|l| labelled(l)).collect::<Result<Vec<_>, _>>()?;
                let topologies = topologies()?;
                let vertices = topologies.iter().flat_map(|t| t.vertices.iter().map(move |v| (t, v)));
                let found: Vec<_> = vertices
                    .filter(|(t, v)| {
                        let touching: Vec<FaceId> =
                            v.edges.iter().filter_map(|e| t.edge(*e)).flat_map(|e| e.faces.iter().copied()).collect();
                        faces.iter().all(|f| touching.contains(f))
                    })
                    .map(|(_, v)| v.id)
                    .collect();
                let [vertex] = found[..] else {
                    let (code, what) = if found.is_empty() {
                        (RefusalCode::NoSuchFace, "no vertex")
                    } else {
                        (RefusalCode::AmbiguousReference, "several vertices")
                    };
                    let message = format!("{} has {what} where {} meet", r.path, around.join(", "));
                    return Err(MateRefusal::new(code, message));
                };
                return part
                    .vertex_ref(vertex)
                    .map(Entity::Vertex)
                    .map_err(|e| MateRefusal::new(RefusalCode::AmbiguousReference, e.to_string()));
            }
            _ => {}
        }
        let found: Vec<FaceId> = match selector {
            FaceSelector::Picked(face) => {
                let found = part.find_face(face);
                vec![found.map_err(|repair| MateRefusal::new(RefusalCode::DanglingReference, repair.message))?.1]
            }
            FaceSelector::Label(text) => labels
                .iter()
                .filter(|(_, _, l)| l.as_ref().is_some_and(|l| l.text.eq_ignore_ascii_case(text.trim())))
                .map(|(_, f, _)| *f)
                .collect(),
            FaceSelector::Plane(_)
            | FaceSelector::PickedEdge(_)
            | FaceSelector::Edge(_)
            | FaceSelector::PickedVertex(_)
            | FaceSelector::Vertex(_) => unreachable!("found above"),
            FaceSelector::Generator { feature, generator, normal } => {
                let wanted = part.features().iter().find(|f| f.name == *feature).map(|f| f.id);
                labels
                    .iter()
                    .filter(|(_, _, l)| {
                        l.as_ref().is_some_and(|l| Some(l.feature) == wanted && generator.matches(&l.generator))
                    })
                    .filter(|(body, f, _)| {
                        normal.is_none_or(|n| {
                            let plane = plane_of(&part, r, id, *body, *f);
                            plane.is_ok_and(|p| p.plane.normal().map(f64::from) == n)
                        })
                    })
                    .map(|(_, f, _)| *f)
                    .collect()
            }
        };
        let [face] = found[..] else {
            let (code, what) = if found.is_empty() {
                (RefusalCode::NoSuchFace, "finds no face")
            } else {
                (RefusalCode::AmbiguousReference, "finds several faces")
            };
            return Err(MateRefusal::new(code, format!("the selector {selector:?} {what} on {}", r.path)));
        };
        part.face_ref(face)
            .map(Entity::Face)
            .map_err(|e| MateRefusal::new(RefusalCode::AmbiguousReference, e.to_string()))
    }

    /// The reference of a root component that places a part.
    pub(crate) fn part_source(truth: &Assembly, component: ComponentId) -> Result<DocRef, MateRefusal> {
        let c = truth
            .component(component)
            .ok_or_else(|| MateRefusal::invalid(format!("the assembly has no component {component}")))?;
        let source = truth
            .source(c.source)
            .ok_or_else(|| MateRefusal::invalid(format!("component {component} has no source")))?;
        if source.document.kind != DocKind::Part {
            return Err(MateRefusal::invalid(format!(
                "component {component} is a subassembly; name one of the parts inside it by its path"
            )));
        }
        Ok(source.document.clone())
    }
}

/// The refusal for a reference that does not resolve to one entity.
fn repair_refusal(repair: RepairNeeded) -> MateRefusal {
    let code = match repair.reason {
        RepairReason::Ambiguous => RefusalCode::AmbiguousReference,
        RepairReason::Missing | RepairReason::Mismatch { .. } => RefusalCode::DanglingReference,
    };
    MateRefusal::new(code, repair.message)
}

/// The face, edge or vertex `entity` names, and the body of the part it is on. A reference plane
/// is on none.
fn on_part(part: &PartDocument, r: &DocRef, entity: &Entity) -> Result<(BodyId, SupportEntity), MateRefusal> {
    if part.live_bodies().is_empty() {
        return Err(unavailable(format!("{} has no body", r.path)));
    }
    match entity {
        Entity::Face(face) => part.find_face(face).map(|(body, face)| (body, SupportEntity::Face(face))),
        Entity::Edge(edge) => part.find_edge(edge).map(|(body, edge)| (body, SupportEntity::Edge(edge))),
        Entity::Vertex(vertex) => part.find_vertex(vertex).map(|(body, vertex)| (body, SupportEntity::Vertex(vertex))),
        Entity::Plane(_) => return Err(unavailable(format!("{}: a reference plane is on no body", r.path))),
    }
    .map_err(repair_refusal)
}

/// What a face, edge or vertex supports, from the kernel's definition. A refused planar
/// face is `unsupported_plane`, as before; anything else the kernel refuses is
/// `unsupported_reference`.
fn support_of(
    part: &PartDocument,
    r: &DocRef,
    document: DocumentId,
    body: BodyId,
    entity: SupportEntity,
) -> Result<SupportProof, MateRefusal> {
    let label = match entity {
        SupportEntity::Face(face) => part.face_label(face).map(|l| l.text).unwrap_or_default(),
        SupportEntity::Edge(edge) => part.edge_ref(edge).map(|e| e.label.into_string()).unwrap_or_default(),
        SupportEntity::Vertex(vertex) => part.vertex_ref(vertex).map(|v| v.label).unwrap_or_default(),
    };
    let support = part
        .kernel()
        .entity_support(body, entity)
        .or_else(|error| {
            if matches!(error, KernelError::Unsupported(_)) {
                part.kernel()
                    .entity_support_enclosed(body, entity)
                    .map(|support| ExactSupport::Enclosed(Box::new(support)))
            } else {
                Err(error)
            }
        })
        .map_err(|e| {
            let planar = match entity {
                SupportEntity::Face(face) => part
                    .kernel()
                    .topology(body)
                    .ok()
                    .and_then(|t| t.face(face).map(|f| f.surface == SurfaceKind::Plane))
                    .unwrap_or(false),
                _ => false,
            };
            let code = match e {
                KernelError::Unsupported(_) if planar => RefusalCode::UnsupportedPlane,
                KernelError::Unsupported(_) => RefusalCode::UnsupportedReference,
                _ => RefusalCode::ProofUnavailable,
            };
            let named = if label.is_empty() { String::new() } else { format!(", {label}") };
            MateRefusal::new(code, format!("{}{named}: {e}", r.path))
        })?;
    Ok(SupportProof { document, revision: r.pinned.clone(), geometry: part.geometry_hash(), support, label })
}

fn plane_of(
    part: &PartDocument,
    r: &DocRef,
    document: DocumentId,
    body: BodyId,
    face: FaceId,
) -> Result<PlaneProof, MateRefusal> {
    let plane = part.kernel().face_support_plane(body, face).map_err(|e| {
        let code = match e {
            KernelError::Unsupported(_) => RefusalCode::UnsupportedPlane,
            _ => RefusalCode::ProofUnavailable,
        };
        MateRefusal::new(code, format!("{}: {e}", r.path))
    })?;
    Ok(PlaneProof {
        document,
        revision: r.pinned.clone(),
        geometry: part.geometry_hash(),
        plane,
        label: part.face_label(face).map(|l| l.text).unwrap_or_default(),
    })
}

fn rational_text(value: &BigRational) -> ExactRational {
    ExactRational { numerator: value.numer().to_string(), denominator: value.denom().to_string() }
}

/// The plane `u · p = offset` with `u` the signed axis `normal`.
fn axis_plane(normal: [i8; 3], offset: &BigRational) -> ExactAxisPlane {
    let at = normal.iter().position(|c| *c != 0).expect("a unit axis");
    let axis = [Axis::X, Axis::Y, Axis::Z][at];
    ExactAxisPlane { axis, positive: normal[at] > 0, offset: rational_text(offset) }
}

/// A reference plane's exact equation from its definition: a datum plane through the
/// origin, or a plane feature's source moved by its stored offset along the source's
/// normal. A plane on a face is refused by name.
fn reference_plane_proof(
    part: &PartDocument,
    r: &DocRef,
    document: DocumentId,
    plane: &PartPlane,
) -> Result<PlaneProof, MateRefusal> {
    let (normal, offset, label) = match plane {
        PartPlane::Datum { datum } => {
            (datum_normal(*datum), BigRational::from_integer(0.into()), part.datum_name(*datum).to_owned())
        }
        PartPlane::Feature { feature, .. } => {
            let (normal, offset) = feature_plane(part, *feature, 0)?;
            let label = part.feature(*feature).map(|f| f.name.clone()).unwrap_or_default();
            (normal, offset, label)
        }
    };
    Ok(PlaneProof {
        document,
        revision: r.pinned.clone(),
        geometry: part.geometry_hash(),
        plane: axis_plane(normal, &offset),
        label,
    })
}

/// A plane feature's normal and offset along it, followed through the planes it sits on.
fn feature_plane(part: &PartDocument, id: FeatureId, depth: usize) -> Result<([i8; 3], BigRational), MateRefusal> {
    let gone = |message: String| MateRefusal::new(RefusalCode::DanglingReference, message);
    let feature = part.feature(id).ok_or_else(|| gone(format!("reference plane feature {id} is gone")))?;
    let Some(source) = feature.kind.plane_source() else {
        return Err(gone(format!("feature {id}, {}, is not a reference plane", feature.name)));
    };
    if let FeatureKind::Parting(parting) = &feature.kind
        && (parting.tilt_x_deg != 0.0 || parting.tilt_y_deg != 0.0)
    {
        let what = format!("{} is tilted and cannot be mated", feature.name);
        let instead = "mate a face or a plane that is not tilted";
        return Err(MateRefusal::new(RefusalCode::UnsupportedPlane, soliddraft_kernel_api::cannot(what, instead)));
    }
    if feature.suppressed || part.reference_plane(id).is_none() {
        return Err(gone(format!("reference plane {} is not built", feature.name)));
    }
    if depth > 64 {
        return Err(MateRefusal::new(
            RefusalCode::UnsupportedPlane,
            format!("{} sits on too many planes", feature.name),
        ));
    }
    let exact = |offset: f64| {
        crate::mates::solver::exact(offset).ok_or_else(|| {
            MateRefusal::new(RefusalCode::UnsupportedPlane, format!("{}: the offset is not finite", feature.name))
        })
    };
    match source {
        SketchPlane::Datum { datum, offset } => Ok((datum_normal(*datum), exact(*offset)?)),
        SketchPlane::Feature { feature: under, offset } => {
            let (normal, base) = feature_plane(part, *under, depth + 1)?;
            Ok((normal, base + exact(*offset)?))
        }
        SketchPlane::Context { .. } => Err(MateRefusal::new(
            RefusalCode::UnsupportedPlane,
            format!("{} is taken from another component in an assembly; mate that component's face", feature.name),
        )),
        SketchPlane::Face { .. } | SketchPlane::FaceOffset { .. } => Err(MateRefusal::new(
            RefusalCode::UnsupportedPlane,
            format!(
                "{} is defined on a face; this version mates datum-based planes only, so mate the face itself",
                feature.name
            ),
        )),
    }
}

/// A rational read from the kernel, or the refusal `refuse` makes of what it was.
fn exact_of(value: &ExactRational, refuse: &impl Fn(String) -> MateRefusal) -> Result<BigRational, MateRefusal> {
    crate::mates::solver::rational(value).ok_or_else(|| refuse("a value is not rational".into()))
}

fn exact_point(
    p: &[ExactRational; 3],
    refuse: &impl Fn(String) -> MateRefusal,
) -> Result<[BigRational; 3], MateRefusal> {
    Ok([exact_of(&p[0], refuse)?, exact_of(&p[1], refuse)?, exact_of(&p[2], refuse)?])
}

fn dot3(a: &[BigRational; 3], b: &[BigRational; 3]) -> BigRational {
    &a[0] * &b[0] + &a[1] * &b[1] + &a[2] * &b[2]
}

fn signed_axis(n: [i8; 3]) -> [BigRational; 3] {
    n.map(|c| BigRational::from_integer(c.into()))
}

/// How far apart a polygon's side lengths or corner radii may be, relative to them, and the
/// polygon still be read as regular: its corners come from a sketch, placed by turns that
/// round.
const REGULAR_TOLERANCE: f64 = 1e-9;

/// A face's boundary split into its loops, each as its edges.
fn loops(t: &Topology, edges: &[EdgeId]) -> Vec<Vec<EdgeId>> {
    let mut out: Vec<(Vec<EdgeId>, Vec<VertexId>)> = Vec::new();
    for &e in edges {
        let vertices = t.edge(e).map(|e| e.vertices.clone()).unwrap_or_default();
        let joined: Vec<usize> = (0..out.len()).filter(|i| out[*i].1.iter().any(|v| vertices.contains(v))).collect();
        let mut merged = (vec![e], vertices);
        for i in joined.into_iter().rev() {
            let (es, vs) = out.remove(i);
            merged.0.extend(es);
            merged.1.extend(vs);
        }
        out.push(merged);
    }
    out.into_iter().map(|(es, _)| es).collect()
}

/// The loop that encloses the others: the one whose bounds reach furthest.
fn outer(t: &Topology, loops: Vec<Vec<EdgeId>>) -> Option<Vec<EdgeId>> {
    let reach = |l: &Vec<EdgeId>| {
        let boxes: Vec<_> = l.iter().filter_map(|e| t.edge(*e)).map(|e| e.bbox).collect();
        let lo = boxes.iter().fold(glam::DVec3::INFINITY, |m, b| m.min(glam::DVec3::new(b.min.x, b.min.y, b.min.z)));
        let hi =
            boxes.iter().fold(glam::DVec3::NEG_INFINITY, |m, b| m.max(glam::DVec3::new(b.max.x, b.max.y, b.max.z)));
        (hi - lo).length()
    };
    loops.into_iter().max_by(|a, b| reach(a).total_cmp(&reach(b)))
}

/// A closed chain of edges' corners in order round it, or `None` when it is not one chain.
fn corners(t: &Topology, chain: &[EdgeId]) -> Option<Vec<VertexId>> {
    let ends = |e: EdgeId| -> Option<[VertexId; 2]> {
        match t.edge(e)?.vertices[..] {
            [a, b] if a != b => Some([a, b]),
            _ => None,
        }
    };
    let first = ends(chain[0])?;
    let mut order = vec![first[0]];
    let (mut at, mut via) = (first[1], chain[0]);
    while at != first[0] {
        if order.len() > chain.len() {
            return None;
        }
        order.push(at);
        let next = chain.iter().copied().filter(|e| *e != via).find(|e| ends(*e).is_some_and(|v| v.contains(&at)))?;
        let [p, q] = ends(next)?;
        at = if p == at { q } else { p };
        via = next;
    }
    (order.len() == chain.len()).then_some(order)
}

/// The profile a planar face's outline or a circular edge makes, read exactly.
fn profile_of(
    part: &PartDocument,
    r: &DocRef,
    body: BodyId,
    entity: SupportEntity,
) -> Result<ProfileProof, MateRefusal> {
    let kernel = part.kernel();
    let label = match entity {
        SupportEntity::Face(face) => part.face_label(face).map(|l| l.text).unwrap_or_default(),
        SupportEntity::Edge(edge) => part.edge_ref(edge).map(|e| e.label.into_string()).unwrap_or_default(),
        SupportEntity::Vertex(vertex) => part.vertex_ref(vertex).map(|v| v.label).unwrap_or_default(),
    };
    let named = if label.is_empty() { String::new() } else { format!(", {label}") };
    let refuse = |m: String| MateRefusal::new(RefusalCode::UnsupportedReference, format!("{}{named}: {m}", r.path));
    let support = |e: SupportEntity| {
        kernel.entity_support(body, e).map_err(|err| match err {
            KernelError::Unsupported(_) => refuse(err.to_string()),
            _ => unavailable(format!("{}{named}: {err}", r.path)),
        })
    };
    let circle = |edge: EdgeId| -> Result<([i8; 3], [BigRational; 3]), MateRefusal> {
        match support(SupportEntity::Edge(edge))? {
            ExactSupport::Axis(a) if a.source == SupportSource::Circle => {
                Ok((a.direction(), exact_point(&a.through, &refuse)?))
            }
            _ => Err(refuse("a straight edge does not say which face's outline it bounds; mate the face".into())),
        }
    };
    match entity {
        SupportEntity::Vertex(_) => {
            Err(refuse("Profile Center reads a planar face or a circular edge, not a vertex".into()))
        }
        SupportEntity::Edge(edge) => {
            let (normal, centre) = circle(edge)?;
            let offset = dot3(&signed_axis(normal), &centre);
            Ok(ProfileProof { normal, offset, centre, sides: None, edges: Vec::new(), label })
        }
        SupportEntity::Face(face) => {
            let ExactSupport::Plane(plane) = support(entity)? else {
                return Err(refuse("Profile Center reads a planar face or a circular edge".into()));
            };
            let (normal, offset) = (plane.normal(), exact_of(&plane.offset, &refuse)?);
            let t = kernel.topology(body).map_err(|e| unavailable(e.to_string()))?;
            let edges = t.face(face).map(|f| f.edges.clone()).unwrap_or_default();
            let outline = outer(&t, loops(&t, &edges)).ok_or_else(|| refuse("the face has no outline".into()))?;
            let kinds: Vec<CurveKind> = outline.iter().filter_map(|e| t.edge(*e)).map(|e| e.curve).collect();
            if kinds.iter().all(|k| *k == CurveKind::Circle) {
                // One circle, whole or in arcs: each arc has its centre and its radius.
                let mut found: Option<([BigRational; 3], ExactRational)> = None;
                for edge in &outline {
                    let ExactSupport::Axis(a) = support(SupportEntity::Edge(*edge))? else {
                        return Err(refuse("an edge of its outline is not a circle".into()));
                    };
                    if a.direction().map(i8::abs) != normal.map(i8::abs) {
                        return Err(refuse("its circle does not lie in its plane".into()));
                    }
                    let centre = exact_point(&a.through, &refuse)?;
                    let squared = a.radius.map(|r| r.squared).ok_or_else(|| refuse("a circle has no radius".into()))?;
                    match &found {
                        Some((c, r)) if *c != centre || *r != squared => {
                            return Err(refuse("its outline's arcs are not one circle".into()));
                        }
                        Some(_) => {}
                        None => found = Some((centre, squared)),
                    }
                }
                let (centre, _) = found.expect("an outline has an edge");
                return Ok(ProfileProof { normal, offset, centre, sides: None, edges: Vec::new(), label });
            }
            if kinds.iter().any(|k| *k != CurveKind::Line) {
                return Err(refuse(
                    "its outline mixes lines with arcs or curves: Profile Center reads a rectangle, a regular polygon or a circle, and a rounded or chamfered outline is none of them".into(),
                ));
            }
            let order = corners(&t, &outline).ok_or_else(|| refuse("its outline is not one closed chain".into()))?;
            let mut points = Vec::with_capacity(order.len());
            for v in order {
                match support(SupportEntity::Vertex(v))? {
                    ExactSupport::Point(p) => points.push(exact_point(&p.at, &refuse)?),
                    _ => return Err(refuse("a corner is not a point".into())),
                }
            }
            let n = points.len();
            let count = BigRational::from_integer((n as i64).into());
            let centre: [BigRational; 3] =
                std::array::from_fn(|k| points.iter().map(|p| p[k].clone()).sum::<BigRational>() / &count);
            let sides: Vec<[BigRational; 3]> =
                (0..n).map(|i| std::array::from_fn(|k| &points[(i + 1) % n][k] - &points[i][k])).collect();
            let rectangle = n == 4 && (0..n).all(|i| dot3(&sides[i], &sides[(i + 1) % n]).is_zero());
            let even = |values: Vec<BigRational>| {
                let values: Vec<f64> = values.iter().map(crate::mates::solver::nearest).collect();
                let (lo, hi) = values.iter().fold((f64::INFINITY, 0.0_f64), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
                lo > 0.0 && (hi - lo) <= REGULAR_TOLERANCE * hi
            };
            let regular = even(sides.iter().map(|e| dot3(e, e)).collect())
                && even(
                    points
                        .iter()
                        .map(|p| {
                            let d: [BigRational; 3] = std::array::from_fn(|k| &p[k] - &centre[k]);
                            dot3(&d, &d)
                        })
                        .collect(),
                );
            if !rectangle && !regular {
                return Err(refuse(format!(
                    "its outline has {n} straight sides but is neither a rectangle nor a regular polygon"
                )));
            }
            let edges = sides
                .iter()
                .map(|e| {
                    glam::DVec3::from_array(e.each_ref().map(crate::mates::solver::nearest)).normalize().to_array()
                })
                .collect();
            Ok(ProfileProof { normal, offset, centre, sides: Some(n as u32), edges, label })
        }
    }
}

/// The straight slot a wall or round end belongs to: walking from it across edges that run
/// along the round ends' axes, two parallel walls and two round ends, read exactly.
fn slot_of(part: &PartDocument, r: &DocRef, body: BodyId, entity: SupportEntity) -> Result<Shape, MateRefusal> {
    let kernel = part.kernel();
    let SupportEntity::Face(face) = entity else {
        return Err(MateRefusal::new(
            RefusalCode::UnsupportedReference,
            format!("{}: Slot reads a wall or a round end of a straight slot, a face", r.path),
        ));
    };
    let label = part.face_label(face).map(|l| l.text).unwrap_or_default();
    let named = if label.is_empty() { String::new() } else { format!(", {label}") };
    let refuse = |m: String| MateRefusal::new(RefusalCode::UnsupportedReference, format!("{}{named}: {m}", r.path));
    let support = |e: SupportEntity| {
        kernel.entity_support(body, e).map_err(|err| match err {
            KernelError::Unsupported(_) => refuse(format!("the slot is not read exactly: {err}")),
            _ => unavailable(format!("{}{named}: {err}", r.path)),
        })
    };
    let t = kernel.topology(body).map_err(|e| unavailable(e.to_string()))?;
    let across = |f: FaceId| -> Vec<(EdgeId, FaceId)> {
        t.face(f)
            .into_iter()
            .flat_map(|info| info.edges.iter())
            .filter_map(|e| Some((*e, t.edge(*e)?.faces.iter().copied().find(|g| *g != f)?)))
            .collect()
    };
    let not_a_slot = || {
        refuse(
            "Slot reads a wall or a round end of a straight slot: two parallel walls closed by two round ends".into(),
        )
    };
    let round = |s: &ExactSupport| match s {
        ExactSupport::Axis(a) if a.source == SupportSource::Cylinder => Some(a.clone()),
        _ => None,
    };
    // The round ends' axis direction: the face's own when it is one, else a neighbour's.
    let first = support(SupportEntity::Face(face))?;
    let depth = match (&first, round(&first)) {
        (_, Some(a)) => a.direction(),
        (ExactSupport::Plane(p), None) => {
            let n = p.normal();
            let mut found = None;
            for (_, g) in across(face) {
                if t.face(g).is_some_and(|i| i.surface == SurfaceKind::Cylinder)
                    && let Some(a) = round(&support(SupportEntity::Face(g))?)
                    && a.direction().iter().zip(n).all(|(x, y)| x * y == 0)
                {
                    found = Some(a.direction());
                    break;
                }
            }
            found.ok_or_else(not_a_slot)?
        }
        _ => return Err(not_a_slot()),
    };
    let k_depth = depth.iter().position(|c| *c != 0).expect("a signed axis");
    // The faces joined to it by straight edges along the depth.
    let mut ring = vec![face];
    let mut i = 0;
    while i < ring.len() {
        for (e, g) in across(ring[i]) {
            if ring.contains(&g) || t.edge(e).is_none_or(|info| info.curve != CurveKind::Line) {
                continue;
            }
            if let ExactSupport::Axis(a) = support(SupportEntity::Edge(e))?
                && a.direction()[k_depth] != 0
            {
                ring.push(g);
            }
        }
        i += 1;
        if ring.len() > 8 {
            return Err(not_a_slot());
        }
    }
    let mut walls = Vec::new();
    let mut ends = Vec::new();
    let mut centroids = Vec::new();
    for f in &ring {
        match support(SupportEntity::Face(*f))? {
            ExactSupport::Plane(p) => walls.push((p.normal(), exact_of(&p.offset, &refuse)?)),
            s => match round(&s) {
                Some(a) => {
                    ends.push(a);
                    centroids.push(t.face(*f).map(|i| [i.centroid.x, i.centroid.y, i.centroid.z]));
                }
                None => return Err(not_a_slot()),
            },
        }
    }
    if walls.is_empty() && ends.len() == 4 {
        return arc_slot(&ends, &centroids, k_depth, label, &refuse).map(|s| Shape::ArcSlot(Box::new(s)));
    }
    let ([(n0, o0), (n1, o1)], [e0, e1]) = (&walls[..], &ends[..]) else { return Err(not_a_slot()) };
    if n1.map(|c| -c) != *n0 || n0[k_depth] != 0 {
        return Err(refuse("the slot's walls are not two parallel faces across its round ends".into()));
    }
    let k_across = n0.iter().position(|c| *c != 0).expect("a signed axis");
    let k_along = 3 - k_depth - k_across;
    let squared = |a: &soliddraft_kernel_api::ExactAxis| {
        a.radius.as_ref().map(|r| exact_of(&r.squared, &refuse)).transpose()?.ok_or_else(not_a_slot)
    };
    let (r0, r1) = (squared(e0)?, squared(e1)?);
    let same_side = e0.radius.as_ref().map(|r| r.outward) == e1.radius.as_ref().map(|r| r.outward);
    if e0.direction()[k_depth] == 0 || e1.direction()[k_depth] == 0 || r0 != r1 || !same_side {
        return Err(refuse("the slot's round ends are not two equal half-cylinders along one direction".into()));
    }
    // Each wall's place across the run, from the part's origin.
    let place = |n: &[i8; 3], o: &BigRational| BigRational::from_integer(n[k_across].into()) * o;
    let (w0, w1) = (place(n0, o0), place(n1, o1));
    let four = BigRational::from_integer(4.into());
    let mid = (&w0 + &w1) / BigRational::from_integer(2.into());
    let (p0, p1) = (exact_point(&e0.through, &refuse)?, exact_point(&e1.through, &refuse)?);
    if (&w0 - &w1).abs() * (&w0 - &w1).abs() != four * &r0 || p0[k_across] != mid || p1[k_across] != mid {
        return Err(refuse("the slot's walls are not tangent to its round ends".into()));
    }
    if p0[k_along] == p1[k_along] {
        return Err(not_a_slot());
    }
    let (first, second, own) = if p0[k_along] < p1[k_along] { (p0, p1, e0) } else { (p1, p0, e1) };
    Ok(Shape::Slot(SlotProof { depth: own.direction(), ends: [first, second], radius_squared: r0, label }))
}

/// A spline edge of an outline, from the kernel's exact definition, running from corner
/// `ends[0]` to `ends[1]`. Its control points must lie in the outline's plane.
fn spline_piece(
    kernel: &dyn soliddraft_kernel_api::Kernel,
    body: BodyId,
    edge: EdgeId,
    ends: [&[BigRational; 3]; 2],
    normal: [i8; 3],
    offset: &BigRational,
    refuse: &impl Fn(String) -> MateRefusal,
) -> Result<crate::mates::StoredSpline, MateRefusal> {
    use soliddraft_kernel_api::drawing::Curve3;
    let curve = kernel.edge_curve(body, edge).map_err(|e| refuse(format!("a spline of the outline: {e}")))?;
    let f = |p: &[BigRational; 3]| p.each_ref().map(crate::mates::solver::nearest);
    let near = |a: soliddraft_kernel_api::Vec3, b: [f64; 3]| {
        let d = [a.x - b[0], a.y - b[1], a.z - b[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= 1e-9 * (1.0 + b.iter().map(|x| x.abs()).fold(0.0, f64::max))
    };
    let (a, b) = (f(ends[0]), f(ends[1]));
    let curve = if near(curve.start(), a) && near(curve.end(), b) {
        curve
    } else if near(curve.start(), b) && near(curve.end(), a) {
        curve.reversed()
    } else {
        return Err(refuse("a spline of the outline does not run between its corners".into()));
    };
    let Curve3::Nurbs { degree, knots, points, weights } = curve else {
        return Err(refuse("its outline has a curve that is neither a line, a circular arc nor a spline".into()));
    };
    let k = normal.iter().position(|c| *c != 0).expect("a signed axis");
    let level = crate::mates::solver::nearest(offset) * f64::from(normal[k]);
    if degree == 0
        || points.len() < 2
        || knots.len() != points.len() + degree as usize + 1
        || (!weights.is_empty() && weights.len() != points.len())
        || weights.iter().any(|w| !(*w > 0.0 && w.is_finite()))
    {
        return Err(refuse("a spline of the outline has no usable definition".into()));
    }
    let mut out = Vec::with_capacity(points.len());
    for p in &points {
        let mut q = [p.x, p.y, p.z];
        if (q[k] - level).abs() > 1e-9 * (1.0 + level.abs()) {
            return Err(refuse("a spline of the outline leaves the face's plane".into()));
        }
        q[k] = level;
        out.push(q);
    }
    Ok(crate::mates::StoredSpline { degree, knots, points: out, weights })
}

/// The rational square root of `v`, when it has one.
fn rational_sqrt(v: &BigRational) -> Option<BigRational> {
    if v.is_negative() {
        return None;
    }
    let (n, d) = (v.numer().sqrt(), v.denom().sqrt());
    (&n * &n == *v.numer() && &d * &d == *v.denom()).then(|| BigRational::new(n, d))
}

/// An arc slot from its four round faces: two walls about one axis, their radii two end
/// radii apart, and two equal round ends centred on the line halfway between the walls.
/// `centroids` are the faces' centroids: a wall's lies away from the ends, and the slot runs
/// from the first end to the second anticlockwise about `depth` past it.
fn arc_slot(
    faces: &[soliddraft_kernel_api::ExactAxis],
    centroids: &[Option<[f64; 3]>],
    k_depth: usize,
    label: String,
    refuse: &impl Fn(String) -> MateRefusal,
) -> Result<ArcSlotProof, MateRefusal> {
    let not_arc = || refuse("an arc slot is two round walls about one axis closed by two equal round ends".into());
    let flat = |p: &[BigRational; 3]| {
        let mut p = p.clone();
        p[k_depth] = BigRational::zero();
        p
    };
    let mut read = Vec::with_capacity(4);
    for a in faces {
        let radius = a.radius.as_ref().ok_or_else(not_arc)?;
        let squared = exact_of(&radius.squared, refuse)?;
        let root = rational_sqrt(&squared).ok_or_else(|| refuse("the arc slot's radii are not read exactly".into()))?;
        if a.direction().map(i8::abs) != faces[0].direction().map(i8::abs) {
            return Err(not_arc());
        }
        read.push((flat(&exact_point(&a.through, refuse)?), root, radius.outward));
    }
    // The walls share an axis; the ends each have their own.
    let pair = (0..4).flat_map(|i| (i + 1..4).map(move |j| (i, j))).find(|(i, j)| read[*i].0 == read[*j].0);
    let Some((i, j)) = pair else { return Err(not_arc()) };
    let others: Vec<usize> = (0..4).filter(|k| *k != i && *k != j).collect();
    let (wall_a, wall_b) = (&read[i], &read[j]);
    let (outer, inner) = if wall_a.1 > wall_b.1 { (wall_a, wall_b) } else { (wall_b, wall_a) };
    let (end_a, end_b) = (&read[others[0]], &read[others[1]]);
    let two = BigRational::from_integer(2.into());
    if end_a.1 != end_b.1
        || end_a.2 != end_b.2
        || outer.2 != end_a.2
        || inner.2 == end_a.2
        || end_a.0 == end_b.0
        || &outer.1 - &inner.1 != &two * &end_a.1
    {
        return Err(not_arc());
    }
    let centre = outer.0.clone();
    let radius = (&outer.1 + &inner.1) / &two;
    let away = |p: &[BigRational; 3]| {
        let d = [&p[0] - &centre[0], &p[1] - &centre[1], &p[2] - &centre[2]];
        dot3(&d, &d)
    };
    if away(&end_a.0) != &radius * &radius || away(&end_b.0) != &radius * &radius {
        return Err(refuse("the arc slot's round ends are not centred between its walls".into()));
    }
    let depth = faces[0].direction();
    // Which way the slot runs: from the first end through the middle to the second.
    let middle = centroids[i].ok_or_else(not_arc)?;
    let f = |p: &[BigRational; 3]| glam::DVec3::from_array(p.each_ref().map(crate::mates::solver::nearest));
    let n = glam::DVec3::new(depth[0] as f64, depth[1] as f64, depth[2] as f64);
    let c = f(&centre);
    let mut m = glam::DVec3::from_array(middle) - c;
    m -= n * m.dot(n);
    let angle = |p: glam::DVec3| {
        let (u, v) = (f(&end_a.0) - c, p);
        let a = u.cross(v).dot(n).atan2(u.dot(v));
        if a < 0.0 { a + std::f64::consts::TAU } else { a }
    };
    let ends = if angle(m) < angle(f(&end_b.0) - c) {
        [end_a.0.clone(), end_b.0.clone()]
    } else {
        [end_b.0.clone(), end_a.0.clone()]
    };
    Ok(ArcSlotProof { depth, centre, radius, ends, end_radius: end_a.1.clone(), label })
}

/// The outline of a planar face, read exactly: its plane, then its outer loop piece by
/// piece from corner to corner, each a straight edge or a circular arc. A loop of one whole
/// circle is one piece. Which way an arc turns is read from a point the kernel samples on
/// it, away from its ends; its ends, centre and radius are the kernel's exact ones.
fn outline_of(
    part: &PartDocument,
    r: &DocRef,
    body: BodyId,
    entity: SupportEntity,
) -> Result<OutlineProof, MateRefusal> {
    let kernel = part.kernel();
    let SupportEntity::Face(face) = entity else {
        return Err(MateRefusal::new(
            RefusalCode::UnsupportedReference,
            format!("{}: Path and Cam read a planar face whose outline is the path or the cam", r.path),
        ));
    };
    let label = part.face_label(face).map(|l| l.text).unwrap_or_default();
    let named = if label.is_empty() { String::new() } else { format!(", {label}") };
    let refuse = |m: String| MateRefusal::new(RefusalCode::UnsupportedReference, format!("{}{named}: {m}", r.path));
    let support = |e: SupportEntity| {
        kernel.entity_support(body, e).map_err(|err| match err {
            KernelError::Unsupported(_) => refuse(format!("the outline is not read exactly: {err}")),
            _ => unavailable(format!("{}{named}: {err}", r.path)),
        })
    };
    let ExactSupport::Plane(plane) = support(entity)? else {
        return Err(refuse("Path and Cam read a planar face; its outline is the path or the cam".into()));
    };
    let (normal, offset) = (plane.normal(), exact_of(&plane.offset, &refuse)?);
    let t = kernel.topology(body).map_err(|e| unavailable(e.to_string()))?;
    let edges = t.face(face).map(|f| f.edges.clone()).unwrap_or_default();
    let outline = outer(&t, loops(&t, &edges)).ok_or_else(|| refuse("the face has no outline".into()))?;
    if outline.len() > 256 {
        return Err(refuse("the outline has more than 256 edges".into()));
    }
    let circle = |edge: EdgeId| -> Result<([BigRational; 3], BigRational), MateRefusal> {
        let ExactSupport::Axis(a) = support(SupportEntity::Edge(edge))? else {
            return Err(refuse("an arc of the outline is not read as a circle".into()));
        };
        if a.source != SupportSource::Circle || a.direction().map(i8::abs) != normal.map(i8::abs) {
            return Err(refuse("an arc of the outline does not lie in the face's plane".into()));
        }
        let squared = a.radius.map(|r| r.squared).ok_or_else(|| refuse("a circle has no radius".into()))?;
        Ok((exact_point(&a.through, &refuse)?, exact_of(&squared, &refuse)?))
    };
    // One whole circle.
    if let [edge] = outline[..]
        && t.edge(edge).is_some_and(|e| e.curve == CurveKind::Circle)
    {
        let (centre, squared) = circle(edge)?;
        let piece = OutlinePiece { from: centre.clone(), arc: Some((centre, squared, true)), spline: None };
        return Ok(OutlineProof { normal, offset, pieces: vec![piece], label });
    }
    let order = corners(&t, &outline).ok_or_else(|| refuse("its outline is not one closed chain of edges".into()))?;
    let mut points = Vec::with_capacity(order.len());
    for v in &order {
        match support(SupportEntity::Vertex(*v))? {
            ExactSupport::Point(p) => points.push(exact_point(&p.at, &refuse)?),
            _ => return Err(refuse("a corner of the outline is not a point".into())),
        }
    }
    let samples = kernel
        .tessellate_edges(body, &soliddraft_kernel_api::TessellationParams::default())
        .map_err(|e| unavailable(e.to_string()))?;
    let n_axis = glam::DVec3::new(normal[0] as f64, normal[1] as f64, normal[2] as f64);
    let f = |p: &[BigRational; 3]| glam::DVec3::from_array(p.each_ref().map(crate::mates::solver::nearest));
    let mut pieces = Vec::with_capacity(order.len());
    // Each edge is one piece. Two edges can join the same two corners, as the arc and the
    // straight side of a D do, so an edge already read is not read again.
    let mut read: Vec<EdgeId> = Vec::with_capacity(order.len());
    for i in 0..order.len() {
        let (a, b) = (order[i], order[(i + 1) % order.len()]);
        // Two corners can share two edges: each piece takes one not taken yet.
        let edge = outline
            .iter()
            .copied()
            .filter(|e| !read.contains(e))
            .find(|e| t.edge(*e).is_some_and(|info| info.vertices.contains(&a) && info.vertices.contains(&b)))
            .ok_or_else(|| refuse("its outline is not one closed chain of edges".into()))?;
        read.push(edge);
        let kind = t.edge(edge).map(|e| e.curve).unwrap_or(CurveKind::Other);
        let arc = match kind {
            CurveKind::Line => None,
            CurveKind::Circle => {
                let (centre, squared) = circle(edge)?;
                // The way round: from this corner, the sampled middle comes before the next corner.
                let middle = samples
                    .iter()
                    .find(|s| s.edge == edge)
                    .and_then(|s| s.points.get(s.points.len() / 2))
                    .map(|p| glam::DVec3::new(p.x, p.y, p.z))
                    .ok_or_else(|| refuse("an arc of the outline has no sampled point".into()))?;
                let c = f(&centre);
                let angle = |p: glam::DVec3| {
                    let (u, v) = (f(&points[i]) - c, p - c);
                    let a = u.cross(v).dot(n_axis).atan2(u.dot(v));
                    if a < 0.0 { a + std::f64::consts::TAU } else { a }
                };
                let anticlockwise = angle(middle) < angle(f(&points[(i + 1) % points.len()]));
                Some((centre, squared, anticlockwise))
            }
            CurveKind::Ellipse => {
                return Err(refuse("its outline has an ellipse, which a Path or a Cam does not read yet".into()));
            }
            CurveKind::Spline | CurveKind::Other => {
                let next = &points[(i + 1) % points.len()];
                pieces.push(OutlinePiece {
                    from: points[i].clone(),
                    arc: None,
                    spline: Some(spline_piece(&**kernel, body, edge, [&points[i], next], normal, &offset, &refuse)?),
                });
                continue;
            }
        };
        pieces.push(OutlinePiece { from: points[i].clone(), arc, spline: None });
    }
    Ok(OutlineProof { normal, offset, pieces, label })
}
