//! Configurations and exploded views on an open assembly: each change is one undo step,
//! and the exploded view is shown by moving rows of the occurrence table, never the truth.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use glam::DVec3;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_materials::Appearance;

use crate::configuration::{ExplodeStep, Shows};
use crate::cuts::files::FileChange;
use crate::document::{AssemblyDocument, Configured, EditError, Edited};
use crate::file::AssemblyPackage;
use crate::load::LoadError;
use crate::occurrence::FlattenError;
use crate::mates::MateId;
use crate::mesh::{MeshBounds, SharedMesh};
use crate::occurrence::{Flags, OccurrenceIndex, label_of};
use crate::part_ops::Recheck;
use crate::path::{ComponentId, OccurrencePath, Step};
use crate::placement::{Aabb, Placement};
use crate::schema::{Assembly, Invalid};
use crate::store::{DefinitionIndex, DefinitionKey, LoadState};
use crate::worked_out::Unsettled;

/// What showing another configuration did that the user should know.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reconfigured {
    /// The mates whose face or edge is not there now, by name. They are kept and left out
    /// of every solve until a configuration that has it is shown.
    pub broken_mates: Vec<String>,
    /// Anything else, such as a pattern that lost what it follows.
    pub notes: Vec<String>,
    /// The parts that could not be read, so that what follows from them is as it was.
    pub unread: Vec<String>,
}

impl Reconfigured {
    /// Each thing to tell the user, in words.
    pub fn messages(&self) -> Vec<String> {
        let broken = self.broken_mates.iter().map(|m| format!("mate {m} needs fixing: its face or edge is not there"));
        let unread = self.unread.iter();
        let unread =
            unread.map(|part| format!("{part} cannot be read, so what is mated to it or follows it stays as it was"));
        broken.chain(self.notes.iter().cloned()).chain(unread).collect()
    }
}

/// A live (non-removed) occurrence in an open assembly with its path, pinned definition
/// and configuration, flags, and accepted world placement.
///
/// The placement is always the accepted design placement from
/// [`AssemblyDocument::accepted_worlds`], never a viewport drag preview or an exploded
/// pose. Readers (drawings, robot export, in-context editing, BOM) apply their own
/// selection rules (such as hidden-part handling, mesh vs exact body, or relative frame)
/// on top of these records without indexing the occurrence table and definition store
/// separately.
#[derive(Clone, Debug)]
pub struct PlacedOccurrence {
    /// Its row in the occurrence table.
    pub row: OccurrenceIndex,
    /// Its persistent path from the root assembly.
    pub path: OccurrencePath,
    /// The display label shown in the tree (e.g. `"Bracket<2>"`).
    pub label: String,
    /// Its interned definition index in the store.
    pub definition: DefinitionIndex,
    /// The pinned definition identity: document id, configuration, pinned revision, and
    /// quality override.
    pub key: DefinitionKey,
    /// Whether the definition is a part, sub-assembly, or mesh reference.
    pub kind: DocKind,
    /// The definition's base label (its referenced file stem).
    pub definition_label: String,
    /// The pinned document reference the definition was reached by, if any.
    pub reference: Option<DocRef>,
    /// Effective and self flags (hidden, suppressed, assembly, etc.).
    pub flags: Flags,
    /// Accepted world placement in the root assembly's frame, ignoring viewport drag or
    /// exploded previews.
    pub placement: Placement,
    /// Assembly-level colour override on this occurrence, if any.
    pub colour: Option<Appearance>,
    /// Loaded display mesh of the definition, if any.
    pub mesh: Option<SharedMesh>,
}

impl PlacedOccurrence {
    /// The document id of the pinned definition.
    pub fn document(&self) -> DocumentId {
        self.key.document
    }

    /// The pinned revision of the definition.
    pub fn revision(&self) -> &ContentHash {
        &self.key.revision
    }

    /// The configuration placed by this occurrence (`None` when the placement uses the
    /// document's saved/default configuration).
    pub fn configuration(&self) -> Option<&ConfigurationId> {
        self.key.configuration.as_ref()
    }

    /// True when this occurrence is a sub-assembly (or the root assembly).
    pub fn is_assembly(&self) -> bool {
        self.flags.has(Flags::ASSEMBLY)
    }

    /// True when this occurrence is hidden (itself or through an ancestor).
    pub fn is_hidden(&self) -> bool {
        self.flags.has(Flags::HIDDEN)
    }

    /// True when this occurrence is suppressed (itself or through an ancestor).
    pub fn is_suppressed(&self) -> bool {
        self.flags.has(Flags::SUPPRESSED)
    }

    /// True when this occurrence is a live leaf component (part or mesh reference) that
    /// is not suppressed. Hidden leaves return `true` (for BOM and robot export).
    pub fn is_active_leaf(&self) -> bool {
        !(self.flags.has(Flags::ASSEMBLY) || self.flags.has(Flags::SUPPRESSED) || self.flags.has(Flags::REMOVED))
    }

    /// True when this occurrence is a live leaf component that is shown (neither hidden
    /// nor suppressed).
    pub fn is_shown_leaf(&self) -> bool {
        self.flags.drawn_part()
    }

    /// This occurrence's accepted placement expressed in `frame`'s coordinate system.
    pub fn placement_in(&self, frame: &Placement) -> Placement {
        frame.inverse().compose(&self.placement)
    }
}

impl AssemblyDocument {
    /// Changes the configurations or the exploded view on a copy of the truth with `edit`,
    /// checks the copy, and takes it as one undo step labelled `label`. A refusal changes
    /// nothing.
    fn configure<T>(
        &mut self,
        label: &str,
        edit: impl FnOnce(&mut Assembly) -> Result<T, Invalid>,
    ) -> Result<T, EditError> {
        let shown = self.exploded;
        self.cancel_drag();
        self.finish_loading();
        let mut next = self.assembly.clone();
        let out = edit(&mut next).map_err(|e| EditError::Invalid(e.0))?;
        next.timeline.keep_steps(&next.explode_ids());
        next.normalize();
        next.validate().map_err(|e| EditError::Invalid(e.0))?;
        let mut before = self.image(&[], &[]);
        before.configured = Some(Configured::of(&self.assembly));
        self.assembly = next.into();
        self.record(label, Edited::of(before))?;
        if shown && !self.assembly.explode.is_empty() {
            self.show_explode();
        }
        Ok(out)
    }

    /// Chooses the collision shape robot export gives the part at `path`, or with `None`
    /// leaves the export to pick one. One undo step.
    pub fn set_collision_shape(
        &mut self,
        path: &OccurrencePath,
        shape: Option<crate::schema::CollisionShape>,
    ) -> Result<(), EditError> {
        self.finish_loading();
        let row = self.table.find(path).filter(|_| !path.is_root());
        // A choice can be taken back after its part is gone, as when its file lost it.
        let held = shape.is_none() && self.assembly.collision.iter().any(|c| c.path == *path);
        if !held {
            let row = row.ok_or_else(|| EditError::NoOccurrence(path.clone()))?;
            if shape.is_some() && self.table.flags(row).has(Flags::ASSEMBLY) {
                return Err(EditError::Invalid(format!(
                    "{path} is a sub-assembly: choose a collision shape for each of its parts"
                )));
            }
        }
        if !held && self.collision_shape(path) == shape {
            return Ok(());
        }
        let path = path.clone();
        self.configure("Collision shape", move |a| {
            a.collision.retain(|c| c.path != path);
            if let Some(shape) = shape {
                a.collision.push(crate::schema::CollisionChoice { path, shape });
            }
            Ok(())
        })
    }

    /// The collision shape chosen for the part at `path`, if one was: this assembly's
    /// choice, else that of the outermost sub-assembly holding the part that made one.
    pub fn collision_shape(&self, path: &OccurrencePath) -> Option<crate::schema::CollisionShape> {
        let chosen = |a: &Assembly, p: &OccurrencePath| a.collision.iter().find(|c| c.path == *p).map(|c| c.shape);
        chosen(&self.assembly, path).or_else(|| {
            (1..path.steps().len()).find_map(|k| {
                let row = self.table.find(&OccurrencePath(path.steps()[..k].to_vec()))?;
                let holder = self.store().get(self.table.definition(row)).assembly.as_deref()?;
                chosen(holder, &OccurrencePath(path.steps()[k..].to_vec()))
            })
        })
    }

    /// The simulator values that apply to the open assembly: its own first, then each
    /// sub-assembly's with the path of the occurrence that has it, outer ones first.
    pub fn simulations(&self) -> Vec<(OccurrencePath, &crate::simulation::Simulation)> {
        let inner = (1..self.table.len() as u32).map(OccurrenceIndex).filter_map(|row| {
            if self.table.flags(row).has(Flags::REMOVED) {
                return None;
            }
            let held = self.store().get(self.table.definition(row)).assembly.as_deref()?;
            (!held.simulation.is_empty()).then(|| (self.table.path(row), &held.simulation))
        });
        std::iter::once((OccurrencePath::root(), &self.assembly.simulation)).chain(inner).collect()
    }

    /// Replaces the simulator values. One undo step.
    pub fn set_simulation(&mut self, mut simulation: crate::simulation::Simulation) -> Result<(), EditError> {
        simulation.normalize();
        if simulation == self.assembly.simulation {
            return Ok(());
        }
        self.configure("Simulator values", |a| {
            a.simulation = simulation;
            Ok(())
        })
    }

    /// Shows parts at the given places in the assembly's frame, as a simulator or the timeline
    /// moves them.
    /// Display only, like the exploded view: an edit or [`Self::end_pose`] shows the
    /// assembled positions again.
    pub fn show_pose(&mut self, worlds: &[(OccurrencePath, Placement)]) {
        self.cancel_drag();
        self.finish_loading();
        self.collapse();
        let mut moves = Vec::new();
        for (path, world) in worlds {
            let Some(row) = self.table.find(path) else { continue };
            let parent = self.table.parent(row).map(|p| self.table.world(p)).unwrap_or_default();
            self.explode_moved.push((row, self.table.local(row)));
            moves.push((row, parent.inverse().compose(world)));
        }
        self.place_rows(&moves);
        self.posed = true;
    }

    /// Whether [`Self::show_pose`] has the parts elsewhere than where the assembly places them. An
    /// edit ends that.
    pub fn is_posed(&self) -> bool {
        self.posed
    }

    /// Puts what [`Self::show_pose`] moved back where the truth places it.
    pub fn end_pose(&mut self) {
        if self.posed {
            self.collapse();
        }
    }

    /// Adds an inactive configuration called `name` holding the assembly's state now, and
    /// returns its id. The first one added also adds `Default`, active. One undo step.
    pub fn add_configuration(&mut self, name: &str) -> Result<u32, EditError> {
        self.configure("Add configuration", |a| a.add_configuration(name))
    }

    /// Makes configuration `id` the active one: its suppression, placements, the part
    /// configurations its components show, overrides, mate values and exploded view
    /// replace the assembly's, which the configuration that was active keeps. The mates
    /// are solved again. One undo step.
    pub fn activate_configuration(&mut self, id: u32) -> Result<Reconfigured, EditError> {
        let name = self.configuration_name(id)?;
        if self.assembly.configurations.iter().any(|c| c.id == id && c.is_active()) {
            return Ok(Reconfigured::default());
        }
        self.cancel_drag();
        self.finish_loading();
        let mut truth = self.assembly.clone();
        truth.activate_configuration(id).map_err(|e| EditError::Invalid(e.0))?;
        self.reshow(&format!("Activate {name}"), truth)
    }

    /// Takes `truth`, in which components may show other configurations or be back from
    /// suppression, as one undo step: its structure is read, and what follows from what the
    /// parts now show is worked out again. Mates are matched to the faces there, patterns
    /// read what they follow, and the mates are solved. A configuration that cannot be
    /// shown, or mates that cannot all hold, refuse it and nothing changes.
    pub(crate) fn reshow(&mut self, label: &str, truth: Assembly) -> Result<Reconfigured, EditError> {
        self.reshow_with(label, truth, Vec::new())
    }

    /// [`AssemblyDocument::reshow`] for a change that saved part files, which its undo step
    /// then puts back.
    pub(crate) fn reshow_with(
        &mut self,
        label: &str,
        truth: Assembly,
        files: Vec<FileChange>,
    ) -> Result<Reconfigured, EditError> {
        self.reshow_with_packages(label, truth, files, Vec::new())
    }

    /// [`AssemblyDocument::reshow_with`] with sub-assembly files written again, read from
    /// `packages` first.
    pub(crate) fn reshow_with_packages(
        &mut self,
        label: &str,
        truth: Assembly,
        files: Vec<FileChange>,
        packages: Vec<AssemblyPackage>,
    ) -> Result<Reconfigured, EditError> {
        let (done, missed) =
            self.noting_missed(|doc| doc.remembering_mates(|doc| doc.shown_as(label, truth, files, packages)));
        let mut done = done?;
        done.unread.extend(missed);
        done.unread.sort();
        done.unread.dedup();
        Ok(done)
    }

    fn shown_as(
        &mut self,
        label: &str,
        mut truth: Assembly,
        files: Vec<FileChange>,
        packages: Vec<AssemblyPackage>,
    ) -> Result<Reconfigured, EditError> {
        let shown = self.exploded;
        let mut done = Reconfigured::default();
        self.leave_gone_configurations(&mut truth, &mut done);
        // The components that show another configuration now, which must be there.
        let configuration =
            |a: &Assembly, c: ComponentId| a.source(a.component(c)?.source).map(|s| s.document.configuration.clone());
        let reconfigured: Vec<ComponentId> = truth
            .components
            .iter()
            .filter(|c| !c.suppressed && configuration(&self.assembly, c.id) != configuration(&truth, c.id))
            .map(|c| c.id)
            .collect();
        let unresolved: HashSet<MateId> = self.assembly.unresolved_mates.iter().copied().collect();
        truth.normalize();
        truth.format = truth.written_format().into();
        // The mates are matched against what the new structure places, so they are set
        // aside while it is read.
        let mates = std::mem::take(&mut truth.mates);
        let lost = std::mem::take(&mut truth.unresolved_mates);
        let motion = truth.timeline.motion.take();
        let mut candidate = self
            .candidate(self.path().map(Path::to_path_buf), self.id(), truth, packages)
            .map_err(|e| match e {
                LoadError::Flatten(FlattenError::Cycle(at)) => EditError::Cycle(at),
                e => EditError::Invalid(e.to_string()),
            })?;
        candidate.assembly.mates = mates;
        candidate.assembly.timeline.motion = motion;
        candidate.assembly.unresolved_mates = lost;
        for c in &reconfigured {
            let row = candidate.row(&component_path(*c))?;
            let definition = candidate.store.get(candidate.table.definition(row));
            if definition.key.configuration.is_some() && definition.state == LoadState::Failed {
                let why = definition.problem.clone().unwrap_or_else(|| "the configuration cannot be shown".into());
                return Err(EditError::Invalid(why));
            }
            match &definition.unsettled {
                Some(Unsettled::Refused(why)) => return Err(EditError::Invalid(why.clone())),
                Some(unread) => done.notes.push(unread.to_string()),
                None => {}
            }
        }
        // With the proofs this document has: a proof is of a revision, whichever reads it.
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        candidate.match_mates(Recheck::Unsuppressed);
        candidate.follow_patterns(None, &mut done.notes);
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        done.broken_mates = candidate
            .assembly
            .known_mates()
            .filter(|m| candidate.assembly.unresolved_mates.contains(&m.id()) && !unresolved.contains(&m.id()))
            .map(|m| m.name().to_owned())
            .collect();
        candidate.assembly.format = candidate.assembly.written_format().into();
        candidate.assembly.validate().map_err(|e| EditError::Invalid(e.0))?;
        self.solve_into(&mut candidate)?;
        self.commit(label, candidate, files)?;
        if shown && !self.assembly.explode.is_empty() {
            self.show_explode();
        }
        Ok(done)
    }

    /// Shows a component whose configuration its file no longer has in the one the file
    /// was saved in, and notes it: the rest of what was asked for still holds.
    fn leave_gone_configurations(&mut self, truth: &mut Assembly, done: &mut Reconfigured) {
        let shown: Vec<ComponentId> = truth.components.iter().filter(|c| !c.suppressed).map(|c| c.id).collect();
        for id in shown {
            let Some(c) = truth.component(id) else { continue };
            let Some(source) = truth.source(c.source) else { continue };
            let (source, document) = (source.id, source.document.clone());
            let Some(wanted) = &document.configuration else { continue };
            // A file that cannot be read says nothing about what it has.
            let Ok(choices) = self.choices_of(&document) else {
                done.unread.push(label_of(&document));
                continue;
            };
            if choices.iter().any(|(id, _)| id == wanted) {
                continue;
            }
            let name = c.name.clone().unwrap_or_else(|| label_of(&document));
            done.notes.push(format!(
                "{name}: its file no longer has the configuration it showed; it shows the one the file was saved in"
            ));
            truth.show(id, &Shows { source, configuration: None });
        }
        truth.prune_sources();
        done.notes.sort();
    }

    /// Renames configuration `id`. One undo step.
    pub fn rename_configuration(&mut self, id: u32, name: &str) -> Result<(), EditError> {
        self.configuration_name(id)?;
        self.configure("Rename configuration", |a| a.rename_configuration(id, name))
    }

    /// Deletes an inactive configuration. One undo step.
    pub fn delete_configuration(&mut self, id: u32) -> Result<(), EditError> {
        self.configuration_name(id)?;
        self.configure("Delete configuration", |a| a.delete_configuration(id))
    }

    /// The id of the configuration called `name`.
    pub fn configuration_id(&self, name: &str) -> Option<u32> {
        self.assembly.configuration_named(name).map(|c| c.id)
    }

    fn configuration_name(&self, id: u32) -> Result<String, EditError> {
        self.assembly
            .configurations
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .ok_or_else(|| EditError::Invalid(format!("there is no configuration {id}")))
    }

    /// Adds a step to the active configuration's exploded view: `occurrences` move
    /// `distance` millimetres along `direction` in the root's frame, after the steps before.
    /// Returns its id. One undo step.
    pub fn add_explode_step(
        &mut self,
        occurrences: Vec<OccurrencePath>,
        direction: DVec3,
        distance: f64,
    ) -> Result<u32, EditError> {
        for p in &occurrences {
            self.table.find(p).ok_or_else(|| EditError::NoOccurrence(p.clone()))?;
        }
        self.configure("Explode step", |a| {
            let id = a.take_configured_id();
            a.explode.push(ExplodeStep { id, occurrences, direction: direction.to_array(), distance });
            Ok(id)
        })
    }

    /// Changes an explode step's direction or distance. One undo step.
    pub fn edit_explode_step(
        &mut self,
        id: u32,
        direction: Option<DVec3>,
        distance: Option<f64>,
    ) -> Result<(), EditError> {
        self.configure("Edit explode step", |a| {
            let step = a
                .explode
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or_else(|| Invalid(format!("there is no explode step {id}")))?;
            if let Some(d) = direction {
                step.direction = d.to_array();
            }
            if let Some(d) = distance {
                step.distance = d;
            }
            Ok(())
        })
    }

    /// Deletes an explode step. One undo step.
    pub fn delete_explode_step(&mut self, id: u32) -> Result<(), EditError> {
        self.configure("Delete explode step", |a| {
            let before = a.explode.len();
            a.explode.retain(|s| s.id != id);
            if a.explode.len() == before {
                return Err(Invalid(format!("there is no explode step {id}")));
            }
            Ok(())
        })
    }

    /// Replaces the exploded view with one step per shown component of the root, each
    /// moving `distance` millimetres straight away from the middle of the assembly. The
    /// component nearest the middle stays. Returns the new steps' ids. One undo step.
    pub fn auto_explode(&mut self, distance: f64) -> Result<Vec<u32>, EditError> {
        self.finish_loading();
        self.collapse();
        let rows: Vec<(OccurrencePath, Aabb)> = self
            .table
            .children(OccurrenceIndex::ROOT)
            .filter(|r| {
                let f = self.table.flags(*r);
                !f.has(Flags::SUPPRESSED) && !f.has(Flags::REMOVED) && !f.has(Flags::HIDDEN)
            })
            .map(|r| (self.table.path(r), self.table.bounds(r)))
            .filter(|(_, b)| !b.is_empty())
            .collect();
        if rows.len() < 2 {
            return Err(EditError::Invalid("an exploded view needs at least two shown components".into()));
        }
        let mut all = Aabb::EMPTY;
        for (_, b) in &rows {
            all.add(b);
        }
        let middle = all.center();
        let anchor = rows
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.1.center().distance(middle).total_cmp(&b.1.center().distance(middle)))
            .map(|(i, _)| i)
            .expect("two rows at least");
        self.configure("Auto explode", |a| {
            a.explode.clear();
            let mut ids = Vec::new();
            for (i, (path, b)) in rows.iter().enumerate() {
                if i == anchor {
                    continue;
                }
                let away = b.center() - middle;
                let direction = if away.length() > 1e-9 { away.normalize() } else { DVec3::Z };
                let id = a.take_configured_id();
                a.explode.push(ExplodeStep {
                    id,
                    occurrences: vec![path.clone()],
                    direction: direction.to_array(),
                    distance,
                });
                ids.push(id);
            }
            Ok(ids)
        })
    }

    /// Shows the exploded view (`true`) or the assembled positions (`false`). Display
    /// only: no undo step, and the truth and its revision do not change. Any edit shows
    /// the assembled positions first.
    pub fn set_exploded(&mut self, exploded: bool) -> Result<(), EditError> {
        if exploded == self.exploded {
            return Ok(());
        }
        if exploded {
            if self.assembly.explode.is_empty() {
                return Err(EditError::Invalid("the assembly has no exploded view; add an explode step".into()));
            }
            self.cancel_drag();
            self.finish_loading();
            self.show_explode();
        } else {
            self.collapse();
        }
        Ok(())
    }

    /// True while the exploded view is shown.
    pub fn is_exploded(&self) -> bool {
        self.exploded
    }

    /// Each directly moved row's total shift in the root's frame, with as much of each step
    /// as `done` says of its id, from 0 to 1.
    fn explode_offsets(&self, done: impl Fn(u32) -> f64) -> BTreeMap<OccurrenceIndex, DVec3> {
        let mut offsets = BTreeMap::new();
        for step in &self.assembly.explode {
            let shift = step.offset() * done(step.id);
            let mut paths: Vec<&OccurrencePath> = step.occurrences.iter().collect();
            paths.sort();
            paths.dedup();
            // One under another in the same step moves with it, once.
            let mut kept: Vec<&OccurrencePath> = Vec::new();
            for p in paths {
                if !kept.last().is_some_and(|k| p.starts_with(k)) {
                    kept.push(p);
                }
            }
            for p in kept {
                let Some(row) = self.table.find(p) else { continue };
                if row == OccurrenceIndex::ROOT {
                    continue;
                }
                let f = self.table.flags(row);
                if f.has(Flags::SUPPRESSED) || f.has(Flags::REMOVED) {
                    continue;
                }
                *offsets.entry(row).or_insert(DVec3::ZERO) += shift;
            }
        }
        offsets
    }

    /// How far the active configuration's exploded view moves each row in the root's frame, by
    /// itself and with what holds it, with as much of each step as `done` says.
    pub(crate) fn explode_shifts(&self, done: impl Fn(u32) -> f64) -> Vec<DVec3> {
        let mut shifts = vec![DVec3::ZERO; self.table.len()];
        for (row, shift) in self.explode_offsets(done) {
            shifts[row.0 as usize] = shift;
        }
        for row in (1..self.table.len() as u32).map(OccurrenceIndex) {
            let parent = self.table.parent(row).expect("an occurrence has a parent");
            let inherited = shifts[parent.0 as usize];
            shifts[row.0 as usize] += inherited;
        }
        shifts
    }

    /// Moves the occurrences in the exploded view and keeps their original placements.
    pub(crate) fn show_explode(&mut self) {
        let moves: Vec<_> = self
            .explode_offsets(|_| 1.0)
            .into_iter()
            .map(|(row, offset)| {
                let local = self.table.local(row);
                self.explode_moved.push((row, local));
                let parent = self.table.parent(row).expect("a moved occurrence has a parent");
                let shift = self.table.world(parent).rotation.inverse() * offset;
                (row, Placement { translation: local.translation + shift, ..local })
            })
            .collect();
        self.place_rows(&moves);
        self.exploded = true;
    }

    /// Puts what the exploded view moved back where the truth places it.
    pub(crate) fn collapse(&mut self) {
        if !self.exploded && !self.posed {
            return;
        }
        self.exploded = false;
        self.posed = false;
        let moved = std::mem::take(&mut self.explode_moved);
        self.place_rows(&moved);
    }

    /// Where `row` is placed under its parent in the accepted assembly. The table has where it is
    /// shown, which the exploded view, [`Self::show_pose`], a drag and a mate that is not accepted
    /// move; whatever keeps, writes, checks or lists a placement reads it here or in
    /// [`Self::placed_world`].
    pub fn placed_local(&self, row: OccurrenceIndex) -> Placement {
        let shown = self.shown_moves().find(|(path, _)| self.table.find(path) == Some(row));
        let moved = || self.explode_moved.iter().find(|(r, _)| *r == row).map(|(_, local)| *local);
        shown.map(|(_, local)| *local).or_else(moved).unwrap_or_else(|| self.table.local(row))
    }

    /// Where the accepted assembly has `row` in the root's frame.
    pub fn placed_world(&self, row: OccurrenceIndex) -> Placement {
        if !self.shown_elsewhere() {
            return self.table.world(row);
        }
        let local = self.placed_local(row);
        self.table.parent(row).map_or(local, |parent| self.placed_world(parent).compose(&local))
    }

    /// Where a check has `row`: as accepted, or during a drag where it is dragged to, since a check
    /// asked for then is about the drag.
    pub(crate) fn checked_world(&self, row: OccurrenceIndex) -> Placement {
        if self.drag.is_some() { self.table.world(row) } else { self.placed_world(row) }
    }

    /// The box round `row` where the accepted assembly has it.
    pub fn placed_bounds(&self, row: OccurrenceIndex) -> Aabb {
        if !self.shown_elsewhere() {
            return self.table.bounds(row);
        }
        let worlds = self.accepted_worlds();
        let parts = self.table.subtree(row).into_iter().filter(|r| self.table.flags(*r).drawn_part());
        let boxes = parts.filter_map(|r| {
            let mesh = self.store.get(self.table.definition(r)).mesh.as_ref()?;
            Some(mesh.bounds().placed(&worlds[r.0 as usize]))
        });
        boxes.fold(Aabb::EMPTY, |all, b| all.union(&b))
    }

    /// What a drag or a mate that is not accepted moved, and where it was.
    fn shown_moves(&self) -> impl Iterator<Item = (&OccurrencePath, &Placement)> {
        let drag = self.drag.iter().flat_map(|d| &d.shown);
        drag.chain(self.preview.iter().flat_map(|p| &p.shown))
    }

    /// Whether the view has something elsewhere than the accepted assembly does.
    fn shown_elsewhere(&self) -> bool {
        !self.explode_moved.is_empty() || self.shown_moves().next().is_some()
    }

    /// World placements in occurrence-table order, including the root, without viewport previews.
    pub fn accepted_worlds(&self) -> Cow<'_, [Placement]> {
        if !self.shown_elsewhere() {
            return Cow::Borrowed(self.table.worlds());
        }
        let mut locals: HashMap<_, _> = self.explode_moved.iter().copied().collect();
        locals.extend(self.shown_moves().filter_map(|(path, pose)| Some((self.table.find(path)?, *pose))));
        let mut worlds: Vec<Placement> = Vec::with_capacity(self.table.len());
        for row in (0..self.table.len() as u32).map(OccurrenceIndex) {
            let local = locals.get(&row).copied().unwrap_or_else(|| self.table.local(row));
            let world = self.table.parent(row).map_or(local, |p| worlds[p.0 as usize].compose(&local));
            worlds.push(world);
        }
        Cow::Owned(worlds)
    }

    fn placed_occurrence_with(&self, row: OccurrenceIndex, worlds: &[Placement]) -> PlacedOccurrence {
        let def_index = self.table.definition(row);
        let def = self.store.get(def_index);
        PlacedOccurrence {
            row,
            path: self.table.path(row),
            label: self.tree_label(row),
            definition: def_index,
            key: def.key.clone(),
            kind: def.kind,
            definition_label: def.label.clone(),
            reference: self.reference(def_index).cloned(),
            flags: self.table.flags(row),
            placement: worlds[row.0 as usize],
            colour: self.table.colour(row).cloned(),
            mesh: def.mesh.clone(),
        }
    }

    /// Every live (non-removed) occurrence under the root in occurrence-table order, with
    /// its path, pinned definition and configuration, flags, and accepted world placement.
    pub fn placed_occurrences(&self) -> Vec<PlacedOccurrence> {
        let worlds = self.accepted_worlds();
        let mut out = Vec::with_capacity(self.table.len().saturating_sub(1));
        for row in (1..self.table.len() as u32).map(OccurrenceIndex) {
            if self.table.flags(row).has(Flags::REMOVED) {
                continue;
            }
            out.push(self.placed_occurrence_with(row, &worlds));
        }
        out
    }

    /// The live occurrence at `path`, with its pinned definition, flags, and accepted
    /// world placement, or `None` if removed or absent.
    pub fn placed_occurrence(&self, path: &OccurrencePath) -> Option<PlacedOccurrence> {
        let row = self.table.find(path)?;
        let worlds = self.accepted_worlds();
        Some(self.placed_occurrence_with(row, &worlds))
    }

    /// The live occurrence at `row`, with its pinned definition, flags, and accepted
    /// world placement, or `None` if out of range or removed.
    pub fn placed_occurrence_at(&self, row: OccurrenceIndex) -> Option<PlacedOccurrence> {
        if (row.0 as usize) >= self.table.len() || self.table.flags(row).has(Flags::REMOVED) {
            return None;
        }
        let worlds = self.accepted_worlds();
        Some(self.placed_occurrence_with(row, &worlds))
    }

    /// Where each occurrence of the root's components sits in the exploded view, in the
    /// root's frame, without showing it: the assembled placement for one no step moves.
    pub fn exploded_worlds(&mut self) -> Vec<(OccurrencePath, Placement)> {
        if !self.exploded && !self.assembly.explode.is_empty() {
            self.finish_loading();
        }
        let worlds = if self.exploded { Cow::Borrowed(self.table.worlds()) } else { self.accepted_worlds() };
        // Shown, the worlds have the shifts in them already.
        let shifts = self.explode_shifts(|_| if self.exploded { 0.0 } else { 1.0 });
        let mut out = Vec::new();
        for row in (1..self.table.len() as u32).map(OccurrenceIndex) {
            if !self.table.flags(row).has(Flags::REMOVED) {
                let world = worlds[row.0 as usize];
                let translation = world.translation + shifts[row.0 as usize];
                out.push((self.table.path(row), Placement { translation, ..world }));
            }
        }
        out
    }
}

/// The path of one of the root's components, for tests and tools.
pub fn component_path(id: crate::path::ComponentId) -> OccurrencePath {
    OccurrencePath::root().child(Step::component(id))
}
