//! The Base flange and Edge flange forms: what they hold, their fields and their controls.

use crate::document::{Document, EdgeRef, FeatureId};
use crate::feature_forms::{Key, number, readout};
use crate::form_bar::Field;
use crate::state::EditorParams;
use soliddraft_model::sheet_metal::{
    BaseFlangeFeature, BendMeasure, BendRow, BendTable, EdgeFlangeFeature, FlangeInUse, FlangeLength, FlangeSettings,
    Relief, SheetSettings,
};

/// The thickness and inside radius a new base flange starts with, mm.
pub const NEW_SHEET: f64 = 1.0;
/// The width a new strip from an open sketch starts with, mm.
pub const NEW_WIDTH: f64 = 50.0;
/// The length a new edge flange starts with, mm.
const NEW_LENGTH: f64 = 20.0;

/// What the Edge flange form holds: a flange's settings, before and after its edge is
/// picked.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EdgeFlangeForm {
    pub edge: Option<EdgeRef>,
    pub length: f64,
    pub length_from: FlangeLength,
    pub angle_deg: f64,
    pub radius: Option<f64>,
    pub offset: f64,
    pub width: Option<f64>,
    pub setback: Option<f64>,
    pub relief: Option<Relief>,
    pub flip: bool,
}

impl EdgeFlangeForm {
    /// A new square flange, from `edge` when one was picked first.
    pub fn new(edge: Option<EdgeRef>) -> Self {
        EdgeFlangeForm {
            edge,
            length: NEW_LENGTH,
            length_from: FlangeLength::Outside,
            angle_deg: 90.0,
            radius: None,
            offset: 0.0,
            width: None,
            setback: None,
            relief: None,
            flip: false,
        }
    }

    /// The form of a flange already in the part.
    pub fn of(flange: &EdgeFlangeFeature) -> Self {
        EdgeFlangeForm {
            edge: Some((*flange.edge).clone()),
            length: flange.length,
            length_from: flange.length_from,
            angle_deg: flange.angle_deg,
            radius: flange.radius,
            offset: flange.offset,
            width: flange.width,
            setback: flange.setback,
            relief: flange.relief,
            flip: flange.flip,
        }
    }

    /// The settings that decide the values left out.
    fn settings(&self) -> FlangeSettings {
        FlangeSettings {
            angle_deg: self.angle_deg,
            radius: self.radius,
            offset: self.offset,
            width: self.width,
            setback: self.setback,
            relief: self.relief,
        }
    }

    /// The flange the form makes, once its edge is picked.
    pub fn feature(&self) -> Option<EdgeFlangeFeature> {
        Some(EdgeFlangeFeature {
            length_from: self.length_from,
            angle_deg: self.angle_deg,
            radius: self.radius,
            offset: self.offset,
            width: self.width,
            setback: self.setback,
            relief: self.relief,
            flip: self.flip,
            ..EdgeFlangeFeature::new(self.edge.clone()?, self.length)
        })
    }
}

/// A new base flange from sketch `sketch`. A closed outline sets the plate's size; an
/// open chain of lines makes a strip, which needs a width.
pub(crate) fn new_base_flange(doc: &Document, sketch: FeatureId) -> BaseFlangeFeature {
    let mut flange = BaseFlangeFeature {
        sketch: soliddraft_model::FeatureId(sketch as u32),
        sheet: SheetSettings::new(NEW_SHEET, NEW_SHEET),
        width: None,
        flip: false,
    };
    fit_to_sketch(doc, &mut flange);
    flange
}

/// Gives the strip of an open chain a width and takes it from a closed outline, so the
/// form's Width field follows what the sketch is now.
pub(crate) fn fit_to_sketch(doc: &Document, flange: &mut BaseFlangeFeature) {
    if let Some(strip) = doc.model().makes_strip(flange.sketch) {
        flange.width = strip.then(|| flange.width.unwrap_or(NEW_WIDTH));
    }
}

/// What the form's controls read from the part.
#[derive(Default)]
pub(crate) struct Facts {
    /// The sheet settings: the form's own for a base flange, the part's for an edge
    /// flange.
    sheet: Option<SheetSettings>,
    /// The angle and inside radius of each bend the form is about.
    bends: Vec<(f64, f64)>,
    /// The values the edge flange of the form is built with.
    in_use: Option<FlangeInUse>,
}

/// Reads [`Facts`] for the open form, which edits the feature `target` or makes a new one.
pub(crate) fn facts(doc: &Document, params: &EditorParams, target: Option<FeatureId>) -> Facts {
    match params {
        EditorParams::BaseFlange(flange) => {
            Facts { sheet: Some(flange.sheet.clone()), bends: doc.model().bend_shapes(flange), in_use: None }
        }
        EditorParams::EdgeFlange(flange) => {
            let editing = target.map(|id| soliddraft_model::FeatureId(id as u32));
            let in_use = doc.model().flange_in_use(&flange.settings(), flange.edge.as_ref(), editing, doc.active_body);
            Facts {
                sheet: doc.model().base_flange().map(|(_, base)| base.sheet.clone()),
                bends: in_use.map(|used| (flange.angle_deg, used.radius)).into_iter().collect(),
                in_use,
            }
        }
        _ => Facts::default(),
    }
}

/// Says why the bend table gives a bend of the form no flat length, so the row can be
/// added before the flat pattern is asked for.
fn missing_row(ui: &mut egui::Ui, facts: &Facts) {
    let Some(sheet) = facts.sheet.as_ref().filter(|s| s.table.is_some()) else { return };
    if let Some(why) = facts.bends.iter().find_map(|&(angle, radius)| sheet.allowance(angle, radius).err()) {
        crate::look::error(ui, why);
    }
}

/// What a form without its edge says when OK is pressed.
pub const PICK_AN_EDGE: &str = "Click a straight outside edge of the sheet.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SheetKey {
    Sketch,
    Thickness,
    Radius,
    KFactor,
    Width,
    Side,
    UseTable,
    Table,
    Edge,
    Length,
    LengthFrom,
    Angle,
    Fold,
    Offset,
    OwnWidth,
    OwnRadius,
    OwnSetback,
    OwnRelief,
}

/// The fields of the sheet metal form `params` opens.
pub(crate) fn fields(params: &EditorParams) -> Vec<Field<Key>> {
    use SheetKey::*;
    let field = |key, label: &str, group| Field::new(Key::Sheet(key), label, group, 160.0);
    match params {
        EditorParams::BaseFlange(flange) => {
            let mut fields = vec![
                field(Sketch, "Profile", "Profile"),
                field(Thickness, "Thickness", "Sheet"),
                field(Radius, "Inside radius", "Sheet"),
                field(KFactor, "K factor", "Sheet"),
            ];
            if flange.width.is_some() {
                fields.push(field(Width, "Width", "Sheet"));
            }
            fields.push(field(Side, "", "Sheet"));
            fields.push(field(UseTable, "", "Bend table"));
            if let Some(table) = &flange.sheet.table {
                fields.push(field(Table, "", "Bend table").sheet().count(table.rows.len() + 2));
            }
            fields
        }
        _ => vec![
            field(Edge, "Edge", "Edge"),
            field(Length, "Length", "Flange"),
            field(LengthFrom, "Measured", "Flange"),
            field(Angle, "Angle", "Flange"),
            field(Fold, "", "Flange"),
            field(Offset, "Offset", "Position").sheet(),
            field(OwnWidth, "Width", "Position").sheet(),
            field(OwnSetback, "Setback", "Position").sheet(),
            field(OwnRadius, "Radius", "Bend and relief").sheet(),
            field(OwnRelief, "Relief", "Bend and relief").sheet(),
        ],
    }
}

fn value(ui: &mut egui::Ui, label: &str, unit: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    let speed = if range.end() <= &1.0 { 0.01 } else { 0.1 };
    number(ui, label, unit, crate::number_field::NumberField::new(value).speed(speed).range(range).max_decimals(3));
}

fn length(ui: &mut egui::Ui, label: &str, held: &mut f64) {
    value(ui, label, "mm", held, 0.01..=100_000.0);
}

/// Why a box cannot be ticked while the flange's edge is not picked.
const NO_EDGE: &str = "Click an edge first";

/// A setting the flange works out for itself until its box is ticked. Ticking it starts
/// from `in_use`, what the flange is built with now, and it is off while that is unknown.
fn own(ui: &mut egui::Ui, label: &str, automatic: &str, held: &mut Option<f64>, in_use: Option<f64>) {
    let mut on = held.is_some();
    let can = on || in_use.is_some();
    let tick = crate::look::tick_box(&mut on, format!("Set {}", label.to_lowercase()));
    if ui.add_enabled(can, tick).on_disabled_hover_text(NO_EDGE).changed() {
        *held = in_use.filter(|_| on);
    }
    match held {
        Some(held) => value(ui, label, "mm", held, 0.0..=100_000.0),
        None => {
            ui.label(egui::RichText::new(automatic).size(crate::theme::text::SMALL).color(crate::theme::muted()));
        }
    }
}

fn bend_table(ui: &mut egui::Ui, table: &mut BendTable, facts: &Facts) {
    ui.horizontal(|ui| {
        for (measure, label) in [(BendMeasure::Deduction, "Deduction"), (BendMeasure::Allowance, "Allowance")] {
            // The rows' numbers change with what they measure, so the flat size stays.
            let chosen = table.measure == measure;
            let converted = (!chosen).then(|| table.in_measure(measure));
            let refusal = converted.as_ref().and_then(|c| c.as_ref().err()).cloned().unwrap_or_default();
            let tab = ui.add_enabled(refusal.is_empty(), egui::Button::selectable(chosen, label));
            if tab.on_disabled_hover_text(refusal).clicked()
                && let Some(Ok(converted)) = converted
            {
                *table = converted;
            }
        }
    });
    let measure = match table.measure {
        BendMeasure::Deduction => "Deduction",
        BendMeasure::Allowance => "Allowance",
    };
    let only = table.rows.len() == 1;
    let mut removed = None;
    // Four values and the remove button across the panel.
    let cell = ((ui.available_width() - 22.0) / 4.0 - 4.0).max(36.0);
    egui::Grid::new("bend_table").spacing(egui::vec2(4.0, 4.0)).min_col_width(0.0).show(ui, |ui| {
        for head in ["Thick.", "Radius", "Angle", measure] {
            ui.label(egui::RichText::new(head).size(crate::theme::text::CAPTION).color(crate::theme::muted()));
        }
        ui.end_row();
        for (index, row) in table.rows.iter_mut().enumerate() {
            let number = index + 1;
            for (name, held, range) in [
                ("thickness", &mut row.thickness, 0.01..=100_000.0),
                ("radius", &mut row.radius, 0.01..=100_000.0),
                ("angle", &mut row.angle_deg, 0.1..=179.0),
                (&measure.to_lowercase(), &mut row.value, 0.0..=100_000.0),
            ] {
                let widget = crate::number_field::NumberField::new(held).speed(0.1).range(range).max_decimals(3);
                let response = ui.add_sized([cell, 22.0], widget);
                let label = format!("Bend {number} {name} value");
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
            }
            let remove = ui.add_enabled(!only, egui::Button::new("×").small());
            let label = format!("Remove bend {number}");
            remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !only, &label));
            if remove.clicked() {
                removed = Some(index);
            }
            ui.end_row();
        }
    });
    if let Some(index) = removed {
        table.rows.remove(index);
    }
    let next = facts.sheet.as_ref().and_then(|sheet| next_row(table, sheet, &facts.bends));
    let refusal = next.as_ref().and_then(|row| row.as_ref().err()).cloned().unwrap_or_default();
    let add = ui.add_enabled(matches!(next, Some(Ok(_))), egui::Button::new("Add row"));
    if add.on_disabled_hover_text(refusal).clicked()
        && let Some(Ok(row)) = next
    {
        table.rows.push(row);
    }
}

/// The row "Add row" adds: for the first bend of the part that has none. With every bend
/// listed, it is for an angle the table does not have yet, the usual ones first. `None`
/// when the table has a row for every whole degree.
fn next_row(table: &BendTable, sheet: &SheetSettings, bends: &[(f64, f64)]) -> Option<Result<BendRow, String>> {
    let usual = (3..=11).map(|i| (f64::from(i) * 15.0, sheet.radius));
    let whole = (1..=179).map(|degrees| (f64::from(degrees), sheet.radius));
    let (angle, radius) = bends
        .iter()
        .copied()
        .chain(usual)
        .chain(whole)
        .find(|&(angle, radius)| !table.has_row(sheet.thickness, radius, angle))?;
    Some(sheet.table_row(table.measure, angle, radius))
}

/// The relief notch, as [`own`] does a setting of one number.
fn relief(ui: &mut egui::Ui, flange: &mut EdgeFlangeForm, in_use: Option<Relief>) {
    let mut on = flange.relief.is_some();
    let can = on || in_use.is_some();
    let why = if flange.edge.is_none() { NO_EDGE } else { "A setback above 0 lets you size the relief" };
    let tick = crate::look::tick_box(&mut on, "Set relief size");
    if ui.add_enabled(can, tick).on_disabled_hover_text(why).changed() {
        flange.relief = in_use.filter(|_| on);
    }
    match &mut flange.relief {
        Some(relief) => {
            length(ui, "Relief width", &mut relief.width);
            length(ui, "Relief depth", &mut relief.depth);
        }
        None => {
            let text = if in_use.is_some() { "Sized from the thickness" } else { "Automatic while the setback is 0" };
            ui.label(egui::RichText::new(text).size(crate::theme::text::SMALL).color(crate::theme::muted()));
        }
    }
}

/// Draws field `key` of the open sheet metal form. `sketch_name` names its sketch.
pub(crate) fn render(
    ui: &mut egui::Ui,
    key: SheetKey,
    params: &mut EditorParams,
    facts: &Facts,
    sketch_name: &dyn Fn(u64) -> String,
) {
    match params {
        EditorParams::BaseFlange(flange) => base(ui, key, flange, facts, sketch_name),
        EditorParams::EdgeFlange(flange) => edge(ui, key, flange, facts),
        _ => {}
    }
}

fn base(
    ui: &mut egui::Ui,
    key: SheetKey,
    flange: &mut BaseFlangeFeature,
    facts: &Facts,
    sketch_name: &dyn Fn(u64) -> String,
) {
    let sheet = &mut flange.sheet;
    match key {
        SheetKey::Sketch => readout(ui, sketch_name(u64::from(flange.sketch.0))),
        SheetKey::Thickness => length(ui, "Thickness", &mut sheet.thickness),
        SheetKey::Radius => length(ui, "Inside radius", &mut sheet.radius),
        SheetKey::KFactor => {
            let table = sheet.table.is_some();
            ui.add_enabled_ui(!table, |ui| value(ui, "K factor", "", &mut sheet.k_factor, 0.0..=1.0))
                .response
                .on_disabled_hover_text("The bend table replaces the K factor");
        }
        SheetKey::Width => {
            if let Some(width) = &mut flange.width {
                length(ui, "Width", width);
            }
        }
        SheetKey::Side => {
            crate::look::tick(ui, &mut flange.flip, "Thicken the other side");
        }
        SheetKey::UseTable => {
            let mut on = sheet.table.is_some();
            if crate::look::tick(ui, &mut on, "Use a bend table").changed() {
                // A row for every bend the part has, so the box leaves the flat size as
                // it was. A part with no bend yet starts with a square one.
                let square = [(90.0, sheet.radius)];
                let bends = if facts.bends.is_empty() { &square[..] } else { &facts.bends };
                sheet.table = on.then(|| sheet.table_from_k_factor(bends));
            }
        }
        SheetKey::Table => {
            if let Some(table) = &mut sheet.table {
                bend_table(ui, table, facts);
                missing_row(ui, facts);
            }
        }
        _ => {}
    }
}

fn edge(ui: &mut egui::Ui, key: SheetKey, flange: &mut EdgeFlangeForm, facts: &Facts) {
    // What the flange takes for a setting that is left out.
    let used = facts.in_use;
    match key {
        SheetKey::Edge => match &flange.edge {
            Some(edge) => readout(ui, edge.label.clone()),
            None => readout(ui, "Click an edge of the sheet"),
        },
        SheetKey::Length => length(ui, "Length", &mut flange.length),
        SheetKey::LengthFrom => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut flange.length_from, FlangeLength::Outside, "Outside")
                    .on_hover_text("To the outside of the bend");
                ui.selectable_value(&mut flange.length_from, FlangeLength::Flat, "Straight part")
                    .on_hover_text("Only the flat part after the bend");
            });
        }
        SheetKey::Angle => {
            value(ui, "Angle", "°", &mut flange.angle_deg, 0.1..=179.0);
            missing_row(ui, facts);
        }
        SheetKey::Fold => {
            crate::look::tick(ui, &mut flange.flip, "Fold the other way");
        }
        SheetKey::Offset => value(ui, "Offset", "mm", &mut flange.offset, 0.0..=100_000.0),
        SheetKey::OwnWidth => {
            own(ui, "Width", "The rest of the edge", &mut flange.width, used.and_then(|u| u.width));
        }
        SheetKey::OwnSetback => {
            own(ui, "Setback", "Keeps the outside at the edge", &mut flange.setback, used.map(|u| u.setback));
        }
        SheetKey::OwnRadius => {
            own(ui, "Radius", "The sheet's inside radius", &mut flange.radius, used.map(|u| u.radius));
        }
        SheetKey::OwnRelief => relief(ui, flange, used.and_then(|u| u.relief)),
        _ => {}
    }
}
