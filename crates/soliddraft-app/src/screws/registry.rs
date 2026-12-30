//! The Screws command's registry row.

use super::ScrewAction;
use crate::assembly::AssemblyAction;
use crate::commands::{Agents, CommandSpec, Rank, Tab, Undo};
use crate::icons::Icon;
use crate::state::AppAction;

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("assembly_screws", "Screws", Icon::Screws, "Put a standard screw in each picked hole, mated")
            .assembly()
            .on(Tab::Assembly, "Component", Rank::Often)
            .run(|_| AppAction::Assembly(AssemblyAction::Screws(ScrewAction::Open)))
            .lit(|s| s.assembly.screws.open && s.properties_shown())
            .agents(
                Agents::Mcp,
                "One screw per hole, with its washers and nut, held by Concentric and Coincident mates. Size, length \
                 and what holds it are read from the holes it goes through; give a field to choose otherwise. A hole \
                 brings its pattern unless alike is false. One undo step.",
                super::tools::params,
            )
            .undo(Undo::Step),
    ]
}
