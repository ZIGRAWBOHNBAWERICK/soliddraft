//! The command layer: every change to a document is a [`Command`], whether the ribbon,
//! the assistant or a script issues it. Each executed command is one undo entry.
//!
//! Undo is a command stack over the document, not over kernel state: applying a command
//! yields its exact inverse, and undo applies that inverse and rebuilds.

use serde::{Deserialize, Serialize};
use soliddraft_document::ConfigScope;
use soliddraft_materials::{Appearance, AppearanceId, Catalog, Material, MaterialId};
use soliddraft_sketch::{ConstraintId, SolveStatus};

use crate::document::Document;
use crate::feature::{DatumPlane, Feature, FeatureId, FeatureKind, PatternSpec};
use crate::materials::{AppearanceTarget, Colour, MaterialAssignment, PartMaterials};
use crate::sketch_links::LinkedState;

/// A change to a document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Moves one viewport dimension without changing the part's geometry.
    SetAnnotationPlacement {
        /// Stable feature-and-dimension identity.
        key: crate::view::AnnotationKey,
        /// Model-space label position, or none for the default placement.
        position: Option<[f32; 3]>,
    },
    /// Adds a new feature. Without a position it goes at the rollback bar, or at the end.
    /// Without a name it gets the next free one for its kind, such as "Fillet2".
    AddFeature {
        /// What the feature does.
        kind: FeatureKind,
        /// The tree name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Tree position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<usize>,
        /// Marks the feature as the assistant's.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        via_assistant: bool,
    },
    /// Adds a feature to a named body, creating that body if it is empty. Without a
    /// position it goes at the rollback bar, or at the end.
    AddFeatureInBody {
        /// Stable body identity.
        body: u32,
        /// Marks the feature as the assistant's.
        #[serde(default)]
        via_assistant: bool,
        /// Feature definition.
        kind: FeatureKind,
        /// Tree position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<usize>,
    },
    /// Puts back a feature with a known id, as redo of an add and undo of a delete do.
    InsertFeature {
        /// The feature, id included.
        feature: Feature,
        /// Tree position.
        position: usize,
    },
    /// Replaces what a feature does. A sketch is stored as given: solve it first.
    EditFeature {
        /// The feature.
        id: FeatureId,
        /// The new definition.
        kind: FeatureKind,
    },
    /// Restores a prior definition for undo, including references that are now missing.
    RestoreFeatureKind {
        /// The existing feature.
        id: FeatureId,
        /// Its prior definition.
        kind: FeatureKind,
    },
    /// Sets a dimension of a sketch and solves the sketch.
    SetSketchDimension {
        /// The sketch feature.
        id: FeatureId,
        /// The dimension constraint.
        constraint: ConstraintId,
        /// The new value.
        value: f64,
    },
    /// Creates or replaces a named expression and propagates its drivers atomically.
    SetValue {
        /// The value's identifier.
        name: String,
        /// Authored expression text.
        expression: String,
    },
    /// Tracks a proven entity with an optional check, without rebuilding geometry.
    Track {
        /// Shared value identifier.
        name: String,
        /// Persistent reference to measure.
        source: crate::tracked::Source,
        /// Optional comparison text.
        check: Option<String>,
    },
    /// Binds a feature input to an expression.
    Drive {
        /// The input to drive.
        input: crate::values::Input,
        /// Authored driver text.
        expression: String,
    },
    /// Renames a value and the text of its references.
    RenameValue {
        /// Existing identifier.
        name: String,
        /// New identifier.
        to: String,
    },
    /// Sets one cell of the values table: a global's expression or a parameter's number
    /// or formula, in one configuration's column. With no expression, a configuration's
    /// cell inherits again and a parameter's Default cell keeps its number undriven.
    SetValueCell {
        /// The column: `Default` or a configuration's name.
        configuration: String,
        /// The global's or the parameter's name.
        name: String,
        /// Authored text, or none to clear the cell.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expression: Option<String>,
    },
    /// Deletes a global that nothing reads.
    RemoveValue {
        /// The global's name.
        name: String,
    },
    /// Restores value truth and resolved feature definitions for undo.
    RestoreValues {
        /// Authored values and bindings.
        state: crate::values::Values,
        /// Resolved definitions to restore.
        features: Vec<Feature>,
    },
    /// Adds an inactive row of named-value overrides.
    AddConfiguration {
        /// New row name, distinct from Default.
        name: String,
    },
    /// Sets one named-value override in a non-default row.
    SetConfigurationValue {
        /// Target non-default row.
        configuration: String,
        /// Existing named value.
        name: String,
        /// Authored override expression.
        expression: String,
    },
    /// Selects a configuration and resolves its geometry from the saved base.
    ActivateConfiguration {
        /// Row to select, including Default.
        name: String,
    },
    /// Applies an undoable parameters or configuration edit.
    EditParameters {
        /// The edit to apply to the current part.
        edit: crate::configs::Edit,
    },
    /// Replaces the authored table as one step: file defaults, row overrides, properties.
    SetConfigurationGrid {
        /// The whole candidate table.
        grid: Box<crate::configs::Grid>,
    },
    /// Restores configuration truth and resolved definitions for undo.
    RestoreConfigurations {
        /// Table and fixed base.
        state: Box<crate::configs::Configurations>,
        /// File-default values.
        values: crate::values::Values,
        /// Resolved selected variant.
        features: Vec<Feature>,
        /// File-default text properties.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        properties: crate::configs::Properties,
    },
    /// Renames a feature.
    RenameFeature {
        /// The feature.
        id: FeatureId,
        /// The new name, not empty.
        name: String,
    },
    /// Renames a reference plane without changing the datum sketches reference.
    RenameDatumPlane {
        /// The plane's stable identity.
        datum: DatumPlane,
        /// The new display name, not empty or used by another datum.
        name: String,
    },
    /// Removes a feature. Features that used it report what broke.
    DeleteFeature {
        /// The feature.
        id: FeatureId,
    },
    /// Moves a feature to a new tree position. Refused when a feature would come before
    /// one it reads.
    MoveFeature {
        /// The feature.
        id: FeatureId,
        /// Its position after the move.
        position: usize,
    },
    /// Suppresses or unsuppresses a feature.
    SetSuppressed {
        /// The feature.
        id: FeatureId,
        /// Whether it is suppressed.
        suppressed: bool,
    },
    /// Puts a feature in another body: an existing one, or a new one with the next free
    /// identity, as an extrusion that does not merge its result. The features after it
    /// stay in their bodies.
    MoveToBody {
        /// The feature.
        id: FeatureId,
        /// The body's stable identity.
        body: u32,
    },
    /// Moves the rollback bar above a feature, or to the end with `None`.
    RollTo {
        /// The first feature below the bar.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<FeatureId>,
    },
    /// Sets the part's material in some configurations, or removes it with `None`. The
    /// part keeps a copy of the material as given, so later library edits do not
    /// change it.
    SetMaterial {
        /// The material, by value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material: Option<Material>,
        /// The material's default appearance, by value, when the caller has it: a part
        /// with no appearance of its own shows it. Without it the part shows SolidDraft's
        /// default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_appearance: Option<Appearance>,
        /// In which configurations; all of them by default.
        #[serde(default, skip_serializing_if = "is_all")]
        scope: ConfigScope,
    },
    /// Sets or clears a material override on a solid body.
    SetBodyMaterial {
        /// The stable body key.
        body: u32,
        /// The assigned material, or none to inherit.
        material: Option<Material>,
        /// A copy of the material's default appearance.
        default_appearance: Option<Appearance>,
        /// The configurations with this assignment.
        #[serde(default, skip_serializing_if = "is_all")]
        scope: ConfigScope,
    },
    /// Applies an appearance to the part, a feature's faces or a face, or removes the
    /// one there with `None`. The part keeps a copy of the appearance as given.
    SetAppearance {
        /// Where.
        target: AppearanceTarget,
        /// The appearance, by value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        appearance: Option<Appearance>,
        /// In which configurations; all of them by default.
        #[serde(default, skip_serializing_if = "is_all")]
        scope: ConfigScope,
    },
    /// Replaces the named display states, as one undoable appearance edit.
    SetDisplayStates {
        /// The new display states.
        states: Box<soliddraft_document::display_state::DisplayStates<crate::materials::PartDisplay>>,
    },
    /// Replaces the part's copies of materials and appearances it uses with these
    /// values, as updating from a library does. Refused for one the part does not use.
    UpdateCopies {
        /// New values for materials the part uses.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        materials: Vec<Material>,
        /// New values for appearances the part uses.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        appearances: Vec<Appearance>,
    },
    /// Puts back the part's whole materials state, as undo of the commands above does.
    RestoreMaterials {
        /// The state.
        state: Box<PartMaterials>,
    },
    /// Adds an item of manufacturing information, or replaces the one called
    /// `replaces`. A datum whose letter changes takes the tolerances that refer to it
    /// along.
    PutPmiItem {
        /// The item.
        item: Box<soliddraft_kernel_api::pmi::PmiItem<crate::FaceRef>>,
        /// The name of the item it takes the place of.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaces: Option<String>,
    },
    /// Removes an item of manufacturing information. A datum a tolerance refers to
    /// stays until that tolerance lets go of it.
    RemovePmiItem {
        /// The item's name.
        id: String,
    },
    /// Sets the notes of the whole part: general tolerance, material and others.
    SetPartNotes {
        /// The notes.
        notes: soliddraft_kernel_api::pmi::PartNotes,
    },
    /// Puts back the part's whole manufacturing information, as undo of the commands
    /// above does.
    RestorePmi {
        /// The state.
        state: Box<crate::pmi::PartPmi>,
    },
    /// Replaces the script the part keeps, or drops it. The features stay as they are.
    SetScript {
        /// The script.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script: Option<crate::PartScript>,
    },
    /// Replaces what a script describes of the part by what a run of it made; see
    /// [`Document::take`].
    SetContents {
        /// The features, values, materials and script.
        part: Box<crate::script::WholePart>,
        /// What the undo menu says.
        label: String,
    },
    /// Several commands as one undo entry, such as an assistant proposal.
    Batch {
        /// What the batch does, for the undo menu.
        label: String,
        /// The commands, in order.
        commands: Vec<Command>,
    },
}

impl Command {
    /// Sets the part's material, for all configurations, to a material from the
    /// catalog, with its default appearance when a library has it. `None` when no
    /// library has the id.
    pub fn set_material_from(catalog: &Catalog, id: &MaterialId) -> Option<Command> {
        let (_, m) = catalog.material(id)?;
        Some(Command::SetMaterial {
            material: Some(m.clone()),
            default_appearance: catalog.default_appearance_of(m).cloned(),
            scope: ConfigScope::All,
        })
    }

    /// Applies an appearance from the catalog to `target`, for all configurations.
    /// `None` when no library has the id.
    pub fn set_appearance_from(catalog: &Catalog, target: AppearanceTarget, id: &AppearanceId) -> Option<Command> {
        let (_, a) = catalog.appearance(id)?;
        Some(Command::SetAppearance { target, appearance: Some(a.clone()), scope: ConfigScope::All })
    }
}

fn is_all(scope: &ConfigScope) -> bool {
    *scope == ConfigScope::All
}

/// Why a command was refused. A refused command changes nothing.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CommandError {
    /// No feature has this id.
    #[error("no feature {0}")]
    UnknownFeature(FeatureId),
    /// The feature exists but is the wrong kind for the command.
    #[error("{0} is not a {1}")]
    WrongKind(FeatureId, &'static str),
    /// A feature would come before a feature it reads.
    #[error("{0} must come after {1}, which it reads")]
    Order(FeatureId, FeatureId),
    /// A position is past the end of the tree.
    #[error("position {0} is past the end of the tree")]
    Position(usize),
    /// An argument is out of range.
    #[error("{0}")]
    Invalid(String),
    /// The sketch rejected an edit.
    #[error("sketch: {0}")]
    Sketch(String),
    /// A CAD feature would come after the lattice, which is always last.
    #[error("{0} is the lattice stage and must stay last; return before the lattice to change the part")]
    AfterLattice(FeatureId),
    /// A CAD feature would come after the gyroid, which is always last.
    #[error("{0} is the gyroid stage and must stay last; return before the gyroid to change the part")]
    AfterGyroid(FeatureId),
    /// A terminal field would not be the single last feature.
    #[error("a terminal field must be the only one and the last feature")]
    LatticeNotLast,
    /// Nothing to undo or redo.
    #[error("nothing to {0}")]
    Empty(&'static str),
}

impl CommandError {
    /// The kernel refusal a document refusal stands for, where it has one: the terminal
    /// field policy is Catallax's `lattice.cad-after-lattice`.
    pub fn kernel_code(&self) -> Option<&'static str> {
        match self {
            CommandError::AfterLattice(_) | CommandError::AfterGyroid(_) | CommandError::LatticeNotLast => {
                Some("lattice.cad-after-lattice")
            }
            _ => None,
        }
    }
}

/// What an executed command did.
#[derive(Clone, Debug, PartialEq)]
pub struct Executed {
    /// The feature it created, if any.
    pub created: Option<FeatureId>,
    /// The undo entry's label.
    pub label: String,
}

/// One entry of the undo or redo stack.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct UndoEntry {
    pub label: String,
    pub undo: Command,
    pub redo: Command,
    /// The next body identity before the command, for a command that is abandoned: what
    /// runs in its place names its bodies as if it had never been.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_body: Option<u32>,
    /// The sketches with projected curves on the other side of the command: before it on the
    /// undo stack, after it on the redo stack.
    #[serde(default, skip_serializing_if = "LinkedState::is_empty")]
    pub linked: LinkedState,
}

/// What applying a command did.
pub(crate) struct Applied {
    pub(crate) inverse: Command,
    pub(crate) redo: Command,
    pub(crate) created: Option<FeatureId>,
    pub(crate) label: String,
}

impl Document {
    pub(crate) fn rename_datum(&mut self, datum: DatumPlane, name: &str) -> Result<String, CommandError> {
        if name.trim().is_empty() {
            return Err(CommandError::Invalid("a plane name cannot be empty".into()));
        }
        let key = name.trim().to_ascii_lowercase();
        let key = key.trim_end_matches(" plane");
        for other in [DatumPlane::Top, DatumPlane::Front, DatumPlane::Right] {
            if other != datum
                && [self.datum_name(other), other.label()]
                    .iter()
                    .any(|label| label.to_ascii_lowercase().trim_end_matches(" plane") == key)
            {
                return Err(CommandError::Invalid(format!("another plane is already named {name}")));
            }
        }
        if self
            .features
            .iter()
            .any(|f| f.kind.is_plane() && f.name.trim().to_ascii_lowercase().trim_end_matches(" plane") == key)
        {
            return Err(CommandError::Invalid(format!("another plane is already named {name}")));
        }
        let old = self.datum_name(datum).to_owned();
        if name == datum.label() {
            self.datum_names.remove(&datum);
        } else {
            self.datum_names.insert(datum, name.to_owned());
        }
        Ok(old)
    }

    /// Runs a command, records it for undo and rebuilds from the first feature it
    /// changed. A rebuild problem does not refuse the command: it shows up in the
    /// features' statuses.
    pub fn execute(&mut self, command: Command) -> Result<Executed, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"execute", "command":command}));
        journal.finish((|| {
            let executed = self.execute_deferred(command)?;
            self.rebuild();
            Ok(executed)
        })())
    }

    /// Records a command and invalidates its suffix without building it.
    /// Call [`Self::rebuild`] or adopt a completed fork before exporting.
    pub fn execute_deferred(&mut self, command: Command) -> Result<Executed, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"execute_deferred", "command":command}));
        journal.finish((|| {
            let next_body = Some(self.next_body);
            let linked = self.linked_state();
            // Moving a dimension's text is no change to the part.
            if !matches!(command, Command::SetAnnotationPlacement { .. }) {
                self.leave_opened();
            }
            let applied = match self.apply(command, false) {
                Ok(applied) => applied,
                Err(e) => {
                    self.put_links(linked);
                    return Err(e);
                }
            };
            self.log.push(applied.label.clone());
            let depth = self.undo.len();
            let (label, undo, redo) = (applied.label.clone(), applied.inverse, applied.redo);
            self.undo.push(UndoEntry { label, undo, redo, next_body, linked });
            if !self.redo.is_empty() {
                self.cleared_redo = Some((depth, std::mem::take(&mut self.redo)));
            }
            Ok(Executed { created: applied.created, label: applied.label })
        })())
    }

    /// The terminal field feature, a lattice or a gyroid, if the part has one.
    pub fn lattice(&self) -> Option<FeatureId> {
        self.features.iter().find(|f| f.kind.is_terminal_field()).map(|f| f.id)
    }

    /// The enabled terminal field above the rollback bar, including a failed build.
    pub fn active_field(&self) -> Option<&Feature> {
        self.features.iter().take(self.active_count()).find(|f| f.kind.is_terminal_field() && !f.suppressed)
    }

    /// The refusal a CAD add meets while a terminal field is active, before any of its
    /// geometric inputs are read: the field stays last until the user returns before it.
    pub fn cad_after_field(&self) -> Option<CommandError> {
        let field = self.active_field()?;
        Some(match field.kind {
            FeatureKind::Gyroid(_) => CommandError::AfterGyroid(field.id),
            _ => CommandError::AfterLattice(field.id),
        })
    }

    /// Puts the rollback bar above the terminal field so the user is back at the last
    /// CAD feature. The field and its settings stay in the tree and are not built until
    /// the bar rolls forward.
    pub fn return_before_lattice(&mut self) -> Result<Executed, CommandError> {
        let id = self.lattice().ok_or_else(|| CommandError::Invalid("the part has no terminal field".into()))?;
        self.execute(Command::RollTo { before: Some(id) })
    }

    /// Reverts the last command. Returns its label.
    pub fn undo(&mut self) -> Result<String, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"undo"}));
        journal.finish((|| {
            let label = self.undo_deferred()?;
            self.rebuild();
            Ok(label)
        })())
    }

    /// Reverts the last command and invalidates its suffix without building it.
    pub fn undo_deferred(&mut self) -> Result<String, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"undo_deferred"}));
        journal.finish((|| {
            let mut entry = self.undo.pop().ok_or(CommandError::Empty("undo"))?;
            let linked = self.linked_state();
            if let Err(e) = self.apply(entry.undo.clone(), true) {
                self.undo.push(entry);
                return Err(e);
            }
            self.restore_links(std::mem::replace(&mut entry.linked, linked));
            self.cleared_redo = None;
            self.count_step_back();
            self.log.push(format!("undo {}", entry.label));
            let label = entry.label.clone();
            self.redo.push(entry);
            Ok(label)
        })())
    }

    /// Repeats the last undone command. Returns its label.
    pub fn redo(&mut self) -> Result<String, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"redo"}));
        journal.finish((|| {
            let label = self.redo_deferred()?;
            self.rebuild();
            Ok(label)
        })())
    }

    /// Repeats the last undone command and invalidates its suffix without building it.
    pub fn redo_deferred(&mut self) -> Result<String, CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"redo_deferred"}));
        journal.finish((|| {
            let mut entry = self.redo.pop().ok_or(CommandError::Empty("redo"))?;
            let linked = self.linked_state();
            if let Err(e) = self.apply(entry.redo.clone(), true) {
                self.redo.push(entry);
                return Err(e);
            }
            self.restore_links(std::mem::replace(&mut entry.linked, linked));
            self.cleared_redo = None;
            self.count_step_back();
            self.log.push(format!("redo {}", entry.label));
            let label = entry.label.clone();
            self.undo.push(entry);
            Ok(label)
        })())
    }

    /// How many entries the undo stack holds.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// How many entries the redo stack holds.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// How many times the part was put at another step of its history, by undo, redo or a
    /// change taken back, rather than changed by a new command. What was picked on the part
    /// before such a move was picked on another part.
    pub fn steps_back(&self) -> u64 {
        self.steps_back
    }

    /// Counts one more of [`Self::steps_back`]. The history does it for its own moves; a
    /// caller does it for one it makes some other way.
    pub fn count_step_back(&mut self) {
        self.steps_back += 1;
    }

    /// Joins the undo entries recorded since the stack was `depth` deep into one entry
    /// called `label`, so commands run one at a time undo and redo as one. An assistant
    /// proposal needs this: its later commands read features its earlier ones made, so
    /// it cannot be a [`Command::Batch`] written in advance.
    pub fn group_undo(&mut self, depth: usize, label: impl Into<String>) {
        let label = label.into();
        let journal = self.journal_command(|| serde_json::json!({"op":"group_undo", "depth":depth, "label":label}));
        let _ = journal.finish((|| {
            if self.undo.len() <= depth {
                return Ok::<_, String>(());
            }
            self.cleared_redo = None;
            let entries = self.undo.split_off(depth);
            let next_body = entries.first().and_then(|entry| entry.next_body);
            let linked = entries.first().map(|entry| entry.linked.clone()).unwrap_or_default();
            let undo = Command::Batch {
                label: label.clone(),
                commands: entries.iter().rev().map(|e| e.undo.clone()).collect(),
            };
            let redo = Command::Batch { label: label.clone(), commands: entries.into_iter().map(|e| e.redo).collect() };
            self.undo.push(UndoEntry { label, undo, redo, next_body, linked });
            Ok(())
        })());
    }

    /// Reverts the commands recorded since the undo stack was `depth` deep and forgets
    /// them, leaving nothing to redo: for a group of commands that failed partway.
    pub fn abandon(&mut self, depth: usize) -> Result<(), CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"abandon", "depth":depth}));
        journal.finish({
            self.cleared_redo = None;
            self.revert_to(depth)
        })
    }

    /// Reverts the commands recorded since the undo stack was `depth` deep, as
    /// [`Self::abandon`] does, and puts back the redo stack the first of them cleared:
    /// for a command refused after it ran, which leaves the history as it found it. A
    /// redo stack cleared further down stays kept for a later withdraw to that depth.
    pub fn withdraw(&mut self, depth: usize) -> Result<(), CommandError> {
        let journal = self.journal_command(|| serde_json::json!({"op":"withdraw", "depth":depth}));
        journal.finish((|| {
            let steps_back = self.steps_back;
            self.revert_to(depth)?;
            self.steps_back = steps_back;
            match self.cleared_redo.take() {
                Some((at, redo)) if at == depth && self.redo.is_empty() => self.redo = redo,
                Some((at, redo)) if at < depth => self.cleared_redo = Some((at, redo)),
                _ => {}
            }
            Ok(())
        })())
    }

    fn revert_to(&mut self, depth: usize) -> Result<(), CommandError> {
        if self.undo.len() > depth {
            self.count_step_back();
        }
        while self.undo.len() > depth {
            let entry = self.undo.pop().expect("the stack is deeper than depth");
            self.apply(entry.undo, true)?;
            self.restore_links(entry.linked);
            self.next_body = entry.next_body.unwrap_or(self.next_body);
            self.log.push(format!("abandon {}", entry.label));
        }
        self.rebuild();
        Ok(())
    }

    /// Adds a line to the command log, such as who asked for the commands that follow.
    pub fn log_note(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
    }

    /// The label of the command undo would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    /// The label of the command redo would repeat.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }
    /// Whether the next undo or redo changes only a viewport annotation.
    pub fn annotation_history(&self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        stack.last().is_some_and(|entry| matches!(entry.redo, Command::SetAnnotationPlacement { .. }))
    }

    fn set_material_assignment(
        &mut self,
        body: Option<u32>,
        material: Option<Material>,
        default_appearance: Option<Appearance>,
        scope: ConfigScope,
    ) -> Result<Applied, CommandError> {
        if let Some(m) = &material {
            check_entry(m.problems())?;
        }
        if let Some(a) = &default_appearance {
            if material.as_ref().and_then(|m| m.default_appearance.as_ref()) != Some(&a.id) {
                return Err(CommandError::Invalid(format!("{} is not the material's default appearance", a.id)));
            }
            check_entry(a.problems())?;
        }
        let old = self.materials.clone();
        let label = match &material {
            Some(m) => format!("set material {}", m.name),
            None => "remove material".to_owned(),
        };
        let state = &mut self.materials;
        state.material.retain(|a| !(a.body == body && a.scope == scope));
        if let Some(m) = &material {
            state.material.push(MaterialAssignment { body, material: m.id.clone(), scope: scope.clone() });
            state.snapshots.put_material(m.clone());
            if let Some(a) = &default_appearance {
                state.snapshots.put_appearance(a.clone());
            }
        }
        state.prune();
        let command = match body {
            Some(body) => Command::SetBodyMaterial { body, material, default_appearance, scope },
            None => Command::SetMaterial { material, default_appearance, scope },
        };
        Ok(self.materials_changed(old, command, label))
    }

    /// What a command that changed only the materials state did: its inverse puts the
    /// old state back.
    fn materials_changed(&self, old: PartMaterials, redo: Command, label: String) -> Applied {
        Applied { inverse: Command::RestoreMaterials { state: Box::new(old) }, redo, created: None, label }
    }

    /// Puts appearances on the part, all of them or none. Returns its materials as they were.
    pub(crate) fn set_appearances(
        &mut self,
        colours: &[Colour],
        restoring_history: bool,
    ) -> Result<PartMaterials, CommandError> {
        for (target, appearance, _) in colours {
            if let AppearanceTarget::Feature { feature } = target {
                self.index(*feature)?;
            }
            if let AppearanceTarget::Body { body } = target
                && appearance.is_some()
                && !restoring_history
                && !self.live_bodies().iter().any(|(key, _)| key == body)
            {
                return Err(CommandError::Invalid(format!("Body {} is absent from this configuration", body + 1)));
            }
            if let Some(a) = appearance {
                check_entry(a.problems())?;
            }
        }
        let old = self.materials.clone();
        self.materials.assign(colours, false);
        Ok(old)
    }

    /// What a command that changed only the manufacturing information did: its inverse
    /// puts the old state back.
    fn pmi_changed(&self, old: crate::pmi::PartPmi, redo: Command, label: String) -> Applied {
        Applied { inverse: Command::RestorePmi { state: Box::new(old) }, redo, created: None, label }
    }

    fn index(&self, id: FeatureId) -> Result<usize, CommandError> {
        self.index_of(id).ok_or(CommandError::UnknownFeature(id))
    }

    /// Checks that every feature reads only features above it, in this order.
    /// A missing input is allowed: deleting a feature leaves its readers to report what
    /// broke (see [`crate::inputs`]).
    pub(crate) fn check_order(features: &[Feature]) -> Result<(), CommandError> {
        match crate::inputs::misordered(features) {
            Some((feature, dep)) => Err(CommandError::Order(feature, dep)),
            None => Ok(()),
        }
    }

    /// Checks that a terminal field is the only one and the last feature, so no CAD
    /// follows it.
    pub(crate) fn check_field_last(features: &[Feature]) -> Result<(), CommandError> {
        let Some(first) = features.iter().position(|f| f.kind.is_terminal_field()) else { return Ok(()) };
        if features.iter().filter(|f| f.kind.is_terminal_field()).count() > 1 {
            return Err(CommandError::LatticeNotLast);
        }
        if first + 1 < features.len() {
            let field = &features[first];
            return Err(match field.kind {
                FeatureKind::Gyroid(_) => CommandError::AfterGyroid(field.id),
                _ => CommandError::AfterLattice(field.id),
            });
        }
        Ok(())
    }

    /// Checks that the part has one set of sheet settings and one parting plane at most.
    pub(crate) fn check_one_of_each(features: &[Feature]) -> Result<(), CommandError> {
        if features.iter().filter(|f| matches!(f.kind, FeatureKind::BaseFlange(_))).count() > 1 {
            return Err(CommandError::Invalid(
                "This part already has a base flange, which sets the sheet for the whole part. Add edge flanges to it."
                    .into(),
            ));
        }
        if features.iter().filter(|f| matches!(f.kind, FeatureKind::Parting(_))).count() > 1 {
            return Err(CommandError::Invalid(
                "This part already has a parting plane, which sets the draft for the whole part. Edit that one.".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn check_kind(kind: &FeatureKind) -> Result<(), CommandError> {
        let sound = |problem: Option<String>| problem.map_or(Ok(()), |p| Err(CommandError::Invalid(p)));
        match kind {
            FeatureKind::Parting(p) => sound(p.problem()),
            FeatureKind::Rib(r) => sound(r.problem()),
            FeatureKind::Boss(b) => sound(b.problem()),
            FeatureKind::Lip(l) => sound(l.problem()),
            FeatureKind::Snap(s) => sound(s.problem()),
            FeatureKind::BaseFlange(b) => b.problem().map_or(Ok(()), |p| Err(CommandError::Invalid(p))),
            FeatureKind::EdgeFlange(e) => e.problem().map_or(Ok(()), |p| Err(CommandError::Invalid(p))),
            FeatureKind::ReferencePlane(crate::SketchPlane::Context { .. }) => Err(CommandError::Invalid(
                "a reference plane cannot take its plane from another component; sketch on that face while editing the part in its assembly".into(),
            )),
            FeatureKind::ReferencePlane(p) if !p.offset().is_finite() || p.offset().abs() > 100_000.0 => {
                Err(CommandError::Invalid("plane offset must be finite and within 100000 mm of zero".into()))
            }
            FeatureKind::Fillet(b) | FeatureKind::Chamfer(b) if !(b.size.is_finite() && b.size > 0.0) => {
                Err(CommandError::Invalid(format!("size must be positive, got {}", b.size)))
            }
            FeatureKind::Chamfer(b) if b.other_distance.is_some_and(|d| !d.is_finite() || d <= 0.0) => {
                Err(CommandError::Invalid("the second chamfer distance must be positive and finite".into()))
            }
            FeatureKind::Fillet(b) if matches!(b.fillet_style,
                soliddraft_kernel_api::FilletStyle::Variable { end_radius, .. } if !end_radius.is_finite() || end_radius <= 0.0
            ) => {
                Err(CommandError::Invalid("the end radius must be positive and finite".into()))
            }
            FeatureKind::Fillet(b) if matches!(b.fillet_style,
                soliddraft_kernel_api::FilletStyle::CurvatureContinuousSetback { setback, .. }
                    if !setback.is_finite() || setback <= 0.0
            ) => {
                Err(CommandError::Invalid("the setback must be positive and finite".into()))
            }
            FeatureKind::Fillet(b) if b.other_distance.is_some() => {
                Err(CommandError::Invalid("a fillet has no second distance".into()))
            }
            FeatureKind::Fillet(b) | FeatureKind::Chamfer(b) if b.edges.is_empty() => {
                Err(CommandError::Invalid("a fillet or chamfer needs at least one edge".into()))
            }
            FeatureKind::Thread(t) => t.thread.shaft_problem().map_or(Ok(()), |p| Err(CommandError::Invalid(p))),
            FeatureKind::Hole(h) if !(h.diameter.is_finite() && h.diameter > 0.0) => {
                Err(CommandError::Invalid(format!("hole diameter must be positive, got {}", h.diameter)))
            }
            FeatureKind::Hole(h) if h.sketch.is_none() && h.points.is_empty() => {
                Err(CommandError::Invalid("a hole needs at least one point".into()))
            }
            FeatureKind::Hole(h)
                if h.wizard.as_ref().is_some_and(|w| {
                    w.hole_type.is_slot() && w.slot_length.is_some_and(|l| !l.is_finite() || l <= 0.0)
                }) =>
            {
                Err(CommandError::Invalid("slot length must be positive and finite".into()))
            }
            FeatureKind::Pattern(p) => match p.layout {
                PatternSpec::Linear { count, second: Some(row), .. }
                    if count < 1 || row.count < 1 || count.saturating_mul(row.count) < 2 =>
                {
                    Err(CommandError::Invalid(format!(
                        "a pattern needs at least 2 copies, got {}",
                        count.saturating_mul(row.count)
                    )))
                }
                PatternSpec::Linear { count, second: None, .. } | PatternSpec::Circular { count, .. } if count < 2 => {
                    Err(CommandError::Invalid(format!("a pattern needs at least 2 copies, got {count}")))
                }
                PatternSpec::Linear { spacing, .. } if !(spacing.is_finite() && spacing > 0.0) => {
                    Err(CommandError::Invalid(format!("pattern spacing must be positive, got {spacing}")))
                }
                PatternSpec::Linear { second: Some(row), .. } if !(row.spacing.is_finite() && row.spacing > 0.0) => {
                    Err(CommandError::Invalid(format!("the spacing between rows must be positive, got {}", row.spacing)))
                }
                PatternSpec::Linear { count, second, .. } if count > 1000 || second.is_some_and(|r| r.count > 1000) => {
                    Err(CommandError::Invalid("a pattern takes at most 1000 copies along each direction".into()))
                }
                _ if p.skips([0, 0]) => Err(CommandError::Invalid("the original cannot be left out of its pattern".into())),
                _ => Ok(()),
            },
            FeatureKind::Offset(o) if !o.distance.is_finite() || o.distance == 0.0 => {
                Err(CommandError::Invalid("offset distance must be finite and nonzero".into()))
            }
            FeatureKind::Thicken(t) if t.faces.is_empty() => {
                Err(CommandError::Invalid("select at least one face to thicken".into()))
            }
            FeatureKind::Thicken(t) => t.thickness.check_thickness().map_err(|e| CommandError::Invalid(e.into())),
            FeatureKind::Wrap(w)
                if w.mode != soliddraft_kernel_api::WrapMode::Scribe && !(w.height.is_finite() && w.height > 0.0) =>
            {
                Err(CommandError::Invalid(format!("an emboss or a deboss needs a positive height, got {}", w.height)))
            }
            FeatureKind::Shell(s) => s.check_thickness().map_err(|e| CommandError::Invalid(e.into())),
            FeatureKind::Draft(d) if d.faces.is_empty() => {
                Err(CommandError::Invalid("a draft needs at least one face".into()))
            }
            FeatureKind::Draft(d) if !(d.angle.is_finite() && d.angle.abs() < 90.0 && d.angle != 0.0) => {
                Err(CommandError::Invalid(format!("draft angle must be between -90 and 90 and not 0, got {}", d.angle)))
            }
            FeatureKind::Lattice(l)
                if l.cell_size_mm.is_some_and(|v| !v.is_finite() || v <= 0.0)
                    || l.radius_mm.as_ref().is_some_and(|g| !finite(g) || g.endpoints().iter().any(|v| *v <= 0.0)) =>
            {
                Err(CommandError::Invalid("lattice cell size and density must be finite and positive".into()))
            }
            FeatureKind::Lattice(l) => {
                if let Some(why) = l.radius_mm.as_ref().and_then(|g| g.impossible()) {
                    Err(CommandError::Invalid(format!("graded density: {why}")))
                } else if !(l.accuracy_mm.is_finite()
                    && l.accuracy_mm > 0.0
                    && l.min_detail_mm.is_finite()
                    && l.min_detail_mm > 0.0)
                {
                    Err(CommandError::Invalid("lattice accuracy and minimum detail must be positive".into()))
                } else {
                    Ok(())
                }
            }
            FeatureKind::Gyroid(g) if !(g.period_mm.is_finite() && g.period_mm > 0.0) || !finite(&g.level) => {
                Err(CommandError::Invalid("gyroid period must be positive and its level finite".into()))
            }
            FeatureKind::Gyroid(g) => {
                if let Some(why) = g.level.impossible() {
                    Err(CommandError::Invalid(format!("graded level: {why}")))
                } else if !(g.accuracy_mm.is_finite()
                    && g.accuracy_mm > 0.0
                    && g.min_detail_mm.is_finite()
                    && g.min_detail_mm > 0.0)
                {
                    Err(CommandError::Invalid("gyroid accuracy and minimum detail must be positive".into()))
                } else {
                    Ok(())
                }
            }
            FeatureKind::Scan(s)
                if s.source.bytes.is_empty() || crate::sha256_hex(&s.source.bytes) != s.source.sha256 =>
            {
                Err(CommandError::Invalid("The saved scan does not match its original file.".into()))
            }
            FeatureKind::ImportStep(i) if i.source.is_empty() => {
                Err(CommandError::Invalid("the imported file is empty".into()))
            }
            FeatureKind::ImportStep(i) if !i.hash_matches() => {
                Err(CommandError::Invalid("the imported file does not match its sha256".into()))
            }
            FeatureKind::ImportStep(i) => i.kernel_decisions().map(drop).map_err(CommandError::Invalid),
            _ => Ok(()),
        }
    }

    /// Checks that every feature a new definition reads exists.
    fn check_inputs(&self, kind: &FeatureKind) -> Result<(), CommandError> {
        kind.dependencies().into_iter().try_for_each(|dep| self.index(dep).map(|_| ()))
    }

    /// The next free name for a kind: "Sketch1", "Sketch2", ...
    fn fresh_name(&self, base: &str) -> String {
        (1..)
            .map(|n| format!("{base}{n}"))
            .find(|name| {
                self.features.iter().all(|f| &f.name != name)
                    && (base != "Plane"
                        || [DatumPlane::Top, DatumPlane::Front, DatumPlane::Right].into_iter().all(|d| {
                            self.datum_name(d).trim().to_ascii_lowercase().trim_end_matches(" plane")
                                != name.to_ascii_lowercase().trim_end_matches(" plane")
                        }))
            })
            .unwrap()
    }

    fn insert(&mut self, feature: Feature, position: usize) -> Result<(), CommandError> {
        if position > self.features.len() {
            return Err(CommandError::Position(position));
        }
        if self.features.iter().any(|f| f.id == feature.id) {
            return Err(CommandError::Invalid(format!("feature {} already exists", feature.id)));
        }
        let mut next = self.features.clone();
        next.insert(position, feature.clone());
        Self::check_order(&next)?;
        Self::check_field_last(&next)?;
        Self::check_one_of_each(&next)?;
        self.next_id = self.next_id.max(feature.id.0 + 1);
        self.next_body = self.next_body.max(feature.body.saturating_add(1));
        self.features = next;
        self.touch(position);
        Ok(())
    }

    /// The features once the one at `i` was edited, with every input a formula drives following
    /// what it reads now. An edit of a driven input itself is refused: its formula would put
    /// the number back.
    fn follow_drivers(&self, edited: &[Feature], i: usize) -> Result<Vec<Feature>, CommandError> {
        let resolved = self.values().clone().validate(edited).map_err(CommandError::Invalid)?;
        let stored = |features: &[Feature], input| crate::params::read(features, input).map(|(value, _)| value);
        let overruled = self.values().drivers().any(|(input, _)| {
            input.feature() == edited[i].id
                && stored(edited, input) != stored(&self.features, input)
                && stored(edited, input) != stored(&resolved, input)
        });
        if overruled {
            return Err(CommandError::Invalid("edit the driving value instead of its driven input".into()));
        }
        Ok(resolved)
    }

    fn check_drivers(&self, features: &[Feature]) -> Result<(), CommandError> {
        let resolved = self.values().clone().validate(features).map_err(CommandError::Invalid)?;
        if resolved != features {
            return Err(CommandError::Invalid("edit the driving value instead of its driven input".into()));
        }
        Ok(())
    }

    /// The values and configurations once sketch `feature`'s removed driving dimensions
    /// let go of their drives and names, or `None` when nothing referred to them.
    fn forget_dimensions(
        &self,
        feature: FeatureId,
        features: &[Feature],
    ) -> Result<Option<(crate::values::Values, crate::configs::Configurations)>, CommandError> {
        if !matches!(features.iter().find(|f| f.id == feature).map(|f| &f.kind), Some(FeatureKind::Sketch(_))) {
            return Ok(None);
        }
        let mut values = self.values.clone();
        let lost = values.forget_dimensions(feature, features).map_err(CommandError::Invalid)?;
        if lost.is_empty() {
            return Ok(None);
        }
        let names: Vec<String> = lost.into_iter().filter_map(|(_, name)| name).collect();
        let mut configurations = self.configurations.clone();
        configurations.forget_names(&names).map_err(CommandError::Invalid)?;
        configurations.validate(&mut values, features).map_err(CommandError::Invalid)?;
        Ok(Some((values, configurations)))
    }

    fn apply_values(&mut self, command: Command) -> Result<Applied, CommandError> {
        let old = Command::RestoreValues { state: self.values.clone(), features: self.features.clone() };
        let mut state = self.values.clone();
        let mut features = self.features.clone();
        let label = match &command {
            Command::Track { name, source, check } => {
                self.track_request(&mut state, name, source, check.as_deref()).map_err(CommandError::Invalid)?
            }
            Command::SetValue { name, expression } => {
                state.set(name, expression, &features).map_err(CommandError::Invalid)?;
                format!("set value {name}")
            }
            Command::Drive { input, expression } => {
                state.drive(input.clone(), expression, &features).map_err(CommandError::Invalid)?;
                "drive input".into()
            }
            Command::RenameValue { name, to } => {
                state.rename(name, to, &features, std::iter::empty()).map_err(CommandError::Invalid)?;
                format!("rename value {name}")
            }
            Command::SetValueCell { configuration, name, expression } => {
                if configuration != crate::configs::DEFAULT_ROW {
                    return Err(CommandError::Invalid(format!("unknown configuration {configuration}")));
                }
                state.set_default_cell(name, expression.as_deref(), &mut features).map_err(CommandError::Invalid)?;
                format!("set value {name}")
            }
            Command::RemoveValue { name } => {
                state.remove(name).map_err(CommandError::Invalid)?;
                format!("delete value {name}")
            }
            Command::RestoreValues { state: restored, features: restored_features } => {
                state = restored.clone();
                features = restored_features.clone();
                "restore values".into()
            }
            _ => unreachable!(),
        };
        if features.len() != self.features.len()
            || features.iter().zip(&self.features).any(|(a, b)| {
                a.id != b.id
                    || a.body != b.body
                    || a.name != b.name
                    || a.suppressed != b.suppressed
                    || a.via_assistant != b.via_assistant
                    || !a.kind.same_stage(&b.kind)
            })
        {
            return Err(CommandError::Invalid("a value command cannot replace the feature tree".into()));
        }
        features = state.validate(&features).map_err(CommandError::Invalid)?;
        for f in &features {
            Self::check_kind(&f.kind)?;
        }
        Self::check_order(&features)?;
        Self::check_field_last(&features)?;
        let first = self.features.iter().zip(&features).position(|(a, b)| a.kind != b.kind);
        if let Command::RenameValue { name, to } = &command
            && let Some(proof) = self.observations.remove(name)
        {
            self.observations.insert(to.clone(), proof);
        }
        self.values = state;
        self.features = features;
        if let Some(i) = first {
            self.touch(i);
        }
        Ok(Applied { inverse: old, redo: command, created: None, label })
    }

    pub(crate) fn apply(&mut self, command: Command, restoring_history: bool) -> Result<Applied, CommandError> {
        if matches!(command, Command::SetAnnotationPlacement { .. }) {
            return self.apply_inner(command, restoring_history);
        }
        if crate::configs::handles(&command, !self.configurations.is_empty()) {
            return self.apply_configuration(command);
        }
        let whole = matches!(command, Command::Batch { .. } | Command::SetContents { .. } | Command::SetScript { .. });
        let capture = !self.configurations.is_empty() && !whole;
        let before =
            capture.then(|| (Box::new(self.configurations.clone()), self.values.clone(), self.features.clone()));
        let properties = self.properties.clone();
        let mut applied = self.apply_inner(command, restoring_history)?;
        if let Some((state, values, features)) = before
            && self.configurations.capture_edits(&features, &self.features)
        {
            applied.inverse = Command::Batch {
                label: applied.label.clone(),
                commands: vec![applied.inverse, Command::RestoreConfigurations { state, values, features, properties }],
            };
        }
        Ok(applied)
    }

    fn edit_feature_definition(
        &mut self,
        id: FeatureId,
        mut kind: FeatureKind,
        restoring: bool,
    ) -> Result<Applied, CommandError> {
        if !restoring
            && let (Some(FeatureKind::ImportStep(old)), FeatureKind::ImportStep(new)) =
                (self.feature(id).map(|f| &f.kind), &mut kind)
        {
            new.source_bound_names = old.source_bound_names || old.sha256 != new.sha256 || old.format != new.format;
        }
        // One cage taking another's place never gives a number out again.
        if !restoring
            && let (Some(FeatureKind::Form(old)), FeatureKind::Form(new)) =
                (self.feature(id).map(|f| &f.kind), &mut kind)
        {
            let taken = new.cage.clone().in_place_of(&old.cage);
            new.cage = taken.map_err(|refusal| CommandError::Invalid(refusal.to_string()))?;
        }
        Self::check_kind(&kind)?;
        if !restoring {
            self.check_inputs(&kind)?;
        }
        let i = self.index(id)?;
        let mut next = self.features.clone();
        let old = std::mem::replace(&mut next[i].kind, kind.clone());
        if !old.same_stage(&kind) {
            return Err(CommandError::Invalid("a feature cannot change into or out of a terminal field".into()));
        }
        Self::check_order(&next)?;
        let forgot = self.forget_dimensions(id, &next)?;
        let before = (self.values.clone(), self.configurations.clone());
        if let Some((values, configurations)) = forgot.clone() {
            (self.values, self.configurations) = (values, configurations);
        }
        // Restoring the old definition puts back what follows from it the same way.
        let next = match self.follow_drivers(&next, i) {
            Ok(next) => next,
            Err(error) => {
                (self.values, self.configurations) = before;
                return Err(error);
            }
        };
        let first = next.iter().zip(&self.features).position(|(new, old)| new.kind != old.kind).unwrap_or(i);
        let label = format!("edit {}", next[i].name);
        // Letting go of a value's drive is undone with the values; a configured part's
        // undo restores them with its configurations.
        let inverse = if forgot.is_some() && self.configurations.is_empty() {
            Command::RestoreValues { state: before.0, features: self.features.clone() }
        } else {
            Command::RestoreFeatureKind { id, kind: old }
        };
        self.features = next;
        self.touch(first.min(i));
        Ok(Applied {
            inverse,
            redo: if restoring { Command::RestoreFeatureKind { id, kind } } else { Command::EditFeature { id, kind } },
            created: None,
            label,
        })
    }

    fn apply_inner(&mut self, command: Command, restoring_history: bool) -> Result<Applied, CommandError> {
        match command {
            Command::SetAnnotationPlacement { key, position } => {
                if position.is_some_and(|p| p.iter().any(|v| !v.is_finite())) {
                    return Err(CommandError::Invalid("annotation position must be finite".into()));
                }
                let old = match position {
                    Some(p) => self.view.annotations.insert(key, p),
                    None => self.view.annotations.remove(&key),
                };
                Ok(Applied {
                    inverse: Command::SetAnnotationPlacement { key, position: old },
                    redo: Command::SetAnnotationPlacement { key, position },
                    created: None,
                    label: "Move dimension".into(),
                })
            }
            command @ (Command::AddConfiguration { .. }
            | Command::SetConfigurationValue { .. }
            | Command::ActivateConfiguration { .. }
            | Command::EditParameters { .. }
            | Command::SetConfigurationGrid { .. }
            | Command::RestoreConfigurations { .. }) => self.apply_configuration(command),
            command @ (Command::SetScript { .. } | Command::SetContents { .. }) => self.apply_script(command),
            command @ (Command::Track { .. }
            | Command::SetValue { .. }
            | Command::Drive { .. }
            | Command::RenameValue { .. }
            | Command::SetValueCell { .. }
            | Command::RemoveValue { .. }
            | Command::RestoreValues { .. }) => self.apply_values(command),
            Command::AddFeature { kind, name, position, via_assistant } => {
                Self::check_kind(&kind)?;
                self.check_inputs(&kind)?;
                let position = position.unwrap_or_else(|| self.active_count());
                let name = name.unwrap_or_else(|| self.fresh_name(kind.base_name()));
                let feature = Feature { body: 0, id: self.give_id(), name, kind, suppressed: false, via_assistant };
                let id = feature.id;
                let label = format!("add {}", feature.name);
                self.insert(feature.clone(), position)?;
                Ok(Applied {
                    inverse: Command::DeleteFeature { id },
                    redo: Command::InsertFeature { feature, position },
                    created: Some(id),
                    label,
                })
            }
            Command::AddFeatureInBody { body, kind, via_assistant, position } => {
                Self::check_kind(&kind)?;
                self.check_inputs(&kind)?;
                let position = position.unwrap_or_else(|| self.active_count());
                let feature = Feature {
                    body,
                    id: self.give_id(),
                    name: self.fresh_name(kind.base_name()),
                    kind,
                    suppressed: false,
                    via_assistant,
                };
                self.apply_inner(Command::InsertFeature { feature, position }, restoring_history)
            }
            Command::InsertFeature { feature, position } => {
                Self::check_kind(&feature.kind)?;
                let id = feature.id;
                let label = format!("insert {}", feature.name);
                self.insert(feature.clone(), position)?;
                Ok(Applied {
                    inverse: Command::DeleteFeature { id },
                    redo: Command::InsertFeature { feature, position },
                    created: Some(id),
                    label,
                })
            }
            Command::EditFeature { id, kind } => self.edit_feature_definition(id, kind, false),
            Command::RestoreFeatureKind { id, kind } => self.edit_feature_definition(id, kind, true),
            Command::SetSketchDimension { id, constraint, value } => {
                let i = self.index(id)?;
                let FeatureKind::Sketch(old) = &self.features[i].kind else {
                    return Err(CommandError::WrongKind(id, "sketch"));
                };
                let mut sketch = old.clone();
                let target =
                    sketch.sketch.constraint_mut(constraint).filter(|c| c.value().is_some()).ok_or_else(|| {
                        CommandError::Sketch(format!("{constraint} is not a dimension of this sketch"))
                    })?;
                target.set_value(value);
                soliddraft_sketch::solve::solve(&mut sketch.sketch, None, true);
                let status: SolveStatus = sketch.sketch.status.clone();
                if let SolveStatus::Failed(error) = &status {
                    return Err(CommandError::Sketch(error.clone()));
                }
                let old = self.features[i].kind.clone();
                let kind = FeatureKind::Sketch(sketch);
                let mut next = self.features.clone();
                next[i].kind = kind.clone();
                let next = self.follow_drivers(&next, i)?;
                let first = next.iter().zip(&self.features).position(|(new, old)| new.kind != old.kind).unwrap_or(i);
                let label = format!("set {} {constraint} to {value}", self.features[i].name);
                self.features = next;
                self.last_solve = Some(status);
                self.touch(first.min(i));
                Ok(Applied {
                    inverse: Command::RestoreFeatureKind { id, kind: old },
                    redo: Command::EditFeature { id, kind },
                    created: None,
                    label,
                })
            }
            Command::RenameFeature { id, name } => {
                if name.trim().is_empty() {
                    return Err(CommandError::Invalid("a feature name cannot be empty".into()));
                }
                let i = self.index(id)?;
                if self.features[i].kind.is_plane() {
                    let key = name.trim().to_ascii_lowercase();
                    let key = key.trim_end_matches(" plane");
                    if [DatumPlane::Top, DatumPlane::Front, DatumPlane::Right].into_iter().any(|d| {
                        [self.datum_name(d), d.label()]
                            .iter()
                            .any(|n| n.trim().to_ascii_lowercase().trim_end_matches(" plane") == key)
                    }) || self.features.iter().any(|f| f.id != id && f.name.trim().eq_ignore_ascii_case(name.trim()))
                    {
                        return Err(CommandError::Invalid(format!("another plane is already named {name}")));
                    }
                }
                let old = std::mem::replace(&mut self.features[i].name, name.clone());
                self.refresh_names();
                Ok(Applied {
                    inverse: Command::RenameFeature { id, name: old.clone() },
                    redo: Command::RenameFeature { id, name: name.clone() },
                    created: None,
                    label: format!("rename {old} to {name}"),
                })
            }
            Command::RenameDatumPlane { datum, name } => {
                let name = name.trim().to_owned();
                let old = self.rename_datum(datum, &name)?;
                Ok(Applied {
                    inverse: Command::RenameDatumPlane { datum, name: old.clone() },
                    redo: Command::RenameDatumPlane { datum, name: name.clone() },
                    created: None,
                    label: format!("rename {old} to {name}"),
                })
            }
            Command::DeleteFeature { id } => {
                let i = self.index(id)?;
                let mut next = self.features.clone();
                next.remove(i);
                self.check_drivers(&next)?;
                let feature = self.features.remove(i);
                let label = format!("delete {}", feature.name);
                let mut inverse = Command::InsertFeature { feature, position: i };
                if self.held_rollback == Some(Some(id)) {
                    self.held_rollback = Some(self.features.get(i).map(|f| f.id));
                }
                if self.rollback == Some(id) {
                    // The bar stays where it was: above the feature that followed.
                    self.rollback = self.features.get(i).map(|f| f.id);
                    inverse = Command::Batch {
                        label: label.clone(),
                        commands: vec![inverse, Command::RollTo { before: Some(id) }],
                    };
                }
                self.touch(i);
                Ok(Applied { inverse, redo: Command::DeleteFeature { id }, created: None, label })
            }
            Command::MoveFeature { id, position } => {
                let from = self.index(id)?;
                if position >= self.features.len() {
                    return Err(CommandError::Position(position));
                }
                let mut next = self.features.clone();
                let f = next.remove(from);
                let label = format!("move {} to position {}", f.name, position + 1);
                next.insert(position, f);
                Self::check_order(&next)?;
                Self::check_field_last(&next)?;
                self.features = next;
                self.touch(from.min(position));
                Ok(Applied {
                    inverse: Command::MoveFeature { id, position: from },
                    redo: Command::MoveFeature { id, position },
                    created: None,
                    label,
                })
            }
            Command::SetSuppressed { id, suppressed } => {
                let i = self.index(id)?;
                let old = std::mem::replace(&mut self.features[i].suppressed, suppressed);
                let label = format!("{} {}", if suppressed { "suppress" } else { "unsuppress" }, self.features[i].name);
                if old != suppressed {
                    self.touch(i);
                }
                Ok(Applied {
                    inverse: Command::SetSuppressed { id, suppressed: old },
                    redo: Command::SetSuppressed { id, suppressed },
                    created: None,
                    label,
                })
            }
            Command::MoveToBody { id, body } => {
                let i = self.index(id)?;
                if body > self.next_body {
                    return Err(CommandError::Invalid(format!("there is no body {}", body.saturating_add(1))));
                }
                let old = std::mem::replace(&mut self.features[i].body, body);
                self.next_body = self.next_body.max(body.saturating_add(1));
                let label = format!("move {} to body {}", self.features[i].name, body.saturating_add(1));
                if old != body {
                    self.touch(i);
                }
                Ok(Applied {
                    inverse: Command::MoveToBody { id, body: old },
                    redo: Command::MoveToBody { id, body },
                    created: None,
                    label,
                })
            }
            Command::RollTo { before } => {
                if let Some(id) = before {
                    self.index(id)?;
                }
                let old = self.rollback;
                let (a, b) =
                    (self.active_count(), before.and_then(|id| self.index_of(id)).unwrap_or(self.features.len()));
                self.rollback = before;
                if self.held_rollback.is_some() {
                    // Rolled for good during a view: the file records the new bar.
                    self.held_rollback = Some(before);
                }
                self.touch(a.min(b));
                let label = match before.and_then(|id| self.feature(id)) {
                    Some(f) => format!("roll back to before {}", f.name),
                    None => "roll forward to the end".to_string(),
                };
                Ok(Applied {
                    inverse: Command::RollTo { before: old },
                    redo: Command::RollTo { before },
                    created: None,
                    label,
                })
            }
            Command::SetMaterial { material, default_appearance, scope } => {
                self.set_material_assignment(None, material, default_appearance, scope)
            }
            Command::SetBodyMaterial { body, material, default_appearance, scope } => {
                // A body that was there when it was said may be one that is still to be built.
                if material.is_some() && !restoring_history && !self.live_bodies().iter().any(|(key, _)| *key == body) {
                    return Err(CommandError::Invalid(format!("Body {} is absent from this configuration", body + 1)));
                }
                self.set_material_assignment(Some(body), material, default_appearance, scope)
            }
            Command::SetAppearance { target, appearance, scope } => {
                let old = self.set_appearances(&[(&target, appearance.as_ref(), &scope)], restoring_history)?;
                let place = match &target {
                    AppearanceTarget::Part => "the part".to_owned(),
                    AppearanceTarget::Body { body } => format!("Body {}", body + 1),
                    AppearanceTarget::Feature { feature } => {
                        self.feature(*feature).map(|f| f.name.clone()).unwrap_or_else(|| feature.to_string())
                    }
                    AppearanceTarget::Face { face } if !face.label.is_empty() => face.label.clone(),
                    AppearanceTarget::Face { face } => format!("a face of {}", face.feature),
                };
                let label = match &appearance {
                    Some(a) => format!("set appearance {} on {place}", a.name),
                    None => format!("remove appearance from {place}"),
                };
                Ok(self.materials_changed(old, Command::SetAppearance { target, appearance, scope }, label))
            }
            Command::SetDisplayStates { states } => {
                let old = self.materials.clone();
                let mut next = old.clone();
                next.display_states = (*states).clone();
                next.check().map_err(CommandError::Invalid)?;
                self.materials = next;
                Ok(self.materials_changed(old, Command::SetDisplayStates { states }, "Change display state".into()))
            }
            Command::UpdateCopies { materials, appearances } => {
                let old = self.materials.clone();
                let state = &mut self.materials;
                for m in &materials {
                    if state.snapshots.material(&m.id).is_none() {
                        return Err(CommandError::Invalid(format!("the part does not use the material {}", m.id)));
                    }
                    check_entry(m.problems())?;
                }
                for a in &appearances {
                    if state.snapshots.appearance(&a.id).is_none() {
                        return Err(CommandError::Invalid(format!("the part does not use the appearance {}", a.id)));
                    }
                    check_entry(a.problems())?;
                }
                for m in &materials {
                    state.snapshots.put_material(m.clone());
                }
                for a in &appearances {
                    state.snapshots.put_appearance(a.clone());
                }
                let label = "update material and appearance copies".to_owned();
                Ok(self.materials_changed(old, Command::UpdateCopies { materials, appearances }, label))
            }
            Command::RestoreMaterials { state } => {
                state.check().map_err(CommandError::Invalid)?;
                let old = std::mem::replace(&mut self.materials, *state.clone());
                let label = "restore materials".to_owned();
                Ok(self.materials_changed(old, Command::RestoreMaterials { state }, label))
            }
            Command::PutPmiItem { item, replaces } => {
                use soliddraft_kernel_api::pmi::PmiKind;
                if !restoring_history
                    && self.pmi.item(&item.id).is_none()
                    && let Some(view) = self.pmi_view_naming(&item.id)
                {
                    return Err(CommandError::Invalid(format!("The saved view `{view}` still names `{}`.", item.id)));
                }
                if let Some(old) = &replaces
                    && self.pmi.item(old).is_none()
                {
                    return Err(CommandError::Invalid(format!("The part has no item called {old}.")));
                }
                if let Some(decl) = replaces.as_deref().and_then(|id| self.pmi.item(id))
                    && let PmiKind::Datum { letter, .. } = &decl.kind
                    && !matches!(item.kind, PmiKind::Datum { .. })
                    && let Some(user) = self.pmi.users_of_datum(letter).first()
                {
                    return Err(CommandError::Invalid(format!("Datum {letter} is used by {user}.")));
                }
                if let Some(problem) = self.pmi.problem_with(&item, replaces.as_deref()) {
                    if matches!(item.kind, PmiKind::DatumTarget(_) | PmiKind::PositionControl(_)) {
                        return Err(CommandError::Invalid(format!("{}: {problem}", item.id)));
                    }
                    return Err(CommandError::Invalid(problem));
                }
                let old = self.pmi.clone();
                let label = match &replaces {
                    Some(_) => format!("edit {}", item.id),
                    None => format!("add {}", item.id),
                };
                match replaces.as_deref().and_then(|name| self.pmi.items.iter().position(|i| i.id == name)) {
                    Some(at) => {
                        let before = std::mem::replace(&mut self.pmi.items[at], (*item).clone());
                        // A renamed datum keeps the tolerances that refer to it.
                        if let (PmiKind::Datum { letter: was, .. }, PmiKind::Datum { letter: now, .. }) =
                            (&before.kind, &item.kind)
                            && was != now
                        {
                            for other in &mut self.pmi.items {
                                let rename = |datum: &mut soliddraft_kernel_api::pmi::DatumRef| {
                                    if datum.letter == *was {
                                        datum.letter.clone_from(now);
                                    } else if datum.letters().any(|letter| letter == was) {
                                        datum.letter = datum
                                            .letters()
                                            .map(|letter| if letter == was { now.as_str() } else { letter })
                                            .collect::<Vec<_>>()
                                            .join("-");
                                    }
                                };
                                match &mut other.kind {
                                    PmiKind::DatumTarget(target) if target.datum == *was => {
                                        target.datum.clone_from(now)
                                    }
                                    PmiKind::PositionControl(control) => {
                                        control
                                            .frame
                                            .segments_mut()
                                            .flat_map(|segment| &mut segment.datums)
                                            .for_each(rename);
                                    }
                                    PmiKind::Gdt { datums, .. } => datums.iter_mut().for_each(rename),
                                    _ => {}
                                }
                            }
                        }
                    }
                    None => self.pmi.items.push((*item).clone()),
                }
                let affected_datum = match &item.kind {
                    PmiKind::Datum { letter, .. } => Some(letter.as_str()),
                    PmiKind::DatumTarget(target) => Some(target.datum.as_str()),
                    _ => None,
                };
                let checked = self
                    .pmi
                    .items
                    .iter()
                    .filter(|other| {
                        other.id == item.id || affected_datum.is_some_and(|letter| other.references_datum(letter))
                    })
                    .find_map(|other| {
                        self.check_pmi_edit(&self.pmi, other).err().map(|problem| (other.id.clone(), problem))
                    });
                if let Some((id, problem)) = checked {
                    self.pmi = old;
                    return Err(CommandError::Invalid(format!("{id}: {problem}")));
                }
                Ok(self.pmi_changed(old, Command::PutPmiItem { item, replaces }, label))
            }
            Command::RemovePmiItem { id } => {
                use soliddraft_kernel_api::pmi::PmiKind;
                let Some(at) = self.pmi.items.iter().position(|item| item.id == id) else {
                    return Err(CommandError::Invalid(format!("The part has no item called {id}.")));
                };
                if let PmiKind::Datum { letter, .. } = &self.pmi.items[at].kind {
                    let users = self.pmi.users_of_datum(letter);
                    if let Some(first) = users.first() {
                        return Err(CommandError::Invalid(format!(
                            "Datum {letter} is used by {first}. Remove or change that item first."
                        )));
                    }
                }
                let old = self.pmi.clone();
                self.pmi.items.remove(at);
                let label = format!("remove {id}");
                Ok(self.pmi_changed(old, Command::RemovePmiItem { id }, label))
            }
            Command::SetPartNotes { notes } => {
                let blank = |text: &String| text.trim().is_empty();
                if notes.general_tolerance.as_ref().is_some_and(blank)
                    || notes.material.as_ref().is_some_and(blank)
                    || notes.notes.iter().any(blank)
                {
                    return Err(CommandError::Invalid("A note cannot be empty.".into()));
                }
                let old = self.pmi.clone();
                self.pmi.part = notes.clone();
                Ok(self.pmi_changed(old, Command::SetPartNotes { notes }, "part notes".to_owned()))
            }
            Command::RestorePmi { state } => {
                let old = std::mem::replace(&mut self.pmi, *state.clone());
                Ok(self.pmi_changed(old, Command::RestorePmi { state }, "restore manufacturing information".to_owned()))
            }
            Command::Batch { label, commands } => {
                let dirty = self.dirty;
                let mut created = None;
                let (mut inverses, mut redone): (Vec<Command>, Vec<Command>) = (Vec::new(), Vec::new());
                for mut run in runs(commands) {
                    let applied = if run.len() > 1 {
                        let colours: Vec<_> = run.iter().filter_map(colour).collect();
                        self.set_appearances(&colours, restoring_history)
                            .map(|old| (Command::RestoreMaterials { state: Box::new(old) }, run))
                    } else {
                        self.apply(run.remove(0), restoring_history).map(|applied| {
                            created = applied.created.or(created);
                            (applied.inverse, vec![applied.redo])
                        })
                    };
                    match applied {
                        Ok((inverse, redo)) => {
                            inverses.push(inverse);
                            redone.extend(redo);
                        }
                        Err(e) => {
                            for inverse in inverses.into_iter().rev() {
                                self.apply(inverse, true).expect("the inverse of an applied command applies");
                            }
                            self.dirty = dirty;
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                let redo = Command::Batch { label: label.clone(), commands: redone };
                let inverse = Command::Batch { label: label.clone(), commands: inverses };
                Ok(Applied { inverse, redo, created, label })
            }
        }
    }
}

/// Refuses a material or appearance with values out of range.
/// Every number a field grade is built from is finite.
fn finite(grade: &crate::FieldGrade) -> bool {
    grade.values().iter().all(|v| v.is_finite())
}

/// The appearance a command puts somewhere, for one that does only that.
pub(crate) fn colour(command: &Command) -> Option<Colour<'_>> {
    match command {
        Command::SetAppearance { target, appearance, scope } => Some((target, appearance.as_ref(), scope)),
        _ => None,
    }
}

/// The commands of a batch, those that put appearances on in a row together. A mesh can have a
/// colour for each of its faces. They are one change with one way back, not each a change to all
/// of those before it.
pub(crate) fn runs(commands: Vec<Command>) -> Vec<Vec<Command>> {
    let mut runs: Vec<Vec<Command>> = Vec::new();
    for command in commands {
        match runs.last_mut() {
            Some(run) if colour(&run[0]).is_some() && colour(&command).is_some() => run.push(command),
            _ => runs.push(vec![command]),
        }
    }
    runs
}

fn check_entry(problems: Vec<soliddraft_materials::Problem>) -> Result<(), CommandError> {
    match problems.first() {
        Some(p) => Err(CommandError::Invalid(p.to_string())),
        None => Ok(()),
    }
}

impl Document {
    /// Runs the canonical part commands accepted by MCP and journal replay.
    pub fn run_journal_command(&mut self, input: serde_json::Value) -> Result<(), String> {
        let parse = |key: &str| input.get(key).cloned().ok_or_else(|| format!("missing {key}"));
        match input["op"].as_str().unwrap_or_default() {
            "execute" => self
                .execute(serde_json::from_value(parse("command")?).map_err(|e| e.to_string())?)
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "execute_deferred" => self
                .execute_deferred(serde_json::from_value(parse("command")?).map_err(|e| e.to_string())?)
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "undo_deferred" => self.undo_deferred().map(|_| ()).map_err(|e| e.to_string()),
            "redo_deferred" => self.redo_deferred().map(|_| ()).map_err(|e| e.to_string()),
            "rebuild" => {
                self.rebuild();
                Ok(())
            }
            "undo" => self.undo().map(|_| ()).map_err(|e| e.to_string()),
            "redo" => self.redo().map(|_| ()).map_err(|e| e.to_string()),
            "rollback" => {
                self.set_rollback(serde_json::from_value(parse("before")?).map_err(|e| e.to_string())?);
                Ok(())
            }
            "withdraw" => {
                self.withdraw(input["depth"].as_u64().ok_or("missing depth")? as usize).map_err(|e| e.to_string())
            }
            "hold_rollback" => {
                self.hold_rollback();
                Ok(())
            }
            "release_rollback" => {
                self.release_rollback();
                Ok(())
            }
            "restart_bodies" => {
                self.restart_bodies();
                Ok(())
            }
            "keep_scan_deviation" => self.keep_scan_deviation(
                serde_json::from_value(parse("id")?).map_err(|e| e.to_string())?,
                serde_json::from_value(parse("deviation")?).map_err(|e| e.to_string())?,
            ),
            "settings" => self.set_settings(serde_json::from_value(parse("settings")?).map_err(|e| e.to_string())?),
            "group_undo" => {
                self.group_undo(
                    input["depth"].as_u64().ok_or("missing depth")? as usize,
                    input["label"].as_str().ok_or("missing label")?,
                );
                Ok(())
            }
            "settle" => {
                let depth = input["depth"].as_u64().ok_or("missing depth")? as usize;
                let outcome = serde_json::from_value(parse("outcome")?).map_err(|e| e.to_string())?;
                self.settle(depth, outcome).map(|_| ()).map_err(|e| e.to_string())
            }
            "abandon" => {
                self.abandon(input["depth"].as_u64().ok_or("missing depth")? as usize).map_err(|e| e.to_string())
            }
            _ => Err("unknown part journal command".into()),
        }
    }

    /// Registers this part for a drawing command that reads it.
    pub fn journal_key(&self) -> Option<u64> {
        if let Some(id) = &self.journal {
            soliddraft_document::journal::register(id, "part", || self.journal_state());
            Some(id.key())
        } else {
            None
        }
    }

    /// Registers the starting part once and records an application command before it runs.
    /// Scratch forks do not journal speculative edits.
    pub fn journal_command(
        &self,
        command: impl FnOnce() -> serde_json::Value,
    ) -> soliddraft_document::journal::CommandGuard {
        use soliddraft_document::journal;
        if let Some(id) = &self.journal {
            journal::register(id, "part", || self.journal_state());
            journal::begin(id, command)
        } else {
            journal::disabled()
        }
    }
}
