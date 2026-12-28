//! The ring of quick commands: a marking menu for users who know where each command sits.
//! Holding Shift while right-clicking opens it in place of the menu, on the menu's own
//! ground and colours.

use crate::context_menu::{Choice, Item};
use crate::menu;
use crate::theme;
use egui::{Align2, CornerRadius, Id, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

const PILL_HEIGHT: f32 = 28.0;
const POSITIONS: [(f32, f32); 8] =
    [(0.0, -1.0), (0.72, -0.7), (1.0, 0.0), (0.72, 0.7), (0.0, 1.0), (-0.72, 0.7), (-1.0, 0.0), (-0.72, -0.7)];

pub(crate) struct Ring {
    pub title: String,
    /// The commands with their slot, so a command keeps its direction when a neighbour is
    /// left out.
    pub quick: Vec<(usize, Item)>,
}

pub(crate) struct Layout {
    pub bounds: Rect,
    pub pills: [Rect; 8],
}

fn text_width(ctx: &egui::Context, text: &str, size: f32) -> f32 {
    ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), theme::font(size), theme::ink()).size().x)
}

impl Layout {
    pub fn measure(ctx: &egui::Context, ring: &Ring, at: Pos2) -> Self {
        let mut widths = [0.0; 8];
        for (slot, item) in &ring.quick {
            widths[*slot] = text_width(ctx, &item.label, 12.0) + 42.0;
        }
        Self::ring(at, ctx.content_rect().shrink(6.0), widths)
    }

    /// Centred on the pointer, and moved back inside the window near its edges.
    fn ring(at: Pos2, available: Rect, pill_widths: [f32; 8]) -> Self {
        let size = vec2(440.0_f32.min(available.width()), 236.0_f32.min(available.height().max(28.0)));
        let bounds = inside(Rect::from_center_size(at, size), available);
        let horizontal_radius =
            150.0_f32.min((bounds.width() - pill_widths.iter().copied().fold(0.0, f32::max)).max(0.0) / 2.0);
        let vertical_radius = 92.0_f32.min((bounds.height() - PILL_HEIGHT).max(0.0) / 2.0);
        let pills = std::array::from_fn(|i| {
            Rect::from_center_size(
                bounds.center() + vec2(POSITIONS[i].0 * horizontal_radius, POSITIONS[i].1 * vertical_radius),
                vec2(pill_widths[i].min(bounds.width()), PILL_HEIGHT),
            )
        });
        Self { bounds, pills }
    }
}

fn inside(rect: Rect, bounds: Rect) -> Rect {
    Rect::from_min_size(
        pos2(
            rect.left().clamp(bounds.left(), (bounds.right() - rect.width()).max(bounds.left())),
            rect.top().clamp(bounds.top(), (bounds.bottom() - rect.height()).max(bounds.top())),
        ),
        rect.size(),
    )
}

fn pill(ui: &mut egui::Ui, item: &Item, rect: Rect, id: Id, lead: bool) -> bool {
    let response = ui.interact(rect, id, if item.enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, item.enabled, &item.label));
    let focused = item.enabled && menu::focus_shows(ui.ctx(), &response);
    let hot = item.enabled && (response.hovered() || focused);
    let look = menu::look(lead, item.danger, item.enabled, hot);
    let painter = ui.painter();
    let corners = CornerRadius::same((PILL_HEIGHT / 2.0) as u8);
    let ground = menu::frame().inner_margin(0).corner_radius(corners).shadow(theme::tokens().nav_shadow);
    painter.add(ground.paint(rect));
    painter.rect_filled(rect.shrink(1.0), corners, look.fill);
    if focused {
        painter.rect_stroke(rect, corners, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
    }
    let left = rect.left() + 10.0;
    item.mark.paint(painter, pos2(left + 7.5, rect.center().y), look.mark, item.enabled, hot);
    painter.text(
        pos2(left + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        &item.label,
        if lead { theme::font_medium(theme::text::LABEL) } else { theme::font(theme::text::LABEL) },
        look.ink,
    );
    let key = response.has_focus()
        && ui.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                || input.consume_key(egui::Modifiers::NONE, egui::Key::Space)
        });
    let clicked = item.enabled && (response.clicked() || key);
    response.on_hover_text(&item.tip);
    clicked
}

pub(crate) fn show(ui: &mut egui::Ui, ring: &Ring, layout: &Layout, mut focus: bool) -> Option<Choice> {
    let offset = ui.min_rect().min - layout.bounds.min;
    ui.set_min_size(layout.bounds.size());
    let bounds = layout.bounds.translate(offset);
    let painter = ui.painter().clone();
    let radius = 75.0_f32.min(bounds.height() / 2.0 - 18.0);
    painter.circle_filled(bounds.center(), radius, theme::popup().gamma_multiply(0.35));
    painter.circle_stroke(bounds.center(), radius, Stroke::new(1.0, theme::line_strong()));
    painter.circle_filled(bounds.center(), 3.5, theme::accent());
    let caption = painter.layout_no_wrap(ring.title.clone(), theme::font_medium(theme::text::SMALL), theme::muted());
    let caption_rect =
        Rect::from_center_size(bounds.center() + vec2(0.0, 23.0), vec2((caption.size().x + 16.0).min(180.0), 20.0));
    painter.add(menu::frame().inner_margin(0).shadow(egui::Shadow::NONE).paint(caption_rect));
    painter.with_clip_rect(caption_rect.shrink2(vec2(8.0, 0.0))).galley(
        pos2(caption_rect.left() + 8.0, caption_rect.center().y - caption.size().y / 2.0),
        caption,
        theme::muted(),
    );
    let mut choice = None;
    let group = ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui: &mut egui::Ui| {
        ui.set_min_size(bounds.size());
        for (slot, item) in &ring.quick {
            let rect = layout.pills[*slot].translate(offset);
            let id = ui.id().with(("quick", *slot, &item.label));
            if pill(ui, item, rect, id, *slot == 0 && !item.danger) {
                choice = Some(item.choice());
            }
            if focus && item.enabled {
                menu::take_keyboard(ui.ctx(), id);
                focus = false;
            }
        }
    });
    group.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Quick commands"));
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_fits_at_window_edges() {
        for size in [vec2(1440.0, 900.0), vec2(1280.0, 720.0), vec2(800.0, 600.0)] {
            let bounds = Rect::from_min_size(Pos2::ZERO, size).shrink(6.0);
            for point in
                [bounds.center(), bounds.left_top(), bounds.right_top(), bounds.left_bottom(), bounds.right_bottom()]
            {
                let ring = Layout::ring(point, bounds, [126.0; 8]);
                assert!(bounds.contains_rect(ring.bounds), "{size:?} {point:?}");
                for pill in ring.pills {
                    assert!(bounds.contains_rect(pill));
                }
            }
        }
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0));
        let at = pos2(720.0, 450.0);
        assert_eq!(Layout::ring(at, bounds, [126.0; 8]).bounds.center(), at);
    }
}
