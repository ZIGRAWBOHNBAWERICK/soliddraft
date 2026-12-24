//! The `run_script` tool, for the assistant, MCP clients and `soliddraft run`.

use serde_json::{Value, json};
use soliddraft_assistant::tools::base64;
use soliddraft_assistant::{Caller, ToolOutput};

use super::{Failure, How, Tried, functions};
use crate::command_tools::CommandTools;

/// A report and the picture that goes with it.
type Answer = Result<(Value, Option<Vec<u8>>), String>;

/// A failure as a tool says it: the line first, then the reason.
pub(super) fn said(failure: &Failure) -> String {
    format!("{failure} The part is unchanged.")
}

pub(super) fn output(answer: Answer) -> ToolOutput {
    match answer {
        Ok((report, png)) => ToolOutput { image: png.map(|png| base64(&png)), ..ToolOutput::json(&report) },
        Err(error) => ToolOutput::error(error),
    }
}

/// Whether the input asks for a script to run, not for declarations.
pub(crate) fn runs(input: &Value) -> bool {
    input["script"].is_string() && input["functions"].is_null()
}

/// Runs `run_script` and waits for it. An MCP client's script applies at once. The
/// assistant's becomes a card for the user, unless auto-apply is on. The app's own
/// assistant runs its scripts beside the window instead; see [`super::job`].
pub(crate) fn run(tools: &mut CommandTools<'_>, input: &Value, caller: &Caller) -> Answer {
    if let Some(names) = input["functions"].as_array() {
        if input["script"].is_string() {
            return Err("give a script to run or functions to declare, one of them at a time".into());
        }
        let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
        if names == [functions::OWN] {
            let script = tools.doc.model().script().ok_or("the part keeps no script")?;
            return Ok((json!({ "name": script.name, "script": script.source }), None));
        }
        return Ok((json!({ "functions": functions::describe(&names)? }), None));
    }
    let source = input["script"].as_str().ok_or("give a script to run, or functions to declare")?;
    if cfg!(target_arch = "wasm32") {
        return Err("a script runs from Run script or from the assistant here".into());
    }
    if !tools.doc.model().in_step() {
        return Err("The part's script does not say the last change yet. Close the open sketch or form first.".into());
    }
    let how = How { assistant: matches!(caller, Caller::Assistant { .. }), ..How::default() };
    let tried = super::attempt(tools.doc, source, how, &super::alike(tools.doc), &|| false).map_err(|f| said(&f))?;
    tools.proposed_script(input, tried, caller)
}

impl CommandTools<'_> {
    /// Applies a clean run or makes it a card, as `caller` may, and reports it.
    pub(super) fn proposed_script(&mut self, input: &Value, mut tried: Tried, caller: &Caller) -> Answer {
        let summary = input["summary"].as_str().map(str::trim).unwrap_or_default();
        let mut report = tried.report.take();
        let snapshot = tried.snapshot.take();
        if tried.called.is_empty() {
            report["status"] = json!("ran");
            report["note"] = json!("The script ran and changed nothing.");
            return Ok((report, snapshot));
        }
        if !matches!(caller, Caller::Assistant { .. }) {
            let label = if summary.is_empty() { "Run script".to_owned() } else { format!("Run script: {summary}") };
            super::apply(self.doc, &tried, "", &label, false)?;
            report["status"] = json!("applied");
            return Ok((report, snapshot));
        }
        let card = self.propose_script(summary, tried, &report, caller)?;
        for key in ["proposal_id", "status", "note"] {
            report[key] = card[key].clone();
        }
        Ok((report, snapshot))
    }
}
