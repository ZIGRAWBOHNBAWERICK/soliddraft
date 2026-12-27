//! The script commands' registry rows.

use super::functions;
use crate::commands::{Agents, CommandSpec, Rank, Undo};
use crate::icons::Icon;
use crate::state::{AppAction, RibbonTab};

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("run_script", "Run script", Icon::Tree, "Build or edit the part with a TypeScript program")
            .run(|_| AppAction::RunScript)
            .when(|s| !s.in_sketch() && s.editor.is_none())
            .hint(|s| (s.in_sketch() || s.editor.is_some()).then(|| "Finish the open sketch or feature first".into()))
            .agents(
                Agents::Tool,
                "One program in place of many calls: use it for repeated or calculated features, and for picking \
                 faces and edges by what they are, such as part.edges({ feature: \"Bore\" }). It calls the functions \
                 of `part`; ask for their types first, with functions in place of script. It runs on a copy of the part first and has no \
                 network and no files. When it ends without an error the part changes as one undo step; otherwise \
                 the part is unchanged and the answer gives the reason and the script's line. Answers the volume, \
                 the mass, bodies that share space, what it printed and a picture.",
                functions::run_params,
            )
            .undo(Undo::Step),
        CommandSpec::new("part_script", "Part script", Icon::Formula, "Show the script that makes the part, to edit and run it")
            .on(RibbonTab::View, "Panels", Rank::Sometimes)
            .run(|_| AppAction::PartScript)
            .app_only("It opens the panel; run_script answers the part's script and runs a changed one"),
        CommandSpec::new("save_as_script", "Save part as script", Icon::Tree, "Write a part built by hand as a script")
            .run(|_| AppAction::SaveAsScript)
            .when(|s| !s.in_sketch() && s.editor.is_none())
            .hint(|s| (s.in_sketch() || s.editor.is_some()).then(|| "Finish the open sketch or feature first".into()))
            .agents(
                Agents::Mcp,
                "Answers a TypeScript program that makes the same features with the same names and sizes, and keeps it \
                 with the part. From then on an edit of the part changes the script too. A part that already keeps a \
                 script answers that one.",
                Vec::new,
            )
            .undo(Undo::Step),
        CommandSpec::new("set_material", "Set material", Icon::Material, "Give the part or one body a material")
            .agents(
                Agents::Verb,
                "The material comes from the material library and gives the mass its density.",
                crate::command_tools::set_material_params,
            )
            .undo(Undo::Step),
    ]
}
