//! Motion panel command registry rows.

use crate::assembly::AssemblyAction;
use crate::commands::{CommandSpec, Rank, Scope, Tab};
use crate::icons::Icon;
use crate::state::{AppAction, AppState};
use crate::timeline::TimelineAction;
use egui::{Key, Modifiers};

const PANEL: &str = "It works in the Motion panel; assembly_timeline does the same without a window";

fn action(action: TimelineAction) -> AppAction {
    AppAction::Assembly(AssemblyAction::Timeline(action))
}

fn open(state: &AppState) -> bool {
    state.assembly.is_active() && state.assembly.timeline.open
}

/// Whether something on the timeline was selected after any component, so Delete is for it.
pub(crate) fn has_selection(state: &AppState) -> bool {
    open(state) && state.assembly.timeline.selected.is_some()
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    vec![
        row(
            "assembly_motion",
            "Motion",
            Icon::Motion,
            "Drive mates, explode steps and the view over time, play it and find where parts clash",
        )
        .on(Tab::Assembly, "Component", Rank::Often)
        .on(Tab::AssemblyView, "Display", Rank::Sometimes)
        .run(|_| action(TimelineAction::Toggle))
        .lit(|s| s.assembly.timeline.open)
        .app_only(PANEL),
        row("motion_play", "Play or pause", Icon::Play, "Play the motion from where it is, or stop it there")
            .key(Scope::Assembly, Modifiers::NONE, Key::Space)
            .run(|_| action(TimelineAction::Play))
            .when(open)
            .app_only(PANEL),
    ]
}
