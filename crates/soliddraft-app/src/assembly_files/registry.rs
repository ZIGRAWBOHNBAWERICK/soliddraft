//! Pack and Go and export command registry rows.

use crate::assembly::AssemblyAction;
use crate::assembly_files::FilesAction;
use crate::commands::{Agents, CommandSpec, Size, Tab, Undo};
use crate::icons::Icon;
use crate::state::AppAction;
use serde_json::Value;
use soliddraft_assistant::tools::schema::{boolean, optional, string};
use soliddraft_scene::export::Format;

fn pack_params() -> Vec<(&'static str, Value)> {
    vec![
        ("folder", optional(string("The destination folder; it must not exist or be empty"))),
        ("zip", optional(string("In place of folder: the zip file to write, ending in .zip; it must not exist"))),
        ("prefix", optional(string("Put before every copied file's name"))),
        ("suffix", optional(string("Put after every copied file's name, before its extension"))),
        ("flatten", optional(boolean("true puts every file in the folder itself"))),
        ("drawings", optional(boolean("true also packs drawings in the assembly's folder whose model is packed"))),
    ]
}

fn drawing_params() -> Vec<(&'static str, Value)> {
    vec![
        ("template", optional(string("A drawing template id, such as iso-a3; iso-a3 when left out"))),
        (
            "views",
            optional(soliddraft_assistant::tools::schema::array(
                string("isometric, front, top, right, left, back or bottom"),
                "The views, side by side, the first ballooned; the isometric alone when exploded, else isometric and front",
            )),
        ),
        ("exploded", optional(boolean("Show the exploded view; whenever the assembly has one when left out"))),
        ("bom", optional(string("The bill of materials: parts (when left out), top or all"))),
    ]
}

fn step_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("The file to write, ending in .step or .stp"))]
}

fn glb_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("The file to write, ending in .glb"))]
}

/// Asks where to write and exports there, without the window.
fn direct(format: Format) -> AppAction {
    AppAction::Assembly(AssemblyAction::Files(FilesAction::Export(format)))
}

fn export_params(extension: &str) -> (&'static str, Value) {
    let about = match extension {
        "urdf" => "The file to write, ending in .urdf; its meshes go in a folder beside it",
        "xml" => "The file to write, ending in .xml or .mjcf; its meshes go in a folder beside it",
        "sdf" => "The file to write, ending in .sdf; its meshes go in a folder beside it",
        _ => "The file to write, ending in .usda",
    };
    ("path", string(about))
}

fn collision_params() -> Vec<(&'static str, Value)> {
    vec![
        ("part", string("The part's occurrence path, as assembly_robot lists it")),
        ("shape", string("auto, box, cylinder, sphere, hull (one convex shape), hulls (a convex set) or none")),
    ]
}

const EXPORTS: &str = "Parts the mates hold rigid are one link. Joints are what the mates leave free, with limits \
                       from hinge stops, Limit Angle and Limit Distance; a Gear or Linear Coupler makes one \
                       joint follow another. Mass and inertia are the assembly's mass report, so give every part \
                       a material. The result lists the checks and what the format could not carry. The assembly \
                       does not change.";

pub(crate) fn commands() -> Vec<CommandSpec> {
    let row = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).assembly();
    let export = |id, label, doc| row(id, label, Icon::Import, doc).when(|s| s.assembly.is_active());
    vec![
        row(
            "assembly_make_drawing",
            "Make drawing",
            Icon::Cad("drawing"),
            "Make a drawing of the assembly with a bill of materials and balloons",
        )
        .on(Tab::Assembly, "File", Size::Small)
        .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::MakeDrawing)))
        .agents(
            Agents::Mcp,
            "The assembly must be saved. Each part's line work is Catallax's view of that part, placed; hiding \
             between parts is measured on their meshes and labelled approximate; the BOM lists what assembly_bom does, with quantities; each row with a part gets a balloon on the first view. The drawing \
             opens; Rebuild brings it to the assembly later.",
            drawing_params,
        )
        .undo(Undo::Replaces),
        row(
            "assembly_pack_and_go",
            "Pack and Go",
            Icon::Save,
            "Copy the assembly and every file it references into one new folder",
        )
        .on(Tab::Assembly, "File", Size::Small)
        .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::PackAndGo)))
        .agents(
            Agents::Mcp,
            "The assembly must be saved. Give folder or zip. Parts are copied as they are, assemblies written again \
             pointing at the copies, ids kept. Nothing is written unless every reference is found; nothing is \
             replaced.",
            pack_params,
        ),
        row(
            "assembly_pack_and_go_zip",
            "Pack and Go to zip",
            Icon::Save,
            "Copy the assembly and every file it references into one zip",
        )
        .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::PackAndGoZip)))
        .app_only("It asks where to save the zip; assembly_pack_and_go with zip does the same for agents"),
        row(
            "assembly_export_step",
            "Export STEP",
            Icon::Import,
            "Write the assembly as STEP AP242, each part once and each occurrence placed",
        )
        .on(Tab::Assembly, "File", Size::Small)
        .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::ExportStep)))
        .when(|s| s.assembly.is_active())
        .agents(
            Agents::Mcp,
            "Keeps names, part numbers, colours, placements and subassemblies. Suppressed occurrences are left \
             out; the reply names anything that could not be written. The assembly does not change.",
            step_params,
        ),
        export(
            "assembly_export_glb",
            "Export for Blender",
            "Write the assembly as a .glb file with its motion, exploded steps and camera",
        )
        .on(Tab::Assembly, "File", Size::Small)
        .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::ExportGlb)))
        .agents(
            Agents::Mcp,
            "A binary glTF 2.0 file: every part that is shown, by name and in its colour, and one animation of \
             what the timeline does. Blender plays it at once, but its camera and length must be set there by hand; \
             the reply says how. The assembly does not change.",
            glb_params,
        ),
        export("assembly_robot_export", "Robot export", "Check the assembly as a robot and export it")
            .on(Tab::Assembly, "File", Size::Small)
            .run(|_| AppAction::Assembly(AssemblyAction::Files(FilesAction::RobotExport)))
            .app_only("It opens a window; agents use assembly_robot, assembly_set_collision and the exports"),
        export("assembly_robot", "Robot model", "Report the assembly's links, joints, collision shapes and checks")
            .agents(
                Agents::Tool,
                "For the open assembly; writes nothing. The links, joints, limits, collision shapes, mass per link \
                 and checks that the robot exports would write.",
                Vec::new,
            ),
        export("assembly_set_collision", "Collision shape", "Choose a part's collision shape for robot export")
            .agents(Agents::Mcp, "Saved in the assembly. auto lets export pick.", collision_params)
            .undo(Undo::Step),
        export("assembly_export_urdf", "Export URDF", "Write the assembly as a URDF robot with joints from its mates")
            .run(|_| direct(Format::Urdf))
            .agents(Agents::Mcp, EXPORTS, || vec![export_params("urdf")]),
        export("assembly_export_mjcf", "Export MJCF", "Write the assembly as a MuJoCo MJCF model")
            .run(|_| direct(Format::Mjcf))
            .agents(Agents::Mcp, EXPORTS, || vec![export_params("xml")]),
        export("assembly_export_sdf", "Export SDF", "Write the assembly as an SDFormat model")
            .run(|_| direct(Format::Sdf))
            .agents(Agents::Mcp, EXPORTS, || vec![export_params("sdf")]),
        export("assembly_export_usd", "Export USD", "Write the assembly as OpenUSD for the SimReady robot profile")
            .run(|_| direct(Format::Usd))
            .agents(Agents::Mcp, EXPORTS, || vec![export_params("usda")]),
    ]
}
