//! Measure in the property panel: the answer again, Track this, and the tracked rows.

use super::answer::What;
use super::session::Pick;
use crate::{
    document::{Command, Selection},
    state::AppState,
    theme,
};
use serde_json::Value;
use soliddraft_kernel_api::PairQuantity;
use soliddraft_model::tracked::Source;

/// Failing checks use the application's error colour.
pub fn row_color(state: &str) -> egui::Color32 {
    if state == "fail" { theme::error() } else { theme::ink() }
}

fn number(value: &Value, unit: &Value) -> String {
    match value.as_f64() {
        Some(n) => format!("{} {}", crate::document::fmt_mm(n), unit.as_str().unwrap_or("")),
        None => "No measurement".into(),
    }
}

/// What the picks ask for as a tracked row. Tracking needs a name that finds the source
/// again after a rebuild; measuring does not.
fn request(state: &AppState) -> Result<Source, String> {
    let part = |pick: &Pick| match pick {
        Pick::Part { selection, midpoint, .. } => Some((*selection, *midpoint)),
        _ => None,
    };
    let doc = &state.doc;
    match &state.measure.picks.iter().filter_map(part).collect::<Vec<_>>()[..] {
        [(s @ (Selection::Edge(_) | Selection::Face(_)), _)] => super::source(doc, *s),
        [(a, true), (b, true)] => super::pair(doc, *a, *b, PairQuantity::PointDistance),
        [(a, false), (b, false)] => {
            let angle = state.measure.track_angle;
            super::pair(doc, *a, *b, if angle { PairQuantity::DirectionAngle } else { PairQuantity::MinimumDistance })
        }
        _ => Err("Track this takes faces and edges, or two midpoints".into()),
    }
}

fn track(state: &mut AppState) {
    let name = if state.measure.name.trim().is_empty() {
        let mut n = 1;
        let values = super::values(&state.doc);
        while values.as_array().is_some_and(|rows| rows.iter().any(|r| r["name"] == format!("measure_{n}"))) {
            n += 1;
        }
        format!("measure_{n}")
    } else {
        state.measure.name.trim().into()
    };
    let check = (!state.measure.check.trim().is_empty()).then(|| state.measure.check.trim().into());
    let result = request(state).and_then(|source| state.doc.apply(Command::Track { name, source, check }));
    state.measure.error = result.err();
}

/// What follows a number that is an estimate, in the word every other readout uses.
fn certainty_words(certainty: &Value) -> &str {
    if certainty == "approximate" { "estimate" } else { "" }
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    if state.measure.open {
        theme::section_label(ui, "Measure");
        let titles: Vec<_> = state.measure.things().map(|(thing, _)| thing.title.clone()).collect();
        if let [from, to] = &titles[..] {
            ui.label(format!("From: {from}"));
            ui.label(format!("To: {to}"));
        }
        match state.measure.answer.clone() {
            Some(Ok(answer)) => {
                let along = state.measure.shows_along();
                for line in answer.lines.iter().chain(answer.along.iter().filter(|_| along)) {
                    ui.label(format!("{}: {}", line.label, line.value));
                }
                if let Some(note) = answer.note(along) {
                    ui.label(egui::RichText::new(note).color(theme::muted()));
                }
                if answer.lines.iter().any(|line| line.what == What::Angle) {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut state.measure.track_angle, false, "Track the distance");
                        ui.selectable_value(&mut state.measure.track_angle, true, "Track the angle");
                    });
                }
                ui.add(crate::look::outlined(
                    egui::TextEdit::singleline(&mut state.measure.name).hint_text("Value name"),
                ))
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Tracked value name"));
                ui.add(crate::look::outlined(
                    egui::TextEdit::singleline(&mut state.measure.check).hint_text("Optional check, e.g. < 12 mm"),
                ))
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Measurement check"));
                if ui.button("Track this").clicked() {
                    track(state);
                }
            }
            Some(Err(why)) => {
                crate::look::error(ui, why);
            }
            None => {
                ui.label(state.measure.bar());
            }
        }
        if let Some(error) = &state.measure.error {
            crate::look::error(ui, crate::geometry_message::for_user(error));
        }
        ui.separator();
    }
    for row in super::values(&state.doc).as_array().into_iter().flatten().filter(|r| r.get("tracked").is_some()) {
        let tracked = &row["tracked"];
        let check = tracked["check"]["state"].as_str().unwrap_or("");
        let words = format!("{}: {}", row["name"].as_str().unwrap_or(""), number(&row["value"], &row["unit"]));
        crate::look::result(ui, row_color(check), words, egui::Sense::hover());
        ui.label(tracked["source"].as_str().unwrap_or(""));
        if tracked["state"] == "stale" {
            ui.label(format!("Stale: {}", tracked["reason"].as_str().unwrap_or("the part is still building")));
        } else {
            let words = certainty_words(&tracked["certainty"]);
            if !words.is_empty() {
                ui.label(words);
            }
        }
        if !check.is_empty() {
            crate::look::result(ui, row_color(check), format!("Check: {check}"), egui::Sense::hover());
        }
        ui.separator();
    }
}
