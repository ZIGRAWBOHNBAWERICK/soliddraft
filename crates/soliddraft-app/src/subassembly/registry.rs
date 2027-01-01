//! Subassembly command registry rows.

use crate::assembly::{AssemblyAction, AssemblySession};
use crate::commands::{Agents, CommandSpec, Undo};
use crate::icons::Icon;
use crate::state::{AppAction, AppState};
use serde_json::Value;
use soliddraft_assembly::OccurrencePath;
use soliddraft_assistant::tools::schema::{boolean, non_empty_array, string};

fn form_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "paths",
            non_empty_array(
                string("A part occurrence's path, such as \"4\""),
                "Part occurrences to form, in order: all placed by the root, or all by one subassembly at any depth",
            ),
        ),
        ("path", string("The new assembly file, ending in .dwasm; it must not exist")),
        ("origin", string("One of paths: its placement becomes the new file's frame")),
    ]
}

fn flexible_params() -> Vec<(&'static str, Value)> {
    vec![
        ("path", string("The subassembly's occurrence path, such as \"5\", or \"5/3\" for one inside another")),
        ("flexible", boolean("true lets its parts move here by its own mates; false holds it as one rigid body")),
    ]
}

/// The selected occurrence, when it is a subassembly whose mode can be switched.
fn chosen(state: &AppState) -> Option<(&AssemblySession, &OccurrencePath)> {
    let s = state.assembly.session.as_ref()?;
    let path = s.selected.as_ref()?;
    super::panel::switchable(s, path).then_some((s, path))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "assembly_set_flexible",
            "Make flexible",
            Icon::Tree,
            "Let the selected subassembly's own parts move in this assembly, or hold it as one rigid body",
        )
        .assembly()
        .label_now(|s| chosen(s).map(|(s, p)| super::panel::switch_label(s.doc.is_flexible(p)).to_owned()))
        .when(|s| chosen(s).is_some())
        .hint(|s| chosen(s).is_none().then(|| "Select a subassembly in the tree".to_owned()))
        .run(|s| {
            let (path, flexible) =
                chosen(s).map_or((OccurrencePath::root(), true), |(s, p)| (p.clone(), !s.doc.is_flexible(p)));
            AppAction::Assembly(AssemblyAction::SetFlexible(path, flexible))
        })
        .agents(
            Agents::Mcp,
            "A new subassembly is rigid: it moves as one body and its own mates are not solved here. A flexible \
             one brings its mates into this assembly's solve and keeps its own pose in this instance; its own \
             file never changes. Making it rigid puts its parts back where its file has them. Refused, changing \
             nothing, when the mates cannot hold.",
            flexible_params,
        )
        .undo(Undo::Step),
        CommandSpec::new(
            "assembly_form_subassembly",
            "Form subassembly",
            Icon::Tree,
            "Move the selected parts into a new assembly file placed where they were",
        )
        .assembly()
        .run(|_| AppAction::Assembly(AssemblyAction::Form(super::FormAction::Open)))
        .when(|_| !cfg!(target_arch = "wasm32"))
        .hint(|_| cfg!(target_arch = "wasm32").then(|| super::panel::BROWSER.to_owned()))
        .agents(
            Agents::Mcp,
            "Writes the new file without replacing any, keeps every mate and reference and \
             the free parts' freedom, and changes the root in one undo step; the root's \
             own file is written when it is saved.",
            form_params,
        )
        .undo(Undo::Step),
    ]
}
