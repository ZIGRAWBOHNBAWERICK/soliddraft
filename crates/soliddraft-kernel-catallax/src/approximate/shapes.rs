//! Faces, edges and corners of a body that is not exact, as they are measured: on its display
//! sample and on the planes, axes and circles its own definition states. Their distances are
//! estimates that hold the body's tolerance.

use super::reading::Carrier;
use super::*;

/// Points this close to a form, for its size, lie on it. A file that writes a circle or a
/// cylinder as a spline states it to its last digit.
const ON_FORM: f64 = 1e-6;

/// Fewer points than this may lie on a form by chance: a shallow curve can be drawn by its
/// ends alone.
const ENOUGH: usize = 8;

fn enough(points: &[Vec3]) -> bool {
    let mut distinct: Vec<Vec3> = Vec::new();
    for p in points {
        if distinct.iter().all(|q| q.distance(*p) > ON_FORM) {
            distinct.push(*p);
        }
        if distinct.len() == ENOUGH {
            return true;
        }
    }
    false
}

/// Whether every point lies on the form, or as close as a body of this tolerance states them.
fn holds(form: Form, points: &[Vec3], tolerance: f64) -> bool {
    let off = tolerance.max(ON_FORM * (1.0 + form.radius().unwrap_or(0.0)));
    points.iter().all(|p| form.nearest(*p).is_some_and(|on| on.distance(*p) <= off))
}

/// The line or circle a run of points lies on.
fn curve_through(points: &[Vec3]) -> Option<Form> {
    let (first, last) = (*points.first()?, *points.last()?);
    if let Some(direction) = (last - first).normalized() {
        let line = Form::Line { point: first, direction };
        if holds(line, points, 0.0) {
            return Some(line);
        }
    }
    circle(thirds(points)?).filter(|form| holds(*form, points, 0.0))
}

/// Three points of a run, a third of it apart.
fn thirds(points: &[Vec3]) -> Option<[Vec3; 3]> {
    (points.len() > 3).then(|| [0, points.len() / 3, points.len() * 2 / 3].map(|i| points[i]))
}

/// A circle fitted to an arc of a sixth of a turn or more is off by at most this many times
/// what its points are.
const FITTED: f64 = 8.0;

/// The circle a run of points follows within the body's tolerance, where the run turns far
/// enough to tell its size.
fn circle_near(points: &[Vec3], tolerance: f64) -> Option<Form> {
    let form = circle(thirds(points)?)?;
    let reach = points.iter().map(|p| p.distance(points[0])).fold(0.0, f64::max);
    (form.radius()? <= reach && holds(form, points, tolerance * FITTED)).then_some(form)
}

/// The plane or cylinder a face's sampled corners lie on. A cylinder is the one through a
/// round edge of the face, its corners as close as the body's tolerance states them, or has
/// its axis along a straight edge.
fn surface_through(corners: &[Vec3], edges: &[Form], tolerance: f64) -> Option<Form> {
    let first = *corners.first().filter(|_| enough(corners))?;
    let far = |from: &dyn Fn(Vec3) -> f64| corners.iter().copied().max_by(|p, q| from(*p).total_cmp(&from(*q)));
    let second = far(&|p| p.distance(first))?;
    let third = far(&|p| (p - first).cross(second - first).length())?;
    if let Some(normal) = (second - first).cross(third - first).normalized() {
        let plane = Form::Plane { point: first, normal };
        if holds(plane, corners, 0.0) {
            return Some(plane);
        }
    }
    let through = edges.iter().find_map(|edge| {
        let Form::Circle { centre, normal, radius } = *edge else { return None };
        let round = Form::Cylinder { point: centre, direction: normal, radius };
        holds(round, corners, tolerance).then_some(round)
    });
    through.or_else(|| {
        edges.iter().find_map(|edge| {
            let Form::Line { direction: axis, .. } = *edge else { return None };
            let flat = |p: Vec3| p - axis * (p - first).dot(axis);
            let second = flat(far(&|p| flat(p).distance(first))?);
            let third = flat(far(&|p| (flat(p) - first).cross(second - first).length())?);
            let Form::Circle { centre, radius, .. } = circle([first, second, third])? else { return None };
            Some(Form::Cylinder { point: centre, direction: axis, radius }).filter(|form| holds(*form, corners, 0.0))
        })
    })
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

/// The form a face lies on by its definition or, where that is none the finder and the mates
/// read, by its drawn points: a file may write a cylinder as a spline. True with it when the
/// material lies inside the round, or the plane's direction points out of the material.
pub(crate) fn drawn_form(k: &crate::CatallaxKernel, body: BodyId, face: FaceId) -> Option<(Form, bool)> {
    let shape = k.measured_shape(body, MeasuredEntity::Face(face), false).ok()?;
    let form = match shape.form {
        Form::Other => {
            let topology = k.topology(body).ok()?;
            let edges = topology.face(face)?.edges.iter().filter_map(|edge| Some(drawn_path(k, body, *edge)?.0));
            let corners: Vec<_> = shape.samples.iter().flatten().copied().collect();
            surface_through(&corners, &edges.collect::<Vec<_>>(), shape.tolerance)?
        }
        form => form,
    };
    // Every triangle is wound toward the face's outward normal.
    let mut out = 0.0;
    for [a, b, c] in &shape.samples {
        let normal = (*b - *a).cross(*c - *a);
        out += match form {
            Form::Plane { normal: along, .. } => normal.dot(along),
            Form::Cylinder { point, direction, .. } => {
                let from_axis = (*a + *b + *c) * (1.0 / 3.0) - point;
                normal.dot(from_axis - direction * from_axis.dot(direction))
            }
            _ => return None,
        };
    }
    Some((form, out > 0.0))
}

/// The line or circle an edge follows, and its drawn points in order.
pub(super) fn drawn_path(k: &crate::CatallaxKernel, body: BodyId, edge: EdgeId) -> Option<(Form, Vec<Vec3>)> {
    let shape = k.measured_shape(body, MeasuredEntity::Edge(edge), false).ok()?;
    let mut points: Vec<Vec3> = shape.samples.iter().map(|segment| segment[0]).collect();
    points.push(shape.samples.last()?[1]);
    let form = match shape.form {
        Form::Other => curve_through(&points).filter(|_| enough(&points))?,
        form => form,
    };
    Some((form, points))
}

/// What a mate holds a face by that is flat or round only by its drawn points.
pub(crate) fn drawn_support(k: &crate::CatallaxKernel, body: BodyId, face: FaceId) -> Option<EnclosedSupport> {
    let at = |value: f64| {
        let value = Rational::from_f64_exact(value)?;
        let end =
            || ExactRational { numerator: value.numerator().to_string(), denominator: value.denominator().to_string() };
        Some(SupportBounds { lo: end(), hi: end() })
    };
    let three = |v: Vec3| Some([at(v.x)?, at(v.y)?, at(v.z)?]);
    let (form, outward) = drawn_form(k, body, face)?;
    Some(match form {
        Form::Plane { point, normal } => {
            EnclosedSupport::Plane { normal: three(if outward { normal } else { -normal })?, through: three(point)? }
        }
        Form::Cylinder { point, direction, radius } => EnclosedSupport::Axis {
            direction: three(direction)?,
            through: three(point)?,
            radius_squared: Some(at(radius * radius)?),
            outward: Some(outward),
            slope: None,
        },
        _ => return None,
    })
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

    /// Whether an edge is straight, by its kind or by the curve the body keeps for it.
    fn straight(&self, edge: &EdgeInfo) -> bool {
        let kept = |key: &String| match &self.geometry {
            Geometry::Imported { opened, index } => imported::straight(opened, *index, key),
            _ => self.body().is_ok_and(|body| imported::straight_edge(body, key)),
        };
        let key = || self.edges.iter().find_map(|(key, id)| (*id == edge.id).then_some(key));
        edge.curve == CurveKind::Line || key().is_some_and(kept)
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
            trust: Trust::Expected,
            form,
            near: None,
        };
        let undrawn = |what: &str| KernelError::Unsupported(format!("measure.no-shape: the {what} is not drawn"));
        match entity {
            MeasuredEntity::Vertex(vertex) => {
                let at = corner(&vertex)
                    .ok_or_else(|| KernelError::InvalidInput(format!("{body} has no vertex {vertex}")))?;
                Ok(MeasuredShape { tolerance: self.tolerance(), trust: Trust::Expected, ..MeasuredShape::point(at) })
            }
            MeasuredEntity::Edge(edge) => {
                let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
                let ends: Vec<_> = info.vertices.iter().filter_map(corner).collect();
                if let (true, [a, b]) = (self.straight(info), &ends[..])
                    && let Some(direction) = (*b - *a).normalized()
                {
                    let form = Form::Line { point: *a, direction };
                    return Ok(shape(MeasuredShape::segments(&ends), true, form));
                }
                let drawn = self.edges(&options)?.into_iter().find(|line| line.edge == edge);
                let points = drawn.map(|line| line.points).filter(|p| p.len() > 1).ok_or_else(|| undrawn("edge"))?;
                let known = info.curve == CurveKind::Circle || enough(&points);
                let form = curve_through(&points).filter(|_| known);
                let near = if form.is_none() { circle_near(&points, self.tolerance()) } else { None };
                let fitted = near.is_some();
                let form = form.or(near).unwrap_or(Form::Other);
                let straight = matches!(form, Form::Line { .. });
                let ends = [points[0], points[points.len() - 1]];
                let mut shape = shape(MeasuredShape::segments(if straight { &ends } else { &points }), straight, form);
                if fitted {
                    shape.tolerance *= FITTED;
                }
                Ok(shape)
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
                // A body that has no such description still has its faces' own points.
                let reading = self.reading().ok();
                let read = reading.iter().flat_map(|reading| &reading.faces);
                let carrier = read.into_iter().find(|f| Some(&f.key) == key).map(|f| &f.carrier);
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
                    _ if info.surface == SurfaceKind::Plane && info.normal.is_some() => {
                        info.normal.map(|normal| Form::Plane { point: samples[0][0], normal })
                    }
                    _ => {
                        let corners: Vec<_> = samples.iter().flatten().copied().collect();
                        let drawn = self.edges(&options)?;
                        let around = drawn.iter().filter(|line| info.edges.contains(&line.edge));
                        let edges: Vec<_> = around.filter_map(|line| curve_through(&line.points)).collect();
                        surface_through(&corners, &edges, self.tolerance())
                    }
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
        let (true, [a, b]) = (self.straight(info), &ends[..]) else {
            let detail = format!("{edge} is not a finite straight edge");
            return Err(crate::query_error("edge_midpoint", Refusal::new("measure.unsupported-curve", detail)));
        };
        let (middle, off) = ((*a + *b) * 0.5, self.tolerance());
        let estimate = |value: f64| Trust::Expected.number(value, value - off, value + off);
        Ok(PointProof { coordinates: [middle.x, middle.y, middle.z].map(estimate) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rod whose file writes it as a spline: half a cylinder, by its points alone.
    #[test]
    fn a_round_face_is_known_by_its_points() {
        let (v, tilt) = (Vec3::new, Vec3::new(1., 2., 2.) * (1.0 / 3.0));
        let (x, y) = (v(2., 1., -2.) * (1.0 / 3.0), v(2., -2., 1.) * (1.0 / 3.0));
        let at = |angle: f64, along: f64| v(4., -3., 7.) + (x * angle.cos() + y * angle.sin()) * 5.0 + tilt * along;
        let rim = |along: f64| (0..=12).map(|i| at(f64::from(i) * 0.26, along)).collect::<Vec<_>>();
        let corners: Vec<_> = rim(0.).into_iter().chain(rim(40.)).chain([at(1.1, 13.)]).collect();
        let ruling = curve_through(&[at(0., 0.), at(0., 9.), at(0., 40.)]).unwrap();
        assert!(matches!(ruling, Form::Line { .. }));
        for edge in [ruling, curve_through(&rim(40.)).unwrap()] {
            let Some(Form::Cylinder { point, direction, radius }) = surface_through(&corners, &[edge], 0.0) else {
                panic!("a cylinder from {edge:?}")
            };
            assert!((radius - 5.0).abs() < 1e-9 && direction.cross(tilt).length() < 1e-9);
            assert!((point - v(4., -3., 7.)).cross(tilt).length() < 1e-9, "{point:?}");
        }
        // One rim strays as far as the file's tolerance, as a fitted curve does.
        let stray = |i: usize| if i.is_multiple_of(2) { 2.5e-5 } else { -2.5e-5 };
        let fitted: Vec<_> =
            rim(0.).iter().enumerate().map(|(i, p)| *p + (*p - v(4., -3., 7.)) * (stray(i) / 5.0)).collect();
        let clean = curve_through(&rim(40.)).unwrap();
        let loose: Vec<_> = fitted.iter().copied().chain(rim(40.)).collect();
        assert!(surface_through(&loose, &[clean], 0.0).is_none());
        let found = surface_through(&loose, &[clean], 2.6e-5).and_then(Form::radius);
        assert!(found.is_some_and(|radius| (radius - 5.0).abs() < 1e-9), "{found:?}");
        assert!(curve_through(&fitted).is_none());
        let found = circle_near(&fitted, 2.6e-5).and_then(Form::radius);
        assert!(found.is_some_and(|radius| (radius - 5.0).abs() < 2.6e-5 * FITTED), "{found:?}");
        assert!(circle_near(&fitted[..4], 2.6e-5).is_none(), "too short an arc to tell its size");
        let mut dented = corners.clone();
        dented[5] = dented[5] + x * 1e-3;
        assert!(surface_through(&dented, &[ruling], 0.0).is_none());
        assert!(surface_through(&corners[..4], &[ruling], 0.0).is_none(), "four points say too little");
        assert!(matches!(surface_through(&rim(0.), &[], 0.0), Some(Form::Plane { .. })));
        assert!(curve_through(&[v(0., 0., 0.), v(1., 1., 0.), v(2., 4., 0.), v(3., 9., 0.), v(4., 16., 0.)]).is_none());
    }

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
