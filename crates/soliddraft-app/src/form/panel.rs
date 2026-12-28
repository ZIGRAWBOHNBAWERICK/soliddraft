//! The side panel of an open form: the start shape, the picked point's place, the tools, the
//! mirrors and the overall size.

use egui::{RichText, Ui, vec2};
use soliddraft_form::{Axis, Edit, Num};
use soliddraft_kernel_api::Kernel;

use super::canvas::{axis_of, count};
use super::{FormEditor, FormTool, Item, Size, Start, Typed, Value, number};
use crate::number_field::{HEIGHT, Heard, NumberField};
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
                    form.end_step();
                    form.on_face = on;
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
                form.end_step();
                form.tool = if on { FormTool::Pull } else { tool };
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
        let said = length(ui, letter, &format!("Overall size {letter}"), form.size[k]);
        let Some(body) = form.body() else { continue };
        let resize = |size: f64| {
            let mut to = [None; 3];
            to[k] = Num::round(size);
            Some(Edit::Resize { body, to })
        };
        if take(form, said, resize) {
            // The field shows what the shape has, not a size it was refused.
            form.shown = None;
        }
    }
}

/// Makes the edit of a number a field let go of, and keeps that of one still being typed, for
/// whatever may come first. True when it was made.
fn take(form: &mut FormEditor, said: Said, edit: impl Fn(f64) -> Option<Edit>) -> bool {
    match said {
        Said::Nothing => return false,
        Said::Typing(number) => {
            form.typed = number.and_then(edit).map(Typed::Edit);
            return false;
        }
        Said::Done(number) => {
            form.typed = None;
            if let Some(edit) = edit(number) {
                form.edit(&edit);
            }
        }
    }
    true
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
    for k in 0..wanted.sizes().len() {
        let Size { name, mut value } = wanted.sizes().swap_remove(k);
        let (label, before) = (format!("Start: {name}"), value.get());
        let said = match value {
            Value::Faces(..) => {
                row(ui, name, |ui| asked(ui, &label, before, |field| field.speed(0.05).max_decimals(0)))
            }
            Value::Length(_) => length(ui, name, &label, before),
        };
        match said {
            Said::Nothing => {}
            Said::Typing(number) => {
                form.typed = number.map(|number| {
                    let mut typed = start;
                    typed.sizes().swap_remove(k).value.set(number);
                    Typed::Start(typed, typed.cage(kernel))
                });
            }
            Said::Done(number) => {
                form.typed = None;
                value.set(number);
            }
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
        let said = length(ui, letter, &format!("Point {letter}"), at[k].to_f64());
        take(form, said, |value| {
            let mut to = at;
            to[k] = number(value).ok()?;
            Some(Edit::Place { point: id, at: to })
        });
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

/// What a length's field says in a frame.
enum Said {
    Nothing,
    /// The number typed or dragged to so far. Nothing where the text is none.
    Typing(Option<f64>),
    /// The field let go of it.
    Done(f64),
}

/// A row with a name and a length.
fn length(ui: &mut Ui, name: &str, label: &str, before: f64) -> Said {
    row(ui, name, |ui| asked(ui, label, before, |field| field.speed(0.5).max_decimals(3).suffix(" mm")))
}

/// A field for a number of the shape. What was typed or dragged to counts once the field lets go
/// of it, and Escape lets go of it without a number.
fn asked(ui: &mut Ui, label: &str, before: f64, look: impl FnOnce(NumberField<'_>) -> NumberField<'_>) -> Said {
    // The value being typed or dragged to outlives the frame, and the shape's own does not.
    let key = ui.id().with(("form number", label));
    let held: f64 = ui.data(|d| d.get_temp(key)).unwrap_or(before);
    let (mut typed, heard) = (held, Heard::default());
    let field = ui.add_sized(vec2(110.0, HEIGHT), look(NumberField::new(&mut typed)).hears(&heard));
    field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, label));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_visible_control(ui, label, field.rect);
    let heard = heard.take();
    if field.dragged() || field.has_focus() {
        ui.data_mut(|d| d.insert_temp(key, typed));
        return heard.or((typed != held).then_some(Some(typed))).map_or(Said::Nothing, Said::Typing);
    }
    ui.data_mut(|d| d.remove::<f64>(key));
    match heard.unwrap_or(Some(typed)).filter(|number| *number != before) {
        Some(number) => Said::Done(number),
        None if heard == Some(None) => Said::Typing(None),
        None => Said::Nothing,
    }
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
