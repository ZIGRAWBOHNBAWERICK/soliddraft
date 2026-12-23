//! The files a scene file may name: those in its own folder and below. A scene never
//! reads anything else, so opening one cannot pull in files its user did not choose.

use std::path::{Path, PathBuf};

use crate::{ImportError, Scene};

/// Why a file a scene names was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// There is no such file.
    Missing,
    /// It is outside the folder of the opened file.
    Outside,
}

impl Refused {
    /// A note's words for `what`, such as "the texture ../a.png".
    pub(crate) fn words(self, what: &str) -> String {
        match self {
            Refused::Missing => format!("{what} cannot be found; it is left out"),
            Refused::Outside => format!("{what} is outside the folder of the opened file; it is not read"),
        }
    }
}

/// Notes the files of one kind, such as "textures", that were not read: one note for
/// those missing and one for those outside the folder, each naming its files.
pub(crate) fn note_unread(scene: &mut Scene, what: &str, files: &[(Refused, String)]) {
    for (why, words) in [
        (Refused::Missing, "that cannot be found are left out"),
        (Refused::Outside, "outside the folder of the opened file are not read"),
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
}

impl Folder {
    /// The folder `file` is in.
    pub(crate) fn of(file: &Path) -> Result<Folder, ImportError> {
        let dir = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let root = dir.canonicalize().map_err(|e| ImportError(format!("{}: {e}", dir.display())))?;
        Ok(Folder { root })
    }

    /// Where `path` really is, when it is a file in the folder. Symbolic links are
    /// followed first, so a link out of the folder is outside it.
    pub(crate) fn allow(&self, path: &Path) -> Result<PathBuf, Refused> {
        match path.canonicalize() {
            Ok(real) if !real.is_file() => Err(Refused::Missing),
            Ok(real) if real.starts_with(&self.root) => Ok(real),
            Ok(_) => Err(Refused::Outside),
            Err(_) if self.leaves(path) => Err(Refused::Outside),
            Err(_) => Err(Refused::Missing),
        }
    }

    /// Whether a path that names no file points out of the folder all the same.
    fn leaves(&self, path: &Path) -> bool {
        let mut at = PathBuf::new();
        for part in path.components() {
            match part {
                std::path::Component::ParentDir => {
                    at.pop();
                }
                std::path::Component::CurDir => {}
                other => at.push(other),
            }
        }
        at.is_absolute() && !at.starts_with(&self.root)
    }

    /// `path` as a note names it: from the folder for a file in it, else whole.
    pub(crate) fn name(&self, path: &str) -> String {
        Path::new(path).strip_prefix(&self.root).map_or_else(|_| path.to_owned(), |p| p.display().to_string())
    }

    /// The bytes of the file `relative` names from `base`, a folder of the scene.
    pub(crate) fn read(&self, base: &Path, relative: &str) -> Result<Vec<u8>, Refused> {
        let real = self.allow(&base.join(relative.replace('\\', "/")))?;
        std::fs::read(real).map_err(|_| Refused::Missing)
    }
}
