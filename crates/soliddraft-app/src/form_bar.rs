//! Shared layout for an editing form: primary fields and actions on the bar, the rest on a drop sheet.

use crate::{
    icons::{self, Icon},
    look::{self, Tone},
    theme::{self, text},
};
use egui::{Align, Id, Rect, Sense, vec2};
use std::hash::Hash;

const GAP: f32 = 8.0;
const MORE_WIDTH: f32 = 86.0;
const FIELD_HEIGHT: f32 = 30.0;

/// The width of the tool's name in every bar, whatever the name. The number box follows it, so
/// it stands at the same place in a part, a sketch and an assembly.
pub(crate) const TITLE_WIDTH: f32 = 176.0;

/// The tool's icon and name, first in every bar.
pub(crate) fn title(ui: &mut egui::Ui, icon: Icon, name: &str) {
    let (tile, response) = ui.allocate_exact_size(vec2(TITLE_WIDTH, FIELD_HEIGHT), Sense::hover());
    ui.painter().rect_filled(tile, theme::RADIUS, theme::panel());
    let mark = Rect::from_min_size(tile.min + vec2(8.0, 6.0), vec2(18.0, 18.0));
    icons::paint(ui.painter(), icon, mark, theme::accent());
    let font = theme::font_medium(text::LABEL);
    let mut job = egui::text::LayoutJob::simple(name.to_owned(), font, theme::ink(), tile.width() - 42.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let words = ui.painter().layout_job(job);
    let at = tile.min + vec2(34.0, (tile.height() - words.size().y) / 2.0);
    ui.painter().galley(at, words, theme::ink());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("Active tool: {name}")));
    response.on_hover_text(name);
}

/// The number box: where the tool's main value is typed, right after its name. `add` draws
/// the value's own field. With `focus` it takes the keyboard, its old value selected.
pub(crate) fn number_box<R>(ui: &mut egui::Ui, caption: &str, focus: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (cell, _) = ui.allocate_exact_size(crate::number_field::BAR_BOX, Sense::hover());
    crate::number_field::in_bar(ui, cell, caption, focus, add)
}

pub struct Field<K> {
    pub id: K,
    pub label: String,
    pub group: &'static str,
    pub width: f32,
    pub primary: bool,
    /// The tool's main value, which the bar draws as the number box whatever its width.
    pub main: bool,
    pub count: usize,
}

impl<K> Field<K> {
    pub fn new(id: K, label: impl Into<String>, group: &'static str, width: f32) -> Self {
        Self { id, label: label.into(), group, width, primary: true, main: false, count: 1 }
    }

    /// The tool's main value, typed in the number box.
    pub fn number_box(id: K, caption: impl Into<String>, group: &'static str) -> Self {
        Self { main: true, ..Self::new(id, caption, group, crate::number_field::BAR_BOX.x) }
    }

    pub fn sheet(mut self) -> Self {
        self.primary = false;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }
}

#[derive(Default)]
pub struct State {
    key: Option<Id>,
    pub expanded: bool,
    /// What the number box was last given the keyboard for.
    asked: Option<Id>,
    /// A pick or a drag ended since: the keyboard goes back to the number box.
    woken: bool,
}

impl State {
    pub fn reset(&mut self) {
        self.key = None;
        self.expanded = false;
    }

    /// Gives the keyboard back to the open tool's number box. What ends pointer work for a tool
    /// calls it: a pick, made or refused, and a drag.
    pub(crate) fn wake(&mut self) {
        self.woken = true;
    }

    /// Whether the number box takes the keyboard now: once for each `what`, such as a form
    /// that opens, and after each [`Self::wake`].
    pub(crate) fn asks(&mut self, what: impl Hash + std::fmt::Debug) -> bool {
        let what = Some(Id::new(what));
        self.woken() | (std::mem::replace(&mut self.asked, what) != what)
    }

    /// Whether pointer work for the tool ended since the last call.
    pub(crate) fn woken(&mut self) -> bool {
        std::mem::take(&mut self.woken)
    }

    /// No tool with a number box is open.
    pub(crate) fn at_rest(&mut self) {
        self.asked = None;
        self.woken = false;
    }
}

/// How many of the items of these widths a row of `room` shows. What it does not show folds,
/// from the end, into a More button, which has its own room.
fn unfolded(widths: &[f32], room: f32) -> usize {
    let mut used = 0.0;
    let mut beside_more = 0;
    for (at, width) in widths.iter().enumerate() {
        used += width + GAP;
        if used - GAP > room {
            return beside_more;
        }
        if used + MORE_WIDTH <= room {
            beside_more = at + 1;
        }
    }
    widths.len()
}

/// What a row knows of its items between frames.
#[derive(Clone, Default)]
struct Folded {
    of: Option<Id>,
    widths: egui::IdMap<f32>,
    open: bool,
}

/// The last part of a bar: `items`, each drawn by `draw`, as many as the room has place for.
/// The rest go into a sheet under a More button, so the bar's end never cuts one. `of` is
/// what the items are about; the sheet closes when it changes. `draw` is told whether the item
/// stands in the bar or in the sheet. Answers where the More button is, when there is one.
pub(crate) fn fold<T: Hash + std::fmt::Debug>(
    ui: &mut egui::Ui,
    of: impl Hash + std::fmt::Debug,
    items: &[T],
    mut draw: impl FnMut(&mut egui::Ui, &T, bool),
) -> Option<Rect> {
    /// About the width of an item that was never drawn.
    const UNSEEN: f32 = 80.0;
    let (kept, of) = (Id::new("bar row"), Id::new(of));
    let mut row = ui.data(|data| data.get_temp::<Folded>(kept)).unwrap_or_default();
    if row.of != Some(of) {
        row = Folded { of: Some(of), ..Default::default() };
    }
    ui.spacing_mut().item_spacing.x = GAP;
    let room = ui.available_width();
    let plan = |widths: &egui::IdMap<f32>| {
        let widths: Vec<f32> = items.iter().map(|item| *widths.get(&of.with(item)).unwrap_or(&UNSEEN)).collect();
        unfolded(&widths, room)
    };
    let shown = plan(&row.widths);
    for item in &items[..shown] {
        // Each takes all the width it wants, so what is measured is the whole item.
        let mut place = ui.available_rect_before_wrap();
        place.max.x = place.min.x + 2000.0;
        let builder = egui::UiBuilder::new().id_salt(of.with(item)).max_rect(place);
        let drawn = ui.scope_builder(builder, |ui| draw(ui, item, true));
        row.widths.insert(of.with(item), drawn.response.rect.width());
    }
    // An item that came out wider or narrower than thought: lay the row out again.
    if plan(&row.widths) != shown {
        ui.ctx().request_discard("the bar's row learned its widths");
        ui.ctx().request_repaint();
    }
    let rest = &items[shown..];
    let mut button = None;
    if rest.is_empty() {
        row.open = false;
    } else {
        let words = format!("More ({})", rest.len());
        let more = ui.add_sized(vec2(MORE_WIDTH, FIELD_HEIGHT), egui::Button::new(words).selected(row.open));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Bar more", more.rect);
        if more.clicked() {
            row.open = !row.open;
        }
        let at = more.rect;
        button = Some(at);
        more.on_hover_text("What the bar has no room for");
        if row.open {
            let screen = ui.ctx().content_rect();
            let width = 280.0_f32.min(screen.width() - 16.0);
            let left = at.left().min(screen.right() - width - 8.0).max(screen.left() + 8.0);
            sheet(ui.ctx(), of.with("sheet"), egui::pos2(left, at.bottom() + 10.0), width, |ui| {
                let room = (screen.bottom() - at.bottom() - 80.0).max(80.0);
                egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
                    for item in rest {
                        ui.push_id(of.with(item), |ui| ui.horizontal(|ui| draw(ui, item, false)));
                        ui.add_space(2.0);
                    }
                });
            });
        }
    }
    ui.data_mut(|data| data.insert_temp(kept, row));
    button
}

/// The sheet under a bar's More button.
fn sheet(ctx: &egui::Context, id: Id, at: egui::Pos2, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
        egui::Frame::new()
            .fill(theme::panel())
            .stroke(egui::Stroke::new(1.0, theme::line()))
            .corner_radius(theme::RADIUS)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(width - 24.0);
                add(ui);
            });
    });
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub bar: Vec<usize>,
    pub sheet: Vec<usize>,
}

pub fn plan<K>(fields: &[Field<K>], width: f32) -> Plan {
    let primary_width: f32 = fields.iter().filter(|f| f.primary).map(|f| f.width + GAP).sum();
    let fits = fields.iter().all(|f| f.primary) && primary_width <= width;
    let mut room = (width - if fits { 0.0 } else { MORE_WIDTH + GAP }).max(0.0);
    let mut plan = Plan { bar: Vec::new(), sheet: Vec::new() };
    for (index, field) in fields.iter().enumerate() {
        if field.main || (field.primary && field.width + GAP <= room) {
            plan.bar.push(index);
            room -= field.width + GAP;
        } else {
            plan.sheet.push(index);
        }
    }
    plan
}

pub struct Form<'a, K> {
    pub key: Id,
    pub title: &'a str,
    pub icon: Icon,
    pub fields: &'a [Field<K>],
    pub can_confirm: bool,
    pub error: Option<&'a str>,
    /// The number box takes the keyboard this frame.
    pub focus: bool,
}

#[derive(Default)]
pub struct Response {
    pub confirm: bool,
    pub cancel: bool,
    pub chose_error_action: bool,
}

/// Draws a form's error, with the button of the correction it offers if any; true when
/// that button was clicked.
pub(crate) fn show_error(ui: &mut egui::Ui, error: &str, action: Option<&str>) -> bool {
    look::message_words(ui, Tone::Error, error);
    let Some(label) = action else { return false };
    let button = ui.button(label);
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::show_feature_refusal(error);
        crate::web::show_control(label, button.rect);
    }
    button.clicked()
}

/// The field renderer returns true when a summary field asks to open its details sheet.
pub fn show<K: Copy + Eq + Hash + std::fmt::Debug>(
    ui: &mut egui::Ui,
    state: &mut State,
    form: Form<'_, K>,
    render: impl FnMut(&mut egui::Ui, K) -> bool,
) -> Response {
    show_with_error_action(ui, state, form, None, render)
}

pub(crate) fn show_with_error_action<K: Copy + Eq + Hash + std::fmt::Debug>(
    ui: &mut egui::Ui,
    state: &mut State,
    form: Form<'_, K>,
    error_action: Option<&str>,
    mut render: impl FnMut(&mut egui::Ui, K) -> bool,
) -> Response {
    if state.key != Some(form.key) {
        state.reset();
        state.key = Some(form.key);
    }
    let available = ui.available_rect_before_wrap();
    let actions_width = if form.can_confirm { 154.0 } else { 76.0 };
    let plan = plan(form.fields, available.width() - TITLE_WIDTH - actions_width - 2.0 * GAP);
    let mut anchor = Rect::NOTHING;
    let mut open_details = false;
    let mut response = Response::default();
    crate::form_keys::tool(ui, |ui, accept| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            title(ui, form.icon, form.title);
            for &index in &plan.bar {
                let field = &form.fields[index];
                if field.main {
                    open_details |= number_box(ui, &field.label, form.focus, |ui| render(ui, field.id));
                    continue;
                }
                let (rect, _) = ui.allocate_exact_size(vec2(field.width, FIELD_HEIGHT), Sense::hover());
                ui.painter().rect_filled(rect, theme::RADIUS, theme::panel());
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt((form.key, field.id))
                        .max_rect(rect.shrink2(vec2(8.0, 2.0)))
                        .layout(egui::Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.set_clip_rect(ui.clip_rect().intersect(rect));
                        if !field.label.is_empty() {
                            let caption_width = ui
                                .painter()
                                .layout_no_wrap(field.label.clone(), theme::font(text::LABEL), theme::muted())
                                .size()
                                .x
                                .ceil()
                                + 2.0;
                            ui.allocate_ui_with_layout(
                                vec2(caption_width, 24.0),
                                egui::Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&field.label)
                                                .font(theme::font(text::LABEL))
                                                .color(theme::muted()),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&field.label);
                                },
                            );
                        }
                        open_details |= render(ui, field.id);
                    },
                );
            }
            if !plan.sheet.is_empty() {
                let count: usize = plan.sheet.iter().map(|&i| form.fields[i].count).sum();
                let more = ui.add_sized(
                    vec2(MORE_WIDTH, FIELD_HEIGHT),
                    egui::Button::new(format!("More ({count})")).selected(state.expanded),
                );
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("{} more", form.title), more.rect);
                anchor = more.rect;
                if more.clicked() {
                    state.expanded = !state.expanded;
                }
                more.on_hover_text("The rest of this form");
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), FIELD_HEIGHT),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    if form.can_confirm {
                        let ok = ui
                            .add_sized(
                                vec2(70.0, FIELD_HEIGHT),
                                egui::Button::new(egui::RichText::new("OK").color(theme::on_accent()))
                                    .fill(theme::accent()),
                            )
                            .on_hover_text("OK (Enter)");
                        #[cfg(target_arch = "wasm32")]
                        crate::web::show_control("Form OK", ok.rect);
                        response.confirm = ok.clicked();
                    }
                    response.cancel = ui
                        .add_sized(vec2(70.0, FIELD_HEIGHT), egui::Button::new("Cancel"))
                        .on_hover_text("Cancel (Esc)")
                        .clicked();
                },
            );
        });
        response.confirm |= accept && form.can_confirm;
    });
    if response.cancel {
        state.reset();
    } else if open_details && !plan.sheet.is_empty() {
        state.expanded = true;
    }
    if state.expanded && !plan.sheet.is_empty() {
        let mut groups = Vec::new();
        for &index in &plan.sheet {
            let group = form.fields[index].group;
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
        let screen = ui.ctx().input(|i| i.content_rect());
        let columns = groups.len().min(((screen.width() - 32.0) / 280.0) as usize).clamp(1, 3);
        let width = (columns as f32 * 280.0 + 24.0).min(screen.width() - 16.0);
        let left = anchor.left().clamp(screen.left() + 8.0, (screen.right() - width - 8.0).max(screen.left() + 8.0));
        sheet(ui.ctx(), form.key.with("sheet"), egui::pos2(left, available.bottom() + 6.0), width, |ui| {
            crate::form_keys::tool(ui, |ui, accept| {
                // The area keeps last frame's size, which would hold the sheet at
                // that height when a field (Draft's angle) appears: let it grow to
                // its content up to the room below the bar.
                let room = (screen.bottom() - available.bottom() - 32.0).max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt(form.key.with("sheet_scroll"))
                    .max_height(room)
                    .min_scrolled_height(room)
                    .show(ui, |ui| {
                        if let Some(error) = form.error {
                            response.chose_error_action = show_error(ui, error, error_action);
                        }
                        ui.columns(columns, |uis| {
                            for (group_index, group) in groups.iter().enumerate() {
                                let ui = &mut uis[group_index % columns];
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(*group).font(theme::font_medium(text::LABEL)));
                                ui.add_space(6.0);
                                for &index in &plan.sheet {
                                    let field = &form.fields[index];
                                    if field.group != *group {
                                        continue;
                                    }
                                    ui.push_id((form.key, field.id), |ui| {
                                        if field.label.is_empty() {
                                            render(ui, field.id);
                                        } else {
                                            ui.horizontal(|ui| {
                                                ui.allocate_ui_with_layout(
                                                    vec2(96.0, 24.0),
                                                    egui::Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.add(egui::Label::new(&field.label).truncate())
                                                            .on_hover_text(&field.label);
                                                    },
                                                );
                                                render(ui, field.id);
                                            });
                                        }
                                    });
                                    ui.add_space(6.0);
                                }
                                ui.add_space(8.0);
                            }
                        });
                    });
                response.confirm |= accept && form.can_confirm;
            });
        });
    } else if let Some(error) = form.error {
        // The form's one message area, under the bar and right of its title.
        let left = available.left() + TITLE_WIDTH + GAP;
        egui::Area::new(form.key.with("error"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(left, available.bottom() + 8.0))
            .show(ui.ctx(), |ui| {
                look::message_ground(Tone::Error).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                    ui.set_max_width((available.right() - left - 24.0).clamp(160.0, 680.0));
                    response.chose_error_action = show_error(ui, error, error_action);
                });
            });
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_shows_whole_items_and_leaves_room_for_more() {
        let widths = [100.0, 100.0, 100.0];
        assert_eq!(unfolded(&widths, 316.0), 3, "all fit, so no More button");
        assert_eq!(unfolded(&widths, 315.0), 2);
        assert_eq!(unfolded(&widths, 200.0), 1);
        assert_eq!(unfolded(&widths, 90.0), 0);
        assert_eq!(unfolded(&[], 0.0), 0);
    }

    #[test]
    fn fields_spill_without_losing_their_order_or_finish_actions() {
        let fields =
            [Field::new(0, "A", "Main", 100.0), Field::new(1, "B", "Main", 120.0), Field::new(2, "C", "Main", 80.0)];
        assert_eq!(plan(&fields, 324.0), Plan { bar: vec![0, 1, 2], sheet: vec![] });
        assert_eq!(plan(&fields, 310.0), Plan { bar: vec![0, 2], sheet: vec![1] });
        assert_eq!(plan(&fields, 0.0), Plan { bar: vec![], sheet: vec![0, 1, 2] });
        let fields = [
            Field::new(0, "Pick", "Main", 140.0),
            Field::new(1, "Size", "Main", 120.0),
            Field::new(2, "Extra", "More", 100.0).sheet(),
        ];
        assert_eq!(plan(&fields, 500.0), Plan { bar: vec![0, 1], sheet: vec![2] });
        let fields = [Field::number_box(0, "Distance", "Main"), Field::new(1, "Pick", "Main", 140.0)];
        assert_eq!(plan(&fields, 90.0), Plan { bar: vec![0], sheet: vec![1] }, "the number box never folds away");
    }
}
