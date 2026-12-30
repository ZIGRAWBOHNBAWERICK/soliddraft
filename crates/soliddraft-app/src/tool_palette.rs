//! D1 Clear Bench top tool strip: workspace tab row (`Solid`, `Sketch`, `Assembly`,
//! `Inspect`, `View` or the active document's workspaces) above a 58px icon-over-label
//! tool strip with a primary cobalt `Start sketch` CTA and a red `Close sketch` button
//! in sketch mode. Keeps the panel id `"tool_palette"` and `ToolDrag` chip drag support.

use crate::commands::{self, CommandSpec, Rank, Tab};
use crate::icons;
use crate::state::{AppAction, AppState, RibbonTab};
use crate::theme;
use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

/// Total height of the workspace tab strip + icon-over-label tool strip.
pub const HEIGHT: f32 =
    theme::clear_bench::SPACING.workspace_strip_height + theme::clear_bench::SPACING.tool_strip_height;

pub fn panel(root: &mut egui::Ui, state: &mut AppState) {
    egui::Panel::top("tool_palette")
        .exact_size(HEIGHT)
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::ribbon()).inner_margin(egui::Margin::ZERO))
        .show_separator_line(false)
        .show(root, |ui| show(ui, state));
}

fn label(command: &CommandSpec, state: &AppState) -> String {
    match command.id {
        "sketch" if !state.in_sketch() => "Start sketch".to_owned(),
        "smart_dimension" => "Smart Dimension".to_owned(),
        _ => command.tile_in(state),
    }
}

/// Short label painted beneath the 20px icon so cards stay crisp and single-line.
fn card_caption(command: &CommandSpec, state: &AppState) -> String {
    match command.id {
        "sketch" if !state.in_sketch() => "New Sketch".to_owned(),
        "smart_dimension" => "Smart Dim".to_owned(),
        _ => command.tile_caption(state),
    }
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let full_rect = ui.max_rect();
    let ws_h = theme::spacing().workspace_strip_height;
    let strip_h = theme::spacing().tool_strip_height;

    // An open sketch keeps the part on its Sketch workspace until closed.
    let locked = state.in_sketch() && !state.drawing.is_active() && !state.assembly.is_active();
    if locked {
        state.ribbon_tab = RibbonTab::Sketch;
    }

    // 1. Workspace tab strip (28px)
    ui.allocate_ui_with_layout(vec2(full_rect.width(), ws_h), egui::Layout::left_to_right(egui::Align::BOTTOM), |ui| {
        ui.add_space(10.0);
        ui.spacing_mut().item_spacing.x = 2.0;
        let current = state.workspace();
        for tab in state.workspaces() {
            let selected = current == tab;
            let enabled = !locked || selected;
            let hint = if enabled { tab.label().to_owned() } else { "Close sketch to change workspace".to_owned() };
            let resp = workspace_tab(ui, tab.label(), &format!("{} tab", tab.label()), &hint, enabled, selected);
            if enabled && resp.clicked() {
                state.select_workspace(tab);
            }
        }
    });
    ui.painter().hline(full_rect.x_range(), full_rect.top() + ws_h - 0.5, Stroke::new(1.0, theme::line_faint()));

    // 2. Icon-over-label tool strip (58px)
    let tab = state.workspace();
    let mut pending: Option<&'static CommandSpec> = None;
    let mut relations_anchor = Rect::NOTHING;

    ui.allocate_ui_with_layout(
        vec2(full_rect.width(), strip_h),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add_space(10.0);
            // The sketch's solve status sits at the far right. Its room is kept on the Sketch
            // workspace with no sketch open too, so the tools stand where they will stand.
            if locked {
                ui.add_space(6.0);
                if let Some(sketch) = &state.sketch {
                    sketch_status_pill(ui, &sketch.sketch.status);
                }
                ui.add_space(8.0);
            } else if tab == Tab::Part(RibbonTab::Sketch) {
                let pill = pill_width(ui) + ui.spacing().item_spacing.x;
                ui.add_space(6.0 + pill + 8.0);
            }

            // Icon-over-label tool cards, left to right. When a tab has more tools than the strip
            // is wide, the least used fold into the More menu at its end, so no tool is scrolled
            // out of sight.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                // Start sketch leads both of a part's modelling workspaces, and Close sketch
                // stands in its place while a sketch is open.
                let start = matches!(tab, Tab::Part(RibbonTab::Solid | RibbonTab::Sketch));
                let mut lead: Vec<(&'static CommandSpec, bool)> = Vec::new();
                if start {
                    lead.push((commands::get("sketch").expect("the registry has Start sketch"), true));
                }
                if tab == Tab::Part(RibbonTab::Sketch) {
                    lead.push((commands::get("smart_dimension").expect("the registry has Smart Dimension"), false));
                }
                let mut groups: Vec<Group> = Vec::new();
                for (name, commands) in commands::ribbon(tab) {
                    if state.drawing.is_active() && name == "Assistant" {
                        continue;
                    }
                    let create = is_create_group(state, tab, name);
                    let tools: Vec<Tool> = commands
                        .into_iter()
                        .filter(|(command, _)| {
                            (command.shown)(state)
                                && (tab != Tab::Part(RibbonTab::Solid) || crate::create_menu::shows(state, command))
                                && !(start && command.id == "sketch")
                                && command.id != "smart_dimension"
                        })
                        .map(|(command, rank)| Tool { command, rank, width: card_width(ui, state, command, false) })
                        .collect();
                    // Every create command is a row of the Create menu, which leads its group,
                    // so the group shows even when every create command is unpinned.
                    if !tools.is_empty() || create {
                        let menu = is_for_one_kind_of_part(name).then(|| menu_width(ui, name));
                        groups.push(Group { name, tools, head: if create { CREATE + GAP } else { 0.0 }, menu });
                    }
                }
                let lead_width: f32 = lead.iter().map(|(c, primary)| card_width(ui, state, c, *primary) + GAP).sum();
                let shown = fit(&groups, lead_width, ui.available_width() - 10.0);

                egui::ScrollArea::horizontal()
                    .id_salt(("d1_tool_strip", state.drawing.is_active(), state.assembly.is_active(), tab.id()))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = GAP;
                            let mut drew_any = false;
                            for (command, primary) in &lead {
                                if command.id == "sketch" && state.in_sketch() {
                                    let width = card_width(ui, state, command, *primary);
                                    if close_sketch_button(ui, width).clicked() {
                                        state.push(AppAction::ExitSketch);
                                    }
                                } else {
                                    let resp = tool_card(ui, state, command, *primary);
                                    state.answers.tile(command.id, resp.rect);
                                    if resp.clicked() {
                                        pending = Some(*command);
                                    }
                                }
                                drew_any = true;
                            }
                            // What folds without a menu of its own, by group.
                            let mut folded: Vec<(&'static str, Vec<&'static CommandSpec>)> = Vec::new();
                            for (group, shown) in groups.iter().zip(&shown) {
                                let rest: Vec<_> = group
                                    .tools
                                    .iter()
                                    .zip(shown)
                                    .filter(|(_, on)| !**on)
                                    .map(|(t, _)| t.command)
                                    .collect();
                                let own_menu = group.menu.is_some() && !rest.is_empty();
                                if group.head > 0.0 || own_menu || shown.contains(&true) {
                                    if drew_any {
                                        group_divider(ui);
                                    }
                                    drew_any = true;
                                }
                                if group.head > 0.0 {
                                    crate::create_menu::button(ui, state, CREATE);
                                }
                                for (tool, _) in group.tools.iter().zip(shown).filter(|(_, on)| **on) {
                                    let resp = tool_card(ui, state, tool.command, false);
                                    state.answers.tile(tool.command.id, resp.rect);
                                    if tool.command.id == "relations" {
                                        relations_anchor = resp.rect;
                                    }
                                    if resp.clicked() {
                                        pending = Some(tool.command);
                                    }
                                }
                                if own_menu {
                                    let caption = if shown.contains(&true) { "More" } else { group.name };
                                    let name = format!("More {} tools", group.name);
                                    more_card(ui, state, caption, &name, &[(group.name, rest)], &mut pending);
                                } else if !rest.is_empty() {
                                    folded.push((group.name, rest));
                                }
                            }
                            if !folded.is_empty() {
                                if drew_any {
                                    group_divider(ui);
                                }
                                let more = more_card(ui, state, "More", "More tools", &folded, &mut pending);
                                for command in folded.iter().flat_map(|(_, tools)| tools) {
                                    state.answers.tile(command.id, more);
                                }
                                if folded.iter().flat_map(|(_, tools)| tools).any(|c| c.id == "relations") {
                                    relations_anchor = more;
                                }
                            }
                        });
                    });
            });
        },
    );

    ui.painter().hline(full_rect.x_range(), full_rect.bottom() - 0.5, Stroke::new(1.0, theme::line()));

    if let Some(command) = pending {
        state.run_command(command);
    }
    if relations_anchor != Rect::NOTHING {
        relations(ui, state, tab, relations_anchor);
    }
}

fn workspace_tab(
    ui: &mut egui::Ui,
    text: &str,
    accessible: &str,
    hint: &str,
    enabled: bool,
    selected: bool,
) -> egui::Response {
    let font = theme::font_semibold(theme::text::LABEL);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2((galley.size().x + 24.0).max(52.0), 24.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, accessible));

    let hovered = enabled && (resp.hovered() || resp.has_focus());
    let radius = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
    if selected {
        ui.painter().rect_filled(rect, radius, theme::panel());
        ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0, theme::accent()));
    } else if hovered {
        ui.painter().rect_filled(rect, radius, theme::hover());
    }

    let ink = if selected {
        theme::accent()
    } else if !enabled {
        theme::muted().gamma_multiply(0.45)
    } else if hovered {
        theme::ink()
    } else {
        theme::muted()
    };
    ui.painter().galley(
        pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    resp.on_hover_text(hint)
}

/// The space between two cards of the strip.
const GAP: f32 = 4.0;
/// The width a group divider takes, with the gap after it.
const DIVIDER: f32 = 9.0 + GAP;
/// The width of the More card, with the gap before it.
const MORE: f32 = 40.0 + GAP;
/// The width of the Create menu control that leads the Solid tab's Create group.
const CREATE: f32 = 84.0;
/// The width of one column of a More menu.
const MENU_COLUMN: f32 = 216.0;
/// The height of a row of a More menu, with the space under it.
const MENU_ROW: f32 = 28.0;

/// One tool of the strip.
struct Tool {
    command: &'static CommandSpec,
    rank: Rank,
    /// The width of its card.
    width: f32,
}

/// One group of the strip.
struct Group {
    name: &'static str,
    tools: Vec<Tool>,
    /// The width of a control that leads the group and never folds.
    head: f32,
    /// The width of the group's own menu, when what it folds does not go to the shared one.
    menu: Option<f32>,
}

/// Whether `group` of `tab` is the part's Create group, which the Create menu leads.
fn is_create_group(state: &AppState, tab: Tab, group: &str) -> bool {
    tab == Tab::Part(RibbonTab::Solid) && group == "Create" && !state.in_sketch()
}

/// Whether a group's tools serve one kind of part. Who makes that kind looks for them by its
/// name, so they fold into a menu that carries it.
fn is_for_one_kind_of_part(group: &str) -> bool {
    matches!(group, "Sheet metal" | "Plastic")
}

/// Whether a group's commands switch how things show, and so stay on while other tools work.
fn holds_switches(group: &str) -> bool {
    matches!(group, "Display" | "Projection" | "Scene" | "Panels" | "Sheet")
}

/// The width of the card that stands for a whole group and carries its name.
fn menu_width(ui: &egui::Ui, group: &str) -> f32 {
    let galley =
        ui.painter().layout_no_wrap(group.to_owned(), theme::font_medium(theme::text::SMALL), Color32::PLACEHOLDER);
    (galley.size().x + 12.0).max(MORE - GAP)
}

/// Which tools stay on the strip as cards when it is `room` wide, `lead` of it taken by the
/// cards before the groups. The tool with the lowest rank folds first, the last on the strip
/// among equals, so a wider strip only ever adds tools and what stays keeps its order.
fn fit(groups: &[Group], lead: f32, room: f32) -> Vec<Vec<bool>> {
    let mut shown: Vec<Vec<bool>> = groups.iter().map(|g| vec![true; g.tools.len()]).collect();
    let total = |shown: &[Vec<bool>]| {
        let (mut width, mut blocks, mut more) = (lead, usize::from(lead > 0.0), false);
        for (group, shown) in groups.iter().zip(shown) {
            let cards: f32 = group.tools.iter().zip(shown).filter(|(_, on)| **on).map(|(t, _)| t.width + GAP).sum();
            let folds = shown.contains(&false);
            let menu = match group.menu {
                Some(_) if folds && cards > 0.0 => MORE,
                Some(menu) if folds => menu + GAP,
                _ => 0.0,
            };
            more |= folds && group.menu.is_none();
            let block = group.head + cards + menu;
            width += block;
            blocks += usize::from(block > 0.0);
        }
        if more {
            width += MORE;
            blocks += 1;
        }
        width + blocks.saturating_sub(1) as f32 * DIVIDER
    };
    while total(&shown) > room {
        let cards = (0..groups.len()).flat_map(|g| (0..groups[g].tools.len()).map(move |t| (g, t)));
        let least = cards
            .filter(|(g, t)| shown[*g][*t])
            .min_by_key(|(g, t)| (groups[*g].tools[*t].rank, std::cmp::Reverse((*g, *t))));
        let Some((g, t)) = least else { break };
        shown[g][t] = false;
    }
    shown
}

/// The width `tool_card` gives a command's card: room for the widest label it can show, so the
/// cards after it stay where they are when the label changes.
fn card_width(ui: &egui::Ui, state: &AppState, command: &CommandSpec, primary: bool) -> f32 {
    let font = if primary { theme::font_semibold(theme::text::SMALL) } else { theme::font_medium(theme::text::SMALL) };
    let width = |text: String| ui.painter().layout_no_wrap(text, font.clone(), Color32::PLACEHOLDER).size().x;
    let short = command.tile.unwrap_or(command.label);
    let changes = command.labels.iter().copied().chain((!command.labels.is_empty()).then_some(short));
    let mut widest = changes.map(|label| width(label.to_owned())).fold(width(card_caption(command, state)), f32::max);
    // Start sketch and Close sketch share one place.
    if command.id == "sketch" {
        widest = widest.max(width("New Sketch".to_owned())).max(width(CLOSE_SKETCH.to_owned()));
    }
    (widest + 16.0).max(if primary { 76.0 } else { 54.0 })
}

/// A card that opens a menu of the tools the strip has no room for, under the names of their
/// groups. Returns where the card is.
fn more_card(
    ui: &mut egui::Ui,
    state: &AppState,
    caption: &str,
    name: &str,
    groups: &[(&str, Vec<&'static CommandSpec>)],
    pending: &mut Option<&'static CommandSpec>,
) -> Rect {
    let ink = Color32::PLACEHOLDER;
    let galley = ui.painter().layout_no_wrap(caption.to_owned(), theme::font_medium(theme::text::SMALL), ink);
    let width = (galley.size().x + 12.0).max(MORE - GAP);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
    // It lights up for the tool in hand, not for a switch of the view that happens to be on.
    let tools = |group: &&(&str, Vec<&'static CommandSpec>)| !holds_switches(group.0);
    let active = groups.iter().filter(tools).flat_map(|(_, tools)| tools).any(|c| (c.active)(state));
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, name));
    let open = egui::Popup::is_id_open(ui.ctx(), response.id.with("popup"));
    let (fill, stroke) = if active {
        (theme::selection_bg(), Stroke::new(1.0, theme::accent()))
    } else if open || response.hovered() {
        (theme::hover(), Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, Stroke::NONE)
    };
    let stroke = if response.has_focus() { Stroke::new(1.5, theme::accent()) } else { stroke };
    ui.painter().rect(rect, CornerRadius::same(theme::radii().tool), fill, stroke, StrokeKind::Inside);
    let ink = if active { theme::selection_ink() } else { theme::muted() };
    icons::paint(
        ui.painter(),
        icons::Icon::ChevronDown,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 17.0), vec2(14.0, 14.0)),
        ink,
    );
    ui.painter().galley(
        pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 5.0),
        galley,
        ink,
    );
    let response =
        response.on_hover_text(format!("{name} ({})", groups.iter().map(|(_, tools)| tools.len()).sum::<usize>()));
    let below = ui.ctx().content_rect().bottom() - rect.bottom() - 40.0;
    let columns = menu_columns(groups, (below / MENU_ROW) as usize);
    egui::Popup::menu(&response)
        .align(egui::RectAlign::BOTTOM_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, MENU_ROW - 26.0);
            ui.horizontal_top(|ui| {
                for column in columns {
                    ui.vertical(|ui| {
                        ui.set_width(MENU_COLUMN);
                        for row in column {
                            match row {
                                MenuRow::Group(group) => {
                                    ui.add_sized(vec2(MENU_COLUMN, 26.0), |ui: &mut egui::Ui| {
                                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                            ui.label(
                                                egui::RichText::new(group.to_uppercase())
                                                    .family(theme::semibold())
                                                    .size(theme::text::CAPTION)
                                                    .color(theme::muted()),
                                            )
                                        })
                                        .inner
                                    });
                                }
                                MenuRow::Tool(command) => {
                                    if menu_row(ui, state, command).clicked() {
                                        *pending = Some(command);
                                        ui.close();
                                    }
                                }
                            }
                        }
                    });
                }
            });
        });
    rect
}

/// One line of a More menu.
#[derive(Clone, Copy)]
enum MenuRow<'a> {
    Group(&'a str),
    Tool(&'static CommandSpec),
}

/// A More menu's lines in columns of at most `tall` lines, so every tool shows without
/// scrolling. A group that goes on in the next column has its name there too.
fn menu_columns<'a>(groups: &[(&'a str, Vec<&'static CommandSpec>)], tall: usize) -> Vec<Vec<MenuRow<'a>>> {
    let tall = tall.max(2);
    let mut columns: Vec<Vec<MenuRow>> = vec![Vec::new()];
    for (group, tools) in groups {
        for (i, tool) in tools.iter().enumerate() {
            let mut column = columns.last_mut().expect("there is always a column");
            // A group's name is never the last line of a column.
            if column.len() + 1 + usize::from(i == 0) > tall {
                columns.push(Vec::new());
                column = columns.last_mut().expect("it was just added");
            }
            if i == 0 || column.is_empty() {
                column.push(MenuRow::Group(group));
            }
            column.push(MenuRow::Tool(tool));
        }
    }
    columns
}

/// One tool in a More menu: its icon, name and shortcut.
fn menu_row(ui: &mut egui::Ui, state: &AppState, command: &'static CommandSpec) -> egui::Response {
    let enabled = command.is_enabled(state);
    let active = (command.active)(state);
    let accessible = label(command, state);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let response = ui.interact(
        rect,
        ui.id().with(("ribbon_tool", command.id)),
        if enabled { Sense::click_and_drag() } else { Sense::hover() },
    );
    response.dnd_set_drag_payload(crate::command_line::ToolDrag { id: command.id });
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, accessible.clone()));
    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(4), theme::selection_bg());
    } else if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(rect, CornerRadius::same(4), theme::hover());
    }
    let ink = if !enabled {
        theme::muted().gamma_multiply(0.55)
    } else if active {
        theme::selection_ink()
    } else {
        theme::ink()
    };
    let treatment = if enabled { icons::Treatment::Normal } else { icons::Treatment::Disabled };
    let icon = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint_as(ui.painter(), command.icon, icon, ink, treatment);
    ui.painter().text(
        pos2(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &accessible,
        theme::font(theme::text::LABEL),
        ink,
    );
    if let Some(shortcut) = state.shortcuts.shortcut_text(command.id) {
        ui.painter().text(
            pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            shortcut,
            theme::font(theme::text::SMALL),
            theme::muted(),
        );
    }
    response.on_hover_text(command.tip(state))
}

fn group_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 36.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range().shrink(2.0), Stroke::new(1.0, theme::line()));
}

fn tool_card(ui: &mut egui::Ui, state: &AppState, command: &'static CommandSpec, primary: bool) -> egui::Response {
    let enabled = command.is_enabled(state);
    let active = (command.active)(state);
    let caption = card_caption(command, state);
    let accessible = label(command, state);

    let font = if primary { theme::font_semibold(theme::text::SMALL) } else { theme::font_medium(theme::text::SMALL) };
    let galley = ui.painter().layout_no_wrap(caption, font, Color32::PLACEHOLDER);
    let width = card_width(ui, state, command, primary);
    let height = 48.0;

    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let response = ui.interact(
        rect,
        ui.id().with(("ribbon_tool", command.id)),
        if enabled { Sense::click_and_drag() } else { Sense::hover() },
    );
    response.dnd_set_drag_payload(crate::command_line::ToolDrag { id: command.id });
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, accessible.clone()));

    let (fill, stroke) = if primary && enabled {
        let bg = if response.hovered() { theme::accent_hover() } else { theme::accent() };
        (bg, Stroke::NONE)
    } else if active {
        (theme::selection_bg(), Stroke::new(1.0, theme::accent()))
    } else if enabled && response.hovered() {
        (theme::hover(), Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, Stroke::NONE)
    };
    let focus_stroke = if response.has_focus() {
        Stroke::new(if primary { 2.0 } else { 1.5 }, if primary { theme::on_accent() } else { theme::accent() })
    } else {
        stroke
    };
    ui.painter().rect(rect, CornerRadius::same(theme::radii().tool), fill, focus_stroke, StrokeKind::Inside);

    let ink = if !enabled {
        theme::muted().gamma_multiply(0.55)
    } else if primary {
        theme::on_accent()
    } else if active {
        theme::selection_ink()
    } else {
        theme::ink()
    };
    let icon_size = theme::spacing().ribbon_icon_size;
    let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + 17.0), vec2(icon_size, icon_size));
    let treatment = if enabled { icons::Treatment::Normal } else { icons::Treatment::Disabled };
    icons::paint_as(ui.painter(), command.icon, icon_rect, ink, treatment);
    ui.painter().galley(
        pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 5.0),
        galley,
        ink,
    );

    response.on_hover_text(format!("{accessible}\n{}", command.tip(state)))
}

const CLOSE_SKETCH: &str = "Close sketch";

/// The red card that stands in Start sketch's place while a sketch is open.
fn close_sketch_button(ui: &mut egui::Ui, width: f32) -> egui::Response {
    let ink = theme::on_danger();
    let galley = ui.painter().layout_no_wrap(CLOSE_SKETCH.to_owned(), theme::font_semibold(theme::text::SMALL), ink);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, CLOSE_SKETCH));
    let fill = if resp.hovered() { theme::danger().gamma_multiply(0.9) } else { theme::danger() };
    let stroke = if resp.has_focus() { Stroke::new(2.0, ink) } else { Stroke::NONE };
    ui.painter().rect(rect, CornerRadius::same(theme::radii().tool), fill, stroke, StrokeKind::Inside);
    let icon_size = theme::spacing().ribbon_icon_size;
    let icon = Rect::from_center_size(pos2(rect.center().x, rect.top() + 17.0), vec2(icon_size, icon_size));
    icons::paint(ui.painter(), icons::Icon::Cad("exit_sketch"), icon, ink);
    let at = pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 5.0);
    ui.painter().galley(at, galley, ink);
    resp.on_hover_text("Close sketch (Enter)")
}

/// As wide for every state, so the tools beside it stay where they are while drawing.
fn pill_width(ui: &egui::Ui) -> f32 {
    let font = theme::font_semibold(theme::text::LABEL);
    let widest = ["Under defined", "Fully defined", "Over defined", "Solver failed"]
        .map(|text| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x)
        .into_iter()
        .fold(0.0, f32::max);
    widest + 20.0
}

fn sketch_status_pill(ui: &mut egui::Ui, status: &crate::sketch::SolveStatus) {
    let font = || theme::font_semibold(theme::text::LABEL);
    let (text, fg, bg) = match status {
        crate::sketch::SolveStatus::Empty => ("Empty", theme::muted(), theme::chip()),
        crate::sketch::SolveStatus::UnderDefined => ("Under defined", theme::accent(), theme::accent_soft()),
        crate::sketch::SolveStatus::FullyDefined => ("Fully defined", theme::ok(), theme::ok_soft()),
        crate::sketch::SolveStatus::OverDefined { .. } => ("Over defined", theme::error(), theme::error_soft()),
        crate::sketch::SolveStatus::Failed(_) => ("Solver failed", theme::error(), theme::error_soft()),
    };
    let words = ui.painter().layout_no_wrap(text.to_owned(), font(), fg);
    // A pill of its own height, not of the strip's.
    let (pill, response) = ui.allocate_exact_size(vec2(pill_width(ui), words.size().y + 10.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    ui.painter().rect_filled(pill, theme::radii().pill, bg);
    ui.painter().galley(pill.center() - words.size() / 2.0, words, fg);
}

/// Opens relations beneath the Relations card on the Sketch strip.
fn relations(ui: &egui::Ui, state: &mut AppState, tab: Tab, anchor: Rect) {
    if let Some(s) = state.sketch.as_mut() {
        if tab != Tab::Part(RibbonTab::Sketch) {
            s.relations_open = false;
            return;
        }
        let mut open = s.relations_open;
        let action = egui::Popup::new(ui.id().with("sketch_relations"), ui.ctx().clone(), anchor, ui.layer_id())
            .align(egui::RectAlign::BOTTOM_START)
            .kind(egui::PopupKind::Menu)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .width(220.0)
            .gap(4.0)
            .show(|ui| crate::sketcher::relations_menu(ui, s))
            .and_then(|shown| shown.inner);
        s.relations_open = open;
        if let Some(action) = action {
            state.push(action);
        }
    }
}
