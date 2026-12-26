//! Faces, edges and corners of a body that is not exact, as they are measured: on its display
//! sample and on the planes, axes and circles its own definition states. Their distances are
//! estimates that hold the body's tolerance.

use super::reading::Carrier;
use super::*;

/// Three points of a run, a third of it apart.
fn thirds(points: &[Vec3]) -> Option<[Vec3; 3]> {
    (points.len() > 3).then(|| [0, points.len() / 3, points.len() * 2 / 3].map(|i| points[i]))
}

/// The circle through three points.
fn circle([a, b, c]: [Vec3; 3]) -> Option<Form> {
    let (u, v) = (b - a, c - a);
    let normal = u.cross(v);
    let square = normal.dot(normal);
    let direction = normal.normalized()?;
    let centre = a + (normal.cross(u) * v.dot(v) + v.cross(normal) * u.dot(u)) * (0.5 / square);
    Some(Form::Circle { centre, normal: direction, radius: centre.distance(a) })
}

/// The sphere through the sampled corners farthest apart: where the bisecting planes of three
/// chords from one corner meet.
fn sphere(samples: &[[Vec3; 3]]) -> Option<Form> {
    let mut corners = samples.iter().flatten().copied();
    let a = corners.next()?;
    let far =
        |from: &dyn Fn(Vec3) -> f64| samples.iter().flatten().copied().max_by(|p, q| from(*p).total_cmp(&from(*q)));
    let b = far(&|p| p.distance(a))?;
    let c = far(&|p| (p - a).cross(b - a).length())?;
    let across = (b - a).cross(c - a);
    let d = far(&|p| (p - a).dot(across).abs())?;
    let (u, v, w) = (b - a, c - a, d - a);
    let volume = u.dot(v.cross(w));
    if volume.abs() < 1e-9 * u.length() * v.length() * w.length() {
        return None;
    }
    let to = (v.cross(w) * u.dot(u) + w.cross(u) * v.dot(v) + u.cross(v) * w.dot(w)) * (0.5 / volume);
    Some(Form::Sphere { centre: a + to, radius: to.length() })
}

impl Approximate {
    /// How far the body may be from what it stands for, in millimetres.
    fn tolerance(&self) -> f64 {
        match (&self.geometry, self.accuracy()) {
            (_, BodyAccuracy::Approximate { tolerance_mm }) => tolerance_mm.parse().unwrap_or(0.0),
            (Geometry::Imported { opened, index }, _) => imported_tolerance(opened, *index),
            _ => 0.0,
        }
    }

    pub(crate) fn measured_shape(&self, body: BodyId, entity: MeasuredEntity) -> KernelResult<MeasuredShape> {
        let options = catallax_mesh::MeshOptions::default();
        let topology = self.topology()?;
        let corner = |id: &VertexId| topology.vertex(*id).map(|v| v.position);
        let chord = options.chord_tolerance.to_f64_nearest();
        let shape = |samples: Vec<[Vec3; 3]>, straight: bool, form| MeasuredShape {
            samples,
            within: if straight { 0.0 } else { chord },
            tolerance: self.tolerance(),
            proven: false,
            form,
            near: None,
        };
        let undrawn = |what: &str| KernelError::Unsupported(format!("measure.no-shape: the {what} is not drawn"));
        match entity {
            MeasuredEntity::Vertex(vertex) => {
                let at = corner(&vertex)
                    .ok_or_else(|| KernelError::InvalidInput(format!("{body} has no vertex {vertex}")))?;
                Ok(MeasuredShape { tolerance: self.tolerance(), proven: false, ..MeasuredShape::point(at) })
            }
            MeasuredEntity::Edge(edge) => {
                let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
                let ends: Vec<_> = info.vertices.iter().filter_map(corner).collect();
                if let (CurveKind::Line, [a, b]) = (info.curve, &ends[..])
                    && let Some(direction) = (*b - *a).normalized()
                {
                    let form = Form::Line { point: *a, direction };
                    return Ok(shape(MeasuredShape::segments(&ends), true, form));
                }
                let drawn = self.edges(&options)?.into_iter().find(|line| line.edge == edge);
                let points = drawn.map(|line| line.points).filter(|p| p.len() > 1).ok_or_else(|| undrawn("edge"))?;
                let round = thirds(&points).filter(|_| info.curve == CurveKind::Circle).and_then(circle);
                Ok(shape(MeasuredShape::segments(&points), false, round.unwrap_or(Form::Other)))
            }
            MeasuredEntity::Face(face) => {
                let info = topology.face(face).ok_or(KernelError::UnknownFace { body, face })?;
                let key = self.faces.iter().find_map(|(key, id)| (*id == face).then_some(key));
                let sample = self.sample(&options)?;
                let samples: Vec<_> = sample
                    .triangles
                    .iter()
                    .filter(|t| Some(&t.face) == key)
                    .map(|t| t.vertices.map(|v| Vec3::from(sample.positions[v])))
                    .collect();
                if samples.is_empty() {
                    return Err(undrawn("face"));
                }
                let straight = info.surface == SurfaceKind::Plane
                    && info.edges.iter().all(|e| topology.edge(*e).is_some_and(|e| e.curve == CurveKind::Line));
                let reading = self.reading()?;
                let carrier = reading.faces.iter().find(|f| Some(&f.key) == key).map(|f| &f.carrier);
                let form = match carrier {
                    Some(Carrier::Plane { point, normal }) => reading::vec(normal)
                        .normalized()
                        .map(|normal| Form::Plane { point: reading::vec(point), normal }),
                    Some(Carrier::Cylinder { point, axis, radius }) => {
                        reading::vec(axis).normalized().map(|direction| Form::Cylinder {
                            point: reading::vec(point),
                            direction,
                            radius: radius.to_f64_nearest(),
                        })
                    }
                    Some(Carrier::Cone { apex, axis, .. }) => reading::vec(axis)
                        .normalized()
                        .map(|direction| Form::Cone { apex: reading::vec(apex), direction }),
                    _ if info.surface == SurfaceKind::Sphere => sphere(&samples),
                    _ => None,
                };
                Ok(shape(samples, straight, form.unwrap_or(Form::Other)))
            }
        }
    }

    /// The middle of a straight edge.
    pub(crate) fn edge_midpoint(&self, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
        let topology = self.topology()?;
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        let ends: Vec<_> = info.vertices.iter().filter_map(|id| topology.vertex(*id).map(|v| v.position)).collect();
        let (CurveKind::Line, [a, b]) = (info.curve, &ends[..]) else {
            let detail = format!("{edge} is not a finite straight edge");
            return Err(crate::query_error("edge_midpoint", Refusal::new("measure.unsupported-curve", detail)));
        };
        let middle = (*a + *b) * 0.5;
        Ok(PointProof { coordinates: [middle.x, middle.y, middle.z].map(estimate) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circles_and_spheres_are_found_through_their_points() {
        let v = Vec3::new;
        let Some(Form::Circle { centre, normal, radius }) = circle([v(5., 1., 2.), v(1., 5., 2.), v(-3., 1., 2.)])
        else {
            panic!("a circle")
        };
        assert!(centre.distance(v(1., 1., 2.)) < 1e-12 && (radius - 4.0).abs() < 1e-12, "{centre:?} {radius}");
        assert_eq!(normal.z.abs(), 1.0);
        assert!(circle([v(0., 0., 0.), v(1., 0., 0.), v(2., 0., 0.)]).is_none());
        let on = |x: f64, y: f64, z: f64| v(1., 2., 3.) + v(x, y, z).normalized().unwrap() * 6.0;
        let samples =
            [[on(1., 0., 0.), on(0., 1., 0.), on(0., 0., 1.)], [on(1., 1., 0.), on(0., 1., 1.), on(-1., 0., 1.)]];
        let Some(Form::Sphere { centre, radius }) = sphere(&samples) else { panic!("a sphere") };
        assert!(centre.distance(v(1., 2., 3.)) < 1e-9 && (radius - 6.0).abs() < 1e-9, "{centre:?} {radius}");
        let flat = [[v(0., 0., 0.), v(1., 0., 0.), v(0., 1., 0.)]];
        assert!(sphere(&flat).is_none());
    }
}
