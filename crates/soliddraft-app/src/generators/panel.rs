//! The form that places a standard part: which one, and its sizes.

use crate::windows::Place;
use egui::{Button, ComboBox, RichText, Ui};

use super::sizes::Size;
use super::{GENERATORS, Generator, Into};
use crate::document::fmt_mm;
use crate::number_field::NumberField;
use crate::script::job;
use crate::state::AppState;

/// The parts that go in a hole, which the Screws panel puts there mated.
const FASTENERS: [&str; 4] = ["bolt", "cap_screw", "nut", "washer"];

/// What the form holds between frames.
pub struct Panel {
    /// Whether it is on screen.
    pub open: bool,
    /// The generator picked.
    pub generator: &'static Generator,
    /// Its sizes as the user has them.
    pub sizes: Vec<Size>,
    /// Why the last part was not made.
    pub failed: Option<String>,
}

impl Default for Panel {
    fn default() -> Self {
        let generator = &GENERATORS[0];
        Self { open: false, generator, sizes: Vec::new(), failed: None }
    }
}

impl Panel {
    /// Shows the form, with the sizes it was left with.
    pub fn show(&mut self) {
        self.open = true;
        if self.sizes.is_empty() {
            self.pick(self.generator);
        }
    }

    /// Turns to a generator, at the sizes its script has.
    pub fn pick(&mut self, generator: &'static Generator) {
        self.generator = generator;
        self.sizes = generator.sizes();
        self.failed = None;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.failed = None;
    }
}

/// One size: a list where the standard has a list, a number otherwise.
fn field(ui: &mut Ui, size: &mut Size) {
    let label = ui.label(&size.label);
    let response = if size.choices.is_empty() {
        let range = size.min.unwrap_or(f64::MIN)..=size.max.unwrap_or(f64::MAX);
        ui.add(NumberField::new(&mut size.value).speed(1.0).range(range))
    } else {
        let picked = ComboBox::from_id_salt(("standard_part", &size.name)).selected_text(fmt_mm(size.value));
        let shown = picked.show_ui(ui, |ui| {
            for choice in &size.choices {
                let row = ui.selectable_value(&mut size.value, *choice, fmt_mm(*choice));
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("{} {}", size.label, fmt_mm(*choice)), row.rect);
                #[cfg(not(target_arch = "wasm32"))]
                let _ = row;
            }
        });
        let name = size.label.clone();
        shown.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name.clone()));
        shown.response
    };
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(size.label.clone(), response.rect);
    response.labelled_by(label.id);
}

/// Draws the form, when it is open.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    if !state.generators.panel.open {
        return;
    }
    let busy = job::busy(state);
    let into = Into::now(state);
    let view = state.active_viewport().rect;
    let panel = &mut state.generators.panel;
    let (mut open, mut asked, mut picked, mut screws) = (true, false, panel.generator, false);
    let form = egui::Window::new("Standard part").collapsible(false).resizable(false).beside(ctx, view).open(&mut open);
    form.show(ctx, |ui| {
        crate::form_keys::form(ui, |ui, accept| {
            // Tall enough for every generator: a list that scrolls hides its last ones.
            let shown = ComboBox::from_id_salt("standard_part").width(220.0).height(400.0);
            let shown = shown.selected_text(panel.generator.title);
            let shown = shown.show_ui(ui, |ui| {
                for generator in &GENERATORS {
                    let row = ui.selectable_label(generator.id == picked.id, generator.title);
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control(format!("Standard part {}", generator.title), row.rect);
                    if row.clicked() {
                        picked = generator;
                    }
                }
            });
            shown.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Type"));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Standard part type", shown.response.rect);
            ui.label(RichText::new(panel.generator.standard).color(crate::theme::muted()));
            egui::Grid::new("standard_part_sizes").num_columns(2).show(ui, |ui| {
                for size in &mut panel.sizes {
                    field(ui, size);
                    ui.end_row();
                }
            });
            if let Some(why) = &panel.failed {
                ui.label(RichText::new(why).color(ui.visuals().error_fg_color));
            }
            let words = if into == Into::Tab { "Make part" } else { "Place in assembly" };
            let button = ui.add_enabled(!busy, Button::new(words));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Place standard part", button.rect);
            asked = button.clicked() || (accept && !busy);
            if into != Into::Tab && FASTENERS.contains(&panel.generator.id) {
                screws = ui.link("Put screws in holes instead").clicked();
            }
        });
    });
    if picked.id != panel.generator.id {
        panel.pick(picked);
    }
    panel.open = open && !screws;
    if screws {
        // The panel is shown, also when it was open and is asked for once more.
        state.assembly.screws = Default::default();
        crate::screws::apply(state, crate::screws::ScrewAction::Open);
    }
    if asked {
        super::place(state);
    }
}
