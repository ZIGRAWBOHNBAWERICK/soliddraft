//! Driving a closed loop without changing its assembly mode.
//!
//! The mates of a four-bar or a slider-crank hold in more than one arrangement: with the
//! crank where it is, the other links can sit on either side. A solve from far away may
//! land in either. So a loop is driven in short steps from where it is, each step starting
//! from where the mates and the way it was going point ([`super::heading`]), and a step whose
//! answer is not near that start is halved and tried again. Motion is continuous, so the loop
//! stays in the arrangement it was in, through a dead centre too when it was moving into it.
//!
//! The same steps carry the turns of coupled joints. A gear, screw or rack asks how far its
//! joint has turned in all, and a pose shows that only to within a whole turn. Steps too
//! short to hide a turn count them, so a coupled part may turn any number of times in one
//! change.
//!
//! A mate that is new, or changed in more than its value, has no old value to go from. It is
//! taken up instead ([`taken_up`]): the mates that hold already go on holding while the parts
//! go, in the same short steps, to where the rest holds too.

use super::super::Mechanism;
use super::super::bodies::Rule;
use super::heading::{Rates, Way, ahead, gone, moved, turning};
use super::*;

/// The most any body may turn in one step, in radians.
pub(super) const TURN: f64 = 0.35;
/// The turn one step of a drive asks for, in degrees.
const STEP_DEGREES: f64 = 5.0;
/// Steps for a driven length, or anything else with no angle to judge by.
const STEPS: usize = 8;
/// How often a step may be halved.
const HALVINGS: i32 = 12;
/// The same in a drag, which stops at what it cannot pass.
const DRAG_HALVINGS: i32 = 3;
/// The same in a drag of coupled joints, which may have to turn many times.
const COUPLED_HALVINGS: i32 = 8;
/// How often a drag that cannot meet its wish is pulled on towards it.
const PULLS: usize = 40;
/// How far a step of a walk may end from where it was going, in radians, beside half as far as
/// it went.
const STRAY: f64 = 1e-3;
/// The same for a step that cannot be shorter, and one that carries a dragged part.
const LOOSE: f64 = 0.05;
/// The most any body turns in one step towards a new mate, in radians.
pub(super) const STRIDE: f64 = 0.2;
/// The most steps towards a new mate: some thousand turns.
const STRIDES: usize = 32_768;

pub(super) type Poses = BTreeMap<Body, Placement>;

/// Whether the mates among `bodies` close a loop: more ties between two movers, or a mover
/// and the assembly's origin, than a tree of them has.
fn closed(bodies: &Poses, mated: &Mated) -> bool {
    let mut ties = BTreeSet::new();
    let mut anchored = BTreeSet::new();
    for c in mated.constraints {
        let bodies: Vec<&Body> = mated.moves(c).into_iter().collect();
        match (c, &bodies[..]) {
            (Constraint::Origin { .. }, [body]) => {
                anchored.insert(*body);
            }
            _ => ties.extend(bodies.windows(2).map(|w| (w[0], w[1]))),
        }
    }
    let nodes = bodies.len() + usize::from(!anchored.is_empty());
    ties.len() + anchored.len() >= nodes
}

/// The turns a coupling has counted, when `c` is one.
fn counted(c: &mut Constraint) -> Option<&mut [f64; 2]> {
    let Constraint::Motion { relation, .. } = c else { return None };
    let Relation::Native { rule, .. } = relation.as_mut() else { return None };
    if let Rule::Mechanical { angles, .. } = rule.as_mut() { Some(angles) } else { None }
}

/// Whether a joint's turns are counted by anything: a gear, a screw or a rack. A Universal
/// Joint is not among them, since a whole turn brings it back to itself.
fn coupled(mated: &Mated) -> bool {
    let counts =
        |rule: &Rule| matches!(rule, Rule::Mechanical { mechanism, .. } if *mechanism != Mechanism::UniversalJoint);
    mated.constraints.iter().any(|c| match c {
        Constraint::Motion { relation, .. } => {
            matches!(relation.as_ref(), Relation::Native { rule, .. } if counts(rule))
        }
        _ => false,
    })
}

/// `pose` with the parts tied to its movers.
pub(super) fn spread(pose: &Poses, ties: &Ties) -> Poses {
    let mut out = pose.clone();
    ties.spread(&mut out);
    out
}

/// The most one body turns and moves between two poses, in radians and millimetres.
pub(super) fn apart(a: &Poses, b: &Poses) -> (f64, f64) {
    a.iter().filter_map(|(body, p)| Some((p, b.get(body)?))).fold((0.0, 0.0), |(turn, shift), (p, q)| {
        let to = if p.rotation.dot(q.rotation) < 0.0 { -q.rotation } else { q.rotation };
        (turn.max(2.0 * (p.rotation - to).length()), shift.max(p.translation.distance(q.translation)))
    })
}

/// Puts the bodies `cs` hold on a place there.
pub(super) fn pinned(pose: &mut Poses, cs: &[Constraint]) {
    for c in cs {
        if let Constraint::Origin { body, axes, at, .. } = c
            && let Some(p) = pose.get_mut(body)
        {
            p.translation = at.translation;
            if *axes {
                p.rotation = at.rotation;
            }
        }
    }
}

/// What a walk asks for at a point on its way.
struct Ask {
    constraints: Vec<Constraint>,
    /// Bodies put somewhere before the constraints correct everything together.
    carried: Vec<(Body, Placement)>,
}

impl From<Vec<Constraint>> for Ask {
    fn from(constraints: Vec<Constraint>) -> Ask {
        Ask { constraints, carried: Vec::new() }
    }
}

/// How a walk ended.
struct Walked {
    pose: Poses,
    /// How far along it is, from 0 to 1.
    reached: f64,
    /// The way it was going there.
    way: Option<Way>,
}

/// Walks from `start`, a pose the constraints hold at 0, towards 1 in steps of at most
/// `1 / steps`. `way` is how the bodies came to `start` and `at` what to ask at a point.
/// Every step counts the coupled joints' turns on from the one before.
fn walk(
    start: &Poses,
    mated: &Mated,
    steps: usize,
    halvings: i32,
    way: Option<Way>,
    at: impl Fn(f64) -> Ask,
) -> Walked {
    let longest = 1.0 / steps.max(1) as f64;
    let shortest = longest * 0.5_f64.powi(halvings);
    let (mut pose, mut reached, mut way) = (start.clone(), 0.0, way);
    let mut turns: Vec<Option<[f64; 2]>> = Vec::new();
    // While nothing says which way the loop moves, the first step is a short one.
    let mut length = if way.is_some() { longest } else { longest * 0.25 };
    while reached < 1.0 {
        let left = 1.0 - reached;
        // A rounding is no step.
        let (step, to) = if length >= left * (1.0 - 1e-9) { (left, 1.0) } else { (length, reached + length) };
        let Ask { constraints: mut cs, carried } = at(to);
        for (c, turns) in cs.iter_mut().zip(&turns) {
            if let (Some(now), Some(turns)) = (counted(c), turns) {
                *now = *turns;
            }
        }
        let mut towards = cs.clone();
        towards.extend(carried.iter().map(|(body, at)| Constraint::Origin {
            mate: "drag".into(),
            body: body.clone(),
            axes: true,
            at: *at,
        }));
        let going = ahead(&pose, &mated.with(&towards), way.as_ref()).unwrap_or_else(|| vec![0.0; pose.len() * 6]);
        let next = (turning(&going) <= TURN).then(|| {
            let mut guess = moved(&pose, &going, 1.0);
            pinned(&mut guess, &cs);
            guess.extend(carried.clone());
            let own = mated.with(&cs);
            let near = 0.5 * turning(&going) + if !carried.is_empty() || step <= shortest { LOOSE } else { STRAY };
            relax(&guess, spread(&guess, own.ties), &own)
                .ok()
                .filter(|next| apart(&pose, next).0 <= TURN && (way.is_none() || apart(&guess, next).0 <= near))
        });
        match next.flatten() {
            Some(next) => {
                count_turns(&mut cs, &spread(&next, mated.ties));
                turns = cs.iter_mut().map(|c| counted(c).copied()).collect();
                let went = gone(&pose, &next);
                if went.iter().any(|v| v.abs() > 1e-12) {
                    // A step bends. The way at its end is as far off its chord as the way at
                    // its start, on the other side.
                    way = Some(match way {
                        Some(_) if carried.is_empty() => went.iter().zip(&going).map(|(w, g)| 2.0 * w - g).collect(),
                        _ => went,
                    });
                }
                pose = next;
                reached = to;
                length = (length * 2.0).min(longest);
            }
            None => {
                length = step * 0.5;
                if length < shortest {
                    break;
                }
            }
        }
    }
    Walked { pose, reached, way }
}

/// Takes up those of `mated` that do not hold at `start`, while the others go on holding: the
/// parts go the way that brings them nearest, in steps short enough to count every coupled
/// joint's turns and to keep every loop the way round it is. `None` when no loop and no coupling
/// holds yet, or that way ends before all of them hold.
///
/// This is the Gauss-Newton method on the poses the held mates allow, with a bound on each step
/// (Absil, Mahony and Sepulchre, *Optimization Algorithms on Matrix Manifolds*, chapters 7 and
/// 8): a step is taken when it gains at least a tenth of what the rates promise.
fn taken_up(start: &Poses, mated: &Mated) -> Option<(Poses, Way)> {
    let at = spread(start, mated.ties);
    let loose: BTreeSet<&str> = (mated.constraints.iter())
        .filter(|c| certify_spread(&at, std::slice::from_ref(c)).is_err())
        .map(Constraint::mate)
        .collect();
    let (asked, mut held): (Vec<Constraint>, Vec<Constraint>) =
        mated.constraints.iter().cloned().partition(|c| loose.contains(c.mate()));
    let tied = parts(start, &mated.with(&held), true).into_iter().any(|(b, which)| {
        let cs = chosen(&held, &which);
        let own = mated.with(&cs);
        closed(&b, &own) || coupled(&own)
    });
    if asked.is_empty() || !tied {
        return None;
    }
    let missed = |pose: &Poses| norm_squared(&values(&spread(pose, mated.ties), &asked, false));
    let (mut pose, mut stride) = (start.clone(), STRIDE);
    for _ in 0..STRIDES {
        let all: Vec<Constraint> = held.iter().chain(&asked).cloned().collect();
        let own = mated.with(&all);
        let rates = Rates::at(&pose, &own)?;
        let mut way = rates.asked();
        let turn = turning(&way);
        if turn <= stride {
            let mut guess = moved(&pose, &way, 1.0);
            pinned(&mut guess, &all);
            if let Ok(next) = relax(&guess, spread(&guess, own.ties), &own)
                && apart(&pose, &next).0 <= TURN
            {
                let way = gone(&pose, &next);
                return Some((next, way));
            }
        } else {
            way.iter_mut().for_each(|v| *v *= stride / turn);
        }
        let gain = rates.gain(&way);
        if gain <= 1e-9 * norm_squared(&rates.miss) {
            return None;
        }
        let own = mated.with(&held);
        let mut guess = moved(&pose, &way, 1.0);
        pinned(&mut guess, &held);
        let next = relax(&guess, spread(&guess, own.ties), &own)
            .ok()
            .filter(|next| apart(&pose, next).0 <= TURN && missed(next) <= missed(&pose) - 0.1 * gain);
        match next {
            Some(next) => {
                count_turns(&mut held, &spread(&next, mated.ties));
                pose = next;
                stride = (stride * 2.0).min(STRIDE);
            }
            None => {
                stride = stride.min(turn) * 0.5;
                if stride < 1e-6 {
                    return None;
                }
            }
        }
    }
    None
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    if t >= 1.0 { b } else { a + (b - a) * t }
}
fn between(a: &Fraction, b: &Fraction, t: f64) -> Option<Fraction> {
    match t {
        t if t <= 0.0 => Some(a.clone()),
        t if t >= 1.0 => Some(b.clone()),
        t => solver::exact(lerp(a.span.near, b.span.near, t)).map(Fraction::from),
    }
}
/// The angle `t` of the way from `a` to `b` in degrees, the short way round.
fn swung(a: f64, b: f64, t: f64) -> f64 {
    let way = (b - a + 180.0).rem_euclid(360.0) - 180.0;
    if t >= 1.0 { b } else { a + way * t }
}

fn width_between(a: &WidthMode, b: &WidthMode, t: f64) -> Option<WidthMode> {
    Some(match (a, b) {
        (WidthMode::Gap { distance: p, flipped: x }, WidthMode::Gap { distance: q, flipped: y }) if x == y => {
            WidthMode::Gap { distance: lerp(*p, *q, t), flipped: *y }
        }
        (WidthMode::Share { fraction: p, flipped: x }, WidthMode::Share { fraction: q, flipped: y }) if x == y => {
            WidthMode::Share { fraction: between(p, q, t)?, flipped: *y }
        }
        _ => return (a == b).then(|| b.clone()),
    })
}
fn slot_between(a: &SlotMode, b: &SlotMode, t: f64) -> Option<SlotMode> {
    Some(match (a, b) {
        (SlotMode::Distance { distance: p, flipped: x }, SlotMode::Distance { distance: q, flipped: y }) if x == y => {
            SlotMode::Distance { distance: between(p, q, t)?, flipped: *y }
        }
        (SlotMode::Share { fraction: p, flipped: x }, SlotMode::Share { fraction: q, flipped: y }) if x == y => {
            SlotMode::Share { fraction: between(p, q, t)?, flipped: *y }
        }
        _ => return (a == b).then(|| b.clone()),
    })
}
fn rule_between(a: &Rule, b: &Rule, t: f64) -> Option<Rule> {
    Some(match (a, b) {
        (Rule::Angle { min: p, limit: false, .. }, Rule::Angle { min: q, limit: false, .. }) => {
            let v = swung(*p, *q, t);
            Rule::Angle { min: v, max: v, limit: false }
        }
        (
            Rule::Parallel { sign: x, distance: Some(p), coincident: false },
            Rule::Parallel { sign: y, distance: Some(q), coincident: false },
        ) if x == y => Rule::Parallel { sign: *y, distance: Some(lerp(*p, *q, t)), coincident: false },
        (Rule::Slot { sign: x, mode: p, lock: l }, Rule::Slot { sign: y, mode: q, lock: m }) if x == y && l == m => {
            Rule::Slot { sign: *y, mode: slot_between(p, q, t)?, lock: *m }
        }
        (Rule::Path { mode: p, follow: x, up: u }, Rule::Path { mode: q, follow: y, up: v }) if x == y && u == v => {
            Rule::Path { mode: slot_between(p, q, t)?, follow: *y, up: *v }
        }
        _ => return (a == b).then(|| b.clone()),
    })
}

/// The constraint `t` of the way from `a` to `b`, when only a driven value differs.
fn constraint_between(a: &Constraint, b: &Constraint, t: f64) -> Option<Constraint> {
    if a == b {
        return Some(b.clone());
    }
    let mut out = b.clone();
    match (a, &mut out) {
        (Constraint::Motion { relation: p, .. }, Constraint::Motion { relation: q, .. }) => {
            match (p.as_ref(), q.as_mut()) {
                (
                    Relation::Angle { a, b, reference, directions, min, limit: false, .. },
                    Relation::Angle { a: c, b: d, reference: r, directions: e, min: to, max, limit: false },
                ) if (a, b, reference, directions) == (&*c, &*d, &*r, &*e) => {
                    *to = swung(*min, *to, t);
                    *max = *to;
                }
                (
                    Relation::Separation { a, b, ends, distance, parallel },
                    Relation::Separation { a: c, b: d, ends: e, distance: to, parallel: p },
                ) if (a, b, ends, parallel) == (&*c, &*d, &*e, &*p) => *to = between(distance, to, t)?,
                (Relation::Native { reads, rule }, Relation::Native { reads: other, rule: to }) if reads == other => {
                    **to = rule_between(rule, to, t)?;
                }
                _ => return None,
            }
        }
        (Constraint::Parallel { along: Some(p), .. }, Constraint::Parallel { along: Some(q), .. }) => match (p, q) {
            (Along::Distance(p), Along::Distance(q)) => *q = lerp(*p, *q, t),
            (Along::Width { mode: p, .. }, Along::Width { mode: q, .. }) => *q = width_between(p, q, t)?,
            _ => return None,
        },
        (Constraint::FromPlane { gap: p, upto: None, .. }, Constraint::FromPlane { gap: q, upto: None, .. }) => {
            *q = between(p, q, t)?
        }
        (Constraint::Slot { mode: p, .. }, Constraint::Slot { mode: q, .. }) => *q = slot_between(p, q, t)?,
        _ => return None,
    }
    if t > 0.0 {
        return Some(out);
    }
    // At the start it is `a`, unless more than the value differs. What a mate says of its
    // value is for messages.
    let mut start = a.clone();
    if let (Constraint::FromPlane { says, .. }, Constraint::FromPlane { says: now, .. }) = (&mut start, &out) {
        says.clone_from(now);
    }
    (start == out).then_some(out)
}

/// How many steps a driven change takes.
fn steps(from: &[Constraint], to: &[Constraint]) -> usize {
    let degrees = |c: &Constraint| match c {
        Constraint::Motion { relation, .. } => match relation.as_ref() {
            Relation::Angle { min, .. } => Some(*min),
            Relation::Native { rule, .. } => match rule.as_ref() {
                Rule::Angle { min, .. } => Some(*min),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    from.iter()
        .zip(to)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| match (degrees(a), degrees(b)) {
            (Some(p), Some(q)) => ((swung(p, q, 0.5) - p).abs() * 2.0 / STEP_DEGREES).ceil() as usize,
            _ => STEPS,
        })
        .max()
        .unwrap_or(1)
        .max(1)
}

/// Solves `mated` from `bodies`, where the mates held before they were changed. `before` is what
/// they were, when these are the same mates with other values: a closed loop or coupled joints
/// whose values changed follow them there from where `heading` says they were going, and what
/// stops on the way is refused, saying where. Any other change of theirs is taken up
/// ([`taken_up`]). What has neither a loop nor a coupling is solved where it is.
pub(in crate::mates) fn followed(
    bodies: &Poses,
    before: Option<&[Constraint]>,
    mated: &Mated,
    heading: &Heading,
) -> Result<Went, MateRefusal> {
    let before = before.filter(|b| b.len() == mated.constraints.len());
    let mut newer = Heading::default();
    let poses = grouped(bodies, mated, |b, own, which| {
        let follows = closed(b, own) || coupled(own);
        if !follows || certify(b, own).is_ok() {
            return direct(b, own);
        }
        let from = before.map(|before| chosen(before, which));
        let same = |t: f64| -> Option<Vec<Constraint>> {
            from.as_ref()?.iter().zip(own.constraints).map(|(p, q)| constraint_between(p, q, t)).collect()
        };
        let driven = from.as_ref().filter(|from| {
            **from != own.constraints
                && same(0.0).is_some()
                && same(0.5).is_some()
                && certify(b, &own.with(from)).is_ok()
        });
        let Some(from) = driven else {
            return match taken_up(b, own) {
                Some((pose, way)) => {
                    newer.add(&pose, &way);
                    Ok(pose)
                }
                None => direct(b, own),
            };
        };
        let steps = steps(from, own.constraints);
        let went = walk(b, own, steps, HALVINGS, heading.way(b), |t| same(t).expect("checked").into());
        if went.reached >= 1.0 {
            if let Some(way) = &went.way {
                newer.add(&went.pose, way);
            }
            return Ok(went.pose);
        }
        // Without a loop to say which way round it is, mates that cannot hold are named.
        if !closed(b, own) {
            direct(b, own)?;
        }
        let changed: BTreeSet<&str> =
            from.iter().zip(own.constraints).filter(|(p, q)| p != q).map(|(_, q)| q.mate()).collect();
        let changed: Vec<&str> = changed.into_iter().collect();
        let refusal = refused(own.constraints, RefusalCode::Uncertified, "");
        let stops = if closed(b, own) { "the loop its parts are in stops" } else { "its parts stop" };
        let message = format!("{} cannot get there: {stops}", changed.join(", "));
        Err(MateRefusal { message, reached: Some((went.reached * 100.0).round() as u8), ..refusal })
    })?;
    let heading = heading.clone().at(&poses).and(newer).at(&poses);
    Ok(Went { poses, heading })
}

/// Solves `mated` from `bodies` at once, naming the mates that cannot hold together.
fn direct(bodies: &Poses, mated: &Mated) -> Result<Poses, MateRefusal> {
    numeric(bodies, mated).map_err(|r| if mated.explain { explained(bodies, mated, r) } else { r })
}

/// Drags `body` towards `target` in the root's frame from `bodies`, where the mates hold,
/// when it is in a closed loop or a coupling: the pose nearest the wish reached without a
/// jump, going on from where `heading` says. `None` when it is in neither, or nothing in it
/// turns. Says where the bodies go that hang together with it.
pub(in crate::mates) fn dragged(
    bodies: &Poses,
    mated: &Mated,
    body: &Body,
    target: Placement,
    heading: &Heading,
) -> Option<Went> {
    let start = *bodies.get(body)?;
    let to = if start.rotation.dot(target.rotation) < 0.0 { -target.rotation } else { target.rotation };
    let turn = 2.0 * (start.rotation - to).length();
    let (b, cs) = parts(bodies, mated, false).into_iter().find(|(b, _)| b.contains_key(body))?;
    let cs = chosen(mated.constraints, &cs);
    let group = mated.with(&cs);
    if !needs_motion(&b, &group) && turn < 1e-12 {
        return None;
    }
    let (b, which) = parts(&b, &group, true).into_iter().find(|(b, _)| b.contains_key(body))?;
    let cs = chosen(&cs, &which);
    let own = Mated { explain: false, ..group.with(&cs) };
    let coupled = coupled(&own);
    if !(closed(&b, &own) || coupled) || certify(&b, &own).is_err() {
        return None;
    }
    let halvings = if coupled { COUPLED_HALVINGS } else { DRAG_HALVINGS };
    let steps = ((turn.to_degrees() / STEP_DEGREES).ceil() as usize).clamp(4, 72);
    let toward = |t: f64| Placement::new(start.rotation.slerp(to, t), start.translation.lerp(target.translation, t));
    let wish = |t: f64, which: usize| {
        let (mate, at) = (String::from("drag"), toward(t));
        let mut out = cs.clone();
        out.push(match which {
            0 => Constraint::Origin { mate, body: body.clone(), axes: true, at },
            1 => Constraint::Motion {
                mate,
                relation: Box::new(Relation::Rotation { body: body.clone(), rotation: at.rotation }),
            },
            _ => Constraint::Origin { mate, body: body.clone(), axes: false, at },
        });
        out
    };
    // Half a wish the start already meets would be met by going nowhere.
    let slide = start.translation.distance(target.translation);
    let order: &[usize] = match (turn > 1e-12, slide > 1e-12) {
        (true, true) => &[0, 1, 2],
        (true, false) => &[0, 1],
        (false, true) => &[0, 2],
        (false, false) => &[0],
    };
    let mut best = None;
    for &which in order {
        let went = walk(&b, &own, steps, halvings, heading.way(&b), |t| wish(t, which).into());
        if went.reached > 0.0 {
            best = Some((went.pose, went.way));
            break;
        }
    }
    // Nothing the loop allows meets the wish: carry the body along and let the mates
    // correct everything together.
    let (pose, way) = best.unwrap_or_else(|| {
        let went = walk(&b, &own, steps, halvings, heading.way(&b), |t| Ask {
            constraints: cs.clone(),
            carried: vec![(body.clone(), toward(t))],
        });
        let target = Placement::new(to, target.translation);
        let pose = pulled(went.pose.clone(), &own, body, start.translation, target, slide / steps as f64);
        let way = if pose == went.pose { went.way } else { Some(gone(&went.pose, &pose)) };
        (pose, way)
    });
    let mut newer = Heading::default();
    if let Some(way) = &way {
        newer.add(&pose, way);
    }
    Some(Went { heading: newer, poses: pose })
}

/// Where the bodies of `from`, which hang together by `mated`, go when some of them are taken along
/// to where `to` has them, by way of `along` from 0 to 1. Those of `pins` get there, or there is no
/// answer, and the mates correct the others. A closed loop and coupled joints follow in short steps
/// from `from`, going on from where `heading` says; so does anything when it is to go `stepped`, as
/// far as the mates let it.
pub(in crate::mates) fn taken_along(
    [from, to]: [&Poses; 2],
    mated: &Mated,
    pins: &[&Body],
    along: impl Fn(f64) -> Vec<(Body, Placement)>,
    heading: &Heading,
    stepped: bool,
) -> Option<Went> {
    let own = Mated { explain: false, ..*mated };
    let pinned = |t: f64| -> Ask {
        let (pinned, carried): (Vec<_>, Vec<_>) = along(t).into_iter().partition(|(body, _)| pins.contains(&body));
        let pin = |(body, at)| Constraint::Origin { mate: "carried".into(), body, axes: true, at };
        Ask { constraints: own.constraints.iter().cloned().chain(pinned.into_iter().map(pin)).collect(), carried }
    };
    let coupled = coupled(&own);
    let steps = closed(from, &own) || coupled;
    if !(steps || stepped) || certify(from, &own).is_err() {
        let mut asked = pinned(1.0).constraints;
        // What is between those that go as one goes with them. Rounded, it can miss as fractions.
        asked
            .retain(|c| matches!(c, Constraint::Origin { .. }) || !own.moves(c).iter().all(|body| pins.contains(body)));
        return solve(to, &own.with(&asked)).ok().filter(|placed| holds(placed, &own)).map(Went::from);
    }
    let steps = ((apart(from, to).0.to_degrees() / STEP_DEGREES).ceil() as usize).clamp(4, 72);
    let halvings = if coupled { COUPLED_HALVINGS } else { DRAG_HALVINGS };
    let went = walk(from, &own, steps, halvings, heading.way(from), pinned);
    let there = |body: &&Body| {
        let (at, wanted) = (went.pose[*body], to[*body]);
        let turn = (at.rotation - wanted.rotation).length().min((at.rotation + wanted.rotation).length());
        at.translation.distance(wanted.translation) <= MM && turn <= RAD
    };
    if went.reached < 1.0 && !pins.iter().all(there) {
        return None;
    }
    let mut newer = Heading::default();
    if let Some(way) = &went.way {
        newer.add(&went.pose, way);
    }
    Some(Went { heading: newer, poses: went.pose })
}

/// `pose`, reached from `start`, with `body` brought on towards `target` while the mates let it come
/// nearer. A body on a straight rail goes to the point of it nearest the wish. Any other is
/// pulled, at most `reach` millimetres at a time: the mates share out every pull, so one does
/// not take it all the way.
fn pulled(mut pose: Poses, mated: &Mated, body: &Body, start: DVec3, target: Placement, reach: f64) -> Poses {
    let away = |p: &Placement| {
        let turn = (p.rotation - target.rotation).length().min((p.rotation + target.rotation).length());
        p.translation.distance(target.translation) + turn
    };
    let nearer =
        |pose: &Poses, next: &Poses| away(&next[body]) < away(&pose[body]) - 1e-9 && apart(pose, next).0 <= TURN;
    let mut mates = mated.constraints.to_vec();
    count_turns(&mut mates, &spread(&pose, mated.ties));
    let straight = |pose: &Poses, mates: &[Constraint]| {
        let way = (pose[body].translation - start).try_normalize()?;
        let translation = start + way * (target.translation - start).dot(way);
        let at = Placement { translation, ..pose[body] };
        let mut cs = mates.to_vec();
        cs.push(Constraint::Origin { mate: "drag".into(), body: body.clone(), axes: false, at });
        let mut wished = pose.clone();
        wished.insert(body.clone(), at);
        relax(pose, spread(&wished, mated.ties), &mated.with(&cs)).ok().filter(|next| nearer(pose, next))
    };
    if let Some(next) = straight(&pose, &mates) {
        return next;
    }
    for _ in 0..PULLS {
        let at = pose[body];
        let far = at.translation.distance(target.translation);
        let part = if far > reach { reach / far } else { 1.0 };
        let mut wished = pose.clone();
        wished.insert(
            body.clone(),
            Placement::new(at.rotation.slerp(target.rotation, part), at.translation.lerp(target.translation, part)),
        );
        match relax(&pose, spread(&wished, mated.ties), &mated.with(&mates)) {
            Ok(next) if nearer(&pose, &next) => {
                pose = next;
                count_turns(&mut mates, &spread(&pose, mated.ties));
            }
            _ => break,
        }
    }
    straight(&pose, &mates).unwrap_or(pose)
}

#[cfg(test)]
mod tests {
    use super::super::pull::pulled;
    use super::*;
    use crate::mates::pull::{Freedom, Pull};
    use crate::path::ComponentId;

    fn body(i: u32) -> Body {
        ComponentId(i).into()
    }
    fn q(v: i64) -> Fraction {
        num_rational::BigRational::from_integer(v.into()).into()
    }
    /// A pin: `b`'s bore at `x` along it on `a`'s at `y`, both turning about Z.
    fn pin(name: &str, a: u32, y: i64, b: u32, x: i64) -> [Constraint; 2] {
        let line = |x: i64| LocalAxis { direction: [0, 0, 1], through: [q(x), q(0), q(0)] };
        let face = || LocalPlane { normal: [0, 0, 1], offset: q(0) };
        [
            Constraint::Axes {
                mate: name.into(),
                a: body(a),
                b: body(b),
                axis_a: line(y),
                axis_b: line(x),
                sign: 1,
                coaxial: true,
            },
            Constraint::Parallel {
                mate: name.into(),
                a: body(a),
                b: body(b),
                plane_a: face(),
                plane_b: face(),
                sign: 1,
                along: Some(Along::Distance(0.0)),
            },
        ]
    }
    fn angle(degrees: f64) -> Constraint {
        Constraint::Motion {
            mate: "Crank".into(),
            relation: Box::new(Relation::Angle {
                a: body(1),
                b: body(2),
                reference: body(1),
                directions: [[1, 0, 0], [1, 0, 0], [0, 0, 1]],
                min: degrees,
                max: degrees,
                limit: false,
            }),
        }
    }
    /// Ground 1 with pins at 0 and `ground`, crank 2, coupler 3 and rocker 4.
    fn four_bar(ground: i64, crank: i64, coupler: i64, rocker: i64) -> Vec<Constraint> {
        let mut out = vec![Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY }];
        out.extend(pin("A", 1, 0, 2, 0));
        out.extend(pin("B", 2, crank, 3, 0));
        out.extend(pin("C", 3, coupler, 4, rocker));
        out.extend(pin("D", 1, ground, 4, 0));
        out
    }
    fn turned(x: f64, y: f64, angle: f64) -> Placement {
        Placement::new(DQuat::from_rotation_z(angle), DVec3::new(x, y, 0.0))
    }
    /// The pose of a four-bar at crank angle `t`, on the side `side` of the diagonal.
    fn posed([g, a, b, c]: [f64; 4], t: f64, side: f64) -> Poses {
        let p = DVec3::new(a * t.cos(), a * t.sin(), 0.0);
        let ground = DVec3::new(g, 0.0, 0.0);
        let d = ground - p;
        let along = (b * b - c * c + d.length_squared()) / (2.0 * d.length());
        let up = (b * b - along * along).sqrt() * side;
        let u = d.normalize();
        let r = p + u * along + DVec3::new(-u.y, u.x, 0.0) * up;
        let toward = |v: DVec3| v.y.atan2(v.x);
        BTreeMap::from([
            (body(1), Placement::IDENTITY),
            (body(2), turned(0.0, 0.0, t)),
            (body(3), turned(p.x, p.y, toward(r - p))),
            (body(4), turned(g, 0.0, toward(r - ground))),
        ])
    }
    fn near(a: &Poses, b: &Poses) {
        let (turn, shift) = apart(a, b);
        assert!(turn < 1e-6 && shift < 1e-6, "{turn} {shift}\n{a:?}\n{b:?}");
    }

    /// A crank-rocker driven right round, in big jumps, each way and from each side: the
    /// rocker always ends where the closed form of its own side puts it.
    #[test]
    fn a_four_bar_keeps_its_side_all_the_way_round() {
        let size = [100.0, 30.0, 90.0, 70.0];
        let links = four_bar(100, 30, 90, 70);
        for side in [1.0, -1.0] {
            let mut at = posed(size, 0.5, side);
            let mut angle_now = 0.5_f64.to_degrees();
            let with = |degrees: f64| {
                let mut cs = links.clone();
                cs.push(angle(degrees));
                cs
            };
            for to in [120.0, -120.0, 0.0, 170.0, -45.0] {
                let (before, after) = (with(angle_now), with(to));
                at = followed(&at, Some(&before), &Mated::free(&after), &Heading::default()).unwrap().poses;
                near(&at, &posed(size, f64::to_radians(to), side));
                angle_now = to;
            }
            // The same by dragging the crank.
            let drag = dragged(
                &at,
                &Mated::free(&links),
                &body(2),
                turned(0.0, 0.0, f64::to_radians(75.0)),
                &Heading::default(),
            )
            .unwrap()
            .poses;
            near(&drag, &posed(size, f64::to_radians(75.0), side));
        }
    }

    /// A parallelogram folds flat at 180 degrees, where it could cross over. Driven through,
    /// its coupler stays parallel to the ground.
    #[test]
    fn a_parallelogram_does_not_cross_at_its_dead_centre() {
        let mut before = four_bar(80, 30, 80, 30);
        let mut after = before.clone();
        before.push(angle(150.0));
        after.push(angle(-150.0));
        let at = posed([80.0, 30.0, 80.0, 30.0], f64::to_radians(150.0), 1.0);
        let out = followed(&at, Some(&before), &Mated::free(&after), &Heading::default()).unwrap().poses;
        near(
            &out,
            &BTreeMap::from([
                (body(1), Placement::IDENTITY),
                (body(2), turned(0.0, 0.0, f64::to_radians(-150.0))),
                (body(3), turned(30.0 * f64::to_radians(-150.0).cos(), 30.0 * f64::to_radians(-150.0).sin(), 0.0)),
                (body(4), turned(80.0, 0.0, f64::to_radians(-150.0))),
            ]),
        );
    }

    /// A slider pulled 8 mm along its rail and 3 mm off it goes the 8 mm: the rail takes the rest,
    /// and a pull straight off the rail moves nothing.
    #[test]
    fn a_slider_pulled_off_its_rail_still_slides() {
        let (crank, rod) = (30.0_f64, 80.0_f64);
        let posed = |x: f64| {
            // The crank's side of the line stays: its pin is above the rail.
            let c = (x * x + crank * crank - rod * rod) / (2.0 * x * crank);
            let t = c.acos();
            let p = DVec3::new(crank * t.cos(), crank * t.sin(), 0.0);
            BTreeMap::from([
                (body(1), Placement::IDENTITY),
                (body(2), turned(0.0, 0.0, t)),
                (body(3), turned(p.x, p.y, (-p.y).atan2(x - p.x))),
                (body(4), turned(x, 0.0, 0.0)),
            ])
        };
        let mut links =
            vec![Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY }];
        links.extend(pin("A", 1, 0, 2, 0));
        links.extend(pin("B", 2, 30, 3, 0));
        links.extend(pin("E", 3, 80, 4, 0));
        let front = || LocalPlane { normal: [0, 1, 0], offset: q(0) };
        links.push(Constraint::Parallel {
            mate: "Rail".into(),
            a: body(1),
            b: body(4),
            plane_a: front(),
            plane_b: front(),
            sign: 1,
            along: Some(Along::Distance(0.0)),
        });
        let start = posed(-60.0);
        for (dx, dy, tolerance) in [(-8.0, 0.0, 1e-6), (-8.0, 3.0, 1e-6), (5.0, -2.0, 1e-6), (0.0, 3.0, 1e-5)] {
            let out = dragged(&start, &Mated::free(&links), &body(4), turned(-60.0 + dx, dy, 0.0), &Heading::default())
                .unwrap()
                .poses;
            let (turn, shift) = apart(&out, &posed(-60.0 + dx));
            assert!(turn < tolerance && shift < tolerance, "({dx}, {dy}): {turn} {shift}\n{out:?}");
        }
    }

    fn pull(at: Went, links: &[Constraint], which: u32, by: Pull) -> Went {
        let (went, left) = pulled(&at.poses, &Mated::free(links), &body(which), &by, &at.heading).unwrap();
        assert_eq!(left, Freedom::Asked, "{by:?}");
        assert!(certify(&went.poses, &Mated::free(links)).is_ok());
        went
    }

    /// A crank pulled by its pin turns to face the pointer, however far off that is, and the loop
    /// goes with it on its own side. Pulled by its middle the coupler takes the crank along.
    #[test]
    fn a_pulled_crank_turns_towards_the_pointer() {
        let size = [100.0, 30.0, 90.0, 70.0];
        let links = four_bar(100, 30, 90, 70);
        for side in [1.0, -1.0] {
            let mut at = Went::from(posed(size, 0.5, side));
            for (degrees, far) in [(75.0, 400.0), (170.0, 31.0), (-60.0, 5.0)] {
                let to = turned(0.0, 0.0, f64::to_radians(degrees)).apply(DVec3::X * far);
                at = pull(at, &links, 2, Pull::point(DVec3::X * 30.0, to));
                let (turn, shift) = apart(&at.poses, &posed(size, f64::to_radians(degrees), side));
                assert!(turn < 1e-3 && shift < 0.05, "{degrees}: {turn} {shift}");
            }
            let wanted = posed(size, 0.9, side);
            let middle = DVec3::X * 45.0;
            let at = pull(at, &links, 3, Pull::point(middle, posed(size, -0.4, side)[&body(3)].apply(middle)));
            let at = pull(at, &links, 3, Pull::point(middle, wanted[&body(3)].apply(middle)));
            near(&at.poses, &wanted);
        }
    }

    /// A slider pulled out to where its crank and rod lie in line stops there, and pulled back in
    /// takes the crank on round.
    #[test]
    fn a_pulled_slider_takes_its_crank_past_the_dead_centre() {
        let mut links =
            vec![Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY }];
        links.extend(pin("A", 1, 0, 2, 0));
        links.extend(pin("B", 2, 30, 3, 0));
        links.extend(pin("E", 3, 80, 4, 0));
        let front = || LocalPlane { normal: [0, 1, 0], offset: q(0) };
        links.push(Constraint::Parallel {
            mate: "Rail".into(),
            a: body(1),
            b: body(4),
            plane_a: front(),
            plane_b: front(),
            sign: 1,
            along: Some(Along::Distance(0.0)),
        });
        let t = 1.0_f64;
        let p = DVec3::new(30.0 * t.cos(), 30.0 * t.sin(), 0.0);
        let x = p.x + (6400.0 - p.y * p.y).sqrt();
        let mut at = Went::from(BTreeMap::from([
            (body(1), Placement::IDENTITY),
            (body(2), turned(0.0, 0.0, t)),
            (body(3), turned(p.x, p.y, (-p.y).atan2(x - p.x))),
            (body(4), turned(x, 0.0, 0.0)),
        ]));
        for to in [105.0, 109.0, 125.0, 108.0, 100.0] {
            at = pull(at, &links, 4, Pull::point(DVec3::ZERO, DVec3::new(to, 9.0, 0.0)));
            let reached = at.poses[&body(4)].translation;
            assert!((reached.x - f64::min(to, 110.0)).abs() < 1e-3, "{to}: {reached}");
        }
        assert!((at.poses[&body(2)].rotation * DVec3::X).y < -0.1, "it went on round: {:?}", at.poses[&body(2)]);
        // Drawn in line, with no way it was going, it comes in either way round.
        let flat = Went::from(BTreeMap::from([
            (body(1), Placement::IDENTITY),
            (body(2), turned(0.0, 0.0, 0.0)),
            (body(3), turned(30.0, 0.0, 0.0)),
            (body(4), turned(110.0, 0.0, 0.0)),
        ]));
        let at = pull(flat, &links, 4, Pull::point(DVec3::ZERO, DVec3::X * 90.0));
        assert!((at.poses[&body(4)].translation.x - 90.0).abs() < 1e-6, "{:?}", at.poses);
    }

    /// A part on a plane slides in it without turning, whatever point it is held by. Turned, it
    /// turns about that point, by as much as the plane lets it. What is held whole does nothing.
    #[test]
    fn a_part_on_a_plane_slides_and_turns_where_it_is_held() {
        let ground = Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY };
        let face = || LocalPlane { normal: [0, 0, 1], offset: q(0) };
        let on = Constraint::Parallel {
            mate: "On".into(),
            a: body(1),
            b: body(2),
            plane_a: face(),
            plane_b: face(),
            sign: 1,
            along: Some(Along::Distance(0.0)),
        };
        let links = [ground, on];
        let start = BTreeMap::from([(body(1), Placement::IDENTITY), (body(2), turned(5.0, 6.0, 0.3))]);
        let grip = DVec3::new(20.0, -10.0, 4.0);
        let held = start[&body(2)].apply(grip);
        let slid = pull(start.clone().into(), &links, 2, Pull::point(grip, held + DVec3::new(12.0, -7.0, 30.0)));
        let (turn, shift) =
            apart(&slid.poses, &BTreeMap::from([(body(1), Placement::IDENTITY), (body(2), turned(17.0, -1.0, 0.3))]));
        assert!(turn < 1e-5 && shift < 1e-4, "{turn} {shift}");
        // Seen at a slant, the point held comes under the pointer: on its line and on the plane.
        let line = [DVec3::new(60.0, -90.0, 80.0), DVec3::new(-0.3, 0.9, -0.7), DVec3::new(-0.3, 0.8, -0.8)];
        let seen = pull(start.clone().into(), &links, 2, Pull::line(grip, line)).poses[&body(2)];
        let from = seen.apply(grip) - line[0];
        assert!(from.cross(line[1].normalize()).length() < 1e-6, "{seen:?}");
        assert!(seen.translation.z.abs() < 1e-9 && (seen.rotation - start[&body(2)].rotation).length() < 1e-6);
        let turn = [DVec3::Z * 1.7, DVec3::X * 0.1];
        let tilted = Pull::turn(grip, DQuat::IDENTITY, [DVec3::ZERO; 2], turn);
        let spun = pull(start.clone().into(), &links, 2, tilted).poses[&body(2)];
        assert!(spun.apply(grip).distance(held) < 1e-3, "about the point held: {spun:?}");
        assert!((spun.rotation * DVec3::X).y > 0.98, "{spun:?}");
        let (went, left) = pulled(
            &start,
            &Mated::free(&links),
            &body(1),
            &Pull::point(DVec3::ZERO, DVec3::X * 9.0),
            &Heading::default(),
        )
        .unwrap();
        assert_eq!(left, Freedom::None);
        near(&went.poses, &start);
    }

    /// A loop whose crank cannot go round stops, names its mates and moves nothing; a drag
    /// past the same place stops there.
    #[test]
    fn a_loop_that_cannot_get_there_says_so() {
        let size = [100.0, 60.0, 50.0, 40.0];
        let links = four_bar(100, 60, 50, 40);
        let at = posed(size, 0.6, 1.0);
        let with = |degrees: f64| {
            let mut cs = links.clone();
            cs.push(angle(degrees));
            cs
        };
        let after = with(170.0);
        let refusal =
            followed(&at, Some(&with(0.6_f64.to_degrees())), &Mated::free(&after), &Heading::default()).unwrap_err();
        assert!(refusal.message.contains("Crank cannot get there"), "{refusal}");
        assert!(["A", "B", "C", "D", "Crank"].iter().all(|m| refusal.mates.contains(&(*m).to_owned())), "{refusal:?}");
        let stopped =
            dragged(&at, &Mated::free(&links), &body(2), turned(0.0, 0.0, 2.9), &Heading::default()).unwrap().poses;
        assert!(certify(&stopped, &Mated::free(&links)).is_ok());
        assert!(apart(&at, &stopped).0 > 0.05, "it goes as far as it can");
    }

    /// `cs` driven from `at` by one constraint to the values in turn, each a change of its own
    /// that knows only the pose and the heading the one before left. `check` sees every pose.
    fn driven(
        cs: &[Constraint],
        at: Poses,
        value: impl Fn(f64) -> Constraint,
        values: impl IntoIterator<Item = f64>,
        mut check: impl FnMut(f64, &Poses),
    ) {
        let with = |v: f64| cs.iter().cloned().chain([value(v)]).collect::<Vec<_>>();
        let mut values = values.into_iter();
        let mut now = values.next().unwrap();
        let mut went = Went::from(at);
        for next in values {
            let (before, after) = (with(now), with(next));
            went = followed(&went.poses, Some(&before), &Mated::free(&after), &went.heading)
                .unwrap_or_else(|r| panic!("{now} to {next}: {r}"));
            check(next, &went.poses);
            now = next;
        }
    }
    fn crank(degrees: f64) -> Constraint {
        angle((degrees + 180.0).rem_euclid(360.0) - 180.0)
    }
    /// From `from` by `step` degrees, `count` times.
    fn sweep(from: f64, step: f64, count: i32) -> impl Iterator<Item = f64> {
        (0..=count).map(move |i| from + step * f64::from(i))
    }
    /// How near a loop's closed form it has to come. Where it lies flat its mates hold a millionth
    /// off it too, and only there.
    fn held(found: &Poses, wanted: &Poses, flat: bool, what: &str) {
        let (turn, shift) = apart(found, wanted);
        let most = if flat { 1e-4 } else { 1e-6 };
        assert!(turn < most && shift < 100.0 * most, "{what}: {turn} {shift}\n{found:?}\n{wanted:?}");
    }
    fn flat(degrees: f64) -> bool {
        (degrees / 180.0 - (degrees / 180.0).round()).abs() < 1e-9
    }
    /// The side of a loop that lies flat at `folds` (0, 180 or both), `degrees` on from the half
    /// turn it is on side 1 in: it goes to its other side at each.
    fn side(degrees: f64, folds: [bool; 2]) -> f64 {
        let half = (degrees / 180.0).floor() as i64;
        let passed = |k: i64| i64::from(folds[(k.rem_euclid(2)) as usize]);
        let count: i64 = if half >= 0 { (1..=half).map(passed).sum() } else { (half + 1..=0).map(passed).sum() };
        if count % 2 == 0 { 1.0 } else { -1.0 }
    }

    /// Loops that lie flat at a dead centre, driven in steps that land on it, over it and next to
    /// it, right round and back: each goes on smoothly, as its closed form does. The pose only
    /// has the loop's place there; a wrong turn shows in its speed first, one step on.
    #[test]
    fn a_loop_goes_on_through_its_dead_centres() {
        // A parallelogram lies flat at 0 and 180, the others at 180 only.
        for (size, folds) in
            [([80, 30, 80, 30], [true, true]), ([100, 40, 90, 50], [false, true]), ([70, 45, 65, 50], [false, true])]
        {
            let links = four_bar(size[0], size[1], size[2], size[3]);
            let form = size.map(|v| v as f64);
            for (step, from, count) in [(6.0, 90.0, 80), (45.0, 45.0, 12), (90.0, 90.0, 6), (0.25, 175.0, 40)] {
                let values = sweep(from, step, count).chain(sweep(from + step * f64::from(count - 1), -step, count));
                let start = posed(form, from.to_radians(), side(from, folds));
                let (mut last, mut was) = (start.clone(), from);
                driven(&links, start, crank, values, |v, pose| {
                    let wanted = posed(form, v.to_radians(), side(v, folds));
                    held(pose, &wanted, flat(v), &format!("{size:?} by {step} at {v}"));
                    let speed = |a: &Poses, b: &Poses, i: u32| {
                        2.0 * (a[&body(i)].rotation.inverse() * b[&body(i)].rotation).normalize().z
                    };
                    let before = posed(form, was.to_radians(), side(was, folds));
                    for i in [3, 4] {
                        let (found, wanted) = (speed(&last, pose, i).abs(), speed(&before, &wanted, i).abs());
                        assert!((found - wanted).abs() < 2e-4, "{size:?} bar {i} at {v}: {found} not {wanted}");
                    }
                    (last, was) = (pose.clone(), v);
                });
            }
        }
    }

    /// A drive that turns back at the dead centre takes the loop back the way it came, after a
    /// rest there too.
    #[test]
    fn a_loop_that_turns_back_at_its_dead_centre_retraces_its_path() {
        for size in [[80, 30, 80, 30], [100, 40, 90, 50]] {
            let links = four_bar(size[0], size[1], size[2], size[3]);
            let form = size.map(|v| v as f64);
            let values = [150.0, 165.0, 180.0, 180.0, 174.0, 150.0, 180.0, 160.0];
            driven(&links, posed(form, f64::to_radians(150.0), 1.0), crank, values, |v, pose| {
                held(pose, &posed(form, v.to_radians(), 1.0), flat(v), &format!("{size:?} at {v}"));
            });
        }
    }

    /// Two loops on one crank that lie flat together, and a part turning free on the ground: each
    /// loop goes its own way on, and what is free does not start to move.
    #[test]
    fn two_loops_that_share_a_crank_both_go_on() {
        let mut links = four_bar(80, 30, 80, 30);
        // The second loop: ground pin at 100, coupler 5 of 90 on the crank's far hole at 40, rocker 6.
        links.extend(pin("E", 2, 40, 5, 0));
        links.extend(pin("F", 5, 90, 6, 50));
        links.extend(pin("G", 1, 100, 6, 0));
        links.extend(pin("H", 6, 0, 7, 0));
        let both = |degrees: f64| {
            let mut out = posed([80.0, 30.0, 80.0, 30.0], degrees.to_radians(), side(degrees, [true, true]));
            let mut other = posed([100.0, 40.0, 90.0, 50.0], degrees.to_radians(), side(degrees, [false, true]));
            out.insert(body(5), other.remove(&body(3)).unwrap());
            out.insert(body(6), other.remove(&body(4)).unwrap());
            out.insert(body(7), turned(100.0, 0.0, 0.4));
            out
        };
        driven(&links, both(90.0), crank, sweep(90.0, 5.0, 80).chain(sweep(485.0, -5.0, 80)), |v, pose| {
            held(pose, &both(v), flat(v), &format!("two loops at {v}"));
        });

        // The same out of the dead centre when the free part was turning as they came there: they
        // go on the way they went, and it stays where it was left.
        let (at, mut before) = (both(180.0), both(179.0));
        before.insert(body(7), turned(100.0, 0.0, 0.3));
        let mut heading = Heading::default();
        heading.add(&at, &gone(&before, &at));
        let with = |v: f64| links.iter().cloned().chain([crank(v)]).collect::<Vec<_>>();
        for v in [186.0, 174.0] {
            let went = followed(&at, Some(&with(180.0)), &Mated::free(&with(v)), &heading).unwrap();
            held(&went.poses, &both(v), false, &format!("out to {v}"));
        }
    }

    /// The links of a slider-crank, its slider 4 on the X axis.
    fn slider_crank(crank: i64, rod: i64) -> Vec<Constraint> {
        let mut out = vec![Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY }];
        out.extend(pin("A", 1, 0, 2, 0));
        out.extend(pin("B", 2, crank, 3, 0));
        out.extend(pin("E", 3, rod, 4, 0));
        let front = || LocalPlane { normal: [0, 1, 0], offset: q(0) };
        out.push(Constraint::Parallel {
            mate: "Rail".into(),
            a: body(1),
            b: body(4),
            plane_a: front(),
            plane_b: front(),
            sign: 1,
            along: Some(Along::Distance(0.0)),
        });
        out
    }
    /// Its pose at crank angle `t`, on the side `side` of the rod.
    fn slid(crank: f64, rod: f64, t: f64, side: f64) -> Poses {
        let p = DVec3::new(crank * t.cos(), crank * t.sin(), 0.0);
        let x = p.x + side * (rod * rod - p.y * p.y).max(0.0).sqrt();
        BTreeMap::from([
            (body(1), Placement::IDENTITY),
            (body(2), turned(0.0, 0.0, t)),
            (body(3), turned(p.x, p.y, (-p.y).atan2(x - p.x))),
            (body(4), turned(x, 0.0, 0.0)),
        ])
    }

    /// A slider-crank through both ends of its stroke by its crank, one whose rod is as long as
    /// its crank and lies flat halfway, and one pushed by its slider to the end of the stroke and
    /// drawn back.
    #[test]
    fn a_slider_crank_goes_through_its_dead_centres() {
        driven(
            &slider_crank(30, 80),
            slid(30.0, 80.0, 0.5, 1.0),
            crank,
            [0.5_f64.to_degrees()].into_iter().chain(sweep(30.0, 10.0, 80)),
            |v, pose| {
                held(pose, &slid(30.0, 80.0, v.to_radians(), 1.0), false, &format!("the crank at {v}"));
            },
        );
        let folded = |v: f64| if v.to_radians().cos() >= 0.0 { 1.0 } else { -1.0 };
        driven(&slider_crank(40, 40), slid(40.0, 40.0, 0.0, 1.0), crank, sweep(0.0, 10.0, 80), |v, pose| {
            let at = (v / 90.0).rem_euclid(2.0);
            held(
                pose,
                &slid(40.0, 40.0, v.to_radians(), folded(v)),
                (at - 1.0).abs() < 1e-9,
                &format!("equal links at {v}"),
            );
        });
        let across = |x: f64| Constraint::Parallel {
            mate: "Stroke".into(),
            a: body(1),
            b: body(4),
            plane_a: LocalPlane { normal: [1, 0, 0], offset: q(0) },
            plane_b: LocalPlane { normal: [1, 0, 0], offset: q(0) },
            sign: 1,
            along: Some(Along::Distance(x)),
        };
        // From 100 out to the end at 110, back, and in to the other end at 50.
        let turn = |x: f64| ((x * x + 900.0 - 6400.0) / (60.0 * x)).clamp(-1.0, 1.0).acos();
        let strokes = [100.0, 105.0, 110.0, 108.0, 90.0, 60.0, 50.0, 50.5, 70.0, 110.0, 100.0];
        driven(&slider_crank(30, 80), slid(30.0, 80.0, turn(100.0), 1.0), across, strokes, |x, pose| {
            held(pose, &slid(30.0, 80.0, turn(x), 1.0), x == 110.0 || x == 50.0, &format!("the slider at {x}"));
        });
    }

    /// Four-bars of any size whose crank goes right round, played on, back and on again in steps
    /// of any length: always the closed form's own side, which changes only where a loop lies
    /// flat. Every third one does.
    #[test]
    fn any_loop_follows_its_closed_form() {
        let mut seed = 0x2545_f491_u64;
        let mut any = |lo: i64, hi: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            lo + ((seed >> 33) as i64).rem_euclid(hi - lo + 1)
        };
        let mut made = 0;
        while made < 12 {
            let (crank_length, coupler, rocker) = (any(20, 40), any(45, 120), any(45, 120));
            let ground = if made % 3 == 0 { coupler + rocker - crank_length } else { any(45, 140) };
            let round = ground + crank_length <= coupler + rocker && ground - crank_length >= (coupler - rocker).abs();
            let folds = [ground - crank_length == (coupler - rocker).abs(), ground + crank_length == coupler + rocker];
            let inside = [ground - crank_length - (coupler - rocker).abs(), coupler + rocker - ground - crank_length];
            // One that nearly lies flat turns fast there, which the size of a step does not see.
            if !round || (0..2).any(|k| !folds[k] && inside[k] < 4) {
                continue;
            }
            made += 1;
            let size = [ground, crank_length, coupler, rocker];
            let (links, form) = (four_bar(ground, crank_length, coupler, rocker), size.map(|v| v as f64));
            let step = any(1, 60) as f64;
            let count = ((720.0 / step) as i32).min(90);
            // Every sweep comes to 180 from a whole number of its steps.
            let from = 180.0 - step * (90.0 / step).ceil();
            let end = from + step * f64::from(count);
            let values = sweep(from, step, count).chain(sweep(end, -step, 2 * count).skip(1));
            let start = posed(form, from.to_radians(), side(from, folds));
            driven(&links, start, crank, values, |v, pose| {
                held(
                    pose,
                    &posed(form, v.to_radians(), side(v, folds)),
                    flat(v),
                    &format!("{size:?} by {step} at {v}"),
                );
            });
        }
    }

    /// A mate that is new and far off is taken up by the loop as it is: the crank turns there and
    /// the rocker stays on its side.
    #[test]
    fn a_new_mate_keeps_the_loop_the_way_round_it_is() {
        let size = [100.0, 30.0, 90.0, 70.0];
        let mut links = four_bar(100, 30, 90, 70);
        links.push(angle(-150.0));
        for side in [1.0, -1.0] {
            let at = posed(size, 0.5, side);
            let went = followed(&at, None, &Mated::free(&links), &Heading::default()).unwrap();
            near(&went.poses, &posed(size, f64::to_radians(-150.0), side));
        }
    }
}
