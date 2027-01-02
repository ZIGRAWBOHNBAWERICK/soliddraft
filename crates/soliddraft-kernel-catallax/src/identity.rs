//! Identity keys that carry over persistent ids from a parent body's entities.
//!
//! A key holds the exact definitions of a vertex, an edge or a face, and two keys are equal
//! where the definitions are the same: [`Real::same_definition`] and its curve and surface
//! forms walk the two expression graphs, and take a differently built expression of one
//! rational value for the same. Holding the values keeps an unchanged entity's id whatever
//! roots were refined since.
//!
//! Nothing here prints an exact value. Its printed form writes a shared node out again at
//! every use, so the text of a deep number grows with no end in sight.

use std::collections::BTreeMap;
use std::fmt::Debug;

use crate::AppBody;
use catallax_numbers::Real;
use catallax_shapes::{Curve, Point3, Surface};
use catallax_topology::{Model, Sense};

type CatFace = catallax_topology::FaceId;
type CatEdge = catallax_topology::EdgeId;
type CatVertex = catallax_topology::VertexId;

/// An exact key, and what any key equal to it shares. That tells most keys apart, so an entity's
/// own is found among a body's without comparing it with each of them.
pub(super) trait Told {
    type By: std::hash::Hash;
    fn by(&self) -> Self::By;
    fn same(&self, other: &Self) -> bool;
}

/// The keys of every named entity of a build.
pub(super) struct Keys {
    pub faces: BTreeMap<CatFace, FaceKey>,
    pub edges: BTreeMap<CatEdge, NamedEdgeKey>,
    pub vertices: BTreeMap<CatVertex, VertexKey>,
}

impl Keys {
    pub fn new(app: &AppBody) -> Self {
        let model = &app.checkpoint.built().model;
        // Each exact position and curve is read once; faces share their edges' keys.
        let vertices: BTreeMap<_, _> = app.names.vertices.keys().map(|v| (*v, VertexKey::new(model, *v))).collect();
        let vertex = |v| vertices.get(&v).cloned().unwrap_or_else(|| VertexKey::new(model, v));
        let mut curves = BTreeMap::new();
        let mut edge = |e| curves.entry(e).or_insert_with(|| EdgeKey::new(model, e, vertex)).clone();
        let faces = app
            .names
            .faces
            .iter()
            .map(|(face, origins)| {
                let f = model.face(*face);
                let boundary = f
                    .loops
                    .iter()
                    .flat_map(|l| match model.loop_(*l) {
                        catallax_topology::Loop::Coedges(cs) => {
                            cs.iter().map(|c| Bound::Edge(edge(model.coedge(*c).edge))).collect()
                        }
                        catallax_topology::Loop::Vertex(v) => vec![Bound::Vertex(vertex(*v))],
                    })
                    .collect();
                (*face, FaceKey::new(model.geom().surface(f.surface).clone(), f.sense, boundary, origins))
            })
            .collect();
        let edges = app.names.edges.iter().map(|(e, name)| (*e, NamedEdgeKey::new(edge(*e), name))).collect();
        Self { faces, edges, vertices }
    }
}

/// A vertex's exact position.
#[derive(Clone)]
pub(super) struct VertexKey(Point3);

/// An edge's exact curve and end positions, in either order.
#[derive(Clone)]
struct EdgeKey {
    curve: Curve,
    ends: Vec<VertexKey>,
}

/// One entry of a face boundary: an edge, or the vertex of a vertex loop.
#[derive(Clone)]
enum Bound {
    Edge(EdgeKey),
    Vertex(VertexKey),
}

/// A face's exact support, its sense, its boundary in any order and its origin sets.
pub(super) struct FaceKey {
    pub support: Surface,
    sense: Sense,
    boundary: Vec<Bound>,
    /// The origins' text; it is short.
    origins: String,
}

/// An edge's geometry and its origin-pair name's text.
pub(super) struct NamedEdgeKey {
    edge: EdgeKey,
    name: String,
}

impl VertexKey {
    fn new(model: &Model, vertex: CatVertex) -> Self {
        Self(model.geom().position(model.vertex(vertex).point))
    }

    fn same_place(&self, other: &Self) -> bool {
        point(&self.0).iter().zip(&point(&other.0)).all(|(a, b)| a.same_definition(b))
    }
}

impl EdgeKey {
    fn new(model: &Model, edge: CatEdge, vertex: impl Fn(CatVertex) -> VertexKey) -> Self {
        let e = model.edge(edge);
        Self {
            curve: model.geom().curve(e.curve).clone(),
            ends: [e.start, e.end].into_iter().flatten().map(vertex).collect(),
        }
    }

    fn same(&self, other: &Self) -> bool {
        same_curve(&self.curve, &other.curve) && same_multiset(&self.ends, &other.ends, VertexKey::same_place)
    }
}

impl Bound {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Edge(a), Self::Edge(b)) => a.same(b),
            (Self::Vertex(a), Self::Vertex(b)) => a.same_place(b),
            _ => false,
        }
    }
}

impl FaceKey {
    fn new(support: Surface, sense: Sense, boundary: Vec<Bound>, origins: &impl Debug) -> Self {
        Self { support, sense, boundary, origins: format!("{origins:?}") }
    }
}

impl Told for FaceKey {
    type By = String;

    fn by(&self) -> String {
        self.origins.clone()
    }

    fn same(&self, other: &Self) -> bool {
        self.origins == other.origins
            && self.sense == other.sense
            && same_surface(&self.support, &other.support)
            && same_multiset(&self.boundary, &other.boundary, Bound::same)
    }
}

impl NamedEdgeKey {
    fn new(edge: EdgeKey, name: &impl Debug) -> Self {
        Self { edge, name: format!("{name:?}") }
    }
}

impl Told for NamedEdgeKey {
    type By = String;

    fn by(&self) -> String {
        self.name.clone()
    }

    fn same(&self, other: &Self) -> bool {
        self.name == other.name && self.edge.same(&other.edge)
    }
}

impl Told for VertexKey {
    /// The bounds each coordinate was made with, which two of one making share.
    type By = [[u64; 2]; 3];

    fn by(&self) -> Self::By {
        point(&self.0).map(|value| [value.approx().lo().to_bits(), value.approx().hi().to_bits()])
    }

    fn same(&self, other: &Self) -> bool {
        self.same_place(other)
    }
}

pub(super) fn same_surface(a: &Surface, b: &Surface) -> bool {
    a.same_definition(b)
}

fn same_curve(a: &Curve, b: &Curve) -> bool {
    match (a, b) {
        // Store handles and a witness.
        (Curve::Intersection(a), Curve::Intersection(b)) => a == b,
        _ => a.same_definition(b),
    }
}

/// Equal as multisets, under an equivalence.
fn same_multiset<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut used = vec![false; b.len()];
    a.iter().all(|x| match (0..b.len()).find(|&i| !used[i] && same(x, &b[i])) {
        Some(i) => {
            used[i] = true;
            true
        }
        None => false,
    })
}

fn point(p: &Point3) -> [&Real; 3] {
    let Point3 { x, y, z } = p;
    [x, y, z]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CatallaxKernel;
    use catallax_shapes::{Plane, Vector3};
    use soliddraft_kernel_api::{
        BooleanOp, CurveKind, Draft, Extrude, Kernel, OpTag, Plane as SketchPlane, Point2, Profile, Vec3,
    };

    fn text_equal<T: Debug>(a: &T, b: &T) -> bool {
        format!("{a:?}") == format!("{b:?}")
    }

    #[test]
    fn keys_compare_values_and_never_print_them() {
        // The text of this number doubles with every step, so it could never be printed.
        let mut deep = Real::from_i64(2).sqrt();
        for _ in 0..64 {
            deep = &deep + &deep;
        }
        // Two made alike from the same parts, as a rebuilt face's numbers are.
        let (a, b) = (&deep + &Real::one(), &deep + &Real::one());
        assert!(!a.same_node(&b));
        let at = |x: &Real| Point3::new(x.clone(), Real::zero(), Real::zero());
        let (a_key, b_key) = (VertexKey(at(&a)), VertexKey(at(&b)));
        assert!(a_key.same(&b_key) && a_key.by() == b_key.by());
        assert!(!a_key.same(&VertexKey(at(&deep))));
        let plane = |origin: Point3| {
            let axis = |x: i64, z: i64| Vector3::new(Real::from_i64(x), Real::zero(), Real::from_i64(z));
            Surface::Plane(Plane { origin, normal: axis(0, 1), ref_dir: axis(1, 0) })
        };
        assert!(same_surface(&plane(at(&a)), &plane(at(&b))));
        assert!(!same_surface(&plane(at(&a)), &plane(at(&deep))));
    }

    // The printed form of each key: equal text is one making, and so one key.
    fn vertex_text(model: &Model, vertex: CatVertex) -> String {
        format!("{:?}", model.geom().position(model.vertex(vertex).point))
    }

    fn edge_text(model: &Model, edge: CatEdge) -> String {
        let e = model.edge(edge);
        let mut ends: Vec<_> = [e.start, e.end].into_iter().flatten().map(|v| vertex_text(model, v)).collect();
        ends.sort();
        format!("{:?}:{ends:?}", model.geom().curve(e.curve))
    }

    fn face_text(app: &AppBody, face: CatFace) -> String {
        let model = &app.checkpoint.built().model;
        let f = model.face(face);
        let support = format!("{:?}", model.geom().surface(f.surface));
        let mut boundary: Vec<_> = f
            .loops
            .iter()
            .flat_map(|l| match model.loop_(*l) {
                catallax_topology::Loop::Coedges(cs) => {
                    cs.iter().map(|c| edge_text(model, model.coedge(*c).edge)).collect()
                }
                catallax_topology::Loop::Vertex(v) => vec![vertex_text(model, *v)],
            })
            .collect();
        boundary.sort();
        format!("{support}:{:?}:{boundary:?}:{:?}", f.sense, app.names.faces[&face])
    }

    /// Keys of equal text are equal, and the set has both outcomes. A value made two ways,
    /// such as 20 and 20 less 0, prints apart and is one key all the same.
    fn agree<K>(entries: &[(String, K)], same: impl Fn(&K, &K) -> bool) -> (usize, usize) {
        let (mut equal, mut different) = (0, 0);
        for (i, (a_text, a)) in entries.iter().enumerate() {
            for (b_text, b) in &entries[i + 1..] {
                let found = same(a, b);
                assert!(found || a_text != b_text, "key {i} is not the key its text is");
                if found { equal += 1 } else { different += 1 }
            }
        }
        (equal, different)
    }

    /// No two of these, the entities of one body, have one key.
    fn apart<I, K>(keys: &std::collections::BTreeMap<I, K>, same: impl Fn(&K, &K) -> bool) {
        let keys: Vec<&K> = keys.values().collect();
        for (i, a) in keys.iter().enumerate() {
            assert!(!keys[i + 1..].iter().any(|b| same(a, b)), "two entities of one body have one key");
        }
    }

    fn block(k: &CatallaxKernel, tag: &str, w: f64, h: f64, z0: f64, d: f64) -> soliddraft_kernel_api::BodyId {
        let plane = SketchPlane::XY.with_origin(Vec3::new(0.0, 0.0, z0));
        let sheet =
            k.create_body_from_profile(&OpTag::new(tag), &Profile::rectangle(plane, Point2::new(0.0, 0.0), w, h));
        k.extrude(&OpTag::new(tag), sheet.unwrap().body, &Extrude { distance: d, direction: None }).unwrap().body
    }

    fn post(k: &CatallaxKernel, tag: &str, base: Vec3, r: f64, h: f64) -> soliddraft_kernel_api::BodyId {
        let profile = Profile::circle(SketchPlane::XY.with_origin(base), Point2::new(0.0, 0.0), r);
        let sheet = k.create_body_from_profile(&OpTag::new(tag), &profile).unwrap().body;
        k.extrude(&OpTag::new(tag), sheet, &Extrude { distance: h, direction: None }).unwrap().body
    }

    #[test]
    fn identity_keys_hold_on_drafted_cut_and_filleted_bodies() {
        let k = CatallaxKernel::new();
        // The draft scenario: two drafted sides, then a boss on the shrunken top, built
        // at 3 degrees and rebuilt at 5 as an edit does.
        let box_ = block(&k, "box", 40.0, 30.0, 0.0, 20.0);
        let sides: Vec<_> = k
            .topology(box_)
            .unwrap()
            .faces
            .iter()
            .filter(|f| f.normal.is_some_and(|n| n.distance(Vec3::X) < 1e-12 || n.distance(-Vec3::X) < 1e-12))
            .map(|f| f.id)
            .collect();
        for angle_deg in [3.0, 5.0] {
            let draft = Draft { pull: Vec3::Z, neutral_origin: Vec3::ZERO, neutral_normal: Vec3::Z, angle_deg };
            let drafted = k.draft(&OpTag::new("draft"), box_, &sides, &draft).unwrap().body;
            let boss = post(&k, "boss", Vec3::new(0.0, 0.0, 20.0), 5.0, 5.0);
            k.boolean(&OpTag::new("join"), BooleanOp::Union, drafted, boss).unwrap();
        }
        let plate = block(&k, "plate", 60.0, 40.0, 0.0, 10.0);
        let hole = post(&k, "hole", Vec3::new(10.0, 0.0, 0.0), 4.0, 10.0);
        let cut = k.boolean(&OpTag::new("cut"), BooleanOp::Subtract, plate, hole).unwrap().body;
        let edge = k
            .topology(cut)
            .unwrap()
            .edges
            .iter()
            .find(|e| e.curve == CurveKind::Line && e.midpoint.distance(Vec3::new(0.0, 20.0, 10.0)) < 1e-9)
            .expect("the top edge along x at y = 20")
            .id;
        k.fillet(&OpTag::new("round"), cut, &[edge], 2.0).unwrap();

        let state = k.state().unwrap();
        let solids: Vec<_> = state.bodies.values().filter_map(|s| s.solid.clone()).collect();
        let (mut faces, mut edges, mut vertices) = (Vec::new(), Vec::new(), Vec::new());
        for solid in &solids {
            let model = &solid.app.checkpoint.built().model;
            let keys = Keys::new(&solid.app);
            apart(&keys.faces, FaceKey::same);
            apart(&keys.edges, NamedEdgeKey::same);
            apart(&keys.vertices, VertexKey::same);
            for (face, key) in keys.faces {
                faces.push((face_text(&solid.app, face), key));
            }
            for (edge, key) in keys.edges {
                edges.push((format!("{}:{:?}", edge_text(model, edge), solid.app.names.edges[&edge]), key));
            }
            for (vertex, key) in keys.vertices {
                vertices.push((vertex_text(model, vertex), key));
            }
        }
        // Across and within bodies, so parents meet their children as the ids do.
        for (equal, different) in
            [agree(&faces, FaceKey::same), agree(&edges, NamedEdgeKey::same), agree(&vertices, VertexKey::same)]
        {
            assert!(equal > 0 && different > 0, "{equal} equal and {different} different pairs");
        }
    }
}
