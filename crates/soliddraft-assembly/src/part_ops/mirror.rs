//! Mirror components across a plane. A placement cannot reflect, so each copy is either
//! the same file turned, which is the mirror image when the part is symmetric ([`Hand`]),
//! or a new opposite-hand file, a true mirror image that follows its source. Left to the
//! mirror, a copy is whichever of the two is the mirror image.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DMat3, DQuat, DVec3};
use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId, StatedName};
use soliddraft_model::Document as PartDocument;

use super::{Hand, Publish, invalid, root_path};
use crate::cuts::{AssemblyCut, CutStart};
use crate::document::{AssemblyDocument, EditError};
use crate::mates::EndpointSelector;
use crate::mates::bodies::Scope;
use crate::mesh::MeshBounds;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::{ComponentId, OccurrencePath, Step};
use crate::placement::{Aabb, Placement};
use crate::schema::{Assembly, Component, OccurrenceAppearance, OppositeAssembly, OppositePart, Override};

/// One of a part's own axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorAxis {
    /// The part's X axis.
    X,
    /// Its Y axis.
    Y,
    /// Its Z axis.
    Z,
}

impl MirrorAxis {
    /// The three.
    pub const ALL: [MirrorAxis; 3] = [MirrorAxis::X, MirrorAxis::Y, MirrorAxis::Z];

    /// The unit vector.
    pub fn vector(self) -> DVec3 {
        match self {
            MirrorAxis::X => DVec3::X,
            MirrorAxis::Y => DVec3::Y,
            MirrorAxis::Z => DVec3::Z,
        }
    }

    /// The axis of a part placed at `at` that lies most along `normal`: flipping it keeps
    /// the part turned as it was, which is what a user expects of a symmetric part.
    pub fn facing(at: &Placement, normal: DVec3) -> MirrorAxis {
        let local = at.rotation.inverse() * normal;
        MirrorAxis::ALL
            .into_iter()
            .max_by(|a, b| local.dot(a.vector()).abs().total_cmp(&local.dot(b.vector()).abs()))
            .expect("three axes")
    }
}

/// What one copy is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum MirrorChoice {
    /// What gives the mirror image: the same file turned when the part is symmetric, and its
    /// opposite hand when it is not. A mesh has no opposite hand, so it is always turned.
    #[default]
    Automatic,
    /// The same file, turned as the mirror image with one of its own axes flipped about
    /// its middle.
    Same {
        /// The axis; when not named, one the part is symmetric along, or else the one facing
        /// the mirror plane.
        flip: Option<MirrorAxis>,
    },
    /// A new opposite-hand file.
    Opposite {
        /// The file; beside the source when not named.
        file: Option<PathBuf>,
    },
}

/// A mirror plane in the assembly's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MirrorPlane {
    /// A point on it.
    pub point: DVec3,
    /// Its normal.
    pub normal: DVec3,
}

impl MirrorPlane {
    /// The assembly's Right, Front or Top plane.
    pub fn datum(name: &str) -> Option<MirrorPlane> {
        let normal = match name.trim().to_ascii_lowercase().trim_end_matches(" plane") {
            "right" => DVec3::X,
            "front" => DVec3::Y,
            "top" => DVec3::Z,
            _ => return None,
        };
        Some(MirrorPlane { point: DVec3::ZERO, normal })
    }

    /// The reflection of a point.
    pub fn reflect(&self, p: DVec3) -> DVec3 {
        let n = self.normal.normalize_or_zero();
        p - n * (2.0 * (p - self.point).dot(n))
    }
}

/// A reflection in the plane with this unit normal through the origin.
fn householder(n: DVec3) -> DMat3 {
    DMat3::IDENTITY - DMat3::from_cols(n * n.x, n * n.y, n * n.z) * 2.0
}

/// Where the mirror image of a part placed at `at` is placed, when the part is first
/// reflected in its own plane square to `axis` through `middle`. A part symmetric about
/// that plane, or the opposite hand made by that reflection (`middle` at the origin), is
/// then the exact mirror image.
pub fn mirrored_placement(plane: &MirrorPlane, at: &Placement, axis: DVec3, middle: DVec3) -> Placement {
    let n = plane.normal.normalize_or_zero();
    let turn = householder(n) * at.matrix() * householder(axis);
    let flipped = axis * (2.0 * middle.dot(axis));
    Placement::new(DQuat::from_mat3(&turn), plane.reflect(at.apply(flipped)))
}

/// One copy a mirror will place.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedCopy {
    /// The component mirrored.
    pub source: ComponentId,
    /// Where the copy goes.
    pub placement: Placement,
    /// What it is, with the axis and file filled in: never automatic.
    pub choice: MirrorChoice,
    /// Whether what is mirrored has a left and a right hand.
    pub hand: Hand,
    /// Whether the copy is the mirror image. `None` when its shape could not be read closely
    /// enough to tell.
    pub mirrors: Option<bool>,
    /// The parts inside an opposite-hand sub-assembly that are the same file turned.
    pub inside: Vec<TurnedInside>,
    /// What the user should know about it: it is not the mirror image, or an earlier opposite
    /// hand is not used because it has edits of its own.
    pub notes: Vec<String>,
}

/// A part or sub-assembly inside an opposite-hand sub-assembly that is the same file turned
/// there.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnedInside {
    /// Where it is.
    pub path: OccurrencePath,
    /// The axis of its own it flips.
    pub flip: MirrorAxis,
    /// What it flips about, in its own frame.
    pub middle: DVec3,
    /// Whether it has a left and a right hand.
    pub hand: Hand,
}

impl TurnedInside {
    /// Whether it is its own mirror image there, as [`PlannedCopy::mirrors`].
    pub fn mirrors(&self) -> Option<bool> {
        self.hand.mirrors(self.flip)
    }
}

/// What a mirror made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mirrored {
    /// The new components.
    pub components: Vec<ComponentId>,
    /// The new files, sub-assemblies after their parts.
    pub files: Vec<PathBuf>,
    /// What else the user should know.
    pub notes: Vec<String>,
    /// Whether every copy is known to be the mirror image.
    pub exact: bool,
}

/// Which opposite hand of a document is wanted. A part has one; a sub-assembly has one for
/// each pose and set of choices it is mirrored in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wanted {
    document: DocumentId,
    configuration: Option<ConfigurationId>,
    parts: Vec<OppositePart>,
}

/// What a file is to an opposite hand that is wanted.
enum Standing {
    /// Something else.
    Other,
    /// It, with edits of its own.
    Edited,
    /// It.
    Same,
}

impl Wanted {
    /// The opposite hand the file in `bytes` was made as, if it is one.
    pub(super) fn read(bytes: &[u8], kind: DocKind) -> Option<Wanted> {
        match kind {
            DocKind::Part => {
                let part = soliddraft_model::file::PartIdentity::read(bytes).ok()?;
                let document = part.opposite_of()?.document;
                Some(Wanted { document, configuration: None, parts: Vec::new() })
            }
            _ => {
                let package = crate::file::AssemblyPackage::from_bytes(bytes.to_vec()).ok()?;
                let of = package.assembly().opposite_of.clone()?;
                Some(Wanted { document: of.document, configuration: of.configuration, parts: of.parts })
            }
        }
    }

    fn standing(&self, bytes: &[u8], kind: DocKind, revision: &ContentHash) -> Standing {
        if Wanted::read(bytes, kind).as_ref() != Some(self) {
            return Standing::Other;
        }
        let made = match kind {
            DocKind::Part => soliddraft_model::file::PartIdentity::read(bytes)
                .ok()
                .and_then(|p| Some((p.opposite_of()?.revision.clone(), p.edited_since_made()))),
            _ => crate::file::AssemblyPackage::from_bytes(bytes.to_vec()).ok().and_then(|p| {
                let of = p.assembly().opposite_of.as_ref()?;
                Some((of.revision.clone(), p.assembly().without_opposite_hash() != of.generated))
            }),
        };
        match made {
            Some((_, true)) => Standing::Edited,
            Some((made_from, false)) if made_from == *revision => Standing::Same,
            _ => Standing::Other,
        }
    }
}

/// The file each opposite hand goes to: one file serves every copy of one, and two never
/// share a file.
type Chosen = Vec<(Wanted, PathBuf)>;

fn choose(chosen: &mut Chosen, wanted: &Wanted, file: &Path) -> Result<(), EditError> {
    match chosen.iter().find(|(_, taken)| taken == file) {
        Some((by, _)) if by == wanted => Ok(()),
        Some(_) => Err(invalid(format!("{} cannot hold two different opposite hands", file.display()))),
        None => {
            chosen.push((wanted.clone(), file.to_path_buf()));
            Ok(())
        }
    }
}

/// What building opposite-hand files has made so far.
pub(super) struct Making<'a> {
    files: &'a mut dyn Publish,
    /// Every file written, to take back when the operation is refused.
    written: Vec<(PathBuf, Vec<u8>)>,
    pub(super) chosen: Chosen,
    /// Files used as they are, whatever was done to them since they were made.
    pub(super) settled: HashSet<PathBuf>,
    notes: Vec<String>,
}

impl<'a> Making<'a> {
    pub(super) fn new(files: &'a mut dyn Publish) -> Making<'a> {
        Making { files, written: Vec::new(), chosen: Vec::new(), settled: HashSet::new(), notes: Vec::new() }
    }

    fn publish(&mut self, path: &Path, bytes: Vec<u8>) -> Result<(), EditError> {
        self.files.publish(path, &bytes).map_err(invalid)?;
        self.written.push((path.to_path_buf(), bytes));
        Ok(())
    }

    /// What the user should know about the files chosen.
    pub(super) fn into_notes(self) -> Vec<String> {
        self.notes
    }

    /// Takes back every file written.
    pub(super) fn withdraw(self) {
        for (path, bytes) in self.written {
            self.files.withdraw(&path, &bytes);
        }
    }
}

impl AssemblyDocument {
    /// The middle of what root component `component` places, in its own frame: of the
    /// parts' exact boxes, or of their display meshes where there is no exact body.
    pub fn component_middle(&mut self, component: ComponentId) -> Result<DVec3, EditError> {
        self.finish_loading();
        let row = self.table.find(&root_path(component)).ok_or(EditError::NoComponent(component))?;
        self.middle_of(row)
    }

    pub(super) fn middle_of(&mut self, row: OccurrenceIndex) -> Result<DVec3, EditError> {
        let worlds = self.accepted_worlds().into_owned();
        let back = worlds[row.0 as usize].inverse();
        let mut stack = vec![row];
        let mut all = Aabb::EMPTY;
        while let Some(r) = stack.pop() {
            if self.table.flags(r).has(Flags::ASSEMBLY) {
                stack.extend(self.table.children(r).filter(|c| !self.table.flags(*c).has(Flags::REMOVED)));
                continue;
            }
            let local = match self.exact_box(r) {
                Some(found) => found,
                None => match self.store.get(self.table.definition(r)).mesh.as_ref() {
                    Some(mesh) => mesh.bounds(),
                    None => continue,
                },
            };
            all.add(&local.placed(&back.compose(&worlds[r.0 as usize])));
        }
        if all.is_empty() {
            return Err(invalid("that component has no shape to mirror"));
        }
        // A middle a hair off zero would tilt nothing but would show in every number.
        let tidy = |v: f64| (v * 1e9).round() / 1e9 + 0.0;
        let c = all.center();
        Ok(DVec3::new(tidy(c.x), tidy(c.y), tidy(c.z)))
    }

    fn exact_box(&mut self, row: OccurrenceIndex) -> Option<Aabb> {
        let path = self.table.path(row);
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        // The file's own box: a copy places the file, not this occurrence's cuts.
        let source = scope.part_file(&path).ok()?;
        let source = self.rebased_source(&source, &scope.chain(&path));
        let part = self.proof_part(&source).ok()?;
        let part = part.lock().ok()?;
        let v = |v: soliddraft_kernel_api::Vec3| DVec3::new(v.x, v.y, v.z);
        let mut all = Aabb::EMPTY;
        for (_, body) in part.live_bodies() {
            let topology = part.kernel().topology(body).ok()?;
            all.add(&Aabb { min: v(topology.bbox.min), max: v(topology.bbox.max) });
        }
        (!all.is_empty()).then_some(all)
    }

    /// The plane of the planar face a selector names, in the assembly's frame.
    pub fn face_mirror_plane(&mut self, face: &EndpointSelector) -> Result<MirrorPlane, EditError> {
        self.finish_loading();
        let (point, normal) = self.face_plane(face).map_err(|r| invalid(r.message))?;
        Ok(MirrorPlane { point, normal })
    }

    /// Where a mirror of `items` across `plane` puts each copy, with the defaults filled
    /// in; `inner` as in [`AssemblyDocument::mirror`]. Changes nothing.
    pub fn mirror_plan(
        &mut self,
        plane: &MirrorPlane,
        items: &[(ComponentId, MirrorChoice)],
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Result<Vec<PlannedCopy>, EditError> {
        self.finish_loading();
        if !plane.normal.is_finite() || !plane.point.is_finite() || plane.normal.length() < 1e-9 {
            return Err(invalid("a mirror needs a plane"));
        }
        if items.is_empty() {
            return Err(invalid("pick the components to mirror"));
        }
        let n = plane.normal.normalize();
        let (inner, turned) = self.settled_inside(items, inner)?;
        let mut planned: Vec<PlannedCopy> = Vec::new();
        let mut chosen = Chosen::new();
        for (source, choice) in items {
            let c = self.assembly.component(*source).ok_or(EditError::NoComponent(*source))?.clone();
            let document = self.placed_document(*source)?;
            let row = self.table.find(&root_path(*source)).ok_or(EditError::NoComponent(*source))?;
            let hand = self.hand_of(row);
            let facing = MirrorAxis::facing(&c.placement, n);
            let mesh = document.kind == DocKind::Mesh;
            let choice = match choice {
                MirrorChoice::Automatic => match hand.flip(facing) {
                    None if !mesh => MirrorChoice::Opposite { file: None },
                    flip => MirrorChoice::Same { flip },
                },
                picked => picked.clone(),
            };
            let mut notes = Vec::new();
            let mut inside = Vec::new();
            let (placement, choice, mirrors) = match choice {
                MirrorChoice::Opposite { file } => {
                    if mesh {
                        return Err(invalid("a mesh reference has no opposite hand; place the same one"));
                    }
                    let wanted = self.wanted(row, &document, &inner)?;
                    let mut note = None;
                    let file = match file {
                        Some(file) => file.clone(),
                        None => self.opposite_file(&document, &wanted, &chosen, &mut note),
                    };
                    notes.extend(note);
                    choose(&mut chosen, &wanted, &file)?;
                    let at = mirrored_placement(plane, &c.placement, DVec3::X, DVec3::ZERO);
                    inside = turned.iter().filter(|t| t.path.starts_with(&root_path(*source))).cloned().collect();
                    let mut mirrors = Some(true);
                    for part in &inside {
                        notes.extend(self.not_the_image(&part.path, part.flip, &part.hand));
                        mirrors = match (mirrors, part.mirrors()) {
                            (Some(false), _) | (_, Some(false)) => Some(false),
                            (all, own) => all.and(own),
                        };
                    }
                    (at, MirrorChoice::Opposite { file: Some(file) }, mirrors)
                }
                MirrorChoice::Same { flip } => {
                    let flip = flip.or(hand.flip(facing)).unwrap_or(facing);
                    let middle = self.turned_about(row, flip)?;
                    let at = mirrored_placement(plane, &c.placement, flip.vector(), middle);
                    notes.extend(self.not_the_image(&root_path(*source), flip, &hand));
                    (at, MirrorChoice::Same { flip: Some(flip) }, hand.mirrors(flip))
                }
                MirrorChoice::Automatic => unreachable!("settled above"),
            };
            planned.push(PlannedCopy { source: *source, placement, choice, hand, mirrors, inside, notes });
        }
        Ok(planned)
    }

    /// The middle the occurrence at `row` is flipped about along `flip`: where it is symmetric,
    /// or else the middle of its box.
    fn turned_about(&mut self, row: OccurrenceIndex, flip: MirrorAxis) -> Result<DVec3, EditError> {
        match self.hand_of(row).middle(flip) {
            Some(middle) => Ok(middle),
            None => self.middle_of(row),
        }
    }

    /// `inner` with the axis of every part that is the same file turned filled in, for the
    /// parts inside each of `items` that can be an opposite hand, and those parts.
    fn settled_inside(
        &mut self,
        items: &[(ComponentId, MirrorChoice)],
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Result<(BTreeMap<OccurrencePath, MirrorChoice>, Vec<TurnedInside>), EditError> {
        let (mut settled, mut turned) = (inner.clone(), Vec::new());
        for (source, choice) in items {
            if matches!(choice, MirrorChoice::Same { .. }) {
                continue;
            }
            let row = self.table.find(&root_path(*source)).ok_or(EditError::NoComponent(*source))?;
            let mut stack = self.live_children(row);
            while let Some(child) = stack.pop() {
                let MirrorChoice::Same { flip } = self.inner_choice(child, inner) else {
                    stack.extend(self.live_children(child));
                    continue;
                };
                let path = self.table.path(child);
                let hand = self.hand_of(child);
                let facing = MirrorAxis::facing(&self.placed_local(child), DVec3::X);
                let flip = flip.or(hand.flip(facing)).unwrap_or(facing);
                let middle = self.turned_about(child, flip)?;
                settled.insert(path.clone(), MirrorChoice::Same { flip: Some(flip) });
                turned.push(TurnedInside { path, flip, middle, hand });
            }
        }
        Ok((settled, turned))
    }

    /// What to say of the occurrence at `path` when, turned with `flip` flipped, it is not
    /// known to be its own mirror image.
    fn not_the_image(&self, path: &OccurrencePath, flip: MirrorAxis, hand: &Hand) -> Option<String> {
        let row = self.table.find(path)?;
        let name = self.listed_label(row);
        let mesh = self.reference(self.table.definition(row)).is_some_and(|r| r.kind == DocKind::Mesh);
        match hand.mirrors(flip) {
            Some(true) => None,
            Some(false) => Some(match (hand.flip(flip), mesh) {
                (Some(right), _) => format!(
                    "{name} turned with its {flip:?} axis flipped is not its mirror image; with {right:?} flipped it is"
                ),
                (None, false) => format!(
                    "{name} has a left and a right hand, so the same part turned is not its mirror image; its \
                     opposite hand is"
                ),
                (None, true) => format!(
                    "{name} has a left and a right hand, so the same mesh turned is not its mirror image; \
                     converted to solid it can have an opposite hand"
                ),
            }),
            None if mesh => Some(format!("{name} turned may differ from its mirror image")),
            None => Some(format!("{name} turned may differ from its mirror image; its opposite hand does not")),
        }
    }

    /// The file the `wanted` opposite hand of `document` gets: the one `chosen` for it, or
    /// "<name> (mirrored)" beside the source, the first name that is free or holds it
    /// already. `note` says when one was passed over because the user has edited it.
    fn opposite_file(&self, document: &DocRef, wanted: &Wanted, chosen: &Chosen, note: &mut Option<String>) -> PathBuf {
        if let Some((_, file)) = chosen.iter().find(|(by, _)| by == wanted) {
            return file.clone();
        }
        let source = self
            .source_file(document)
            .unwrap_or_else(|| self.path().map_or_else(|| PathBuf::from(&document.path), |p| document.stored_path(p)));
        let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let extension = source.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        (1..)
            .map(|n| match n {
                1 => format!("{stem} (mirrored)"),
                n => format!("{stem} (mirrored {n})"),
            })
            .find_map(|name| {
                let file = source.with_file_name(format!("{name}.{extension}"));
                if chosen.iter().any(|(_, taken)| *taken == file) {
                    return None;
                }
                let Some(bytes) = self.bytes_at(&file) else { return Some(file) };
                match wanted.standing(&bytes, document.kind, &document.pinned) {
                    Standing::Same => Some(file),
                    Standing::Edited => {
                        *note = Some(format!("{name} has edits of its own, so a new opposite hand is made beside it"));
                        None
                    }
                    Standing::Other => None,
                }
            })
            .expect("some name is free")
    }

    /// Mirrors `items` across `plane`. `inner` picks what a part inside an opposite-hand
    /// sub-assembly is, by its path; without a pick it is an opposite hand too. Opposite-
    /// hand files are written through `files`, and taken back when the mirror is refused.
    /// One undo step, which leaves the files where they are.
    pub fn mirror(
        &mut self,
        plane: &MirrorPlane,
        items: &[(ComponentId, MirrorChoice)],
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        files: &mut dyn Publish,
    ) -> Result<Mirrored, EditError> {
        let planned = self.mirror_plan(plane, items, inner)?;
        let mut inner = inner.clone();
        for part in planned.iter().flat_map(|copy| &copy.inside) {
            inner.insert(part.path.clone(), MirrorChoice::Same { flip: Some(part.flip) });
        }
        let mut making = Making::new(files);
        let done = self.place_mirrored(&planned, &inner, &mut making);
        match done {
            Ok(mut done) => {
                done.files = making.written.into_iter().map(|(path, _)| path).collect();
                done.exact = planned.iter().all(|copy| copy.mirrors == Some(true));
                done.notes = planned.into_iter().flat_map(|copy| copy.notes).chain(making.notes).collect();
                done.notes.dedup();
                Ok(done)
            }
            Err(e) => {
                making.withdraw();
                Err(e)
            }
        }
    }

    fn place_mirrored(
        &mut self,
        planned: &[PlannedCopy],
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        making: &mut Making<'_>,
    ) -> Result<Mirrored, EditError> {
        // The files planned are spoken for before the parts inside them choose theirs.
        for copy in planned {
            if let MirrorChoice::Opposite { file: Some(file) } = &copy.choice {
                let row = self.table.find(&root_path(copy.source)).ok_or(EditError::NoComponent(copy.source))?;
                let wanted = self.wanted(row, &self.placed_document(copy.source)?, inner)?;
                choose(&mut making.chosen, &wanted, file)?;
            }
        }
        // Every file first: making them reads the structure as it is now.
        let mut placed: Vec<(PlannedCopy, OccurrenceIndex, Option<DocRef>)> = Vec::new();
        for copy in planned {
            let row = self.table.find(&root_path(copy.source)).ok_or(EditError::NoComponent(copy.source))?;
            let reference = match &copy.choice {
                MirrorChoice::Automatic | MirrorChoice::Same { .. } => None,
                MirrorChoice::Opposite { file } => {
                    let document = self.placed_document(copy.source)?;
                    Some(self.opposite_of_row(row, &document, file.as_deref(), inner, making)?.1)
                }
            };
            placed.push((copy.clone(), row, reference));
        }
        let mut truth = self.assembly.clone();
        let mut done = Mirrored::default();
        for (copy, row, reference) in placed {
            let was = truth.component(copy.source).ok_or(EditError::NoComponent(copy.source))?.clone();
            let opposite = reference.is_some();
            let source = match reference {
                Some(reference) => truth.add_source(reference),
                None => was.source,
            };
            let id = truth.add_component(source, copy.placement);
            let new = truth.component_mut(id).expect("just added");
            new.hidden = was.hidden;
            new.suppressed = was.suppressed;
            // A copy is placed by the plane from where the original is, so it stays there
            // as the original does.
            new.fixed = was.fixed;
            // A new opposite-hand sub-assembly has no mates to move by.
            new.rigid = was.rigid || (opposite && new.rigid);
            if opposite {
                truth.appearances.extend(self.opposite_colours(row, id, inner));
            } else {
                new.rigid = was.rigid;
                carry_over(&mut truth, copy.source, id);
            }
            done.components.push(id);
        }
        self.accept("Mirror components", truth)?;
        Ok(done)
    }

    /// The assembly's colours on the component at `row` and what is inside it, for its
    /// opposite hand `to`.
    fn opposite_colours(
        &self,
        row: OccurrenceIndex,
        to: ComponentId,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Vec<OccurrenceAppearance> {
        let own = self.table.path(row);
        let colours = self.assembly.appearances.iter().filter(|c| c.path.starts_with(&own));
        colours
            .filter_map(|c| {
                let mut steps = vec![Step::component(to)];
                steps.extend(self.opposite_path(row, &below(&own, &c.path), inner)?.0);
                Some(OccurrenceAppearance { path: OccurrencePath(steps), ..c.clone() })
            })
            .collect()
    }

    /// The rows directly under `row` that are not deleted.
    fn live_children(&self, row: OccurrenceIndex) -> Vec<OccurrenceIndex> {
        self.table.children(row).filter(|c| !self.table.flags(*c).has(Flags::REMOVED)).collect()
    }

    /// The truth of the sub-assembly at `row`, as it is placed there.
    fn authored(&self, row: OccurrenceIndex) -> Result<Arc<Assembly>, EditError> {
        if row == OccurrenceIndex::ROOT {
            return Ok(Arc::new(self.assembly.clone()));
        }
        let sub = self.store.get(self.table.definition(row)).assembly.clone();
        sub.ok_or_else(|| invalid("the sub-assembly could not be read, so it has no opposite hand"))
    }

    /// What the part or sub-assembly at `row`, inside a mirrored one, is to be: the same file
    /// turned or its opposite hand. An axis nobody named is not filled in.
    fn inner_choice(&self, row: OccurrenceIndex, inner: &BTreeMap<OccurrencePath, MirrorChoice>) -> MirrorChoice {
        let mesh = self.reference(self.table.definition(row)).is_some_and(|r| r.kind == DocKind::Mesh);
        match inner.get(&self.table.path(row)).cloned().unwrap_or_default() {
            MirrorChoice::Automatic if mesh => MirrorChoice::Same { flip: None },
            MirrorChoice::Automatic => MirrorChoice::Opposite { file: None },
            picked => picked,
        }
    }

    /// What the assemblies above the occurrence at `path` say about those inside it, each by
    /// its path from there. What an outer assembly says wins.
    fn said_below(&self, path: &OccurrencePath) -> Vec<Override> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let mut out: BTreeMap<OccurrencePath, Override> = BTreeMap::new();
        for depth in 0..path.steps().len() {
            let Some(holder) = scope.assembly_at(path, depth) else { continue };
            let own = OccurrencePath(path.steps()[depth..].to_vec());
            for o in holder.overrides.iter().filter(|o| o.path != own && o.path.starts_with(&own)) {
                let rest = below(&own, &o.path);
                let said = out.entry(rest.clone()).or_insert_with(|| Override::at(rest));
                said.hidden = said.hidden.or(o.hidden);
                said.suppressed = said.suppressed.or(o.suppressed);
                said.placement = said.placement.or(o.placement);
                said.flexible = said.flexible.or(o.flexible);
                for (mate, angles) in &o.mechanical_angles {
                    said.mechanical_angles.entry(*mate).or_insert(*angles);
                }
            }
        }
        out.into_values().collect()
    }

    /// What an opposite hand of the sub-assembly at `row` keeps for each occurrence inside.
    pub(super) fn kept_parts(
        &self,
        row: OccurrenceIndex,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Vec<OppositePart> {
        let own = self.table.path(row);
        let mut parts: BTreeMap<OccurrencePath, OppositePart> = BTreeMap::new();
        for o in self.said_below(&own) {
            let Override { path, placement, hidden, suppressed, flexible, .. } = o;
            if placement.is_some() || hidden.is_some() || suppressed.is_some() || flexible.is_some() {
                parts.insert(
                    path.clone(),
                    OppositePart { placement, hidden, suppressed, flexible, ..OppositePart::at(path) },
                );
            }
        }
        let mut stack = self.live_children(row);
        while let Some(child) = stack.pop() {
            match self.inner_choice(child, inner) {
                MirrorChoice::Same { flip } => {
                    let path = below(&own, &self.table.path(child));
                    parts.entry(path.clone()).or_insert_with(|| OppositePart::at(path)).same = flip;
                }
                _ => stack.extend(self.live_children(child)),
            }
        }
        parts.into_values().collect()
    }

    fn wanted(
        &self,
        row: OccurrenceIndex,
        document: &DocRef,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Result<Wanted, EditError> {
        let id = document.id.ok_or_else(|| invalid("the source has no document id"))?;
        Ok(match document.kind {
            DocKind::Assembly => Wanted {
                document: id,
                configuration: document.configuration.clone(),
                parts: self.kept_parts(row, inner),
            },
            _ => Wanted { document: id, configuration: None, parts: Vec::new() },
        })
    }

    /// The component each occurrence directly inside the sub-assembly at `row` is in its
    /// opposite hand. The source's component ids are kept, so what names a part of this one
    /// still finds it when it is made again; pattern copies number on from the source's.
    fn opposite_ids(&self, row: OccurrenceIndex) -> Result<HashMap<Step, ComponentId>, EditError> {
        let mut next = self.authored(row)?.next_id.max(1);
        let steps = self.live_children(row).into_iter().map(|child| self.table.step(child));
        Ok(steps
            .map(|step| match step.member {
                None => (step, step.component),
                Some(_) => {
                    next += 1;
                    (step, ComponentId(next - 1))
                }
            })
            .collect())
    }

    /// Where the occurrence at `path`, inside the one at `row`, is in that one's opposite
    /// hand. `None` when it is not there.
    fn opposite_path(
        &self,
        row: OccurrenceIndex,
        path: &OccurrencePath,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Option<OccurrencePath> {
        let (mut at, mut same) = (row, false);
        let mut out = Vec::new();
        for step in path.steps() {
            let child = self.live_children(at).into_iter().find(|c| self.table.step(*c) == *step)?;
            // Below the same file turned, nothing has another number.
            out.push(if same { *step } else { Step::component(*self.opposite_ids(at).ok()?.get(step)?) });
            same |= matches!(self.inner_choice(child, inner), MirrorChoice::Same { .. });
            at = child;
        }
        Some(OccurrencePath(out))
    }

    /// The opposite hand of what `row` places, in `file` or one chosen for it, written
    /// unless it is there. The file and a reference to it.
    fn opposite_of_row(
        &mut self,
        row: OccurrenceIndex,
        document: &DocRef,
        file: Option<&Path>,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        making: &mut Making<'_>,
    ) -> Result<(PathBuf, DocRef), EditError> {
        let wanted = self.wanted(row, document, inner)?;
        let file = match file {
            Some(file) => file.to_path_buf(),
            None => {
                let mut note = None;
                let file = self.opposite_file(document, &wanted, &making.chosen, &mut note);
                making.notes.extend(note);
                file
            }
        };
        choose(&mut making.chosen, &wanted, &file)?;
        if let Some((_, bytes)) = making.written.iter().find(|(path, _)| *path == file) {
            let made = self.opposite_reference(&file, bytes, document)?;
            return Ok((file, made));
        }
        if let Some(bytes) = self.bytes_at(&file) {
            let usable = making.settled.contains(&file)
                || matches!(wanted.standing(&bytes, document.kind, &document.pinned), Standing::Same);
            if !usable {
                return Err(invalid(format!("{} already exists", file.display())));
            }
            let made = self.opposite_reference(&file, &bytes, document)?;
            return Ok((file, made));
        }
        let bytes = match document.kind {
            DocKind::Part => {
                let path = self.table.path(row);
                let scope = Scope::new(&self.assembly, &self.table, &self.store);
                let chain = scope.chain(&path);
                let source = self.rebased_source(document, &chain);
                let bytes = self.revision_bytes(&source).map_err(invalid)?;
                let from = self.source_file(&source);
                let kernel = self.kernel_source()?.kernel().clone();
                let relative = relative_to(&file, from.as_deref(), &source);
                let part = PartDocument::opposite_hand(&bytes, kernel, relative, None).map_err(invalid)?;
                part.to_bytes().map_err(|e| invalid(e.to_string()))?
            }
            _ => self.opposite_assembly(row, document, &file, inner, making, None, wanted.parts, None)?,
        };
        let made = self.opposite_reference(&file, &bytes, document)?;
        making.publish(&file, bytes)?;
        Ok((file, made))
    }

    fn opposite_reference(&self, file: &Path, bytes: &[u8], source: &DocRef) -> Result<DocRef, EditError> {
        let mut r = self.reference_to(file, bytes)?;
        // A part shows the configuration its source is placed in.
        if r.kind == DocKind::Part {
            r.configuration = source.configuration.clone();
        }
        Ok(r)
    }

    /// The bytes of the opposite hand of the sub-assembly at `row`, for the file
    /// `file`: each part inside mirrored, in the pose it shows, with no mates. `id` keeps
    /// an earlier file's identity, and `parts` is what the file records for each part.
    #[allow(clippy::too_many_arguments, reason = "each is one input of the file made")]
    pub(super) fn opposite_assembly(
        &mut self,
        row: OccurrenceIndex,
        document: &DocRef,
        file: &Path,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        making: &mut Making<'_>,
        id: Option<DocumentId>,
        parts: Vec<OppositePart>,
        called: Option<StatedName>,
    ) -> Result<Vec<u8>, EditError> {
        let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut sub = Assembly::new(name);
        let across = MirrorPlane { point: DVec3::ZERO, normal: DVec3::X };
        let authored = self.authored(row)?;
        let children = self.live_children(row);
        let ids = self.opposite_ids(row)?;
        let mut kept = Vec::new();
        for child in children {
            let step = self.table.step(child);
            let path = self.table.path(child);
            let flags = self.table.flags(child);
            let local = self.placed_local(child);
            let flexible = flags.has(Flags::ASSEMBLY) && self.is_flexible(&path);
            let reference = self
                .reference(self.table.definition(child))
                .cloned()
                .ok_or_else(|| invalid("a part inside the sub-assembly has no source"))?;
            let chain = Scope::new(&self.assembly, &self.table, &self.store).chain(&path);
            let source = self.rebased_source(&reference, &chain);
            let component = ids[&step];
            let (placement, document) = match self.inner_choice(child, inner) {
                MirrorChoice::Same { flip } => {
                    let flip = flip.unwrap_or_else(|| MirrorAxis::facing(&local, DVec3::X));
                    let middle = self.turned_about(child, flip)?;
                    // Made again, it can have lost the symmetry it was turned by.
                    if id.is_some() {
                        let hand = self.hand_of(child);
                        making.notes.extend(self.not_the_image(&path, flip, &hand));
                    }
                    // Seen from the mirrored sub-assembly: its own reflection, then this one.
                    let at = mirrored_placement(&across, &local, flip.vector(), middle);
                    // It keeps the pose it shows: what is said of the parts inside it goes along.
                    for mut o in self.said_below(&path) {
                        o.path.0.insert(0, Step::component(component));
                        sub.overrides.push(o);
                    }
                    let absolute = self.source_file(&source).unwrap_or_else(|| PathBuf::from(&source.path));
                    let mut r = source.clone();
                    r.set_path(file, &absolute);
                    (at, r)
                }
                choice => {
                    let MirrorChoice::Opposite { file: chosen } = choice else {
                        unreachable!("a part inside is turned or an opposite hand")
                    };
                    let (to, made) = self.opposite_of_row(child, &source, chosen.as_deref(), inner, making)?;
                    let at = mirrored_placement(&across, &local, DVec3::X, DVec3::ZERO);
                    let mut r = made;
                    r.set_path(file, &std::path::absolute(&to).map_err(|e| invalid(e.to_string()))?);
                    (at, r)
                }
            };
            let source = sub.add_source(document);
            let was = authored.component(step.component);
            let name = was.and_then(|c| c.name.clone());
            kept.push(Component {
                id: component,
                name,
                source,
                placement,
                hidden: flags.has(Flags::HIDDEN_SELF),
                suppressed: flags.has(Flags::SUPPRESSED_SELF),
                rigid: flags.has(Flags::ASSEMBLY) && !flexible,
                fixed: was.is_some_and(|c| c.fixed),
                number: was.and_then(|c| c.number),
            });
        }
        // Sources took ids from the start; move them past every component's.
        let top = kept.iter().map(|c| c.id.0).max().unwrap_or(0).max(authored.next_id.max(1));
        let shift: HashMap<_, _> =
            sub.sources.iter().enumerate().map(|(i, s)| (s.id, crate::path::SourceId(top + 1 + i as u32))).collect();
        for s in &mut sub.sources {
            s.id = shift[&s.id];
        }
        for c in &mut kept {
            c.source = shift[&c.source];
        }
        sub.next_id = top + 1 + sub.sources.len() as u32;
        sub.components = kept;
        let coloured: BTreeSet<&OccurrencePath> = authored.appearances.iter().map(|c| &c.path).collect();
        for path in coloured {
            if let (Some(colour), Some(to)) = (authored.colour_at(path, None), self.opposite_path(row, path, inner)) {
                sub.set_colour(&to, Some(colour.clone()));
            }
        }
        for cut in authored.cuts.iter().filter(|c| c.written.is_none()) {
            match self.mirrored_cut(row, cut, inner)? {
                Some(cut) => sub.cuts.push(cut),
                None => making.notes.push(format!(
                    "{} is not in {}: the part it starts on is not there",
                    cut.name,
                    file.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
        let source_file = self.source_file(document);
        sub.opposite_of = Some(OppositeAssembly {
            document: document.id.ok_or_else(|| invalid("the source has no document id"))?,
            path: relative_to(file, source_file.as_deref(), document),
            revision: document.pinned.clone(),
            generated: document.pinned.clone(),
            configuration: document.configuration.clone(),
            parts,
        });
        sub.normalize();
        let generated = sub.without_opposite_hash();
        sub.opposite_of.as_mut().expect("just set").generated = generated;
        sub.format = sub.written_format().into();
        sub.validate().map_err(|e| invalid(e.0))?;
        let kernel = self.kernel_source().ok().map(|k| k.kernel().backend());
        let kernel = kernel.map(|b| format!("{} {}", b.name, b.version));
        sub.bytes_stating(id.unwrap_or_default(), kernel, &[], called).map_err(|e| invalid(e.to_string()))
    }
}

impl AssemblyDocument {
    /// `cut`, one of the sub-assembly at `row`, in that one's opposite hand: its line is the
    /// mirror image, seen from the part it starts on there, and its parts are theirs. Holes
    /// that were written into part files are in the opposite hands of those files. `None` when
    /// the part it starts on, or every part it cuts, has none.
    fn mirrored_cut(
        &mut self,
        row: OccurrenceIndex,
        cut: &AssemblyCut,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
    ) -> Result<Option<AssemblyCut>, EditError> {
        let own = self.table.path(row);
        let Some(path) = self.opposite_path(row, &cut.start.path, inner) else { return Ok(None) };
        let parts: Vec<OccurrencePath> = cut.parts.iter().filter_map(|p| self.opposite_path(row, p, inner)).collect();
        if parts.is_empty() {
            return Ok(None);
        }
        let cut = self.seated_cut(&own, cut);
        // Where the start part is in the sub-assembly, and where it is in the opposite hand.
        let across = MirrorPlane { point: DVec3::ZERO, normal: DVec3::X };
        let (mut at, mut there) = (Placement::IDENTITY, Placement::IDENTITY);
        let (mut parent, mut same) = (row, false);
        for step in cut.start.path.steps() {
            let child = self.live_children(parent).into_iter().find(|c| self.table.step(*c) == *step);
            let child = child.expect("it has a path there");
            let local = self.placed_local(child);
            let placed = match self.inner_choice(child, inner) {
                _ if same => local,
                MirrorChoice::Same { flip } => {
                    same = true;
                    let flip = flip.unwrap_or_else(|| MirrorAxis::facing(&local, DVec3::X));
                    mirrored_placement(&across, &local, flip.vector(), self.turned_about(child, flip)?)
                }
                _ => mirrored_placement(&across, &local, DVec3::X, DVec3::ZERO),
            };
            (at, there) = (at.compose(&local), there.compose(&placed));
            parent = child;
        }
        let flat = |v: DVec3| DVec3::new(-v.x, v.y, v.z);
        // An opposite hand is its part's own mirror image, so the line is mirrored in it
        // exactly; on the same file turned it is where the image of the line runs.
        let into = there.inverse();
        let point = |p: [f64; 3]| {
            let p = DVec3::from_array(p);
            if same { into.apply(flat(at.apply(p))) } else { flat(p) }
        };
        let direction = |v: [f64; 3]| {
            let v = DVec3::from_array(v);
            if same { into.rotate(flat(at.rotate(v))).normalize() } else { flat(v) }
        };
        let tidy = |v: DVec3| v.to_array().map(|v| (v * 1e9).round() / 1e9 + 0.0);
        let start = CutStart {
            path,
            point: tidy(point(cut.start.point)),
            normal: direction(cut.start.normal).to_array(),
            x_dir: direction(cut.start.x_dir).to_array(),
            face: None,
        };
        Ok(Some(AssemblyCut { start, parts, ..cut }))
    }
}

/// `path`, at or inside `above`, as seen from there.
fn below(above: &OccurrencePath, path: &OccurrencePath) -> OccurrencePath {
    OccurrencePath(path.steps()[above.steps().len()..].to_vec())
}

/// The path of `from` (or of the reference's own words) as seen from the file `holder`.
pub(super) fn relative_to(holder: &Path, from: Option<&Path>, r: &DocRef) -> String {
    let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut relative = r.clone();
    relative.set_path(&absolute(holder), &absolute(from.unwrap_or(Path::new(&r.path))));
    relative.path
}

/// Gives component `to` what the assembly says about `from`: its colour, and the pose,
/// visibility and colours of the parts inside it.
fn carry_over(truth: &mut Assembly, from: ComponentId, to: ComponentId) {
    let rebase = |p: &OccurrencePath| {
        let mut steps = p.steps().to_vec();
        match steps.first_mut() {
            Some(first) if *first == Step::component(from) => {
                first.component = to;
                Some(OccurrencePath(steps))
            }
            _ => None,
        }
    };
    let overrides: Vec<_> = truth
        .overrides
        .iter()
        .filter_map(|o| {
            let mut copy = o.clone();
            copy.path = rebase(&o.path)?;
            Some(copy)
        })
        .collect();
    truth.overrides.extend(overrides);
    let colours: Vec<_> = truth
        .appearances
        .iter()
        .filter_map(|c| {
            let mut copy = c.clone();
            copy.path = rebase(&c.path)?;
            Some(copy)
        })
        .collect();
    truth.appearances.extend(colours);
}
