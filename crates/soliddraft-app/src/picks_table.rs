//! The picks a form holds, as one table: a header with the count, one row per pick with
//! its icon, its name and a remove button, and a grip under the rows that drags the table
//! taller or shorter. Every feature panel that takes picks shows them with it, and so does
//! the Manufacturing information panel, with one table for each group of faces an item
//! needs.
//!
//! Until it is dragged, a table grows with its rows up to six and scrolls past that. The
//! height it is dragged to is kept for the session, table by table.

use std::hash::Hash;

use crate::icons::{self, Icon};
use crate::theme;
use egui::{Align2, CornerRadius, Rect, Sense, Stroke, pos2, vec2};

const HEADER: f32 = 24.0;
const ROW: f32 = 22.0;
const GRIP: f32 = 8.0;
const ROWS_BEFORE_SCROLL: usize = 6;
const MOST_ROWS: f32 = 24.0;

/// A count with its noun: "1 face", "3 faces".
pub(crate) fn counted(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// What the user did to a table this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The row whose remove button was clicked.
    pub removed: Option<usize>,
    /// The header's clear button was clicked.
    pub cleared: bool,
    /// The header of a table that was not taking picks was clicked.
    pub activated: bool,
}

impl Outcome {
    /// Takes the removed row, or every row, out of `items`, the list the table shows.
    pub(crate) fn apply<T>(self, items: &mut Vec<T>) {
        if self.cleared {
            items.clear();
        } else if let Some(index) = self.removed.filter(|&index| index < items.len()) {
            items.remove(index);
        }
    }
}

/// One table of picks. Build it with [`Table::new`], then [`Table::show`] it with the
/// names of its rows.
pub(crate) struct Table<'a> {
    id: egui::Id,
    noun: &'a str,
    prompt: &'a str,
    icon: Icon,
    title: Option<&'a str>,
    active: Option<bool>,
}

impl<'a> Table<'a> {
    /// A table counting its rows as `noun`s, showing `prompt` while it is empty.
    pub(crate) fn new(id: impl Hash + std::fmt::Debug, noun: &'a str, prompt: &'a str, icon: Icon) -> Self {
        Table { id: egui::Id::new(("picks_table", id)), noun, prompt, icon, title: None, active: None }
    }

    /// The name of the group the table holds, before its count: "From · 1 face".
    pub(crate) fn title(mut self, title: &'a str) -> Self {
        self.title = Some(title);
        self
    }

    /// One of several tables that take turns at the viewport's picks: `true` for the
    /// one the next pick goes to, drawn with an accent edge. A click on another table's
    /// header makes it that one.
    pub(crate) fn active(mut self, active: bool) -> Self {
        self.active = Some(active);
        self
    }

    pub(crate) fn show<S: AsRef<str>>(self, ui: &mut egui::Ui, rows: &[S]) -> Outcome {
        let mut outcome = Outcome::default();
        let height_id = self.id.with("height");
        let dragged: Option<f32> = ui.data_mut(|d| d.get_persisted(height_id));
        let body = dragged.unwrap_or(ROW * rows.len().clamp(1, ROWS_BEFORE_SCROLL) as f32);
        let taking = self.active.unwrap_or(true);
        let stroke =
            if self.active == Some(true) { Stroke::new(1.5, theme::accent()) } else { Stroke::new(1.0, theme::line()) };
        let width = ui.available_width();
        egui::Frame::new()
            .fill(theme::field_bg())
            .stroke(stroke)
            .corner_radius(CornerRadius::same(theme::radii().field))
            .show(ui, |ui| {
                let width = (width - 2.0 * stroke.width).max(80.0);
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                if self.header(ui, width, rows.len(), &mut outcome) {
                    outcome.activated = !taking;
                }
                if rows.is_empty() {
                    if self.prompt_row(ui, width, taking) {
                        outcome.activated = !taking;
                    }
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt(self.id.with("rows"))
                    .max_height(body)
                    .min_scrolled_height(body)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        for (index, label) in rows.iter().enumerate() {
                            if self.row(ui, index, label.as_ref()) {
                                outcome.removed = Some(index);
                            }
                        }
                    });
                if let Some(height) = self.grip(ui, width, body) {
                    ui.data_mut(|d| d.insert_persisted(height_id, height));
                }
            });
        outcome
    }

    /// The header: the group's name and the count, and a clear button once there is a
    /// pick. True when the header itself was clicked.
    fn header(&self, ui: &mut egui::Ui, width: f32, count: usize, outcome: &mut Outcome) -> bool {
        let (rect, response) = ui.allocate_exact_size(vec2(width, HEADER), Sense::click());
        let counted = counted(count, self.noun);
        let text = match self.title {
            Some(title) => format!("{title} \u{b7} {counted}"),
            None => counted,
        };
        let kind = if self.active == Some(false) { egui::WidgetType::Button } else { egui::WidgetType::Label };
        response.widget_info(|| egui::WidgetInfo::labeled(kind, true, &text));
        let painter = ui.painter();
        let top = CornerRadius { nw: theme::radii().field, ne: theme::radii().field, sw: 0, se: 0 };
        painter.rect_filled(rect, top, if response.hovered() { theme::hover() } else { theme::panel_header() });
        painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::line()));
        let ink = if self.active == Some(true) { theme::selection_ink() } else { theme::ink() };
        painter.text(
            pos2(rect.left() + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            &text,
            theme::font_semibold(theme::text::LABEL),
            ink,
        );
        if count > 0 {
            let clear = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(18.0, 18.0));
            let plural = format!("{}s", self.noun);
            let what = self.title.unwrap_or(&plural);
            let button = ui.interact(clear, self.id.with("clear"), Sense::click());
            button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Clear {what}")));
            if button.hovered() {
                ui.painter().rect_filled(clear, CornerRadius::same(4), theme::hover());
            }
            icons::paint(ui.painter(), Icon::Close, clear.shrink(4.5), theme::muted());
            outcome.cleared = button.on_hover_text(format!("Clear {what}")).clicked();
        }
        response.clicked() && !outcome.cleared
    }

    /// What an empty table asks for. True when it was clicked.
    fn prompt_row(&self, ui: &mut egui::Ui, width: f32, taking: bool) -> bool {
        let (rect, response) = ui.allocate_exact_size(vec2(width, ROW + 4.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, self.prompt));
        let ink = if taking { theme::accent() } else { theme::muted() };
        let painter = ui.painter();
        if taking {
            let bottom = CornerRadius { nw: 0, ne: 0, sw: theme::radii().field, se: theme::radii().field };
            painter.rect_filled(rect, bottom, theme::accent_soft());
        }
        icons::paint(
            painter,
            Icon::Point,
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0)),
            ink,
        );
        painter.text(
            pos2(rect.left() + 28.0, rect.center().y),
            Align2::LEFT_CENTER,
            self.prompt,
            theme::font(theme::text::LABEL),
            ink,
        );
        response.clicked()
    }

    /// One pick: its number, icon and name, and its remove button. True when the button
    /// was clicked.
    fn row(&self, ui: &mut egui::Ui, index: usize, label: &str) -> bool {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, CornerRadius::ZERO, theme::hover());
        } else if index % 2 == 1 {
            painter.rect_filled(rect, CornerRadius::ZERO, theme::panel_header().gamma_multiply(0.5));
        }
        painter.text(
            pos2(rect.left() + 18.0, rect.center().y),
            Align2::RIGHT_CENTER,
            (index + 1).to_string(),
            theme::font(theme::text::SMALL),
            theme::muted(),
        );
        icons::paint(
            painter,
            self.icon,
            Rect::from_center_size(pos2(rect.left() + 30.0, rect.center().y), vec2(13.0, 13.0)),
            theme::accent(),
        );
        let name = Rect::from_min_max(pos2(rect.left() + 42.0, rect.top()), pos2(rect.right() - 26.0, rect.bottom()));
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(name).layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(label).size(theme::text::LABEL).color(theme::ink()))
                        .truncate(),
                )
                .on_hover_text(label);
            },
        );
        let remove = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(18.0, 18.0));
        let tip = format!("Remove {label}");
        let button = ui.interact(remove, self.id.with(("remove", index)), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tip));
        if button.hovered() {
            ui.painter().rect_filled(remove, CornerRadius::same(4), theme::hover());
        }
        icons::paint(ui.painter(), Icon::Close, remove.shrink(4.5), theme::muted());
        button.on_hover_text("Remove").clicked()
    }

    /// The grip under the rows. Returns the height the rows are dragged to.
    fn grip(&self, ui: &mut egui::Ui, width: f32, body: f32) -> Option<f32> {
        let (rect, response) = ui.allocate_exact_size(vec2(width, GRIP), Sense::drag());
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        let label = format!("Resize {}", self.title.unwrap_or("picks"));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, &label));
        let hot = response.hovered() || response.dragged();
        let painter = ui.painter();
        painter.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, theme::line()));
        let line = Rect::from_center_size(rect.center(), vec2(28.0, 2.0));
        painter.rect_filled(line, CornerRadius::same(1), if hot { theme::accent() } else { theme::line_strong() });
        let drag = response.drag_delta().y;
        (drag != 0.0).then(|| (body + drag).clamp(ROW, ROW * MOST_ROWS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_reads_in_the_singular_for_one() {
        assert_eq!(counted(1, "face"), "1 face");
        assert_eq!(counted(7, "edge"), "7 edges");
    }

    #[test]
    fn an_outcome_takes_out_the_row_or_every_row() {
        let mut items = vec![1, 2, 3];
        Outcome { removed: Some(1), ..Outcome::default() }.apply(&mut items);
        assert_eq!(items, [1, 3]);
        Outcome { removed: Some(9), ..Outcome::default() }.apply(&mut items);
        assert_eq!(items, [1, 3], "a row the list no longer has takes nothing out");
        Outcome { cleared: true, ..Outcome::default() }.apply(&mut items);
        assert!(items.is_empty());
    }
}
