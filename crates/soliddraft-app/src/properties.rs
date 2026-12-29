//! Sketch and selection details, plus controls shared with the options bar.

use crate::document::{
    Command, FeatureId, FeatureKind, FeatureStatus, Reference, Selection, SketchPlane, fmt_mm, plane_ref_label,
};
use crate::drag::Dimension;
use crate::icons::{self, Icon};
use crate::number_field::NumberField;
use crate::sketch::{ConstraintKind, EntityKind, fmt_value, solve};
use crate::sketcher;
use crate::state::{AppAction, AppState, DragStep, RelationFilter, SketchSel, Tool};
use crate::theme;
use crate::windows::Place;
use egui::{Align2, CornerRadius, Rect, Sense, Stroke, pos2, vec2};
use soliddraft_kernel_api::FaceId;
use soliddraft_materials::{Appearance, AppearanceId, Srgb};
use soliddraft_model::configs::{DEFAULT_ROW, Edit, PART_NUMBER};
use soliddraft_model::{AppearanceTarget, DatumPlane, PlaneRef};

pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    settle_appearance(ui, state);
    if state.sketch.is_some() {
        sketch_panel(ui, state);
    } else {
        selection(ui, state);
    }
    // A gesture voided by undo, redo or an edit ends once a frame passes with no button
    // down; the release frame itself, where a slider still reads the pointer, is ignored.
    if !ui.ctx().input(|i| i.pointer.any_down()) {
        state.doc.release_appearance_gesture();
    }
}

fn header(ui: &mut egui::Ui, icon: Icon, title: &str) -> Rect {
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(head.left() + 20.0, head.center().y), vec2(16.0, 16.0)),
        theme::ink(),
    );
    ui.painter().text(
        pos2(head.left() + 34.0, head.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::font_semibold(theme::text::BODY),
        theme::ink(),
    );
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, theme::line()));
    head
}

fn small_button(ui: &mut egui::Ui, rect: Rect, icon: Icon, tip: &str, primary: bool) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with(("pm_btn", tip)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let (bg, fg) = if primary {
        (if resp.hovered() { theme::accent().gamma_multiply(0.9) } else { theme::accent() }, theme::on_accent())
    } else {
        (if resp.hovered() { theme::line() } else { theme::hover() }, theme::ink())
    };
    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), bg);
    icons::paint(ui.painter(), icon, rect.shrink(4.0), fg);
    resp.on_hover_text(tip)
}

// ---------------------------------------------------------------------------
// Shared form controls.

/// The width of a form table's caption column.
const LABEL_WIDTH: f32 = 96.0;
/// The height of one row of a form table.
const ROW_HEIGHT: f32 = 24.0;

/// One row of a form table: the caption in its column, and the cell the value goes in.
fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui, Rect) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let caption = Rect::from_min_max(rect.min, pos2(rect.left() + LABEL_WIDTH - 6.0, rect.bottom()));
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(caption).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add(egui::Label::new(egui::RichText::new(label).size(theme::text::LABEL).color(theme::ink())).truncate())
        },
    );
    let cell =
        Rect::from_min_max(pos2(rect.left() + LABEL_WIDTH, rect.top() + 1.0), pos2(rect.right(), rect.bottom() - 1.0));
    add(ui, cell)
}

/// A row whose cell holds a number widget, named "<label> value" for automation.
fn number_row(ui: &mut egui::Ui, label: &str, unit: &str, field: NumberField<'_>) -> egui::Response {
    number_row_named(ui, label, label, unit, field)
}

/// A number row whose widget is named "<name> value" apart from its caption.
fn number_row_named(
    ui: &mut egui::Ui,
    caption: &str,
    name: &str,
    unit: &str,
    field: NumberField<'_>,
) -> egui::Response {
    let response = row(ui, caption, |ui, cell| ui.put(cell, field.unit(unit)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, format!("{name} value")));
    response
}

/// A row whose cell holds a choice, filling it.
fn choice_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui, f32)) {
    row(ui, label, |ui, cell| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(cell), |ui| {
            ui.spacing_mut().interact_size.y = cell.height();
            add(ui, cell.width());
        });
    });
}

pub fn mm_field(ui: &mut egui::Ui, label: &str, value: &mut f64) -> bool {
    unit_field(ui, label, value, "mm")
}

fn unit_field(ui: &mut egui::Ui, label: &str, value: &mut f64, unit: &str) -> bool {
    unit_value(ui, label, value, unit, true).changed()
}

/// A labelled number field with its unit. Without `update_while_editing`, a typed value
/// counts only when Enter or a click elsewhere ends the typing.
fn unit_value(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    unit: &str,
    update_while_editing: bool,
) -> egui::Response {
    number_row(
        ui,
        label,
        unit,
        crate::number_field::NumberField::new(value)
            .speed(0.5)
            .range(0.01..=100_000.0)
            .fixed_decimals(2)
            .update_while_editing(update_while_editing),
    )
}

/// The selected feature's dimension. Dragging it previews the part off the interface
/// thread and applies the value where the drag ends as one undo step; a typed value
/// applies on Enter.
fn dimension_field(ui: &mut egui::Ui, state: &mut AppState, id: FeatureId, kind: &FeatureKind) {
    let Some(dimension) = Dimension::of(kind) else { return };
    let Some(applied) = dimension.get(kind) else { return };
    let mut value = match &state.drag_preview {
        Some(d) if d.feature() == id => d.value(),
        _ => applied,
    };
    ui.add_space(8.0);
    let r = unit_value(ui, dimension.label(), &mut value, "mm", false);
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control("Dimension value", r.rect);
    if r.drag_started() {
        state.push(AppAction::DragDimension(DragStep::Start { feature: id, dimension }));
    }
    if r.changed() {
        if r.dragged() || r.drag_started() {
            state.push(AppAction::DragDimension(DragStep::Move(value)));
        } else if value != applied
            && let Some(command) = crate::drag::edit_command(id, dimension.with(kind, value))
        {
            state.push(AppAction::Command(command));
        }
    }
    if r.drag_stopped() {
        state.push(AppAction::DragDimension(DragStep::Finish));
    }
    if let Some(drag) = &state.drag_preview
        && drag.feature() == id
    {
        let (message, failed) = drag.label();
        note(ui, &message, if failed { theme::error() } else { theme::muted() });
    } else if let Some(message) = state.doc.display_failure() {
        note(ui, message, theme::error());
    } else if let Some((message, failed)) = state.doc.proof_message() {
        note(ui, message, if failed { theme::error() } else { theme::muted() });
    }
}

/// A line under a dimension about its build or a measurement, in the user's words.
fn note(ui: &mut egui::Ui, message: &str, color: egui::Color32) {
    let message = crate::geometry_message::for_user(message);
    #[cfg(target_arch = "wasm32")]
    crate::web::show_note(&message);
    ui.label(egui::RichText::new(message).size(theme::text::SMALL).color(color));
}

/// A row of mutually exclusive choices as one segmented control. Returns the index
/// clicked, if any. Each segment reports itself selected or not, like a selectable label.
fn segmented(ui: &mut egui::Ui, id: &str, options: &[&str], selected: usize) -> Option<usize> {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(7),
        theme::field_bg(),
        Stroke::new(1.0, theme::line()),
        egui::StrokeKind::Inside,
    );
    let each = rect.width() / options.len() as f32;
    let mut clicked = None;
    for (i, text) in options.iter().enumerate() {
        let segment =
            Rect::from_min_size(pos2(rect.left() + each * i as f32, rect.top()), vec2(each, rect.height())).shrink(2.0);
        let r = ui.interact(segment, ui.id().with((id, i)), Sense::click());
        let on = i == selected;
        r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, *text));
        let (fill, ink) = if on {
            (theme::accent(), theme::on_accent())
        } else if r.hovered() {
            (theme::hover(), theme::ink())
        } else {
            (egui::Color32::TRANSPARENT, theme::ink())
        };
        ui.painter().rect_filled(segment, CornerRadius::same(theme::RADIUS), fill);
        let font = if on { theme::font_semibold(theme::text::LABEL) } else { theme::font(theme::text::LABEL) };
        ui.painter().text(segment.center(), Align2::CENTER_CENTER, *text, font, ink);
        if r.clicked() {
            clicked = Some(i);
        }
    }
    ui.add_space(4.0);
    clicked
}

pub(crate) fn coord(ui: &mut egui::Ui, id: &str, label: &str, value: &mut f64) {
    ui.label(egui::RichText::new(label).size(theme::text::SMALL).color(theme::muted()));
    let r = ui.add_sized(
        vec2(64.0, 22.0),
        crate::number_field::NumberField::new(value).speed(0.5).range(-100_000.0..=100_000.0).fixed_decimals(2),
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, format!("{id} value")));
}

/// A reference plane choice; a picked face shows by its label.
pub(crate) fn plane_combo(
    ui: &mut egui::Ui,
    id: &str,
    plane: &mut PlaneRef,
    choices: &[(soliddraft_model::FeatureId, String)],
) {
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width() - 4.0)
        .selected_text(match plane {
            PlaneRef::Feature { feature } => choices
                .iter()
                .find(|(id, _)| id == feature)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| "Missing plane".into()),
            _ => plane_ref_label(plane),
        })
        .show_ui(ui, |ui| {
            for (feature, name) in choices {
                ui.selectable_value(plane, PlaneRef::Feature { feature: *feature }, name);
            }
            for datum in [DatumPlane::Top, DatumPlane::Front, DatumPlane::Right] {
                let chosen = matches!(plane, PlaneRef::Datum { datum: d, .. } if *d == datum);
                if ui.selectable_label(chosen, datum.label()).clicked() {
                    *plane = PlaneRef::Datum { datum, offset: 0.0 };
                }
            }
        });
}

fn section_gap(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    theme::hline(ui);
    ui.add_space(6.0);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(theme::text::SMALL).color(theme::muted()));
}

/// The grades the editor offers for one field, from the kernel's answer: constant and
/// linear always, and each further kind only while the kernel builds it. `refusal` is
/// the kernel's refusal of the grade the feature holds, when it refuses it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GradeChoices {
    pub offered: Vec<soliddraft_kernel_api::GradeKind>,
    pub refusal: Option<String>,
}

impl GradeChoices {
    /// Asks `kernel` about every kind for `field`, and about the kind `current` holds.
    pub(crate) fn ask(
        kernel: &dyn soliddraft_kernel_api::Kernel,
        field: soliddraft_kernel_api::GradedField,
        current: Option<&soliddraft_model::FieldGrade>,
    ) -> Self {
        use soliddraft_kernel_api::GradeKind;
        let offered = GradeKind::ALL
            .into_iter()
            .filter(|kind| {
                matches!(kind, GradeKind::Constant | GradeKind::Linear) || kernel.field_grade(field, *kind).is_ok()
            })
            .collect();
        let refusal = current.and_then(|grade| kernel.field_grade(field, grade.kind()).err()).map(|e| e.to_string());
        GradeChoices { offered, refusal }
    }
}

/// The rows a grade's editor takes in the form's sheet.
pub(crate) fn grade_rows(grade: &soliddraft_model::FieldGrade) -> usize {
    use soliddraft_kernel_api::Grade;
    match grade {
        Grade::Constant(_) => 1,
        Grade::Linear(_) => 5,
        Grade::Distance(_) => 5,
        Grade::Radial(_) => 9,
        Grade::Point(_) => 8,
    }
}

/// `grade` turned into another kind, starting flat at the value it has first.
fn regrade(
    grade: &soliddraft_model::FieldGrade,
    kind: soliddraft_kernel_api::GradeKind,
) -> soliddraft_model::FieldGrade {
    use soliddraft_kernel_api::{
        DistanceGrade, Grade, GradeAxis, GradeFaces, GradeKind, LinearGrade, PointGrade, RadialGrade,
    };
    let v = grade.endpoints()[0];
    match kind {
        GradeKind::Constant => Grade::Constant(v),
        GradeKind::Linear => Grade::Linear(LinearGrade { axis: GradeAxis::Z, from: 0.0, to: 10.0, start: v, end: v }),
        GradeKind::Distance => Grade::Distance(DistanceGrade { faces: GradeFaces::Skin, near: v, far: v, span: 10.0 }),
        GradeKind::Radial => {
            Grade::Radial(RadialGrade { axis: GradeAxis::Z, through: [0.0; 3], from: 0.0, to: 10.0, start: v, end: v })
        }
        GradeKind::Point => Grade::Point(PointGrade { centre: [0.0; 3], from: 0.0, to: 10.0, start: v, end: v }),
    }
}

/// A field parameter: one value, or a grade over the part. `unit` names the values, such
/// as "mm"; positions and distances are always millimetres. The editor offers the kinds
/// in `choices`; a feature that holds a kind the kernel refuses shows that refusal.
pub(crate) fn grade_options(
    ui: &mut egui::Ui,
    label: &str,
    grade: &mut soliddraft_model::FieldGrade,
    unit: &str,
    speed: f64,
    choices: &GradeChoices,
) {
    use soliddraft_kernel_api::{Grade, GradeAxis, GradeFaces, GradeKind};
    ui.label(egui::RichText::new(label).size(theme::text::LABEL).color(theme::ink()));
    let mut kinds = choices.offered.clone();
    if !kinds.contains(&grade.kind()) {
        kinds.push(grade.kind());
    }
    let current = kinds.iter().position(|k| *k == grade.kind()).unwrap_or(0);
    let picked = if kinds.len() <= 2 {
        let labels: Vec<&str> = kinds.iter().map(|k| k.label()).collect();
        segmented(ui, label, &labels, current)
    } else {
        let mut picked = None;
        let response = egui::ComboBox::from_id_salt((label, "grade"))
            .width(ui.available_width())
            .selected_text(grade.kind().label())
            .show_ui(ui, |ui| {
                for (i, kind) in kinds.iter().enumerate() {
                    if ui.selectable_label(i == current, kind.label()).clicked() {
                        picked = Some(i);
                    }
                }
            });
        response.response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("{label} grade"));
            info.current_text_value = Some(grade.kind().label().into());
            info
        });
        picked
    };
    if let Some(i) = picked
        && kinds[i] != grade.kind()
    {
        *grade = regrade(grade, kinds[i]);
    }
    let value = |ui: &mut egui::Ui, name: &str, v: &mut f64, unit: &str| {
        let response = row(ui, name, |ui, cell| ui.put(cell, NumberField::new(v).speed(speed).unit(unit)));
        let info = if name.is_empty() { format!("{label} value") } else { format!("{label} {name} value") };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, info.clone()));
    };
    let axis_row = |ui: &mut egui::Ui, axis: &mut GradeAxis| {
        choice_row(ui, "Axis", |ui, _| {
            ui.horizontal_centered(|ui| {
                for each in GradeAxis::ALL {
                    ui.selectable_value(axis, each, each.name());
                }
            });
        });
    };
    match grade {
        Grade::Constant(_) => {}
        Grade::Linear(l) => {
            axis_row(ui, &mut l.axis);
            value(ui, "from", &mut l.from, "mm");
            value(ui, "to", &mut l.to, "mm");
            value(ui, "start", &mut l.start, unit);
            value(ui, "end", &mut l.end, unit);
            hint(ui, "Start at the from coordinate, end at the to coordinate, held beyond them. Part coordinates.");
        }
        Grade::Distance(d) => {
            let picked = matches!(d.faces, GradeFaces::Picked(_));
            choice_row(ui, "From", |ui, _| {
                ui.horizontal_centered(|ui| {
                    if ui.selectable_label(!picked, "The skin").clicked() && picked {
                        d.faces = GradeFaces::Skin;
                    }
                    if ui.selectable_label(picked, "Picked faces").clicked() && !picked {
                        d.faces = GradeFaces::Picked(Vec::new());
                    }
                });
            });
            if let GradeFaces::Picked(faces) = &mut d.faces {
                let labels: Vec<&str> = faces.iter().map(|f| f.label.as_str()).collect();
                crate::picks_table::Table::new("grade_faces", "face", "Click faces to grade from", Icon::Plane)
                    .show(ui, &labels)
                    .apply(faces);
            }
            value(ui, "near", &mut d.near, unit);
            value(ui, "far", &mut d.far, unit);
            value(ui, "span", &mut d.span, "mm");
            hint(ui, "Near on the faces, far at the span from them and beyond.");
        }
        Grade::Radial(r) => {
            axis_row(ui, &mut r.axis);
            for (i, name) in ["through x", "through y", "through z"].into_iter().enumerate() {
                value(ui, name, &mut r.through[i], "mm");
            }
            value(ui, "from", &mut r.from, "mm");
            value(ui, "to", &mut r.to, "mm");
            value(ui, "start", &mut r.start, unit);
            value(ui, "end", &mut r.end, unit);
            hint(ui, "Start at the from radius about the axis line, end at the to radius, held beyond them.");
        }
        Grade::Point(p) => {
            for (i, name) in ["centre x", "centre y", "centre z"].into_iter().enumerate() {
                value(ui, name, &mut p.centre[i], "mm");
            }
            value(ui, "from", &mut p.from, "mm");
            value(ui, "to", &mut p.to, "mm");
            value(ui, "start", &mut p.start, unit);
            value(ui, "end", &mut p.end, unit);
            hint(ui, "Start at the from distance from the centre, end at the to distance, held beyond them.");
        }
    }
    if let Some(refusal) = &choices.refusal
        && !matches!(grade.kind(), GradeKind::Constant | GradeKind::Linear)
    {
        hint(
            ui,
            &format!(
                "This grade cannot be built, so choose Constant or Linear: {}",
                crate::geometry_message::for_user(refusal)
            ),
        );
    }
}

pub(crate) fn pattern_sources(
    doc: &crate::document::Document,
    target: usize,
) -> Vec<(soliddraft_model::FeatureId, String)> {
    doc.features
        .iter()
        .take(target)
        .filter(|f| f.kind.to_model().can_pattern_feature())
        .map(|f| (soliddraft_model::FeatureId(f.id as u32), f.name.clone()))
        .collect()
}

pub(crate) fn pattern_source(
    ui: &mut egui::Ui,
    pattern: &mut soliddraft_model::PatternFeature,
    choices: &[(soliddraft_model::FeatureId, String)],
) {
    let name = pattern
        .source
        .and_then(|id| choices.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str()))
        .unwrap_or("Whole body");
    let response = egui::ComboBox::from_id_salt("pattern_source").selected_text(name).show_ui(ui, |ui| {
        ui.selectable_value(&mut pattern.source, None, "Whole body");
        for (id, name) in choices {
            ui.selectable_value(&mut pattern.source, Some(*id), name);
        }
    });
    response.response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Pattern source");
        info.current_text_value = Some(name.into());
        info
    });
}

/// The features before `target` that a mirror can copy.
pub(crate) fn mirror_sources(
    doc: &crate::document::Document,
    target: usize,
) -> Vec<(soliddraft_model::FeatureId, String)> {
    doc.features
        .iter()
        .take(target)
        .filter(|f| f.kind.to_model().can_mirror_feature())
        .map(|f| (soliddraft_model::FeatureId(f.id as u32), f.name.clone()))
        .collect()
}

/// What a mirror copies: the whole body, or the features ticked here or clicked in the tree.
pub(crate) fn mirror_source(
    ui: &mut egui::Ui,
    sources: &mut Vec<soliddraft_model::FeatureId>,
    choices: &[(soliddraft_model::FeatureId, String)],
) {
    let names: Vec<&str> =
        choices.iter().filter(|(id, _)| sources.contains(id)).map(|(_, name)| name.as_str()).collect();
    let shown = if sources.is_empty() { "Mirrors the whole body".to_owned() } else { names.join(", ") };
    let response = egui::ComboBox::from_id_salt("mirror_source")
        .width(ui.available_width().max(40.0))
        .truncate()
        .selected_text(shown.as_str())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            if ui.selectable_label(sources.is_empty(), "Whole body").clicked() {
                sources.clear();
            }
            for (id, name) in choices {
                let chosen = sources.contains(id);
                if ui.selectable_label(chosen, name).clicked() {
                    if chosen {
                        sources.retain(|source| source != id);
                    } else {
                        sources.push(*id);
                    }
                }
            }
        });
    let response =
        response.response.on_hover_text(format!("{shown}. Click features in the tree to add or remove them"));
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Mirror source");
        info.current_text_value = Some(shown.clone());
        info
    });
}

pub(crate) fn thicken_side(ui: &mut egui::Ui, side: &mut soliddraft_kernel_api::ThickenSide) {
    use soliddraft_kernel_api::ThickenSide;
    let name = match side {
        ThickenSide::Front => "Front",
        ThickenSide::Back => "Back",
    };
    let response = egui::ComboBox::from_id_salt("thicken_side").selected_text(name).show_ui(ui, |ui| {
        for (value, name) in [(ThickenSide::Front, "Front"), (ThickenSide::Back, "Back")] {
            ui.selectable_value(side, value, name);
        }
    });
    response.response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Thicken side");
        info.current_text_value = Some(name.into());
        info
    });
}

fn sketch_panel(ui: &mut egui::Ui, state: &mut AppState) {
    let plane_label = state
        .sketch
        .as_ref()
        .and_then(|s| state.doc.feature(s.feature))
        .and_then(|f| f.sketch())
        .map(|s| s.plane.label())
        .unwrap_or_default();

    let mut actions = Vec::new();
    let has_body = state.doc.model().body().is_some();
    let links =
        state.sketch.as_ref().map(|s| crate::sketch_values::links(state.doc.model(), s.feature)).unwrap_or_default();
    let Some(s) = state.sketch.as_mut() else { return };
    let profiles = crate::sketch::profile::profiles(&s.sketch, s.plane);
    let reset_scroll = ui.data_mut(|data| {
        let id = ui.id().with("sketch_active_tool");
        let previous = data.get_temp::<Tool>(id);
        data.insert_temp(id, s.tool);
        previous != Some(s.tool) && s.tool.modifies()
    });
    let scroll = egui::ScrollArea::vertical().id_salt("pm").auto_shrink([false, false]);
    let scroll = if reset_scroll { scroll.vertical_scroll_offset(0.0) } else { scroll };
    scroll.show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            // Status.
            let mut reveal_relations = false;
            let (color, label) = match &s.sketch.status {
                crate::sketch::SolveStatus::Empty => (theme::muted(), "Empty".to_owned()),
                crate::sketch::SolveStatus::UnderDefined => (theme::accent(), "Under defined".to_owned()),
                crate::sketch::SolveStatus::FullyDefined => (theme::ok(), "Fully defined".to_owned()),
                crate::sketch::SolveStatus::OverDefined { conflicting } => {
                    (theme::error(), format!("Over defined ({} conflicting)", conflicting.len()))
                }
                crate::sketch::SolveStatus::Failed(e) => (theme::error(), format!("Solver failed: {e}")),
            };
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, color);
                ui.label(egui::RichText::new(&label).family(theme::medium()).size(theme::text::LABEL).color(color));
            });
            let (dims, rels) = s.sketch.counts();
            hint(
                ui,
                &format!(
                    "On {plane_label} · {} entities, {rels} relations, {dims} dimensions",
                    s.sketch.drawn().count()
                ),
            );
            if let crate::sketch::SolveStatus::OverDefined { conflicting } = &s.sketch.status {
                ui.add_space(4.0);
                let names: Vec<String> =
                    conflicting.iter().filter_map(|id| s.sketch.constraint(*id)).map(|c| c.name().to_owned()).collect();
                hint(ui, &format!("Conflicting: {}. Delete one of them.", names.join(", ")));
                if ui.small_button("Inspect conflicts").clicked() {
                    s.relations_filter = RelationFilter::Conflicting;
                    reveal_relations = true;
                }
            }
            section_gap(ui);

            crate::sketch_diagnostics::panel(ui, s, &mut actions, &profiles, has_body);

            if s.tool == Tool::Arc {
                crate::look::tick(ui, &mut s.arc_clockwise, "Clockwise arc")
                    .on_hover_text("Off draws counterclockwise; either direction supports major arcs");
                section_gap(ui);
            }

            // Keep the active tool's controls ahead of the growing tool palette.
            if s.tool.modifies() {
                crate::sketch_tools::panel(ui, s, &mut actions);
                section_gap(ui);
            }

            // The tools themselves are in the palette, with their names; the panel keeps
            // what acts on the sketch as a whole.
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(egui::Button::new("Sketch diagnostics").min_size(vec2(0.0, 26.0)))
                    .on_hover_text("Locate profile faults and invalid relation references")
                    .clicked()
                {
                    actions.push(AppAction::SketchDiagnostics(true));
                }
                if s.selection.iter().any(|selection|matches!(selection,SketchSel::Constraint(id) if s.sketch.constraint(*id).is_some_and(|c|c.is_dimension()))) {
                    let eligible = crate::sketch_values::selected(s);
                    if ui
                        .add_enabled(eligible.is_ok(), egui::Button::new("Link values"))
                        .on_hover_text(
                            eligible.err().unwrap_or_else(|| "Share a named value between selected dimensions".into()),
                        )
                        .clicked()
                    {
                        actions.push(AppAction::SketchValues(crate::sketch_values::Action::Open));
                    }
                }
            });
            if s.tool == Tool::Dimension {
                crate::look::tick(ui, &mut s.reference_dimensions, "Reference dimensions")
                    .on_hover_text("Measure geometry without adding a solver equation");
            }
            section_gap(ui);

            crate::sketch_tools::patterns::editors(ui,s);
            crate::sketcher::text::panel(ui, s, &mut actions);

            crate::look::fold("Sketch display").show(ui, |ui| {
                let mut shading = s.show_regions;
                if crate::look::tick(ui, &mut shading, "Contour shading").changed() {
                    actions.push(AppAction::SketchShading(shading));
                }
                let mut dimensions = s.show_dimensions;
                if crate::look::tick(ui, &mut dimensions, "Sketch dimensions").changed() {
                    actions.push(AppAction::SketchDimensions(dimensions));
                }
                crate::look::tick(ui, &mut s.grid_snap, "Snap to grid")
                    .on_hover_text("Use the current minor grid spacing, even when the grid is hidden. Geometry snaps take priority. Quick snap overrides this for one placement.");
                hint(ui, "Grid spacing and display: Preferences > Viewport > Grid and planes.");
            });

            // Selection.
            let selection = s.selection.clone();
            let mut remove_constraint = None;
            let mut delete_entities = false;
            let mut toggle_construction = false;
            let mut value_change: Option<(crate::sketch::ConstraintId, f64)> = None;
            let mut reference_change = None;
            if selection.is_empty() {
                theme::section_label(ui, "Selection");
                hint(ui, "Click an entity, a point or a relation. Ctrl-click adds to the selection.");
            } else {
                theme::section_label(ui, &format!("Selection ({})", selection.len()));
                for sel in &selection {
                    match sel {
                        SketchSel::Entity(id) => {
                            if let Some(e) = s.sketch.entity(*id) {
                                let detail = match e.kind {
                                    EntityKind::Text {ref text} => format!("{} · {}",text.content,text.font.label()),
                                    EntityKind::Spline {ref points,..} => format!("{} points",points.len()),
                                    EntityKind::Line { a, b } => format!("{} mm long", fmt_value(a.dist(b))),
                                    EntityKind::Circle { radius, .. } => format!("Ø{} mm", fmt_value(radius * 2.0)),
                                    EntityKind::Arc { .. } => format!("R{} mm", fmt_value(e.radius().unwrap_or(0.0))),
                                    EntityKind::Ellipse { center, major, minor } | EntityKind::EllipticArc { center, major, minor, .. } => format!("Semi-axes {} × {} mm", fmt_value(center.dist(major)), fmt_value(center.dist(minor))),
                                    EntityKind::Point { p } => format!("{}, {}", fmt_value(p.u), fmt_value(p.v)),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(format!("{} {}", e.kind_name(), e.id)).size(theme::text::LABEL));
                                    ui.label(egui::RichText::new(detail).size(theme::text::LABEL).color(theme::muted()));
                                    if e.construction {
                                        ui.label(egui::RichText::new("construction").size(theme::text::SMALL).color(theme::muted()));
                                    }
                                });
                            }
                        }
                        SketchSel::Point(p) => {
                            if let Some(q) = s.sketch.point(*p) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Point of {} {} at {}, {}",
                                        s.sketch.entity(p.entity).map(|e| e.kind_name()).unwrap_or("?"),
                                        p.entity,
                                        fmt_value(q.u),
                                        fmt_value(q.v)
                                    ))
                                    .size(theme::text::LABEL),
                                );
                            }
                        }
                        SketchSel::Constraint(c) => {
                            if let Some(con) = s.sketch.constraint(*c).cloned() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(con.name()).size(theme::text::LABEL));
                                    if con.is_reference() {
                                        let value = con
                                            .display_value(&s.sketch)
                                            .map(fmt_value)
                                            .unwrap_or_else(|| "unavailable".into());
                                        let unit = if matches!(con.geometry_kind(), ConstraintKind::Angle { .. }) {
                                            "°"
                                        } else {
                                            "mm"
                                        };
                                        ui.label(format!("({value} {unit})"));
                                    } else if let Some(name) = links.get(c) {
                                        if ui
                                            .small_button(format!("{} = {name}", fmt_value(con.value().unwrap_or(0.0))))
                                            .on_hover_text("Edit the shared value for every linked member")
                                            .clicked()
                                        {
                                            s.selection = vec![SketchSel::Constraint(*c)];
                                            actions.push(AppAction::SketchValues(crate::sketch_values::Action::Open));
                                        }
                                    } else if con.is_dimension() {
                                        let mut v = con.value().unwrap_or(0.0);
                                        let unit =
                                            if matches!(con.kind, ConstraintKind::Angle { .. }) { "°" } else { "mm" };
                                        let mut field = crate::number_field::NumberField::new(&mut v)
                                            .speed(0.5)
                                            .fixed_decimals(2)
                                            .suffix(format!(" {unit}"));
                                        // A length is a size: a drag past zero stops at the smallest one.
                                        if !matches!(con.kind, ConstraintKind::Angle { .. }) {
                                            field = field.range(0.01..=100_000.0);
                                        }
                                        let r = ui.add(field);
                                        if r.changed() {
                                            value_change = Some((con.id, v));
                                        }
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui
                                            .add(egui::Button::new("×").small().frame(false))
                                            .on_hover_text("Delete relation")
                                            .clicked()
                                        {
                                            remove_constraint = Some(con.id);
                                        }
                                    });
                                });
                                if con.is_dimension() {
                                    let mut reference = con.is_reference();
                                    if crate::look::tick(ui, &mut reference, "Reference dimension").changed() {
                                        reference_change = Some((con.id, reference));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let entities = s.selected_entities();
            if !entities.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let all_construction = entities.iter().all(|e| s.sketch.entity(*e).is_some_and(|e| e.construction));
                    if ui
                        .selectable_label(all_construction, "For construction")
                        .on_hover_text("Construction geometry guides other entities and never becomes a profile (X)")
                        .clicked()
                    {
                        toggle_construction = true;
                    }
                    if ui.button(egui::RichText::new("Delete").color(theme::error())).clicked() {
                        delete_entities = true;
                    }
                });
            }
            // Inspect owners without making them geometry-deletion targets.
            let inspected: std::collections::HashSet<_> = selection
                .iter()
                .flat_map(|sel| match sel {
                    SketchSel::Entity(id) => vec![*id],
                    SketchSel::Point(p) => vec![p.entity],
                    SketchSel::Constraint(id) => s.sketch.constraint(*id).map(|c| c.entities()).unwrap_or_default(),
                })
                .collect();
            ui.add_space(6.0);
            if reveal_relations {
                ui.scroll_to_cursor(Some(egui::Align::TOP));
            }
            crate::sketch_tools::offset_inspector(ui, s);
            crate::sketch_tools::polygon_inspector(ui, s, &mut actions);
            let relation_top = ui.next_widget_position();
            theme::section_label(ui, "Existing relations");
            let previous_filter = s.relations_filter;
            egui::ComboBox::from_label("Show").selected_text(s.relations_filter.label()).show_ui(ui, |ui| {
                for scope in [
                    RelationFilter::Selected,
                    RelationFilter::All,
                    RelationFilter::Conflicting,
                    RelationFilter::Dangling,
                ] {
                    ui.selectable_value(&mut s.relations_filter, scope, scope.label());
                }
            });
            if previous_filter != s.relations_filter {
                ui.scroll_to_rect(Rect::from_min_size(relation_top, vec2(ui.available_width(), 90.0)), None);
            }
            let conflicts: std::collections::HashSet<_> = match &s.sketch.status {
                crate::sketch::SolveStatus::OverDefined { conflicting } => conflicting.iter().copied().collect(),
                _ => Default::default(),
            };
            let conflicting = |id| conflicts.contains(&id);
            let dangling = |c: &crate::sketch::Constraint| c.is_dangling(&s.sketch);
            let rels: Vec<_> = s
                .sketch
                .constraints
                .iter()
                .filter(|c| match s.relations_filter {
                    RelationFilter::Selected => c.entities().iter().any(|id| inspected.contains(id)),
                    RelationFilter::All => true,
                    RelationFilter::Conflicting => conflicting(c.id),
                    RelationFilter::Dangling => dangling(c),
                })
                .map(|c| (c.clone(), conflicting(c.id), dangling(c)))
                .collect();
            hint(ui, &format!("{} of {} shown", rels.len(), s.sketch.constraints.len()));
            if rels.is_empty() {
                hint(
                    ui,
                    match s.relations_filter {
                        RelationFilter::Selected if selection.is_empty() => {
                            "Select geometry or a relation, or choose All."
                        }
                        RelationFilter::Selected => "No relations on this selection.",
                        RelationFilter::All => "No stored relations in this sketch.",
                        RelationFilter::Conflicting => "No conflicting relations.",
                        RelationFilter::Dangling => "No dangling references.",
                    },
                );
            }
            for (c, conflict, broken) in rels {
                ui.push_id(c.id, |ui| {
                    ui.horizontal(|ui| {
                        let mut text = egui::RichText::new(sketcher::relations::title(&s.sketch, &c));
                        if conflict || broken {
                            text = text.color(theme::error());
                        }
                        let owners = sketcher::relations::owners(&s.sketch, &c);
                        let status = if broken {
                            "Missing reference. "
                        } else if conflict {
                            "Conflicting. "
                        } else {
                            ""
                        };
                        if ui
                            .selectable_label(s.selection.contains(&SketchSel::Constraint(c.id)), text)
                            .on_hover_text(format!(
                                "{status}{} Relation {} on {owners}",
                                sketcher::relations::sentence(&s.sketch, &c),
                                c.id
                            ))
                            .clicked()
                        {
                            s.selection = vec![SketchSel::Constraint(c.id)];
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(egui::Button::new("×").small().frame(false))
                                .on_hover_text("Delete relation")
                                .clicked()
                            {
                                remove_constraint = Some(c.id);
                            }
                        });
                    })
                });
            }
            // Relations that can be added.
            let applicable = sketcher::applicable_relation_sets(&s.sketch, &selection);
            if !applicable.is_empty() {
                ui.add_space(6.0);
                theme::section_label(ui, "Add relation");
                let mut add = None;
                ui.horizontal_wrapped(|ui| {
                    for (name, kinds) in applicable {
                        let applied = kinds.iter().all(|kind| s.sketch.constraints.iter().any(|c| c.kind == *kind));
                        if ui.add_enabled(!applied, egui::Button::new(name)).on_disabled_hover_text("Already applied").clicked() {
                            add = Some(kinds);
                        }
                    }
                });
                if let Some(kind) = add {
                    actions.push(sketcher::add_relations(s, &kind));
                }
            }
            let mut changed = false;
            if let Some((id, reference)) = reference_change {
                match s.sketch.set_dimension_reference(id, reference) {
                    Ok(()) => changed = true,
                    Err(error) => s.say(error),
                }
            }
            if let Some((id, v)) = value_change
                && let Some(c) = s.sketch.constraint_mut(id)
            {
                c.set_value(v);
                changed = true;
            }
            if let Some(id) = remove_constraint {
                s.sketch.remove_constraint(id);
                s.selection.retain(|x| *x != SketchSel::Constraint(id));
                changed = true;
            }
            if toggle_construction {
                let all = entities.iter().all(|e| s.sketch.entity(*e).is_some_and(|e| e.construction));
                for e in &entities {
                    if let Some(ent) = s.sketch.entity_mut(*e) {
                        ent.construction = !all;
                    }
                }
                changed = true;
            }
            if delete_entities {
                for e in &entities {
                    s.sketch.remove_entity(*e);
                }
                s.selection.clear();
                changed = true;
            }
            if changed {
                solve::solve(&mut s.sketch, None, true);
                actions.push(AppAction::Command(Command::EditSketch { id: s.feature, sketch: s.sketch.clone() }));
            }
            ui.add_space(8.0);
            hint(ui, "Blue entities can still move; black ones are fully defined. Enter exits the sketch.");
        });
    });
    for a in actions {
        state.push(a);
    }
}

fn selection(ui: &mut egui::Ui, state: &mut AppState) {
    crate::measure::panel::show(ui, state);
    let Some(sel) = state.doc.selection else {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            icons::paint(ui.painter(), Icon::Views, r, theme::line().gamma_multiply(1.4));
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Nothing selected").family(theme::medium()).color(theme::muted()));
            ui.label(
                egui::RichText::new("Click a face, edge, vertex or a tree row.")
                    .size(theme::text::SMALL)
                    .color(theme::muted()),
            );
        });
        ui.add_space(12.0);
        part_panel(ui, state);
        if !crate::in_context::links::groups(state, None).is_empty() {
            section(ui, "In-context references", |ui| crate::in_context::links::section(ui, state, None));
        }
        return;
    };
    let Some(info) = state.doc.describe(sel) else { return };
    #[cfg(target_arch = "wasm32")]
    crate::web::show_details(&info);
    let feature = info.feature.and_then(|id| state.doc.feature(id)).cloned();
    let feature = feature.as_ref();
    let icon = match (sel, feature.map(|f| &f.kind)) {
        (Selection::Feature(_), Some(crate::document::FeatureKind::ReferencePlane(_))) => Icon::Plane,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Parting(_))) => Icon::PartingPlane,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Plastic(part))) => part.kind().icon(),
        (Selection::Feature(_), Some(crate::document::FeatureKind::Sketch(_))) => Icon::Sketch,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Cut(_))) => Icon::Cut,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Fillet(_))) => Icon::Fillet,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Chamfer(_))) => Icon::Chamfer,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Hole(_))) => Icon::Hole,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Thread(_))) => Icon::Thread,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Pattern(_))) => Icon::LinearPattern,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Mirror(_))) => Icon::Mirror,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Slot(_))) => Icon::Slot,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Draft(_))) => Icon::Draft,
        (
            Selection::Feature(_),
            Some(
                crate::document::FeatureKind::Shell(_)
                | crate::document::FeatureKind::Offset(_)
                | crate::document::FeatureKind::Thicken(_),
            ),
        ) => Icon::Shell,
        (Selection::Feature(_), Some(crate::document::FeatureKind::BaseFlange(_))) => Icon::BaseFlange,
        (Selection::Feature(_), Some(crate::document::FeatureKind::EdgeFlange(_))) => Icon::EdgeFlange,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Wrap(_))) => Icon::Wrap,
        (Selection::Feature(_), Some(crate::document::FeatureKind::Shape(edit))) => {
            crate::feature_forms::shape_icon(edit)
        }
        (Selection::Feature(_), Some(crate::document::FeatureKind::ImportStep(_))) => Icon::Import,
        (
            Selection::Feature(_),
            Some(crate::document::FeatureKind::Lattice(_) | crate::document::FeatureKind::Gyroid(_)),
        ) => Icon::Cad("lattice"),
        (Selection::Feature(_), Some(crate::document::FeatureKind::Form(_))) => Icon::Freeform,
        (Selection::Feature(_), _) => Icon::Extrude,
        (Selection::Body, _) => Icon::Extrude,
        (Selection::Face(_), _) => Icon::Plane,
        (Selection::Edge(_), _) => Icon::Axis,
        (Selection::Vertex(_), _) => Icon::Point,
        (Selection::Reference(Reference::Origin), _) => Icon::Point,
        (Selection::Reference(Reference::Plane(_)), _) => Icon::Plane,
        (Selection::Reference(Reference::Axis(_)), _) => Icon::Axis,
    };
    let head = header(ui, icon, &info.title);
    if !state.properties_in_sheet {
        let clear = small_button(
            ui,
            Rect::from_center_size(pos2(head.right() - 16.0, head.center().y), vec2(22.0, 22.0)),
            Icon::Close,
            "Clear selection (Esc)",
            false,
        );
        if clear.clicked() {
            state.push(AppAction::Select(None));
        }
    }
    let status = feature.map(|f| f.status.clone());
    let suppressed = feature.is_some_and(|f| f.suppressed);
    let is_sketch = feature.is_some_and(|f| f.is_sketch());
    let is_planar_face = matches!(sel, Selection::Face(f) if state.doc.named_face(f).is_some_and(|nf| nf.surface == soliddraft_kernel_api::SurfaceKind::Plane));
    egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        let kind = match sel {
            Selection::Body => "Body",
            Selection::Feature(_) => "Feature",
            Selection::Face(_) => "Face",
            Selection::Edge(_) => "Edge",
            Selection::Vertex(_) => "Vertex",
            Selection::Reference(_) => "Reference",
        };
        theme::section_label(ui, kind);
        egui::Grid::new("props").num_columns(2).spacing([12.0, 5.0]).show(ui, |ui| {
            for (k, v) in &info.details {
                ui.label(egui::RichText::new(k).size(theme::text::LABEL).color(theme::muted()));
                let color = match k.as_str() {
                    "Error" => theme::error(),
                    "Needs repair" => theme::warn(),
                    _ => theme::ink(),
                };
                ui.add(egui::Label::new(egui::RichText::new(v).size(theme::text::LABEL).color(color)).wrap());
                ui.end_row();
            }
        });
        if sel == Selection::Body {
            part_panel(ui, state);
            material_panel(ui, state);
            appearance_panel(ui, state, AppearanceTarget::Part, None);
            if ui.button("Body appearance…").clicked() {
                state.push(AppAction::ShowBodyAppearance);
            }
            if ui.button("Body material…").clicked() {
                state.push(AppAction::ShowBodyMaterial);
            }
        }
        if let Selection::Face(face) = sel
            && let Some(face_ref) = state.doc.face_ref(face)
        {
            ui.add_space(8.0);
            appearance_panel(ui, state, AppearanceTarget::Face { face: face_ref }, Some(face));
        }
        if let (Selection::Feature(id), Some(f)) = (sel, feature)
            && f.status != FeatureStatus::Inactive
        {
            dimension_field(ui, state, id, &f.kind);
            if let Some(message) = state.mass.message(&state.doc, id) {
                note(ui, message, theme::muted());
            }
        }
        if matches!(sel, Selection::Feature(_))
            && let Some(sketch) = crate::in_context::links::selected_sketch(state)
        {
            ui.add_space(8.0);
            section(ui, "In-context references", |ui| crate::in_context::links::section(ui, state, Some(sketch)));
        }
        if let Some(FeatureStatus::NeedsRepair(items)) = &status
            && let Some(id) = info.feature
        {
            ui.add_space(8.0);
            crate::look::message_ground(crate::look::Tone::Warning).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    icons::paint(ui.painter(), Icon::Warning, r, theme::warn());
                    ui.label(
                        egui::RichText::new(format!(
                            "{} reference{} could not be found after the rebuild. The feature was skipped.",
                            items.len(),
                            if items.len() == 1 { "" } else { "s" }
                        ))
                        .size(theme::text::LABEL)
                        .color(theme::ink()),
                    );
                });
                ui.add_space(4.0);
                if ui.add(egui::Button::new("Repair…").fill(theme::warn()).stroke(Stroke::NONE)).clicked() {
                    state.push(AppAction::Body(crate::app::BodyAction::StartRepair(id)));
                }
            });
        }
        ui.add_space(10.0);
        theme::hline(ui);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| match sel {
            Selection::Feature(id) => {
                if state.doc.feature(id).is_some_and(|f| matches!(f.kind, crate::document::FeatureKind::ImportStep(_)))
                    && ui.button("Replace file...").clicked()
                {
                    state.push(AppAction::ReplaceImport { feature: id, path: None });
                }
                if is_sketch {
                    if ui.button("Edit sketch").clicked() {
                        state.push(AppAction::EditSketch(id));
                    }
                } else if ui.button("Edit feature").clicked() {
                    state.push(AppAction::Editor(crate::app::EditorAction::EditFeature(id)));
                }
                if ui.button(if suppressed { "Unsuppress" } else { "Suppress" }).clicked() {
                    state.push(AppAction::Command(Command::Suppress { id, suppressed: !suppressed }));
                }
                if ui.button(egui::RichText::new("Delete").color(theme::error())).clicked() {
                    state.push(AppAction::Command(Command::DeleteFeature(id)));
                }
            }
            Selection::Face(f) => {
                if is_planar_face
                    && ui.button("Sketch on face").clicked()
                    && let Some(r) = state.doc.face_ref(f)
                {
                    state.push(AppAction::StartSketchOn(SketchPlane::Face { face: r }));
                }
                if is_planar_face && ui.button("Normal to").clicked() {
                    state.push(AppAction::NormalTo);
                }
            }
            Selection::Edge(_) => {
                for id in ["fillet", "chamfer"] {
                    let command = crate::commands::get(id).expect("registered finishing command");
                    if ui
                        .add_enabled(command.is_enabled(state), egui::Button::new(command.label))
                        .on_disabled_hover_text(command.tip(state))
                        .clicked()
                        && let Some(action) = command.action_now(state)
                    {
                        state.push(action);
                    }
                }
            }
            Selection::Vertex(_) | Selection::Reference(_) => {}
            Selection::Body => {
                ui.label(
                    egui::RichText::new(
                        "The viewport shows every dimension that builds the body. Double-click one to edit it.",
                    )
                    .size(theme::text::SMALL)
                    .color(theme::muted()),
                );
            }
        });
        let _ = fmt_mm(0.0);
    });
}

fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let inner = egui::Frame::new()
        .fill(theme::chip())
        .stroke(Stroke::new(1.0, theme::line().gamma_multiply(0.4)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 6 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (bar, _) = ui.allocate_exact_size(vec2(3.0, 13.0), Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(2), theme::accent());
                ui.label(
                    egui::RichText::new(title).family(theme::semibold()).size(theme::text::LABEL).color(theme::ink()),
                );
            });
            ui.add_space(2.0);
            add(ui)
        })
        .inner;
    ui.add_space(6.0);
    inner
}

/// The part number field while it has the keyboard. It is asked for in the pass after it
/// was drawn, so a field that left the screen holds nothing.
#[derive(Clone)]
pub struct PartNumberDraft {
    document: soliddraft_document::DocumentId,
    pass: u64,
    text: String,
}

impl PartNumberDraft {
    /// egui drops the focus on Escape before the shortcuts run, so they ask this to leave
    /// that Escape to the field.
    pub(crate) fn has_keyboard(&self, ctx: &egui::Context) -> bool {
        self.pass + 1 >= ctx.cumulative_pass_nr()
    }
}

/// The part's number, which a bill of materials lists it under: a text property of the
/// selected configuration. Left empty, the bill shows the file name.
pub(crate) fn part_panel(ui: &mut egui::Ui, state: &mut AppState) {
    let properties = state.doc.model().resolved_properties();
    let current = properties.get(PART_NUMBER).cloned().unwrap_or_default();
    let document = state.doc.instance();
    let draft = state.part_number.take().filter(|d| d.document == document && d.has_keyboard(ui.ctx()));
    let mut text = draft.as_ref().map_or_else(|| current.clone(), |d| d.text.clone());
    let field = section(ui, "Part", |ui| {
        ui.label("Part number");
        let field = ui.add(crate::look::outlined(
            egui::TextEdit::singleline(&mut text).hint_text("File name").desired_width(f32::INFINITY),
        ));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Part number"));
        // A selected body says this in its own rows.
        if state.doc.selection.is_none()
            && let Some(line) = crate::fit::line(&state.doc)
        {
            hint(ui, &line);
        }
        field
    });
    // Escape keeps the number as it was.
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && (draft.is_some() || field.has_focus()) {
        field.surrender_focus();
        return;
    }
    if field.has_focus() {
        state.part_number = Some(PartNumberDraft { document, pass: ui.ctx().cumulative_pass_nr(), text });
        return;
    }
    if !field.lost_focus() || text.trim() == current {
        return;
    }
    let active = state.doc.model().active_configuration().cloned();
    let configuration = state
        .doc
        .model()
        .configuration_names()
        .into_iter()
        .find(|(id, _)| Some(id) == active.as_ref())
        .map_or_else(|| DEFAULT_ROW.to_owned(), |(_, name)| name);
    let edit = Edit::Property { configuration, name: PART_NUMBER.into(), text: text.trim().to_owned() };
    if let Err(error) = state.doc.apply(Command::EditParameters(edit)) {
        state.note(error, crate::state::NoteKind::Error);
    }
}

fn material_panel(ui: &mut egui::Ui, state: &mut AppState) {
    static CATALOG: std::sync::OnceLock<soliddraft_materials::Catalog> = std::sync::OnceLock::new();
    let catalog = CATALOG.get_or_init(soliddraft_materials::Catalog::built_in);
    let current = state.doc.material();
    let mut selected = state.doc.material_assignment().cloned();
    let before = selected.clone();
    let mut error = None;
    section(ui, "Material", |ui| {
        if ui.button("Material library…").clicked() {
            state.material_dialog = Some(crate::material_dialog::Dialog::new(&state.doc, None));
        }
        egui::ComboBox::from_label("Part material")
            .selected_text(current.map_or("Unassigned", |m| m.name.as_str()))
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut selected,
                    None,
                    if state.doc.model().active_configuration().is_some() {
                        "Use inherited material"
                    } else {
                        "Unassigned"
                    },
                );
                for (_, material) in catalog.materials() {
                    ui.selectable_value(&mut selected, Some(material.id.clone()), &material.name);
                }
            });
        if let Some(material) = current {
            match material.density_kg_m3 {
                Some(density) => {
                    ui.label(format!("Density: {density} kg/m³"));
                }
                None => {
                    ui.label("Density: unknown");
                }
            }
        }
        if let Some(index) = state.doc.display_index() {
            let id = state.doc.features[index].id;
            if ui.button("Calculate mass").clicked() {
                error = state.mass.request(&state.doc, id, ui.ctx()).err();
            }
            if state.doc.proof_state().current_proved_display()
                && let Some(body) = state.doc.display_body()
                && let Some(properties) = crate::measure::mass::cached(&state.doc, body)
            {
                if let Some(words) = state.doc.kernel_body_accuracy_words(body) {
                    hint(ui, &words);
                }
                ui.label(format!("Volume: {}", properties.volume.text(3, "mm³")));
                let material =
                    state.doc.model().body_material(state.doc.active_body, state.doc.model().active_configuration());
                match soliddraft_materials::mass::of_body(&properties, material) {
                    Ok(mass) => {
                        ui.label(format!("Mass: {}", mass.kg.text(6, "kg")));
                    }
                    Err(why) => {
                        ui.label(format!("Mass: {why}"));
                    }
                }
            }
            if let Some(message) = state.mass.message(&state.doc, id) {
                hint(ui, &crate::measure::mass::refusal(message));
            }
        }
    });
    if let Some(error) = error {
        state.note(error, crate::state::NoteKind::Error);
    }
    if selected != before {
        let material = selected.as_ref().and_then(|id| catalog.material(id)).map(|(_, m)| m.clone());
        let appearance = material.as_ref().and_then(|m| catalog.default_appearance_of(m)).cloned();
        if let Err(error) = state.doc.set_material(material, appearance) {
            state.note(error, crate::state::NoteKind::Error);
        }
    }
}

/// Colours one click away, with the names their appearances take.
const SWATCHES: [(&str, [u8; 3]); 10] = [
    ("Red", [198, 40, 40]),
    ("Orange", [239, 108, 0]),
    ("Yellow", [249, 190, 37]),
    ("Green", [46, 125, 50]),
    ("Teal", [0, 131, 143]),
    ("Blue", [21, 101, 192]),
    ("Purple", [106, 27, 154]),
    ("Graphite", [55, 61, 69]),
    ("Silver", [176, 182, 190]),
    ("White", [244, 244, 244]),
];

/// How transparent "Transparent" makes an opaque surface, and the most the slider allows,
/// so a part never disappears altogether.
const FIRST_TRANSPARENCY: f32 = 0.6;
const MOST_TRANSPARENCY: f32 = 0.9;

/// `from` in another colour and opacity, keeping its finish. The id names everything
/// that differs from a plain opaque dielectric, so two different looks never share an
/// id in the part's copies.
pub(crate) fn painted(from: &Appearance, colour: Srgb, opacity: f32) -> Appearance {
    let opacity = (opacity.clamp(1.0 - MOST_TRANSPARENCY, 1.0) * 100.0).round() / 100.0;
    let transparency = ((1.0 - opacity) * 100.0).round() as u32;
    let hex = colour.to_string();
    let mut id = format!("custom-{}", hex.trim_start_matches('#'));
    if transparency > 0 {
        id.push_str(&format!("-t{transparency}"));
    }
    if from.metallic != 0.0 || from.roughness != 0.5 {
        id.push_str(&format!("-m{}-r{}", from.metallic, from.roughness));
    }
    if from.emissive != Srgb::BLACK {
        id.push_str(&format!("-e{}", from.emissive.to_string().trim_start_matches('#')));
    }
    let colour_name = SWATCHES
        .iter()
        .find(|(_, c)| Srgb::new(c[0], c[1], c[2]) == colour)
        .map_or(hex.clone(), |(n, _)| (*n).to_owned());
    let name = if transparency > 0 { format!("{colour_name}, {transparency}% transparent") } else { colour_name };
    Appearance { id: AppearanceId(id), name, base_color: colour, opacity, ..from.clone() }
}

/// Applies a colour or transparency still being dragged once the pointer lets go, as one
/// undo step.
fn settle_appearance(ui: &egui::Ui, state: &mut AppState) {
    if ui.ctx().input(|i| i.pointer.any_down()) {
        return;
    }
    let Some((target, appearance)) = state.doc.appearance_preview() else { return };
    let (target, appearance) = (target.clone(), appearance.cloned());
    if let Err(error) = state.doc.set_appearance(target, appearance) {
        state.note(error, crate::state::NoteKind::Error);
    }
}

/// Colour and transparency of the part, or of one face. A swatch, the Transparent box
/// and the reset button apply at once; the colour picker and the slider show their
/// value while dragged and apply it when the pointer lets go.
fn appearance_panel(ui: &mut egui::Ui, state: &mut AppState, target: AppearanceTarget, face: Option<FaceId>) {
    let body = if let AppearanceTarget::Body { body } = &target { Some(*body) } else { None };
    let shown = state.doc.shown_appearance_at(face, body);
    let own = state.doc.has_own_appearance(&target);
    let dragging = ui.ctx().input(|i| i.pointer.any_down());
    let mut apply: Option<Option<Appearance>> = None;
    let mut preview: Option<Appearance> = None;
    let mut remove = false;
    let mut changed = |a: Appearance, from_pointer: bool| {
        if from_pointer && dragging {
            preview = Some(a);
        } else {
            apply = Some(Some(a));
        }
    };
    section(ui, "Appearance", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (name, [r, g, b]) in SWATCHES {
                let colour = Srgb::new(r, g, b);
                let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                let current = shown.base_color == colour;
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(4), egui::Color32::from_rgb(r, g, b));
                let edge = if current {
                    Stroke::new(2.0, theme::accent())
                } else if response.hovered() {
                    Stroke::new(1.0, theme::ink())
                } else {
                    Stroke::new(1.0, theme::line())
                };
                painter.rect_stroke(rect, CornerRadius::same(4), edge, egui::StrokeKind::Inside);
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, current, name));
                if response.on_hover_text(name).clicked() {
                    changed(painted(&shown, colour, shown.opacity), false);
                }
            }
            let mut rgb = [shown.base_color.r, shown.base_color.g, shown.base_color.b];
            let picker = egui::color_picker::color_edit_button_srgb(ui, &mut rgb).on_hover_text("Any colour");
            picker.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, true, "Custom colour"));
            if picker.changed() {
                changed(painted(&shown, Srgb::new(rgb[0], rgb[1], rgb[2]), shown.opacity), true);
            }
        });
        ui.add_space(2.0);
        let mut transparent = shown.opacity < 1.0;
        if crate::look::tick(ui, &mut transparent, "Transparent").changed() {
            let opacity = if transparent { 1.0 - FIRST_TRANSPARENCY } else { 1.0 };
            changed(painted(&shown, shown.base_color, opacity), false);
        }
        if transparent {
            let mut percent = ((1.0 - shown.opacity) * 100.0).round();
            let slider = ui.add(
                crate::number_field::NumberSlider::new(&mut percent, 10.0..=MOST_TRANSPARENCY * 100.0)
                    .step_by(1.0)
                    .fixed_decimals(0)
                    .suffix("%")
                    .text("Transparency"),
            );
            if slider.changed() {
                changed(painted(&shown, shown.base_color, 1.0 - percent / 100.0), true);
            }
        }
        if own {
            let reset = match target {
                AppearanceTarget::Face { .. } => "Use the part's appearance",
                _ => "Remove colour",
            };
            remove = ui.button(reset).clicked();
        }
    });
    if remove {
        apply = Some(None);
    }
    if state.doc.appearance_gesture_void() {
        return;
    }
    if let Some(appearance) = apply {
        if let Err(error) = state.doc.set_appearance(target, appearance) {
            state.note(error, crate::state::NoteKind::Error);
        }
    } else if let Some(appearance) = preview {
        state.doc.preview_appearance(target, Some(appearance));
    }
}

pub(crate) fn show_appearance_editor(ctx: &egui::Context, state: &mut AppState) {
    let Some((document, target)) = state.appearance_editor.take() else { return };
    if state.doc.instance() != document {
        return;
    }
    let face = match &target {
        AppearanceTarget::Face { face } => {
            let found = state
                .doc
                .model()
                .live_bodies()
                .into_iter()
                .find_map(|(_, body)| state.doc.model().resolve_face(face, body).ok());
            if found.is_none() {
                return;
            }
            found
        }
        _ => None,
    };
    let title = format!("{} appearance", appearance_place(&state.doc, &target).0);
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new("appearance_editor"))
        .open(&mut open)
        .default_width(300.0)
        .beside(ctx, state.viewport.rect)
        .show(ctx, |ui| {
            if let Some(display) = state.doc.display_state() {
                ui.label(format!("Display state: {}", display.name));
            }
            settle_appearance(ui, state);
            appearance_panel(ui, state, target.clone(), face);
            if !ctx.input(|i| i.pointer.any_down()) {
                state.doc.release_appearance_gesture();
            }
        });
    if open {
        state.appearance_editor = Some((document, target));
    }
}

fn appearance_place(doc: &crate::document::Document, target: &AppearanceTarget) -> (&'static str, String) {
    match target {
        AppearanceTarget::Part => ("Part", doc.name.clone()),
        AppearanceTarget::Body { body } => ("Body", doc.body_name(*body)),
        AppearanceTarget::Face { face } => ("Face", face.label.to_string()),
        AppearanceTarget::Feature { feature } => {
            ("Feature", doc.model().feature(*feature).map_or_else(|| feature.to_string(), |f| f.name.clone()))
        }
    }
}

pub(crate) fn appearances(ui: &mut egui::Ui, state: &mut AppState) {
    use soliddraft_document::{ConfigScope, DisplayStateId};

    enum Layer {
        Base(ConfigScope),
        Display(DisplayStateId, String),
    }

    crate::look::fold("Appearance overrides").show(ui, |ui| {
        let data = state.doc.model().materials();
        let mut rows = Vec::new();
        for assignment in &data.appearances {
            if let Some(appearance) = data.snapshots.appearance(&assignment.appearance) {
                rows.push((assignment.target.clone(), appearance.clone(), Layer::Base(assignment.scope.clone())));
            }
        }
        for display in data.display_states.states() {
            for (target, appearance) in &display.view.appearances {
                rows.push((
                    target.clone(),
                    appearance.clone(),
                    Layer::Display(display.id.clone(), display.name.clone()),
                ));
            }
        }
        rows.sort_by(|a, b| a.1.name.cmp(&b.1.name).then_with(|| a.1.id.cmp(&b.1.id)));
        if rows.is_empty() {
            ui.label("No appearance overrides");
        }
        let mut last = None;
        let mut remove = None;
        for (i, (target, appearance, layer)) in rows.iter().enumerate() {
            if last != Some(&appearance.id) {
                let c = appearance.base_color;
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, egui::Color32::from_rgb(c.r, c.g, c.b));
                    ui.strong(&appearance.name);
                });
                last = Some(&appearance.id);
            }
            let (level, name) = appearance_place(&state.doc, target);
            let context = match layer {
                Layer::Display(_, name) => name.clone(),
                Layer::Base(ConfigScope::All) => "All configurations".to_owned(),
                Layer::Base(ConfigScope::Only(configs)) => state
                    .doc
                    .model()
                    .named_configurations()
                    .filter_map(|(id, name)| configs.contains(id).then_some(name))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{level} · {name} · {context}"));
                    if ui.small_button("Remove colour").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            let (target, _, layer) = rows.swap_remove(i);
            let result = match layer {
                Layer::Base(scope) => state.doc.set_base_appearance(target, None, scope),
                Layer::Display(id, _) => {
                    let mut states = state.doc.display_states().clone();
                    let mut display = states
                        .states()
                        .iter()
                        .find(|display| display.id == id)
                        .expect("the state listed by this panel")
                        .clone();
                    display.view.paint(target, None);
                    states.put(display).and_then(|_| state.doc.change_display_states(states))
                }
            };
            if let Err(error) = result {
                state.note(error, crate::state::NoteKind::Error);
            }
        }
    });
}
