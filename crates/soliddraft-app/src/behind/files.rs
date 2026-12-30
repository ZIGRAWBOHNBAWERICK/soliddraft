//! The files written from an older state, each kept with its document and with what was written,
//! so that Update writes over nothing else.

use super::{Shown, behind, listed, old, subject, undo_button};
use crate::state::{AppAction, AppState, NoteKind};
use soliddraft_assembly::BomView;
use soliddraft_document::{ContentHash, DocumentId};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How a file is written again.
#[derive(Clone, Debug)]
pub(crate) enum Again {
    Step,
    Glb,
    Robot,
    Bill(BomView),
    Sheet(soliddraft_drawing::export::Format),
    Picture(crate::renders::Shot),
}

/// What a writer may write over.
#[derive(Clone, Debug, Default)]
pub(crate) struct Over(Option<Arc<Own>>);

/// The files last written from the same document, each as it was written.
#[derive(Debug)]
struct Own {
    files: Vec<(PathBuf, ContentHash)>,
    /// A file there now is not one of them.
    differs: AtomicBool,
}

impl Over {
    /// Anything: the user named the file just now.
    pub(crate) fn named() -> Over {
        Over(None)
    }

    fn own(files: Vec<(PathBuf, ContentHash)>) -> Over {
        Over(Some(Arc::new(Own { files, differs: AtomicBool::new(false) })))
    }

    /// Whether `files` may be written now, asked just before they are. A page writes over nothing:
    /// it downloads.
    pub(crate) fn allows<'a>(&self, files: impl IntoIterator<Item = &'a Path>) -> Result<(), String> {
        let Some(own) = self.0.as_ref().filter(|_| cfg!(not(target_arch = "wasm32"))) else { return Ok(()) };
        for file in files {
            let now = match std::fs::read(file) {
                Ok(bytes) => ContentHash::of_bytes(&bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{} cannot be read: {e}", file_name(file))),
            };
            let why = match own.files.iter().find(|(path, _)| path == file) {
                Some((_, written)) if *written == now => continue,
                Some(_) => "has changed since it was written",
                None => "was already there",
            };
            own.differs.store(true, Ordering::Relaxed);
            return Err(format!("{} {why}", file_name(file)));
        }
        Ok(())
    }

    fn differs(&self) -> bool {
        self.0.as_ref().is_some_and(|own| own.differs.load(Ordering::Relaxed))
    }
}

/// A file written while what it was written from was behind.
struct Written {
    shown: Shown,
    /// The document it was written from.
    from: DocumentId,
    path: PathBuf,
    /// The files it came to, each as it was written.
    files: Vec<(PathBuf, ContentHash)>,
    /// What it has the old shape of.
    of: String,
    again: Again,
    /// Why the last Update left it as it was.
    left: Option<Left>,
}

#[derive(Clone)]
struct Left {
    why: String,
    /// Another's work is there: only the user can say that it may go.
    asks: bool,
}

/// A file being written, with what it will have the old shape of if it will.
struct Writing {
    path: PathBuf,
    old: Option<Written>,
    over: Over,
}

#[derive(Default)]
pub(super) struct Files {
    written: Vec<Written>,
    writing: Vec<Writing>,
}

impl Files {
    /// The old files written from `from`, those being written again left out.
    fn of(&self, shown: Shown, from: DocumentId) -> impl Iterator<Item = &Written> {
        let again = |w: &&Written| !self.writing.iter().any(|now| now.path == w.path);
        self.written.iter().filter(move |w| w.shown == shown && w.from == from).filter(again)
    }
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The old files of the document `shown` shows.
fn of(state: &AppState, shown: Shown) -> Vec<&Written> {
    subject(state, shown).map(|of| state.behind.files.of(shown, of.id).collect()).unwrap_or_default()
}

fn names(files: &[&Written]) -> Vec<String> {
    files.iter().map(|w| file_name(&w.path)).collect()
}

/// The old files as the end of what is said of a view that is behind. `again` is whether Update
/// writes them too.
pub(super) fn so_do(state: &AppState, shown: Shown, again: bool) -> String {
    let files = of(state, shown);
    let (also, all) = if again { (", and Update writes it again", ", and Update writes them again") } else { ("", "") };
    match files.len() {
        0 => String::new(),
        1 => format!(" The file {} does too{also}.", file_name(&files[0].path)),
        _ => format!(" The files {} do too{all}.", listed(&names(&files))),
    }
}

fn asks(w: &Written) -> bool {
    w.left.as_ref().is_some_and(|left| left.asks)
}

/// Why the files Update left alone are as they were.
fn left_alone(files: &[&Written]) -> Option<String> {
    let alone: Vec<&Written> = files.iter().copied().filter(|w| asks(w)).collect();
    match &alone[..] {
        [] => None,
        [one] => one.left.as_ref().map(|left| left.why.clone()),
        _ => Some(format!("{} have changed since they were written", listed(&names(&alone)))),
    }
}

fn write_over_button(shown: Shown) -> (&'static str, AppAction) {
    ("Write over", AppAction::WriteOver(shown))
}

/// Files that still have the old shape once their document has the new one.
pub(super) fn notice(state: &AppState, shown: Shown) -> Option<super::Notice> {
    let files = of(state, shown);
    let waiting: Vec<&Written> = files.iter().copied().filter(|w| !asks(w)).collect();
    let mut notice = if let Some(first) = waiting.first() {
        let (have, again) = if waiting.len() == 1 { ("has", "the file") } else { ("have", "the files") };
        let head = format!("{} {have} {} as it was", listed(&names(&waiting)), first.of);
        let detail = match waiting.iter().find_map(|w| w.left.as_ref()) {
            Some(left) => format!("Not written: {}.", left.why.trim_end_matches('.')),
            None => format!("Update writes {again} again."),
        };
        behind(shown, head, detail)
    } else {
        let head = left_alone(&files)?;
        let (it, has) = if files.len() == 1 { ("it", "has") } else { ("them", "have") };
        let detail = format!("{} {has} {} as it was. Update leaves {it} alone.", listed(&names(&files)), files[0].of);
        let mut notice = behind(shown, head, detail);
        notice.buttons = vec![write_over_button(shown)];
        notice
    };
    notice.close = Some(AppAction::CloseNotice(shown));
    Some(notice)
}

/// What an update left of the old files, and what the user can do about it beside its undo.
pub(super) fn after_update(state: &AppState, shown: Shown) -> (String, Vec<(&'static str, AppAction)>) {
    let files = of(state, shown);
    let mut buttons = vec![undo_button(shown)];
    if let Some(why) = left_alone(&files) {
        buttons.push(write_over_button(shown));
        return (format!("{why}, so Update left it alone."), buttons);
    }
    let still = match files.len() {
        0 => String::new(),
        1 => format!("{} still has the old shape.", file_name(&files[0].path)),
        _ => format!("{} still have the old shape.", listed(&names(&files))),
    };
    (still, buttons)
}

/// Stops naming the old files of the document `shown` shows.
pub(super) fn forget(state: &mut AppState, shown: Shown) {
    if let Some(of) = subject(state, shown) {
        state.behind.files.written.retain(|w| w.shown != shown || w.from != of.id);
    }
}

/// Called as a file is begun from `shown`: if that is behind, the file will be too.
pub(crate) fn writing(state: &mut AppState, shown: Shown, path: &Path, again: Again, over: &Over) {
    let old = old(state, shown).zip(subject(state, shown)).map(|(of, from)| Written {
        shown,
        from: from.id,
        path: path.to_owned(),
        files: Vec::new(),
        of,
        again,
        left: None,
    });
    let files = &mut state.behind.files;
    files.writing.retain(|w| w.path != path);
    files.writing.push(Writing { path: path.to_owned(), old, over: over.clone() });
}

/// Called once `path` is written, with the files it came to, or once it is clear that it is not:
/// what was there before is then as it was.
pub(crate) fn wrote(state: &mut AppState, path: &Path, done: Result<Vec<PathBuf>, String>) {
    let files = &mut state.behind.files;
    let Some(i) = files.writing.iter().position(|w| w.path == path) else { return };
    let now = files.writing.swap_remove(i);
    match done {
        Ok(made) => {
            files.written.retain(|w| w.path != path && !made.contains(&w.path));
            if let Some(mut old) = now.old {
                let written = |file: PathBuf| Some((ContentHash::of_bytes(&std::fs::read(&file).ok()?), file));
                old.files = made.into_iter().filter_map(written).map(|(hash, file)| (file, hash)).collect();
                files.written.push(old);
            }
        }
        Err(why) => {
            if let Some(w) = files.written.iter_mut().find(|w| w.path == path) {
                w.left = Some(Left { why, asks: now.over.differs() });
            }
        }
    }
}

/// Runs `write`, which writes `path` from `shown` and answers with the files it came to.
pub(crate) fn recorded<T>(
    state: &mut AppState,
    (shown, path, again): (Shown, &Path, Again),
    over: &Over,
    write: impl FnOnce(&mut AppState) -> Result<(T, Vec<PathBuf>), String>,
) -> Result<T, String> {
    writing(state, shown, path, again, over);
    match write(state) {
        Ok((made, files)) => {
            wrote(state, path, Ok(files));
            Ok(made)
        }
        Err(why) => {
            wrote(state, path, Err(crate::geometry_message::for_user(&why)));
            Err(why)
        }
    }
}

/// Writes the old files of the document `shown` shows again, now or beside the window. Each is
/// named until it is written. One the user deleted is not made again, and one that is no longer
/// as it was written is left as it is.
pub(super) fn write_again(state: &mut AppState, shown: Shown) {
    let Some(of) = subject(state, shown) else { return };
    let gone = |w: &Written| cfg!(not(target_arch = "wasm32")) && !w.path.exists();
    state.behind.files.written.retain(|w| w.shown != shown || w.from != of.id || !gone(w));
    let mut begin = Vec::new();
    for w in state.behind.files.written.iter_mut().filter(|w| w.shown == shown && w.from == of.id) {
        let over = Over::own(w.files.clone());
        match over.allows(w.files.iter().map(|(file, _)| file.as_path())) {
            Ok(()) => begin.push((w.path.clone(), w.again.clone(), over)),
            Err(why) => w.left = Some(Left { why, asks: over.differs() }),
        }
    }
    for (path, again, over) in begin {
        write(state, path, &again, over);
    }
}

/// Writes over the files Update left alone, as the user has now said.
pub fn write_over(state: &mut AppState, shown: Shown) {
    let these: Vec<_> =
        of(state, shown).into_iter().filter(|w| asks(w)).map(|w| (w.path.clone(), w.again.clone())).collect();
    for (path, again) in these {
        write(state, path, &again, Over::named());
    }
}

fn write(state: &mut AppState, path: PathBuf, again: &Again, over: Over) {
    let begun = match again {
        Again::Step => crate::step_assembly::export_to(state, path.clone(), over),
        Again::Glb => crate::assembly_files::blender::begin(state, path.clone(), Default::default(), over),
        Again::Robot => {
            crate::assembly_files::robot::export_to(state, &path, &over);
            Ok(())
        }
        Again::Bill(view) => {
            crate::assembly_report::export_to(state, &path, *view, &over);
            Ok(())
        }
        Again::Sheet(format) => {
            crate::drawing::export_sheet(state, *format, Some(path.clone()), &over);
            Ok(())
        }
        Again::Picture(shot) => crate::renders::begin_over(state, shot, path.clone(), over),
    };
    if let Err(why) = begun {
        if let Some(w) = state.behind.files.written.iter_mut().find(|w| w.path == path) {
            w.left = Some(Left { why: why.clone(), asks: false });
        }
        state.note(why, NoteKind::Error);
    }
}
