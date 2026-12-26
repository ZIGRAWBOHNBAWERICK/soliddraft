//! Replace: a component takes another file's part or sub-assembly. A mate that still
//! finds its face or edge there stays; one that does not is kept, listed and left out of
//! the solve until the user fixes it.

use std::collections::{HashMap, HashSet};

use soliddraft_document::{ConfigurationId, DocKind, DocRef};

use super::invalid;
use crate::document::{AssemblyDocument, EditError};
use crate::mates::bodies::Scope;
use crate::mates::{FaceEndpoint, Mate, MateEntry, MateId};
use crate::occurrence::OccurrenceIndex;
use crate::path::{ComponentId, OccurrencePath};
use crate::schema::Assembly;

/// Which mates [`AssemblyDocument::match_mates`] looks at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recheck {
    /// Every one: a component places another document now.
    All,
    /// Every one that holds something: what the parts show may have changed.
    Unsuppressed,
    /// Those waiting to be fixed: new revisions of the files may have what they lost.
    Marked,
}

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

/// Whether `name` is `part` with at most an instance number after it, as an imported file
/// or a copy of a list writes one: "plate", "plate_1", "plate:2", "plate-3", "plate<4>".
fn only_numbers(name: &str, part: &str) -> bool {
    let (name, part) = (name.to_lowercase(), part.to_lowercase());
    let Some(rest) = name.strip_prefix(&part) else { return false };
    let number = |digits: &str| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    rest.is_empty()
        || rest.strip_prefix(['_', ':', '-', ' ', '.']).is_some_and(number)
        || [('<', '>'), ('(', ')')].into_iter().any(|(open, close)| {
            rest.trim_start().strip_prefix(open).and_then(|r| r.strip_suffix(close)).is_some_and(number)
        })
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
        // What the tree calls each file placed now, to tell a name that only says which of
        // those a component is from one somebody gave it.
        let old_names: HashMap<ComponentId, String> = self
            .table
            .children(OccurrenceIndex::ROOT)
            .map(|row| (self.table.step(row).component, self.store.get(self.table.definition(row)).label.clone()))
            .collect();
        let mut done = Replaced { components: targets.clone(), ..Default::default() };
        let kept_names = self.match_configurations(&truth, &targets, &with, &mut done.notes)?;
        let shown = |c: &ComponentId| {
            let placed = truth.component(*c).and_then(|c| truth.source(c.source));
            placed.and_then(|s| s.document.configuration.clone())
        };
        let now: HashMap<ComponentId, ConfigurationId> = targets.iter().filter_map(|c| Some((*c, shown(c)?))).collect();
        // A source of the same file at another revision takes the new one when nothing
        // else places it.
        let sharing = truth.components.iter().filter(|c| !targets.contains(&c.id));
        let kept: HashSet<_> = sharing.map(|c| c.source).collect();
        truth.sources.retain(|s| kept.contains(&s.id));
        if truth.sources.iter().any(|s| s.document.id == with.id && s.document.pinned != with.pinned) {
            return Err(invalid("the assembly places another revision of that file; Update it first"));
        }
        let assembly = with.kind == DocKind::Assembly;
        for id in &targets {
            let mut document = with.clone();
            let matched = now.get(id).and_then(|was| kept_names.get(was).cloned());
            document.configuration = matched.or(with.configuration.clone());
            let source = truth.add_source(document);
            let c = truth.component_mut(*id).expect("found above");
            let was_rigid = c.rigid;
            c.source = source;
            c.rigid = assembly && (was_rigid || old.kind != DocKind::Assembly);
            // A component takes the new part's name. A name that says more than which part
            // it was is its owner's, and stays.
            if !same_document && c.name.as_deref().zip(old_names.get(id)).is_some_and(|(n, part)| only_numbers(n, part))
            {
                c.name = None;
            }
        }
        // What each configuration shows of the replaced components is matched the same way.
        let states = truth.configurations.iter_mut().filter_map(|c| c.state.as_mut());
        for state in states {
            for component in state.components.iter_mut().filter(|c| targets.contains(&c.id)) {
                if let Some(shows) = &mut component.shows {
                    let matched = shows.configuration.as_ref().and_then(|was| kept_names.get(was));
                    shows.configuration = matched.cloned().or_else(|| with.configuration.clone());
                }
            }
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
        truth.normalize();
        truth.format = truth.written_format().into();
        // Read the new structure first: the mates are matched against what it places. The
        // mates it cannot yet name are set aside while it is read.
        let mates = std::mem::take(&mut truth.mates);
        let unresolved = std::mem::take(&mut truth.unresolved_mates);
        let motion = truth.timeline.motion.take();
        let mut candidate = self.read_candidate(truth)?;
        candidate.assembly.mates = mates;
        candidate.assembly.timeline.motion = motion;
        candidate.assembly.unresolved_mates = unresolved;
        candidate.match_mates(Recheck::All);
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
        self.commit("Replace", candidate, Vec::new())?;
        Ok(done)
    }

    /// For each configuration `targets` show, in the active assembly configuration or
    /// another, the configuration of the same name in `with`. A name `with` does not have
    /// is noted, and that component shows the one the new file was saved in. Without the
    /// old file, which may be what Replace is for, a configuration is matched by identity.
    fn match_configurations(
        &mut self,
        truth: &Assembly,
        targets: &[ComponentId],
        with: &DocRef,
        notes: &mut Vec<String>,
    ) -> Result<HashMap<ConfigurationId, ConfigurationId>, EditError> {
        let mut shown: HashMap<ConfigurationId, ComponentId> = HashMap::new();
        for &target in targets {
            let states = truth.configurations.iter().filter_map(|c| c.state.as_ref());
            let kept = states.flat_map(|s| &s.components).filter(|c| c.id == target);
            let kept = kept.filter_map(|c| c.shows.as_ref()?.configuration.clone());
            let now = truth.component(target).and_then(|c| truth.source(c.source));
            for configuration in kept.chain(now.and_then(|s| s.document.configuration.clone())) {
                shown.entry(configuration).or_insert(target);
            }
        }
        let mut matched = HashMap::new();
        if shown.is_empty() {
            return Ok(matched);
        }
        let new = self.choices_of(with)?;
        for (was, component) in shown {
            let old = self.configuration_choices(component).ok();
            let name = old.and_then(|old| old.into_iter().find(|(id, _)| *id == was).map(|(_, name)| name));
            let found = match &name {
                Some(name) => new.iter().find(|(_, n)| n == name),
                None => new.iter().find(|(id, _)| *id == was),
            };
            match found {
                Some((id, _)) => {
                    matched.insert(was, id.clone());
                }
                None => notes.push(match name {
                    Some(name) => {
                        format!("the new file has no configuration {name}; it shows the one it was saved in there")
                    }
                    None => {
                        "the old file cannot be read, so the new one shows the configuration it was saved in".into()
                    }
                }),
            }
        }
        notes.sort();
        notes.dedup();
        Ok(matched)
    }

    /// Points the ends of the mates `which` names at the parts now there, and marks a mate
    /// with an end whose face or edge its part does not have; one with every end found is
    /// unmarked. A part that cannot be read says nothing, so its mates keep their mark.
    pub(crate) fn match_mates(&mut self, which: Recheck) {
        let mut mates = std::mem::take(&mut self.assembly.mates);
        let mut lost: HashSet<MateId> = self.assembly.unresolved_mates.iter().copied().collect();
        for entry in &mut mates {
            let MateEntry::Known(mate) = entry else { continue };
            // A mate on a suppressed occurrence holds nothing and is left as it is, except
            // by Replace, which puts another document there.
            if (which == Recheck::Marked && !lost.contains(&mate.id()))
                || (which != Recheck::All
                    && Scope::new(&self.assembly, &self.table, &self.store).left_out(&OccurrencePath::root(), mate))
            {
                continue;
            }
            // Whether every end was found, and whether every end could be looked for.
            let (mut found, mut read) = (true, true);
            // Every end: one end coming back says nothing about the others.
            for end in mate.faces_mut() {
                if end.path.steps().is_empty() {
                    continue;
                }
                match self.match_end(end) {
                    Some(there) => found &= there,
                    None => read = false,
                }
            }
            for end in mate.part_ends_mut() {
                if end.path.steps().is_empty() {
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
            if !found {
                lost.insert(mate.id());
            } else if read {
                lost.remove(&mate.id());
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
    /// `None` when the part cannot be read, so nothing is known about its faces.
    fn match_end(&mut self, end: &mut FaceEndpoint) -> Option<bool> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let Ok(source) = scope.part_source(&end.path) else { return Some(false) };
        let source = self.rebased_source(&source, &scope.chain(&end.path));
        let Some(document) = source.id else { return Some(false) };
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
                Some(true)
            }
            Ok(_) => Some(false),
            Err(_) => self.proof_part(&source).is_ok().then_some(false),
        }
    }
}
