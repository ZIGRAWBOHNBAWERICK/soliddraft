//! Freeform shapes: the faces that follow a control cage.
//!
//! The cage itself, its file form, its rules and its tools are [`soliddraft_form`]'s. A kernel
//! turns a cage into a smooth body, one bicubic face for each face of the cage.
//! [`Kernel::form_surface`](crate::Kernel::form_surface) gives those faces quickly, in
//! floating point, for drawing and picking; [`Kernel::form_solid`](crate::Kernel::form_solid)
//! builds the checked solid. Parts save the cage, never the surface.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One face of a cage's surface: a bicubic B-spline, in ordinary floating point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormPatch {
    /// The lasting number of the cage face.
    pub face: u32,
    /// The knots along u, from the face's first point to its second.
    pub knots_u: Vec<f64>,
    /// The knots along v.
    pub knots_v: Vec<f64>,
    /// The control points: `points[i][j]`, `i` along u and `j` along v. The normal
    /// `du x dv` points out of the body.
    pub points: Vec<Vec<Vec3>>,
}

/// The lowest and highest point of the surface on each axis, to a thousandth of a millimetre:
/// the overall size of the smooth body.
pub fn form_bounds(patches: &[FormPatch]) -> [[f64; 2]; 3] {
    let pieces: Vec<[Net; 3]> = patches.iter().flat_map(bezier_pieces).collect();
    [0, 1, 2].map(|axis| {
        let nets = |sign: f64| pieces.iter().map(move |piece| piece[axis].map(|row| row.map(|v| sign * v)));
        [-highest(nets(-1.0).collect()), highest(nets(1.0).collect())]
    })
}

/// One coordinate of a bicubic Bezier piece.
type Net = [[f64; 4]; 4];

/// The patch cut at its knots into Bezier pieces, one net for each axis.
fn bezier_pieces(patch: &FormPatch) -> Vec<[Net; 3]> {
    let along_u: Vec<Vec<Vec3>> = {
        // Each column is one curve along u.
        let columns = patch.points.first().map_or(0, Vec::len);
        let cut: Vec<Vec<Vec3>> = (0..columns)
            .map(|j| bezier_curve(&patch.knots_u, patch.points.iter().map(|row| row[j]).collect()))
            .collect();
        (0..cut.first().map_or(0, Vec::len)).map(|i| cut.iter().map(|column| column[i]).collect()).collect()
    };
    let net: Vec<Vec<Vec3>> = along_u.into_iter().map(|row| bezier_curve(&patch.knots_v, row)).collect();
    let (rows, columns) = (net.len() / 4, net.first().map_or(0, Vec::len) / 4);
    let piece = |(a, b): (usize, usize)| {
        let at = |i: usize, j: usize| net[4 * a + i][4 * b + j];
        [|p: Vec3| p.x, |p: Vec3| p.y, |p: Vec3| p.z].map(|of| [0, 1, 2, 3].map(|i| [0, 1, 2, 3].map(|j| of(at(i, j)))))
    };
    (0..rows).flat_map(|a| (0..columns).map(move |b| (a, b))).map(piece).collect()
}

/// A cubic B-spline with clamped ends as Bezier segments of four points each, by inserting
/// every inner knot until it stands three times.
fn bezier_curve(knots: &[f64], mut points: Vec<Vec3>) -> Vec<Vec3> {
    let mut knots = knots.to_vec();
    let mut i = 4;
    while i + 4 < knots.len() {
        let t = knots[i];
        let mut times = knots.iter().filter(|k| **k == t).count();
        while times < 3 {
            // Boehm's insertion of `t` into the span that ends at its first copy.
            let span = knots.iter().rposition(|k| *k <= t).unwrap_or(3);
            let inserted = (span - 2..=span - times)
                .map(|p| {
                    let share = (t - knots[p]) / (knots[p + 3] - knots[p]);
                    points[p - 1] + (points[p] - points[p - 1]) * share
                })
                .collect::<Vec<_>>();
            points.splice(span - 2..span - times, inserted);
            knots.insert(span + 1, t);
            times += 1;
        }
        i += times;
    }
    // Segments share their end points; give each its own four.
    (0..(points.len().saturating_sub(1)) / 3).flat_map(|s| points[3 * s..3 * s + 4].to_vec()).collect()
}

/// The highest value of the pieces, to within 0.0005: a piece whose control points do not
/// reach above the best value found cannot hold a higher one, and any other is quartered.
fn highest(mut pieces: Vec<Net>) -> f64 {
    let corners = |net: &Net| net[0][0].max(net[0][3]).max(net[3][0]).max(net[3][3]);
    let mut best = pieces.iter().map(corners).fold(f64::NEG_INFINITY, f64::max);
    while let Some(net) = pieces.pop() {
        if net.iter().flatten().all(|v| *v <= best + 0.0005) {
            continue;
        }
        let halves = |curve: [f64; 4]| {
            let [a, b, c, d] = curve;
            let (ab, bc, cd) = ((a + b) / 2.0, (b + c) / 2.0, (c + d) / 2.0);
            let (abc, bcd) = ((ab + bc) / 2.0, (bc + cd) / 2.0);
            let middle = (abc + bcd) / 2.0;
            [[a, ab, abc, middle], [middle, bcd, cd, d]]
        };
        let turned = |net: Net| -> Net { [0, 1, 2, 3].map(|j| [0, 1, 2, 3].map(|i| net[i][j])) };
        for half in [0, 1] {
            let cut = turned(net.map(|row| halves(row)[half]));
            for other in [0, 1] {
                let quarter = cut.map(|row| halves(row)[other]);
                best = best.max(corners(&quarter));
                pieces.push(quarter);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A patch with inner knots whose highest point lies between its control points.
    #[test]
    fn bounds_find_the_top_of_a_bulge() {
        let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 2.0, 2.0];
        let lift = [0.0, 0.0, 3.0, 0.0, 0.0];
        let points = (0..5)
            .map(|i| {
                (0..5).map(|j| Vec3::new(f64::from(i), f64::from(j), lift[i as usize] * lift[j as usize])).collect()
            })
            .collect();
        let patch = FormPatch { face: 1, knots_u: knots.clone(), knots_v: knots, points };
        let [x, _, z] = form_bounds(&[patch]);
        // The middle basis function of these knots peaks at one half.
        assert_eq!(x, [0.0, 4.0]);
        assert!(z[0].abs() < 1e-9 && (z[1] - 2.25).abs() < 0.001, "{z:?}");
    }
}
