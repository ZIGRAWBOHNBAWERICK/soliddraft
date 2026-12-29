//! The Interference panel: which parts, interference or a clearance, and the results of the
//! last check, pair by pair. It runs the same check as the MCP tools.

use crate::behind::{Shown, banner};
use crate::interference::motion::Asker;
use crate::interference::tools::length;
use crate::interference::verdict::{self, plural};
use crate::state::{AppState, NoteKind};
use crate::theme;
use soliddraft_assembly::{
    AssemblyCheck, AssemblyChecked, CheckProgress, CheckReport, CheckRequest, CheckScope, CheckStage, ClearanceOutcome,
    HoleAlignmentReport, HoleAlignmentRequest, HoleOutcome, OccurrencePath, Outcome, PairResult,
};
use soliddraft_document::ContentHash;

/// Static interference, clearance or hole alignment check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Interference,
    Clearance,
    HoleAlignment,
}

/// The Interference panel's fields and the last report.
pub struct Draft {
    pub open: bool,
    pub mode: Mode,
    /// Only the parts chosen in the tree, rather than the whole assembly.
    pub chosen_only: bool,
    pub include_hidden: bool,
    pub clearance: String,
    pub max_deviation: String,
    /// Last hole check and its assembly revision.
    pub hole_report: Option<(HoleAlignmentReport, ContentHash)>,
    /// The last check's report, with the assembly revision it was run on.
    pub report: Option<(CheckReport, ContentHash)>,
    /// The last refusal, shown until a check runs.
    pub error: Option<String>,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: false,
            mode: Mode::Interference,
            chosen_only: false,
            include_hidden: false,
            clearance: "1 mm".into(),
            max_deviation: "1 mm".into(),
            hole_report: None,
            report: None,
            error: None,
        }
    }
}

/// What the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum InterferenceAction {
    Toggle,
    /// Runs the check the panel describes, beside the window.
    Check,
    /// Stops it.
    Cancel,
    /// Selects a result's two parts.
    Show(OccurrencePath, OccurrencePath),
}

pub fn apply(state: &mut AppState, action: InterferenceAction) {
    match action {
        InterferenceAction::Toggle => {
            let open = !(state.assembly.interference.open && state.properties_shown());
            state.assembly.close_panels();
            state.assembly.interference.open = open;
            if open {
                state.show_properties();
            } else {
                state.options_details = false;
            }
        }
        InterferenceAction::Check => {
            if let Err(why) = check(state) {
                refuse(state, why);
            }
        }
        InterferenceAction::Cancel => {
            super::beside::stop_for_user(state);
            state.note("Check cancelled", NoteKind::Info);
        }
        InterferenceAction::Show(a, b) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            s.selected = Some(a.clone());
            s.chosen = vec![a, b];
        }
    }
}

/// Starts the check the panel describes. [`take`] has its answer.
pub(crate) fn check(state: &mut AppState) -> Result<(), String> {
    let d = &state.assembly.interference;
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let scope = if d.chosen_only { CheckScope::Occurrences(s.chosen.clone()) } else { CheckScope::Assembly };
    let include_hidden = d.include_hidden;
    let pairs = |scope, clearance| {
        AssemblyCheck::Interference(CheckRequest { scope, clearance, include_hidden, ..CheckRequest::default() })
    };
    let check = match d.mode {
        Mode::Interference => pairs(scope, None),
        Mode::Clearance => pairs(scope, Some(length(&d.clearance)?)),
        Mode::HoleAlignment => {
            let max_deviation_mm = length(&d.max_deviation)?;
            AssemblyCheck::Holes(HoleAlignmentRequest { scope, include_hidden, max_deviation_mm })
        }
    };
    state.assembly.interference.error = None;
    super::beside::start(state, Asker::Panel, check)
}

/// Shows what the panel's check came to, on that revision of the assembly.
pub(super) fn take(state: &mut AppState, found: AssemblyChecked, revision: ContentHash) {
    let said = match &found {
        AssemblyChecked::Interference(Ok(report)) => verdict::of_check(report),
        AssemblyChecked::Holes(Ok(report)) => verdict::of_holes(report),
        AssemblyChecked::Interference(Err(why)) | AssemblyChecked::Holes(Err(why)) => {
            return refuse(state, why.to_string());
        }
    };
    let d = &mut state.assembly.interference;
    d.error = None;
    match found {
        AssemblyChecked::Interference(Ok(report)) => d.report = Some((report, revision)),
        AssemblyChecked::Holes(Ok(report)) => d.hole_report = Some((report, revision)),
        _ => {}
    }
    state.note(said.text, said.kind);
}

/// Says why the panel's check has no answer. The last report stays.
pub(super) fn refuse(state: &mut AppState, why: String) {
    state.assembly.interference.error = Some(why.clone());
    state.note(why, NoteKind::Error);
}

/// How far a check is, in words, and as a share of it all. Reading the parts is about half.
fn progress(at: Option<CheckProgress>) -> (String, f32) {
    let Some(CheckProgress { stage, done, of }) = at else { return ("Starting".into(), 0.0) };
    let share = done as f32 / of.max(1) as f32;
    let next = (done + 1).min(of);
    match stage {
        CheckStage::Reading => (format!("Reading part {next} of {of}"), 0.5 * share),
        CheckStage::Comparing => (format!("Comparing pair {next} of {of}"), 0.5 + 0.5 * share),
    }
}

fn colour(outcome: Outcome, clearance: Option<ClearanceOutcome>) -> egui::Color32 {
    match (clearance, outcome) {
        (_, Outcome::Interferes) | (Some(ClearanceOutcome::Below), _) => theme::error(),
        (Some(ClearanceOutcome::Met), _) | (None, Outcome::Clear | Outcome::Touching) => theme::ok(),
        _ => theme::warn(),
    }
}

/// The panel. Nothing shows while it is closed.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        if !state.assembly.interference.open {
            return;
        }
        let mut actions = Vec::new();
        let shown = match state.assembly.interference.mode {
            Mode::HoleAlignment => Shown::Holes,
            _ => Shown::Interference,
        };
        let behind = crate::behind::notice(state, shown);
        let mut update = None;
        let Some(s) = state.assembly.session.as_ref() else { return };
        let chosen = s.chosen.len();
        let running = state.assembly.checks.runs().then(|| progress(s.doc.check_progress()));
        let waits = state.assembly.checks.waits(Asker::Panel);
        let d = &mut state.assembly.interference;
        ui.add_space(8.0);
        theme::section_label(ui, "Interference");
        // Wrapping can move a hovered choice to another row before the click releases.
        ui.vertical(|ui| {
            ui.selectable_value(&mut d.mode, Mode::Interference, "Detect interference");
            ui.selectable_value(&mut d.mode, Mode::Clearance, "Check clearance");
            ui.selectable_value(&mut d.mode, Mode::HoleAlignment, "Hole alignment");
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut d.chosen_only, false, "Whole assembly");
            ui.selectable_value(&mut d.chosen_only, true, format!("Chosen parts ({chosen})"));
        });
        if d.mode == Mode::Clearance {
            ui.add(crate::look::outlined(
                egui::TextEdit::singleline(&mut d.clearance).hint_text("Clearance, such as 0.5 mm"),
            ))
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Clearance"));
        }
        if d.mode == Mode::HoleAlignment {
            ui.add(crate::look::outlined(
                egui::TextEdit::singleline(&mut d.max_deviation).hint_text("Maximum deviation, such as 0.5 mm"),
            ))
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Maximum deviation"));
        }
        crate::look::tick(ui, &mut d.include_hidden, "Include hidden parts");
        if !waits && (ui.button("Check").clicked() || accept) {
            actions.push(InterferenceAction::Check);
        }
        // The assistant or another program may have asked for it: it can be stopped here all the same.
        if let Some((words, share)) = running {
            ui.add(egui::ProgressBar::new(share).desired_height(8.0).fill(theme::accent()));
            ui.label(egui::RichText::new(words).color(theme::muted()));
            if ui.button("Cancel check").clicked() {
                actions.push(InterferenceAction::Cancel);
            }
        }
        if d.mode == Mode::HoleAlignment {
            ui.label("Compares the axes of holes that run the same way, within the maximum deviation. It does not compare diameters or fits.");
        } else {
            ui.label(egui::RichText::new("Compares the parts as this assembly shows them.").color(theme::muted()));
        }
        if let Some(e) = &d.error {
            crate::look::error(ui, e);
        }
        if d.mode == Mode::HoleAlignment {
            if let Some((report, _)) = &d.hole_report {
                theme::section_label(ui, "Hole results");
                update = banner::inline(ui, behind.as_ref());
                show_holes(ui, report, &mut actions);
            }
        } else if let Some((report, _)) = &d.report {
            ui.add_space(6.0);
            theme::section_label(ui, "Results");
            update = banner::inline(ui, behind.as_ref());
            let said = verdict::of_check(report);
            crate::look::result(ui, said.colour(), said.text, egui::Sense::hover());
            let about = report.parts.iter().filter(|part| part.about).count();
            if about > 0 {
                let (are, them) = if about == 1 { ("is", "it") } else { ("are", "them") };
                let of = plural(report.parts.len(), "part", "parts");
                ui.label(format!("{about} of {of} {are} not exact. Lines with {them} say “about”."));
            }
            for part in &report.skipped {
                crate::look::error(ui, format!("Left out {}: {}", part.label, part.message));
            }
            if report.results.is_empty() && report.complete {
                ui.label(all_clear(report));
            }
            for r in &report.results {
                let tint = colour(r.outcome, r.clearance);
                if crate::look::result(ui, tint, r.why.as_str(), egui::Sense::click()).clicked() {
                    actions.push(InterferenceAction::Show(r.a.clone(), r.b.clone()));
                }
                if r.outcome == Outcome::Touching
                    && let Some((a, b)) = touching_faces(r)
                {
                    ui.label(egui::RichText::new(format!("At {a} and {b}")).color(theme::muted()));
                }
                if r.by_tolerance {
                    let text = "They are not exactly on each other. Up to 0.000001 mm counts as touching.";
                    ui.label(egui::RichText::new(text).color(theme::muted()));
                }
            }
        }
        for a in actions {
            apply(state, a);
        }
        if let Some(update) = update {
            state.push(update);
        }
    });
}

/// The faces two parts touch at, when one of each is known.
fn touching_faces(pair: &PairResult) -> Option<(&str, &str)> {
    if let Some(contact) = pair.contact.first() {
        return Some((&contact.a, &contact.b));
    }
    match pair.contact_faces.as_ref().map(|faces| (&faces.a[..], &faces.b[..])) {
        Some(([a], [b])) => Some((a, b)),
        _ => None,
    }
}

/// What an empty result list means when every part was compared.
fn all_clear(report: &CheckReport) -> String {
    let pairs = plural(report.pairs, "pair", "pairs");
    match report.clearance_mm {
        Some(_) => format!("{pairs} compared, all meeting the clearance"),
        None => format!("No interference: {pairs} compared, all clear"),
    }
}

fn show_holes(ui: &mut egui::Ui, report: &HoleAlignmentReport, actions: &mut Vec<InterferenceAction>) {
    let said = verdict::of_holes(report);
    crate::look::result(ui, said.colour(), said.text, egui::Sense::hover());
    ui.label(format!(
        "{} parts inspected, {} bore axes, {} nonparallel pairs, {} beyond the maximum",
        report.parts,
        report.holes.len(),
        report.nonparallel,
        report.beyond
    ));
    for part in &report.skipped {
        crate::look::error(ui, format!("Left out {}: {}", part.label, part.message));
    }
    if !report.complete {
        crate::look::warning(ui, "The parts left out may have other holes");
    }
    if report.results.is_empty() {
        ui.label("No parallel bore-axis pairs found within the maximum deviation in the parts inspected");
    }
    for pair in &report.results {
        let (a, b) = (&report.holes[pair.a], &report.holes[pair.b]);
        let words = if pair.outcome == HoleOutcome::Aligned { "Aligned holes" } else { "Misaligned holes" };
        let color = if pair.outcome == HoleOutcome::Aligned { theme::ok() } else { theme::warn() };
        let row = ui.add(
            egui::Label::new(egui::RichText::new(format!("{words}: {} and {}", a.label, b.label)).color(color))
                .sense(egui::Sense::click()),
        );
        if row.clicked() {
            actions.push(InterferenceAction::Show(a.path.clone(), b.path.clone()));
        }
        ui.label(format!(
            "{} and {}. Deviation approximately {} mm; exact square {} mm²",
            a.face, b.face, pair.deviation_mm, pair.deviation_squared
        ));
    }
}
