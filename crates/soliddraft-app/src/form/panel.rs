//! The side panel of an open form: the start shape, the picked point's place, the tools, the
//! mirrors and the overall size.

use egui::{RichText, Ui, vec2};
use soliddraft_form::{Axis, Edit, Num};
use soliddraft_kernel_api::Kernel;

use super::canvas::{axis_of, count};
use super::{FormEditor, FormTool, Item, Start, number};
use crate::number_field::{HEIGHT, NumberField};
use crate::theme;

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

/// Draws the panel's fields.
pub(crate) fn show(ui: &mut Ui, form: &mut FormEditor, kernel: &dyn Kernel) {
    // Escape in a field only leaves the field.
    form.typing = ui.memory(|m| m.focused().is_some());
    if let Some(start) = form.asked.or(form.start) {
        titled(ui, "Start from");
        start_shape(ui, form, start, kernel);
        ui.separator();
    }
    titled(ui, "Picked");
    ui.label(RichText::new(count(&form.picks)).color(theme::muted()));
    if let [Item::Point(id)] = form.picks.iter().copied().collect::<Vec<_>>()[..] {
        place(ui, form, id);
    }
    if form.picks.len() == 1 && matches!(form.picks.first(), Some(Item::Face(_))) {
        ui.horizontal(|ui| {
            for (on, name) in [(false, "Part axes"), (true, "On the face")] {
                if choice(ui, name, form.on_face == on) {
                    form.on_face = on;
                    form.step = None;
                }
            }
        });
    }
    heading(ui, "Add");
    ui.horizontal(|ui| {
        for (tool, name, tip) in [
            (
                FormTool::PullOut,
                "Pull out",
                "The next pull of a face adds faces behind it. Holding Alt or Ctrl does the same",
            ),
            (FormTool::AddLoop, "Add loop", "Click an edge to add a loop of edges across it"),
        ] {
            let on = form.tool == tool;
            if button(ui, name, on).on_hover_text(tip).clicked() {
                form.tool = if on { FormTool::Pull } else { tool };
                form.step = None;
            }
        }
    });
    heading(ui, "Mirror");
    ui.horizontal(|ui| {
        for axis in AXES {
            let letter = &axis_of(axis).label()[..1];
            let on = form.mirrored(axis);
            let tip = format!("What you do on one side of the {letter} middle plane happens on the other");
            let name = format!("Mirror {letter}");
            let mut wanted = on;
            let ticked = crate::look::tick(ui, &mut wanted, &name).on_hover_text(tip);
            #[cfg(target_arch = "wasm32")]
            crate::web::show_visible_control(ui, &name, ticked.rect);
            if ticked.changed() {
                form.edit(&Edit::Mirror { axis, on: wanted });
            }
        }
    });
    heading(ui, "Overall size");
    for (k, axis) in AXES.into_iter().enumerate() {
        let letter = &axis_of(axis).label()[..1];
        if let Some(size) = length(ui, letter, &format!("Overall size {letter}"), form.size[k])
            && let Some(body) = form.body()
        {
            let mut to = [None; 3];
            to[k] = Num::round(size);
            form.edit(&Edit::Resize { body, to });
            // The field shows what the shape has, not a size it was refused.
            form.shown = None;
        }
    }
}

fn start_shape(ui: &mut Ui, form: &mut FormEditor, start: Start, kernel: &dyn Kernel) {
    let mut wanted = start;
    ui.horizontal(|ui| {
        let ring = matches!(start, Start::Ring { .. });
        if choice(ui, "Box", !ring) {
            wanted = Start::BOX;
        }
        if choice(ui, "Ring", ring) {
            wanted = Start::RING;
        }
    });
    let typed = |ui: &mut Ui, name: &str, value: &mut f64| {
        if let Some(size) = length(ui, name, &format!("Start: {name}"), *value) {
            *value = size;
        }
    };
    match &mut wanted {
        Start::Box { size, faces } => {
            for (name, size) in ["Length X", "Length Y", "Length Z"].into_iter().zip(size) {
                typed(ui, name, size);
            }
            for (name, faces) in ["Faces along X", "Faces along Y", "Faces along Z"].into_iter().zip(faces) {
                whole(ui, name, faces, 1..=12);
            }
        }
        Start::Ring { outside, width, height, around } => {
            typed(ui, "Outside", outside);
            typed(ui, "Width", width);
            typed(ui, "Height", height);
            whole(ui, "Faces around", around, 4..=48);
        }
    }
    if wanted != start {
        form.restart(wanted, kernel);
    }
}

fn place(ui: &mut Ui, form: &mut FormEditor, id: u32) {
    let Some(at) = form.cage.point_index(id).map(|p| form.cage.points()[p]) else { return };
    for (k, axis) in AXES.into_iter().enumerate() {
        let letter = &axis_of(axis).label()[..1];
        if let Some(value) = length(ui, letter, &format!("Point {letter}"), at[k].to_f64())
            && let Ok(value) = number(value)
        {
            let mut to = at;
            to[k] = value;
            form.edit(&Edit::Place { point: id, at: to });
        }
    }
}

fn heading(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.separator();
    titled(ui, title);
}

fn titled(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(theme::font_semibold(theme::text::LABEL)));
}

/// A row with a name and a length. What it returns was typed or dragged to; it counts once the
/// field lets go of it, and Escape lets go of it without a number.
fn length(ui: &mut Ui, name: &str, label: &str, before: f64) -> Option<f64> {
    row(ui, name, |ui| {
        // The value being dragged to outlives the frame, and the shape's own does not.
        let key = ui.id().with(("form length", label));
        let mut typed = ui.data(|d| d.get_temp(key)).unwrap_or(before);
        let field = NumberField::new(&mut typed).speed(0.5).max_decimals(3).suffix(" mm").update_while_editing(false);
        let field = ui.add_sized(vec2(110.0, HEIGHT), field);
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, label));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_visible_control(ui, label, field.rect);
        if field.dragged() {
            ui.data_mut(|d| d.insert_temp(key, typed));
            return None;
        }
        ui.data_mut(|d| d.remove::<f64>(key));
        (typed != before).then_some(typed)
    })
}

fn whole(ui: &mut Ui, name: &str, value: &mut u32, range: std::ops::RangeInclusive<u32>) {
    row(ui, name, |ui| {
        let field = NumberField::new(value).speed(0.05).range(range).update_while_editing(false);
        let field = ui.add_sized(vec2(110.0, HEIGHT), field);
        let label = format!("Start: {name}");
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, &label));
    });
}

fn row<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(96.0, HEIGHT), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(96.0);
            ui.label(RichText::new(name).color(theme::muted()));
        });
        add(ui)
    })
    .inner
}

fn button(ui: &mut Ui, name: &str, on: bool) -> egui::Response {
    let response = ui.add(egui::Button::new(name).selected(on).min_size(vec2(70.0, 26.0)));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_visible_control(ui, name, response.rect);
    response
}

/// One of a few choices. True when it was clicked and was not the one already.
fn choice(ui: &mut Ui, name: &str, on: bool) -> bool {
    let response = crate::look::one_of(ui, on, name);
    #[cfg(target_arch = "wasm32")]
    crate::web::show_visible_control(ui, name, response.rect);
    response.clicked() && !on
}
