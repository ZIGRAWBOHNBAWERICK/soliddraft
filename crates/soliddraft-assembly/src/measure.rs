//! The body behind a component, for measuring it where it stands.

use std::sync::Arc;

use soliddraft_kernel_api::{BodyId, Kernel};

use crate::document::AssemblyDocument;
use crate::mates::bodies::Scope;
use crate::path::OccurrencePath;

impl AssemblyDocument {
    /// The kernel and body of the part shown at `path`, at the revision the assembly shows.
    /// `None` for a mesh, a lattice, or a part whose file cannot be read: those are measured
    /// on what is drawn.
    pub fn measured_body(&mut self, path: &OccurrencePath) -> Option<(Arc<dyn Kernel>, BodyId)> {
        let source = {
            let scope = Scope::new(self.assembly(), self.table(), self.store());
            let source = scope.part_shown(path).ok()?;
            self.rebased_source(&source, &scope.chain(path))
        };
        let part = self.proof_part(&source).ok()?;
        let part = part.lock().expect("the part lock");
        if part.active_field().is_some() {
            return None;
        }
        Some((part.kernel().clone(), part.body()?))
    }
}
