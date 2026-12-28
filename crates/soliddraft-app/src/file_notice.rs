//! The one small notice about a file just opened: parts that are not exact, a part that came in
//! as surfaces, something left out, a file that is missing. It is said once for a file, it
//! covers nothing that has to be answered, and everything works while it stands. OK puts it
//! away, and it does not come back for that file.

use crate::state::AppState;
use crate::theme;
use egui::{Align2, vec2};
use soliddraft_document::{ContentHash, DocumentId};

/// How many files are remembered as told about, the newest.
const REMEMBERED: usize = 500;
/// The most things left out it names; the import report has them all.
const NAMED: usize = 3;

/// What is worth a word in a file that was opened.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Remarks {
    /// Its distinct parts.
    pub parts: usize,
    /// The parts that are not exact.
    pub inexact: Vec<String>,
    /// The parts that came in as surfaces.
    pub surfaces: Vec<String>,
    /// What was left out or came in incomplete, each a sentence without its stop.
    pub problems: Vec<String>,
    /// The files the assembly places that could not be found.
    pub missing: Vec<String>,
}

fn listed(names: &[String]) -> String {
    let more = names.len().saturating_sub(NAMED);
    let shown = names[..names.len() - more].join(", ");
    if more == 0 { shown } else { format!("{shown} and {more} more") }
}

impl Remarks {
    /// The notice's lines; none when there is nothing to say.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match (self.inexact.len(), self.parts) {
            (0, _) => {}
            (_, 0 | 1) => {
                lines.push(
                    "This part is close, not exact. You can work on it as usual; sizes on it read “about”.".into(),
                );
            }
            (n, parts) => {
                let which = if n == parts { format!("All {parts}") } else { format!("{n} of {parts}") };
                let are = if n == 1 { "is" } else { "are" };
                lines.push(format!(
                    "{which} parts {are} close, not exact. You can work on them as usual; sizes on them read \
                     “about”."
                ));
            }
        }
        match self.surfaces.as_slice() {
            [] => {}
            [one] => lines.push(format!("{one} came in as surfaces, not as a solid.")),
            many => lines.push(format!("{} came in as surfaces, not as solids.", listed(many))),
        }
        let more = self.problems.len().saturating_sub(NAMED);
        lines.extend(self.problems[..self.problems.len() - more].iter().map(|p| format!("{p}.")));
        if more > 0 {
            lines.push(format!("{more} more in File, Import report."));
        }
        match self.missing.as_slice() {
            [] => {}
            [one] => lines.push(format!("The file {one} was not found. The assembly shows its saved copy.")),
            many => lines.push(format!(
                "{} files were not found: {}. The assembly shows their saved copies.",
                many.len(),
                listed(many)
            )),
        }
        lines
    }
}

/// The notice on screen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileNotice {
    /// The document it is about: it shows with that document only.
    document: DocumentId,
    file: String,
    lines: Vec<String>,
}

/// Says what `remarks` has to say of `file`, opened as `document`, unless it was said before.
/// `key` knows the file again, whatever it is called.
pub(crate) fn offer(state: &mut AppState, key: &ContentHash, document: DocumentId, file: &str, remarks: &Remarks) {
    let lines = remarks.lines();
    state.file_notice = None;
    let mut told = crate::settings::files_told();
    if lines.is_empty() || told.iter().any(|k| k == key.as_str()) {
        return;
    }
    told.push(key.as_str().to_owned());
    let old = told.len().saturating_sub(REMEMBERED);
    told.drain(..old);
    // Where nothing can be kept, it is said again next time.
    let _ = crate::settings::save_files_told(&told);
    state.file_notice = Some(FileNotice { document, file: file.to_owned(), lines });
}

/// The document on screen and where its view is.
fn shown(state: &AppState) -> Option<(DocumentId, egui::Rect)> {
    if state.drawing.is_active() || state.start.is_some() {
        return None;
    }
    match state.assembly.session.as_ref().filter(|_| state.assembly.is_active()) {
        Some(s) => Some((s.doc.id(), s.viewport.rect)),
        None => Some((state.doc.model().id(), state.viewport.rect)),
    }
}

/// Says that files an opened assembly places were not found, once its files are looked up.
fn look_for_missing(state: &mut AppState) {
    if !state.assembly.look_for_missing {
        return;
    }
    let Some(s) = state.assembly.session.as_ref().filter(|s| !s.doc.is_loading()) else { return };
    let missing = s.doc.store().iter().filter(|(_, d)| d.freshness == soliddraft_assembly::Freshness::Missing);
    let mut missing: Vec<String> = missing.map(|(_, d)| d.label.clone()).collect();
    missing.sort();
    missing.dedup();
    let id = s.doc.id();
    let file = s.doc.path().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    let file = file.unwrap_or_else(|| s.doc.name().to_owned());
    state.assembly.look_for_missing = false;
    if !missing.is_empty() {
        let key = ContentHash::of_bytes(format!("{id}:{}", missing.join("/")).as_bytes());
        offer(state, &key, id, &file, &Remarks { missing, ..Remarks::default() });
    }
}

pub(crate) fn show(ctx: &egui::Context, state: &mut AppState) {
    look_for_missing(state);
    let Some(notice) = &state.file_notice else { return };
    let Some((_, view)) = shown(state).filter(|(id, _)| *id == notice.document) else { return };
    let width = (view.width() - 40.0).clamp(200.0, 380.0);
    let area = egui::Area::new(egui::Id::new("file notice"))
        .order(egui::Order::Middle)
        .pivot(Align2::LEFT_TOP)
        .fixed_pos(view.left_top() + vec2(12.0, 12.0));
    let ok = area
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(width - 48.0);
                            ui.label(egui::RichText::new(&notice.file).font(theme::font_semibold(theme::text::LABEL)));
                            for line in &notice.lines {
                                ui.label(
                                    egui::RichText::new(line)
                                        .font(theme::font_medium(theme::text::LABEL))
                                        .color(theme::muted()),
                                );
                            }
                        });
                        let button = ui.button("OK");
                        #[cfg(target_arch = "wasm32")]
                        crate::web::show_control("OK file notice", button.rect);
                        button.clicked()
                    })
                    .inner
                })
                .inner
        })
        .inner;
    if ok {
        state.file_notice = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_about_in_a_line_for_each_thing_and_a_clean_one_not_at_all() {
        assert!(Remarks { parts: 5, ..Remarks::default() }.lines().is_empty());
        let names = |n: usize| (1..=n).map(|i| format!("p{i}")).collect::<Vec<_>>();
        let all = Remarks { parts: 5, inexact: names(2), surfaces: names(1), problems: names(5), missing: names(4) };
        let lines = all.lines();
        assert_eq!(lines.len(), 7, "{lines:#?}");
        assert!(lines[0].starts_with("2 of 5 parts are close, not exact."));
        assert_eq!(lines[5], "2 more in File, Import report.");
        assert!(lines[6].contains("p1, p2, p3 and 1 more"));
    }
}
