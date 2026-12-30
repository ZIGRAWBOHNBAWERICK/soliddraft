//! Context for the active tool and selection in the Edit Suite frame.

use crate::commands::{self, CommandSpec, Tab};
use crate::document::{FeatureId, FeatureStatus, Selection, fmt_mm};
use crate::feature_forms;
use crate::form_bar;
use crate::icons::Icon;
use crate::state::{AppAction, AppState, RibbonTab};
use crate::theme;
use egui::{Sense, vec2};

pub const HEIGHT: f32 = theme::clear_bench::SPACING.options_height;

/// Whether the options bar shows this frame. An idle part hides it, so the viewport has
/// the room. An assembly and a drawing always show it: it holds their options button.
pub fn is_shown(state: &AppState) -> bool {
    state.editor.is_some()
        || state.in_sketch()
        || state.dimension_edit.is_some()
        || state.doc.selection.is_some()
        || state.measure.open
        || state.assembly.is_active()
        || state.drawing.is_active()
        || state.drawing.new.is_some()
}

/// Whether the bar floats over the viewport's top edge instead of taking a row above it.
/// In a part outside a sketch the bar comes and goes with every selection and feature
/// form. A row of its own would resize the viewport each time, and the model would jump
/// under the pointer that just clicked it.
fn floats(state: &AppState) -> bool {
    !state.in_sketch() && !state.assembly.is_active() && !state.drawing.is_active() && state.drawing.new.is_none()
}

/// Closes the details sheet when the document changes between a part, a sketch, an
/// assembly and a drawing. It runs on frames that hide the bar too: otherwise the first
/// frame that shows the bar would look like such a change and close a sheet that a
/// command, such as Appearance, had just opened.
fn follow_context(ctx: &egui::Context, state: &mut AppState) {
    let context = (state.in_sketch(), state.assembly.is_active(), state.drawing.is_active());
    ctx.data_mut(|data| {
        let id = egui::Id::new("options_details_context");
        if data.get_temp::<(bool, bool, bool)>(id) != Some(context) {
            state.options_details = false;
            data.insert_temp(id, context);
        }
    });
}

fn rect_id() -> egui::Id {
    egui::Id::new("options_bar_rect")
}

/// Where the bar was drawn in the last frame, or `None` when that frame hid it.
pub fn shown_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    ctx.data(|data| data.get_temp::<Option<egui::Rect>>(rect_id())).flatten()
}

pub fn panel(root: &mut egui::Ui, state: &mut AppState) {
    state.viewport.top_inset = 0.0;
    if !is_shown(state) {
        state.form_bar.reset();
        state.form_bar.at_rest();
        follow_context(root.ctx(), state);
        // The browser checks read this to know a part is open with nothing selected.
        #[cfg(target_arch = "wasm32")]
        crate::web::show_options(serde_json::json!({ "selected": null, "details": null }));
        root.ctx().data_mut(|data| data.insert_temp(rect_id(), None::<egui::Rect>));
        return;
    }
    if floats(state) {
        let room = root.available_rect_before_wrap();
        // Drawn by `float`, over the viewport, once the viewport is laid out. The view cube
        // moves below the bar; the model stays where it is.
        state.viewport.top_inset = HEIGHT;
        let rect = egui::Rect::from_min_size(room.min, vec2(room.width(), HEIGHT));
        root.ctx().data_mut(|data| {
            data.insert_temp(rect_id(), Some(rect));
            data.insert_temp(float_id(), Some(rect));
        });
        return;
    }
    let rect = egui::Panel::top("options_bar")
        .exact_size(HEIGHT)
        .resizable(false)
        .frame(frame(state))
        .show(root, |ui| show(ui, state))
        .response
        .rect;
    root.ctx().data_mut(|data| data.insert_temp(rect_id(), Some(rect)));
}

fn margin() -> egui::Margin {
    egui::Margin::symmetric(8, 5)
}

fn frame(state: &AppState) -> egui::Frame {
    let fill = if state.editor.is_some() || state.in_sketch() || state.assembly.mate.open {
        theme::form_bg()
    } else {
        theme::ribbon()
    };
    egui::Frame::new().fill(fill).inner_margin(margin())
}

fn float_id() -> egui::Id {
    egui::Id::new("options_bar_float")
}

/// Draws the floating bar that `panel` reserved this frame, if any. Call it after the
/// viewport is laid out, so the bar is painted over the viewport and takes the pointer
/// there. It is part of the window's own layer: a separate area would spend its first
/// frame measuring itself, deaf to a click sent in the next one.
pub fn float(root: &mut egui::Ui, state: &mut AppState) {
    let reserved = root.ctx().data_mut(|data| {
        let reserved = data.get_temp::<Option<egui::Rect>>(float_id()).flatten();
        data.insert_temp(float_id(), None::<egui::Rect>);
        reserved
    });
    let Some(rect) = reserved else { return };
    let mut ui = root.new_child(
        egui::UiBuilder::new()
            .id_salt("options_bar_float")
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    ui.set_clip_rect(rect);
    // Nothing under the bar takes its clicks.
    ui.interact(rect, ui.id().with("cover"), Sense::click_and_drag());
    frame(state).show(&mut ui, |ui| {
        let inner = rect.size() - margin().sum();
        ui.set_min_size(inner);
        ui.set_max_size(inner);
        show(ui, state);
    });
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, theme::line()));
}

fn active_tool(state: &AppState) -> (Icon, String, String) {
    if let Some(sketch) = &state.sketch {
        let command = commands::all()
            .iter()
            .filter(|c| (c.active)(state))
            .find(|c| matches!(c.action_now(state), Some(AppAction::SketchTool(tool)) if tool == sketch.tool));
        if let Some(command) = command {
            let label =
                if command.id == "smart_dimension" { "Smart Dimension".into() } else { command.label_in(state) };
            return (command.icon, label, command.doc.into());
        }
        return (Icon::Sketch, sketch.tool.label().into(), "Pick entities in the sketch".into());
    }
    if let Some(editor) = &state.editor {
        let feature = |c: &&CommandSpec| c.ribbon.iter().any(|p| p.tab == Tab::Part(RibbonTab::Solid));
        let icon = commands::all().iter().find(|c| feature(c) && (c.active)(state)).map_or(Icon::Config, |c| c.icon);
        let hint = if matches!(editor.params, crate::state::EditorParams::Form(_)) {
            "Pull its points, edges and faces. Enter finishes it"
        } else {
            "Set it up in the side panel. Enter applies it, Esc cancels"
        };
        return (icon, editor.title(), hint.into());
    }
    if state.measure.open {
        return (Icon::Measure, "Measure".into(), state.measure.bar());
    }
    (Icon::Glyph("cursor"), "Select".into(), "".into())
}

/// The open feature form's main value. It takes the keyboard when the form opens and again
/// after a pick, so a size can be typed without going to its box.
fn feature_number_box(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(context) = feature_forms::context(state) else { return };
    let Some(editor) = state.editor.as_mut() else { return };
    let Some((key, caption)) = feature_forms::main_value(&editor.params) else {
        state.form_bar.at_rest();
        return;
    };
    let spec = feature_forms::form_spec(&editor.params, &context);
    let kind = spec.kind;
    let focus = state.form_bar.asks((kind, editor.target, key));
    let mut actions = Vec::new();
    crate::form_keys::tool(ui, |ui, accept| {
        ui.push_id(("main value", kind), |ui| {
            form_bar::number_box(ui, caption, focus, |ui| {
                feature_forms::render(ui, key, editor, &context, &mut actions);
            });
        });
        if accept && spec.confirm {
            actions.push(AppAction::Editor(crate::app::EditorAction::Commit));
        }
    });
    for action in actions {
        state.push(action);
    }
}

/// The number box of an open sketch: the dimension being typed, or else the tool's size.
fn sketch_number_box(ui: &mut egui::Ui, state: &mut AppState) {
    let steps = state.doc.undo_depth();
    let Some(session) = state.sketch.as_mut() else { return };
    let mut actions = Vec::new();
    if session.dim_edit.is_some() {
        crate::sketcher::dimension_box(ui, session, steps, &mut actions);
        state.form_bar.at_rest();
    } else {
        let accepted = match crate::sketch_tools::main_value(session) {
            Some((caption, name, field)) => {
                let focus = state.form_bar.asks(("sketch tool", caption, name));
                crate::form_keys::tool(ui, |ui, accept| {
                    let response = form_bar::number_box(ui, caption, focus, |ui| ui.add(field));
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
                    accept
                })
            }
            None => {
                state.form_bar.at_rest();
                false
            }
        };
        if accepted {
            crate::sketch_tools::apply_preview(session, &mut actions);
        }
    }
    for action in actions {
        state.push(action);
    }
}

fn command(ui: &mut egui::Ui, state: &mut AppState, id: &str) {
    let command = commands::get(id).expect("options bar commands are registered");
    let enabled = command.is_enabled(state);
    let selected = (command.active)(state);
    let response = ui
        .add_enabled(enabled, egui::Button::new(command.label_in(state)).min_size(vec2(0.0, 28.0)).selected(selected));
    if response.clicked() {
        state.run_command(command);
    }
    response.on_hover_text(command.tip(state));
}

fn show(ui: &mut egui::Ui, state: &mut AppState) {
    if state.assembly.is_active() && state.assembly.mate.open {
        crate::mates::panel::show_suite(ui, state);
        return;
    }
    let part = !state.assembly.is_active() && !state.drawing.is_active();
    state.form_bar.reset();
    follow_context(ui.ctx(), state);
    let mut sheet_anchor = ui.available_rect_before_wrap();
    if state.drawing.is_active()
        && !state.measure.open
        && let Some(anchor) = crate::drawing::properties_drawing::sheet_bar(ui, state)
    {
        details_sheet(ui, state, anchor);
        return;
    }
    if part && state.in_sketch() {
        ui.allocate_ui_with_layout(ui.available_size(), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let more = ui.button("Sketch options");
            sheet_anchor = more.rect;
            if more.clicked() {
                state.options_details = !state.options_details;
            }
            let (icon, label, _) = active_tool(state);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                form_bar::title(ui, icon, &label);
                sketch_number_box(ui, state);
                let Some(session) = state.sketch.as_ref() else { return };
                let mut items: Vec<_> =
                    crate::measure::guides::switches(session).into_iter().map(SketchItem::Switch).collect();
                if let Some(info) = state.doc.describe(Selection::Feature(session.feature)) {
                    let plane =
                        info.details.iter().find(|(label, _)| label == "Plane").map(|(_, value)| value.as_str());
                    let plane = format!("{} · {}", info.title, plane.unwrap_or("Sketch plane"));
                    items.insert(0, SketchItem::Plane(plane));
                }
                let of = ("sketch", session.feature);
                form_bar::fold(ui, of, &items, |ui, item, _| match item {
                    SketchItem::Plane(plane) => {
                        // A long name is shortened, and says itself whole under the pointer.
                        ui.set_max_width(ui.available_width().min(240.0));
                        ui.add(egui::Label::new(egui::RichText::new(plane).color(theme::accent())).truncate());
                    }
                    SketchItem::Switch(switch) => {
                        if let Some(session) = state.sketch.as_mut() {
                            crate::measure::guides::switch(ui, session, *switch);
                        }
                    }
                });
            });
        });
        details_sheet(ui, state, sheet_anchor);
        crate::sketch_values::popup(ui, state);
        return;
    }
    if state.assembly.is_active() || state.drawing.is_active() || state.drawing.new.is_some() {
        let woken = state.form_bar.woken();
        state.form_bar.at_rest();
        let name = if state.assembly.is_active() { "Assembly options" } else { "Drawing options" };
        let response = ui
            .horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                crate::assembly::handle::number_box(ui, state, woken);
                let response = ui.button(name);
                if state.measure.open {
                    ui.separator();
                    ui.label(egui::RichText::new("Measure").family(theme::medium()).color(theme::accent()));
                    ui.add(egui::Label::new(egui::RichText::new(state.measure.bar()).color(theme::ink())).truncate());
                }
                response
            })
            .inner;
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control(name, response.rect);
        if response.clicked() {
            state.options_details = !state.options_details;
        }
        // The sheet stays at the bar's start when a number box moves its button along.
        let start = egui::pos2(ui.max_rect().left(), response.rect.top());
        details_sheet(ui, state, egui::Rect::from_min_size(start, response.rect.size()));
        return;
    }
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (icon, label, prompt) = active_tool(state);
        form_bar::title(ui, icon, &label);
        if let Some(crate::state::EditorParams::Form(form)) = state.editor.as_mut().map(|e| &mut e.params) {
            // Enter takes the number and stays: a shape is finished by its own button.
            crate::form_keys::tool(ui, |ui, _| crate::form::number_box(ui, form));
            state.form_bar.at_rest();
        } else if state.editor.is_some() {
            feature_number_box(ui, state);
        } else {
            crate::dimension_edit::number_box(ui, state);
        }

        let mut details_at = None;
        let details = state.doc.selection.is_some() || state.measure.open;
        if details && !crate::feature_panel::active(state) {
            let response = ui.button("Details");
            sheet_anchor = response.rect;
            details_at = Some(response.rect.center());
            if response.clicked() {
                state.options_details = !state.options_details;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let selected =
                state.doc.selection.and_then(|selection| state.doc.describe(selection)).map(|info| info.title);
            let details = details_at.map(|at| serde_json::json!({ "x": at.x, "y": at.y }));
            crate::web::show_options(serde_json::json!({ "selected": selected, "details": details }));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = details_at;
        if state.in_sketch() || state.editor.is_some() || state.measure.open {
            let answered = state.measure.open && state.measure.answer().is_some();
            let ink = if answered { theme::ink() } else { theme::muted() };
            ui.add(egui::Label::new(egui::RichText::new(prompt).color(ink)).truncate());
        } else if let Some(selection) = state.doc.selection {
            selection_options(ui, state, selection);
        }
    });
    details_sheet(ui, state, sheet_anchor);
}

/// One thing of an open sketch in the bar.
#[derive(Debug, Hash)]
enum SketchItem {
    Plane(String),
    Switch(crate::measure::guides::Switch),
}

/// One thing about the selection in the bar.
#[derive(Debug, Hash)]
enum Item {
    Command(&'static str),
    /// What is selected, after the line that ends the commands.
    Title(String),
    /// A number to type over: its title, and its place among the values.
    Value(String, usize),
    /// A fact that is read, not typed.
    Fact(String, String),
}

fn selection_options(ui: &mut egui::Ui, state: &mut AppState, selection: Selection) {
    let Some(info) = state.doc.describe(selection) else {
        ui.label("Selection unavailable");
        return;
    };
    let mut items = Vec::new();
    let mut values = Vec::new();
    if matches!(selection, Selection::Edge(_) | Selection::Face(_) | Selection::Feature(_) | Selection::Body) {
        items.extend([Item::Command("fillet"), Item::Command("chamfer")]);
        if matches!(selection, Selection::Feature(_)) && crate::in_context::links::selected_sketch(state).is_some() {
            items.push(Item::Command("delink"));
        }
    }
    items.push(Item::Title(info.title));
    if matches!(selection, Selection::Edge(_) | Selection::Face(_)) {
        let facts = info.details.into_iter().filter(|(label, _)| matches!(label.as_str(), "Length" | "Area"));
        items.extend(facts.map(|(label, value)| Item::Fact(label, value)));
    }
    let named = matches!(selection, Selection::Body | Selection::Face(_) | Selection::Edge(_));
    let mut features: Vec<_> = if named {
        let contributing = state.doc.body_features();
        let end = state.doc.rollback.unwrap_or(state.doc.features.len()).min(state.doc.features.len());
        state.doc.features[..end]
            .iter()
            .filter(|f| contributing.contains(&f.id) && !f.suppressed && f.status != FeatureStatus::Inactive)
            .map(|f| f.id)
            .collect()
    } else {
        info.feature.into_iter().collect()
    };
    // What made the face or edge comes first: it is what the click was on.
    features.sort_by_key(|id| Some(*id) != info.feature);
    for id in features {
        feature_items(state, id, named, &mut items, &mut values);
    }
    form_bar::fold(ui, ("selection", format!("{selection:?}")), &items, |ui, item, in_bar| match item {
        Item::Command(id) => command(ui, state, id),
        Item::Title(title) => {
            if in_bar && matches!(items.first(), Some(Item::Command(_))) {
                ui.separator();
            }
            ui.label(egui::RichText::new(title).color(theme::muted()));
        }
        Item::Value(_, at) => crate::values_tab::shown_value(ui, state, &values[*at]),
        Item::Fact(label, value) => value_label(ui, label, value),
    });
}

/// A fact that is read, not typed: it has no box, so it does not look like a field.
fn value_label(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(4, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(label).color(theme::muted()));
            ui.label(egui::RichText::new(value).font(theme::font_medium(theme::text::LABEL)));
        });
    });
}

/// The numbers that make the feature, each to type over, and in words what those numbers do
/// not say, such as an end through everything or a draft.
fn feature_items(
    state: &mut AppState,
    id: FeatureId,
    named: bool,
    items: &mut Vec<Item>,
    values: &mut Vec<crate::values_tab::Shown>,
) {
    let Some(name) = state.doc.feature(id).map(|feature| feature.name.clone()) else { return };
    let Some(info) = state.doc.describe(Selection::Feature(id)) else { return };
    let titled = |label: &str| if named { format!("{name} · {label}") } else { label.to_owned() };
    let shown = crate::values_tab::shown_values(state, id, named);
    let fields: Vec<f64> = shown.iter().map(|shown| shown.value).collect();
    for value in shown {
        items.push(Item::Value(value.title.clone(), values.len()));
        values.push(value);
    }
    let measured = measured_dimensions(state, id);
    items.extend(measured.into_iter().map(|(label, value)| Item::Fact(titled(label), value)));
    for (label, value) in info.details {
        let words = match label.as_str() {
            "Depth" | "End" | "Angle" | "Radius" | "Distance" | "Diameter" | "Offset" => beside_fields(&value, &fields),
            "Head" => Some(value.as_str()),
            "Wall thickness" | "Layout" => fields.is_empty().then_some(value.as_str()),
            _ => None,
        };
        if let Some(words) = words {
            items.push(Item::Fact(titled(&label), words.to_owned()));
        }
    }
}

/// The sketch's reference dimensions, which are measured and not typed, in the parentheses
/// they have in the sketch.
fn measured_dimensions(state: &AppState, id: FeatureId) -> Vec<(&'static str, String)> {
    let Some(sketch) = state.doc.feature(id).and_then(|feature| feature.sketch()) else { return Vec::new() };
    let sketch = &sketch.sketch;
    let measured = sketch.constraints.iter().filter(|c| c.is_dimension() && c.is_reference());
    let said = measured.filter_map(|dimension| {
        let unit = if dimension.name() == "Angle" { "°" } else { " mm" };
        Some((dimension.name(), format!("({}{unit})", fmt_mm(dimension.display_value(sketch)?))))
    });
    said.collect()
}

/// What `text` says besides a number that has a field: "3° draft" of "20 mm · 3° draft" and
/// nothing of "20 mm", when 20 is in a field.
fn beside_fields<'t>(text: &'t str, fields: &[f64]) -> Option<&'t str> {
    let cut = [" · ", ", "].iter().filter_map(|mark| Some((text.find(mark)?, mark.len()))).min();
    let (first, rest) = cut.map_or((text, None), |(at, mark)| (&text[..at], Some(&text[at + mark..])));
    let number = first.trim_end_matches(" mm").trim_end_matches('°');
    if fields.iter().any(|field| fmt_mm(*field) == number) { rest } else { Some(text) }
}

fn details_sheet(ui: &mut egui::Ui, state: &mut AppState, anchor: egui::Rect) {
    // The feature panel shows the details while a feature is open. The sheet keeps its
    // place and comes back when the feature closes.
    if !state.options_details || crate::feature_panel::active(state) {
        return;
    }
    let screen = ui.ctx().input(|input| input.content_rect());
    let width = 380.0_f32.min(screen.width() - 16.0);
    // A sheet opened from the bar's left half drops over the side column, not over the
    // model: the bar starts at the viewport's edge, and a sheet under its button would
    // cover the part the sheet is about.
    let column = egui::PanelState::load(ui.ctx(), crate::panels::Side::Tree.panel_id())
        .filter(|_| state.tree_shown() && anchor.center().x < screen.center().x)
        .map(|panel| panel.outer_rect.left());
    let left = column
        .unwrap_or(anchor.left())
        .clamp(screen.left() + 8.0, (screen.right() - width - 8.0).max(screen.left() + 8.0));
    let id = egui::Id::new("document_options_details");
    // The sheet's first pass only measures it: egui draws it invisible and takes no click
    // in it. Run the pass again at once, so the first frame that shows the sheet also
    // takes the click on Close options. On a slow software renderer the next frame can
    // otherwise come after that click, which the sheet then never sees.
    if egui::AreaState::load(ui.ctx(), id).is_none() {
        ui.ctx().request_discard("the options sheet's first pass only measures it");
    }
    egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(egui::pos2(left, anchor.bottom() + 8.0)).show(
        ui.ctx(),
        |ui| {
            egui::Frame::new()
                .fill(theme::panel())
                .stroke(egui::Stroke::new(1.0, theme::line()))
                .corner_radius(theme::RADIUS)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    // The sheet ends above the bottom bar and the Motion panel: their controls stay
                    // in reach.
                    let top = |id| egui::PanelState::load(ui.ctx(), id).map(|panel| panel.outer_rect.top());
                    let motion = state.assembly.is_active() && state.assembly.timeline.open;
                    let motion = motion.then(|| top(crate::timeline::panel::ID.into())).flatten();
                    let floor = motion.or_else(|| top(crate::command_line::bar_id())).unwrap_or(screen.bottom());
                    // Over the side column it covers the column to there, its foot included.
                    let most = if column.is_some() { f32::INFINITY } else { 650.0 };
                    let height = (floor - anchor.bottom() - 32.0).max(120.0).min(most);
                    ui.set_height(height);
                    let top = ui.cursor().top();
                    // The sheet's one close control. The selection's own Clear X hides
                    // in here (properties_in_sheet).
                    if ui.button("Close options").clicked() {
                        state.options_details = false;
                    }
                    crate::answers::host(ui, state, crate::answers::Host::Sheet);
                    let room = (height - (ui.cursor().top() - top)).max(40.0);
                    state.properties_in_sheet = true;
                    egui::ScrollArea::vertical()
                        .id_salt("options_sheet_scroll")
                        .max_height(room)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if state.assembly.is_active() {
                                crate::assembly::properties(ui, state);
                            } else if state.drawing.new.is_some() && !state.drawing.is_active() {
                                crate::drawing::properties_drawing::new_drawing(ui, state);
                            } else if state.drawing.is_active() {
                                crate::drawing::properties_drawing::show(ui, state);
                            } else {
                                crate::properties::show(ui, state);
                            }
                        });
                    state.properties_in_sheet = false;
                });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::beside_fields;

    #[test]
    fn a_field_takes_only_its_number_out_of_the_words() {
        let fields = [20.0, 12.5];
        assert_eq!(beside_fields("20 mm", &fields), None);
        assert_eq!(beside_fields("20 mm · 3° draft out", &fields), Some("3° draft out"));
        assert_eq!(beside_fields("12.50 mm, 118° tip", &fields), Some("118° tip"));
        assert_eq!(beside_fields("through all", &fields), Some("through all"));
        assert_eq!(beside_fields("30 mm", &fields), Some("30 mm"), "a number without a field stays");
    }
}
