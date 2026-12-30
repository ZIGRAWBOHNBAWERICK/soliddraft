//! Menus, status, dialogs and shortcuts.

pub(super) mod docks;

use crate::command_line::{Status, StatusNote};
use crate::commands;
use crate::panels::Side;
use crate::state::{AppState, EditorParams, NoteKind};
use crate::theme;
use crate::windows::Place;
use egui::Key;

use super::workspace::SolidDraftApp;
use docks::pane;

impl SolidDraftApp {
    /// Runs the commands whose shortcuts were pressed, as the command registry binds
    /// them for the current context. A key whose command is disabled and has nothing to
    /// say is left for the widgets.
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.preferences.as_ref().is_some_and(crate::preferences::Preferences::is_capturing_key) {
            return;
        }
        // The keys answer a question that is up, not what is underneath it.
        if self.state.leaving.is_some() || self.state.closing.is_some() {
            return;
        }
        // An open form takes Tab and Enter from its value and tick boxes. egui counts any
        // focused widget as typing, which would leave Enter to tick a box.
        let free = !egui::Popup::is_any_open(ctx) && self.state.palette.is_none();
        if free {
            crate::form_keys::begin_frame(ctx);
        }
        // The open palette takes the plain keys, as a focused text field does.
        // A Parameters cell that had the keyboard keeps the Escape that ended its edit.
        let typing = ctx.egui_wants_keyboard_input()
            || self.state.palette.is_some()
            || self.state.values.has_keyboard()
            || self.state.part_number.as_ref().is_some_and(|draft| draft.has_keyboard(ctx));
        // A number box opens with the keyboard. Until a number is typed in it, letters go on
        // choosing tools and views.
        let letters = typing && free && self.preferences.is_none() && crate::form_keys::untyped(ctx);
        let letter = |key: Key, modifiers: egui::Modifiers| {
            letters
                && key.name().len() == 1
                && key.name().starts_with(|c: char| c.is_ascii_uppercase())
                && !modifiers.command
                && !modifiers.ctrl
                && !modifiers.alt
        };
        if !typing && !egui::Popup::is_any_open(ctx) && self.preferences.is_none() {
            crate::measure::card::keys(ctx, &mut self.state);
        }
        let state = &self.state;
        let context = commands::Context::of(state);
        // The view-key profile's rows run first. A row that took over a command's key
        // (Onshape's N) leaves that command off the key.
        let view_keys = (context.part() && (!typing || letters))
            .then(|| crate::navigation::view_keys::in_use(&state.navigation).with_shortcuts(&state.shortcuts));
        let superseded: Vec<(&str, Key)> = view_keys.iter().flat_map(|v| v.superseded()).collect();
        // Escape closes an open menu, ribbon row or the Preferences window, not what is
        // underneath it. The window takes it as Cancel.
        let popup = egui::Popup::is_any_open(ctx) || self.preferences.is_some();
        let bindings: Vec<_> = state
            .shortcuts
            .bindings(context)
            .into_iter()
            .filter(|(_, k)| !(k.key == Key::Escape && (popup || state.palette.is_some())))
            .filter(|(_, k)| !(state.viewport.moving_dimension() && k.key == Key::Escape))
            .filter(|(_, k)| !(state.assembly.holding() && k.key == Key::Escape))
            .filter(|(c, k)| {
                (!typing || k.fires_while_typing() || letter(k.key, k.modifiers))
                    && (c.is_enabled(state) || (c.hint)(state).is_some())
            })
            .filter(|(c, k)| !superseded.contains(&(c.id, k.key)))
            .collect();
        // A key the navigation preset holds to navigate, as Inventor's F2, is left to the
        // viewport; its own command runs when it comes up without a drag having used it.
        let mac = ctx.os() == egui::os::OperatingSystem::Mac;
        let router = &mut self.state.viewport.router;
        router.configure(&self.state.navigation, mac);
        let hold = |k: Key| router.is_hold_key(crate::navigation::NavKey::main(k));
        let mut fired = Vec::new();
        let mut views = Vec::new();
        ctx.input_mut(|i| {
            if let Some(v) = &view_keys {
                i.events.retain(|e| {
                    let egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } = e else {
                        return true;
                    };
                    let key = physical_key.unwrap_or(*key);
                    if typing && !letter(key, *modifiers) {
                        return true;
                    }
                    let nav = crate::navigation::NavKey { key, location: crate::navigation::key_location(key) };
                    match v.row_for(nav, *modifiers, context.sketch, mac) {
                        Some(row) => {
                            views.push(row.action);
                            false
                        }
                        None => true,
                    }
                });
            }
            let mut taps: Vec<(Key, egui::Modifiers)> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, physical_key, pressed: false, modifiers, .. } => {
                        Some((physical_key.unwrap_or(*key), *modifiers))
                    }
                    _ => None,
                })
                .filter(|(k, _)| {
                    (!typing || letters) && hold(*k) && !router.held_key_used(crate::navigation::NavKey::main(*k))
                })
                .collect();
            for (command, key) in &bindings {
                if (!typing || letters) && hold(key.key) {
                    if let Some(t) = taps.iter().position(|(k, m)| *k == key.key && m.matches_logically(key.modifiers))
                    {
                        taps.remove(t);
                        fired.push(*command);
                    }
                } else if i.consume_key(key.modifiers, key.key) {
                    fired.push(*command);
                }
            }
        });
        // The letter that was a shortcut is not typed as well.
        if letters && !(views.is_empty() && fired.is_empty()) {
            ctx.input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Text(text) if text.chars().all(char::is_alphabetic)));
            });
        }
        for action in views {
            crate::navigation::view_keys::run(&mut self.state, action);
        }
        for command in fired {
            self.state.run_command(command);
        }
    }

    /// What the bottom bar says about the active document.
    pub(super) fn status(&self) -> Status {
        let st = &self.state;
        if st.start.is_some() {
            return Status {
                headline: ("No document open".to_owned(), theme::muted()),
                note: st.note.as_ref().map(StatusNote::of),
                details: Vec::new(),
                position: String::new(),
            };
        }
        let other = if st.assembly.is_active() {
            crate::assembly::status(st)
        } else if st.drawing.is_active() {
            crate::drawing::status(st)
        } else {
            None
        };
        other.unwrap_or_else(|| part_status(st))
    }

    /// The D1 Clear Bench single side column: resizable horizontally while any pane is
    /// toggled on, and completely absent (0px) when all panes are off.
    pub(super) fn side_panel(&mut self, root: &mut egui::Ui, side: Side, window_width: f32) {
        // The feature property panel shows even when the user cleared the side column; the
        // column clears again when the feature closes.
        if !self.state.tree_shown() && !crate::feature_panel::shown(&self.state) {
            return;
        }
        let frame = egui::Frame::new().fill(theme::panel()).inner_margin(egui::Margin::ZERO);
        let state = &mut self.state;
        egui::Panel::left(side.panel_id())
            .resizable(true)
            .default_size(state.layout.panel(side).width)
            .size_range(side.min_width()..=state.layout.max_width(side, window_width))
            .frame(frame)
            .show_separator_line(false)
            .show(root, |ui| pane(ui, state));
        let panel = self.state.layout.panel_mut(side);
        if let Some(s) = egui::PanelState::load(root.ctx(), side.panel_id()) {
            panel.width = s.outer_rect.width();
        }
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        crate::shortcut_menu::teach(&mut self.state);
        crate::plastic::check::window(ctx, &mut self.state);
        crate::print_check::show(ctx, &mut self.state);
        #[cfg(not(target_arch = "wasm32"))]
        crate::assembly_files::drawing::job::window(ctx, &mut self.state);
        crate::palette::show(ctx, &mut self.state);
        crate::top_bar::dialogs(ctx, &mut self.state);
        crate::shortcut_menu::customize(ctx, &mut self.state);
        let st = &mut self.state;
        if st.show_shortcuts {
            let shortcuts = st.shortcuts.clone();
            let mut open = true;
            crate::look::dim_page(ctx);
            egui::Window::new("Keyboard shortcuts")
                .collapsible(false)
                .resizable(false)
                .in_middle(ctx)
                .open(&mut open)
                .show(ctx, |ui| {
                    // As tall as the list wants, and no taller than the room under the title.
                    let room = crate::windows::below_menu(ui.ctx()).height() - 60.0;
                    egui::ScrollArea::vertical()
                        .min_scrolled_height(room.min(600.0))
                        .max_height(room.min(640.0))
                        .show(ui, |ui| shortcuts_grid(ui, &shortcuts, st));
                });
            st.show_shortcuts = open;
        }
        if st.show_about {
            crate::look::dim_page(ctx);
            egui::Window::new("About SolidDraft")
                .collapsible(false)
                .resizable(false)
                .in_middle(ctx)
                .open(&mut st.show_about)
                .show(ctx, |ui| {
                    ui.label(egui::RichText::new("SolidDraft").family(theme::semibold()).size(theme::text::HEADING));
                    ui.label("A parametric CAD application written in Rust.");
                    ui.label(
                        egui::RichText::new(format!(
                            "Version {} · geometry: {}",
                            env!("CARGO_PKG_VERSION"),
                            st.doc.backend_name()
                        ))
                        .color(theme::muted()),
                    );
                });
        }
        crate::drawing::reference::window(ctx, &mut self.state);
        crate::locations::window(ctx, &mut self.state);
        crate::import::window(ctx, &mut self.state);
        #[cfg(not(target_arch = "wasm32"))]
        crate::step_assembly::saving_window(ctx, &mut self.state);
        crate::to_solid::window(ctx, &mut self.state);
        crate::renders::window(ctx, &mut self.state);
        crate::assembly_files::blender::window(ctx, &mut self.state);
        crate::import::report::window(ctx, &mut self.state);
        crate::file_notice::show(ctx, &mut self.state);
        crate::scan::window(ctx, &mut self.state);
        crate::recovery::window(ctx, &mut self.state);
        crate::leaving::question(ctx, &mut self.state);
        #[cfg(target_arch = "wasm32")]
        crate::journal_browser::window(ctx, &mut self.state);
    }
}

/// The part's status: how the last rebuild went, what is being edited, how big the model
/// is and where the pointer is.
fn part_status(st: &AppState) -> Status {
    let errors = st.doc.error_count();
    let repairs = st.doc.repair_count();
    let headline = if let Some((message, kind)) = st.edit_status() {
        (message.to_owned(), if matches!(kind, NoteKind::Error) { theme::error() } else { theme::muted() })
    } else if errors > 0 {
        (format!("{errors} rebuild error{}", if errors == 1 { "" } else { "s" }), theme::error())
    } else if repairs > 0 {
        (format!("{repairs} feature{} to repair", if repairs == 1 { "" } else { "s" }), theme::warn())
    } else if st.doc.display_failure().is_some() {
        ("Display failed".to_owned(), theme::error())
    } else {
        ("Rebuild OK".to_owned(), theme::ok())
    };
    let mode = match (&st.sketch, &st.editor) {
        (Some(s), _) => {
            let name = st.doc.feature(s.feature).map(|f| f.name.clone()).unwrap_or("sketch".into());
            format!("Editing {name} · {}", s.sketch.status.label())
        }
        (None, Some(e)) => match e.params {
            EditorParams::Extrude(_) => "Editing Extrude".to_owned(),
            EditorParams::Cut(_) => "Editing Cut".to_owned(),
            _ => format!("Editing {}", e.title().trim_start_matches("Edit ")),
        },
        _ => "Editing part".to_owned(),
    };
    let n = st.doc.features.len();
    let unit = st.display_unit;
    let position = match (st.sketch.as_ref().and_then(|s| s.cursor), st.hover_point) {
        (Some(c), _) => format!("u {:.1}   v {:.1} {}", unit.from_mm(c.u), unit.from_mm(c.v), unit.short()),
        (None, Some(p)) => {
            format!(
                "x {:.1}   y {:.1}   z {:.1} {}",
                unit.from_mm(f64::from(p.x)),
                unit.from_mm(f64::from(p.y)),
                unit.from_mm(f64::from(p.z)),
                unit.short()
            )
        }
        _ => String::new(),
    };
    Status {
        headline,
        note: st
            .doc
            .display_failure()
            .map(|text| StatusNote {
                text: crate::geometry_message::for_user(text),
                color: theme::error(),
                fresh: true,
                report: false,
                lasts: true,
            })
            .or_else(|| {
                let refused = |note: &&crate::state::Note| matches!(note.kind, NoteKind::Error | NoteKind::Refused);
                st.note.as_ref().filter(refused).map(StatusNote::of)
            })
            .or_else(|| {
                let body = st.doc.display_body()?;
                st.doc.kernel().body_notice(body).map(|text| StatusNote {
                    text: text.to_owned(),
                    color: theme::warn(),
                    fresh: true,
                    report: false,
                    lasts: true,
                })
            })
            .or_else(|| st.note.as_ref().map(StatusNote::of)),
        details: vec![
            mode,
            format!("{n} feature{}", if n == 1 { "" } else { "s" }),
            format!("{} triangles", st.doc.triangle_count()),
            format!("{:.1} ms", st.frame_ms),
        ],
        position,
    }
}

/// Every shortcut in the registry, by where it works, then the mouse.
/// The shortcuts of the commands this build offers: the browser's list has no Quit and
/// no assistant.
fn shortcuts_grid(ui: &mut egui::Ui, shortcuts: &commands::Shortcuts, st: &AppState) {
    egui::Grid::new("shortcuts").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
        for scope in commands::Scope::ALL {
            let rows: Vec<(String, &str)> = commands::all()
                .iter()
                .filter(|c| c.in_app() && (c.shown)(st))
                .filter_map(|c| {
                    let keys: Vec<String> = shortcuts
                        .printed_keys_of(c.id)
                        .into_iter()
                        .filter(|k| k.scope == scope)
                        .map(|k| k.text())
                        .collect();
                    (!keys.is_empty()).then(|| (keys.join(" / "), c.doc))
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            ui.label(egui::RichText::new(scope.label()).family(theme::semibold()).color(theme::muted()));
            ui.end_row();
            for (keys, doc) in rows {
                ui.label(egui::RichText::new(keys).family(theme::semibold()));
                ui.label(doc);
                ui.end_row();
            }
        }
        ui.label(egui::RichText::new("Mouse").family(theme::semibold()).color(theme::muted()));
        ui.end_row();
        for (k, v) in [
            ("Left drag", "Orbit (outside a sketch)"),
            ("Right or middle drag", "Pan (also Shift + left drag)"),
            ("Wheel", "Zoom toward the cursor"),
            ("Click", "Select vertex, edge or face"),
        ] {
            ui.label(egui::RichText::new(k).family(theme::semibold()));
            ui.label(v);
            ui.end_row();
        }
    });
}
