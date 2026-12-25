//! The files an open assembly writes, in the window and over MCP: Pack and Go (the
//! assembly with every document it references, in a new folder or one zip), and the robot
//! export of [`robot`]. The browser has no folders: there Pack and Go packs the files the
//! page holds into a zip it downloads, and an export downloads its files, several as one
//! zip. The export for Blender is one `.glb` file. What each writes is
//! `soliddraft-assembly`'s and `soliddraft-scene`'s (see `docs/assemblies.md`); this module
//! holds the commands and their dialogs.

pub mod drawing;
#[cfg(not(target_arch = "wasm32"))]
pub mod live_link;
pub(crate) mod registry;
pub mod robot;
pub(crate) mod tools;

use crate::state::{AppState, NoteKind};
use soliddraft_assembly::{PackReport, PackRequest};
use soliddraft_document::DocRef;
use soliddraft_scene::animation::Glb;

/// What the ribbon asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum FilesAction {
    /// Asks for a folder and packs into it; the browser downloads a zip.
    PackAndGo,
    /// Asks for a zip file and packs into it; the browser downloads it.
    PackAndGoZip,
    /// Opens the robot export window.
    RobotExport,
    /// Asks for a file and writes the robot there.
    Export(soliddraft_scene::export::Format),
    /// Asks for a file and writes the assembly there as STEP.
    ExportStep,
    /// Asks for a file and writes the assembly there as .glb, for Blender.
    ExportGlb,
    /// Makes a drawing of the assembly with a BOM and balloons.
    MakeDrawing,
}

/// Why the browser refuses a folder for Pack and Go.
pub const BROWSER_PACK: &str = "The browser has no folders: Pack and Go downloads one zip";

/// Why there is nothing to pack yet.
pub const SAVE_FIRST: &str = "save the assembly first: Pack and Go copies the files as they are saved";

/// The drawing crate's repoint, as Pack and Go takes it.
fn repoint(bytes: &[u8], model: &DocRef) -> Result<Vec<u8>, String> {
    soliddraft_drawing::file::repoint(bytes, model).map_err(|e| e.to_string())
}

/// Packs the open assembly as `request` says, with the drawings of what it packs: into
/// the folder `request.into`, or into the zip file `request.into` when `zip`. The
/// assembly must be saved: Pack and Go copies files. The browser packs the files the page
/// holds and downloads the zip under `request.into`'s name.
pub(crate) fn pack(
    state: &mut AppState,
    mut request: PackRequest,
    drawings: bool,
    zip: bool,
) -> Result<PackReport, String> {
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let root = s.doc.path().ok_or(SAVE_FIRST)?.to_path_buf();
    if s.doc.is_dirty() {
        return Err(SAVE_FIRST.into());
    }
    request.root = root;
    let drawings: Option<soliddraft_assembly::pack::Repoint> = if drawings { Some(&repoint) } else { None };
    if cfg!(target_arch = "wasm32") {
        if !zip {
            return Err(BROWSER_PACK.into());
        }
        let (report, bytes) = pack_held(state, &request, drawings)?;
        crate::platform::write_file(&request.into, &bytes)?;
        return Ok(report);
    }
    request.search.extend(crate::settings::file_locations().search_folders().iter().cloned());
    let packed = if zip {
        soliddraft_assembly::pack_zip(&request, drawings)
    } else {
        soliddraft_assembly::pack_and_go(&request, drawings)
    };
    packed.map_err(|e| e.to_string())
}

/// The open assembly packed from the files the page holds: the assembly as it was opened
/// or last saved, and the files handed over with it, each kept in the revision store.
/// Returns the report, each file's `to` its place in the zip, and the zip's bytes.
pub(crate) fn pack_held(
    state: &AppState,
    request: &PackRequest,
    drawings: Option<soliddraft_assembly::pack::Repoint>,
) -> Result<(PackReport, Vec<u8>), String> {
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let root = state.revisions.fetch(s.doc.id(), &s.doc.revision()).map_err(|_| SAVE_FIRST)?;
    let held = state.assembly.held.iter().filter_map(|d| {
        let bytes = state.revisions.fetch(d.id, &d.revision).ok()?;
        Some((d.path.clone()?, bytes))
    });
    let source = soliddraft_assembly::HeldFiles::new(std::iter::once((request.root.clone(), root)).chain(held));
    let pack = soliddraft_assembly::gather(request, &source, drawings).map_err(|e| e.to_string())?;
    let bytes = pack.zip().map_err(|e| e.to_string())?;
    Ok((pack.report(std::path::Path::new("")), bytes))
}

/// Writes the open assembly and its timeline to `path` as a `.glb` file, and returns what it
/// holds with what to say about it. In the browser the file downloads.
pub(crate) fn export_glb(state: &mut AppState, path: &std::path::Path) -> Result<(Glb, String), String> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb")) {
        return Err("the path must end in .glb".into());
    }
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let mut made = soliddraft_scene::animation::glb(&mut s.doc).map_err(|e| crate::geometry_message::for_user(&e))?;
    for note in &mut made.notes {
        *note = crate::geometry_message::for_user(note);
    }
    crate::platform::write_file(path, &made.bytes)?;
    let said = glb_said(&made, path);
    Ok((made, said))
}

/// The frames a second a new Blender scene counts in.
const BLENDER_FRAMES: f64 = 24.0;

/// What was written, and what Blender does not take from the file. What has to be done there
/// comes first: the status bar shows the start of a long note.
fn glb_said(made: &Glb, path: &std::path::Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let parts = made.parts.len();
    let wrote = format!("Wrote {name} with {parts} part{}.", if parts == 1 { "" } else { "s" });
    let camera = "select the camera that came with the file and choose View > Cameras > Set Active Object as Camera";
    let end = (made.length * BLENDER_FRAMES).ceil();
    let seconds = trimmed(made.length);
    let length = format!("set the end frame to {end} ({seconds} s at {BLENDER_FRAMES} frames a second)");
    let mut said = match (made.camera.is_some(), made.length > 0.0) {
        (true, true) => format!(
            "Set the camera and length in Blender. {wrote} Blender plays the motion at once, but takes neither \
             from the file: {camera}, and {length}."
        ),
        (false, true) => format!(
            "Set the length in Blender. {wrote} Blender plays the motion at once, but does not take the length \
             from the file: {length}."
        ),
        (true, false) => {
            format!("Set the camera in Blender. {wrote} Blender does not look through it by itself: {camera}.")
        }
        (false, false) => wrote,
    };
    for note in &made.notes {
        said += &format!(" {note}.");
    }
    said
}

/// Four places at most, and none that say nothing: 7, not 7.0000.
fn trimmed(seconds: f64) -> String {
    let text = format!("{seconds:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The name a zip of the open assembly gets: the assembly's file name with `.zip`.
fn zip_name(state: &AppState) -> String {
    let s = state.assembly.session.as_ref();
    let stem = s.and_then(|s| s.doc.path()).and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned());
    format!("{}.zip", stem.unwrap_or_else(|| s.map(|s| s.doc.assembly().name.clone()).unwrap_or_default()))
}

/// Says what Pack and Go wrote.
fn packed_note(state: &mut AppState, packed: Result<PackReport, String>, place: &std::path::Path) {
    match packed {
        Ok(report) => state.note(format!("Packed {} files into {}", report.files.len(), place.display()), NoteKind::Ok),
        Err(e) => state.note(e, NoteKind::Error),
    }
}

pub fn apply(state: &mut AppState, action: FilesAction) {
    match action {
        FilesAction::MakeDrawing => {
            // The drawing lists the bill the panel is set to.
            let bom = state.assembly.report.view;
            let request = drawing::AssemblyDrawingRequest { bom, ..Default::default() };
            if let Err(e) = drawing::start_drawing(state, &request) {
                state.note(e, NoteKind::Error);
            }
        }
        // The browser has no folder to pick: it downloads the zip.
        FilesAction::PackAndGo if !cfg!(target_arch = "wasm32") => {
            let Some(into) = crate::platform::pick_folder("Pack and Go into an empty folder") else { return };
            let request = PackRequest { into: into.clone(), ..PackRequest::default() };
            let packed = pack(state, request, true, false);
            packed_note(state, packed, &into);
        }
        FilesAction::PackAndGo | FilesAction::PackAndGoZip => {
            let name = zip_name(state);
            let Some(into) = crate::platform::save_path("Pack and Go into a zip", "Zip archive", "zip", &name) else {
                return;
            };
            let request = PackRequest { into: into.clone(), ..PackRequest::default() };
            let packed = pack(state, request, true, true);
            packed_note(state, packed, &into);
        }
        FilesAction::RobotExport => state.robot_export = Some(robot::Dialog::default()),
        FilesAction::Export(format) => robot::export_to_file(state, format),
        FilesAction::ExportGlb => {
            let Some(s) = state.assembly.session.as_ref() else { return };
            let name = format!("{}.glb", s.doc.assembly().name);
            let Some(path) = crate::platform::save_path("Export for Blender", "glTF binary", "glb", &name) else {
                return;
            };
            match export_glb(state, &path) {
                Ok((_, said)) => state.note(said, NoteKind::Ok),
                Err(e) => state.note(e, NoteKind::Error),
            }
        }
        // The desktop's dispatch writes on a thread of its own instead.
        FilesAction::ExportStep => {
            let Some(path) = crate::step_assembly::export_path(state) else { return };
            let result = crate::step_assembly::export(state, &path);
            crate::step_assembly::export_note(state, result);
        }
    }
}
