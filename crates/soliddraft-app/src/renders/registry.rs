//! The export of pictures and videos, in the command registry.

use serde_json::Value;
use soliddraft_assistant::tools::schema::{array, boolean, integer, number, object, one_of, optional, string};

use crate::commands::{Agents, CommandSpec};
use crate::icons::Icon;
use crate::state::AppAction;

fn params() -> Vec<(&'static str, Value)> {
    let point = array(number("millimetres"), "[x, y, z] in the model's frame");
    let camera = object(&[
        ("target", point),
        ("distance", number("How far from the target, in millimetres")),
        ("yaw", number("Degrees about +Z from +X toward +Y")),
        ("pitch", number("Degrees above the XY plane; 90 looks straight down")),
        ("orthographic", optional(boolean("true draws without perspective; false when left out"))),
    ]);
    vec![
        ("path", string("The file to write: .png for a picture, .mp4 or .zip (PNG pictures) otherwise")),
        ("kind", optional(one_of(&["picture", "turntable", "clip"], "picture when left out"))),
        ("width", optional(integer("Pixels; 1920 when left out"))),
        ("height", optional(integer("Pixels; 1080 when left out"))),
        ("seconds", optional(number("How long a turntable takes to go round; 6 when left out"))),
        ("time", optional(number("A picture or a turntable of the assembly as its timeline has it at this second"))),
        ("camera", optional(camera)),
        ("fit", optional(boolean("Move the camera so the model fills the picture; true unless camera is given"))),
    ]
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "export_render",
            "Export picture or video",
            Icon::Save,
            "Export a picture, a turntable or a video of the motion",
        )
        .both()
        .run(|_| AppAction::ExportRender)
        .when(crate::renders::can_export)
        .agents(
            Agents::Mcp,
            "Of the open part or assembly, drawn with the window's display and lighting. A turntable goes once \
             round; a clip is the assembly's timeline, with its camera when it has one, 30 pictures a second. \
             An .mp4 is H.264, made by the system's encoder; on Linux that needs Cisco's encoder, which the \
             user downloads from the export window, so give a .zip when it is missing.",
            params,
        ),
    ]
}
