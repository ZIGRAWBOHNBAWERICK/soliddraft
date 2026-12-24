//! The Base flange and Edge flange forms: what they hold, their fields and their controls.

use crate::document::{Document, EdgeRef, FeatureId};
use crate::feature_forms::{Key, number, readout};
use crate::form_bar::Field;
use crate::state::EditorParams;
use soliddraft_model::sheet_metal::{
    BaseFlangeFeature, BendMeasure, BendTable, EdgeFlangeFeature, FlangeLength, Relief, SheetSettings,
};

/// The thickness and inside radius a new base flange starts with, mm.
pub const NEW_SHEET: f64 = 1.0;
/// The width a new strip from an open sketch starts with, mm.
pub const NEW_WIDTH: f64 = 50.0;
/// The length a new edge flange starts with, mm.
const NEW_LENGTH: f64 = 20.0;

/// What the Edge flange form holds: a flange's settings, before and after its edge is
/// picked.
#[derive(Clone, Debug, PartialEq)]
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
    /// The picked edge's length, mm.
    edge_length: Option<f64>,
}

/// Reads [`Facts`] for the open form. `marks` is the picked edge as the viewport draws it.
pub(crate) fn facts(doc: &Document, params: &EditorParams, marks: &[Vec<glam::Vec3>]) -> Facts {
    match params {
        EditorParams::BaseFlange(flange) => {
            Facts { sheet: Some(flange.sheet.clone()), bends: doc.model().bend_shapes(flange), edge_length: None }
        }
        EditorParams::EdgeFlange(flange) => {
            let sheet = doc.model().base_flange().map(|(_, base)| base.sheet.clone());
            let radius = flange.radius.or_else(|| sheet.as_ref().map(|s| s.radius));
            Facts {
                bends: radius.map(|radius| (flange.angle_deg, radius)).into_iter().collect(),
                sheet,
                edge_length: marks
                    .first()
                    .filter(|_| flange.edge.is_some())
                    .map(|path| path.windows(2).map(|w| f64::from(w[0].distance(w[1]))).sum()),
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
        ui.label(egui::RichText::new(why).size(11.0).color(crate::theme::error()));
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
    number(ui, label, unit, egui::DragValue::new(value).speed(speed).range(range).max_decimals(3));
}

fn length(ui: &mut egui::Ui, label: &str, held: &mut f64) {
    value(ui, label, "mm", held, 0.01..=100_000.0);
}

/// A setting the flange works out for itself until its box is ticked. Ticking it starts
/// from `automatic_value`, what the flange uses now, and it is off while that is unknown.
fn own(ui: &mut egui::Ui, label: &str, automatic: &str, held: &mut Option<f64>, automatic_value: Option<f64>) {
    let mut on = held.is_some();
    let can = on || automatic_value.is_some();
    let tick = egui::Checkbox::new(&mut on, format!("Set {}", label.to_lowercase()));
    if ui.add_enabled(can, tick).on_disabled_hover_text("Click an edge first").changed() {
        *held = automatic_value.filter(|_| on);
    }
    match held {
        Some(held) => value(ui, label, "mm", held, 0.0..=100_000.0),
        None => {
            ui.label(egui::RichText::new(automatic).size(11.0).color(crate::theme::muted()));
        }
    }
}

fn bend_table(ui: &mut egui::Ui, table: &mut BendTable, facts: &Facts) {
    ui.horizontal(|ui| {
        for (measure, label) in [(BendMeasure::Deduction, "Deduction"), (BendMeasure::Allowance, "Allowance")] {
            ui.selectable_value(&mut table.measure, measure, label);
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
            ui.label(egui::RichText::new(head).size(10.0).color(crate::theme::muted()));
        }
        ui.end_row();
        for (index, row) in table.rows.iter_mut().enumerate() {
            let number = index + 1;
            for (name, held, range) in [
                ("thickness", &mut row.thickness, 0.01..=1000.0),
                ("radius", &mut row.radius, 0.01..=1000.0),
                ("angle", &mut row.angle_deg, 0.1..=179.0),
                (&measure.to_lowercase(), &mut row.value, 0.0..=10_000.0),
            ] {
                let widget = egui::DragValue::new(held).speed(0.1).range(range).max_decimals(3);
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
    if ui.button("Add row").clicked()
        && let Some(sheet) = &facts.sheet
    {
        add_row(table, sheet, &facts.bends);
    }
}

/// Adds the row for the first bend of the part that has none. With every bend listed, it
/// adds one for an angle the table does not have yet.
fn add_row(table: &mut BendTable, sheet: &SheetSettings, bends: &[(f64, f64)]) {
    let listed = |table: &BendTable, angle: f64, radius: f64| {
        let held = SheetSettings { table: Some(table.clone()), ..sheet.clone() };
        held.allowance(angle, radius).is_ok()
    };
    let (angle, radius) = bends.iter().copied().find(|&(a, r)| !listed(table, a, r)).unwrap_or_else(|| {
        let angle = (0..).map(|i| 45.0 + 15.0 * f64::from(i % 9)).take(9);
        let angle = angle.into_iter().find(|&a| !listed(table, a, sheet.radius)).unwrap_or(135.0);
        (angle, sheet.radius)
    });
    table.rows.push(sheet.table_row(table.measure, angle, radius));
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
            ui.checkbox(&mut flange.flip, "Thicken the other side");
        }
        SheetKey::UseTable => {
            let mut on = sheet.table.is_some();
            if ui.checkbox(&mut on, "Use a bend table").changed() {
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
    let sheet = facts.sheet.as_ref();
    let radius = flange.radius.or_else(|| sheet.map(|s| s.radius));
    let setback =
        sheet.zip(radius).map(|(s, r)| EdgeFlangeFeature::automatic_setback(flange.angle_deg, r, s.thickness));
    let rest = facts.edge_length.map(|length| {
        // Down to the thousandth, so the flange never reaches past the edge.
        ((length - flange.offset) * 1000.0 + 0.01).floor() / 1000.0
    });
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
            ui.checkbox(&mut flange.flip, "Fold the other way");
        }
        SheetKey::Offset => value(ui, "Offset", "mm", &mut flange.offset, 0.0..=100_000.0),
        SheetKey::OwnWidth => own(ui, "Width", "The rest of the edge", &mut flange.width, rest),
        SheetKey::OwnSetback => own(ui, "Setback", "Keeps the outside at the edge", &mut flange.setback, setback),
        SheetKey::OwnRadius => {
            own(ui, "Radius", "The sheet's inside radius", &mut flange.radius, sheet.map(|s| s.radius));
        }
        SheetKey::OwnRelief => {
            let mut on = flange.relief.is_some();
            let automatic = sheet
                .zip(flange.setback.or(setback))
                .map(|(s, setback)| EdgeFlangeFeature::automatic_relief(setback, s.thickness));
            let can = on || automatic.is_some();
            if ui.add_enabled(can, egui::Checkbox::new(&mut on, "Set relief size")).changed() {
                flange.relief = automatic.filter(|_| on);
            }
            match &mut flange.relief {
                Some(relief) => {
                    length(ui, "Relief width", &mut relief.width);
                    length(ui, "Relief depth", &mut relief.depth);
                }
                None => {
                    ui.label(egui::RichText::new("Sized from the thickness").size(11.0).color(crate::theme::muted()));
                }
            }
        }
        _ => {}
    }
}
