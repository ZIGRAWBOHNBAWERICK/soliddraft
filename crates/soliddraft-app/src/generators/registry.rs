//! The standard part command's registry row.

use crate::commands::{CommandSpec, Rank, Tab};
use crate::icons::Icon;
use crate::state::{AppAction, AppState, RibbonTab};

/// Whether a sketch or a form of the part workspace is open, which a new part would close.
fn form_open(s: &AppState) -> bool {
    !s.assembly.is_active() && (s.in_sketch() || s.editor.is_some())
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "standard_part",
            "Standard part",
            Icon::StandardPart,
            "Make a screw, nut, washer, bearing, gear, splined shaft or hub, pulley or belt",
        )
        .both()
        .on(RibbonTab::Solid, "Create", Rank::Sometimes)
        .on(Tab::Assembly, "Component", Rank::Core)
        .run(|_| AppAction::StandardPart)
        .shown(|s| s.assembly.is_active() || !s.in_sketch())
        .when(|s| !form_open(s))
        .hint(|s| form_open(s).then(|| "Finish the open sketch or feature first".into()))
        .app_only(
            "It opens the form; run_script lists the standard parts and gives their scripts, to run with other sizes",
        ),
    ]
}
