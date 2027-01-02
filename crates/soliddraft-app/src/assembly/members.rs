//! The parts and sub-assemblies of the open assembly that are in no file yet: what a STEP
//! file brought in, and what an operation made before the assembly's first save. They are
//! held in memory as the browser holds every file, and the first save writes them in a
//! folder beside the assembly. Nothing asks for a folder before that.

use super::{Arriving, AssemblySession, AssemblyState, hold, options, refresh};
use crate::state::{AppState, NoteKind};
use soliddraft_assembly::{AssemblyDocument, AssemblyPackage, HeldMember, Scene};
use soliddraft_document::recovery::{KeptFile, Record};
use soliddraft_document::{DocumentId, RevisionStore};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// True while the open assembly has no folder for the files an operation makes: before its
/// first save, and always in the browser.
pub(crate) fn no_folder(state: &AppState) -> bool {
    cfg!(target_arch = "wasm32") || state.assembly.session.as_ref().is_some_and(|s| s.doc.path().is_none())
}

/// Holds `files`, each a name and its bytes, for the open assembly until it is saved.
pub(crate) fn hold_new(state: &mut AppState, files: &[(String, Vec<u8>)]) {
    for (name, bytes) in files {
        match hold(state, name, bytes) {
            Ok(identity) => {
                state.assembly.unsaved.insert(identity.id);
            }
            Err(e) => state.note(e, NoteKind::Error),
        }
    }
    refresh(state);
}

/// A file name for a held part called `name` that no other held file has.
pub(crate) fn free_name(state: &AppState, name: &str) -> String {
    let taken = |file: &str| {
        let names = state.assembly.held.iter().filter_map(|d| d.path.as_ref()?.file_name());
        names.into_iter().any(|n| n.to_string_lossy().to_lowercase() == file.to_lowercase())
    };
    let file = |name: String| format!("{name}.{}", crate::file::EXTENSION);
    let numbered = (2..).map(|n| file(format!("{name} ({n})")));
    std::iter::once(file(name.to_owned())).chain(numbered).find(|f| !taken(f)).expect("names do not run out")
}

/// Opens the assembly in `root` unsaved, with `files` as the documents it places. `name` is
/// what it came from.
/// `note` is said once it is shown.
pub(crate) fn open(
    state: &mut AppState,
    name: &str,
    root: Vec<u8>,
    files: &[(String, Vec<u8>)],
    note: (String, NoteKind),
) {
    hold_new(state, files);
    if let Ok(identity) = soliddraft_document::identify(std::io::Cursor::new(&root)) {
        state.revisions.record(identity.id, &identity.revision, &root);
    }
    state.note(format!("Opening {name}…"), NoteKind::Info);
    let opening = AssemblyDocument::open_bytes_in_background(root, None, options(state));
    state.assembly.opening.push(Arriving { note: Some(note), ..Arriving::new(PathBuf::from(name), opening) });
}

/// Lets go of the unsaved files no open assembly places.
pub(crate) fn keep_unsaved_of_open(state: &mut AppState) {
    let placed: BTreeSet<DocumentId> =
        crate::tabs::assemblies(state).flat_map(|s| s.doc.store().iter().map(|(_, d)| d.key.document)).collect();
    let AssemblyState { held, unsaved, .. } = &mut state.assembly;
    held.retain(|d| !unsaved.contains(&d.id) || placed.contains(&d.id));
    unsaved.retain(|id| placed.contains(id));
}

/// A document the open assembly shows whose bytes may be in no file, for its recovery copy.
pub(crate) struct Wanted {
    file: KeptFile,
    /// Where its reference has it: with this revision in that file, the copy needs none.
    path: Option<PathBuf>,
}

/// The documents `session` shows, to be read by [`kept_files`] on the writer's thread. `window` has
/// the files the window holds.
pub(crate) fn wanted_files(session: &AssemblySession, window: &AssemblyState) -> Vec<Wanted> {
    let mut pinned = session.doc.pinned();
    let placed: BTreeSet<DocumentId> = pinned.keys().map(|(id, _)| *id).collect();
    let mut wanted = Vec::new();
    for held in window.held.iter().filter(|held| placed.contains(&held.id)) {
        pinned.remove(&(held.id, held.revision.clone()));
        let name = held.path.as_ref().and_then(|p| p.file_name()).unwrap_or_default();
        let file = KeptFile {
            id: held.id,
            revision: held.revision.clone(),
            name: name.to_string_lossy().into_owned(),
            held: true,
            unsaved: window.unsaved.contains(&held.id),
            bytes: Arc::default(),
        };
        wanted.push(Wanted { file, path: None });
    }
    wanted.extend(pinned.into_iter().map(|((id, revision), path)| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let file = KeptFile { id, revision, name, held: false, unsaved: false, bytes: Arc::default() };
        Wanted { file, path: Some(path) }
    }));
    wanted
}

/// Those of `wanted` that no file has, with their bytes from `revisions`. One that was never saved
/// has to be there: a copy without it would lose it unsaid.
pub(crate) fn kept_files(wanted: Vec<Wanted>, revisions: &dyn RevisionStore) -> Result<Vec<KeptFile>, String> {
    let in_file = |w: &Wanted| {
        let saved = w.path.as_ref().and_then(|path| soliddraft_document::identify_file(path).ok());
        saved.is_some_and(|saved| saved.id == w.file.id && saved.revision == w.file.revision)
    };
    let kept =
        wanted.into_iter().filter(|w| !in_file(w)).filter_map(|w| match revisions.fetch(w.file.id, &w.file.revision) {
            Ok(bytes) => Some(Ok(KeptFile { bytes: bytes.into(), ..w.file })),
            Err(e) if w.file.unsaved => Some(Err(format!("{}: {e}", w.file.name))),
            Err(_) => None,
        });
    kept.collect()
}

/// The assembly a recovery copy holds, unsaved, with the documents kept in it held again. One
/// that cannot be read leaves the session as it was.
pub(crate) fn recovered(state: &mut AppState, record: &Record, bytes: &[u8]) -> Result<AssemblySession, String> {
    let before = (state.assembly.held.clone(), state.assembly.unsaved.clone());
    let opened = (|| {
        for file in &record.files {
            state.revisions.record(file.id, &file.revision, &file.bytes);
            if file.held {
                hold(state, &file.name, &file.bytes)?;
            }
            if file.unsaved {
                state.assembly.unsaved.insert(file.id);
            }
        }
        state.revisions.record(record.id, &record.revision, bytes);
        let package = AssemblyPackage::from_bytes(bytes).map_err(|e| e.to_string())?;
        AssemblyDocument::open_package(package, record.path.as_deref(), options(state)).map_err(|e| e.to_string())
    })();
    if opened.is_err() {
        (state.assembly.held, state.assembly.unsaved) = before;
    }
    let mut doc = opened?;
    doc.recovered();
    let scene = Scene::new(&mut doc);
    Ok(AssemblySession::new(doc, scene))
}

/// The held files a save may have to write, with their bytes: those in no file yet, or `all` of
/// them for a page, which cannot know what is beside the file it downloads.
fn held_files(state: &AppState, all: bool) -> Vec<HeldMember> {
    let held = state.assembly.held.iter().filter(|d| all || state.assembly.unsaved.contains(&d.id));
    held.filter_map(|d| {
        let name = d.path.as_ref()?.file_name()?.to_string_lossy().into_owned();
        Some(HeldMember { id: d.id, name, bytes: state.revisions.fetch(d.id, &d.revision).ok()? })
    })
    .collect()
}

/// The name the first save offers, without its extension: the imported file's own, or the
/// assembly's.
pub(crate) fn offered_name(doc: &AssemblyDocument) -> String {
    let assembly = doc.assembly();
    let record = assembly.import.as_ref().and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
    let file = record.and_then(|record| {
        // A STEP file's record has the name without its extension, a scene's the file's own.
        let scene = record["source"]["file"].as_str().and_then(|f| Path::new(f).file_stem()?.to_str());
        record["file"].as_str().or(scene).filter(|f| !f.is_empty()).map(str::to_owned)
    });
    file.unwrap_or_else(|| soliddraft_assembly::step::file_stem(doc.name()))
}

/// Saves the open assembly to `path`, or to its own file, with the parts that are in no
/// file yet in a new folder beside it. The browser downloads it as one zip with every file it
/// places that the page holds, each time it is saved. Returns the assembly's file and how many
/// others were written with it.
pub(crate) fn save(state: &mut AppState, path: Option<&Path>) -> Result<(PathBuf, usize), String> {
    let held = held_files(state, cfg!(target_arch = "wasm32"));
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let own = s.doc.path().map(Path::to_path_buf);
    let out = path.map(Path::to_path_buf).or(own).ok_or("the assembly has no file yet; choose where to save it")?;
    // The page cannot see what is in the folder a download goes to.
    let taken = |folder: &Path| !cfg!(target_arch = "wasm32") && folder.exists();
    let members = s.doc.member_files(&out, &held, taken).unwrap_or_default();
    #[cfg(target_arch = "wasm32")]
    let mut written = None;
    #[cfg(target_arch = "wasm32")]
    let saved = s.doc.save_placing(Some(&out), &members.places(), |path, bytes| {
        written = Some(bytes.to_vec());
        let files = members.files.iter().map(|(_, path, bytes)| (path.clone(), bytes.clone()));
        let files = files.chain([(path.to_path_buf(), bytes.to_vec())]).collect();
        crate::platform::write_export(path, files).map_err(|e| std::io::Error::other(e).into())
    });
    #[cfg(not(target_arch = "wasm32"))]
    let saved = if members.files.is_empty() { s.doc.save(Some(&out)) } else { s.doc.save_with_members(&out, &members) };
    let saved = saved.map_err(|e| format!("cannot save the assembly: {e}"))?;
    #[cfg(not(target_arch = "wasm32"))]
    let written = std::fs::read(&saved).ok();
    if let Some(bytes) = written {
        state.revisions.record(s.doc.id(), &s.doc.revision(), &bytes);
        #[cfg(target_arch = "wasm32")]
        crate::documents_browser::remember(
            &saved.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            soliddraft_document::DocKind::Assembly,
            &bytes,
        );
        // Another assembly the page has may place it.
        #[cfg(target_arch = "wasm32")]
        if let Some(held) = state.assembly.held.iter_mut().find(|held| held.id == s.doc.id()) {
            held.revision = s.doc.revision();
        }
    }
    let places = members.places();
    state.assembly.unsaved.retain(|id| !places.contains_key(id));
    #[cfg(not(target_arch = "wasm32"))]
    {
        // They are files like any other from here on, the part tab's included.
        state.assembly.held.retain(|d| !places.contains_key(&d.id));
        if state.doc.path.is_none()
            && let Some(file) = places.get(&state.doc.model().id())
        {
            state.doc.path = Some(file.clone());
        }
    }
    refresh(state);
    Ok((saved, places.len()))
}

/// What a save comes to, for the status bar.
pub(crate) fn saved_words(saved: &Path, parts: usize) -> String {
    let files = if parts == 1 { "file" } else { "files" };
    match (parts, cfg!(target_arch = "wasm32")) {
        (0, _) => format!("Saved {}", saved.display()),
        (_, true) => format!("Saved {} with its {parts} {files}", saved.with_extension("zip").display()),
        (_, false) => format!("Saved {} with its {parts} {files} beside it", saved.display()),
    }
}

/// Opens an assembly a page saved with its files as one zip: the assembly on its own at the
/// top, what it places in folders.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn open_zip(state: &mut AppState, name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Read;
    let unreadable = |_| format!("{name} could not be read as a zip");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(unreadable)?;
    let (mut top, mut rest) = (Vec::new(), Vec::new());
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(unreadable)?;
        let path = PathBuf::from(entry.name().map_err(unreadable)?.into_owned());
        let Some(file) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if soliddraft_document::DocKind::of_path(&path).is_none() {
            continue;
        }
        let mut read = Vec::new();
        entry.read_to_end(&mut read).map_err(|_| format!("{name} could not be read as a zip"))?;
        let at_top = path.parent().is_none_or(|p| p.as_os_str().is_empty()) && super::is_assembly(&file);
        if at_top { &mut top } else { &mut rest }.push((file, read));
    }
    match top.len() {
        1 => {
            let (file, read) = top.remove(0);
            super::hold_all(state, &rest);
            super::open_bytes(state, &file, read);
        }
        _ => {
            top.append(&mut rest);
            if !top.iter().any(|(file, _)| super::is_assembly(file)) {
                return Err(format!("{name} holds no SolidDraft assembly. Choose a zip that SolidDraft saved."));
            }
            super::open_uploaded(state, top);
        }
    }
    Ok(())
}

/// Whether the part in the part tab is in no file yet and gets its file with the open assembly's.
/// Once that assembly is closed the part is one of its own.
pub(crate) fn open_part_is_unsaved(state: &AppState) -> bool {
    let id = state.doc.model().id();
    let placed = state.assembly.session.as_ref().is_some_and(|s| s.doc.places(id));
    state.doc.path.is_none() && state.assembly.unsaved.contains(&id) && placed
}

/// The name and bytes of a held part that is in no file yet.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn unsaved_part(state: &AppState, id: DocumentId) -> Option<(String, Vec<u8>)> {
    if !state.assembly.unsaved.contains(&id) {
        return None;
    }
    let held = state.assembly.held.iter().find(|d| d.id == id)?;
    let name = held.path.as_ref()?.file_name()?.to_string_lossy().into_owned();
    Some((name, state.revisions.fetch(id, &held.revision).ok()?))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use soliddraft_kernel_api::{StepComponent, StepContent, StepDefinition, StepStructure};

    /// What a page downloads for an assembly it was the only one to hold comes back whole: the
    /// one assembly at the top opens without asking which, and finds its parts.
    #[test]
    fn a_zip_a_page_saved_opens_with_its_parts() {
        let kernel = crate::startup::kernel();
        let mut pin = crate::document::Document::new("Pin", kernel.clone());
        pin.apply(crate::document::Command::AddExtrude { params: Default::default(), via_assistant: false }).unwrap();
        let step = pin.model().export(soliddraft_exchange::Format::Step).unwrap().bytes;
        let at = |name: &str, definition: usize, x: f64| StepComponent {
            name: name.into(),
            definition,
            translation_mm: [x, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let of = |name: &str, content| StepDefinition { name: name.into(), part_number: name.into(), content };
        let definitions = vec![
            of("Pin", StepContent::Part { step, colour: None }),
            of("Pair", StepContent::Assembly(vec![at("a", 0, 0.0), at("b", 0, 90.0)])),
            of("Rig", StepContent::Assembly(vec![at("left", 1, 0.0), at("right", 1, 300.0)])),
        ];
        let source = kernel
            .write_step_structure(&StepStructure { root: 2, definitions, problems: Vec::new(), ..Default::default() })
            .unwrap();
        let import = soliddraft_assembly::StepImport::read(kernel, &source).unwrap().unwrap();
        let made = import.finish("rig.parts", "rig").unwrap();
        let parts = made.files.iter().map(|(name, bytes)| (format!("rig.parts/{name}"), bytes.clone()));
        let files: Vec<_> = parts.chain([("rig.dwasm".to_owned(), made.root_bytes().unwrap())]).collect();

        let mut state = AppState::new(crate::startup::new_document());
        assert!(open_zip(&mut state, "notes.zip", b"not a zip").unwrap_err().starts_with("notes.zip"));
        let none = crate::zip::stored(&[("readme.txt".to_owned(), b"hello".to_vec())]).unwrap();
        assert!(open_zip(&mut state, "none.zip", &none).unwrap_err().contains("holds no SolidDraft assembly"));
        open_zip(&mut state, "rig.zip", &crate::zip::stored(&files).unwrap()).unwrap();
        assert!(state.assembly.choice.is_none(), "it does not ask which assembly opens");
        let opening = state.assembly.opening.pop().unwrap().opening;
        let (mut doc, _) = loop {
            match opening.try_take() {
                Some(opened) => break opened.unwrap(),
                None => std::thread::sleep(std::time::Duration::from_millis(2)),
            }
        };
        doc.finish_loading();
        assert_eq!(doc.table().counts().parts, 4);
        let missing = doc.store().iter().any(|(_, d)| d.freshness == soliddraft_assembly::Freshness::Missing);
        assert!(!missing);
        // The page's next save carries the parts again: nothing says the user has them elsewhere.
        assert_eq!(doc.members_among(&held_files(&state, true)).len(), made.files.len());
    }

    #[test]
    fn a_held_part_is_saved_with_its_assembly_only_while_that_is_open() {
        let mut pin = crate::document::Document::new("Pin", crate::startup::kernel());
        pin.apply(crate::document::Command::AddExtrude { params: Default::default(), via_assistant: false }).unwrap();
        let file = ("Pin.dwprt".to_owned(), pin.model().to_bytes().unwrap());
        let mut state = AppState::new(pin);
        let session = super::super::new_session(&state, "Rig".into());
        super::super::show(&mut state, session);
        assert!(!state.assembly.session.as_ref().unwrap().doc.is_unsaved(), "nothing is in it yet");
        hold_new(&mut state, std::slice::from_ref(&file));
        super::super::insert_bytes(&mut state, vec![file]);
        assert!(open_part_is_unsaved(&state));
        state.assembly.session = None;
        assert!(!open_part_is_unsaved(&state), "Save asks for the part's own file");
    }
}
