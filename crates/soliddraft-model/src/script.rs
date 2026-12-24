//! The program a part keeps, and what it makes of the part.
//!
//! A part made by a script keeps the script's text beside its features. The features are what
//! the part rebuilds from, so a reader that runs no scripts opens the part all the same.
//!
//! The text, the commands it ran and the part they made always come from one run: a
//! [`PartScript`] is made by a run and never edited. An edit in the app makes the part another
//! one than the script describes until a new script, from a run of its own, takes the old
//! one's place. [`Document::in_step`] says which it is, [`Document::due`] gives the first edit
//! that no script says yet, and [`Document::settle`] puts the new script into that edit's own
//! undo entry. A part saved in between is saved with both.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::command::Applied;
use crate::configs::Configurations;
use crate::feature::{Feature, FeatureId, FeatureKind};
use crate::materials::{AppearanceTarget, MaterialAssignment, PartMaterials};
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
    /// The part that run made. In a file it is there only when the part beside it is
    /// another one.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script: Option<PartScript>,
}

impl WholePart {
    /// What a script describes of it.
    pub fn contents(&self) -> &Contents {
        &self.contents
    }
}

/// The first edit the part's script does not say yet.
#[derive(Debug)]
pub struct Due {
    /// How deep the undo stack was before it.
    pub depth: usize,
    /// Whether it is an undo entry. A part saved before an edit was written into its script
    /// opens with that edit and without its entry.
    pub entry: bool,
    /// The part with that edit and none of the later ones, not built yet.
    pub part: Document,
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
        self.features == contents.features
            && self.values.says_the_same(&contents.values)
            && self.configurations == contents.configurations
            && self.materials.material == contents.material
    }

    /// Whether the part is still the one its script describes. A part without a script is.
    pub fn in_step(&self) -> bool {
        self.script.as_ref().and_then(PartScript::described).is_none_or(|contents| self.is(contents))
    }

    /// The script as it is saved: with the part it describes when that is not this one.
    pub(crate) fn saved_script(&self) -> Option<PartScript> {
        let mut script = self.script.clone()?;
        if self.in_step() {
            script.described = None;
        }
        Some(script)
    }

    /// Keeps a script, which describes the part as it is now unless it says otherwise.
    pub(crate) fn put_script(&mut self, script: Option<PartScript>) {
        self.script = script.map(|mut script| {
            script.described.get_or_insert_with(|| Arc::new(self.contents()));
            script
        });
    }

    /// Takes `contents` for what the script describes, when they differ from that in nothing
    /// a script says.
    pub fn describe(&mut self, contents: Contents) {
        if let Some(script) = &mut self.script {
            script.described = Some(Arc::new(contents));
        }
    }

    /// The first edit since the undo stack was `depth` deep, when the part and its script were
    /// last in step.
    pub fn due(&self, depth: usize) -> Option<Due> {
        if self.in_step() {
            return None;
        }
        let depth = depth.min(self.undo.len());
        let before = self.fork_at(depth)?;
        if !before.in_step() {
            return Some(Due { depth, entry: false, part: before });
        }
        // Past what no script says, such as a colour.
        let later = (depth + 1..=self.undo.len())
            .find_map(|to| Some((to, self.fork_at(to)?)).filter(|(_, part)| !part.in_step()));
        later.map(|(to, part)| Due { depth: to - 1, entry: true, part })
    }

    /// A copy of the part as it was when the undo stack was `depth` deep, not built.
    fn fork_at(&self, depth: usize) -> Option<Document> {
        let mut copy = self.fork();
        for entry in self.undo[depth..].iter().rev() {
            copy.apply(entry.undo.clone(), true).ok()?;
        }
        Some(copy)
    }

    /// Settles the first edit since the undo stack was `depth` deep. With what a run of a new
    /// script made, the part becomes that and the edit's own entry takes it in. Without, the
    /// edit is taken back and its entry goes. The later edits are put back on top, each as far
    /// as it changed something, and so is what can be redone. Answers the labels of the later
    /// edits that need the one taken back and went with it. Nothing is built.
    pub fn settle(
        &mut self,
        depth: usize,
        entry: bool,
        made: Option<(WholePart, PartScript)>,
    ) -> Result<Vec<String>, CommandError> {
        let journal = self
            .journal_command(|| serde_json::json!({ "op": "settle", "depth": depth, "entry": entry, "made": made }));
        journal.finish((|| {
            let first = depth + usize::from(entry);
            if self.undo.len() < first {
                return Err(CommandError::Empty("undo"));
            }
            let mut later = Vec::new();
            while self.undo.len() > first {
                let after = self.features.clone();
                let own = self.undo.pop().expect("the stack is deeper than the edit");
                self.apply(own.undo.clone(), true)?;
                later.push((own, after));
            }
            let mut was = self.features.clone();
            match made {
                Some((made, script)) => {
                    let own = if entry { self.undo.pop() } else { None };
                    let label = own.as_ref().map(|own| own.label.clone()).unwrap_or_default();
                    let command = self.take(made, Some(script), label.clone());
                    let applied = self.apply(command, false)?;
                    if let Some(mut own) = own {
                        own.undo = Command::Batch { label: label.clone(), commands: vec![applied.inverse, own.undo] };
                        own.redo = Command::Batch { label, commands: vec![own.redo, applied.redo] };
                        self.undo.push(own);
                    }
                }
                None if entry => {
                    let own = self.undo.pop().expect("the edit has an entry");
                    self.apply(own.undo, true)?;
                    self.next_body = own.next_body.unwrap_or(self.next_body);
                    self.log.push(format!("abandon {}", own.label));
                    if later.is_empty()
                        && self.redo.is_empty()
                        && let Some((_, redo)) = self.cleared_redo.take_if(|(at, _)| *at == depth)
                    {
                        self.redo = redo;
                    }
                }
                None => {
                    if let Some(script) = self.script.clone()
                        && let Some(contents) = script.described().cloned()
                    {
                        let next_body = contents.features.iter().map(|f| f.body + 1).max().unwrap_or(1);
                        let made = WholePart { contents, materials: self.materials.clone(), next_body, script: None };
                        let command = self.take(made, Some(script), "");
                        self.apply(command, false)?;
                    }
                }
            }
            let mut lost = Vec::new();
            for (mut own, after) in later.into_iter().rev() {
                fit(&mut own.redo, &mut was, &mut self.features.clone());
                let next_body = Some(self.next_body);
                match self.apply(own.redo.clone(), false) {
                    Ok(applied) => {
                        (own.undo, own.redo, own.next_body) = (applied.inverse, applied.redo, next_body);
                        self.undo.push(own);
                    }
                    Err(_) => lost.push(own.label),
                }
                was = after;
            }
            Ok(lost)
        })())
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
            script: None,
        }
    }

    /// The command that makes this part what a script made of a copy of it. Only what a
    /// script describes comes from there. The rest, such as colours and display states, stays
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
        let mut bodies: HashMap<u32, u32> = HashMap::new();
        for feature in &contents.features {
            if let Some(own) = self.feature(feature.id) {
                bodies.entry(own.body).or_insert(feature.body);
            }
        }
        bodies.retain(|from, to| from != to);
        if !bodies.is_empty() {
            let moved = |body: &mut u32| *body = bodies.get(body).copied().unwrap_or(*body);
            let place = |target: &mut AppearanceTarget| {
                if let AppearanceTarget::Body { body } = target {
                    moved(body);
                }
            };
            materials.appearances.iter_mut().for_each(|assigned| place(&mut assigned.target));
            for view in materials.display_states.views_mut() {
                view.appearances.iter_mut().for_each(|(target, _)| place(target));
                let hidden: BTreeSet<u32> = std::mem::take(&mut view.hidden);
                view.hidden = hidden
                    .into_iter()
                    .map(|mut body| {
                        moved(&mut body);
                        body
                    })
                    .collect();
            }
        }
        materials.prune();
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
                    script: self.saved_script(),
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
                self.put_script(script);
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

/// Makes a command recorded on a part whose features were `was` do the same on one whose
/// features are `now`, and both lists what it leaves.
fn fit(command: &mut Command, was: &mut Vec<Feature>, now: &mut Vec<Feature>) {
    let at = |features: &[Feature], id: FeatureId| features.iter().position(|f| f.id == id);
    match command {
        Command::Batch { commands, .. } => commands.iter_mut().for_each(|command| fit(command, was, now)),
        Command::InsertFeature { feature, position } => {
            let from = (*position).min(was.len());
            // After the nearest feature before it that is still there.
            let place = was[..from].iter().rev().find_map(|f| at(now, f.id)).map_or(0, |i| i + 1);
            was.insert(from, feature.clone());
            now.insert(place, feature.clone());
            *position = place;
        }
        Command::DeleteFeature { id } => {
            was.retain(|f| f.id != *id);
            now.retain(|f| f.id != *id);
        }
        Command::EditFeature { id, kind } | Command::RestoreFeatureKind { id, kind } => {
            let (Some(a), Some(b)) = (at(was, *id), at(now, *id)) else { return };
            let fitted = merged(&was[a].kind, kind, &now[b].kind);
            was[a].kind = std::mem::replace(kind, fitted);
            now[b].kind = kind.clone();
        }
        _ => {}
    }
}

/// `edited`, which was made from `base`, as the same edit makes it from `now`: a three-way
/// merge of the definitions, where the edit wins.
fn merged(base: &FeatureKind, edited: &FeatureKind, now: &FeatureKind) -> FeatureKind {
    fn merge(base: &Value, edited: &Value, now: &Value) -> Value {
        if base == edited {
            return now.clone();
        }
        match (base, edited, now) {
            (Value::Object(a), Value::Object(b), Value::Object(c)) => {
                let keys: BTreeSet<&String> = b.keys().chain(c.keys()).collect();
                let field = |key: &String| match (a.get(key), b.get(key), c.get(key)) {
                    (Some(a), Some(b), Some(c)) => Some(merge(a, b, c)),
                    (a, b, now) => {
                        if a == b {
                            now.cloned()
                        } else {
                            b.cloned()
                        }
                    }
                };
                keys.into_iter().filter_map(|key| Some((key.clone(), field(key)?))).collect()
            }
            (Value::Array(a), Value::Array(b), Value::Array(c)) if a.len() == b.len() && b.len() == c.len() => {
                a.iter().zip(b).zip(c).map(|((a, b), c)| merge(a, b, c)).collect()
            }
            _ => edited.clone(),
        }
    }
    if base == now {
        return edited.clone();
    }
    let value = |kind: &FeatureKind| serde_json::to_value(kind).unwrap_or_default();
    serde_json::from_value(merge(&value(base), &value(edited), &value(now))).unwrap_or_else(|_| edited.clone())
}
