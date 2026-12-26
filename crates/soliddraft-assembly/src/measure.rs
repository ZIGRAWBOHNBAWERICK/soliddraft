//! What measuring a component reads: its own part's exact body.

use std::sync::Arc;

use soliddraft_kernel_api::Kernel;

use crate::document::{AssemblyDocument, ExactInput};
use crate::path::OccurrencePath;
use crate::store::DefinitionIndex;

impl AssemblyDocument {
    /// What the part shown at `path` is rebuilt from, and the kernel to rebuild it on, so that
    /// the rebuild can run beside the window. The part is as the assembly shows it, its cuts
    /// and configuration included. `file` asks for its file even where it is built already, to
    /// send to a worker. `None` where a component has no such part: a mesh, or a file that is
    /// missing.
    pub fn measured_input(
        &self,
        path: &OccurrencePath,
        file: bool,
    ) -> Option<(DefinitionIndex, ExactInput, Arc<dyn Kernel>)> {
        let definition = self.table().definition(self.table().find(path)?);
        let kernel = self.options.display.as_deref()?.kernel_source()?.kernel().clone();
        let input = if file { self.exact_file(definition) } else { self.exact_input(definition) };
        Some((definition, input.ok()?, kernel))
    }
}
