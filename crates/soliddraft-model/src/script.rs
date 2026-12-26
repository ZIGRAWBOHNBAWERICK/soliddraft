//! The program a part keeps, and what it makes of the part.
//!
//! A part made by a script keeps the script's text beside its features. The features are what
//! the part rebuilds from, so a reader that runs no scripts opens the part all the same.
//!
//! The text, the commands it ran and the part they made always come from one run: a
//! [`PartScript`] is made by a run and never edited. An edit in the app makes the part another
//! one than the script describes until a new script, from a run of its own, takes the old
//! one's place. [`Document::in_step`] says which it is. The edits no script says yet are the
//! undo entries since the part last was the one its script describes, which is read from the
//! history itself and kept nowhere else. [`Document::due`] gives the first of them, and
//! [`Document::settle`] puts the new script into that edit's own undo entry. A part saved in
//! between is saved with each of them ([`UnsaidEdit`]) and opens with the same history, so it
//! goes on as if it had never been closed.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_materials::Snapshots;

use crate::carry::{move_bodies, same_bodies};
use crate::command::{Applied, UndoEntry};
use crate::configs::Configurations;
use crate::feature::{Feature, FeatureId, with_feature_names};
use crate::materials::{MaterialAssignment, PartMaterials};
use crate::sketch_links::without_positions;
use crate::values::Values;
use crate::{Command, CommandError, Document};

/// A script a part keeps, with what a run of it did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartScript {
    /// The name of its file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its text.
    pub source: String,
    /// The commands a run of this text ran, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<ScriptCall>,
    /// The part that run made. It is written out only when the part beside it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "shared")]
    described: Option<Arc<Contents>>,
}

/// One command a script ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptCall {
    /// The command.
    pub op: String,
    /// What it was given.
    pub input: Value,
    /// Which call of the text it is, in reading order. None when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<u32>,
    /// The features it made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<FeatureId>,
    /// The feature it changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<FeatureId>,
    /// The features whose names it gave or changed, each with its name since. An empty name
    /// is a feature it removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<(FeatureId, String)>,
}

/// The command a script of a whole part begins with. It can name the part.
pub const START_OVER: &str = "start_over";

/// What a script calls the part it makes: its name, and the size this one has.
///
/// The name of any other part is the name of its file. A file keeps its name when a size
/// changes, so it is called by the name alone, and the part is called by both for as long as
/// its file still has that name. A file called anything else was named by the user, and so is
/// the part. This follows from the script and the file each time, so undo, redo and a file
/// renamed elsewhere need nothing of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatedName {
    /// What the part is, such as "Plain washer".
    pub name: String,
    /// Which one it is, such as "M8". It can be empty.
    pub size: String,
}

impl StatedName {
    /// Why a part can't have this name, for people.
    pub fn problem(name: &str, size: &str) -> Option<&'static str> {
        let (name, size) = (name.trim(), size.trim());
        if name.is_empty() {
            return (!size.is_empty()).then_some("Give the part a name beside its size.");
        }
        let refused = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
        (name.contains(refused) || name.starts_with('.') || name.ends_with('.')).then_some(
            "A part's file is called by its name, so the name can't have / \\ : * ? \" < > | or end in a dot.",
        )
    }

    /// The name and the size: "Plain washer M8".
    pub fn full(&self) -> String {
        format!("{} {}", self.name, self.size).trim_end().to_owned()
    }

    /// What the part is called when its file is called `stem`, without the extension.
    pub fn in_file(&self, stem: &str) -> String {
        if self.names_file(stem) { self.full() } else { stem.to_owned() }
    }

    /// Whether a file called `stem` still has this name, with the number that tells two files
    /// of one name apart or without.
    pub fn names_file(&self, stem: &str) -> bool {
        let number = |rest: &str| {
            let digits = rest.strip_prefix(" (").and_then(|rest| rest.strip_suffix(')'));
            digits.is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        };
        stem.strip_prefix(&self.name).is_some_and(|rest| rest.is_empty() || number(rest))
    }
}

mod shared {
    use super::{Arc, Contents, Deserialize, Serialize};

    pub fn serialize<S: serde::Serializer>(value: &Option<Arc<Contents>>, to: S) -> Result<S::Ok, S::Error> {
        value.as_deref().serialize(to)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Arc<Contents>>, D::Error> {
        Ok(Option::<Contents>::deserialize(from)?.map(Arc::new))
    }
}

impl PartScript {
    /// A script and the commands a run of it ran. It describes the part it is put with.
    pub fn new(name: impl Into<String>, source: impl Into<String>, calls: Vec<ScriptCall>) -> Self {
        Self { name: name.into(), source: source.into(), calls, described: None }
    }

    /// The ids its commands gave, in order.
    pub fn ids(&self) -> Vec<FeatureId> {
        self.calls.iter().flat_map(|call| call.made.iter().copied()).collect()
    }

    /// What it calls its part, when it says.
    pub fn stated_name(&self) -> Option<StatedName> {
        let input = &self.calls.iter().rev().find(|call| call.op == START_OVER)?.input;
        let text = |key: &str| input[key].as_str().unwrap_or_default().trim().to_owned();
        let stated = StatedName { name: text("name"), size: text("size") };
        (!stated.name.is_empty()).then_some(stated)
    }

    /// The part it describes. None before it is kept with one.
    pub fn described(&self) -> Option<&Contents> {
        self.described.as_deref()
    }
}

/// What a script describes of a part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contents {
    /// The features, in tree order.
    pub features: Vec<Feature>,
    /// The named values and what they drive.
    pub values: Values,
    /// The configurations.
    pub configurations: Configurations,
    /// The materials.
    pub material: Vec<MaterialAssignment>,
}

/// Everything [`Command::SetContents`] replaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WholePart {
    contents: Contents,
    materials: PartMaterials,
    next_body: u32,
    #[serde(default, skip_serializing_if = "Keeps::is_same")]
    script: Keeps,
}

/// The script of a part whose contents are replaced.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Keeps {
    /// The one it has. The part may be another one than that describes.
    #[default]
    Same,
    /// This one, or none.
    Is(Option<PartScript>),
}

impl Keeps {
    fn is_same(&self) -> bool {
        *self == Self::Same
    }
}

/// An edit that no script says yet, as a file holds it: the part before it. The part after it
/// is the one before the next edit, or the saved part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnsaidEdit {
    label: String,
    pub(crate) before: Contents,
    /// The materials it was made of.
    #[serde(default, skip_serializing_if = "Snapshots::is_empty")]
    snapshots: Snapshots,
}

impl Command {
    /// Whether it replaces the part's script.
    pub(crate) fn brings_a_script(&self) -> bool {
        match self {
            Command::SetScript { .. } => true,
            Command::SetContents { part, .. } => !part.script.is_same(),
            _ => false,
        }
    }
}

impl WholePart {
    /// It with other contents.
    pub(crate) fn with(self, contents: Contents, next_body: u32) -> Self {
        Self { contents, next_body, ..self }
    }

    /// What a script describes of it.
    pub fn contents(&self) -> &Contents {
        &self.contents
    }
}

/// The first edit the part's script does not say yet.
#[derive(Debug)]
pub struct Due {
    /// How deep the undo stack was before it. Its own entry is the next one.
    pub depth: usize,
    /// The part with that edit and none of the later ones, not built yet.
    pub part: Document,
}

/// What became of the edit [`Document::due`] gave.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A run of a new script made this, with the edit in it.
    Written(Box<WholePart>, PartScript),
    /// It changed nothing a script says, so the script describes the part with it.
    Said,
    /// No script says it, so it is taken back.
    Refused,
}

/// What settling an edit did to the ones after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settled {
    /// The labels of the edits that needed something that is gone, and went with it.
    pub lost: Vec<String>,
    /// How deep the undo stack is now after the edit, after the next one, and so on.
    pub depths: Vec<usize>,
}

/// Ids to give the features made next, before any new ones.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlannedIds {
    ids: Vec<FeatureId>,
    next: usize,
}

impl Document {
    /// The script the part keeps.
    pub fn script(&self) -> Option<&PartScript> {
        self.script.as_ref()
    }

    /// What a script describes of the part as it is now.
    pub fn contents(&self) -> Contents {
        Contents {
            features: self.features.clone(),
            values: self.values.clone(),
            configurations: self.configurations.clone(),
            material: self.materials.material.clone(),
        }
    }

    fn is(&self, contents: &Contents) -> bool {
        // Where a projected curve lies follows from what it is projected from.
        without_positions(&self.features) == without_positions(&contents.features)
            && self.values.says_the_same(&contents.values)
            && self.configurations == contents.configurations
            && self.materials.material == contents.material
    }

    /// Whether the part is still the one its script describes. A part without a script is.
    pub fn in_step(&self) -> bool {
        self.script.as_ref().and_then(PartScript::described).is_none_or(|contents| self.is(contents))
    }

    /// The script to put back later: with the part it describes when that is not this one.
    fn saved_script(&self) -> Option<PartScript> {
        let mut script = self.script.clone()?;
        if self.in_step() {
            script.described = None;
        }
        Some(script)
    }

    /// The script for a file, which holds the part it describes in [`Self::unsaid`].
    pub(crate) fn filed_script(&self) -> Option<PartScript> {
        Some(PartScript { described: None, ..self.script.clone()? })
    }

    /// Keeps a script, which describes the part as it is now unless it says otherwise.
    pub(crate) fn put_script(&mut self, script: Option<PartScript>) {
        self.script = script.map(|mut script| {
            script.described.get_or_insert_with(|| Arc::new(self.contents()));
            script
        });
    }

    /// Takes the last entry of the history back, on a copy.
    fn step_back(&mut self, entry: &UndoEntry) -> Result<(), CommandError> {
        self.apply(entry.undo.clone(), true)?;
        self.restore_links(entry.linked.clone());
        Ok(())
    }

    /// The first edit since the part last was the one its script describes. None when it is,
    /// or when what was done since changed nothing a script says.
    pub fn due(&self) -> Option<Due> {
        if self.in_step() {
            return None;
        }
        let mut part = self.fork();
        for (depth, entry) in self.undo.iter().enumerate().rev() {
            let mut before = part.fork();
            before.step_back(entry).ok()?;
            if before.in_step() {
                return Some(Due { depth, part });
            }
            part = before;
        }
        None
    }

    /// Every edit no script says yet, the first one first, for a file.
    pub(crate) fn unsaid(&self) -> Vec<UnsaidEdit> {
        let Some(described) = self.script().and_then(PartScript::described).filter(|_| !self.in_step()) else {
            return Vec::new();
        };
        let (mut edits, mut part, mut after) = (Vec::new(), self.fork(), self.contents());
        let mut first =
            UnsaidEdit { label: "edit".into(), before: described.clone(), snapshots: self.materials.snapshots.clone() };
        for entry in self.undo.iter().rev() {
            if part.step_back(entry).is_err() {
                break;
            }
            first.label.clone_from(&entry.label);
            first.snapshots.clone_from(&part.materials.snapshots);
            if part.in_step() {
                break;
            }
            let before = part.contents();
            // Not one that a script says nothing of, such as a colour.
            if before != after {
                edits.push(UnsaidEdit { before: before.clone(), ..first.clone() });
            }
            after = before;
        }
        // A copy has no history. It says all the same that it is not what its script describes.
        edits.push(first);
        edits.reverse();
        edits
    }

    /// Gives a part that was read from a file its script and the edits that script does not
    /// say yet, which become its history again.
    pub(crate) fn read_script(&mut self, script: Option<PartScript>, mut edits: Vec<UnsaidEdit>) -> Result<(), String> {
        let Some(mut script) = script else {
            return if edits.is_empty() {
                Ok(())
            } else {
                Err("the part has edits of a script it does not hold".into())
            };
        };
        if edits.is_empty()
            && let Some(before) = script.described.take()
        {
            // Development builds kept all the edits as one.
            let edit = UnsaidEdit { label: "edit".into(), before: (*before).clone(), snapshots: Snapshots::default() };
            edits.push(edit);
        }
        for edit in &mut edits {
            let Contents { features, values, configurations, .. } = &mut edit.before;
            *features = configurations.validate(values, features)?;
        }
        if let Some(first) = edits.first() {
            script.described = Some(Arc::new(first.before.clone()));
        }
        self.put_script(Some(script));
        let mut history = Vec::with_capacity(edits.len());
        for UnsaidEdit { label, before, snapshots } in edits.into_iter().rev() {
            let linked = self.linked_state();
            let next_body = before.features.iter().map(|f| f.body + 1).max().unwrap_or(1);
            let materials = PartMaterials { snapshots, ..self.materials.clone() };
            let made = WholePart { contents: before, materials, next_body, script: Keeps::Same };
            let command = self.take(made, None, label.clone());
            let back = self.apply(command, true).map_err(|e| e.to_string())?;
            history.push((label, back, linked, next_body));
        }
        while let Some((label, Applied { inverse: redo, redo: undo, .. }, after, next_body)) = history.pop() {
            let linked = self.linked_state();
            self.apply(redo.clone(), true).map_err(|e| e.to_string())?;
            self.restore_links(after);
            self.undo.push(UndoEntry { label, undo, redo, next_body: Some(next_body), linked });
        }
        Ok(())
    }

    /// Settles the edit whose undo entry is number `depth`. What a run of a new script made
    /// becomes the part, and the entry takes it in. A refused edit goes with its entry. The
    /// later edits are put back on top, each as the change it was, and so is what can be
    /// redone. Nothing is built.
    pub fn settle(&mut self, depth: usize, outcome: Outcome) -> Result<Settled, CommandError> {
        let journal =
            self.journal_command(|| serde_json::json!({ "op": "settle", "depth": depth, "outcome": outcome }));
        journal.finish((|| {
            // All of it or nothing: a history that is half put back is worth nothing.
            let mut next = self.fork();
            next.undo.clone_from(&self.undo);
            next.redo.clone_from(&self.redo);
            next.cleared_redo.clone_from(&self.cleared_redo);
            let settled = next.settle_here(depth, outcome)?;
            next.log.splice(0..0, std::mem::take(&mut self.log));
            next.last_solve = self.last_solve.take();
            next.journal = self.journal.take();
            *self = next;
            Ok(settled)
        })())
    }

    fn settle_here(&mut self, depth: usize, outcome: Outcome) -> Result<Settled, CommandError> {
        if self.undo.len() <= depth {
            return Err(CommandError::Empty("undo"));
        }
        let later = self.undo.split_off(depth + 1);
        let redo = std::mem::take(&mut self.redo);
        let taken = self.ids_around(&later, &redo)?;
        for entry in later.iter().rev() {
            self.step_back(entry)?;
        }
        let was = self.fork();
        let mut own = self.undo.pop().ok_or(CommandError::Empty("undo"))?;
        let made = match outcome {
            Outcome::Written(made, script) => Some((*made, script)),
            Outcome::Said => self.script.clone().map(|script| (self.whole(), PartScript { described: None, ..script })),
            Outcome::Refused => None,
        };
        if let Some((mut made, mut script)) = made {
            self.next_id = made.spare_ids(&mut script, &self.features, &taken, self.next_id)?;
            let label = own.label.clone();
            let command = self.take(made, Some(script), label.clone());
            let applied = self.apply(command, false)?;
            own.undo = Command::Batch { label: label.clone(), commands: vec![applied.inverse, own.undo] };
            own.redo = Command::Batch { label, commands: vec![own.redo, applied.redo] };
            self.undo.push(own);
        } else {
            self.step_back(&own)?;
            self.count_step_back();
            self.next_body = own.next_body.unwrap_or(self.next_body);
            self.log.push(format!("abandon {}", own.label));
            // What the edit cleared can be redone again, when nothing came after it.
            if later.is_empty()
                && redo.is_empty()
                && let Some((_, redo)) = self.cleared_redo.take_if(|(at, _)| *at == depth)
            {
                self.redo = redo;
                return Ok(Settled { lost: Vec::new(), depths: vec![depth] });
            }
        }
        self.put_back(was, depth + 1, later, redo)
    }

    /// `features` as this part's formulas set them.
    pub fn driven(&self, features: &[Feature]) -> Result<Vec<Feature>, String> {
        self.values.clone().validate(features)
    }

    /// Everything a script can describe of this part, to give another copy of it.
    pub fn whole(&self) -> WholePart {
        WholePart {
            contents: self.contents(),
            materials: self.materials.clone(),
            next_body: self.next_body,
            script: Keeps::Same,
        }
    }

    /// The command that makes this part what a script made of a copy of it, and has it keep
    /// `script`, or the script it has for none. Only what a script describes comes from there. The rest, such as colours and display states, stays
    /// as it is here, and what is said of a body goes on with the body's features.
    pub fn take(&self, made: WholePart, script: Option<PartScript>, label: impl Into<String>) -> Command {
        let WholePart { mut contents, materials: from, next_body, .. } = made;
        contents.values.keep_notes(&self.values, &contents.features);
        for feature in &mut contents.features {
            feature.via_assistant |=
                self.feature(feature.id).is_some_and(|f| f.via_assistant && f.name == feature.name);
        }
        let mut materials = self.materials.clone();
        materials.material.clone_from(&contents.material);
        for assigned in &contents.material {
            let Some(material) = from.snapshots.material(&assigned.material) else { continue };
            if materials.snapshots.material(&material.id).is_none() {
                materials.snapshots.put_material(material.clone());
            }
            let shown = material.default_appearance.as_ref().and_then(|id| from.snapshots.appearance(id));
            if let Some(shown) = shown.filter(|shown| materials.snapshots.appearance(&shown.id).is_none()) {
                materials.snapshots.put_appearance(shown.clone());
            }
        }
        let mut bodies = same_bodies(&self.features, &contents.features);
        bodies.retain(|from, to| from != to);
        if !bodies.is_empty() {
            move_bodies(&mut materials, &bodies);
        }
        materials.prune();
        let script = script.map_or(Keeps::Same, |script| Keeps::Is(Some(script)));
        Command::SetContents {
            part: Box::new(WholePart { contents, materials, next_body, script }),
            label: label.into(),
        }
    }

    /// Empties the part for a script that builds it from nothing. `ids` are the ids its
    /// features had, which they get again, so what refers to them from outside still does.
    pub fn start_fresh(&mut self, ids: Vec<FeatureId>) {
        self.features.clear();
        self.values = self.values.without_values();
        self.configurations = Configurations::default();
        self.materials.material.clear();
        (self.rollback, self.held_rollback) = (None, None);
        self.next_body = 1;
        self.next_id = ids.iter().map(|id| id.0 + 1).chain([self.next_id]).max().unwrap_or(1);
        self.planned = Some(PlannedIds { ids, next: 0 });
        self.undo.clear();
        self.redo.clear();
        self.touch(0);
        self.rebuild();
    }

    /// Leaves only the first `count` features, for a copy that shows the part as a feature
    /// found it. Those in `names` go by that name.
    pub fn keep_first(&mut self, count: usize, names: &HashMap<FeatureId, String>) {
        self.features.truncate(count);
        for feature in &mut self.features {
            if let Some(name) = names.get(&feature.id) {
                feature.name.clone_from(name);
            }
        }
        self.values.keep_only(&self.features);
        self.configurations = Configurations::default();
        (self.rollback, self.held_rollback) = (None, None);
        self.script = None;
        self.undo.clear();
        self.redo.clear();
        self.touch(count);
        self.rebuild();
    }

    /// Gives the features made next these ids.
    pub fn plan_ids(&mut self, ids: Vec<FeatureId>) {
        self.planned = Some(PlannedIds { ids, next: 0 });
    }

    /// How many planned ids are used and which new one is next, for [`Self::rewind_ids`].
    pub fn ids_given(&self) -> (usize, u32) {
        (self.planned.as_ref().map_or(0, |planned| planned.next), self.next_id)
    }

    /// Takes back the ids given since, when what got them has been abandoned.
    pub fn rewind_ids(&mut self, (used, next): (usize, u32)) {
        if let Some(planned) = &mut self.planned {
            planned.next = used;
            self.next_id = next;
        }
    }

    pub(crate) fn give_id(&mut self) -> FeatureId {
        if let Some(planned) = &mut self.planned {
            while let Some(id) = planned.ids.get(planned.next).copied() {
                planned.next += 1;
                if self.features.iter().all(|f| f.id != id) {
                    return id;
                }
            }
        }
        FeatureId(self.next_id)
    }

    pub(crate) fn apply_script(&mut self, command: Command) -> Result<Applied, CommandError> {
        match command {
            Command::SetScript { script } => {
                let old = self.saved_script();
                self.put_script(script.clone());
                Ok(Applied {
                    inverse: Command::SetScript { script: old },
                    redo: Command::SetScript { script },
                    created: None,
                    label: "edit script".into(),
                })
            }
            Command::SetContents { part, label } => {
                Self::check_order(&part.contents.features)?;
                Self::check_field_last(&part.contents.features)?;
                let old = WholePart {
                    contents: self.contents(),
                    materials: self.materials.clone(),
                    next_body: self.next_body,
                    script: if part.script.is_same() { Keeps::Same } else { Keeps::Is(self.saved_script()) },
                };
                let redo = Command::SetContents { part: part.clone(), label: label.clone() };
                let WholePart { contents, materials, next_body, script } = *part;
                let same = self.features.iter().zip(&contents.features).take_while(|(a, b)| a == b).count();
                if same < self.features.len().max(contents.features.len()) {
                    self.touch(same);
                }
                self.features = contents.features;
                (self.values, self.configurations) = (contents.values, contents.configurations);
                (self.materials, self.next_body) = (materials, next_body);
                self.next_id = self.features.iter().map(|f| f.id.0 + 1).chain([self.next_id]).max().unwrap_or(1);
                let gone = |id: &Option<FeatureId>| id.is_some_and(|id| self.features.iter().all(|f| f.id != id));
                if gone(&self.rollback) {
                    self.rollback = None;
                }
                if self.held_rollback.as_ref().is_some_and(gone) {
                    self.held_rollback = Some(None);
                }
                if let Keeps::Is(script) = script {
                    self.put_script(script);
                }
                Ok(Applied {
                    inverse: Command::SetContents { part: Box::new(old), label: label.clone() },
                    redo,
                    created: None,
                    label,
                })
            }
            _ => unreachable!("a script command"),
        }
    }
}

impl WholePart {
    /// Gives the features a run added to the part `own` ids that nothing in `taken` has: an
    /// edit made since may have added one with the same. The script's commands name them by
    /// the same ids. Answers the next free id.
    fn spare_ids(
        &mut self,
        script: &mut PartScript,
        own: &[Feature],
        taken: &BTreeSet<FeatureId>,
        next: u32,
    ) -> Result<u32, CommandError> {
        let added = |id: &FeatureId| own.iter().all(|f| f.id != *id);
        let made: BTreeSet<FeatureId> = self.contents.features.iter().map(|f| f.id).chain(script.ids()).collect();
        let moved: Vec<FeatureId> = made.iter().filter(|id| added(id) && taken.contains(id)).copied().collect();
        if moved.is_empty() {
            return Ok(next);
        }
        let first = next.max(made.last().map_or(0, |id| id.0 + 1));
        let name = |id: &FeatureId| format!("{}", id.0);
        let from = moved.iter().map(|id| (*id, name(id))).collect();
        let to = moved.iter().zip(first..).map(|(id, new)| (FeatureId(new), name(id))).collect();
        let failed = |error: serde_json::Error| CommandError::Invalid(error.to_string());
        let named = with_feature_names(from, || serde_json::to_value((&self.contents, &script.calls)));
        let named = named.map_err(failed)?;
        (self.contents, script.calls) = with_feature_names(to, || serde_json::from_value(named)).map_err(failed)?;
        Ok(first + moved.len() as u32)
    }
}
