//! The files a scene file may name: those in its own folder and below, and in the few
//! folders its format adds, such as a URDF's ROS package. A scene never reads anything
//! else, so opening one cannot pull in files its user did not choose.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::{ImportError, Scene};

/// Why a file a scene names was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// There is no such file.
    Missing,
    /// It is outside the folder of the opened file.
    Outside,
    /// A texture that is damaged, or not an image of a type this import keeps.
    Unreadable,
}

impl Refused {
    /// A note's words for `what`, such as "the texture ../a.png".
    pub(crate) fn words(self, what: &str) -> String {
        match self {
            Refused::Missing => format!("{what} cannot be found; it is left out"),
            Refused::Outside => format!("{what} is outside the folder of the opened file; it is not read"),
            Refused::Unreadable => {
                format!("{what} is damaged or not an image of a type this import keeps; it is left out")
            }
        }
    }
}

/// Notes the files of one kind, such as "textures", that were not read: one note for
/// each reason it was not read, naming its files.
pub(crate) fn note_unread(scene: &mut Scene, what: &str, files: &[(Refused, String)]) {
    for (why, words) in [
        (Refused::Missing, "that cannot be found are left out"),
        (Refused::Outside, "outside the folder of the opened file are not read"),
        (Refused::Unreadable, "that are damaged or not images of a type this import keeps are left out"),
    ] {
        let mut names: Vec<String> = Vec::new();
        for (_, name) in files.iter().filter(|f| f.0 == why) {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        scene.note_each(&format!("{what} {words}"), &names);
    }
}

/// The folder of an opened scene file.
#[derive(Clone, Debug)]
pub(crate) struct Folder {
    root: PathBuf,
    /// Folders outside `root` that are read too.
    also: Vec<PathBuf>,
    /// The files allowed from those, each after its folder; clones share the list.
    outside: Arc<Mutex<BTreeSet<(PathBuf, PathBuf)>>>,
}

/// A path from a folder to a file in it, written with `/` on every system, as scene files
/// write it.
pub(crate) fn within(relative: &Path) -> String {
    relative.display().to_string().replace(std::path::MAIN_SEPARATOR, "/")
}

impl Folder {
    /// The folder `file` is in.
    pub(crate) fn of(file: &Path) -> Result<Folder, ImportError> {
        let dir = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let root = dir.canonicalize().map_err(|e| ImportError(format!("{}: {e}", dir.display())))?;
        Ok(Folder { root, also: Vec::new(), outside: Arc::default() })
    }

    /// The folder itself.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Reads `dir` and below too; `dir` is canonical.
    pub(crate) fn also(&mut self, dir: PathBuf) {
        if !self.holds(&dir) {
            self.also.push(dir);
        }
    }

    /// The files allowed from outside the folder itself, each after the folder that
    /// let it in.
    pub(crate) fn read_outside(&self) -> Vec<(PathBuf, PathBuf)> {
        self.outside.lock().map(|o| o.iter().cloned().collect()).unwrap_or_default()
    }

    fn holds(&self, path: &Path) -> bool {
        path.starts_with(&self.root) || self.also.iter().any(|d| path.starts_with(d))
    }

    /// Where `path` really is, when it is a file in the folder. Symbolic links are
    /// followed first, so a link out of the folder is outside it.
    pub(crate) fn allow(&self, path: &Path) -> Result<PathBuf, Refused> {
        match path.canonicalize() {
            Ok(real) if !real.is_file() => Err(Refused::Missing),
            Ok(real) if real.starts_with(&self.root) => Ok(real),
            Ok(real) => {
                let dir = self.also.iter().find(|d| real.starts_with(d)).ok_or(Refused::Outside)?;
                if let Ok(mut outside) = self.outside.lock() {
                    outside.insert((dir.clone(), real.clone()));
                }
                Ok(real)
            }
            Err(_) if self.leaves(path) => Err(Refused::Outside),
            Err(_) => Err(Refused::Missing),
        }
    }

    /// Whether a path that names no file points out of the folder all the same.
    fn leaves(&self, path: &Path) -> bool {
        let Ok(path) = std::path::absolute(path) else { return false };
        let mut at = PathBuf::new();
        for part in path.components() {
            match part {
                Component::ParentDir => {
                    at.pop();
                }
                Component::CurDir => {}
                other => at.push(other),
            }
            // Links are followed as they are met, as the folder's own path was, so a
            // missing file reached through a linked folder is still in that folder.
            if let Ok(real) = at.canonicalize() {
                at = real;
            }
        }
        !self.holds(&at)
    }

    /// `path` as a note names it: from the folder for a file in it, else whole.
    pub(crate) fn name(&self, path: &str) -> String {
        Path::new(path).strip_prefix(&self.root).map_or_else(|_| path.to_owned(), within)
    }

    /// The bytes of the file `relative` names from `base`, a folder of the scene.
    pub(crate) fn read(&self, base: &Path, relative: &str) -> Result<Vec<u8>, Refused> {
        let real = self.allow(&base.join(relative.replace('\\', "/")))?;
        std::fs::read(real).map_err(|_| Refused::Missing)
    }
}
