//! `assembly.json`: what the user authored in an assembly.
//!
//! An assembly holds:
//!
//! - **sources**: the documents it places (parts and sub-assemblies), each a [`DocRef`]
//!   pinned at the revision the assembly was last rebuilt against, under a [`SourceId`];
//! - **components**: placements of sources, each with a stable [`ComponentId`], an
//!   optional name, a rigid [`Placement`] and its hidden and suppressed flags;
//! - **patterns**: generators that repeat seed components (linear in one or two
//!   directions, or circular), stored as the rule, never as the expanded copies;
//! - **overrides**: sparse changes to occurrences below the assembly's own components,
//!   addressed by [`OccurrencePath`]: hide one part of a sub-assembly, suppress one
//!   bolt of a pattern, move one member;
//! - **appearances**: assembly-level colours on occurrences. In the assembly, an
//!   occurrence with a colour shows every face of every part under it in that colour,
//!   replacing the parts' own colours; the part files keep theirs. The
//!   nearest occurrence with a colour wins. The assembly keeps a copy of every
//!   appearance it uses in `snapshots`, as parts do;
//! - **mates**: authored relationships that decide placements ([`crate::mates`]), and the
//!   typed **values** that can drive them. A mate of a family this version does not know
//!   is kept as read and never counted as solved;
//! - **configurations**: named states of the assembly, each with its own suppression,
//!   placements, overrides, values and exploded view ([`crate::configuration`]); the
//!   truth holds the active one's;
//! - an **exploded view**: steps that move occurrences apart for display only;
//! - a **timeline**: mates driven over time, the exploded view's steps and the camera
//!   ([`crate::timeline`]);
//! - a reserved list for display states, kept verbatim until that format is defined.
//!
//! Beside the truth, an assembly carries its display settings ([`Assembly::settings`]):
//! a quality for every part, and components shown at their own quality. They are kept
//! in the file's `settings.json`, outside both hashes, so changing them never gives the
//! assembly a new revision.
//!
//! Units are millimetres and degrees.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_document::{
    ConfigScope, ConfigurationId, ContentHash, DocKind, DocRef, DocumentId,
    display_state::{DisplayState, DisplayStates},
};
use soliddraft_materials::{Appearance, AppearanceId, Snapshots, scope};
use soliddraft_kernel_api::pmi::PartNotes;
use soliddraft_model::repeats::PlaceKey;
use soliddraft_model::{Expression, ValueTable};
use soliddraft_tessellation::Settings;

use crate::bom::ItemNumber;
use crate::configuration::{Configurations, ExplodeStep};
use crate::cuts::AssemblyCut;
use crate::mates::{Mate, MateEntry, MateId};
use crate::part_ops::MirrorAxis;
use crate::path::{ComponentId, OccurrencePath, PatternId, SourceId, Step};
use crate::placement::Placement;
use crate::simulation::Simulation;
use crate::timeline::Timeline;

/// The format tag this version writes.
pub const FORMAT: &str = "soliddraft-assembly/1";
/// Assembly truth with authored display states.
pub const DISPLAY_FORMAT: &str = "soliddraft-assembly/2";
/// Assembly truth that says which sub-assemblies are rigid. In an older file none is.
pub const MODES_FORMAT: &str = "soliddraft-assembly/3";
/// Assembly truth with recorded item numbers, which earlier versions do not know.
pub const ITEM_NUMBERS_FORMAT: &str = "soliddraft-assembly/4";
/// Assembly truth with what part operations record, which earlier versions do not know:
/// left-out or followed pattern places, mates whose face a replaced part no longer has,
/// and an opposite-hand sub-assembly's source.
pub const PART_OPS_FORMAT: &str = "soliddraft-assembly/5";
/// Assembly truth with chosen collision shapes, which earlier versions do not know.
pub const COLLISION_FORMAT: &str = "soliddraft-assembly/6";
/// Assembly truth with a component fixed in place, which earlier versions do not know. It
/// holds anything the versions before it hold.
pub const FIXED_FORMAT: &str = "soliddraft-assembly/7";
/// Assembly truth with cuts and hole series, which earlier versions do not know. It holds
/// anything the versions before it hold.
pub const CUTS_FORMAT: &str = "soliddraft-assembly/8";
/// Assembly truth with simulator values, which earlier versions do not know. It holds
/// anything the versions before it hold.
pub const SIMULATION_FORMAT: &str = "soliddraft-assembly/10";
/// Assembly truth with a timeline, which earlier versions do not know. It holds anything the
/// versions before it hold. A Mate Controller alone needs no more than it did before.
pub const TIMELINE_FORMAT: &str = "soliddraft-assembly/11";
/// Assembly truth with a display state that draws hidden edges, which earlier versions do not
/// know. It holds anything the versions before it hold.
pub const HIDDEN_EDGES_FORMAT: &str = "soliddraft-assembly/12";
/// Assembly truth with manufacturing information that belongs to the assembly itself, which
/// earlier versions do not know. It holds anything the versions before it hold.
pub const ASSEMBLY_PMI_FORMAT: &str = "soliddraft-assembly/13";
/// The newest assembly major version this reader accepts.
pub const NEWEST_FORMAT: u32 = 13;
/// The number below it kept for what this version does not have: references between its
/// parts in the assembly's own truth. It does not read it.
pub const RESERVED_FORMAT: u32 = 9;

/// Manufacturing information that belongs to an assembly itself rather than to any one
/// part it places: the notes, sizes and tolerances a STEP file attaches to the assembly's
/// product definition.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyPmi {
    /// The notes that apply to the whole assembly.
    #[serde(default, skip_serializing_if = "PartNotes::is_empty")]
    pub notes: PartNotes,
    /// Sizes and tolerances attached to the assembly itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<AssemblyPmiItem>,
}

impl AssemblyPmi {
    /// True when the assembly carries no manufacturing information of its own.
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.items.is_empty()
    }
}

/// One size, location or tolerance an assembly itself states.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyPmiItem {
    /// Its name in the file, such as `Overall length`.
    pub name: String,
    /// `size`, `location` or `tolerance`.
    pub kind: String,
    /// The size kind or distance kind, such as `diameter` or `linear distance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The stated nominal in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal: Option<f64>,
    /// The stated tolerance, such as `H7`, `±0.1` or `+0.1/-0.2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<String>,
    /// A geometric tolerance's characteristic, such as `position` or `flatness`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub characteristic: Option<String>,
    /// Datum letters a geometric tolerance names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datums: Vec<String>,
}

impl AssemblyPmiItem {
    /// What the item says, in a drawing's words.
    pub fn callout(&self) -> String {
        let tolerance = self.tolerance.as_deref().map_or(String::new(), |t| format!(" {t}"));
        match self.kind.as_str() {
            "tolerance" => {
                let characteristic = self.characteristic.as_deref().unwrap_or("tolerance");
                match self.tolerance.as_deref() {
                    Some(value) if !value.is_empty() => format!("{characteristic} {value}"),
                    _ => characteristic.to_owned(),
                }
            }
            _ => {
                let description = self.description.as_deref().unwrap_or("size");
                match self.nominal {
                    Some(value) => format!("{description} {}{tolerance}", trim_number(value)),
                    None => format!("{description}{tolerance}"),
                }
            }
        }
    }
}

fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// The collision shape robot export gives a part, in place of the one it picks itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionShape {
    /// The smallest box round the part.
    Box,
    /// The smallest cylinder round the part.
    Cylinder,
    /// The smallest sphere round the part.
    Sphere,
    /// One convex shape round the part.
    Hull,
    /// Several convex shapes that follow the part's hollows.
    Hulls,
    /// No collision shape.
    None,
}

/// The collision shape chosen for one part occurrence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollisionChoice {
    /// The part, from this assembly.
    pub path: OccurrencePath,
    /// Its shape.
    pub shape: CollisionShape,
}

/// An assembly's truth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assembly {
    /// The format tag, [`FORMAT`].
    pub format: String,
    /// The assembly's name, a label.
    pub name: String,
    /// The units of every length and angle in the file.
    pub units: Units,
    /// The documents the assembly places, by id order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// The components, by id order: the tree's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<Component>,
    /// The patterns, by id order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<Pattern>,
    /// Changes to occurrences below the assembly's own components, by path order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
    /// Assembly-level colours on occurrences, by path order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appearances: Vec<OccurrenceAppearance>,
    /// Copies of the appearances `appearances` uses, as parts keep theirs.
    #[serde(default, skip_serializing_if = "Snapshots::is_empty")]
    pub snapshots: Snapshots,
    /// The configurations, by creation order; the truth holds the active one's state.
    /// Empty for an assembly with only its default state. Rows of another version are kept
    /// as read ([`Configurations`]).
    #[serde(default, skip_serializing_if = "Configurations::is_unused")]
    pub configurations: Configurations,
    /// The active configuration's exploded view, applied in order. Display only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explode: Vec<ExplodeStep>,
    /// Reserved for display states (visibility and colours). Kept as read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub display_states: Vec<Value>,
    /// Named display states and the selected state.
    #[serde(default, skip_serializing_if = "DisplayStates::is_empty")]
    pub viewport_states: DisplayStates<AssemblyDisplay>,
    /// The mates: known ones by id, then those of a later version as read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mates: Vec<MateEntry>,
    /// Typed values that can drive mates.
    #[serde(default, skip_serializing_if = "ValueTable::is_empty")]
    pub values: ValueTable,
    /// What the assembly does over time: mates driven through values, with the Mate
    /// Controller's named positions, the explode steps and the camera ([`crate::timeline`]).
    #[serde(
        default,
        alias = "mate_controller",
        deserialize_with = "crate::timeline::read",
        skip_serializing_if = "Timeline::is_empty"
    )]
    pub timeline: Timeline,
    /// Item numbers the bill of materials keeps, recorded when an edit would have
    /// renumbered a row ([`crate::bom`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_numbers: Vec<ItemNumber>,
    /// The highest number a copy of each part has had here, so no later one takes it
    /// again. Kept beside the truth, as each component's number is.
    #[serde(skip)]
    pub numbers_used: BTreeMap<DocumentId, u32>,
    /// Mates that name a face or edge a replaced part does not have. They are kept and
    /// listed, and left out of every solve until the user fixes or deletes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_mates: Vec<MateId>,
    /// The sub-assembly this one is the opposite hand of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opposite_of: Option<OppositeAssembly>,
    /// Collision shapes chosen for robot export, by path order. A part with none gets the
    /// one that fits it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collision: Vec<CollisionChoice>,
    /// Cuts and hole series made in the assembly, by id order ([`crate::cuts`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<AssemblyCut>,
    /// Simulator values of robot export's links and joints.
    #[serde(default, skip_serializing_if = "Simulation::is_empty")]
    pub simulation: Simulation,
    /// Manufacturing information that belongs to this assembly itself.
    #[serde(default, skip_serializing_if = "AssemblyPmi::is_empty")]
    pub pmi: AssemblyPmi,
    /// The next free id for a component, pattern, source, mate or value. Ids are never
    /// reused.
    pub next_id: u32,
    /// The next free id for a configuration or an explode step, from 1. These records shape
    /// nothing, so they count apart from `next_id`, which the geometry hash keeps. Left
    /// out of a file that has none.
    #[serde(default = "first_id", skip_serializing_if = "is_first_id")]
    pub next_configured_id: u32,
    /// Display settings, from `settings.json`: not part of the truth or its hashes.
    /// In an assembly, a viewport quality other than auto shows every part at it
    /// instead of at its own, and each override shows one component and everything
    /// under it at its own quality; the nearest override wins. Only the open
    /// assembly's settings apply: a sub-assembly's are read when it is opened on its
    /// own.
    #[serde(skip)]
    pub settings: Settings,
    /// The record of the scene import that made this assembly, from `import.json`: the
    /// source file, its units and up axis, materials and joints as JSON text. Not part of
    /// the truth or its hashes; kept as read and written back on save.
    #[serde(skip)]
    pub import: Option<String>,
    /// The way its mechanisms were going when they came where they are. Derived, not truth.
    #[serde(skip)]
    pub(crate) heading: crate::mates::Heading,
}

/// The sub-assembly an opposite-hand one was made from. It is made again when that one
/// changes, unless it has edits of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OppositeAssembly {
    /// The source sub-assembly.
    pub document: DocumentId,
    /// Where it was, relative to this file's folder.
    pub path: String,
    /// The source's revision this one was made from.
    pub revision: ContentHash,
    /// This one's own revision as it was made, without this record.
    pub generated: ContentHash,
    /// The configuration of the source it mirrors, when the source was placed in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<ConfigurationId>,
    /// What it keeps for each occurrence inside the source: the pose of the instance that
    /// was mirrored where it is not the source file's own, and which parts are the same
    /// file turned. One record per path, in path order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<OppositePart>,
}

/// What an opposite-hand sub-assembly keeps for one occurrence inside its source. Unset
/// fields are as the source has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OppositePart {
    /// The occurrence, from the source sub-assembly.
    pub path: OccurrencePath,
    /// Where the mirrored instance had it, in the assembly that contains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// Whether the instance hid it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Whether the instance suppressed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressed: Option<bool>,
    /// Whether the instance had it flexible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flexible: Option<bool>,
    /// The axis it flips, when it is the same file turned and not an opposite hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same: Option<MirrorAxis>,
}

impl OppositePart {
    /// A record that keeps nothing yet.
    pub(crate) fn at(path: OccurrencePath) -> OppositePart {
        OppositePart { path, placement: None, hidden: None, suppressed: None, flexible: None, same: None }
    }
}

fn first_id() -> u32 {
    1
}

fn is_first_id(id: &u32) -> bool {
    *id == 1
}

/// The units of an assembly file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    /// Millimetres and degrees.
    #[default]
    Mm,
}

/// A document the assembly places.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The source's id within the assembly.
    pub id: SourceId,
    /// The part or sub-assembly, pinned at a revision. Its `configuration` picks the
    /// configuration placed (reserved: always the default for now).
    pub document: DocRef,
}

/// One placement of a source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// The component's id within the assembly.
    pub id: ComponentId,
    /// A name the user gave it. Without one the tree shows the source's name and the
    /// component's number among those of that name, like "Bracket<2>".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What is placed.
    pub source: SourceId,
    /// Where, relative to the assembly's origin.
    #[serde(default, skip_serializing_if = "Placement::is_identity")]
    pub placement: Placement,
    /// Not drawn. Hidden components still count for mass and bills of materials.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Left out: not drawn, not loaded, not counted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suppressed: bool,
    /// A sub-assembly that moves as one body, in the pose its file has: what a newly placed
    /// one is. Without it the sub-assembly is flexible, as every one was before files said
    /// so: its own mates take part in this assembly's solve, and its parts move.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rigid: bool,
    /// Fixed in place in the assembly that holds it: no drag, mate or solve moves it. A
    /// pattern's copies are as their seed. Off in every file written before files said so.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fixed: bool,
    /// The number that tells this copy from the others of its part, given when it is made
    /// and kept for life. Written beside the truth, in `numbers.json`, outside every hash.
    #[serde(skip)]
    pub number: Option<u32>,
}

impl Component {
    /// A visible, unsuppressed, unnamed component of a part. A sub-assembly's is made
    /// `rigid` too ([`Assembly::add_component`] sees to it).
    pub fn new(id: ComponentId, source: SourceId, placement: Placement) -> Component {
        Component {
            id,
            name: None,
            source,
            placement,
            hidden: false,
            suppressed: false,
            rigid: false,
            fixed: false,
            number: None,
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A pattern: copies of seed components by a rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    /// The pattern's id within the assembly.
    pub id: PatternId,
    /// A name the user gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The components repeated. Each member repeats every seed.
    pub seeds: Vec<ComponentId>,
    /// The rule.
    pub rule: PatternRule,
    /// Members left out, by number, in order. They keep their places: an edit that numbers
    /// the members afresh renumbers these too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<u32>,
}

impl Pattern {
    /// Whether member `index` is left out.
    pub fn skips(&self, index: u32) -> bool {
        self.skipped.binary_search(&index).is_ok()
    }

    /// Whether the pattern places a member `index` beside the seed.
    pub fn places(&self, index: u32) -> bool {
        self.knows(index) && !self.rule.gone(index)
    }

    /// Whether the assembly may say something about member `index`: one that is placed,
    /// or whose place the followed part does not have as it is shown now.
    pub fn knows(&self, index: u32) -> bool {
        index != 0 && self.rule.has(index) && !self.skips(index)
    }

    /// The numbers of the members the pattern places beside the seed.
    pub fn members(&self) -> impl Iterator<Item = u32> + '_ {
        let (counted, followed) = match &self.rule {
            PatternRule::Driven { places, .. } => (0, places.as_slice()),
            rule => (rule.len(), &[][..]),
        };
        let followed = followed.iter().filter(|p| !p.gone).map(|p| p.number);
        (1..counted).chain(followed.filter(|i| *i != 0)).filter(|i| !self.skips(*i))
    }

    /// The members left out, by the numbers their places have under `rule`. One whose
    /// place `rule` does not have is not among them.
    pub fn left_out_under(&self, rule: &PatternRule) -> Vec<u32> {
        let number = self.rule.renumbering(rule);
        let mut out: Vec<u32> = self.skipped.iter().filter_map(|i| number(*i)).collect();
        out.sort();
        out
    }
}

/// How a pattern places its members. Member 0 is the seed itself; the rule generates
/// members 1 and up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum PatternRule {
    /// Copies along one direction, and optionally a second.
    Linear {
        /// The first direction.
        direction: [f64; 3],
        /// The distance between neighbours along it, in millimetres.
        spacing: f64,
        /// How many along it, the seed included.
        count: u32,
        /// The second direction, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        second: Option<Direction>,
    },
    /// Copies around an axis.
    Circular {
        /// A point on the axis.
        origin: [f64; 3],
        /// The axis direction; members turn about it right-handed.
        axis: [f64; 3],
        /// The angle between neighbours, in degrees.
        angle: f64,
        /// How many, the seed included.
        count: u32,
    },
    /// Copies following a part's holes, pattern or sketch points.
    Driven {
        /// The component whose part is followed.
        component: ComponentId,
        /// The part that component placed when the places were last read.
        document: DocumentId,
        /// The feature of that part whose places are followed.
        feature: u32,
        /// The feature's name, which finds it in another part put in that one's place.
        name: String,
        /// The places, the seed's (number 0) included, by number. Read from the part when
        /// the pattern is made, and again whenever that part changes.
        places: Vec<DrivenPlace>,
    },
}

/// One place of a pattern that follows a part. A place keeps its number, also while the
/// part does not have it, so what the assembly says about a member stays with that member.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrivenPlace {
    /// The member's number; the seed's is 0.
    pub number: u32,
    /// How it lies from the seed's place, in the followed part's frame.
    pub by: Placement,
    /// Where it is in the followed part's frame.
    pub at: [f64; 3],
    /// How many places the feature had before it when it was read. The seed's place, number 0,
    /// need not come first.
    pub order: u32,
    /// Which of the feature's places it is, when the feature tells them apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<PlaceKey>,
    /// The part does not have it as it is shown now. No member is placed there; what the
    /// assembly says about that member waits for the place to come back.
    #[serde(default, skip_serializing_if = "is_false")]
    pub gone: bool,
}

/// The second direction of a linear pattern.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Direction {
    /// The direction.
    pub direction: [f64; 3],
    /// The distance between neighbours along it, in millimetres.
    pub spacing: f64,
    /// How many along it, the first row included.
    pub count: u32,
}

impl PatternRule {
    /// The number of members, the seed included.
    pub fn len(&self) -> u32 {
        match self {
            PatternRule::Linear { count, second, .. } => {
                count.saturating_mul(second.as_ref().map(|s| s.count).unwrap_or(1))
            }
            PatternRule::Circular { count, .. } => *count,
            PatternRule::Driven { places, .. } => u32::try_from(places.len()).unwrap_or(u32::MAX),
        }
    }

    /// Whether the rule has a member numbered `index`. The numbers of a rule that follows a
    /// part may have gaps, where a place is gone.
    pub fn has(&self, index: u32) -> bool {
        match self {
            PatternRule::Driven { places, .. } => places.binary_search_by_key(&index, |p| p.number).is_ok(),
            _ => index < self.len(),
        }
    }

    /// The number each member of this rule has under `to`, by its place: the row and
    /// column in a linear pattern, the place itself in one that follows a part. `None` for
    /// a member `to` has no place for.
    pub fn renumbering<'a>(&'a self, to: &'a PatternRule) -> Box<dyn Fn(u32) -> Option<u32> + 'a> {
        match (self, to) {
            (PatternRule::Linear { count: was, .. }, PatternRule::Linear { count, second, .. }) => {
                let rows = second.as_ref().map_or(1, |s| s.count);
                Box::new(move |index| {
                    let (column, row) = (index % was.max(&1), index / was.max(&1));
                    (column < *count && row < rows).then(|| row * count + column)
                })
            }
            (PatternRule::Driven { .. }, PatternRule::Driven { .. }) => {
                let numbers = crate::part_ops::same_places(self, to);
                Box::new(move |index| numbers.get(&index).copied())
            }
            (PatternRule::Driven { .. }, _) | (_, PatternRule::Driven { .. }) => Box::new(|_| None),
            _ => Box::new(move |index| to.has(index).then_some(index)),
        }
    }

    /// Whether member `index`'s place is one the followed part does not have now.
    pub fn gone(&self, index: u32) -> bool {
        match self {
            PatternRule::Driven { places, .. } => {
                places.binary_search_by_key(&index, |p| p.number).is_ok_and(|i| places[i].gone)
            }
            _ => false,
        }
    }

    /// The component whose part the rule follows.
    pub fn follows(&self) -> Option<ComponentId> {
        match self {
            PatternRule::Driven { component, .. } => Some(*component),
            _ => None,
        }
    }

    /// True for a pattern with no members at all (invalid).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The placement that takes the seed to member `index`, in the assembly's frame,
    /// with `frame` where the followed component sits, for a rule that follows one.
    pub fn member(&self, index: u32, frame: &Placement) -> Placement {
        match self {
            PatternRule::Linear { direction, spacing, count, second } => {
                let (i, j) = (index % count.max(&1), index / count.max(&1));
                let mut t = unit(direction) * (*spacing * i as f64);
                if let Some(s) = second {
                    t += unit(&s.direction) * (s.spacing * j as f64);
                }
                Placement::translation(t)
            }
            PatternRule::Circular { origin, axis, angle, .. } => {
                let o = DVec3::from_array(*origin);
                let r = DQuat::from_axis_angle(unit(axis), (angle * index as f64).to_radians());
                // About the axis through `origin`: move it to the origin, turn, move back.
                Placement::new(r, o - r * o)
            }
            PatternRule::Driven { places, .. } => match places.binary_search_by_key(&index, |p| p.number) {
                Ok(i) if index != 0 => frame.compose(&places[i].by).compose(&frame.inverse()),
                _ => Placement::IDENTITY,
            },
        }
    }

    fn check(&self) -> Result<(), String> {
        let dir_ok = |d: &[f64; 3]| d.iter().all(|v| v.is_finite()) && DVec3::from_array(*d).length() > 1e-12;
        match self {
            PatternRule::Linear { direction, spacing, count, second } => {
                if !dir_ok(direction) || !spacing.is_finite() || *count == 0 {
                    return Err("a linear pattern needs a direction, a finite spacing and a count".into());
                }
                if let Some(s) = second
                    && (!dir_ok(&s.direction) || !s.spacing.is_finite() || s.count == 0)
                {
                    return Err("a linear pattern's second direction needs a direction, spacing and count".into());
                }
            }
            PatternRule::Circular { origin, axis, angle, count } => {
                if !dir_ok(axis) || !origin.iter().all(|v| v.is_finite()) || !angle.is_finite() || *count == 0 {
                    return Err("a circular pattern needs an axis, a finite angle and a count".into());
                }
            }
            PatternRule::Driven { places, .. } => {
                if places.first().is_none_or(|p| p.number != 0) || !places.is_sorted_by(|a, b| a.number < b.number) {
                    return Err("a pattern that follows a part needs its places in order, the original's first".into());
                }
            }
        }
        if self.len() as u64 > MAX_PATTERN_MEMBERS {
            return Err(format!("a pattern may have at most {MAX_PATTERN_MEMBERS} members"));
        }
        Ok(())
    }
}

/// The most members one pattern may generate.
pub const MAX_PATTERN_MEMBERS: u64 = 1 << 24;

fn unit(d: &[f64; 3]) -> DVec3 {
    DVec3::from_array(*d).normalize_or_zero()
}

/// A change to one occurrence below the assembly's own components, or to one pattern
/// member. Mechanical winding can also be kept on a root sub-assembly occurrence.
/// Unset fields leave the occurrence as its own assembly has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    /// The occurrence, from this assembly.
    pub path: OccurrencePath,
    /// Hide or show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Suppress or unsuppress it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressed: Option<bool>,
    /// Place it here instead, relative to the assembly that contains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// Make a sub-assembly inside another one flexible or rigid here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flexible: Option<bool>,
    /// Accepted winding of mechanical mates owned by this sub-assembly occurrence.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mechanical_angles: BTreeMap<crate::mates::MateId, [f64; 2]>,
}

impl Override {
    /// An override that changes nothing yet.
    pub fn at(path: OccurrencePath) -> Override {
        Override {
            path,
            hidden: None,
            suppressed: None,
            placement: None,
            flexible: None,
            mechanical_angles: BTreeMap::new(),
        }
    }

    /// True when it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.hidden.is_none()
            && self.suppressed.is_none()
            && self.placement.is_none()
            && self.flexible.is_none()
            && self.mechanical_angles.is_empty()
    }
}

/// An assembly-level colour: every face of every part under the occurrence at `path`
/// shows `appearance`, replacing the parts' own colours, in the configurations `scope`
/// names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OccurrenceAppearance {
    /// The occurrence: one of the assembly's components or anything below it.
    pub path: OccurrencePath,
    /// The appearance; the assembly holds its copy.
    pub appearance: AppearanceId,
    /// Which configurations of this assembly it holds in.
    #[serde(flatten)]
    pub scope: ConfigScope,
}

/// Overrides that apply only in a named assembly display state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssemblyDisplay {
    /// The component visibility overrides, by occurrence path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<(OccurrencePath, bool)>,
    /// The component colour overrides, by occurrence path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appearances: Vec<(OccurrencePath, Appearance)>,
}

pub(crate) fn check_viewport_states(states: &DisplayStates<AssemblyDisplay>) -> Result<(), String> {
    states.check()?;
    for state in states.states() {
        let mut hidden = HashSet::new();
        let mut appearances = HashSet::new();
        for (path, _) in &state.view.hidden {
            if path.steps().is_empty() || !hidden.insert(path) {
                return Err(format!("Invalid visibility path in {}", state.name));
            }
        }
        for (path, appearance) in &state.view.appearances {
            if path.steps().is_empty() || !appearances.insert(path) {
                return Err(format!("Invalid appearance path in {}", state.name));
            }
            if let Some(problem) = appearance.problems().first() {
                return Err(problem.to_string());
            }
        }
    }
    Ok(())
}

/// Why an assembly's truth is not consistent.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("the assembly is inconsistent: {0}")]
pub struct Invalid(pub String);

impl Assembly {
    /// An empty assembly.
    pub fn new(name: impl Into<String>) -> Assembly {
        Assembly {
            format: FORMAT.to_owned(),
            name: name.into(),
            units: Units::Mm,
            sources: Vec::new(),
            components: Vec::new(),
            patterns: Vec::new(),
            overrides: Vec::new(),
            appearances: Vec::new(),
            snapshots: Snapshots::default(),
            configurations: Configurations::default(),
            explode: Vec::new(),
            display_states: Vec::new(),
            item_numbers: Vec::new(),
            numbers_used: BTreeMap::new(),
            unresolved_mates: Vec::new(),
            opposite_of: None,
            collision: Vec::new(),
            cuts: Vec::new(),
            simulation: Simulation::default(),
            pmi: AssemblyPmi::default(),
            viewport_states: DisplayStates::default(),
            mates: Vec::new(),
            values: ValueTable::default(),
            timeline: Timeline::default(),
            next_id: 1,
            next_configured_id: 1,
            settings: Settings::default(),
            import: None,
            heading: Default::default(),
        }
    }

    /// The selected display state of the assembly.
    pub fn viewport_state(&self) -> Option<&DisplayState<AssemblyDisplay>> {
        self.viewport_states.selected(None)
    }

    pub(crate) fn written_format(&self) -> &'static str {
        if !self.pmi.is_empty() {
            ASSEMBLY_PMI_FORMAT
        } else if self.viewport_states.draws_hidden_edges() {
            HIDDEN_EDGES_FORMAT
        } else if !self.timeline.is_empty() && self.timeline.controller_only().is_none() {
            TIMELINE_FORMAT
        } else if !self.simulation.is_empty() {
            SIMULATION_FORMAT
        } else if !self.cuts.is_empty() {
            CUTS_FORMAT
        } else if self.components.iter().any(|c| c.fixed) {
            FIXED_FORMAT
        } else if !self.collision.is_empty() {
            COLLISION_FORMAT
        } else if !self.unresolved_mates.is_empty()
            || self.opposite_of.is_some()
            || self.patterns.iter().any(|p| !p.skipped.is_empty() || p.rule.follows().is_some())
        {
            PART_OPS_FORMAT
        } else if !self.item_numbers.is_empty() {
            ITEM_NUMBERS_FORMAT
        } else if self.components.iter().any(|c| c.rigid) || self.overrides.iter().any(|o| o.flexible.is_some()) {
            MODES_FORMAT
        } else if self.viewport_states.is_empty() {
            FORMAT
        } else {
            DISPLAY_FORMAT
        }
    }

    /// Takes the next free id.
    pub fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Takes the next free id for a configuration or an explode step.
    pub fn take_configured_id(&mut self) -> u32 {
        let id = self.next_configured_id;
        self.next_configured_id += 1;
        id
    }

    /// Adds a source for `document` and returns its id, or the id of the source that
    /// already names the same document and configuration.
    pub fn add_source(&mut self, document: DocRef) -> SourceId {
        if let Some(s) = self.sources.iter().find(|s| {
            s.document.id.is_some()
                && s.document.id == document.id
                && s.document.configuration == document.configuration
        }) {
            return s.id;
        }
        let id = SourceId(self.take_id());
        self.sources.push(Source { id, document });
        id
    }

    /// Adds a component and returns its id. A sub-assembly starts rigid.
    pub fn add_component(&mut self, source: SourceId, placement: Placement) -> ComponentId {
        let id = ComponentId(self.take_id());
        let rigid = self.places_assembly(source);
        self.components.push(Component { rigid, ..Component::new(id, source, placement) });
        id
    }

    /// Whether `source` is a sub-assembly.
    pub(crate) fn places_assembly(&self, source: SourceId) -> bool {
        self.source(source).is_some_and(|s| s.document.kind == DocKind::Assembly)
    }

    /// Adds a pattern and returns its id.
    pub fn add_pattern(&mut self, seeds: Vec<ComponentId>, rule: PatternRule) -> PatternId {
        let id = PatternId(self.take_id());
        self.patterns.push(Pattern { id, name: None, seeds, rule, skipped: Vec::new() });
        id
    }

    /// The placement that takes a seed of `pattern` to its member `index`, in the
    /// assembly's frame.
    pub fn member_placement(&self, pattern: &Pattern, index: u32) -> Placement {
        let frame = pattern.rule.follows().and_then(|c| self.component(c)).map(|c| c.placement).unwrap_or_default();
        pattern.rule.member(index, &frame)
    }

    /// The source with id `id`.
    pub fn source(&self, id: SourceId) -> Option<&Source> {
        self.sources.binary_search_by_key(&id, |s| s.id).ok().map(|i| &self.sources[i])
    }

    /// The component with id `id`.
    pub fn component(&self, id: ComponentId) -> Option<&Component> {
        self.components.binary_search_by_key(&id, |c| c.id).ok().map(|i| &self.components[i])
    }

    /// The component with id `id`, to change.
    pub fn component_mut(&mut self, id: ComponentId) -> Option<&mut Component> {
        self.components.binary_search_by_key(&id, |c| c.id).ok().map(|i| &mut self.components[i])
    }

    /// The pattern with id `id`.
    pub fn pattern(&self, id: PatternId) -> Option<&Pattern> {
        self.patterns.binary_search_by_key(&id, |p| p.id).ok().map(|i| &self.patterns[i])
    }

    /// The override at `path`, if any.
    pub fn override_at(&self, path: &OccurrencePath) -> Option<&Override> {
        self.overrides.binary_search_by(|o| o.path.cmp(path)).ok().map(|i| &self.overrides[i])
    }

    /// The override at `path`, made if missing.
    pub fn override_mut(&mut self, path: &OccurrencePath) -> &mut Override {
        let i = match self.overrides.binary_search_by(|o| o.path.cmp(path)) {
            Ok(i) => i,
            Err(i) => {
                self.overrides.insert(i, Override::at(path.clone()));
                i
            }
        };
        &mut self.overrides[i]
    }

    /// Drops overrides that change nothing.
    pub fn prune_overrides(&mut self) {
        self.overrides.retain(|o| !o.is_empty());
    }

    /// Puts every list in its canonical order, so the same assembly always writes the
    /// same bytes.
    pub fn normalize(&mut self) {
        self.sources.sort_by_key(|s| s.id);
        self.components.sort_by_key(|c| c.id);
        self.patterns.sort_by_key(|p| p.id);
        self.overrides.sort_by(|a, b| a.path.cmp(&b.path));
        self.collision.sort_by(|a, b| a.path.cmp(&b.path));
        self.simulation.normalize();
        self.timeline.normalize();
        self.appearances.sort_by(|a, b| a.path.cmp(&b.path));
        self.mates.sort_by_key(MateEntry::order);
        self.cuts.sort_by_key(|c| c.id);
        self.snapshots.normalise();
        self.normalize_configurations();
    }

    /// The mates this version understands.
    pub fn known_mates(&self) -> impl Iterator<Item = &Mate> {
        self.mates.iter().filter_map(MateEntry::known)
    }

    /// The appearance the occurrence at `path` is given here, in `configuration`
    /// (`None` for the default): an assignment for named
    /// configurations wins over one for all of them, and of equals the later one.
    pub fn colour_at(&self, path: &OccurrencePath, configuration: Option<&ConfigurationId>) -> Option<&Appearance> {
        if let Some(appearance) = self
            .viewport_states
            .selected(configuration)
            .and_then(|state| state.view.appearances.iter().find(|(p, _)| p == path))
        {
            return Some(&appearance.1);
        }
        let a = scope::pick(self.appearances.iter().filter(|c| c.path == *path), |c| &c.scope, configuration)?;
        self.appearance(&a.appearance)
    }

    /// The copy of an appearance.
    pub fn appearance(&self, id: &AppearanceId) -> Option<&Appearance> {
        self.snapshots.appearance(id)
    }

    /// Gives the occurrence at `path` a colour for every configuration, or takes its
    /// colour away. Keeps a copy of the appearance and drops copies nothing uses.
    pub fn set_colour(&mut self, path: &OccurrencePath, appearance: Option<Appearance>) {
        self.appearances.retain(|c| !(c.path == *path && c.scope == ConfigScope::All));
        if let Some(a) = appearance {
            let id = a.id.clone();
            self.snapshots.put_appearance(a);
            let at = self.appearances.partition_point(|c| c.path <= *path);
            self.appearances
                .insert(at, OccurrenceAppearance { path: path.clone(), appearance: id, scope: ConfigScope::All });
        }
        let used: Vec<AppearanceId> = self.appearances.iter().map(|c| c.appearance.clone()).collect();
        self.snapshots.retain_used(std::iter::empty(), used.iter());
    }

    /// Checks what the schema cannot: ids unique and below `next_id`, every reference
    /// between the lists pointing at something, pattern rules sound, and every
    /// override's first step naming a component or pattern member of this assembly.
    /// Lists must be in canonical order ([`Assembly::normalize`]).
    pub fn validate(&self) -> Result<(), Invalid> {
        let bad = |m: String| Err(Invalid(m));
        check_viewport_states(&self.viewport_states).map_err(Invalid)?;
        self.simulation.check().map_err(Invalid)?;
        self.timeline.check().map_err(Invalid)?;
        let mut ids = HashSet::new();
        let all = self
            .sources
            .iter()
            .map(|s| s.id.0)
            .chain(self.components.iter().map(|c| c.id.0))
            .chain(self.patterns.iter().map(|p| p.id.0))
            .chain(self.known_mates().map(|m| m.id().0))
            .chain(self.values.ids())
            .chain(self.cuts.iter().map(|c| c.id));
        for id in all {
            if !ids.insert(id) {
                return bad(format!("id {id} is used twice"));
            }
            if id >= self.next_id {
                return bad(format!("id {id} is not below next_id {}", self.next_id));
            }
        }
        if !self.sources.is_sorted_by_key(|s| s.id)
            || !self.components.is_sorted_by_key(|c| c.id)
            || !self.patterns.is_sorted_by_key(|p| p.id)
            || !self.overrides.is_sorted_by(|a, b| a.path < b.path)
        {
            return bad("lists are not in id order, or two overrides share a path".into());
        }
        for s in &self.sources {
            if !matches!(s.document.kind, DocKind::Part | DocKind::Assembly | DocKind::Mesh) {
                return bad(format!(
                    "source {} is a {}; an assembly places parts, mesh references and assemblies",
                    s.id, s.document.kind
                ));
            }
            if !s.document.is_bound() {
                return bad(format!("source {} has no document id", s.id));
            }
        }
        for c in &self.components {
            if self.source(c.source).is_none() {
                return bad(format!("component {} places source {}, which does not exist", c.id, c.source));
            }
            if c.rigid && !self.places_assembly(c.source) {
                return bad(format!("component {} is a rigid sub-assembly, but it places no assembly", c.id));
            }
        }
        let mut seeded: HashMap<PatternId, &Pattern> = HashMap::new();
        for p in &self.patterns {
            p.rule.check().map_err(|m| Invalid(format!("pattern {}: {m}", p.id)))?;
            if p.seeds.is_empty() {
                return bad(format!("pattern {} has no seeds", p.id));
            }
            if let Some(s) = p.seeds.iter().find(|s| self.component(**s).is_none()) {
                return bad(format!("pattern {} repeats component {s}, which does not exist", p.id));
            }
            if let Some(followed) = p.rule.follows()
                && (self.component(followed).is_none() || p.seeds.contains(&followed))
            {
                return bad(format!("pattern {} follows component {followed}, which is missing or repeated", p.id));
            }
            if !p.skipped.is_sorted_by(|a, b| a < b) || p.skipped.iter().any(|i| *i == 0 || !p.rule.has(*i)) {
                return bad(format!("pattern {} leaves out members it does not have", p.id));
            }
            seeded.insert(p.id, p);
        }
        if let Some(id) = self.unresolved_mates.iter().find(|id| self.known_mates().all(|m| m.id() != **id)) {
            return bad(format!("mate {id} is marked as missing a face but does not exist"));
        }
        if !self.appearances.is_sorted_by(|a, b| a.path <= b.path)
            || !self.snapshots.appearances.is_sorted_by(|a, b| a.id < b.id)
        {
            return bad("appearances are not in path order, or two appearance copies share an id".into());
        }
        for c in &self.appearances {
            if self.appearance(&c.appearance).is_none() {
                return bad(format!(
                    "the colour at {} uses appearance {}, which the assembly has no copy of",
                    c.path, c.appearance
                ));
            }
            match c.path.steps().first() {
                Some(first) if self.component(first.component).is_some() => {}
                _ => return bad(format!("the colour at {} is not on an occurrence of this assembly", c.path)),
            }
        }
        self.validate_mates()?;
        self.validate_configurations()?;
        self.validate_cuts()?;
        for o in &self.overrides {
            let Some(first) = o.path.steps().first() else {
                return bad("an override has an empty path".into());
            };
            if self.component(first.component).is_none() {
                return bad(format!(
                    "override {} starts at component {}, which does not exist",
                    o.path, first.component
                ));
            }
            if !o.mechanical_angles.values().flatten().all(|v| v.is_finite()) {
                return bad(format!("override {} has non-finite mechanical angles", o.path));
            }
            if !o.mechanical_angles.is_empty() && o.path.steps().iter().any(|s| s.member.is_some()) {
                return bad(format!("override {} stores mechanical angles on a pattern member", o.path));
            }
            match first.member {
                None if o.path.steps().len() == 1 => {
                    let component = self.component(first.component).expect("checked above");
                    if o.hidden.is_none()
                        && o.suppressed.is_none()
                        && o.placement.is_none()
                        && o.flexible.is_none()
                        && self.source(component.source).is_some_and(|s| s.document.kind == DocKind::Assembly)
                        && !o.mechanical_angles.is_empty()
                    {
                        continue;
                    }
                    return bad(format!(
                        "override {} names a component of this assembly; change the component",
                        o.path
                    ));
                }
                None => {}
                Some((pid, index)) => {
                    let ok = seeded.get(&pid).is_some_and(|p| p.seeds.contains(&first.component) && p.knows(index));
                    if !ok {
                        return bad(format!("override {} names a pattern member that does not exist", o.path));
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks every mate names components and sources that exist, and that its
    /// expressions parse back to what is stored and come to lengths.
    fn validate_mates(&self) -> Result<(), Invalid> {
        let bad = |m: String| Err(Invalid(m));
        if !self.mates.is_sorted_by_key(MateEntry::order) {
            return bad("mates are not in id order".into());
        }
        let mut names = HashSet::new();
        for mate in self.known_mates() {
            if mate.name().trim().is_empty() || !names.insert(mate.name()) {
                return bad(format!("mate {} has no name of its own", mate.id()));
            }
            for c in mate.components() {
                if self.component(c).is_none() {
                    return bad(format!("mate {} ties component {c}, which does not exist", mate.name()));
                }
            }
            // A mate waiting for the user to fix it still names the part it lost.
            let ends = if self.unresolved_mates.contains(&mate.id()) { Vec::new() } else { mate.ends() };
            for end in ends {
                let placed =
                    crate::mates::holder(end.path).and_then(|c| self.component(c)).and_then(|c| self.source(c.source));
                // A part inside a sub-assembly is checked against the sub-assembly when it is
                // solved; this file holds only its first step.
                let nested = end.path.steps().len() > 1;
                let ok = match placed {
                    Some(s) if nested => s.document.kind == DocKind::Assembly,
                    Some(s) => s.document.id == Some(end.document),
                    None => false,
                };
                if !ok {
                    return bad(format!("mate {} names a face of another document", mate.name()));
                }
            }
            if let Some(distance) = mate.expression() {
                self.values.length(distance).map_err(|e| Invalid(format!("mate {}: {e}", mate.name())))?;
            }
        }
        let expressions: Vec<&Expression> = self.known_mates().filter_map(Mate::expression).collect();
        self.values.validate(expressions.into_iter()).map_err(Invalid)
    }

    /// The number of occurrences this assembly places directly: its components and the
    /// members its patterns generate, suppressed ones included.
    pub fn direct_occurrences(&self) -> u64 {
        self.components.len() as u64
            + self.patterns.iter().map(|p| p.seeds.len() as u64 * p.members().count() as u64).sum::<u64>()
    }

    /// Every step one level down: each component, then each generated pattern member,
    /// with its placement in this assembly and whether it is suppressed (overrides of
    /// pattern members applied).
    pub fn direct_steps(&self) -> impl Iterator<Item = (Step, Placement, SourceId)> + '_ {
        let components = self.components.iter().map(|c| (Step::component(c.id), c.placement, c.source));
        let members = self.patterns.iter().flat_map(move |p| {
            p.seeds.iter().filter_map(move |s| self.component(*s)).flat_map(move |seed| {
                p.members().map(move |i| {
                    let step = Step::member(seed.id, p.id, i);
                    (step, self.member_placement(p, i).compose(&seed.placement), seed.source)
                })
            })
        });
        components.chain(members)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part() -> DocRef {
        DocRef::new(DocumentId::new(), DocKind::Part, "bolt.dwprt", ContentHash::of_bytes(b"bolt"))
    }

    fn sample() -> Assembly {
        let mut a = Assembly::new("Frame");
        let bolt = a.add_source(part());
        let c = a.add_component(bolt, Placement::translation(DVec3::new(10.0, 0.0, 0.0)));
        a.add_pattern(
            vec![c],
            PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 20.0, count: 4, second: None },
        );
        a
    }

    #[test]
    fn assemblies_round_trip_through_json() {
        let a = sample();
        a.validate().unwrap();
        let text = serde_json::to_string_pretty(&a).unwrap();
        let back: Assembly = serde_json::from_str(&text).unwrap();
        assert_eq!(back, a);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["patterns"][0]["rule"]["kind"], "linear");
        assert!(v.get("mates").is_none() && v.get("overrides").is_none());
        assert_eq!(a.sources.len(), 1);
    }

    #[test]
    fn sources_are_shared_by_document() {
        let mut a = Assembly::new("A");
        let r = part();
        let s1 = a.add_source(r.clone());
        assert_eq!(a.add_source(r), s1, "the same document and configuration, one source");
        assert_ne!(a.add_source(part()), s1);
    }

    #[test]
    fn configuration_rows_of_another_version_are_kept_as_read() {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["configurations"] = json!([{"id": "long"}]);
        let mut a: Assembly = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
        a.validate().unwrap();
        // They are not this version's to change: adding a configuration is refused.
        let refused = a.add_configuration("Open").unwrap_err();
        assert!(refused.0.contains("another version"), "{}", refused.0);
        assert_eq!(serde_json::to_value(&a).unwrap(), v, "the rows stay as read");
    }

    #[test]
    fn reserved_lists_are_kept() {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["mates"] = json!([{"kind": "coincident", "future": true}]);
        v["display_states"] = json!([{"id": "long"}]);
        let a: Assembly = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&a).unwrap(), v);
    }

    #[test]
    fn patterns_generate_members() {
        let lin = PatternRule::Linear {
            direction: [2.0, 0.0, 0.0],
            spacing: 5.0,
            count: 3,
            second: Some(Direction { direction: [0.0, 1.0, 0.0], spacing: 7.0, count: 2 }),
        };
        assert_eq!(lin.len(), 6);
        assert_eq!(lin.member(4, &Placement::IDENTITY).translation, DVec3::new(5.0, 7.0, 0.0));
        let circ = PatternRule::Circular { origin: [10.0, 0.0, 0.0], axis: [0.0, 0.0, 1.0], angle: 90.0, count: 4 };
        let p = circ.member(1, &Placement::IDENTITY).apply(DVec3::new(20.0, 0.0, 0.0));
        assert!((p - DVec3::new(10.0, 10.0, 0.0)).length() < 1e-9, "{p}");
        let a = sample();
        assert_eq!(a.direct_occurrences(), 4);
        let steps: Vec<_> = a.direct_steps().collect();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[3].0.to_string(), "2:3.3");
        assert_eq!(steps[3].1.translation, DVec3::new(70.0, 0.0, 0.0));
    }

    #[test]
    fn validation_catches_dangling_ids_and_bad_overrides() {
        let mut a = sample();
        a.components[0].source = SourceId(99);
        assert!(a.validate().unwrap_err().0.contains("source 99"));

        let mut a = sample();
        a.next_id = 2;
        assert!(a.validate().unwrap_err().0.contains("next_id"));

        let mut a = sample();
        a.override_mut(&"2".parse().unwrap()).hidden = Some(true);
        assert!(a.validate().unwrap_err().0.contains("change the component"));

        let mut a = sample();
        a.override_mut(&"2:3.3".parse().unwrap()).suppressed = Some(true);
        a.override_mut(&"2/7".parse().unwrap()).hidden = Some(true);
        a.validate().unwrap();
        a.override_mut(&"2:3.4".parse().unwrap()).suppressed = Some(true);
        assert!(a.validate().unwrap_err().0.contains("pattern member"));

        let mut a = sample();
        a.sources[0].document.kind = DocKind::Drawing;
        assert!(a.validate().is_err());

        let mut a = sample();
        a.patterns[0].rule = PatternRule::Linear { direction: [0.0; 3], spacing: 1.0, count: 2, second: None };
        assert!(a.validate().unwrap_err().0.contains("direction"));
    }

    #[test]
    fn colours_keep_their_appearances() {
        use soliddraft_materials::Srgb;
        let mut a = sample();
        let p: OccurrencePath = "2".parse().unwrap();
        let blue = Appearance::new("blue", "Blue", Srgb::new(30, 80, 200));
        a.set_colour(&p, Some(blue.clone()));
        a.validate().unwrap();
        assert_eq!(a.colour_at(&p, None), Some(&blue));
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(v["appearances"][0], json!({"path": "2", "appearance": "blue", "scope": "all"}));
        assert_eq!(v["snapshots"]["appearances"][0]["id"], "blue");
        assert_eq!(serde_json::from_value::<Assembly>(v).unwrap(), a);
        a.set_colour(&p, None);
        assert!(a.appearances.is_empty() && a.snapshots.is_empty(), "an unused copy goes");
        a.appearances.push(OccurrenceAppearance {
            path: p,
            appearance: AppearanceId("gone".into()),
            scope: ConfigScope::All,
        });
        assert!(a.validate().is_err());
    }

    #[test]
    fn empty_overrides_are_pruned() {
        let mut a = sample();
        let p: OccurrencePath = "2/5".parse().unwrap();
        a.override_mut(&p);
        assert!(a.override_at(&p).is_some());
        a.prune_overrides();
        assert!(a.override_at(&p).is_none());
    }
}
