//! Sheet metal command registry rows.

use crate::app::{BodyAction, ProfileAction};
use crate::commands::{Agents, CommandSpec, Rank, Undo, after_field, editing, field_open, no_profile};
use crate::document::FeatureKind;
use crate::icons::Icon;
use crate::sheet_metal::tools::is_sheet_metal;
use crate::state::{AppAction, AppState, EditorParams, ProfileFeature, RibbonTab};
use serde_json::Value;
use soliddraft_assistant::tools::schema::{
    array, boolean, described, non_empty_array, number, object, one_of, optional, string,
};

fn bend_table() -> Value {
    let row = object(&[
        ("thickness", number("Sheet thickness, mm")),
        ("radius", number("Inside radius, mm")),
        ("angle", number("How far the sheet is bent, in degrees; 90 for a square corner")),
        ("value", number("The deduction or allowance, mm")),
    ]);
    described(
        object(&[
            (
                "measure",
                optional(one_of(
                    &["deduction", "allowance"],
                    "deduction, the default: how much shorter the flat sheet is than the two outside lengths. \
                     allowance: the flat length the bend takes up",
                )),
            ),
            ("rows", non_empty_array(row, "One row per measured bend")),
        ]),
        "Measured bends, which replace the K factor",
    )
}

fn sheet() -> [(&'static str, Value); 5] {
    [
        ("radius", number("Inside bend radius for the whole part, mm, greater than 0")),
        ("k_factor", optional(number("K factor from 0 to 1; 0.44 when left out of a new part"))),
        ("bend_table", optional(bend_table())),
        ("width", optional(number("Width of an open profile's strip along the sketch normal, mm"))),
        ("flip", optional(boolean("true puts the thickness on the other side of the sketch"))),
    ]
}

fn base_flange_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        ("sketch", string("The sketch's name, or `previous` for the sketch an earlier line made")),
        ("thickness", number("Sheet thickness for the whole part, mm, greater than 0")),
    ];
    params.extend(sheet());
    params
}

fn edit_base_flange_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        ("feature", string("The base flange's name")),
        ("thickness", number("Sheet thickness for the whole part, mm, greater than 0")),
    ];
    params.extend(sheet());
    params.push(("clear_bend_table", boolean("true removes the bend table, so the K factor counts again")));
    params.into_iter().map(|(name, schema)| (name, if name == "feature" { schema } else { optional(schema) })).collect()
}

fn flange_shape() -> [(&'static str, Value); 9] {
    [
        ("between", optional(array(string("A face's name"), "Instead of `edge`: the two faces that meet at the edge"))),
        (
            "length_from",
            optional(one_of(
                &["outside", "flat"],
                "What length measures. outside, the default: to the outside of the bend. flat: only the straight part",
            )),
        ),
        ("angle", optional(number("How far the sheet is bent, in degrees; 90 when left out"))),
        ("radius", optional(number("Inside radius, mm, when it is not the part's"))),
        (
            "offset",
            optional(number(
                "Where the flange starts, mm from the edge's left end, seen from the base flange's upper side with \
                 the flange pointing away",
            )),
        ),
        ("width", optional(number("Width along the edge, mm; the rest of the edge when left out"))),
        (
            "setback",
            optional(number(
                "How far in from the edge the bend starts, mm; left out, the outside of the part stays at the edge",
            )),
        ),
        (
            "relief",
            optional(described(
                object(&[
                    ("width", number("Across the edge, mm")),
                    ("depth", number("In from the edge, mm; past the start of the bend")),
                ]),
                "The square notch at each end that has sheet beside it; sized from the thickness when left out",
            )),
        ),
        ("flip", optional(boolean("true folds away from the face the edge is on"))),
    ]
}

fn edge_flange_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        ("edge", optional(string("A straight outside edge's name, on the face to fold towards"))),
        ("length", number("Flange length, mm, greater than 0")),
    ];
    params.extend(flange_shape());
    params
}

fn edit_edge_flange_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        ("feature", string("The edge flange's name")),
        ("edge", optional(string("Another edge to fold from"))),
        ("length", optional(number("Flange length, mm, greater than 0"))),
    ];
    params.extend(flange_shape());
    params.push((
        "reset",
        optional(array(
            one_of(&["radius", "width", "setback", "relief"], "A setting"),
            "Settings to put back to what they are when left out of a new flange",
        )),
    ));
    params
}

/// The ribbon group of the sheet metal commands.
const PANEL: &str = "Sheet metal";

fn has_flange(s: &AppState) -> bool {
    is_sheet_metal(&s.doc)
}

/// Why no base flange can be started: a part takes one, a suppressed or rolled back one
/// included, and it is the first solid of its body.
fn base_flange_refusal(s: &AppState) -> Option<&'static str> {
    if s.doc.features.iter().any(|f| matches!(f.kind, FeatureKind::BaseFlange(_))) {
        return Some("This part already has a base flange");
    }
    s.doc.model().base_flange_refusal(s.doc.active_body)
}

/// Why a command that works on a sheet metal part is off.
fn needs_flange(s: &AppState) -> Option<String> {
    (!has_flange(s)).then(|| "Start with a base flange".into())
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = CommandSpec::new;
    let tile = |id, label, icon, doc| {
        CommandSpec::new(id, label, icon, doc).on(RibbonTab::Solid, PANEL, Rank::Sometimes).outside_sketch()
    };
    vec![
        row("base_flange", "Base flange", Icon::BaseFlange, "Start a sheet metal part from a sketch")
            .on(RibbonTab::Solid, PANEL, Rank::Sometimes)
            .on(RibbonTab::Sketch, "Create", Rank::Rare)
            .run(|_| AppAction::Profile(ProfileAction::BaseFlange))
            .when(|s| no_profile(s).is_none() && base_flange_refusal(s).is_none())
            .lit(|s| {
                editing(s, |p| {
                    matches!(p, EditorParams::BaseFlange(_) | EditorParams::PickSketch(ProfileFeature::BaseFlange))
                })
            })
            .hint(|s| no_profile(s).or_else(|| base_flange_refusal(s).map(Into::into)))
            .agents(
                Agents::Verb,
                "A closed outline makes a flat plate. An open chain of lines makes a strip with a bend at each corner \
                 and needs a width. A part has one base flange, and its thickness, inside radius and K factor or bend \
                 table hold for every flange.",
                base_flange_params,
            )
            .undo(Undo::Step),
        row("edit_base_flange", "Edit base flange", Icon::BaseFlange, "Change the sheet settings of a sheet metal part")
            .agents(
                Agents::Verb,
                "Only supplied settings change. Every flange and the flat pattern follow.",
                edit_base_flange_params,
            )
            .undo(Undo::Step),
        tile("edge_flange", "Edge flange", Icon::EdgeFlange, "Fold a flange from a straight edge of the sheet")
            .run(|_| AppAction::Body(BodyAction::StartEdgeFlange))
            .when(|s| field_open(s) && has_flange(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::EdgeFlange(_))))
            .hint(|s| after_field(s).or_else(|| needs_flange(s)))
            .agents(
                Agents::Verb,
                "Name the edge with `edge` or `between`. The flange folds towards the face the edge is on.",
                edge_flange_params,
            )
            .undo(Undo::Step),
        row("edit_edge_flange", "Edit edge flange", Icon::EdgeFlange, "Change an edge flange's size, angle, position or relief")
            .agents(Agents::Verb, "Only supplied settings change.", edit_edge_flange_params)
            .undo(Undo::Step),
        tile("flatten", "Flatten", Icon::Flatten, "See the flat pattern before exporting it")
            .run(|_| AppAction::Flatten)
            .when(has_flange)
            .hint(needs_flange)
            .lit(|s| s.flat_view.is_some())
            .app_only("It shows the flat pattern on screen; agents and scripts read it with flat_pattern"),
        row("flat_pattern", "Flat pattern", Icon::BaseFlange, "Unfold the sheet metal part as it is now").agents(
            Agents::Tool,
            "Returns the size, the outline, the holes and every bend line with its direction, angle and radius, in \
             millimetres from the pattern's lower left corner, seen from the base flange's upper side. Changes nothing.",
            Vec::new,
        ),
        tile("export_flat_dxf", "Export flat pattern as DXF", Icon::Save, "Export the flat pattern as a full-size DXF")
            .tile("Flat DXF")
            .run(|_| AppAction::ExportFlatDxf { path: None })
            .when(has_flange)
            .hint(needs_flange)
            .agents(
                Agents::Mcp,
                "In millimetres. The outline and holes are on layer OUTLINE, the bend lines on BEND_UP and BEND_DOWN.",
                crate::app_tools::dxf_path_params,
            ),
    ]
}
