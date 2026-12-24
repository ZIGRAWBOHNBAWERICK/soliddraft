//! The program a part keeps, and what it makes of the part.
//!
//! A part made by a script keeps the script's text beside its features. The two describe
//! the same part: [`Document::in_step`] says whether they still do. The features are what
//! the part rebuilds from, so a reader that runs no scripts opens the part all the same.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::command::Applied;
use crate::configs::Configurations;
use crate::feature::{Feature, FeatureId};
use crate::materials::{MaterialAssignment, PartMaterials};
use crate::values::Values;
use crate::{Command, CommandError, Document};

/// A script a part keeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartScript {
    /// The name of its file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its text.
    pub source: String,
    /// The commands it ran, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<ScriptCall>,
    /// The part it describes, once that is known in this session.
    #[serde(skip)]
    described: Described,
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
}

/// A copy of the part a script describes, and whether a run of the script has shown that it
/// makes that part. Never a difference between two scripts.
#[derive(Clone, Default)]
struct Described(Option<Arc<Contents>>, bool);

impl PartialEq for Described {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Described {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Described({})", self.0.is_some())
    }
}

impl PartScript {
    /// A script and the commands it ran.
    pub fn new(name: impl Into<String>, source: impl Into<String>, calls: Vec<ScriptCall>) -> Self {
        Self { name: name.into(), source: source.into(), calls, described: Described::default() }
    }

    /// The ids its commands gave, in order.
    pub fn ids(&self) -> Vec<FeatureId> {
        self.calls.iter().flat_map(|call| call.made.iter().copied()).collect()
    }

    /// The part it describes, once that is known.
    pub fn described(&self) -> Option<&Contents> {
        self.described.0.as_deref()
    }

    /// Whether a run has shown that the script makes the part it describes.
    pub fn checked(&self) -> bool {
        self.described.1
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
    script: Option<PartScript>,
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
            && self.values == contents.values
            && self.configurations == contents.configurations
            && self.materials.material == contents.material
    }

    /// Whether the part is still the one its script describes. A part without a script is.
    pub fn in_step(&self) -> bool {
        self.script.as_ref().and_then(PartScript::described).is_none_or(|contents| self.is(contents))
    }

    /// Takes the part as it is now for the one its script describes.
    pub fn mark_in_step(&mut self, checked: bool) {
        let contents = Arc::new(self.contents());
        if let Some(script) = &mut self.script {
            script.described = Described(Some(contents), checked);
        }
    }

    /// Notes that a run of the script made the part it describes, with these commands.
    pub fn script_checked(&mut self, calls: Vec<ScriptCall>) {
        if let Some(script) = &mut self.script {
            script.calls = calls;
            script.described.1 = true;
        }
    }

    /// `features` as this part's formulas set them.
    pub fn driven(&self, features: &[Feature]) -> Result<Vec<Feature>, String> {
        self.values.clone().validate(features)
    }

    /// Everything `source`, a copy of this part that a script changed, has that a script
    /// describes: the command that makes this part the same.
    pub fn take_contents_of(&self, source: &Document, script: Option<PartScript>, label: impl Into<String>) -> Command {
        let mut contents = source.contents();
        contents.values.keep_notes(&self.values, &contents.features);
        for feature in &mut contents.features {
            feature.via_assistant |=
                self.feature(feature.id).is_some_and(|f| f.via_assistant && f.name == feature.name);
        }
        let (materials, next_body) = (source.materials.clone(), source.next_body);
        let part = Box::new(WholePart { contents, materials, next_body, script });
        Command::SetContents { part, label: label.into() }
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
    /// found it.
    pub fn keep_first(&mut self, count: usize) {
        self.features.truncate(count);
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
                let old = self.script.clone();
                self.script = script.clone();
                if self.script.as_ref().is_some_and(|script| script.described().is_none()) {
                    self.mark_in_step(false);
                }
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
                    script: self.script.clone(),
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
                self.script = script;
                if self.script.as_ref().is_some_and(|script| script.described().is_none()) {
                    self.mark_in_step(true);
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
