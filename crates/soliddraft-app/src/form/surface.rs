//! The picture of a form: its smooth faces from the kernel's own surface, as a display mesh.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{DVec3, Vec3};
use soliddraft_form::{Axis, Cage, Num};
use soliddraft_kernel_api::{self as api, FormPatch, Kernel};

use crate::document::{DisplayEdge, DisplayMesh};

/// What the view shows of a cage.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shown {
    pub(super) cage: Cage,
    /// The smooth body, and the cage's own flat faces.
    pub(super) smooth: Arc<DisplayMesh>,
    pub(super) flat: Arc<DisplayMesh>,
    /// The cage face of each triangle of the smooth body.
    pub(super) faces: Arc<Vec<u32>>,
    /// The body's lowest and highest point on each axis.
    pub(super) body: [[f64; 2]; 3],
}

/// The cage as the kernel reads it.
pub(crate) fn kernel_cage(cage: &Cage) -> api::Cage {
    let mirror = |mirror: &soliddraft_form::Mirror| api::CageMirror {
        axis: match mirror.axis() {
            Axis::X => api::CageAxis::X,
            Axis::Y => api::CageAxis::Y,
            Axis::Z => api::CageAxis::Z,
        },
        points: (0..).zip(mirror.image()).filter(|(p, image)| p <= *image).map(|(p, image)| [p, *image]).collect(),
    };
    api::Cage {
        form: api::CAGE_FORM,
        points: cage.points().iter().map(|p| p.map(|v| v.to_string())).collect(),
        point_ids: cage.point_ids().iter().copied().map(u64::from).collect(),
        faces: cage.faces().to_vec(),
        face_ids: cage.face_ids().iter().copied().map(u64::from).collect(),
        next_id: u64::from(cage.next_id()),
        mirror: cage.mirrors().iter().map(mirror).collect(),
    }
}

/// The cage a part holds, for the tools.
pub(super) fn own_cage(cage: &api::Cage) -> Result<Cage, String> {
    let written = serde_json::to_value(cage).map_err(|error| error.to_string())?;
    serde_json::from_value(written).map_err(|error| error.to_string())
}

/// The weights of the four control points a cubic spline takes at a parameter, and of its
/// slope, with the first one's place.
struct Weights {
    first: usize,
    value: [f64; 4],
    slope: [f64; 4],
}

impl Weights {
    fn at(knots: &[f64], t: f64) -> Weights {
        let last = knots.len() - 5;
        let span = (3..=last).rev().find(|&i| knots[i] <= t && knots[i] < knots[i + 1]).unwrap_or(3);
        let part = |i: usize, degree: usize, own: &[f64]| {
            // The Cox and de Boor step: the share of the two functions one degree down.
            let of = |i: usize| i.checked_sub(span - (degree - 1)).and_then(|k| own.get(k)).copied().unwrap_or(0.0);
            let up = knots[i + degree] - knots[i];
            let down = knots[i + degree + 1] - knots[i + 1];
            (if up > 0.0 { of(i) / up } else { 0.0 }, if down > 0.0 { of(i + 1) / down } else { 0.0 })
        };
        let mut own = vec![1.0];
        let mut slope = [0.0; 4];
        for degree in 1..=3 {
            let first = span - degree;
            let shares: Vec<(f64, f64)> = (first..=span).map(|i| part(i, degree, &own)).collect();
            if degree == 3 {
                for (slope, (a, b)) in slope.iter_mut().zip(&shares) {
                    *slope = 3.0 * (a - b);
                }
            }
            own = (first..=span)
                .zip(shares)
                .map(|(i, (a, b))| (t - knots[i]) * a + (knots[i + degree + 1] - t) * b)
                .collect();
        }
        Weights { first: span - 3, value: [own[0], own[1], own[2], own[3]], slope }
    }
}

/// A point of a patch, and its slopes along u and v.
fn point(patch: &FormPatch, u: &Weights, v: &Weights) -> [DVec3; 3] {
    let mut out = [DVec3::ZERO; 3];
    for i in 0..4 {
        let row = &patch.points[u.first + i];
        let (mut along, mut across) = (DVec3::ZERO, DVec3::ZERO);
        for j in 0..4 {
            let p = row[v.first + j];
            let p = DVec3::new(p.x, p.y, p.z);
            along += p * v.value[j];
            across += p * v.slope[j];
        }
        out[0] += along * u.value[i];
        out[1] += along * u.slope[i];
        out[2] += across * u.value[i];
    }
    out
}

/// Pieces along each side of a face: finer where there are few faces, and the same for all, so
/// that neighbours meet at the same points of their edge.
fn pieces(faces: usize) -> usize {
    match faces {
        0..=150 => 16,
        151..=600 => 8,
        _ => 4,
    }
}

/// The smooth body of a cage.
pub(super) fn smooth(cage: &Cage, kernel: &dyn Kernel) -> Result<Shown, String> {
    let patches = kernel.form_surface(&kernel_cage(cage)).map_err(|error| error.to_string())?;
    let n = pieces(patches.len());
    let mut mesh = Mesh::default();
    let mut weights: Vec<(Vec<f64>, Vec<Weights>)> = Vec::new();
    let mut faces = Vec::new();
    let mut body = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
    let mut best = Vec::with_capacity(patches.len());
    for (patch, corners) in patches.iter().zip(cage.faces()) {
        for knots in [&patch.knots_u, &patch.knots_v] {
            if !weights.iter().any(|(own, _)| own == knots) {
                let end = knots.last().copied().unwrap_or(1.0);
                let at = (0..=n).map(|i| Weights::at(knots, end * i as f64 / n as f64)).collect();
                weights.push((knots.clone(), at));
            }
        }
        let of = |knots: &[f64]| &weights.iter().find(|(own, _)| own == knots).expect("made above").1;
        let (us, vs) = (of(&patch.knots_u), of(&patch.knots_v));
        let start = mesh.0.positions.len() as u32;
        let mut extremes = [[(f64::INFINITY, 0, 0), (f64::NEG_INFINITY, 0, 0)]; 3];
        for (i, u) in us.iter().enumerate() {
            for (j, v) in vs.iter().enumerate() {
                let [at, along, across] = point(patch, u, v);
                mesh.vertex(at, along.cross(across));
                for axis in 0..3 {
                    let [low, high] = &mut extremes[axis];
                    if at[axis] < low.0 {
                        *low = (at[axis], i, j);
                    }
                    if at[axis] > high.0 {
                        *high = (at[axis], i, j);
                    }
                }
            }
        }
        for axis in 0..3 {
            body[axis][0] = body[axis][0].min(extremes[axis][0].0);
            body[axis][1] = body[axis][1].max(extremes[axis][1].0);
        }
        best.push(extremes);
        let wide = n as u32 + 1;
        let id = |i: usize, j: usize| start + i as u32 * wide + j as u32;
        for i in 0..n {
            for j in 0..n {
                let [a, b, c, d] = [id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)];
                mesh.0.indices.extend([a, b, c, a, c, d]);
            }
        }
        faces.extend(std::iter::repeat_n(patch.face as u32, 2 * n * n));
        // Each edge is drawn once, by the face that runs along it upwards.
        for side in 0..4 {
            if corners[side] < corners[(side + 1) % 4] {
                let along = |k: usize| match side {
                    0 => id(k, 0),
                    1 => id(n, k),
                    2 => id(k, n),
                    _ => id(0, k),
                };
                let line = (0..=n).map(|k| mesh.0.positions[along(k) as usize]).collect::<Vec<_>>();
                mesh.line(&line);
            }
        }
    }
    // The furthest points lie between the ones drawn.
    for axis in 0..3 {
        let near = 0.02 * (body[axis][1] - body[axis][0]);
        for end in 0..2 {
            let sign = if end == 0 { -1.0 } else { 1.0 };
            let edge = body[axis][end];
            for (patch, extremes) in patches.iter().zip(&best) {
                let (value, i, j) = extremes[axis][end];
                if (edge - value).abs() <= near {
                    let far = furthest(patch, axis, sign, [i as f64 / n as f64, j as f64 / n as f64], 1.0 / n as f64);
                    body[axis][end] = sign * (sign * body[axis][end]).max(far);
                }
            }
        }
    }
    Ok(Shown { cage: cage.clone(), smooth: Arc::new(mesh.0), flat: Arc::new(flat(cage)), faces: Arc::new(faces), body })
}

/// `sign` times the furthest a patch goes along an axis, near a point of it: a search that
/// halves its step each time no neighbour is further.
fn furthest(patch: &FormPatch, axis: usize, sign: f64, mut at: [f64; 2], mut step: f64) -> f64 {
    let ends = [&patch.knots_u, &patch.knots_v].map(|knots| knots.last().copied().unwrap_or(1.0));
    let value = |[u, v]: [f64; 2]| {
        let (u, v) = (Weights::at(&patch.knots_u, u * ends[0]), Weights::at(&patch.knots_v, v * ends[1]));
        sign * point(patch, &u, &v)[0][axis]
    };
    let mut best = value(at);
    while step > 1e-6 {
        let around = [[step, 0.0], [-step, 0.0], [0.0, step], [0.0, -step]];
        let next = around
            .map(|by| [(at[0] + by[0]).clamp(0.0, 1.0), (at[1] + by[1]).clamp(0.0, 1.0)])
            .map(|at| (value(at), at))
            .into_iter()
            .max_by(|a, b| a.0.total_cmp(&b.0));
        match next {
            Some((further, to)) if further > best => (best, at) = (further, to),
            _ => step /= 2.0,
        }
    }
    best
}

/// The cage's own faces, each as two triangles.
fn flat(cage: &Cage) -> DisplayMesh {
    let mut mesh = Mesh::default();
    let mut drawn: HashMap<(u32, u32), ()> = HashMap::new();
    for face in cage.faces() {
        let corners = face.map(|p| DVec3::from(cage.points()[p as usize].map(Num::to_f64)));
        let [a, b, c, d] = corners;
        let normal = (c - a).cross(d - b);
        let start = mesh.0.positions.len() as u32;
        for corner in corners {
            mesh.vertex(corner, normal);
        }
        mesh.0.indices.extend([0, 1, 2, 0, 2, 3].map(|k| start + k));
        for side in 0..4 {
            let (from, to) = (face[side], face[(side + 1) % 4]);
            if drawn.insert((from.min(to), from.max(to)), ()).is_none() {
                mesh.line(&[corners[side].as_vec3(), corners[(side + 1) % 4].as_vec3()]);
            }
        }
    }
    mesh.0
}

#[derive(Default)]
struct Mesh(DisplayMesh);

impl Mesh {
    fn vertex(&mut self, at: DVec3, normal: DVec3) {
        self.0.positions.push(at.as_vec3());
        self.0.normals.push(normal.normalize_or(DVec3::Z).as_vec3());
        self.0.face_picks.push(0);
        self.0.face_features.push(0);
        self.0.face_appearances.push(0);
    }

    fn line(&mut self, points: &[Vec3]) {
        let segments = points.windows(2).flat_map(|pair| [pair[0], pair[1]]).collect();
        self.0.edges.push(DisplayEdge { pick: 0, segments });
    }
}
