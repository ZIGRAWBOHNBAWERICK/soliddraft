//! Editing a dimension where the viewport shows it. A double-click on a solid or on its
//! feature's tree row shows the dimensions that build it; a double-click on any of them, a
//! sketch's or a feature's own, opens that value in the bar's number box, and Enter rebuilds
//! as one undo step. Escape, or a click elsewhere, leaves the part as it was.
//!
//! The value is the one the part's parameter table holds for that dimension, so a formula or
//! a shared value works here as it does there. The typed text stays here until it reads as
//! a value, so a refused one never reaches the document.

use crate::document::{EndKind, FeatureId, FeatureKind, FeatureStatus, ProfileKind, Selection, fmt_mm};
use crate::state::{AppAction, AppState, NoteKind};
use crate::viewport::dimensions::DimensionTarget;
use soliddraft_model::params::Parameter;
use soliddraft_model::values::Input;
use soliddraft_model::view::{AnnotationKey, AnnotationValue};

use crate::document::Command;

/// The lengths the side panel's fields take, in millimetres.
const SMALLEST: f64 = 0.01;
const LARGEST: f64 = 100_000.0;

/// One value of a feature. The feature's id alone cannot say which: a built-in profile's
/// sizes and the depth all belong to the same extrude.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeatureField {
    Width,
    Height,
    Diameter,
    Depth,
}

impl FeatureField {
    /// The extrusion field a table value is, if it is one.
    fn of(input: &Input) -> Option<FeatureField> {
        match input {
            Input::Depth { .. } => Some(FeatureField::Depth),
            Input::Parameter { parameter: Parameter::Width, .. } => Some(FeatureField::Width),
            Input::Parameter { parameter: Parameter::Height, .. } => Some(FeatureField::Height),
            Input::Parameter { parameter: Parameter::Diameter, .. } => Some(FeatureField::Diameter),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FeatureField::Width => "Width",
            FeatureField::Height => "Height",
            FeatureField::Diameter => "Diameter",
            FeatureField::Depth => "Depth",
        }
    }

    /// The field's value in `kind`, when `kind` drives it.
    pub fn get(self, kind: &FeatureKind) -> Option<f64> {
        let FeatureKind::Extrude(p) = kind else { return None };
        match (self, p.profile, p.sketch) {
            (FeatureField::Depth, _, _) => (p.end == EndKind::Blind).then_some(p.depth),
            (FeatureField::Width, ProfileKind::Rectangle { width, .. }, None) => Some(width),
            (FeatureField::Height, ProfileKind::Rectangle { height, .. }, None) => Some(height),
            (FeatureField::Diameter, ProfileKind::Circle { diameter }, None) => Some(diameter),
            _ => None,
        }
    }

    /// `kind` with the field set to `value`.
    pub fn with(self, kind: &FeatureKind, value: f64) -> FeatureKind {
        let mut kind = kind.clone();
        if let FeatureKind::Extrude(p) = &mut kind {
            match (self, &mut p.profile) {
                (FeatureField::Depth, _) => p.depth = value,
                (FeatureField::Width, ProfileKind::Rectangle { width, .. }) => *width = value,
                (FeatureField::Height, ProfileKind::Rectangle { height, .. }) => *height = value,
                (FeatureField::Diameter, ProfileKind::Circle { diameter }) => *diameter = value,
                _ => {}
            }
        }
        kind
    }
}

/// The values a painted dimension stands for, as the parameter table names them: the one it
/// shows, or two for a head's diameter and depth. `field` is a built-in profile's size or an
/// extrusion's depth. None for one the table does not hold, which its own editor changes.
pub fn inputs(key: AnnotationKey, field: Option<FeatureField>) -> Vec<Input> {
    let feature = key.feature;
    let of = |parameter| Input::Parameter { feature, parameter };
    match field {
        Some(FeatureField::Width) => return vec![of(Parameter::Width)],
        Some(FeatureField::Height) => return vec![of(Parameter::Height)],
        Some(FeatureField::Diameter) => return vec![of(Parameter::Diameter)],
        Some(FeatureField::Depth) | None => {}
    }
    match key.value {
        AnnotationValue::Sketch(constraint) => vec![Input::Dimension { feature, constraint }],
        AnnotationValue::Depth => vec![Input::Depth { feature }, of(Parameter::Depth)],
        AnnotationValue::Angle => vec![of(Parameter::Angle), of(Parameter::Draft)],
        AnnotationValue::Radius => vec![of(Parameter::Radius)],
        AnnotationValue::Distance => vec![of(Parameter::Distance), of(Parameter::Offset)],
        AnnotationValue::Thickness => vec![of(Parameter::Thickness)],
        AnnotationValue::Diameter => vec![of(Parameter::Diameter)],
        AnnotationValue::Counterbore => vec![of(Parameter::HeadDiameter), of(Parameter::HeadDepth)],
        AnnotationValue::Countersink => vec![of(Parameter::HeadDiameter), of(Parameter::HeadAngle)],
        AnnotationValue::Count => vec![of(Parameter::Count)],
        AnnotationValue::Spacing => vec![of(Parameter::Spacing)],
        AnnotationValue::Tip => Vec::new(),
    }
}

/// One value being typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Typed {
    pub input: Input,
    /// The parameter table's row and column.
    pub name: String,
    configuration: String,
    pub label: String,
    /// `mm`, `deg`, or empty for a count.
    pub unit: String,
    pub text: String,
    /// The text the field opened with: Enter on it changes nothing.
    pub opened_with: String,
}

impl Typed {
    /// The text as a value to apply, why it cannot be one, or `None` when Enter has nothing
    /// to do.
    pub fn typed(&self) -> Result<Option<String>, String> {
        let text = self.text.trim();
        if text == self.opened_with {
            return Ok(None);
        }
        // A formula is the parameter table's to judge.
        if text.starts_with('=') {
            return Ok(Some(text.to_owned()));
        }
        let signed = matches!(self.input, Input::Parameter { parameter: Parameter::Offset, .. });
        match self.unit.as_str() {
            "mm" if !signed => parse_length(text).map(|mm| Some(mm.to_string())),
            unit => {
                let number = ["mm", "deg", "°"].iter().fold(text, |text, unit| text.trim_end_matches(unit)).trim();
                let value = number.parse::<f64>().ok().filter(|v| v.is_finite());
                let what = match unit {
                    "deg" => "Enter an angle in degrees",
                    "mm" => "Enter a number in mm",
                    _ => "Enter a number",
                };
                value.map(|v| Some(v.to_string())).ok_or_else(|| what.to_owned())
            }
        }
    }
}

/// A dimension of the part being typed in the number box.
#[derive(Clone, Debug, PartialEq)]
pub struct DimensionEdit {
    pub key: AnnotationKey,
    pub values: Vec<Typed>,
    /// Why the last typed value was refused.
    pub error: Option<String>,
    /// The field takes the keyboard and selects its text on the next frame.
    pub focus: Option<usize>,
    /// The document revision the values were read from.
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DimensionAction {
    /// Shows the dimensions that build the body.
    Show,
    /// Selects a feature and shows its own dimensions and its sketch's.
    ShowFeature(FeatureId),
    /// Opens a painted dimension's values in the number box.
    Open { key: AnnotationKey, inputs: Vec<Input>, otherwise: DimensionTarget },
    /// Applies the typed value at this place in the list, as one undo step.
    Commit(usize),
    /// Closes the value with nothing applied.
    Cancel,
    /// Commits one model-space annotation placement.
    Move { key: soliddraft_model::view::AnnotationKey, position: glam::Vec3 },
}

/// What a double-click on a feature's tree row does: a sketch opens, a feature with
/// dimensions shows them on the part, and any other feature opens its editor.
pub fn row_double_click(state: &AppState, id: FeatureId) -> AppAction {
    let Some(f) = state.doc.feature(id) else { return AppAction::Editor(crate::app::EditorAction::EditFeature(id)) };
    if f.is_sketch() {
        AppAction::EditSketch(id)
    } else if shows_in_place(state, id) {
        AppAction::Dimension(DimensionAction::ShowFeature(id))
    } else {
        AppAction::Editor(crate::app::EditorAction::EditFeature(id))
    }
}

/// Whether the viewport can show the feature's dimensions: the feature is built and has
/// some, and no sketch or feature editor holds the viewport.
fn shows_in_place(state: &AppState, id: FeatureId) -> bool {
    let end = state.doc.rollback.unwrap_or(state.doc.features.len());
    let built = state.doc.index_of(id).is_some_and(|i| i < end);
    built
        && state.editor.is_none()
        && state.sketch.is_none()
        && state.doc.display_body().is_some()
        && state.doc.feature(id).is_some_and(|f| {
            !f.suppressed
                && f.status != FeatureStatus::Inactive
                && (FeatureField::Depth.get(&f.kind).is_some() || crate::viewport::dimensions::has_values(&f.kind))
        })
}

/// The number box while a dimension of the part is typed; a second value, as a head's depth,
/// stands beside it. Enter in either applies both; Escape or a click elsewhere gives up. A
/// value that was refused stays, with the reason beside it.
pub(crate) fn number_box(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(edit) = state.dimension_edit.as_mut() else {
        state.form_bar.at_rest();
        return;
    };
    let focus = edit.focus.take();
    let mut action = None;
    crate::form_keys::form(ui, |ui, accept| {
        let (mut left, mut held) = (None, false);
        for (i, value) in edit.values.iter_mut().enumerate() {
            let Typed { label, unit, text, .. } = value;
            let unit = if unit == "deg" { "°" } else { unit.as_str() };
            let id = Some(egui::Id::new(("dimension_value_text", i)));
            let focus = focus == Some(i);
            let response = if i == 0 {
                let typed = |ui: &mut egui::Ui| crate::number_field::typed(ui, id, unit, text, focus);
                crate::form_bar::number_box(ui, label, focus, typed)
            } else {
                ui.label(label.as_str());
                crate::number_field::typed(ui, id, unit, text, focus)
            };
            let name = format!("{label} dimension value");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name.clone()));
            held |= response.has_focus() || response.gained_focus();
            if response.lost_focus() {
                left = Some(i);
            }
        }
        if let Some(error) = &edit.error {
            crate::look::error(ui, error.as_str());
        }
        if accept {
            action = Some(DimensionAction::Commit(left.unwrap_or(0)));
        } else if left.is_some() && !held && focus.is_none() {
            action = Some(DimensionAction::Cancel);
        }
    });
    if let Some(action) = action {
        state.push(AppAction::Dimension(action));
    }
}

/// A typed length: a positive finite number of millimetres, with or without its unit.
fn parse_length(text: &str) -> Result<f64, String> {
    let number = text.trim().trim_end_matches("mm").trim();
    let value = number.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or("Enter a number in mm")?;
    if value <= 0.0 {
        return Err("Enter a length above 0 mm".into());
    }
    if !(SMALLEST..=LARGEST).contains(&value) {
        return Err(format!("Enter a length from {SMALLEST} to {LARGEST} mm"));
    }
    Ok(value)
}

impl AppState {
    pub fn dimension(&mut self, action: DimensionAction) {
        match action {
            DimensionAction::Show => {
                self.rename = None;
                self.doc.selection = Some(Selection::Body);
            }
            DimensionAction::ShowFeature(id) => {
                self.rename = None;
                self.doc.selection = Some(Selection::Feature(id));
                self.viewport.dimensions_of = Some(id);
            }
            DimensionAction::Open { key, inputs, otherwise } => {
                self.open_dimension(key, &inputs);
                if self.dimension_edit.as_ref().is_none_or(|edit| edit.key != key) {
                    self.push(AppAction::EditDimension(otherwise));
                }
            }
            DimensionAction::Commit(at) => self.commit_dimension(at),
            DimensionAction::Cancel => self.dimension_edit = None,
            DimensionAction::Move { key, position } => {
                if let Err(error) = self.doc.move_annotation(key, position) {
                    self.note(error, NoteKind::Error);
                }
            }
        }
    }

    fn open_dimension(&mut self, key: AnnotationKey, inputs: &[Input]) {
        self.dimension_edit = None;
        let table = self.doc.model().values_table();
        let column = table.active;
        let Some(configuration) = table.columns.get(column) else { return };
        let rows = table.groups.iter().flat_map(|group| &group.rows);
        let values: Vec<Typed> = inputs
            .iter()
            .filter_map(|input| {
                let row = rows.clone().find(|row| row.input.as_ref() == Some(input))?;
                let value = row.values.get(column).copied().flatten()?;
                // A formula shows itself, as it does in the table.
                let formula = row.cells.get(column).and_then(Option::as_deref).filter(|c| c.starts_with('='));
                let text = formula.map_or_else(|| fmt_mm(value), str::to_owned);
                Some(Typed {
                    input: input.clone(),
                    name: row.name.clone(),
                    configuration: configuration.clone(),
                    label: crate::values_tab::in_words(&row.label),
                    unit: row.unit.clone(),
                    opened_with: text.clone(),
                    text,
                })
            })
            .collect();
        if !values.is_empty() {
            self.dimension_edit =
                Some(DimensionEdit { key, values, error: None, focus: Some(0), revision: self.doc.revision() });
        }
    }

    /// Applies every field that was typed in, as one undo step. A value typed on the model is
    /// the shown configuration's, as a cell of the values table is, whichever kind of value it
    /// is. A refusal stays at the field, which keeps its text. The body, or the one feature
    /// whose dimensions were shown, stays selected, so the rebuilt dimensions stay on screen.
    fn commit_dimension(&mut self, at: usize) {
        let Some(edit) = &self.dimension_edit else { return };
        let mut changed = Vec::new();
        for (i, typed) in edit.values.iter().enumerate() {
            match typed.typed() {
                Ok(Some(text)) => changed.push((typed.clone(), text)),
                Ok(None) => {}
                Err(message) => {
                    if let Some(edit) = self.dimension_edit.as_mut() {
                        (edit.error, edit.focus) = (Some(message), Some(i));
                    }
                    return;
                }
            }
        }
        let Some((typed, text)) = changed.first() else {
            self.dimension_edit = None;
            return;
        };
        let id = crate::document::app_id(edit.key.feature);
        let configured = self.doc.model().active_configuration().is_some();
        let command = if changed.len() > 1 {
            let cells = changed.iter().map(|(typed, text)| (typed.name.clone(), text.clone())).collect();
            Command::SetValueCells { configuration: typed.configuration.clone(), cells }
        } else {
            // An extrusion's own sizes rebuild off the interface thread, as its drag does. The
            // side editor's command writes what every configuration inherits, so it serves only
            // while that is what is shown.
            let field = FeatureField::of(&typed.input).filter(|_| !configured && !text.starts_with('='));
            let scalar = field.zip(text.parse::<f64>().ok()).and_then(|(field, value)| {
                let f = self.doc.feature(id).filter(|f| field.get(&f.kind).is_some())?;
                crate::drag::edit_command(id, field.with(&f.kind, value))
            });
            scalar.unwrap_or_else(|| Command::SetValueCell {
                configuration: typed.configuration.clone(),
                name: typed.name.clone(),
                expression: Some(text.clone()),
            })
        };
        let said = changed.iter().map(|(typed, text)| match typed.unit.as_str() {
            "mm" => format!("{} {text} mm", typed.label),
            "deg" => format!("{} {text}°", typed.label),
            _ => format!("{} {text}", typed.label),
        });
        let mut said = said.collect::<Vec<_>>().join(", ");
        // With more than one configuration, the status line says which one changed.
        if self.doc.model().named_configurations().next().is_some() {
            said = format!("{said} in {}", typed.configuration);
        }
        if let Some(drag) = self.drag_preview.take() {
            drag.cancel(&mut self.doc);
        }
        // A value opened from one feature's dimensions keeps that feature's set on screen.
        let one_feature =
            self.viewport.dimensions_of.is_some_and(|of| self.doc.selection == Some(Selection::Feature(of)));
        let shown = self.viewport.dimensions_of;
        match self.doc.apply_interactive(command) {
            Ok(_) => {
                self.dimension_edit = None;
                self.doc.selection = match shown.filter(|_| one_feature) {
                    Some(of) => Some(Selection::Feature(of)),
                    None => Some(Selection::Body),
                };
                let (kind, ending) =
                    if self.doc.proof_pending() { (NoteKind::Info, " requested") } else { (NoteKind::Ok, "") };
                self.note(format!("{said}{ending}"), kind);
            }
            Err(message) => {
                if let Some(edit) = self.dimension_edit.as_mut() {
                    edit.error = Some(crate::values_tab::plain(&message));
                    edit.focus = Some(at);
                    edit.revision = self.doc.revision();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use soliddraft_assistant::Caller;
    use soliddraft_assistant::tools::call_checked;

    use super::*;
    use crate::app_tools::AppTools;

    fn tool(state: &mut AppState, name: &str, input: Value) {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
    }

    #[test]
    fn a_sketch_size_on_the_model_is_typed_over_without_opening_the_sketch() {
        let mut state = AppState::new(crate::startup::new_document());
        let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 100, "height": 60 });
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 20, "flip": false }));
        let widths = |state: &AppState| {
            let (lo, hi) = state.doc.bounds().expect("a body");
            (f64::from(hi.x - lo.x)).round()
        };
        let sketch = state.doc.features[0].id;
        let constraint = state.doc.features[0].sketch().unwrap().sketch.constraints.iter();
        let constraint = constraint.filter(|c| c.value() == Some(100.0)).map(|c| c.id).next().unwrap();
        let value = AnnotationValue::Sketch(constraint);
        let key = AnnotationKey { feature: crate::document::model_id(sketch), value };
        let otherwise = DimensionTarget::Sketch { sketch, constraint };
        state.dimension(DimensionAction::Open { key, inputs: inputs(key, None), otherwise });
        state.dimension_edit.as_mut().expect("a field on the model").values[0].text = "120".into();
        state.dimension(DimensionAction::Commit(0));
        assert!(state.dimension_edit.is_none() && state.sketch.is_none());
        assert_eq!(widths(&state), 120.0);
        state.doc.undo().unwrap();
        assert_eq!(widths(&state), 100.0, "one Undo takes it back");
    }

    #[test]
    fn a_typed_size_and_a_typed_depth_are_both_the_shown_configurations() {
        let mut state = AppState::new(crate::startup::new_document());
        let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 40 });
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        state.doc.apply(Command::AddConfiguration { name: "B".into() }).unwrap();
        state.doc.apply(Command::ActivateConfiguration { name: "B".into() }).unwrap();
        let (sketch, extrude) = (state.doc.features[0].id, state.doc.features[1].id);
        let constraint = state.doc.features[0].sketch().unwrap().sketch.constraints.iter();
        let width = constraint.filter(|c| c.value() == Some(60.0)).map(|c| c.id).next().unwrap();
        let size = |state: &AppState| {
            let (lo, hi) = state.doc.bounds().expect("a body");
            (f64::from(hi.x - lo.x).round(), f64::from(hi.z - lo.z).round())
        };
        for (feature, value, typed) in
            [(sketch, AnnotationValue::Sketch(width), "90"), (extrude, AnnotationValue::Depth, "25")]
        {
            let key = AnnotationKey { feature: crate::document::model_id(feature), value };
            let otherwise = DimensionTarget::Feature(feature);
            state.dimension(DimensionAction::Open { key, inputs: inputs(key, None), otherwise });
            state.dimension_edit.as_mut().expect("a field on the model").values[0].text = typed.into();
            state.dimension(DimensionAction::Commit(0));
            let said = state.note.as_ref().map(|note| note.text.clone()).unwrap_or_default();
            assert!(said.contains(" in B"), "{said}");
        }
        assert_eq!(size(&state), (90.0, 25.0));
        state.doc.apply(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
        assert_eq!(size(&state), (60.0, 10.0), "Default keeps both");
    }
}
