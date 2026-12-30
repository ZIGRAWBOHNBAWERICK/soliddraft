//! Replace, mirror and pattern command registry rows.

use super::{Operation, PartOpsAction};
use crate::assembly::AssemblyAction;
use crate::commands::{Agents, CommandSpec, Rank, Tab, Undo};
use crate::icons::Icon;
use crate::state::{AppAction, AppState};

fn action(action: PartOpsAction) -> AppAction {
    AppAction::Assembly(AssemblyAction::PartOps(action))
}

fn chosen(s: &AppState) -> bool {
    s.assembly.session.as_ref().is_some_and(|s| s.selected.is_some() || !s.chosen.is_empty())
}

fn lit(s: &AppState, operation: Operation) -> bool {
    s.assembly.part_ops.open == Some(operation) && s.properties_shown()
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    vec![
        row("assembly_replace", "Replace part", Icon::Cad("insert_comp"), "Put another file in a component's place")
            .on(Tab::Assembly, "Component", Rank::Often)
            .run(|_| action(PartOpsAction::Open(Operation::Replace)))
            .when(|s| chosen(s) && crate::assembly::changed_elsewhere(s).is_none())
            .hint(crate::assembly::changed_elsewhere)
            .lit(|s| lit(s, Operation::Replace))
            .agents(
                Agents::Mcp,
                "The component takes another part or assembly file, for it alone or every copy of its file. Mates \
                 that still find their face or edge stay; the others are listed as unresolved and kept, to be \
                 deleted and made again. One undo step.",
                super::tools::replace_params,
            )
            .undo(Undo::Step),
        row("assembly_mirror", "Mirror parts", Icon::Cad("mirror"), "Mirror components across a plane or flat face")
            .on(Tab::Assembly, "Component", Rank::Sometimes)
            .run(|_| action(PartOpsAction::Open(Operation::Mirror)))
            .when(chosen)
            .lit(|s| lit(s, Operation::Mirror))
            .agents(
                Agents::Mcp,
                "Each copy is the mirror image: the same file turned when the part is symmetric, or else a new \
                 opposite-hand file that follows its source on assembly_update. as picks one; mirror_image in the \
                 answer is false when a copy picked to be the same file is not the mirror image. One undo step; new \
                 files stay.",
                super::tools::mirror_params,
            )
            .undo(Undo::Step),
        row(
            "assembly_pattern",
            "Pattern parts",
            Icon::Cad("linear"),
            "Repeat components in a line, round an axis or after a part's holes",
        )
        .on(Tab::Assembly, "Component", Rank::Core)
        .run(|_| action(PartOpsAction::Open(Operation::Pattern)))
        .when(chosen)
        .lit(|s| lit(s, Operation::Pattern))
        .agents(
            Agents::Mcp,
            "Makes a component pattern, or changes pattern `pattern_id` keeping the places left out. Linear, circular, or following the holes, pattern or sketch points of another component's \
                 part, with members left out. model_summary lists the assembly's patterns. One undo step.",
            super::tools::pattern_params,
        )
        .undo(Undo::Step),
        row(
            "assembly_to_solid",
            "Convert to solid",
            Icon::Cad("srf_boundary"),
            "Make the chosen scene meshes parts with real faces, in the same place",
        )
        .on(Tab::Assembly, "Component", Rank::Rare)
        .run(|_| action(PartOpsAction::Open(Operation::ToSolid)))
        .when(chosen)
        .lit(|s| lit(s, Operation::ToSolid))
        .app_only("It opens the panel; assembly_parts does the same with action to_solid")
        .undo(Undo::Step),
        row("assembly_delete_pattern", "Delete pattern", Icon::Close, "Delete a component pattern and its copies")
            .agents(
                Agents::Mcp,
                "The seeds stay. One undo step. In the window it is on the pattern's right-click menu.",
                super::tools::delete_pattern_params,
            )
            .undo(Undo::Step),
        row(
            "assembly_parts",
            "Replace, mirror, pattern, convert, cut, fix or configure",
            Icon::Cad("mirror"),
            "Change the assembly's components, cut through them and choose configurations",
        )
            .agents(
                Agents::Tool,
                "action replace puts another part or assembly file in a component's place; mates that lose their \
                 face are kept and listed. mirror makes each copy the mirror image: the same file turned when the \
                 part is symmetric, or else a new opposite-hand file that follows its source on assembly_update. pattern repeats \
                 components in a line, round an axis, or after the holes, pattern or sketch points of another \
                 component's part, or changes pattern `pattern_id` keeping the places left out. delete_pattern \
                 deletes pattern_id and its copies. to_solid makes the scene meshes in paths, at any depth, parts with \
                  real faces in the same place: planes, cylinders, cones, spheres and tori fitted within a distance \
                  taken from the mesh or given in within, and flat facets where none fits. every_copy converts \
                  every part of the same shape. The answer says what was fitted, the largest distance from the mesh, \
                  what stayed flat and why, and which meshes stayed as they are because they enclose no volume. \
                  fix holds the components in paths where they are, so no \
                  drag, mate or solve moves them; float lets them move. The first component of an assembly and \
                  those of an opened STEP assembly start fixed. suppress leaves the components in paths, or parts \
                  inside them, out of the assembly's active configuration with their mates, and unsuppress takes them \
                  back. component_configuration shows one component in a \
                  configuration of its part or sub-assembly. add_configuration keeps the assembly's state now as \
                  a new assembly configuration; activate_configuration shows one. hole_series drills one line \
                  through parts (clearance, tapped or clearance in the last), cut removes a circle or rectangle from \
                  them, delete_cut, suppress_cut and write_holes act on cut_id; give their fields in cut. A new hole \
                  series needs into: assembly leaves part files as they are, parts writes and saves them, so ask the \
                  user which. timeline drives mate values over time, plays the explode steps and moves the camera \
                  beside them, answers where every part and the camera are at a time, and lists what clashes, where an \
                  overlap less than 0.05 mm thick may be left out; give its fields in timeline. model_summary lists the patterns, cuts and configurations. One undo step.",
                super::tools::parts_params,
            )
            .undo(Undo::Step),
    ]
}
