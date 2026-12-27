//! The assembly report tools.

use super::{OVERLAPS, bill, export_csv, mass_report};
use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::BomView;
use std::path::PathBuf;

fn view(input: &Value) -> Result<BomView, String> {
    match input["view"].as_str() {
        None => Ok(BomView::default()),
        Some(name) => BomView::from_name(name).ok_or_else(|| format!("the view is parts, top or all, not `{name}`")),
    }
}

/// Runs the tools. `None` hands the call on.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    Some(match name {
        "assembly_mass_properties" => mass_report(state)
            .map(|report| json!({ "mass_properties": report, "frame": "assembly", "overlaps": OVERLAPS })),
        "assembly_bom" => view(input).and_then(|view| bill(state, view)).map(|bom| json!(bom)),
        "assembly_export_bom" => (|| {
            let path = PathBuf::from(input["path"].as_str().unwrap_or_default());
            if path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() != Some("csv") {
                return Err("the path must end in .csv".into());
            }
            let bom = export_csv(state, &path, view(input)?, &crate::behind::Over::named())?;
            Ok(json!({ "exported": path, "rows": bom.lines.len() }))
        })(),
        _ => return None,
    })
}
