//! Replace, mirror and pattern: the operations on the parts of an open assembly. Each
//! is one undo step: the whole truth before it is kept, and the result is read and shown
//! before it is accepted.

mod mirror;
mod pattern;
mod refresh;
mod replace;

use std::path::{Path, PathBuf};

use soliddraft_document::resolve::{Location, Resolution};
use soliddraft_document::{DocKind, DocRef};

pub use mirror::{MirrorAxis, MirrorChoice, MirrorPlane, Mirrored, PlannedCopy, mirrored_placement};
pub use pattern::FollowSource;
pub use replace::Replaced;

use crate::document::{AssemblyDocument, EditError, TruthImage};
use crate::path::{ComponentId, OccurrencePath, Step};
use crate::schema::Assembly;
use crate::source::KernelSource;

/// Where the files an operation makes go. The default is the disk; a page with no folders
/// keeps them and downloads them.
pub trait Publish {
    /// Writes a new file; refused when one is there.
    fn publish(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String>;
    /// Takes back a file published a moment ago, when the operation is refused.
    fn withdraw(&mut self, path: &Path, bytes: &[u8]);
}

/// Files on the disk.
pub struct DiskFiles;

impl Publish for DiskFiles {
    fn publish(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        soliddraft_document::save_new(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    fn withdraw(&mut self, path: &Path, bytes: &[u8]) {
        if std::fs::read(path).is_ok_and(|now| now == bytes) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

fn root_path(component: ComponentId) -> OccurrencePath {
    OccurrencePath::root().child(Step::component(component))
}

impl AssemblyDocument {
    fn kernel_source(&self) -> Result<&KernelSource, EditError> {
        self.options
            .display
            .as_deref()
            .and_then(|d| d.kernel_source())
            .ok_or_else(|| invalid("this needs the parts' exact shapes, which are not available here"))
    }

    /// The document root component `component` places.
    pub fn placed_document(&self, component: ComponentId) -> Result<DocRef, EditError> {
        let c = self.assembly.component(component).ok_or(EditError::NoComponent(component))?;
        let source = self.assembly.source(c.source).ok_or_else(|| invalid("the component has no source"))?;
        Ok(source.document.clone())
    }

    /// The file `r`, held by the root, is in now, when it is in one.
    pub fn source_file(&self, r: &DocRef) -> Option<PathBuf> {
        match self.resolver().resolve(r) {
            Resolution::Found(t) => match t.location {
                Location::File(path) => Some(path),
                Location::Open(document) => document.path,
            },
            Resolution::Missing(_) => None,
        }
    }

    /// A reference to the document in `bytes`, a file at `path`, as this assembly stores
    /// it. The bytes are kept so the assembly shows it before anything is saved.
    pub fn reference_to(&self, path: &Path, bytes: &[u8]) -> Result<DocRef, EditError> {
        let identity =
            soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(|e| invalid(e.to_string()))?;
        if !matches!(identity.kind, DocKind::Part | DocKind::Assembly | DocKind::Mesh) {
            return Err(invalid(format!("a {} cannot be placed in an assembly", identity.kind)));
        }
        if let Some(revisions) = &self.options.revisions {
            revisions.record(identity.id, &identity.revision, bytes);
        }
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let mut r =
            DocRef::new(identity.id, identity.kind, absolute.to_string_lossy().replace('\\', "/"), identity.revision);
        if let Some(here) = self.path() {
            r.set_path(here, &absolute);
        }
        Ok(r)
    }

    /// The image undo returns to after a part operation: the whole truth, since one
    /// operation can touch any of it.
    fn whole_truth(&self) -> TruthImage {
        TruthImage {
            whole: Some(Box::new(self.assembly.clone())),
            next_id: self.assembly.next_id,
            ..Default::default()
        }
    }

    /// Reads `truth`'s structure and loads it, solves its mates when it has any, and makes
    /// it this document's as the undo step `label`.
    fn accept(&mut self, label: &str, mut truth: Assembly) -> Result<(), EditError> {
        truth.normalize();
        truth.format = truth.written_format().into();
        truth.validate().map_err(|e| invalid(e.0))?;
        let mut candidate = self.read_candidate(truth)?;
        self.solve_into(&mut candidate)?;
        self.commit(label, candidate);
        Ok(())
    }

    fn read_candidate(&self, truth: Assembly) -> Result<AssemblyDocument, EditError> {
        self.candidate(self.path().map(Path::to_path_buf), self.id(), truth, Vec::new()).map_err(|e| match e {
            crate::load::LoadError::Flatten(crate::occurrence::FlattenError::Cycle(at)) => EditError::Cycle(at),
            e => invalid(e.to_string()),
        })
    }

    fn solve_into(&mut self, candidate: &mut AssemblyDocument) -> Result<(), EditError> {
        if candidate.assembly.known_mates().any(|m| !candidate.assembly.unresolved_mates.contains(&m.id())) {
            self.solve_candidate(candidate).map_err(|refusal| invalid(refusal.to_string()))?;
        }
        Ok(())
    }

    /// Makes a read and solved candidate the document, as one undo step.
    fn commit(&mut self, label: &str, mut candidate: AssemblyDocument) {
        self.cancel_drag();
        // Rows that stay keep their item numbers.
        let numbered = self.item_numbering();
        if let Some(kept) = candidate.item_numbers_to_keep(&numbered) {
            candidate.assembly.item_numbers = kept;
            candidate.assembly.format = candidate.assembly.written_format().into();
        }
        let before = self.whole_truth();
        self.adopt(label, candidate, before);
        let open = self.options.open.clone();
        self.refresh_references(open);
    }
}
