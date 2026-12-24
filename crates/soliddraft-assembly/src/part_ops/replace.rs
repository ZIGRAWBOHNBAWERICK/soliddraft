//! Replace: a component takes another file's part or sub-assembly. A mate that still
//! finds its face or edge there stays; one that does not is kept, listed and left out of
//! the solve until the user fixes it.

use std::collections::HashSet;

use soliddraft_document::{DocKind, DocRef};

use super::invalid;
use crate::document::{AssemblyDocument, EditError};
use crate::mates::bodies::Scope;
use crate::mates::{FaceEndpoint, Mate, MateEntry, MateId};
use crate::path::{ComponentId, OccurrencePath};

/// What a Replace did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Replaced {
    /// The components that now place the new file.
    pub components: Vec<ComponentId>,
    /// The mates that no longer find a face or edge, by name. They are kept.
    pub unresolved: Vec<String>,
    /// What else changed that the user should know.
    pub notes: Vec<String>,
}

impl AssemblyDocument {
    /// Replaces the file `component` places with `with`, for it alone or, with
    /// `every_copy`, for every component placing the same file. Pattern copies follow
    /// their seeds. One undo step.
    pub fn replace(&mut self, component: ComponentId, with: DocRef, every_copy: bool) -> Result<Replaced, EditError> {
        self.finish_loading();
        let old = self.placed_document(component)?;
        if !matches!(with.kind, DocKind::Part | DocKind::Assembly | DocKind::Mesh) || !with.is_bound() {
            return Err(invalid("only a part, a mesh reference or an assembly can replace a component"));
        }
        if with.id == Some(self.id()) {
            return Err(invalid("an assembly cannot contain itself"));
        }
        let mut truth = self.assembly.clone();
        let targets: Vec<ComponentId> = if every_copy {
            truth
                .components
                .iter()
                .filter(|c| truth.source(c.source).is_some_and(|s| s.document.id == old.id))
                .map(|c| c.id)
                .collect()
        } else {
            vec![component]
        };
        let same_document = with.id == old.id;
        // A source of the same file at another revision takes the new one when nothing
        // else places it.
        let sharing = truth.components.iter().filter(|c| !targets.contains(&c.id));
        let kept: HashSet<_> = sharing.map(|c| c.source).collect();
        truth.sources.retain(|s| kept.contains(&s.id));
        let shared = truth
            .sources
            .iter()
            .find(|s| s.document.id == with.id && s.document.configuration == with.configuration)
            .map(|s| (s.id, s.document.pinned.clone()));
        let source = match shared {
            Some((_, pinned)) if pinned != with.pinned => {
                return Err(invalid("the assembly places another revision of that file; Update it first"));
            }
            _ => truth.add_source(with.clone()),
        };
        let assembly = with.kind == DocKind::Assembly;
        for id in &targets {
            let c = truth.component_mut(*id).ok_or(EditError::NoComponent(*id))?;
            let was_rigid = c.rigid;
            c.source = source;
            c.rigid = assembly && (was_rigid || old.kind != DocKind::Assembly);
        }
        let gone: HashSet<ComponentId> = targets.iter().copied().collect();
        // What the assembly said about the insides of another file does not apply to this one.
        if !same_document {
            truth.forget_occurrences(&|p| p.steps().len() > 1 && gone.contains(&p.steps()[0].component));
        }
        // A sub-assembly takes no collision shape of its own, on the component or its copies.
        if assembly {
            truth.collision.retain(|c| !matches!(c.path.steps(), [first] if gone.contains(&first.component)));
        }
        for o in &mut truth.overrides {
            if o.path.steps().len() > 1 && gone.contains(&o.path.steps()[0].component) {
                o.placement = None;
                o.mechanical_angles.clear();
            }
        }
        truth.prune_overrides();
        let mut done = Replaced { components: targets.clone(), ..Default::default() };
        truth.normalize();
        truth.format = truth.written_format().into();
        // Read the new structure first: the mates are matched against what it places. The
        // mates it cannot yet name are set aside while it is read.
        let mates = std::mem::take(&mut truth.mates);
        let unresolved = std::mem::take(&mut truth.unresolved_mates);
        let controller = truth.mate_controller.take();
        let mut candidate = self.read_candidate(truth)?;
        candidate.assembly.mates = mates;
        candidate.assembly.mate_controller = controller;
        candidate.assembly.unresolved_mates = unresolved;
        candidate.match_mates(&gone);
        done.unresolved = candidate
            .assembly
            .known_mates()
            .filter(|m| candidate.assembly.unresolved_mates.contains(&m.id()))
            .map(|m| m.name().to_owned())
            .collect();
        candidate.follow_patterns(Some(&gone), &mut done.notes);
        candidate.assembly.format = candidate.assembly.written_format().into();
        candidate.assembly.validate().map_err(|e| invalid(e.0))?;
        self.solve_into(&mut candidate)?;
        self.commit("Replace", candidate);
        Ok(done)
    }

    /// Points every mate end on the replaced components at the part now there, and marks
    /// the mates whose face or edge that part does not have. A mate marked before is
    /// tried again when its component is replaced.
    fn match_mates(&mut self, replaced: &HashSet<ComponentId>) {
        let touches = |p: &OccurrencePath| p.steps().first().is_some_and(|s| replaced.contains(&s.component));
        let mut mates = std::mem::take(&mut self.assembly.mates);
        let mut lost: HashSet<MateId> = self.assembly.unresolved_mates.iter().copied().collect();
        for entry in &mut mates {
            let MateEntry::Known(mate) = entry else { continue };
            if !mate.ends().iter().any(|e| touches(e.path)) {
                continue;
            }
            let mut found = true;
            for end in mate.faces_mut() {
                if touches(&end.path) {
                    found &= self.match_end(end);
                }
            }
            for end in mate.part_ends_mut() {
                if !touches(&end.path) {
                    continue;
                }
                match Scope::new(&self.assembly, &self.table, &self.store).part_source(&end.path) {
                    Ok(source) => {
                        if let Some(id) = source.id {
                            end.document = id;
                            end.configuration = source.configuration;
                        }
                    }
                    Err(_) => found = false,
                }
            }
            if found {
                lost.remove(&mate.id());
            } else {
                lost.insert(mate.id());
            }
        }
        // A gear, rack or screw reads other mates' motion: without them it has none.
        for mate in mates.iter().filter_map(MateEntry::known) {
            if let Mate::Mechanical { id, joints, .. } = mate
                && joints.iter().any(|j| lost.contains(j))
            {
                lost.insert(*id);
            }
        }
        self.assembly.mates = mates;
        self.assembly.unresolved_mates = lost.into_iter().collect();
        self.assembly.unresolved_mates.sort();
    }

    /// Retargets one face end to the part now at its path, when that part has the face.
    fn match_end(&mut self, end: &mut FaceEndpoint) -> bool {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let Ok(source) = scope.part_source(&end.path) else { return false };
        let source = self.rebased_source(&source, &scope.chain(&end.path));
        let Some(document) = source.id else { return false };
        let shape = end.support.as_ref().and_then(crate::mates::StoredSupport::shape);
        let support = match shape {
            Some(kind) => self.prove_shape(&source, &end.entity, kind, None).map(|s| Some(s.stored())),
            None => self.prove_support(&source, &end.entity, None).map(|p| p.stored()),
        };
        match support {
            // A face that is now another kind of surface is not the face the mate held.
            Ok(support) if std::mem::discriminant(&support) == std::mem::discriminant(&end.support) => {
                end.document = document;
                end.configuration = source.configuration;
                end.support = support;
                true
            }
            _ => false,
        }
    }
}
