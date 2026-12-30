//! Manufacturing information command registry rows.

use crate::commands::{Agents, CommandSpec, Rank, Undo};
use crate::icons::Icon;
use crate::state::{AppAction, RibbonTab};
use serde_json::Value;
use soliddraft_assistant::tools::schema::{
    any_of, array, boolean, described, integer, number, object, one_of, optional, string,
};

fn segment() -> Value {
    object(&[
        ("value_mm", string("Explicit total zone diameter in mm, as a decimal")),
        ("diameter_zone", boolean("Must be true for this axis control")),
        ("material", optional(one_of(&["regardless", "maximum", "least"], "Feature material condition"))),
        (
            "datums",
            optional(array(
                object(&[
                    ("letter", string("A declared datum")),
                    ("material", optional(one_of(&["regardless", "maximum", "least"], "Datum material boundary"))),
                ]),
                "Ordered datum references, primary first",
            )),
        ),
    ])
}

fn vector(label: &str) -> Value {
    array(number("Coordinate in part axes"), label)
}

fn target() -> Value {
    object(&[
        ("datum", string("Declared datum letter")),
        ("number", integer("Explicit positive target number for this datum")),
        ("face", string("One face in the datum declaration")),
        ("point_mm", vector("Target center: three part coordinates in mm")),
        (
            "kind",
            object(&[
                ("shape", one_of(&["point", "line", "area"], "Target shape")),
                ("length_mm", optional(string("Line only: required full length in mm"))),
                ("direction", optional(vector("Line only: required tangent direction in part axes"))),
                (
                    "area",
                    optional(object(&[
                        ("shape", one_of(&["circular", "rectangular"], "Required area shape")),
                        ("diameter_mm", optional(string("Circular only: required full diameter in mm"))),
                        ("length_mm", optional(string("Rectangular only: required full length in mm"))),
                        ("width_mm", optional(string("Rectangular only: required full width in mm"))),
                        ("direction", optional(vector("Rectangular only: required tangent length axis"))),
                    ])),
                ),
            ]),
        ),
    ])
}

fn position_frame() -> Value {
    object(&[
        ("frame", one_of(&["single", "composite"], "Position frame type")),
        ("segment", optional(described(segment(), "Required for a single frame; omit for a composite"))),
        (
            "projected_zone",
            optional(described(
                object(&[
                    ("height_mm", string("Explicit positive height along the outward axis, in mm")),
                    ("direction", vector("Explicit outward direction in part axes")),
                    ("entry_faces", array(string("Planar entry face name"), "One per feature, in order")),
                ]),
                "Single frames only",
            )),
        ),
        ("upper", optional(described(segment(), "Required upper segment of a composite; omit for a single frame"))),
        ("lower", optional(described(segment(), "Required lower segment of a composite; omit for a single frame"))),
    ])
}

fn add_params() -> Vec<(&'static str, Value)> {
    let faces = || array(string("A face name, such as Boss-Extrude1 · End cap"), "The faces of one feature");
    let two = |what| array(faces(), what);
    vec![
        (
            "kind",
            string(
                "datum, datum_target, diameter, radius, hole, distance, slot, width, chamfer, edge_break, basic_angle, tolerance, position_control, finish, knurl or face_note",
            ),
        ),
        ("name", optional(string("The item's name; one is made up when left out"))),
        ("replaces", optional(string("The name of the item this one takes the place of"))),
        ("faces", optional(described(faces(), "Exactly one face name for knurl or face_note"))),
        ("features", optional(two("A pattern: the faces of each feature, such as each of four holes"))),
        ("letter", optional(string("A datum's letter; the next free one when left out"))),
        ("target", optional(target())),
        ("frame", optional(position_frame())),
        ("designation", optional(string("Knurl designation as stated by the user; required for knurl"))),
        ("text", optional(string("Note as written by the user; required for face_note"))),
        ("tolerance", optional(string("A dimension's tolerance: H7, ±0.1, +0.1/0, +0.2/-0.1 or basic"))),
        (
            "design_size",
            optional(string(
                "For a diameter, radius or distance: the design size in mm the user states, as a decimal. It is the nominal: the callout and the files state it, the limits count from it and the model is compared with it. Omit it unless the user gives one",
            )),
        ),
        ("through", optional(boolean("true for a drill that goes through the part"))),
        ("thread", optional(string("A threaded diameter or hole's designation, such as M6x1-6H"))),
        ("pilot_faces", optional(faces())),
        ("head_kind", optional(string("For a compound hole: counterbore or countersink"))),
        ("head_faces", optional(faces())),
        ("drill_depth", optional(string("Explicit blind drill depth in mm, as a decimal; omit to measure"))),
        (
            "thread_depth",
            optional(string("Explicit usable thread depth in mm, as a decimal; requires a thread designation")),
        ),
        ("from_faces", optional(faces())),
        ("from_at", optional(string("Where a distance starts: feature, middle, inner or outer"))),
        ("to_faces", optional(faces())),
        ("to_at", optional(string("Where a distance ends: feature, middle, inner or outer"))),
        ("flats", optional(two("The two flat sides of a slot or width"))),
        ("ends", optional(two("A slot's two round ends"))),
        ("bevel", optional(faces())),
        ("sides", optional(two("The two supports of a chamfer or edge break, reference side first"))),
        ("planes", optional(two("The two planar groups for a basic angle"))),
        ("min_mm", optional(string("Edge break minimum setback in mm, explicitly stated"))),
        ("max_mm", optional(string("Edge break maximum setback in mm, explicitly stated"))),
        ("characteristic", optional(string("A geometric tolerance's characteristic, such as position or flatness"))),
        ("value", optional(string("A geometric tolerance in mm, such as 0.05"))),
        ("diameter_zone", optional(boolean("true when the tolerance zone is a cylinder"))),
        ("material", optional(string("regardless, maximum or least, for a tolerance at a material condition"))),
        ("datums", optional(array(string("A datum letter"), "The datums a tolerance refers to, primary first"))),
        ("roughness", optional(string("A finish's requirement, such as Ra 1.6"))),
        ("process", optional(string("any, removal or no_removal"))),
        ("method", optional(string("A finish's production method, such as Ground"))),
        ("lay", optional(string("The direction of a finish's lay, such as parallel or circular"))),
        ("allowance", optional(string("A finish's machining allowance, such as 0.5"))),
        ("all_around", optional(boolean("true when the finish holds all around the outline"))),
    ]
}

fn list_params() -> Vec<(&'static str, Value)> {
    vec![(
        "face",
        optional(string(
            "A face name: also report how that face stands under the tolerances that name it, control by control",
        )),
    )]
}

fn pdf3d_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("Where to write the file, ending in .pdf"))]
}

fn qif_params() -> Vec<(&'static str, Value)> {
    vec![
        ("path", string("Where to write the file, ending in .qif")),
        ("revision", optional(string("The part revision for the file, only as the user states it"))),
    ]
}

fn stack_params() -> Vec<(&'static str, Value)> {
    vec![(
        "links",
        array(
            object(&[
                ("name", string("The name of a size on one feature or a distance")),
                (
                    "direction",
                    optional(one_of(
                        &["forward", "reverse"],
                        "forward adds the dimension, reverse subtracts it; forward when left out",
                    )),
                ),
            ]),
            "The dimensions to stack, in order",
        ),
    )]
}

fn update_step_params() -> Vec<(&'static str, Value)> {
    vec![(
        "path",
        optional(string(
            "Where to write the updated file, ending in .step or .stp; left out, nothing is written and the answer \
             says what would be",
        )),
    )]
}

fn views_params() -> Vec<(&'static str, Value)> {
    vec![
        ("action", optional(one_of(&["list", "save", "show", "remove"], "What to do; list when left out"))),
        ("name", optional(string("The view's name; required to save, show or remove"))),
        (
            "items",
            optional(array(
                string("An item's name"),
                "To save: the items the view shows; the items in view now when left out",
            )),
        ),
        (
            "camera",
            optional(described(
                object(&[
                    ("target", array(number("Millimetres in part axes"), "The point the view turns about")),
                    ("distance", number("Millimetres from that point to the eye")),
                    ("yaw", number("Radians about +Z, from +X towards +Y")),
                    ("pitch", number("Radians above the XY plane")),
                    ("fov_y", number("The vertical field of view in radians")),
                    ("orthographic", boolean("true for a parallel projection")),
                ]),
                "To save: the pose to keep; the viewport's own when left out",
            )),
        ),
    ]
}

fn remove_params() -> Vec<(&'static str, Value)> {
    vec![("name", string("The item's name"))]
}

fn notes_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "standard",
            optional(string(
                "The dimensioning standard: ASME Y14.5-2018, which a composite position frame needs, or an empty text for ISO 1101",
            )),
        ),
        ("general_tolerance", optional(string("Such as ISO 2768-m; an empty text clears it"))),
        ("material", optional(string("The material as the drawing names it; an empty text clears it"))),
        ("notes", optional(array(string("A note, such as Break sharp edges"), "Every other note of the part"))),
    ]
}

fn answer_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "accept",
            optional(any_of(vec![
                string("\"all\" takes every proposal"),
                array(string("A question id from pmi_interview"), "The questions whose proposals to take"),
            ])),
        ),
        ("material", optional(string("The part's material, which no rule can propose"))),
    ]
}

fn package_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "path",
            string(
                "The STEP file to write, ending in .step; the drawing goes beside it as .pdf and .dxf, and the \
                 inspection plan as .csv and an AS9102 workbook as .xlsx",
            ),
        ),
        ("template", optional(string("The sheet template's id; iso-a3 when left out"))),
        ("inspection", optional(boolean("Write the inspection CSV and AS9102 workbook too; true when left out"))),
        (
            "part_number",
            optional(string("The manufacturing part number for AS9102 Form 1, only as the user states it")),
        ),
        ("revision", optional(string("The part revision for the inspection files, only as the user states it"))),
    ]
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, doc| CommandSpec::new(id, label, Icon::Tolerance, doc);
    vec![
        // The pane has its place on the side rail, below Props, whose button shows and hides
        // it; the command shows it from the command line, the palette and a shortcut.
        row(
            "manufacturing_information",
            "Manufacturing information",
            "Put datums, dimensions, tolerances and finishes on the part's faces",
        )
        .shown(|s| !s.in_sketch() && !s.assembly.is_active() && !s.drawing.is_active())
        .run(|_| AppAction::ShowManufacturingInformation)
        .lit(|s| s.pane_shown(crate::panels::Pane::Pmi))
        .app_only("It shows the Manufacturing information pane; the pmi tools change the same items without it"),
        CommandSpec::new(
            "manufacturing_package",
            "Export manufacturing package",
            Icon::Cad("drawing"),
            "Write the STEP file with its manufacturing information, a drawing of it as PDF and DXF, and its \
             inspection plan as CSV and an AS9102 workbook",
        )
        .tile("Drawing and files")
        .labels(&["Drawing and files"])
        .on(RibbonTab::Inspect, "Annotate", Rank::Sometimes)
        .shown(|s| !s.in_sketch())
        .run(|_| AppAction::ManufacturingPackage)
        .when(|s| s.doc.display_body().is_some() && !s.doc.proof_pending() && s.doc.model().live_bodies().len() == 1)
        .agents(
            Agents::Tool,
            "Writes path (.step) with the part's manufacturing information, a drawing made from it as .pdf and .dxf \
             beside it, and unless inspection is false the inspection plan as .csv and an AS9102 first article \
             workbook as .xlsx. Give part_number and revision only when the user states them. The answer lists what \
             the drawing shows, what it could not show, what overlaps, what is on the drawing but not in the file, \
             and the characteristics that cannot be inspected as they stand. The drawing becomes the active \
             document, in place of an open drawing.",
            package_params,
        )
        .undo(Undo::Replaces),
        row("pmi_add", "Add manufacturing information", "Put a dimension, tolerance or annotation on faces").agents(
            Agents::Tool,
            "Adds an item or replaces the item named in replaces. Nominal sizes are measured from the part. \
             Only specify drill depth, thread depth or limits when the user supplies them. For datum_target and \
             position_control, use only stated intent. Ask for a missing target, datum, material modifier, zone \
             height or direction; do not make it up. Omitted segment and datum materials mean RFS and RMB. \
             For knurl or face_note, ask for the face and the user's designation or text if missing.",
            add_params,
        )
        .undo(Undo::Step),
        row("pmi_remove", "Remove manufacturing information", "Remove one item from the part").agents(
            Agents::Mcp,
            "Removes the named item. A datum a tolerance refers to stays until that tolerance lets go of it.",
            remove_params,
        )
        .undo(Undo::Step),
        row("pmi_notes", "Part notes", "Set the general tolerance, the material note and other notes").agents(
            Agents::Mcp,
            "Sets the notes that apply to the whole part. A field left out keeps its value.",
            notes_params,
        )
        .undo(Undo::Step),
        row(
            "pmi_recognise",
            "Recognise features",
            "List the recognised holes, bosses, slots, recesses, channels and edge treatments",
        )
        .agents(
            Agents::Tool,
            "Reads the features off the body's faces, on a modelled or an imported part: each with its faces, whether \
             it goes through, what it opens onto and its sizes. It is geometry, not a proposal.",
            Vec::new,
        ),
        row("pmi_interview", "Interview", "List what the part's manufacturing information still lacks").agents(
            Agents::Tool,
            "Lists missing design requirements and geometric checks with reasons and stable question IDs. \
             A question without a proposal needs user input; do not choose a requirement from geometry. Nothing is added.",
            Vec::new,
        ),
        row("pmi_answer", "Answer the interview", "Take the interview's proposals as the part's items").agents(
            Agents::Tool,
            "Adds only the proposals named in accept, or all available proposals with accept \"all\", and sets the \
             user's material in one undo step. For unanswered requirements use pmi_add or pmi_notes with user values.",
            answer_params,
        )
        .undo(Undo::Step),
        row("export_3d_pdf", "Export 3D PDF", "Write the part, its saved views and their callouts as a 3D PDF").agents(
            Agents::Mcp,
            "Writes the part as an interactive 3D PDF, in millimetres: its body tessellated at the document's export accuracy, \
             each saved view as a named camera, and in each view the callouts of the items that view shows, each \
             with a leader that ends on the item's own face. A view of the file shows its own callouts and hides \
             the others'. A part with no saved view gets one isometric view of every item. Answers with the \
             triangle count, the mesh accuracy, the bounds and, for each view, the items drawn and any not drawn \
             with the reason. A reader that shows 3D PDF, such as Adobe Acrobat Reader, rotates the part and \
             switches the views; other PDF readers show a notice in its place.",
            pdf3d_params,
        ),
        row("export_qif", "Export QIF", "Write the part's inspection requirements as a QIF 3.0 file").agents(
            Agents::Mcp,
            "Writes the part's datums, sizes, distances, position, flatness and perpendicularity tolerances and Ra \
             finishes as QIF 3.0 inspection requirements, in millimetres, each on its own faces and under the standard the part names (ISO 1101 \
             when it names none). It holds no geometry and no measured results. Give revision only when the user \
             states it. Answers with the standard, the number of requirements written and each one left out, by \
             ID with the reason. It is refused, and nothing is written, when the part has nothing a QIF file holds.",
            qif_params,
        ),
        row("pmi_stack", "Stack dimensions", "Add and subtract picked dimensions with their limits").agents(
            Agents::Mcp,
            "The signed worst-case stack of the picked dimensions, in millimetres. Each stands at the value the part \
             measures for it, with its own numeric limits; a subtracted dimension swaps its limits. Answers with what \
             each adds, signed, at nominal, least and most, and the total. A dimension with a fit class, with no \
             limits or with no value on the part gives an error that names it and no total: none is estimated.",
            stack_params,
        ),
        row("pmi_update_step", "Update imported STEP", "Write changed tolerance values into the imported STEP file")
            .agents(
                Agents::Mcp,
                "For a part imported from a STEP file: writes each geometric tolerance value the part has changed \
                 into the imported file's own records and leaves every other record of that file as it was written. \
                 Answers with the file's name, the records that state each item, and the changes. With nothing \
                 changed the file written is the imported file, byte for byte. It is refused, and nothing is \
                 written, when the file could not then state what the part states: the part's shape changed after \
                 the import, the part holds two imported files, an item was added, removed or changed in more than \
                 its tolerance value, or a record of the file would still show the old value. Use export_step to \
                 write a new file with all of those.",
                update_step_params,
            ),
        row("pmi_views", "Saved views", "Save and show views of the part's manufacturing information").agents(
            Agents::Mcp,
            "Lists the part's saved views, or with action saves, shows or removes one. A view keeps a camera and the \
             names of the items it shows. Showing one puts the viewport's camera there and shows those items and no \
             others. An item a view names that the part no longer has is listed as missing and is never given to \
             another item. Views are saved with the part; they are not undo steps.",
            views_params,
        ),
        row("pmi_list", "List manufacturing information", "List the part's items as a drawing writes them").agents(
            Agents::Tool,
            "Every item with its callout, its faces and what is wrong with it if it does not apply, and the part's notes. \
             With face, also how that face stands under its tolerances: each control in tolerance, out of tolerance or \
             not determined with the reason. It compares the model with the design sizes the part states, never with \
             a made part, and a control with no stated design size is not determined.",
            list_params,
        ),
    ]
}
