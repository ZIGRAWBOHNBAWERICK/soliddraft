//! Autosave and crash recovery.
//!
//! Autosave writes the recovery copies of the open parts, the open assembly and the open drawing
//! (`soliddraft_document::recovery`) when [`Trigger`] says one is due. Saving a
//! document deletes its copy, and so does replacing it with another (New, Open). The
//! user's own files are never written. Where the copies go depends on the platform:
//!
//! - **Desktop.** Each running app keeps a session folder in the recovery folder,
//!   `<recovery folder>/session-<pid>-<nanos>/`, and holds a lock on its `session.lock`
//!   while it runs. The bytes are serialized and written on a worker without the slow
//!   entries (display meshes, the drawing's thumbnail); the interface only hands over an
//!   immutable snapshot. Quitting deletes the session folder. At start, a session folder
//!   whose lock is free belonged to an app that ended without quitting. Its copies that
//!   hold unsaved revisions ([`soliddraft_document::Standing::offered`]) move
//!   into this session's `offered/` folder and are listed for restore; the others are
//!   deleted. Damaged copies move to `<recovery folder>/damaged/` and are reported once.
//!   An offer still undecided at quit stays in `offered/`, so the next start finds it.
//! - **Browser.** The copies stay in the browser's storage for the site
//!   ([`crate::documents_browser`]), under a session id the tab holds a Web Lock on. The
//!   browser has no worker thread here, so a copy is serialized between frames and
//!   stored in the background. Closing the tab keeps the copies of unsaved work: the
//!   next visit offers them, as the desktop does after a crash. Nothing is sent to the
//!   server, so two people on the site never see each other's copies.

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) mod offers;

use std::collections::HashSet;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, Sender, channel};
#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;
use std::time::Duration;

use soliddraft_assembly::{AssemblyDocument, AssemblySnapshot};
use soliddraft_document::recovery::{self, Record, RecoveryCopy};
use soliddraft_document::{AutosavePolicy, ContentHash, DocKind, DocumentId, RevisionStore, Trigger};
use soliddraft_tessellation::Settings;
use web_time::Instant;

use crate::assembly::members::{Wanted, kept_files, wanted_files};
use crate::assembly::{AssemblySession, AssemblyState};
use crate::document::Document;
use crate::drawing::document::DrawingDoc;
use crate::state::{AppAction, AppState, FeatureEditor};

#[cfg(not(target_arch = "wasm32"))]
const LOCK: &str = "session.lock";
#[cfg(not(target_arch = "wasm32"))]
const OFFERED: &str = "offered";
#[cfg(not(target_arch = "wasm32"))]
const DAMAGED: &str = "damaged";
#[cfg(not(target_arch = "wasm32"))]
const SESSION_PREFIX: &str = "session-";

/// An open assembly as autosave looks at it.
#[derive(Clone, Copy)]
pub struct OpenAssembly<'a> {
    pub session: &'a AssemblySession,
    /// The assembly in hand, with the files the window holds for all of them.
    pub window: &'a AssemblyState,
    /// The store that has the bytes of what it shows.
    pub revisions: &'a Arc<dyn RevisionStore>,
}

/// An open document as [`Recovery::tick`] sees it.
enum Open<'a> {
    /// With the form open on it, when that holds work.
    Part(&'a Document, Option<&'a FeatureEditor>),
    Assembly(OpenAssembly<'a>),
    Drawing(&'a DrawingDoc),
}

impl Open<'_> {
    fn key(&self) -> (DocKind, DocumentId) {
        match self {
            Open::Part(part, _) => (DocKind::Part, part.model().id()),
            Open::Assembly(open) => (DocKind::Assembly, open.session.doc.id()),
            Open::Drawing(drawing) => (DocKind::Drawing, drawing.id),
        }
    }

    fn unsaved(&self) -> bool {
        match self {
            Open::Part(part, form) => part.dirty || form.is_some(),
            Open::Assembly(open) => open.session.doc.is_unsaved(),
            Open::Drawing(drawing) => drawing.dirty,
        }
    }

    /// What makes its copy, of its state after `edits` changes.
    fn job(&self, edits: u64, kernel: &str) -> Job {
        match self {
            Open::Part(part, form) => Job::Part {
                id: part.model().id(),
                edits,
                open_form: form.and_then(crate::leaving::KeptForm::of),
                snapshot: Box::new(part.model().snapshot()),
                name: part.name.clone(),
                path: part.path.clone(),
            },
            Open::Assembly(OpenAssembly { session, window, revisions }) => Job::Assembly {
                snapshot: Box::new(session.doc.snapshot()),
                id: session.doc.id(),
                edits,
                name: session.doc.name().to_owned(),
                path: session.doc.path().map(Path::to_path_buf),
                files: wanted_files(session, window),
                revisions: (*revisions).clone(),
            },
            Open::Drawing(drawing) => Job::Drawing {
                drawing: Box::new(drawing.drawing.clone()),
                id: drawing.id,
                edits,
                path: drawing.path.clone(),
                meta: drawing.meta(kernel),
            },
        }
    }
}

enum Job {
    Assembly {
        snapshot: Box<AssemblySnapshot>,
        id: DocumentId,
        edits: u64,
        name: String,
        path: Option<PathBuf>,
        files: Vec<Wanted>,
        revisions: Arc<dyn RevisionStore>,
    },
    Part {
        id: DocumentId,
        edits: u64,
        snapshot: Box<soliddraft_model::file::Snapshot>,
        name: String,
        path: Option<PathBuf>,
        open_form: Option<serde_json::Value>,
    },
    Drawing {
        drawing: Box<soliddraft_drawing::Drawing>,
        id: DocumentId,
        edits: u64,
        path: Option<PathBuf>,
        meta: soliddraft_drawing::file::FileMeta,
    },
    Remove(DocumentId, DocKind),
    #[cfg(not(target_arch = "wasm32"))]
    Flush(Sender<()>),
}

impl Job {
    fn copy_token(&self) -> Option<(DocumentId, DocKind, u64)> {
        match self {
            Job::Part { id, edits, .. } => Some((*id, DocKind::Part, *edits)),
            Job::Drawing { id, edits, .. } => Some((*id, DocKind::Drawing, *edits)),
            Job::Assembly { id, edits, .. } => Some((*id, DocKind::Assembly, *edits)),
            _ => None,
        }
    }
}

/// A completed autosave write or failure, with its document generation.
pub struct Report {
    pub(crate) message: Option<String>,
    pub(crate) copy: Option<(DocumentId, DocKind, u64)>,
}

/// Where a job's copy goes: a session folder, or the browser's storage.
trait Shelf {
    fn put(&self, record: &Record, document: &[u8]) -> Result<(), String>;
    fn remove(&self, id: DocumentId, kind: DocKind) -> Result<(), String>;
}

/// Makes and stores a job's copy and reports its completion.
fn perform(job: Job, shelf: &impl Shelf) -> Option<Report> {
    let copy = job.copy_token();
    let message = match job {
        Job::Part { snapshot, name, path, open_form, .. } => snapshot
            .encode()
            .map_err(|e| e.to_string())
            .and_then(|(manifest, bytes)| {
                let mut record =
                    Record::new(manifest.id, DocKind::Part, &name, path.as_deref(), manifest.semantic_hash);
                record.open_form = open_form;
                shelf.put(&record, &bytes)
            })
            .err()
            .map(|e| format!("Autosave could not copy {name}: {e}")),
        Job::Drawing { drawing, id, path, meta, .. } => {
            let name = &drawing.meta.title;
            let copy = || {
                let revision = drawing.semantic_hash().map_err(|e| e.to_string())?;
                let record = Record::new(id, DocKind::Drawing, name, path.as_deref(), revision);
                let bytes =
                    soliddraft_drawing::file::to_bytes_with(&drawing, &meta, false).map_err(|e| e.to_string())?;
                shelf.put(&record, &bytes)
            };
            copy().err().map(|e| format!("Autosave could not copy {name}: {e}"))
        }
        Job::Assembly { snapshot, id, name, path, files, revisions, .. } => {
            let copy = || {
                let bytes = snapshot.encode().map_err(|e| e.to_string())?;
                let identity =
                    soliddraft_document::identify(std::io::Cursor::new(&bytes)).map_err(|e| e.to_string())?;
                let mut record = Record::new(id, DocKind::Assembly, &name, path.as_deref(), identity.revision);
                record.files = kept_files(files, &*revisions)?;
                shelf.put(&record, &bytes)
            };
            copy().err().map(|e| format!("Autosave could not copy {name}: {e}"))
        }
        Job::Remove(id, kind) => {
            shelf.remove(id, kind).err().map(|e| format!("Autosave could not delete a recovery copy: {e}"))
        }
        #[cfg(not(target_arch = "wasm32"))]
        Job::Flush(done) => {
            let _ = done.send(());
            None
        }
    };
    if copy.is_some() || message.is_some() { Some(Report { message, copy }) } else { None }
}

/// One document autosave watches: its identity, edit count and whether a copy was queued.
struct Watch {
    of: (DocKind, DocumentId),
    edits: u64,
    /// An assembly as it last was: it counts no changes itself, so they are counted here.
    seen: Option<(ContentHash, Settings)>,
    trigger: Trigger,
    written: bool,
    retry: Option<Instant>,
    pending: Option<u64>,
}

impl Watch {
    fn new(of: (DocKind, DocumentId)) -> Watch {
        let trigger = Trigger::default();
        Watch { of, edits: 0, seen: None, trigger, written: false, retry: None, pending: None }
    }

    /// The changes made to the document so far.
    fn count(&mut self, open: &Open<'_>) -> u64 {
        match open {
            Open::Part(part, form) => part.edits + form.map_or(0, |form| form.changes),
            Open::Drawing(drawing) => drawing.edits,
            Open::Assembly(open) => self.count_assembly(&open.session.doc),
        }
    }

    /// The changes seen in an assembly, one more when it is not as it last was.
    fn count_assembly(&mut self, doc: &AssemblyDocument) -> u64 {
        let (revision, settings) = (doc.revision(), doc.settings());
        if self.seen.as_ref().is_some_and(|(r, s)| *r == revision && s == settings) {
            return self.edits;
        }
        self.seen = Some((revision, settings.clone()));
        self.edits + 1
    }
}

/// The desktop's session folder and its writer thread.
#[cfg(not(target_arch = "wasm32"))]
struct Folder {
    root: PathBuf,
    dir: PathBuf,
    _lock: File,
    jobs: Option<Sender<Job>>,
    reports: Receiver<Report>,
    writer: Option<JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Folder {
    /// Makes every copy asked for and ends the writer.
    fn finish(&mut self) {
        self.jobs = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// A session folder let go without [`Recovery::close`] keeps its copies, and has all of them
/// when it is gone: the writer ends before the folder's lock is let go.
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Folder {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The running session's recovery copies, their writer and what it found at start.
pub struct Recovery {
    #[cfg(not(target_arch = "wasm32"))]
    folder: Folder,
    /// The browser has not answered yet with what earlier visits left.
    #[cfg(target_arch = "wasm32")]
    starting: bool,
    pub policy: AutosavePolicy,
    /// One for each open document, in front or waiting in its tab.
    watches: Vec<Watch>,
    /// Copies from sessions that ended without quitting, newest first. In the browser a
    /// copy's `file` is its key in the browser's storage.
    pub offers: Vec<RecoveryCopy>,
    /// Journals from sessions that ended without quitting. Only redacted copies may be shared.
    pub journals: Vec<PathBuf>,
    /// Damaged copies and recovery errors found at start, as sentences.
    pub problems: Vec<String>,
    /// Copies that could not be made or written since the app last looked, as sentences.
    pub failures: Vec<String>,
    /// The Recover documents window is open.
    pub show: bool,
    /// The user opened the window from a menu or the start page, or restored a document from it,
    /// rather than the app offering it when it found copies.
    pub asked: bool,
}

impl Recovery {
    /// Looks at the open documents after a frame: counts their edits, writes a copy of each that is
    /// due and deletes the copy of one that was saved or closed. A part comes with the form open on
    /// it when that holds work: its changes count as the part's. Returns how long until the next copy
    /// is due, so an idle app can wake for it.
    pub fn tick<'a>(
        &mut self,
        parts: &[(&'a Document, Option<&'a FeatureEditor>)],
        assemblies: impl IntoIterator<Item = OpenAssembly<'a>>,
        drawings: impl IntoIterator<Item = &'a DrawingDoc>,
        kernel: &str,
        now: Instant,
    ) -> Option<Duration> {
        self.collect_reports(now);
        if let Some(error) = soliddraft_document::journal::take_failure() {
            self.failures.push(error);
        }
        let policy = self.policy;
        let mut jobs = Vec::new();
        let mut open: Vec<Open<'_>> = parts.iter().map(|(part, form)| Open::Part(part, *form)).collect();
        open.extend(assemblies.into_iter().map(Open::Assembly));
        open.extend(drawings.into_iter().map(Open::Drawing));
        // Two tabs can show one document. Its one copy is of the tab with something unsaved.
        open.sort_by_key(|open| !open.unsaved());
        let mut keys = HashSet::new();
        open.retain(|open| keys.insert(open.key()));
        self.watches.retain(|w| {
            let closed = !keys.contains(&w.of);
            // It closed, or another document took its place: its copy is not wanted.
            jobs.extend((closed && w.written).then_some(Job::Remove(w.of.1, w.of.0)));
            !closed
        });
        for open in &open {
            let key = open.key();
            let known = self.watches.iter().position(|w| w.of == key);
            let at = known.unwrap_or_else(|| {
                self.watches.push(Watch::new(key));
                self.watches.len() - 1
            });
            let w = &mut self.watches[at];
            let edits = w.count(open);
            if known.is_none() {
                w.edits = edits;
                if open.unsaved() {
                    w.trigger.edited(now, 1);
                }
            }
            if watch(w, edits, open.unsaved(), &policy, now, &mut jobs) {
                jobs.push(open.job(edits, kernel));
            }
        }
        for job in jobs {
            self.send(job);
        }
        self.watches
            .iter()
            .filter_map(|w| {
                let retry = w.retry.filter(|_| policy.enabled).map(|at| at.saturating_duration_since(now));
                let pending = w.pending.map(|_| Duration::from_secs(1));
                w.trigger.wait(&policy, now).into_iter().chain(retry).chain(pending).min()
            })
            .min()
    }

    /// The assembly restored from its copy is open. The copy is on disk.
    pub(crate) fn restored_assembly(&mut self, doc: &AssemblyDocument) {
        let mut watch = Watch::new((DocKind::Assembly, doc.id()));
        watch.edits = watch.count_assembly(doc);
        self.keep(watch);
    }

    /// The restored document is open with `edits` edits counted; its copy is on disk.
    pub fn restored(&mut self, id: DocumentId, kind: DocKind, edits: u64) {
        self.keep(Watch { edits, ..Watch::new((kind, id)) });
    }

    fn keep(&mut self, watch: Watch) {
        self.watches.retain(|w| w.of != watch.of);
        self.watches.push(Watch { written: true, ..watch });
    }

    fn record_report(&mut self, report: Report, now: Instant) {
        if let Some((id, kind, edits)) = report.copy {
            let mut watches = self.watches.iter_mut();
            if let Some(watch) = watches.find(|w| w.of == (kind, id) && w.pending == Some(edits)) {
                watch.pending = None;
                if report.message.is_some() && watch.edits == edits {
                    watch.retry = Some(now + self.policy.interval().min(Duration::from_secs(30)));
                }
            }
        }
        if let Some(message) = report.message {
            log::warn!("{message}");
            self.failures.push(message);
        }
    }

    /// Whether anything waits for the user: copies to restore or journals to keep.
    pub fn has_offers(&self) -> bool {
        !self.offers.is_empty() || !self.journals.is_empty()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Recovery {
    /// Starts this session's folder under `root` and takes over the folders of sessions
    /// that ended without quitting.
    pub fn start(root: &Path, policy: AutosavePolicy) -> std::io::Result<Recovery> {
        std::fs::create_dir_all(root)?;
        let (dir, lock) = claim(root)?;
        let (jobs, reports, writer) = writer(dir.clone());
        let mut recovery = Recovery {
            folder: Folder {
                root: root.to_path_buf(),
                dir,
                _lock: lock,
                jobs: Some(jobs),
                reports,
                writer: Some(writer),
            },
            policy,
            watches: Vec::new(),
            offers: Vec::new(),
            journals: soliddraft_document::journal::abandoned(&root.join("journals")),
            problems: Vec::new(),
            failures: Vec::new(),
            show: false,
            asked: false,
        };
        recovery.adopt_ended_sessions();
        recovery.show = !recovery.offers.is_empty() || !recovery.journals.is_empty() || !recovery.problems.is_empty();
        Ok(recovery)
    }

    /// This session's folder.
    pub fn folder(&self) -> &Path {
        &self.folder.dir
    }

    /// Opens an offered copy before adopting it as this session's own. A loader
    /// refusal leaves the offer protected through quit. After installing the opened
    /// document, report its edit count with [`Recovery::restored`].
    pub fn restore<T>(
        &mut self,
        file: &Path,
        open: impl FnOnce(&Record, &[u8]) -> Result<T, String>,
    ) -> Result<(Record, T), String> {
        let (record, bytes) = recovery::read(file).map_err(|e| format!("cannot restore {}: {e}", file.display()))?;
        let document = open(&record, &bytes).map_err(|e| format!("cannot restore {}: {e}", record.name))?;
        let own = self.folder.dir.join(recovery::file_name(record.id, record.kind));
        // The writer may hold an older copy of the same document; this one wins.
        self.flush();
        let _ = std::fs::remove_file(&own);
        std::fs::rename(file, &own).map_err(|e| format!("cannot restore {}: {e}", file.display()))?;
        self.offers.retain(|c| c.file != file);
        Ok((record, document))
    }

    /// Deletes an offered copy the user does not want.
    pub fn discard(&mut self, file: &Path) -> Result<(), String> {
        self.offers.retain(|c| c.file != file);
        self.journals.retain(|p| p != file);
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("cannot discard {}: {e}", file.display()))
            }
            _ => Ok(()),
        }
    }

    /// Waits until every copy asked for so far is on disk.
    pub fn flush(&mut self) {
        let (done, wait) = channel();
        self.send(Job::Flush(done));
        let _ = wait.recv();
        self.collect_reports(Instant::now());
    }

    /// The app is quitting: finishes the writes, then deletes this session's copies and
    /// its folder. Offers nobody decided on stay for the next start.
    pub fn close(mut self) {
        self.folder.finish();
        let dir = &self.folder.dir;
        let scan = recovery::scan(dir);
        for file in scan.copies.iter().map(|c| &c.file).chain(scan.damaged.iter().map(|d| &d.file)) {
            let _ = std::fs::remove_file(file);
        }
        let offered = dir.join(OFFERED);
        let _ = std::fs::remove_dir(&offered);
        if !offered.exists() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.folder.jobs {
            let _ = jobs.send(job);
        }
    }

    fn collect_reports(&mut self, now: Instant) {
        while let Ok(report) = self.folder.reports.try_recv() {
            self.record_report(report, now);
        }
    }

    /// Takes over every session folder whose app is gone, and lists what it offers.
    fn adopt_ended_sessions(&mut self) {
        let root = self.folder.root.clone();
        let offered = self.folder.dir.join(OFFERED);
        let Ok(entries) = std::fs::read_dir(&root) else { return };
        for entry in entries.filter_map(Result::ok) {
            let folder = entry.path();
            let is_session = entry.file_name().to_string_lossy().starts_with(SESSION_PREFIX);
            if !is_session || folder == self.folder.dir || !folder.is_dir() {
                continue;
            }
            let Ok(lock) = OpenOptions::new().read(true).write(true).open(folder.join(LOCK)) else {
                // A session that stopped before it made its lock left an empty folder.
                let _ = std::fs::remove_dir(&folder);
                continue;
            };
            if lock.try_lock().is_err() {
                continue; // That app is still running.
            }
            let mut keep_session = false;
            for sub in [folder.join(OFFERED), folder.clone()] {
                let scan = recovery::scan(&sub);
                for damaged in scan.damaged {
                    let name = damaged.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.problems.push(format!("A recovery copy could not be read: {name} ({})", damaged.error));
                    let kept = root.join(DAMAGED);
                    let destination = kept.join(format!("{}.recovery", DocumentId::new()));
                    if let Err(error) =
                        std::fs::create_dir_all(&kept).and_then(|()| std::fs::rename(&damaged.file, destination))
                    {
                        keep_session = true;
                        self.problems.push(format!(
                            "Could not quarantine {}: {error}. It was kept for the next start.",
                            damaged.file.display()
                        ));
                    }
                }
                for copy in scan.copies {
                    if copy.standing().offered() {
                        if let Err(error) = move_offer(&copy, &offered) {
                            keep_session = true;
                            let problem = format!(
                                "Could not move recovery copy {}: {error}. It was kept for the next start.",
                                copy.file.display()
                            );
                            log::warn!("{problem}");
                            self.problems.push(problem);
                        }
                    } else if std::fs::remove_file(&copy.file).is_err() {
                        keep_session = true;
                    }
                }
            }
            drop(lock);
            if !keep_session {
                let _ = std::fs::remove_dir_all(&folder);
            }
        }
        // Offers kept from an earlier start are weighed again: the file may have been saved since.
        for copy in recovery::scan(&offered).copies {
            if copy.standing().offered() {
                self.offers.push(copy);
            } else {
                let _ = std::fs::remove_file(&copy.file);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn move_offer(copy: &RecoveryCopy, offered: &Path) -> std::io::Result<()> {
    let existing = |path: &Path| match recovery::read(path) {
        Ok((record, _)) => Ok(Some(record)),
        Err(recovery::RecoveryError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(std::io::Error::other(error.to_string())),
    };
    let same = |record: &Record| {
        record.id == copy.record.id
            && record.kind == copy.record.kind
            && record.revision == copy.record.revision
            && record.open_form == copy.record.open_form
    };
    let mut to = offered.join(copy.file.file_name().unwrap_or_default());
    let mut there = existing(&to)?;
    if there.as_ref().is_some_and(|record| !same(record)) {
        let revision = soliddraft_document::ContentHash::of_bytes(copy.record.revision.as_str().as_bytes());
        to = offered.join(format!(
            "{}-{}.{}.recovery",
            copy.record.id,
            revision.as_str().replace(':', "-"),
            copy.record.kind.extension()
        ));
        there = existing(&to)?;
    }
    if let Some(record) = there {
        if !same(&record) {
            return Err(std::io::Error::other("a different recovery copy already occupies the destination"));
        }
        if record.written_ms >= copy.record.written_ms {
            return std::fs::remove_file(&copy.file);
        }
    }
    std::fs::create_dir_all(offered)?;
    std::fs::rename(&copy.file, to)
}

/// A session folder as a shelf, for the writer thread.
#[cfg(not(target_arch = "wasm32"))]
struct FolderShelf(PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl Shelf for FolderShelf {
    fn put(&self, record: &Record, document: &[u8]) -> Result<(), String> {
        recovery::write(&self.0, record, document).map(|_| ()).map_err(|e| e.to_string())
    }

    fn remove(&self, id: DocumentId, kind: DocKind) -> Result<(), String> {
        recovery::remove(&self.0, id, kind).map_err(|e| e.to_string())
    }
}

/// Makes and locks a new session folder under `root`.
#[cfg(not(target_arch = "wasm32"))]
fn claim(root: &Path) -> std::io::Result<(PathBuf, File)> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = root.join(format!("{SESSION_PREFIX}{}-{nanos}", std::process::id()));
        let made = std::fs::create_dir(&dir).and_then(|()| File::create(dir.join(LOCK)));
        match made {
            Ok(lock) => match lock.try_lock() {
                Ok(()) => return Ok((dir, lock)),
                // Another app starting at the same moment took it for an ended session.
                Err(_) if attempt < 5 => continue,
                Err(e) => return Err(std::io::Error::other(e.to_string())),
            },
            Err(_) if attempt < 5 => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Starts the writer thread for the session folder `dir`.
#[cfg(not(target_arch = "wasm32"))]
fn writer(dir: PathBuf) -> (Sender<Job>, Receiver<Report>, JoinHandle<()>) {
    let (jobs, inbox) = channel::<Job>();
    let (report, failures) = channel();
    let thread = std::thread::Builder::new()
        .name("autosave".into())
        .spawn(move || {
            let shelf = FolderShelf(dir);
            for job in inbox {
                if let Some(failed) = perform(job, &shelf) {
                    let _ = report.send(failed);
                }
            }
        })
        .expect("the autosave thread starts");
    (jobs, failures, thread)
}

#[cfg(target_arch = "wasm32")]
impl Recovery {
    /// Starts autosave into the browser's storage for this site. What earlier visits left
    /// arrives a few frames later; the Recover documents window opens then if there is
    /// any.
    pub fn start_in_browser(policy: AutosavePolicy) -> Recovery {
        crate::documents_browser::start_recovery();
        Recovery {
            starting: true,
            policy,
            watches: Vec::new(),
            offers: Vec::new(),
            journals: Vec::new(),
            problems: Vec::new(),
            failures: Vec::new(),
            show: false,
            asked: false,
        }
    }

    /// Opens an offered copy before adopting it as this session's own. A loader
    /// refusal leaves the offer protected for the next visit.
    pub fn restore<T>(
        &mut self,
        key: &Path,
        open: impl FnOnce(&Record, &[u8]) -> Result<T, String>,
    ) -> Result<(Record, T), String> {
        let name = key.to_string_lossy().into_owned();
        let copy = crate::documents_browser::offered(&name).ok_or("this recovery copy is no longer here")?;
        let (record, bytes) =
            recovery::decode(std::io::Cursor::new(copy)).map_err(|e| format!("cannot restore {name}: {e}"))?;
        let document = open(&record, &bytes).map_err(|e| format!("cannot restore {}: {e}", record.name))?;
        crate::documents_browser::adopt(&name, &recovery::file_name(record.id, record.kind));
        self.offers.retain(|c| c.file != key);
        Ok((record, document))
    }

    /// Deletes an offered copy the user does not want.
    pub fn discard(&mut self, key: &Path) -> Result<(), String> {
        self.offers.retain(|c| c.file != key);
        crate::documents_browser::discard(&key.to_string_lossy());
        Ok(())
    }

    /// The page is closing. Its copies stay: a tab closed with unsaved work is offered at
    /// the next visit, as a crash is.
    pub fn close(self) {}

    fn send(&self, job: Job) {
        let shelf = crate::documents_browser::RecoveryShelf(job.copy_token());
        if let Some(report) = perform(job, &shelf).filter(|report| report.message.is_some()) {
            crate::documents_browser::report_copy(report);
        }
    }

    fn collect_reports(&mut self, now: Instant) {
        if self.starting
            && let Some(found) = crate::documents_browser::take_found()
        {
            self.starting = false;
            match found {
                Ok(found) => {
                    self.offers = found.offers;
                    self.problems = found.problems;
                    self.show = !self.offers.is_empty() || !self.problems.is_empty();
                }
                Err(e) => self.failures.push(format!("Autosave is off: {e}")),
            }
        }
        for report in crate::documents_browser::take_reports() {
            self.record_report(report, now);
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Shelf for crate::documents_browser::RecoveryShelf {
    fn put(&self, record: &Record, document: &[u8]) -> Result<(), String> {
        let bytes = recovery::encode(record, document).map_err(|e| e.to_string())?;
        crate::documents_browser::put(&recovery::file_name(record.id, record.kind), bytes, record.written_ms, self.0);
        Ok(())
    }

    fn remove(&self, id: DocumentId, kind: DocKind) -> Result<(), String> {
        crate::documents_browser::remove(&recovery::file_name(id, kind));
        Ok(())
    }
}

/// Follows one document, now with this edit count and `dirty` when it has unsaved changes. Returns
/// true when a copy is due; a copy no longer wanted is queued on `jobs`.
fn watch(w: &mut Watch, edits: u64, dirty: bool, policy: &AutosavePolicy, now: Instant, jobs: &mut Vec<Job>) -> bool {
    if !dirty {
        // Saved, or every edit undone back to the file.
        if w.written {
            jobs.push(Job::Remove(w.of.1, w.of.0));
            w.written = false;
        }
        w.trigger.reset();
        w.retry = None;
        w.pending = None;
        w.edits = edits;
        return false;
    }
    if edits != w.edits {
        // A frame can carry several edits, such as a script's batch of commands.
        w.trigger.edited(now, u32::try_from(edits.abs_diff(w.edits)).unwrap_or(u32::MAX));
        w.edits = edits;
        w.retry = None;
    }
    if w.trigger.due(policy, now) || (policy.enabled && w.retry.is_some_and(|at| now >= at)) {
        w.trigger.reset();
        w.retry = None;
        w.written = true;
        w.pending = Some(edits);
        return true;
    }
    false
}

/// The Recover documents window: one row per copy found after a crash, with what it is,
/// where its file lives and when the copy was made, Restore and Discard; then the damaged
/// copies that were skipped.
pub fn window(ctx: &egui::Context, state: &mut AppState) {
    // The app offers recovery on the start page only. Copies found after a document is
    // open wait for the start page's banner or File > Recover documents, so the window
    // never appears over a part and takes its clicks.
    let start = state.start.is_some();
    if let Some(r) = state.recovery.as_mut().filter(|r| r.show && !r.asked && !start) {
        r.show = false;
    }
    let Some(r) = state.recovery.as_mut().filter(|r| r.show) else { return };
    let mut open = true;
    let mut later = false;
    let mut actions = Vec::new();
    // In the middle of the window, clear of the start page's buttons and of the browser's
    // crash report journals in the corner.
    crate::look::dim_page(ctx);
    let window = egui::Window::new("Recover documents")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -40.0))
        .open(&mut open);
    window.show(ctx, |ui| {
        if r.offers.is_empty() {
            ui.label("No documents to recover.");
        } else if cfg!(target_arch = "wasm32") {
            ui.label("This browser kept changes from an earlier visit that were not saved:");
        } else {
            ui.label("SolidDraft did not close properly. These documents have changes that were not saved:");
        }
        egui::Grid::new("recovery_offers").num_columns(5).spacing([14.0, 6.0]).striped(true).show(ui, |ui| {
            if !r.offers.is_empty() {
                for heading in ["Document", "Location", "Last copy", "", ""] {
                    ui.label(egui::RichText::new(heading).strong());
                }
                ui.end_row();
            }
            for copy in &r.offers {
                let record = &copy.record;
                ui.label(format!("{} · {}", record.name, crate::recent::kind_name(Some(record.kind))));
                ui.label(place(record));
                ui.label(format!("{} ({})", crate::recent::when_text(record.written_ms), ago(record.written())));
                if ui.button("Restore").clicked() {
                    // The window stays for the others, though a document is open now.
                    r.asked = true;
                    actions.push(AppAction::RestoreRecovery(copy.file.clone()));
                }
                if ui.button("Discard").clicked() {
                    actions.push(AppAction::DiscardRecovery(copy.file.clone()));
                }
                ui.end_row();
            }
        });
        if !r.journals.is_empty() {
            ui.separator();
            ui.label("Crash report journals are available. Personal paths are replaced in the report copy.");
            for (index, journal) in r.journals.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("Session {}", index + 1));
                    if ui.button("Save crash report journal").clicked() {
                        actions.push(AppAction::ExportCrashJournal(journal.clone()));
                    }
                    if ui.button("Discard journal").clicked() {
                        actions.push(AppAction::DiscardRecovery(journal.clone()));
                    }
                });
            }
        }
        if !r.problems.is_empty() {
            ui.separator();
            for problem in &r.problems {
                ui.label(problem);
            }
        }
        ui.separator();
        later = ui.button("Later").on_hover_text("Keep the copies for the next start").clicked();
    });
    if !open || later {
        r.show = false;
        r.asked = false;
        // Damaged copies are reported once; they stay in the damaged folder.
        r.problems.clear();
    }
    for action in actions {
        state.push(action);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use soliddraft_document::hash::ContentHash;
    use soliddraft_document::manifest::{Entry, Manifest, Section, write_package};

    #[test]
    fn retries_ignore_superseded_snapshots_and_wait_for_the_next_result() {
        let root = std::env::temp_dir().join(format!("soliddraft-retry-generation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let policy = AutosavePolicy { enabled: true, interval_seconds: 10, edits: 1 };
        let mut session = Recovery::start(&root, policy).unwrap();
        let id = DocumentId::new();
        let watched = Watch::new((DocKind::Part, id));
        session.watches = vec![Watch { edits: 2, written: true, pending: Some(2), ..watched }];
        let now = Instant::now();
        for retry in [(id, DocKind::Part, 1), (DocumentId::new(), DocKind::Part, 2)] {
            session.record_report(Report { message: Some("old write failed".into()), copy: Some(retry) }, now);
            assert!(session.watches[0].retry.is_none());
        }
        session.record_report(Report { message: Some("write failed".into()), copy: Some((id, DocKind::Part, 2)) }, now);
        let mut jobs = Vec::new();
        let w = &mut session.watches[0];
        assert!(!watch(w, 2, true, &policy, now + Duration::from_secs(1), &mut jobs));
        assert!(watch(w, 2, true, &policy, now + Duration::from_secs(10), &mut jobs));
        assert!(!watch(w, 2, true, &policy, now + Duration::from_secs(60), &mut jobs));
        session.close();
        std::fs::remove_dir_all(root).unwrap();
    }

    fn write_test_copy(folder: &Path, id: DocumentId, truth: &[u8]) -> PathBuf {
        let revision = ContentHash::of_bytes(truth);
        let mut manifest = Manifest::new(id, DocKind::Part, revision.clone());
        manifest.sections = vec![Section::required("part.json")];
        let document = write_package(&manifest, &[Entry::new("part.json", truth)]).unwrap();
        let record = Record::new(id, DocKind::Part, "Work", None, revision);
        recovery::write(folder, &record, &document).unwrap()
    }

    #[test]
    fn divergent_session_copies_both_survive_adoption_and_restart() {
        let root = std::env::temp_dir().join(format!("soliddraft-divergent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut session = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        let id = DocumentId::new();
        for (name, truth) in [("session-one", b"one"), ("session-two", b"two")] {
            let ended = root.join(name);
            std::fs::create_dir(&ended).unwrap();
            File::create(ended.join(LOCK)).unwrap();
            write_test_copy(&ended, id, truth);
        }
        session.adopt_ended_sessions();
        assert_eq!(session.offers.len(), 2, "divergent unsaved revisions must not overwrite each other");
        let mut revisions: Vec<_> = session.offers.iter().map(|c| c.record.revision.clone()).collect();
        revisions.sort();
        session.close();
        let next = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        let mut reopened: Vec<_> = next.offers.iter().map(|c| c.record.revision.clone()).collect();
        reopened.sort();
        assert_eq!(reopened, revisions);
        next.close();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn quarantine_failure_keeps_unreadable_bytes_and_session_for_retry() {
        let root = std::env::temp_dir().join(format!("soliddraft-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut session = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        let ended = root.join("session-ended");
        std::fs::create_dir(&ended).unwrap();
        File::create(ended.join(LOCK)).unwrap();
        let source = ended.join("newer.dwprt.recovery");
        std::fs::write(&source, b"unreadable future copy").unwrap();
        std::fs::write(root.join(DAMAGED), b"blocked").unwrap();
        session.adopt_ended_sessions();
        assert_eq!(std::fs::read(&source).unwrap(), b"unreadable future copy");
        assert!(ended.join(LOCK).is_file());
        assert!(session.problems.iter().any(|p| p.contains("next start")));
        std::fs::remove_file(root.join(DAMAGED)).unwrap();
        session.close();
        let next = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        assert!(!ended.exists());
        let quarantined: Vec<_> = std::fs::read_dir(root.join(DAMAGED)).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(quarantined.len(), 1);
        assert_eq!(std::fs::read(&quarantined[0]).unwrap(), b"unreadable future copy");
        next.close();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn superseded_copy_is_deleted_and_newer_offer_is_unchanged() {
        let root = std::env::temp_dir().join(format!("soliddraft-adoption-superseded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut session = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        let ended = root.join("session-ended");
        std::fs::create_dir(&ended).unwrap();
        File::create(ended.join(LOCK)).unwrap();
        let id = DocumentId::new();
        let revision = ContentHash::of_bytes(b"work");
        let mut manifest = Manifest::new(id, DocKind::Part, revision.clone());
        manifest.sections = vec![Section::required("part.json")];
        let document = write_package(&manifest, &[Entry::new("part.json", b"work")]).unwrap();
        let mut record = Record::new(id, DocKind::Part, "Older", None, revision);
        record.written_ms = 1;
        let source = recovery::write(&ended.join(OFFERED), &record, &document).unwrap();
        record.written_ms = 2;
        record.name = "Newer".into();
        let destination = recovery::write(&session.folder().join(OFFERED), &record, &document).unwrap();
        let bytes = std::fs::read(&destination).unwrap();

        session.adopt_ended_sessions();

        assert!(!source.exists());
        assert!(!ended.exists());
        assert!(session.problems.is_empty());
        assert_eq!(session.offers.len(), 1);
        assert_eq!(session.offers[0].record, record);
        assert_eq!(std::fs::read(destination).unwrap(), bytes);
        session.close();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_adoption_keeps_source_bytes_and_session_for_retry() {
        let root = std::env::temp_dir().join(format!("soliddraft-adoption-failure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut session = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        let ended = root.join("session-ended");
        std::fs::create_dir(&ended).unwrap();
        File::create(ended.join(LOCK)).unwrap();
        let id = DocumentId::new();
        let revision = ContentHash::of_bytes(b"unsaved work");
        let mut manifest = Manifest::new(id, DocKind::Part, revision.clone());
        manifest.sections = vec![Section::required("part.json")];
        let document = write_package(&manifest, &[Entry::new("part.json", b"unsaved work")]).unwrap();
        let record = Record::new(id, DocKind::Part, "Unsaved", None, revision);
        let source = recovery::write(&ended, &record, &document).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        // A directory at the destination forces rename to fail, even when run as root.
        let destination = session.folder().join(OFFERED).join(source.file_name().unwrap());
        std::fs::create_dir_all(&destination).unwrap();
        assert!(std::fs::rename(&source, &destination).is_err());

        session.adopt_ended_sessions();

        assert!(source.exists(), "failed adoption deleted the only unsaved copy");
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        assert!(ended.is_dir(), "failed adoption must retain the ended session");
        assert!(ended.join(LOCK).is_file(), "the next start must be able to claim the session");
        assert_eq!(session.problems.len(), 1);
        assert!(session.problems[0].contains(&source.display().to_string()));
        assert!(session.problems[0].contains("next start"));
        assert!(session.offers.is_empty());

        std::fs::remove_dir(&destination).unwrap();
        session.close();
        let next = Recovery::start(&root, AutosavePolicy::default()).unwrap();
        assert!(next.problems.is_empty());
        assert!(next.show);
        assert_eq!(next.offers.len(), 1);
        assert_eq!(std::fs::read(&next.offers[0].file).unwrap(), bytes);
        assert!(!ended.exists());
        next.close();
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Where the document of a copy lives: its file, or that it was never saved.
fn place(record: &Record) -> String {
    match &record.path {
        None => "Never saved".to_owned(),
        // The browser saves by downloading: the name is all it knows.
        Some(path) if cfg!(target_arch = "wasm32") => {
            format!("Downloaded as {}", path.file_name().unwrap_or_default().to_string_lossy())
        }
        Some(path) => path.display().to_string(),
    }
}

/// "just now", "5 min ago", "3 h ago" or "2 days ago".
fn ago(t: web_time::SystemTime) -> String {
    let s = t.elapsed().unwrap_or_default().as_secs();
    match s {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}
