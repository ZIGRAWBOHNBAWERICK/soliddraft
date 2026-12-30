//! Catallax recipe operations that `soliddraft-recipe/1` cannot spell.
//!
//! Holes, patterns, mirrors, fillets, drafts and limited extrusions are stored as
//! native Catallax operations. Faces and edges are named by their Catallax origins in
//! the input body, never by numeric handles, so the operation means the same thing on
//! every rebuild of the stored chain.

use std::collections::BTreeMap;

use catallax_numbers::{Integer, Rational};
use catallax_recipe::{
    Axis, EdgeRef, ElementId, FaceRef, HoleDepth, HoleHead, HolePlacement, HoleTip, Number, Origin, OriginPattern,
    Plane, Point3, Vector3,
};
use soliddraft_kernel_api::*;

use crate::Solid;
use crate::approximate::FacePlane;

pub(super) fn number(value: f64, what: &str) -> KernelResult<Number> {
    if !value.is_finite() {
        return Err(KernelError::InvalidInput(format!("{what} must be finite")));
    }
    // The shortest round-trip decimal, as the recipe converter reads application numbers.
    Number::parse(&value.to_string()).map_err(|e| KernelError::InvalidInput(format!("{what}: {e}")))
}

/// An angle in degrees, read as the caller meant it: see [`as_meant`].
pub(super) fn degrees(value: f64, what: &str) -> KernelResult<Number> {
    number(as_meant(value), what)
}

pub(super) fn vector(v: Vec3, what: &str) -> KernelResult<Vector3> {
    Ok(Vector3([number(v.x, what)?, number(v.y, what)?, number(v.z, what)?]))
}

pub(super) fn point(v: Vec3, what: &str) -> KernelResult<Point3> {
    Ok(Point3(vector(v, what)?.0))
}

/// A point exactly at a binary64 display position.
pub(super) fn exact_point(p: [f64; 3]) -> Option<Point3> {
    let n = |v: f64| Rational::from_f64_exact(v).map(Number::new);
    Some(Point3([n(p[0])?, n(p[1])?, n(p[2])?]))
}

pub(super) fn pattern(origin: &Origin) -> OriginPattern {
    OriginPattern::from(origin.clone())
}

impl Solid {
    pub(super) fn cat_face(&self, face: FaceId, body: BodyId) -> KernelResult<catallax_topology::FaceId> {
        self.ids
            .faces
            .iter()
            .find_map(|(c, id)| (*id == face).then_some(*c))
            .ok_or(KernelError::UnknownFace { body, face })
    }

    fn cat_edge(&self, edge: EdgeId, body: BodyId) -> KernelResult<catallax_topology::EdgeId> {
        self.ids
            .edges
            .iter()
            .find_map(|(c, id)| (*id == edge).then_some(*c))
            .ok_or(KernelError::UnknownEdge { body, edge })
    }

    /// A point on a face's display triangles, within the display chord bound of the face.
    fn point_on_face(&self, face: catallax_topology::FaceId) -> KernelResult<Option<Point3>> {
        let mesh = self.display(&catallax_mesh::MeshOptions::default(), "face_ref")?;
        let Some(face_mesh) = mesh.faces.iter().find(|f| f.face == face) else { return Ok(None) };
        let triangles = &mesh.triangles[face_mesh.triangles.clone()];
        let area = |t: &catallax_mesh::Triangle| {
            let [a, b, c] = t.vertices.map(|v| Vec3::from(mesh.positions[v]));
            (b - a).cross(c - a).length()
        };
        let Some(largest) = triangles.iter().max_by(|a, b| area(a).total_cmp(&area(b))) else { return Ok(None) };
        let [a, b, c] = largest.vertices.map(|v| Vec3::from(mesh.positions[v]));
        let centre = (a + b + c) * (1.0 / 3.0);
        Ok(exact_point([centre.x, centre.y, centre.z]))
    }

    /// Names one face of this body for a later operation by its first origin, with a
    /// point on it when other faces share that origin.
    pub(super) fn face_ref(&self, face: FaceId, body: BodyId) -> KernelResult<FaceRef> {
        let cat = self.cat_face(face, body)?;
        let origins = &self.app.names.faces[&cat];
        let first = origins.first().ok_or_else(|| KernelError::InvalidInput(format!("{face} has no origin")))?;
        let face_pattern = pattern(first);
        let shared = self.app.names.faces.values().filter(|os| os.iter().any(|o| face_pattern.matches(o))).count();
        let near = if shared > 1 {
            Some(self.point_on_face(cat)?.ok_or_else(|| KernelError::InvalidInput(format!("{face} has no display")))?)
        } else {
            None
        };
        Ok(FaceRef { face: Some(face_pattern), touching: vec![], near })
    }

    /// Whether `face` of this body has an origin `pattern` names.
    pub(super) fn face_has_origin(&self, face: FaceId, body: BodyId, pattern: &OriginPattern) -> bool {
        self.cat_face(face, body)
            .is_ok_and(|cat| self.app.names.faces[&cat].iter().any(|origin| pattern.matches(origin)))
    }

    /// Names one edge of this body by the origins of the faces it separates, with a
    /// point on it when that pair of origins bounds several edges.
    pub(super) fn edge_ref(&self, edge: EdgeId, body: BodyId) -> KernelResult<EdgeRef> {
        let cat = self.cat_edge(edge, body)?;
        if let Some(name) = &self.app.names.edges[&cat] {
            let [a, b] = name.between();
            let shared = self.app.names.edges.values().filter(|other| other.as_ref() == Some(name)).count();
            let near = if shared > 1 { Some(self.point_on_edge(cat, edge)?) } else { None };
            return Ok(EdgeRef { between: [pattern(a), pattern(b)], touching: vec![], near });
        }
        let model = &self.app.checkpoint.built().model;
        let faces: Vec<_> = model
            .faces_of_body(self.app.checkpoint.built().result)
            .into_iter()
            .filter(|f| {
                model.face(*f).loops.iter().any(|l| match model.loop_(*l) {
                    catallax_topology::Loop::Coedges(cs) => cs.iter().any(|c| model.coedge(*c).edge == cat),
                    catallax_topology::Loop::Vertex(_) => false,
                })
            })
            .collect();
        let first = |f: &catallax_topology::FaceId| self.app.names.faces.get(f).and_then(|os| os.first()).map(pattern);
        let [Some(a), Some(b)] = [faces.first().and_then(first), faces.last().and_then(first)] else {
            return Err(KernelError::InvalidInput(format!("{edge} does not separate two named faces")));
        };
        Ok(EdgeRef { between: [a, b], touching: vec![], near: Some(self.point_on_edge(cat, edge)?) })
    }

    /// The faces an edge joins, in the order two setbacks go by, which is that of
    /// [`edge_ref`](Self::edge_ref).
    pub(super) fn sides(&self, edge: &EdgeInfo, body: BodyId) -> Vec<FaceId> {
        let named = self.edge_ref(edge.id, body).ok();
        let first = |face| named.as_ref().is_some_and(|named| self.face_has_origin(face, body, &named.between[0]));
        let mut faces = edge.faces.clone();
        faces.sort_unstable();
        faces.dedup();
        faces.sort_by_key(|face| !first(*face));
        faces
    }

    pub(super) fn variable_start(
        &self,
        body: BodyId,
        edge: EdgeId,
        reverse: bool,
    ) -> KernelResult<catallax_recipe::VertexName> {
        let model = &self.app.checkpoint.built().model;
        let edge = model.edge(self.cat_edge(edge, body)?);
        let (Some(a), Some(b)) = (edge.start, edge.end) else {
            return Err(KernelError::cannot("A closed edge cannot take a variable radius", "use one radius on it"));
        };
        if a == b {
            return Err(KernelError::cannot("A closed edge cannot take a variable radius", "use one radius on it"));
        }
        let position = |v| model.geom().approx_point(model.vertex(v).point);
        let [a_pos, b_pos] = [position(a), position(b)];
        let order = a_pos
            .into_iter()
            .zip(b_pos)
            .map(|(a, b)| a.total_cmp(&b))
            .find(|o| !o.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal);
        let first = if order.is_gt() == reverse { a } else { b };
        self.app
            .names
            .vertices
            .get(&first)
            .and_then(Clone::clone)
            .ok_or_else(|| KernelError::InvalidInput("Pick an edge with two distinct ends".into()))
    }

    fn point_on_edge(&self, cat: catallax_topology::EdgeId, edge: EdgeId) -> KernelResult<Point3> {
        let mesh = self.display(&catallax_mesh::MeshOptions::default(), "edge_ref")?;
        let line = mesh.edges.iter().find(|e| e.edge == cat).map(|e| &e.vertices);
        line.and_then(|vertices| vertices.get(vertices.len() / 2))
            .and_then(|&vertex| exact_point(mesh.positions[vertex]))
            .ok_or_else(|| KernelError::InvalidInput(format!("{edge} has no display polyline")))
    }
}

type Exact = [Rational; 3];

fn dot(a: &Exact, b: &Exact) -> Rational {
    &(&(&a[0] * &b[0]) + &(&a[1] * &b[1])) + &(&a[2] * &b[2])
}

fn times(a: &Exact, k: &Rational) -> Exact {
    [&a[0] * k, &a[1] * k, &a[2] * k]
}

fn plus(a: &Exact, b: &Exact) -> Exact {
    [&a[0] + &b[0], &a[1] + &b[1], &a[2] + &b[2]]
}

fn cross(a: &Exact, b: &Exact) -> Exact {
    [&(&a[1] * &b[2]) - &(&a[2] * &b[1]), &(&a[2] * &b[0]) - &(&a[0] * &b[2]), &(&a[0] * &b[1]) - &(&a[1] * &b[0])]
}

/// The whole square root of `n`, when it has one.
fn whole_root(n: &Integer) -> Option<Integer> {
    if n.is_zero() {
        return Some(Integer::zero());
    }
    let two = Integer::from_i64(2);
    let mut root = Integer::one().mul_pow2(n.bit_length().div_ceil(2));
    loop {
        let (quotient, _) = n.div_rem_floor(&root)?;
        let (next, _) = (&root + &quotient).div_rem_floor(&two)?;
        if next >= root {
            return (&root * &root == *n).then_some(root);
        }
        root = next;
    }
}

/// The exact square root when it is rational, without constructing a symbolic root.
pub(super) fn sqrt(n: &Rational) -> Option<Rational> {
    if n.sign() == catallax_numbers::Sign::Negative {
        return None;
    }
    Rational::new(whole_root(n.numerator())?, whole_root(n.denominator())?)
}

/// `v` scaled to unit length, when that length is rational.
fn unit(v: &Exact) -> Option<Exact> {
    let square = dot(v, v);
    let length = Rational::from_integer(whole_root(square.numerator())?)
        / Rational::from_integer(whole_root(square.denominator())?);
    (!length.is_zero()).then(|| times(v, &(Rational::one() / length)))
}

/// Each planar face of a body whose plane has a rational normal and origin, for a
/// hand-over: a kernel that adopts the body unread places holes on these faces.
pub(super) fn planes(app: &crate::AppBody) -> Vec<crate::handover::HandedPlane> {
    let model = &app.checkpoint.built().model;
    app.names
        .faces
        .keys()
        .filter_map(|id| {
            let native = model.face(*id);
            let catallax_shapes::Surface::Plane(plane) = model.geom().surface(native.surface) else { return None };
            let text = |x: &catallax_numbers::Real, y: &catallax_numbers::Real, z: &catallax_numbers::Real| {
                Some([x.as_rational()?.to_string(), y.as_rational()?.to_string(), z.as_rational()?.to_string()])
            };
            Some(crate::handover::HandedPlane {
                face: id.index(),
                normal: text(&plane.normal.x, &plane.normal.y, &plane.normal.z)?,
                origin: text(&plane.origin.x, &plane.origin.y, &plane.origin.z)?,
                same_sense: native.sense == catallax_topology::Sense::Same,
            })
        })
        .collect()
}

/// The rational unit vector square to `normal`, a rational unit vector, that is `wanted` within
/// the rounding of a double. Its projection on the plane mostly has an irrational length, and a
/// frame made of that turns every number of the feature into a root.
///
/// For a unit `(a, b, c)` with `c >= 0`, `(1 - a²/(1+c), -ab/(1+c), -a)` and
/// `(-ab/(1+c), 1 - b²/(1+c), -b)` are unit vectors square to it and to each other. The turn
/// from one to the other by an angle is rational when the tangent of half the angle is.
fn axis_near(normal: &Exact, wanted: Vec3) -> Option<Exact> {
    let one = Rational::one();
    let up = if normal[2].sign() == catallax_numbers::Sign::Negative {
        times(normal, &Rational::from_i64(-1))
    } else {
        normal.clone()
    };
    let over = &one / &(&one + &up[2]);
    let zero = Rational::zero();
    let axis = |k: usize| {
        let lean = &zero - &(&up[k] * &over);
        let mut v = [&up[0] * &lean, &up[1] * &lean, &zero - &up[k]];
        v[k] = &v[k] + &one;
        v
    };
    let along = |v: &Exact| {
        v[0].to_f64_nearest() * wanted.x + v[1].to_f64_nearest() * wanted.y + v[2].to_f64_nearest() * wanted.z
    };
    let (mut x, mut y) = (axis(0), axis(1));
    let (mut p, mut q) = (along(&x), along(&y));
    // The half angle stays within 45 degrees, away from the infinite tangent.
    if p < 0.0 {
        let back = Rational::from_i64(-1);
        (x, y, p, q) = (times(&x, &back), times(&y, &back), -p, -q);
    }
    let half = q / (p + p.hypot(q));
    let half = Rational::parse(&format!("{half:.17}")).ok()?;
    let square = &half * &half;
    let over = &one / &(&one + &square);
    let (cos, sin) = (&(&one - &square) * &over, &(&half + &half) * &over);
    Some(plus(&times(&x, &cos), &times(&y, &sin)))
}

/// The X axis to hand over for a sketch on a face: `wanted` where that has an exact unit axis on
/// the plane already, or the nearest one that has. `None` for a face whose unit normal is
/// irrational.
pub(super) fn sketch_axis(plane: &FacePlane, wanted: Vec3) -> KernelResult<Option<Vector3>> {
    let Some(normal) = unit(&plane.0) else { return Ok(None) };
    let exact = vector(wanted, "sketch X direction")?.0.map(|v| v.value().clone());
    if dot(&exact, &normal).is_zero() && unit(&exact).is_some() {
        return Ok(None);
    }
    Ok(axis_near(&normal, wanted).map(|axis| Vector3(axis.map(Number::new))))
}

/// A planar face's sketch frame in exact numbers, as `FacePoint` defines it, its X axis within
/// the rounding of a double where that one is irrational. A face whose unit normal is irrational
/// has none.
struct FaceFrame {
    origin: Exact,
    x: Exact,
    y: Exact,
    normal: Exact,
}

impl Solid {
    /// A planar face's normal, of any length, a point of it and whether it looks along that
    /// normal, where those numbers are rational.
    pub(super) fn face_plane(&self, body: BodyId, face: FaceId) -> KernelResult<Option<FacePlane>> {
        let id = self.cat_face(face, body)?;
        // A body adopted unread brought its planes with it.
        if let Some(handed) = self.app.unread() {
            let Some(plane) = handed.planes.iter().find(|plane| plane.face == id.index()) else { return Ok(None) };
            let exact = |values: &[String; 3]| -> Option<Exact> {
                let [x, y, z] = values.each_ref().map(|value| value.parse::<Rational>().ok());
                Some([x?, y?, z?])
            };
            let (Some(normal), Some(origin)) = (exact(&plane.normal), exact(&plane.origin)) else { return Ok(None) };
            return Ok(Some((normal, origin, plane.same_sense)));
        }
        let model = &self.app.checkpoint.built().model;
        let native = model.face(id);
        let catallax_shapes::Surface::Plane(plane) = model.geom().surface(native.surface) else { return Ok(None) };
        let exact = |x, y, z| -> Option<Exact> {
            let r = |v: &catallax_numbers::Real| v.as_rational();
            Some([r(x)?, r(y)?, r(z)?])
        };
        let normal = exact(&plane.normal.x, &plane.normal.y, &plane.normal.z);
        let origin = exact(&plane.origin.x, &plane.origin.y, &plane.origin.z);
        let (Some(normal), Some(origin)) = (normal, origin) else { return Ok(None) };
        Ok(Some((normal, origin, native.sense == catallax_topology::Sense::Same)))
    }
}

impl FaceFrame {
    fn on(normal: &Exact, point: &Exact, same_sense: bool) -> Option<Self> {
        let near = |v: &Exact| {
            let [x, y, z] = v.each_ref().map(Rational::to_f64_nearest);
            Vec3::new(x, y, z).normalized()
        };
        let sign = Rational::from_i64(if same_sense { 1 } else { -1 });
        let normal = times(&unit(normal)?, &sign);
        let zero = Rational::zero();
        // The test `plane_on_face` makes, on the value it reads.
        let x = if normal[2].to_f64_nearest().abs() < 1.0 - 1e-9 {
            let level = [&zero - &normal[1], normal[0].clone(), zero];
            unit(&level).or_else(|| axis_near(&normal, near(&level)?))?
        } else {
            let along = times(&normal, &(&zero - &normal[0]));
            let across = plus(&[Rational::one(), zero.clone(), zero], &along);
            unit(&across).or_else(|| axis_near(&normal, near(&across)?))?
        };
        let y = cross(&normal, &x);
        let origin = times(&normal, &dot(point, &normal));
        Some(Self { origin, x, y, normal })
    }

    fn point(&self, u: &Rational, v: &Rational) -> Exact {
        plus(&plus(&self.origin, &times(&self.x, u)), &times(&self.y, v))
    }
}

/// The exact pose of a sketch on a planar face, `offset` along its outward normal, as a
/// recipe states it. None when the face has no rational frame, or when `plane` is not that
/// face's sketch frame.
pub(super) fn face_pose(
    face: &FacePlane,
    offset: f64,
    plane: &soliddraft_kernel_api::Plane,
) -> KernelResult<Option<serde_json::Value>> {
    let (normal, point, same_sense) = face;
    let Some(frame) = FaceFrame::on(normal, point, *same_sense) else { return Ok(None) };
    let near = |v: &Exact, wanted: Vec3| {
        let [x, y, z] = v.each_ref().map(Rational::to_f64_nearest);
        Vec3::new(x, y, z).distance(wanted) <= 1e-9
    };
    if !near(&frame.x, plane.x_dir) || !near(&frame.normal, plane.normal) {
        return Ok(None);
    }
    let offset = number(offset, "sketch offset")?.value().clone();
    let origin = plus(&frame.origin, &times(&frame.normal, &offset));
    if !near(&origin, plane.origin) {
        return Ok(None);
    }
    let text = |values: &[Rational]| values.iter().map(Rational::to_string).collect::<Vec<_>>();
    let rotation = rotation_of(&frame.x, &frame.y, &frame.normal);
    Ok(Some(serde_json::json!({ "rotation": text(&rotation), "translation": text(&origin) })))
}

/// The quaternion of the turn onto these three exact axes, of whatever length.
fn rotation_of(x: &Exact, y: &Exact, z: &Exact) -> [Rational; 4] {
    let ([a, d, g], [b, e, h], [c, f, i]) = (x, y, z);
    // The quaternion of the frame's rotation, scaled by four times its largest part, which
    // keeps every part rational. A pose takes a quaternion of any length.
    let one = Rational::one();
    let candidates = [
        [&(&(&one + a) + e) + i, h - f, c - g, d - b],
        [h - f, &(&(&one + a) - e) - i, b + d, c + g],
        [c - g, b + d, &(&(&one - a) + e) - i, f + h],
        [d - b, c + g, f + h, &(&(&one - a) - e) + i],
    ];
    let largest = (0..4).max_by(|&j, &k| candidates[j][j].cmp(&candidates[k][k])).expect("four candidates");
    candidates[largest].clone()
}

/// The exact rotation the engine gives a sketch frame written in doubles.
fn frame_rotation(plane: soliddraft_kernel_api::Plane) -> Option<[Rational; 4]> {
    if let Some(rotation) = crate::frames::rotation(plane) {
        return Some(rotation.map(|n| n.value().clone()));
    }
    let recipe = serde_json::json!({
        "format": "soliddraft-recipe/1", "name": "frame", "result": "body",
        "steps": [
            { "id": "frame", "op": "profile", "plane": plane,
              "rectangle": { "width": 1, "height": 1, "center": [0, 0] } },
            { "id": "body", "op": "extrude", "profile": "frame", "distance": 1 },
        ],
    });
    let converted = catallax_app::soliddraft::convert(&recipe.to_string()).ok()?;
    converted.recipe.steps.iter().find_map(|step| match &step.op {
        catallax_recipe::Operation::Sketch { plane, .. } => Some(plane.rotation.each_ref().map(|n| n.value().clone())),
        _ => None,
    })
}

/// Where a rotation takes the local axes.
fn turned_axes([w, a, b, c]: &[Rational; 4]) -> [Exact; 3] {
    let two = Rational::from_i64(2);
    let [ww, aa, bb, cc] = [w * w, a * a, b * b, c * c];
    let over = &Rational::one() / &(&(&(&ww + &aa) + &bb) + &cc);
    let x = [&(&(&ww + &aa) - &bb) - &cc, &two * &(&(a * b) + &(w * c)), &two * &(&(a * c) - &(w * b))];
    let z = [&two * &(&(a * c) + &(w * b)), &two * &(&(b * c) - &(w * a)), &(&(&ww - &aa) - &bb) + &cc];
    let (x, z) = (times(&x, &over), times(&z, &over));
    let y = cross(&z, &x);
    [x, y, z]
}

/// The exact pose of a sketch moved to a place, onto `face` when the place names one. None when
/// the two have no exact frame in common.
pub(super) fn moved_pose(
    plane: &soliddraft_kernel_api::Plane,
    face: Option<&FacePlane>,
    to: &ProfilePlace,
) -> KernelResult<Option<serde_json::Value>> {
    let exact = |v: f64| Ok::<_, KernelError>(number(v, "sketch place")?.value().clone());
    let start = [exact(plane.origin.x)?, exact(plane.origin.y)?, exact(plane.origin.z)?];
    let (u, v, offset) = (exact(to.at.u)?, exact(to.at.v)?, exact(to.offset)?);
    let (half_cos, half_sin) = (exact(to.turn.0)?, exact(to.turn.1)?);
    let pose = |rotation: &[Rational; 4], by: &Rational| {
        let [x, y, z] = turned_axes(rotation);
        let origin = plus(&plus(&start, &times(&z, by)), &plus(&times(&x, &u), &times(&y, &v)));
        let [w, a, b, c] = rotation;
        let turned = [
            &(w * &half_cos) - &(c * &half_sin),
            &(a * &half_cos) + &(b * &half_sin),
            &(b * &half_cos) - &(a * &half_sin),
            &(c * &half_cos) + &(w * &half_sin),
        ];
        let text = |values: &[Rational]| values.iter().map(Rational::to_string).collect::<Vec<_>>();
        serde_json::json!({ "rotation": text(&turned), "translation": text(&origin) })
    };
    // A sketch seen from its back is turned about its X axis, so both sides of one plane share
    // every number of it.
    let back = soliddraft_kernel_api::Plane { normal: -plane.normal, ..*plane };
    let minus = |v: Rational| &Rational::zero() - &v;
    let front = frame_rotation(*plane);
    let back = frame_rotation(back).map(|[w, a, b, c]| [minus(a), w, c, minus(b)]);
    let frames: Vec<[Rational; 4]> = front.into_iter().chain(back).collect();
    let Some((normal, point, same_sense)) = face else {
        return Ok(frames.first().map(|rotation| pose(rotation, &offset)));
    };
    let Some(normal) = unit(normal) else { return Ok(None) };
    let normal = times(&normal, &Rational::from_i64(if *same_sense { 1 } else { -1 }));
    let onto = &dot(&plus(point, &times(&start, &Rational::from_i64(-1))), &normal) + &offset;
    if let Some(rotation) = frames.iter().find(|rotation| turned_axes(rotation)[2] == normal) {
        return Ok(Some(pose(rotation, &onto)));
    }
    // The face was not made from this frame. The nearest exact one on the face's own normal.
    let [x, y, z] = normal.each_ref().map(Rational::to_f64_nearest);
    if Vec3::new(x, y, z).distance(plane.normal) > 1e-9 {
        return Ok(None);
    }
    let Some(x) = axis_near(&normal, plane.x_dir) else { return Ok(None) };
    let y = cross(&normal, &x);
    Ok(Some(pose(&rotation_of(&x, &y, &normal), &onto)))
}

/// A hole's centre and direction. One authored on a face is built from the local point and
/// the face's exact frame, so literal inputs stay exact and the centre lies on the plane. A face
/// at any other angle has no exact axes to measure along, but its normal is exact still: the
/// centre is put on the plane under the rounded point, and the hole is square to the face.
/// A stage of a stepped hole starts its depth below that point, on the same exact axis.
fn hole_axis(
    drilled: &Drilled<'_>,
    others: &BTreeMap<BodyId, Drilled<'_>>,
    body: BodyId,
    p: &crate::HolePlacement,
) -> KernelResult<(Point3, Vector3)> {
    let plane = match p.on_face {
        Some(on) => {
            let of = on.of.unwrap_or(body);
            let source = if of == body { Some(drilled) } else { others.get(&of) };
            match source {
                Some(source) => source.plane(of, on.face)?.map(|plane| (on, plane)),
                None => None,
            }
        }
        None => None,
    };
    let Some((on, (normal, origin, same_sense))) = plane else {
        return Ok((point(p.point, "hole point")?, vector(p.direction, "hole direction")?));
    };
    let numbers = |v: Exact| v.map(Number::new);
    let Some(frame) = FaceFrame::on(&normal, &origin, same_sense) else {
        let into = if same_sense { times(&normal, &Rational::from_i64(-1)) } else { normal };
        let square = dot(&into, &into);
        let near = point(p.point, "hole point")?.0.map(|v| v.value().clone());
        // The plane is where `into` measures the same as at its own point.
        let off = dot(&plus(&origin, &times(&near, &Rational::from_i64(-1))), &into);
        // A stage's depth is a length, so only it needs the normal's.
        let deep = on.depth / square.to_f64_nearest().sqrt();
        let along = &off / &square + number(deep, "hole stage depth")?.value().clone();
        let centre = plus(&near, &times(&into, &along));
        return Ok((Point3(numbers(centre)), Vector3(numbers(into))));
    };
    let centre = frame.point(number(on.u, "hole position")?.value(), number(on.v, "hole position")?.value());
    let into = times(&frame.normal, &Rational::from_i64(-1));
    let centre = plus(&centre, &times(&into, number(on.depth, "hole stage depth")?.value()));
    Ok((Point3(numbers(centre)), Vector3(numbers(into))))
}

/// The body a hole is drilled in, which gives the frames of the faces its holes start on.
pub(super) enum Drilled<'a> {
    Exact(&'a Solid),
    /// A numerical build. Catallax drills a through hole in a body with tolerant entities
    /// by a construction of its own, square to the planar faces it crosses.
    Approximate(&'a crate::approximate::Approximate),
}

impl Drilled<'_> {
    fn plane(&self, body: BodyId, face: FaceId) -> KernelResult<Option<FacePlane>> {
        match self {
            Drilled::Exact(solid) => solid.face_plane(body, face),
            Drilled::Approximate(approximate) => approximate.plane(body, face),
        }
    }
}

pub(super) fn hole(
    target: catallax_recipe::StepId,
    drilled: Drilled<'_>,
    others: &BTreeMap<BodyId, Drilled<'_>>,
    body: BodyId,
    params: &Hole,
) -> KernelResult<catallax_recipe::Operation> {
    let at = params
        .placements
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (point, direction) = hole_axis(&drilled, others, body, p)?;
            Ok(HolePlacement { id: ElementId::new(format!("h{i}")).expect("placement id"), point, direction })
        })
        .collect::<KernelResult<Vec<_>>>()?;
    if at.is_empty() {
        return Err(KernelError::InvalidInput("a hole needs at least one placement".into()));
    }
    Ok(catallax_recipe::Operation::Hole {
        target,
        at,
        diameter: number(params.diameter, "hole diameter")?,
        depth: match params.depth {
            soliddraft_kernel_api::HoleDepth::Blind { depth } => HoleDepth::Blind(number(depth, "hole depth")?),
            soliddraft_kernel_api::HoleDepth::Through => HoleDepth::Through,
        },
        tip: match params.tip {
            soliddraft_kernel_api::HoleTip::Flat => HoleTip::Flat,
            soliddraft_kernel_api::HoleTip::Cone { angle_deg } => HoleTip::Cone(degrees(angle_deg, "tip angle")?),
        },
        head: params
            .head
            .map(|h| match h {
                soliddraft_kernel_api::HoleHead::Counterbore { diameter, depth } => {
                    Ok::<_, KernelError>(HoleHead::Counterbore {
                        diameter: number(diameter, "counterbore diameter")?,
                        depth: number(depth, "counterbore depth")?,
                    })
                }
                soliddraft_kernel_api::HoleHead::Countersink { diameter, angle_deg } => Ok(HoleHead::Countersink {
                    diameter: number(diameter, "countersink diameter")?,
                    angle: degrees(angle_deg, "countersink angle")?,
                }),
            })
            .transpose()?,
    })
}

pub(super) fn pattern_layout(layout: &PatternLayout) -> KernelResult<catallax_recipe::PatternLayout> {
    Ok(match *layout {
        PatternLayout::Linear { step, count } => {
            catallax_recipe::PatternLayout::Linear { vector: vector(step, "pattern step")?, count }
        }
        // A whole body or a numerical body's tool has no grid copy of its own yet.
        PatternLayout::Grid { second_count: 0..=1, .. } => {
            return Err(KernelError::cannot(
                "Copies of a whole body cannot be left out",
                "pattern the feature that made it, or keep every copy",
            ));
        }
        PatternLayout::Grid { .. } => {
            return Err(KernelError::cannot(
                "This body cannot be patterned in two directions at once",
                "pattern it in one direction, then pattern the result",
            ));
        }
        PatternLayout::Mirror { .. } => {
            return Err(KernelError::InvalidInput("A whole body is mirrored by Mirror".into()));
        }
        PatternLayout::Circular { axis_origin, axis_direction, count, angle_deg } => {
            catallax_recipe::PatternLayout::Circular {
                axis: Axis {
                    point: point(axis_origin, "pattern axis")?,
                    direction: vector(axis_direction, "pattern axis")?,
                },
                count,
                angle: degrees(angle_deg, "pattern angle")?,
            }
        }
    })
}

pub(super) fn plane(origin: Vec3, normal: Vec3, what: &str) -> KernelResult<Plane> {
    Ok(Plane { point: point(origin, what)?, normal: vector(normal, what)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(v: [&str; 3]) -> Exact {
        v.map(|text| Rational::parse(text).unwrap())
    }

    #[test]
    fn whole_roots_are_exact_or_absent() {
        for n in [0, 1, 4, 25, 625, 1_000_000] {
            let root = whole_root(&Integer::from_i64(n)).unwrap();
            assert_eq!(&root * &root, Integer::from_i64(n));
        }
        for n in [2, 3, 24, 26, 999_999] {
            assert!(whole_root(&Integer::from_i64(n)).is_none(), "{n}");
        }
    }

    #[test]
    fn a_tilted_frame_is_exact_and_one_without_a_unit_normal_is_absent() {
        // Any multiple of a 3-4-5 normal has rational axes. The point fixes the plane at 6.
        let frame = FaceFrame::on(&exact(["-4", "3", "0"]), &exact(["3", "14", "-13"]), true).unwrap();
        assert_eq!(frame.normal, exact(["-4/5", "3/5", "0"]));
        assert_eq!(frame.x, exact(["-3/5", "-4/5", "0"]));
        assert_eq!(frame.y, exact(["0", "0", "1"]));
        assert_eq!(frame.origin, exact(["-24/5", "18/5", "0"]));
        assert_eq!(frame.point(&Rational::from_i64(-13), &Rational::from_i64(4)), exact(["3", "14", "4"]));
        let turned = FaceFrame::on(&exact(["-4", "3", "0"]), &exact(["3", "14", "-13"]), false).unwrap();
        assert_eq!(turned.normal, exact(["4/5", "-3/5", "0"]));
        let top = FaceFrame::on(&exact(["0", "0", "2"]), &exact(["5", "5", "10"]), true).unwrap();
        assert_eq!(
            (top.x, top.y, top.origin),
            (exact(["1", "0", "0"]), exact(["0", "1", "0"]), exact(["0", "0", "10"]))
        );
        assert!(FaceFrame::on(&exact(["1", "1", "0"]), &exact(["0", "0", "0"]), true).is_none());
        assert!(
            FaceFrame::on(&exact(["3", "4", "12"]), &exact(["0", "0", "0"]), true).is_some(),
            "|n| is 13 and |Z x n| is 5"
        );
        // A sketch keeps the axis it asks for where that is exact on the face.
        let plane = |n| (exact(n), exact(["0", "0", "0"]), true);
        assert!(sketch_axis(&plane(["-4", "3", "0"]), Vec3::new(0.0, 0.0, 1.0)).unwrap().is_none());
        assert!(
            sketch_axis(&plane(["1", "2", "2"]), Vec3::new(-2.0, 1.0, 0.0).normalized().unwrap()).unwrap().is_some()
        );
        // |Z x n| is sqrt 5, so no exact axis is level. The one taken is exact, square to the
        // normal, and level within the rounding of a double, whichever way the face looks.
        for n in [["1", "2", "2"], ["-1", "2", "-2"], ["2", "-1", "2"]] {
            let frame = FaceFrame::on(&exact(n), &exact(["0", "0", "0"]), true).unwrap();
            let one = Rational::one();
            assert_eq!((dot(&frame.x, &frame.x), dot(&frame.y, &frame.y)), (one.clone(), one), "{n:?}");
            assert!(dot(&frame.x, &frame.normal).is_zero() && dot(&frame.x, &frame.y).is_zero(), "{n:?}");
            let [x, y, z] = frame.x.each_ref().map(Rational::to_f64_nearest);
            let [a, b, _] = frame.normal.each_ref().map(Rational::to_f64_nearest);
            assert!(z.abs() < 1e-15 && (x * -b + y * a) > 0.0, "{n:?}: {x} {y} {z}");
        }
    }
}
