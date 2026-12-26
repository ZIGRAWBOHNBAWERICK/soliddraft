//! Interference and clearance checks over MCP.

use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::{CheckRefusal, CheckRequest, CheckScope, HoleAlignmentRequest, OccurrencePath};
use soliddraft_model::ValueTable;

/// A refusal as a tool's error: typed JSON.
pub(crate) fn refused(r: CheckRefusal) -> String {
    serde_json::to_string(&r).unwrap_or_else(|_| r.to_string())
}

/// A length typed as text, such as `0.5 mm`, in millimetres.
pub(crate) fn length(text: &str) -> Result<f64, String> {
    let none = ValueTable::default();
    let expression = none.parse(text).map_err(|e| format!("the length: {e}"))?;
    none.length(&expression).map_err(|e| format!("the length: {e}"))
}

/// The request a tool call asks for.
fn request(input: &Value, clearance: Option<f64>) -> Result<CheckRequest, String> {
    let scope = match input.get("paths").filter(|p| !p.is_null()) {
        None => CheckScope::Assembly,
        Some(paths) => {
            let paths = paths.as_array().ok_or("paths is a list of occurrence paths")?;
            let parsed = paths
                .iter()
                .map(|p| {
                    let text = p.as_str().ok_or("an occurrence path is text, such as \"4\"")?;
                    text.parse::<OccurrencePath>().map_err(|e| format!("{text}: {e}"))
                })
                .collect::<Result<Vec<_>, String>>()?;
            CheckScope::Occurrences(parsed)
        }
    };
    let mut request = CheckRequest { scope, clearance, ..CheckRequest::default() };
    if let Some(on) = input["include_hidden"].as_bool() {
        request.include_hidden = on;
    }
    if let Some(chord) = input["chord_mm"].as_f64() {
        request.chord = chord;
    }
    Ok(request)
}

/// Runs the check tools. `None` hands the call on.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    if super::motion::asks(name, input) {
        return Some((|| {
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            Ok(super::motion::said(&s.doc.motion_clashes().map_err(refused)?))
        })());
    }
    if name == "assembly_check_hole_alignment" {
        return Some((|| {
            let scope = request(input, None)?;
            let max_deviation_mm = length(input["max_deviation"].as_str().ok_or("max_deviation is required")?)?;
            let request =
                HoleAlignmentRequest { scope: scope.scope, include_hidden: scope.include_hidden, max_deviation_mm };
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let report = s.doc.check_hole_alignment(&request).map_err(refused)?;
            Ok(json!({ "report": report }))
        })());
    }
    let clearance = match name {
        "assembly_check_interference" => None,
        "assembly_check_clearance" => {
            let text = input["clearance"].as_str().ok_or_else(|| "clearance is required".to_owned());
            match text.and_then(length) {
                Ok(c) => Some(c),
                Err(e) => return Some(Err(e)),
            }
        }
        _ => return None,
    };
    Some(call(state, input, clearance))
}

fn call(state: &mut AppState, input: &Value, clearance: Option<f64>) -> Result<Value, String> {
    let request = request(input, clearance)?;
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let report = s.doc.check_interference(&request).map_err(refused)?;
    Ok(json!({ "report": report }))
}
