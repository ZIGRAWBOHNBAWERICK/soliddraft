//! Interference and clearance checks on pinned part revisions.
//!
//! Certified meshes provide broad-phase separation and containment proofs. Exact
//! body-relation queries refine remaining pairs with overlap volume, contact faces and
//! distance bounds. Refused quantities retain their codes and plain explanations.
//! How deep two parts are into each other is one measure ([`depth`]) for a check, a guarded drag and a
//! motion. The check tells every overlap it knows of; a drag stops at one, and a motion lists it,
//! from [`CLASH_MM`] on. See `docs/interference.md`.

mod about;
#[cfg(test)]
mod agreement;
mod certified;
mod clashes;
mod depth;
mod exact;
mod holes;
mod material;
pub(crate) mod motion;
mod sweep;

pub use clashes::{MotionClash, MotionClashes};
pub use depth::CLASH_MM;
pub use holes::{HoleAlignmentReport, HoleAlignmentRequest, HoleAxis, HoleOutcome, HolePair};
pub(crate) mod geometry;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use glam::DVec3;
use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_kernel_api::{
    BodyAccuracy, BodyId, BodyKind, BodyQueryRefusal, Certainty, CurveKind, EdgeId, FaceId, KernelError, Measurement,
    Mesh, SurfaceKind, TessellationParams,
};

use crate::document::AssemblyDocument;
use crate::mates::bodies::Scope;
use crate::mates::{Alignment, Entity, FaceEndpoint, Mate, MateRefusal, RefusalCode, solver};
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::OccurrencePath;
use crate::placement::Placement;
use crate::store::LoadState;
use exact::{ExactRelation, refine};
use geometry::{Bounds, Inside, Solid};

/// The chord bound asked of the kernel unless a request names another, in millimetres.
pub const DEFAULT_CHORD_MM: f64 = 0.01;

/// The finest and coarsest chord bounds a request may ask for, in millimetres.
pub const CHORD_RANGE_MM: (f64, f64) = (0.001, 1.0);

/// Said of a check that was stopped.
const CHECK_CANCELLED: &str = "the check was cancelled";

/// Face pairs a result names.
const FACE_PAIRS: usize = 8;

/// Which part occurrences a check compares, pair by pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckScope {
    /// Every part in the assembly.
    Assembly,
    /// The parts at or under these occurrences: parts, sub-assemblies or pattern members.
    Occurrences(Vec<OccurrencePath>),
}

/// What to check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckRequest {
    /// Which parts.
    pub scope: CheckScope,
    /// `None` checks interference; a distance in millimetres verifies that clearance.
    pub clearance: Option<f64>,
    /// Whether hidden parts take part. Suppressed parts never do.
    pub include_hidden: bool,
    /// The chord bound asked of the kernel, in millimetres.
    pub chord: f64,
    /// Whether only each pair's outcome is wanted. Where parts are into each other, and how deep,
    /// is then not looked for, nor which faces a mate holds together.
    pub outcome_only: bool,
}

impl Default for CheckRequest {
    fn default() -> CheckRequest {
        CheckRequest {
            scope: CheckScope::Assembly,
            clearance: None,
            include_hidden: false,
            chord: DEFAULT_CHORD_MM,
            outcome_only: false,
        }
    }
}

/// Why a check, or one part of it, was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckCode {
    /// The request itself cannot be used.
    Invalid,
    /// Fewer than two parts to compare.
    TooFewParts,
    /// More bore axes than one check takes.
    TooLarge,
    /// The pinned revision's bytes, a kernel or a body are not available.
    ProofUnavailable,
    /// A mesh reference body: it has no exact solid to prove anything on.
    MeshReference,
    /// The kernel will not give this body a certified mesh.
    UnsupportedBody,
    /// A part in a configuration other than the default.
    UnsupportedConfiguration,
}

impl CheckCode {
    /// The code as JSON writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckCode::Invalid => "invalid",
            CheckCode::TooFewParts => "too_few_parts",
            CheckCode::TooLarge => "too_large",
            CheckCode::ProofUnavailable => "proof_unavailable",
            CheckCode::MeshReference => "mesh_reference",
            CheckCode::UnsupportedBody => "unsupported_body",
            CheckCode::UnsupportedConfiguration => "unsupported_configuration",
        }
    }
}

/// A refused check. Nothing was compared.
#[derive(Clone, Debug, PartialEq, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct CheckRefusal {
    /// Why, as a code.
    #[serde(rename = "refused")]
    pub code: CheckCode,
    /// Why, in words.
    pub message: String,
}

impl CheckRefusal {
    fn new(code: CheckCode, message: impl Into<String>) -> CheckRefusal {
        CheckRefusal { code, message: message.into() }
    }
}

/// What a pair of parts was proven to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Proven apart.
    Clear,
    /// Into each other, however little: proven to share a point inside both, or material.
    Interferes,
    /// Proven to share a boundary point or face and no material.
    Touching,
    /// Neither proven: the meshes come within their bounds of each other.
    TouchingOrUndecided,
}

impl Outcome {
    /// The outcome in words, as the results panel shows it.
    pub fn words(self) -> &'static str {
        match self {
            Outcome::Clear => "Clear",
            Outcome::Interferes => "Interferes",
            Outcome::Touching => "Touching",
            Outcome::TouchingOrUndecided => "Undecided",
        }
    }
}

/// What a clearance check proved of a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearanceOutcome {
    /// Proven farther apart than the clearance.
    Met,
    /// Proven at or under the clearance, overlaps included.
    Below,
    /// Neither proven.
    Undecided,
}

impl ClearanceOutcome {
    /// The outcome in words.
    pub fn words(self) -> &'static str {
        match self {
            ClearanceOutcome::Met => "Clearance met",
            ClearanceOutcome::Below => "At or under the clearance",
            ClearanceOutcome::Undecided => "Undecided",
        }
    }
}

/// Proven bounds on the least distance between two parts, in millimetres. Both are zero
/// for parts that interfere or are proven to touch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DistanceBounds {
    /// The parts are at least this far apart.
    pub lo: f64,
    /// The parts are at most this far apart; absent for parts whose boxes alone prove
    /// them clear, which are not measured further.
    pub hi: Option<f64>,
}

/// Two faces whose meshes come nearest, by label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacePair {
    /// A face of the first part.
    pub a: String,
    /// A face of the second part.
    pub b: String,
}

/// Exact touching, from a mate: two opposed faces on one proven plane, sharing a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    /// The mate that holds the faces on one plane.
    pub mate: String,
    /// The first part's face.
    pub a: String,
    /// The second part's face.
    pub b: String,
    /// A point the two faces share, in the root's frame.
    pub point: [f64; 3],
}

/// Source faces with exact shared area patches, without assuming one-to-one pairing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExactContactFaces {
    /// Labels of the first part's source faces.
    pub a: Vec<String>,
    /// Labels of the second part's source faces.
    pub b: Vec<String>,
}

/// One pair of parts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairResult {
    /// The first part's occurrence.
    pub a: OccurrencePath,
    /// The second part's occurrence.
    pub b: OccurrencePath,
    /// Their labels in the tree.
    pub a_label: String,
    /// See `a_label`.
    pub b_label: String,
    /// What was proven.
    pub outcome: Outcome,
    /// What a clearance check proved; absent for an interference check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance: Option<ClearanceOutcome>,
    /// Proven bounds on the least distance between them.
    pub distance: DistanceBounds,
    /// A point proven inside both parts, for parts that interfere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<[f64; 3]>,
    /// The faces whose meshes come nearest, nearest first.
    pub faces: Vec<FacePair>,
    /// Faces that exactly touch, from exact mates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contact: Vec<Contact>,
    /// How deep parts that interfere are into each other, in millimetres: the width of the largest
    /// ball that fits in what they share, at least and at most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_mm: Option<DistanceBounds>,
    /// Exact overlap-volume enclosure, in cubic millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap_mm3: Option<Measurement>,
    /// Source faces carrying exact shared boundary patches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_faces: Option<ExactContactFaces>,
    /// Quantities the exact check refused, with plain reasons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exact_refused: Vec<BodyQueryRefusal>,
    /// A part of the pair is not exact, so all of this is about: measured, not proven.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub about: bool,
    /// What was proven, in a sentence.
    pub why: String,
}

/// A part a check used, and the revision it was proven on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckedPart {
    /// The occurrence.
    pub path: OccurrencePath,
    /// Its label in the tree.
    pub label: String,
    /// The part.
    pub document: DocumentId,
    /// The pinned revision it was rebuilt from.
    pub revision: ContentHash,
    /// Triangles in its certified mesh.
    pub triangles: usize,
    /// It is not exact, so what is said of it is about.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub about: bool,
}

/// A part a check could not use, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkippedPart {
    /// The occurrence.
    pub path: OccurrencePath,
    /// Its label in the tree.
    pub label: String,
    /// Why, as a code.
    pub code: CheckCode,
    /// Why, in words.
    pub message: String,
    /// A sub-assembly that could not be read, so how many parts it holds is not known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assembly: bool,
}

/// How much a check left out, in words: `2 parts and 1 sub-assembly`.
pub fn left_out(skipped: &[SkippedPart]) -> String {
    let counted = |assembly: bool, one: &str, many: &str| {
        let n = skipped.iter().filter(|part| part.assembly == assembly).count();
        (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
    };
    let counts = [counted(false, "part", "parts"), counted(true, "sub-assembly", "sub-assemblies")];
    counts.into_iter().flatten().collect::<Vec<_>>().join(" and ")
}

/// What a check proved. Changes nothing in the assembly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    /// `interference` or `clearance`.
    pub kind: Cow<'static, str>,
    /// How it was proven: `exact_and_certified_mesh`.
    pub tier: Cow<'static, str>,
    /// The clearance verified, for a clearance check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance_mm: Option<f64>,
    /// The chord bound each mesh was proven to.
    pub chord_mm: f64,
    /// The largest binary64 allowance added to the margins.
    pub rounding_mm: f64,
    /// The parts compared.
    pub parts: Vec<CheckedPart>,
    /// The parts in scope that could not be compared, each refused by name, and the
    /// sub-assemblies in scope whose structure could not be read, whose parts are unknown.
    pub skipped: Vec<SkippedPart>,
    /// True when every part in scope is known and was compared.
    pub complete: bool,
    /// Pairs compared.
    pub pairs: usize,
    /// Pairs proven clear.
    pub clear: usize,
    /// Pairs proven to interfere.
    pub interferes: usize,
    /// Pairs proved to touch without overlapping.
    pub touching: usize,
    /// Pairs whose separation, touching or overlap remains undecided.
    pub touching_or_undecided: usize,
    /// For a clearance check: pairs at or under the clearance, met, and undecided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<usize>,
    /// See `below`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met: Option<usize>,
    /// See `below`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undecided: Option<usize>,
    /// Every pair not proven clear (or, for a clearance check, not proven to meet it),
    /// interfering pairs first.
    pub results: Vec<PairResult>,
    /// Legacy report-wide refusals. Exact refusals are attached to each pair.
    pub refused: Vec<Cow<'static, str>>,
}

/// A part's certified mesh in its own frame, with its faces.
pub(crate) struct LocalMesh {
    positions: Vec<[f32; 3]>,
    /// Three indices per triangle.
    indices: Vec<u32>,
    /// The face index of each triangle, into `faces`.
    triangle_faces: Vec<u32>,
    /// The part's bodies whose material this is.
    bodies: Vec<LocalBody>,
    /// Each face's kernel id at this revision and its label.
    faces: Vec<(FaceId, String)>,
    /// Persistent display references in the same order as `faces`.
    face_names: Vec<String>,
    /// The most any of its bodies' triangles may be from its faces.
    chord: f64,
    /// How far each triangle may be from the face it stands for, with what the sweep leaves
    /// for rounding: a flat face with straight edges is its triangles.
    fine: Vec<f64>,
    /// Each body's mesh with its hierarchy, in the part's frame. Derived.
    solids: OnceLock<Vec<Solid>>,
    /// The same of all of them together, when there are several. Derived.
    whole: OnceLock<Solid>,
}

/// One body of a [`LocalMesh`].
struct LocalBody {
    id: BodyId,
    /// A box it is all in.
    within: Bounds,
    /// Its triangles.
    triangles: std::ops::Range<usize>,
    /// How far they may be from its faces.
    chord: f64,
    /// The body is not exact: `chord` was measured, not proven.
    about: bool,
    /// What is known of its inside.
    inside: Inside,
}

/// What a flat face's triangles are allowed, in millimetres: more than a solved pose and a
/// coordinate kept in binary32 are ever off.
const FLAT_MM: f64 = 5e-4;

impl LocalMesh {
    fn made_of(&self, which: std::ops::Range<usize>, chord: f64) -> Solid {
        let point = |i: u32| DVec3::from_array(self.positions[i as usize].map(f64::from));
        let tris = self.indices.as_chunks::<3>().0[which.clone()].iter().map(|t| t.map(point)).collect();
        let solid = Solid::new(tris, self.triangle_faces[which.clone()].to_vec(), chord);
        solid.known_to(self.fine[which].to_vec())
    }

    /// Its bodies, each a closed solid: what how deep parts are into each other is asked of.
    fn solids(&self) -> &[Solid] {
        let solid = |body: &LocalBody| self.made_of(body.triangles.clone(), body.chord).with_inside(body.inside);
        self.solids.get_or_init(|| self.bodies.iter().map(solid).collect())
    }

    /// All its bodies together, which may touch or share space: what says how far apart parts are
    /// and whether a point is in one.
    fn solid(&self) -> &Solid {
        match self.solids() {
            [one] => one,
            _ => self
                .whole
                .get_or_init(|| self.made_of(0..self.triangle_faces.len(), self.chord).with_inside(self.inside())),
        }
    }

    /// Whether any of its bodies is not exact.
    fn about(&self) -> bool {
        self.bodies.iter().any(|body| body.about)
    }

    /// What is known of the inside of all its bodies together: no more than of each.
    fn inside(&self) -> Inside {
        let first = self.bodies.first().map_or(Inside::Nothing, |body| body.inside);
        if self.bodies.iter().all(|body| body.inside == first) { first } else { Inside::Unknown }
    }

    /// A box all of `body` is in where the part is placed by `at`.
    fn body_box(&self, body: BodyId, at: &Placement) -> Option<Bounds> {
        let own = self.bodies.iter().find(|own| own.id == body)?.within;
        let pick = |high: bool, axis: usize| if high { own.max[axis] } else { own.min[axis] };
        let corner = |i: usize| at.apply(DVec3::new(pick(i & 1 != 0, 0), pick(i & 2 != 0, 1), pick(i & 4 != 0, 2)));
        let placed = Bounds::of(&std::array::from_fn::<_, 8, _>(corner));
        let extent = placed.min.abs().max(placed.max.abs()).max_element().max(1.0);
        Some(placed.grown(geometry::ROUNDING * extent))
    }
}

/// A part's reference and its certified mesh; no mesh for a field.
type PartMesh = (DocRef, Option<Arc<LocalMesh>>);

/// Certified meshes by part, revision and chord bound. Derived: dropping it changes
/// nothing but how soon the next check comes.
#[derive(Clone, Default)]
pub(crate) struct Certified {
    meshes: HashMap<MeshKey, Arc<LocalMesh>>,
}

/// Which part, configuration and chord a certified mesh is of.
type MeshKey = (DocumentId, ContentHash, Option<ConfigurationId>, u64);

/// Meshes kept between checks.
const MESHES_KEPT: usize = 256;

/// A part occurrence in scope.
struct Entry {
    row: OccurrenceIndex,
    path: OccurrencePath,
    label: String,
}

fn invalid(message: impl Into<String>) -> CheckRefusal {
    CheckRefusal::new(CheckCode::Invalid, message)
}

fn from_mate(r: MateRefusal) -> (CheckCode, String) {
    let code = match r.code {
        RefusalCode::UnsupportedConfiguration => CheckCode::UnsupportedConfiguration,
        RefusalCode::ProofUnavailable => CheckCode::ProofUnavailable,
        _ => CheckCode::Invalid,
    };
    (code, r.message)
}

impl AssemblyDocument {
    /// Checks interference, or with `request.clearance` verifies a clearance, between
    /// every pair of parts in scope. Refines certified meshes with exact queries on
    /// solids rebuilt at their pinned revisions and changes nothing.
    pub fn check_interference(&mut self, request: &CheckRequest) -> Result<CheckReport, CheckRefusal> {
        self.check_pairs(request, &|_| {})
    }

    /// [`Self::check_interference`], telling the share of it that is done. It ends early, as a
    /// refusal, when the thread's interrupt is stopped.
    fn check_pairs(&mut self, request: &CheckRequest, tell: &dyn Fn(f64)) -> Result<CheckReport, CheckRefusal> {
        let cancelled = || match crate::timeline::interrupted() {
            true => Err(invalid(CHECK_CANCELLED)),
            false => Ok(()),
        };
        // Checks read the assembled positions, never the exploded view.
        self.collapse();
        let (lo, hi) = CHORD_RANGE_MM;
        if !(request.chord.is_finite() && (lo..=hi).contains(&request.chord)) {
            return Err(invalid(format!("the chord bound is {lo} mm to {hi} mm")));
        }
        if let Some(c) = request.clearance
            && !(c.is_finite() && c >= 0.0)
        {
            return Err(invalid("a clearance is a length of zero or more"));
        }
        self.finish_loading();
        let (entries, unread) = self.scope_parts(request)?;
        if entries.len() < 2 {
            let mut message = "a check compares two parts or more".to_owned();
            for branch in &unread {
                message += &format!("; {}: {}", branch.label, branch.message);
            }
            return Err(CheckRefusal::new(CheckCode::TooFewParts, message));
        }
        let mut parts = Vec::new();
        // A sub-assembly whose structure could not be read hides parts nobody knows of, so
        // the check is not complete; it is listed as it stands, by path and cause.
        let mut skipped = unread;
        let mut solids = Vec::new();
        let count = entries.len();
        for (i, entry) in entries.into_iter().enumerate() {
            cancelled()?;
            // The parts' shapes are about half of it.
            tell(0.5 * i as f64 / count as f64);
            match self.placed(&entry, request.chord) {
                Ok(placed) => {
                    parts.push(CheckedPart {
                        path: entry.path.clone(),
                        label: entry.label.clone(),
                        document: placed.source.id.expect("a proven part has an id"),
                        revision: placed.source.pinned.clone(),
                        triangles: placed.mesh.as_ref().map_or(0, |(solid, _)| solid.count()),
                        about: placed.about(),
                    });
                    solids.push((entry, placed));
                }
                Err((code, message)) => {
                    skipped.push(SkippedPart { path: entry.path, label: entry.label, code, message, assembly: false })
                }
            }
        }
        let contacts = if request.outcome_only { Vec::new() } else { self.contacts() };
        let mut results = Vec::new();
        let (mut clear, mut interferes, mut touching, mut open) = (0, 0, 0, 0);
        let (mut below, mut met, mut undecided) = (0, 0, 0);
        let mut pairs = 0;
        // A pair that is clear, and by the clearance asked for, is counted and not listed, so
        // how far apart it is need not be measured.
        let meshes: Vec<Option<&Solid>> = solids.iter().map(|(_, p)| p.mesh.as_ref().map(|(s, _)| s)).collect();
        let settled = clear_pairs(&meshes, request.clearance, self.options.loads_here());
        let all = (solids.len() * solids.len().saturating_sub(1) / 2).max(1);
        for i in 0..solids.len() {
            for j in i + 1..solids.len() {
                pairs += 1;
                let (a, b) = (&solids[i], &solids[j]);
                let mesh_pair = a.1.mesh.as_ref().zip(b.1.mesh.as_ref());
                if settled[i][j - i - 1] {
                    clear += 1;
                    met += usize::from(request.clearance.is_some());
                    continue;
                }
                cancelled()?;
                tell(0.5 + 0.5 * pairs as f64 / all as f64);
                // The exact solids say nothing of a part that is not exact.
                let about = a.1.about() || b.1.about();
                let mut exact = None;
                let (mut result, near) = mesh_pair.map_or_else(
                    || (undecided_pair(request.clearance), Vec::new()),
                    |((x, _), (y, _))| {
                        // The exact solids are asked first: when they settle whether the parts share
                        // material, the meshes only have to show where.
                        let deep = || {
                            let shared = || material::shared(&a.1.deep(), &b.1.deep());
                            if about {
                                return shared();
                            }
                            let sources = ((&a.0, &a.1.source), (&b.0, &b.1.source));
                            let said = exact.insert(self.exact_relation(sources.0, sources.1, request.clearance));
                            match said.as_ref().ok().and_then(ExactRelation::overlaps) {
                                Some(false) => None,
                                Some(true) if request.outcome_only => None,
                                _ => shared(),
                            }
                        };
                        compare(x, y, deep, request.clearance)
                    },
                );
                result.a = a.0.path.clone();
                result.b = b.0.path.clone();
                result.a_label = a.0.label.clone();
                result.b_label = b.0.label.clone();
                if let Some(((solid_a, mesh_a), (solid_b, mesh_b))) = mesh_pair {
                    let label = |m: &LocalMesh, s: &Solid, t: u32| m.faces[s.face(t) as usize].1.clone();
                    result.faces = near
                        .iter()
                        .map(|(ta, tb)| FacePair { a: label(mesh_a, solid_a, *ta), b: label(mesh_b, solid_b, *tb) })
                        .fold(Vec::new(), |mut v, p| {
                            if !v.contains(&p) && v.len() < FACE_PAIRS {
                                v.push(p);
                            }
                            v
                        });
                    if result.outcome != Outcome::Clear {
                        self.add_contacts(
                            &mut result,
                            &contacts,
                            (solid_a, mesh_a, &a.1.source),
                            (solid_b, mesh_b, &b.1.source),
                        );
                    }
                } else {
                    result.why = "The parts' material bounds do not yet settle this comparison.".into();
                }
                let settle = |result: &mut PairResult| {
                    if let Some(((x, _), (y, _))) = mesh_pair {
                        about::settle(result, (x, &a.1.deep()), (y, &b.1.deep()), request.clearance);
                    }
                };
                let mut sharing = None;
                if about {
                    settle(&mut result);
                } else if result.outcome != Outcome::Clear || result.clearance == Some(ClearanceOutcome::Undecided) {
                    let said = exact.unwrap_or_else(|| {
                        self.exact_relation((&a.0, &a.1.source), (&b.0, &b.1.source), request.clearance)
                    });
                    sharing = said.as_ref().ok().map(|said| said.sharing.clone());
                    refine(&mut result, said, request.clearance);
                    // The exact queries are about solids. Of surfaces the meshes say more.
                    if result.outcome == Outcome::TouchingOrUndecided && (a.1.hollow() || b.1.hollow()) {
                        settle(&mut result);
                    }
                }
                if result.outcome == Outcome::Interferes && !request.outcome_only && !a.1.hollow() && !b.1.hollow() {
                    // Finer meshes say no more of a part that is not exact.
                    let thin = result.witness.is_none() && !about;
                    let volume = result.overlap_mm3.map(|v| v.hi);
                    result.depth_mm = self.measured((&a.0, &a.1), (&b.0, &b.1), thin, volume, sharing.as_deref());
                    if let Some(depth) = result.depth_mm {
                        result.why +=
                            &format!(" It is {} thick at its thickest.", span(depth.lo, depth.hi.unwrap_or(depth.lo)));
                    }
                }
                match result.outcome {
                    Outcome::Clear => clear += 1,
                    Outcome::Interferes => interferes += 1,
                    Outcome::Touching => touching += 1,
                    Outcome::TouchingOrUndecided => open += 1,
                }
                match result.clearance {
                    Some(ClearanceOutcome::Below) => below += 1,
                    Some(ClearanceOutcome::Met) => met += 1,
                    Some(ClearanceOutcome::Undecided) => undecided += 1,
                    None => {}
                }
                let listed = match result.clearance {
                    Some(c) => c != ClearanceOutcome::Met,
                    None => result.outcome != Outcome::Clear,
                };
                if listed || !result.exact_refused.is_empty() {
                    results.push(result);
                }
            }
        }
        let rank = |r: &PairResult| match (r.clearance, r.outcome) {
            (_, Outcome::Interferes) => 0,
            (Some(ClearanceOutcome::Below), _) => 1,
            _ => 2,
        };
        results.sort_by(|p, q| rank(p).cmp(&rank(q)).then(p.a.cmp(&q.a)).then(p.b.cmp(&q.b)));
        let clearance = request.clearance.is_some();
        Ok(CheckReport {
            kind: if clearance { "clearance" } else { "interference" }.into(),
            tier: "exact_and_certified_mesh".into(),
            clearance_mm: request.clearance,
            chord_mm: request.chord,
            rounding_mm: solids
                .iter()
                .filter_map(|(_, part)| part.mesh.as_ref().map(|(solid, _)| solid.rounding))
                .fold(0.0, f64::max),
            complete: skipped.is_empty(),
            parts,
            skipped,
            pairs,
            clear,
            interferes,
            touching,
            touching_or_undecided: open,
            below: clearance.then_some(below),
            met: clearance.then_some(met),
            undecided: clearance.then_some(undecided),
            results,
            refused: Vec::new(),
        })
    }

    /// The part occurrences a request names, in table order, each once, and the
    /// sub-assemblies in scope or above it whose pinned structure could not be read, so
    /// whose parts are not known. Suppressed branches are left out, and hidden ones unless asked for, as their
    /// parts are.
    fn scope_parts(&self, request: &CheckRequest) -> Result<(Vec<Entry>, Vec<SkippedPart>), CheckRefusal> {
        let roots: Vec<OccurrenceIndex> = match &request.scope {
            CheckScope::Assembly => vec![OccurrenceIndex::ROOT],
            CheckScope::Occurrences(paths) => paths
                .iter()
                .map(|p| self.table.find(p).ok_or_else(|| invalid(format!("the assembly has no occurrence {p}"))))
                .collect::<Result<_, _>>()?,
        };
        let mut rows: Vec<OccurrenceIndex> = roots.into_iter().flat_map(|r| self.table.subtree(r)).collect();
        rows.sort();
        rows.dedup();
        // A sub-assembly is known only at its pinned revision. One whose structure could
        // not be read hides its parts; one shown from another revision places them where
        // that revision does, not where the pin does. Either way its parts are left out
        // and it is listed, whether it is in the scope or above it.
        let unknown = |row: OccurrenceIndex| -> Option<String> {
            if !self.table.flags(row).has(Flags::ASSEMBLY) {
                return None;
            }
            let def = self.store.get(self.table.definition(row));
            let cause = def.problem.as_ref().map(|p| format!(": {p}")).unwrap_or_default();
            match (&def.assembly, def.state) {
                (None, _) => Some(format!("its structure could not be read, so its parts are not known{cause}")),
                (Some(_), LoadState::Stale) => Some(format!(
                    "the version this assembly was saved with could not be read, so where its parts sit is not known{cause}"
                )),
                _ => None,
            }
        };
        // Down from the root, an occurrence's own hidden or suppressed flag is trusted only
        // while every assembly above it is known at its pin, since an unknown one supplied
        // the flag. The first unknown assembly on the way is listed instead.
        let mut unread: BTreeMap<OccurrenceIndex, String> = BTreeMap::new();
        let mut parts = Vec::new();
        for row in rows {
            let mut chain = vec![row];
            while let Some(up) = self.table.parent(*chain.last().expect("one row")) {
                chain.push(up);
            }
            chain.pop(); // the root: always known, never hidden
            let mut in_scope = true;
            for &r in chain.iter().rev() {
                let f = self.table.flags(r);
                let out = f.has(Flags::REMOVED)
                    || f.has(Flags::SUPPRESSED_SELF)
                    || (!request.include_hidden && f.has(Flags::HIDDEN_SELF));
                if out {
                    in_scope = false;
                    break;
                }
                if let Some(why) = unknown(r) {
                    unread.entry(r).or_insert(why);
                    in_scope = false;
                    break;
                }
            }
            if in_scope && !self.table.flags(row).has(Flags::ASSEMBLY) {
                parts.push(Entry { row, path: self.table.path(row), label: self.label(row) });
            }
        }
        let unread = unread
            .into_iter()
            .map(|(row, message)| SkippedPart {
                path: self.table.path(row),
                label: self.label(row),
                code: CheckCode::ProofUnavailable,
                message,
                assembly: true,
            })
            .collect();
        Ok((parts, unread))
    }

    /// A part occurrence's certified mesh, or its exact-query source for a field.
    fn placed(&mut self, entry: &Entry, chord: f64) -> Result<Placed, (CheckCode, String)> {
        let (source, mesh) = self.part_mesh(entry.row, &entry.path, &entry.label, chord)?;
        let Some(mesh) = mesh else { return Ok(Placed { mesh: None, bodies: Vec::new(), source }) };
        let solid = mesh.solid().placed(&self.checked_world(entry.row));
        if !(0..solid.count() as u32).all(|t| solid.triangle(t).iter().all(|p| p.is_finite())) {
            return Err((
                CheckCode::UnsupportedBody,
                format!("{}: a placed mesh point is not a finite number", entry.label),
            ));
        }
        let mut bodies = Vec::new();
        if chord != DEFAULT_CHORD_MM || mesh.solids().len() > 1 {
            let at = self.checked_world(entry.row);
            let usual = self.certified_mesh(&source, DEFAULT_CHORD_MM)?;
            bodies = usual.iter().flat_map(|mesh| mesh.solids()).map(|solid| solid.placed(&at)).collect();
        }
        Ok(Placed { mesh: Some((solid, mesh)), bodies, source })
    }

    /// The reference and the certified mesh of the part shown at `path`; no mesh for a field.
    fn part_mesh(
        &mut self,
        row: OccurrenceIndex,
        path: &OccurrencePath,
        label: &str,
        chord: f64,
    ) -> Result<PartMesh, (CheckCode, String)> {
        let def = self.store.get(self.table.definition(row));
        if def.kind == DocKind::Mesh {
            return Err((CheckCode::MeshReference, format!("{label} is a mesh reference body; it has no exact solid")));
        }
        let source = {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            let source = scope.part_shown(path).map_err(from_mate)?;
            self.rebased_source(&source, &scope.chain(path))
        };
        let mesh = self.certified_mesh(&source, chord)?;
        Ok((source, mesh))
    }

    /// The certified mesh of the part `r` pins, rebuilt from that revision's bytes.
    fn certified_mesh(&mut self, r: &DocRef, chord: f64) -> Result<Option<Arc<LocalMesh>>, (CheckCode, String)> {
        let id = r.id.ok_or((CheckCode::ProofUnavailable, "the reference has no document id".to_owned()))?;
        let key = (id, r.pinned.clone(), r.configuration.clone(), chord.to_bits());
        if let Some(mesh) = self.certified.meshes.get(&key) {
            return Ok(Some(mesh.clone()));
        }
        let part = self.proof_part(r).map_err(from_mate)?;
        let part = part.lock().expect("the part lock");
        let name = crate::occurrence::label_of(r);
        let bodies = part.solid_bodies();
        if bodies.is_empty() {
            return Err((CheckCode::ProofUnavailable, format!("{name} has no body")));
        }
        if part.active_field().is_some() {
            return Ok(None);
        }
        let params = TessellationParams {
            chord_height: chord,
            curve_angle_deg: 0.0,
            surface_angle_deg: 0.0,
            max_edge_length: 0.0,
            max_aspect_ratio: 0.0,
        };
        let refused = |e: KernelError| {
            let code = match e {
                KernelError::Unsupported(_) => CheckCode::UnsupportedBody,
                _ => CheckCode::ProofUnavailable,
            };
            (code, format!("{name}: {e}"))
        };
        let kernel = part.kernel();
        // One mesh of all its bodies.
        let mut mesh = Mesh::default();
        let mut local_bodies: Vec<LocalBody> = Vec::with_capacity(bodies.len());
        for &body in &bodies {
            // A body that is not exact is compared by its mesh and how far that was found to stray.
            let exact = matches!(kernel.body_accuracy(body), Ok(BodyAccuracy::Exact));
            let measured = if exact { None } else { kernel.measured_mesh(body, &params).map_err(refused)? };
            let about = measured.is_some();
            let (own, chord) = match measured {
                Some(sampled) => {
                    // Without it nothing can be said of how near another part comes.
                    let stray = sampled.stray_mm.ok_or_else(|| {
                        let why = "how far it is off could not be measured, so it cannot be compared; look at it \
                                   closely instead";
                        (CheckCode::UnsupportedBody, format!("{name}: {why}"))
                    })?;
                    (sampled.mesh, stray)
                }
                None => (kernel.tessellate(body, &params).map_err(refused)?, chord),
            };
            let inside = match kernel.body_kind(body) {
                Ok(BodyKind::Sheet) => Inside::Nothing,
                _ if about && !about::closes(&own) => Inside::Unknown,
                _ => Inside::Known,
            };
            if own.unproved && !about {
                return Err((
                    CheckCode::UnsupportedBody,
                    format!("{name}: its shape could not be worked out finely enough to compare"),
                ));
            }
            if let Some(c) = own.unavailable_controls.iter().find(|c| c.contains("chord")) {
                return Err((CheckCode::UnsupportedBody, format!("{name}: the mesh chord bound is unavailable ({c})")));
            }
            let points: Vec<DVec3> = own.positions.iter().map(|p| DVec3::from_array(p.map(f64::from))).collect();
            let before = mesh.triangle_faces.len();
            local_bodies.push(LocalBody {
                id: body,
                within: Bounds::of(&points).grown(chord),
                triangles: before..before + own.triangle_faces.len(),
                chord,
                about,
                inside,
            });
            let first = mesh.positions.len() as u32;
            mesh.indices.extend(own.indices.iter().map(|i| i + first));
            mesh.positions.extend(own.positions);
            mesh.triangle_faces.extend(own.triangle_faces);
        }
        // A body whose topology cannot be read has no face known to be flat.
        let topologies: Vec<_> = bodies.iter().filter_map(|body| part.kernel().topology(*body).ok()).collect();
        let edges = topologies.iter().flat_map(|t| &t.edges);
        let straight: BTreeSet<EdgeId> = edges.filter(|e| e.curve == CurveKind::Line).map(|e| e.id).collect();
        let planes = topologies.iter().flat_map(|t| &t.faces).filter(|f| f.surface == SurfaceKind::Plane);
        let flat: BTreeSet<FaceId> =
            planes.filter(|f| f.edges.iter().all(|e| straight.contains(e))).map(|f| f.id).collect();
        let mut faces: Vec<(FaceId, String)> = Vec::new();
        let mut fine_faces: Vec<f64> = Vec::new();
        let mut face_names = Vec::new();
        // Coordinates are kept in binary32.
        let extent = mesh.positions.iter().flatten().fold(0.0_f64, |m, v| m.max(f64::from(v.abs())));
        let least = FLAT_MM + 1e-6 * extent;
        let mut index: BTreeMap<FaceId, u32> = BTreeMap::new();
        let triangle_faces = mesh
            .triangle_faces
            .iter()
            .enumerate()
            .map(|(t, f)| {
                *index.entry(*f).or_insert_with(|| {
                    let label = part.face_label(*f).map(|l| l.text).unwrap_or_else(|| format!("Face {}", f.raw()));
                    face_names.push(part.face_name(*f));
                    faces.push((*f, label));
                    // A plane with straight edges is its triangles.
                    let own = local_bodies.iter().find(|body| body.triangles.contains(&t));
                    let own = own.filter(|body| body.about || !flat.contains(f));
                    fine_faces.push(least + own.map_or(0.0, |body| body.chord));
                    faces.len() as u32 - 1
                })
            })
            .collect::<Vec<u32>>();
        let fine = triangle_faces.iter().map(|f| fine_faces[*f as usize]).collect();
        let local = Arc::new(LocalMesh {
            positions: mesh.positions,
            indices: mesh.indices,
            triangle_faces,
            chord: local_bodies.iter().map(|body| body.chord).fold(0.0, f64::max),
            bodies: local_bodies,
            faces,
            face_names,
            fine,
            solids: OnceLock::new(),
            whole: OnceLock::new(),
        });
        drop(part);
        if self.certified.meshes.len() >= MESHES_KEPT {
            self.certified.meshes.clear();
        }
        self.certified.meshes.insert(key, local.clone());
        Ok(Some(local))
    }

    /// The root's face mates that hold two opposed faces exactly on one plane, by proof
    /// on the accepted placements: the mate, both ends and their faces.
    fn contacts(&mut self) -> Vec<MateContact> {
        let measured = self.mate_measurements();
        let mates: Vec<_> = self.assembly.known_mates().cloned().collect();
        mates
            .iter()
            .filter_map(|m| {
                // Only the families that hold the two planes a fixed distance apart; a
                // reference plane has no face on the mesh.
                let (Mate::Distance { a, b, alignment, .. } | Mate::Coincident { a, b, alignment, .. }) = m else {
                    return None;
                };
                let (Entity::Face(face_a), Entity::Face(face_b)) = (&a.entity, &b.entity) else { return None };
                let (_, Ok(Some(measurement))) = measured.iter().find(|(id, _)| *id == m.id())? else { return None };
                let exact = measurement.certainty == Certainty::Exact && measurement.rational == "0";
                // The world axis both planes lie across, from turns that take each normal
                // exactly onto it.
                let axis = |e: &FaceEndpoint, at: &Placement| {
                    solver::turned(at.rotation, e.entity.stored_normal()?)?.iter().position(|c| *c != 0)
                };
                let [pa, pb] = &measurement.placements;
                let axis = axis(a, pa).filter(|x| axis(b, pb) == Some(*x))?;
                (exact && *alignment == Alignment::Opposed).then(|| MateContact {
                    mate: m.name().to_owned(),
                    a: (a.path.clone(), face_a.clone()),
                    b: (b.path.clone(), face_b.clone()),
                    axis,
                })
            })
            .collect()
    }

    /// Adds exact touching from `contacts` to an undecided or interfering pair.
    fn add_contacts(
        &mut self,
        result: &mut PairResult,
        contacts: &[MateContact],
        a: (&Solid, &Arc<LocalMesh>, &DocRef),
        b: (&Solid, &Arc<LocalMesh>, &DocRef),
    ) {
        for c in contacts {
            let (first, second) = if c.a.0 == result.a && c.b.0 == result.b {
                ((a, &c.a.1), (b, &c.b.1))
            } else if c.a.0 == result.b && c.b.0 == result.a {
                ((a, &c.b.1), (b, &c.a.1))
            } else {
                continue;
            };
            let ((sa, ma, ra), face_a) = first;
            let ((sb, mb, rb), face_b) = second;
            let (Some(fa), Some(fb)) = (self.face_index(ra, ma, face_a), self.face_index(rb, mb, face_b)) else {
                continue;
            };
            // Both placed faces must lie across the axis the mate proved they share.
            if plane_axis(sa, fa) != Some(c.axis) || plane_axis(sb, fb) != Some(c.axis) {
                continue;
            }
            if let Some(p) = geometry::shared_point(sa, fa, sb, fb, c.axis) {
                result.contact.push(Contact {
                    mate: c.mate.clone(),
                    a: ma.faces[fa as usize].1.clone(),
                    b: mb.faces[fb as usize].1.clone(),
                    point: p.to_array(),
                });
            }
        }
        if !result.contact.is_empty() && result.outcome == Outcome::TouchingOrUndecided {
            result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
            if let Some(c) = result.clearance.as_mut() {
                *c = ClearanceOutcome::Below;
            }
            let c = &result.contact[0];
            result.why = format!(
                "Exactly touching: mate {} holds {} and {} on one plane, opposed, and the faces share the point {}. \
                 Overlap elsewhere is not ruled out.",
                c.mate,
                c.a,
                c.b,
                point_text(c.point)
            );
        }
    }

    /// The index in `mesh` of the face a mate names, resolved on the part at the pinned
    /// revision.
    fn face_index(&mut self, r: &DocRef, mesh: &LocalMesh, face: &soliddraft_model::FaceRef) -> Option<u32> {
        let part = self.proof_part(r).ok()?;
        let part = part.lock().ok()?;
        let (_, found) = part.find_face(face).ok()?;
        mesh.faces.iter().position(|(f, _)| *f == found).map(|i| i as u32)
    }
}

/// A root mate holding two opposed faces exactly on one plane.
struct MateContact {
    mate: String,
    a: (OccurrencePath, soliddraft_model::FaceRef),
    b: (OccurrencePath, soliddraft_model::FaceRef),
    /// The world axis normal to the plane they share.
    axis: usize,
}

/// The world axis normal to a planar face, read from its placed triangles.
fn plane_axis(solid: &Solid, face: u32) -> Option<usize> {
    let t = (0..solid.count() as u32).find(|t| solid.face(*t) == face)?;
    let [p, q, r] = solid.triangle(t);
    let n = (q - p).cross(r - p).abs();
    let axis = if n.x >= n.y && n.x >= n.z {
        0
    } else if n.y >= n.z {
        1
    } else {
        2
    };
    (n[axis] > 0.0).then_some(axis)
}

fn point_text(p: [f64; 3]) -> String {
    format!("({}, {}, {}) mm", round(p[0]), round(p[1]), round(p[2]))
}

fn round(v: f64) -> String {
    let r = (v * 1e4).round() / 1e4;
    if r == 0.0 { "0".into() } else { format!("{r}") }
}

fn mm(v: f64) -> String {
    format!("{} mm", round(v))
}

/// A distance known to lie from `lo` to `hi`, as one length when the two round alike.
fn span(lo: f64, hi: f64) -> String {
    if round(lo) == round(hi) { mm(hi) } else { format!("{} to {}", round(lo), mm(hi)) }
}

struct Placed {
    source: DocRef,
    mesh: Option<(Solid, Arc<LocalMesh>)>,
    /// Its bodies' meshes at [`DEFAULT_CHORD_MM`], unless `mesh` is that of its one body.
    bodies: Vec<Solid>,
}

impl Placed {
    /// The bodies that say whether the part is into another: the same whatever is asked for, and
    /// those a drag or a motion looks at.
    fn deep(&self) -> Vec<&Solid> {
        if self.bodies.is_empty() {
            self.mesh.iter().map(|(solid, _)| solid).collect()
        } else {
            self.bodies.iter().collect()
        }
    }

    /// Whether the part is not exact.
    fn about(&self) -> bool {
        self.mesh.as_ref().is_some_and(|(_, mesh)| mesh.about())
    }

    /// Whether no point is known to be inside it.
    fn hollow(&self) -> bool {
        self.mesh.as_ref().is_some_and(|(_, mesh)| mesh.inside() != Inside::Known)
    }
}

fn undecided_pair(clearance: Option<f64>) -> PairResult {
    PairResult {
        a: OccurrencePath::root(),
        b: OccurrencePath::root(),
        a_label: String::new(),
        b_label: String::new(),
        outcome: Outcome::TouchingOrUndecided,
        clearance: clearance.map(|_| ClearanceOutcome::Undecided),
        distance: DistanceBounds { lo: 0.0, hi: None },
        witness: None,
        faces: Vec::new(),
        contact: Vec::new(),
        depth_mm: None,
        overlap_mm3: None,
        contact_faces: None,
        exact_refused: Vec::new(),
        about: false,
        why: String::new(),
    }
}

/// Which later solids each one is [`clear_by`] of. No pair bears on another, so they are
/// settled on every core, unless `here` keeps them on this thread.
fn clear_pairs(solids: &[Option<&Solid>], clearance: Option<f64>, here: bool) -> Vec<Vec<bool>> {
    let row = |i: usize| -> Vec<bool> {
        let pair = |b: &Option<&Solid>| solids[i].zip(*b).is_some_and(|(a, b)| clear_by(a, b, clearance));
        solids[i + 1..].iter().map(pair).collect()
    };
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8);
    if here || threads == 1 {
        return (0..solids.len()).map(row).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= solids.len() {
                return done;
            }
            done.push((i, row(i)));
        }
    };
    let mut rows: Vec<(usize, Vec<bool>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        workers.into_iter().flat_map(|w| w.join().expect("a pair check")).collect()
    });
    rows.sort_by_key(|(i, _)| *i);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Whether two placed solids are proven clear of each other, and farther apart than the
/// clearance when one is given: what [`compare`] says of them, without measuring how far.
fn clear_by(a: &Solid, b: &Solid, clearance: Option<f64>) -> bool {
    let margin = certified::add_up(a.slack(), b.slack());
    let reach = certified::add_up(margin, clearance.unwrap_or(0.0));
    if a.bounds.distance(&b.bounds) > reach {
        return true;
    }
    // Surfaces that do not meet leave each piece wholly inside the other part or outside it.
    let outside =
        |s: &Solid, other: &Solid| s.pieces().iter().all(|t| other.contains(s.triangle(*t)[0]) == Some(false));
    geometry::apart(a, b, reach) && outside(a, b) && outside(b, a)
}

/// How deep two parts are into each other, in millimetres, where each has its bodies in its own frame,
/// every one a closed solid: nothing when they share no space beyond what their meshes leave open.
pub(crate) fn sunk(a: (&[Solid], &Placement), b: (&[Solid], &Placement)) -> Option<f64> {
    let at = sweep::Map::seen(a.1, b.1);
    let pairs = a.0.iter().flat_map(|x| b.0.iter().map(move |y| (x, y)));
    let deep = pairs.filter_map(|(x, y)| {
        let point = depth::shared(x, y, at, depth::Level::Clash)?;
        Some(depth::deepest(x, y, at, point, depth::Level::Clash).1.max(0.0))
    });
    deep.reduce(f64::max)
}

/// A point two placed solids share where they are into each other ([`depth`]).
fn shared(a: &Solid, b: &Solid) -> Option<DVec3> {
    if a.inside != Inside::Known || b.inside != Inside::Known {
        return None;
    }
    depth::shared(a, b, sweep::Map::STAY, depth::Level::Clash)
}

/// What two placed solids are proven to be, and the triangle pairs within the clearance and
/// margin, nearest first, for naming faces. `deep` says what [`shared`] does of them, and is asked
/// only when the meshes do not show them apart. The paths and labels are the caller's.
fn compare(
    a: &Solid,
    b: &Solid,
    deep: impl FnOnce() -> Option<DVec3>,
    clearance: Option<f64>,
) -> (PairResult, Vec<(u32, u32)>) {
    let margin = certified::add_up(a.slack(), b.slack());
    let cutoff = margin + clearance.unwrap_or(0.0);
    let gap = a.bounds.distance(&b.bounds);
    let mut result = undecided_pair(clearance);
    if gap > cutoff {
        // Every point of each mesh lies in its box, so the meshes are at least as far
        // apart as the boxes.
        let lo = certified::sub_down(gap, margin);
        result.outcome = Outcome::Clear;
        result.distance = DistanceBounds { lo, hi: None };
        result.why = format!("The parts are at least {} apart: their meshes' boxes are.", mm(lo));
        result.clearance = clearance.map(|_| ClearanceOutcome::Met);
        return (result, Vec::new());
    }
    let near = geometry::near(a, b, cutoff);
    let faces = near.pairs.iter().map(|(ta, tb, _)| (*ta, *tb)).collect();
    let Some(d) = near.upper else {
        result.why = "A part's mesh is empty.".into();
        result.clearance = clearance.map(|_| ClearanceOutcome::Undecided);
        return (result, faces);
    };
    // The meshes are proven at least `lower` apart and at most `d`.
    let lower = near.lower;
    // The parts are at most this far apart.
    let hi = certified::add_up(d, margin);
    // Where the two meshes' surfaces do not meet, each connected piece of either surface lies
    // wholly inside the other mesh or wholly outside it, and the meshes overlap only where a
    // piece of one lies inside the other. One point per piece settles it, every piece of both:
    // a patterned part's mesh has one piece per copy.
    let inside = |s: &Solid, other: &Solid| -> Vec<Option<bool>> {
        s.pieces().iter().map(|t| other.contains(s.triangle(*t)[0])).collect()
    };
    let found = (lower > margin).then(|| [inside(a, b), inside(b, a)].concat());
    if found.as_ref().is_some_and(|found| found.iter().all(|c| *c == Some(false))) {
        let lo = certified::sub_down(lower, margin);
        result.outcome = Outcome::Clear;
        result.distance = DistanceBounds { lo, hi: Some(hi) };
        result.why = format!(
            "The parts are {} to {} apart: their meshes are {} apart, and each mesh is within {} of its part.",
            mm(lo),
            mm(hi),
            span(lower, d),
            mm(a.slack().max(b.slack()))
        );
    } else if let Some(y) = deep() {
        result.outcome = Outcome::Interferes;
        result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
        result.witness = Some(y.to_array());
        result.why = format!(
            "The point {} is inside both parts: inside both meshes and farther from each than its bound.",
            point_text(y.to_array())
        );
    } else if let Some(found) = found {
        result.distance = DistanceBounds { lo: 0.0, hi: Some(hi) };
        result.why = if found.contains(&Some(true)) {
            "A piece of one part's mesh lies inside the other's, and it is too thin to be sure of."
        } else {
            "Whether a piece of one part's mesh lies inside the other's is unsettled: every containment \
             ray grazed a triangle."
        }
        .into();
    } else {
        result.distance = DistanceBounds { lo: 0.0, hi: Some(hi) };
        result.why = format!(
            "The meshes come within {} of each other, inside the {} the bounds leave open: the parts may \
             touch, overlap by less than that, or stand apart by less than that.",
            mm(d),
            mm(margin)
        );
    }
    result.clearance = clearance.map(|c| match result.outcome {
        Outcome::Interferes => ClearanceOutcome::Below,
        _ if result.distance.hi.is_some_and(|hi| hi <= c) => ClearanceOutcome::Below,
        _ if result.distance.lo > c => ClearanceOutcome::Met,
        _ => ClearanceOutcome::Undecided,
    });
    if let (Some(c), Some(outcome)) = (clearance, result.clearance)
        && outcome != ClearanceOutcome::Undecided
        && result.outcome != Outcome::Interferes
    {
        let side = if outcome == ClearanceOutcome::Met { "more than" } else { "at most" };
        result.why = format!("{} So they are {side} {} apart.", result.why, mm(c));
    }
    (result, faces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::tests_support::block;

    /// The full comparison, which the quick one must agree with.
    fn compare(a: &Solid, b: &Solid, clearance: Option<f64>) -> PairResult {
        let full = super::compare(a, b, || shared(a, b), clearance).0;
        let clear = full.outcome == Outcome::Clear && full.clearance.is_none_or(|c| c == ClearanceOutcome::Met);
        assert_eq!(clear_by(a, b, clearance), clear, "{full:#?}");
        full
    }

    #[test]
    fn three_outcomes_on_blocks() {
        let a = block([0.0; 3], [40.0, 30.0, 10.0], 0.01);
        let apart = block([10.0, 5.0, 12.0], [30.0, 25.0, 18.0], 0.01);
        let r = compare(&a, &apart, None);
        assert_eq!(r.outcome, Outcome::Clear);
        assert!(r.distance.lo > 1.97 && r.distance.lo < 2.0, "{:?}", r.distance);
        let on = block([10.0, 5.0, 10.0], [30.0, 25.0, 16.0], 0.01);
        let r = compare(&a, &on, None);
        assert_eq!(r.outcome, Outcome::TouchingOrUndecided);
        assert_eq!(r.distance.lo, 0.0);
        let into = block([10.0, 5.0, 9.0], [30.0, 25.0, 15.0], 0.01);
        let r = compare(&a, &into, None);
        assert_eq!(r.outcome, Outcome::Interferes);
        assert!(r.witness.is_some());
    }

    #[test]
    fn clearance_is_proven_both_ways_or_undecided() {
        let a = block([0.0; 3], [40.0, 30.0, 10.0], 0.01);
        let b = block([10.0, 5.0, 12.0], [30.0, 25.0, 18.0], 0.01);
        assert_eq!(compare(&a, &b, Some(1.0)).clearance, Some(ClearanceOutcome::Met));
        assert_eq!(compare(&a, &b, Some(3.0)).clearance, Some(ClearanceOutcome::Below));
        // Two millimetres apart, asked for two: the bounds cannot tell.
        assert_eq!(compare(&a, &b, Some(2.0)).clearance, Some(ClearanceOutcome::Undecided));
        let into = block([10.0, 5.0, 9.0], [30.0, 25.0, 15.0], 0.01);
        assert_eq!(compare(&a, &into, Some(0.5)).clearance, Some(ClearanceOutcome::Below));
    }

    #[test]
    fn near_parallel_ridges_never_prove_a_clearance_they_miss() {
        // The parts are 0.01 mm apart where the ridges cross; the margin is about 0.002 mm.
        // Asked for 0.011 mm, the bounds cannot tell, at the review's 9e-7 rad as at its
        // controls, 0 and 1.1e-6 rad.
        for angle in [0.0, 9e-7, 1.1e-6] {
            let (a, b) = geometry::tests_support::ridges(angle, 0.001);
            let r = compare(&a, &b, Some(0.011));
            assert_eq!(r.clearance, Some(ClearanceOutcome::Undecided), "angle {angle}: {r:#?}");
            assert!(r.distance.lo <= 0.01, "angle {angle}: {:?}", r.distance);
            assert!(r.distance.hi.is_some_and(|hi| hi >= 0.01), "angle {angle}: {:?}", r.distance);
            // Asked for 0.007 mm, below the distance less the margin, the clearance is met.
            assert_eq!(compare(&a, &b, Some(0.007)).clearance, Some(ClearanceOutcome::Met), "angle {angle}");
        }
    }

    /// The review's patterned part: 100 unit cubes 20 mm apart along x, in `order`.
    fn cubes(order: impl IntoIterator<Item = usize>) -> Solid {
        let at = |i: usize| ([20.0 * i as f64, 0.0, 0.0], [20.0 * i as f64 + 1.0, 1.0, 1.0]);
        geometry::tests_support::boxes(&order.into_iter().map(at).collect::<Vec<_>>(), 0.001)
    }

    #[test]
    fn a_piece_of_a_part_inside_another_part_is_never_clear() {
        // B holds the whole of cube 2, [40, 41] x [0, 1] x [0, 1], and its surface is 4 mm
        // from every cube's. Neither mesh's first vertex is inside the other, in any order.
        let b = block([35.0, -4.0, -4.0], [46.0, 7.0, 7.0], 0.001);
        let orders: [Vec<usize>; 3] = [
            (0..100).collect(),
            [2].into_iter().chain((0..100).filter(|i| *i != 2)).collect(),
            (0..100).rev().collect(),
        ];
        for order in orders {
            let first = order[0];
            let a = cubes(order);
            for (x, y) in [(&a, &b), (&b, &a)] {
                let r = compare(x, y, Some(0.5));
                assert_eq!((r.outcome, r.clearance), (Outcome::Interferes, Some(ClearanceOutcome::Below)), "{r:#?}");
                let w = r.witness.expect("a witness");
                assert!(w[0] > 40.0 && w[0] < 41.0, "cube {first} first: {w:?}");
            }
        }
    }

    #[test]
    fn a_piece_too_thin_to_prove_is_undecided_not_clear() {
        // A plate 0.0015 mm thick, thinner than twice its mesh's bound, inside B: no point
        // is proven inside both, and B holds it all the same.
        let a = geometry::tests_support::boxes(&[([0.0; 3], [1.0; 3]), ([40.0, 0.0, 0.0], [41.0, 1.0, 0.0015])], 0.001);
        let b = block([35.0, -4.0, -4.0], [46.0, 7.0, 7.0], 0.001);
        let r = compare(&a, &b, Some(0.5));
        assert_eq!(
            (r.outcome, r.clearance),
            (Outcome::TouchingOrUndecided, Some(ClearanceOutcome::Undecided)),
            "{r:#?}"
        );
        assert_eq!(r.distance.lo, 0.0);
        assert!(r.why.starts_with("A piece of one part's"), "{}", r.why);
    }

    #[test]
    fn pieces_of_a_part_all_outside_another_are_clear() {
        // B between cubes 0 and 1, 4 mm from each.
        let b = block([5.0, -4.0, -4.0], [16.0, 7.0, 7.0], 0.001);
        for a in [cubes(0..100), cubes((0..100).rev())] {
            let r = compare(&a, &b, Some(0.5));
            assert_eq!((r.outcome, r.clearance), (Outcome::Clear, Some(ClearanceOutcome::Met)), "{r:#?}");
            assert!(r.distance.lo > 3.99 && r.distance.lo < 4.0, "{:?}", r.distance);
        }
    }

    #[test]
    fn a_long_skinny_face_never_proves_a_clearance_it_misses() {
        // The review's blocks: A's top face is a 30 m by 0.0625 mm strip of two slivers and
        // B's underside is exactly 0.015625 mm over it. Binary64 projection onto a sliver
        // put B 0.022 mm away, past 0.018 mm with the margin; the gap fails 0.018 mm.
        let a = block([0.0, 0.0, -1.0], [30_000.0, 0.0625, 0.0], 0.001);
        let b = block([21_000.0, 0.015625, 0.015625], [21_001.0, 0.0234375, 1.0], 0.001);
        // Shorter by ten along x, or ten times wider along y: the same gap.
        let short = (
            block([0.0, 0.0, -1.0], [3_000.0, 0.0625, 0.0], 0.001),
            block([2_100.0, 0.015625, 0.015625], [2_101.0, 0.0234375, 1.0], 0.001),
        );
        let wide = (
            block([0.0, 0.0, -1.0], [30_000.0, 0.625, 0.0], 0.001),
            block([21_000.0, 0.15625, 0.015625], [21_001.0, 0.234375, 1.0], 0.001),
        );
        // Moved 100 m off the origin in x and y: every coordinate is still exact in f32.
        let moved = (
            block([100_000.0, 100_000.0, -1.0], [130_000.0, 100_000.062_5, 0.0], 0.001),
            block([121_000.0, 100_000.015_625, 0.015625], [121_001.0, 100_000.023_437_5, 1.0], 0.001),
        );
        let cases = [("long", (&a, &b)), ("short", (&short.0, &short.1)), ("wide", (&wide.0, &wide.1))];
        for (name, (a, b)) in cases.into_iter().chain([("moved", (&moved.0, &moved.1))]) {
            for (x, y) in [(a, b), (b, a)] {
                let r = compare(x, y, Some(0.018));
                assert_eq!((r.outcome, r.clearance), (Outcome::Clear, Some(ClearanceOutcome::Below)), "{name}: {r:#?}");
                let hi = r.distance.hi.expect("an upper bound");
                assert!(r.distance.lo <= 0.015625 && hi >= 0.015625, "{name}: {:?}", r.distance);
                // Under the gap less the margin, the clearance is met.
                let r = compare(x, y, Some(0.012));
                assert_eq!(r.clearance, Some(ClearanceOutcome::Met), "{name}: {r:#?}");
            }
        }
    }

    #[test]
    fn a_part_inside_another_is_not_clear() {
        let a = block([0.0; 3], [40.0, 30.0, 10.0], 0.01);
        let b = block([10.0, 10.0, 2.0], [20.0, 20.0, 8.0], 0.01);
        assert_eq!(compare(&a, &b, None).outcome, Outcome::Interferes);
    }
}
