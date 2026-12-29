//! Parts that are not exact in a check: imported ones whose faces meet only to within a
//! tolerance, and ones a feature built within a stated one.
//!
//! The kernel gives such a part a mesh and how far that mesh was found to stray from its
//! faces. That distance stands where an exact part's chord bound does, so the comparison is
//! the same one. It is measured at points and proven nowhere, so what is said of a pair with
//! such a part in it is "about", and nothing finer can be asked: where the meshes come within
//! what they may stray, the parts touch as far as anyone can tell.

use std::collections::{HashMap, VecDeque};

use glam::DVec3;
use soliddraft_kernel_api::Mesh;

use super::depth::Look;
use super::geometry::{Bounds, Inside, Solid};
use super::{ClearanceOutcome, DistanceBounds, Outcome, PairResult, certified, mm};

/// Whether the mesh closes: every side of a triangle is another's the other way round.
pub(super) fn closes(mesh: &Mesh) -> bool {
    let mut corners: HashMap<[u32; 3], u32> = HashMap::new();
    let ids: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            let next = corners.len() as u32;
            // Zero has two signs.
            *corners.entry(p.map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let mut sides: HashMap<[u32; 2], i32> = HashMap::new();
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| ids[i as usize]);
        for [from, to] in [[a, b], [b, c], [c, a]] {
            *sides.entry([from.min(to), from.max(to)]).or_default() += if from < to { 1 } else { -1 };
        }
    }
    !sides.is_empty() && sides.values().all(|n| *n == 0)
}

/// The most pieces surfaces are divided into for one pair.
const PIECES: usize = 200_000;
/// A piece shorter than this share of the margin is not divided: what is left is deeper than the
/// margin by no more than that, if at all.
const SMALL: f64 = 0.25;

/// What two meshes that come within the margin of each other were found to be.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Met {
    /// They go through each other here, farther than the margin.
    Through(DVec3),
    /// Nowhere farther than the margin.
    Touch,
    /// Neither was found.
    Open,
}

/// How far the surfaces `sheet` go into `solid`. Every triangle is divided until each piece is
/// settled, so the answer does not hang on where the triangles have their corners:
///
/// - all three corners within the margin of one triangle of the solid: so is the whole piece,
///   since the distance from a triangle is convex;
/// - apart from every triangle: the piece is all inside or all outside, and a corner says which;
/// - else its middle may be a point inside, or it is divided.
fn pierced(sheet: &Solid, solid: &Solid, margin: f64) -> Met {
    // What a distance may be off by here, which only divides a piece once more. Exact arithmetic
    // on each would take minutes.
    let rough = 0.05 * margin;
    // The largest first: what is deep shows in them.
    let mut pieces: VecDeque<[DVec3; 3]> = VecDeque::new();
    sheet.within(&solid.bounds, &mut |t| {
        pieces.push_back(sheet.triangle(t));
        true
    });
    let mut near = Vec::new();
    let mut unsure = false;
    for looked in 0.. {
        let Some(piece) = pieces.pop_front() else { break };
        if looked >= PIECES || (looked % 1024 == 0 && crate::timeline::interrupted()) {
            return Met::Open;
        }
        let [a, b, c] = piece;
        near.clear();
        solid.within(&Bounds::of(&piece).grown(margin), &mut |t| {
            near.push(solid.triangle(t));
            true
        });
        let middle = (a + b + c) / 3.0;
        let away = |p: DVec3, t: &[DVec3; 3]| certified::point_triangle(p, t, rough, 2.0 * margin);
        if near.iter().all(|t| away(middle, t).lo > margin) && solid.contains(middle) == Some(true) {
            return Met::Through(middle);
        }
        let within = |p: DVec3, t: &[DVec3; 3]| away(p, t).hi <= margin;
        if near.iter().any(|t| piece.iter().all(|p| within(*p, t))) {
            continue;
        }
        // The first that may meet it ends the look.
        let mut gap = f64::INFINITY;
        for t in &near {
            gap = gap.min(certified::triangles(&piece, t, rough, 2.0 * margin).lo);
            if gap <= 0.0 {
                break;
            }
        }
        if gap > 0.0 {
            match piece.iter().find_map(|p| solid.contains(*p)) {
                Some(true) if gap > margin => return Met::Through(piece[0]),
                Some(true) => {}
                Some(false) => continue,
                None => {
                    unsure = true;
                    continue;
                }
            }
        }
        let sides = [a.distance(b), b.distance(c), c.distance(a)];
        let longest = sides.into_iter().fold(0.0, f64::max);
        if longest > SMALL * margin {
            // Across its longest side, so a thin piece becomes a round one.
            let [p, q, r] = match sides.map(|side| side == longest) {
                [true, ..] => [a, b, c],
                [_, true, _] => [b, c, a],
                _ => [c, a, b],
            };
            let half = 0.5 * (p + q);
            pieces.extend([[p, half, r], [half, q, r]]);
        }
    }
    if unsure { Met::Open } else { Met::Touch }
}

/// Whether an edge of the surfaces `a` goes through the surfaces `b`, neither having a known
/// inside: from farther than the margin on one side to farther than that on the other, away from
/// where `b` ends. A crossing that is less than that is no more than a doubt.
fn crossed(a: &Solid, b: &Solid, margin: f64) -> Met {
    let mut rim: Option<Vec<[DVec3; 2]>> = None;
    let clear = |p: DVec3| b.surface_distance(p, 2.0 * margin) > margin;
    // An edge that meets another's edge is moved by far less than the margin, and asked again.
    let moved = [DVec3::new(0.61, 0.34, 0.71), DVec3::new(-0.42, 0.70, -0.57)].map(|by| by * margin * 0.01);
    let mut met = Met::Touch;
    let mut edges = Vec::new();
    a.within(&b.bounds, &mut |t| {
        let [p, q, r] = a.triangle(t);
        edges.extend([[p, q], [q, r], [r, p]]);
        true
    });
    for (looked, [p, q]) in edges.into_iter().enumerate() {
        if looked % 256 == 0 && crate::timeline::interrupted() {
            return Met::Open;
        }
        let through = |by: DVec3| {
            let (p, q) = (p + by, q + by);
            let (mut hits, mut grazed) = (Vec::new(), false);
            b.within(&Bounds::of(&[p, q]), &mut |t| {
                let triangle = b.triangle(t);
                match certified::crossing(p, q, &triangle) {
                    certified::Crossing::In | certified::Crossing::Out => {
                        hits.push((on_plane(p, q, &triangle), triangle));
                    }
                    certified::Crossing::Grazes => grazed = true,
                    certified::Crossing::Miss => {}
                }
                true
            });
            (hits, grazed)
        };
        let (mut hits, grazed) = through(DVec3::ZERO);
        if hits.is_empty() && !grazed {
            continue;
        }
        let far = clear(p) && clear(q);
        if far && grazed {
            let clean: Vec<_> =
                moved.iter().flat_map(|by| [through(*by), through(-*by)]).filter(|(_, grazed)| !grazed).collect();
            // It only rests on the other when a hair's move parts them.
            if clean.iter().any(|(hits, _)| hits.is_empty()) {
                continue;
            }
            hits = clean.into_iter().next().map(|(hits, _)| hits).unwrap_or_default();
        } else if hits.is_empty() {
            continue;
        }
        let rim = rim.get_or_insert_with(|| {
            let all: Vec<_> = (0..b.count() as u32).map(|t| b.triangle(t)).collect();
            super::geometry::boundary(&all)
        });
        let inland = |p: DVec3| rim.iter().all(|[s, e]| certified::point_segment(p, *s, *e, b.tight()).lo > margin);
        // An edge that lies along `b` meets it by its last digit, and is never the margin off it on
        // either side.
        let deep = |(at, t): &(DVec3, [DVec3; 3])| {
            let along = (q - p).normalize_or_zero();
            let steep = along.dot((t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero()).abs();
            let step = margin / steep;
            let over = |p: DVec3| b.surface_distance(p, 2.0 * margin) < 1.5 * margin;
            step < at.distance(p).min(at.distance(q)) && over(*at + along * step) && over(*at - along * step)
        };
        let through = far && hits.len() % 2 == 1 && hits.iter().all(|(p, _)| inland(*p));
        if let Some((at, _)) = hits.iter().find(|hit| through && deep(hit)) {
            return Met::Through(*at);
        }
        met = Met::Open;
    }
    met
}

/// Whether two surfaces that meet no longer do when one is moved by a hair, far less than the
/// margin. Then it only rests on the other, and its corners are into it by their last digit.
fn parted(a: &Solid, b: &Solid, margin: f64) -> bool {
    // Into each eighth of space, so one of them leads away from a face whichever way it looks.
    let hair = DVec3::new(0.61, 0.34, 0.71) * margin * 0.01;
    let ways = [-1.0, 1.0].into_iter().flat_map(|x| [-1.0, 1.0].map(|y| DVec3::new(x, y, 1.0) * hair));
    ways.flat_map(|by| [by, -by]).any(|by| misses(a, b, by, margin) && misses(b, a, -by, margin))
}

/// Whether no edge of `a`, moved by `by`, meets a triangle of `b`.
fn misses(a: &Solid, b: &Solid, by: DVec3, margin: f64) -> bool {
    let (mut met, mut looked) = (false, 0);
    a.within(&b.bounds.grown(margin), &mut |t| {
        looked += 1;
        met = looked % 256 == 0 && crate::timeline::interrupted();
        let [p, q, r] = a.triangle(t).map(|p| p + by);
        for [p, q] in [[p, q], [q, r], [r, p]] {
            if !met {
                b.within(&Bounds::of(&[p, q]), &mut |t| {
                    met = certified::crossing(p, q, &b.triangle(t)) != certified::Crossing::Miss;
                    !met
                });
            }
        }
        !met
    });
    !met
}

/// Where the line through `p` and `q`, which crosses the triangle, meets its plane.
fn on_plane(p: DVec3, q: DVec3, t: &[DVec3; 3]) -> DVec3 {
    let normal = (t[1] - t[0]).cross(t[2] - t[0]);
    let (from, to) = ((p - t[0]).dot(normal), (q - t[0]).dot(normal));
    let share = from / (from - to);
    // Both ends in the plane as far as these digits tell: one place on it is as good as another.
    p + (q - p) * if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.5 }
}

/// What two meshes are to each other that come within the margin.
fn meet(a: &Solid, b: &Solid, margin: f64) -> Met {
    use Inside::{Known, Unknown};
    match (a.inside, b.inside) {
        (Known, Known) => match super::depth::sunk(a, b, margin) {
            Look::At(at, _) => Met::Through(at),
            Look::Clear => Met::Touch,
            Look::Open(_) => Met::Open,
        },
        (Known, other) | (other, Known) => {
            let (sheet, solid) = if a.inside == Known { (b, a) } else { (a, b) };
            match pierced(sheet, solid, margin) {
                // What the solid may do inside a part that does not close is not known.
                Met::Touch if other == Unknown => Met::Open,
                met => met,
            }
        }
        (one, other) => {
            let met = match crossed(a, b, margin) {
                Met::Through(at) => return Met::Through(at),
                first => match crossed(b, a, margin) {
                    Met::Touch => first,
                    met => met,
                },
            };
            match met {
                Met::Through(at) => Met::Through(at),
                _ if one == Unknown || other == Unknown => Met::Open,
                Met::Open if parted(a, b, margin) => Met::Touch,
                met => met,
            }
        }
    }
}

/// Whether a piece of one of two bodies whose surfaces do not meet lies inside the other.
fn nested(a: &Solid, b: &Solid) -> Met {
    let mut met = Met::Touch;
    for (one, other) in [(a, b), (b, a)] {
        for piece in one.pieces() {
            let at = one.triangle(*piece)[0];
            match other.contains(at) {
                Some(true) => return Met::Through(at),
                Some(false) => {}
                None => met = Met::Open,
            }
        }
    }
    met
}

/// What two parts of these bodies are to each other: what any two of them are. The searches hold
/// for one body at a time, and each pair has its own margin.
fn joined(a: &[&Solid], b: &[&Solid]) -> Met {
    let mut met = Met::Touch;
    for (x, y) in a.iter().flat_map(|x| b.iter().map(move |y| (*x, *y))) {
        let margin = certified::add_up(x.slack(), y.slack());
        let found = if super::geometry::apart(x, y, margin) { nested(x, y) } else { meet(x, y, margin) };
        match found {
            Met::Through(at) => return Met::Through(at),
            Met::Open => met = Met::Open,
            Met::Touch => {}
        }
    }
    met
}

/// Settles what [`super::compare`] left open of a pair with a part that is not exact, and
/// says that all of it is about. Nothing is said to touch by default: what no search settled
/// stays undecided. Each part is given whole, and by its bodies.
pub(super) fn settle(
    result: &mut PairResult,
    (a, a_bodies): (&Solid, &[&Solid]),
    (b, b_bodies): (&Solid, &[&Solid]),
    clearance: Option<f64>,
) {
    result.about = true;
    let margin = certified::add_up(a.slack(), b.slack());
    let names = format!("{} and {}", result.a_label, result.b_label);
    if result.outcome == Outcome::TouchingOrUndecided && result.distance.hi.is_some() {
        let surfaces = [a, b].iter().filter(|s| s.inside == Inside::Nothing).count();
        if super::geometry::apart(a, b, margin) {
            match joined(a_bodies, b_bodies) {
                Met::Through(_) => {
                    result.outcome = Outcome::Interferes;
                    result.why = format!("One of {names} lies inside the other.");
                }
                Met::Touch => result.outcome = Outcome::Clear,
                Met::Open => {
                    result.why = format!("Whether {names} overlap is not known: one may lie inside the other.");
                }
            }
        } else {
            match joined(a_bodies, b_bodies) {
                Met::Through(at) => {
                    result.outcome = Outcome::Interferes;
                    result.witness = Some(at.to_array());
                    result.why = format!("{names} pass through each other.");
                }
                Met::Touch => {
                    result.outcome = Outcome::Touching;
                    let what = match surfaces {
                        0 => "",
                        1 => " One of them is surfaces, not a solid.",
                        _ => " Both are surfaces, not solids.",
                    };
                    result.why = format!("{names} touch, to within about {}.{what}", mm(margin));
                }
                Met::Open => {
                    let unknown = a.inside == Inside::Unknown || b.inside == Inside::Unknown;
                    let what = if unknown { " The faces of one of them do not close." } else { "" };
                    result.why = format!("{names} are too close to tell whether they touch or overlap.{what}");
                }
            }
        }
        if result.outcome == Outcome::Interferes {
            result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
        }
    }
    if let (Some(asked), Some(ClearanceOutcome::Undecided)) = (clearance, result.clearance) {
        // The meshes' own distance is the best there is.
        let Some(apart) = result.distance.hi.map(|hi| (hi - margin).max(0.0)) else { return };
        result.clearance = match result.outcome {
            Outcome::Interferes | Outcome::Touching => Some(ClearanceOutcome::Below),
            _ if apart <= asked => Some(ClearanceOutcome::Below),
            Outcome::Clear => Some(ClearanceOutcome::Met),
            // One may lie inside the other.
            Outcome::TouchingOrUndecided => return,
        };
        if result.outcome == Outcome::Clear {
            result.distance = DistanceBounds { lo: apart, hi: Some(apart) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::geometry::tests_support::{block, boxes};
    use super::super::material::shared;
    use super::*;

    const CHORD: f64 = 0.01;

    /// Flat surfaces `side` mm square around `centre`, in two triangles, turned by `turn`.
    fn sheet(centre: [f64; 3], side: f64, turn: glam::DQuat) -> Solid {
        let at = |x: f64, y: f64| turn * DVec3::new(x * side, y * side, 0.0) + DVec3::from_array(centre);
        let [a, b, c, d] = [at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
        Solid::new(vec![[a, b, c], [a, c, d]], vec![0, 0], CHORD).with_inside(Inside::Nothing)
    }

    /// A block that lost the triangle `lost`.
    fn torn(lo: [f64; 3], hi: [f64; 3], lost: usize) -> Solid {
        let whole = block(lo, hi, CHORD);
        let tris = (0..whole.count()).filter(|t| *t != lost).map(|t| whole.triangle(t as u32)).collect();
        Solid::new(tris, vec![0; whole.count() - 1], CHORD).with_inside(Inside::Unknown)
    }

    /// All of a part's bodies in one mesh, as a check has them.
    fn whole(bodies: &[&Solid]) -> Solid {
        let triangles = |s: &Solid| (0..s.count() as u32).map(|t| s.triangle(t)).collect::<Vec<_>>();
        let tris: Vec<_> = bodies.iter().flat_map(|s| triangles(s)).collect();
        let alike = bodies.iter().all(|s| s.inside == bodies[0].inside);
        let faces = vec![0; tris.len()];
        Solid::new(tris, faces, CHORD).with_inside(if alike { bodies[0].inside } else { Inside::Unknown })
    }

    fn check(a: &Solid, b: &Solid, clearance: Option<f64>) -> PairResult {
        check_parts(&[a], &[b], clearance)
    }

    fn check_parts(a: &[&Solid], b: &[&Solid], clearance: Option<f64>) -> PairResult {
        let both = [(a, b), (b, a)].map(|(a, b)| {
            let (all_a, all_b) = (whole(a), whole(b));
            let mut result = super::super::compare(&all_a, &all_b, || shared(a, b), clearance).0;
            settle(&mut result, (&all_a, a), (&all_b, b), clearance);
            result
        });
        assert_eq!(both[0].outcome, both[1].outcome, "{both:#?}");
        both[0].clone()
    }

    fn outcome(a: &Solid, b: &Solid) -> Outcome {
        check(a, b, None).outcome
    }

    #[test]
    fn surfaces_that_pass_through_a_solid_are_never_said_to_touch_it() {
        let flat = glam::DQuat::IDENTITY;
        let solid = block([-10.0, -8.0, 0.0], [10.0, 8.0, 12.0], CHORD);
        // No corner or middle of its two triangles is in the block, wherever it is moved to.
        for (x, y) in [(0.0, 0.0), (31.0, -17.0), (-55.0, 60.0), (80.0, 70.0)] {
            let r = check(&sheet([x, y, 6.0], 180.0, flat), &solid, None);
            assert_eq!(r.outcome, Outcome::Interferes, "{x} {y}: {r:#?}");
            let z = r.witness.unwrap()[2];
            assert!((z - 6.0).abs() < 1e-9, "{r:#?}");
        }
        // As thin as the margin tells, on its edge, and through a wall of it only.
        let upright = glam::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        assert_eq!(outcome(&sheet([0.0, 0.0, 11.9], 180.0, flat), &solid), Outcome::Interferes);
        assert_eq!(outcome(&sheet([55.0, 7.9, 40.0], 100.0, upright), &solid), Outcome::Interferes);
        let plate = boxes(&[([-90.0, -90.0, 0.0], [90.0, 90.0, 0.2])], CHORD);
        assert_eq!(outcome(&sheet([3.0, 5.0, 50.0], 100.0, upright), &plate), Outcome::Interferes);
        // On a face, a hair into it, and near it.
        assert_eq!(outcome(&sheet([0.0, 0.0, 12.0], 30.0, flat), &solid), Outcome::Touching);
        assert_eq!(outcome(&sheet([0.0, 0.0, 11.995], 30.0, flat), &solid), Outcome::Touching);
        assert_eq!(outcome(&sheet([0.0, 0.0, 12.5], 180.0, flat), &solid), Outcome::Clear);
        // All of it inside.
        assert_eq!(outcome(&sheet([0.0, 0.0, 6.0], 4.0, flat), &solid), Outcome::Interferes);
    }

    #[test]
    fn a_solid_too_thin_to_hold_a_ball_is_seen_to_pass_through_another() {
        let solid = block([-10.0, -8.0, 0.0], [10.0, 8.0, 12.0], CHORD);
        let foil = |z: f64| block([-90.0, -90.0, z], [90.0, 90.0, z + 0.015], CHORD);
        assert_eq!(outcome(&foil(6.0), &solid), Outcome::Interferes);
        assert_eq!(outcome(&foil(12.0), &solid), Outcome::Touching);
        // Solids that touch at a face, an edge and a corner.
        for at in [[10.0, -8.0, 0.0], [10.0, 8.0, 0.0], [10.0, 8.0, 12.0]] {
            let other = block(at, at.map(|v| v + 9.0), CHORD);
            assert_eq!(outcome(&other, &solid), Outcome::Touching, "{at:?}");
        }
    }

    #[test]
    fn surfaces_that_cross_surfaces_are_never_said_to_touch() {
        let flat = glam::DQuat::IDENTITY;
        let upright = glam::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        let floor = sheet([0.0; 3], 100.0, flat);
        assert_eq!(outcome(&sheet([0.0, 0.0, 0.0], 60.0, upright), &floor), Outcome::Interferes);
        assert_eq!(outcome(&sheet([7.0, 3.0, 20.0], 60.0, upright), &floor), Outcome::Interferes);
        // It stands on it, or lies on it.
        assert_eq!(outcome(&sheet([7.0, 3.0, 30.0], 60.0, upright), &floor), Outcome::Touching);
        assert_eq!(outcome(&sheet([7.0, 3.0, 0.0], 60.0, flat), &floor), Outcome::Touching);
        // Less far through it than can be told.
        assert_eq!(outcome(&sheet([7.0, 3.0, 29.99], 60.0, upright), &floor), Outcome::TouchingOrUndecided);
    }

    /// Turned any way, the corners are off by the last digit: a surface that rests on another is
    /// then a hair into it as often as above it.
    #[test]
    fn surfaces_that_rest_on_surfaces_touch_whichever_way_both_are_turned() {
        let upright = glam::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        let mut wrong = Vec::new();
        for n in 0..60 {
            let n = f64::from(n);
            let turn = glam::DQuat::from_euler(glam::EulerRot::XYZ, 0.37 * n, 1.13 * n, 2.71 * n);
            let placed = |at: [f64; 3], side: f64, own: glam::DQuat| {
                sheet((turn * DVec3::from_array(at)).to_array(), side, turn * own)
            };
            let flat = glam::DQuat::IDENTITY;
            let floor = placed([0.0; 3], 100.0, flat);
            for (at, own, expected) in [
                ([7.0, 3.0, 30.0], upright, Outcome::Touching),
                ([7.0, 3.0, 0.0], flat, Outcome::Touching),
                ([7.0, 3.0, 29.99], upright, Outcome::TouchingOrUndecided),
                ([7.0, 3.0, 20.0], upright, Outcome::Interferes),
            ] {
                let found = outcome(&placed(at, 60.0, own), &floor);
                if found != expected {
                    wrong.push(format!("{at:?} turned {n}: {found:?}, not {expected:?}"));
                }
            }
            // Folded square and laid into the fold of another: no one move is clear of both sides.
            let folded = |side: f64| {
                let half = 0.5 * side;
                let sides = [placed([0.0, half, 0.0], side, flat), placed([0.0, 0.0, half], side, upright)];
                let tris: Vec<_> = sides.iter().flat_map(|s| [s.triangle(0), s.triangle(1)]).collect();
                Solid::new(tris, vec![0; 4], CHORD).with_inside(Inside::Nothing)
            };
            if outcome(&folded(60.0), &folded(100.0)) == Outcome::Interferes {
                wrong.push(format!("folded, turned {n}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_part_that_does_not_close_is_undecided_unless_it_is_gone_through() {
        let a = torn([0.0; 3], [20.0; 3], 0);
        let solid = |at: [f64; 3], size: f64| block(at, at.map(|v| v + size), CHORD);
        // Sunk into it, torn or whole.
        assert_eq!(outcome(&a, &torn([15.0, 5.0, 5.0], [35.0, 15.0, 15.0], 0)), Outcome::Interferes);
        assert_eq!(outcome(&a, &solid([15.0, 5.0, 5.0], 10.0)), Outcome::Interferes);
        // Against it, and all inside it: which side of it is material is not known.
        assert_eq!(outcome(&a, &solid([20.0, 5.0, 5.0], 10.0)), Outcome::TouchingOrUndecided);
        let r = check(&a, &solid([8.0, 8.0, 8.0], 4.0), Some(1.0));
        assert_eq!(r.outcome, Outcome::TouchingOrUndecided, "{r:#?}");
        assert_eq!(r.clearance, Some(ClearanceOutcome::Undecided), "{r:#?}");
        assert_eq!(outcome(&a, &solid([30.0, 5.0, 5.0], 10.0)), Outcome::Clear);
    }

    #[test]
    fn a_body_that_does_not_close_leaves_the_others_of_its_part_decided() {
        let solid = |at: [f64; 3], size: [f64; 3]| block(at, std::array::from_fn(|i| at[i] + size[i]), CHORD);
        let (first, lapped) = (solid([0.0; 3], [10.0; 3]), solid([5.0, 0.0, 0.0], [10.0; 3]));
        let torn = torn([40.0, 0.0, 0.0], [60.0, 20.0, 20.0], 0);
        let part = [&first, &lapped, &torn];
        let says = |other: &Solid, clearance| {
            let r = check_parts(&part, &[other], clearance);
            (r.outcome, r.clearance)
        };
        // Between them, in the box around the part.
        let between = solid([20.0, 2.0, 2.0], [10.0, 4.0, 4.0]);
        assert_eq!(says(&between, None), (Outcome::Clear, None));
        assert_eq!(says(&between, Some(4.0)), (Outcome::Clear, Some(ClearanceOutcome::Met)));
        assert_eq!(says(&between, Some(6.0)), (Outcome::Clear, Some(ClearanceOutcome::Below)));
        // Against a whole body, through it, and all inside where two share space.
        assert_eq!(says(&solid([15.0, 2.0, 2.0], [5.0; 3]), None).0, Outcome::Touching);
        assert_eq!(says(&solid([12.0, 2.0, 2.0], [9.0, 0.015, 4.0]), None).0, Outcome::Interferes);
        assert_eq!(says(&solid([6.0, 2.0, 2.0], [2.0; 3]), None).0, Outcome::Interferes);
        // Inside the one that does not close.
        assert_eq!(says(&solid([45.0, 5.0, 5.0], [5.0; 3]), None).0, Outcome::TouchingOrUndecided);
    }
}
