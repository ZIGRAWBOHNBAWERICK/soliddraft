//! The occurrences a solve moves, wherever they sit in the tree.
//!
//! The root's mates name its own parts, or parts inside its sub-assemblies by path. What a
//! solve moves is a *mover*:
//!
//! - a part placed in the root or in a flexible sub-assembly;
//! - a rigid sub-assembly, whole. Its parts are tied to it ([`Ties`]) and its own mates are
//!   not read: they hold already, since nothing inside it moves;
//! - the frame of a flexible sub-assembly, when one of its mates reads that frame. The
//!   sub-assembly's own mates join the solve, each with the sub-assembly's path in front.
//!
//! A moved occurrence inside a sub-assembly is kept as an override in the root, so each
//! instance has its own pose and the sub-assembly's own file is never touched.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use crate::document::AssemblyDocument;
use crate::mates::given::Fraction;
use crate::mates::solver::{self, Body};
use crate::mates::{
    Alignment, Entity, FaceEndpoint, Mate, MateEntry, MateRefusal, RefusalCode, SlotConstraint, StoredSupport,
    WidthConstraint,
};
use crate::occurrence::{Flags, OccurrenceIndex, OccurrenceTable};
use crate::path::{ComponentId, OccurrencePath, Step};
use crate::placement::Placement;
use crate::schema::Assembly;
use crate::store::{DefinitionStore, Freshness};
use num_rational::BigRational;
use soliddraft_document::resolve::{Location, Resolution, Resolver};
use soliddraft_document::{ContentHash, DocKind, DocRef};
use soliddraft_model::Expression;

/// An assembly's truth over the structure it was flattened into: `truth` decides the
/// root's components and overrides, and each sub-assembly's own truth the rest.
pub(crate) struct Scope<'a> {
    pub truth: &'a Assembly,
    pub table: &'a OccurrenceTable,
    pub store: &'a DefinitionStore,
}

/// One face, plane, edge or vertex a mate reads.
#[derive(Clone)]
pub(crate) struct End {
    pub body: Body,
    /// The part, pinned where its containing assembly pins it.
    pub source: DocRef,
    /// The sub-assemblies on the way to it, outermost first: each holds the next one's
    /// reference, and the last holds `source`.
    pub chain: Vec<DocRef>,
    pub entity: Entity,
    /// The axis or point the mate stored for it.
    pub support: Option<StoredSupport>,
}

/// What a mate between faces, edges or vertices asks of what they support.
#[allow(clippy::large_enum_variant, reason = "a solve holds one per mate, read one by one")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Rule {
    /// The rule between what was picked itself: a round edge is its circle and a wall or ball
    /// its surface, not their centres. [`super::fit::as_picked`] turns it into a plain one.
    Picked(Box<Rule>),
    Mechanical {
        id: super::MateId,
        scope: OccurrencePath,
        mechanism: super::Mechanism,
        factor: [f64; 2],
        reverse: bool,
        offset: f64,
        angles: [f64; 2],
        reference: Option<Body>,
        frame: [Fraction; 3],
    },
    Angle {
        min: f64,
        max: f64,
        limit: bool,
    },
    /// Parallel by `sign`, and a distance apart when there is one. A Coincident is a
    /// distance of zero and says so, since it also puts axes and points on each other; a
    /// Parallel has none.
    Parallel {
        sign: i8,
        distance: Option<f64>,
        coincident: bool,
    },
    Perpendicular,
    /// The ends are the groove's two faces, then the tab's.
    Width {
        sign: i8,
        mode: solver::WidthMode,
    },
    /// Two axes on one line, a point on an axis, or two points on one. `sign` relates two
    /// axes' directions, and `lock` is `b`'s stored turn in `a`'s frame.
    Concentric {
        sign: Option<i8>,
        lock: Option<super::StoredTurn>,
    },
    /// A plane and a cylinder or sphere: `sign` relates the curved face's outward normal at
    /// the contact to the plane's.
    Tangent {
        sign: i8,
    },
    /// The ends are two axes, then two planes.
    Hinge {
        sign: i8,
        plane_sign: i8,
        limits: Option<[f64; 2]>,
    },
    /// The ends are the entity, its mirror image and the mirror plane. `sign` relates two
    /// planes' normals or two lines' directions.
    Symmetric {
        sign: Option<i8>,
    },
    /// `ratio[0]` times how far `b` lies along its direction, less (plus, when `reverse`)
    /// `ratio[1]` times how far `a` does, is `offset`. Each is measured from its reference
    /// part's origin, or from `frame`, the origin of the assembly holding the mate.
    Coupler {
        ratio: [Fraction; 2],
        reverse: bool,
        offset: Fraction,
        references: [Option<Body>; 2],
        frame: [Fraction; 3],
    },
    /// A distance anywhere from `min` to `max`, as a Distance reads its ends.
    Limit {
        sign: i8,
        min: f64,
        max: f64,
    },
    /// Two profiles centred on each other, their planes `distance` apart; `lock` holds two
    /// circles' turn.
    Profile {
        sign: i8,
        distance: f64,
        lock: Option<super::StoredTurn>,
    },
    /// The ends are the slot, then the pin.
    Slot {
        sign: i8,
        mode: solver::SlotMode,
        lock: Option<super::StoredTurn>,
    },
    /// The ends are the outline, then the point kept on it, then the direction that follows
    /// the path's tangent when `follow` has its sign, then the up direction when `up` has.
    Path {
        mode: solver::SlotMode,
        follow: Option<i8>,
        up: Option<i8>,
    },
    /// The ends are the cam's outline, then the follower; `outside` is the side it rides on.
    Cam {
        outside: bool,
    },
}

impl Rule {
    /// What it asks, without where a motion has got to or where the assembly holding it is.
    fn asked(&self) -> Rule {
        let mut rule = self.clone();
        match &mut rule {
            Rule::Mechanical { angles, frame, .. } => (*angles, *frame) = ([0.0; 2], Default::default()),
            Rule::Coupler { frame, .. } => *frame = Default::default(),
            _ => {}
        }
        rule
    }

    fn on_picked(self, picked: bool) -> Rule {
        if picked { Rule::Picked(Box::new(self)) } else { self }
    }
}

/// A mate, read from the assembly that holds it and placed in the root.
#[allow(clippy::large_enum_variant, reason = "a mate list is short and read one by one")]
#[derive(Clone)]
pub(crate) enum Gathered {
    /// `frame` is the flexible sub-assembly that holds the mate, whose frame moves too.
    Origin {
        mate: String,
        body: Body,
        axes: bool,
        at: Placement,
        frame: Option<Body>,
    },
    Between {
        mate: String,
        ends: Vec<End>,
        rule: Rule,
    },
    Lock {
        mate: String,
        a: Body,
        b: Body,
        relative: Placement,
    },
    /// Two parts of a mate that cannot be read now, kept as they were to each other when it
    /// last held.
    Held {
        mate: String,
        a: Body,
        b: Body,
        relative: Placement,
    },
}

impl Gathered {
    /// Whether it asks the same as `other` of the same faces at the same revisions, whatever
    /// the two are called and wherever their parts are.
    fn asks_as(&self, other: &Gathered) -> bool {
        let (Gathered::Between { ends: a, rule: p, .. }, Gathered::Between { ends: b, rule: q, .. }) = (self, other)
        else {
            return false;
        };
        let same = |(a, b): (&End, &End)| {
            let read = |e: &End| (e.source.id, e.source.pinned.clone(), e.source.configuration.clone());
            a.body == b.body && a.entity == b.entity && read(a) == read(b)
        };
        a.len() == b.len() && a.iter().zip(b).all(same) && p.asked() == q.asked()
    }

    /// The part occurrences it reads.
    pub(super) fn bodies(&self) -> Vec<&Body> {
        match self {
            Gathered::Origin { body, frame, .. } => std::iter::once(body).chain(frame).collect(),
            Gathered::Between { ends, rule, .. } => {
                let mut out: Vec<&Body> = ends.iter().map(|e| &e.body).collect();
                if let Rule::Mechanical { reference: Some(body), .. } = rule {
                    out.push(body);
                }
                if let Rule::Coupler { references, .. } = rule {
                    out.extend(references.iter().flatten());
                }
                out
            }
            Gathered::Lock { a, b, .. } | Gathered::Held { a, b, .. } => vec![a, b],
        }
    }

    pub(crate) fn name(&self) -> &str {
        match self {
            Gathered::Origin { mate, .. }
            | Gathered::Between { mate, .. }
            | Gathered::Lock { mate, .. }
            | Gathered::Held { mate, .. } => mate,
        }
    }
}

/// Whether two poses are one as far as a solve can place it.
fn together(a: &Placement, b: &Placement) -> bool {
    const BOUND: f64 = 1e-9;
    a.translation.distance(b.translation) <= BOUND * (1.0 + a.translation.length())
        && (a.rotation - b.rotation).length().min((a.rotation + b.rotation).length()) <= BOUND
}

/// Whose mates tell what held before a solve.
#[derive(Clone)]
pub(crate) enum HeldBy {
    /// This document's as they are, once asked for at its revision.
    This(Option<(ContentHash, Arc<Held>)>),
    /// The document this one is a candidate for.
    Other(Arc<Held>),
    /// That document's, which nothing has asked for yet.
    Unknown,
}

/// The mates of an assembly as it was accepted, and where they hold its parts. A mate whose
/// part cannot be read says nothing of where the parts must go, but as long as it asks the
/// same of the same faces it still holds where they are now to each other.
pub(crate) struct Held {
    mates: Vec<Gathered>,
    worlds: BTreeMap<Body, Placement>,
    left: Arc<Vec<Left>>,
    /// The parts of mates that are suppressed.
    out: BTreeSet<Body>,
}

/// What keeps the parts of a mate together, and where those of them start that come back.
pub(super) type Keeping = (Vec<Gathered>, Vec<(Body, Placement)>);

/// A mate that was left out when a part it ties was suppressed, and where it held its parts
/// then. That it holds with them so to each other stays true of those faces at those revisions,
/// so when the part is back and cannot be read, or its partner cannot, it goes back there.
#[derive(Clone)]
pub(crate) struct Left {
    mate: Gathered,
    worlds: BTreeMap<Body, Placement>,
}

impl Held {
    /// What this holds and `now` does not, beside what was left out before.
    fn left_out_of(self, now: &Held) -> Arc<Vec<Left>> {
        let gone = |m: &Gathered| matches!(m, Gathered::Between { .. }) && !now.mates.iter().any(|n| n.asks_as(m));
        let (worlds, left) = (self.worlds, self.left);
        let mut new: Vec<Left> = Vec::new();
        for mate in self.mates.into_iter().filter(gone) {
            let worlds = mate.bodies().into_iter().filter_map(|b| Some((b.clone(), *worlds.get(b)?))).collect();
            new.push(Left { mate, worlds });
        }
        if new.is_empty() {
            return left;
        }
        new.extend(left.iter().cloned());
        // The last place a mate held is the one to go back to.
        let mut out: Vec<Left> = Vec::new();
        for l in new {
            if !out.iter().any(|o| o.mate.asks_as(&l.mate)) {
                out.push(l);
            }
        }
        Arc::new(out)
    }

    /// What keeps the parts of `mate` together as they are here; `None` when it asks something
    /// new, or, with `same`, when they are not so to each other `now`. A part that was suppressed
    /// goes back to where the mate had it from the others.
    pub(super) fn keeping(&self, mate: &Gathered, now: &BTreeMap<Body, Placement>, same: bool) -> Option<Keeping> {
        let known = self.mates.iter().any(|m| m.asks_as(mate));
        let held = match known {
            true => &self.worlds,
            false => &self.left.iter().find(|l| l.mate.asks_as(mate))?.worlds,
        };
        let mut bodies = mate.bodies();
        // Those that stayed come first: the others are placed from them.
        bodies.sort_by_key(|b| (self.out.contains(*b), *b));
        bodies.dedup();
        let (first, rest) = bodies.split_first()?;
        let between =
            |worlds: &BTreeMap<Body, Placement>, b: &Body| Some(worlds.get(*first)?.inverse().compose(worlds.get(b)?));
        let keep = |b: &&Body| {
            let relative = between(held, b)?;
            if known && same && !together(&between(now, b)?, &relative) {
                return None;
            }
            Some(Gathered::Held { mate: mate.name().to_owned(), a: (*first).clone(), b: (*b).clone(), relative })
        };
        let kept = rest.iter().map(keep).collect::<Option<Vec<Gathered>>>()?;
        let back = rest.iter().filter(|b| !known && self.out.contains(**b));
        let starts = back.map(|b| Some(((*b).clone(), now.get(*first)?.compose(&between(held, b)?))));
        Some((kept, starts.collect::<Option<_>>()?))
    }
}

/// The signed distance along the first plane's normal, of one measured to the other side when
/// `flipped`.
fn to_side(distance: f64, flipped: bool) -> f64 {
    if flipped && distance != 0.0 { -distance } else { distance }
}

fn sign(alignment: &Alignment) -> i8 {
    alignment.sign()
}

/// The parts that move with a rigid sub-assembly: each one's mover, and where the part sits
/// in the mover's frame. A part that moves on its own is not listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Ties(pub BTreeMap<Body, (Body, Placement)>);

impl Ties {
    /// What moves when `body` does.
    pub fn mover<'a>(&'a self, body: &'a Body) -> &'a Body {
        self.0.get(body).map_or(body, |(mover, _)| mover)
    }

    /// Puts every tied part where its mover in `poses` carries it.
    pub fn spread(&self, poses: &mut BTreeMap<Body, Placement>) {
        for (part, (mover, relative)) in &self.0 {
            if let Some(at) = poses.get(mover) {
                let at = at.compose(relative);
                poses.insert(part.clone(), at);
            }
        }
    }
}

/// What a solve works on.
pub(crate) struct Problem {
    /// The mated movers at their placements in the root's frame.
    pub bodies: BTreeMap<Body, Placement>,
    /// The mated parts inside rigid sub-assemblies.
    pub ties: Ties,
    /// Those of `bodies` that are flexible sub-assemblies' frames.
    pub frames: BTreeSet<Body>,
    pub mates: Vec<Gathered>,
    /// What holds the fixed ones among `bodies`, solved beside the mates.
    pub holds: Vec<Gathered>,
    /// Every mover that is not suppressed, frames left out: what has freedoms to count.
    /// A fixed one that no mate reads has none and is not counted.
    pub movers: usize,
}

fn invalid(message: String) -> MateRefusal {
    MateRefusal::invalid(message)
}

/// The origin of the assembly that holds `mate`, as the solver reads it.
fn origin_of(mate: &str, frame: Option<Placement>) -> Result<[Fraction; 3], MateRefusal> {
    let origin = frame.and_then(|f| {
        let [x, y, z] = f.translation.to_array().map(solver::exact);
        Some([x?, y?, z?].map(Fraction::from))
    });
    origin.ok_or_else(|| invalid(format!("{mate}: the assembly that holds it has no place here")))
}

/// Where a Slot puts its pin, or a Path its point, as the solver reads it.
fn slot_mode(
    constraint: &SlotConstraint,
    name: &str,
    length: &impl Fn(&Expression) -> Result<f64, MateRefusal>,
) -> Result<solver::SlotMode, MateRefusal> {
    let exact = |v: f64, what: &str| solver::exact(v).ok_or_else(|| invalid(format!("{name}: {what} is not finite")));
    let hundred = BigRational::from_integer(100.into());
    Ok(match constraint {
        SlotConstraint::Free => solver::SlotMode::Free,
        SlotConstraint::Center => solver::SlotMode::Centre,
        SlotConstraint::Distance { distance, flipped } => {
            solver::SlotMode::Distance { distance: exact(length(distance)?, "the distance")?.into(), flipped: *flipped }
        }
        SlotConstraint::Percent { percent, flipped } => solver::SlotMode::Share {
            fraction: (exact(*percent, "the percentage")? / hundred).into(),
            flipped: *flipped,
        },
    })
}

impl<'a> Scope<'a> {
    pub fn new(truth: &'a Assembly, table: &'a OccurrenceTable, store: &'a DefinitionStore) -> Scope<'a> {
        Scope { truth, table, store }
    }

    /// The truth of the assembly the first `depth` steps of `path` lead to: the root's for
    /// none, otherwise the sub-assembly's own. What is inside a suppressed sub-assembly may
    /// have no row; its structure is read all the same, so it is found through its file.
    pub(crate) fn assembly_at(&self, path: &OccurrencePath, depth: usize) -> Option<&'a Assembly> {
        if depth == 0 {
            return Some(self.truth);
        }
        let definition = match self.table.find(&OccurrencePath(path.steps()[..depth].to_vec())) {
            Some(row) => self.table.definition(row),
            None => {
                let holder = self.assembly_at(path, depth - 1)?;
                let placed = holder.component(path.steps()[depth - 1].component)?;
                self.store.find(&crate::document::key_of(&holder.source(placed.source)?.document)?)?
            }
        };
        self.store.get(definition).assembly.as_deref()
    }

    /// Where the occurrence at `path` sits in its containing assembly, as that assembly
    /// and those inside the root have it: the root's own overrides are left out.
    pub fn base(&self, path: &OccurrencePath) -> Option<Placement> {
        let steps = path.steps();
        let (last, depth) = (steps.last()?, steps.len() - 1);
        // An outer assembly's override wins over an inner one's.
        for k in 1..depth {
            let rest = OccurrencePath(steps[k..].to_vec());
            if let Some(p) = self.assembly_at(path, k)?.override_at(&rest).and_then(|o| o.placement) {
                return Some(p);
            }
        }
        let holder = self.assembly_at(path, depth)?;
        let seed = holder.component(last.component)?.placement;
        match last.member {
            None => Some(seed),
            Some((pattern, index)) => Some(holder.member_placement(holder.pattern(pattern)?, index).compose(&seed)),
        }
    }

    /// Where the occurrence at `path` sits in its containing assembly, the root's
    /// overrides included.
    pub fn local(&self, path: &OccurrencePath) -> Option<Placement> {
        match path.steps() {
            [] => Some(Placement::IDENTITY),
            [step] if step.member.is_none() => self.truth.component(step.component).map(|c| c.placement),
            _ => match self.truth.override_at(path).and_then(|o| o.placement) {
                Some(p) => Some(p),
                None => self.base(path),
            },
        }
    }

    /// Whether the component at `path` is fixed in the assembly that holds it. A pattern's
    /// copy is as its seed.
    pub fn fixed(&self, path: &OccurrencePath) -> bool {
        let steps = path.steps();
        let Some(last) = steps.last() else { return false };
        let holder = self.assembly_at(path, steps.len() - 1);
        holder.and_then(|a| a.component(last.component)).is_some_and(|c| c.fixed)
    }

    /// The label the tree shows for the occurrence in row `i`.
    pub(crate) fn label(&self, i: OccurrenceIndex) -> String {
        if i == OccurrenceIndex::ROOT {
            return self.truth.name.clone();
        }
        let step = self.table.step(i);
        let def = self.store.get(self.table.definition(i));
        let named = if self.table.parent(i) == Some(OccurrenceIndex::ROOT) {
            self.truth.component(step.component).and_then(|c| c.name.clone())
        } else {
            let parent = self.table.parent(i).map(|p| self.table.definition(p));
            parent
                .and_then(|p| self.store.get(p).assembly.clone())
                .and_then(|a| a.component(step.component).and_then(|c| c.name.clone()))
        };
        let base = named.unwrap_or_else(|| format!("{}<{}>", def.label, self.number(i)));
        match step.member {
            None => base,
            Some((_, index)) => format!("{base} #{index}"),
        }
    }

    /// [`AssemblyDocument::listed_labels`], which says what it is.
    pub(crate) fn listed_labels(&self) -> Vec<String> {
        let rows = (0..self.table.len() as u32).map(OccurrenceIndex);
        let own: Vec<String> = rows.clone().map(|i| self.label(i)).collect();
        let mut times: HashMap<&str, usize> = HashMap::new();
        for i in rows.clone().filter(|i| !self.table.flags(*i).has(Flags::REMOVED)) {
            *times.entry(&own[i.0 as usize]).or_default() += 1;
        }
        rows.map(|i| {
            let mut chain = vec![own[i.0 as usize].as_str()];
            if times.get(chain[0]).is_some_and(|n| *n > 1) {
                let mut at = i;
                while let Some(parent) = self.table.parent(at).filter(|p| *p != OccurrenceIndex::ROOT) {
                    chain.insert(0, &own[parent.0 as usize]);
                    at = parent;
                }
            }
            chain.join(" / ")
        })
        .collect()
    }

    /// The listed label of row `i`. Nothing holds one of the assembly's own components, so its
    /// name stands as it is, and only a part further down asks for the others.
    pub(crate) fn listed_label(&self, i: OccurrenceIndex) -> String {
        if self.table.parent(i).is_none_or(|parent| parent == OccurrenceIndex::ROOT) {
            return self.label(i);
        }
        self.listed_labels().swap_remove(i.0 as usize)
    }

    /// The occurrence's number among the components of its name in the assembly holding it.
    pub(crate) fn number(&self, i: OccurrenceIndex) -> u32 {
        let holder = |parent: OccurrenceIndex| match parent {
            OccurrenceIndex::ROOT => Some(self.truth),
            _ => self.store.get(self.table.definition(parent)).assembly.as_deref(),
        };
        let kept = |parent, component: ComponentId| holder(parent)?.component(component)?.number;
        self.table.number(i, |d| &self.store.get(d).label, kept)
    }

    /// What messages call the occurrence at `path`.
    pub(crate) fn name_of(&self, path: &OccurrencePath) -> String {
        self.table.find(path).map_or_else(|| path.to_string(), |row| self.listed_label(row))
    }

    /// Whether the sub-assembly occurrence at `path` is flexible: what the root says of it,
    /// else what the next assembly down does, else what the assembly placing it does. A
    /// pattern member is a rigid copy.
    pub fn flexible(&self, path: &OccurrencePath) -> bool {
        let steps = path.steps();
        let Some(last) = steps.last() else { return true };
        if steps.iter().any(|s| s.member.is_some()) {
            return false;
        }
        for k in 0..steps.len() - 1 {
            let rest = OccurrencePath(steps[k..].to_vec());
            if let Some(on) = self.assembly_at(path, k).and_then(|a| a.override_at(&rest)).and_then(|o| o.flexible) {
                return on;
            }
        }
        self.assembly_at(path, steps.len() - 1).and_then(|a| a.component(last.component)).is_some_and(|c| !c.rigid)
    }

    /// The occurrence that moves when the one at `path` does: the outermost rigid
    /// sub-assembly it is in, or itself.
    pub fn mover(&self, path: &OccurrencePath) -> OccurrencePath {
        let steps = path.steps();
        (1..steps.len())
            .map(|k| OccurrencePath(steps[..k].to_vec()))
            .find(|prefix| !self.flexible(prefix))
            .unwrap_or_else(|| path.clone())
    }

    /// Where the occurrence at `path` sits in the frame of `above`, which holds it.
    pub fn relative(&self, above: &OccurrencePath, path: &OccurrencePath) -> Option<Placement> {
        let steps = path.steps();
        let mut at = Placement::IDENTITY;
        for k in above.steps().len() + 1..=steps.len() {
            at = at.compose(&self.local(&OccurrencePath(steps[..k].to_vec()))?);
        }
        Some(at)
    }

    /// The placement of `mover` that puts `held`, a part it carries, at `target`, each in the
    /// frame of the assembly that holds it.
    pub fn carrying(&self, held: &OccurrencePath, mover: &OccurrencePath, target: &Placement) -> Option<Placement> {
        let at = self.frame(held)?.compose(target).compose(&self.relative(mover, held)?.inverse());
        Some(self.frame(mover)?.inverse().compose(&at))
    }

    /// How far the joints of the coupling `id` of the assembly at `path` have turned, when an assembly
    /// around that one keeps it.
    pub(super) fn turns_kept(&self, path: &OccurrencePath, id: super::MateId) -> Option<[f64; 2]> {
        for depth in 0..path.steps().len() {
            let rest = OccurrencePath(path.steps()[depth..].to_vec());
            if let Some(angles) = self
                .assembly_at(path, depth)
                .and_then(|a| a.override_at(&rest))
                .and_then(|o| o.mechanical_angles.get(&id))
            {
                return Some(*angles);
            }
        }
        None
    }

    /// The frame of the assembly that holds the occurrence at `path`, in the root's.
    pub fn frame(&self, path: &OccurrencePath) -> Option<Placement> {
        let steps = path.steps();
        let mut at = Placement::IDENTITY;
        for k in 1..steps.len() {
            at = at.compose(&self.local(&OccurrencePath(steps[..k].to_vec()))?);
        }
        Some(at)
    }

    /// The occurrence at `path` in the root's frame.
    pub fn world(&self, path: &OccurrencePath) -> Option<Placement> {
        Some(self.frame(path)?.compose(&self.local(path)?))
    }

    /// The references of the sub-assemblies on the way to `path`, outermost first.
    pub(crate) fn chain(&self, path: &OccurrencePath) -> Vec<DocRef> {
        let steps = path.steps();
        (1..steps.len())
            .filter_map(|k| {
                let outer = self.assembly_at(path, k - 1)?;
                let c = outer.component(steps[k - 1].component)?;
                Some(outer.source(c.source)?.document.clone())
            })
            .collect()
    }

    /// The reference of the part a mate reads at `path`, as the occurrence shows it.
    pub fn part_source(&self, path: &OccurrencePath) -> Result<DocRef, MateRefusal> {
        if path.steps().iter().any(|s| s.member.is_some()) {
            return Err(invalid(format!("mates reach components, not pattern members: {path}")));
        }
        self.part_shown(path)
    }

    /// The reference of the part at `path`, a pattern's copy too, as that very occurrence
    /// shows it, its cuts included: what reads an occurrence's geometry builds from.
    pub(crate) fn part_shown(&self, path: &OccurrencePath) -> Result<DocRef, MateRefusal> {
        Ok(self.shown(path, self.part_file(path)?))
    }

    /// The reference of the part placed at `path`, as the assembly holding it has it: the
    /// file, for what is decided about the part rather than this occurrence of it.
    pub(crate) fn part_file(&self, path: &OccurrencePath) -> Result<DocRef, MateRefusal> {
        let steps = path.steps();
        let last = steps.last().ok_or_else(|| invalid("the assembly itself is not a part".into()))?;
        let holder = self
            .assembly_at(path, steps.len() - 1)
            .ok_or_else(|| invalid(format!("the assembly holding {path} is not loaded")))?;
        let c = holder.component(last.component).ok_or_else(|| invalid(format!("no occurrence at {path}")))?;
        let source = holder.source(c.source).ok_or_else(|| invalid(format!("occurrence {path} has no source")))?;
        if source.document.kind != DocKind::Part {
            return Err(invalid(format!("{path} is a subassembly; name one of the parts inside it by its path")));
        }
        Ok(source.document.clone())
    }

    /// `reference` as the occurrence at `path` shows its part. A part the assembly cuts
    /// is a revision of its own, so that everything which builds the part from a
    /// reference builds it cut ([`crate::cuts`]).
    pub(crate) fn shown(&self, path: &OccurrencePath, mut reference: DocRef) -> DocRef {
        let cut = self.table.find(path).and_then(|row| self.store.get(self.table.definition(row)).key.cut.as_ref());
        if let Some(cut) = cut {
            reference.pinned = crate::cuts::shape::shown_revision(&reference.pinned, cut);
        }
        reference
    }

    /// Whether a part `mate` ties, in the assembly at `prefix`, is suppressed.
    pub(crate) fn left_out(&self, prefix: &OccurrencePath, mate: &Mate) -> bool {
        let suppressed = |path: &OccurrencePath| {
            let found = self.table.find(&under(prefix, path));
            found.is_some_and(|row| self.table.flags(row).has(Flags::SUPPRESSED))
        };
        match mate {
            Mate::Origin { component, .. } => suppressed(&OccurrencePath::root().child(Step::component(*component))),
            _ => mate.ends().iter().any(|e| suppressed(e.path)),
        }
    }

    /// Every assembly whose mates the root solves: the root, then each flexible
    /// sub-assembly that is not suppressed and is in no rigid one, with its path; how
    /// many occurrences move on their own: parts and rigid sub-assemblies, but not pattern
    /// members, which follow their seeds; and which of those are fixed, not among the count.
    /// With `rigid`, what is inside rigid sub-assemblies too.
    fn structure(&self, rigid: bool) -> (Vec<(OccurrencePath, &'a Assembly)>, usize, Vec<OccurrencePath>) {
        let mut holders = vec![(OccurrencePath::root(), self.truth)];
        let mut movers = 0;
        let mut fixed = Vec::new();
        let mut stack = vec![OccurrenceIndex::ROOT];
        while let Some(row) = stack.pop() {
            for child in self.table.children(row) {
                let f = self.table.flags(child);
                if f.has(Flags::SUPPRESSED) || f.has(Flags::REMOVED) || self.table.step(child).member.is_some() {
                    continue;
                }
                let own = f.has(Flags::ASSEMBLY).then(|| {
                    (self.table.path(child), self.store.get(self.table.definition(child)).assembly.as_deref())
                });
                match own {
                    Some((path, Some(a))) if rigid || self.flexible(&path) => {
                        holders.push((path, a));
                        stack.push(child);
                    }
                    _ => {
                        let path = self.table.path(child);
                        if self.fixed(&path) {
                            fixed.push(path);
                        } else {
                            movers += 1;
                        }
                    }
                }
            }
        }
        holders.sort_by(|a, b| a.0.cmp(&b.0));
        (holders, movers, fixed)
    }
}

/// A moved part as its root keeps it: where it now sits in the assembly that holds it,
/// and where that assembly itself places it.
pub(crate) struct Kept {
    pub path: Body,
    pub local: Placement,
    pub base: Option<Placement>,
}

/// How far a placement may stray by rounding and still be the one it was, in millimetres
/// and in a unit quaternion's parts.
const SAME: f64 = 1e-12;

pub(crate) fn same(a: &Placement, b: &Placement) -> bool {
    a == b
        || (a.translation.distance(b.translation) <= SAME * (1.0 + a.translation.length())
            && (a.rotation.dot(b.rotation).abs() - 1.0).abs() <= SAME
            && (a.rotation - b.rotation).length().min((a.rotation + b.rotation).length()) <= SAME)
}

/// Where each mover a solve placed now sits in the assembly that holds it, for those that
/// changed. `placed` holds the movers' poses in the root's frame. A flexible sub-assembly's
/// frame may move too, so frames are taken from the outside in: a part inside one keeps
/// its place in it when both moved together.
pub(crate) fn locals(scope: &Scope, placed: &BTreeMap<Body, Placement>) -> Vec<Kept> {
    let mut moved: BTreeMap<Body, Placement> = BTreeMap::new();
    let mut out = Vec::new();
    // A path sorts before every path under it, so a frame is settled before what it holds.
    for (path, world) in placed {
        let steps = path.steps();
        let mut frame = Placement::IDENTITY;
        for k in 1..steps.len() {
            let above = OccurrencePath(steps[..k].to_vec());
            let Some(local) = moved.get(&above).copied().or_else(|| scope.local(&above)) else { continue };
            frame = frame.compose(&local);
        }
        let Some(before) = scope.local(path) else { continue };
        // A fixed one stays exactly where it is in the assembly that holds it, whatever a
        // solve rounds.
        if scope.fixed(path) || frame.compose(&before) == *world {
            continue;
        }
        let local = frame.inverse().compose(world);
        if steps.len() > 1 && same(&local, &before) {
            continue;
        }
        let base = scope.base(path);
        // Back where its own file has it: no override, not one that repeats it to rounding.
        let local = base.filter(|b| steps.len() > 1 && same(&local, b)).unwrap_or(local);
        moved.insert(path.clone(), local);
        out.push(Kept { path: path.clone(), local, base });
    }
    out
}

/// Writes moved parts into the root's truth: on the component for its own parts, and as
/// an override for a part inside a sub-assembly. An override that would only repeat the
/// sub-assembly's own placement is dropped.
pub(crate) fn keep(truth: &mut Assembly, kept: Vec<Kept>) {
    for k in kept {
        match k.path.steps() {
            [step] => {
                if let Some(c) = truth.component_mut(step.component) {
                    c.placement = k.local;
                }
            }
            _ => truth.override_mut(&k.path).placement = (k.base != Some(k.local)).then_some(k.local),
        }
    }
    truth.prune_overrides();
}

/// `path` under `prefix`.
fn under(prefix: &OccurrencePath, path: &OccurrencePath) -> OccurrencePath {
    OccurrencePath([prefix.steps(), path.steps()].concat())
}

/// A mate's name as the root reports it: a sub-assembly's mates say where they are.
fn label(prefix: &OccurrencePath, name: &str) -> String {
    if prefix.is_root() { name.to_owned() } else { format!("{name} ({prefix})") }
}

impl AssemblyDocument {
    /// Assemblies whose mates apply, keyed by the path of each assembly occurrence.
    pub fn mate_holders(&self) -> Vec<(OccurrencePath, &Assembly)> {
        Scope::new(self.assembly(), self.table(), self.store()).structure(false).0
    }

    /// The occurrence that moves when the one at `path` does: the outermost rigid
    /// sub-assembly it is in, or itself.
    pub fn mover(&self, path: &OccurrencePath) -> OccurrencePath {
        Scope::new(self.assembly(), self.table(), self.store()).mover(path)
    }

    /// Whether the sub-assembly occurrence at `path` is flexible. A part never is.
    pub fn is_flexible(&self, path: &OccurrencePath) -> bool {
        !path.is_root() && Scope::new(self.assembly(), self.table(), self.store()).flexible(path)
    }

    /// The face `e` names, on the part at `body`, as a solve reads it.
    pub(crate) fn end_of(&self, scope: &Scope, body: Body, e: &FaceEndpoint, mate: &str) -> Result<End, MateRefusal> {
        let named = |r: MateRefusal| MateRefusal { mates: vec![mate.to_owned()], ..r };
        let source = scope.part_source(&body).map_err(named)?;
        if source.id != Some(e.document) {
            return Err(named(invalid(format!("{mate}: {body} places another document"))));
        }
        Ok(End { chain: scope.chain(&body), body, source, entity: e.entity.clone(), support: e.support.clone() })
    }

    /// Reads every mate `scope` holds, with its faces and the placements it starts from.
    /// Proves nothing and opens no file.
    pub(crate) fn gather(&self, scope: &Scope) -> Result<Problem, MateRefusal> {
        self.gather_in(scope, false, None)
    }

    /// The same of the mates called `names` alone.
    pub(super) fn gather_named(&self, scope: &Scope, names: &BTreeSet<String>) -> Result<Problem, MateRefusal> {
        self.gather_in(scope, false, Some(names))
    }

    /// The accepted assembly's mates, those inside its rigid sub-assemblies too, and where they
    /// hold its parts.
    pub(crate) fn held_now(&self) -> Held {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let read = self.gather_in(&scope, true, None).or_else(|_| self.gather(&scope));
        let left = self.left_mates.clone();
        let mut out = BTreeSet::new();
        for (prefix, holder) in scope.structure(true).0 {
            for mate in holder.known_mates().filter(|m| scope.left_out(&prefix, m)) {
                let ends = mate.ends().into_iter().map(|e| under(&prefix, e.path));
                out.extend(ends.filter(|path| {
                    self.table.find(path).is_none_or(|row| self.table.flags(row).has(Flags::SUPPRESSED))
                }));
            }
        }
        let Ok(problem) = read else { return Held { mates: Vec::new(), worlds: BTreeMap::new(), left, out } };
        let mut worlds = problem.bodies;
        problem.ties.spread(&mut worlds);
        Held { mates: problem.mates, worlds, left, out }
    }

    /// Runs `work`, which may suppress parts, and remembers the mates that leave with them.
    pub(crate) fn remembering_mates<T, E>(&mut self, work: impl FnOnce(&mut Self) -> Result<T, E>) -> Result<T, E> {
        let before = (!self.assembly.mates.is_empty() || self.mate_holders().len() > 1).then(|| self.held_now());
        let out = work(self)?;
        if let Some(before) = before {
            self.left_mates = before.left_out_of(&self.held_now());
        }
        Ok(out)
    }

    fn gather_in(&self, scope: &Scope, rigid: bool, only: Option<&BTreeSet<String>>) -> Result<Problem, MateRefusal> {
        let mut bodies = BTreeMap::new();
        let mut ties = Ties::default();
        let mut frames = BTreeSet::new();
        let mut mates = Vec::new();
        let (holders, mut movers, fixed) = scope.structure(rigid);
        for (prefix, holder) in holders {
            // The holder's own frame, which its mates may read: it moves when the holder is
            // a flexible sub-assembly.
            let own = (!prefix.is_root()).then(|| prefix.clone());
            if let Some(future) = holder.mates.iter().find(|m| m.known().is_none()) {
                return Err(MateRefusal::new(
                    RefusalCode::UnknownMate,
                    format!("this version cannot solve the mate {}", serde_json::to_string(future).unwrap_or_default()),
                ));
            }
            // A mate that lost its face to a replaced part holds nothing until it is fixed,
            // and one on a suppressed part nothing while the part is left out.
            let found = |m: &&Mate| !holder.unresolved_mates.contains(&m.id()) && !scope.left_out(&prefix, m);
            for mate in holder.mates.iter().filter_map(MateEntry::known).filter(found) {
                let name = label(&prefix, mate.name());
                if only.is_some_and(|names| !names.contains(&name)) {
                    continue;
                }
                let mut place = |body: &Body| {
                    let missing = || invalid(format!("{name}: no occurrence at {body}"));
                    let mover = scope.mover(body);
                    if !bodies.contains_key(&mover) {
                        bodies.insert(mover.clone(), scope.world(&mover).ok_or_else(missing)?);
                    }
                    if mover != *body && !ties.0.contains_key(body) {
                        let relative = scope.relative(&mover, body).ok_or_else(missing)?;
                        ties.0.insert(body.clone(), (mover, relative));
                    }
                    Ok::<_, MateRefusal>(())
                };
                match mate {
                    Mate::Origin { component, align_axes, .. } => {
                        let body = prefix.child(Step::component(*component));
                        place(&body)?;
                        let at = scope.frame(&body).ok_or_else(|| invalid(format!("{name}: no frame for {body}")))?;
                        if let Some(own) = &own {
                            place(own)?;
                            frames.insert(own.clone());
                        }
                        mates.push(Gathered::Origin { mate: name, body, axes: *align_axes, at, frame: own.clone() });
                    }
                    Mate::Lock { a, b, relative, .. } => {
                        let (ba, bb) = (under(&prefix, &a.path), under(&prefix, &b.path));
                        for (body, document) in [(&ba, a.document), (&bb, b.document)] {
                            place(body)?;
                            let source =
                                scope.part_source(body).map_err(|r| MateRefusal { mates: vec![name.clone()], ..r })?;
                            if source.id != Some(document) {
                                return Err(MateRefusal {
                                    mates: vec![name.clone()],
                                    ..invalid(format!("{name}: {body} places another document"))
                                });
                            }
                        }
                        mates.push(Gathered::Lock { mate: name, a: ba, b: bb, relative: *relative });
                    }
                    _ => {
                        let length = |e: &Expression| {
                            holder.values.length(e).map_err(|e| super::command::value_refusal(&name, e))
                        };
                        let rule = match mate {
                            Mate::Mechanical {
                                id,
                                mechanism,
                                joints,
                                ends,
                                reference,
                                factor,
                                reverse,
                                offset,
                                angles,
                                ..
                            } => {
                                let angles = scope.turns_kept(&prefix, *id).unwrap_or(*angles);
                                let (count, end_count) = match mechanism {
                                    super::Mechanism::Gear => (2, 4),
                                    super::Mechanism::RackAndPinion => (1, 3),
                                    super::Mechanism::Screw => (1, 2),
                                    super::Mechanism::UniversalJoint => (0, 2),
                                };
                                if joints.len() != count
                                    || ends.len() != end_count
                                    || !factor.iter().all(|v| v.is_finite() && *v > 0.0)
                                    || !offset.is_finite()
                                    || !angles.iter().all(|v| v.is_finite())
                                {
                                    return Err(invalid(format!("{name}: invalid mechanical coordinates")));
                                }
                                for (i, id) in joints.iter().enumerate() {
                                    let axes = super::mechanical::joint(holder, *id)
                                        .map_err(|r| MateRefusal { mates: vec![name.clone()], ..r })?;
                                    if axes.iter().zip(&ends[i * 2..i * 2 + 2]).any(|(a, b)| {
                                        a.path != b.path || a.entity != b.entity || a.document != b.document
                                    }) {
                                        return Err(invalid(format!("{name}: source joint endpoints changed")));
                                    }
                                }
                                if let Some(r) = reference {
                                    let body = under(&prefix, &r.path);
                                    let source = scope.part_source(&body)?;
                                    if source.id != Some(r.document) {
                                        return Err(invalid(format!("{name}: rack reference places another document")));
                                    }
                                }
                                let reference = reference.as_ref().map(|r| under(&prefix, &r.path));
                                let framed = *mechanism == super::Mechanism::RackAndPinion && reference.is_none();
                                let reference = reference.or_else(|| own.clone().filter(|_| framed));
                                if let Some(body) = &reference {
                                    place(body)?;
                                    if framed {
                                        frames.insert(body.clone());
                                    }
                                }
                                let frame = origin_of(&name, scope.world(&prefix))?;
                                Rule::Mechanical {
                                    id: *id,
                                    scope: prefix.clone(),
                                    mechanism: *mechanism,
                                    factor: *factor,
                                    reverse: *reverse,
                                    offset: *offset,
                                    angles,
                                    reference,
                                    frame,
                                }
                            }
                            Mate::Distance { alignment, distance, flipped, picked, .. } => Rule::Parallel {
                                sign: sign(alignment),
                                distance: Some(to_side(length(distance)?, *flipped)),
                                coincident: false,
                            }
                            .on_picked(*picked),
                            Mate::Coincident { alignment, picked, .. } => {
                                Rule::Parallel { sign: sign(alignment), distance: Some(0.0), coincident: true }
                                    .on_picked(*picked)
                            }
                            Mate::Parallel { alignment, .. } => {
                                Rule::Parallel { sign: sign(alignment), distance: None, coincident: false }
                            }
                            Mate::Angle { degrees, .. } => Rule::Angle { min: *degrees, max: *degrees, limit: false },
                            Mate::LimitAngle { min_degrees, max_degrees, .. } => {
                                Rule::Angle { min: *min_degrees, max: *max_degrees, limit: true }
                            }
                            Mate::Perpendicular { .. } => Rule::Perpendicular,
                            Mate::Width { alignment, constraint, .. } => {
                                let mode = match constraint {
                                    WidthConstraint::Free => solver::WidthMode::Free,
                                    WidthConstraint::Centered => solver::WidthMode::Centered,
                                    WidthConstraint::Dimension { distance, flipped } => {
                                        solver::WidthMode::Gap { distance: length(distance)?, flipped: *flipped }
                                    }
                                    WidthConstraint::Percent { percent, flipped } => {
                                        let hundred = num_rational::BigRational::from_integer(100.into());
                                        let fraction = solver::exact(*percent)
                                            .map(|p| Fraction::from(p / hundred))
                                            .ok_or_else(|| invalid(format!("{name}: the percentage is not finite")))?;
                                        solver::WidthMode::Share { fraction, flipped: *flipped }
                                    }
                                };
                                Rule::Width { sign: sign(alignment), mode }
                            }
                            Mate::Concentric { alignment, lock_rotation, .. } => {
                                Rule::Concentric { sign: alignment.as_ref().map(sign), lock: *lock_rotation }
                            }
                            Mate::Tangent { alignment, .. } => Rule::Tangent { sign: sign(alignment) },
                            Mate::Hinge { alignment, plane_alignment, angle_limits, .. } => Rule::Hinge {
                                sign: sign(alignment),
                                plane_sign: sign(plane_alignment),
                                limits: *angle_limits,
                            },
                            Mate::Symmetric { alignment, .. } => Rule::Symmetric { sign: alignment.as_ref().map(sign) },
                            Mate::LinearCoupler { a, reference_a, reference_b, ratio, reverse, offset, .. } => {
                                let exact = |v: f64| {
                                    solver::exact(v)
                                        .filter(|r| *r > BigRational::from_integer(0.into()))
                                        .ok_or_else(|| invalid(format!("{name}: a ratio is a positive number")))
                                };
                                let offset = parse_rational(offset)
                                    .ok_or_else(|| invalid(format!("{name}: the offset {offset} is not a rational")))?;
                                let mut references = [None, None];
                                for (slot, reference) in references.iter_mut().zip([reference_a, reference_b]) {
                                    if let Some(r) = reference {
                                        let body = under(&prefix, &r.path);
                                        place(&body)?;
                                        let source = scope
                                            .part_source(&body)
                                            .map_err(|e| MateRefusal { mates: vec![name.clone()], ..e })?;
                                        if source.id != Some(r.document) {
                                            return Err(MateRefusal {
                                                mates: vec![name.clone()],
                                                ..invalid(format!("{name}: {body} places another document"))
                                            });
                                        }
                                        *slot = Some(body);
                                    } else if let Some(own) = &own {
                                        place(own)?;
                                        frames.insert(own.clone());
                                        *slot = Some(own.clone());
                                    }
                                }
                                let at = under(&prefix, &a.path);
                                let frame = origin_of(&name, scope.frame(&at))?;
                                Rule::Coupler {
                                    ratio: [exact(ratio[0])?.into(), exact(ratio[1])?.into()],
                                    reverse: *reverse,
                                    offset: offset.into(),
                                    references,
                                    frame,
                                }
                            }
                            Mate::LimitDistance { alignment, min, max, flipped, picked, .. } => {
                                let (near, far) = (length(min)?, length(max)?);
                                let (min, max) = if *flipped { (far, near) } else { (near, far) };
                                let (min, max) = (to_side(min, *flipped), to_side(max, *flipped));
                                Rule::Limit { sign: sign(alignment), min, max }.on_picked(*picked)
                            }
                            Mate::ProfileCenter { alignment, distance, flipped, lock_rotation, .. } => Rule::Profile {
                                sign: sign(alignment),
                                distance: to_side(length(distance)?, *flipped),
                                lock: *lock_rotation,
                            },
                            Mate::Slot { alignment, constraint, lock_rotation, .. } => {
                                let mode = slot_mode(constraint, &name, &length)?;
                                Rule::Slot { sign: sign(alignment), mode, lock: *lock_rotation }
                            }
                            Mate::Path { constraint, follow, up, .. } => Rule::Path {
                                mode: slot_mode(constraint, &name, &length)?,
                                follow: follow.as_ref().map(|s| sign(&s.alignment)),
                                up: up.as_ref().map(|s| sign(&s.alignment)),
                            },
                            Mate::Cam { outside, .. } => Rule::Cam { outside: *outside },
                            Mate::Origin { .. } | Mate::Lock { .. } => unreachable!("handled above"),
                        };
                        let mut ends = Vec::new();
                        for e in mate.faces() {
                            let body = under(&prefix, &e.path);
                            place(&body)?;
                            ends.push(self.end_of(scope, body, e, &name)?);
                        }
                        mates.push(Gathered::Between { mate: name, ends, rule });
                    }
                }
            }
        }
        // What is fixed is held where it is, or in the frame of the flexible sub-assembly
        // that holds it: that frame may move, and carries it along.
        let mut holds = Vec::new();
        let mut waiting: Vec<Body> = bodies.keys().cloned().collect();
        while let Some(body) = waiting.pop() {
            if !scope.fixed(&body) {
                continue;
            }
            let missing = || invalid(format!("{}: no occurrence at {body}", scope.name_of(&body)));
            let mate = format!("Fixed {}", scope.name_of(&body));
            if body.steps().len() == 1 {
                let at = bodies[&body];
                holds.push(Gathered::Origin { mate, body, axes: true, at, frame: None });
                continue;
            }
            let above = OccurrencePath(body.steps()[..body.steps().len() - 1].to_vec());
            if !bodies.contains_key(&above) {
                bodies.insert(above.clone(), scope.world(&above).ok_or_else(missing)?);
                waiting.push(above.clone());
            }
            frames.insert(above.clone());
            let relative = scope.relative(&above, &body).ok_or_else(missing)?;
            holds.push(Gathered::Lock { mate, a: above, b: body, relative });
        }
        movers += fixed.iter().filter(|path| bodies.contains_key(*path)).count();
        // A part placed in a configuration its file does not have cannot be solved on. One whose
        // file is not there to ask is like any other that cannot be read.
        for body in bodies.keys().chain(ties.0.keys()) {
            let Ok(source) = scope.part_source(body) else { continue };
            let (Some(c), Some(row)) = (&source.configuration, scope.table.find(body)) else { continue };
            let d = scope.store.get(scope.table.definition(row));
            let unread = matches!(d.freshness, Freshness::Missing | Freshness::NewerAvailable { .. });
            if d.state == crate::store::LoadState::Failed && !unread {
                let why = d.problem.clone().unwrap_or_default();
                let message = format!("{} cannot be shown in configuration {}: {why}", source.path, c.0);
                let named = mates.iter().filter(|g| g.bodies().contains(&body)).map(|g| g.name().to_owned());
                let refused = MateRefusal::new(RefusalCode::UnsupportedConfiguration, message);
                return Err(MateRefusal { mates: named.collect(), ..refused });
            }
        }
        Ok(Problem { bodies, ties, frames, mates, holds, movers })
    }

    /// The mates each part occurrence takes part in, by path, and each rigid sub-assembly
    /// through its parts: the root's by name, a flexible sub-assembly's with its path after
    /// the name. Reads no part and proves nothing; empty when the mates cannot be read.
    pub fn mate_participation(&self) -> BTreeMap<OccurrencePath, Vec<String>> {
        let mut out: BTreeMap<OccurrencePath, Vec<String>> = BTreeMap::new();
        let Ok(problem) = self.gather(&Scope::new(self.assembly(), self.table(), self.store())) else { return out };
        for mate in &problem.mates {
            let mut bodies = mate.bodies();
            bodies.extend(bodies.clone().into_iter().map(|b| problem.ties.mover(b)));
            bodies.sort();
            bodies.dedup();
            for body in bodies {
                out.entry(body.clone()).or_default().push(mate.name().to_owned());
            }
        }
        out
    }

    /// The part `end` reads, with its path as seen from the root's file, so it is found
    /// where the assembly holding it keeps it. Kept as it is when a file on the way cannot
    /// be found: the folder index still finds it by id.
    pub(crate) fn rebased(&self, end: &End) -> DocRef {
        self.rebased_source(&end.source, &end.chain)
    }

    /// A part's reference, held by the last of `chain`'s sub-assemblies, as the root's
    /// folder resolves it.
    pub(crate) fn rebased_source(&self, source: &DocRef, chain: &[DocRef]) -> DocRef {
        let Some(root) = self.path() else { return source.clone() };
        let mut holder = root.to_path_buf();
        for sub in chain {
            let resolver = Resolver::new(Some(&holder))
                .with_search_folders(self.options.search.iter())
                .with_open(self.options.open.iter().cloned());
            let file = match resolver.resolve(sub) {
                Resolution::Found(t) => match t.location {
                    Location::File(p) => Some(p),
                    Location::Open(d) => d.path,
                },
                Resolution::Missing(_) => None,
            };
            match file {
                Some(f) => holder = f,
                None => return source.clone(),
            }
        }
        let target = source.stored_path(&holder);
        let mut r = source.clone();
        r.set_path(root, &target);
        r
    }
}

/// A rational written as `n` or `n/d`, as a Linear Coupler stores its offset.
pub(crate) fn parse_rational(text: &str) -> Option<BigRational> {
    let (n, d) = text.trim().split_once('/').unwrap_or((text.trim(), "1"));
    let (n, d): (num_bigint::BigInt, num_bigint::BigInt) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
    (d != 0.into()).then(|| BigRational::new(n, d))
}
