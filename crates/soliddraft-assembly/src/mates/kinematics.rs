//! What the mates leave free: the assembly as rigid links and the motion between each
//! pair of them, read from the solver's own constraints at the accepted placements. Robot
//! export writes this.
//!
//! - Parts that nothing lets move against each other are one link. Link 0 holds the parts
//!   rigid with the assembly's own frame.
//! - The motion between two links is what the rows of the mates between them leave free.
//!   A stop (hinge stops, a Limit Angle, a Limit Distance, a Width that leaves play) is not
//!   a row: it is reported as a limit on that motion.
//! - A Screw makes the turn and slide its concentric joint leaves one screw motion.
//! - Gears, couplers and the other mechanisms couple two motions and are not joints.

use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use soliddraft_kernel_api::{EnclosedSupport, ExactRational, SupportBounds};

use super::bodies::{Gathered, Rule, Scope};
use super::command::hinge_angle_at;
use super::motion::{Mated, Relation};
use super::solver::{Body, Constraint};
use super::{FaceEndpoint, Mate, MateEntry, MateId, Mechanism, SlotConstraint, StoredSupport, WidthConstraint};
use crate::document::AssemblyDocument;
use crate::path::OccurrencePath;
use crate::placement::Placement;

/// The motion left between two links, in the assembly's frame, millimetres. A `point`
/// is one on the line or plane of the motion; an `axis` or `normal` is a unit direction.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs, reason = "the enum says what point, axis and normal are")]
pub enum Motion {
    /// One turn about a line.
    Revolute { point: DVec3, axis: DVec3 },
    /// One slide.
    Prismatic { axis: DVec3 },
    /// A turn and a slide along the same line.
    Cylindrical { point: DVec3, axis: DVec3 },
    /// A turn that advances `pitch` millimetres per radian.
    Screw { point: DVec3, axis: DVec3, pitch: f64 },
    /// Two slides in a plane and the turn about its normal.
    Planar { point: DVec3, normal: DVec3 },
    /// Turns about two lines through one point.
    Universal { point: DVec3, first: DVec3, second: DVec3 },
    /// Every turn about one point.
    Ball { point: DVec3 },
    /// Some other set of this many freedoms, which no joint names.
    Other { freedoms: usize },
}

/// The stops of one motion: how far the second link may still move against the first,
/// from where it is, turning about or sliding along `direction`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// The mate that sets it, in [`Kinematics::limits`].
    pub limit: usize,
    /// Degrees about `direction`, else millimetres along it.
    pub turn: bool,
    /// Unit direction in the assembly's frame.
    pub direction: DVec3,
    /// Lower and upper.
    pub range: [f64; 2],
}

/// The motion between two links and the mates that leave it.
#[derive(Clone, Debug)]
pub struct Relative {
    /// The links, by index into [`Kinematics::links`].
    pub links: [usize; 2],
    /// How the second moves against the first.
    pub motion: Motion,
    /// The mates between them, by the name a report gives them.
    pub mates: Vec<String>,
    /// Those mates by the assembly that holds each and its id there.
    pub ids: Vec<(OccurrencePath, MateId)>,
    /// The stops on the motion.
    pub stops: Vec<Stop>,
}

/// Two slides a Linear Coupler keeps in step: the second mover goes `factor` millimetres
/// along its direction for each the first goes along its own.
#[derive(Clone, Debug)]
pub struct SlideCoupling {
    /// The mate's name.
    pub mate: String,
    /// Link and direction of the leading slide.
    pub lead: (usize, DVec3),
    /// Link and direction of the following slide.
    pub follow: (usize, DVec3),
    /// The link each slide is measured from, the leading one's first.
    pub from: [usize; 2],
    /// Millimetres of the follower per millimetre of the leader.
    pub factor: f64,
}

/// The assembly as links and the motions between them.
#[derive(Clone, Debug, Default)]
pub struct Kinematics {
    /// The active part occurrences of each link. The first is rigid with the assembly's
    /// frame and may be empty.
    pub links: Vec<Vec<OccurrencePath>>,
    /// The motions between pairs of links that mates tie.
    pub motions: Vec<Relative>,
    /// Linear Couplers.
    pub slides: Vec<SlideCoupling>,
    /// The mates that stop a motion short between two links, by the name a report gives
    /// them, whether or not a motion here carries the stop.
    pub limits: Vec<String>,
    /// Mates that tie three links or more, which no joint can carry.
    pub unmatched: Vec<String>,
}

/// An endpoint's stored axis, placed: a point on it and its unit direction in the frame
/// `world` places the part in.
pub fn mate_axis(end: &FaceEndpoint, world: Placement) -> Option<(DVec3, DVec3)> {
    let enclosed = |b: &[SupportBounds; 3]| {
        let f = |r: &ExactRational| {
            r.numerator.parse::<f64>().unwrap_or(f64::NAN) / r.denominator.parse::<f64>().unwrap_or(f64::NAN)
        };
        DVec3::from_array(b.each_ref().map(|b| f(&b.lo) * 0.5 + f(&b.hi) * 0.5))
    };
    let (through, direction) = match end.support.as_ref()? {
        StoredSupport::Axis { direction, through, .. } => {
            (DVec3::from_array(*through), DVec3::from_array(direction.map(f64::from)))
        }
        StoredSupport::Enclosed { support } => match support.as_ref() {
            EnclosedSupport::Axis { direction, through, .. } => (enclosed(through), enclosed(direction)),
            _ => return None,
        },
        _ => return None,
    };
    let point = world.apply(through);
    let direction = world.rotate(direction).try_normalize()?;
    point.is_finite().then_some((point, direction))
}

/// A rule with its stops taken off, or `None` for one that is only a stop or a coupling.
fn without_stops(rule: Rule, planes: bool) -> Option<Rule> {
    Some(match rule {
        Rule::Picked(inner) => Rule::Picked(Box::new(without_stops(*inner, planes)?)),
        Rule::Mechanical { .. } | Rule::Coupler { .. } => return None,
        Rule::Angle { limit: true, .. } => return None,
        Rule::Limit { sign, .. } if planes => Rule::Parallel { sign, distance: None, coincident: false },
        Rule::Limit { .. } => return None,
        Rule::Hinge { sign, plane_sign, .. } => Rule::Hinge { sign, plane_sign, limits: None },
        Rule::Width { sign, mode: super::solver::WidthMode::Free } => {
            Rule::Parallel { sign, distance: None, coincident: false }
        }
        other => other,
    })
}

/// A spanning set of `rows`, orthonormal, ignoring what is small against each row.
fn orthonormal<const N: usize>(rows: impl IntoIterator<Item = [f64; N]>, small: f64) -> Vec<[f64; N]> {
    let mut basis: Vec<[f64; N]> = Vec::new();
    for mut row in rows {
        let scale = norm(&row);
        if scale < small {
            continue;
        }
        row.iter_mut().for_each(|v| *v /= scale);
        // Twice, so rounding left by the first pass goes too.
        for _ in 0..2 {
            for b in &basis {
                let d = dot(&row, b);
                row.iter_mut().zip(b).for_each(|(v, b)| *v -= d * b);
            }
        }
        let left = norm(&row);
        if left > 1e-6 {
            row.iter_mut().for_each(|v| *v /= left);
            basis.push(row);
        }
    }
    basis
}

fn dot<const N: usize>(a: &[f64; N], b: &[f64; N]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn norm<const N: usize>(a: &[f64; N]) -> f64 {
    dot(a, a).sqrt()
}

/// An orthonormal basis of the motions no row in `held` sees.
fn complement(held: &[[f64; 6]]) -> Vec<[f64; 6]> {
    let mut basis = held.to_vec();
    while basis.len() < 6 {
        let mut best = ([0.0; 6], 0.0);
        for k in 0..6 {
            let mut e = [0.0; 6];
            e[k] = 1.0;
            for b in &basis {
                let d = dot(&e, b);
                e.iter_mut().zip(b).for_each(|(v, b)| *v -= d * b);
            }
            let left = norm(&e);
            if left > best.1 {
                best = (e, left);
            }
        }
        let (mut e, left) = best;
        e.iter_mut().for_each(|v| *v /= left);
        basis.push(e);
    }
    basis.split_off(held.len())
}

/// A direction with its first sizeable component positive.
fn upright(d: DVec3) -> DVec3 {
    let first = d.to_array().into_iter().find(|v| v.abs() > 1e-6).unwrap_or(1.0);
    if first < 0.0 { -d } else { d }
}

/// Rounds what a finite difference leaves of an axis along a coordinate axis.
fn snapped(d: DVec3) -> DVec3 {
    let v = d.to_array().map(|v| if v.abs() < 1e-9 { 0.0 } else { v });
    DVec3::from_array(v).normalize_or_zero()
}

/// Names the motion spanned by `free`, each a velocity of the point `at` and a turn.
fn name_motion(free: &[[f64; 6]], at: DVec3) -> Motion {
    let split = |m: &[f64; 6]| (DVec3::new(m[0], m[1], m[2]), DVec3::new(m[3], m[4], m[5]));
    // Elimination on the turns: what is left without one is a pure slide.
    let mut turns: Vec<(DVec3, DVec3)> = Vec::new();
    let mut slides: Vec<DVec3> = Vec::new();
    let mut pending: Vec<(DVec3, DVec3)> = free.iter().map(split).collect();
    while let Some(i) =
        (0..pending.len()).max_by(|a, b| pending[*a].1.length_squared().total_cmp(&pending[*b].1.length_squared()))
    {
        let (v, w) = pending.swap_remove(i);
        if w.length() < 1e-7 {
            slides.push(v);
            continue;
        }
        for (pv, pw) in &mut pending {
            let k = pw.dot(w) / w.length_squared();
            *pv -= k * v;
            *pw -= k * w;
        }
        turns.push((v, w));
    }
    let slides: Vec<DVec3> =
        orthonormal(slides.iter().map(|s| s.to_array()), 1e-9).into_iter().map(DVec3::from_array).collect();
    // The line a turn is about, and how far it advances along it per radian.
    let line = |(v, w): (DVec3, DVec3)| {
        let axis = snapped(w.normalize());
        (at + w.cross(v) / w.length_squared(), axis, w.dot(v) / w.length_squared())
    };
    let other = Motion::Other { freedoms: free.len() };
    match (turns.as_slice(), slides.as_slice()) {
        ([], [s]) => Motion::Prismatic { axis: upright(snapped(*s)) },
        ([t], []) => {
            let (point, axis, pitch) = line(*t);
            let axis = upright(axis);
            if pitch.abs() < 1e-6 { Motion::Revolute { point, axis } } else { Motion::Screw { point, axis, pitch } }
        }
        ([t], [s]) => {
            let (point, axis, _) = line(*t);
            if axis.cross(*s).length() < 1e-6 { Motion::Cylindrical { point, axis: upright(axis) } } else { other }
        }
        ([t], [s, u]) => {
            let (point, normal, _) = line(*t);
            if normal.dot(*s).abs() < 1e-6 && normal.dot(*u).abs() < 1e-6 {
                Motion::Planar { point, normal: upright(normal) }
            } else {
                other
            }
        }
        ([t, u], []) => {
            let ((p, a, h), (q, b, k)) = (line(*t), line(*u));
            // The nearest points of the two lines meet when the turns share a centre.
            let n = a.cross(b);
            let gap = (q - p).dot(n.normalize_or_zero()).abs();
            if h.abs() > 1e-6 || k.abs() > 1e-6 || n.length() < 1e-6 || gap > 1e-6 {
                return other;
            }
            let point = p + a * (q - p).cross(b).dot(n) / n.length_squared();
            Motion::Universal { point, first: upright(a), second: upright(b) }
        }
        ([a, b, c], []) => {
            // The point no turn moves: v + w x (p - at) = 0 for each, by least squares.
            let mut normal = glam::DMat3::ZERO;
            let mut right = DVec3::ZERO;
            for (v, w) in [a, b, c] {
                let cross = glam::DMat3::from_cols(w.cross(DVec3::X), w.cross(DVec3::Y), w.cross(DVec3::Z));
                normal += cross.transpose() * cross;
                right -= cross.transpose() * *v;
            }
            if normal.determinant().abs() < 1e-18 {
                return other;
            }
            let from = normal.inverse() * right;
            let held = [a, b, c].iter().all(|(v, w)| (*v + w.cross(from)).length() < 1e-5);
            if held { Motion::Ball { point: at + from } } else { other }
        }
        _ => other,
    }
}

/// Union-find over the movers.
struct Joined(Vec<usize>);

impl Joined {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    /// The lower root stands for both, so the ground stays 0.
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

impl AssemblyDocument {
    /// The links of the open assembly and the motion its mates leave between them, at the
    /// accepted placements. Reads the pinned parts the mates name and changes nothing.
    pub fn kinematics(&mut self) -> Result<Kinematics, String> {
        self.finish_loading();
        let gather = |doc: &AssemblyDocument| {
            doc.gather(&Scope::new(doc.assembly(), doc.table(), doc.store())).map_err(|r| r.to_string())
        };
        let problem = gather(self)?;
        let (movers, ties, frames) = (problem.bodies.clone(), problem.ties.clone(), problem.frames.clone());

        // The mates with stops off, for the freedoms, and whole, for the stops.
        let mut loose = gather(self)?;
        loose.mates = loose
            .mates
            .into_iter()
            .filter_map(|g| match g {
                Gathered::Between { mate, ends, rule } => {
                    let planes = ends.iter().all(|e| e.support.is_none());
                    Some(Gathered::Between { mate, ends, rule: without_stops(rule, planes)? })
                }
                other => Some(other),
            })
            .collect();
        let loose = self.prove_problem(loose).map_err(|r| r.to_string())?;
        let whole = self.prove_problem(problem).map_err(|r| r.to_string())?;

        let mut poses = movers.clone();
        ties.spread(&mut poses);
        let mover_of = |path: &Body| ties.mover(path).clone();

        // Node 0 is the ground; the frames of flexible sub-assemblies stay with it.
        let leaves: Vec<OccurrencePath> =
            self.placed_occurrences().into_iter().filter(|o| o.is_active_leaf()).map(|o| o.path).collect();
        let mut node_of: BTreeMap<Body, usize> = frames.iter().map(|f| (f.clone(), 0)).collect();
        let mut nodes = 1;
        for body in movers.keys().cloned().chain(leaves.iter().map(|p| self.mover(p))) {
            node_of.entry(body).or_insert_with(|| {
                nodes += 1;
                nodes - 1
            });
        }
        let node = |path: &Body| node_of.get(&mover_of(path)).or_else(|| node_of.get(&self.mover(path))).copied();
        let touches = |c: &Constraint| -> BTreeSet<usize> {
            match c {
                Constraint::Origin { body, .. } => node(body).into_iter().chain([0]).collect(),
                other => other.tied().into_iter().filter_map(&node).collect(),
            }
        };

        let origins: Vec<DVec3> = movers.values().map(|p| p.translation).collect();
        let motionless = BTreeSet::new();
        let mut joined = Joined((0..nodes).collect());
        // A fixed part is rigid with the assembly's frame, whether or not a mate names it.
        for path in leaves.iter().filter(|path| self.is_grounded(path)) {
            joined.join(0, node(path).expect("every leaf's mover has a node"));
        }
        // Join what cannot move apart, until no pair left is rigid.
        let pairs = loop {
            let mut pairs: BTreeMap<[usize; 2], Vec<&Constraint>> = BTreeMap::new();
            let mut unmatched = BTreeSet::new();
            for c in &loose.constraints {
                let ends: BTreeSet<usize> = touches(c).into_iter().map(|n| joined.find(n)).collect();
                match ends.into_iter().collect::<Vec<_>>()[..] {
                    [a, b] => pairs.entry([a, b]).or_default().push(c),
                    [] | [_] => {}
                    _ => {
                        unmatched.insert(c.mate().to_owned());
                    }
                }
            }
            let mut rigid = Vec::new();
            let mut named = Vec::new();
            for (pair, constraints) in pairs {
                let side: Vec<bool> =
                    movers.keys().map(|b| node(b).is_some_and(|n| joined.find(n) == pair[1])).collect();
                let held: Vec<&Body> = movers.keys().zip(&side).filter_map(|(b, s)| s.then_some(b)).collect();
                let at = held.iter().map(|b| movers[*b].translation).sum::<DVec3>() / held.len().max(1) as f64;
                let own: Vec<Constraint> = constraints.iter().map(|c| (*c).clone()).collect();
                let mated = Mated {
                    constraints: &own,
                    ties: &ties,
                    frames: &motionless,
                    untold: &super::motion::NONE_UNTOLD,
                    explain: false,
                };
                // Each row in the motion of the second link: the velocity of `at` and its turn.
                let rows = super::motion::jacobian(&movers, &mated, true).into_iter().map(|row| {
                    let mut out = [0.0; 6];
                    for (column, v) in row {
                        let (body, k) = (column / 6, column % 6);
                        if !side[body] {
                            continue;
                        }
                        out[k] += v;
                        if k < 3 {
                            let mut unit = DVec3::ZERO;
                            unit[k] = v;
                            let turn = (origins[body] - at).cross(unit);
                            (0..3).for_each(|i| out[3 + i] += turn[i]);
                        }
                    }
                    out
                });
                let free = complement(&orthonormal(rows, 1e-7));
                if free.is_empty() {
                    rigid.push(pair);
                } else if free.len() < 6 {
                    named.push((pair, name_motion(&free, at), own));
                }
            }
            if rigid.is_empty() {
                break (named, unmatched);
            }
            for [a, b] in rigid {
                joined.join(a, b);
            }
        };
        let (named, unmatched) = pairs;

        // Links, the ground's first, then in the order their first part is placed.
        let mut link_of: BTreeMap<usize, usize> = BTreeMap::from([(0, 0)]);
        let mut links: Vec<Vec<OccurrencePath>> = vec![Vec::new()];
        for path in &leaves {
            let root = joined.find(node(path).expect("every leaf's mover has a node"));
            let link = *link_of.entry(root).or_insert_with(|| {
                links.push(Vec::new());
                links.len() - 1
            });
            links[link].push(path.clone());
        }
        let link = |joined: &mut Joined, n: usize| link_of.get(&joined.find(n)).copied();

        // The mates by the name the solver gives them.
        let mut ids: BTreeMap<String, (OccurrencePath, MateId)> = BTreeMap::new();
        let mut stops: Vec<([usize; 2], Stop)> = Vec::new();
        let mut limits: Vec<String> = Vec::new();
        let mut hinges = Vec::new();
        // Each Screw's concentric joint: the mate's name and id, and its pitch in
        // millimetres per radian.
        let mut screws: BTreeMap<(OccurrencePath, MateId), (String, MateId, f64)> = BTreeMap::new();
        for (prefix, holder) in self.mate_holders() {
            for mate in holder.mates.iter().filter_map(MateEntry::known) {
                let name =
                    if prefix.is_root() { mate.name().to_owned() } else { format!("{} ({prefix})", mate.name()) };
                ids.insert(name.clone(), (prefix.clone(), mate.id()));
                if let Mate::Mechanical { mechanism: Mechanism::Screw, joints, factor, reverse, .. } = mate {
                    let pitch = factor[0] / std::f64::consts::TAU * if *reverse { -1.0 } else { 1.0 };
                    for &joint in joints {
                        screws.entry((prefix.clone(), joint)).or_insert((name.clone(), mate.id(), pitch));
                    }
                }
                let stops_short = matches!(
                    mate,
                    Mate::Hinge { angle_limits: Some(_), .. }
                        | Mate::LimitAngle { .. }
                        | Mate::LimitDistance { .. }
                        | Mate::Width { constraint: WidthConstraint::Free, .. }
                        | Mate::Slot { constraint: SlotConstraint::Free, .. }
                        | Mate::Path { constraint: SlotConstraint::Free, .. }
                );
                // A stop between parts of one link limits nothing.
                let ties: BTreeSet<usize> = whole
                    .constraints
                    .iter()
                    .filter(|c| c.mate() == name)
                    .flat_map(touches)
                    .map(|n| joined.find(n))
                    .collect();
                if !stops_short || ties.len() < 2 {
                    continue;
                }
                if let Mate::Hinge { axes, angle_limits: Some(range), .. } = mate {
                    let ends = axes.each_ref().map(|a| OccurrencePath([prefix.steps(), a.path.steps()].concat()));
                    hinges.push((limits.len(), ends, axes.clone(), *range));
                }
                limits.push(name);
            }
        }
        let limit_of = |mate: &str| limits.iter().position(|l| l == mate);
        let scope = Scope::new(self.assembly(), self.table(), self.store());
        for (limit, ends, axes, range) in hinges {
            let (Some(a), Some(b)) = (node(&ends[0]), node(&ends[1])) else { continue };
            let world = |p: &Body| scope.world(p);
            let (Some(pa), Some(pb)) = (world(&ends[0]), world(&ends[1])) else { continue };
            let Some(angle) = hinge_angle_at(&axes, [pa, pb], range) else { continue };
            let Some((_, direction)) = mate_axis(&axes[0], pa) else { continue };
            stops.push(([a, b], Stop { limit, turn: true, direction, range: range.map(|stop| stop - angle) }));
        }
        let mut slides = Vec::new();
        let rotate = |p: &Placement, n: [i8; 3]| p.rotation * DVec3::from_array(n.map(f64::from));
        for c in &whole.constraints {
            match c {
                Constraint::Parallel {
                    mate,
                    a,
                    b,
                    plane_a,
                    plane_b,
                    sign,
                    along: Some(super::solver::Along::Range(lo, hi)),
                    ..
                } => {
                    let (Some(na), Some(nb)) = (node(a), node(b)) else { continue };
                    let (pa, pb) = (&poses[a], &poses[b]);
                    let (da, db) = (rotate(pa, plane_a.normal), rotate(pb, plane_b.normal));
                    let offset = |p: &super::solver::LocalPlane, n: DVec3, at: &Placement| {
                        super::solver::nearest(&p.offset) + n.dot(at.translation)
                    };
                    let gap = offset(plane_b, db, pb) * f64::from(*sign) - offset(plane_a, da, pa);
                    let Some(limit) = limit_of(mate) else { continue };
                    stops.push(([na, nb], Stop { limit, turn: false, direction: da, range: [lo - gap, hi - gap] }));
                }
                Constraint::Motion { mate, relation } => {
                    if let Relation::Angle { a, b, reference, directions, min, max, limit: true } = relation.as_ref() {
                        let (Some(na), Some(nb)) = (node(a), node(b)) else { continue };
                        let n = rotate(&poses[reference], directions[2]);
                        let flat = |v: DVec3| (v - n * v.dot(n)).normalize_or_zero();
                        let (u, v) = (flat(rotate(&poses[a], directions[0])), flat(rotate(&poses[b], directions[1])));
                        let angle = n.dot(u.cross(v)).atan2(u.dot(v)).to_degrees();
                        let Some(limit) = limit_of(mate) else { continue };
                        let range = [min - angle, max - angle];
                        stops.push(([na, nb], Stop { limit, turn: true, direction: n, range }));
                    }
                }
                Constraint::Coupler { mate, a, b, ratio, reverse, .. } => {
                    let (Some(na), Some(nb)) = (node(&a.body), node(&b.body)) else { continue };
                    let factor = super::solver::nearest(&(&*ratio[1] / &*ratio[0])) * if *reverse { -1.0 } else { 1.0 };
                    let direction = |s: &super::solver::Slide| rotate(&poses[&s.body], s.direction);
                    // With no reference part a slide is measured from the assembly's frame.
                    let from = [a, b].map(|s| s.from.as_ref().and_then(node).unwrap_or(0));
                    slides.push((mate.clone(), (na, direction(a)), (nb, direction(b)), from, factor));
                }
                _ => {}
            }
        }

        let motions = named
            .into_iter()
            .filter_map(|(pair, motion, constraints)| {
                let ends = [link(&mut joined, pair[0])?, link(&mut joined, pair[1])?];
                let mates: BTreeSet<&str> = constraints.iter().map(Constraint::mate).collect();
                // A mate's own axis gives the joint its place along the line and its sense.
                let motion = match constraints.iter().find_map(|c| match c {
                    Constraint::Axes { a, axis_a, coaxial: true, .. } => {
                        let at = poses.get(a)?;
                        let local = DVec3::from_array(axis_a.through.each_ref().map(|v| super::solver::nearest(v)));
                        Some((at.apply(local), rotate(at, axis_a.direction).normalize()))
                    }
                    _ => None,
                }) {
                    Some((through, direction)) => along_mate(motion, through, direction),
                    None => motion,
                };
                let mut held: BTreeSet<String> = mates.iter().map(|&m| m.to_owned()).collect();
                let mut holding: Vec<(OccurrencePath, MateId)> =
                    mates.iter().filter_map(|m| ids.get(*m).cloned()).collect();
                // A Screw ties the turn and the slide its concentric joint leaves.
                let motion = match motion {
                    Motion::Cylindrical { point, axis } => {
                        match holding.iter().find_map(|id| screws.get(id).map(|s| (id.0.clone(), s))) {
                            Some((holder, (name, id, pitch))) => {
                                held.insert(name.clone());
                                holding.push((holder, *id));
                                Motion::Screw { point, axis, pitch: *pitch }
                            }
                            None => motion,
                        }
                    }
                    other => other,
                };

                let mut own = Vec::new();
                for ([a, b], stop) in &stops {
                    let found = [joined.find(*a), joined.find(*b)];
                    if found == pair {
                        own.push(*stop);
                    } else if found == [pair[1], pair[0]] {
                        own.push(Stop { direction: -stop.direction, ..*stop });
                    }
                }
                Some(Relative { links: ends, motion, ids: holding, mates: held.into_iter().collect(), stops: own })
            })
            .collect();
        let slides = slides
            .into_iter()
            .filter_map(|(mate, (a, da), (b, db), from, factor)| {
                let lead = (link(&mut joined, a)?, da);
                let follow = (link(&mut joined, b)?, db);
                let from = [link(&mut joined, from[0])?, link(&mut joined, from[1])?];
                Some(SlideCoupling { mate, lead, follow, from, factor })
            })
            .collect();
        Ok(Kinematics { links, motions, slides, limits, unmatched: unmatched.into_iter().collect() })
    }
}

/// `motion` with its line through the point of it nearest `through`, turned the way
/// `direction` points when they are parallel.
fn along_mate(motion: Motion, through: DVec3, direction: DVec3) -> Motion {
    let turned = |axis: DVec3| if axis.dot(direction) < -1e-6 { -axis } else { axis };
    let foot = |point: DVec3, axis: DVec3| point + axis * (through - point).dot(axis);
    match motion {
        Motion::Revolute { point, axis } => Motion::Revolute { point: foot(point, axis), axis: turned(axis) },
        Motion::Cylindrical { point, axis } => Motion::Cylindrical { point: foot(point, axis), axis: turned(axis) },
        Motion::Screw { point, axis, pitch } => Motion::Screw { point: foot(point, axis), axis: turned(axis), pitch },
        Motion::Prismatic { axis } => Motion::Prismatic { axis: turned(axis) },
        other => other,
    }
}
