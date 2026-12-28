//! The Hole form's sections. A hole has one form, the feature panel every feature uses, with
//! its OK, Cancel and Preview; this gives it the Type and Positions tabs and their sections,
//! as the SOLIDWORKS Hole Wizard's PropertyManager has them.

use crate::document::{HoleParams, HolePickTarget, HoleWizardTab, UnresolvedEnd, fmt_mm};
use crate::feature_panel;
use crate::state::{AppAction, AppState, EditorParams, NoteKind, Tool};
use crate::theme;
use egui::{CornerRadius, RichText, Stroke, vec2};
use soliddraft_kernel_api::{HoleDepth, HoleHead, HoleTip};
use soliddraft_model::hole_wizard::{
    CalloutParam, CalloutTolerance, CountersinkOption, HoleEndCondition, HoleFit, HoleStandard, HoleType,
    ToleranceMode, fastener_tables,
};

/// Sentinel feature id used when an inline position sketch of a hole is open in the viewport
/// sketcher before the hole is committed.
pub const INLINE_POSITION_SKETCH_ID: u64 = u64::MAX - 17;

/// The form kind the feature panel keeps its folded sections under.
const KIND: &str = "hole";

/// The Type and Positions tabs, under the form's message.
pub(crate) fn tabs(ui: &mut egui::Ui, state: &mut AppState) {
    let is_inline_sketch = position_sketch_open(state);
    let mut close_sketch = false;
    let Some(editor) = state.editor.as_mut() else { return };
    let EditorParams::Hole(params) = &mut editor.params else { return };
    if !editor.off_face.is_empty() {
        crate::look::warning(ui, off_face_message(&editor.off_face));
    }
    let point_count = params.points.len();
    ui.horizontal(|ui| {
        let type_selected = params.wizard_tab == HoleWizardTab::Type;
        let pos_selected = params.wizard_tab == HoleWizardTab::Positions;
        let type_btn = ui.selectable_label(type_selected, "Type");
        type_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Hole Wizard Type tab"));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Hole Wizard Type tab", type_btn.rect);
        if type_btn.clicked() && !type_selected {
            params.wizard_tab = HoleWizardTab::Type;
            params.picking_target = None;
            close_sketch = is_inline_sketch;
        }
        let pos_btn = ui.selectable_label(pos_selected, format!("Positions ({point_count})"));
        pos_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Hole Wizard Positions tab"));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Hole Wizard Positions tab", pos_btn.rect);
        if pos_btn.clicked() && !pos_selected {
            params.wizard_tab = HoleWizardTab::Positions;
            params.picking_target = None;
            params.ensure_position_sketch();
        }
    });
    if close_sketch {
        state.push(AppAction::Hole(crate::app::HoleAction::ClosePositionSketch));
    }
}

/// Whether the hole's position sketch is open in the viewport.
pub(crate) fn position_sketch_open(state: &AppState) -> bool {
    state.sketch.as_ref().is_some_and(|s| s.feature == INLINE_POSITION_SKETCH_ID)
}

/// What the form says while positions lie off the face: which, numbered as the list is.
pub(crate) fn off_face_message(off: &[usize]) -> String {
    let numbers: Vec<String> = off.iter().map(|i| (i + 1).to_string()).collect();
    let named = match numbers.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("Positions {} and {last} are", rest.join(", ")),
        _ => format!("Position {} is", numbers.join("")),
    };
    format!("{named} off the face. Move onto the face, unless a hole is meant there.")
}

/// The sections of the open tab, in the form's scroll area.
pub(crate) fn sections(ui: &mut egui::Ui, state: &mut AppState) {
    let is_inline_sketch = position_sketch_open(state);
    let mut actions: Vec<AppAction> = Vec::new();
    let mut note: Option<(String, NoteKind)> = None;
    let folds = &mut state.feature_panel;
    let Some(editor) = state.editor.as_mut() else { return };
    let off_face = editor.off_face.clone();
    let EditorParams::Hole(params) = &mut editor.params else { return };
    let changed = match params.wizard_tab {
        HoleWizardTab::Type => show_type_tab(ui, params, folds, &mut note),
        HoleWizardTab::Positions => {
            show_positions_tab(ui, params, folds, &off_face, is_inline_sketch, &mut actions, &mut note)
        }
    };
    if changed && let Some(ed) = state.editor.as_mut() {
        ed.refresh(&state.doc);
    }
    if let Some((msg, kind)) = note {
        state.note(msg, kind);
    }
    for action in actions {
        state.push(action);
    }
}

pub(crate) fn diameter_name(params: &HoleParams) -> &'static str {
    if params.thread.is_some() { "Drill" } else { "Diameter" }
}

/// The hole's own diameter, for the section and for the number box. True when it changed.
pub(crate) fn diameter(ui: &mut egui::Ui, params: &mut HoleParams) -> bool {
    let before = params.diameter;
    crate::feature_forms::mm(ui, diameter_name(params), &mut params.diameter);
    let changed = params.diameter != before;
    if changed && let Some(wizard) = params.wizard.as_mut() {
        wizard.custom_sizing = true;
    }
    changed
}

/// The depth of a blind hole, for the section and for the number box. True when it changed.
pub(crate) fn depth(ui: &mut egui::Ui, params: &mut HoleParams) -> bool {
    let Some(before) = params.blind_depth() else { return false };
    let mut depth = before;
    let field = crate::number_field::NumberField::new(&mut depth).speed(0.5).range(0.1..=5000.0);
    crate::feature_forms::number(ui, "Depth", "mm", field.holds("hole depth"));
    if depth == before {
        return false;
    }
    params.depth = HoleDepth::Blind { depth };
    if let Some(wizard) = params.wizard.as_mut() {
        wizard.end_condition = HoleEndCondition::Blind { depth };
    }
    true
}

/// One foldable section of the form, with the header the other feature forms have.
fn section(
    ui: &mut egui::Ui,
    folds: &mut feature_panel::State,
    title: &'static str,
    default_open: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    let mut open = folds.is_open(KIND, title, default_open);
    feature_panel::section_header(ui, title, &mut open, None);
    folds.set_open(KIND, title, open);
    if open {
        egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 0, top: 2, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    }
}

/// The Type tab. Before the person first touches the wizard, a hole has no wizard
/// specification; the tab then shows the one its values amount to, which becomes the
/// hole's own once anything in the tab changes.
fn show_type_tab(
    ui: &mut egui::Ui,
    params: &mut HoleParams,
    folds: &mut feature_panel::State,
    note: &mut Option<(String, NoteKind)>,
) -> bool {
    if params.wizard.is_some() {
        return show_type_tab_fields(ui, params, folds, note);
    }
    let derived = params.derived_wizard();
    let mut shown = params.clone();
    shown.wizard = Some(derived.clone());
    let changed = show_type_tab_fields(ui, &mut shown, folds, note);
    if !changed && shown.wizard.as_ref() == Some(&derived) {
        shown.wizard = None;
    }
    *params = shown;
    changed
}

fn show_type_tab_fields(
    ui: &mut egui::Ui,
    params: &mut HoleParams,
    folds: &mut feature_panel::State,
    note: &mut Option<(String, NoteKind)>,
) -> bool {
    let mut changed = false;

    section(ui, folds, "Hole Type", true, |ui| {
        let current_type = params.wizard.as_ref().map(|w| w.hole_type).unwrap_or_else(|| {
            if params.thread.is_some() {
                HoleType::StraightTap
            } else if matches!(params.head, Some(HoleHead::Counterbore { .. })) {
                HoleType::Counterbore
            } else if matches!(params.head, Some(HoleHead::Countersink { .. })) {
                HoleType::Countersink
            } else {
                HoleType::Simple
            }
        });

        // 2 rows x 4 columns of hole type tiles.
        let tile_w = ((ui.available_width() - 12.0) / 4.0).max(54.0);
        for row in HoleType::ALL.chunks(4) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for &ty in row {
                    let selected = params.wizard.is_some() && current_type == ty;
                    let fill = if selected { theme::accent_soft() } else { theme::field_bg() };
                    let stroke = if selected {
                        Stroke::new(1.5, theme::accent())
                    } else {
                        Stroke::new(1.0, theme::line_strong())
                    };
                    let btn = ui
                        .add_sized(
                            vec2(tile_w, 34.0),
                            egui::Button::new(
                                RichText::new(ty.short_label()).size(theme::text::SMALL).color(if selected {
                                    theme::accent()
                                } else {
                                    theme::ink()
                                }),
                            )
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text(match ty {
                            HoleType::TaperedTap => {
                                "Tapered Tap: the straight hole drilled before a pipe thread is tapped".to_owned()
                            }
                            _ => ty.label().to_owned(),
                        });
                    btn.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Hole type: {}", ty.label()))
                    });
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control(format!("Hole type: {}", ty.label()), btn.rect);
                    if btn.clicked() {
                        params.ensure_wizard().set_hole_type(ty);
                        params.apply_wizard_defaults();
                        changed = true;
                    }
                }
            });
            ui.add_space(2.0);
        }

        ui.add_space(4.0);

        // Standard combo box.
        let current_std = params.wizard.as_ref().map(|w| w.standard).unwrap_or(HoleStandard::Iso);
        let mut chosen_std = current_std;
        ui.label(RichText::new("Standard").size(theme::text::SMALL).color(theme::muted()));
        egui::ComboBox::from_id_salt("hw_standard")
            .width(ui.available_width())
            .truncate()
            .selected_text(chosen_std.label())
            .show_ui(ui, |ui| {
                for &std in &HoleStandard::ALL {
                    ui.selectable_value(&mut chosen_std, std, std.label()).on_hover_text(std.source_summary());
                }
            })
            .response
            .on_hover_text(chosen_std.source_summary())
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard Standard"));
        if chosen_std != current_std {
            params.ensure_wizard().set_standard(chosen_std);
            params.apply_wizard_defaults();
            changed = true;
        }

        // Fastener type combo box.
        let active_type = params.wizard.as_ref().map(|w| w.hole_type).unwrap_or(current_type);
        let tables = fastener_tables(chosen_std, active_type);
        let current_fastener =
            params.wizard.as_ref().map(|w| w.fastener.clone()).unwrap_or_else(|| tables[0].id.to_owned());
        let current_table = tables.iter().find(|t| t.id == current_fastener).unwrap_or(&tables[0]);
        let mut chosen_fastener = current_table.id.to_owned();
        ui.label(RichText::new("Type").size(theme::text::SMALL).color(theme::muted()));
        egui::ComboBox::from_id_salt("hw_fastener")
            .width(ui.available_width())
            .truncate()
            .selected_text(current_table.label)
            .show_ui(ui, |ui| {
                for t in tables {
                    ui.selectable_value(&mut chosen_fastener, t.id.to_owned(), t.label)
                        .on_hover_text(format!("Source: {}", t.citation));
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard Fastener Type"));
        if chosen_fastener != current_table.id {
            params.ensure_wizard().set_fastener(&chosen_fastener);
            params.apply_wizard_defaults();
            changed = true;
        }
        ui.label(
            RichText::new(format!("Ref: {}", current_table.citation)).size(theme::text::CAPTION).color(theme::muted()),
        );
    });
    section(ui, folds, "Thread", true, |ui| {
        let mut tapped = params.thread.is_some();
        let was = tapped;
        crate::feature_forms::noted_choice(
            ui,
            "Hole thread",
            &mut tapped,
            &[(false, "Plain".into()), (true, "Tapped".into())],
        );
        if tapped != was {
            // The coarse thread whose tap drill is nearest the hole as drawn; the drill then
            // becomes that tap drill.
            let size = soliddraft_model::thread::METRIC
                .iter()
                .min_by(|a, b| {
                    (a.coarse_drill - params.diameter).abs().total_cmp(&(b.coarse_drill - params.diameter).abs())
                })
                .expect("the thread table has sizes");
            params.set_thread(tapped.then(|| soliddraft_model::thread::HoleThread::coarse(size)));
            if let Some(w) = params.wizard.as_mut() {
                w.options.cosmetic_thread = tapped;
            }
            changed = true;
        }
        if let Some(mut thread) = params.thread.clone() {
            ui.horizontal(|ui| {
                ui.label("Size");
                crate::feature_forms::thread_size(ui, &mut thread);
            });
            ui.horizontal(|ui| {
                ui.label("Pitch");
                crate::feature_forms::thread_pitch(ui, &mut thread);
            });
            let before_class = thread.clone();
            ui.horizontal(|ui| {
                ui.label("Class");
                crate::feature_forms::thread_class(ui, &mut thread, soliddraft_model::thread::INTERNAL_CLASSES);
            });
            if params.thread.as_ref() != Some(&thread) {
                // Another class drills the same hole.
                if before_class != thread {
                    params.thread = Some(thread);
                } else {
                    params.set_thread(Some(thread));
                }
                changed = true;
            }
        }
        let full_depth = match params.depth {
            HoleDepth::Blind { depth } => depth,
            HoleDepth::Through => 2.0 * params.diameter.max(1.0),
        };
        if let Some(thread) = &mut params.thread {
            let mut full = thread.length.is_none();
            let cb = crate::look::tick(ui, &mut full, "Full depth");
            cb.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, full, "Full depth"));
            if cb.changed() {
                // A part-depth thread starts at twice the nominal diameter, or the hole's
                // depth when that is less.
                thread.length = (!full).then(|| (2.0 * thread.size).min(full_depth));
                changed = true;
            }
            if let Some(len) = &mut thread.length {
                let before = *len;
                ui.horizontal(|ui| {
                    ui.label("Thread depth");
                    let field = crate::number_field::NumberField::new(len).speed(0.5).range(0.5..=500.0);
                    crate::feature_forms::number(ui, "Thread depth", "mm", field);
                });
                changed |= *len != before;
            }
        }
        // A tap type's cosmetic thread is its thread, shown on the model and called out.
        if params.wizard.as_ref().is_some_and(|w| w.hole_type.is_tapped()) {
            let mut cos = params.wizard.as_ref().is_none_or(|w| w.options.cosmetic_thread);
            if crate::look::tick(ui, &mut cos, "Cosmetic thread").changed() {
                params.ensure_wizard().options.cosmetic_thread = cos;
                if cos {
                    let row = params.ensure_wizard().size_row();
                    params.thread = row.hole_thread(None);
                } else {
                    params.thread = None;
                }
                changed = true;
            }
        }
    });
    section(ui, folds, "Hole Specifications", true, |ui| {
        let (std, htype) =
            params.wizard.as_ref().map(|w| (w.standard, w.hole_type)).unwrap_or((HoleStandard::Iso, HoleType::Simple));
        let table =
            params.wizard.as_ref().map(|w| w.fastener_table()).unwrap_or_else(|| &fastener_tables(std, htype)[0]);
        let current_size =
            params.wizard.as_ref().map(|w| w.size.clone()).unwrap_or_else(|| table.sizes[0].name.to_owned());
        let mut chosen_size = current_size.clone();

        ui.label(RichText::new("Size").size(theme::text::SMALL).color(theme::muted()));
        egui::ComboBox::from_id_salt("hw_size")
            .width(ui.available_width())
            .truncate()
            .selected_text(&chosen_size)
            .show_ui(ui, |ui| {
                for row in table.sizes {
                    ui.selectable_value(&mut chosen_size, row.name.to_owned(), row.name);
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard Size"));
        if chosen_size != current_size {
            let w = params.ensure_wizard();
            w.size = chosen_size;
            params.apply_wizard_defaults();
            changed = true;
        }

        if htype.uses_fit() {
            let current_fit = params.wizard.as_ref().map(|w| w.fit).unwrap_or(HoleFit::Normal);
            let mut chosen_fit = current_fit;
            ui.label(RichText::new("Fit").size(theme::text::SMALL).color(theme::muted()));
            egui::ComboBox::from_id_salt("hw_fit")
                .width(ui.available_width())
                .truncate()
                .selected_text(chosen_fit.label())
                .show_ui(ui, |ui| {
                    for &fit in &HoleFit::ALL {
                        ui.selectable_value(&mut chosen_fit, fit, fit.label());
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard Fit"));
            if chosen_fit != current_fit {
                params.ensure_wizard().fit = chosen_fit;
                params.apply_wizard_defaults();
                changed = true;
            }
        }

        if htype.is_slot() {
            let mut length = params
                .wizard
                .as_ref()
                .and_then(|w| w.slot_length)
                .unwrap_or_else(|| table.sizes[0].default_slot_length_mm());
            let mut angle = params.wizard.as_ref().map(|w| w.slot_angle_deg).unwrap_or(0.0);
            ui.horizontal(|ui| {
                ui.label("Slot length");
                let r = ui.add(
                    crate::number_field::NumberField::new(&mut length).speed(0.5).range(0.1..=1000.0).suffix(" mm"),
                );
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Slot length"));
                if r.changed() {
                    params.ensure_wizard().slot_length = Some(length);
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Slot angle");
                let r = ui.add(
                    crate::number_field::NumberField::new(&mut angle).speed(1.0).range(-360.0..=360.0).suffix("°"),
                );
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Slot angle"));
                if r.changed() {
                    params.ensure_wizard().slot_angle_deg = angle;
                    changed = true;
                }
            });
        }

        ui.horizontal(|ui| {
            ui.label(diameter_name(params));
            changed |= diameter(ui, params);
        });

        ui.add_space(2.0);
        crate::look::tick(ui, &mut params.show_custom_sizing, "Show custom sizing");

        if params.show_custom_sizing {
            let mut mark_custom = false;
            match &mut params.head {
                Some(HoleHead::Counterbore { diameter, depth }) => {
                    ui.horizontal(|ui| {
                        ui.label("CBore dia");
                        let r = ui.add(
                            crate::number_field::NumberField::new(diameter)
                                .speed(0.1)
                                .range(0.2..=600.0)
                                .fixed_decimals(3)
                                .suffix(" mm"),
                        );
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Wizard counterbore diameter")
                        });
                        if r.changed() {
                            mark_custom = true;
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("CBore depth");
                        let r = ui.add(
                            crate::number_field::NumberField::new(depth)
                                .speed(0.1)
                                .range(0.1..=500.0)
                                .fixed_decimals(3)
                                .suffix(" mm"),
                        );
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Wizard counterbore depth")
                        });
                        if r.changed() {
                            mark_custom = true;
                            changed = true;
                        }
                    });
                }
                Some(HoleHead::Countersink { diameter, angle_deg }) => {
                    ui.horizontal(|ui| {
                        ui.label("CSink dia");
                        let r = ui.add(
                            crate::number_field::NumberField::new(diameter)
                                .speed(0.1)
                                .range(0.2..=600.0)
                                .fixed_decimals(3)
                                .suffix(" mm"),
                        );
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Wizard countersink diameter")
                        });
                        if r.changed() {
                            mark_custom = true;
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("CSink angle");
                        let r = ui.add(
                            crate::number_field::NumberField::new(angle_deg).speed(1.0).range(10.0..=175.0).suffix("°"),
                        );
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Wizard countersink angle")
                        });
                        if r.changed() {
                            mark_custom = true;
                            changed = true;
                        }
                    });
                }
                None => {}
            }

            if mark_custom {
                params.ensure_wizard().custom_sizing = true;
            }

            let restore = ui.button("Restore Default Values");
            restore.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Restore Default Values"));
            if restore.clicked() {
                params.ensure_wizard();
                params.restore_wizard_defaults();
                changed = true;
            }
        }
    });
    section(ui, folds, "End Condition", true, |ui| {
        let current_end =
            params.wizard.as_ref().map(|w| w.end_condition.clone()).unwrap_or_else(|| match params.depth {
                HoleDepth::Through => HoleEndCondition::ThroughAll,
                HoleDepth::Blind { depth } => HoleEndCondition::Blind { depth },
            });
        // A target mode chosen before its target was picked shows as chosen.
        let end_kind = match (params.unresolved_end, &current_end) {
            (Some(UnresolvedEnd::UpToVertex), _) => 3,
            (Some(UnresolvedEnd::UpToSurface), _) => 4,
            (Some(UnresolvedEnd::OffsetFromSurface { .. }), _) => 5,
            (None, HoleEndCondition::Blind { .. }) => 0,
            (None, HoleEndCondition::ThroughAll) => 1,
            (None, HoleEndCondition::UpToNext) => 2,
            (None, HoleEndCondition::UpToVertex { .. }) => 3,
            (None, HoleEndCondition::UpToSurface { .. }) => 4,
            (None, HoleEndCondition::OffsetFromSurface { .. }) => 5,
        };
        let mut chosen_kind = end_kind;
        let labels = ["Blind", "Through All", "Up To Next", "Up To Vertex", "Up To Surface", "Offset From Surface"];
        egui::ComboBox::from_id_salt("hw_end_combo")
            .width(ui.available_width())
            .truncate()
            .selected_text(labels[chosen_kind])
            .show_ui(ui, |ui| {
                for (i, label) in labels.iter().enumerate() {
                    ui.selectable_value(&mut chosen_kind, i, *label);
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard End Condition"));

        if chosen_kind != end_kind {
            // A new mode drops the last mode's pending pick. A target mode keeps the
            // target face it already has; otherwise it waits for its target, and the
            // next pick of a face or vertex is that target.
            params.picking_target = None;
            params.unresolved_end = None;
            let target_face = match &current_end {
                HoleEndCondition::UpToSurface { face } | HoleEndCondition::OffsetFromSurface { face, .. } => {
                    Some(face.clone())
                }
                _ => None,
            };
            let wait = |params: &mut HoleParams, end: UnresolvedEnd| {
                params.picking_target = Some(end.pick());
                params.unresolved_end = Some(end);
                None
            };
            let next_end = match chosen_kind {
                0 => Some(HoleEndCondition::Blind { depth: 10.0 }),
                1 => Some(HoleEndCondition::ThroughAll),
                2 => Some(HoleEndCondition::UpToNext),
                3 => wait(params, UnresolvedEnd::UpToVertex),
                4 => match target_face {
                    Some(face) => Some(HoleEndCondition::UpToSurface { face }),
                    None => wait(params, UnresolvedEnd::UpToSurface),
                },
                _ => match target_face {
                    Some(face) => {
                        Some(HoleEndCondition::OffsetFromSurface { face, offset: 5.0, reverse_offset: false })
                    }
                    None => wait(params, UnresolvedEnd::OffsetFromSurface { offset: 5.0, reverse_offset: false }),
                },
            };
            if let Some(next_end) = next_end {
                params.depth = match &next_end {
                    HoleEndCondition::Blind { depth } => HoleDepth::Blind { depth: *depth },
                    _ => HoleDepth::Through,
                };
                params.ensure_wizard().end_condition = next_end;
            }
            changed = true;
        }

        if let Some(end) = params.unresolved_end.as_mut() {
            // The target is still to be picked: the hole is not built until it is.
            let target = end.pick();
            let picking = params.picking_target == Some(target);
            let prompt = match target {
                HolePickTarget::Vertex => "Click a vertex in viewport…",
                HolePickTarget::Surface => "Click target planar face…",
            };
            let pick = ui.selectable_label(picking, prompt);
            pick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, picking, "Wizard Target"));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Wizard Target", pick.rect);
            if pick.clicked() {
                params.picking_target = if picking { None } else { Some(target) };
            }
            if let UnresolvedEnd::OffsetFromSurface { offset, reverse_offset } = end {
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    ui.add(crate::number_field::NumberField::new(offset).speed(0.5).range(0.0..=5000.0).suffix(" mm"));
                });
                crate::look::tick(ui, reverse_offset, "Reverse offset");
            }
            ui.label(RichText::new(end.refusal()).size(theme::text::SMALL).color(theme::muted()));
        } else if let Some(w) = params.wizard.as_mut() {
            match &mut w.end_condition {
                HoleEndCondition::Blind { .. } => {
                    changed |= ui
                        .horizontal(|ui| {
                            ui.label("Depth");
                            depth(ui, params)
                        })
                        .inner;
                }
                HoleEndCondition::UpToVertex { vertex } => {
                    let picking = params.picking_target == Some(HolePickTarget::Vertex);
                    if ui
                        .selectable_label(
                            picking,
                            if vertex.label.is_empty() { "Click a vertex in viewport…" } else { &vertex.label },
                        )
                        .clicked()
                    {
                        params.picking_target = if picking { None } else { Some(HolePickTarget::Vertex) };
                    }
                }
                HoleEndCondition::UpToSurface { face } => {
                    let picking = params.picking_target == Some(HolePickTarget::Surface);
                    if ui
                        .selectable_label(picking, if picking { "Click target planar face…" } else { &face.label })
                        .clicked()
                    {
                        params.picking_target = if picking { None } else { Some(HolePickTarget::Surface) };
                    }
                }
                HoleEndCondition::OffsetFromSurface { face, offset, reverse_offset } => {
                    let picking = params.picking_target == Some(HolePickTarget::Surface);
                    if ui
                        .selectable_label(picking, if picking { "Click target planar face…" } else { &face.label })
                        .clicked()
                    {
                        params.picking_target = if picking { None } else { Some(HolePickTarget::Surface) };
                    }
                    ui.horizontal(|ui| {
                        ui.label("Offset");
                        if ui
                            .add(
                                crate::number_field::NumberField::new(offset)
                                    .speed(0.5)
                                    .range(0.0..=5000.0)
                                    .suffix(" mm"),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    if crate::look::tick(ui, reverse_offset, "Reverse offset").changed() {
                        changed = true;
                    }
                }
                HoleEndCondition::ThroughAll | HoleEndCondition::UpToNext => {}
            }
        }
        if let Some(w) = params.wizard.as_mut()
            && crate::look::tick(ui, &mut w.flip_direction, "Flip direction").changed()
        {
            changed = true;
        }
        let htype = params.wizard.as_ref().map(|w| w.hole_type).unwrap_or_else(|| params.derived_wizard().hole_type);
        // Every end but Through all can stop in the part, where the point is drilled or, for an
        // end that takes none, has to come off.
        let through =
            matches!(params.wizard.as_ref().map(|w| &w.end_condition), Some(HoleEndCondition::ThroughAll) | None)
                && matches!(params.depth, HoleDepth::Through)
                && params.unresolved_end.is_none();
        if !htype.is_slot() && (!through || matches!(params.tip, HoleTip::Cone { .. })) {
            let mut cone = matches!(params.tip, HoleTip::Cone { .. });
            if crate::look::tick(ui, &mut cone, "Drill-point tip").changed() {
                params.tip = if cone { HoleTip::Cone { angle_deg: 118.0 } } else { HoleTip::Flat };
                params.ensure_wizard().custom_sizing = true;
                changed = true;
            }
            let mut turned = false;
            if let HoleTip::Cone { angle_deg } = &mut params.tip {
                ui.horizontal(|ui| {
                    ui.label("Tip angle");
                    let field = crate::number_field::NumberField::new(angle_deg).speed(1.0).range(30.0..=179.0);
                    turned = ui.add(field.suffix("°")).changed();
                });
            }
            if turned {
                params.ensure_wizard().custom_sizing = true;
                changed = true;
            }
        }
    });
    let has_options = params.wizard.as_ref().is_some_and(|w| w.options != Default::default());
    section(ui, folds, "Options", has_options, |ui| {
        let htype = params.wizard.as_ref().map(|w| w.hole_type).unwrap_or(HoleType::Simple);

        // Head clearance
        if htype.has_counterbore() || htype.has_countersink() {
            let mut hc_on = params.wizard.as_ref().and_then(|w| w.options.head_clearance).is_some();
            if crate::look::tick(ui, &mut hc_on, "Head clearance").changed() {
                params.ensure_wizard().options.head_clearance = hc_on.then_some(0.5);
                changed = true;
            }
            if let Some(w) = params.wizard.as_mut()
                && let Some(hc) = &mut w.options.head_clearance
            {
                ui.horizontal(|ui| {
                    ui.label("Clearance");
                    if ui
                        .add(crate::number_field::NumberField::new(hc).speed(0.1).range(0.0..=100.0).suffix(" mm"))
                        .changed()
                    {
                        changed = true;
                    }
                });
            }
        }

        // Near side countersink
        let mut near_on = params.wizard.as_ref().and_then(|w| w.options.near_side_csk).is_some();
        if crate::look::tick(ui, &mut near_on, "Near side countersink").changed() {
            let default_dia = ((params.diameter + 1.5) * 10.0).round() / 10.0;
            params.ensure_wizard().options.near_side_csk =
                near_on.then_some(CountersinkOption { diameter: default_dia, angle_deg: 90.0 });
            changed = true;
        }
        if let Some(w) = params.wizard.as_mut()
            && let Some(csk) = &mut w.options.near_side_csk
        {
            changed |= csk_fields(ui, "near", csk);
        }

        // Under head countersink
        if htype.has_counterbore() {
            let mut under_on = params.wizard.as_ref().and_then(|w| w.options.under_head_csk).is_some();
            if crate::look::tick(ui, &mut under_on, "Under head countersink").changed() {
                let default_dia = ((params.diameter + 1.0) * 10.0).round() / 10.0;
                params.ensure_wizard().options.under_head_csk =
                    under_on.then_some(CountersinkOption { diameter: default_dia, angle_deg: 90.0 });
                changed = true;
            }
            if let Some(w) = params.wizard.as_mut()
                && let Some(csk) = &mut w.options.under_head_csk
            {
                changed |= csk_fields(ui, "under", csk);
            }
        }

        // Far side countersink
        let mut far_on = params.wizard.as_ref().and_then(|w| w.options.far_side_csk).is_some();
        if crate::look::tick(ui, &mut far_on, "Far side countersink").changed() {
            let default_dia = ((params.diameter + 1.5) * 10.0).round() / 10.0;
            params.ensure_wizard().options.far_side_csk =
                far_on.then_some(CountersinkOption { diameter: default_dia, angle_deg: 90.0 });
            changed = true;
        }
        if let Some(w) = params.wizard.as_mut()
            && let Some(csk) = &mut w.options.far_side_csk
        {
            changed |= csk_fields(ui, "far", csk);
        }
    });
    let has_stages = !params.stages.is_empty();
    section(ui, folds, "Stages", has_stages, |ui| changed |= stage_rows(ui, params));
    let has_tols = params.wizard.as_ref().is_some_and(|w| !w.tolerances.is_empty());
    section(ui, folds, "Tolerance / Precision", has_tols, |ui| {
        let all_params = [
            CalloutParam::Diameter,
            CalloutParam::Depth,
            CalloutParam::CounterboreDiameter,
            CalloutParam::CounterboreDepth,
            CalloutParam::CountersinkDiameter,
            CalloutParam::CountersinkAngle,
            CalloutParam::ThreadDepth,
            CalloutParam::SlotLength,
        ];
        egui::ComboBox::from_id_salt("hw_tol_param")
            .width(ui.available_width())
            .truncate()
            .selected_text(params.selected_callout_param.label())
            .show_ui(ui, |ui| {
                for p in all_params {
                    ui.selectable_value(&mut params.selected_callout_param, p, p.label());
                }
            });

        let target_param = params.selected_callout_param;
        let mut entry = params
            .wizard
            .as_ref()
            .and_then(|w| w.tolerance_for(target_param).cloned())
            .unwrap_or(CalloutTolerance { param: target_param, mode: ToleranceMode::None, precision: 2 });

        let mut entry_changed = false;
        let mode_idx = match &entry.mode {
            ToleranceMode::None => 0,
            ToleranceMode::Bilateral { .. } => 1,
            ToleranceMode::Symmetric { .. } => 2,
            ToleranceMode::Limit { .. } => 3,
            ToleranceMode::Fit { .. } => 4,
        };
        let mut chosen_mode = mode_idx;
        let mode_labels = ["None", "Bilateral", "Symmetric", "Limit", "Fit"];
        egui::ComboBox::from_id_salt("hw_tol_mode")
            .width(ui.available_width())
            .truncate()
            .selected_text(mode_labels[chosen_mode])
            .show_ui(ui, |ui| {
                for (i, l) in mode_labels.iter().enumerate() {
                    ui.selectable_value(&mut chosen_mode, i, *l);
                }
            });
        if chosen_mode != mode_idx {
            entry.mode = match chosen_mode {
                1 => ToleranceMode::Bilateral { upper: 0.1, lower: -0.05 },
                2 => ToleranceMode::Symmetric { plus_minus: 0.05 },
                3 => ToleranceMode::Limit { upper: 0.1, lower: -0.05 },
                4 => ToleranceMode::Fit { class: "H13".into() },
                _ => ToleranceMode::None,
            };
            entry_changed = true;
        }

        match &mut entry.mode {
            ToleranceMode::None => {}
            ToleranceMode::Bilateral { upper, lower } | ToleranceMode::Limit { upper, lower } => {
                ui.horizontal(|ui| {
                    ui.label("Upper");
                    entry_changed |=
                        ui.add(crate::number_field::NumberField::new(upper).speed(0.01).fixed_decimals(3)).changed();
                    ui.label("Lower");
                    entry_changed |=
                        ui.add(crate::number_field::NumberField::new(lower).speed(0.01).fixed_decimals(3)).changed();
                });
            }
            ToleranceMode::Symmetric { plus_minus } => {
                ui.horizontal(|ui| {
                    ui.label("±");
                    entry_changed |= ui
                        .add(
                            crate::number_field::NumberField::new(plus_minus)
                                .speed(0.01)
                                .range(0.0..=50.0)
                                .fixed_decimals(3),
                        )
                        .changed();
                });
            }
            ToleranceMode::Fit { class } => {
                ui.horizontal(|ui| {
                    ui.label("Fit class");
                    entry_changed |=
                        ui.add(crate::look::outlined(egui::TextEdit::singleline(class).desired_width(80.0))).changed();
                });
            }
        }

        ui.horizontal(|ui| {
            ui.label("Decimals");
            entry_changed |= ui.add(crate::number_field::NumberField::new(&mut entry.precision).range(0..=4)).changed();
        });

        if entry_changed {
            if matches!(entry.mode, ToleranceMode::None) && entry.precision == 2 {
                params.ensure_wizard().clear_tolerance(target_param);
            } else {
                params.ensure_wizard().set_tolerance(entry);
            }
            changed = true;
        }

        // Live drawing callout preview.
        if let Ok(model_hole) = params.to_preview_model() {
            let symbols = &soliddraft_drawing::library::template("iso-a3").style_file().symbols;
            let count = if model_hole.points.len() > 1 {
                format!("{}{} ", model_hole.points.len(), symbols.times)
            } else {
                String::new()
            };
            let preview = crate::drawing::part::format_hole_callout(&model_hole, &count, symbols);
            ui.add_space(4.0);
            ui.label(RichText::new("Callout preview").size(theme::text::SMALL).color(theme::muted()));
            egui::Frame::new()
                .fill(theme::field_bg())
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.label(RichText::new(preview).font(theme::mono(theme::text::SMALL)));
                });
        }
    });
    section(ui, folds, "Favorite", false, |ui| {
        let mut favorites = crate::settings::hole_favorites();
        let mut apply_idx: Option<usize> = None;
        let mut delete_idx: Option<usize> = None;

        let selected_text =
            if favorites.is_empty() { "No favorites saved".to_owned() } else { "Apply a favorite…".to_owned() };
        egui::ComboBox::from_id_salt("hw_fav_combo")
            .width(ui.available_width())
            .truncate()
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                for (i, fav) in favorites.iter().enumerate() {
                    let label = format!(
                        "{} ({} {} {})",
                        fav.name,
                        fav.spec.standard.label(),
                        fav.spec.size,
                        fav.spec.hole_type.short_label()
                    );
                    if ui.selectable_label(false, label).clicked() {
                        apply_idx = Some(i);
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Wizard Favorites"));

        if let Some(i) = apply_idx
            && let Some(fav) = favorites.get(i)
        {
            params.apply_favorite(fav);
            params.favorite_name = fav.name.clone();
            changed = true;
            *note = Some((format!("Applied favorite \"{}\"", fav.name), NoteKind::Info));
        }

        // The buttons take their own width first and the name field the rest, so the
        // row never asks for more than the panel has (a wider row grows the panel).
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let existing = favorites.iter().position(|f| f.name == params.favorite_name.trim());
                let del_btn = ui
                    .add_enabled(existing.is_some(), egui::Button::new("Delete"))
                    .on_hover_text("Delete the named favorite");
                del_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Delete favorite"));
                if del_btn.clicked() {
                    delete_idx = existing;
                }

                let save_btn = ui.button("Save").on_hover_text("Save or update this hole preset");
                save_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Save favorite"));
                if save_btn.clicked() {
                    let name = params.favorite_name.trim().to_owned();
                    if name.is_empty() {
                        *note = Some(("Enter a favorite name first".into(), NoteKind::Error));
                    } else {
                        let fav = params.to_favorite(name.clone());
                        if let Some(existing) = favorites.iter_mut().find(|f| f.name == name) {
                            *existing = fav;
                        } else {
                            favorites.push(fav);
                        }
                        match crate::settings::save_hole_favorites(&favorites) {
                            Ok(()) => *note = Some((format!("Saved favorite \"{name}\""), NoteKind::Ok)),
                            Err(e) => *note = Some((format!("Could not save favorite: {e}"), NoteKind::Error)),
                        }
                    }
                }

                let edit = ui.add_sized(
                    vec2(ui.available_width(), ui.spacing().interact_size.y),
                    crate::look::outlined(
                        egui::TextEdit::singleline(&mut params.favorite_name).hint_text("Preset name…"),
                    ),
                );
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Favorite name"));
            });
        });

        if let Some(i) = delete_idx {
            let removed = favorites.remove(i);
            match crate::settings::save_hole_favorites(&favorites) {
                Ok(()) => {
                    params.favorite_name.clear();
                    *note = Some((format!("Deleted favorite \"{}\"", removed.name), NoteKind::Info));
                }
                Err(e) => *note = Some((format!("Could not delete favorite: {e}"), NoteKind::Error)),
            }
        }
    });

    changed
}

/// The hole's stages, each end's from its mouth inward, with the controls that add,
/// change and remove them. A new stage at an end is wider than everything inside it.
fn stage_rows(ui: &mut egui::Ui, params: &mut HoleParams) -> bool {
    use soliddraft_model::hole_stack::{HoleSide, HoleStage, StageShape};
    let mut changed = false;
    let mut remove = None;
    for side in [HoleSide::Near, HoleSide::Far] {
        let end = match side {
            HoleSide::Near => "Near end",
            HoleSide::Far => "Far end",
        };
        ui.label(RichText::new(end).size(theme::text::LABEL).color(theme::muted()));
        for (index, stage) in params.stages.iter_mut().enumerate().filter(|(_, s)| s.side == side) {
            ui.push_id(("hw_stage", index), |ui| {
                ui.horizontal(|ui| {
                    let kinds = [("Bore", 0), ("Spotface", 1), ("Countersink", 2)];
                    let mut kind = match stage.shape {
                        StageShape::Bore { .. } => 0,
                        StageShape::Spotface { .. } => 1,
                        StageShape::Cone { .. } => 2,
                    };
                    let was = kind;
                    egui::ComboBox::from_id_salt("kind").width(96.0).selected_text(kinds[kind].0).show_ui(ui, |ui| {
                        for (label, value) in kinds {
                            ui.selectable_value(&mut kind, value, label);
                        }
                    });
                    if kind != was {
                        let diameter = stage.shape.diameter();
                        stage.shape = match kind {
                            0 => StageShape::Bore { diameter, depth: stage.shape.length().max(1.0) },
                            1 => StageShape::Spotface { diameter, depth: stage.shape.length().clamp(0.1, 1.0) },
                            _ => StageShape::Cone { diameter, angle_deg: 90.0 },
                        };
                        changed = true;
                    }
                    let name = |what: &str| format!("Stage {} {what}", index + 1);
                    match &mut stage.shape {
                        StageShape::Bore { diameter, depth } | StageShape::Spotface { diameter, depth } => {
                            ui.label("Ø");
                            let r = ui.add(
                                crate::number_field::NumberField::new(diameter)
                                    .speed(0.1)
                                    .range(0.2..=600.0)
                                    .suffix(" mm"),
                            );
                            let label = name("diameter");
                            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
                            changed |= r.changed();
                            ui.label("↧");
                            let r = ui.add(
                                crate::number_field::NumberField::new(depth)
                                    .speed(0.1)
                                    .range(0.01..=500.0)
                                    .suffix(" mm"),
                            );
                            let label = name("depth");
                            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
                            changed |= r.changed();
                        }
                        StageShape::Cone { diameter, angle_deg } => {
                            ui.label("Ø");
                            let r = ui.add(
                                crate::number_field::NumberField::new(diameter)
                                    .speed(0.1)
                                    .range(0.2..=600.0)
                                    .suffix(" mm"),
                            );
                            let label = name("diameter");
                            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
                            changed |= r.changed();
                            ui.label("∠");
                            let r = ui.add(
                                crate::number_field::NumberField::new(angle_deg)
                                    .speed(1.0)
                                    .range(10.0..=175.0)
                                    .suffix("°"),
                            );
                            let label = name("angle");
                            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
                            changed |= r.changed();
                        }
                    }
                    if ui.small_button("✕").on_hover_text("Remove this stage").clicked() {
                        remove = Some(index);
                    }
                });
            });
        }
        let add = match side {
            HoleSide::Near => "Add near stage",
            HoleSide::Far => "Add far stage",
        };
        if ui.button(add).clicked() {
            // Wider than everything already at this end, and than the head and the core.
            let head = match (side, params.head) {
                (
                    HoleSide::Near,
                    Some(HoleHead::Counterbore { diameter, .. } | HoleHead::Countersink { diameter, .. }),
                ) => diameter,
                _ => params.diameter,
            };
            let widest =
                params.stages.iter().filter(|s| s.side == side).map(|s| s.shape.diameter()).fold(head, f64::max);
            let diameter = ((widest + 4.0) * 10.0).round() / 10.0;
            // The widest stage of an end is at its mouth, so a new one goes first.
            params.stages.insert(0, HoleStage { side, shape: StageShape::Bore { diameter, depth: 1.0 } });
            changed = true;
        }
    }
    if let Some(index) = remove {
        params.stages.remove(index);
        changed = true;
    }
    changed
}

fn csk_fields(ui: &mut egui::Ui, salt: &str, csk: &mut CountersinkOption) -> bool {
    let mut changed = false;
    ui.push_id(salt, |ui| {
        ui.horizontal(|ui| {
            ui.label("Ø");
            changed |= ui
                .add(
                    crate::number_field::NumberField::new(&mut csk.diameter)
                        .speed(0.1)
                        .range(0.2..=600.0)
                        .suffix(" mm"),
                )
                .changed();
            ui.label("∠");
            changed |= ui
                .add(
                    crate::number_field::NumberField::new(&mut csk.angle_deg)
                        .speed(1.0)
                        .range(10.0..=175.0)
                        .suffix("°"),
                )
                .changed();
        });
    });
    changed
}

fn show_positions_tab(
    ui: &mut egui::Ui,
    params: &mut HoleParams,
    folds: &mut feature_panel::State,
    off_face: &[usize],
    is_inline_sketch: bool,
    actions: &mut Vec<AppAction>,
    note: &mut Option<(String, NoteKind)>,
) -> bool {
    let mut changed = false;

    // 1. Placement face section.
    ui.label(RichText::new("Placement face").family(theme::semibold()).size(theme::text::LABEL));
    match &params.face {
        Some(f) => {
            ui.label(RichText::new(&f.label).color(theme::accent()));
            ui.label(
                RichText::new(
                    "Click anywhere on the face in the viewport to place holes, or edit the position sketch.",
                )
                .size(theme::text::SMALL)
                .color(theme::muted()),
            );
        }
        None => {
            let words = "Click a planar face in the viewport to place holes (non-planar faces are refused).";
            ui.label(RichText::new(words).color(theme::muted()));
        }
    }

    ui.add_space(6.0);

    // 2. Live inline position sketch editor (better than SolidWorks: full sketch tools inside the feature!).
    section(ui, folds, "Position Sketch", true, |ui| {
        let status_text = params
            .position_sketch
            .as_ref()
            .map(|sk| match &sk.status {
                crate::sketch::SolveStatus::Empty => "Empty",
                crate::sketch::SolveStatus::UnderDefined => "Under defined",
                crate::sketch::SolveStatus::FullyDefined => "Fully defined",
                crate::sketch::SolveStatus::OverDefined { .. } => "Over defined",
                crate::sketch::SolveStatus::Failed(_) => "Solver failed",
            })
            .unwrap_or("Ready");
        ui.label(RichText::new(format!("Sketch status: {status_text}")).size(theme::text::SMALL).color(theme::muted()));

        let toggle_label = if is_inline_sketch {
            "Exit inline sketch tools"
        } else {
            "Edit position sketch (dimensions, relations, patterns)"
        };
        let btn = ui.add_enabled(params.face.is_some(), egui::Button::new(toggle_label));
        btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Toggle inline position sketch"));
        if btn.clicked() {
            params.ensure_position_sketch();
            if is_inline_sketch {
                actions.push(AppAction::Hole(crate::app::HoleAction::ClosePositionSketch));
            } else {
                actions.push(AppAction::Hole(crate::app::HoleAction::OpenPositionSketch));
            }
        }

        if is_inline_sketch {
            ui.add_space(4.0);
            ui.label(
                RichText::new("Sketch tools (live preview active)").size(theme::text::SMALL).color(theme::muted()),
            );
            ui.horizontal_wrapped(|ui| {
                for (label, tool) in [
                    ("Point", Tool::Point),
                    ("Select", Tool::Select),
                    ("Dimension", Tool::Dimension),
                    ("Centreline", Tool::Centreline),
                    ("Circle", Tool::Circle),
                    ("Linear Pat", Tool::LinearPattern),
                    ("Circular Pat", Tool::CircularPattern),
                ] {
                    if ui.small_button(label).clicked() {
                        actions.push(AppAction::SketchTool(tool));
                    }
                }
            });
        }
    });

    ui.add_space(6.0);

    // 3. Quick editable linear & circular point patterns (real sketch PatternDefinitions).
    section(ui, folds, "Point Patterns", false, |ui| {
        crate::form_keys::form(ui, |ui, accept| {
            ui.label(RichText::new("Linear pattern (from last point)").size(theme::text::SMALL).color(theme::muted()));
            ui.horizontal(|ui| {
                ui.label("X");
                ui.add(crate::number_field::NumberField::new(&mut params.lin_pat.count_x).range(1..=50));
                ui.label("×");
                ui.add(crate::number_field::NumberField::new(&mut params.lin_pat.spacing_x).speed(1.0).suffix(" mm"));
            });
            ui.horizontal(|ui| {
                ui.label("Y");
                ui.add(crate::number_field::NumberField::new(&mut params.lin_pat.count_y).range(1..=50));
                ui.label("×");
                ui.add(crate::number_field::NumberField::new(&mut params.lin_pat.spacing_y).speed(1.0).suffix(" mm"));
            });
            let lin_btn = ui.button("Apply linear pattern");
            lin_btn
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Apply linear hole pattern"));
            if lin_btn.clicked() || accept {
                match params.apply_linear_point_pattern() {
                    Ok(()) => {
                        changed = true;
                        actions.push(AppAction::Hole(crate::app::HoleAction::SyncPositionSketch));
                    }
                    Err(e) => *note = Some((e, NoteKind::Error)),
                }
            }
        });

        ui.separator();
        crate::form_keys::form(ui, |ui, accept| {
            ui.label(RichText::new("Circular bolt circle").size(theme::text::SMALL).color(theme::muted()));
            ui.horizontal(|ui| {
                ui.label("Center U");
                ui.add(crate::number_field::NumberField::new(&mut params.circ_pat.center_u).speed(1.0).suffix(" mm"));
                ui.label("V");
                ui.add(crate::number_field::NumberField::new(&mut params.circ_pat.center_v).speed(1.0).suffix(" mm"));
            });
            ui.horizontal(|ui| {
                ui.label("R");
                ui.add(
                    crate::number_field::NumberField::new(&mut params.circ_pat.radius)
                        .speed(0.5)
                        .range(0.5..=2000.0)
                        .suffix(" mm"),
                );
                ui.label("N");
                ui.add(crate::number_field::NumberField::new(&mut params.circ_pat.count).range(2..=100));
            });
            ui.horizontal(|ui| {
                ui.label("Start");
                let angle = &mut params.circ_pat.start_angle_deg;
                let r =
                    ui.add(crate::number_field::NumberField::new(angle).speed(1.0).range(-360.0..=360.0).suffix("°"));
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Bolt circle start angle")
                });
            });
            let circ_btn = ui.button("Apply circular pattern");
            circ_btn.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Apply circular hole pattern")
            });
            if circ_btn.clicked() || accept {
                match params.apply_circular_point_pattern() {
                    Ok(()) => {
                        changed = true;
                        actions.push(AppAction::Hole(crate::app::HoleAction::SyncPositionSketch));
                    }
                    Err(e) => *note = Some((e, NoteKind::Error)),
                }
            }
        });
    });

    ui.add_space(6.0);

    // 4. Direct point coordinates list.
    section(ui, folds, "Hole Points", true, |ui| {
        let mut remove = None;
        let mut edits: Vec<(usize, crate::sketch::P2)> = Vec::new();
        for (i, pt) in params.points.iter().enumerate() {
            let mut u = pt.u;
            let mut v = pt.v;
            ui.horizontal(|ui| {
                if off_face.contains(&i) {
                    crate::look::warning(ui, format!("#{}", i + 1)).on_hover_text("Off the face");
                } else {
                    ui.label(format!("#{}", i + 1));
                }
                let ru = ui.add(crate::number_field::NumberField::new(&mut u).speed(0.5).prefix("u ").suffix(" mm"));
                let rv = ui.add(crate::number_field::NumberField::new(&mut v).speed(0.5).prefix("v ").suffix(" mm"));
                if ru.changed() || rv.changed() {
                    edits.push((i, crate::sketch::P2::new(u, v)));
                }
                if ui.add_enabled(params.points.len() > 1, egui::Button::new("×")).clicked() {
                    remove = Some(i);
                }
            });
        }
        for (i, p) in edits {
            params.set_position_point(i, p);
            changed = true;
            actions.push(AppAction::Hole(crate::app::HoleAction::SyncPositionSketch));
        }
        if let Some(i) = remove {
            params.remove_position_point(i);
            changed = true;
            actions.push(AppAction::Hole(crate::app::HoleAction::SyncPositionSketch));
        }
        let add_btn = ui.button("+ Add hole point");
        add_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add hole point"));
        if add_btn.clicked() {
            let next = params.points.last().copied().unwrap_or_default();
            params.add_position_point(crate::sketch::P2::new(next.u + 15.0, next.v));
            changed = true;
            actions.push(AppAction::Hole(crate::app::HoleAction::SyncPositionSketch));
        }
        if !params.points.is_empty() {
            ui.label(
                RichText::new(format!("Hole Ø{} mm", fmt_mm(params.diameter)))
                    .size(theme::text::SMALL)
                    .color(theme::muted()),
            );
        }
    });

    changed
}
