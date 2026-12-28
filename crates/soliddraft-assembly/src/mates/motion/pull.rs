//! Bringing a point of a part, or its turn, as near where it is pulled as the mates allow.
//!
//! What is asked is three numbers, where a point goes or how a part turns, and the mates are
//! equations that hold all the way. So each step goes along what the mates leave free, by as much
//! as brings what is asked nearest to first order, and is then put back on the mates: the
//! Gauss-Newton method on the poses the mates allow (Absil, Mahony and Sepulchre, *Optimization
//! Algorithms on Matrix Manifolds*, chapters 4 and 8). A crank turns because turning is the only
//! way its handle has, and what it drives goes with it.
//!
//! Many answers can bring a point to one place, so two rules choose. A part that can come there
//! without turning does not turn, and one that can turn about the point held does not slide.
//! Among what is left, the parts move as little as they can.
//!
//! Steps are short, so a loop stays the way round it is, and where both ways along a loop come
//! nearer, as at a dead centre, it goes on the way it was going ([`super::heading`]).

use super::super::pull::{Freedom, Pull};
use super::heading::{Way, gone, moved, plus, times, turning};
use super::track::{Poses, STRIDE, TURN, apart, pinned, spread};
use super::*;
use glam::DMat3;
use std::cell::RefCell;

/// The most steps of one pull.
const STEPS: usize = 48;
/// How often a step is halved.
const HALVINGS: usize = 7;
/// Millimetres within which a point has come where it is pulled. A turn counts by how far it
/// takes the point held.
const THERE: f64 = 1e-8;
/// The most times farther the point held goes in one pull than it was from where it is asked.
const FARTHEST: f64 = 30.0;
/// A step shorter than this towards what the mates do not let the part reach is the last.
const STILL: f64 = 1e-4;
/// Radians the parts have to turn back before they are going another way. At the end of a stroke the
/// steps go a little to and fro.
const SLIGHT: f64 = 2e-3;
/// How firmly the rows are held while a way along them is looked for, squared.
const HELD: f64 = 1e-9;
/// What damps a way that brings the part nearer only by one part going far, as along a table seen
/// from its edge.
const FAINT: f64 = 1e-6;

/// A step along what the mates leave free.
struct Step {
    way: Way,
    /// How far it takes what is asked, and what is then missing, in millimetres.
    gains: f64,
    misses: f64,
    /// Whether anything moves the numbers asked for at all, whichever way.
    free: bool,
}

/// How far `at` is from what `pull` asks: millimetres, or radians times `reach`.
fn gap(pull: &Pull, at: &Placement, reach: f64) -> DVec3 {
    let Some(to) = pull.rotation() else { return pull.offset(at).map_or(DVec3::ZERO, |(by, _)| by) };
    let turn = (to * at.rotation.inverse()).normalize();
    let turn = if turn.w < 0.0 { -turn } else { turn };
    let sine = turn.xyz().length();
    let long = if sine > 0.0 { 2.0 * libm::atan2(sine, turn.w) / sine } else { 2.0 };
    turn.xyz() * long * reach
}

/// The rates of the mates at `pose`, each to its own size, with turns in units of `reach`. A stop
/// is no row: it holds one way only, and a step is put back on it.
fn rows_at(pose: &Poses, mated: &Mated, reach: f64) -> Option<Arc<Vec<sparse::Row>>> {
    let mut rows = jacobian(pose, mated, true);
    for row in &mut rows {
        row.iter_mut().filter(|(c, _)| c % sparse::MOTIONS >= 3).for_each(|(_, v)| *v /= reach);
        let size = row.iter().fold(0.0_f64, |most, (_, v)| most.max(v.abs()));
        if !row.iter().all(|(_, v)| v.is_finite()) {
            return None;
        }
        row.iter_mut().for_each(|(_, v)| *v /= size);
        if size <= 1e-9 {
            row.clear();
        }
    }
    rows.retain(|row| !row.is_empty());
    Some(Arc::new(rows))
}

/// What of the way `row` the mates' rows leave free. Damping lets through a little of what they
/// hold, and a pull asks for that however far it is out of reach, so the rows are taken out twice:
/// the second time removes the same share of the little that was left.
fn left_free(held: &LeastSquares, row: &[f64]) -> Option<Way> {
    let once = plus(row, &held.solve(&times(&held.rows, row))?, 1.0);
    Some(plus(&once, &held.solve(&times(&held.rows, &once))?, 1.0))
}

/// The ways the mates leave open at `pose` that turn something, each to turn it by a radian. Only
/// for a mechanism small enough to look at every turn in it.
fn open_turns(pose: &Poses, mated: &Mated, pattern: &Pattern) -> Vec<Way> {
    let mut out: Vec<Way> = Vec::new();
    let Some(rows) = rows_at(pose, mated, 1.0).filter(|_| pose.len() <= DENSE) else { return out };
    let Some(held) = LeastSquares::new(pattern, rows, HELD) else { return out };
    let width = pose.len() * sparse::MOTIONS;
    for column in (0..width).filter(|c| c % sparse::MOTIONS >= 3) {
        let mut row = vec![0.0; width];
        row[column] = 1.0;
        let Some(mut way) = left_free(&held, &row) else { continue };
        let turn = turning(&way);
        if turn < 1e-3 {
            continue;
        }
        way.iter_mut().for_each(|v| *v /= turn);
        let size = |v: &Way| norm_squared(v).sqrt();
        let along = |a: &Way| a.iter().zip(&way).map(|(a, b)| a * b).sum::<f64>().abs() / (size(a) * size(&way));
        if !out.iter().any(|known| along(known) > 0.999) {
            out.push(way);
        }
    }
    out
}

/// Whether the mates let `body` move at all at `pose`.
fn moves(pose: &Poses, mated: &Mated, pattern: &Pattern, body: &Body) -> bool {
    let Some(index) = pose.keys().position(|b| b == body) else { return false };
    let Some(rows) = rows_at(pose, mated, 1.0) else { return false };
    let Some(held) = LeastSquares::new(pattern, rows, HELD) else { return false };
    let first = index * sparse::MOTIONS;
    (first..first + sparse::MOTIONS).any(|column| {
        let mut row = vec![0.0; pose.len() * sparse::MOTIONS];
        row[column] = 1.0;
        left_free(&held, &row).is_some_and(|way| way[column] > 1e-6)
    })
}

/// How much of a way is the motion of the part that moves most: one when it goes alone.
fn largest_share(way: &Way) -> f64 {
    let most = way.as_chunks::<{ sparse::MOTIONS }>().0.iter().map(|w| norm_squared(w)).fold(0.0, f64::max);
    let all = norm_squared(way);
    if all > 0.0 { most / all } else { 1.0 }
}

/// The step from `pose` towards what `pull` asks of `body`.
fn toward(pose: &Poses, mated: &Mated, pattern: &Pattern, body: &Body, pull: &Pull) -> Option<Step> {
    let index = pose.keys().position(|b| b == body)?;
    let arm = pose[body].rotation * pull.grip();
    // A turn is measured by how far it takes the point held, so that it weighs as a shift does.
    let reach = arm.length().max(1.0);
    let width = pose.len() * sparse::MOTIONS;
    let first = index * sparse::MOTIONS;
    let axes = [DVec3::X, DVec3::Y, DVec3::Z];
    let along = |shift: DVec3, turn: DVec3| {
        let mut row = vec![0.0; width];
        row[first..first + 3].copy_from_slice(&shift.to_array());
        row[first + 3..first + 6].copy_from_slice(&turn.to_array());
        row
    };
    let point = |e: DVec3| along(e, arm.cross(e) / reach);
    let turn = axes.map(|e| along(DVec3::ZERO, e));
    let (asked, kept) = match pull.offset(&pose[body]) {
        // Of a move, what counts: the rows of the matrix say what of it each number takes.
        Some((_, counts)) => (axes.map(|e| point(counts.transpose() * e)), turn),
        None => (turn, axes.map(point)),
    };

    let rows = rows_at(pose, mated, reach)?;
    let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(a, b)| a * b).sum() };
    let missing = gap(pull, &pose[body], reach);
    let (mut way, mut rest, mut free) = (vec![0.0; width], missing, false);
    for keeps in [true, false] {
        let mut rows = rows.clone();
        if keeps {
            let entries = |row: &Vec<f64>| row.iter().copied().enumerate().filter(|(_, v)| *v != 0.0).collect();
            Arc::make_mut(&mut rows).extend(kept.iter().map(entries).filter(|row: &sparse::Row| !row.is_empty()));
        }
        let held = LeastSquares::new(pattern, rows, HELD)?;
        // Each number asked for by itself, along what the rows leave free.
        let mut ways = Vec::with_capacity(3);
        for row in &asked {
            ways.push(left_free(&held, row)?);
        }
        let rates = [0, 1, 2].map(|l| [0, 1, 2].map(|k| dot(&asked[k], &ways[l])));
        let rates = DMat3::from_cols_array_2d(&rates);
        free |= rates.x_axis.x + rates.y_axis.y + rates.z_axis.z > 1e-6;
        // Where many parts have to come along, as in a train of gears, the easiest way gives each number
        // no more than one part in as many. That is no reason to fall short of it.
        let strongest = ways.iter().max_by(|a, b| norm_squared(a).total_cmp(&norm_squared(b))).expect("three ways");
        let faint = FAINT * largest_share(strongest).powi(2);
        let across = rates.transpose();
        let by = (across * rates + DMat3::from_diagonal(DVec3::splat(faint))).inverse() * (across * rest);
        if !by.is_finite() {
            return None;
        }
        for (more, by) in ways.iter().zip(by.to_array()) {
            way = plus(&way, more, by);
        }
        rest -= rates * by;
        if rest.length() <= 1e-9 * missing.length() {
            break;
        }
    }
    for (column, v) in way.iter_mut().enumerate() {
        if column % sparse::MOTIONS >= 3 {
            *v /= reach;
        }
    }
    Some(Step { way, gains: (missing - rest).length(), misses: rest.length(), free })
}

/// Pulls `body` from `bodies`, where the mates hold, as near what `pull` asks as they let it
/// come, going on from where `heading` says. Says too what they leave of that.
pub(in crate::mates) fn pulled(
    bodies: &Poses,
    mated: &Mated,
    body: &Body,
    pull: &Pull,
    heading: &Heading,
) -> Result<(Went, Freedom), MateRefusal> {
    let own = parts(bodies, mated, true).into_iter().find(|(b, _)| b.contains_key(body));
    let (start, which) = own.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {body}")))?;
    let mut cs = chosen(mated.constraints, &which);
    // It was proved where the last step ended. Only one that plainly misses is looked at closely.
    if values(&spread(&start, mated.ties), &cs, false).iter().any(|miss| miss.is_nan() || miss.abs() > MM.min(RAD)) {
        certify(&start, &mated.with(&cs))?;
    }
    let pattern = Pattern::of(&start, &mated.with(&cs));
    let relaxing = Relaxing { pattern: pattern.clone(), held: None, damped: 0.0, passing: true };
    let relaxing = RefCell::new(relaxing);
    let reach = pull.grip().length().max(1.0);
    let left = |pose: &Poses| gap(pull, &pose[body], reach).length();
    let held = |pose: &Poses| pose[body].apply(pull.grip());
    let (begun, asked) = (held(&start), left(&start));
    let index = start.keys().position(|b| b == body).expect("the body pulled is among its own");
    let mut going = heading.way(&start);
    // How it went in all, on from the way it was going.
    let mut gone_so_far: Way = match &going {
        Some(way) if turning(way) > 0.0 => way.iter().map(|v| v * SLIGHT / turning(way)).collect(),
        _ => vec![0.0; start.len() * sparse::MOTIONS],
    };
    // The farthest anything goes in one step: as far as the point held may, and as far as a step's
    // turn takes the part farthest off. Two planes a rounding from parallel meet the other side of the
    // world, and a mate between them would be kept by sending a part there.
    let middle = start[body].translation;
    let size = start.values().map(|at| at.translation.distance(middle)).fold(reach, f64::max);
    let farthest = FARTHEST * asked + 2.0 * TURN * size;
    let (mut pose, mut length) = (start, 1.0_f64);
    // Whether it goes as it is asked, and whether it could go some other way.
    let (mut goes, mut free) = (false, false);
    let mut newer = Heading::default();
    for _ in 0..STEPS {
        let far = left(&pose);
        if goes && far <= THERE {
            break;
        }
        let own = mated.with(&cs);
        let Some(step) = toward(&pose, &own, &pattern, body, pull) else { break };
        free |= step.free;
        // There already, it is asked for nothing it could not do.
        goes |= if far <= STILL { step.free } else { step.gains > 1e-3 * far };
        if far <= THERE {
            break;
        }
        let reaches = step.misses <= 1e-3 * far;
        let gone_by = |way: &Way, times: f64| {
            let mut guess = moved(&pose, way, times);
            // A turn takes the point held along an arc and the way is straight, so on a wide turn
            // the point would creep off by a little at every step.
            if pull.rotation().is_some()
                && let Some(at) = guess.get_mut(body)
            {
                let [x, y, z, a, b, c] = way.as_chunks::<6>().0[index];
                let arm = pose[body].rotation * pull.grip();
                let goes = DVec3::new(x, y, z) + DVec3::new(a, b, c).cross(arm);
                at.translation += held(&pose) + goes * times - at.apply(pull.grip());
            }
            pinned(&mut guess, &cs);
            let next = relaxing.borrow_mut().relax(&guess, spread(&guess, own.ties), &own).ok()?;
            let (turn, shift) = apart(&pose, &next);
            (turn <= TURN && shift <= farthest).then_some(next)
        };
        // Whether going `times` a way that turns parts by `turn` can bring it nearer: not where it goes
        // farther than there and as far again, by more than an arc of that turn leaves its tangent.
        let could_near = |way: &Way, times: f64, turn: f64| {
            let shifts = way.as_chunks::<{ sparse::MOTIONS }>().0.iter().map(|w| DVec3::new(w[0], w[1], w[2]).length());
            let bend = turn * (shifts.fold(0.0, f64::max) * times + reach * turn);
            let to = &moved(&pose, way, times)[body];
            (gap(pull, to, reach) - gap(pull, &pose[body], reach)).length() <= 2.0 * far + bend
        };
        let stepped = |way: &Way, times: f64| gone_by(way, times).filter(|next| left(next) < far);
        // Where going on as it was comes nearer too, it goes on: against the step, and where the step
        // does not say which way.
        let on = going.as_ref().filter(|on| {
            let same: f64 = on.iter().zip(&step.way).map(|(a, b)| a * b).sum();
            turning(on) > 0.0 && far > STILL && (same <= 0.0 || !step.free)
        });
        let on = on.and_then(|on| {
            (0..4).find_map(|n| {
                let turn = STRIDE * 0.5_f64.powi(n);
                let times = turn / turning(on);
                could_near(on, times, turn).then(|| stepped(on, times)).flatten()
            })
        });
        let next = on.or_else(|| {
            if step.gains <= if reaches { THERE } else { STILL } {
                return None;
            }
            let turn = turning(&step.way);
            let whole = if turn > STRIDE { STRIDE / turn } else { 1.0 };
            let room = FARTHEST * asked - held(&pose).distance(begun);
            let whole = whole.min(room.max(0.0) / held(&moved(&pose, &step.way, whole)).distance(held(&pose)));
            if whole.is_nan() || whole * step.gains <= THERE {
                return None;
            }
            (0..HALVINGS).find_map(|_| {
                let next = stepped(&step.way, whole * length);
                length = if next.is_some() { (length * 2.0).min(1.0) } else { length * 0.5 };
                next
            })
        });
        // Where the part is at the end of its stroke nothing moves it to first order, and what turns
        // on beside it brings it back. Without a way it was going, either way will do.
        let next = next.or_else(|| {
            if step.free || far <= STILL {
                return None;
            }
            let turns = open_turns(&pose, &own, &pattern);
            let sizes = [1.0, -1.0, 0.25, -0.25, 0.0625, -0.0625];
            let mut tries = turns.iter().flat_map(|way| sizes.map(|size| (way, STRIDE * size)));
            tries.find_map(|(way, times)| {
                let next = gone_by(way, times)?;
                // One that leaves the part where it is, such as a pin that spins in it, is no way
                // of its own.
                free |= held(&next).distance(held(&pose)) > STILL;
                goes |= (left(&next) - far).abs() > STILL;
                (left(&next) < far).then_some(next)
            })
        });
        let Some(next) = next else { break };
        count_turns(&mut cs, &spread(&next, mated.ties));
        let mut way = gone(&pose, &next);
        gone_so_far = plus(&gone_so_far, &way, 1.0);
        if gone_so_far.iter().zip(&way).map(|(a, b)| a * b).sum::<f64>() < 0.0 {
            way.iter_mut().for_each(|v| *v = -*v);
        }
        newer.add(&next, &way);
        let nearer = far - left(&next);
        (pose, going) = (next, Some(way));
        // Or it creeps the last of the way, as a long chain does that can be bent a little out of the
        // plane its mates keep it in.
        let creeps = far <= STILL && nearer < 0.5 * far;
        if creeps || (!reaches && nearer <= STILL * 1e-2) {
            break;
        }
    }
    let freedom = if goes {
        Freedom::Asked
    } else if free || moves(&pose, &mated.with(&cs), &pattern, body) {
        Freedom::Other
    } else {
        Freedom::None
    };
    let mut poses = bodies.clone();
    poses.extend(pose);
    Ok((Went { heading: newer.at(&poses), poses }, freedom))
}
