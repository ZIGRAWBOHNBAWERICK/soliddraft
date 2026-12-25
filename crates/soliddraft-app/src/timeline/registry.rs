//! Motion panel command registry rows.

use crate::assembly::AssemblyAction;
use crate::commands::{CommandSpec, Scope, Size, Tab};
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

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    vec![
        row(
            "assembly_motion",
            "Motion",
            Icon::Motion,
            "Drive mates, explode steps and the view over time, play it and find where parts clash",
        )
        .on(Tab::Assembly, "Component", Size::Small)
        .on(Tab::AssemblyView, "Display", Size::Small)
        .run(|_| action(TimelineAction::Toggle))
        .lit(|s| s.assembly.timeline.open)
        .app_only(PANEL),
        row("motion_play", "Play or pause", Icon::Play, "Play the motion from where it is, or stop it there")
            .key(Scope::Assembly, Modifiers::NONE, Key::Space)
            .run(|_| action(TimelineAction::Play))
            .when(open)
            .app_only(PANEL),
        row("motion_delete", "Delete key", Icon::Trash, "Take the selected key or explode step off the timeline")
            .key(Scope::Assembly, Modifiers::NONE, Key::Delete)
            .key(Scope::Assembly, Modifiers::NONE, Key::Backspace)
            .run(|_| action(TimelineAction::Delete(None)))
            .when(|s| open(s) && s.assembly.timeline.selected.is_some())
            .app_only(PANEL),
    ]
}
