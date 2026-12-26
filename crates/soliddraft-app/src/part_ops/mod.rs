//! Replace, mirror and pattern in the window and for agents. The operations are
//! `soliddraft-assembly`'s (see `docs/assemblies.md`); this module holds the commands,
//! the panel, the mirror preview and the tools, which all go through the three functions
//! here so that they do the same.

pub(crate) mod panel;
pub(crate) mod preview;
pub(crate) mod registry;
pub(crate) mod tools;

use crate::assembly::AssemblySession;
use crate::state::{AppState, NoteKind};
use soliddraft_assembly::{
    ComponentId, EndpointSelector, FaceSelector, MirrorChoice, MirrorPlane, Mirrored, OccurrencePath, PatternId,
    PatternRule, Publish, Replaced,
};
use soliddraft_model::FaceRef;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use panel::Draft;

/// Which operation the panel is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Replace,
    Mirror,
    /// A new pattern.
    Pattern,
    EditPattern(PatternId),
    /// Meshes made into parts with real faces ([`crate::to_solid`]).
    ToSolid,
}

/// What the panel, the ribbon and the menus ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum PartOpsAction {
    /// Opens the panel, or closes it when it shows the same operation.
    Open(Operation),
    /// Opens Convert to solid for this occurrence, wherever it is.
    ToSolid(OccurrencePath),
    Close,
    /// Replaces the chosen component with this file, asking for one when `None`.
    Replace(Option<PathBuf>),
    /// Replaces the chosen component with a file handed to the page, by name.
    ReplaceHeld(String),
    /// Mirrors as the panel says.
    Mirror,
    /// Makes or changes the pattern as the panel says.
    Pattern,
    DeletePattern(PatternId),
    /// A face clicked in the view while the mirror panel wants a plane.
    PickFace(OccurrencePath, String),
}

pub fn apply(state: &mut AppState, action: PartOpsAction) {
    match action {
        PartOpsAction::Open(operation) => open(state, operation),
        PartOpsAction::ToSolid(path) => {
            state.assembly.part_ops.open = None;
            open(state, Operation::ToSolid);
            crate::to_solid::opened(state, Some(path));
        }
        PartOpsAction::Close => close(state),
        PartOpsAction::Replace(file) => {
            let file = file.or_else(|| {
                crate::platform::open_paths(
                    "Replace with",
                    "SolidDraft parts and assemblies",
                    &[crate::file::EXTENSION, soliddraft_document::kind::ASSEMBLY_EXTENSION],
                )
                .and_then(|files| files.into_iter().next())
            });
            if let Some(file) = file {
                replace_chosen(state, With::File(file));
            }
        }
        PartOpsAction::ReplaceHeld(name) => replace_chosen(state, With::Held(name)),
        PartOpsAction::Mirror => panel::mirror(state),
        PartOpsAction::Pattern => panel::pattern(state),
        PartOpsAction::DeletePattern(id) => match delete_pattern(state, id) {
            Ok(()) => {
                close(state);
                state.note("Deleted the pattern", NoteKind::Ok);
            }
            Err(e) => state.note(e, NoteKind::Error),
        },
        PartOpsAction::PickFace(path, name) => panel::pick_face(state, path, &name),
    }
}

fn open(state: &mut AppState, operation: Operation) {
    if state.assembly.part_ops.open == Some(operation) {
        return close(state);
    }
    let Some(session) = state.assembly.session.as_ref() else { return };
    let draft = panel::Draft::opened(session, operation);
    state.assembly.part_ops = draft;
    state.assembly.mate.open = false;
    state.assembly.interference.open = false;
    state.assembly.configure.open = false;
    state.assembly.form.open = false;
    state.assembly.report.open = None;
    if operation == Operation::ToSolid {
        crate::to_solid::opened(state, None);
    }
    // Where the property area is a sheet, as in the browser, the panel opens it.
    state.options_details = true;
}

pub(crate) fn close(state: &mut AppState) {
    state.assembly.part_ops = Default::default();
    state.options_details = false;
}

fn replace_chosen(state: &mut AppState, with: With) {
    let every = state.assembly.part_ops.every_copy;
    let chosen = state.assembly.session.as_ref().map(chosen_components).transpose();
    let result = chosen.and_then(|chosen| match chosen.as_deref() {
        Some([component]) => replace(state, *component, with, every),
        _ => Err("choose one component to replace".into()),
    });
    match result {
        Ok(done) => {
            close(state);
            state.note(replaced_words(&done), if done.unresolved.is_empty() { NoteKind::Ok } else { NoteKind::Info });
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// What a Replace says.
pub(crate) fn replaced_words(done: &Replaced) -> String {
    let n = done.components.len();
    let mut said = format!("Replaced {n} component{}", if n == 1 { "" } else { "s" });
    if !done.unresolved.is_empty() {
        said = format!("{said}. These mates need fixing: {}", done.unresolved.join(", "));
    }
    crate::assembly::with_notes(said, &done.notes)
}

/// The assembly's own components at `paths`: a pattern's copy stands for its original.
pub(crate) fn components_of(paths: &[OccurrencePath]) -> Result<Vec<ComponentId>, String> {
    let mut out = Vec::new();
    for path in paths {
        match path.steps() {
            [step] => {
                if !out.contains(&step.component) {
                    out.push(step.component);
                }
            }
            _ => return Err("choose components of this assembly, not parts inside a sub-assembly".into()),
        }
    }
    Ok(out)
}

/// The components chosen in the tree or the view.
pub(crate) fn chosen_components(session: &AssemblySession) -> Result<Vec<ComponentId>, String> {
    let chosen: Vec<OccurrencePath> =
        if session.chosen.is_empty() { session.selected.iter().cloned().collect() } else { session.chosen.clone() };
    components_of(&chosen)
}

/// The file a replacement comes from.
pub(crate) enum With {
    File(PathBuf),
    /// A file handed to the page, by name.
    Held(String),
}

pub(crate) fn replace(
    state: &mut AppState,
    component: ComponentId,
    with: With,
    every_copy: bool,
) -> Result<Replaced, String> {
    crate::assembly::refresh(state);
    let held = match &with {
        With::File(_) => None,
        With::Held(name) => {
            let held = state.assembly.held.iter().find(|d| file_name(d.path.as_deref()) == *name);
            let held = held.ok_or_else(|| format!("{name} has not been uploaded"))?;
            let bytes = state.revisions.fetch(held.id, &held.revision).map_err(|e| e.to_string())?;
            Some((PathBuf::from(name), bytes))
        }
    };
    let (path, bytes) = match with {
        With::File(path) => {
            let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            (path, bytes)
        }
        With::Held(_) => held.ok_or("no file")?,
    };
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let reference = s.doc.reference_to(&path, &bytes).map_err(|e| e.to_string())?;
    let done = s.doc.replace(component, reference, every_copy).map_err(refusal_words)?;
    s.doc.finish_loading();
    s.select(Some(component.into()));
    Ok(done)
}

fn file_name(path: Option<&Path>) -> String {
    path.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A refusal as people read it.
pub(crate) fn refusal_words(e: soliddraft_assembly::EditError) -> String {
    crate::geometry_message::for_user(&e.to_string())
}

/// Files kept while there is no folder for them.
#[derive(Default)]
struct PageFiles(Vec<(PathBuf, Vec<u8>)>);

impl Publish for PageFiles {
    fn publish(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        self.0.push((path.to_path_buf(), bytes.to_vec()));
        Ok(())
    }

    fn withdraw(&mut self, path: &Path, _bytes: &[u8]) {
        self.0.retain(|(p, _)| p != path);
    }
}

pub(crate) fn mirror(
    state: &mut AppState,
    plane: &MirrorPlane,
    items: &[(ComponentId, MirrorChoice)],
    inner: &BTreeMap<OccurrencePath, MirrorChoice>,
) -> Result<Mirrored, String> {
    crate::assembly::refresh(state);
    let mut page = PageFiles::default();
    let held = crate::assembly::members::no_folder(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let done = if held {
        s.doc.mirror(plane, items, inner, &mut page)
    } else {
        s.doc.mirror(plane, items, inner, &mut soliddraft_assembly::DiskFiles)
    }
    .map_err(refusal_words)?;
    s.doc.finish_loading();
    s.chosen = done.components.iter().map(|c| (*c).into()).collect();
    s.selected = s.chosen.last().cloned();
    crate::assembly::keep_files(state, &page.0)?;
    Ok(done)
}

/// The face a viewport pick or a tool names, as the mirror plane.
pub(crate) fn face_plane(
    state: &mut AppState,
    path: OccurrencePath,
    face: FaceSelector,
) -> Result<MirrorPlane, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    s.doc.face_mirror_plane(&EndpointSelector { path, face }).map_err(refusal_words)
}

/// The face selector for a name a pick carries.
pub(crate) fn picked(name: &str) -> Result<FaceSelector, String> {
    let face: FaceRef = serde_json::from_str(name).map_err(|_| "that face has no lasting name".to_owned())?;
    Ok(FaceSelector::Picked(face))
}

pub(crate) fn put_pattern(
    state: &mut AppState,
    id: Option<PatternId>,
    seeds: Vec<ComponentId>,
    rule: PatternRule,
    skipped: Vec<u32>,
) -> Result<PatternId, String> {
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let id = s.doc.put_pattern(id, seeds, rule, skipped).map_err(refusal_words)?;
    s.doc.finish_loading();
    Ok(id)
}

pub(crate) fn delete_pattern(state: &mut AppState, id: PatternId) -> Result<(), String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    s.doc.delete_pattern(id).map_err(refusal_words)?;
    s.doc.finish_loading();
    s.select(None);
    Ok(())
}
