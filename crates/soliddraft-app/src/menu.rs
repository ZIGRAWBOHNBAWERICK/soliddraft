//! The app's one right-click menu: a compact list in the frame's own colours. The thing
//! clicked is named on top, the most likely action comes first on a tinted row, and short
//! groups follow, split by thin lines. Icons, names and shortcuts each keep their column,
//! and longer lists open beside their row. The part's menus, the assembly and drawing
//! trees, the tabs and the command bar all draw it from here; the ring and the sketch
//! strips take its ground and colours.

use crate::icons::{self, Icon};
use crate::sketch::ConstraintKind;
use crate::theme::{self, edit_suite as size};
use egui::containers::menu::{MenuConfig, MenuState, SubMenu, menu_style};
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FocusDirection, FontId, Id, Key, Modifiers, PointerButton, Pos2, Rect, Response,
    Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use std::sync::Arc;

/// Where a row's icon and its name start, and the room kept at its right end.
const MARK_LEFT: f32 = 9.0;
const LABEL_LEFT: f32 = 33.0;
const RIGHT: f32 = 10.0;
/// The gap between the longest name and the shortcuts.
const SHORTCUT_GAP: f32 = 28.0;
/// The room for a check or a submenu's arrow.
const TAIL: f32 = 18.0;
/// A longer name is cut short with an ellipsis.
const LONGEST: f32 = 260.0;

/// The ground of every menu, ring button and sketch strip.
pub(crate) fn frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::popup())
        .stroke(Stroke::new(1.0, theme::popup_line()))
        .corner_radius(CornerRadius::same(theme::WINDOW_RADIUS))
        .inner_margin(size::MENU_PADDING)
        .shadow(theme::popup_shadow())
}

/// The style a menu's popup carries. A submenu takes its own frame from it.
pub(crate) fn style(style: &mut egui::Style) {
    menu_style(style);
    let frame = frame();
    style.spacing.menu_margin = frame.inner_margin;
    style.spacing.item_spacing = vec2(6.0, 0.0);
    style.visuals.window_fill = frame.fill;
    style.visuals.window_stroke = frame.stroke;
    style.visuals.menu_corner_radius = frame.corner_radius;
    style.visuals.popup_shadow = frame.shadow;
}

/// The colours of a row or ring button in its state.
pub(crate) struct Look {
    pub fill: Color32,
    pub ink: Color32,
    pub mark: Color32,
}

pub(crate) fn look(lead: bool, danger: bool, enabled: bool, hot: bool) -> Look {
    let none = Color32::TRANSPARENT;
    let one = |fill, ink| Look { fill, ink, mark: ink };
    if !enabled {
        one(none, theme::muted().gamma_multiply(0.6))
    } else if lead {
        if hot { one(theme::accent(), theme::on_accent()) } else { one(theme::accent_soft(), theme::selection_ink()) }
    } else if danger {
        one(if hot { theme::error_soft() } else { none }, theme::error())
    } else if hot {
        one(theme::hover(), theme::ink())
    } else {
        Look { fill: none, ink: theme::ink(), mark: theme::muted() }
    }
}

/// What stands before a row's name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Mark {
    /// Nothing, in a list whose rows are only names. A chosen row's check goes here.
    None,
    Icon(Icon),
    /// A sketch relation's own glyph.
    Relation(ConstraintKind),
}

impl Mark {
    pub fn paint(&self, painter: &egui::Painter, centre: Pos2, color: Color32, enabled: bool, hot: bool) {
        let rect = |side: f32| Rect::from_center_size(centre, vec2(side, side));
        match self {
            Mark::None => {}
            Mark::Icon(icon) => icons::paint(painter, *icon, rect(size::ICON_SIZE - 1.0), color),
            Mark::Relation(kind) => {
                let look = if hot { crate::sketcher::GlyphLook::Hovered } else { crate::sketcher::GlyphLook::Plain };
                crate::sketcher::paint_glyph(painter, kind, rect(size::ICON_SIZE), look);
                if !enabled {
                    let veil = theme::popup().gamma_multiply(0.6);
                    painter.rect_filled(rect(size::ICON_SIZE + 1.0), CornerRadius::same(3), veil);
                }
            }
        }
    }
}

/// One row of a menu.
pub(crate) struct Row {
    mark: Mark,
    label: String,
    shortcut: String,
    why: String,
    enabled: bool,
    selected: bool,
    lead: bool,
    danger: bool,
    more: bool,
}

impl Row {
    pub fn new(icon: Icon, label: impl Into<String>) -> Self {
        Self::marked(Mark::Icon(icon), label)
    }

    pub fn marked(mark: Mark, label: impl Into<String>) -> Self {
        Row {
            mark,
            label: label.into(),
            shortcut: String::new(),
            why: String::new(),
            enabled: true,
            selected: false,
            lead: false,
            danger: false,
            more: false,
        }
    }

    /// The most likely action, on the tinted row at the top.
    pub fn lead(mut self) -> Self {
        self.lead = true;
        self
    }

    /// An action that takes something away.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = shortcut.into();
        self
    }

    /// Whether what the row switches is on now.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Greys the row when it cannot run now; hovering it then says `why`.
    pub fn enabled(mut self, enabled: bool, why: impl Into<String>) -> Self {
        self.enabled = enabled;
        self.why = why.into();
        self
    }

    /// Shows the row and closes the menu when it is chosen. Returns whether it was.
    pub fn show(self, ui: &mut Ui) -> bool {
        let response = self.draw(ui, false);
        list_row(ui, self.enabled.then_some(response.id));
        let key = self.enabled
            && response.has_focus()
            && ui.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || input.consume_key(egui::Modifiers::NONE, egui::Key::Space)
            });
        let chosen = self.enabled && (response.clicked() || key);
        if !self.enabled && !self.why.is_empty() {
            response.on_hover_text(self.why);
        }
        if chosen {
            ui.close();
        }
        chosen
    }

    /// Shows the row with a menu of its own, which opens beside it.
    pub fn more<R>(self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.beside(ui, SubMenu::new(), add)
    }

    /// Shows the row with a panel of controls beside it, which stays open while they are used.
    pub fn panel<R>(self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let stay = egui::PopupCloseBehavior::CloseOnClickOutside;
        self.beside(ui, SubMenu::new().config(MenuConfig::new().close_behavior(stay).style(style)), add)
    }

    fn beside<R>(mut self, ui: &mut Ui, menu: SubMenu, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.more = true;
        let id = SubMenu::id_from_widget_id(ui.next_auto_id());
        let open = MenuState::from_ui(ui, |state, _| state.open_item == Some(id));
        let response = self.draw(ui, open);
        list_row(ui, self.enabled.then_some(response.id));
        // Right goes into the submenu, and so does the key that opens it.
        let right = response.has_focus() && arrow(ui, Key::ArrowRight);
        let by_key = response.clicked() && !response.clicked_by(PointerButton::Primary);
        if right {
            // egui forgets an open submenu that has not been on screen yet.
            MenuState::mark_shown(ui.ctx(), id);
            MenuState::from_ui(ui, |state, _| state.open_item = Some(id));
        }
        let entering = id.with("entering");
        if right || by_key && !open {
            ui.data_mut(|data| data.insert_temp(entering, true));
        }
        let shown = menu.show(ui, &response, |ui| {
            let (inner, rows) = level(ui, add);
            if ui.data(|data| data.get_temp::<bool>(entering)).is_some() {
                // The first frame only measures the submenu, and would lose the focus again.
                if !ui.is_sizing_pass()
                    && let Some(first) = rows.first()
                {
                    move_to(ui.ctx(), *first);
                    ui.data_mut(|data| data.remove::<bool>(entering));
                }
                ui.ctx().request_repaint();
            }
            (inner, rows)
        })?;
        let (inner, rows) = shown.inner;
        let within = ui.memory(|memory| memory.focused()).is_some_and(|focused| rows.contains(&focused));
        if within && arrow(ui, Key::ArrowLeft) {
            MenuState::from_ui(ui, |state, _| state.open_item = None);
            move_to(ui.ctx(), response.id);
        } else if !shown.response.should_close() && in_use(ui, id, shown.response.rect, within) {
            MenuState::from_ui(ui, |state, _| state.open_item = Some(id));
        }
        Some(inner)
    }

    fn draw(&self, ui: &mut Ui, open: bool) -> Response {
        let font = if self.lead { theme::font_medium(size::BODY_SIZE) } else { theme::font(size::BODY_SIZE) };
        let label = text(ui, &self.label, font);
        let shortcut = text(ui, &self.shortcut, theme::font(size::SMALL_SIZE + 0.5));
        let check_at_end = self.selected && self.mark != Mark::None;
        let tail = if self.more || check_at_end { TAIL } else { 0.0 };
        let mut width = LABEL_LEFT + label.size().x + tail + RIGHT;
        if !self.shortcut.is_empty() {
            width += SHORTCUT_GAP + shortcut.size().x;
        }
        let height = if self.lead { size::MENU_LEAD_HEIGHT } else { size::MENU_ROW_HEIGHT };
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, response) = allocate(ui, width, height, sense);
        response.widget_info(|| {
            let kind = egui::WidgetType::Button;
            if self.selected {
                egui::WidgetInfo::selected(kind, self.enabled, true, &self.label)
            } else {
                egui::WidgetInfo::labeled(kind, self.enabled, &self.label)
            }
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let focused = self.enabled && focus_shows(ui.ctx(), &response);
        let hot = self.enabled && (open || response.hovered() || focused && !self.lead);
        let look = look(self.lead, self.danger, self.enabled, hot);
        let painter = ui.painter();
        let corners = CornerRadius::same(size::MENU_ROW_RADIUS);
        painter.rect_filled(rect, corners, look.fill);
        if focused {
            painter.rect_stroke(rect, corners, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
        }
        let y = rect.center().y;
        let mark = pos2(rect.left() + MARK_LEFT + size::ICON_SIZE / 2.0, y);
        self.mark.paint(painter, mark, look.mark, self.enabled, hot);
        painter.galley(pos2(rect.left() + LABEL_LEFT, y - label.size().y / 2.0), label, look.ink);
        let end = rect.right() - RIGHT;
        let square = |x: f32, side: f32| Rect::from_center_size(pos2(x, y), vec2(side, side));
        if self.more {
            icons::paint(painter, Icon::ChevronRight, square(end - 4.0, 11.0), look.mark);
        }
        if self.selected {
            let ink = if self.lead && hot { look.ink } else { theme::accent() };
            let x = if check_at_end { end - 5.0 } else { mark.x };
            icons::paint(painter, Icon::Check, square(x, 13.0), ink);
        }
        let ink = if self.lead || !self.enabled { look.ink } else { theme::muted() };
        painter.galley(pos2(end - tail - shortcut.size().x, y - shortcut.size().y / 2.0), shortcut, ink);
        response
    }
}

/// Where the rows of the menu on this layer are listed, as drawn this frame.
fn rows_id(ui: &Ui) -> Id {
    ui.layer_id().id.with("menu_rows")
}

/// Lists a row the keyboard can go to.
fn list_row(ui: &Ui, row: Option<Id>) {
    let list = rows_id(ui);
    if let Some(row) = row {
        ui.data_mut(|data| data.get_temp_mut_or_default::<Vec<Id>>(list).push(row));
    }
}

/// Draws one menu's rows and returns them, then moves the keyboard among them: up and down
/// go round, and no arrow takes it out of the menu.
fn level<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> (R, Vec<Id>) {
    let list = rows_id(ui);
    ui.data_mut(|data| data.remove::<Vec<Id>>(list));
    let shown = add(ui);
    let rows: Vec<Id> = ui.data(|data| data.get_temp(list)).unwrap_or_default();
    let focused = ui.memory(|memory| memory.focused());
    if let Some(at) = rows.iter().position(|row| Some(*row) == focused) {
        // Left and right are a submenu row's to read; here they only stay in the menu.
        if ui.input(|input| input.key_pressed(Key::ArrowLeft) || input.key_pressed(Key::ArrowRight)) {
            ui.memory_mut(|memory| memory.move_focus(FocusDirection::None));
        }
        let [up, down] = [Key::ArrowUp, Key::ArrowDown].map(|key| arrow(ui, key));
        if up || down {
            let step = if down { 1 } else { rows.len() - 1 };
            move_to(ui.ctx(), rows[(at + step) % rows.len()]);
            // A submenu shuts when the keyboard leaves its row.
            MenuState::from_ui(ui, |state, _| state.open_item = None);
        }
    }
    (shown, rows)
}

/// Takes an arrow key for the menu, so it does not move the focus by position as well.
fn arrow(ui: &Ui, key: Key) -> bool {
    let taken = ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
    if taken {
        ui.memory_mut(|memory| memory.move_focus(FocusDirection::None));
    }
    taken
}

/// Puts the keyboard on `row` and marks it.
fn move_to(ctx: &egui::Context, row: Id) {
    ctx.memory_mut(|memory| memory.request_focus(row));
    ctx.data_mut(|data| data.remove::<Id>(quiet()));
    ctx.request_repaint();
}

/// Whether a submenu stays although the pointer rests on another row, which would shut it:
/// while something dragged from it is held, and until the pointer moves after that drag or
/// with the keyboard inside.
fn in_use(ui: &Ui, submenu: Id, rect: Rect, keyboard: bool) -> bool {
    let (down, from, still) =
        ui.input(|input| (input.pointer.any_down(), input.pointer.press_origin(), input.pointer.delta() == Vec2::ZERO));
    let key = submenu.with("dragged");
    let dragged = down && from.is_some_and(|at| rect.contains(at))
        || still && ui.data(|data| data.get_temp::<bool>(key)) == Some(true);
    ui.data_mut(|data| data.insert_temp(key, dragged));
    dragged || still && keyboard
}

/// One line of text, cut short past [`LONGEST`], in the colour it is painted with.
fn text(ui: &Ui, text: &str, font: FontId) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, Color32::PLACEHOLDER);
    job.wrap = TextWrapping::truncate_at_width(LONGEST);
    ui.painter().layout_job(job)
}

/// Room for one line of the menu, as wide as the widest one.
fn allocate(ui: &mut Ui, width: f32, height: f32, sense: Sense) -> (Rect, Response) {
    let least = width.max(size::MENU_MIN_WIDTH - 2.0 * f32::from(size::MENU_PADDING));
    let width = if ui.is_sizing_pass() { least } else { least.max(ui.available_width()) };
    ui.allocate_exact_size(vec2(width, height), sense)
}

/// The name of what the menu is for, over the rows' names and clear of the pointer.
pub(crate) fn title(ui: &mut Ui, name: &str) {
    let galley = text(ui, name, theme::font_medium(size::SMALL_SIZE + 0.5));
    let (rect, response) = allocate(ui, LABEL_LEFT + galley.size().x + RIGHT, size::MENU_TITLE_HEIGHT, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
    let at = pos2(rect.left() + LABEL_LEFT, rect.center().y - galley.size().y / 2.0 - 1.0);
    ui.painter().galley(at, galley, theme::muted());
}

/// A quiet fact about it, with its value at the right.
pub(crate) fn fact(ui: &mut Ui, name: &str, value: &str) {
    let font = theme::font(size::SMALL_SIZE + 0.5);
    let width = text(ui, name, font.clone()).size().x + text(ui, value, font.clone()).size().x;
    let (rect, response) =
        allocate(ui, LABEL_LEFT + width + SHORTCUT_GAP + RIGHT, size::MENU_TITLE_HEIGHT - 4.0, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{name}: {value}")));
    let y = rect.center().y;
    let painter = ui.painter();
    painter.text(pos2(rect.left() + LABEL_LEFT, y), Align2::LEFT_CENTER, name, font.clone(), theme::muted());
    painter.text(pos2(rect.right() - RIGHT, y), Align2::RIGHT_CENTER, value, font, theme::ink());
}

/// The thin line between two groups.
pub(crate) fn line(ui: &mut Ui) {
    let (rect, _) = allocate(ui, 0.0, size::MENU_LINE_HEIGHT, Sense::hover());
    let x = rect.x_range().shrink(4.0);
    ui.painter().hline(x, rect.center().y.round() - 0.5, Stroke::new(1.0, theme::popup_line()));
}

/// The menu's content: its title over its rows, as one named group.
pub(crate) fn list<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let group = ui.scope(|ui| {
        title(ui, name);
        level(ui, add).0
    });
    group.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Right-click menu"));
    group.inner
}

/// The menu a right-click on `response` opens.
pub(crate) fn context(response: &Response, name: &str, add: impl FnOnce(&mut Ui)) {
    egui::Popup::context_menu(response).style(style).frame(frame()).show(|ui| list(ui, name, add));
}

/// Gives a menu that just opened the keyboard, on `id`. The focus stays unmarked until a
/// key moves it, so a menu opened with the mouse has no row picked out.
pub(crate) fn take_keyboard(ctx: &egui::Context, id: Id) {
    ctx.memory_mut(|memory| memory.request_focus(id));
    ctx.data_mut(|data| data.insert_temp(quiet(), id));
}

fn quiet() -> Id {
    Id::new("menu_quiet_focus")
}

/// Whether `response` has the keyboard and should show it.
pub(crate) fn focus_shows(ctx: &egui::Context, response: &Response) -> bool {
    if !response.has_focus() {
        return false;
    }
    let moved = [Key::Tab, Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight];
    if ctx.input(|input| moved.iter().any(|key| input.key_pressed(*key))) {
        ctx.data_mut(|data| data.remove::<Id>(quiet()));
    }
    ctx.data(|data| data.get_temp::<Id>(quiet())) != Some(response.id)
}
