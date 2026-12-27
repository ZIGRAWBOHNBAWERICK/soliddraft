//! The report panel in the property area: the assembly's mass properties, or its bill of
//! materials.

use super::{COLUMNS, OVERLAPS, Report, ReportAction, apply, bill};
use crate::behind::{Shown, banner};
use crate::measure::mass::{estimate, estimate_within};
use crate::state::AppState;
use crate::theme;
use soliddraft_assembly::{BomView, MassReport, NamedPart};

/// The panel. Nothing shows while it is closed.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(report) = state.assembly.report.open else { return };
    let Some(revision) = state.assembly.session.as_ref().map(|s| s.doc.revision()) else { return };
    let mut actions = Vec::new();
    let mut update = None;
    let shown = if report == Report::Mass { Shown::Mass } else { Shown::Bill };
    let behind = crate::behind::notice(state, shown);
    ui.add_space(8.0);
    match report {
        Report::Mass => {
            theme::section_label(ui, "Mass properties");
            match &state.assembly.report.mass {
                Some((mass, _)) => {
                    update = banner::inline(ui, behind.as_ref());
                    show_mass(ui, mass);
                }
                None => {
                    ui.label("Not measured");
                }
            }
            if ui.button("Measure again").clicked() {
                actions.push(ReportAction::Measure);
            }
        }
        Report::Bom => {
            theme::section_label(ui, "Bill of materials");
            update = banner::inline(ui, behind.as_ref());
            let view = state.assembly.report.view;
            ui.horizontal_wrapped(|ui| {
                for choice in BomView::ALL {
                    if ui.selectable_label(view == choice, choice.label()).clicked() {
                        actions.push(ReportAction::View(choice));
                    }
                }
            });
            // Read once for each revision and view: it opens the parts' files.
            let stale = state.assembly.report.bill.as_ref().is_none_or(|(b, at)| *at != revision || b.view != view);
            if stale {
                state.assembly.report.bill = bill(state, view).ok().map(|b| (b, revision));
            }
            if let Some((bom, _)) = &state.assembly.report.bill {
                egui::ScrollArea::horizontal().id_salt("assembly_bom_rows").show(ui, |ui| {
                    egui::Grid::new("assembly_bom").striped(true).show(ui, |ui| {
                        // The file name is in the part's hover text; the panel is narrow.
                        let shown = [0, 1, 2, 4];
                        for i in shown {
                            ui.strong(COLUMNS[i]);
                        }
                        ui.end_row();
                        for line in &bom.lines {
                            ui.label(&line.item);
                            ui.label(&line.part_number);
                            ui.label(&line.name).on_hover_text(&line.file);
                            ui.label(line.quantity.to_string());
                            ui.end_row();
                        }
                    });
                });
                if bom.lines.is_empty() {
                    ui.label("Nothing to list");
                }
                for note in &bom.notes {
                    crate::look::warning(ui, note);
                }
            }
            if ui.button("Export CSV…").clicked() {
                actions.push(ReportAction::ExportCsv);
            }
        }
    }
    for action in actions {
        apply(state, action);
    }
    if let Some(update) = update {
        state.push(update);
    }
}

fn show_mass(ui: &mut egui::Ui, report: &MassReport) {
    ui.label(format!("{} part{} counted", report.parts, if report.parts == 1 { "" } else { "s" }));
    match &report.mass {
        Some(mass) => {
            ui.label(format!("Mass: {:.6} kg{}", mass.mass_kg, estimate_within(mass.estimate)));
        }
        None => {
            ui.label(if report.parts == 0 { "Mass: nothing measured" } else { "Mass: unknown" });
        }
    }
    ui.label(format!("Volume: {:.6} mm³{}", report.volume_mm3, estimate_within(report.estimate)));
    if let Some(mass) = &report.mass {
        let estimate = estimate(mass.estimate);
        // Rounding noise reads as zero, never as "-0.000000" or 4e-16.
        let [x, y, z] = mass.centre_mm.map(|v| settled(v, 1.0));
        ui.label(format!("Centre of mass: ({x:.6}, {y:.6}, {z:.6}) mm{estimate}"));
        match mass.inertia_kg_mm2 {
            Some(tensor) => {
                ui.label(format!("Inertia about centre of mass (kg·mm²){estimate}"));
                let largest = tensor.iter().flatten().fold(0.0f64, |a, v| a.max(v.abs()));
                for row in tensor {
                    let [x, y, z] = row.map(|v| settled(v, largest));
                    ui.monospace(format!("{x:>12.5e} {y:>12.5e} {z:>12.5e}"));
                }
            }
            None => {
                ui.label("Inertia about centre of mass: unavailable");
            }
        }
    }
    ui.label(egui::RichText::new("In the assembly's axes and origin.").color(theme::muted()));
    ui.label(egui::RichText::new(OVERLAPS).color(theme::muted()));
    let lists: [(&str, egui::Color32, &[NamedPart]); 4] = [
        ("Left out", theme::error(), &report.left_out),
        ("Unknown mass", theme::error(), &report.unknown_mass),
        ("No inertia", theme::warn(), &report.no_inertia),
        ("Estimate", theme::warn(), &report.approximate),
    ];
    for (what, colour, parts) in lists {
        for part in parts {
            crate::look::result(ui, colour, format!("{what}: {}: {}", part.name, part.why), egui::Sense::hover());
        }
    }
}

/// `value`, or zero when it is only rounding beside numbers of size `scale`.
fn settled(value: f64, scale: f64) -> f64 {
    if value.abs() <= 1e-12 * scale.max(1.0) { 0.0 } else { value }
}
