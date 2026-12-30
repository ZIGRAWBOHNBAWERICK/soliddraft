//! D1 Clear Bench top bar: SolidDraft logo, Home button, single File menu (17.png model),
//! quick Save/Undo/Redo, open document tabs with close and +, coral Donate pill with real
//! project links, Preferences gear, Report a bug, and crate version label.

use crate::commands;
use crate::icons::{self, Icon};
use crate::state::{AppAction, AppState, NoteKind};
use crate::tabs;
use crate::theme;
use crate::windows::Place;
use egui::{Align2, Color32, CornerRadius, Rect, RectAlign, Sense, Stroke, StrokeKind, pos2, vec2};
use soliddraft_document::{DocKind, DocumentId};

/// Real project donation and issue links (from `site/app/src/content.ts` & `design-brief.md`).
pub const KOFI_URL: &str = "https://ko-fi.com/pedropaiva56920";
pub const SPONSORS_URL: &str = "https://github.com/sponsors/BohnBawerick";
pub const ISSUES_URL: &str = "https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/issues/new";

/// Every registry command id exposed directly inside the single `File` menu.
pub const FILE_MENU_COMMANDS: &[&str] = &[
    "new_part",
    "new_assembly",
    "make_assembly",
    "make_drawing",
    "open",
    "import_step",
    "import_iges",
    "import_mesh",
    "import_scan",
    "scan_workspace",
    "import_report",
    "insert_component",
    "save",
    "save_as",
    "assembly_save",
    "assembly_save_as",
    "drawing_save",
    "assembly_pack_and_go",
    "assembly_pack_and_go_zip",
    "export_step",
    "export_stl",
    "export_3mf",
    "export_iges",
    "export_obj",
    "export_flat_dxf",
    "assembly_robot_export",
    "assembly_export_step",
    "assembly_export_glb",
    "assembly_export_urdf",
    "assembly_export_usd",
    "export_render",
    "drawing_export_svg",
    "drawing_export_pdf",
    "drawing_export_dxf",
    "manufacturing_package",
    "file_locations",
    "shortcuts",
    "settings",
    "give_feedback",
    "about",
    "quit",
];

/// Every registry command id exposed on top-bar quick-access / utility buttons.
pub const TOP_BAR_COMMANDS: &[&str] = &["save", "assembly_save", "drawing_save", "undo", "redo", "settings", "about"];

/// Renders the D1 Clear Bench 36px top bar.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let rect = ui.max_rect();
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::line()));

    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.add_space(6.0);

        // 1. Logo + "SolidDraft"
        brand_mark(ui);

        // 2. Home button (toggles Start page)
        let on_start = state.start.is_some();
        let home_resp = icon_button(
            ui,
            Icon::Home,
            "Home",
            if on_start { "Return to active document" } else { "Home · Start page" },
            true,
            on_start,
        );
        if home_resp.clicked() {
            if on_start {
                state.start = None;
            } else {
                state.push(AppAction::ShowStartPage);
            }
        }

        // 3. Single File button (17.png model)
        file_menu_button(ui, state);

        // 4. Quick-access Save / Undo / Redo
        quick_access(ui, state);

        // Subtle vertical divider before document tabs
        let div_x = ui.cursor().left() + 2.0;
        ui.painter().vline(div_x, rect.y_range().shrink(8.0), Stroke::new(1.0, theme::line()));
        ui.add_space(6.0);

        // 5. Right utility cluster (right-to-left) + Center document tabs
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.add_space(8.0);

            // Version label at far right (from crate version)
            let version = concat!("v", env!("CARGO_PKG_VERSION"));
            let ver_resp = ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(version).font(theme::mono(theme::text::SMALL)).color(theme::muted()),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(theme::RADIUS)),
                )
                .on_hover_text("About SolidDraft");
            if ver_resp.clicked() {
                state.push(AppAction::ShowAbout);
            }

            // Report a bug (opens project issue page)
            let bug_resp = utility_text_button(ui, Icon::Bug, "Report a bug", "Open the SolidDraft issue tracker");
            if bug_resp.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(ISSUES_URL));
            }

            // Preferences gear icon button
            let prefs_tip = match state.shortcuts.shortcut_text("settings") {
                Some(key) => format!("Preferences ({key})"),
                None => "Preferences".to_owned(),
            };
            if icon_button(ui, Icon::Gear, "Preferences", &prefs_tip, true, false).clicked()
                && let Some(cmd) = commands::get("settings")
            {
                state.run_command(cmd);
            }

            // Coral Donate pill with real donation links
            donate_button(ui);

            // Centre: the document tabs and `+`, hidden on the start page. They keep to the
            // room left of the buttons above: more tabs than fit grow narrower, and then scroll
            // there instead of running under Donate.
            if !on_start {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = TAB_GAP;
                    document_tabs(ui, state);
                    new_tab_button(ui, state);
                });
            }
        });
    });
    close_question(ui.ctx(), state);
}

/// A document tab the user asked to close while it holds unsaved changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Closing {
    /// The tab: one open copy, by its instance.
    pub target: DocumentId,
    /// The tab's title, as the question names it.
    pub title: String,
    /// Save was chosen: the tab closes once the save has left the document clean.
    pub(crate) saving: bool,
    /// The document that was in front when it was asked, which is gone back to.
    from: Option<DocumentId>,
    /// What waits for the document to close.
    after: Option<Box<AppAction>>,
}

/// Asks about the first open document that quitting would lose changes of, an open form's work
/// included. The answer quits again, which asks about the next. Returns true while it asks.
pub(crate) fn ask_before_quitting(state: &mut AppState) -> bool {
    let Some(tab) = tabs::list(state).into_iter().find(|tab| tab.unsaved) else { return false };
    let after = Some(Box::new(AppAction::Quit));
    if state.closing.as_ref().is_none_or(|c| (c.target, &c.after) != (tab.id, &after)) {
        // What the question is about is behind it, unless going there would close what is open on the
        // part in front.
        if tab.kind != DocKind::Part || state.editor.is_none() && !state.in_sketch() {
            tabs::show(state, tab.id);
        }
        state.closing = Some(Closing { target: tab.id, title: tab.title, saving: false, from: None, after });
    }
    true
}

/// Closes a document tab, or asks first when it holds unsaved changes.
pub(crate) fn request_close(state: &mut AppState, target: DocumentId) {
    let from = tabs::in_front(state);
    match tabs::unsaved(state, target) {
        Some(title) => state.closing = Some(Closing { target, title, saving: false, from, after: None }),
        None => close_now(state, target),
    }
}

/// Closes a document tab, dropping what it holds.
fn close_now(state: &mut AppState, target: DocumentId) {
    if tabs::close(state, target) {
        state.push(AppAction::ShowStartPage);
    }
}

/// Closes the document the question was about and goes on with what waited for it.
fn close_for(closing: Closing, state: &mut AppState) {
    state.closing = None;
    close_now(state, closing.target);
    if let Some(from) = closing.from.filter(|from| *from != closing.target) {
        tabs::show(state, from);
    }
    if let Some(action) = closing.after {
        state.push(*action);
    }
}

/// The save that was to close a document did not come to it, so the document stays open.
pub(crate) fn keep_unsaved(state: &mut AppState) {
    state.closing.take_if(|closing| closing.saving);
}

#[derive(Clone, Copy)]
enum CloseChoice {
    Save,
    Discard,
    Cancel,
}

/// Asks whether to save a document whose tab the user is closing: Save saves it and
/// closes the tab, Discard closes it without saving, Cancel leaves it open.
fn close_question(ctx: &egui::Context, state: &mut AppState) {
    let Some(closing) = state.closing.clone() else { return };
    // The save has not run yet: a form open on another part is asked about before it.
    if closing.saving && (state.leaving.is_some() || state.has_actions()) {
        return;
    }
    if tabs::unsaved(state, closing.target).is_none() {
        // Saved, or saved and closed some other way: nothing is lost by closing.
        close_for(closing, state);
        return;
    }
    if closing.saving {
        // The save ran with the last frame's actions and left changes unsaved: it was
        // cancelled or refused, so the tab stays open. A refusal already says why.
        state.closing = None;
        if state.note.as_ref().is_none_or(|note| note.kind != NoteKind::Error) {
            state.note(format!("{} was not saved, so its tab stays open", closing.title), NoteKind::Error);
        }
        return;
    }
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::new("close_unsaved_document")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(
            egui::RichText::new(format!("Save changes to {}?", closing.title))
                .family(theme::semibold())
                .size(theme::text::HEADING),
        );
        ui.add_space(4.0);
        let never = tabs::assemblies(state).any(|s| s.instance == closing.target && s.doc.path().is_none());
        let loses = match (never, &closing.after) {
            (true, _) => "It has not been saved yet, so closing it without saving loses it.",
            (_, None) => "Closing the tab without saving loses the changes made since it was last saved.",
            _ => "Closing it without saving loses the changes made since it was last saved.",
        };
        ui.label(egui::RichText::new(loses).color(theme::muted()));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (label, pick) in
                [("Save", CloseChoice::Save), ("Discard", CloseChoice::Discard), ("Cancel", CloseChoice::Cancel)]
            {
                let button = ui.button(label);
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("Close question: {label}"), button.rect);
                if button.clicked() {
                    choice = Some(pick);
                }
            }
        });
    });
    if choice.is_none() && modal.should_close() {
        choice = Some(CloseChoice::Cancel);
    }
    match choice {
        None => {}
        Some(CloseChoice::Cancel) => state.closing = None,
        Some(CloseChoice::Discard) => close_for(closing, state),
        Some(CloseChoice::Save) => {
            if closing.target == state.doc.instance() && state.form_holds_work() {
                // What is saved has the open form's work in it.
                state.push(AppAction::Editor(crate::app::EditorAction::Commit));
            }
            state.push(AppAction::SaveTab(closing.target));
            state.closing = Some(Closing { saving: true, ..closing });
        }
    }
}

fn brand_mark(ui: &mut egui::Ui) {
    let (brand, _) = ui.allocate_exact_size(vec2(92.0, 26.0), Sense::hover());
    let sq = Rect::from_center_size(pos2(brand.left() + 10.0, brand.center().y), vec2(16.0, 16.0));
    let logo = theme::logo();
    let glint = if theme::view_uses_custom_logo() { Color32::WHITE } else { Color32::from_rgb(0x60, 0xa5, 0xfa) };
    ui.painter().rect_filled(sq, CornerRadius::same(4), logo);
    ui.painter().rect_filled(
        Rect::from_min_max(sq.min + vec2(6.0, 6.0), sq.max),
        CornerRadius { nw: 0, ne: 0, sw: 0, se: 4 },
        logo.lerp_to_gamma(glint, 0.72),
    );
    ui.painter().text(
        pos2(brand.left() + 24.0, brand.center().y),
        Align2::LEFT_CENTER,
        "SolidDraft",
        theme::font_semibold(theme::text::BODY),
        theme::ink(),
    );
}

fn icon_button(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str, enabled: bool, selected: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), sense);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, label));
    if selected {
        ui.painter().rect(
            rect,
            CornerRadius::same(theme::RADIUS),
            theme::panel(),
            Stroke::new(1.0, theme::line()),
            StrokeKind::Inside,
        );
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::hover());
    }
    let color = if !enabled {
        theme::muted().gamma_multiply(0.45)
    } else if selected {
        theme::accent()
    } else if resp.hovered() {
        theme::ink()
    } else {
        theme::muted()
    };
    icons::paint(ui.painter(), icon, Rect::from_center_size(rect.center(), vec2(15.0, 15.0)), color);
    if enabled && resp.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.5, theme::accent()),
            StrokeKind::Inside,
        );
    }
    resp.on_hover_text(tip)
}

fn utility_text_button(ui: &mut egui::Ui, icon: Icon, text: &str, tip: &str) -> egui::Response {
    let galley =
        ui.painter().layout_no_wrap(text.to_owned(), theme::font_medium(theme::text::LABEL), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 28.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    let hot = resp.hovered() || resp.has_focus();
    if hot {
        ui.painter().rect(
            rect,
            CornerRadius::same(theme::RADIUS),
            theme::hover(),
            Stroke::new(1.0, theme::line()),
            StrokeKind::Inside,
        );
    }
    let ink = if hot { theme::ink() } else { theme::muted() };
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), vec2(13.0, 13.0)),
        ink,
    );
    ui.painter().galley(pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    resp.on_hover_text(tip)
}

fn donate_button(ui: &mut egui::Ui) {
    let text = "Donate";
    let galley =
        ui.painter().layout_no_wrap(text.to_owned(), theme::font_semibold(theme::text::LABEL), theme::donate_ink());
    let size = vec2(galley.size().x + 32.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Donate"));
    let fill = if resp.hovered() { theme::donate_bg().gamma_multiply(0.95) } else { theme::donate_bg() };
    ui.painter().rect(
        rect,
        CornerRadius::same(theme::radii().pill),
        fill,
        Stroke::new(1.0, theme::donate_line()),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Icon::Heart,
        Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(12.0, 12.0)),
        theme::donate_ink(),
    );
    ui.painter().galley(pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, theme::donate_ink());
    let resp = resp.on_hover_text("Support SolidDraft development");
    egui::Popup::menu(&resp)
        .align(RectAlign::BOTTOM_END)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(210.0);
            ui.label(egui::RichText::new("Support SolidDraft").family(theme::semibold()).size(theme::text::BODY));
            ui.label(
                egui::RichText::new("Free, open-source parametric CAD. Donations fund development.")
                    .size(theme::text::SMALL)
                    .color(theme::muted()),
            );
            ui.add_space(6.0);
            if ui.button("Support on Ko-fi").on_hover_text(KOFI_URL).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(KOFI_URL));
                ui.close();
            }
            if ui.button("GitHub Sponsors").on_hover_text(SPONSORS_URL).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(SPONSORS_URL));
                ui.close();
            }
        });
}

fn quick_access(ui: &mut egui::Ui, st: &mut AppState) {
    // Save, Undo and Redo act on the active document, and say which step they take.
    let save_id = if st.drawing.is_active() {
        "drawing_save"
    } else if st.assembly.is_active() {
        "assembly_save"
    } else {
        "save"
    };
    let (undo_label, redo_label) = commands::undo_labels(st);
    for (id, icon) in [(save_id, Icon::Save), ("undo", Icon::Undo), ("redo", Icon::Redo)] {
        let Some(command) = commands::get(id) else {
            debug_assert!(false, "no command {id}");
            continue;
        };
        let enabled = command.is_enabled(st);
        let tip = match id {
            "undo" => match &undo_label {
                Some(l) => format!("Undo {l} ({})", st.shortcuts.shortcut_text(id).unwrap_or_default()),
                None => command.tip(st),
            },
            "redo" => match &redo_label {
                Some(l) => format!("Redo {l} ({})", st.shortcuts.shortcut_text(id).unwrap_or_default()),
                None => command.tip(st),
            },
            _ => command.tip(st),
        };
        let button = icon_button(ui, icon, command.label, &tip, enabled, false);
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control(format!("Quick {}", command.label), button.rect);
        if button.clicked() {
            st.run_command(command);
        }
    }
}

fn file_menu_button(ui: &mut egui::Ui, st: &mut AppState) {
    let galley = ui.painter().layout_no_wrap("File".to_owned(), theme::font_semibold(theme::text::BODY), theme::ink());
    let size = vec2(galley.size().x + 28.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "File"));
    let open = egui::Popup::is_id_open(ui.ctx(), resp.id.with("popup"));
    let stroke = if open || resp.hovered() { theme::accent() } else { theme::line() };
    let fill = if open {
        theme::accent_soft()
    } else if resp.hovered() {
        theme::hover()
    } else {
        theme::panel()
    };
    ui.painter().rect(rect, CornerRadius::same(theme::RADIUS), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    ui.painter().galley(pos2(rect.left() + 9.0, rect.center().y - galley.size().y / 2.0), galley, theme::ink());
    icons::paint(
        ui.painter(),
        Icon::ChevronDown,
        Rect::from_center_size(pos2(rect.right() - 10.0, rect.center().y), vec2(11.0, 11.0)),
        theme::muted(),
    );

    // The menu stays under its button however long it is, and scrolls in a lower window: a
    // popup taller than the room below it would be moved up over the button.
    let room = resp.ctx.content_rect().bottom() - resp.rect.bottom() - 16.0;
    egui::Popup::menu(&resp)
        .align(RectAlign::BOTTOM_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                ui.set_min_width(248.0);
                file_menu_contents(ui, st);
            });
        });
}

fn menu_command(ui: &mut egui::Ui, st: &mut AppState, id: &str, label: &str) {
    let Some(command) = commands::get(id) else {
        debug_assert!(false, "no command {id}");
        return;
    };
    if !(command.shown)(st) {
        return;
    }
    let mut button = egui::Button::new(label);
    if let Some(shortcut) = st.shortcuts.shortcut_text(command.id) {
        button = button.shortcut_text(shortcut);
    }
    let tip = command.tip(st);
    if ui.add_enabled(command.is_enabled(st), button).on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
        st.run_command(command);
        ui.close();
    }
}

fn file_menu_contents(ui: &mut egui::Ui, st: &mut AppState) {
    menu_command(ui, st, "new_part", "New part");
    menu_command(ui, st, "new_assembly", "New assembly");
    // An assembly offers nothing that works on a single part.
    if !st.assembly.is_active() {
        menu_command(ui, st, "make_assembly", "Make assembly from part");
        menu_command(ui, st, "make_drawing", "New drawing from part…");
    }
    menu_command(ui, st, "open", "Open…");

    #[cfg(not(target_arch = "wasm32"))]
    ui.menu_button("Open recent", |ui| {
        if st.recent.is_empty() {
            ui.add_enabled(false, egui::Button::new("No recent files"));
        }
        for path in st.recent.clone() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                st.push(AppAction::Open(Some(path)));
                ui.close();
            }
        }
        ui.separator();
        if ui.add_enabled(!st.recent.is_empty(), egui::Button::new("Clear list")).clicked() {
            st.push(AppAction::ClearRecent);
            ui.close();
        }
    });

    ui.separator();
    ui.label(egui::RichText::new("INSERT").family(theme::semibold()).size(theme::text::CAPTION).color(theme::muted()));
    if st.assembly.is_active() {
        menu_command(ui, st, "insert_component", "Insert component…");
        menu_command(ui, st, "import_scene", "Import scene…");
        menu_command(ui, st, "import_report", "Import report");
    } else {
        menu_command(ui, st, "import_step", "Import STEP…");
        menu_command(ui, st, "import_iges", "Import IGES…");
        menu_command(ui, st, "import_mesh", "Import mesh solid…");
        menu_command(ui, st, "import_scene", "Import scene…");
        menu_command(ui, st, "import_scan", "Import scan reference…");
        menu_command(ui, st, "scan_workspace", "Scan workspace");
        menu_command(ui, st, "import_report", "Import report");
    }

    ui.separator();
    if st.drawing.is_active() {
        menu_command(ui, st, "drawing_save", "Save drawing");
    } else if st.assembly.is_active() {
        menu_command(ui, st, "assembly_save", "Save assembly");
        menu_command(ui, st, "assembly_save_as", "Save assembly as…");
        menu_command(ui, st, "assembly_pack_and_go", "Pack and Go…");
        menu_command(ui, st, "assembly_pack_and_go_zip", "Pack and Go to zip…");
    } else {
        menu_command(ui, st, "save", "Save");
        menu_command(ui, st, "save_as", "Save as…");
    }

    ui.separator();
    ui.label(egui::RichText::new("EXPORT").family(theme::semibold()).size(theme::text::CAPTION).color(theme::muted()));
    if st.drawing.is_active() {
        menu_command(ui, st, "drawing_export_svg", "Export drawing SVG…");
        menu_command(ui, st, "drawing_export_pdf", "Export drawing PDF…");
        menu_command(ui, st, "drawing_export_dxf", "Export drawing DXF…");
    } else if st.assembly.is_active() {
        menu_command(ui, st, "assembly_robot_export", "Robot export…");
        menu_command(ui, st, "assembly_export_step", "Export STEP AP242…");
        menu_command(ui, st, "assembly_export_glb", "Export for Blender…");
        menu_command(ui, st, "assembly_export_urdf", "Export URDF…");
        menu_command(ui, st, "assembly_export_usd", "Export USD…");
        menu_command(ui, st, "export_render", "Export picture or video…");
    } else {
        menu_command(ui, st, "export_step", "Export STEP AP242…");
        menu_command(ui, st, "export_stl", "Export STL…");
        menu_command(ui, st, "export_3mf", "Export 3MF…");
        menu_command(ui, st, "export_iges", "Export IGES 5.3…");
        menu_command(ui, st, "export_obj", "Export OBJ…");
        menu_command(ui, st, "export_render", "Export picture or video…");
        if crate::sheet_metal::tools::is_sheet_metal(&st.doc) {
            menu_command(ui, st, "export_flat_dxf", "Export flat pattern DXF…");
        }
        menu_command(ui, st, "manufacturing_package", "Export drawing and files…");
    }

    ui.separator();
    if ui.button("Design properties…").clicked() {
        st.show_design_properties = true;
        ui.close();
    }
    menu_command(ui, st, "file_locations", "File locations…");
    if ui.button("Customize app bar…").clicked() {
        st.show_customize_bar = true;
        ui.close();
    }
    menu_command(ui, st, "shortcuts", "Keyboard shortcuts…");

    #[cfg(target_arch = "wasm32")]
    if crate::journal_browser::has_offers() && ui.button("Crash report journals…").clicked() {
        st.push(AppAction::ShowRecovery);
        ui.close();
    }
    if st.recovery.as_ref().is_some_and(|r| !r.offers.is_empty() || !r.journals.is_empty())
        && ui.button("Recover documents…").clicked()
    {
        st.push(AppAction::ShowRecovery);
        ui.close();
    }

    ui.separator();
    // Prominently highlighted Preferences entry (17.png & step_208 model)
    if let Some(prefs_cmd) = commands::get("settings").filter(|c| (c.shown)(st)) {
        let shortcut = st.shortcuts.shortcut_text("settings").unwrap_or_default();
        let frame = egui::Frame::new()
            .fill(theme::accent_soft())
            .stroke(Stroke::new(1.0, theme::accent().gamma_multiply(0.55)))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::symmetric(6, 3));
        frame.show(ui, |ui| {
            let btn =
                egui::Button::new(egui::RichText::new("Preferences…").family(theme::semibold()).color(theme::ink()))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .shortcut_text(shortcut);
            if ui.add_sized(vec2(ui.available_width(), 22.0), btn).clicked() {
                st.run_command(prefs_cmd);
                ui.close();
            }
        });
    }

    menu_command(ui, st, "give_feedback", "Give feedback…");
    menu_command(ui, st, "about", "About SolidDraft");
    menu_command(ui, st, "quit", "Quit");
}

const TAB_GAP: f32 = 3.0;
const NARROWEST_TAB: f32 = 96.0;
/// How narrow a tab with a longer name gets.
const TIGHT_TAB: f32 = 124.0;
const NEW_TAB: f32 = 26.0;

/// The width no tab goes over, so that tabs as wide as `wanted` fit in `room`: the widest give way
/// first, and none gets narrower than [`TIGHT_TAB`] for it.
fn widest_tab(mut wanted: Vec<f32>, room: f32) -> f32 {
    wanted.sort_by(f32::total_cmp);
    let (count, mut left) = (wanted.len(), room);
    for (at, width) in wanted.into_iter().enumerate() {
        let share = left / (count - at) as f32;
        if width > share {
            return share.max(TIGHT_TAB);
        }
        left -= width;
    }
    f32::INFINITY
}

fn document_tabs(ui: &mut egui::Ui, state: &mut AppState) {
    let tabs = tabs::list(state);
    let room = ui.available_width() - NEW_TAB - TAB_GAP;
    let wanted: Vec<f32> = tabs.iter().map(|tab| tab_width(ui, tab, &tab.title)).collect();
    let widest = widest_tab(wanted.clone(), room - TAB_GAP * tabs.len() as f32);
    let front = tabs.iter().find(|tab| tab.in_front).map(|tab| tab.id);
    // The tab that has come to the front is scrolled to, once.
    let (memory, now) = (egui::Id::new("document_tab_in_front"), (front, tabs.len(), room as i32));
    let moved = ui.data_mut(|data| data.get_temp_mut_or_default::<Option<_>>(memory).replace(now)) != Some(now);
    // The wheel goes along the tabs, which is the only way there is.
    ui.style_mut().always_scroll_the_only_direction = true;
    let strip = egui::ScrollArea::horizontal()
        .id_salt("document_tabs")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .max_width(room);
    strip.show(ui, |ui| {
        ui.horizontal_centered(|ui| {
            for (at, (tab, wanted)) in tabs.iter().zip(wanted).enumerate() {
                let tight = wanted > widest;
                let width = if tight { tab_width(ui, tab, bare(tab)).min(widest) } else { wanted };
                let (click, rect) = tab_pill(ui, at, tab, width, tight);
                if tab.in_front && moved {
                    ui.scroll_to_rect(rect, None);
                }
                match click {
                    TabClick::Select => state.push(AppAction::ShowTab(tab.id)),
                    TabClick::Close => state.push(AppAction::CloseTab(tab.id)),
                    TabClick::None => {}
                }
            }
        });
    });
}

/// The `+` after the tabs, which opens a new or existing part, assembly or drawing.
fn new_tab_button(ui: &mut egui::Ui, state: &mut AppState) {
    let (plus_rect, plus_resp) = ui.allocate_exact_size(vec2(NEW_TAB, 26.0), Sense::click());
    plus_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "New tab"));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control("New tab", plus_rect);
    if plus_resp.hovered() {
        ui.painter().rect(
            plus_rect,
            CornerRadius::same(theme::RADIUS),
            theme::hover(),
            Stroke::new(1.0, theme::line_strong()),
            StrokeKind::Inside,
        );
    }
    icons::paint(
        ui.painter(),
        Icon::Plus,
        Rect::from_center_size(plus_rect.center(), vec2(13.0, 13.0)),
        if plus_resp.hovered() { theme::ink() } else { theme::muted() },
    );
    let plus_resp = plus_resp.on_hover_text("Open a new or existing part, assembly or drawing");
    let mut new_part_tab = false;
    egui::Popup::menu(&plus_resp)
        .align(RectAlign::BOTTOM_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(210.0);
            ui.label(
                egui::RichText::new("OPEN IN NEW TAB")
                    .family(theme::semibold())
                    .size(theme::text::CAPTION)
                    .color(theme::muted()),
            );
            ui.add_space(2.0);
            let new_part = ui.button("New part (.dwprt)");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("New part (.dwprt)", new_part.rect);
            if new_part.clicked() {
                new_part_tab = true;
                ui.close();
            }
            let new_assembly = ui.button("New assembly (.dwasm)");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("New assembly (.dwasm)", new_assembly.rect);
            if new_assembly.clicked() {
                if let Some(cmd) = commands::get("new_assembly") {
                    state.run_command(cmd);
                }
                ui.close();
            }
            let new_drawing = ui.button("New drawing (.dwdrw)");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("New drawing (.dwdrw)", new_drawing.rect);
            if new_drawing.clicked() {
                state.push(AppAction::NewDrawing);
                ui.close();
            }
            ui.separator();
            if ui.button("Open existing file…").clicked() {
                if let Some(cmd) = commands::get("open") {
                    state.run_command(cmd);
                }
                ui.close();
            }
        });

    if new_part_tab {
        state.push(AppAction::NewPartTab);
    }
}

enum TabClick {
    None,
    Select,
    Close,
}

fn tab_font(active: bool) -> egui::FontId {
    if active { theme::font_semibold(theme::text::LABEL) } else { theme::font_medium(theme::text::LABEL) }
}

fn dot_space(tab: &tabs::Listed) -> f32 {
    if tab.marked { 12.0 } else { 0.0 }
}

/// The room of a tab beside its title: the icon and the close button.
const TAB_SIDES: f32 = 50.0;

/// The title of a tab without its extension.
fn bare(tab: &tabs::Listed) -> &str {
    tab.title.rsplit_once('.').map_or(&tab.title, |(name, _)| name)
}

/// How wide a tab is that shows the whole of `name`.
fn tab_width(ui: &egui::Ui, tab: &tabs::Listed, name: &str) -> f32 {
    let title = ui.painter().layout_no_wrap(name.to_owned(), tab_font(tab.in_front), theme::ink());
    (title.size().x.ceil() + TAB_SIDES + dot_space(tab)).clamp(NARROWEST_TAB, 210.0)
}

/// One document tab and where it is. `slot` keeps the ids of two tabs with the same file name apart. A
/// `tight` one goes without the extension, which its icon says too.
fn tab_pill(ui: &mut egui::Ui, slot: usize, tab: &tabs::Listed, width: f32, tight: bool) -> (TabClick, Rect) {
    let (title, dirty, active) = (tab.title.as_str(), tab.marked, tab.in_front);
    let icon = match tab.kind {
        DocKind::Assembly => Icon::Assembly,
        DocKind::Drawing => Icon::Sheet,
        _ => Icon::Extrude,
    };
    let ink = if active { theme::ink() } else { theme::muted() };
    let dot_space = dot_space(tab);
    let name = if tight { bare(tab) } else { title };
    let mut words = egui::text::LayoutJob::simple_singleline(name.to_owned(), tab_font(active), ink);
    words.wrap = egui::text::TextWrapping::truncate_at_width(width - TAB_SIDES - dot_space + 0.5);
    let galley = ui.painter().layout_job(words);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());

    let close_rect = Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), vec2(16.0, 16.0));
    let main_rect = Rect::from_min_max(rect.min, pos2(close_rect.left() - 2.0, rect.bottom()));

    let main_resp = ui.interact(main_rect, ui.id().with(("doc_tab", slot)), Sense::click());
    main_resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, title));

    let close_resp = ui.interact(close_rect, ui.id().with(("doc_tab_close", slot)), Sense::click());
    close_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Close {title}")));
    let main_resp = if tight || galley.elided { main_resp.on_hover_text(title) } else { main_resp };
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::show_control(format!("Tab {title}"), main_rect);
        crate::web::show_control(format!("Close {title}"), close_rect);
    }

    let hovered = main_resp.hovered() || close_resp.hovered();
    let (fill, stroke) = if active {
        (theme::panel(), Stroke::new(1.0, theme::line()))
    } else if hovered {
        (theme::hover(), Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, Stroke::NONE)
    };
    ui.painter().rect(rect, CornerRadius::same(theme::RADIUS), fill, stroke, StrokeKind::Inside);

    let icon_color = if active { theme::accent() } else { theme::muted() };
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(13.0, 13.0)),
        icon_color,
    );

    ui.painter().galley(pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0), galley, ink);

    if dirty {
        ui.painter().circle_filled(pos2(close_rect.left() - 6.0, rect.center().y), 3.0, theme::accent());
    }

    if close_resp.hovered() {
        ui.painter().rect_filled(close_rect, CornerRadius::same(4), theme::hover());
    }
    icons::paint(
        ui.painter(),
        Icon::Close,
        close_rect.shrink(3.5),
        if close_resp.hovered() { theme::ink() } else { theme::muted().gamma_multiply(0.75) },
    );

    let click = if close_resp.clicked() {
        TabClick::Close
    } else if main_resp.clicked() {
        TabClick::Select
    } else {
        TabClick::None
    };
    (click, rect)
}

/// Dialogs launched from the single `File` menu (`Design Properties…` and `Customize App Bar…`).
pub fn dialogs(ctx: &egui::Context, state: &mut AppState) {
    if state.show_design_properties {
        let mut open = true;
        crate::look::dim_page(ctx);
        egui::Window::new("Design properties")
            .in_middle(ctx)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("design_props_grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                    ui.label(egui::RichText::new("Document").color(theme::muted()));
                    ui.label(egui::RichText::new(&state.doc.name).family(theme::semibold()));
                    ui.end_row();

                    ui.label(egui::RichText::new("Path").color(theme::muted()));
                    let path = state
                        .doc
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "Not saved yet".to_owned());
                    ui.label(path);
                    ui.end_row();

                    ui.label(egui::RichText::new("Units").color(theme::muted()));
                    ui.label(format!("{} ({})", state.display_unit.name(), state.display_unit.short()));
                    ui.end_row();

                    ui.label(egui::RichText::new("Material").color(theme::muted()));
                    let mat = state.doc.material().map_or("Unassigned", |m| m.name.as_str());
                    ui.label(mat);
                    ui.end_row();

                    ui.label(egui::RichText::new("Features").color(theme::muted()));
                    ui.label(format!("{}", state.doc.features.len()));
                    ui.end_row();

                    ui.label(egui::RichText::new("Geometry engine").color(theme::muted()));
                    ui.label(state.doc.backend_name());
                    ui.end_row();
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Assign material…").clicked() {
                        state.push(AppAction::ShowMaterial);
                    }
                    if ui.button("Open Values").clicked() {
                        state.show_pane(crate::panels::Pane::Values);
                    }
                });
            });
        state.show_design_properties = open;
    }

    if state.show_customize_bar {
        let mut open = true;
        crate::look::dim_page(ctx);
        egui::Window::new("Customize app bar")
            .in_middle(ctx)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Pinned quick tools on the bottom command bar. Drag any ribbon tool onto the bar to pin it.",
                    )
                    .color(theme::muted()),
                );
                ui.add_space(8.0);
                let tools = state.command_line.settings.tools.clone();
                let mut remove = None;
                for id in &tools {
                    let label = commands::get(id).map_or(id.as_str(), |c| c.label);
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Remove").clicked() {
                                remove = Some(id.clone());
                            }
                        });
                    });
                }
                if let Some(id) = remove {
                    state.command_line.settings.remove(&id);
                }
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Reset bar tools").clicked() {
                        state.command_line.settings.tools = crate::command_line::BarSettings::default().tools;
                    }
                    if ui.button("Reset panel layout").clicked() {
                        state.push(AppAction::ResetLayout);
                    }
                });
            });
        state.show_customize_bar = open;
    }
}
