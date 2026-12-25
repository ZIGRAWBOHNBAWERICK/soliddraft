//! Part files saved with an edit of the assembly: all of them or none, and put back when the
//! edit is undone.

use std::path::{Path, PathBuf};

use soliddraft_document::DocumentId;

use crate::document::EditError;

/// One part file an edit saves, before and after it. `None` where there is no file.
#[derive(Clone, Debug)]
pub(crate) struct FileChange {
    pub document: DocumentId,
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    /// False for a file a page holds, where there is no folder: the page puts it back
    /// ([`crate::AssemblyDocument::held_changes`]).
    pub on_disk: bool,
}

/// A file a page holds, as an undone or repeated edit finds it and leaves it. `None` where there
/// is no file.
#[derive(Clone, Debug)]
pub struct HeldChange {
    /// The document the file holds.
    pub document: DocumentId,
    /// The file's name.
    pub name: String,
    /// The file as the step finds it.
    pub from: Option<Vec<u8>>,
    /// The file as the step leaves it.
    pub to: Option<Vec<u8>>,
}

fn holds(path: &Path, bytes: Option<&[u8]>) -> bool {
    match bytes {
        Some(bytes) => std::fs::read(path).is_ok_and(|now| now == bytes),
        None => !path.exists(),
    }
}

/// Puts `to` where `from` was. What is there is not touched unless it is `from`.
fn put(path: &Path, from: Option<&[u8]>, to: Option<&[u8]>) -> Result<(), String> {
    if !holds(path, from) {
        return Err(format!("{} changed on disk", path.display()));
    }
    let done = match (from, to) {
        (None, Some(bytes)) => soliddraft_document::save_new(path, bytes),
        (_, Some(bytes)) => soliddraft_document::save_atomic(path, bytes),
        (Some(_), None) => std::fs::remove_file(path),
        (None, None) => Ok(()),
    };
    done.map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Saves every file, or leaves every file as it was.
pub(crate) fn save_all(changes: &[FileChange]) -> Result<(), EditError> {
    for (i, change) in changes.iter().enumerate() {
        if let Err(why) = put(&change.path, change.before.as_deref(), change.after.as_deref()) {
            take_back(&changes[..i]);
            return Err(EditError::Invalid(why));
        }
    }
    Ok(())
}

/// Undoes [`save_all`].
pub(crate) fn take_back(changes: &[FileChange]) {
    put_back(changes, true);
}

/// Puts the files as they were before the edit (`undo`) or after it. A file that is not as
/// the edit left it is the user's now and stays.
pub(crate) fn put_back(changes: &[FileChange], undo: bool) {
    for change in changes.iter().filter(|c| c.on_disk) {
        let (before, after) = (change.before.as_deref(), change.after.as_deref());
        let (from, to) = if undo { (after, before) } else { (before, after) };
        let _ = put(&change.path, from, to);
    }
}
