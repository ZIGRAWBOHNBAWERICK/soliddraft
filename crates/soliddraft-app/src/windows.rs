//! Where a floating window first opens. egui's own choice is the top left corner, over the File
//! menu, so every window says its place; the user drags it anywhere under the menu bar after. A
//! question, a report or work under way opens in the middle. A tool used while the model is
//! looked at opens in the view's top left corner, clear of the middle. None lies over the menu
//! bar, however tall it is for the program's window.

use crate::state::AppState;
use egui::{Align2, AreaState, Id, Rect, Window, pos2, vec2};

/// The program's window under its menu bar, where floating windows stay.
pub(crate) fn below_menu(ctx: &egui::Context) -> Rect {
    let mut room = ctx.content_rect();
    room.min.y += crate::theme::MENU_HEIGHT;
    room
}

/// The viewport a document draws in: the part's, the assembly's, or the page when a
/// drawing or no view stands. Notices and answers stay inside it, clear of panels.
pub(crate) fn view_area(ctx: &egui::Context, state: &AppState) -> Rect {
    if let Some(session) = state.assembly.session.as_ref().filter(|_| state.assembly.is_active())
        && session.viewport.rect.is_positive()
    {
        return session.viewport.rect;
    }
    if !state.drawing.is_active() && state.viewport.rect.is_positive() {
        return state.viewport.rect;
    }
    ctx.content_rect()
}

/// The part of the view that floating notices and answers can use: below the bars over its
/// top and above the navigation bar at its foot, away from the side panels.
pub(crate) fn free_view(ctx: &egui::Context, state: &AppState) -> Rect {
    let view = view_area(ctx, state);
    let drawing = state.drawing.is_active() || state.drawing.new.is_some();
    let top_inset = if state.assembly.is_active() || drawing { 0.0 } else { state.viewport.top_inset };
    let top = view.top() + top_inset + 8.0;
    let foot = if drawing { 8.0 } else { 56.0 };
    let free = Rect::from_min_max(
        egui::pos2(view.left() + 8.0, top),
        egui::pos2(view.right() - 8.0, (view.bottom() - foot).max(top)),
    );
    let free = if free.width() < 120.0 || free.height() < 40.0 { view.shrink(4.0) } else { free };
    let sheet = state
        .options_details
        .then(|| AreaState::load(ctx, Id::new("document_options_details")).map(|area| area.rect()))
        .flatten()
        .filter(|sheet| sheet.is_positive() && free.intersects(*sheet));
    let Some(sheet) = sheet else { return free };
    let gap = 8.0;
    let left = Rect::from_min_max(free.min, pos2((sheet.left() - gap).max(free.left()), free.bottom()));
    let right = Rect::from_min_max(pos2((sheet.right() + gap).min(free.right()), free.top()), free.max);
    let side = [left, right]
        .into_iter()
        .filter(|part| part.width() >= 120.0 && part.height() >= 40.0)
        .max_by(|a, b| (a.width() * a.height()).total_cmp(&(b.width() * b.height())));
    side.unwrap_or(free)
}

/// A menu or a drop-down list is as tall as what it holds, up to the window: egui stops them
/// at 400 and 200 points otherwise.
pub(crate) fn lists_reach_the_window(ctx: &egui::Context) {
    let room = ctx.content_rect().height() - 16.0;
    let spacing = &ctx.global_style().spacing;
    if (spacing.default_area_size.y, spacing.combo_height) != (room, room) {
        ctx.all_styles_mut(|style| {
            style.spacing.default_area_size.y = room;
            style.spacing.combo_height = room;
        });
    }
}

pub(crate) trait Place {
    /// The middle of the program's window.
    fn in_middle(self, ctx: &egui::Context) -> Self;
    /// The top left corner of the view in `view`; the middle while no view has been drawn.
    fn beside(self, ctx: &egui::Context, view: Rect) -> Self;
}

impl Place for Window<'_> {
    fn in_middle(self, ctx: &egui::Context) -> Self {
        self.constrain_to(below_menu(ctx)).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center())
    }

    fn beside(self, ctx: &egui::Context, view: Rect) -> Self {
        if !view.is_positive() || !view.is_finite() {
            return self.in_middle(ctx);
        }
        self.constrain_to(below_menu(ctx)).default_pos(view.left_top() + vec2(12.0, 12.0))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// The class of the fault: a window that names no place opens over the File menu.
    #[test]
    fn every_window_says_where_it_opens() {
        let places = [".in_middle(", ".beside(", ".default_pos(", ".anchor(", ".fixed_pos(", ".current_pos("];
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut unplaced = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("the sources") {
                let path = entry.expect("a source").path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let marker = concat!("egui::Window", "::new");
                for (at, _) in text.match_indices(marker) {
                    // The builder's statement, and the one after where the window was kept.
                    let chain: String = text[at..].split_inclusive(';').take(2).collect();
                    let chain = chain.split(".show(").next().unwrap_or_default();
                    if !places.iter().any(|place| chain.contains(place)) {
                        unplaced.push(format!("{}:{}", path.display(), text[..at].lines().count() + 1));
                    }
                }
            }
        }
        assert!(unplaced.is_empty(), "windows with no place to open: {unplaced:?}");
    }
}
