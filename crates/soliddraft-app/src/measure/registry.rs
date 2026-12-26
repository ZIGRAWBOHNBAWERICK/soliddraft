//! Measure commands owned by V2. Measure itself sits with the part's Inspect commands; an
//! assembly and a drawing have their own button for the same tool.

use crate::commands::{Agents, CommandSpec, Size, Tab, Undo};
use crate::drawing::DrawingTab;
use crate::icons::Icon;
use crate::state::{AppAction, AppState};

const DOC: &str = "Click a face, edge or corner for its size, or two for the distance and angle between them";
const BY_HAND: &str = "It answers clicks in the window; the measure tool reads two named faces or edges of a part";

/// The button that opens Measure in a workspace of its own.
fn button(id: &'static str) -> CommandSpec {
    CommandSpec::new(id, "Measure", Icon::Cad("measure"), DOC)
}

fn open(spec: CommandSpec) -> CommandSpec {
    spec.run(|_| AppAction::MeasureEntity).lit(|s: &AppState| s.measure.open).app_only(BY_HAND)
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("measure_entity", "Measure entity", Icon::Measure, "Measure one edge length, face area or straight-edge midpoint")
            .agents(Agents::Tool, "Returns exact or bounded evidence on the current geometry without changing the part. quantity midpoint gives a straight edge's proven midpoint, one enclosure per coordinate.", super::tools::measure_params),
        CommandSpec::new("track", "Track this", Icon::Measure, "Track one edge length, face area or pair scalar")
            .agents(Agents::Mcp, "Stores a persistent reference with an optional check. With entity_b it tracks a pair scalar, as the measure tool reads it. A standing measurement request follows edits or becomes stale. Tracked values cannot drive geometry.", super::tools::track_params)
            .undo(Undo::Step),
        open(button("assembly_measure").assembly().on(Tab::AssemblyInspect, "Measure", Size::Large)),
        open(button("drawing_measure").drawing().on(DrawingTab::Annotate, "Dimension", Size::Small)),
    ]
}
