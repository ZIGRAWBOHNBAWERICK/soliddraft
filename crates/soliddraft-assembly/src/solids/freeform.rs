//! A subdivision surface as a freeform part: the engine's smooth faces of its control cage,
//! taken where they stay near the mesh the surface refines to.

use std::collections::HashMap;
use std::sync::Arc;

use glam::DVec3;
use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::{Cage, FaceRole, FittedFaces, FormPatch, Kernel};
use soliddraft_model::{AppearanceTarget, Command, Document as PartDocument, FeatureKind, FeatureStatus, FormFeature};

use super::{SolidJob, SolidLook, SolidPart, SolidReport, Style, appearance, millimetres, nameable, triangle};
use crate::mesh::DisplayMesh;
use crate::step::{drawn, said};

/// The stations along each side of a smooth face at which its distance to the mesh is
/// taken: a number that falls between the refined mesh's own points.
const STATIONS: usize = 8;
/// The distance allowed when none is asked for, as a share of the cage's mean edge: near a
/// point where other than four faces meet, the engine's faces round the surface a little
/// differently from Catmull and Clark's own limit.
const NEAR: f64 = 0.03;

/// The mesh's triangles by the cells of a grid they reach, to find the nearest to a point.
struct Near<'a> {
    mesh: &'a DisplayMesh,
    cell: f64,
    cells: HashMap<[i64; 3], Vec<u32>>,
}

impl<'a> Near<'a> {
    fn new(mesh: &'a DisplayMesh) -> Near<'a> {
        let count = mesh.triangle_count() as u32;
        let spans = (0..count).map(|t| {
            let [a, b, c] = triangle(mesh, t);
            (a.max(b).max(c) - a.min(b).min(c)).max_element()
        });
        // Twice the mean size of a triangle, so that most reach a few cells.
        let cell = (2.0 * spans.sum::<f64>() / f64::from(count.max(1))).max(1e-6);
        let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
        for t in 0..count {
            let [a, b, c] = triangle(mesh, t);
            let [low, high] = [a.min(b).min(c), a.max(b).max(c)].map(|p| (p / cell).floor().as_i64vec3());
            for x in low.x..=high.x {
                for y in low.y..=high.y {
                    for z in low.z..=high.z {
                        cells.entry([x, y, z]).or_default().push(t);
                    }
                }
            }
        }
        Near { mesh, cell, cells }
    }

    /// The nearest triangle to `p` and how far it is, looked for no farther than `most`.
    fn nearest(&self, p: DVec3, most: f64) -> Option<(u32, f64)> {
        let at = (p / self.cell).floor().as_i64vec3();
        let rings = (most / self.cell).ceil().min(64.0) as i64;
        let mut best: Option<(u32, f64)> = None;
        for ring in 0..=rings {
            // Nothing in a farther ring is nearer than this.
            if best.is_some_and(|(_, d)| d <= (ring - 1) as f64 * self.cell) {
                break;
            }
            for x in -ring..=ring {
                for y in -ring..=ring {
                    for z in -ring..=ring {
                        if x.abs().max(y.abs()).max(z.abs()) != ring {
                            continue;
                        }
                        for &t in self.cells.get(&[at.x + x, at.y + y, at.z + z]).into_iter().flatten() {
                            let d = p.distance(closest(p, triangle(self.mesh, t)));
                            if best.is_none_or(|(_, held)| d < held) {
                                best = Some((t, d));
                            }
                        }
                    }
                }
            }
        }
        best
    }
}

/// The point of a triangle nearest `p` (Ericson, "Real-Time Collision Detection", 5.1.5).
fn closest(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 >= d3 && d5 >= d6 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    a + ab * (vb / (va + vb + vc)) + ac * (vc / (va + vb + vc))
}

/// A point of a cubic B-spline curve (de Boor).
fn along(knots: &[f64], points: &[DVec3], t: f64) -> DVec3 {
    let mut span = 3;
    while span + 1 < points.len() && knots[span + 1] <= t {
        span += 1;
    }
    let mut d: [DVec3; 4] = std::array::from_fn(|i| points[span - 3 + i]);
    for level in 1..4 {
        for i in (level..4).rev() {
            let low = knots[span - 3 + i];
            let width = knots[span + 1 + i - level] - low;
            let share = if width > 0.0 { (t - low) / width } else { 0.0 };
            d[i] = d[i - 1].lerp(d[i], share);
        }
    }
    d[3]
}

/// The point of a smooth face at the shares `u` and `v` of its two directions.
fn point(patch: &FormPatch, u: f64, v: f64) -> DVec3 {
    let at = |knots: &[f64], share: f64| {
        let (low, high) = (knots[3], knots[knots.len() - 4]);
        low + share * (high - low)
    };
    let rows: Vec<DVec3> = patch
        .points
        .iter()
        .map(|row| {
            let row: Vec<DVec3> = row.iter().map(|p| DVec3::new(p.x, p.y, p.z)).collect();
            along(&patch.knots_v, &row, at(&patch.knots_v, v))
        })
        .collect();
    along(&patch.knots_u, &rows, at(&patch.knots_u, u))
}

fn mean_edge(cage: &Cage) -> f64 {
    let points: Vec<DVec3> = cage.points().iter().map(|p| DVec3::from_array(p.map(|v| v.to_f64()))).collect();
    let edges = cage.faces().iter().flat_map(|f| (0..4).map(move |i| (f[i], f[(i + 1) % 4])));
    let lengths: Vec<f64> = edges.map(|(a, b)| points[a as usize].distance(points[b as usize])).collect();
    lengths.iter().sum::<f64>() / lengths.len().max(1) as f64
}

/// The parts of `job` with the smooth faces of `cage`, or why `mesh` does not take them.
pub(super) fn parts(
    kernel: &Arc<dyn Kernel>,
    mesh: &DisplayMesh,
    cage: &Cage,
    job: &SolidJob,
) -> Result<Vec<SolidPart>, String> {
    let patches = kernel.form_surface(cage).map_err(said)?;
    let within_mm = job.within_mm.unwrap_or_else(|| NEAR * mean_edge(cage));
    let near = Near::new(mesh);
    let mut distance_mm = 0.0f64;
    let step = |i: usize| i as f64 / (STATIONS - 1) as f64;
    for patch in &patches {
        for i in 0..STATIONS {
            for j in 0..STATIONS {
                let p = point(patch, step(i), step(j));
                let found = near.nearest(p, 2.0 * within_mm.max(near.cell));
                distance_mm = distance_mm.max(found.map_or(f64::INFINITY, |(_, d)| d));
            }
        }
    }
    // Also where either is not a number.
    if distance_mm.is_nan() || distance_mm > within_mm {
        let far = match distance_mm {
            f64::INFINITY => "farther".to_owned(),
            d => millimetres(d),
        };
        return Err(format!("they would lie {far} from the mesh, and {} is allowed", millimetres(within_mm)));
    }
    let Some(first) = job.looks.first() else { return Ok(Vec::new()) };
    let mut built = PartDocument::new(first.name.clone(), kernel.clone());
    let kind = FeatureKind::Form(FormFeature { cage: cage.clone() });
    built
        .execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .map_err(|e| e.to_string())?;
    match built.features().iter().next().and_then(|f| built.status(f.id)) {
        Some(FeatureStatus::Ok) => {}
        Some(FeatureStatus::Failed(why)) => return Err(why.clone()),
        _ => return Err("the shape could not be built".into()),
    }
    // The triangle under the middle of each smooth face gives it its colour.
    let under: HashMap<u32, u32> = patches
        .iter()
        .filter_map(|p| Some((p.face, near.nearest(point(p, 0.5, 0.5), 4.0 * within_mm.max(near.cell))?.0)))
        .collect();
    let mut parts = Vec::with_capacity(job.looks.len());
    for look in &job.looks {
        let mut doc = built.fork();
        doc.new_identity();
        doc.set_name(look.name.clone());
        let mut notes = Vec::new();
        paint(&mut doc, look, &under)?;
        if !drawn(&doc) {
            notes.push("Some of its faces could not be drawn.".into());
        }
        if !nameable(&doc) {
            notes.push("A sketch, a hole or a fillet cannot use its faces.".into());
        }
        if look.textured {
            notes.push("Its images stay with the mesh; the part shows their average colour.".into());
        }
        let bodies = doc.live_bodies();
        let faces = bodies.iter().map(|(_, b)| kernel.topology(*b).map_or(0, |t| t.faces.len())).sum();
        let report = SolidReport {
            name: look.name.clone(),
            faces,
            solids: bodies.len(),
            fitted: FittedFaces { freeform: faces, ..FittedFaces::default() },
            stayed_flat: Vec::new(),
            triangles: mesh.triangle_count(),
            distance_mm,
            within_mm,
            // A freeform solid is what its feature makes, as one drawn by hand is.
            exact: true,
            notes,
        };
        let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
        parts.push(SolidPart { bytes, report });
    }
    Ok(parts)
}

/// The look's colour on the part, or on each face that of the mesh under it.
fn paint(doc: &mut PartDocument, look: &SolidLook, under: &HashMap<u32, u32>) -> Result<(), String> {
    let set =
        |target, appearance| Command::SetAppearance { target, appearance: Some(appearance), scope: ConfigScope::All };
    let mut styles: Vec<Option<Style>> = look.faces.iter().map(|(_, style)| *style).collect();
    styles.sort_unstable();
    styles.dedup();
    let mut commands = Vec::new();
    match styles.as_slice() {
        [] | [None] => commands.extend(look.colour.clone().map(|a| set(AppearanceTarget::Part, a))),
        [Some(style)] => commands.push(set(AppearanceTarget::Part, look.colour.clone().unwrap_or(appearance(*style)))),
        _ => {
            // The mesh face of a triangle, by the first triangle of the next one.
            let ends: Vec<u32> = look
                .faces
                .iter()
                .scan(0, |end, (count, _)| {
                    *end += count;
                    Some(*end)
                })
                .collect();
            let style_of = |t: u32| look.faces.get(ends.partition_point(|end| *end <= t)).and_then(|(_, s)| *s);
            for (_, body) in doc.live_bodies() {
                let topology = doc.kernel().topology(body).map_err(|e| e.to_string())?;
                for (face, name) in topology.faces.iter().zip(doc.body_face_refs(&topology)) {
                    let of = face.origins.iter().find_map(|o| match o.role {
                        FaceRole::Form { face } => Some(face),
                        _ => None,
                    });
                    let style = of.and_then(|of| under.get(&of)).and_then(|&t| style_of(t));
                    if let (Some(style), Ok(face)) = (style, name) {
                        commands.push(set(AppearanceTarget::Face { face }, appearance(style)));
                    }
                }
            }
        }
    }
    if !commands.is_empty() {
        doc.execute(Command::Batch { label: "Colours".into(), commands }).map_err(|e| e.to_string())?;
    }
    Ok(())
}
