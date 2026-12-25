//! Putting the parts made of meshes where the meshes were.
//!
//! A component keeps its id, its name, its place, its flags, its colour and everything that
//! names it by path: only what it places changes. The meshes of a scene mostly sit in
//! sub-assemblies, so the file of each sub-assembly that places a converted mesh is written
//! again, from the innermost out, and each assembly above takes its new revision. The mesh files
//! stay where they are. It all happens in one undo step that puts the files back too, or not at
//! all.
//!
//! A part has the mesh's frame, so every record that places it, here or in a file that is not
//! open, still holds. The exception is a part turned in its file that opens within a tolerance,
//! which its import cannot turn back yet ([`SolidPart::placement`]). Whatever is written in its
//! frame then follows as far as it can be reached: the placements of the component in every
//! configuration and override, and a Lock's relative place. A mate that means the frame itself is
//! marked to be fixed, and the answer says that other files may hold such records too.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use soliddraft_document::resolve::Resolver;
use soliddraft_document::{CacheOnlyStore, ContentHash, DocKind, DocRef, DocumentId};

use super::{SolidJob, SolidLook, SolidPart, SolidReport, shape_of};
use crate::cuts::files::{FileChange, save_all, take_back};
use crate::document::{AssemblyDocument, EditError};
use crate::file::AssemblyPackage;
use crate::mates::{Mate, MateEntry, MateId};
use crate::mesh::SharedMesh;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::part_ops::Recheck;
use crate::path::{ComponentId, OccurrencePath};
use crate::placement::Placement;
use crate::schema::Assembly;
use crate::step::file_stem;
use crate::store::{DefinitionIndex, LoadState};

/// Which meshes to make solid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolidsWanted {
    /// The chosen occurrences. A sub-assembly stands for every mesh in it.
    pub chosen: Vec<OccurrencePath>,
    /// Also every other mesh of the same shape in the assembly.
    pub same_shape: bool,
}

/// The meshes of one shape to make solid.
#[derive(Clone, Debug)]
pub struct PlannedShape {
    /// The shape.
    pub mesh: SharedMesh,
    /// The parts to make of it, one for each mesh file.
    pub looks: Vec<SolidLook>,
    /// How many components place them.
    pub placed: usize,
    documents: Vec<DocumentId>,
}

impl PlannedShape {
    /// What to ask for these parts, fitted within `within_mm`, or within what suits the mesh.
    pub fn job(&self, within_mm: Option<f64>) -> SolidJob {
        SolidJob { within_mm, looks: self.looks.clone() }
    }
}

/// The meshes to make solid and where they are placed.
#[derive(Clone, Debug)]
pub struct SolidPlan {
    /// The shapes, in tree order.
    pub shapes: Vec<PlannedShape>,
    /// Chosen things that are not meshes, or cannot be read.
    pub notes: Vec<String>,
    targets: HashSet<Target>,
}

/// A component that places a mesh: the assembly that holds it, its id there and the mesh.
type Target = (DocumentId, ComponentId, DocumentId);

/// What placing the parts did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlacedSolids {
    /// The occurrences that show the new parts.
    pub occurrences: Vec<OccurrencePath>,
    /// What each part became.
    pub parts: Vec<SolidReport>,
    /// The mates that need fixing, by name.
    pub unresolved: Vec<String>,
    /// The files made or changed, with their bytes.
    pub files: Vec<(PathBuf, Vec<u8>)>,
    /// What the user should look at.
    pub notes: Vec<String>,
}

/// A part that takes a mesh's place.
struct Swap {
    document: DocRef,
    file: PathBuf,
    placement: Placement,
}

/// The assemblies written again so far, and what they need to be read.
#[derive(Default)]
struct Renewed {
    revisions: HashMap<DocumentId, ContentHash>,
    packages: Vec<AssemblyPackage>,
    changes: Vec<FileChange>,
    unresolved: Vec<String>,
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

fn failed(e: impl std::fmt::Display) -> EditError {
    invalid(e.to_string())
}

impl AssemblyDocument {
    /// The meshes `wanted` names, by shape. Refused when it names none.
    pub fn plan_solids(&mut self, wanted: &SolidsWanted) -> Result<SolidPlan, EditError> {
        self.finish_loading();
        let is_mesh = |row: &OccurrenceIndex| {
            let flags = self.table.flags(*row);
            !flags.has(Flags::REMOVED) && self.store.get(self.table.definition(*row)).kind == DocKind::Mesh
        };
        let mut notes = Vec::new();
        let mut rows: Vec<OccurrenceIndex> = Vec::new();
        for path in &wanted.chosen {
            let row = self.row(path)?;
            let inside: Vec<_> = self.table.subtree(row).into_iter().filter(is_mesh).collect();
            if inside.is_empty() {
                notes.push(format!("{} is a part with real faces already.", self.label(row)));
            }
            rows.extend(inside);
        }
        let mut shapes: HashMap<DefinitionIndex, Option<String>> = HashMap::new();
        let mut shape = |doc: &AssemblyDocument, row: OccurrenceIndex| {
            let def = doc.table.definition(row);
            let read = || {
                let d = doc.store.get(def);
                let current = matches!(d.state, LoadState::DisplayReady | LoadState::ExactReady);
                d.mesh.as_deref().filter(|_| current).map(shape_of)
            };
            shapes.entry(def).or_insert_with(read).clone()
        };
        if wanted.same_shape {
            let chosen: HashSet<String> = rows.iter().filter_map(|row| shape(self, *row)).collect();
            let all = (1..self.table.len() as u32).map(OccurrenceIndex).filter(is_mesh);
            rows.extend(all.filter(|row| shape(self, *row).is_some_and(|s| chosen.contains(&s))));
        }
        rows.sort_unstable();
        rows.dedup();
        let mut plan: Vec<PlannedShape> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut targets = HashSet::new();
        for row in rows {
            let def = self.table.definition(row);
            let d = self.store.get(def);
            let (Some(key), Some(mesh)) = (shape(self, row), d.mesh.clone()) else {
                let said = format!("{} could not be read; update the assembly or repair its file.", d.label);
                if !notes.contains(&said) {
                    notes.push(said);
                }
                continue;
            };
            let parent = self.table.parent(row).unwrap_or(OccurrenceIndex::ROOT);
            let holder = self.store.get(self.table.definition(parent)).key.document;
            let component = self.table.step(row).component;
            let index = *at.entry(key).or_insert(plan.len());
            if index == plan.len() {
                plan.push(PlannedShape { mesh: mesh.clone(), looks: Vec::new(), placed: 0, documents: Vec::new() });
            }
            let shape = &mut plan[index];
            let document = d.key.document;
            if !shape.documents.contains(&document) {
                let held = self.store.get(self.table.definition(parent)).assembly.as_deref().unwrap_or(&self.assembly);
                let path = OccurrencePath::from(component);
                let textured = self.mesh_reference(def).ok().and_then(|m| m.surface);
                shape.documents.push(document);
                shape.looks.push(SolidLook {
                    name: d.label.clone(),
                    colour: held.colour_at(&path, None).cloned(),
                    faces: mesh.faces.iter().map(|f| (f.count, f.style)).collect(),
                    textured: textured.is_some_and(|s| !s.images.is_empty()),
                });
            }
            shape.placed += usize::from(targets.insert((holder, component, document)));
        }
        if plan.is_empty() {
            return Err(invalid(match notes.first() {
                Some(why) => why.clone(),
                None => "choose a mesh that came in with a scene".into(),
            }));
        }
        Ok(SolidPlan { shapes: plan, notes, targets })
    }

    /// Puts the parts of `made`, each with the shape of `plan` it belongs to, where their
    /// meshes are, as one undo step. `on_disk` writes the files; without it they are only
    /// returned, for a page that has no folder. A shape with no parts keeps its meshes, and so
    /// does a component that no longer places the mesh it did when `plan` was made.
    pub fn place_solids(
        &mut self,
        plan: &SolidPlan,
        made: Vec<(usize, Vec<SolidPart>)>,
        on_disk: bool,
    ) -> Result<PlacedSolids, EditError> {
        self.finish_loading();
        // The new structure is read before any file is written, so its files come from here.
        let revisions = self.options.revisions.get_or_insert_with(|| Arc::new(CacheOnlyStore::new())).clone();
        let mut renewed = Renewed::default();
        let mut swaps: HashMap<DocumentId, Swap> = HashMap::new();
        let mut done = PlacedSolids::default();
        let mut turned: Vec<String> = Vec::new();
        for (shape, parts) in made {
            let shape = plan.shapes.get(shape).ok_or_else(|| invalid("the plan has no such shape"))?;
            for (mesh, part) in shape.documents.iter().zip(parts) {
                let identity = soliddraft_document::identify(std::io::Cursor::new(&part.bytes)).map_err(failed)?;
                revisions.record(identity.id, &identity.revision, &part.bytes);
                let file = self.free_file(*mesh, &part.report.name, on_disk, &renewed.changes)?;
                let document = DocRef::new(identity.id, DocKind::Part, slashed(&file), identity.revision);
                swaps.insert(*mesh, Swap { document, file: file.clone(), placement: part.placement });
                if !part.placement.is_identity() {
                    turned.push(part.report.name.clone());
                }
                done.parts.push(part.report);
                renewed.changes.push(FileChange {
                    document: identity.id,
                    path: file,
                    before: None,
                    after: Some(part.bytes),
                    on_disk,
                });
            }
        }
        let targets: HashSet<Target> = plan.targets.iter().filter(|(_, _, m)| swaps.contains_key(m)).copied().collect();
        if targets.is_empty() {
            return Err(invalid("no part was made"));
        }
        // What will show the new parts, by path: the paths do not change.
        let shows = |row: &OccurrenceIndex| {
            let parent = self.table.parent(*row).unwrap_or(OccurrenceIndex::ROOT);
            let holder = self.store.get(self.table.definition(parent)).key.document;
            let mesh = self.store.get(self.table.definition(*row)).key.document;
            targets.contains(&(holder, self.table.step(*row).component, mesh))
        };
        let rows = (1..self.table.len() as u32).map(OccurrenceIndex).filter(shows);
        done.occurrences = rows.map(|row| self.table.path(row)).collect();
        // The assembly may have changed while the parts were made; what is gone is left out.
        if done.occurrences.is_empty() {
            return Err(invalid("the meshes are no longer in the assembly"));
        }
        if !turned.is_empty() {
            done.notes.push(format!(
                "{} did not keep the mesh's directions. Every position in this assembly is corrected, so save it. \
                 Another assembly that moved or locked the same part keeps the old position: open it and check.",
                turned.join(", ")
            ));
        }
        for (_, child) in self.placed_assemblies(&self.assembly) {
            self.renew(child, &swaps, &targets, on_disk, &mut renewed)?;
        }
        let truth = self.assembly.clone();
        let mut candidate = self.swapped(self.path.clone(), self.id, truth, &swaps, &targets, &mut renewed)?;
        self.solve_into(&mut candidate)?;
        done.unresolved = std::mem::take(&mut renewed.unresolved);
        let changes = renewed.changes;
        done.files = changes.iter().filter_map(|c| Some((c.path.clone(), c.after.clone()?))).collect();
        if !on_disk {
            self.commit("Convert to solid", candidate, changes)?;
            return Ok(done);
        }
        save_all(&changes)?;
        if let Err(refusal) = self.commit("Convert to solid", candidate, changes.clone()) {
            take_back(&changes);
            return Err(refusal);
        }
        Ok(done)
    }

    /// The sub-assemblies `truth` places, as the store has them read.
    fn placed_assemblies(&self, truth: &Assembly) -> Vec<(DocumentId, DefinitionIndex)> {
        let mut out: Vec<(DocumentId, DefinitionIndex)> = Vec::new();
        for source in truth.sources.iter().filter(|s| s.document.kind == DocKind::Assembly) {
            let Some(id) = source.document.id.filter(|id| out.iter().all(|(seen, _)| seen != id)) else { continue };
            let read = self.store.iter().find(|(_, d)| {
                d.key.document == id && d.key.revision == source.document.pinned && d.assembly.is_some()
            });
            out.extend(read.map(|(def, _)| (id, def)));
        }
        out
    }

    /// Writes sub-assembly `def` again when it, or one inside it, places a mesh that is now a
    /// part, after those inside it.
    fn renew(
        &self,
        def: DefinitionIndex,
        swaps: &HashMap<DocumentId, Swap>,
        targets: &HashSet<Target>,
        on_disk: bool,
        renewed: &mut Renewed,
    ) -> Result<(), EditError> {
        let definition = self.store.get(def);
        let id = definition.key.document;
        let Some(read) = definition.original.clone().or_else(|| definition.assembly.clone()) else { return Ok(()) };
        if renewed.revisions.contains_key(&id) {
            return Ok(());
        }
        let children = self.placed_assemblies(&read);
        for (_, child) in &children {
            self.renew(*child, swaps, targets, on_disk, renewed)?;
        }
        let holds = targets.iter().any(|(holder, ..)| *holder == id);
        if !holds && !children.iter().any(|(child, _)| renewed.revisions.contains_key(child)) {
            return Ok(());
        }
        let file = self.file_of(def);
        let (truth, before) = if on_disk {
            // The file is written whole, so it must be what this assembly shows of it.
            let file = file
                .as_deref()
                .ok_or_else(|| invalid(format!("the file of the sub-assembly {} cannot be found", definition.label)))?;
            let bytes = std::fs::read(file).map_err(|e| invalid(format!("cannot read {}: {e}", file.display())))?;
            let package = AssemblyPackage::from_bytes(bytes.clone()).map_err(failed)?;
            if package.id() != id || package.manifest().semantic_hash != definition.key.revision {
                return Err(invalid(format!("{} has changed; update the assembly first", file.display())));
            }
            ((**package.assembly()).clone(), Some(bytes))
        } else {
            let revisions = self.options.revisions.as_ref();
            ((*read).clone(), revisions.and_then(|r| r.fetch(id, &definition.key.revision).ok()))
        };
        let path = file.unwrap_or_else(|| PathBuf::from(format!("{}.dwasm", file_stem(&definition.label))));
        let candidate = self.swapped(Some(path.clone()), id, truth, swaps, targets, renewed)?;
        let bytes = candidate.assembly.to_bytes(id, None, &candidate.copies()).map_err(failed)?;
        let revision = candidate.assembly.semantic_hash();
        if let Some(store) = &self.options.revisions {
            store.record(id, &revision, &bytes);
            if let Some(before) = &before {
                store.record(id, &definition.key.revision, before);
            }
        }
        renewed.packages.push(AssemblyPackage::from_bytes(bytes.clone()).map_err(failed)?);
        renewed.revisions.insert(id, revision);
        renewed.changes.push(FileChange { document: id, path, before, after: Some(bytes), on_disk });
        Ok(())
    }

    /// The assembly `id` with `truth` as its own, placing parts where `targets` say and the
    /// sub-assemblies written so far, read and with its mates matched to them.
    fn swapped(
        &self,
        path: Option<PathBuf>,
        id: DocumentId,
        mut truth: Assembly,
        swaps: &HashMap<DocumentId, Swap>,
        targets: &HashSet<Target>,
        renewed: &mut Renewed,
    ) -> Result<AssemblyDocument, EditError> {
        // The part now at a path, while `truth` still places the meshes.
        let place = |truth: &Assembly, path: &OccurrencePath| {
            self.target_at(id, truth, path).filter(|t| targets.contains(t)).and_then(|(_, _, mesh)| swaps.get(&mesh))
        };
        let turned = |truth: &Assembly, path: &OccurrencePath| {
            place(truth, path).map(|swap| swap.placement).filter(|p| !p.is_identity())
        };
        let mut lost: HashSet<MateId> = HashSet::new();
        let old = truth.clone();
        let states = truth.configurations.iter_mut().filter_map(|c| c.state.as_mut());
        let overrides = states.flat_map(|s| s.overrides.iter_mut()).chain(&mut truth.overrides);
        for o in overrides {
            if let (Some(at), Some(turn)) = (&mut o.placement, turned(&old, &o.path)) {
                *at = at.compose(&turn);
            }
        }
        for mate in truth.mates.iter_mut().filter_map(|m| match m {
            MateEntry::Known(mate) => Some(mate),
            _ => None,
        }) {
            let mate_id = mate.id();
            match mate {
                // `b` is at `a`'s place composed with `relative`.
                Mate::Lock { a, b, relative, .. } => {
                    if let Some(turn) = turned(&old, &a.path) {
                        *relative = turn.inverse().compose(relative);
                    }
                    if let Some(turn) = turned(&old, &b.path) {
                        *relative = relative.compose(&turn);
                    }
                }
                Mate::Origin { component, .. } => {
                    if turned(&old, &(*component).into()).is_some() {
                        lost.insert(mate_id);
                    }
                }
                other => {
                    if other.references().iter().any(|end| turned(&old, &end.path).is_some()) {
                        lost.insert(mate_id);
                    }
                }
            }
        }
        let components: Vec<ComponentId> = truth.components.iter().map(|c| c.id).collect();
        for component in components {
            let Some(swap) = place(&old, &component.into()) else { continue };
            let mut document = swap.document.clone();
            if let Some(here) = &path {
                document.set_path(here, &swap.file);
            }
            let source = truth.add_source(document);
            let c = truth.component_mut(component).ok_or(EditError::NoComponent(component))?;
            c.source = source;
            c.placement = c.placement.compose(&swap.placement);
            let states = truth.configurations.iter_mut().filter_map(|c| c.state.as_mut());
            for state in states.flat_map(|s| &mut s.components).filter(|c| c.id == component) {
                state.placement = state.placement.compose(&swap.placement);
            }
        }
        truth.prune_sources();
        for source in &mut truth.sources {
            if let Some(now) = source.document.id.and_then(|id| renewed.revisions.get(&id)) {
                source.document.pinned = now.clone();
            }
        }
        truth.normalize();
        truth.format = truth.written_format().into();
        // The mates name the meshes until they are matched against what is there now, so they
        // are set aside while the new structure is read.
        let mates = std::mem::take(&mut truth.mates);
        let mut unresolved = std::mem::take(&mut truth.unresolved_mates);
        let controller = truth.mate_controller.take();
        let mut candidate =
            self.candidate(path, id, truth, renewed.packages.clone()).map_err(|e| invalid(e.to_string()))?;
        unresolved.extend(lost.iter().copied().filter(|m| !unresolved.contains(m)).collect::<Vec<_>>());
        let was: HashSet<MateId> = old.unresolved_mates.iter().copied().collect();
        candidate.assembly.mates = mates;
        candidate.assembly.mate_controller = controller;
        candidate.assembly.unresolved_mates = unresolved;
        candidate.match_mates(Recheck::All);
        // Matching finds the parts of these, but not the frames they meant.
        let marked = &mut candidate.assembly.unresolved_mates;
        marked.extend(lost.iter().copied().filter(|m| !marked.contains(m)).collect::<Vec<_>>());
        marked.sort();
        let named = candidate
            .assembly
            .known_mates()
            .filter(|m| candidate.assembly.unresolved_mates.contains(&m.id()) && !was.contains(&m.id()));
        renewed.unresolved.extend(named.map(|m| m.name().to_owned()));
        candidate.assembly.format = candidate.assembly.written_format().into();
        candidate.assembly.validate().map_err(|e| invalid(e.0))?;
        Ok(candidate)
    }

    /// The component a path of assembly `id` ends at, with the assembly that holds it and the
    /// document it places there.
    fn target_at(&self, id: DocumentId, truth: &Assembly, path: &OccurrencePath) -> Option<Target> {
        let (last, above) = path.steps().split_last()?;
        let mut holder = (id, None::<Arc<Assembly>>);
        for step in above {
            let here = holder.1.as_deref().unwrap_or(truth);
            let placed = &here.source(here.component(step.component)?.source)?.document;
            let read = self.store.iter().find(|(_, d)| {
                Some(d.key.document) == placed.id && d.key.revision == placed.pinned && d.assembly.is_some()
            });
            holder = (placed.id?, read.and_then(|(_, d)| d.assembly.clone()));
            holder.1.as_ref()?;
        }
        let here = holder.1.as_deref().unwrap_or(truth);
        let source = here.source(here.component(last.component)?.source)?;
        Some((holder.0, last.component, source.document.id?))
    }

    /// The file a definition was found in, looked for from the file that holds it.
    fn file_of(&self, def: DefinitionIndex) -> Option<PathBuf> {
        if def == self.root() {
            return self.path.clone();
        }
        let holder = self.parents.get(&def).and_then(|parent| self.file_of(*parent));
        let resolver = Resolver::new(holder.as_deref())
            .with_search_folders(self.options.search.iter())
            .with_open(self.options.open.iter().cloned());
        resolver.resolve(self.refs.get(&def)?).target()?.path().map(Path::to_path_buf)
    }

    /// A free file for the part made of `mesh`: beside the mesh's own file, or else beside the
    /// assembly's.
    fn free_file(
        &self,
        mesh: DocumentId,
        name: &str,
        on_disk: bool,
        taken: &[FileChange],
    ) -> Result<PathBuf, EditError> {
        let def = self.store.iter().find(|(_, d)| d.key.document == mesh).map(|(def, _)| def);
        let beside = def.and_then(|def| self.file_of(def)).or_else(|| self.path.clone());
        let folder = beside.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let folder = match folder {
            Some(folder) => folder,
            None if on_disk => return Err(invalid("save the assembly before converting its meshes")),
            None => PathBuf::new(),
        };
        let stem = file_stem(name);
        let extension = DocKind::Part.extension();
        let named =
            std::iter::once(format!("{stem}.{extension}")).chain((2..).map(|k| format!("{stem} {k}.{extension}")));
        let free = |file: &PathBuf| {
            let same = |other: &Path| slashed(other).to_lowercase() == slashed(file).to_lowercase();
            !(on_disk && file.exists())
                && !taken.iter().any(|c| same(&c.path))
                && !self.options.open.iter().filter_map(|d| d.path.as_deref()).any(same)
        };
        let file = named.map(|name| folder.join(name)).find(free).expect("some name is free");
        Ok(if on_disk { std::path::absolute(&file).unwrap_or(file) } else { file })
    }
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
