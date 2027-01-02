//! The import report: every imported file of the part, what it opened as and why.
//!
//! It shows only when asked for, from File > Import report or from the status bar's note
//! after an import that did not open as an exact solid, or a scene import that left
//! something out. It never shows while the tree is browsed. With an imported assembly
//! open, it lists what that scene import left out.

use crate::windows::Place;
use soliddraft_kernel_api::{BodyKind, ImportFormat};
use soliddraft_model::import_record::ImportNote;
use soliddraft_model::{AppearanceTarget, RepairReason};

use crate::document::{Document, FeatureId, FeatureKind, FeatureStatus, Selection, model_id};
use crate::state::{AppAction, AppState, NoteKind};

/// What an imported file opened as, from best to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// It is known exactly.
    Exact,
    /// It closed after stated repairs, each with its bound.
    Repaired,
    /// Closed material known only within local tolerances.
    Close,
    /// Open faces with no volume or mass.
    Surface,
    /// It did not open.
    Refused,
    /// It is suppressed, rolled back or not built yet, so it has no reliable tier.
    NotEvaluated,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Exact => "Solid",
            Tier::Repaired => "Solid, repaired",
            Tier::Close => "Solid, not exact",
            Tier::Surface => "Surface body",
            Tier::Refused => "Refused",
            Tier::NotEvaluated => "Not evaluated",
        }
    }
}

/// A file the importer refused this session. It has no feature, so the report keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub file: String,
    pub format: ImportFormat,
    pub reason: String,
}

/// Records a file the importer refused, keeps it for the report and says why.
pub fn refused(state: &mut AppState, path: &std::path::Path, format: ImportFormat, reason: String) {
    let file = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    keep_refusal(state, file, format, reason.clone());
    state.note(reason, NoteKind::Error);
}

/// Keeps `file`'s latest refusal for the report.
pub fn keep_refusal(state: &mut AppState, file: String, format: ImportFormat, reason: String) {
    state.import_refusals.retain(|r| r.file != file || r.format != format);
    state.import_refusals.push(Refusal { file, format, reason });
}

/// One row of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub file: String,
    pub format: ImportFormat,
    pub tier: Tier,
    /// Why it opened as it did, in words.
    pub why: String,
    /// The import feature, absent for a refused file.
    pub feature: Option<FeatureId>,
}

/// The report's rows: each import of `doc` in tree order, then each refused file.
pub fn rows(doc: &Document, refused: &[Refusal]) -> Vec<Row> {
    let mut rows: Vec<Row> = doc
        .features
        .iter()
        .filter_map(|f| match &f.kind {
            FeatureKind::ImportStep(import) => Some(row(doc, f.id, import.source_name.clone(), import.format)),
            _ => None,
        })
        .collect();
    rows.extend(refused.iter().map(|r| Row {
        file: r.file.clone(),
        format: r.format,
        tier: Tier::Refused,
        why: r.reason.clone(),
        feature: None,
    }));
    rows
}

/// The row of import feature `id`.
pub fn row(doc: &Document, id: FeatureId, file: String, format: ImportFormat) -> Row {
    let (tier, mut why) = opened_as(doc, id);
    if let Some((_, note)) = doc.model().import_notes().into_iter().find(|(import, _)| *import == model_id(id)) {
        why = format!("{why} {}", note.message);
    }
    if let Some(missing) = undrawn(doc, id) {
        why = format!("{} {missing}", sentence(&why));
    }
    Row { file, format, tier, why, feature: Some(id) }
}

fn sentence(text: &str) -> String {
    if text.ends_with('.') { text.to_owned() } else { format!("{text}.") }
}

/// The faces of import feature `id` that its picture leaves out, in words.
pub fn undrawn(doc: &Document, id: FeatureId) -> Option<String> {
    let body = doc.feature(id)?.body?;
    let missing = doc.kernel().undrawn_faces(body).ok()?;
    let named = |empty: bool| -> Vec<String> {
        let faces = missing.iter().filter(|face| face.empty == empty);
        // A face the body could not take has no name here.
        faces.map(|face| doc.named_face(face.face).map_or("A face".into(), |face| face.label.to_string())).collect()
    };
    missing_words(&named(false), &named(true))
}

/// Faces missing from the picture and faces with nothing to draw, in words.
fn missing_words(gaps: &[String], empty: &[String]) -> Option<String> {
    let listed = |names: &[String]| match names {
        [one] => one.clone(),
        [some @ .., last] if names.len() <= 6 && !names.iter().any(|name| name == "A face") => {
            format!("{} and {last}", some.join(", "))
        }
        _ => format!("{} faces", names.len()),
    };
    let mut said = Vec::new();
    if !gaps.is_empty() {
        let is = if gaps.len() == 1 { "is" } else { "are" };
        said.push(format!("{} could not be drawn and {is} missing from the picture.", listed(gaps)));
    }
    if !empty.is_empty() {
        let has = if empty.len() == 1 { "has" } else { "have" };
        said.push(format!("{} {has} no area, so there is nothing to draw.", listed(empty)));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// What to say of a part once it is open: of its imports, which another version of the app saved
/// and whose picture misses a face, and of the colours that no longer fit a face. Also whether
/// that is a warning. The report lists every import.
pub fn read_again(doc: &Document) -> Option<(String, bool)> {
    let imports = doc.features.iter().filter(|f| matches!(f.kind, FeatureKind::ImportStep(_)));
    let gaps = imports.filter_map(|f| {
        let missing = doc.kernel().undrawn_faces(f.body?).ok()?;
        missing.iter().any(|face| !face.empty).then(|| undrawn(doc, f.id))?
    });
    let said = opening_words(gaps.collect(), doc.model().import_notes().into_iter().map(|(_, note)| note).collect());
    match (said, uncoloured(doc)) {
        (said, None) => said,
        (None, Some(colours)) => Some((colours, true)),
        (Some((said, _)), Some(colours)) => Some((format!("{said} {colours}"), true)),
    }
}

/// The colours of faces that are not on the face they were given to, nor on any other, because
/// the part can't tell which face that is.
fn uncoloured(doc: &Document) -> Option<String> {
    let model = doc.model();
    let table = model.appearance_table(model.active_configuration());
    let unsettled = table.lost.iter().filter(|lost| matches!(lost.reason, RepairReason::Mismatch { .. }));
    let faces = unsettled.filter_map(|lost| match &lost.assignment.target {
        AppearanceTarget::Face { face } => Some(&*face.label),
        _ => None,
    });
    match faces.collect::<Vec<_>>().as_slice() {
        [] => None,
        [one] => Some(format!("The colour of {one} fits no face for sure, so it is not shown. Paint the face again.")),
        more => Some(format!(
            "The colours of {} faces fit none for sure, so they are not shown. Paint them again.",
            more.len()
        )),
    }
}

/// The first missing face and the first body that came out different, since neither says
/// anything of the other, then how much more the report has. A body that came out the same
/// is told of only when there is no warning.
fn opening_words(gaps: Vec<String>, mut notes: Vec<ImportNote>) -> Option<(String, bool)> {
    // The bodies of one file say the same when they all match.
    notes.sort_by_key(|note| !note.changed);
    notes.dedup();
    let note = notes.first().filter(|note| note.changed || gaps.is_empty());
    let mut said: Vec<&str> = gaps.first().map(String::as_str).into_iter().collect();
    said.extend(note.map(|note| note.message.as_str()));
    let warns = !gaps.is_empty() || note.is_some_and(|note| note.changed);
    let more = match gaps.len() + notes.len() - said.len() {
        _ if said.is_empty() => return None,
        0 => String::new(),
        1 => " The import report has one more.".to_owned(),
        more => format!(" The import report has {more} more."),
    };
    Some((format!("{}{more}", said.join(" ")), warns))
}

/// What import feature `id` opened as, and why.
fn opened_as(doc: &Document, id: FeatureId) -> (Tier, String) {
    let unbuilt = |why: &str| (Tier::NotEvaluated, why.to_owned());
    let Some(feature) = doc.feature(id) else { return unbuilt("The import is no longer in the part.") };
    match &feature.status {
        FeatureStatus::Error(error) => return (Tier::Refused, error.clone()),
        FeatureStatus::Inactive if feature.suppressed => return unbuilt("Suppressed, so it is not built."),
        FeatureStatus::Inactive => return unbuilt("Past the rollback bar, so it is not built."),
        FeatureStatus::Pending => return unbuilt("It is still building."),
        FeatureStatus::Ok | FeatureStatus::NeedsRepair(_) | FeatureStatus::AnsweredWithinBound(_) => {}
    }
    let Some(body) = feature.body else { return unbuilt("It has no body.") };
    match doc.model().kernel().body_kind(body) {
        Err(_) => return unbuilt("Its body's kind could not be read."),
        Ok(BodyKind::Sheet) => {
            return (Tier::Surface, "The file holds open faces, not a closed solid. No volume or mass.".into());
        }
        Ok(_) => {}
    }
    if doc
        .model()
        .kernel()
        .body_accuracy(body)
        .is_ok_and(|accuracy| accuracy == soliddraft_kernel_api::BodyAccuracy::Tolerant)
    {
        return (Tier::Close, crate::document::CLOSE_WORDS.into());
    }
    let exact = (Tier::Exact, "Exact, as the file states it.".to_owned());
    let Some(record) = doc.model().import_record(model_id(id)) else { return exact };
    // A file of several solids shares one record. A repaired face names its solid, so it
    // belongs to that body.
    let solid = match &feature.kind {
        FeatureKind::ImportStep(import) => import.source_solid.as_deref(),
        _ => None,
    };
    let own = |of: &str| solid.is_none_or(|solid| solid == of);
    let faces = record.face_tolerances.iter().filter(|f| own(&f.solid)).count();
    let size = record.largest_repair_mm().map(|mm| format!(" The largest repair was about {} mm.", shown_mm(mm)));
    if faces == 0 {
        return if record.was_repaired() {
            (
                Tier::Repaired,
                format!("The file was repaired when it was opened to close the solid.{}", size.unwrap_or_default()),
            )
        } else {
            exact
        };
    }
    let faces = if faces == 1 { "1 face was".to_owned() } else { format!("{faces} faces were") };
    (
        Tier::Repaired,
        format!("{faces} moved within a stated distance of the file to close the solid.{}", size.unwrap_or_default()),
    )
}

/// A repair note in plain words, with the largest distance it moved.
pub fn repair_sentence(record: &soliddraft_kernel_api::RepairRecord) -> Option<String> {
    if !record.was_repaired() {
        return None;
    }
    let size = record.largest_repair_mm().map(|mm| format!(" The largest repair was about {} mm.", shown_mm(mm)));
    Some(format!("The file was repaired when it was opened to close the solid.{}", size.unwrap_or_default()))
}

/// A distance in millimetres, in plain decimal words.
pub fn shown_mm(mm: f64) -> String {
    let value = format!("{mm:.6}");
    let value = value.trim_end_matches('0').trim_end_matches('.');
    if value.is_empty() { "0".into() } else { value.into() }
}

/// The status bar's link asks for the report through this flag, read by [`window`].
fn requested_id() -> egui::Id {
    egui::Id::new("import report requested")
}

/// Asks for the report to open on the next frame.
pub fn request(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(requested_id(), true));
}

/// A fresh note about an import, shown whole above the status bar with its link to the
/// report: the status bar has room for only the start of it.
pub fn notice(ctx: &egui::Context, state: &AppState) {
    let Some(note) = state.note.as_ref().filter(|note| note.report) else { return };
    if note.at.elapsed() >= crate::command_line::NOTE_ON_BAR || state.import_report {
        return;
    }
    let free = crate::windows::free_view(ctx, state);
    let width = (free.width() - 16.0).clamp(120.0, 420.0);
    egui::Area::new(egui::Id::new("import notice"))
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(free.right_bottom())
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(width);
                let color = if note.kind == crate::state::NoteKind::Error {
                    crate::theme::error()
                } else {
                    ui.visuals().text_color()
                };
                ui.add(egui::Label::new(egui::RichText::new(&note.text).color(color)).wrap());
                if ui.link("Open the import report").clicked() {
                    request(ui.ctx());
                }
            });
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}

/// The file a scene import made the open assembly from, and what it left out.
fn scene_import(state: &AppState) -> Option<(String, Vec<String>)> {
    let session = state.assembly.session.as_ref().filter(|_| state.assembly.active)?;
    let record: serde_json::Value = serde_json::from_str(session.doc.assembly().import.as_deref()?).ok()?;
    let notes = record["notes"].as_array()?.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect();
    Some((record["source"]["file"].as_str()?.to_owned(), notes))
}

/// The Import report window, while it is open.
pub fn window(ctx: &egui::Context, state: &mut AppState) {
    if ctx.data_mut(|d| d.remove_temp::<bool>(requested_id())).unwrap_or(false) {
        state.import_report = true;
    }
    if !state.import_report {
        return;
    }
    let rows = rows(&state.doc, &state.import_refusals);
    let scene = scene_import(state);
    let mut open = true;
    let mut action = None;
    egui::Window::new("Import report").collapsible(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        if let Some((file, notes)) = &scene {
            ui.set_max_width(520.0);
            ui.strong(format!("{file} was imported as a scene."));
            if notes.is_empty() {
                ui.label("Nothing in the file was left out.");
                return;
            }
            ui.label("Left out or changed:");
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for note in notes {
                    ui.add(egui::Label::new(format!("• {note}")).wrap());
                }
            });
            return;
        }
        if rows.is_empty() {
            ui.label("No file has been imported into this part.");
            return;
        }
        let window_width = (ctx.content_rect().width() - 80.0).clamp(340.0, 840.0);
        let file_width = (window_width * 0.23).clamp(96.0, 190.0);
        let tier_width = 126.0;
        let action_width = 116.0;
        let why_width = (window_width - file_width - tier_width - action_width - 64.0).max(220.0);
        ui.set_min_width(window_width);
        ui.set_max_width(window_width);
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            egui::Grid::new("import report").num_columns(4).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                ui.strong("File");
                ui.strong("Opened as");
                ui.strong("Why");
                ui.label("");
                ui.end_row();
                for row in &rows {
                    ui.allocate_ui_with_layout(
                        egui::vec2(file_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let label = ui.add(egui::Label::new(&row.file).truncate());
                            label.on_hover_text(format!("{}\n{}", row.file, row.format.label()));
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(tier_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(egui::Label::new(row.tier.label()).wrap());
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(why_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(egui::Label::new(&row.why).wrap());
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(action_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            if let Some(feature) = row.feature {
                                if super::exact_command(&state.doc, feature).is_ok()
                                    && ui.button("Make exact").clicked()
                                {
                                    action = Some(AppAction::MakeExact(feature));
                                }
                                if ui.button("Show in tree").clicked() {
                                    action = Some(AppAction::Select(Some(Selection::Feature(feature))));
                                }
                                if !cfg!(target_arch = "wasm32") && ui.button("Replace file…").clicked() {
                                    action = Some(AppAction::ReplaceImport { feature, path: None });
                                }
                            }
                        },
                    );
                    ui.end_row();
                }
            });
        });
    });
    if let Some(action) = action {
        state.push(action);
    }
    state.import_report = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_faces_are_said_in_plain_words() {
        let faces = |numbers: std::ops::Range<u32>| numbers.map(|n| format!("Face {n}")).collect::<Vec<_>>();
        assert_eq!(missing_words(&[], &[]), None);
        assert_eq!(
            missing_words(&faces(8..9), &[]).unwrap(),
            "Face 8 could not be drawn and is missing from the picture."
        );
        assert_eq!(
            missing_words(&faces(1..4), &faces(5..6)).unwrap(),
            "Face 1, Face 2 and Face 3 could not be drawn and are missing from the picture. \
             Face 5 has no area, so there is nothing to draw."
        );
        assert!(missing_words(&faces(1..41), &[]).unwrap().starts_with("40 faces could not be drawn"));
    }

    /// A part with two imports, one short of a face and one that came out different, says
    /// both when it opens.
    #[test]
    fn a_missing_face_does_not_hide_a_body_that_came_out_different() {
        let note = |message: &str, changed| ImportNote { message: message.into(), changed };
        let words = |gaps: &[&str], notes: &[&ImportNote]| {
            opening_words(
                gaps.iter().map(|gap| (*gap).to_owned()).collect(),
                notes.iter().map(|note| (*note).clone()).collect(),
            )
        };
        let (same, other) = (note("Same.", false), note("Different.", true));
        let said = |text: &str, warns| Some((text.to_owned(), warns));
        assert_eq!(words(&[], &[]), None);
        assert_eq!(words(&["Gap."], &[]), said("Gap.", true));
        assert_eq!(words(&[], &[&same, &same]), said("Same.", false));
        assert_eq!(words(&["Gap."], &[&other]), said("Gap. Different.", true));
        assert_eq!(
            words(&["Gap.", "Another."], &[&same, &other]),
            said("Gap. Different. The import report has 2 more.", true)
        );
        assert_eq!(words(&["Gap."], &[&same]), said("Gap. The import report has one more.", true));
        assert_eq!(words(&[], &[&same, &other]), said("Different. The import report has one more.", true));
    }
}
