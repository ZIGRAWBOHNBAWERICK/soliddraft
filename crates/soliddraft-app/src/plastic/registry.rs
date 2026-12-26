//! Plastic part command registry rows.

use serde_json::Value;
use soliddraft_assistant::tools::schema::{array, boolean, non_empty_array, number, object, one_of, optional, string};

use super::PlasticKind;
use crate::app::{BodyAction, EditorAction};
use crate::command_tools::point;
use crate::commands::{Agents, CommandSpec, Rank, Undo, after_field, editing, field_open, has_body};
use crate::icons::Icon;
use crate::state::{AppAction, AppState, EditorParams, RibbonTab};

/// The ribbon group of the plastic part commands.
const PANEL: &str = "Plastic";

fn parting_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "plane",
            optional(string(
                "An origin plane, a reference plane's name or a flat face's name; Top when left out of a new one",
            )),
        ),
        ("offset", optional(number("Signed distance along that plane's normal, mm"))),
        ("tilt_x", optional(number("Turns the plane about its own horizontal axis, degrees"))),
        ("tilt_y", optional(number("Then turns it about its own vertical axis, degrees"))),
        ("draft", optional(number("The part's draft, degrees; 1 when left out of a new one"))),
        ("wall", optional(number("The part's wall thickness, mm; 2 when left out of a new one"))),
    ]
}

/// The parameters every feature on the parting plane starts with.
fn stands(feature: &str, start: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("feature", optional(string(&format!("The name of {feature} to change; leave out to add one")))),
        ("start", optional(string(start))),
    ]
}

const ON: &str = "Where it stands: a flat face's name, square to the pull, or `parting` for the parting plane. It rises \
                  away from there. An edit may leave it out";

fn flip() -> (&'static str, Value) {
    ("flip", optional(boolean("On the parting plane: true rises against the plane's normal, false along it")))
}

fn drafts() -> [(&'static str, Value); 2] {
    [
        ("draft", optional(number("Its own draft, degrees; leave out to take the part's"))),
        ("part_draft", optional(boolean("true goes back to the part's draft"))),
    ]
}

fn rib_params() -> Vec<(&'static str, Value)> {
    let mut params = stands("a rib", ON);
    params.push(flip());
    params.extend([
        ("from", optional(point("One end of the rib's centre line"))),
        ("to", optional(point("The other end"))),
        ("height", optional(number("How high it rises, mm"))),
        ("wall_percent", optional(number("Thickness at its foot as a percentage of the wall; 60 when left out"))),
        ("thickness", optional(number("Thickness at its foot in mm, instead of a percentage"))),
        (
            "ends",
            optional(one_of(
                &["into_walls", "as_drawn"],
                "into_walls, the default: it runs on into the first wall each way. as_drawn: it stops where it is drawn",
            )),
        ),
    ]);
    params.extend(drafts());
    params
}

fn boss_params() -> Vec<(&'static str, Value)> {
    let mut params = stands("bosses", ON);
    params.push(flip());
    params.extend([
        ("points", optional(non_empty_array(point("A boss's centre"), "The bosses' centres"))),
        ("diameter", optional(number("Diameter at the foot, mm"))),
        ("height", optional(number("Height, mm"))),
        ("hole_diameter", optional(number("Diameter of the hole in each at its top, mm"))),
        ("hole_depth", optional(number("Depth of the hole from the top, mm"))),
        ("plain", optional(boolean("true takes the hole out"))),
    ]);
    params.extend(drafts());
    params
}

fn lip_params() -> Vec<(&'static str, Value)> {
    let mut params = stands("a lip", "The flat face whose outline it follows, by name. An edit may leave it out");
    params.extend([
        ("width", optional(number("Width at its foot, mm"))),
        ("height", optional(number("Height, mm"))),
        (
            "inset",
            optional(number(
                "From the outline in to the lip's outer side, mm; left out, the wall and the clearance, so it sits just \
                 inside the other part's wall",
            )),
        ),
        ("wall_inset", optional(boolean("true goes back to the inset the wall and the clearance give"))),
        ("clearance", optional(number("Gap to the other part, mm; 0.1 when left out"))),
        ("groove", optional(boolean("true cuts the groove for a lip of these sizes"))),
    ]);
    params.extend(drafts());
    params
}

fn snap_params() -> Vec<(&'static str, Value)> {
    let place = object(&[
        ("point", point("The middle of the hook's foot")),
        ("angle", optional(number("The way the catch points, degrees from the plane's horizontal axis"))),
    ]);
    let mut params = stands("snap hooks", ON);
    params.push(flip());
    params.extend([
        ("places", optional(array(place, "One entry for each hook"))),
        ("width", optional(number("Width across the hook, mm"))),
        ("thickness", optional(number("Thickness the way it bends, mm"))),
        ("length", optional(number("From its foot to the catch, mm"))),
        ("catch", optional(number("How far the catch stands out, mm"))),
        ("lead_in", optional(number("Slope that bends it on the way in, degrees from the pull; 30 when left out"))),
        ("clearance", optional(number("Gap a window leaves round it, mm; 0.1 when left out"))),
        ("window", optional(boolean("true cuts the windows for hooks of these sizes in the other part's wall"))),
    ]);
    params.extend(drafts());
    params
}

/// The `draft_check` tool's parameters.
pub fn check_params() -> Vec<(&'static str, Value)> {
    vec![("angle", optional(number("The least draft to accept, degrees; the part's own when left out")))]
}

fn has_parting(s: &AppState) -> bool {
    s.doc.model().parting().is_some()
}

/// Why a feature that stands on the parting plane cannot be started.
fn needs_parting(s: &AppState) -> Option<String> {
    after_field(s).or_else(|| {
        if !has_body(s) {
            Some("Make the part's wall first".into())
        } else {
            (!has_parting(s)).then(|| "Add a parting plane first".into())
        }
    })
}

fn row(
    kind: PlasticKind,
    doc: &'static str,
    about: &'static str,
    params: fn() -> Vec<(&'static str, Value)>,
) -> CommandSpec {
    let spec = CommandSpec::new(kind.command(), kind.title(), kind.icon(), doc);
    let spec = spec.on(RibbonTab::Solid, PANEL, Rank::Sometimes).outside_sketch();
    let spec = match kind {
        PlasticKind::Rib => {
            spec.run(|_| AppAction::Body(BodyAction::StartPlastic(PlasticKind::Rib))).lit(|s| lit(s, PlasticKind::Rib))
        }
        PlasticKind::Boss => spec
            .run(|_| AppAction::Body(BodyAction::StartPlastic(PlasticKind::Boss)))
            .lit(|s| lit(s, PlasticKind::Boss)),
        PlasticKind::Lip => {
            spec.run(|_| AppAction::Body(BodyAction::StartPlastic(PlasticKind::Lip))).lit(|s| lit(s, PlasticKind::Lip))
        }
        PlasticKind::Snap => spec
            .run(|_| AppAction::Body(BodyAction::StartPlastic(PlasticKind::Snap)))
            .lit(|s| lit(s, PlasticKind::Snap)),
    };
    spec.when(|s| field_open(s) && has_body(s) && has_parting(s))
        .hint(needs_parting)
        .agents(Agents::Verb, about, params)
        .undo(Undo::Step)
}

fn lit(s: &AppState, kind: PlasticKind) -> bool {
    s.editor.as_ref().is_some_and(|e| matches!(&e.params, EditorParams::Plastic(form) if form.part.kind() == kind))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "parting_plane",
            "Parting plane",
            Icon::PartingPlane,
            "Set where the mould parts, with the part's draft and wall",
        )
        .on(RibbonTab::Solid, PANEL, Rank::Sometimes)
        .outside_sketch()
        // A part has one, so the command opens it when it is there.
        .run(|s| match s.doc.model().parting() {
            Some((id, _)) => AppAction::Editor(EditorAction::EditFeature(u64::from(id.0))),
            None => AppAction::Body(BodyAction::StartParting),
        })
        .when(field_open)
        .lit(|s| editing(s, |p| matches!(p, EditorParams::Parting(_))))
        .hint(after_field)
        .agents(
            Agents::Verb,
            "A part has one; the command changes it when it is there. Its normal is the pull. Sketches can lie on it, \
             and a formula can read its draft as PartingPlane1.Draft, which a wall's taper follows with `drive`.",
            parting_params,
        )
        .undo(Undo::Step),
        row(
            PlasticKind::Rib,
            "Stiffen the part with a thin drafted wall",
            "It needs a `parting_plane`. It narrows by the draft as it rises.",
            rib_params,
        ),
        row(
            PlasticKind::Boss,
            "Add drafted posts, with or without a screw hole",
            "They need a `parting_plane`. They narrow by the draft as they rise, and their holes going in.",
            boss_params,
        ),
        row(
            PlasticKind::Lip,
            "Add a raised edge that locates another part, or its groove",
            "It needs a `parting_plane`. It follows the face's outline inside, with sharp corners where the outline has them, and \
             goes round the holes in its way.",
            lip_params,
        ),
        row(
            PlasticKind::Snap,
            "Add snap hooks, or the windows they catch in",
            "They need a `parting_plane`. `feature` answers how far the plastic stretches as strain_percent; compare it \
             with what the plastic allows. The same places and sizes with `window` on the other part cut its windows.",
            snap_params,
        ),
    ]
}
