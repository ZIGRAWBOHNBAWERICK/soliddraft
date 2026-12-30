//! Assembly report command registry rows.

use super::{Report, ReportAction};
use crate::assembly::AssemblyAction;
use crate::commands::{Agents, CommandSpec, Rank, Tab};
use crate::icons::Icon;
use crate::state::AppAction;
use serde_json::Value;
use soliddraft_assistant::tools::schema::{optional, string};

const VIEW: &str = "parts (every part once, the default), top (what the assembly places itself) or all \
                    (every level)";

fn bom_params() -> Vec<(&'static str, Value)> {
    vec![("view", optional(string(VIEW)))]
}

fn export_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("The file to write, ending in .csv")), ("view", optional(string(VIEW)))]
}

fn toggle(report: Report) -> AppAction {
    AppAction::Assembly(AssemblyAction::Report(ReportAction::Toggle(report)))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    vec![
        row(
            "assembly_mass_properties",
            "Assembly mass properties",
            Icon::Cad("mass"),
            "Calculate the mass properties of the whole assembly",
        )
        .tile("Mass props")
        .on(Tab::AssemblyInspect, "Check", Rank::Core)
        .run(|_| toggle(Report::Mass))
        .lit(|s| s.assembly.report.open == Some(Report::Mass) && s.properties_shown())
        .agents(
            Agents::Tool,
            "For the open assembly; mass_properties measures the part. Mass, volume, centre of mass and inertia in \
             the assembly's frame from each part's exact body and material. Hidden parts count, suppressed ones do \
             not, overlaps are counted as they are, and parts that cannot be measured are named. An `estimate` \
             field, and the parts under `approximate`, mark estimates: tell the user.",
            Vec::new,
        ),
        row("assembly_bom", "Bill of materials", Icon::Tree, "List the assembly's parts and how many of each")
            .on(Tab::Assembly, "File", Rank::Core)
            .run(|_| toggle(Report::Bom))
            .lit(|s| s.assembly.report.open == Some(Report::Bom) && s.properties_shown())
            .agents(
                Agents::Tool,
                "The open assembly's bill of materials: item, part number, name, file and quantity. The same rows \
                 as the drawing table and the CSV.",
                bom_params,
            ),
        row("assembly_export_bom", "Export bill of materials", Icon::Import, "Write the bill of materials as CSV")
            .run(|_| AppAction::Assembly(AssemblyAction::Report(ReportAction::ExportCsv)))
            .agents(Agents::Mcp, "Writes the rows assembly_bom lists.", export_params),
    ]
}
