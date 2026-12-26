//! The Preferences window's widgets: the search field, the category list, the three
//! Navigation pages, Viewport > Grid and planes, Interface > Shortcuts and General and
//! documents > Autosave and recovery.

use super::{
    AUTOSAVE, GRID_AND_PLANES, Hit, MOUSE, Message, ORBIT_ZOOM, Preferences, SHORTCUTS, Status, VIEW_KEYS, categories,
    page, search,
};
use crate::commands::{self, KeyChord, ShortcutPreset};
use crate::icons::{self, Icon};
use crate::navigation::view_keys::{self, RowState};
use crate::navigation::{
    Action, Binding, Capability, EventKind, LimitKind, Outcome, Pivot, ZoomAnchor, gather, presets,
};
use crate::settings::GridStyle;
use crate::theme;
use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, vec2};

/// The Orbit and zoom page's controls, for search: id and label.
pub(super) const ORBIT_ZOOM_CONTROLS: [(&str, &str); 9] = [
    ("orbit_sensitivity", "Orbit sensitivity"),
    ("pan_sensitivity", "Pan sensitivity"),
    ("wheel_speed", "Wheel speed"),
    ("wheel_direction", "Wheel direction: invert"),
    ("zoom_anchor", "Zoom toward the cursor or the centre"),
    ("orbit_pivot", "Orbit pivot"),
    ("orbit_mode", "Orbit mode: turntable or free trackball"),
    ("transition", "Transition duration"),
    ("reset_page", "Reset page"),
];

/// The Mouse page's controls, for search.
pub(super) const MOUSE_CONTROLS: [(&str, &str); 5] = [
    ("preset", "Mouse buttons as in"),
    ("bindings", "Mouse bindings: orbit, pan, zoom, fit, normal to"),
    ("practice", "Practice area"),
    ("reset_preset", "Reset preset"),
    ("limitations", "Preset limitations"),
];

/// The View keys page's controls, for search.
pub(super) const VIEW_KEY_CONTROLS: [(&str, &str); 5] = [
    ("profile", "Keyboard profile"),
    ("fit", "Fit all and fit selected keys"),
    ("normal", "Normal to and reverse normal keys"),
    ("conflicts", "Shortcut conflicts"),
    ("reset_view_keys", "Reset view keys"),
];

/// The Grid and planes page's controls, for search.
pub(super) const GRID_AND_PLANES_CONTROLS: [(&str, &str); 9] = [
    ("show_grid", "Show grid"),
    ("show_floor", "Show floor"),
    ("grid_strength", "Grid strength"),
    ("grid_spacing", "Grid spacing: follow the zoom or fixed"),
    ("grid_major", "Grid major line every"),
    ("grid_color", "Grid colour"),
    ("reset_grid", "Reset grid"),
    ("show_origin_planes", "Show origin planes"),
    ("always_show_origin_axes", "Always show origin axes"),
];

/// The Shortcuts page's controls, for search.
pub(super) const SHORTCUTS_CONTROLS: [(&str, &str); 3] = [
    ("shortcut_preset", "Shortcut preset"),
    ("search_commands", "Search commands"),
    ("reset_all_shortcuts", "Reset all shortcuts"),
];

/// The Autosave and recovery page's controls, for search.
pub(super) const AUTOSAVE_CONTROLS: [(&str, &str); 4] = [
    ("autosave_enabled", "Autosave: keep recovery copies of unsaved work"),
    ("autosave_interval", "Autosave interval: minutes between recovery copies"),
    ("autosave_edits", "Autosave after a number of edits"),
    ("reset_autosave", "Reset autosave"),
];

pub(super) fn show(p: &mut Preferences, ui: &mut egui::Ui) {
    let search_id = ui.id().with("prefs_search_input");
    let ctrl_f = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));

    // 1. D1 modal header: icon + title on left, Search preferences (`Ctrl F`) on right (14.png).
    ui.horizontal(|ui| {
        let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        icons::paint(ui.painter(), Icon::Gear, ir, theme::accent());
        ui.label(egui::RichText::new("Preferences").strong().size(14.5).color(theme::ink()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The header is the window's only title, so it carries the close button too.
            // Closing keeps what was changed; Cancel is the way back.
            let (rect, close) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
            close.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close window"));
            if close.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(4), theme::hover());
            }
            let ink = if close.hovered() { theme::ink() } else { theme::muted() };
            icons::paint(ui.painter(), Icon::Close, rect.shrink(5.0), ink);
            if close.on_hover_text("Close").clicked() {
                p.confirm_and_close();
            }
            egui::Frame::new()
                .fill(theme::chip())
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(5, 2))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Ctrl F").monospace().size(10.0).color(theme::muted()));
                });
            let edit = ui.add(
                egui::TextEdit::singleline(&mut p.search)
                    .id(search_id)
                    .hint_text("Search preferences")
                    .desired_width(240.0),
            );
            edit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search settings"));
            if ctrl_f {
                edit.request_focus();
            }
        });
    });
    ui.add_space(4.0);
    theme::hline(ui);

    // 2. Main 2-column body (grouped left nav + Profile footer | right content page).
    let footer_h = 46.0;
    let body_h = (ui.available_height() - footer_h).max(240.0);
    let total_w = ui.available_width();
    let nav_w = 212.0;
    let content_w = (total_w - nav_w - 10.0).max(320.0);
    ui.allocate_ui_with_layout(vec2(total_w, body_h), egui::Layout::left_to_right(egui::Align::Min), |ui| {
        // Left grouped navigation rail (`212px`, `--pane-head` fill)
        ui.allocate_ui_with_layout(vec2(nav_w, body_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::Frame::new().fill(theme::panel_header()).inner_margin(egui::Margin::symmetric(8, 8)).show(ui, |ui| {
                ui.set_width(nav_w - 16.0);
                ui.set_height((body_h - 16.0).max(180.0));
                ui.vertical(|ui| {
                    let profile_h = 54.0;
                    let nav_h = (body_h - 16.0 - profile_h).max(100.0);
                    egui::ScrollArea::vertical()
                        .id_salt("settings_categories")
                        .max_height(nav_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| categories_list(p, ui));
                    ui.add_space(4.0);
                    theme::hline(ui);
                    ui.add_space(4.0);
                    profile_selector(ui);
                });
            });
        });

        ui.separator();

        // Right content surface (`#FFFFFF`)
        ui.allocate_ui_with_layout(vec2(content_w, body_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::Frame::new().fill(theme::panel()).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width((content_w - 28.0).max(280.0));
                ui.set_height((body_h - 20.0).max(180.0));
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical().id_salt("settings_page").auto_shrink([false, false]).show(ui, |ui| {
                        if p.search.trim().is_empty() {
                            match p.page {
                                MOUSE => mouse_page(p, ui),
                                ORBIT_ZOOM => orbit_zoom_page(p, ui),
                                VIEW_KEYS => view_keys_page(p, ui),
                                GRID_AND_PLANES => grid_and_planes_page(p, ui),
                                SHORTCUTS => shortcuts_page(p, ui),
                                super::APPEARANCE => super::appearance::show(p, ui),
                                super::GRAPHICS => super::graphics::show(p, ui),
                                AUTOSAVE => autosave_page(p, ui),
                                super::AI => crate::ai::page::show(p, ui),
                                id => {
                                    if let Some(c) = super::reserved_category(id) {
                                        ui.heading(c.label);
                                        ui.add_space(4.0);
                                        ui.label("Coming soon");
                                    }
                                }
                            }
                        } else {
                            results(p, ui);
                        }
                        if let Some(Message { text, error }) = &p.message {
                            ui.add_space(8.0);
                            let color = if *error { theme::error() } else { theme::ok() };
                            ui.label(egui::RichText::new(text).color(color));
                        }
                    });
                });
            });
        });
    });

    // 3. Footer bar: Restore page defaults | Cancel · Apply · OK (14.png model).
    theme::hline(ui);
    egui::Frame::new().fill(theme::ribbon()).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            // The AI page has no defaults: what it holds is the person's own accounts.
            if p.page != super::AI && ui.button("Restore page defaults").clicked() {
                p.restore_page_defaults();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // What the AI page changes is done at once, so nothing there waits for OK, and
                // Cancel would promise to take a key back.
                if p.page == super::AI {
                    let done = egui::Button::new(egui::RichText::new("Done").strong().color(theme::on_accent()))
                        .fill(theme::accent())
                        .stroke(Stroke::NONE)
                        .min_size(vec2(64.0, 26.0));
                    let done = ui.add(done);
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control("Preferences: Done", done.rect);
                    if done.clicked() {
                        p.confirm_and_close();
                    }
                    ui.label(egui::RichText::new("Changes here take effect at once").size(12.0).color(theme::muted()));
                    return;
                }
                let ok_btn = egui::Button::new(egui::RichText::new("OK").strong().color(theme::on_accent()))
                    .fill(theme::accent())
                    .stroke(Stroke::NONE)
                    .min_size(vec2(64.0, 26.0));
                let ok = ui.add(ok_btn);
                let apply = ui.add(egui::Button::new("Apply").min_size(vec2(64.0, 26.0)));
                let cancel = ui.add(egui::Button::new("Cancel").min_size(vec2(64.0, 26.0)));
                #[cfg(target_arch = "wasm32")]
                for (name, response) in [("OK", &ok), ("Apply", &apply), ("Cancel", &cancel)] {
                    crate::web::show_control(format!("Preferences: {name}"), response.rect);
                }
                if ok.clicked() {
                    p.confirm_and_close();
                }
                if apply.clicked() {
                    p.apply_now();
                }
                if cancel.clicked() {
                    p.cancel_and_close();
                }
            });
        });
    });
}

fn nav_group_header(ui: &mut egui::Ui, label: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(label).strong().size(9.5).color(theme::muted()));
    ui.add_space(1.0);
}

fn categories_list(p: &mut Preferences, ui: &mut egui::Ui) {
    // 14.png grouped hierarchy: AI / INPUT / LOOK / WORK while preserving every
    // existing category & page label for navigation_preferences tests.
    let groups: [(&str, &[&str]); 4] = [
        ("AI", &["assistant"]),
        ("INPUT", &["navigation", "interface"]),
        ("LOOK", &["viewport", "appearance_graphics"]),
        ("WORK", &["general_documents", "selection_editing"]),
    ];
    let all_cats = categories();
    for (group_name, cat_ids) in groups {
        nav_group_header(ui, group_name);
        for cat_id in cat_ids {
            let Some(c) = all_cats.iter().find(|x| x.id == *cat_id) else { continue };
            match c.status {
                Status::Available => {
                    ui.label(egui::RichText::new(c.label).strong().size(11.5).color(theme::ink()));
                    for page in super::available_pages().iter().filter(|x| x.category == c.id) {
                        let selected = p.page == page.id && p.search.trim().is_empty();
                        let btn =
                            egui::Button::selectable(selected, page.title).min_size(vec2(ui.available_width(), 24.0));
                        let entry = ui.add(btn);
                        #[cfg(target_arch = "wasm32")]
                        crate::web::show_control(format!("Preferences: {}", page.title), entry.rect);
                        if entry.clicked() {
                            p.open_page(page.id);
                        }
                    }
                }
                Status::Reserved => {
                    let selected = p.page == c.id && p.search.trim().is_empty();
                    let label = format!("{} · Coming soon", c.label);
                    let btn = egui::Button::selectable(
                        selected,
                        egui::RichText::new(&label).color(if selected { theme::accent() } else { theme::muted() }),
                    )
                    .min_size(vec2(ui.available_width(), 24.0));
                    if ui.add(btn).clicked() {
                        p.open_page(c.id);
                    }
                }
            }
        }
    }
}

fn profile_selector(ui: &mut egui::Ui) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Profile: Default"));
    ui.painter().rect(
        rect,
        CornerRadius::same(theme::RADIUS),
        if resp.hovered() { theme::hover() } else { theme::panel() },
        Stroke::new(1.0, theme::line()),
        StrokeKind::Inside,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.top() + 11.0),
        Align2::LEFT_CENTER,
        "PROFILE",
        egui::FontId::proportional(9.0),
        theme::muted(),
    );
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.bottom() - 12.0),
        Align2::LEFT_CENTER,
        "Default",
        egui::FontId::proportional(12.0),
        theme::ink(),
    );
    icons::paint(
        ui.painter(),
        Icon::ChevronDown,
        Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), vec2(12.0, 12.0)),
        theme::muted(),
    );
    egui::Popup::menu(&resp)
        .align(egui::RectAlign::TOP_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(180.0);
            let _ = ui.selectable_label(true, "Default (active)");
            ui.separator();
            ui.add_enabled(false, egui::Button::new("Save profile as… · Coming soon"));
            ui.add_enabled(false, egui::Button::new("Import profile… · Coming soon"));
        });
}

fn results(p: &mut Preferences, ui: &mut egui::Ui) {
    let hits = search(&p.search);
    if hits.is_empty() {
        ui.label("No settings found");
        return;
    }
    let mut chosen: Option<Hit> = None;
    for hit in hits {
        let path = page(hit.page).map(|x| x.path()).unwrap_or_default();
        let text = if hit.control.is_none() {
            if path.is_empty() { hit.label.clone() } else { path }
        } else {
            format!("{path}: {}", hit.label)
        };
        if ui.button(text).clicked() {
            chosen = Some(hit);
        }
    }
    if let Some(hit) = chosen {
        p.open_hit(&hit);
    }
}

/// Whether a search pointed at `control`.
pub(super) fn lit(p: &Preferences, control: &str) -> bool {
    p.highlight.as_deref() == Some(control)
}

/// Draws `add`, inside an accent outline when `lit`.
pub(super) fn control<R>(lit: bool, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let stroke = if lit { Stroke::new(1.5, theme::accent()) } else { Stroke::NONE };
    egui::Frame::new().stroke(stroke).inner_margin(2.0).corner_radius(3).show(ui, add).inner
}

fn heading(ui: &mut egui::Ui, id: &str) {
    if let Some(p) = page(id) {
        ui.horizontal(|ui| {
            ui.heading(p.path());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::new()
                    .fill(theme::chip())
                    .stroke(Stroke::new(1.0, theme::line()))
                    .corner_radius(CornerRadius::same(theme::radii().pill))
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("In profile").size(10.5).color(theme::muted()));
                    });
            });
        });
        ui.add_space(4.0);
    }
}

/// Why a row cannot work yet, when it cannot.
fn missing(b: &Binding) -> Option<&'static str> {
    match b.requires {
        Capability::None => None,
        _ => Some("Coming soon"),
    }
}

fn mouse_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, MOUSE);
    let active = p.draft.active_preset().id;
    let mut chosen = None;
    control(lit(p, "preset"), ui, |ui| {
        ui.label("Mouse buttons as in");
        ui.horizontal_wrapped(|ui| {
            for preset in presets() {
                let lit = p.highlight.as_deref() == Some(&format!("preset.{}", preset.id)[..]);
                let text =
                    if lit { egui::RichText::new(preset.label).color(theme::accent()) } else { preset.label.into() };
                if ui.radio(active == preset.id, text).clicked() {
                    chosen = Some(preset.id);
                }
            }
        });
    });
    if let Some(id) = chosen {
        let _ = p.choose_preset(id);
    }
    let preset = p.draft.effective(p.draft.active_preset());
    ui.add_space(6.0);
    let side_by_side = ui.available_width() >= 650.0;
    let layout = if side_by_side {
        egui::Layout::left_to_right(egui::Align::TOP)
    } else {
        egui::Layout::top_down(egui::Align::LEFT)
    };
    ui.with_layout(layout, |ui| {
        ui.vertical(|ui| {
            ui.set_width(330.0);
            let mut change = None;
            control(lit(p, "bindings"), ui, |ui| {
                ui.label(egui::RichText::new("Mouse gestures").strong());
                for b in preset.bindings.iter().filter(|b| b.event != EventKind::Key) {
                    let lit = p.highlight.as_deref() == Some(&format!("row.{}", b.id)[..]);
                    ui.horizontal_wrapped(|ui| {
                        let text = if missing(b).is_some() {
                            format!("{} · Coming soon", b.action.label())
                        } else {
                            format!("{}: {}", b.action.label(), b.text(p.mac))
                        };
                        let rich = egui::RichText::new(text);
                        ui.label(if lit { rich.color(theme::accent()) } else { rich });
                        let editable = missing(b).is_none() && !matches!(b.event, EventKind::Wheel | EventKind::Pinch);
                        if editable && ui.small_button(format!("Change {}", b.id.replace('_', " "))).clicked() {
                            change = Some(b.id);
                        }
                    });
                }
            });
            if let Some(id) = change {
                p.capture = Some(id);
                let label = preset.bindings.iter().find(|b| b.id == id).map_or("navigation", |b| b.action.label());
                p.message =
                    Some(Message { text: format!("Do the new {label} gesture in the practice area."), error: false });
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Keyboard, in this preset's view-key profile").strong());
            if let Ok(keys) = view_keys::analyse(preset.id, Some(&p.draft), view_keys::PLATFORM) {
                for (b, state) in keys.rows.iter().filter(|(b, _)| {
                    matches!(
                        b.action,
                        Action::Fit
                            | Action::FitSelected
                            | Action::NormalTo
                            | Action::NormalToggle
                            | Action::NormalOrNearest
                    )
                }) {
                    ui.label(binding_text(&keys, b, *state, p.mac));
                }
            }
            ui.add_space(4.0);
            control(lit(p, "limitations"), ui, |ui| {
                ui.label(egui::RichText::new("Limitations").strong());
                for l in &preset.limitations {
                    let text = match l.kind {
                        LimitKind::NeedsCameraRoll
                        | LimitKind::NeedsNumpadLocation
                        | LimitKind::NeedsOrderedButtons => "Coming soon",
                        _ => l.text,
                    };
                    ui.label(egui::RichText::new(text).color(theme::muted()));
                }
            });
            if control(lit(p, "reset_preset"), ui, |ui| ui.button("Reset preset")).clicked() {
                p.reset_preset();
            }
        });
        ui.vertical(|ui| practice(p, ui));
    });
}

fn binding_text(keys: &view_keys::ViewKeys, b: &Binding, state: RowState, mac: bool) -> String {
    if matches!(state, RowState::Unavailable(_)) {
        format!("{} · Coming soon", b.action.label())
    } else {
        format!("{}: {}{}", b.action.label(), b.text(mac), state_text(keys, b, state))
    }
}

fn state_text(keys: &view_keys::ViewKeys, b: &Binding, state: RowState) -> String {
    let label = |id| crate::commands::get(id).map_or("the existing command", |c| c.label);
    match state {
        RowState::Active => String::new(),
        RowState::Duplicate(c) => format!(" - SolidDraft's {} already has it", label(c)),
        RowState::Supersedes(c) => format!(" - takes the key over from {}", label(c)),
        RowState::OutsideSketch => " - outside a sketch; in a sketch the key stays the sketch's".into(),
        RowState::Unavailable(_) => " · Coming soon".into(),
        RowState::Blocked => {
            let owners: Vec<String> = keys
                .conflicts
                .iter()
                .filter(|c| c.row == b.id)
                .map(|c| format!("{} ({})", c.label, c.scope.label()))
                .collect();
            format!(" - blocked: the key is {}", owners.join(" and "))
        }
    }
}

/// A small area to try the preset in. It reports what a gesture did and never moves the
/// part's camera. While a row waits for a new gesture, the next drag here is it.
fn practice(p: &mut Preferences, ui: &mut egui::Ui) {
    control(lit(p, "practice"), ui, |ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(300.0, 170.0), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Practice area"));
        paint_schematic(ui, rect, response.hovered());
        p.practice.configure(&p.draft, p.mac);
        let hovered = response.hovered();
        let events = ui.input(|i| gather(&i.events, i.time, |pos| hovered && rect.contains(pos), hovered));
        for e in events {
            let r = p.practice.handle(e);
            if let Some(id) = p.capture
                && p.practice.moved_past_threshold()
            {
                let chord = p.practice.gesture();
                p.capture = None;
                let _ = p.customize(id, chord);
            }
            p.practice_label = match r.outcome {
                Outcome::Action(a) => a.label().to_owned(),
                Outcome::Unsupported(a) => format!("{} · Coming soon", a.label()),
                Outcome::None => continue,
            };
        }
        let released: Vec<_> = p.practice.buttons().to_vec();
        for b in released {
            if !ui.input(|i| i.pointer.button_down(crate::navigation::egui_button(b))) {
                let time = ui.input(|i| i.time);
                p.practice.handle(crate::navigation::NavEvent::Release { button: b, pos: rect.center(), time });
            }
        }
        ui.label(format!("Practice: {}", p.practice_label));
    });
}

/// An original drawing of a three-button mouse, for the practice area.
fn paint_schematic(ui: &egui::Ui, rect: Rect, hovered: bool) {
    let painter = ui.painter_at(rect);
    painter.rect(rect, CornerRadius::same(6), theme::panel(), Stroke::new(1.0, theme::line()), StrokeKind::Inside);
    let body = Rect::from_center_size(rect.center(), vec2(54.0, 84.0));
    let ink = if hovered { theme::accent() } else { theme::muted() };
    painter.rect_stroke(body, CornerRadius::same(26), Stroke::new(1.5, ink), StrokeKind::Inside);
    let split = body.top() + 34.0;
    painter.line_segment(
        [egui::pos2(body.left() + 4.0, split), egui::pos2(body.right() - 4.0, split)],
        Stroke::new(1.0, ink),
    );
    painter.line_segment(
        [egui::pos2(body.center().x, body.top()), egui::pos2(body.center().x, split)],
        Stroke::new(1.0, ink),
    );
    let wheel = Rect::from_center_size(egui::pos2(body.center().x, body.top() + 17.0), vec2(8.0, 16.0));
    painter.rect_filled(wheel, CornerRadius::same(4), ink);
    painter.text(
        rect.left_bottom() + vec2(8.0, -8.0),
        Align2::LEFT_BOTTOM,
        "Drag or scroll here",
        egui::FontId::proportional(11.0),
        theme::muted(),
    );
}

/// A slider whose change is handed on when the user lets go.
fn slider(
    p: &mut Preferences,
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    range: std::ops::RangeInclusive<f32>,
    value: impl Fn(&mut crate::navigation::NavigationSettings) -> &mut f32,
) {
    let mut v = *value(&mut p.draft.clone());
    let response =
        control(lit(p, id), ui, |ui| ui.add(crate::number_field::NumberSlider::new(&mut v, range).text(label)));
    if response.changed() {
        *value(&mut p.draft) = v;
    }
    // A drag saves once, when the slider is let go; a typed or stepped value at once.
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        let settled = p.draft.clone();
        p.commit(settled, None);
    }
}

fn orbit_zoom_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, ORBIT_ZOOM);
    ui.label(egui::RichText::new("These change how the camera answers, not the part.").color(theme::muted()));
    slider(p, ui, "orbit_sensitivity", "Orbit sensitivity", 0.25..=4.0, |s| &mut s.camera.orbit_sensitivity);
    slider(p, ui, "pan_sensitivity", "Pan sensitivity", 0.25..=4.0, |s| &mut s.camera.pan_sensitivity);
    slider(p, ui, "wheel_speed", "Wheel speed", 0.25..=4.0, |s| &mut s.wheel.speed);
    let mut invert = p.draft.wheel.invert;
    if control(lit(p, "wheel_direction"), ui, |ui| ui.checkbox(&mut invert, "Wheel direction: invert")).changed() {
        p.edit(|s| s.wheel.invert = invert);
    }
    let anchor = p.draft.camera.zoom_anchor;
    let mut chosen = anchor;
    control(lit(p, "zoom_anchor"), ui, |ui| {
        ui.horizontal(|ui| {
            ui.radio_value(&mut chosen, ZoomAnchor::Cursor, "Zoom toward the cursor");
            ui.radio_value(&mut chosen, ZoomAnchor::Center, "Zoom toward the centre");
        });
    });
    if chosen != anchor {
        p.edit(|s| s.camera.zoom_anchor = chosen);
    }
    control(lit(p, "orbit_pivot"), ui, |ui| {
        ui.label("Orbit pivot");
        ui.horizontal_wrapped(|ui| {
            let _ = ui.radio(p.draft.camera.pivot == Pivot::Target, "View centre");
            for label in ["Under the cursor", "Selection", "Origin"] {
                ui.add_enabled(false, egui::RadioButton::new(false, label)).on_disabled_hover_text("Coming soon");
                ui.label(egui::RichText::new("Coming soon").color(theme::muted()).small());
            }
        });
    });
    control(lit(p, "orbit_mode"), ui, |ui| {
        ui.horizontal(|ui| {
            let _ = ui.radio(true, "Turntable, upright");
            ui.add_enabled(false, egui::RadioButton::new(false, "Free trackball"));
            ui.label(egui::RichText::new("Coming soon").color(theme::muted()).small());
        });
    });
    slider(p, ui, "transition", "Transition duration (s)", 0.0..=1.0, |s| &mut s.camera.transition_seconds);
    ui.horizontal(|ui| {
        if control(lit(p, "reset_page"), ui, |ui| ui.button("Reset page")).clicked() {
            p.reset_orbit_and_zoom();
        }
        if ui.button("Reset preset").clicked() {
            p.reset_preset();
        }
    });
}

fn grid_and_planes_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, GRID_AND_PLANES);
    let mut d = p.display;
    control(lit(p, "show_grid"), ui, |ui| ui.checkbox(&mut d.show_grid, "Show grid"));
    grid_style(p, ui);
    control(lit(p, "show_floor"), ui, |ui| ui.checkbox(&mut d.show_floor, "Show floor"));
    ui.label(egui::RichText::new("The floor is the shadow the part casts on the ground.").color(theme::muted()));
    ui.add_space(8.0);
    control(lit(p, "show_origin_planes"), ui, |ui| ui.checkbox(&mut d.show_origin_planes, "Show origin planes"));
    control(lit(p, "always_show_origin_axes"), ui, |ui| {
        ui.checkbox(&mut d.always_show_origin_axes, "Always show origin axes")
    });
    ui.label(
        egui::RichText::new("The origin axes also show while the origin, a plane or an axis is selected.")
            .color(theme::muted()),
    );
    p.edit_display(|display| *display = d);
}

/// The grid's strength, spacing and colour. A change shows at once; it is saved once no
/// button is held, so a slider drag is saved when it is let go.
fn grid_style(p: &mut Preferences, ui: &mut egui::Ui) {
    let mut g = p.grid;
    ui.indent("grid_style", |ui| {
        let mut percent = g.strength * 100.0;
        let range = GridStyle::STRENGTH.start() * 100.0..=GridStyle::STRENGTH.end() * 100.0;
        let strength = control(lit(p, "grid_strength"), ui, |ui| {
            ui.add(
                crate::number_field::NumberSlider::new(&mut percent, range)
                    .suffix("%")
                    .fixed_decimals(0)
                    .text("Strength"),
            )
        });
        if strength.changed() {
            g.strength = (percent / 100.0).clamp(*GridStyle::STRENGTH.start(), *GridStyle::STRENGTH.end());
        }
        control(lit(p, "grid_spacing"), ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Spacing");
                ui.radio_value(&mut g.follow_zoom, true, "Follow the zoom");
                ui.radio_value(&mut g.follow_zoom, false, "Fixed");
            });
            if g.follow_zoom {
                ui.add(
                    crate::number_field::NumberSlider::new(&mut g.gap, GridStyle::GAP)
                        .suffix(" px")
                        .fixed_decimals(0)
                        .text("Smallest gap between lines"),
                );
            } else {
                ui.horizontal(|ui| {
                    ui.label("Lines every");
                    ui.add(
                        crate::number_field::NumberField::new(&mut g.fixed_mm)
                            .range(GridStyle::FIXED_MM)
                            .speed(0.1)
                            .max_decimals(2)
                            .suffix(" mm"),
                    );
                });
            }
        });
        control(lit(p, "grid_major"), ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Major line every");
                ui.add(
                    crate::number_field::NumberField::new(&mut g.major_every)
                        .range(GridStyle::MAJOR_EVERY)
                        .suffix(" lines"),
                );
            });
        });
        control(lit(p, "grid_color"), ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Colour");
                let mut custom = g.color.is_some();
                ui.radio_value(&mut custom, false, "Follow the theme");
                ui.radio_value(&mut custom, true, "Custom");
                let [red, green, blue, _] = g.color.unwrap_or_else(theme::ink).to_array();
                let mut rgb = [red, green, blue];
                let picked =
                    ui.add_enabled_ui(custom, |ui| egui::color_picker::color_edit_button_srgb(ui, &mut rgb)).inner;
                picked.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, custom, "Grid colour"));
                g.color = custom.then(|| egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            });
        });
        if control(lit(p, "reset_grid"), ui, |ui| ui.button("Reset grid")).clicked() {
            g = GridStyle::default();
        }
    });
    let settle = !ui.input(|i| i.pointer.any_down());
    p.edit_grid(g, settle);
}

/// Whether autosave keeps copies, how often, and after how many edits. A change shows at
/// once; it is saved once no button is held, so a dragged value is saved when let go.
fn autosave_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, AUTOSAVE);
    let mut a = p.autosave;
    ui.label(
        egui::RichText::new(
            "While a part or drawing has unsaved changes, SolidDraft keeps a recovery copy of it. \
             After a crash, the next start offers to restore it. Your own files are only written when you save.",
        )
        .color(theme::muted()),
    );
    ui.add_space(6.0);
    control(lit(p, "autosave_enabled"), ui, |ui| ui.checkbox(&mut a.enabled, "Keep recovery copies of unsaved work"));
    ui.add_enabled_ui(a.enabled, |ui| {
        ui.indent("autosave", |ui| {
            control(lit(p, "autosave_interval"), ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Copy every");
                    let mut minutes = a.interval_seconds as f64 / 60.0;
                    let response = ui.add(
                        crate::number_field::NumberField::new(&mut minutes)
                            .range(0.5..=60.0)
                            .speed(0.1)
                            .max_decimals(1)
                            .suffix(" min"),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Minutes between recovery copies")
                    });
                    if response.changed() {
                        a.interval_seconds = (minutes * 60.0).round().clamp(30.0, 3600.0) as u64;
                    }
                    ui.label("after the first unsaved change");
                });
            });
            control(lit(p, "autosave_edits"), ui, |ui| {
                ui.horizontal(|ui| {
                    let mut sooner = a.edits > 0;
                    if ui.checkbox(&mut sooner, "Sooner, after").changed() {
                        a.edits = if sooner { soliddraft_document::AutosavePolicy::default().edits } else { 0 };
                    }
                    let response = ui.add_enabled(
                        sooner,
                        crate::number_field::NumberField::new(&mut a.edits).range(1..=500).suffix(" edits"),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::DragValue, sooner, "Edits before a recovery copy")
                    });
                });
            });
        });
    });
    if control(lit(p, "reset_autosave"), ui, |ui| ui.button("Reset autosave")).clicked() {
        a = soliddraft_document::AutosavePolicy::default();
    }
    ui.add_space(6.0);
    let kept = if cfg!(target_arch = "wasm32") {
        "Recovery copies stay in this browser. They are not sent to the server, and nobody else using this site sees them."
            .to_owned()
    } else {
        match crate::settings::documents().recovery_folder() {
            Some(folder) => format!("Recovery copies are kept in {}.", folder.display()),
            None => "There is no folder to keep recovery copies in.".to_owned(),
        }
    };
    ui.label(egui::RichText::new(kept).color(theme::muted()));
    let settle = !ui.input(|i| i.pointer.any_down());
    p.edit_autosave(a, settle);
}

fn view_keys_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, VIEW_KEYS);
    let current = p.draft.keyboard_profile.clone();
    let mut chosen = None;
    control(lit(p, "profile"), ui, |ui| {
        ui.label("Keyboard profile");
        ui.horizontal_wrapped(|ui| {
            for v in view_keys::profiles() {
                if ui.radio(current == v.id, v.label).clicked() {
                    chosen = Some(v.id);
                }
            }
        });
    });
    if let Some(id) = chosen {
        let _ = p.choose_view_keys(id);
    }
    let keys = view_keys::in_use(&p.draft);
    ui.add_space(6.0);
    control(lit(p, "fit"), ui, |ui| {
        for (b, state) in keys.rows.iter().filter(|(b, _)| matches!(b.action, Action::Fit | Action::FitSelected)) {
            ui.label(binding_text(&keys, b, *state, p.mac));
        }
    });
    control(lit(p, "normal"), ui, |ui| {
        for (b, state) in keys.rows.iter().filter(|(b, _)| {
            matches!(
                b.action,
                Action::NormalTo | Action::NormalToggle | Action::NormalOrNearest | Action::AlignTopToFace
            )
        }) {
            ui.label(binding_text(&keys, b, *state, p.mac));
        }
    });
    for (b, state) in keys.rows.iter().filter(|(b, _)| {
        !matches!(
            b.action,
            Action::Fit
                | Action::FitSelected
                | Action::NormalTo
                | Action::NormalToggle
                | Action::NormalOrNearest
                | Action::AlignTopToFace
        )
    }) {
        ui.label(binding_text(&keys, b, *state, p.mac));
    }
    if keys.rows.is_empty() {
        ui.label("SolidDraft's own keys: Z fits, N turns normal to, F, T, R and I show the views.");
    }
    ui.add_space(6.0);
    control(lit(p, "conflicts"), ui, |ui| {
        ui.label(egui::RichText::new("Shortcut conflicts").strong());
        if keys.conflicts.is_empty() {
            ui.label("None: this profile takes no command's key.");
        }
        for c in &keys.conflicts {
            ui.label(format!(
                "{}: {} is off; the key stays {} ({}), which keeps its button and menu entry",
                c.key,
                c.action.label(),
                c.label,
                c.scope.label()
            ));
        }
    });
    for l in &keys.profile.limitations {
        let text = match l.kind {
            LimitKind::NeedsCameraRoll | LimitKind::NeedsNumpadLocation | LimitKind::NeedsOrderedButtons => {
                "Coming soon"
            }
            _ => l.text,
        };
        ui.label(egui::RichText::new(text).color(theme::muted()));
    }
    if control(lit(p, "reset_view_keys"), ui, |ui| ui.button("Reset view keys")).clicked() {
        p.reset_view_keys();
    }
}

fn action_button(ui: &mut egui::Ui, caption: &str, label: &str, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(caption).min_size(vec2(0.0, 20.0)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

fn command_matches(p: &Preferences, c: &commands::CommandSpec, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let row_label = c.shortcut_row_label().to_lowercase();
    let id = c.id.to_lowercase();
    let doc = c.doc.to_lowercase();
    let scope = c.default_scope().label().to_lowercase();
    let key = p
        .shortcuts
        .shortcut_text(c.id)
        .unwrap_or_else(|| if c.is_working() { "None".to_owned() } else { "Coming soon".to_owned() })
        .to_lowercase();
    words
        .iter()
        .all(|w| row_label.contains(w) || id.contains(w) || doc.contains(w) || scope.contains(w) || key.contains(w))
}

fn shortcuts_page(p: &mut Preferences, ui: &mut egui::Ui) {
    heading(ui, SHORTCUTS);
    if let Some(target) = p.shortcut_capture {
        let pressed = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => {
                    Some((*key, *physical_key, *modifiers))
                }
                _ => None,
            })
        });
        if let Some((key, physical_key, modifiers)) = pressed {
            if key == egui::Key::Escape && modifiers.is_none() {
                p.cancel_shortcut_capture();
            } else {
                let _ = p.assign_shortcut(target, KeyChord::from_event(key, physical_key, modifiers));
            }
        }
    }

    let current = p.shortcuts.preset;
    let mut chosen_preset = None;
    let mut reset_all = false;
    control(lit(p, "shortcut_preset"), ui, |ui| {
        ui.label("Shortcut preset");
        ui.horizontal_wrapped(|ui| {
            for preset in ShortcutPreset::ALL {
                let lit = p.highlight.as_deref() == Some(&format!("shortcut_preset.{}", preset.id())[..]);
                let text = if lit {
                    egui::RichText::new(preset.label()).color(theme::accent())
                } else {
                    preset.label().into()
                };
                if ui.radio(current == preset, text).clicked() {
                    chosen_preset = Some(preset);
                }
            }
            if control(lit(p, "reset_all_shortcuts"), ui, |ui| ui.button("Reset all")).clicked() {
                reset_all = true;
            }
        });
    });
    if let Some(preset) = chosen_preset {
        p.reset_all_shortcuts(preset);
    } else if reset_all {
        p.reset_all_shortcuts(current);
    }

    ui.add_space(4.0);
    control(lit(p, "search_commands"), ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Search commands");
            ui.add(
                egui::TextEdit::singleline(&mut p.shortcut_search).hint_text("Search commands").desired_width(280.0),
            )
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search commands"));
            if !p.shortcut_search.is_empty() && ui.small_button("Clear search").clicked() {
                p.shortcut_search.clear();
            }
        });
    });

    if let Some(conflict) = p.shortcut_conflict.clone() {
        ui.add_space(4.0);
        egui::Frame::new().stroke(Stroke::new(1.5, theme::error())).inner_margin(6.0).corner_radius(4).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(conflict.message()).color(theme::error()));
                if conflict.can_swap() && ui.button("Swap").clicked() {
                    p.swap_shortcut();
                }
                if ui.button("Cancel").clicked() {
                    p.cancel_shortcut_conflict();
                }
            });
        });
    }

    ui.add_space(6.0);
    let words: Vec<String> = p.shortcut_search.trim().to_lowercase().split_whitespace().map(str::to_owned).collect();
    let commands: Vec<&'static commands::CommandSpec> =
        commands::all().iter().filter(|c| command_matches(p, c, &words)).collect();
    if commands.is_empty() {
        ui.label("No matching commands");
        return;
    }

    let mut start_capture = None;
    let mut cancel_capture = false;
    let mut clear_id = None;
    let mut reset_id = None;
    egui::ScrollArea::both()
        .id_salt("shortcut_commands")
        .max_height((ui.available_height() - 60.0).clamp(140.0, 440.0))
        .show(ui, |ui| {
            egui::Grid::new("shortcuts_editor_grid").num_columns(3).spacing([18.0, 6.0]).striped(true).show(ui, |ui| {
                for c in commands {
                    let row_lit = p.highlight.as_deref() == Some(&format!("command.{}", c.id)[..]);
                    if !c.in_app() {
                        ui.label(c.label).on_hover_text(c.doc);
                        ui.label(egui::RichText::new("Automation only").color(theme::muted()));
                        ui.label("None");
                        ui.end_row();
                        continue;
                    }
                    if !c.is_working() {
                        let text = format!("{} · Coming soon", c.label);
                        let rich =
                            egui::RichText::new(text).color(if row_lit { theme::accent() } else { theme::muted() });
                        ui.label(rich);
                        ui.label("");
                        ui.label("");
                        ui.end_row();
                        continue;
                    }
                    let row_name = c.shortcut_row_label();
                    let key_text = if p.shortcut_capture == Some(c.id) {
                        "Press a key…".to_owned()
                    } else {
                        p.shortcuts.shortcut_text(c.id).unwrap_or_else(|| "None".to_owned())
                    };
                    let summary = format!("{row_name}: {key_text}");
                    let rich = if row_lit || p.shortcut_capture == Some(c.id) {
                        egui::RichText::new(summary).color(theme::accent()).strong()
                    } else {
                        egui::RichText::new(summary)
                    };
                    ui.label(rich).on_hover_text(c.doc);
                    ui.label(egui::RichText::new(c.default_scope().label()).color(theme::muted()));
                    if !c.can_rebind() {
                        ui.label(egui::RichText::new("Fixed").color(theme::muted()));
                        ui.end_row();
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.push_id(c.id, |ui| {
                            if p.shortcut_capture == Some(c.id) {
                                if action_button(ui, "Cancel", &format!("Cancel {row_name}"), true).clicked() {
                                    cancel_capture = true;
                                }
                            } else {
                                if action_button(ui, "Assign", &format!("Assign {row_name}"), true).clicked() {
                                    start_capture = Some(c.id);
                                }
                                if action_button(ui, "Clear", &format!("Clear {row_name}"), true).clicked() {
                                    clear_id = Some(c.id);
                                }
                                if action_button(ui, "Reset", &format!("Reset {row_name}"), true).clicked() {
                                    reset_id = Some(c.id);
                                }
                            }
                        });
                    });
                    ui.end_row();
                }
            });
        });
    if let Some(id) = start_capture {
        p.start_shortcut_capture(id);
    } else if cancel_capture {
        p.cancel_shortcut_capture();
    } else if let Some(id) = clear_id {
        p.clear_shortcut(id);
    } else if let Some(id) = reset_id {
        p.reset_shortcut(id);
    }
}
