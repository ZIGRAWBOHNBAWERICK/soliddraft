//! Which files a USD stage may read, and what to say about the ones it could not.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use openusd::ar::{self, Asset, DefaultResolver, ResolvedPath, Resolver};
use openusd::pcp::CompositionDiagnostic;

use crate::folder::{Folder, Refused};

/// The default resolver, kept to the folder of the opened file.
#[derive(Clone)]
pub(crate) struct Confined {
    inner: Arc<DefaultResolver>,
    folder: Folder,
    /// The opened file, which is read wherever a link to it leads.
    opened: Option<PathBuf>,
    /// The paths refused for being outside the folder.
    refused: Arc<Mutex<BTreeSet<String>>>,
}

/// The file a resolved or anchored path is in: a packaged path's package.
fn file_of(path: &str) -> String {
    ar::split_package_relative_path_outer(path).map_or_else(|| path.to_owned(), |(package, _)| package)
}

impl Confined {
    pub(crate) fn new(folder: Folder, opened: &Path) -> Confined {
        let opened = opened.canonicalize().ok();
        Confined { inner: Arc::new(DefaultResolver::new()), folder, opened, refused: Arc::default() }
    }

    /// Whether the file of `path` is in the folder; one outside it is remembered.
    fn allowed(&self, path: &str) -> bool {
        let file = file_of(path);
        // The user chose this file, so a link to it from the folder is enough.
        if self.opened.is_some() && Path::new(&file).canonicalize().ok() == self.opened {
            return true;
        }
        match self.folder.allow(Path::new(&file)) {
            Ok(_) => true,
            Err(Refused::Outside) => {
                if let Ok(mut refused) = self.refused.lock() {
                    refused.insert(file_of(path));
                }
                false
            }
            Err(Refused::Missing | Refused::Unreadable) => false,
        }
    }

    /// The bytes at a resolved path, a package's entry included.
    pub(crate) fn bytes(&self, resolved: &str) -> Option<Vec<u8>> {
        self.open_asset(&ResolvedPath::new(resolved)).ok()?.read_all().ok()
    }

    /// The files refused so far.
    pub(crate) fn refused(&self) -> Vec<String> {
        self.refused.lock().map(|r| r.iter().cloned().collect()).unwrap_or_default()
    }

    /// Why the file a layer names as `asset` was not read.
    fn why(&self, layer: &str, asset: &str) -> Refused {
        let layer = PathBuf::from(file_of(layer));
        let dir = layer.parent().unwrap_or(Path::new("."));
        match self.folder.allow(&dir.join(file_of(asset))) {
            Err(Refused::Outside) => Refused::Outside,
            _ => Refused::Missing,
        }
    }

    /// Every file the stage could not compose, and every loop, in words. Returns the
    /// words and the outside files they already name.
    pub(crate) fn composition(&self, errors: &[CompositionDiagnostic]) -> (Vec<String>, BTreeSet<String>) {
        let mut said = Vec::new();
        let mut named = BTreeSet::new();
        for error in errors {
            let words = match error {
                CompositionDiagnostic::UnresolvedLayer { asset_path, introduced_by, site_path, arc, .. } => {
                    let shown = self.folder.name(asset_path);
                    let what = format!("the file {shown}, which {site_path} loads as a {}", arc_word(arc));
                    self.unread(introduced_by, asset_path, &what, &mut named)
                }
                CompositionDiagnostic::UnresolvedSublayer { asset_path, introduced_by } => {
                    let what = format!("the sublayer {}", self.folder.name(asset_path));
                    self.unread(introduced_by, asset_path, &what, &mut named)
                }
                CompositionDiagnostic::MalformedLayer { asset_path, site_path, .. } => format!(
                    "the file {}, which {site_path} loads, cannot be read; it is left out",
                    self.folder.name(asset_path)
                ),
                CompositionDiagnostic::MalformedSublayer { asset_path, .. } => {
                    format!("the sublayer {} cannot be read; it is left out", self.folder.name(asset_path))
                }
                CompositionDiagnostic::ArcCycle(chain) => format!(
                    "the files reference each other in a loop at {}; the reference that closes the loop is not \
                     followed",
                    chain.composing
                ),
                CompositionDiagnostic::SublayerCycle { root_layer, seen_layer } => format!(
                    "the sublayers form a loop: {} includes {} again; it is read once",
                    short(root_layer),
                    short(seen_layer)
                ),
                CompositionDiagnostic::UnresolvedPrimPath { prim_path, target_layer, site_path, .. } => format!(
                    "{site_path} loads {prim_path} from {}, which has no such prim; it is left out",
                    short(target_layer)
                ),
                CompositionDiagnostic::UnresolvedDefaultPrim { layer_id, site_path, .. } => {
                    format!("{site_path} loads {}, which names no default prim; it is left out", short(layer_id))
                }
                other => other.to_string(),
            };
            if !said.contains(&words) {
                said.push(words);
            }
        }
        (said, named)
    }

    fn unread(&self, layer: &str, asset: &str, what: &str, named: &mut BTreeSet<String>) -> String {
        let why = self.why(layer, asset);
        if why == Refused::Outside {
            named.insert(short(asset));
        }
        why.words(what)
    }
}

/// A path's file name.
pub(crate) fn short(path: &str) -> String {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path).to_owned()
}

fn arc_word(arc: &openusd::pcp::ArcType) -> &'static str {
    match arc {
        openusd::pcp::ArcType::Payload => "payload",
        _ => "reference",
    }
}

impl Resolver for Confined {
    fn create_identifier(&self, asset_path: &str, anchor: Option<&ResolvedPath>) -> String {
        self.inner.create_identifier(asset_path, anchor)
    }

    fn resolve(&self, asset_path: &str) -> Option<ResolvedPath> {
        // A packaged path is looked for inside its package, so the package is checked
        // before anything reads it.
        if let Some((package, _)) = ar::split_package_relative_path_outer(asset_path)
            && !self.allowed(&self.inner.resolve(&package)?.to_string_lossy())
        {
            return None;
        }
        let resolved = self.inner.resolve(asset_path)?;
        self.allowed(&resolved.to_string_lossy()).then_some(resolved)
    }

    fn resolve_for_new_asset(&self, asset_path: &str) -> Option<ResolvedPath> {
        self.inner.resolve_for_new_asset(asset_path)
    }

    fn open_asset(&self, resolved_path: &ResolvedPath) -> io::Result<Box<dyn Asset>> {
        if !self.allowed(&resolved_path.to_string_lossy()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "outside the folder of the opened file"));
        }
        self.inner.open_asset(resolved_path)
    }

    fn is_context_dependent_path(&self, asset_path: &str) -> bool {
        self.inner.is_context_dependent_path(asset_path)
    }

    fn in_memory_identifier<'a>(&self, asset_path: &'a str) -> Cow<'a, str> {
        self.inner.in_memory_identifier(asset_path)
    }

    fn modification_timestamp(&self, asset_path: &str, resolved_path: &ResolvedPath) -> Option<SystemTime> {
        self.inner.modification_timestamp(asset_path, resolved_path)
    }

    fn identity(&self) -> String {
        format!("{} {:?} {:?}", self.inner.identity(), self.folder.root(), self.opened)
    }

    fn cache_id(&self) -> Option<u64> {
        self.inner.cache_id()
    }
}
