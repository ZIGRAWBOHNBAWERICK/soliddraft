//! Assembly command registry rows.

use super::*;
use crate::assembly::AssemblyAction;
use serde_json::json;
use soliddraft_assistant::tools::schema::{array, boolean, non_empty_array, number, object, optional, string};

const ASSEMBLY: &str = "It works on the assembly open in the window; soliddraft asm makes, places and saves assembly \
                        files without it";

const VISIBLE: &str = "It changes what the window shows of the assembly";

fn insert_params() -> Vec<(&'static str, Value)> {
    let placement = object(&[
        ("translation", optional(array(number("mm"), "[x, y, z] in millimetres"))),
        ("rotation", optional(array(number("A quaternion component"), "A unit quaternion [x, y, z, w]"))),
    ]);
    let mut placement = placement;
    placement["description"] = json!("Where to place it; beside what is there when left out");
    vec![
        ("paths", non_empty_array(string("A part or assembly file"), "The file to place, one at a time")),
        ("placement", optional(placement)),
    ]
}

fn delete_params() -> Vec<(&'static str, Value)> {
    vec![("paths", non_empty_array(string("A component's path, such as \"4\""), "The components to delete"))]
}

fn fixed_params() -> Vec<(&'static str, Value)> {
    vec![
        ("paths", non_empty_array(string("A component's path, such as \"4\""), "The assembly's own components")),
        ("fixed", boolean("true fixes them where they are; false floats them")),
    ]
}

fn suppressed_params() -> Vec<(&'static str, Value)> {
    vec![
        ("paths", non_empty_array(string("A path, such as \"4\", or \"4/2\" for a part inside"), "What to leave out")),
        ("suppressed", boolean("true leaves them out; false takes them back")),
    ]
}

/// Whether every picked component is fixed, so the command floats them.
fn all_fixed(state: &AppState) -> bool {
    let picked = crate::assembly::picked(state);
    let session = state.assembly.session.as_ref();
    !picked.is_empty() && picked.iter().all(|path| session.is_some_and(|s| s.doc.is_fixed(path)))
}

fn path_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("An assembly file path ending in .dwasm"))]
}

pub(super) fn registry() -> Vec<CommandSpec> {
    use Rank::Core;
    let ctrl = Modifiers::COMMAND;
    let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let cmd = CommandSpec::new;
    vec![
        // Assemblies. `soliddraft asm` does the same to assembly files from the command line.
        cmd("new_assembly", "New assembly", Icon::Tree, "Start a new, empty assembly in a tab beside the part")
            .both()
            .run(|_| AppAction::Assembly(AssemblyAction::New))
            .app_only(ASSEMBLY),
        cmd("make_assembly", "Make assembly", Icon::Tree, "Start an assembly that places this saved part")
            .run(|_| AppAction::Assembly(AssemblyAction::FromPart))
            .when(has_body)
            .agents(Agents::Mcp, "Places the saved, unmodified part at the origin, fixed.", Vec::new)
            .undo(Undo::Step),
        cmd(
            "insert_component",
            "Insert component",
            Icon::Cad("insert_comp"),
            "Place a part or an assembly file in the assembly",
        )
        .assembly()
        .on(Tab::Assembly, "Component", Core)
        .key(Scope::Assembly, ctrl, Key::I)
        .run(|_| AppAction::Assembly(AssemblyAction::Insert(None)))
        .agents(
            Agents::Mcp,
            "Pinned at the file's revision now, with no mates. The first component starts fixed, later ones floating.",
            insert_params,
        )
        .undo(Undo::Step),
        cmd(
            "assembly_save",
            "Save assembly",
            Icon::Glyph("save"),
            "Save the assembly with copies of the parts it shows",
        )
        .assembly()
        .key(Scope::Assembly, ctrl, Key::S)
        .run(|_| AppAction::Assembly(AssemblyAction::Save(None)))
        .agents(Agents::Mcp, "Saves the assembly and its accepted display copies.", path_params),
        cmd("assembly_save_as", "Save assembly as", Icon::Glyph("save"), "Save the assembly under a new name")
            .assembly()
            .key(Scope::Assembly, ctrl_shift, Key::S)
            .run(|_| AppAction::Assembly(AssemblyAction::SaveAs))
            .app_only(ASSEMBLY),
        cmd("show_document", "Show document", Icon::Tree, "Go to the tab of an open part, assembly or drawing")
            .both()
            .agents(
                Agents::Mcp,
                "The tools then act on it. model_summary lists the open documents.",
                || vec![("name", string("The document's name as its tab has it, or the path of its file"))],
            ),
        cmd("show_assembly", "Show assembly", Icon::Tree, "Switch to the open assembly")
            .both()
            .run(|_| AppAction::Assembly(AssemblyAction::Show))
            .when(|s| s.assembly.session.is_some())
            .agents(Agents::Mcp, "Makes the assembly active.", Vec::new),
        cmd("assembly_show_part", "Show part", Icon::Extrude, "Switch to the open part")
            .assembly()
            .run(|_| AppAction::Assembly(AssemblyAction::ShowPart))
            .agents(Agents::Mcp, "Makes the part active.", Vec::new),
        cmd(
            "assembly_edit_part",
            "Edit part",
            Icon::Extrude,
            "Edit the selected component's part in place, the rest of the assembly dimmed around it",
        )
        .assembly()
        .on(Tab::Assembly, "Component", Core)
        .run(|_| AppAction::Assembly(AssemblyAction::EditPartInContext(None)))
        .when(|s| s.assembly.session.as_ref().is_some_and(|s| s.selected.is_some()))
        .app_only("It opens the part for editing inside the assembly's window; agents edit the part file itself"),
        cmd("assembly_sketch", "Start sketch", Icon::Sketch, "Sketch on the flat face clicked last, with its part edited in place")
            .assembly()
            .run(|_| AppAction::Assembly(AssemblyAction::Sketch))
            .when(|s| crate::assembly::flat_face(s).is_some())
            .hint(|_| Some("Click a flat face of a part first".to_owned()))
            .app_only("It opens the sketcher on the face clicked in the view; agents sketch in the part file itself"),
        cmd("assembly_open_part", "Open part", Icon::Open, "Open the selected component's part on its own")
            .assembly()
            .run(|s| {
                let path = crate::assembly::aimed_part(s).expect("enabled with a selected part");
                AppAction::OpenComponentPart(path)
            })
            .when(|s| crate::assembly::aimed_part(s).is_some())
            .hint(|s| crate::assembly::aimed_part(s).is_none().then(|| "Select a part".to_owned()))
            .app_only("It shows the part's tab; agents open the part file itself"),
        cmd("assembly_move", "Move component", Icon::Pan, "Type where the selected component is and how it is turned")
            .tile("Move")
            .assembly()
            .run(|_| AppAction::Assembly(AssemblyAction::Move))
            .when(|s| crate::assembly::held(s).is_none())
            .hint(crate::assembly::held)
            .app_only("It opens the placement fields; assembly_drag moves a component without them"),
        cmd("assembly_hide", "Hide component", Icon::Eye, "Hide the selected components, or show them again")
            .tile("Hide")
            .assembly()
            .label_now(|s| crate::assembly::all_hidden(s).then(|| "Show".to_owned()))
            .run(|s| AppAction::Assembly(AssemblyAction::HideChosen(!crate::assembly::all_hidden(s))))
            .when(crate::assembly::any_drawn)
            .hint(|s| (!crate::assembly::any_drawn(s)).then(|| "Select a part that is shown in the view".to_owned()))
            .app_only(VISIBLE)
            .undo(Undo::Step),
        cmd(
            "assembly_set_suppressed",
            "Suppress",
            Icon::Suppress,
            "Leave the selected components out of this configuration, or take them back",
        )
        .assembly()
        .label_now(|s| crate::assembly::all_suppressed(s).then(|| "Unsuppress".to_owned()))
        .run(|s| AppAction::Assembly(AssemblyAction::SetSuppressed(None, !crate::assembly::all_suppressed(s))))
        .when(|s| crate::assembly::not_suppressible(s).is_none())
        .hint(crate::assembly::not_suppressible)
        .agents(
            Agents::Mcp,
            "A suppressed component is not drawn, weighed, counted or solved, and its mates hold nothing until it is \
             back. It is kept in the assembly's active configuration. Taking it back solves the mates again, and is \
             refused when they cannot all hold. One undo step.",
            suppressed_params,
        )
        .undo(Undo::Step),
        cmd("assembly_isolate", "Isolate", Icon::Fit, "Hide everything but the selected components")
            .assembly()
            .run(|_| AppAction::Assembly(AssemblyAction::Isolate))
            .when(crate::assembly::any_drawn)
            .hint(|s| (!crate::assembly::any_drawn(s)).then(|| "Select a part that is shown in the view".to_owned()))
            .app_only(VISIBLE)
            .undo(Undo::Step),
        cmd("assembly_show_all", "Show all parts", Icon::Eye, "Show every hidden component again")
            .assembly()
            .run(|_| AppAction::Assembly(AssemblyAction::ShowAll))
            .app_only(VISIBLE)
            .undo(Undo::Step),
        cmd("assembly_delete_component", "Delete component", Icon::Close, "Delete the selected components")
            .assembly()
            .key(Scope::Assembly, Modifiers::NONE, Key::Delete)
            .key(Scope::Assembly, Modifiers::NONE, Key::Backspace)
            // The Motion panel's keys and steps go with the same key: what was selected last.
            .label_now(|s| crate::timeline::registry::has_selection(s).then(|| "Take off the timeline".to_owned()))
            .run(|s| {
                AppAction::Assembly(if crate::timeline::registry::has_selection(s) {
                    AssemblyAction::Timeline(crate::timeline::TimelineAction::Delete(None))
                } else {
                    AssemblyAction::Delete(None)
                })
            })
            .when(|s| {
                crate::timeline::registry::has_selection(s)
                    || s.assembly.session.as_ref().is_some_and(|s| s.selected.is_some())
                        && crate::assembly::changed_elsewhere(s).is_none()
            })
            .hint(crate::assembly::changed_elsewhere)
            .agents(Agents::Mcp, "Only the assembly's own components; delete their mates first.", delete_params)
            .undo(Undo::Step),
        cmd("assembly_set_fixed", "Fix", Icon::Origin, "Fix the selected components in place, or float them")
            .assembly()
            .label_now(|s| Some(crate::assembly::fix_label(all_fixed(s)).to_owned()))
            .run(|s| AppAction::Assembly(AssemblyAction::SetFixed(None, !all_fixed(s))))
            .when(|s| {
                let picked = crate::assembly::picked(s);
                !picked.is_empty() && picked.iter().all(crate::assembly::fixable)
            })
            .hint(|s| {
                let none = crate::assembly::picked(s).is_empty().then(|| "Select a component".to_owned());
                none.or_else(|| crate::assembly::changed_elsewhere(s))
            })
            .agents(
                Agents::Mcp,
                "A fixed component does not move by drag, mates or the solver. The first component of an assembly \
                 and every one of an opened STEP assembly start fixed. Nothing moves. One undo step.",
                fixed_params,
            )
            .undo(Undo::Step),
        cmd("assembly_update", "Update components", Icon::Tree, "Take the newest version of every part together and solve the mates on them")
            .tile("Update")
            .assembly()
            .on(Tab::Assembly, "Component", Core)
            .run(|_| AppAction::Assembly(AssemblyAction::Update))
            .agents(
                Agents::Mcp,
                "Keeps all accepted revisions if any source is missing or cannot be shown, or the mates do not solve on the new revisions.",
                Vec::new,
            )
            .undo(Undo::Step),
    ]
}
