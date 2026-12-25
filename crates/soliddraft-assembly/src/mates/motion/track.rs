//! Driving a closed loop without changing its assembly mode.
//!
//! The mates of a four-bar or a slider-crank hold in more than one arrangement: with the
//! crank where it is, the other links can sit on either side. A solve from far away may
//! land in either. So a loop is driven in short steps from where it is, each step starting
//! from where the last two point, and a step whose answer is not near that start is halved
//! and tried again. Motion is continuous, so the loop stays in the arrangement it was in,
//! through a dead centre too when it was moving into it.
//!
//! The same steps carry the turns of coupled joints. A gear, screw or rack asks how far its
//! joint has turned in all, and a pose shows that only to within a whole turn. Steps too
//! short to hide a turn count them, so a coupled part may turn any number of times in one
//! change.

use super::super::Mechanism;
use super::super::bodies::Rule;
use super::*;

/// The most any body may turn in one step, in radians.
const TURN: f64 = 0.35;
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

type Poses = BTreeMap<Body, Placement>;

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
fn spread(pose: &Poses, ties: &Ties) -> Poses {
    let mut out = pose.clone();
    ties.spread(&mut out);
    out
}

/// The most one body turns and moves between two poses, in radians and millimetres.
fn apart(a: &Poses, b: &Poses) -> (f64, f64) {
    a.iter().filter_map(|(body, p)| Some((p, b.get(body)?))).fold((0.0, 0.0), |(turn, shift), (p, q)| {
        let to = if p.rotation.dot(q.rotation) < 0.0 { -q.rotation } else { q.rotation };
        (turn.max(2.0 * (p.rotation - to).length()), shift.max(p.translation.distance(q.translation)))
    })
}

/// Where `at` goes next, `ratio` times as far as it came from `from`.
fn onward(from: &Poses, at: &Poses, ratio: f64) -> Poses {
    at.iter()
        .map(|(body, p)| {
            let Some(q) = from.get(body) else { return (body.clone(), *p) };
            let mut turn = (p.rotation * q.rotation.inverse()).normalize();
            if turn.w < 0.0 {
                turn = -turn;
            }
            let v = turn.xyz();
            let sine = v.length();
            let half = libm::atan2(sine, turn.w) * ratio;
            let turn = if sine > 0.0 {
                let v = v * (libm::sin(half) / sine);
                DQuat::from_xyzw(v.x, v.y, v.z, libm::cos(half))
            } else {
                DQuat::IDENTITY
            };
            let shift = p.translation + (p.translation - q.translation) * ratio;
            (body.clone(), Placement::new((turn * p.rotation).normalize(), shift))
        })
        .collect()
}

/// Walks from `start`, a pose the constraints hold at 0, towards 1 in steps of at most
/// `1 / steps`. `at` gives the constraints at a point on the way and may move the pose a
/// step starts from. Every step counts the coupled joints' turns on from the one before.
/// Returns the last pose reached and how far along it is.
fn walk(
    start: &Poses,
    mated: &Mated,
    steps: usize,
    halvings: i32,
    at: impl Fn(f64, &mut Poses) -> Vec<Constraint>,
) -> (Poses, f64) {
    let longest = 1.0 / steps.max(1) as f64;
    let shortest = longest * 0.5_f64.powi(halvings);
    let (mut pose, mut reached) = (start.clone(), 0.0);
    let mut last: Option<(Poses, f64)> = None;
    let mut turns: Vec<Option<[f64; 2]>> = Vec::new();
    // Nothing says which way the loop moves yet, so the first step is a short one.
    let mut length = longest * 0.25;
    while reached < 1.0 {
        let step = length.min(1.0 - reached);
        let mut guess = match &last {
            Some((from, over)) => onward(from, &pose, step / over),
            None => pose.clone(),
        };
        let expected = apart(&pose, &guess).0;
        let to = if step >= 1.0 - reached { 1.0 } else { reached + step };
        let mut cs = at(to, &mut guess);
        for (c, turns) in cs.iter_mut().zip(&turns) {
            if let (Some(now), Some(turns)) = (counted(c), turns) {
                *now = *turns;
            }
        }
        let own = mated.with(&cs);
        for c in &cs {
            if let Constraint::Origin { body, axes, at, .. } = c
                && let Some(p) = guess.get_mut(body)
            {
                p.translation = at.translation;
                if *axes {
                    p.rotation = at.rotation;
                }
            }
        }
        let next = relax(&guess, spread(&guess, own.ties), &own).ok().filter(|next| {
            let steady = last.is_none() || apart(&guess, next).0 <= 0.5 * expected + 0.05;
            apart(&pose, next).0 <= TURN && steady
        });
        match next {
            Some(next) => {
                count_turns(&mut cs, &spread(&next, mated.ties));
                turns = cs.iter_mut().map(|c| counted(c).copied()).collect();
                last = Some((std::mem::replace(&mut pose, next), step));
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
    (pose, reached)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    if t >= 1.0 { b } else { a + (b - a) * t }
}
fn between(a: &BigRational, b: &BigRational, t: f64) -> Option<BigRational> {
    match t {
        t if t <= 0.0 => Some(a.clone()),
        t if t >= 1.0 => Some(b.clone()),
        t => solver::exact(lerp(solver::nearest(a), solver::nearest(b), t)),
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

/// Solves `mated` from `bodies`, which held `before`: the same mates with other values. A
/// closed loop or coupled joints whose values changed follow them there; what stops on the
/// way is refused, saying where.
pub(in crate::mates) fn followed(bodies: &Poses, before: &[Constraint], mated: &Mated) -> Result<Poses, MateRefusal> {
    if before.len() != mated.constraints.len() {
        return super::solve(bodies, mated);
    }
    grouped(bodies, mated, |b, own, which| {
        let direct = || numeric(b, own).map_err(|r| if mated.explain { explained(b, own, r) } else { r });
        let from = chosen(before, which);
        let same = |t: f64| -> Option<Vec<Constraint>> {
            from.iter().zip(own.constraints).map(|(p, q)| constraint_between(p, q, t)).collect()
        };
        let follows = from != own.constraints && (closed(b, own) || coupled(own));
        let driven = follows && same(0.0).is_some() && same(0.5).is_some();
        if !driven || certify(b, &own.with(&from)).is_err() {
            return direct();
        }
        let steps = steps(&from, own.constraints);
        let (pose, reached) = walk(b, own, steps, HALVINGS, |t, _| same(t).expect("checked"));
        if reached >= 1.0 {
            return Ok(pose);
        }
        // Without a loop to say which way round it is, mates that cannot hold are named.
        if !closed(b, own) {
            direct()?;
        }
        let changed: BTreeSet<&str> =
            from.iter().zip(own.constraints).filter(|(p, q)| p != q).map(|(_, q)| q.mate()).collect();
        let changed: Vec<&str> = changed.into_iter().collect();
        let refusal = refused(own.constraints, RefusalCode::Uncertified, "");
        let message = format!(
            "{} cannot get there: {} {:.0}% of the way",
            changed.join(", "),
            if closed(b, own) { "the loop its parts are in stops" } else { "its parts stop" },
            reached * 100.0
        );
        Err(MateRefusal { message, ..refusal })
    })
}

/// Drags `body` towards `target` in the root's frame from `bodies`, where the mates hold,
/// when it is in a closed loop or a coupling: the pose nearest the wish reached without a
/// jump. `None` when it is in neither, or nothing in it turns.
pub(in crate::mates) fn dragged(bodies: &Poses, mated: &Mated, body: &Body, target: Placement) -> Option<Poses> {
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
        let (pose, reached) = walk(&b, &own, steps, halvings, |t, _| wish(t, which));
        if reached > 0.0 {
            best = Some(pose);
            break;
        }
    }
    // Nothing the loop allows meets the wish: carry the body along and let the mates
    // correct everything together.
    let pose = best.unwrap_or_else(|| {
        let carried = walk(&b, &own, steps, halvings, |t, guess| {
            guess.insert(body.clone(), toward(t));
            cs.clone()
        });
        let target = Placement::new(to, target.translation);
        pulled(carried.0, &own, body, start.translation, target, slide / steps as f64)
    });
    let mut out = bodies.clone();
    out.extend(pose);
    Some(out)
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
    use super::*;
    use crate::path::ComponentId;

    fn body(i: u32) -> Body {
        ComponentId(i).into()
    }
    fn q(v: i64) -> BigRational {
        BigRational::from_integer(v.into())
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
                at = followed(&at, &before, &Mated::free(&after)).unwrap();
                near(&at, &posed(size, f64::to_radians(to), side));
                angle_now = to;
            }
            // The same by dragging the crank.
            let drag = dragged(&at, &Mated::free(&links), &body(2), turned(0.0, 0.0, f64::to_radians(75.0))).unwrap();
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
        let out = followed(&at, &before, &Mated::free(&after)).unwrap();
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
            let out = dragged(&start, &Mated::free(&links), &body(4), turned(-60.0 + dx, dy, 0.0)).unwrap();
            let (turn, shift) = apart(&out, &posed(-60.0 + dx));
            assert!(turn < tolerance && shift < tolerance, "({dx}, {dy}): {turn} {shift}\n{out:?}");
        }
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
        let refusal = followed(&at, &with(0.6_f64.to_degrees()), &Mated::free(&after)).unwrap_err();
        assert!(refusal.message.contains("Crank cannot get there"), "{refusal}");
        assert!(["A", "B", "C", "D", "Crank"].iter().all(|m| refusal.mates.contains(&(*m).to_owned())), "{refusal:?}");
        let stopped = dragged(&at, &Mated::free(&links), &body(2), turned(0.0, 0.0, 2.9)).unwrap();
        assert!(certify(&stopped, &Mated::free(&links)).is_ok());
        assert!(apart(&at, &stopped).0 > 0.05, "it goes as far as it can");
    }
}
