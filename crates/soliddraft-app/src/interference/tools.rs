//! Interference and clearance checks over MCP.

use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::{
    AssemblyCheck, AssemblyChecked, CheckRefusal, CheckRequest, CheckScope, HoleAlignmentRequest, OccurrencePath,
};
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

/// The check a tool call asks for, by a check's own tool or by the assistant's tool that holds it.
/// `None` when it asks for none.
pub(crate) fn wanted(name: &str, input: &Value) -> Option<Result<AssemblyCheck, String>> {
    let (name, input) = crate::part_ops::tools::unfolded(name, input).ok()?;
    let text = |field: &str| input[field].as_str().ok_or_else(|| format!("{field} is required")).and_then(length);
    let pairs = |clearance| request(&input, clearance).map(AssemblyCheck::Interference);
    Some(match name.as_str() {
        "assembly_check_interference" => pairs(None),
        "assembly_check_clearance" => text("clearance").and_then(|clearance| pairs(Some(clearance))),
        "assembly_check_hole_alignment" => text("max_deviation").and_then(|max_deviation_mm| {
            let CheckRequest { scope, include_hidden, .. } = request(&input, None)?;
            Ok(AssemblyCheck::Holes(HoleAlignmentRequest { scope, include_hidden, max_deviation_mm }))
        }),
        _ => return None,
    })
}

/// What a check came to, as a tool answers it.
pub(crate) fn answered(found: &AssemblyChecked) -> Result<Value, String> {
    Ok(json!({ "report": match found {
        AssemblyChecked::Interference(found) => json!(found.as_ref().map_err(|r| refused(r.clone()))?),
        AssemblyChecked::Holes(found) => json!(found.as_ref().map_err(|r| refused(r.clone()))?),
    } }))
}

/// Runs the check tools here and now. `None` hands the call on.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    if super::motion::asks(name, input) {
        return Some((|| {
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            Ok(super::motion::said(&s.doc.motion_clashes().map_err(refused)?))
        })());
    }
    let check = wanted(name, input)?;
    Some(check.and_then(|check| {
        let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
        answered(&s.doc.check(&check))
    }))
}
