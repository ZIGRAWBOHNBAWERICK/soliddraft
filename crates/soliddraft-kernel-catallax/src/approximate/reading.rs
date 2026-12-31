//! What an approximate body's own faces and edges say, and a copy of them for the adapter's
//! rules for cuts.
//!
//! Those rules compare directions, axes, radii and corners exactly. A file written in
//! rounded decimals states them to its last digit, so the two halves of one bore can differ
//! by 1e-16 mm, and in a turned part no face, axis or corner lines up exactly. The copy is
//! therefore set in the part's own frame, where its faces run along the axes, and gives what
//! agrees within [`AGREE_MM`] one shared value. It is read and dropped: no feature,
//! measurement or export takes geometry from it.

use catallax_numbers::Real;
use catallax_shapes::{
    Circle, Cone, Curve, Cylinder, Ellipse, Line, Plane, Point3, PointDef, Sphere, Surface, Vector3,
};
use catallax_topology::{Coedge, Edge, Face, Loop, Model, Sense, Vertex};

use super::*;

type R3 = [Rational; 3];

/// Carriers closer than this are the same carrier in the copy.
const AGREE_MM: f64 = 1e-5;
/// Directions closer than this, in radians, are the same direction in the copy.
const AGREE_RAD: f64 = 1e-8;
/// Directions this near to square, or to each other, are taken as such in choosing a frame.
const SQUARE: f64 = 1e-6;
/// Coordinates are read to this many places before they are compared.
const GRID: i64 = 1_000_000_000;

/// A face's surface, as far as the rules for cuts and the measuring tools read one.
#[derive(Clone)]
pub(super) enum Carrier {
    Plane { point: R3, normal: R3 },
    Cylinder { point: R3, axis: R3, radius: Rational },
    Cone { apex: R3, axis: R3, slope: Rational },
    Other,
}

#[derive(Clone)]
enum Path {
    Line { point: R3, direction: R3 },
    Circle { center: R3, normal: R3, radius: Rational },
    Other,
}

pub(super) struct ReadEdge {
    key: String,
    path: Path,
    /// Whether the edge runs along its curve.
    along: bool,
    /// The corners at its ends. A closed edge of a model may have none.
    vertices: Option<[usize; 2]>,
}

pub(super) struct ReadFace {
    pub key: String,
    pub carrier: Carrier,
    /// Whether the material normal runs with the surface's.
    pub same_sense: bool,
    /// Each boundary's edges in order, and whether it runs along each.
    loops: Vec<Vec<(usize, bool)>>,
}

/// A body's faces, edges and vertices by its own definition.
#[derive(Default)]
pub(super) struct Reading {
    pub faces: Vec<ReadFace>,
    edges: Vec<ReadEdge>,
    vertices: Vec<R3>,
}

fn rational(value: &Real) -> Option<Rational> {
    value.as_rational().or_else(|| Rational::from_f64_exact(value.to_f64()))
}

fn triple(x: &Real, y: &Real, z: &Real) -> Option<R3> {
    Some([rational(x)?, rational(y)?, rational(z)?])
}

fn root(square: &Real) -> Option<Rational> {
    let square = rational(square)?;
    crate::native::sqrt(&square).or_else(|| Rational::from_f64_exact(square.to_f64_nearest().sqrt()))
}

fn carrier(surface: &Surface) -> Carrier {
    let read = || {
        Some(match surface {
            Surface::Plane(p) => Carrier::Plane {
                point: triple(&p.origin.x, &p.origin.y, &p.origin.z)?,
                normal: triple(&p.normal.x, &p.normal.y, &p.normal.z)?,
            },
            Surface::Cylinder(c) => Carrier::Cylinder {
                point: triple(&c.origin.x, &c.origin.y, &c.origin.z)?,
                axis: triple(&c.axis.x, &c.axis.y, &c.axis.z)?,
                radius: root(&c.radius_sq)?,
            },
            Surface::Cone(c) => Carrier::Cone {
                apex: triple(&c.apex.x, &c.apex.y, &c.apex.z)?,
                axis: triple(&c.axis.x, &c.axis.y, &c.axis.z)?,
                slope: rational(&c.slope)?,
            },
            _ => return None,
        })
    };
    read().unwrap_or(Carrier::Other)
}

fn path(curve: &Curve) -> Path {
    let read = || {
        Some(match curve {
            Curve::Line(l) => Path::Line {
                point: triple(&l.origin.x, &l.origin.y, &l.origin.z)?,
                direction: triple(&l.dir.x, &l.dir.y, &l.dir.z)?,
            },
            Curve::Circle(c) => Path::Circle {
                center: triple(&c.center.x, &c.center.y, &c.center.z)?,
                normal: triple(&c.normal.x, &c.normal.y, &c.normal.z)?,
                radius: root(&c.radius_sq)?,
            },
            _ => return None,
        })
    };
    read().unwrap_or(Path::Other)
}

pub(super) fn vec(p: &R3) -> Vec3 {
    Vec3::from(p.each_ref().map(Rational::to_f64_nearest))
}

fn exact(v: Vec3) -> Option<R3> {
    Some([Rational::from_f64_exact(v.x)?, Rational::from_f64_exact(v.y)?, Rational::from_f64_exact(v.z)?])
}

/// The cone of a STEP placement, whose radius there grows along the axis.
fn placed_cone(at: &catallax_import::Placement, radius: &Rational, slope: f64) -> Option<Carrier> {
    let axis = vec(&at.axis).normalized()?;
    let apex = vec(&at.origin) - axis * (radius.to_f64_nearest() / slope);
    Some(Carrier::Cone { apex: exact(apex)?, axis: at.axis.clone(), slope: Rational::from_f64_exact(slope)? })
}

fn source_carrier(surface: &catallax_import::Surface) -> Carrier {
    use catallax_import::Surface as Source;
    match surface {
        Source::Plane(at) => Carrier::Plane { point: at.origin.clone(), normal: at.axis.clone() },
        Source::Cylinder(at, radius) => {
            Carrier::Cylinder { point: at.origin.clone(), axis: at.axis.clone(), radius: radius.clone() }
        }
        Source::Cone45(at, radius) => placed_cone(at, radius, 1.0).unwrap_or(Carrier::Other),
        Source::Cone(at, radius, angle) => {
            let value = angle.value.to_f64_nearest();
            let slope = if angle.degrees { value.to_radians() } else { value }.tan();
            placed_cone(at, radius, slope).unwrap_or(Carrier::Other)
        }
        _ => Carrier::Other,
    }
}

impl Approximate {
    /// The body's faces, edges and vertices by its own definition, read once.
    pub(super) fn reading(&self) -> KernelResult<Arc<Reading>> {
        if let Some(reading) = self.reading.get() {
            return Ok(reading.clone());
        }
        let reading = Arc::new(self.read()?);
        Ok(self.reading.get_or_init(|| reading).clone())
    }

    fn read(&self) -> KernelResult<Reading> {
        use catallax_import::{direct::DirectSolid, tolerant::opened::BodyView};

        let Geometry::Opened(opened) = &self.geometry else {
            return Ok(Reading::of_definition(self.body()?.definition()));
        };
        let mut whole = Reading::default();
        for index in &opened.bodies {
            whole.append(match opened.file.body(*index) {
                // A healed body is its checked model, whose entities the interface ids are keyed by.
                Some(BodyView::Certified { model, body }) => Reading::of_model(model, body),
                Some(BodyView::Numerical(body)) => Reading::of_definition(body.definition()),
                _ => {
                    let solid = DirectSolid::from_opened(opened.file.clone(), *index, &mut Decider::default());
                    Reading::of_source(solid.map_err(|_| crate::import::fixed_faces())?.faces())
                }
            });
        }
        Ok(whole)
    }

    /// Each face's plane or cylinder by the body's own definition, with no mesh.
    pub(crate) fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        let topology = self.topology()?;
        let reading = self.reading()?;
        let read: BTreeMap<FaceId, &ReadFace> =
            reading.faces.iter().filter_map(|face| Some((*self.faces.get(&face.key)?, face))).collect();
        let carrier = |face: &FaceInfo| {
            let mut out = FaceCarrier {
                id: face.id,
                surface: face.surface,
                normal: None,
                on_plane: None,
                axis: None,
                origins: face.origins.clone(),
            };
            match read.get(&face.id).map(|read| &read.carrier) {
                Some(Carrier::Plane { point, .. }) => {
                    out.normal = face.normal;
                    out.on_plane = Some(vec(point));
                }
                Some(Carrier::Cylinder { point, axis, radius }) => {
                    out.axis = vec(axis).normalized().map(|direction| FaceAxis {
                        point: vec(point),
                        direction,
                        radius: radius.to_f64_nearest(),
                    });
                }
                _ => {}
            }
            out
        };
        Ok(topology.faces.iter().map(carrier).collect())
    }

    /// The plane or the axis of a face by the body's own definition, for a mate to hold it by.
    /// The definition is what the file states, so its numbers are taken as they are; how far the
    /// faces lie from one another is the body's tolerance and no part of it.
    pub(crate) fn face_support(&self, body: BodyId, face: FaceId) -> KernelResult<EnclosedSupport> {
        let reading = self.reading()?;
        let read = reading.faces.iter().find(|read| self.faces.get(&read.key) == Some(&face));
        let read = read.ok_or(KernelError::UnknownFace { body, face })?;
        let at = |value: &Rational| {
            let value = || ExactRational {
                numerator: value.numerator().to_string(),
                denominator: value.denominator().to_string(),
            };
            SupportBounds { lo: value(), hi: value() }
        };
        let three = |v: &R3| v.each_ref().map(at);
        let outward = Some(read.same_sense);
        match &read.carrier {
            Carrier::Plane { point, normal } => {
                let normal =
                    if read.same_sense { normal.clone() } else { normal.each_ref().map(|v| &Rational::zero() - v) };
                Ok(EnclosedSupport::Plane { normal: three(&normal), through: three(point) })
            }
            Carrier::Cylinder { point, axis, radius } => Ok(EnclosedSupport::Axis {
                direction: three(axis),
                through: three(point),
                radius_squared: Some(at(&(radius * radius))),
                outward,
                slope: None,
            }),
            Carrier::Cone { apex, axis, slope } => Ok(EnclosedSupport::Axis {
                direction: three(axis),
                through: three(apex),
                radius_squared: None,
                outward,
                slope: Some(at(slope)),
            }),
            Carrier::Other => Err(KernelError::Unsupported(
                "A mate takes the flat and round faces of this part, and this face is neither".into(),
            )),
        }
    }

    /// The features of the body.
    pub(crate) fn recognise(&self, k: &crate::CatallaxKernel, body: BodyId) -> KernelResult<recognition::Recognised> {
        let mut reading = self.read()?;
        reading.read_drawn(k, body, &self.faces, &self.edges);
        Ok(crate::recognition::joined(self.round_features()?, reading.cuts(&self.faces)?))
    }

    /// The holes, bosses and slots, read on the body in the form it is held in: what lies past a
    /// hole's end is told by the face there, of whatever kind.
    fn round_features(&self) -> KernelResult<recognition::Recognised> {
        use catallax_app::recognition as finder;
        use catallax_import::tolerant::opened::BodyView;

        use crate::recognition::found;

        let Geometry::Opened(opened) = &self.geometry else {
            let body = self.body()?;
            let (model, model_body) = body.solid();
            let definition = body.definition();
            return found(
                |dec| finder::recognise(model, model_body, dec),
                |face| self.faces.get(&definition.faces[face.index() as usize].key).copied(),
            );
        };
        let mut all = recognition::Recognised::default();
        for index in &opened.bodies {
            let one = match opened.file.body(*index) {
                Some(BodyView::Certified { model, body }) => {
                    let keys = imported::face_keys(model, body);
                    found(
                        |dec| finder::recognise(model, body, dec),
                        |face| keys.get(face).and_then(|key| self.faces.get(key).copied()),
                    )?
                }
                Some(BodyView::Numerical(body)) => {
                    let (model, model_body) = body.solid();
                    let definition = body.definition();
                    found(
                        |dec| finder::recognise(model, model_body, dec),
                        |face| self.faces.get(&definition.faces[face.index() as usize].key).copied(),
                    )?
                }
                Some(BodyView::Tolerant { .. }) => {
                    let mut dec = Decider::default();
                    let filled = opened
                        .file
                        .solid(*index, &mut dec)
                        .map_err(|error| crate::query_error("recognise", imported::error(error)))?;
                    let names: BTreeMap<_, _> =
                        filled.faces.iter().map(|(name, face)| (*face, name.as_str())).collect();
                    found(
                        |dec| finder::recognise(&filled.model, filled.body, dec),
                        |face| names.get(face).and_then(|name| self.faces.get(*name).copied()),
                    )?
                }
                _ => return Err(crate::import::fixed_faces()),
            };
            let before = all.holes.len();
            all.hole_patterns
                .extend(one.hole_patterns.into_iter().map(|p| p.into_iter().map(|hole| hole + before).collect()));
            all.holes.extend(one.holes);
            all.bosses.extend(one.bosses);
            all.slots.extend(one.slots);
            all.unread.extend(one.unread);
        }
        Ok(all)
    }
}

/// The features of an exact body read from a file, which states its planes and axes to its
/// last digit whether or not it is exact.
pub(crate) fn recognise_import(
    k: &crate::CatallaxKernel,
    id: BodyId,
    model: &Model,
    body: catallax_topology::BodyId,
    ids: &convert::Ids,
) -> KernelResult<recognition::Recognised> {
    let keys = imported::face_keys(model, body);
    let faces = keys.into_iter().filter_map(|(face, key)| Some((key, *ids.faces.get(&face)?))).collect();
    let edges = ids.edges.iter().map(|(edge, id)| (imported::entity_key(edge.index()), *id)).collect();
    let mut reading = Reading::of_model(model, body);
    reading.read_drawn(k, id, &faces, &edges);
    let found = crate::recognition::found(
        |dec| catallax_app::recognition::recognise(model, body, dec),
        |face| ids.faces.get(face).copied(),
    )?;
    Ok(crate::recognition::joined(found, reading.cuts(&faces)?))
}

impl Reading {
    /// The cuts the adapter's own rules read on a copy of the body set in its own frame, with
    /// their points and directions turned back into the part's.
    fn cuts(mut self, ids: &BTreeMap<String, FaceId>) -> KernelResult<recognition::Recognised> {
        let reading = &mut self;
        let frame = reading.frame();
        if let Some(axes) = &frame {
            reading.turn(axes);
        }
        let (model, faces) = reading.copy();
        let ids = faces
            .into_iter()
            .zip(&reading.faces)
            .map(|(native, face)| Some((native, *ids.get(&face.key)?)))
            .collect::<Option<_>>()
            .ok_or_else(|| KernelError::Unavailable("a face of the body has no interface id".into()))?;
        let mut found = crate::recognition::cuts(&model, &ids)?;
        if let Some([x, y, z]) = frame {
            let back = |v: &mut Vec3| *v = x * v.x + y * v.y + z * v.z;
            for hole in &mut found.compound_holes {
                back(&mut hole.mouth_center);
                back(&mut hole.direction);
            }
            for hole in &mut found.stepped_holes {
                back(&mut hole.direction);
                for end in &mut hole.ends {
                    back(&mut end.center);
                }
            }
            for channel in &mut found.channels {
                back(&mut channel.run);
            }
        }
        Ok(found)
    }
}

impl Reading {
    /// Sets another body's faces, edges and vertices beside these.
    fn append(&mut self, other: Self) {
        let (edges, vertices) = (self.edges.len(), self.vertices.len());
        self.faces.extend(other.faces.into_iter().map(|mut face| {
            face.loops.iter_mut().flatten().for_each(|(edge, _)| *edge += edges);
            face
        }));
        self.edges.extend(other.edges.into_iter().map(|mut edge| {
            edge.vertices.iter_mut().flatten().for_each(|vertex| *vertex += vertices);
            edge
        }));
        self.vertices.extend(other.vertices);
    }

    /// Reads each face whose definition is none the rules read by the plane or the
    /// cylinder its drawn points lie on, and the edges of such a face by their line or circle.
    fn read_drawn(
        &mut self,
        k: &crate::CatallaxKernel,
        body: BodyId,
        faces: &BTreeMap<String, FaceId>,
        edges: &BTreeMap<String, EdgeId>,
    ) {
        let mut around = std::collections::BTreeSet::new();
        for face in self.faces.iter_mut().filter(|face| matches!(face.carrier, Carrier::Other)) {
            let form = faces.get(&face.key).and_then(|id| shapes::drawn_form(k, body, *id));
            let read = form.and_then(|(form, out)| match form {
                Form::Plane { point, normal } => {
                    Some((Carrier::Plane { point: exact(point)?, normal: exact(normal)? }, out))
                }
                Form::Cylinder { point, direction, radius } => {
                    let radius = Rational::from_f64_exact(radius)?;
                    Some((Carrier::Cylinder { point: exact(point)?, axis: exact(direction)?, radius }, out))
                }
                _ => None,
            });
            if let Some((carrier, out)) = read {
                (face.carrier, face.same_sense) = (carrier, out);
                around.extend(face.loops.iter().flatten().map(|(edge, _)| *edge));
            }
        }
        for index in around {
            let edge = &mut self.edges[index];
            if !matches!(edge.path, Path::Other) {
                continue;
            }
            let drawn = edges.get(&edge.key).and_then(|id| shapes::drawn_path(k, body, *id));
            let Some((form, mut points)) = drawn else { continue };
            if let Some([start, end]) = edge.vertices {
                let (start, end) = (vec(&self.vertices[start]), vec(&self.vertices[end]));
                if points[0].distance(start) > points[0].distance(end) {
                    points.reverse();
                }
            }
            let read = match form {
                Form::Line { .. } => {
                    let way = points[points.len() - 1] - points[0];
                    exact(points[0])
                        .zip(way.normalized().and_then(exact))
                        .map(|(point, direction)| Path::Line { point, direction })
                }
                Form::Circle { centre, normal, radius } => {
                    let turns = (points[0] - centre).cross(points[1] - centre).dot(normal);
                    let normal = if turns < 0.0 { -normal } else { normal };
                    exact(centre)
                        .zip(exact(normal))
                        .zip(Rational::from_f64_exact(radius))
                        .map(|((center, normal), radius)| Path::Circle { center, normal, radius })
                }
                _ => None,
            };
            if let Some(path) = read {
                (edge.path, edge.along) = (path, true);
            }
        }
    }

    fn of_definition(definition: &catallax_topology::numerical::NumericalDefinition) -> Self {
        Self {
            faces: definition
                .faces
                .iter()
                .map(|face| ReadFace {
                    key: face.key.clone(),
                    carrier: carrier(&face.surface),
                    same_sense: face.sense == Sense::Same,
                    loops: face
                        .loops
                        .iter()
                        .map(|trims| trims.iter().map(|trim| (trim.edge, trim.sense == Sense::Same)).collect())
                        .collect(),
                })
                .collect(),
            edges: definition
                .edges
                .iter()
                .map(|edge| ReadEdge {
                    key: edge.key.clone(),
                    path: path(&edge.curve),
                    along: edge.parameters[0] < edge.parameters[1],
                    vertices: Some(edge.vertices),
                })
                .collect(),
            vertices: definition.vertices.iter().map(|vertex| vertex.position.clone()).collect(),
        }
    }

    fn of_model(model: &Model, body: catallax_topology::BodyId) -> Self {
        let mut reading = Self::default();
        let mut vertices = BTreeMap::new();
        for vertex in model.vertices_of_body(body) {
            let point = model.geom().position(model.vertex(vertex).point);
            let approximate = model.geom().approx_point(model.vertex(vertex).point);
            let read = triple(&point.x, &point.y, &point.z).or_else(|| exact(Vec3::from(approximate)));
            let Some(point) = read else { continue };
            vertices.insert(vertex, reading.vertices.len());
            reading.vertices.push(point);
        }
        let mut edges = BTreeMap::new();
        for id in model.edges_of_body(body) {
            let edge = model.edge(id);
            let at = |vertex| vertices.get(&vertex).copied();
            edges.insert(id, reading.edges.len());
            reading.edges.push(ReadEdge {
                key: imported::entity_key(id.index()),
                path: path(model.geom().curve(edge.curve)),
                along: edge.sense == Sense::Same,
                vertices: edge.start.and_then(at).zip(edge.end.and_then(at)).map(|(a, b)| [a, b]),
            });
        }
        let keys = imported::face_keys(model, body);
        for id in model.faces_of_body(body) {
            let face = model.face(id);
            let loops = face
                .loops
                .iter()
                .filter_map(|boundary| match model.loop_(*boundary) {
                    Loop::Coedges(coedges) => Some(
                        coedges
                            .iter()
                            .filter_map(|coedge| {
                                let coedge = model.coedge(*coedge);
                                Some((*edges.get(&coedge.edge)?, coedge.sense == Sense::Same))
                            })
                            .collect(),
                    ),
                    _ => None,
                })
                .collect();
            reading.faces.push(ReadFace {
                key: keys[&id].clone(),
                carrier: carrier(model.geom().surface(face.surface)),
                same_sense: face.sense == Sense::Same,
                loops,
            });
        }
        reading
    }

    fn of_source(faces: &[catallax_import::Face]) -> Self {
        use catallax_import::Curve as Source;
        let mut reading = Self::default();
        let mut vertices: BTreeMap<&str, usize> = BTreeMap::new();
        let mut edges: BTreeMap<&str, usize> = BTreeMap::new();
        for face in faces {
            let mut loops = Vec::new();
            for bound in &face.loops {
                let mut uses = Vec::new();
                for used in &bound.edges {
                    let index = match edges.get(used.edge.as_str()) {
                        Some(index) => *index,
                        None => {
                            let ends = [&used.start, &used.end].map(|vertex| {
                                *vertices.entry(&vertex.name).or_insert_with(|| {
                                    reading.vertices.push(vertex.point.clone());
                                    reading.vertices.len() - 1
                                })
                            });
                            reading.edges.push(ReadEdge {
                                key: used.edge.clone(),
                                path: match &used.curve {
                                    Source::Line(point, direction) => {
                                        Path::Line { point: point.clone(), direction: direction.clone() }
                                    }
                                    Source::Circle(at, radius) => Path::Circle {
                                        center: at.origin.clone(),
                                        normal: at.axis.clone(),
                                        radius: radius.clone(),
                                    },
                                    _ => Path::Other,
                                },
                                along: used.curve_same_sense,
                                vertices: Some(ends),
                            });
                            edges.insert(&used.edge, reading.edges.len() - 1);
                            reading.edges.len() - 1
                        }
                    };
                    uses.push((index, used.forward == bound.orientation));
                }
                if !bound.orientation {
                    uses.reverse();
                }
                loops.push(uses);
            }
            reading.faces.push(ReadFace {
                key: face.name.clone(),
                carrier: source_carrier(&face.surface),
                same_sense: face.same_sense,
                loops,
            });
        }
        reading
    }

    /// The frame most of the body's faces run along, as its three unit axes, or `None`
    /// where that is the part's own.
    fn frame(&self) -> Option<[Vec3; 3]> {
        // Each direction the faces take, either way along it, and how many take it.
        let mut taken: Vec<(Vec3, usize)> = Vec::new();
        for face in &self.faces {
            let direction = match &face.carrier {
                Carrier::Plane { normal, .. } => normal,
                Carrier::Cylinder { axis, .. } | Carrier::Cone { axis, .. } => axis,
                Carrier::Other => continue,
            };
            let Some(direction) = vec(direction).normalized() else { continue };
            match taken.iter_mut().find(|(known, _)| known.cross(direction).length() < SQUARE) {
                Some((_, count)) => *count += 1,
                None => taken.push((direction, 1)),
            }
        }
        // The first of equals wins, so the frame does not depend on the order of ties.
        taken.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let z = taken.first()?.0;
        let square = taken.iter().map(|(direction, _)| *direction).find(|d| d.dot(z).abs() < SQUARE);
        let square = square.unwrap_or_else(|| if z.x.abs() < 0.5 { Vec3::X } else { Vec3::Y });
        let x = (square - z * square.dot(z)).normalized()?;
        let aligned = |v: Vec3| [Vec3::X, Vec3::Y, Vec3::Z].iter().any(|axis| v.cross(*axis).length() < AGREE_RAD);
        (!aligned(z) || !aligned(x)).then(|| [x, z.cross(x), z])
    }

    /// Sets every point and direction in the frame of `axes`.
    fn turn(&mut self, axes: &[Vec3; 3]) {
        let turn = |p: &mut R3| {
            let at = vec(p);
            if let Some(turned) = exact(Vec3::new(at.dot(axes[0]), at.dot(axes[1]), at.dot(axes[2]))) {
                *p = turned;
            }
        };
        for face in &mut self.faces {
            match &mut face.carrier {
                Carrier::Plane { point, normal } => [point, normal].into_iter().for_each(turn),
                Carrier::Cylinder { point, axis, .. } => [point, axis].into_iter().for_each(turn),
                Carrier::Cone { apex, axis, .. } => [apex, axis].into_iter().for_each(turn),
                Carrier::Other => {}
            }
        }
        for edge in &mut self.edges {
            match &mut edge.path {
                Path::Line { point, direction } => [point, direction].into_iter().for_each(turn),
                Path::Circle { center, normal, .. } => [center, normal].into_iter().for_each(turn),
                Path::Other => {}
            }
        }
        self.vertices.iter_mut().for_each(turn);
    }

    /// The faces in order, in a model whose near-equal carriers are equal.
    fn copy(&self) -> (Model, Vec<catallax_topology::FaceId>) {
        let mut shared = Shared::new();
        let carriers: Vec<_> = self.faces.iter().map(|face| shared.carrier(&face.carrier)).collect();
        let carriers: Vec<_> = carriers.into_iter().map(|carrier| shared.tangent(carrier)).collect();
        let paths: Vec<_> = self.edges.iter().map(|edge| shared.path(&edge.path)).collect();
        let mut points: Vec<R3> = self.vertices.iter().map(|point| shared.point(point)).collect();
        let mut placed = vec![false; points.len()];
        for (edge, path) in self.edges.iter().zip(&paths) {
            let Path::Circle { center, normal, radius } = path else { continue };
            for at in edge.vertices.into_iter().flatten() {
                if !placed[at]
                    && let Some(point) = on_circle(&points[at], center, normal, radius)
                {
                    points[at] = point;
                    placed[at] = true;
                }
            }
        }

        // The rules ask exactly whether a corner lies beyond a cylinder. A tilted axis has
        // no rational circle to put a rim on, and a rim need not be stored as a circle.
        for point in &mut points {
            shared.within(point);
        }

        let mut model = Model::new();
        let vertices: Vec<_> = points
            .iter()
            .map(|p| {
                let point = model.geom_mut().add_point(PointDef::Explicit(point3(p)));
                model.add_vertex(Vertex { point, tolerance: None })
            })
            .collect();
        let edges: Vec<_> = self
            .edges
            .iter()
            .zip(&paths)
            .map(|(edge, path)| {
                let curve = model.geom_mut().add_curve(curve_of(path));
                model.add_edge(Edge {
                    curve,
                    sense: sense(edge.along),
                    start: edge.vertices.map(|[start, _]| vertices[start]),
                    end: edge.vertices.map(|[_, end]| vertices[end]),
                    tolerance: None,
                })
            })
            .collect();
        let faces: Vec<_> = self
            .faces
            .iter()
            .zip(&carriers)
            .map(|(face, carrier)| {
                let surface = model.geom_mut().add_surface(surface_of(carrier));
                let loops = face
                    .loops
                    .iter()
                    .filter(|uses| !uses.is_empty())
                    .map(|uses| {
                        let coedges = uses
                            .iter()
                            .map(|(edge, along)| model.add_coedge(Coedge { edge: edges[*edge], sense: sense(*along) }))
                            .collect();
                        model.add_loop(Loop::Coedges(coedges))
                    })
                    .collect();
                model.add_face(Face { surface, sense: sense(face.same_sense), loops, tolerance: None })
            })
            .collect();
        (model, faces)
    }
}

fn sense(same: bool) -> Sense {
    if same { Sense::Same } else { Sense::Reversed }
}

fn dot(a: &R3, b: &R3) -> Rational {
    &(&(&a[0] * &b[0]) + &(&a[1] * &b[1])) + &(&a[2] * &b[2])
}

fn along(a: &R3, d: &R3, t: &Rational) -> R3 {
    std::array::from_fn(|i| &a[i] + &(&d[i] * t))
}

fn less(a: &R3, b: &R3) -> R3 {
    std::array::from_fn(|i| &a[i] - &b[i])
}

fn read_to_grid(value: &Rational) -> Rational {
    let scaled = value.to_f64_nearest() * GRID as f64;
    if scaled.abs() < 9.0e18 {
        Rational::from_ratio(scaled.round() as i64, GRID).expect("a fixed grid")
    } else {
        value.clone()
    }
}

/// The axis an axis-aligned unit direction runs along.
fn axis_index(direction: &R3) -> Option<usize> {
    let across: Vec<usize> = (0..3).filter(|i| !direction[*i].is_zero()).collect();
    let [axis] = across[..] else { return None };
    (direction[axis].abs() == Rational::one()).then_some(axis)
}

/// A rational point of an axis-aligned circle next to `p`, at `p`'s own height.
fn on_circle(p: &R3, center: &R3, normal: &R3, radius: &Rational) -> Option<R3> {
    let axis = axis_index(normal)?;
    let [i, j] = [(axis + 1) % 3, (axis + 2) % 3];
    let offset = [i, j].map(|k| (&p[k] - &center[k]).to_f64_nearest());
    if (offset[0].hypot(offset[1]) - radius.to_f64_nearest()).abs() > AGREE_MM {
        return None;
    }
    // The half-angle form takes a rational to a rational point; the far half is its mirror.
    let (flip, u, v) = if offset[0] < 0.0 { (-1, -offset[0], -offset[1]) } else { (1, offset[0], offset[1]) };
    const PARTS: i64 = 1 << 30;
    let t = Rational::from_ratio(((v.atan2(u) / 2.0).tan() * PARTS as f64).round() as i64, PARTS)?;
    let square = &t * &t;
    let scale = &(&Rational::from_i64(flip) * radius) / &(&Rational::one() + &square);
    let mut point = p.clone();
    point[i] = &center[i] + &(&scale * &(&Rational::one() - &square));
    point[j] = &center[j] + &(&scale * &(&Rational::from_i64(2) * &t));
    Some(point)
}

/// A direction across `d`.
fn across(d: &R3) -> R3 {
    let size = d.each_ref().map(|v| v.to_f64_nearest().abs());
    let least = (0..3).min_by(|a, b| size[*a].total_cmp(&size[*b])).expect("three axes");
    let [j, k] = [(least + 1) % 3, (least + 2) % 3];
    let mut out = [Rational::zero(), Rational::zero(), Rational::zero()];
    out[j] = -&d[k];
    out[k] = d[j].clone();
    out
}

fn point3(p: &R3) -> Point3 {
    let [x, y, z] = p.clone();
    Point3::new(x.into(), y.into(), z.into())
}

fn vector3(p: &R3) -> Vector3 {
    let [x, y, z] = p.clone();
    Vector3::new(x.into(), y.into(), z.into())
}

fn unit(axis: usize) -> R3 {
    std::array::from_fn(|i| if i == axis { Rational::one() } else { Rational::zero() })
}

fn surface_of(carrier: &Carrier) -> Surface {
    match carrier {
        Carrier::Plane { point, normal } => {
            Surface::Plane(Plane { origin: point3(point), normal: vector3(normal), ref_dir: vector3(&across(normal)) })
        }
        Carrier::Cylinder { point, axis, radius } => Surface::Cylinder(Cylinder {
            origin: point3(point),
            axis: vector3(axis),
            radius_sq: (radius * radius).into(),
            ref_dir: vector3(&across(axis)),
        }),
        Carrier::Cone { apex, axis, slope } => Surface::Cone(Cone {
            apex: point3(apex),
            axis: vector3(axis),
            slope: slope.clone().into(),
            ref_dir: vector3(&across(axis)),
        }),
        // No rule reads any other surface. A ball marks its place among its neighbours.
        Carrier::Other => Surface::Sphere(Sphere {
            center: point3(&[Rational::zero(), Rational::zero(), Rational::zero()]),
            radius: Real::one(),
            axis: vector3(&unit(2)),
            ref_dir: vector3(&unit(0)),
        }),
    }
}

fn curve_of(path: &Path) -> Curve {
    match path {
        Path::Line { point, direction } => Curve::Line(Line { origin: point3(point), dir: vector3(direction) }),
        Path::Circle { center, normal, radius } => Curve::Circle(Circle {
            center: point3(center),
            normal: vector3(normal),
            radius_sq: (radius * radius).into(),
            ref_dir: vector3(&across(normal)),
        }),
        // No rule reads any other curve either. An ellipse marks its place.
        Path::Other => Curve::Ellipse(Ellipse {
            center: point3(&[Rational::zero(), Rational::zero(), Rational::zero()]),
            normal: vector3(&unit(2)),
            major_dir: vector3(&unit(0)),
            major_sq: Real::from_i64(4),
            minor_sq: Real::one(),
        }),
    }
}

/// The directions, axes, radii, heights and slopes the copy has given out so far.
struct Shared {
    directions: Vec<R3>,
    /// A line by its direction and a point, with the heights of the centres on it.
    axes: Vec<(usize, R3, Vec<Rational>)>,
    planes: Vec<(usize, R3)>,
    radii: Vec<Rational>,
    slopes: Vec<Rational>,
    /// The cylinders, by axis and radius.
    rounds: Vec<(usize, Rational)>,
    /// The values each coordinate has taken, by the cell of width [`AGREE_MM`] each is in.
    coordinates: [BTreeMap<i64, Rational>; 3],
}

impl Shared {
    fn new() -> Self {
        Self {
            directions: (0..3).map(unit).collect(),
            axes: Vec::new(),
            planes: Vec::new(),
            radii: Vec::new(),
            slopes: Vec::new(),
            rounds: Vec::new(),
            coordinates: Default::default(),
        }
    }

    /// A point whose coordinates are shared with those that agree with them.
    fn point(&mut self, point: &R3) -> R3 {
        std::array::from_fn(|axis| {
            let value = point[axis].to_f64_nearest();
            let cell = (value / AGREE_MM).floor() as i64;
            let known = &mut self.coordinates[axis];
            let near = [cell, cell.saturating_sub(1), cell.saturating_add(1)]
                .iter()
                .filter_map(|cell| known.get(cell))
                .find(|same| (same.to_f64_nearest() - value).abs() < AGREE_MM);
            near.cloned().unwrap_or_else(|| {
                let made = read_to_grid(&point[axis]);
                known.insert(cell, made.clone());
                made
            })
        })
    }

    /// The shared direction `d` runs along, and `d` on it.
    fn direction(&mut self, d: &R3) -> Option<(usize, R3)> {
        let wanted = vec(d).normalized()?;
        for (index, known) in self.directions.iter().enumerate() {
            let line = vec(known).normalized()?;
            if wanted.cross(line).length() < AGREE_RAD {
                let turned = wanted.dot(line) < 0.0;
                return Some((index, if turned { known.each_ref().map(|v| -v) } else { known.clone() }));
            }
        }
        self.directions.push(d.clone());
        Some((self.directions.len() - 1, d.clone()))
    }

    fn axis(&mut self, direction: usize, point: &R3) -> usize {
        let line = vec(&self.directions[direction]).normalized().expect("a direction");
        let near = self
            .axes
            .iter()
            .position(|(of, on, _)| *of == direction && (vec(point) - vec(on)).cross(line).length() < AGREE_MM);
        near.unwrap_or_else(|| {
            let point = self.point(point);
            self.axes.push((direction, point, Vec::new()));
            self.axes.len() - 1
        })
    }

    /// The point of an axis at `point`'s height, shared with the others at that height.
    fn on_axis(&mut self, axis: usize, point: &R3) -> R3 {
        let point = self.point(point);
        let (direction, on, heights) = &mut self.axes[axis];
        let direction = &self.directions[*direction];
        let height = &dot(&less(&point, on), direction) / &dot(direction, direction);
        let length = vec(direction).length();
        let near = heights.iter().find(|h| (*h - &height).to_f64_nearest().abs() * length < AGREE_MM).cloned();
        let height = near.unwrap_or_else(|| {
            heights.push(height.clone());
            height
        });
        along(on, direction, &height)
    }

    fn number(known: &mut Vec<Rational>, value: &Rational, agree: f64) -> Rational {
        if let Some(same) = known.iter().find(|k| (*k - value).to_f64_nearest().abs() < agree) {
            return same.clone();
        }
        known.push(read_to_grid(value));
        known.last().expect("a number was added").clone()
    }

    fn carrier(&mut self, carrier: &Carrier) -> Carrier {
        let read = |shared: &mut Self| {
            Some(match carrier {
                Carrier::Plane { point, normal } => {
                    let (direction, normal) = shared.direction(normal)?;
                    let line = vec(&normal).normalized()?;
                    let near = shared
                        .planes
                        .iter()
                        .find(|(of, on)| *of == direction && (vec(point) - vec(on)).dot(line).abs() < AGREE_MM);
                    let point = match near {
                        Some((_, on)) => on.clone(),
                        None => {
                            let point = shared.point(point);
                            shared.planes.push((direction, point.clone()));
                            point
                        }
                    };
                    Carrier::Plane { point, normal }
                }
                Carrier::Cylinder { point, axis, radius } => {
                    let (direction, axis) = shared.direction(axis)?;
                    let radius = Self::number(&mut shared.radii, radius, AGREE_MM);
                    let line = shared.axis(direction, point);
                    shared.rounds.push((line, radius.clone()));
                    Carrier::Cylinder { point: shared.axes[line].1.clone(), axis, radius }
                }
                Carrier::Cone { apex, axis, slope } => {
                    let (direction, axis) = shared.direction(axis)?;
                    let line = shared.axis(direction, apex);
                    let slope = Self::number(&mut shared.slopes, slope, AGREE_RAD);
                    Carrier::Cone { apex: shared.on_axis(line, apex), axis, slope }
                }
                Carrier::Other => return None,
            })
        };
        read(self).unwrap_or(Carrier::Other)
    }

    /// Draws a corner that lies beyond a cylinder by less than the copy's agreement just
    /// inside it.
    fn within(&self, point: &mut R3) {
        for (axis, radius) in &self.rounds {
            let (direction, on, _) = &self.axes[*axis];
            let direction = &self.directions[*direction];
            let height = &dot(&less(point, on), direction) / &dot(direction, direction);
            let foot = along(on, direction, &height);
            let out = less(point, &foot);
            if dot(&out, &out) <= radius * radius {
                continue;
            }
            let reach = vec(&out).length();
            let radius = radius.to_f64_nearest();
            if reach - radius >= AGREE_MM {
                continue;
            }
            // Far under the agreement, and far over the rounding of these two numbers.
            let inside = radius - (radius * 1e-12).max(1e-9);
            if let Some(share) = Rational::from_f64_exact(inside / reach) {
                *point = along(&foot, &out, &share);
            }
        }
    }

    /// A plane that touches a cylinder within the copy's agreement, moved to touch it.
    fn tangent(&self, carrier: Carrier) -> Carrier {
        let Carrier::Plane { point, normal } = &carrier else { return carrier };
        if dot(normal, normal) != Rational::one() {
            return carrier;
        }
        for (axis, radius) in &self.rounds {
            let (direction, on, _) = &self.axes[*axis];
            if !dot(&self.directions[*direction], normal).is_zero() {
                continue;
            }
            let height = dot(&less(point, on), normal);
            if (height.to_f64_nearest().abs() - radius.to_f64_nearest()).abs() < AGREE_MM {
                let reach = if height.sign() == catallax_numbers::Sign::Negative { -radius } else { radius.clone() };
                return Carrier::Plane { point: along(on, normal, &reach), normal: normal.clone() };
            }
        }
        carrier
    }

    fn path(&mut self, path: &Path) -> Path {
        let read = |shared: &mut Self| {
            Some(match path {
                Path::Line { point, direction } => {
                    Path::Line { point: shared.point(point), direction: shared.direction(direction)?.1 }
                }
                Path::Circle { center, normal, radius } => {
                    let (direction, normal) = shared.direction(normal)?;
                    let line = shared.axis(direction, center);
                    let radius = Self::number(&mut shared.radii, radius, AGREE_MM);
                    Path::Circle { center: shared.on_axis(line, center), normal, radius }
                }
                Path::Other => return None,
            })
        };
        read(self).unwrap_or(Path::Other)
    }
}
