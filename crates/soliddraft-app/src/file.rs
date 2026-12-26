//! Opening and saving part files, and the recent-files list.
//!
//! The format is the model's (`soliddraft_model::file`): a document envelope with the
//! part's manifest and its feature recipe. Parts are saved as `.dwprt`; `.dwpart`
//! files from before the envelope open, and saving one writes a `.dwprt` beside it.

use crate::document::Document;
use soliddraft_kernel_api::{Interrupt, Kernel};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use soliddraft_document::DocKind;
pub use soliddraft_model::file::{EXTENSION, Extras, FORMAT, LEGACY_EXTENSION};

/// The extensions the Open dialog offers: parts, assemblies and drawings, current and old
/// names, and STEP files.
pub const OPEN_EXTENSIONS: [&str; 7] = [
    EXTENSION,
    soliddraft_document::kind::ASSEMBLY_EXTENSION,
    soliddraft_document::DRAWING_EXTENSION,
    LEGACY_EXTENSION,
    soliddraft_document::LEGACY_DRAWING_EXTENSION,
    "step",
    "stp",
];
const RECENT_LIMIT: usize = 8;

/// Saves the part atomically, under `.dwprt` when `path` names a `.dwpart` or has no
/// extension, keeping backups as the settings say. The part keeps its id, whatever the
/// name. Returns a warning when the backup could not be made.
pub fn save(doc: &mut Document, path: &Path) -> Result<Option<String>, String> {
    save_with(doc, path, &Extras::default())
}

/// Saves the part as [`save`] does, with what `extras` adds, such as a thumbnail.
pub fn save_with(doc: &mut Document, path: &Path, extras: &Extras<'_>) -> Result<Option<String>, String> {
    let path = &with_extension(path);
    let name = doc.saved_name(path);
    let bytes = doc.bytes_called(&name, extras).map_err(|e| format!("cannot save the part: {e}"))?;
    let warning = write_document(path, &bytes)?;
    doc.note_saved_file(path, bytes);
    doc.path = Some(path.to_path_buf());
    doc.called(&name);
    doc.dirty = false;
    remember(path);
    Ok(warning)
}

/// Writes the file of a document the user saved: atomically, keeping backups of the
/// previous version as the settings say (`settings::documents`). A backup that cannot
/// be made does not stop the save; the warning returned says so. The browser downloads
/// the file instead, and keeps a part or drawing for its recent list.
pub fn write_document(path: &Path, bytes: &[u8]) -> Result<Option<String>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let backups = crate::settings::documents().backups;
        match backups.save(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))? {
            soliddraft_document::BackupOutcome::Failed(e) => {
                Ok(Some(format!("no backup of the previous version: {e}")))
            }
            _ => Ok(None),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::platform::write_file(path, bytes)?;
        if let Some(kind @ (DocKind::Part | DocKind::Drawing)) = DocKind::of_path(path) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            crate::documents_browser::remember(&name, kind, bytes);
        }
        Ok(None)
    }
}

/// Opens a part file and rebuilds it. A part with a broken feature still opens;
/// the tree shows what failed. A feature too long to build within its limit is one, for a
/// caller with no window to finish it in.
pub fn open(
    path: &Path,
    kernel: Arc<dyn Kernel>,
    source: Option<&soliddraft_model::Document>,
) -> Result<Document, String> {
    let (model, name) = read(path, kernel, source)?;
    Ok(opened_at(path, &name, Document::from_model(model)))
}

/// Opens a part file for the window, which finishes in the background what
/// [`open`] would leave failed.
pub fn open_in_window(
    path: &Path,
    kernel: Arc<dyn Kernel>,
    source: Option<&soliddraft_model::Document>,
) -> Result<Document, String> {
    let (model, name) = read(path, kernel, source)?;
    Ok(opened_at(path, &name, Document::opened_in_window(model)))
}

/// The part in the file at `path`, and the name it is called by.
fn read(
    path: &Path,
    kernel: Arc<dyn Kernel>,
    source: Option<&soliddraft_model::Document>,
) -> Result<(soliddraft_model::Document, String), String> {
    std::fs::read(path)
        .map_err(soliddraft_model::FileError::from)
        .and_then(|bytes| {
            let model = soliddraft_model::Document::from_bytes_with_input(&bytes, kernel, source, |_| {})?;
            Ok((model, base_name(&bytes, path)))
        })
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The name of the file at `path`, which holds `bytes`: its name without the extension,
/// and without the number a browser or a file manager added to tell it from another. See
/// [`soliddraft_document::StatedName`].
pub(crate) fn base_name(bytes: &[u8], path: &Path) -> String {
    let stem = part_name(path);
    match soliddraft_document::stated_name(std::io::Cursor::new(bytes)) {
        Some(stated) => stated.base_of(&stem),
        None => stem,
    }
}

fn opened_at(path: &Path, name: &str, mut doc: Document) -> Document {
    doc.called(name);
    doc.path = Some(path.to_path_buf());
    doc.dirty = false;
    remember(path);
    doc
}

/// Opens a part for the window from the bytes of a file called `name`, such as one
/// uploaded to the browser, and rebuilds it.
pub fn open_bytes(
    name: &str,
    bytes: &[u8],
    kernel: Arc<dyn Kernel>,
    source: Option<&soliddraft_model::Document>,
) -> Result<Document, String> {
    let model = soliddraft_model::Document::from_bytes_with_input(bytes, kernel, source, |_| {})
        .map_err(|e| format!("{name}: {e}"))?;
    let mut doc = Document::opened_in_window(model);
    doc.called(&base_name(bytes, Path::new(name)));
    doc.dirty = false;
    Ok(doc)
}

/// The saved part files being read back. They are held apart from the documents saved, so
/// what one loses is still said after its part is closed or replaced.
pub struct SavedChecks {
    /// Makes the kernel a file is opened on: a fresh one, so nothing is reused.
    kernel: Box<dyn Fn() -> Arc<dyn Kernel> + Send>,
    /// Whether a file can be opened on a thread of its own. The page has none.
    threads: bool,
    running: Vec<SavedCheck>,
    found: Vec<String>,
    /// The window was asked to close and waits for the checks still running.
    pub(crate) closing: bool,
}

struct SavedCheck {
    path: PathBuf,
    /// Stops the kernel without raising the limit the file opens with.
    interrupt: Interrupt,
    problem: std::sync::mpsc::Receiver<String>,
}

impl Drop for SavedCheck {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

impl Default for SavedChecks {
    fn default() -> Self {
        Self {
            kernel: Box::new(crate::startup::kernel),
            threads: cfg!(not(target_arch = "wasm32")),
            running: Vec::new(),
            found: Vec::new(),
            closing: false,
        }
    }
}

impl SavedChecks {
    /// Opens saved files on the kernels `kernel` makes.
    pub fn open_on(&mut self, kernel: impl Fn() -> Arc<dyn Kernel> + Send + 'static) {
        self.kernel = Box::new(kernel);
    }

    /// Checks as the page does, which has no second thread.
    pub fn without_threads(&mut self) {
        self.threads = false;
    }

    /// Reads back the file `doc` was just saved to, when it may cost more to open than the
    /// part did here. A check of an older save of that file stops.
    pub fn watch(&mut self, doc: &mut Document) {
        let Some((path, bytes, repaint)) = doc.take_saved_file() else { return };
        self.running.retain(|check| check.path != path);
        let model = doc.model();
        if !self.threads {
            // The page opens a file within the limit it built the part with, so what the
            // session could not build is all there is to say.
            self.found.extend(model.unfinished_feature().map(|name| {
                format!(
                    "Saved {}, but {name} takes very long to build and the browser cannot show it. The desktop app finishes it after opening the file",
                    path.display()
                )
            }));
            return;
        }
        if !model.may_be_slow_to_open() {
            return;
        }
        let (check, kernel, said) = (model.open_check(), (self.kernel)(), path.display().to_string());
        let interrupt = Interrupt::within_limits();
        let stop = interrupt.clone();
        let (sender, problem) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("saved-check".into()).spawn(move || {
            let found = stop.run(|| check.problem(&bytes, kernel));
            // A stopped check refuses whatever it has not built, which says nothing.
            if let Some(found) = found.filter(|_| !stop.stopped()) {
                let _ = sender.send(format!("Saved {said}, but {found}"));
            }
            drop(sender);
            if let Some(ctx) = repaint {
                ctx.request_repaint();
            }
        });
        if spawned.is_ok() {
            self.running.push(SavedCheck { path, interrupt, problem });
        }
    }

    /// What saved files have been found to lose since the last call.
    pub fn found(&mut self) -> Vec<String> {
        use std::sync::mpsc::TryRecvError;
        let mut found = std::mem::take(&mut self.found);
        self.running.retain(|check| match check.problem.try_recv() {
            Ok(problem) => {
                found.push(problem);
                false
            }
            Err(error) => error == TryRecvError::Empty,
        });
        // A loss found while the window waits to close keeps it open to be read.
        self.closing &= found.is_empty();
        found
    }

    pub fn running(&self) -> bool {
        !self.running.is_empty()
    }
}

/// The part name shown in the title and the tree: the file stem.
pub fn part_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Part1".to_owned())
}

/// The path a part is saved at: `.dwprt` added when the user typed no extension, and
/// in place of `.dwpart`.
pub fn with_extension(path: &Path) -> PathBuf {
    soliddraft_document::kind::saved_path(path, DocKind::Part)
}

static CONFIG_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Points the recent-files list and the settings file somewhere else, for tests and automation.
pub fn set_config_dir(dir: Option<PathBuf>) {
    *CONFIG_DIR.lock().unwrap() = dir;
}

/// Where the recent-files list and the settings file live.
pub(crate) fn config_dir() -> Option<PathBuf> {
    config_dirs().map(|(current, _)| current)
}

fn config_dirs() -> Option<(PathBuf, Option<PathBuf>)> {
    if let Some(d) = CONFIG_DIR.lock().unwrap().clone() {
        return Some((d, None));
    }
    if let Some(d) = soliddraft_assistant::environment::var_os("SOLIDDRAFT_CONFIG_DIR") {
        return Some((PathBuf::from(d), None));
    }
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.map(|b| (b.join("soliddraft"), Some(b.join("draftwell"))))
}

/// Reads an old config file only when its SolidDraft counterpart is absent.
pub(crate) fn config_read_file(relative: &str) -> Option<PathBuf> {
    let (current, legacy) = config_dirs()?;
    Some(config_read_path(current.join(relative), legacy.map(|d| d.join(relative))))
}

fn config_read_path(current: PathBuf, legacy: Option<PathBuf>) -> PathBuf {
    if !current.try_exists().unwrap_or(true)
        && let Some(old) = legacy
        && old.try_exists().unwrap_or(false)
    {
        return old;
    }
    current
}

fn recent_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("recent.json"))
}

/// The recent-files lists not on disk yet, by the file each goes in. The window's thread hands
/// a list over and goes on: on a busy disk even making a file can hold it for many frames.
static RECENT: Mutex<BTreeMap<PathBuf, Vec<PathBuf>>> = Mutex::new(BTreeMap::new());
static RECENT_KEPT: Condvar = Condvar::new();

fn recent_waiting() -> MutexGuard<'static, BTreeMap<PathBuf, Vec<PathBuf>>> {
    RECENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The most recently used part and drawing files, newest first, existing files only.
pub fn recent() -> Vec<PathBuf> {
    let waiting = recent_file().and_then(|file| recent_waiting().get(&file).cloned());
    let list = waiting.unwrap_or_else(|| {
        let text = config_read_file("recent.json").and_then(|file| std::fs::read_to_string(file).ok());
        text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    });
    list.into_iter().filter(|p| p.exists()).collect()
}

pub fn remember(path: &Path) {
    let Some(file) = recent_file() else { return };
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut list = recent();
    list.retain(|p| *p != path);
    list.insert(0, path);
    list.truncate(RECENT_LIMIT);
    keep_recent(file, list);
}

pub fn forget_all() {
    if let Some(file) = recent_file() {
        keep_recent(file, Vec::new());
    }
}

/// Writes a list on a thread of its own. One thread writes a file at a time and writes the
/// newest list last.
fn keep_recent(file: PathBuf, list: Vec<PathBuf>) {
    let writing = recent_waiting().insert(file.clone(), list).is_some();
    if !writing {
        let name = "recent files".to_owned();
        let to = file.clone();
        if std::thread::Builder::new().name(name).spawn(move || write_recent(&to)).is_err() {
            write_recent(&file);
        }
    }
}

fn write_recent(file: &Path) {
    while write_newest(file) {}
}

/// Writes the newest list and, when no newer one came meanwhile, strikes it off. False ends
/// the writer: once its list is struck off, the next one starts a writer of its own.
fn write_newest(file: &Path) -> bool {
    // Taken on its own line: the lock is let go before the disk is touched.
    let newest = recent_waiting().get(file).cloned();
    let Some(list) = newest else { return false };
    if let Ok(text) = serde_json::to_string_pretty(&list) {
        // Whole or not at all: a reader never finds a half-written list and drops it.
        let _ = soliddraft_document::save_atomic(file, text.as_bytes());
    }
    let mut waiting = recent_waiting();
    if waiting.get(file) != Some(&list) {
        return true;
    }
    waiting.remove(file);
    RECENT_KEPT.notify_all();
    false
}

/// Waits until the recent-files lists are on disk, for a moment at most: the app does before
/// it closes.
pub fn finish_recent() {
    let wait = std::time::Duration::from_secs(5);
    let _ = RECENT_KEPT.wait_timeout_while(recent_waiting(), wait, |waiting| !waiting.is_empty());
}

/// Runs [`finish_recent`] when it goes. An application state holds one, so it is not gone
/// while a list it recorded is still being written, whether or not a window's exit ran.
pub struct FinishRecent;

impl Drop for FinishRecent {
    fn drop(&mut self) {
        finish_recent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Command, ExtrudeParams, FeatureKind};

    #[test]
    fn the_newest_recent_list_is_the_one_left_on_disk() {
        let dir = std::env::temp_dir().join(format!("soliddraft-recent-{}", std::process::id()));
        let file = dir.join("recent.json");
        let list = |i: usize| vec![PathBuf::from(format!("part-{i}.dwprt"))];
        for i in 0..50 {
            keep_recent(file.clone(), list(i));
        }
        finish_recent();
        let kept: Vec<PathBuf> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(kept, list(49));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_writer_ends_with_the_list_it_strikes_off() {
        let dir = std::env::temp_dir().join(format!("soliddraft-recent-end-{}", std::process::id()));
        let file = dir.join("recent.json");
        recent_waiting().insert(file.clone(), vec![PathBuf::from("part.dwprt")]);
        // Were it to look again, a list handed over meanwhile would have two writers.
        assert!(!write_newest(&file));
        assert!(!recent_waiting().contains_key(&file));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_falls_back_per_file_and_preserves_current_values() {
        let dir = std::env::temp_dir().join(format!("soliddraft-config-fallback-{}", std::process::id()));
        let current = dir.join("soliddraft/settings.json");
        let legacy = dir.join("draftwell/settings.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, b"old settings").unwrap();
        assert_eq!(config_read_path(current.clone(), Some(legacy.clone())), legacy);
        assert_eq!(config_read_path(current.clone(), None), current, "explicit directories are isolated");
        soliddraft_document::save_atomic(&current, b"").unwrap();
        assert_eq!(config_read_path(current.clone(), Some(legacy)), current, "an empty current file wins");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_part_round_trips_through_its_file() {
        let dir = std::env::temp_dir().join(format!("soliddraft-file-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        set_config_dir(Some(dir.clone()));
        let kernel: Arc<dyn Kernel> = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut doc = Document::new("Bracket", kernel.clone());
        doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap();
        let path = dir.join(format!("bracket.{EXTENSION}"));
        save(&mut doc, &path).unwrap();
        assert!(!doc.dirty);
        let back = open(&path, kernel.clone(), None).unwrap();
        assert_eq!(back.name, "bracket");
        assert_eq!(back.model().id(), doc.model().id(), "the part keeps its id");
        assert_eq!(back.features.len(), 1);
        assert!(matches!(back.features[0].kind, FeatureKind::Extrude(_)));
        assert_eq!(back.triangle_count(), doc.triangle_count());
        assert_eq!(recent().first().map(|p| p.file_name().unwrap().to_owned()), path.file_name().map(|s| s.to_owned()));

        // A part opened from a .dwpart is saved as .dwprt with the same id.
        let old = dir.join("old.dwpart");
        std::fs::copy(&path, &old).unwrap();
        let mut reopened = open(&old, kernel, None).unwrap();
        save(&mut reopened, &old).unwrap();
        assert_eq!(reopened.path.as_deref(), Some(dir.join("old.dwprt").as_path()));
        assert_eq!(soliddraft_model::file::FORMAT, "soliddraft-part/2");
        let saved = std::fs::read(dir.join("old.dwprt")).unwrap();
        assert_eq!(soliddraft_document::identify(std::io::Cursor::new(&saved)).unwrap().id, doc.model().id());
        assert_eq!(with_extension(Path::new("x")), Path::new("x.dwprt"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
