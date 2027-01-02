//! Cut and hole series command registry rows.

use super::{CutAction, CutTool};
use crate::assembly::AssemblyAction;
use crate::commands::{Agents, CommandSpec, Rank, Tab, Undo};
use crate::icons::Icon;
use crate::state::{AppAction, AppState};

fn action(action: CutAction) -> AppAction {
    AppAction::Assembly(AssemblyAction::Cuts(action))
}

fn lit(s: &AppState, tool: CutTool) -> bool {
    s.assembly.cuts.open == Some(tool) && s.properties_shown()
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    vec![
        row("assembly_hole_series", "Hole series", Icon::Cad("hole"), "Drill one hole through several parts")
            .on(Tab::Assembly, "Component", Rank::Sometimes)
            .run(|_| action(CutAction::Open(CutTool::Holes)))
            .lit(|s| lit(s, CutTool::Holes))
            .agents(
                Agents::Mcp,
                "Holes on one line through the parts, sized by role: ISO 273 clearance in every part but the last, \
                 tapped (6H) or clearance in the last. They follow the parts when they move. into says where they go: \
                 assembly keeps the part files as they are; parts writes real holes into them and saves them. Ask the \
                 user which unless they said.",
                super::tools::hole_params,
            )
            .undo(Undo::Step),
        row("assembly_cut", "Assembly cut", Icon::Cad("cut"), "Cut through several parts of the assembly")
            .on(Tab::Assembly, "Component", Rank::Often)
            .run(|_| action(CutAction::Open(CutTool::Cut)))
            .lit(|s| lit(s, CutTool::Cut))
            .agents(
                Agents::Mcp,
                "A round or rectangular cut square into a flat face, through the parts it reaches, in this assembly \
                 only: the part files are not changed. One undo step.",
                super::tools::cut_params,
            )
            .undo(Undo::Step),
        row("assembly_delete_cut", "Delete cut", Icon::Close, "Delete an assembly cut or hole series")
            .agents(
                Agents::Mcp,
                "model_summary lists the cuts. Holes already written into part files stay. One undo step.",
                super::tools::delete_params,
            )
            .undo(Undo::Step),
        row("assembly_suppress_cut", "Suppress cut", Icon::Close, "Leave a cut out of this configuration")
            .agents(
                Agents::Mcp,
                "In the active configuration only. Parts whose files hold the holes show them without; the files \
                 may be saved for it. One undo step.",
                super::tools::suppress_params,
            )
            .undo(Undo::Step),
        row("assembly_write_holes", "Update holes in parts", Icon::Cad("hole"), "Write a hole series into its parts")
            .agents(
                Agents::Mcp,
                "Writes the series into the part files and saves them; after the parts move, moves the holes it wrote. \
                 A part another assembly uses gets a new configuration unless used_elsewhere says otherwise, and one \
                 it reaches through a sub-assembly is copied unless that says write_anyway. One undo \
                 step, which puts the files back.",
                super::tools::write_params,
            )
            .undo(Undo::Step),
    ]
}
