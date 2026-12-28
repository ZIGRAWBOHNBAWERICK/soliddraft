//! Robot export in the app: what the model is, what its checks find, and the collision
//! shape of each part, before writing URDF, MJCF, SDF or OpenUSD. The model and the files
//! are `soliddraft_scene::export`'s.

use std::path::{Path, PathBuf};

use soliddraft_assembly::{CollisionShape, KernelSource};
use soliddraft_document::ContentHash;
use soliddraft_scene::export::{self, Articulation, Format, Level, Quantity, Weigh, collision};

use crate::assembly_report::measure_body;
use crate::behind::{self, Again, Over, Shown};
use crate::state::{AppState, NoteKind};

/// A value's cell, by its link or joint and what it is.
type CellId = (String, Quantity);

/// The open robot export window.
pub struct Dialog {
    format: Format,
    /// The cell being typed in and what it holds so far.
    typing: Option<(CellId, String)>,
    /// The assembly revision the model was built from, and the model or why there is none.
    model: Option<(ContentHash, Result<Articulation, String>)>,
}

impl Default for Dialog {
    fn default() -> Self {
        Dialog { format: Format::Urdf, model: None, typing: None }
    }
}

/// A refusal's words as the user reads them. The names of parts, links and mates stay as
/// they are.
fn words(text: &str) -> String {
    crate::geometry_message::for_user(text)
}

fn weigh<R>(f: impl FnOnce(&Weigh) -> R) -> R {
    let source = KernelSource::new(crate::startup::kernel());
    f(&Weigh { source: &source, measure: &measure_body })
}

fn readable(mut a: Articulation) -> Articulation {
    for why in a.checks.iter_mut().filter_map(|f| f.why.as_mut()) {
        *why = words(why);
    }
    a
}

/// The open assembly as links and joints, checked, without writing anything.
pub(crate) fn model(state: &mut AppState) -> Result<Articulation, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    weigh(|w| export::articulate(&mut s.doc, w)).map(readable).map_err(|e| words(&e))
}

/// Exports the open assembly to `path`, writing every file. In the browser the files
/// download, several as one zip named after `path`.
pub(crate) fn write(state: &mut AppState, path: &Path, over: &Over) -> Result<(Articulation, Vec<PathBuf>), String> {
    behind::recorded(state, (Shown::Assembly, path, Again::Robot), over, |state| {
        let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
        let (articulation, files) = weigh(|w| export::export_files(&mut s.doc, path, w)).map_err(|e| words(&e))?;
        let paths: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).collect();
        over.allows(paths.iter().map(PathBuf::as_path))?;
        crate::platform::write_export(path, files)?;
        Ok(((readable(articulation), paths.clone()), paths))
    })
}

/// Asks for a file and writes the open assembly there in `format`, saying what was
/// written and what was not carried.
pub(crate) fn export_to_file(state: &mut AppState, format: Format) {
    let Some(s) = state.assembly.session.as_ref() else { return };
    let ext = format.extension();
    let name = format!("{}.{ext}", s.doc.name());
    let title = format!("Export {}", format.words());
    let Some(path) = crate::platform::save_path(&title, format.words(), ext, &name) else { return };
    export_to(state, &path, &Over::named());
}

/// Writes the open assembly to `path`, in the format its ending names, and says what came of it.
pub(crate) fn export_to(state: &mut AppState, path: &Path, over: &Over) {
    match write(state, path, over) {
        Ok((a, files)) => {
            let moving = a.joints.iter().chain(&a.loops).filter(|j| j.kind != soliddraft_scene::JointKind::Fixed);
            let mut said = format!(
                "Exported {} links and {} moving joints in {} files",
                a.links.len(),
                moving.count(),
                files.len()
            );
            for line in a.checks.iter().map(export::Finding::line).chain(a.notes.iter().cloned()) {
                said += " · ";
                said += &line;
            }
            let plain = a.checks.is_empty() && a.notes.is_empty();
            state.note(said, if plain { NoteKind::Ok } else { NoteKind::Info });
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Reads an edited URDF or MJCF file back into the assembly's simulator values.
pub(crate) fn read_values(state: &mut AppState, name: &str, bytes: &[u8]) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    let read = std::str::from_utf8(bytes)
        .map_err(|_| format!("{name} is not a text file"))
        .and_then(|text| weigh(|w| export::read_values_from(&mut s.doc, Path::new(name), text, w)));
    match read {
        Ok(read) => {
            let mut said = read.words();
            for note in &read.notes {
                said += " · ";
                said += note;
            }
            let plain = read.notes.is_empty();
            state.note(said, if plain { NoteKind::Ok } else { NoteKind::Info });
        }
        Err(e) => state.note(words(&e), NoteKind::Error),
    }
}

/// Sets one value of a link or joint as the window's cell gives it, one undo step.
pub(crate) fn set_value(state: &mut AppState, a: &Articulation, id: &str, which: Quantity, text: &str) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    let value = match text.trim() {
        "" => Ok(None),
        t => match soliddraft_model::typed_number(t, soliddraft_model::params::Unit::Number) {
            Ok(v) if v >= 0.0 => Ok(Some(v)),
            _ => Err(format!("{t} is not a number of zero or more")),
        },
    };
    let done = value.and_then(|v| export::set_values(&mut s.doc, a, id, &[(which, v)]));
    if let Err(e) = done {
        state.note(words(&e), NoteKind::Error);
    }
}

/// Chooses a part's collision shape, one undo step.
pub(crate) fn choose(state: &mut AppState, path: &soliddraft_assembly::OccurrencePath, shape: Option<CollisionShape>) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    if let Err(e) = s.doc.set_collision_shape(path, shape) {
        state.note(e.to_string(), NoteKind::Error);
    }
}

fn choice_words(shape: Option<CollisionShape>) -> String {
    match shape {
        None => "Automatic".into(),
        Some(shape) => {
            let w = collision::words(shape);
            format!("{}{}", w[..1].to_uppercase(), &w[1..])
        }
    }
}

/// What the window's controls ask for, applied once the model is no longer borrowed.
enum Ask {
    Shape(soliddraft_assembly::OccurrencePath, Option<CollisionShape>),
    Export(Format),
    /// A cell's text: the link or joint, the value and what was typed.
    Value(CellId, String),
    Read,
    #[cfg(not(target_arch = "wasm32"))]
    Live(bool),
}

/// One value's text box. What is typed is asked for once the box is left.
fn cell(
    ui: &mut egui::Ui,
    typing: &mut Option<(CellId, String)>,
    id: CellId,
    value: Option<f64>,
    label: String,
    asks: &mut Vec<Ask>,
) {
    let stored = value.map(|v| v.to_string()).unwrap_or_default();
    let mut text = match typing {
        Some((at, text)) if *at == id => text.clone(),
        _ => stored.clone(),
    };
    let response = ui.add(crate::look::outlined(egui::TextEdit::singleline(&mut text).desired_width(56.0)));
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(true, stored.as_str(), text.as_str(), "");
        info.label = Some(label.clone());
        info
    });
    if response.lost_focus() {
        *typing = None;
        // Escape leaves the box without taking what was typed.
        if text != stored && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            asks.push(Ask::Value(id, text));
        }
    } else if response.has_focus() {
        *typing = Some((id, text));
    }
}

/// The simulator values of the joints that move and of each link's surface.
fn values_ui(ui: &mut egui::Ui, a: &Articulation, typing: &mut Option<(CellId, String)>, asks: &mut Vec<Ask>) {
    ui.strong("Simulator values");
    ui.label("N and N·m, m/s and rad/s. An empty box leaves the value to the simulator.");
    let moving = || a.joints.iter().chain(&a.loops).filter(|j| j.motion != export::JointMotion::Fixed);
    if moving().next().is_some() {
        egui::Grid::new("robot export joint values").num_columns(5).striped(true).show(ui, |ui| {
            for heading in ["Joint", "Effort", "Speed", "Damping", "Friction"] {
                ui.weak(heading);
            }
            ui.end_row();
            for joint in moving() {
                ui.label(&joint.name);
                for which in Quantity::ALL {
                    let label = format!("{} of {}", which.name(), joint.name);
                    cell(ui, typing, (joint.id.clone(), which), joint.values.get(which), label, asks);
                }
                ui.end_row();
            }
        });
    }
    egui::Grid::new("robot export link values").num_columns(2).striped(true).show(ui, |ui| {
        for heading in ["Link", "Surface friction"] {
            ui.weak(heading);
        }
        ui.end_row();
        for link in a.links.iter().skip(1) {
            ui.label(&link.name);
            let label = format!("friction of {}", link.name);
            let value = link.values.friction.first().copied();
            cell(ui, typing, (link.id.clone(), Quantity::Friction), value, label, asks);
            ui.end_row();
        }
    });
}

fn model_ui(
    ui: &mut egui::Ui,
    a: &Articulation,
    format: Format,
    typing: &mut Option<(CellId, String)>,
    asks: &mut Vec<Ask>,
) {
    ui.strong("Checks");
    if a.checks.is_empty() {
        ui.label("No problems found.");
    }
    for finding in &a.checks {
        let colour = match finding.level {
            Level::Error => ui.visuals().error_fg_color,
            Level::Warning => ui.visuals().warn_fg_color,
        };
        crate::look::result(ui, colour, finding.line(), egui::Sense::hover());
    }
    let left_out = export::format_notes(a, format);
    if !a.notes.is_empty() || !left_out.is_empty() {
        ui.add_space(8.0);
        ui.strong(format!("In the {} file", format.words()));
        for note in a.notes.iter().chain(&left_out) {
            ui.label(note);
        }
    }
    ui.add_space(8.0);
    ui.strong("Links and collision shapes");
    ui.label(a.reach_words());
    egui::Grid::new("robot export collision").num_columns(4).striped(true).show(ui, |ui| {
        for heading in ["Link", "Part", "Collision shape", "In the file"] {
            ui.weak(heading);
        }
        ui.end_row();
        for link in &a.links {
            for part in &link.parts {
                ui.label(&link.name);
                ui.label(&part.name);
                let chosen = part.collision.chosen;
                let label = format!("Collision shape of {}", part.name);
                let combo = egui::ComboBox::from_id_salt(("robot collision", part.path.to_string()))
                    .selected_text(choice_words(chosen))
                    .show_ui(ui, |ui| {
                        for (_, shape) in collision::NAMES {
                            if ui.selectable_label(shape == chosen, choice_words(shape)).clicked() && shape != chosen {
                                asks.push(Ask::Shape(part.path.clone(), shape));
                            }
                        }
                    });
                combo
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, label.as_str()));
                let used = collision::words(part.collision.used);
                ui.label(match part.collision.shapes.len() {
                    0 | 1 => used.to_owned(),
                    n => format!("{used} of {n}"),
                });
                ui.end_row();
            }
        }
    });
    ui.add_space(8.0);
    ui.strong("Joints");
    for (joint, closes) in a.joints.iter().map(|j| (j, false)).chain(a.loops.iter().map(|j| (j, true))) {
        let closing = if closes { " (closes a loop)" } else { "" };
        ui.label(format!(
            "{}: {} from {} to {}{closing}",
            joint.name,
            joint.motion.words(),
            a.links[joint.parent].name,
            a.links[joint.child].name
        ));
    }
    ui.add_space(8.0);
    values_ui(ui, a, typing, asks);
}

/// The window, while it is open.
pub(crate) fn show(ctx: &egui::Context, state: &mut AppState) {
    let Some(mut dialog) = state.robot_export.take() else { return };
    let Some(revision) = state.assembly.session.as_ref().map(|s| s.doc.revision()) else { return };
    if dialog.model.as_ref().is_none_or(|(at, _)| *at != revision) {
        let built = model(state);
        dialog.model = Some((revision, built));
    }
    let mut open = true;
    let mut asks = Vec::new();
    let behind = behind::notice(state, Shown::Assembly);
    let mut update = None;
    crate::look::dim_page(ctx);
    let window = egui::Window::new("Robot export")
        .open(&mut open)
        .collapsible(false)
        .default_width(560.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center());
    window.show(ctx, |ui| {
        update = behind::banner::inline(ui, behind.as_ref());
        ui.horizontal(|ui| {
            ui.label("Format");
            for format in Format::ALL {
                crate::look::choice(ui, &mut dialog.format, format, format.words());
            }
        });
        ui.separator();
        let built = dialog.model.as_ref().map(|(_, m)| m);
        let typing = &mut dialog.typing;
        egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| match built {
            Some(Ok(a)) => model_ui(ui, a, dialog.format, typing, &mut asks),
            Some(Err(why)) => {
                crate::look::error(ui, why);
            }
            None => {}
        });
        ui.separator();
        ui.horizontal(|ui| {
            let ready = matches!(built, Some(Ok(_)));
            if ui.add_enabled(ready, egui::Button::new("Export…")).clicked() {
                asks.push(Ask::Export(dialog.format));
            }
            let read = ui.add_enabled(ready, egui::Button::new("Read values…"));
            if read.on_hover_text("Read simulator values back from an edited URDF or MJCF file").clicked() {
                asks.push(Ask::Read);
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        {
            let address = state.live_link.as_ref().map(|l| l.address());
            let mut on = address.is_some();
            let toggle = crate::look::tick(ui, &mut on, "Live link");
            if toggle.on_hover_text("Let a simulator on this computer move the joints shown").changed() {
                asks.push(Ask::Live(on));
            }
            if let Some(address) = address {
                ui.label(format!("Listening on {address}, on this computer only"));
            }
        }
    });
    if let Some(update) = update {
        state.push(update);
    }
    for ask in asks {
        match ask {
            Ask::Shape(path, shape) => choose(state, &path, shape),
            Ask::Export(format) => export_to_file(state, format),
            Ask::Value((id, which), text) => {
                if let Some((_, Ok(a))) = &dialog.model {
                    set_value(state, a, &id, which, &text);
                }
            }
            Ask::Read => match crate::platform::open_robot_file() {
                Some(Ok((name, bytes))) => read_values(state, &name, &bytes),
                Some(Err(e)) => state.note(e, NoteKind::Error),
                None => {}
            },
            #[cfg(not(target_arch = "wasm32"))]
            Ask::Live(on) => {
                let ctx = ctx.clone();
                let wake: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || ctx.request_repaint());
                if let Err(e) = state.set_live_link(on, Some(wake)) {
                    state.note(e, NoteKind::Error);
                }
            }
        }
    }
    if open {
        state.robot_export = Some(dialog);
    }
}
