//! Robot export in the app: what the model is, what its checks find, and the collision
//! shape of each part, before writing URDF, MJCF, SDF or OpenUSD. The model and the files
//! are `soliddraft_scene::export`'s.

use std::path::{Path, PathBuf};

use soliddraft_assembly::{CollisionShape, KernelSource};
use soliddraft_document::ContentHash;
use soliddraft_scene::export::{self, Articulation, Format, Level, Weigh, collision};

use crate::assembly_report::measure_body;
use crate::state::{AppState, NoteKind};

/// The open robot export window.
pub struct Dialog {
    format: Format,
    /// The assembly revision the model was built from, and the model or why there is none.
    model: Option<(ContentHash, Result<Articulation, String>)>,
}

impl Default for Dialog {
    fn default() -> Self {
        Dialog { format: Format::Urdf, model: None }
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
pub(crate) fn write(state: &mut AppState, path: &Path) -> Result<(Articulation, Vec<PathBuf>), String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let (articulation, files) = weigh(|w| export::export_files(&mut s.doc, path, w)).map_err(|e| words(&e))?;
    let paths: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).collect();
    crate::platform::write_export(path, files)?;
    Ok((readable(articulation), paths))
}

/// Asks for a file and writes the open assembly there in `format`, saying what was
/// written and what was not carried.
pub(crate) fn export_to_file(state: &mut AppState, format: Format) {
    let Some(s) = state.assembly.session.as_ref() else { return };
    let ext = format.extension();
    let name = format!("{}.{ext}", s.doc.assembly().name);
    let title = format!("Export {}", format.words());
    let Some(path) = crate::platform::save_path(&title, format.words(), ext, &name) else { return };
    match write(state, &path) {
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
}

fn model_ui(ui: &mut egui::Ui, a: &Articulation, format: Format, asks: &mut Vec<Ask>) {
    ui.strong("Checks");
    if a.checks.is_empty() {
        ui.label("No problems found.");
    }
    for finding in &a.checks {
        let colour = match finding.level {
            Level::Error => ui.visuals().error_fg_color,
            Level::Warning => ui.visuals().warn_fg_color,
        };
        ui.colored_label(colour, finding.line());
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
    let window = egui::Window::new("Robot export")
        .open(&mut open)
        .collapsible(false)
        .default_width(560.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center());
    window.show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label("Format");
            for format in Format::ALL {
                ui.radio_value(&mut dialog.format, format, format.words());
            }
        });
        ui.separator();
        let built = dialog.model.as_ref().map(|(_, m)| m);
        egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| match built {
            Some(Ok(a)) => model_ui(ui, a, dialog.format, &mut asks),
            Some(Err(why)) => {
                ui.colored_label(ui.visuals().error_fg_color, why);
            }
            None => {}
        });
        ui.separator();
        if ui.add_enabled(matches!(built, Some(Ok(_))), egui::Button::new("Export…")).clicked() {
            asks.push(Ask::Export(dialog.format));
        }
    });
    for ask in asks {
        match ask {
            Ask::Shape(path, shape) => choose(state, &path, shape),
            Ask::Export(format) => export_to_file(state, format),
        }
    }
    if open {
        state.robot_export = Some(dialog);
    }
}
