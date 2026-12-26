//! The Interference panel: which parts, interference or a clearance, and the results of the
//! last check, pair by pair. It runs the same check as the MCP tools.

use crate::behind::{Shown, banner};
use crate::interference::tools::length;
use crate::interference::verdict::{self, plural};
use crate::state::{AppState, NoteKind};
use crate::theme;
use soliddraft_assembly::{
    CheckReport, CheckRequest, CheckScope, ClearanceOutcome, HoleAlignmentReport, HoleAlignmentRequest, HoleOutcome,
    OccurrencePath, Outcome,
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
    /// Runs the check the panel describes.
    Check,
    /// Selects a result's two parts.
    Show(OccurrencePath, OccurrencePath),
}

pub fn apply(state: &mut AppState, action: InterferenceAction) {
    match action {
        InterferenceAction::Toggle => {
            let d = &mut state.assembly.interference;
            d.open = !d.open;
            if d.open {
                state.assembly.mate.open = false;
                state.assembly.configure.open = false;
            }

            state.options_details = d.open;
        }
        InterferenceAction::Check => {
            if let Err(why) = check(state) {
                state.assembly.interference.error = Some(why.clone());
                state.note(why, NoteKind::Error);
            }
        }
        InterferenceAction::Show(a, b) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            s.selected = Some(a.clone());
            s.chosen = vec![a, b];
        }
    }
}

/// Runs the check the panel describes and keeps its report.
pub(crate) fn check(state: &mut AppState) -> Result<(), String> {
    state.assembly.interference.error = None;
    if state.assembly.interference.mode == Mode::HoleAlignment {
        return check_holes(state);
    }
    let d = &state.assembly.interference;
    let clearance = match d.mode {
        Mode::Interference | Mode::HoleAlignment => None,
        Mode::Clearance => Some(length(&d.clearance)?),
    };
    let (chosen_only, include_hidden) = (d.chosen_only, d.include_hidden);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let scope = if chosen_only { CheckScope::Occurrences(s.chosen.clone()) } else { CheckScope::Assembly };
    let request = CheckRequest { scope, clearance, include_hidden, ..CheckRequest::default() };
    let revision = s.doc.revision();
    let report = s.doc.check_interference(&request).map_err(|e| e.to_string())?;
    let said = verdict::of_check(&report);
    state.assembly.interference.report = Some((report, revision));
    state.note(said.text, said.kind);
    Ok(())
}

fn colour(outcome: Outcome, clearance: Option<ClearanceOutcome>) -> egui::Color32 {
    match (clearance, outcome) {
        (_, Outcome::Interferes) | (Some(ClearanceOutcome::Below), _) => theme::error(),
        (Some(ClearanceOutcome::Met), _) | (None, Outcome::Clear) => theme::ok(),
        _ => theme::warn(),
    }
}

/// The panel. Nothing shows while it is closed.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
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
        ui.add(egui::TextEdit::singleline(&mut d.clearance).hint_text("Clearance, such as 0.5 mm"))
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Clearance"));
    }
    if d.mode == Mode::HoleAlignment {
        ui.add(egui::TextEdit::singleline(&mut d.max_deviation).hint_text("Maximum deviation, such as 0.5 mm"))
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Maximum deviation"));
    }
    ui.checkbox(&mut d.include_hidden, "Include hidden parts");
    if ui.button("Check").clicked() {
        actions.push(InterferenceAction::Check);
    }
    if d.mode == Mode::HoleAlignment {
        ui.label("Exact internal cylinder axes at pinned revisions. Checks parallel axes within the maximum deviation, not diameter or fit.");
    } else {
        ui.label(
            egui::RichText::new("Exact geometry and mesh bounds at each part's pinned revision.").color(theme::muted()),
        );
    }
    if let Some(e) = &d.error {
        ui.colored_label(theme::error(), e);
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
        ui.colored_label(said.colour(), said.text);
        if report.pairs > 0 {
            let text = format!("Mesh chord bound {} mm where used", report.chord_mm);
            ui.label(egui::RichText::new(text).color(theme::muted()));
        }
        for part in &report.skipped {
            ui.colored_label(theme::error(), format!("Left out {}: {}", part.label, part.message));
        }
        if report.results.is_empty() && report.complete {
            ui.label(all_clear(report));
        }
        for r in &report.results {
            let words = match r.clearance {
                Some(c) => c.words(),
                None => r.outcome.words(),
            };
            let head = ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{words}: {} and {}", r.a_label, r.b_label))
                        .color(colour(r.outcome, r.clearance)),
                )
                .sense(egui::Sense::click()),
            );
            if head.clicked() {
                actions.push(InterferenceAction::Show(r.a.clone(), r.b.clone()));
            }
            for refused in &r.exact_refused {
                ui.colored_label(theme::warn(), &refused.message);
            }
            ui.label(egui::RichText::new(&r.why).color(theme::muted()));
            if let Some(depth) = r.depth_mm {
                ui.label(format!("Depth: {:.4} to {:.4} mm", depth.lo, depth.hi.unwrap_or(depth.lo)));
            }
            if let Some(v) = r.overlap_mm3 {
                ui.label(format!("Overlap volume: {} to {} mm³", v.lo, v.hi));
            }
            if let Some(hi) = r.distance.hi {
                ui.label(format!("Distance: {} to {} mm", r.distance.lo, hi));
            }
            if let Some(faces) = &r.contact_faces
                && (!faces.a.is_empty() || !faces.b.is_empty())
            {
                ui.label(format!("Contact faces on {}: {}", r.a_label, faces.a.join(", ")));
                ui.label(format!("Contact faces on {}: {}", r.b_label, faces.b.join(", ")));
            }
            if let Some(f) = r.faces.first() {
                ui.label(egui::RichText::new(format!("Nearest faces: {} and {}", f.a, f.b)).color(theme::muted()));
            }
        }
        for why in &report.refused {
            let text = why.split_once(": ").map_or(*why, |(_, t)| t);
            ui.label(egui::RichText::new(format!("Not reported: {text}")).color(theme::muted()));
        }
    }
    for a in actions {
        apply(state, a);
    }
    if let Some(update) = update {
        state.push(update);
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

fn check_holes(state: &mut AppState) -> Result<(), String> {
    let d = &state.assembly.interference;
    let max_deviation_mm = length(&d.max_deviation)?;
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let scope = if d.chosen_only { CheckScope::Occurrences(s.chosen.clone()) } else { CheckScope::Assembly };
    let request = HoleAlignmentRequest { scope, include_hidden: d.include_hidden, max_deviation_mm };
    let revision = s.doc.revision();
    let report = s.doc.check_hole_alignment(&request).map_err(|e| e.to_string())?;
    let said = verdict::of_holes(&report);
    state.note(said.text, said.kind);
    state.assembly.interference.hole_report = Some((report, revision));
    Ok(())
}

fn show_holes(ui: &mut egui::Ui, report: &HoleAlignmentReport, actions: &mut Vec<InterferenceAction>) {
    let said = verdict::of_holes(report);
    ui.colored_label(said.colour(), said.text);
    ui.label(format!(
        "{} parts inspected, {} bore axes, {} nonparallel pairs, {} beyond the maximum",
        report.parts,
        report.holes.len(),
        report.nonparallel,
        report.beyond
    ));
    for part in &report.skipped {
        ui.colored_label(theme::error(), format!("Left out {}: {}", part.label, part.message));
    }
    if !report.complete {
        ui.colored_label(theme::warn(), "The parts left out may have other holes");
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
