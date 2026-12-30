//! Changes made to the files on the disk while their documents are shown: by another program,
//! another window or another person. They are looked for away from the window's thread, when the
//! window gets the focus and every few seconds while it has it. A page has no files to watch.

use crate::state::{AppState, OpenPart};
use soliddraft_document::{ContentHash, DocumentId};
use std::path::PathBuf;

/// What was seen of the files.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Default)]
pub(super) struct Disk {
    /// Counts the changes found.
    pub changes: u64,
    /// Counts the looks that saw a file for the first time. It was read before that, and may have
    /// changed in between, so what is made from the files is looked at again.
    first_seen: u64,
    /// The revision found in each open part's file that changed, and when the look at it began.
    parts: Vec<Found>,
    /// What changed below the drawing's assembly while that is not open.
    closed: Closed,
    #[cfg(not(target_arch = "wasm32"))]
    watch: watch::Watch,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Found {
    path: PathBuf,
    revision: ContentHash,
    at: u64,
}

/// What a look at a closed assembly was made from: the drawing, the assembly's file, the open
/// documents and the changes and new files on the disk until then.
type ClosedKey = (DocumentId, PathBuf, Vec<soliddraft_document::OpenDocument>, (u64, u64));

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Default)]
struct Closed {
    of: Option<ClosedKey>,
    /// `None` while it is looked at.
    answer: Option<Below>,
    /// The files of the documents it places.
    files: Vec<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    asked: Option<std::sync::mpsc::Receiver<(Below, Vec<PathBuf>)>>,
}

/// What is known of the parts below an assembly that is not open.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Below {
    Current,
    Changed(String),
    /// The assembly could not be read, or there is no file to read.
    Unknown,
}

impl super::State {
    /// Counts the changes others made to the files.
    pub(crate) fn files_changed(&self) -> u64 {
        self.disk.changes
    }

    /// Whether the file of an open part without edits holds a newer revision than its tab.
    pub(crate) fn file_is_newer(&self, part: &OpenPart) -> bool {
        let newer = |found: &Found| found.at > part.filed_at && found.revision != part.document.revision;
        !part.unsaved && self.disk.parts.iter().any(|f| Some(&f.path) == part.document.path.as_ref() && newer(f))
    }
}

/// What is known of the parts below the drawing's assembly, which is not open.
pub(super) fn below_closed(state: &AppState) -> Option<Below> {
    if cfg!(target_arch = "wasm32") { Some(Below::Unknown) } else { state.behind.disk.closed.answer.clone() }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn frame(_: &mut AppState, _: &egui::Context) {}

/// Called as an update is refused: a file missing now is seen to come back, however soon it does.
pub(super) fn note_missing(state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    for (path, stamp) in &mut state.behind.disk.watch.seen {
        if !path.exists() {
            *stamp = None;
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = state;
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use watch::frame;

#[cfg(not(target_arch = "wasm32"))]
mod watch {
    use super::*;
    use std::sync::mpsc::{Receiver, TryRecvError, channel};
    use std::time::{Duration, Instant, SystemTime};

    const EVERY: Duration = Duration::from_secs(2);

    /// When a file was last written and how long it is; `None` without a file.
    pub(super) type Stamp = Option<(SystemTime, u64)>;

    struct Seen {
        path: PathBuf,
        stamp: Stamp,
        /// The revision it holds, looked up for an open part's file when that changed.
        revision: Option<ContentHash>,
    }

    #[derive(Default)]
    pub(super) struct Watch {
        pub(super) seen: Vec<(PathBuf, Stamp)>,
        /// The assembly and the drawing the last look was for.
        shown: (Option<DocumentId>, Option<DocumentId>),
        next: Option<Instant>,
        /// The look under way, and when it began.
        asked: Option<(u64, Receiver<Vec<Seen>>)>,
    }

    fn stamp(path: &PathBuf) -> Stamp {
        let file = std::fs::metadata(path).ok()?;
        Some((file.modified().ok()?, file.len()))
    }

    /// Runs `work` beside the window, which is drawn again once it has ended.
    fn beside<T: Send + 'static>(
        ctx: &egui::Context,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<Receiver<T>> {
        let (send, answer) = channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("changed-files".into()).spawn(move || {
            let _ = send.send(work());
            ctx.request_repaint();
        });
        started.ok().map(|_| answer)
    }

    pub(in crate::behind) fn frame(state: &mut AppState, ctx: &egui::Context) {
        look(state, ctx);
        look_below(state, ctx);
    }

    fn look(state: &mut AppState, ctx: &egui::Context) {
        if let Some((at, asked)) = &state.behind.disk.watch.asked {
            let at = *at;
            match asked.try_recv() {
                Ok(seen) => {
                    state.behind.disk.watch.asked = None;
                    take(state, seen, at);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => state.behind.disk.watch.asked = None,
            }
        }
        // Without the focus nothing is looked for; with it again, at once.
        if !ctx.input(|i| i.focused) {
            state.behind.disk.watch.next = None;
            return;
        }
        let assembly = state.assembly.session.as_ref();
        let shown = (assembly.map(|s| s.instance), state.drawing.session.as_ref().map(|s| s.instance));
        let now = Instant::now();
        let watch = &state.behind.disk.watch;
        if let Some(next) = watch.next.filter(|next| *next > now && watch.shown == shown) {
            return ctx.request_repaint_after(next - now);
        }
        let parts: Vec<PathBuf> = std::iter::once(&state.doc.path)
            .chain(state.tabs.open_parts().map(|part| &part.document.path))
            .flatten()
            .cloned()
            .collect();
        let mut files = parts.clone();
        files.extend(assembly.into_iter().flat_map(|s| s.doc.source_files()));
        files.extend(state.drawing.session.as_ref().filter(|d| d.doc.path.is_some()).map(|d| d.model_stored_path()));
        files.extend(state.behind.disk.closed.files.iter().cloned());
        files.sort();
        files.dedup();
        let watch = &mut state.behind.disk.watch;
        watch.shown = shown;
        watch.next = Some(now + EVERY);
        if files.is_empty() {
            watch.seen.clear();
            return;
        }
        let known = watch.seen.clone();
        let at = crate::document::tick();
        let asked = beside(ctx, move || {
            let see = |path: PathBuf| {
                let stamp = stamp(&path);
                let changed = known.iter().any(|(at, was)| *at == path && *was != stamp);
                let revision = (changed && parts.contains(&path))
                    .then(|| soliddraft_document::identify_file(&path).ok().map(|file| file.revision))
                    .flatten();
                Seen { path, stamp, revision }
            };
            files.into_iter().map(see).collect()
        });
        watch.asked = asked.map(|asked| (at, asked));
    }

    fn take(state: &mut AppState, seen: Vec<Seen>, at: u64) {
        let disk = &mut state.behind.disk;
        let was = std::mem::take(&mut disk.watch.seen);
        let changed = |now: &Seen| was.iter().any(|(path, stamp)| *path == now.path && *stamp != now.stamp);
        let any = seen.iter().any(changed);
        let first = seen.iter().any(|now| was.iter().all(|(path, _)| *path != now.path));
        disk.parts.retain(|f| seen.iter().any(|now| now.path == f.path && now.revision.is_none() && !changed(now)));
        let found = |now: &Seen| Some(Found { path: now.path.clone(), revision: now.revision.clone()?, at });
        disk.parts.extend(seen.iter().filter_map(found));
        disk.watch.seen = seen.into_iter().map(|now| (now.path, now.stamp)).collect();
        disk.changes += u64::from(any);
        disk.first_seen += u64::from(first);
        if any || first {
            let open = crate::assembly::documents(state);
            if let Some(s) = state.assembly.session.as_mut() {
                s.doc.refresh_references(open);
            }
        }
    }

    /// Looks below the drawing's assembly while that is not the open one.
    fn look_below(state: &mut AppState, ctx: &egui::Context) {
        let assembly = crate::assembly_files::drawing::drawing_is_of_assembly(state);
        let drawn = state.drawing.session.as_ref().filter(|_| assembly && !super::super::draws_open_assembly(state));
        let Some((drawing, file)) = drawn.and_then(|s| Some((s.instance, s.model_file()?))) else {
            state.behind.disk.closed = Closed::default();
            return;
        };
        let open = crate::assembly::documents(state);
        let of = (drawing, file, open, (state.behind.disk.changes, state.behind.disk.first_seen));
        let closed = &mut state.behind.disk.closed;
        if closed.of.as_ref() != Some(&of) {
            if closed.of.as_ref().is_none_or(|was| (was.0, &was.1) != (of.0, &of.1)) {
                closed.answer = None;
            }
            let (file, open) = (of.1.clone(), of.2.clone());
            let search = crate::settings::file_locations().search_folders().to_vec();
            closed.of = Some(of);
            closed.asked = beside(ctx, move || match soliddraft_assembly::look_below(&file, &open, &search) {
                Ok(found) => (found.changed.map_or(Below::Current, Below::Changed), found.files),
                Err(_) => (Below::Unknown, Vec::new()),
            });
        }
        let (answer, files) = match closed.asked.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => found,
            Some(Err(TryRecvError::Disconnected)) => (Below::Unknown, Vec::new()),
            _ => return,
        };
        closed.answer = Some(answer);
        closed.asked = None;
        if closed.files != files {
            closed.files = files;
            // These are watched from now on.
            state.behind.disk.watch.next = None;
            ctx.request_repaint();
        }
    }
}
