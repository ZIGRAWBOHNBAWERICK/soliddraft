//! Parts and sub-assemblies an assembly places that are in no file yet: those a STEP file
//! brought in, or that an operation made before the assembly's first save. They are held in
//! memory, and the first save puts them in a folder beside the assembly's file, named after
//! it with `.parts`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use soliddraft_document::kind::saved_path;
use soliddraft_document::{DocKind, DocumentId, identify};

use crate::document::AssemblyDocument;
#[cfg(not(target_arch = "wasm32"))]
use crate::file::FileError;

/// A document held in memory, with the file name it gets.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldMember {
    /// The document.
    pub id: DocumentId,
    /// Its file's name.
    pub name: String,
    /// Its file.
    pub bytes: Vec<u8>,
}

/// Where a save puts the members that are in no file yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemberFiles {
    /// The new folder they go in.
    pub folder: PathBuf,
    /// Each document's file and its bytes.
    pub files: Vec<(DocumentId, PathBuf, Vec<u8>)>,
}

impl MemberFiles {
    /// Each document's file.
    pub fn places(&self) -> BTreeMap<DocumentId, PathBuf> {
        self.files.iter().map(|(id, path, _)| (*id, path.clone())).collect()
    }
}

/// The folder beside `out` for its parts, the first of its numbered names that is not
/// `taken`.
pub(crate) fn free_folder(out: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let stem = out.file_stem().map_or_else(|| "Assembly".into(), |s| s.to_string_lossy().into_owned());
    let numbered = (2..).map(|k| format!("{stem}.parts {k}"));
    let names = std::iter::once(format!("{stem}.parts")).chain(numbered);
    names.map(|name| out.with_file_name(name)).find(|folder| !taken(folder)).expect("names do not run out")
}

/// Writes `files` in the new folder `folder` and then runs `last`, which writes the file
/// that needs them. Whatever fails, nothing is left.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_beside<T>(
    folder: &Path,
    files: &[(&Path, &[u8])],
    last: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    // Only a folder made here is ever removed.
    let parent = folder.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::create_dir(folder))
        .map_err(|e| format!("cannot make {name}: {e}"))?;
    let written = (|| {
        for (path, bytes) in files {
            soliddraft_document::save_atomic(path, bytes)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        }
        last()
    })();
    written.map_err(|error| match std::fs::remove_dir_all(folder) {
        Ok(()) => error,
        Err(left) => format!("{error}; {} could not be removed: {left}", folder.display()),
    })
}

impl AssemblyDocument {
    /// The documents among `held` this assembly places, at any depth, or placed before an
    /// edit that undo can take back.
    pub fn members_among<'a>(&self, held: &'a [HeldMember]) -> Vec<&'a HeldMember> {
        let mut wanted: Vec<DocumentId> = self.placed_ever();
        let mut seen: HashSet<DocumentId> = HashSet::new();
        while let Some(id) = wanted.pop() {
            if !seen.insert(id) {
                continue;
            }
            let member = held.iter().find(|m| m.id == id);
            let identity = member.and_then(|m| identify(Cursor::new(&m.bytes)).ok());
            wanted.extend(identity.iter().flat_map(|i| &i.references).filter_map(|r| r.id));
        }
        held.iter().filter(|m| seen.contains(&m.id)).collect()
    }

    /// Where a save as `out` puts the documents of `held` this assembly needs, in a folder
    /// that is not `taken`. `None` when it needs none of them.
    pub fn member_files(&self, out: &Path, held: &[HeldMember], taken: impl Fn(&Path) -> bool) -> Option<MemberFiles> {
        let needed = self.members_among(held);
        if needed.is_empty() {
            return None;
        }
        let folder = free_folder(&saved_path(out, DocKind::Assembly), taken);
        let mut names: BTreeSet<String> = BTreeSet::new();
        let files = needed.into_iter().map(|member| {
            let (stem, extension) = member.name.rsplit_once('.').unwrap_or((&member.name, ""));
            let numbered = (2..).map(|k| format!("{stem} {k}.{extension}"));
            let name = std::iter::once(member.name.clone())
                .chain(numbered)
                .find(|name| names.insert(name.to_lowercase()))
                .expect("names do not run out");
            (member.id, folder.join(name), member.bytes.clone())
        });
        let files = files.collect();
        Some(MemberFiles { folder, files })
    }

    /// Saves as [`AssemblyDocument::save`] does, together with `members`: their files first,
    /// then the assembly's own, which refers to them. A save that fails leaves no file of
    /// theirs, and the assembly as it was.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_with_members(&mut self, out: &Path, members: &MemberFiles) -> Result<PathBuf, FileError> {
        let files: Vec<(&Path, &[u8])> =
            members.files.iter().map(|(_, path, bytes)| (path.as_path(), bytes.as_slice())).collect();
        let saved = write_beside(&members.folder, &files, || {
            let write = |path: &Path, bytes: &[u8]| Ok(soliddraft_document::save_atomic(path, bytes)?);
            self.save_placing(Some(out), &members.places(), write).map_err(|e| e.to_string())
        });
        saved.map_err(|e| FileError::Io(std::io::Error::other(e)))
    }
}
