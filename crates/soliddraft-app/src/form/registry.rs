//! The freeform command's registry row.

use crate::commands::{CommandSpec, Rank};
use crate::icons::Icon;
use crate::state::{AppAction, AppState, EditorParams, RibbonTab};

fn form_open(s: &AppState) -> bool {
    s.in_sketch() || s.editor.is_some()
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "freeform",
            "Freeform",
            Icon::Freeform,
            "Shape a smooth body by pulling the points, edges and faces of a box or ring around it",
        )
        .on(RibbonTab::Solid, "Create", Rank::Sometimes)
        .outside_sketch()
        .run(|_| AppAction::Body(crate::app::BodyAction::StartFreeform))
        .when(|s| !form_open(s))
        .lit(|s| crate::commands::editing(s, |p| matches!(p, EditorParams::Form(_))))
        .hint(|s| form_open(s).then(|| "Finish the open sketch or feature first".into()))
        .app_only("It opens the shape for pulling by hand; the form functions of run_script make and change one"),
    ]
}
