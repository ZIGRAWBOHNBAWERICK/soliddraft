//! Manufacturing information on the part: datums, dimensions with limits, geometric
//! tolerances, surface finishes and the part's notes. What an item is and how it follows
//! its faces is `soliddraft-model`'s (see `docs/manufacturing-information.md`); this
//! module holds the commands, the tools, and what reading a STEP file's information into
//! the part reports.

pub(crate) mod assistant;
pub mod overlay;
pub mod panel;
pub(crate) mod registry;
pub(crate) mod tools;
pub mod views;

use soliddraft_kernel_api::ImportFormat;
use soliddraft_model::FeatureKind;
use soliddraft_model::pmi::PmiImport;

use crate::document::{Document, FeatureId};

/// Puts the manufacturing information of the STEP file the features `added` were just
/// imported from on their faces, as [`soliddraft_model::Document::adopt_step_pmi`] does.
pub(crate) fn after_import(doc: &mut Document, added: &[FeatureId]) {
    doc.adopt_step_pmi(added);
}

/// The name of the STEP file the part was imported from, when it has one.
pub fn imported_step(doc: &Document) -> Option<String> {
    doc.model().features().iter().find_map(|feature| match &feature.kind {
        FeatureKind::ImportStep(import) if import.format == ImportFormat::Step => Some(import.source_name.clone()),
        _ => None,
    })
}

/// What updating the imported file wrote, in a sentence for the panel and the status
/// line.
pub fn update_summary(update: &soliddraft_model::pmi::StepUpdate, written: &std::path::Path) -> String {
    let changes: Vec<String> = update
        .changes
        .iter()
        .map(|change| format!("{} {} to {} mm", change.item, change.from.as_str(), change.to.as_str()))
        .collect();
    let name =
        written.file_name().map_or_else(|| written.display().to_string(), |name| name.to_string_lossy().into_owned());
    format!("{} written into {name}. Every other record is as {} has it.", changes.join(", "), update.file)
}

/// What the last STEP import's manufacturing information became, in a line for the
/// status bar: `14 manufacturing items read`, with the count left out if any were.
pub(crate) fn import_summary(report: &PmiImport) -> String {
    let read = match report.added.len() {
        1 => "1 manufacturing item read".to_owned(),
        n => format!("{n} manufacturing items read"),
    };
    match report.left_out.len() {
        0 => read,
        n => format!("{read}; {n} left out"),
    }
}

/// The ribbon's Drawing and files action on the path the user picked: the package with
/// the tool's defaults, and a sentence for the status line.
pub fn ribbon_package(state: &mut crate::state::AppState, path: &std::path::Path) -> Result<String, String> {
    let report = crate::app_tools::AppTools { state }.manufacturing_package(&serde_json::json!({ "path": path }))?;
    Ok(package_summary(&report))
}

/// What the Drawing and files action did, in a sentence for the status line.
pub fn package_summary(report: &serde_json::Value) -> String {
    let count = |value: &serde_json::Value| value.as_array().map_or(0, Vec::len);
    let drawing = &report["drawing"];
    let inspection = &report["inspection"];
    let written = if inspection.is_null() { "STEP, PDF and DXF" } else { "STEP, PDF, DXF, CSV and AS9102 workbook" };
    let mut text = format!(
        "{written} written: {} items in the file, {} on the drawing",
        report["manufacturing_information"]["items"].as_u64().unwrap_or(0),
        count(&drawing["items"]),
    );
    for (key, what) in [("not_shown", "not shown"), ("overlaps", "overlapping"), ("not_in_file", "not in the file")] {
        if count(&drawing[key]) > 0 {
            text.push_str(&format!(", {} {what}", count(&drawing[key])));
        }
    }
    if let Some(n) = drawing["accuracy"]["approximate"].as_u64().filter(|&n| n > 0) {
        text.push_str(&format!(", {n} approximate drawing curves"));
    }
    if let Some(n) = inspection["inspect"].as_u64() {
        text.push_str(&format!(", {n} characteristics to inspect"));
    }
    if count(&inspection["unresolved"]) > 0 {
        text.push_str(&format!(", {} unresolved", count(&inspection["unresolved"])));
    }
    text
}
