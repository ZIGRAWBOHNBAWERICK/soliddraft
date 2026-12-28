//! Which way a mechanism is going, and where that takes it next.
//!
//! Where a loop lies flat, at a dead centre, its mates let it go on in more than one way, and
//! where its parts are does not say which. How they came there does: a loop that moves keeps
//! moving the same way. So the line each body was moving along is part of where a mechanism
//! is. An assembly carries it ([`Heading`]) through every step, frame, edit, drag and undo.
//! It is derived, not truth: no file has it, and two assemblies that differ in it are equal.
//!
//! The method is the predictor of numerical continuation, which passes a point where branches
//! cross along the tangent it arrived by (Allgower and Georg, *Introduction to Numerical
//! Continuation Methods*, chapters 2 and 8). A line has no direction of its own, so a value
//! that turns back takes its mechanism back the way it came.

use super::*;

/// A shift in millimetres and a turn vector in radians for each body in order, as the columns
/// of [`jacobian`] have them.
pub(super) type Way = Vec<f64>;

/// How firmly a least squares step is held to a small one, squared. A rate the mates allow by
/// less than its root counts as left open.
const LEAST: f64 = 1e-6;
/// The same a step away from a place where branches cross, where a small rate already says which
/// is which.
const APART: f64 = 1e-8;
/// Millimetres and radians within which a body is where its heading was taken.
const THERE: f64 = 1e-9;

/// The line each body of a mechanism was moving along where it now is.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Heading(BTreeMap<Body, (Placement, [f64; 6])>);

impl PartialEq for Heading {
    /// It is no part of what an assembly is.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

fn there(a: &Placement, b: &Placement) -> bool {
    let turn = (a.rotation - b.rotation).length().min((a.rotation + b.rotation).length());
    a.translation.distance(b.translation) <= THERE && turn <= THERE
}

impl Heading {
    /// Notes that the bodies of `pose` came there by `way`.
    pub(super) fn add(&mut self, pose: &BTreeMap<Body, Placement>, way: &[f64]) {
        let ways = way.as_chunks::<6>().0;
        self.0.extend(pose.iter().zip(ways).map(|((body, at), way)| (body.clone(), (*at, *way))));
    }

    /// The way the bodies of `pose` were going there. `None` when none of them moved, or one was
    /// put elsewhere since.
    pub(super) fn way(&self, pose: &BTreeMap<Body, Placement>) -> Option<Way> {
        let mut out = Way::with_capacity(pose.len() * 6);
        for (body, at) in pose {
            match self.0.get(body) {
                Some((was, _)) if !there(was, at) => return None,
                Some((_, way)) => out.extend(way),
                None => out.extend([0.0; 6]),
            }
        }
        out.iter().any(|v| *v != 0.0).then_some(out)
    }

    /// What `self` says, with what `newer` says of its bodies.
    pub(crate) fn and(mut self, newer: Heading) -> Heading {
        self.0.extend(newer.0);
        self
    }

    /// Whether `other` says the same, which its equality leaves out.
    pub(crate) fn agrees(&self, other: &Heading) -> bool {
        self.0 == other.0
    }

    /// What of it is still so at `pose`.
    pub(crate) fn at(mut self, pose: &BTreeMap<Body, Placement>) -> Heading {
        self.0.retain(|body, (was, _)| pose.get(body).is_none_or(|at| there(was, at)));
        self
    }

    /// The same way at `pose`, a place next to where it was taken.
    pub(crate) fn placed(mut self, pose: &BTreeMap<Body, Placement>) -> Heading {
        for (body, (was, _)) in &mut self.0 {
            if let Some(at) = pose.get(body) {
                *was = *at;
            }
        }
        self
    }
}

/// Where a solve took the movers, and the way they were going there.
#[derive(Clone, Debug)]
pub(crate) struct Went {
    pub poses: BTreeMap<Body, Placement>,
    pub heading: Heading,
}

impl From<BTreeMap<Body, Placement>> for Went {
    fn from(poses: BTreeMap<Body, Placement>) -> Went {
        Went { poses, heading: Heading::default() }
    }
}

fn squared(v: &[f64]) -> f64 {
    norm_squared(v)
}
pub(super) fn times(rates: &[sparse::Row], way: &[f64]) -> Vec<f64> {
    rates.iter().map(|row| row.iter().map(|(column, rate)| rate * way[*column]).sum()).collect()
}
pub(super) fn plus(a: &[f64], b: &[f64], times: f64) -> Way {
    a.iter().zip(b).map(|(a, b)| a + b * times).collect()
}

/// The most one body turns on `way`, in radians.
pub(super) fn turning(way: &[f64]) -> f64 {
    way.as_chunks::<6>().0.iter().map(|w| DVec3::new(w[3], w[4], w[5]).length()).fold(0.0, f64::max)
}

/// How the bodies went from `from` to `to`, the short way round.
pub(super) fn gone(from: &BTreeMap<Body, Placement>, to: &BTreeMap<Body, Placement>) -> Way {
    from.iter()
        .flat_map(|(body, p)| {
            let q = to.get(body).unwrap_or(p);
            let mut turn = (q.rotation * p.rotation.inverse()).normalize();
            if turn.w < 0.0 {
                turn = -turn;
            }
            let (v, shift) = (turn.xyz(), q.translation - p.translation);
            let sine = v.length();
            let v = if sine > 0.0 { v * (2.0 * libm::atan2(sine, turn.w) / sine) } else { v };
            [shift.x, shift.y, shift.z, v.x, v.y, v.z]
        })
        .collect()
}

/// `pose` moved `times` as far as `way` goes.
pub(super) fn moved(pose: &BTreeMap<Body, Placement>, way: &[f64], times: f64) -> BTreeMap<Body, Placement> {
    pose.iter()
        .zip(way.as_chunks::<6>().0)
        .map(|((body, p), w)| {
            let [x, y, z, a, b, c] = w.map(|v| v * times);
            let v = DVec3::new(a, b, c);
            let angle = v.length();
            let rotation = if angle > 0.0 {
                let v = v * (libm::sin(angle * 0.5) / angle);
                (DQuat::from_xyzw(v.x, v.y, v.z, libm::cos(angle * 0.5)) * p.rotation).normalize()
            } else {
                p.rotation
            };
            (body.clone(), Placement::new(rotation, p.translation + DVec3::new(x, y, z)))
        })
        .collect()
}

/// The constraints at one pose, to first order.
pub(super) struct Rates {
    /// By how much each row misses.
    pub miss: Vec<f64>,
    rows: Arc<Vec<sparse::Row>>,
    pattern: Pattern,
}

impl Rates {
    /// `None` where a row cannot be read.
    pub(super) fn at(pose: &BTreeMap<Body, Placement>, mated: &Mated) -> Option<Rates> {
        let mut poses = pose.clone();
        mated.ties.spread(&mut poses);
        let miss = values(&poses, mated.constraints, false);
        let rows = jacobian(pose, mated, false);
        let read = miss.iter().chain(rows.iter().flatten().map(|(_, v)| v)).all(|v| v.is_finite());
        read.then(|| Rates { miss, rows: Arc::new(rows), pattern: Pattern::of(pose, mated) })
    }

    /// The least way that takes `miss` off the rows.
    fn least(&self, miss: &[f64], damping: f64) -> Way {
        LeastSquares::new(&self.pattern, self.rows.clone(), damping)
            .and_then(|held| held.solve(miss))
            .unwrap_or_else(|| vec![0.0; self.pattern.movers * sparse::MOTIONS])
    }

    /// The least way to where the constraints hold.
    pub(super) fn asked(&self) -> Way {
        self.least(&self.miss, LEAST)
    }

    /// How much of the squared miss `way` takes off.
    pub(super) fn gain(&self, way: &[f64]) -> f64 {
        squared(&self.miss) - squared(&plus(&self.miss, &times(&self.rows, way), 1.0))
    }
}

/// The way from `pose` to where `mated` holds next, to first order: the least one the
/// constraints ask for. Where they leave more than one way on, `heading` says which, as far
/// along it as brings the constraints nearest, forward or back. A freedom that is open there
/// and stays open is none of its business: nothing drifts because it once moved.
pub(super) fn ahead(pose: &BTreeMap<Body, Placement>, mated: &Mated, heading: Option<&Way>) -> Option<Way> {
    let rates = Rates::at(pose, mated)?;
    let asked = rates.asked();
    let Some(heading) = heading else { return Some(asked) };
    let size = squared(heading);
    let seen = times(&rates.rows, heading);
    let along = |seen: &[f64]| -> f64 { seen.iter().zip(&rates.miss).map(|(s, m)| s * m).sum() };
    let by = if squared(&seen) > 1e-8 * size { -along(&seen) / squared(&seen) } else { 0.0 };
    if by == 0.0 || by.abs() * turning(heading) > std::f64::consts::FRAC_PI_2 {
        // The end of a stroke: what drives the mechanism has gone as far as it can, so moving
        // either way along the line takes it back alike. It goes back the way it came.
        return Some(returned(pose, mated, heading).unwrap_or(asked));
    }
    let on: Way = heading.iter().map(|v| v * by).collect();
    // The part of it that the constraints do not decide here.
    let open = plus(&on, &rates.least(&times(&rates.rows, &on), LEAST), 1.0);
    if squared(&open) <= 1e-8 * squared(&on) {
        return Some(asked);
    }
    // Of that, the part they do decide a step further on.
    let next = Rates::at(&moved(pose, &plus(&asked, &open, 1.0), 1.0), mated)?;
    let decided = next.least(&times(&next.rows, &open), APART);
    Some(plus(&asked, &decided, -1.0))
}

/// The way back along `heading` from the end of a stroke, where what drives the mechanism changes
/// with the square of how far it goes. `None` when it does not change so.
fn returned(pose: &BTreeMap<Body, Placement>, mated: &Mated, heading: &Way) -> Option<Way> {
    let turn = turning(heading);
    let small = 1e-2 / if turn > 0.0 { turn } else { squared(heading).sqrt() };
    let spread = |mut poses: BTreeMap<Body, Placement>| {
        mated.ties.spread(&mut poses);
        poses
    };
    let at = spread(pose.clone());
    let (held, driven): (Vec<Constraint>, Vec<Constraint>) =
        mated.constraints.iter().cloned().partition(|c| certify_spread(&at, std::slice::from_ref(c)).is_ok());
    let read = |times: f64| {
        let near = moved(pose, heading, times);
        let on = relax(&near, spread(near.clone()), &mated.with(&held)).ok()?;
        Some(values(&spread(on), &driven, false))
    };
    let (miss, on, back) = (values(&at, &driven, false), read(small)?, read(-small)?);
    let bend: Vec<f64> =
        on.iter().zip(&back).zip(&miss).map(|((a, b), m)| (a + b - 2.0 * m) / (2.0 * small * small)).collect();
    let pull: f64 = -bend.iter().zip(&miss).map(|(b, m)| b * m).sum::<f64>();
    let far = (pull / squared(&bend)).sqrt();
    // Rounding is no bend: it has to be worth something over the small distance it was read on.
    let real = squared(&bend).sqrt() * small * small > 1e-9;
    (real && pull > 0.0 && far.is_finite()).then(|| heading.iter().map(|v| -v * far).collect())
}
