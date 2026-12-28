//! What a sub-assembly shows when that is not what its file holds.
//!
//! An assembly file keeps the state of each of its other configurations as it was when that
//! one was last left. That state is what the user chose, together with what followed from the
//! parts then: where the mates put them, which faces those found, and the places of patterns
//! that follow a part. Only the choices stay true when a mate is added or a part changes, so a
//! placement in such a configuration is what activating it in the sub-assembly's own file gives,
//! by the same step ([`AssemblyDocument::activate_configuration`]).
//!
//! An assembly with mates on parts inside such a placement follows from it in turn: they may sit
//! elsewhere than when its file was saved. So one placed as its file was saved is worked out too
//! when its mates reach into one that is, which is what opening it gives
//! ([`AssemblyDocument::settle_on_children`]).
//!
//! The answer follows from the sub-assembly's revision alone, since that pins the revisions of
//! all it places. It is kept by revision and configuration: for the session, and beside the
//! sub-assembly's copy in the file of the assembly that places it, so that opening reads no
//! part, and needs none, for what was worked out before. One that some part could not be read
//! for says so ([`Unsettled`]), is kept for the session only and is worked out again at Update.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};

use crate::configuration::configured_truth;
use crate::document::AssemblyDocument;
use crate::file::{AssemblyPackage, TruthEntries};
use crate::load::Lookup;
use crate::occurrence::label_of;
use crate::path::Step;
use crate::schema::Assembly;
use crate::store::{Definition, LoadState};

/// A sub-assembly at a revision.
type At = (DocumentId, ContentHash);

/// The same in the configuration a placement names, if it names one.
type Key = (DocumentId, ContentHash, Option<ConfigurationId>);

/// What was worked out in this session. Copies share it.
#[derive(Clone, Default)]
pub struct WorkedOut(Arc<Mutex<Memory>>);

#[derive(Default)]
struct Memory {
    placed: HashMap<Key, Placed>,
    /// Whether an assembly's own mates reach into a sub-assembly that is worked out.
    reaching: HashMap<At, bool>,
    attempts: usize,
}

impl WorkedOut {
    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.0.lock().expect("the worked-out lock")
    }

    /// Forgets the answers some part was missing for, or that were refused: the files may be
    /// other ones now.
    pub(crate) fn look_again(&self) {
        self.memory().placed.retain(|_, placed| placed.unsettled.is_none());
    }

    /// How many times a sub-assembly was worked out so far, and not found in a file or here.
    pub fn attempts(&self) -> usize {
        self.memory().attempts
    }
}

/// Why it is not certain that a sub-assembly shows its parts where they belong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsettled {
    /// Some of its parts cannot be read. What is mated to those or follows them is as it was, and
    /// the rest is where it belongs.
    Partly(String),
    /// For want of parts that cannot be read, all of them are where they last were.
    Unread(String),
    /// Its mates cannot all hold, so its parts are where they last were.
    Refused(String),
}

impl fmt::Display for Unsettled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsettled::Partly(why) | Unsettled::Unread(why) => f.write_str(why),
            Unsettled::Refused(why) => write!(f, "{why}. Its parts show where they last were"),
        }
    }
}

/// A sub-assembly as a placement shows it.
#[derive(Clone)]
pub(crate) struct Placed {
    pub truth: Arc<Assembly>,
    pub unsettled: Option<Unsettled>,
    /// Whether it was worked out, and is not simply what the file holds.
    pub worked: bool,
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

/// The sub-assembly `read`, at `revision` in the file at `path`, as `r` places it. `package` is the
/// file it was read from when `lookup` does not have it. Refuses a configuration it does not have.
pub(crate) fn placed_in(
    read: &Arc<Assembly>,
    r: &DocRef,
    revision: ContentHash,
    path: Option<&Path>,
    lookup: &Lookup,
    package: Option<&AssemblyPackage>,
) -> Result<Placed, String> {
    let stored = match &r.configuration {
        None => read.clone(),
        Some(c) => Arc::new(configured_truth(read, c)?),
    };
    let row = r.configuration.as_ref().and_then(|c| inactive(read, c));
    let as_held = Placed { truth: stored.clone(), unsettled: None, worked: false };
    let Some(id) = r.id else { return Ok(as_held) };
    if row.is_none() && !reaches_worked(read, (id, revision.clone()), path, lookup) {
        return Ok(as_held);
    }
    let key = (id, revision, r.configuration.clone());
    if let Some(known) = lookup.worked.memory().placed.get(&key) {
        return Ok(known.clone());
    }
    let packages: Vec<AssemblyPackage> = package.into_iter().chain(&lookup.packages).cloned().collect();
    if let Some(kept) = packages.iter().find_map(|p| saved(p, &key)) {
        let placed = Placed { truth: Arc::new(kept), unsettled: None, worked: true };
        lookup.worked.memory().placed.insert(key, placed.clone());
        return Ok(placed);
    }
    // One that contains itself is refused, by name, once the whole tree is read.
    if UNDER_WAY.with(|all| all.borrow().contains(&id)) {
        return Ok(as_held);
    }
    let _under_way = UnderWay::new(id);
    lookup.worked.memory().attempts += 1;
    let named = row.and_then(|row| read.configurations.iter().find(|c| c.id == row));
    let label = match named {
        Some(c) => format!("{} in configuration {}", label_of(r), c.name),
        None => label_of(r),
    };
    let reads_parts = lookup.display.as_ref().is_some_and(|d| d.kernel_source().is_some());
    let (truth, unsettled) = work_out(read, id, row, path, lookup, packages, &Said { label, reads_parts });
    let placed = Placed { truth: truth.map_or(stored, Arc::new), unsettled, worked: true };
    // Without the parts' shapes nothing was tried that another look could not do better.
    if reads_parts || placed.unsettled.is_none() {
        lookup.worked.memory().placed.insert(key, placed.clone());
    }
    Ok(placed)
}

/// The number of configuration `id`, when `read` has it and was saved in another.
fn inactive(read: &Assembly, id: &ConfigurationId) -> Option<u32> {
    let number = id.0.parse::<u32>().ok()?;
    read.configurations.iter().any(|c| c.id == number && !c.is_active()).then_some(number)
}

/// Whether a mate solved in `read`, the assembly `at` in the file at `path`, ties a part inside a
/// sub-assembly that is worked out.
fn reaches_worked(read: &Assembly, at: At, path: Option<&Path>, lookup: &Lookup) -> bool {
    if let Some(known) = lookup.worked.memory().reaching.get(&at) {
        return *known;
    }
    // One that contains itself is asked about itself, and the rest of it decides.
    lookup.worked.memory().reaching.insert(at.clone(), false);
    let found = read.known_mates().any(|m| m.ends().iter().any(|e| passes_worked(read, e.path.steps(), path, lookup)))
        // The mates of a flexible one are solved here with the others.
        || read.components.iter().filter(|c| !c.rigid).any(|c| {
            let step = Step::component(c.id);
            passes_worked(read, &[step, step], path, lookup)
        });
    lookup.worked.memory().reaching.insert(at, found);
    found
}

/// Whether `steps`, a path to a part from `read`, goes through a sub-assembly that is worked out.
fn passes_worked(read: &Assembly, steps: &[Step], path: Option<&Path>, lookup: &Lookup) -> bool {
    let [first, inside @ ..] = steps else { return false };
    if inside.is_empty() {
        return false;
    }
    let placed = read.component(first.component).and_then(|c| read.source(c.source)).map(|s| &s.document);
    let Some(placed) = placed.filter(|r| r.kind == DocKind::Assembly) else { return false };
    let Some((child, at, file)) = lookup.below(placed, path) else { return false };
    placed.configuration.as_ref().is_some_and(|c| inactive(&child, c).is_some())
        || reaches_worked(&child, at, file.as_deref(), lookup)
        || passes_worked(&child, inside, file.as_deref(), lookup)
}

/// How what is worked out is spoken of.
struct Said {
    label: String,
    /// False where only pictures are read, as in a quick look at a file.
    reads_parts: bool,
}

impl Said {
    fn refused(&self, why: impl fmt::Display) -> Unsettled {
        Unsettled::Refused(format!("{}: {why}", self.label))
    }

    /// `kept` is whether the others are where they belong all the same.
    fn unread(&self, parts: BTreeSet<String>, kept: bool) -> Unsettled {
        let label = &self.label;
        let parts = parts.into_iter().collect::<Vec<_>>().join(", ");
        match (self.reads_parts, kept) {
            (false, _) => Unsettled::Unread(format!(
                "{label} may show its parts where they last were, because this view does not read part files"
            )),
            (true, true) => Unsettled::Partly(format!(
                "{parts} in {label} cannot be read, so what is mated to it or follows it stays as it was; put the file \
                 back and press Update"
            )),
            (true, false) => Unsettled::Unread(format!(
                "{label} shows its parts where they last were, because {parts} cannot be read; put the file back and \
                 press Update"
            )),
        }
    }
}

/// Opens `read` as its own window would and activates configuration `row`, when one is given.
/// What it is then, or `None` when it cannot be told, and why that is not certain.
fn work_out(
    read: &Assembly,
    id: DocumentId,
    row: Option<u32>,
    path: Option<&Path>,
    lookup: &Lookup,
    packages: Vec<AssemblyPackage>,
    said: &Said,
) -> (Option<Assembly>, Option<Unsettled>) {
    let opened = AssemblyDocument::from_placement(id, read.clone(), path, packages, lookup.options());
    let (mut doc, mut missed) = match opened {
        Ok(opened) => opened,
        Err(e) => return (None, Some(said.refused(e))),
    };
    if let Some(row) = row {
        // What the saved configuration missed is no matter to this one.
        let (done, unread) = doc.noting_missed(|doc| doc.activate_configuration(row));
        match done {
            Ok(done) => missed = unread.into_iter().chain(done.unread).collect(),
            Err(why) if unread.is_empty() => return (None, Some(said.refused(why))),
            Err(_) => return (None, Some(said.unread(unread, false))),
        }
    } else if let Some(why) = &doc.out_of_place {
        return (None, Some(said.refused(why)));
    }
    // A sub-assembly inside it that may not be where it belongs leaves this one so too.
    let inside = doc.doubts().into_iter().next().map(|(_, why)| Unsettled::Partly(why));
    let unsettled = if missed.is_empty() { inside } else { Some(said.unread(missed, true)) };
    let mut truth = doc.assembly().clone();
    // It is still the document its file holds, saved in the configuration it was.
    truth.configurations = read.configurations.clone();
    (Some(truth), unsettled)
}

/// The names, in the copy of a sub-assembly, of what it is as a placement shows it. The number
/// is of the way it is worked out: another version's is not read.
fn entry_names(configuration: Option<&ConfigurationId>) -> [String; 3] {
    let of = configuration.map(|c| format!("@{}", c.0)).unwrap_or_default();
    ["json", "placements.bin", "numbers.json"].map(|end| format!("worked-1{of}.{end}"))
}

/// What the file of an assembly keeps beside its copy of the sub-assembly `d`, when it was worked
/// out and is certain.
pub(crate) fn entries(d: &Definition) -> Vec<(String, Arc<[u8]>)> {
    let Some(truth) = d.assembly.as_ref().filter(|_| d.worked) else { return Vec::new() };
    if d.unsettled.is_some() || matches!(d.state, LoadState::Stale | LoadState::Failed) {
        return Vec::new();
    }
    let TruthEntries { json, bulk, numbers } = truth.truth_entries();
    let parts = [Some(json), bulk, numbers];
    let names = entry_names(d.key.configuration.as_ref());
    names.into_iter().zip(parts).filter_map(|(name, bytes)| Some((name, bytes?))).collect()
}

/// Whether `package` keeps what the sub-assembly `d` is: its own mates were then solved on that.
pub(crate) fn is_kept(package: &AssemblyPackage, d: &Definition) -> bool {
    let [json, ..] = entry_names(d.key.configuration.as_ref());
    package.reader().entry(d.key.document, &d.key.revision, &json).is_ok_and(|bytes| bytes.is_some())
}

/// What `package` keeps for `key`.
fn saved(package: &AssemblyPackage, key: &Key) -> Option<Assembly> {
    let (id, revision, configuration) = key;
    let mut reader = package.reader();
    let [json, bulk, numbers] =
        entry_names(configuration.as_ref()).map(|name| reader.entry(*id, revision, &name).ok().flatten());
    let mut truth = Assembly::from_truth(&json?, bulk.as_deref()).ok()?;
    if let Some(numbers) = numbers {
        truth.read_numbers(&numbers);
    }
    Some(truth)
}
