//! Opposite-hand files follow their sources: when a source changed, its opposite hand is
//! made again, keeping its identity. One with edits of its own is left as it is.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use soliddraft_document::{DocKind, DocRef, DocumentId};
use soliddraft_model::Document as PartDocument;

use super::mirror::{Making, MirrorChoice};
use super::{DiskFiles, invalid};
use crate::document::{AssemblyDocument, EditError};
use crate::file::AssemblyPackage;
use crate::occurrence::{Flags, OccurrenceIndex};

/// What following the sources did.
#[derive(Debug, Default)]
pub(crate) struct Followed {
    /// The documents made again.
    pub documents: Vec<DocumentId>,
    /// What the user should know.
    pub notes: Vec<String>,
}

fn name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Where `relative`, as the file `holder` stores it, is.
fn from_file(holder: &Path, relative: &str, kind: DocKind, id: DocumentId) -> PathBuf {
    let revision = soliddraft_document::ContentHash::of_bytes(&[]);
    DocRef::new(id, kind, relative, revision).stored_path(holder)
}

impl AssemblyDocument {
    /// Makes again every opposite-hand file under this assembly whose source changed.
    pub(crate) fn follow_opposite_hands(&mut self) -> Followed {
        let mut done = Followed::default();
        if self.kernel_source().is_err() {
            return done;
        }
        let sources: Vec<DocRef> = self.assembly.sources.iter().map(|s| s.document.clone()).collect();
        let mut seen = HashSet::new();
        for r in sources {
            if let Some(file) = self.source_file(&r) {
                self.follow_file(&file, &mut seen, &mut done);
            }
        }
        done
    }

    /// Follows the source of `file`, after those of everything it places.
    fn follow_file(&mut self, file: &Path, seen: &mut HashSet<PathBuf>, done: &mut Followed) {
        if !seen.insert(file.to_path_buf()) {
            return;
        }
        let Ok(bytes) = std::fs::read(file) else { return };
        let Ok(identity) = soliddraft_document::identify(std::io::Cursor::new(&bytes)) else { return };
        let result = match identity.kind {
            DocKind::Part => self.follow_part(file, &bytes),
            DocKind::Assembly => {
                let Ok(package) = AssemblyPackage::from_bytes(bytes) else { return };
                let truth = package.assembly().clone();
                for s in &truth.sources {
                    let placed = s.document.stored_path(file);
                    self.follow_file(&placed, seen, done);
                }
                self.follow_assembly(file, identity.id, &truth)
            }
            _ => return,
        };
        match result {
            Ok(Some(id)) => done.documents.push(id),
            Ok(None) => {}
            Err(e) => done.notes.push(format!("{} was not updated from its source: {e}", name(file))),
        }
    }

    fn follow_part(&mut self, file: &Path, bytes: &[u8]) -> Result<Option<DocumentId>, EditError> {
        let identity = soliddraft_model::file::PartIdentity::read(bytes).map_err(|e| invalid(e.to_string()))?;
        let Some(of) = identity.opposite_of() else { return Ok(None) };
        let source = from_file(file, &of.path, DocKind::Part, of.document);
        let Ok(source_bytes) = std::fs::read(&source) else { return Ok(None) };
        let now =
            soliddraft_document::identify(std::io::Cursor::new(&source_bytes)).map_err(|e| invalid(e.to_string()))?;
        if now.id != of.document || now.revision == of.revision {
            return Ok(None);
        }
        let kernel = self.kernel_source()?.kernel().clone();
        let current = PartDocument::from_bytes(bytes, kernel.clone()).map_err(|e| invalid(e.to_string()))?;
        if current.edited_since_made() {
            return Err(invalid("it has edits of its own"));
        }
        let made =
            PartDocument::opposite_hand(&source_bytes, kernel, of.path.clone(), Some(current.id())).map_err(invalid)?;
        made.save(file).map_err(|e| invalid(e.to_string()))?;
        Ok(Some(made.id()))
    }

    fn follow_assembly(
        &mut self,
        file: &Path,
        id: DocumentId,
        truth: &crate::schema::Assembly,
    ) -> Result<Option<DocumentId>, EditError> {
        let Some(of) = &truth.opposite_of else { return Ok(None) };
        let source = from_file(file, &of.path, DocKind::Assembly, of.document);
        let Ok(source_bytes) = std::fs::read(&source) else { return Ok(None) };
        let now =
            soliddraft_document::identify(std::io::Cursor::new(&source_bytes)).map_err(|e| invalid(e.to_string()))?;
        if now.id != of.document || now.revision == of.revision {
            return Ok(None);
        }
        if truth.without_opposite_hash() != of.generated {
            return Err(invalid("it has edits of its own"));
        }
        let mut from = AssemblyDocument::open(&source, self.options.clone()).map_err(|e| invalid(e.to_string()))?;
        from.finish_loading();
        // Each part stays what it was: the same file turned, or the opposite hand it had.
        let same: HashMap<DocumentId, _> = of.same.iter().copied().collect();
        let mut inner = BTreeMap::new();
        let table = from.table();
        for row in (1..table.len() as u32).map(OccurrenceIndex) {
            if table.flags(row).has(Flags::REMOVED) {
                continue;
            }
            if let Some(&flip) = same.get(&from.store().get(table.definition(row)).key.document) {
                inner.insert(table.path(row), MirrorChoice::Same { flip: Some(flip) });
            }
        }
        let mut disk = DiskFiles;
        let mut making = Making::new(&mut disk);
        for s in &truth.sources {
            let placed = s.document.stored_path(file);
            let of = std::fs::read(&placed)
                .ok()
                .and_then(|b| soliddraft_model::file::PartIdentity::read(&b).ok())
                .and_then(|p| p.opposite_of().map(|o| o.document));
            if let Some(of) = of {
                making.parts.insert(of, placed);
            }
        }
        let absolute = std::path::absolute(&source).map_err(|e| invalid(e.to_string()))?;
        let document = DocRef::new(now.id, DocKind::Assembly, absolute.to_string_lossy(), now.revision);
        let bytes = from.opposite_assembly(OccurrenceIndex::ROOT, &document, file, &inner, &mut making, Some(id))?;
        soliddraft_document::save_atomic(file, &bytes).map_err(|e| invalid(e.to_string()))?;
        Ok(Some(id))
    }
}
