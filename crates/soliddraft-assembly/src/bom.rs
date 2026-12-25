//! The bill of materials: one set of rows that the window, the drawing table and the CSV
//! all read.
//!
//! - [`BomView::Parts`] lists every part in the assembly once, at any depth, with how many
//!   there are.
//! - [`BomView::Top`] lists what the assembly itself places: its parts and sub-assemblies.
//! - [`BomView::All`] lists the same rows with each sub-assembly's contents under it. A
//!   quantity there counts what one of the row above holds.
//!
//! Hidden parts count; suppressed ones do not. A sub-assembly that could not be read is
//! named in the notes: its parts are in no row. A part placed in another of its
//! configurations has a row of its own, and so does a sub-assembly occurrence whose
//! contents differ from another's (one of them has a part suppressed, say).
//!
//! Item numbers follow the tree: the first thing placed is item 1. An edit that would
//! renumber a row, such as deleting a part, first records the numbers in the assembly
//! ([`ItemNumber`]), so the other rows keep theirs, the deleted row leaves a gap, and the
//! same part placed again takes its old number. Rows of one sub-assembly are told apart
//! by what is suppressed in them, never by their order in the tree.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_model::configs::PART_NUMBER;
use soliddraft_model::file::PartIdentity;

use crate::document::AssemblyDocument;
use crate::occurrence::{Flags, OccurrenceIndex, label_of};
use crate::path::OccurrencePath;
use crate::store::DefinitionIndex;

/// Which rows a bill of materials lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BomView {
    /// Every part at any depth, once.
    #[default]
    Parts,
    /// What the assembly places itself.
    Top,
    /// Every level, sub-assemblies followed by their contents.
    All,
}

impl BomView {
    /// Every view, in the order the window offers them.
    pub const ALL: [BomView; 3] = [BomView::Parts, BomView::Top, BomView::All];

    /// The view's name in the window.
    pub fn label(self) -> &'static str {
        match self {
            BomView::Parts => "Parts only",
            BomView::Top => "Top level",
            BomView::All => "All levels",
        }
    }

    /// The view's name in tool calls.
    pub fn name(self) -> &'static str {
        match self {
            BomView::Parts => "parts",
            BomView::Top => "top",
            BomView::All => "all",
        }
    }

    /// The view called `name` in a tool call.
    pub fn from_name(name: &str) -> Option<BomView> {
        BomView::ALL.into_iter().find(|v| v.name() == name)
    }
}

/// The list an item number belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemList {
    /// The parts-only list.
    Parts,
    /// What the assembly places itself: the top level, and this assembly's level in every
    /// assembly that places it.
    Level,
}

/// An item number the assembly keeps for a row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemNumber {
    /// Which list.
    pub list: ItemList,
    /// The document the row lists.
    pub document: DocumentId,
    /// The configuration placed, when it is not the one the document was saved in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<ConfigurationId>,
    /// Tells apart rows of one sub-assembly whose contents differ: 0 with nothing in it
    /// suppressed, else made from what is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub variant: u32,
    /// The number, from 1.
    pub item: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl ItemNumber {
    fn same_row(&self, other: &ItemNumber) -> bool {
        (self.list, self.document, &self.configuration, self.variant)
            == (other.list, other.document, &other.configuration, other.variant)
    }
}

/// One row of the bill.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BomLine {
    /// The row's number within this bill, from 1 in the order shown.
    pub row: u32,
    /// The item number, such as `3`, or `2.1` for the first item inside item 2.
    pub item: String,
    /// How many sub-assemblies the row is inside.
    pub level: u32,
    /// The part's own part number, or its file name without one.
    pub part_number: String,
    /// The file name without its extension, with the configuration when a placement
    /// names one.
    pub name: String,
    /// The file name.
    pub file: String,
    /// How many, in one of the row above.
    pub quantity: u32,
    /// Whether the row is a sub-assembly.
    pub assembly: bool,
    /// The occurrences the row counts, in every copy of the rows above it.
    pub occurrences: Vec<OccurrencePath>,
}

/// A bill of materials.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Bom {
    /// Which rows it lists.
    pub view: BomView,
    /// The rows, in the order shown.
    pub lines: Vec<BomLine>,
    /// What could not be read, by name.
    pub notes: Vec<String>,
}

/// What tells two rows of one list apart, before variants are counted. The last is a part
/// cut in the assembly ([`crate::cuts`]), 0 for one that is not.
type Key = (DocumentId, Option<ConfigurationId>, u32);

/// A sub-assembly's contents: each row's key, quantity and contents, sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Contents(Vec<(Key, u32, Contents)>);

/// What is suppressed inside a sub-assembly occurrence, at any depth: an occurrence
/// itself (nothing beside its key), or what is suppressed inside one that is not.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Suppressed(Vec<(Key, Option<Suppressed>)>);

impl Suppressed {
    /// What the rows under one occurrence have suppressed.
    fn under(groups: &[Group]) -> Suppressed {
        let mut out = Vec::new();
        for g in groups {
            out.extend((0..g.suppressed).map(|_| (g.key.clone(), None)));
            if !g.inside.0.is_empty() {
                out.extend((0..g.quantity).map(|_| (g.key.clone(), Some(g.inside.clone()))));
            }
        }
        out.sort();
        Suppressed(out)
    }

    /// [`ItemNumber::variant`] for the row of an occurrence with this suppressed.
    fn variant(&self) -> u32 {
        if self.0.is_empty() {
            return 0;
        }
        let bytes = serde_json::to_vec(self).expect("ids always serialise");
        u32::from_str_radix(ContentHash::of_bytes(&bytes).short(), 16).expect("eight hex digits").max(1)
    }
}

/// The occurrences of one row.
struct Group {
    key: Key,
    variant: u32,
    definition: DefinitionIndex,
    /// Unset until an unsuppressed occurrence is found.
    contents: Option<Contents>,
    /// What is suppressed inside each of its unsuppressed occurrences.
    inside: Suppressed,
    /// How many of its occurrences here are suppressed.
    suppressed: u32,
    /// The unsuppressed occurrences, in every copy of the rows above.
    rows: Vec<OccurrenceIndex>,
    quantity: u32,
    /// The configuration's name, when a placement of the row names one.
    named: Option<String>,
    /// A sub-assembly's rows, from its first unsuppressed occurrence.
    children: Vec<Group>,
}

/// The parts' text properties, read once per definition.
#[derive(Default)]
struct Identities {
    read: HashMap<DefinitionIndex, Option<PartIdentity>>,
    notes: Vec<String>,
}

impl AssemblyDocument {
    /// The bill of materials in `view`.
    pub fn bom(&mut self, view: BomView) -> Bom {
        self.finish_loading();
        let mut ids = Identities::default();
        let mut lines = Vec::new();
        match view {
            BomView::Parts => {
                let groups = self.numbered_parts(&mut ids);
                for (item, group) in groups {
                    self.push_line(&mut lines, &group, item.to_string(), 0, &mut ids);
                }
            }
            BomView::Top | BomView::All => {
                let groups = self.level(OccurrenceIndex::ROOT, &mut ids);
                self.push_level(&mut lines, groups, self.root(), "", 0, view == BomView::All, &mut ids);
            }
        }
        for unread in self.unread_sub_assemblies() {
            ids.notes
                .push(format!("{}: the sub-assembly could not be read, so its parts are not listed", unread.label));
        }
        Bom { view, lines, notes: ids.notes }
    }

    /// The numbers every row of the assembly's own two lists has now, rows with nothing
    /// left to count included.
    pub(crate) fn item_numbering(&mut self) -> Vec<ItemNumber> {
        let mut ids = Identities::default();
        let entry = |list, item: u32, g: &Group| ItemNumber {
            list,
            document: g.key.0,
            configuration: g.key.1.clone(),
            variant: g.variant,
            item,
        };
        let mut out: Vec<ItemNumber> =
            self.numbered_parts(&mut ids).iter().map(|(n, g)| entry(ItemList::Parts, *n, g)).collect();
        let level = self.level(OccurrenceIndex::ROOT, &mut ids);
        out.extend(
            self.numbered(level, self.root(), ItemList::Level).iter().map(|(n, g)| entry(ItemList::Level, *n, g)),
        );
        out
    }

    /// The item numbers to record so an edit keeps them: `was` from before the edit,
    /// when the edit renumbered or removed one of its rows.
    pub(crate) fn item_numbers_to_keep(&mut self, was: &[ItemNumber]) -> Option<Vec<ItemNumber>> {
        let now = self.item_numbering();
        let listed = |n: &ItemNumber| (n.list, n.item, n.document, n.configuration.clone());
        let unchanged = was.iter().all(|w| match now.iter().find(|n| n.same_row(w)) {
            Some(n) => n.item == w.item,
            // Its contents changed where it stands: the same number, as a row that was
            // not there before.
            None => now.iter().any(|n| listed(n) == listed(w) && !was.iter().any(|o| o.same_row(n))),
        });
        if unchanged {
            return None;
        }
        let mut kept = was.to_vec();
        // An older record stays unless its row, or its number, is recorded now.
        let stale = |old: &ItemNumber| was.iter().any(|w| w.same_row(old) || (w.list, w.item) == (old.list, old.item));
        kept.extend(self.assembly.item_numbers.iter().filter(|old| !stale(old)).cloned());
        kept.sort_by_key(|n| (n.list, n.item));
        Some(kept)
    }

    /// Gives each group, in the order given, the number `definition`'s assembly records for
    /// its row, or the next one after every recorded number. Returns them by number.
    fn numbered(&self, groups: Vec<Group>, definition: DefinitionIndex, list: ItemList) -> Vec<(u32, Group)> {
        let recorded: &[ItemNumber] = if definition == self.root() {
            &self.assembly.item_numbers
        } else {
            self.store().get(definition).assembly.as_ref().map_or(&[], |a| &a.item_numbers)
        };
        let recorded = || recorded.iter().filter(move |r| r.list == list);
        let mut next = recorded().map(|r| r.item).max().unwrap_or(0);
        let mut used = HashSet::new();
        let of = |r: &ItemNumber, g: &Group| (r.document, &r.configuration) == (g.key.0, &g.key.1);
        let own: Vec<Option<u32>> = groups
            .iter()
            .map(|g| {
                let found = recorded().find(|r| of(r, g) && r.variant == g.variant);
                found.map(|r| r.item).filter(|n| used.insert(*n))
            })
            .collect();
        let found: HashSet<Key> =
            groups.iter().zip(&own).filter(|(_, n)| n.is_some()).map(|(g, _)| g.key.clone()).collect();
        let mut out: Vec<(u32, Group)> = groups
            .into_iter()
            .zip(own)
            .map(|(g, own)| {
                // What is suppressed in a sub-assembly can change with no row coming or
                // going, such as at Update: the row keeps the number of its document.
                let moved = || {
                    let mut same = recorded().filter(|r| !found.contains(&g.key) && of(r, &g));
                    same.find(|r| used.insert(r.item)).map(|r| r.item)
                };
                let item = own.or_else(moved).unwrap_or_else(|| {
                    next += 1;
                    next
                });
                (item, g)
            })
            .collect();
        out.sort_by_key(|(n, _)| *n);
        out
    }

    /// The parts-only rows: every part under the root, grouped, in tree order.
    fn numbered_parts(&mut self, ids: &mut Identities) -> Vec<(u32, Group)> {
        let mut groups: Vec<Group> = Vec::new();
        let mut index: HashMap<Key, usize> = HashMap::new();
        let mut stack: Vec<OccurrenceIndex> = vec![OccurrenceIndex::ROOT];
        while let Some(row) = stack.pop() {
            let flags = self.table().flags(row);
            if flags.has(Flags::REMOVED) {
                continue;
            }
            if row != OccurrenceIndex::ROOT && !flags.has(Flags::ASSEMBLY) {
                let definition = self.table().definition(row);
                let (key, named) = self.row_key(definition, ids);
                let at = *index.entry(key.clone()).or_insert_with(|| {
                    groups.push(Group::new(key, definition));
                    groups.len() - 1
                });
                let group = &mut groups[at];
                group.named = group.named.take().or(named);
                if !flags.has(Flags::SUPPRESSED) {
                    group.rows.push(row);
                    group.quantity += 1;
                }
                continue;
            }
            // A suppressed sub-assembly is not read, so nothing under it is listed.
            if row != OccurrenceIndex::ROOT && flags.has(Flags::SUPPRESSED) {
                continue;
            }
            let children: Vec<_> = self.table().children(row).collect();
            stack.extend(children.into_iter().rev());
        }
        self.numbered(groups, self.root(), ItemList::Parts)
    }

    /// The rows one level under `parent`, each with the levels under it.
    fn level(&mut self, parent: OccurrenceIndex, ids: &mut Identities) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        let children: Vec<_> = self.table().children(parent).collect();
        for row in children {
            let flags = self.table().flags(row);
            if flags.has(Flags::REMOVED) {
                continue;
            }
            let definition = self.table().definition(row);
            let (key, named) = self.row_key(definition, ids);
            let suppressed = flags.has(Flags::SUPPRESSED);
            let under = if suppressed || !flags.has(Flags::ASSEMBLY) { Vec::new() } else { self.level(row, ids) };
            let contents = (!suppressed).then(|| contents(&under));
            let inside = Suppressed::under(&under);
            let found = groups
                .iter()
                .position(|g| g.key == key && (contents.is_none() || g.contents.is_none() || g.contents == contents));
            let at = found.unwrap_or_else(|| {
                groups.push(Group::new(key.clone(), definition));
                groups.len() - 1
            });
            let group = &mut groups[at];
            group.named = group.named.take().or(named);
            if suppressed {
                group.suppressed += 1;
                continue;
            }
            group.rows.push(row);
            group.quantity += 1;
            if group.contents.is_none() {
                group.contents = contents;
                group.variant = if flags.has(Flags::ASSEMBLY) { inside.variant() } else { group.key.2 };
                group.inside = inside;
                group.definition = definition;
                group.children = under;
            } else {
                // Another copy with the same contents: its occurrences count in the same rows.
                merge(&mut group.children, under);
            }
        }
        groups
    }

    #[allow(clippy::too_many_arguments)]
    fn push_level(
        &mut self,
        lines: &mut Vec<BomLine>,
        groups: Vec<Group>,
        definition: DefinitionIndex,
        prefix: &str,
        depth: u32,
        deeper: bool,
        ids: &mut Identities,
    ) {
        for (item, mut group) in self.numbered(groups, definition, ItemList::Level) {
            let item = format!("{prefix}{item}");
            let under = std::mem::take(&mut group.children);
            if group.quantity == 0 {
                continue;
            }
            self.push_line(lines, &group, item.clone(), depth, ids);
            if deeper {
                self.push_level(lines, under, group.definition, &format!("{item}."), depth + 1, deeper, ids);
            }
        }
    }

    fn push_line(&mut self, lines: &mut Vec<BomLine>, group: &Group, item: String, level: u32, ids: &mut Identities) {
        if group.quantity == 0 {
            return;
        }
        let def = self.store().get(group.definition);
        let (kind, mut name) = (def.kind, def.label.clone());
        let file = self.reference(group.definition).map(|r| file_name(&r.path)).unwrap_or_default();
        if name.is_empty() {
            name = self.reference(group.definition).map(label_of).unwrap_or_default();
        }
        let identity = self.part_identity(group.definition, ids);
        // A part whose script names it is listed with its size, which its file leaves out.
        if let Some(stated) = identity.and_then(PartIdentity::stated_name) {
            name = stated.in_file(&name);
        }
        let part_number = identity.and_then(|identity| {
            let shown = group.key.1.clone().unwrap_or_else(|| identity.saved_configuration());
            identity.property(&shown, PART_NUMBER).map(str::to_owned)
        });
        let part_number = part_number.unwrap_or_else(|| name.clone());
        if let Some(shown) = &group.named {
            name = format!("{name} ({shown})");
        }
        if let Some((cut, _)) = self.cut_name(group.definition) {
            name = format!("{name} ({cut})");
        }
        lines.push(BomLine {
            row: lines.len() as u32 + 1,
            item,
            level,
            part_number,
            name,
            file,
            quantity: group.quantity,
            assembly: kind == DocKind::Assembly,
            occurrences: group.rows.iter().map(|r| self.table().path(*r)).collect(),
        });
    }

    /// What `definition` is listed under, and its configuration's name when the placement
    /// names one. A placement that names the configuration its part was saved in shares
    /// the row of one that names none.
    fn row_key(&mut self, definition: DefinitionIndex, ids: &mut Identities) -> (Key, Option<String>) {
        let cut = self.cut_name(definition).map_or(0, |(_, variant)| variant);
        let key = &self.store().get(definition).key;
        let (document, configuration) = (key.document, key.configuration.clone());
        let Some(configuration) = configuration else { return ((document, None, cut), None) };
        match self.part_identity(definition, ids) {
            Some(identity) => {
                let named = identity.configuration_name(&configuration).to_owned();
                let own = identity.saved_configuration() == configuration;
                ((document, (!own).then_some(configuration), cut), Some(named))
            }
            None => {
                // A sub-assembly's configuration, or a part's that cannot be read.
                let file = self.definition_configurations(definition).ok();
                let own = file.as_ref().is_some_and(|f| f.saved.as_ref() == Some(&configuration));
                let named = file.and_then(|f| f.choices.into_iter().find(|(id, _)| *id == configuration));
                let named = named.map_or_else(|| configuration.0.clone(), |(_, name)| name);
                ((document, (!own).then_some(configuration), cut), Some(named))
            }
        }
    }

    /// A part's text properties at the revision the assembly pins.
    /// A part placed here that is the one `script` makes and still has the name the script gives
    /// it, with its bytes: what to place again rather than make a second time.
    pub fn part_made_by(&self, script: &str) -> Option<(DocRef, Vec<u8>)> {
        let placed = self.assembly().components.iter().filter_map(|c| self.assembly().source(c.source));
        let parts = placed.map(|s| &s.document).filter(|r| r.kind == DocKind::Part && r.configuration.is_none());
        let mut seen = std::collections::HashSet::new();
        parts.filter(|r| seen.insert((r.id, r.pinned.clone()))).find_map(|r| {
            let stem = label_of(r);
            // Its name is in the script's text, so no other file has to be read.
            if !script.contains(stem.split(" (").next().unwrap_or(&stem)) {
                return None;
            }
            let bytes = self.revision_bytes(r).ok()?;
            let part = PartIdentity::read(&bytes).ok()?;
            let named = part.stated_name().is_some_and(|name| name.names_file(&stem));
            (named && part.made_by(script)).then(|| (r.clone(), bytes))
        })
    }

    fn part_identity<'a>(&mut self, definition: DefinitionIndex, ids: &'a mut Identities) -> Option<&'a PartIdentity> {
        if !ids.read.contains_key(&definition) {
            let def = self.store().get(definition);
            let identity = if def.kind == DocKind::Part {
                let label = def.label.clone();
                let read = self
                    .reference(definition)
                    .cloned()
                    .ok_or_else(|| "it has no reference".to_owned())
                    .and_then(|r| self.revision_bytes(&r))
                    .and_then(|bytes| PartIdentity::read(&bytes).map_err(|e| e.to_string()));
                read.map_err(|e| {
                    ids.notes
                        .push(format!("{label}: the part number could not be read, so the file name is shown ({e})"))
                })
                .ok()
            } else {
                None
            };
            ids.read.insert(definition, identity);
        }
        ids.read[&definition].as_ref()
    }
}

impl Group {
    fn new(key: Key, definition: DefinitionIndex) -> Group {
        let variant = key.2;
        Group {
            key,
            variant,
            definition,
            contents: None,
            inside: Suppressed::default(),
            suppressed: 0,
            rows: Vec::new(),
            quantity: 0,
            named: None,
            children: Vec::new(),
        }
    }
}

fn contents(groups: &[Group]) -> Contents {
    let mut rows: Vec<_> = groups
        .iter()
        .filter(|g| g.quantity > 0)
        .map(|g| (g.key.clone(), g.quantity, g.contents.clone().unwrap_or_default()))
        .collect();
    rows.sort();
    Contents(rows)
}

/// Adds another copy's occurrences to the rows of the first copy with the same contents.
fn merge(into: &mut [Group], other: Vec<Group>) {
    for group in other {
        let found = into
            .iter_mut()
            .find(|g| g.key == group.key && g.quantity > 0 && group.quantity > 0 && g.contents == group.contents);
        if let Some(found) = found {
            found.rows.extend(group.rows);
            merge(&mut found.children, group.children);
        }
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()
}
