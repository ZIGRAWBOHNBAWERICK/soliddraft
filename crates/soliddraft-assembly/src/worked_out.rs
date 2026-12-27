//! What a sub-assembly shows in a configuration it was not saved in.
//!
//! An assembly file keeps the state of each of its other configurations as it was when that
//! one was last left. That state is what the user chose, together with what followed from the
//! parts then: where the mates put them, which faces those found, and the places of patterns
//! that follow a part. Only the choices stay true when a mate is added or a part changes, so a
//! placement in such a configuration is what activating it in the sub-assembly's own file gives,
//! by the same step ([`AssemblyDocument::activate_configuration`]).
//!
//! The answer follows from the sub-assembly's revision alone, since that pins the revisions of
//! all it places. It is kept by revision and configuration: for the session, and beside the
//! sub-assembly's copy in the file of the assembly that places it, so that opening reads no
//! part, and needs none, for what was worked out before. An answer some part could not be read
//! for is not kept.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};

use crate::configuration::configured_truth;
use crate::document::AssemblyDocument;
use crate::file::{AssemblyPackage, TruthEntries};
use crate::load::{Lookup, OpenOptions};
use crate::occurrence::label_of;
use crate::schema::Assembly;
use crate::store::{Definition, LoadState};

/// A sub-assembly at a revision, in a configuration.
type Key = (DocumentId, ContentHash, ConfigurationId);

/// The configurations worked out in this session. Copies share them.
#[derive(Clone, Default)]
pub struct WorkedOut(Arc<Mutex<HashMap<Key, Arc<Assembly>>>>);

impl WorkedOut {
    fn get(&self, key: &Key) -> Option<Arc<Assembly>> {
        self.0.lock().expect("the configurations lock").get(key).cloned()
    }

    fn keep(&self, key: Key, truth: &Arc<Assembly>) {
        self.0.lock().expect("the configurations lock").insert(key, truth.clone());
    }
}

/// Why a sub-assembly shows its parts where they last were in the configuration it is placed
/// in, and not where they belong now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsettled {
    /// Parts it depends on cannot be read.
    Unread(String),
    /// It cannot be shown there: its mates cannot all hold.
    Refused(String),
}

impl fmt::Display for Unsettled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsettled::Unread(why) => f.write_str(why),
            Unsettled::Refused(why) => write!(f, "{why}. Its parts show where they last were"),
        }
    }
}

/// A sub-assembly as a placement shows it.
pub(crate) struct Placed {
    pub truth: Arc<Assembly>,
    pub unsettled: Option<Unsettled>,
}

thread_local! {
    /// The sub-assemblies being worked out, each inside the one before.
    static UNDER_WAY: RefCell<Vec<DocumentId>> = const { RefCell::new(Vec::new()) };
}

/// One of [`UNDER_WAY`], until it is dropped.
struct UnderWay;

impl UnderWay {
    fn new(id: DocumentId) -> UnderWay {
        UNDER_WAY.with(|all| all.borrow_mut().push(id));
        UnderWay
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        UNDER_WAY.with(|all| all.borrow_mut().pop());
    }
}

/// The sub-assembly `read`, at `revision` in the file at `path`, in the configuration `r` places
/// it in. `package` is the file it was read from when `lookup` does not have it. Refuses a
/// configuration it does not have.
pub(crate) fn placed_in(
    read: &Arc<Assembly>,
    r: &DocRef,
    revision: ContentHash,
    path: Option<&Path>,
    lookup: &Lookup,
    package: Option<&AssemblyPackage>,
) -> Result<Placed, String> {
    let (Some(id), Some(configuration)) = (r.id, r.configuration.clone()) else {
        return Ok(Placed { truth: read.clone(), unsettled: None });
    };
    let stored = Arc::new(configured_truth(read, &configuration)?);
    let settled = |truth| Ok(Placed { truth, unsettled: None });
    let Some(row) = inactive(read, &configuration) else { return settled(stored) };
    let key = (id, revision, configuration);
    if let Some(known) = lookup.worked.get(&key) {
        return settled(known);
    }
    let packages: Vec<AssemblyPackage> = package.into_iter().chain(&lookup.packages).cloned().collect();
    if let Some(kept) = packages.iter().find_map(|p| saved(p, &key)) {
        let kept = Arc::new(kept);
        lookup.worked.keep(key, &kept);
        return settled(kept);
    }
    // One that contains itself is refused, by name, once the whole tree is read.
    if UNDER_WAY.with(|all| all.borrow().contains(&id)) {
        return settled(stored);
    }
    let _under_way = UnderWay::new(id);
    let name = read.configurations.iter().find(|c| c.id == row).map(|c| c.name.clone()).unwrap_or_default();
    let label = format!("{} in configuration {name}", label_of(r));
    match work_out(read, id, row, path, lookup, packages, &label) {
        Ok(truth) => {
            let truth = Arc::new(truth);
            lookup.worked.keep(key, &truth);
            settled(truth)
        }
        Err(why) => Ok(Placed { truth: stored, unsettled: Some(why) }),
    }
}

/// The number of configuration `id`, when `read` has it and was saved in another.
fn inactive(read: &Assembly, id: &ConfigurationId) -> Option<u32> {
    let number = id.0.parse::<u32>().ok()?;
    read.configurations.iter().any(|c| c.id == number && !c.is_active()).then_some(number)
}

/// Activates configuration `row` of `read` as its own window would.
fn work_out(
    read: &Assembly,
    id: DocumentId,
    row: u32,
    path: Option<&Path>,
    lookup: &Lookup,
    packages: Vec<AssemblyPackage>,
    label: &str,
) -> Result<Assembly, Unsettled> {
    let refused = |why: String| Unsettled::Refused(format!("{label}: {why}"));
    let unread = |parts: BTreeSet<String>| {
        let parts: Vec<String> = parts.into_iter().collect();
        Unsettled::Unread(format!(
            "{label} shows its parts where they last were, because {} cannot be read; put the file back and press Update",
            parts.join(", ")
        ))
    };
    let options = OpenOptions { check_freshness: false, ..lookup.options() };
    let mut doc = AssemblyDocument::from_placement(id, read.clone(), path, packages, options)
        .map_err(|e| refused(e.to_string()))?;
    match doc.activate_configuration(row) {
        Ok(done) if done.unread.is_empty() => {}
        Ok(done) => return Err(unread(done.unread.into_iter().collect())),
        Err(why) => {
            let missing: BTreeSet<String> = doc.proofs.unread_parts().into_iter().collect();
            return Err(if missing.is_empty() { refused(why.to_string()) } else { unread(missing) });
        }
    }
    // A sub-assembly inside it that is not where it belongs leaves this one so too.
    if let Some(why) = doc.store().iter().find_map(|(_, d)| d.unsettled.clone()) {
        return Err(why);
    }
    let mut truth = doc.assembly().clone();
    // It is still the document its file holds, saved in the configuration it was.
    truth.configurations = read.configurations.clone();
    Ok(truth)
}

/// The names, in the copy of a sub-assembly, of what it is in `configuration`. The number is of
/// the way it is worked out: another version's is not read.
fn entry_names(configuration: &ConfigurationId) -> [String; 3] {
    ["json", "placements.bin", "numbers.json"].map(|end| format!("worked-1@{}.{end}", configuration.0))
}

/// What the file of an assembly keeps beside its copy of the sub-assembly `d` for the
/// configuration it is placed in, when that was worked out.
pub(crate) fn entries(d: &Definition) -> Vec<(String, Arc<[u8]>)> {
    let (Some(truth), Some(read), Some(configuration)) = (&d.assembly, &d.original, &d.key.configuration) else {
        return Vec::new();
    };
    let settled = d.unsettled.is_none() && !matches!(d.state, LoadState::Stale | LoadState::Failed);
    if d.kind != DocKind::Assembly || !settled || inactive(read, configuration).is_none() {
        return Vec::new();
    }
    let TruthEntries { json, bulk, numbers } = truth.truth_entries();
    let parts = [Some(json), bulk, numbers];
    entry_names(configuration).into_iter().zip(parts).filter_map(|(name, bytes)| Some((name, bytes?))).collect()
}

/// What `package` keeps for `key`.
fn saved(package: &AssemblyPackage, key: &Key) -> Option<Assembly> {
    let (id, revision, configuration) = key;
    let mut reader = package.reader();
    let [json, bulk, numbers] =
        entry_names(configuration).map(|name| reader.entry(*id, revision, &name).ok().flatten());
    let mut truth = Assembly::from_truth(&json?, bulk.as_deref()).ok()?;
    if let Some(numbers) = numbers {
        truth.read_numbers(&numbers);
    }
    Some(truth)
}
