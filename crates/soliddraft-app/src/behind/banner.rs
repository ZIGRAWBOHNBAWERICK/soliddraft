//! The banner over a view or above its results: one look for all of them.

use crate::icons::{self, Icon};
use crate::state::AppAction;
use crate::theme;
use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

/// What a banner is about, which its colour says too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something shows an older state.
    Behind,
    /// Something was brought up to date.
    Updated,
    /// Something is missing or was lost.
    Wrong,
}

/// What a banner says, and what it offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub head: String,
    pub detail: String,
    pub tone: Tone,
    /// It may be over in a moment, as while a part builds: said only once it lasts.
    pub settling: bool,
    /// The first brings the view up to date.
    pub buttons: Vec<(&'static str, AppAction)>,
    pub close: Option<AppAction>,
}

impl Notice {
    fn colours(&self) -> (Color32, Color32, Icon) {
        match self.tone {
            Tone::Behind => (theme::warn(), theme::warn_soft(), Icon::Warning),
            Tone::Updated => (theme::ok(), theme::ok_soft(), Icon::Check),
            Tone::Wrong => (theme::error(), theme::error_soft(), Icon::Warning),
        }
    }

    /// The whole of it as one text.
    pub fn text(&self) -> String {
        if self.detail.is_empty() { self.head.clone() } else { format!("{}. {}", self.head, self.detail) }
    }
}

/// How long something that settles may take before it is said.
const SETTLES: f64 = 0.7;
/// The most a banner over a view is wide.
const WIDEST: f32 = 760.0;
/// The room for the icon left of the text, and the space at the other edges.
const LEFT: f32 = 34.0;
const EDGE: f32 = 10.0;
/// The least the text gets beside the buttons; with less they go below it.
const TEXT: f32 = 170.0;
const BUTTON: f32 = 24.0;
const GAP: f32 = 6.0;

/// Draws `notice` at the top of the view in `view`, `down` from its edge, clear of what stands
/// `aside` in its corners. Returns what was clicked.
pub fn over(ui: &mut Ui, view: Rect, down: f32, aside: f32, notice: Option<&Notice>) -> Option<AppAction> {
    let id = ui.id().with("behind banner");
    let notice = lasting(ui, id, notice)?;
    let widest = (view.width() - 2.0 * aside).clamp((view.width() - 16.0).min(240.0), WIDEST);
    let laid = Laid::new(ui, notice, widest, true);
    let at = pos2((view.center().x - laid.size.x / 2.0).round(), view.top() + down);
    let area = Rect::from_min_size(at, laid.size);
    laid.show(ui, id, area, notice)
}

/// Draws `notice` across the panel, in the flow of what is in it.
pub fn inline(ui: &mut Ui, notice: Option<&Notice>) -> Option<AppAction> {
    let id = ui.id().with("behind banner");
    let notice = lasting(ui, id, notice)?;
    let laid = Laid::new(ui, notice, ui.available_width(), false);
    let (area, _) = ui.allocate_exact_size(laid.size, Sense::hover());
    let clicked = laid.show(ui, id, area, notice);
    ui.add_space(6.0);
    clicked
}

fn lasting<'a>(ui: &Ui, id: egui::Id, notice: Option<&'a Notice>) -> Option<&'a Notice> {
    let Some(notice) = notice.filter(|n| n.settling) else {
        ui.data_mut(|d| d.remove::<f64>(id));
        return notice;
    };
    let now = ui.input(|i| i.time);
    let since = ui.data_mut(|d| *d.get_temp_mut_or(id, now));
    if now - since < SETTLES {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(SETTLES - (now - since)));
        return None;
    }
    Some(notice)
}

/// A banner's texts and buttons, measured.
struct Laid {
    head: std::sync::Arc<egui::Galley>,
    detail: Option<std::sync::Arc<egui::Galley>>,
    widths: Vec<f32>,
    beside: bool,
    size: egui::Vec2,
}

impl Laid {
    fn new(ui: &Ui, notice: &Notice, widest: f32, fit: bool) -> Laid {
        let painter = ui.painter();
        let label =
            |text: &str| painter.layout_no_wrap(text.to_owned(), theme::font_medium(12.0), theme::ink()).size().x;
        let widths: Vec<f32> = notice.buttons.iter().map(|(text, _)| label(text) + 22.0).collect();
        let row = widths.iter().map(|w| w + GAP).sum::<f32>();
        let close = if notice.close.is_some() { 22.0 } else { 0.0 };
        let beside = widest - LEFT - EDGE - close - row >= TEXT;
        let room = widest - LEFT - EDGE - close - if beside { row } else { 0.0 };
        let head = painter.layout(notice.head.clone(), theme::font_semibold(12.0), theme::ink(), room);
        let detail = (!notice.detail.is_empty())
            .then(|| painter.layout(notice.detail.clone(), theme::font(11.5), theme::ink(), room));
        let text = detail.as_ref().map_or(vec2(0.0, 0.0), |d| d.size() + vec2(0.0, 2.0));
        let text = vec2(head.size().x.max(text.x), head.size().y + text.y);
        let wide = LEFT + text.x + EDGE + close + if beside { row } else { 0.0 };
        let wide = wide.max(LEFT + row + EDGE);
        let below = if beside || widths.is_empty() { 0.0 } else { BUTTON + GAP };
        let least = if widths.is_empty() || !beside { 0.0 } else { BUTTON };
        let size = vec2(if fit { wide.ceil().min(widest) } else { widest }, (text.y.max(least) + 14.0 + below).ceil());
        Laid { head, detail, widths, beside, size }
    }

    fn show(self, ui: &mut Ui, id: egui::Id, area: Rect, notice: &Notice) -> Option<AppAction> {
        let (colour, ground, icon) = notice.colours();
        // It takes the clicks on it, so none reaches the view beneath.
        let whole = ui.interact(area, id, Sense::click_and_drag());
        let text = notice.text();
        whole.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text));
        let painter = ui.painter();
        let edge = Stroke::new(1.0, colour.gamma_multiply(0.5));
        painter.rect(area, CornerRadius::same(8), ground, edge, StrokeKind::Inside);
        let texts = self.head.size().y + self.detail.as_ref().map_or(0.0, |d| d.size().y + 2.0);
        let band = if self.beside || self.widths.is_empty() { area.height() } else { texts + 14.0 };
        let mut at = pos2(area.left() + LEFT, area.top() + ((band - texts) / 2.0).round());
        let mark = pos2(area.left() + 18.0, at.y + self.head.size().y / 2.0);
        icons::paint(painter, icon, Rect::from_center_size(mark, vec2(14.0, 14.0)), colour);
        let under = self.head.size().y + 2.0;
        painter.galley(at, self.head, theme::ink());
        if let Some(detail) = self.detail {
            at.y += under;
            painter.galley(at, detail, theme::ink());
        }

        let mut clicked = None;
        let mut right = area.right() - EDGE;
        if let Some(close) = &notice.close {
            let r = Rect::from_center_size(pos2(right - 6.0, area.top() + (band / 2.0).min(18.0)), vec2(20.0, 20.0));
            let cross = put(ui, r, egui::Button::new(egui::RichText::new("×").size(13.0)).frame(false));
            cross.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close this message"));
            if cross.clicked() {
                clicked = Some(close.clone());
            }
            right -= 22.0;
        }
        let row: f32 = self.widths.iter().map(|w| w + GAP).sum::<f32>() - GAP;
        let (mut x, y) = if self.beside {
            (right - row, area.center().y - BUTTON / 2.0)
        } else {
            (area.left() + LEFT, area.top() + band - GAP + 2.0)
        };
        for (i, ((label, action), width)) in notice.buttons.iter().zip(&self.widths).enumerate() {
            let r = Rect::from_min_size(pos2(x, y), vec2(*width, BUTTON));
            let words = egui::RichText::new(*label).family(theme::medium()).size(12.0);
            let button = if i == 0 && notice.tone != Tone::Updated {
                egui::Button::new(words.color(theme::on_accent())).fill(colour)
            } else {
                egui::Button::new(words)
            };
            let button = put(ui, r, button.min_size(r.size()));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control(format!("Banner: {label}"), button.rect);
            if button.clicked() {
                clicked = Some(action.clone());
            }
            x += width + GAP;
        }
        clicked
    }
}

fn put(ui: &mut Ui, r: Rect, button: egui::Button<'_>) -> egui::Response {
    ui.new_child(
        UiBuilder::new().max_rect(r).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)),
    )
    .add(button)
}
