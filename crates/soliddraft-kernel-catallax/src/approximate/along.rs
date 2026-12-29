//! An edge followed along its own curve over the surface of a face it joins.
//!
//! It is looked at where Catallax looks when it opens a file: at 17 stations spread evenly from
//! end to end, at a few places in each piece of a spline, and then up the highest of what was
//! found. What the display draws is never asked. It draws a line from corner to corner, wherever
//! the file has the line itself.

use catallax_import::tolerant::native::{NativeCurve, NativeLocation};
use catallax_numbers::{Decider, Rational, Refusal};

use super::cover::{Surface, ran_out};
use super::*;

/// The steps between the stations.
const STEPS: usize = 16;

/// The fewest places in one piece of a spline.
const IN_A_PIECE: usize = 4;

/// A gap this small, in millimetres, is not looked for between its places.
const LEVEL: f64 = 1e-6;

/// How many tops are climbed, and in how many steps, each of which leaves 0.62 of the width.
const TOPS: usize = 2;
const CLIMB: usize = 12;

/// The curve of an edge, by the share of the way from the start of its range to the end.
pub(super) struct Path<'a> {
    shape: Shape<'a>,
    /// Where one piece of a spline ends and the next begins.
    joints: Vec<f64>,
}

enum Shape<'a> {
    /// A curve of a file, in the file's own parameters.
    Native {
        curve: &'a NativeCurve,
        range: [f64; 2],
    },
    /// The line of an edge a file gives no curve for.
    Line {
        origin: Vec3,
        direction: Vec3,
        range: [f64; 2],
    },
    Numerical {
        curve: &'a catallax_shapes::Curve,
        range: &'a [Rational; 2],
    },
    /// An edge that is one point, at a pole.
    Point(Vec3),
}

impl<'a> Path<'a> {
    pub fn native(curve: &'a NativeCurve, range: [f64; 2]) -> Result<Self, Refusal> {
        let [from, to] = range;
        let span = |share: f64| {
            let at = curve.location(from + (to - from) * share).map_err(imported::error)?;
            Ok((share, at.chart))
        };
        let mut joints = Vec::new();
        let mut before = span(0.0)?;
        for station in 1..=STEPS {
            let next = span(station as f64 / STEPS as f64)?;
            changes(&span, before, next, &mut joints)?;
            before = next;
        }
        Ok(Self { shape: Shape::Native { curve, range }, joints })
    }

    pub fn line(origin: Vec3, direction: Vec3, range: [f64; 2]) -> Self {
        Self { shape: Shape::Line { origin, direction, range }, joints: Vec::new() }
    }

    pub fn numerical(curve: &'a catallax_shapes::Curve, range: &'a [Rational; 2]) -> Self {
        let joints = match curve {
            catallax_shapes::Curve::BSpline(spline) => {
                let ends = spline.spans().map(|(_, [_, end])| end.to_f64_nearest());
                joints(ends, range.each_ref().map(Rational::to_f64_nearest))
            }
            _ => Vec::new(),
        };
        Self { shape: Shape::Numerical { curve, range }, joints }
    }

    pub fn point(at: Vec3) -> Self {
        Self { shape: Shape::Point(at), joints: Vec::new() }
    }

    /// `None` where the curve cannot be read.
    fn at(&self, share: f64, dec: &mut Decider) -> Result<Option<Vec3>, Refusal> {
        let within = |[from, to]: [f64; 2]| {
            // Rounding must not carry the last place past the end of the curve.
            if share < 1.0 { from + (to - from) * share } else { to }
        };
        match &self.shape {
            Shape::Native { curve, range } => {
                match curve.location(within(*range)).and_then(|at| curve.sample(at, dec)) {
                    Ok(sample) => Ok(Some(Vec3::from(sample.point_mm))),
                    Err(error) => unread(imported::error(error)),
                }
            }
            Shape::Line { origin, direction, range } => Ok(Some(*origin + *direction * within(*range))),
            Shape::Numerical { curve, range: [from, to] } => {
                let Some(share) = Rational::from_f64_exact(share) else { return Ok(None) };
                on_curve(curve, &(from + &(&(to - from) * &share)), dec)
            }
            Shape::Point(at) => Ok(Some(*at)),
        }
    }
}

/// The shares of the way at which one piece of a curve ends and the next begins, between two places
/// in the pieces named with them.
fn changes(
    span: &impl Fn(f64) -> Result<(f64, usize), Refusal>,
    from: (f64, usize),
    to: (f64, usize),
    joints: &mut Vec<f64>,
) -> Result<(), Refusal> {
    if from.1 == to.1 {
        return Ok(());
    }
    if to.0 - from.0 < 1e-9 {
        joints.push(to.0);
        return Ok(());
    }
    let middle = span(0.5 * (from.0 + to.0))?;
    changes(span, from, middle, joints)?;
    changes(span, middle, to, joints)
}

/// The shares of the way at which these parameters lie inside the range, in order.
fn joints(ends: impl Iterator<Item = f64>, [from, to]: [f64; 2]) -> Vec<f64> {
    let mut joints: Vec<f64> =
        ends.map(|at| (at - from) / (to - from)).filter(|share| *share > 1e-9 && *share < 1.0 - 1e-9).collect();
    joints.sort_by(f64::total_cmp);
    joints.dedup_by(|a, b| *a - *b < 1e-9);
    joints
}

/// Passes on that the request ended. Anything else says only that this cannot be read.
fn unread<T>(refusal: Refusal) -> Result<Option<T>, Refusal> {
    if ran_out(&refusal) { Err(refusal) } else { Ok(None) }
}

pub(super) fn on_curve(
    curve: &catallax_shapes::Curve,
    at: &Rational,
    dec: &mut Decider,
) -> Result<Option<Vec3>, Refusal> {
    match curve.sample(at, 64, dec) {
        Ok(point) => Ok(point.map(|point| Vec3::from(point.each_ref().map(|along| along.mid().to_f64_nearest())))),
        Err(refusal) => unread(refusal),
    }
}

/// A place on an edge, and how far it is from the face.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    /// The share of the way along the edge.
    share: f64,
    pub point: Vec3,
    /// Infinite where the edge or the surface cannot be read.
    pub gap: f64,
    foot: Option<NativeLocation>,
}

impl Spot {
    /// Which end of the edge this is.
    pub fn end(&self) -> Option<usize> {
        [0.0, 1.0].iter().position(|end| *end == self.share)
    }
}

/// One edge on one of its faces.
pub(super) struct Follow<'a, 's> {
    pub path: &'a Path<'a>,
    pub surface: &'a Surface<'s>,
}

impl Follow<'_, '_> {
    /// The places looked at. `seeds` are where the file says each station lies on the surface,
    /// where it says so. Each search starts from there or from the place beside it.
    pub fn spots(&self, seeds: &[NativeLocation], dec: &mut Decider) -> Result<Vec<Spot>, Refusal> {
        let seeds = Some(seeds).filter(|seeds| seeds.len() == STEPS + 1);
        let mut spots: Vec<Spot> = Vec::with_capacity(STEPS + 1);
        for station in 0..=STEPS {
            let share = station as f64 / STEPS as f64;
            let spot = self.look(share, seeds.map(|seeds| seeds[station]), spots.last().copied(), dec)?;
            spots.push(spot);
        }
        let mut low = 0.0;
        for high in self.path.joints.iter().copied().chain([1.0]) {
            let within = |spots: &[Spot]| {
                spots.partition_point(|spot| spot.share <= high) - spots.partition_point(|spot| spot.share < low)
            };
            if within(&spots) < IN_A_PIECE {
                for place in 0..IN_A_PIECE {
                    let share = low + (high - low) * (place as f64 + 0.5) / IN_A_PIECE as f64;
                    let after = spots.partition_point(|spot| spot.share < share);
                    let spot = self.look(share, None, Some(spots[after - 1]), dec)?;
                    spots.insert(after, spot);
                }
            }
            low = high;
        }
        let tops = self.climb(&spots, dec)?;
        spots.extend(tops);
        Ok(spots)
    }

    /// The highest places between those already looked at.
    fn climb(&self, spots: &[Spot], dec: &mut Decider) -> Result<Vec<Spot>, Refusal> {
        let gap = |place: usize| spots[place].gap;
        let widest = spots.iter().map(|spot| spot.gap).fold(0.0, f64::max);
        if widest <= LEVEL || widest.is_infinite() {
            return Ok(Vec::new());
        }
        let last = spots.len() - 1;
        let mut tops: Vec<usize> = (0..=last)
            .filter(|top| {
                gap(top.saturating_sub(1)) <= gap(*top)
                    && gap((top + 1).min(last)) <= gap(*top)
                    && gap(*top) >= 0.5 * widest
            })
            .collect();
        tops.sort_by(|a, b| gap(*b).total_cmp(&gap(*a)));
        let golden = 0.5 * (5f64.sqrt() - 1.0);
        let mut found = Vec::new();
        for top in tops.into_iter().take(TOPS) {
            let beside = Some(spots[top]);
            let [mut low, mut high] = [top.saturating_sub(1), (top + 1).min(last)].map(|place| spots[place].share);
            let mut left = self.look(high - golden * (high - low), None, beside, dec)?;
            let mut right = self.look(low + golden * (high - low), None, beside, dec)?;
            for _ in 0..CLIMB {
                if left.gap > right.gap {
                    (high, right) = (right.share, left);
                    left = self.look(high - golden * (high - low), None, beside, dec)?;
                } else {
                    (low, left) = (left.share, right);
                    right = self.look(low + golden * (high - low), None, beside, dec)?;
                }
            }
            found.push(if left.gap > right.gap { left } else { right });
        }
        Ok(found)
    }

    fn look(
        &self,
        share: f64,
        seed: Option<NativeLocation>,
        beside: Option<Spot>,
        dec: &mut Decider,
    ) -> Result<Spot, Refusal> {
        let Some(point) = self.path.at(share, dec)? else {
            return Ok(Spot { share, point: Vec3::ZERO, gap: f64::INFINITY, foot: None });
        };
        let beside = beside.filter(|spot| spot.gap.is_finite());
        let seed = seed.or(beside.and_then(|spot| spot.foot));
        let foot = self.surface.foot(point, seed, dec)?;
        let gap = foot.map_or(f64::INFINITY, |foot| foot.point.distance(point));
        Ok(Spot { share, point, gap, foot: foot.map(|foot| foot.at) })
    }

    /// How far a corner at the end of the edge is from the surface. `end` is the place there.
    pub fn off(&self, corner: Vec3, end: &Spot, dec: &mut Decider) -> Result<f64, Refusal> {
        let foot = self.surface.foot(corner, end.foot, dec)?;
        Ok(foot.map_or(f64::INFINITY, |foot| foot.point.distance(corner)))
    }
}
