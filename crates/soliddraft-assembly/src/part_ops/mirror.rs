//! Mirror components across a plane. A placement cannot reflect, so each copy is either
//! the same file placed as the mirror image as nearly as a rigid move can (exactly so
//! when the part is symmetric), or a new opposite-hand file, a true mirror image that
//! follows its source.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DMat3, DQuat, DVec3};
use serde::{Deserialize, Serialize};
use soliddraft_document::{DocKind, DocRef, DocumentId};
use soliddraft_model::Document as PartDocument;

use super::{Publish, invalid, root_path};
use crate::document::{AssemblyDocument, EditError};
use crate::mates::EndpointSelector;
use crate::mates::bodies::Scope;
use crate::mesh::MeshBounds;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::{ComponentId, OccurrencePath, Step};
use crate::placement::{Aabb, Placement};
use crate::schema::{Assembly, Component, OppositeAssembly};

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
#[derive(Clone, Debug, PartialEq)]
pub enum MirrorChoice {
    /// The same file, turned as the mirror image with one of its own axes flipped about
    /// its middle.
    Same {
        /// The axis; the one facing the mirror plane when not named.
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
    /// What it is, with the axis and file filled in.
    pub choice: MirrorChoice,
}

/// What a mirror made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mirrored {
    /// The new components.
    pub components: Vec<ComponentId>,
    /// The new files, sub-assemblies after their parts.
    pub files: Vec<PathBuf>,
}

/// What building opposite-hand files has made so far.
pub(super) struct Making<'a> {
    files: &'a mut dyn Publish,
    /// Every file written, to take back when the operation is refused.
    written: Vec<(PathBuf, Vec<u8>)>,
    /// The opposite hand of each part made, so one file serves every copy of it.
    pub(super) parts: HashMap<DocumentId, PathBuf>,
}

impl<'a> Making<'a> {
    pub(super) fn new(files: &'a mut dyn Publish) -> Making<'a> {
        Making { files, written: Vec::new(), parts: HashMap::new() }
    }

    fn publish(&mut self, path: &Path, bytes: Vec<u8>) -> Result<(), EditError> {
        self.files.publish(path, &bytes).map_err(invalid)?;
        self.written.push((path.to_path_buf(), bytes));
        Ok(())
    }
}

/// Whether the file at `path` is the opposite hand of `document` at `revision` already.
fn is_opposite_of(
    bytes: &[u8],
    kind: DocKind,
    document: DocumentId,
    revision: &soliddraft_document::ContentHash,
) -> bool {
    let of = match kind {
        DocKind::Part => soliddraft_model::file::PartIdentity::read(bytes)
            .ok()
            .and_then(|p| p.opposite_of().map(|o| (o.document, o.revision.clone()))),
        _ => crate::file::AssemblyPackage::from_bytes(bytes.to_vec())
            .ok()
            .and_then(|p| p.assembly().opposite_of.as_ref().map(|o| (o.document, o.revision.clone()))),
    };
    of.is_some_and(|(d, r)| d == document && r == *revision)
}

impl AssemblyDocument {
    /// The middle of what root component `component` places, in its own frame: of the
    /// parts' exact boxes, or of their display meshes where there is no exact body.
    pub fn component_middle(&mut self, component: ComponentId) -> Result<DVec3, EditError> {
        self.finish_loading();
        let row = self.table.find(&root_path(component)).ok_or(EditError::NoComponent(component))?;
        self.middle_of(row)
    }

    fn middle_of(&mut self, row: OccurrenceIndex) -> Result<DVec3, EditError> {
        let back = self.table.world(row).inverse();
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
            all.add(&local.placed(&back.compose(&self.table.world(r))));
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
        let source = scope.part_source(&path).ok()?;
        let source = self.rebased_source(&source, &scope.chain(&path));
        let part = self.proof_part(&source).ok()?;
        let part = part.lock().ok()?;
        let topology = part.kernel().topology(part.body()?).ok()?;
        let v = |v: soliddraft_kernel_api::Vec3| DVec3::new(v.x, v.y, v.z);
        Some(Aabb { min: v(topology.bbox.min), max: v(topology.bbox.max) })
    }

    /// The plane of the planar face a selector names, in the assembly's frame.
    pub fn face_mirror_plane(&mut self, face: &EndpointSelector) -> Result<MirrorPlane, EditError> {
        self.finish_loading();
        let (point, normal) = self.face_plane(face).map_err(|r| invalid(r.message))?;
        Ok(MirrorPlane { point, normal })
    }

    /// Where a mirror of `items` across `plane` puts each copy, with the defaults filled
    /// in. Changes nothing.
    pub fn mirror_plan(
        &mut self,
        plane: &MirrorPlane,
        items: &[(ComponentId, MirrorChoice)],
    ) -> Result<Vec<PlannedCopy>, EditError> {
        self.finish_loading();
        if !plane.normal.is_finite() || !plane.point.is_finite() || plane.normal.length() < 1e-9 {
            return Err(invalid("a mirror needs a plane"));
        }
        if items.is_empty() {
            return Err(invalid("pick the components to mirror"));
        }
        let n = plane.normal.normalize();
        let mut planned: Vec<PlannedCopy> = Vec::new();
        for (source, choice) in items {
            let c = self.assembly.component(*source).ok_or(EditError::NoComponent(*source))?.clone();
            let document = self.placed_document(*source)?;
            let (placement, choice) = match choice {
                MirrorChoice::Same { flip } => {
                    let flip = flip.unwrap_or_else(|| MirrorAxis::facing(&c.placement, n));
                    let middle = self.component_middle(*source)?;
                    let at = mirrored_placement(plane, &c.placement, flip.vector(), middle);
                    (at, MirrorChoice::Same { flip: Some(flip) })
                }
                MirrorChoice::Opposite { file } => {
                    if document.kind == DocKind::Mesh {
                        return Err(invalid("a mesh reference has no opposite hand; place the same one"));
                    }
                    let file = match file {
                        Some(file) => file.clone(),
                        None => planned
                            .iter()
                            .find_map(|p| match &p.choice {
                                MirrorChoice::Opposite { file }
                                    if self.placed_document(p.source).ok()?.id == document.id =>
                                {
                                    file.clone()
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| self.opposite_file(&document)),
                    };
                    let at = mirrored_placement(plane, &c.placement, DVec3::X, DVec3::ZERO);
                    (at, MirrorChoice::Opposite { file: Some(file) })
                }
            };
            planned.push(PlannedCopy { source: *source, placement, choice });
        }
        Ok(planned)
    }

    /// The name an opposite hand of `document` gets: "<name> (mirrored)" beside it, the
    /// first that is free or already its opposite hand.
    fn opposite_file(&self, document: &DocRef) -> PathBuf {
        let source = self
            .source_file(document)
            .unwrap_or_else(|| self.path().map_or_else(|| PathBuf::from(&document.path), |p| document.stored_path(p)));
        let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let extension = source.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        (1..)
            .map(|n| match n {
                1 => source.with_file_name(format!("{stem} (mirrored).{extension}")),
                n => source.with_file_name(format!("{stem} (mirrored {n}).{extension}")),
            })
            .find(|file| match std::fs::read(file) {
                Ok(bytes) => document.id.is_some_and(|id| is_opposite_of(&bytes, document.kind, id, &document.pinned)),
                Err(_) => true,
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
        let planned = self.mirror_plan(plane, items)?;
        let mut making = Making::new(files);
        let done = self.place_mirrored(&planned, inner, &mut making);
        match done {
            Ok(mut done) => {
                done.files = making.written.into_iter().map(|(path, _)| path).collect();
                Ok(done)
            }
            Err(e) => {
                for (path, bytes) in making.written {
                    making.files.withdraw(&path, &bytes);
                }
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
        // Every file first: making them reads the structure as it is now.
        let mut placed: Vec<(PlannedCopy, Option<DocRef>)> = Vec::new();
        for copy in planned {
            let reference = match &copy.choice {
                MirrorChoice::Same { .. } => None,
                MirrorChoice::Opposite { file } => {
                    let file = file.as_deref().expect("planned with a file");
                    let row = self.table.find(&root_path(copy.source)).ok_or(EditError::NoComponent(copy.source))?;
                    let document = self.placed_document(copy.source)?;
                    Some(self.opposite_of_row(row, &document, file, inner, making)?)
                }
            };
            placed.push((copy.clone(), reference));
        }
        let mut truth = self.assembly.clone();
        let mut done = Mirrored::default();
        for (copy, reference) in placed {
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
            // A new opposite-hand sub-assembly has no mates to move by.
            new.rigid = was.rigid || (opposite && new.rigid);
            if !opposite {
                new.rigid = was.rigid;
                carry_over(&mut truth, copy.source, id);
            }
            done.components.push(id);
        }
        self.accept("Mirror components", truth)?;
        Ok(done)
    }

    /// The opposite hand of what `row` places, written to `file` unless it is there.
    fn opposite_of_row(
        &mut self,
        row: OccurrenceIndex,
        document: &DocRef,
        file: &Path,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        making: &mut Making<'_>,
    ) -> Result<DocRef, EditError> {
        let id = document.id.ok_or_else(|| invalid("the source has no document id"))?;
        if let Some(made) = making.parts.get(&id).filter(|made| made.as_path() == file) {
            let bytes = making.written.iter().find(|(path, _)| path == made).map(|(_, bytes)| bytes.clone());
            let bytes = match bytes {
                Some(bytes) => bytes,
                None => std::fs::read(made).map_err(|e| invalid(e.to_string()))?,
            };
            return self.opposite_reference(file, &bytes, document);
        }
        if let Ok(bytes) = std::fs::read(file) {
            if !is_opposite_of(&bytes, document.kind, id, &document.pinned) {
                return Err(invalid(format!("{} already exists", file.display())));
            }
            making.parts.insert(id, file.to_path_buf());
            return self.opposite_reference(file, &bytes, document);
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
                let relative = relative_to(file, from.as_deref(), &source);
                let part = PartDocument::opposite_hand(&bytes, kernel, relative, None).map_err(invalid)?;
                part.to_bytes().map_err(|e| invalid(e.to_string()))?
            }
            _ => self.opposite_assembly(row, document, file, inner, making, None)?,
        };
        making.parts.insert(id, file.to_path_buf());
        making.publish(file, bytes.clone())?;
        self.opposite_reference(file, &bytes, document)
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
    /// an earlier file's identity.
    pub(super) fn opposite_assembly(
        &mut self,
        row: OccurrenceIndex,
        document: &DocRef,
        file: &Path,
        inner: &BTreeMap<OccurrencePath, MirrorChoice>,
        making: &mut Making<'_>,
        id: Option<DocumentId>,
    ) -> Result<Vec<u8>, EditError> {
        let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut sub = Assembly::new(name);
        let across = MirrorPlane { point: DVec3::ZERO, normal: DVec3::X };
        let authored = if row == OccurrenceIndex::ROOT {
            Arc::new(self.assembly.clone())
        } else {
            let definition = self.table.definition(row);
            self.store
                .get(definition)
                .assembly
                .clone()
                .ok_or_else(|| invalid("the sub-assembly could not be read, so it has no opposite hand"))?
        };
        let children: Vec<OccurrenceIndex> =
            self.table.children(row).filter(|c| !self.table.flags(*c).has(Flags::REMOVED)).collect();
        // The source's component ids are kept, so what names a part of this one still
        // finds it when it is made again; pattern copies number on from the source's.
        let mut next = authored.next_id.max(1);
        let mut same = Vec::new();
        let mut kept = Vec::new();
        for child in children {
            let step = self.table.step(child);
            let path = self.table.path(child);
            let flags = self.table.flags(child);
            let local = self.table.local(child);
            let flexible = flags.has(Flags::ASSEMBLY) && self.is_flexible(&path);
            let reference = self
                .reference(self.table.definition(child))
                .cloned()
                .ok_or_else(|| invalid("a part inside the sub-assembly has no source"))?;
            let chain = Scope::new(&self.assembly, &self.table, &self.store).chain(&path);
            let source = self.rebased_source(&reference, &chain);
            let choice = inner.get(&path).cloned().unwrap_or(match source.kind {
                DocKind::Mesh => MirrorChoice::Same { flip: None },
                _ => MirrorChoice::Opposite { file: None },
            });
            let (placement, document) = match choice {
                MirrorChoice::Same { flip } => {
                    let flip = flip.unwrap_or_else(|| MirrorAxis::facing(&local, DVec3::X));
                    let middle = self.middle_of(child)?;
                    // Seen from the mirrored sub-assembly: its own reflection, then this one.
                    let at = mirrored_placement(&across, &local, flip.vector(), middle);
                    if let Some(document) = source.id {
                        same.push((document, flip));
                    }
                    let absolute = self.source_file(&source).unwrap_or_else(|| PathBuf::from(&source.path));
                    let mut r = source.clone();
                    r.set_path(file, &absolute);
                    (at, r)
                }
                MirrorChoice::Opposite { file: chosen } => {
                    let to = chosen
                        .or_else(|| source.id.and_then(|d| making.parts.get(&d).cloned()))
                        .unwrap_or_else(|| self.opposite_file(&source));
                    let made = self.opposite_of_row(child, &source, &to, inner, making)?;
                    let at = mirrored_placement(&across, &local, DVec3::X, DVec3::ZERO);
                    let mut r = made;
                    r.set_path(file, &std::path::absolute(&to).map_err(|e| invalid(e.to_string()))?);
                    (at, r)
                }
            };
            let source = sub.add_source(document);
            let component = match step.member {
                None => step.component,
                Some(_) => {
                    next += 1;
                    ComponentId(next - 1)
                }
            };
            let name = authored.component(step.component).and_then(|c| c.name.clone());
            kept.push(Component {
                id: component,
                name,
                source,
                placement,
                hidden: flags.has(Flags::HIDDEN_SELF),
                suppressed: flags.has(Flags::SUPPRESSED_SELF),
                rigid: flags.has(Flags::ASSEMBLY) && !flexible,
            });
        }
        // Sources took ids from the start; move them past every component's.
        let top = kept.iter().map(|c| c.id.0).max().unwrap_or(0).max(next);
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
        same.sort();
        same.dedup();
        let source_file = self.source_file(document);
        sub.opposite_of = Some(OppositeAssembly {
            document: document.id.ok_or_else(|| invalid("the source has no document id"))?,
            path: relative_to(file, source_file.as_deref(), document),
            revision: document.pinned.clone(),
            generated: document.pinned.clone(),
            same,
        });
        sub.normalize();
        let generated = sub.without_opposite_hash();
        sub.opposite_of.as_mut().expect("just set").generated = generated;
        sub.format = sub.written_format().into();
        let kernel = self.kernel_source().ok().map(|k| k.kernel().backend());
        let kernel = kernel.map(|b| format!("{} {}", b.name, b.version));
        sub.to_bytes(id.unwrap_or_else(DocumentId::new), kernel, &[]).map_err(|e| invalid(e.to_string()))
    }
}

/// The path of `from` (or of the reference's own words) as seen from the file `holder`.
fn relative_to(holder: &Path, from: Option<&Path>, r: &DocRef) -> String {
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
