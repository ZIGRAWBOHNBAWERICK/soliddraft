//! A plane between two groups of points, for a rib's end inside a wall.

use soliddraft_kernel_api::Vec3;

/// The least room a plane needs between the two groups, in millimetres.
const ROOM: f64 = 1e-3;
/// A plane square to the direction asked for first is taken when it has this much room.
const ENOUGH: f64 = 0.02;

/// Two points with a gap between the planes through them square to `normal`: the first group
/// lies behind `near` and the second past `far`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Gap {
    /// Of any length.
    pub normal: Vec3,
    pub near: Vec3,
    pub far: Vec3,
}

impl Gap {
    /// The room between the two planes.
    pub fn room(&self) -> f64 {
        (self.far - self.near).dot(self.normal) / self.normal.length()
    }
}

/// Finds a gap between two groups of points, square to `first` when there is one. `ask` gives
/// the furthest point of the first group along a direction and the least far of the second.
/// `None` when no plane goes between them.
///
/// The widest gap lies square to the shortest line between the two groups' hulls. It is found
/// from the differences of points alone, by stepping to the hull point nearest the origin.
pub(super) fn gap<E>(first: Vec3, mut ask: impl FnMut(Vec3) -> Result<(Vec3, Vec3), E>) -> Result<Option<Gap>, E> {
    let mut best: Option<Gap> = None;
    let mut corners: Vec<Vec3> = Vec::new();
    let mut normal = first;
    for step in 0..60 {
        let (near, far) = ask(normal)?;
        let found = Gap { normal, near, far };
        if step == 0 && found.room() >= ENOUGH {
            return Ok(Some(found));
        }
        if best.is_none_or(|best| found.room() > best.room()) {
            best = Some(found);
        }
        corners.push(far - near);
        let nearest = nearest(&mut corners);
        // The hulls are nowhere further apart than this.
        let most = nearest.length();
        if most <= ROOM || best.is_some_and(|best| best.room() >= 0.8 * most) {
            break;
        }
        normal = nearest;
    }
    Ok(best.filter(|best| best.room() >= ROOM))
}

/// The point of the hull of up to four corners that lies nearest the origin. Corners it does
/// not need are dropped.
fn nearest(corners: &mut Vec<Vec3>) -> Vec3 {
    let mut best: Option<(f64, Vec3, Vec<Vec3>)> = None;
    for pick in 1u32..1 << corners.len() {
        let some: Vec<Vec3> = (0..corners.len()).filter(|i| pick >> i & 1 == 1).map(|i| corners[i]).collect();
        let Some(point) = foot(&some) else { continue };
        if best.as_ref().is_none_or(|(length, ..)| point.length() < *length) {
            best = Some((point.length(), point, some));
        }
    }
    let Some((_, point, needed)) = best else { return Vec3::ZERO };
    *corners = needed;
    // Four corners round the origin hold it, and there is nothing to step to.
    if corners.len() == 4 { Vec3::ZERO } else { point }
}

/// The foot of the origin on the point, line, plane or space through these corners, when it
/// lies between them.
fn foot(corners: &[Vec3]) -> Option<Vec3> {
    let (base, rest) = corners.split_first()?;
    let sides: Vec<Vec3> = rest.iter().map(|corner| *corner - *base).collect();
    let n = sides.len();
    // Shares of the sides that make the point square to every side.
    let mut rows: Vec<Vec<f64>> =
        (0..n).map(|i| (0..n).map(|j| sides[i].dot(sides[j])).chain([-sides[i].dot(*base)]).collect()).collect();
    for i in 0..n {
        let largest = (i..n).max_by(|a, b| rows[*a][i].abs().total_cmp(&rows[*b][i].abs()))?;
        rows.swap(i, largest);
        if rows[i][i].abs() <= 1e-14 * sides[i].dot(sides[i]).max(1e-12) {
            return None;
        }
        for j in (0..n).filter(|j| *j != i) {
            let times = rows[j][i] / rows[i][i];
            let from = rows[i].clone();
            rows[j].iter_mut().zip(&from).skip(i).for_each(|(at, from)| *at -= times * from);
        }
    }
    let shares: Vec<f64> = (0..n).map(|i| rows[i][n] / rows[i][i]).collect();
    let between = shares.iter().all(|share| *share >= 0.0) && shares.iter().sum::<f64>() <= 1.0;
    between.then(|| sides.iter().zip(&shares).fold(*base, |at, (side, share)| at + *side * *share))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn between(a: &[Vec3], b: &[Vec3], first: Vec3) -> Option<Gap> {
        let most = |of: &[Vec3], d: Vec3| of.iter().copied().max_by(|p, q| p.dot(d).total_cmp(&q.dot(d))).unwrap();
        gap(first, |d| Ok::<_, ()>((most(a, d), most(b, d * -1.0)))).unwrap()
    }

    /// A box from its two corners.
    fn corners(low: [f64; 3], high: [f64; 3]) -> Vec<Vec3> {
        let pick = |i: usize, bit: usize| if i >> bit & 1 == 0 { low[bit] } else { high[bit] };
        (0..8).map(|i| Vec3::new(pick(i, 0), pick(i, 1), pick(i, 2))).collect()
    }

    #[test]
    fn a_plane_goes_between_what_a_plane_can_part() {
        let a = corners([-100.0, -0.6, 0.0], [0.0, 0.6, 20.0]);
        // Square to the direction asked for first when there is room.
        let square = between(&a, &corners([2.0, -0.6, 0.0], [50.0, 0.6, 20.0]), Vec3::X).unwrap();
        assert_eq!((square.normal, square.room()), (Vec3::X, 2.0));

        // Across a wall that leans further over its height than it is thick, and one met at
        // an angle, the plane leans with the wall.
        for (across, thick) in [(Vec3::Z, 1.9), (Vec3::Y, 0.15)] {
            let lean = |p: Vec3, by: f64| p + Vec3::X * (p.dot(across) * 0.4 + by);
            let near: Vec<Vec3> = a.iter().map(|p| lean(*p, 0.0)).collect();
            let far: Vec<Vec3> = corners([0.0, -0.6, 0.0], [50.0, 0.6, 20.0]).iter().map(|p| lean(*p, thick)).collect();
            let found = between(&near, &far, Vec3::X).unwrap();
            let widest = thick / 1.16_f64.sqrt();
            assert!(found.room() >= 0.8 * widest && found.room() <= widest + 1e-9, "{found:?} of {widest}");
            for (p, q) in near.iter().zip(&far) {
                assert!((*p - found.near).dot(found.normal) <= 1e-9 && (*q - found.far).dot(found.normal) >= -1e-9);
            }
        }

        // One inside the other, and two that touch.
        assert!(between(&a, &corners([-50.0, -0.1, 5.0], [-40.0, 0.1, 6.0]), Vec3::X).is_none());
        assert!(between(&a, &corners([0.0, -0.6, 0.0], [5.0, 0.6, 20.0]), Vec3::X).is_none());
    }
}
