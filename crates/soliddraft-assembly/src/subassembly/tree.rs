//! The sub-assembly files an assembly places, at every depth, and writing them so that
//! whoever places a changed one follows the change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use soliddraft_document::{ContentHash, DocKind, DocumentId, FolderIndex, StatedName};

use crate::cuts::files::FileChange;
use crate::cuts::parts::copy_path;
use crate::document::{AssemblyDocument, EditError};
use crate::file::AssemblyPackage;
use crate::path::{ComponentId, OccurrencePath, SourceId, Step};
use crate::schema::Assembly;

/// One sub-assembly file of the tree, as it is on disk.
pub(crate) struct TreeFile {
    pub id: DocumentId,
    pub file: PathBuf,
    pub truth: Assembly,
    bytes: Vec<u8>,
    revision: ContentHash,
    called: Option<StatedName>,
    /// The file each of its sources places, by index in [`Tree::files`].
    places: BTreeMap<SourceId, usize>,
}

/// Every sub-assembly file under a root, each once, after every file it places.
pub(crate) struct Tree {
    pub files: Vec<TreeFile>,
    /// The file each of the root's sources places.
    root: BTreeMap<SourceId, usize>,
}

/// What [`AssemblyDocument::follow`] wrote.
#[derive(Default)]
pub(crate) struct Followed {
    pub changes: Vec<FileChange>,
    pub packages: Vec<AssemblyPackage>,
    /// The files left as they were, by index in [`Tree::files`], each with the copy made.
    pub copies: Vec<(usize, PathBuf)>,
}

/// A file written as another: the copy's document and where it goes.
type Copied = Option<(DocumentId, PathBuf)>;

impl Tree {
    /// The index of the file at `file`.
    pub(crate) fn at(&self, file: &Path) -> Option<usize> {
        let sought = located(file);
        self.files.iter().position(|f| located(&f.file) == sought)
    }

    /// The files that place `file`, directly or through others, and `file` itself.
    pub(crate) fn placing(&self, file: usize) -> Vec<usize> {
        let mut found = vec![file];
        for (index, held) in self.files.iter().enumerate() {
            if held.places.values().any(|child| found.contains(child)) {
                found.push(index);
            }
        }
        found
    }

    /// `path`, read from `holder` (the root when `None`), with a step to the component `moved`
    /// names put before each component it moves: where a part is once a new sub-assembly
    /// places it.
    pub(crate) fn remap(
        &self,
        root: &Assembly,
        holder: Option<usize>,
        path: &OccurrencePath,
        moved: &dyn Fn(Option<usize>, ComponentId) -> Option<ComponentId>,
    ) -> OccurrencePath {
        let mut at = Some(holder);
        let mut steps = Vec::with_capacity(path.steps().len() + 1);
        for step in path.steps() {
            if let Some(file) = at {
                if let Some(through) = moved(file, step.component) {
                    steps.push(Step::component(through));
                }
                let truth = file.map_or(root, |i| &self.files[i].truth);
                let places = file.map_or(&self.root, |i| &self.files[i].places);
                at = truth.component(step.component).and_then(|c| places.get(&c.source)).map(|i| Some(*i));
            }
            steps.push(*step);
        }
        OccurrencePath(steps)
    }

    fn repin(
        &self,
        truth: &mut Assembly,
        places: &BTreeMap<SourceId, usize>,
        parts: &BTreeMap<DocumentId, ContentHash>,
        (written, copied): (&[Option<ContentHash>], &[Copied]),
        holder: &Path,
    ) -> Result<(), EditError> {
        for source in &mut truth.sources {
            if let Some(&child) = places.get(&source.id) {
                let Some(revision) = &written[child] else { continue };
                if source.document.pinned != self.files[child].revision {
                    return Err(EditError::Invalid(format!(
                        "{} places an earlier {}; update it first",
                        name(holder),
                        name(&self.files[child].file)
                    )));
                }
                source.document.pinned = revision.clone();
                if let Some((id, copy)) = &copied[child] {
                    source.document.id = Some(*id);
                    source.document.set_path(holder, copy);
                }
            } else if let Some(revision) = source.document.id.and_then(|id| parts.get(&id)) {
                source.document.pinned = revision.clone();
            }
        }
        Ok(())
    }
}

impl AssemblyDocument {
    /// For each file of `tree`, the assemblies outside this one that hold it, or hold a file
    /// above it: what it shows is what they show.
    pub(crate) fn held_elsewhere(&self, tree: &Tree) -> Vec<Vec<PathBuf>> {
        if tree.files.is_empty() {
            return Vec::new();
        }
        let files = tree.files.iter().map(|f| f.file.as_path()).chain(self.path());
        let mut folders: BTreeSet<PathBuf> = files.filter_map(|p| p.parent().map(PathBuf::from)).collect();
        folders.extend(self.options.search.iter().cloned());
        let index = FolderIndex::scan(folders);
        let own: BTreeSet<DocumentId> = tree.files.iter().map(|f| f.id).chain([self.id()]).collect();
        let users = |file: &TreeFile| -> BTreeSet<PathBuf> {
            let used = index.where_used(file.id).into_iter();
            let outside = used.filter(|e| e.identity.kind == DocKind::Assembly && !own.contains(&e.identity.id));
            outside.map(|e| e.path.clone()).collect()
        };
        let mut held: Vec<BTreeSet<PathBuf>> = tree.files.iter().map(users).collect();
        // Every file comes after those it places, so from the end each is done before them.
        for above in (0..held.len()).rev() {
            let users = held[above].clone();
            for &child in tree.files[above].places.values() {
                held[child].extend(users.iter().cloned());
            }
        }
        held.into_iter().map(|users| users.into_iter().collect()).collect()
    }

    /// The sub-assembly files `root` places, at every depth. One that cannot be read is left
    /// out: nothing can be written into it.
    pub(crate) fn subassembly_tree(&self, root: &Assembly) -> Tree {
        let mut files = Vec::new();
        let places = self.visit(root, self.path(), &mut BTreeMap::new(), &mut files);
        Tree { files, root: places }
    }

    fn visit(
        &self,
        truth: &Assembly,
        holder: Option<&Path>,
        seen: &mut BTreeMap<PathBuf, Option<usize>>,
        files: &mut Vec<TreeFile>,
    ) -> BTreeMap<SourceId, usize> {
        let mut places = BTreeMap::new();
        for source in truth.sources.iter().filter(|s| s.document.kind == DocKind::Assembly) {
            let resolved = self.resolver_at(holder).resolve(&source.document);
            let Some(file) = resolved.target().and_then(|t| t.path().map(PathBuf::from)) else { continue };
            let key = located(&file);
            let index = match seen.get(&key) {
                Some(index) => *index,
                None => {
                    // One that contains itself is not followed round.
                    seen.insert(key.clone(), None);
                    let read = std::fs::read(&file)
                        .ok()
                        .and_then(|bytes| Some((AssemblyPackage::from_bytes(bytes.clone()).ok()?, bytes)));
                    let index = read.map(|(package, bytes)| {
                        let truth = (**package.assembly()).clone();
                        let places = self.visit(&truth, Some(&file), seen, files);
                        files.push(TreeFile {
                            id: package.id(),
                            revision: package.manifest().semantic_hash.clone(),
                            called: soliddraft_document::stated_name(std::io::Cursor::new(&bytes)),
                            file: file.clone(),
                            truth,
                            bytes,
                            places,
                        });
                        files.len() - 1
                    });
                    seen.insert(key, index);
                    index
                }
            };
            if let Some(index) = index {
                places.insert(source.id, index);
            }
        }
        places
    }

    /// Makes, in memory, the new bytes of every file of `tree` that `change` alters, that
    /// places a part of `parts` or that places one of those made, and pins `root` to them. A
    /// file that places an earlier revision than the one on disk of a file to be written is
    /// refused: it is updated first. `extra` holds files that are not written yet. A file of
    /// `keep` that would change in more than its pins is left as it is: a copy beside it is
    /// written instead, and what placed it places the copy.
    pub(crate) fn follow(
        &self,
        tree: &Tree,
        root: &mut Assembly,
        parts: &BTreeMap<DocumentId, ContentHash>,
        extra: Vec<AssemblyPackage>,
        keep: &BTreeSet<usize>,
        mut change: impl FnMut(usize, &mut Assembly) -> Result<(), EditError>,
    ) -> Result<Followed, EditError> {
        let mut out = Followed { packages: extra, ..Default::default() };
        let mut written: Vec<Option<ContentHash>> = vec![None; tree.files.len()];
        let mut copied: Vec<Copied> = vec![None; tree.files.len()];
        for (index, file) in tree.files.iter().enumerate() {
            let mut now = file.truth.clone();
            change(index, &mut now)?;
            let shows_other = now != file.truth || file.places.values().any(|&child| copied[child].is_some());
            let copy = (keep.contains(&index) && shows_other).then(|| {
                let taken: Vec<PathBuf> = out.changes.iter().map(|c| c.path.clone()).collect();
                (DocumentId::new(), copy_path(&file.file, &taken))
            });
            tree.repin(&mut now, &file.places, parts, (&written, &copied), &file.file)?;
            if now == file.truth && copy.is_none() {
                continue;
            }
            now.prune_sources();
            now.normalize();
            now.validate().map_err(|e| EditError::Invalid(format!("{}: {}", name(&file.file), e.0)))?;
            let (id, path) = copy.as_ref().map_or((file.id, &file.file), |(id, path)| (*id, path));
            let called = file.called.clone().filter(|_| copy.is_none());
            let (bytes, revision, package) = self.written_subassembly(path, id, &now, out.packages.clone(), called)?;
            if let Some(store) = &self.options.revisions {
                store.record(id, &revision, &bytes);
                store.record(file.id, &file.revision, &file.bytes);
            }
            out.changes.push(FileChange {
                document: id,
                path: path.clone(),
                before: copy.is_none().then(|| file.bytes.clone()),
                after: Some(bytes),
                on_disk: true,
            });
            out.packages.push(package);
            written[index] = Some(revision);
            if let Some((_, path)) = &copy {
                out.copies.push((index, path.clone()));
            }
            copied[index] = copy;
        }
        let holder = self.path().unwrap_or_else(|| Path::new(""));
        tree.repin(root, &tree.root, parts, (&written, &copied), holder)?;
        Ok(out)
    }
}

fn name(file: &Path) -> String {
    file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file's place, absolute, to compare one resolution with another.
fn located(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}
