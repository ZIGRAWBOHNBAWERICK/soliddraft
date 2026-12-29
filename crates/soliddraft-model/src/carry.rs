//! Carries edits over to a part that has become another one beneath them.
//!
//! When the script of an edit has been found, the part becomes what that script makes, and
//! the edits made since, those that can be redone among them, go on from there. Each was made
//! on the part as it was. What it changed is the difference between the part before and after
//! it, and the same difference is made in the part as it is now: a three-way merge by what
//! things are. Features are known by their ids, values by their names, bodies by the features
//! in them and the items of a list as [`crate::pairing`] finds them.

use std::collections::{BTreeMap, BTreeSet};

use crate::command::{Applied, UndoEntry, colour, runs};
use crate::feature::{Feature, FeatureId, FeatureKind};
use crate::materials::{AppearanceTarget, PartMaterials};
use crate::pairing::{merged, merged_list};
use crate::script::{Contents, Settled};
use crate::{Command, CommandError, Document};

/// Bodies by the number they had and the number they have.
pub(crate) type Bodies = BTreeMap<u32, u32>;

/// Which body is which, by the features in them.
pub(crate) fn same_bodies(was: &[Feature], now: &[Feature]) -> Bodies {
    let mut bodies = Bodies::new();
    for feature in now {
        if let Some(own) = was.iter().find(|own| own.id == feature.id) {
            bodies.entry(own.body).or_insert(feature.body);
        }
    }
    bodies
}

/// Lets what is said of a body, such as its colour, go on with the body.
pub(crate) fn move_bodies(materials: &mut PartMaterials, bodies: &Bodies) {
    let moved = |body: &mut u32| *body = bodies.get(body).copied().unwrap_or(*body);
    let place = |target: &mut AppearanceTarget| {
        if let AppearanceTarget::Body { body } = target {
            moved(body);
        }
    };
    materials.appearances.iter_mut().for_each(|assigned| place(&mut assigned.target));
    for view in materials.display_states.views_mut() {
        view.appearances.iter_mut().for_each(|(target, _)| place(target));
        view.hidden = std::mem::take(&mut view.hidden)
            .into_iter()
            .map(|mut body| {
                moved(&mut body);
                body
            })
            .collect();
    }
}

fn find(features: &[Feature], id: FeatureId) -> Option<&Feature> {
    features.iter().find(|f| f.id == id)
}

/// Contents whose bodies go by their numbers in `bodies`.
fn renumbered(mut contents: Contents, bodies: &Bodies) -> Contents {
    let moved = |body: &mut u32| *body = bodies.get(body).copied().unwrap_or(*body);
    for feature in &mut contents.features {
        moved(&mut feature.body);
        if let FeatureKind::Combine { tool, .. } = &mut feature.kind {
            moved(tool);
        }
    }
    contents.material.iter_mut().filter_map(|assigned| assigned.body.as_mut()).for_each(moved);
    contents
}

/// A definition changed on two sides.
fn merged_kind(base: &Feature, edited: &Feature, now: &Feature) -> Result<FeatureKind, String> {
    if base.kind == edited.kind || edited.kind == now.kind {
        return Ok(now.kind.clone());
    }
    if base.kind == now.kind {
        return Ok(edited.kind.clone());
    }
    let merge = || -> serde_json::Result<FeatureKind> {
        let value = |feature: &Feature| serde_json::to_value(&feature.kind);
        serde_json::from_value(merged(&value(base)?, &value(edited)?, &value(now)?))
    };
    // Imported files go through by their hash, so the merged feature shares the same bytes.
    let mut kind = crate::source::by_hash(Default::default(), merge).0.map_err(|e| e.to_string())?;
    if let FeatureKind::Sketch(sketch) = &mut kind {
        let mut ids: Vec<_> = sketch.sketch.entities.iter().map(|entity| entity.id).collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        if ids.len() < count {
            return Err("both drew something else in the sketch".into());
        }
        // Each side was solved with its own sizes only.
        soliddraft_sketch::solve::solve(&mut sketch.sketch, None, true);
        if let soliddraft_sketch::SolveStatus::Failed(why) = &sketch.sketch.status {
            return Err(why.clone());
        }
    }
    Ok(kind)
}

/// `now` with what made `edited` of `base`: where both changed one thing, the edit wins. An
/// error when the edit needs something that is gone. `next_body` is the first number free for
/// a body.
pub(crate) fn rebased(
    base: &Contents,
    edited: &Contents,
    now: &Contents,
    next_body: &mut u32,
) -> Result<Contents, String> {
    // A body the edit made may have the number of one the script has made since.
    let mut bodies = same_bodies(&base.features, &now.features);
    for feature in &edited.features {
        let used = |body: u32| now.features.iter().any(|f| f.body == body);
        if !bodies.contains_key(&feature.body) {
            let body = if used(feature.body) || bodies.values().any(|body| *body == feature.body) {
                *next_body
            } else {
                feature.body
            };
            bodies.insert(feature.body, body);
            *next_body = (*next_body).max(body + 1);
        }
    }
    let (base, edited) = (&renumbered(base.clone(), &bodies), &renumbered(edited.clone(), &bodies));

    let pairs = |to: &[Feature]| -> Vec<(usize, usize)> {
        let place = |f: &Feature| to.iter().position(|other| other.id == f.id);
        base.features.iter().enumerate().filter_map(|(i, f)| Some((i, place(f)?))).collect()
    };
    let mut features = merged_list(
        (&base.features, &edited.features, &now.features),
        &pairs(&edited.features),
        &pairs(&now.features),
        |base, edited, now| -> Result<Feature, String> {
            fn pick<T: PartialEq + Clone>(base: &T, edited: &T, now: &T) -> T {
                if base == edited { now.clone() } else { edited.clone() }
            }
            Ok(Feature {
                body: pick(&base.body, &edited.body, &now.body),
                id: now.id,
                name: pick(&base.name, &edited.name, &now.name),
                kind: merged_kind(base, edited, now)?,
                suppressed: pick(&base.suppressed, &edited.suppressed, &now.suppressed),
                via_assistant: pick(&base.via_assistant, &edited.via_assistant, &now.via_assistant),
            })
        },
        |base, edited| if base == edited { Ok(None) } else { Err(format!("{} is gone", edited.name)) },
    )?;
    let new = |f: &Feature| find(&base.features, f.id).is_none();
    // The app names a feature by the first free number, which the script may have used since.
    for i in 0..features.len() {
        let taken = |name: &str| features.iter().enumerate().any(|(j, f)| j != i && f.name == name);
        let own = &features[i];
        if new(own) && find(&now.features, own.id).is_none() && taken(&own.name) {
            let word = own.name.trim_end_matches(|c: char| c.is_ascii_digit());
            let free = (1..).map(|n| format!("{word}{n}")).find(|name| !taken(name)).expect("a free name");
            features[i].name = free;
        }
    }
    for feature in &features {
        if find(&now.features, feature.id).is_some_and(|own| own.kind == feature.kind) {
            continue;
        }
        let gone = |id: &FeatureId| find(&features, *id).is_none() && find(&edited.features, *id).is_some();
        if feature.kind.dependencies().iter().any(gone) {
            return Err(format!("{} needs something that is gone", feature.name));
        }
        Document::check_kind(&feature.kind).map_err(|e| e.to_string())?;
    }
    Document::check_order(&features).map_err(|e| e.to_string())?;
    Document::check_field_last(&features).map_err(|e| e.to_string())?;
    Document::check_one_of_each(&features).map_err(|e| e.to_string())?;

    let mut values = now.values.with_changes(&base.values, &edited.values, &features)?;
    let features = values.validate(&features)?;
    let mut material = now.material.clone();
    let same = |a: &crate::MaterialAssignment, b: &crate::MaterialAssignment| (a.body, &a.scope) == (b.body, &b.scope);
    let gone = |own: &crate::MaterialAssignment| !edited.material.iter().any(|a| same(a, own));
    material.retain(|own| !base.material.iter().any(|a| same(a, own) && gone(a)));
    for assigned in edited.material.iter().filter(|a| !base.material.contains(a)) {
        match material.iter_mut().find(|own| same(own, assigned)) {
            Some(own) => own.clone_from(assigned),
            None => material.push(assigned.clone()),
        }
    }
    let configurations =
        if base.configurations == edited.configurations { &now.configurations } else { &edited.configurations }.clone();
    Ok(Contents { features, values, configurations, material })
}

impl Document {
    /// Makes the change `command` makes in `was` in this part, and makes it in `was` too. None
    /// when there is nothing left of it to do. On an error this part is as it was.
    fn carry(&mut self, was: &mut Document, command: Command) -> Result<Option<Applied>, CommandError> {
        if let Command::Batch { label, commands } = command {
            let (mut created, mut failed) = (None, None);
            let (mut inverses, mut redone): (Vec<Command>, Vec<Command>) = (Vec::new(), Vec::new());
            for mut run in runs(commands) {
                if failed.is_some() {
                    if run.len() > 1 {
                        was.set_appearances(&run.iter().filter_map(colour).collect::<Vec<_>>(), true)?;
                    } else {
                        was.apply(run.remove(0), true)?;
                    }
                    continue;
                }
                let carried = if run.len() > 1 {
                    self.carry_colours(was, run).map(Some)
                } else {
                    self.carry(was, run.remove(0)).map(|applied| {
                        let applied = applied?;
                        created = applied.created.or(created);
                        Some((applied.inverse, vec![applied.redo]))
                    })
                };
                match carried {
                    Ok(Some((inverse, redo))) => {
                        inverses.push(inverse);
                        redone.extend(redo);
                    }
                    Ok(None) => {}
                    Err(error) => failed = Some(error),
                }
            }
            if let Some(error) = failed {
                for inverse in inverses.into_iter().rev() {
                    self.apply(inverse, true)?;
                }
                return Err(error);
            }
            if inverses.is_empty() {
                return Ok(None);
            }
            inverses.reverse();
            let redo = Command::Batch { label: label.clone(), commands: redone };
            let inverse = Command::Batch { label: label.clone(), commands: inverses };
            return Ok(Some(Applied { inverse, redo, created, label }));
        }
        let before = was.contents();
        was.apply(command.clone(), true)?;
        // What a run of a whole script made comes with that script and is not mixed.
        if command.brings_a_script() {
            return self.apply(command, true).map(Some);
        }
        let after = was.contents();
        if before == after {
            let bodies = same_bodies(&before.features, &self.features);
            let command = on_bodies(command, &bodies).ok_or(CommandError::Empty("change"))?;
            return self.apply(command, true).map(Some);
        }
        let own = self.contents();
        let mut next_body = self.next_body;
        let wanted = rebased(&before, &after, &own, &mut next_body).map_err(CommandError::Invalid)?;
        if wanted == own {
            return Ok(None);
        }
        // The command itself, where that comes to the same.
        let mut trial = self.fork();
        if trial.apply(command.clone(), true).is_ok() && trial.contents() == wanted {
            return self.apply(command, true).map(Some);
        }
        let made = was.whole().with(wanted, next_body);
        let command = self.take(made, None, "");
        self.apply(command, false).map(Some)
    }

    /// [`Self::carry`] for appearances put on together. Returns the way back, and what was put on.
    fn carry_colours(
        &mut self,
        was: &mut Document,
        commands: Vec<Command>,
    ) -> Result<(Command, Vec<Command>), CommandError> {
        was.set_appearances(&commands.iter().filter_map(colour).collect::<Vec<_>>(), true)?;
        let bodies = same_bodies(&was.features, &self.features);
        let commands: Option<Vec<Command>> = commands.into_iter().map(|command| on_bodies(command, &bodies)).collect();
        let commands = commands.ok_or(CommandError::Empty("change"))?;
        let old = self.set_appearances(&commands.iter().filter_map(colour).collect::<Vec<_>>(), true)?;
        Ok((Command::RestoreMaterials { state: Box::new(old) }, commands))
    }

    /// Puts edits back on top of this part, which were made on `was` when the undo stack was
    /// `depth` deep there, and then what could be redone, the next one last.
    pub(crate) fn put_back(
        &mut self,
        mut was: Document,
        depth: usize,
        later: Vec<UndoEntry>,
        redo: Vec<UndoEntry>,
    ) -> Result<Settled, CommandError> {
        let Settled { mut lost, mut depths } = Settled::default();
        let mut cleared = self.cleared_redo.take();
        let count = later.len();
        let mut later = later.into_iter();
        for at in depth..=depth + count {
            depths.push(self.undo.len());
            // What an edit cleared waits for that edit to be withdrawn.
            if let Some((_, stack)) = cleared.take_if(|(cleared, _)| *cleared == at) {
                let stack = self.fork().carried_redo(was.fork(), stack, &mut Vec::new())?;
                self.cleared_redo = Some((self.undo.len(), stack));
            }
            let Some(entry) = later.next() else { break };
            let (next_body, linked) = (Some(self.next_body), self.linked_state());
            match self.carry(&mut was, entry.redo) {
                Ok(Some(Applied { inverse: undo, redo, .. })) => {
                    self.undo.push(UndoEntry { label: entry.label, undo, redo, next_body, linked });
                }
                Ok(None) => {}
                Err(_) => lost.push(entry.label),
            }
        }
        if cleared.as_ref().is_some_and(|(at, _)| *at < depth) {
            self.cleared_redo = cleared;
        }
        self.redo = self.fork().carried_redo(was, redo, &mut lost)?;
        Ok(Settled { lost, depths })
    }

    /// A redo stack recorded on `was` for this part, which is a copy.
    fn carried_redo(
        mut self,
        mut was: Document,
        redo: Vec<UndoEntry>,
        lost: &mut Vec<String>,
    ) -> Result<Vec<UndoEntry>, CommandError> {
        let mut stack = Vec::with_capacity(redo.len());
        for entry in redo.into_iter().rev() {
            let next_body = Some(self.next_body);
            match self.carry(&mut was, entry.redo) {
                Ok(Some(Applied { inverse: undo, redo, .. })) => {
                    stack.push(UndoEntry { label: entry.label, undo, redo, next_body, linked: self.linked_state() });
                }
                Ok(None) => {}
                Err(_) => lost.push(entry.label),
            }
        }
        stack.reverse();
        Ok(stack)
    }

    /// The ids of every feature the part has now, had after any of the edits `later` before
    /// it, or gets back by `redo`.
    pub(crate) fn ids_around(
        &self,
        later: &[UndoEntry],
        redo: &[UndoEntry],
    ) -> Result<BTreeSet<FeatureId>, CommandError> {
        let mut ids: BTreeSet<FeatureId> = BTreeSet::new();
        for (entries, back) in [(later, false), (redo, true)] {
            let mut copy = self.fork();
            ids.extend(copy.features.iter().map(|f| f.id));
            for entry in entries.iter().rev() {
                let command = if back { &entry.redo } else { &entry.undo };
                copy.apply(command.clone(), true)?;
                ids.extend(copy.features.iter().map(|f| f.id));
            }
        }
        Ok(ids)
    }
}

/// A command that says something of a body, for the number the body has now. None when the
/// body is gone.
fn on_bodies(command: Command, bodies: &Bodies) -> Option<Command> {
    Some(match command {
        Command::SetAppearance { target: AppearanceTarget::Body { body }, appearance, scope } => {
            let target = AppearanceTarget::Body { body: *bodies.get(&body)? };
            Command::SetAppearance { target, appearance, scope }
        }
        Command::SetDisplayStates { states } => {
            let mut materials = PartMaterials { display_states: *states, ..PartMaterials::default() };
            move_bodies(&mut materials, bodies);
            Command::SetDisplayStates { states: Box::new(materials.display_states) }
        }
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use soliddraft_document::ConfigScope;
    use soliddraft_kernel_catallax::CatallaxKernel;
    use soliddraft_materials::{Appearance, Srgb};

    use super::*;
    use crate::{BuiltinShape, DatumPlane, EndCondition, ExtrudeFeature, ExtrudeOp, ProfileSource};

    /// Colours put on in one command go to another version of the part as one change with one way
    /// back, and come to what they come to one by one.
    #[test]
    fn colours_in_one_command_are_carried_together() {
        let mut was = Document::new("Block", Arc::new(CatallaxKernel::new()));
        let shape = BuiltinShape::Rectangle { width: 40.0, height: 30.0 };
        let kind = FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Shape { datum: DatumPlane::Top, shape },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: Default::default(),
        });
        let add = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        let feature = was.execute(add).unwrap().created.unwrap();
        let mut places = vec![AppearanceTarget::Feature { feature }, AppearanceTarget::Body { body: 0 }];
        let faces = was.kernel().topology(was.body().unwrap()).unwrap().faces;
        places.extend(faces.iter().map(|f| AppearanceTarget::Face { face: was.face_ref(f.id).unwrap() }));
        let paint = |(i, target): (usize, &AppearanceTarget)| Command::SetAppearance {
            target: target.clone(),
            appearance: Some(Appearance::new(format!("c{i}"), format!("c{i}"), Srgb::new(i as u8, 0, 0))),
            scope: ConfigScope::All,
        };
        let commands: Vec<Command> = places.iter().enumerate().map(paint).collect();

        let (mut together, mut singly) = (was.fork(), was.fork());
        let (mut was_singly, before) = (was.fork(), was.materials().clone());
        for command in commands.clone() {
            singly.carry(&mut was_singly, command).unwrap().unwrap();
        }
        let batch = Command::Batch { label: "Colours".into(), commands };
        let applied = together.carry(&mut was, batch).unwrap().unwrap();
        assert_eq!((together.materials(), was.materials()), (singly.materials(), was_singly.materials()));
        assert!(matches!(&applied.inverse, Command::Batch { commands, .. } if commands.len() == 1));
        together.apply(applied.inverse, true).unwrap();
        assert_eq!(*together.materials(), before);
        together.apply(applied.redo, true).unwrap();
        assert_eq!(together.materials(), singly.materials());
    }
}
