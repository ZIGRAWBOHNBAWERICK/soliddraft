//! The script tools, for the assistant, MCP clients and `soliddraft run`.

use serde_json::{Value, json};
use soliddraft_assistant::Caller;

use super::{Failure, functions};
use crate::command_tools::CommandTools;

/// A failure as a tool says it: the line first, then the reason.
fn said(failure: &Failure) -> String {
    format!("{failure} The part is unchanged.")
}

/// Runs `run_script`. An MCP client's script applies at once. The assistant's becomes a
/// card for the user, unless auto-apply is on.
pub(crate) fn run(
    tools: &mut CommandTools<'_>,
    input: &Value,
    caller: &Caller,
) -> Result<(Value, Option<Vec<u8>>), String> {
    let source = input["script"].as_str().unwrap_or_default();
    let summary = input["summary"].as_str().map(str::trim).unwrap_or_default();
    let assistant = matches!(caller, Caller::Assistant { .. });
    let mut tried = super::attempt(tools.doc, source, assistant).map_err(|f| said(&f))?;
    let mut report = tried.report.take();
    let snapshot = tried.snapshot.take();
    if tried.lines.is_empty() {
        report["status"] = json!("ran");
        report["note"] = json!("The script ran and changed nothing.");
        return Ok((report, snapshot));
    }
    if !assistant {
        let label = if summary.is_empty() { "Run script".to_owned() } else { format!("Run script: {summary}") };
        super::apply(tools.doc, &tried, &label, false)?;
        report["status"] = json!("applied");
        return Ok((report, snapshot));
    }
    let card = tools.propose_script(summary, tried, &report, caller)?;
    for key in ["proposal_id", "status", "note"] {
        report[key] = card[key].clone();
    }
    Ok((report, snapshot))
}

/// Runs `script_functions`.
pub(crate) fn describe(input: &Value) -> Result<Value, String> {
    let names: Vec<&str> = input["names"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    functions::describe(&names).map(|text| json!({ "functions": text }))
}
