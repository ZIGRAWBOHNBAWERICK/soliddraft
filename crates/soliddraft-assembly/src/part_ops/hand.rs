//! Whether a part has a hand: whether the part turned over can be its own mirror image.
//!
//! A part placed again can stand for its mirror image only when its shape is symmetric in a
//! plane. That is read from the shape: its edges and faces are reflected in the plane, and each
//! has to land on the part again. A reflection undoes itself, so when everything lands on the
//! part, the part and its image are one. Only edges where the surface turns count. A seam, or
//! an edge between two faces of one plane or cylinder, is where a modeller happened to split
//! the surface and says nothing about the shape.

use std::collections::HashMap;

use glam::DVec3;
use soliddraft_kernel_api::{
    BodyAccuracy, BodyId, CONTACT_MM, EdgeInfo, FaceCarrier, FaceId, Form, Kernel, KernelResult, MeasuredEntity,
    MeasuredShape, Vec3,
};
use soliddraft_model::Document as PartDocument;

use super::invalid;
use super::mirror::MirrorAxis;
use crate::document::{AssemblyDocument, EditError};
use crate::mates::bodies::Scope;
use crate::mesh::SharedMesh;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::placement::{Aabb, Placement};

/// How far an exact part may be sampled from a surface that has no nearest point of its own to
/// ask for, such as a torus. Coarser samples could hide a difference, so they show nothing.
const SAMPLED_MM: f64 = 1.001e-3;
/// Points taken along one edge, and on one face.
const ALONG_EDGE: usize = 17;
const ON_FACE: usize = 48;
/// The triangles past which a mesh is not compared.
const MESH_TRIANGLES: usize = 150_000;
/// Answers kept.
const KEPT: usize = 256;

/// Whether what a component places has a left and a right hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hand {
    /// It is symmetric: for each of its own axes, how far along it the plane square to it lies
    /// in which the part is its own mirror image. At least one is given.
    Either([Option<f64>; 3]),
    /// It is not symmetric in any plane square to one of its axes.
    Handed,
    /// Its shape could not be read closely enough to tell.
    Unknown,
}

impl Hand {
    /// Whether flipping `axis` gives the mirror image. `None` when that is not known.
    pub fn mirrors(&self, axis: MirrorAxis) -> Option<bool> {
        match self {
            Hand::Either(middles) => Some(middles[axis as usize].is_some()),
            Hand::Handed => Some(false),
            Hand::Unknown => None,
        }
    }

    /// The axis to flip for the mirror image: `facing` when that gives it, else another
    /// that does.
    pub fn flip(&self, facing: MirrorAxis) -> Option<MirrorAxis> {
        let all = [facing].into_iter().chain(MirrorAxis::ALL);
        all.into_iter().find(|axis| self.mirrors(*axis) == Some(true))
    }

    /// The middle to flip `axis` about, when the part is symmetric about it.
    pub(super) fn middle(&self, axis: MirrorAxis) -> Option<DVec3> {
        let Hand::Either(middles) = self else { return None };
        middles[axis as usize].map(|along| axis.vector() * along)
    }
}

fn to_glam(v: Vec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

fn of_glam(v: DVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// The point of the triangle nearest to `p`. Two corners in one place make it a segment.
fn nearest_on(p: Vec3, [a, b, c]: &[Vec3; 3]) -> Vec3 {
    let on_segment = |a: Vec3, b: Vec3| {
        let along = b - a;
        let size = along.dot(along);
        if size > 0.0 { a + along * ((p - a).dot(along) / size).clamp(0.0, 1.0) } else { a }
    };
    let normal = (*b - *a).cross(*c - *a);
    let size = normal.dot(normal);
    if size > 0.0 {
        let foot = p - normal * ((p - *a).dot(normal) / size);
        let inside = |a: Vec3, b: Vec3| (b - a).cross(foot - a).dot(normal) >= 0.0;
        if inside(*a, *b) && inside(*b, *c) && inside(*c, *a) {
            return foot;
        }
    }
    let sides = [on_segment(*a, *b), on_segment(*b, *c), on_segment(*c, *a)];
    sides.into_iter().min_by(|x, y| p.distance(*x).total_cmp(&p.distance(*y))).expect("three sides")
}

/// An edge or a face, with the points of it that are reflected.
struct Piece {
    shape: MeasuredShape,
    /// Points, and how far each may be from the thing itself.
    points: Vec<(Vec3, f64)>,
    bounds: Aabb,
}

/// `count` of `all`, spread evenly, with the first and the last.
fn spread<T: Copy>(all: &[T], count: usize) -> Vec<T> {
    if all.len() <= count {
        return all.to_vec();
    }
    (0..count).map(|i| all[i * (all.len() - 1) / (count - 1)]).collect()
}

impl Piece {
    fn new(shape: MeasuredShape, points: Vec<(Vec3, f64)>) -> Piece {
        let bounds = Aabb::of_points(shape.samples.iter().flatten().map(|p| to_glam(*p)));
        Piece { shape, points, bounds }
    }

    fn edge(shape: MeasuredShape) -> Piece {
        let mut run: Vec<Vec3> = shape.samples.iter().map(|s| s[0]).collect();
        run.extend(shape.samples.last().map(|s| s[1]));
        if let [a, b] = run[..] {
            run.insert(1, (a + b) * 0.5);
        }
        let points = spread(&run, ALONG_EDGE).into_iter().map(|p| (p, shape.tolerance)).collect();
        Piece::new(shape, points)
    }

    fn face(shape: MeasuredShape) -> Piece {
        let points = spread(&shape.samples, ON_FACE).into_iter().map(|[a, b, c]| {
            let middle = (a + b + c) * (1.0 / 3.0);
            match shape.form.nearest(middle) {
                Some(on) => (on, shape.tolerance),
                None => (middle, shape.tolerance + shape.within),
            }
        });
        let points = points.collect();
        Piece::new(shape, points)
    }

    fn placed(self, at: &Placement) -> Piece {
        let shape = self.shape.placed(at.rotation.to_array(), at.translation.to_array());
        let points = self.points.into_iter().map(|(p, off)| (of_glam(at.apply(to_glam(p))), off)).collect();
        Piece::new(shape, points)
    }

    /// How far the samples may be from the thing.
    fn stray(&self) -> f64 {
        self.shape.within + self.shape.tolerance
    }

    /// Whether `p`, known to within `off`, is on it.
    fn holds(&self, p: Vec3, off: f64) -> bool {
        let reach = self.stray() + off + CONTACT_MM;
        let room = DVec3::splat(reach);
        let at = to_glam(p);
        if !(self.bounds.min - room).cmple(at).all() || !at.cmple(self.bounds.max + room).all() {
            return false;
        }
        // What it lies on says how far off its surface the point is, closer than samples do.
        let off_form = self.shape.form.nearest(p).map(|on| on.distance(p));
        off_form.is_none_or(|away| away <= self.shape.tolerance + off + CONTACT_MM)
            && self.shape.samples.iter().any(|s| nearest_on(p, s).distance(p) <= reach)
    }
}

/// Pieces found by where they are along one direction.
struct Pieces {
    all: Vec<Piece>,
    along: usize,
    from: f64,
    step: f64,
    slabs: Vec<Vec<u32>>,
}

impl Pieces {
    fn new(all: Vec<Piece>) -> Pieces {
        let mut whole = Aabb::EMPTY;
        all.iter().for_each(|p| whole.add(&p.bounds));
        let size = if whole.is_empty() { DVec3::ZERO } else { whole.size() };
        let along = (0..3).max_by(|a, b| size[*a].total_cmp(&size[*b])).expect("three axes");
        let count = all.len().clamp(1, 512);
        let mut pieces = Pieces {
            from: if whole.is_empty() { 0.0 } else { whole.min[along] },
            step: (size[along] / count as f64).max(1e-9),
            along,
            slabs: vec![Vec::new(); count],
            all: Vec::new(),
        };
        for (i, piece) in all.iter().enumerate() {
            // A point on the piece may be this far outside its samples.
            let room = piece.stray() * 2.0 + SAMPLED_MM + CONTACT_MM;
            let (low, high) = (piece.bounds.min[along] - room, piece.bounds.max[along] + room);
            for slab in pieces.slab(low)..=pieces.slab(high) {
                pieces.slabs[slab].push(i as u32);
            }
        }
        pieces.all = all;
        pieces
    }

    fn slab(&self, at: f64) -> usize {
        (((at - self.from) / self.step).max(0.0) as usize).min(self.slabs.len() - 1)
    }

    /// Whether every piece, reflected in the plane square to `axis` at `middle`, lands on them.
    fn mirror(&self, axis: usize, middle: f64) -> bool {
        self.all.iter().flat_map(|piece| &piece.points).all(|(p, off)| {
            let mut image = to_glam(*p);
            image[axis] = 2.0 * middle - image[axis];
            let near = &self.slabs[self.slab(image[self.along])];
            near.iter().any(|i| self.all[*i as usize].holds(of_glam(image), *off))
        })
    }

    /// Where along `axis` the middle of a symmetric part made of these edges can be: halfway
    /// between their ends, and at the mean of one point of each. Both are read off the lines
    /// and circles themselves, so they carry no error of a sample.
    fn middles(&self, axis: usize) -> Vec<f64> {
        let mut ends = Aabb::EMPTY;
        let mut sum = DVec3::ZERO;
        for piece in &self.all {
            ends.add(&piece.bounds);
            let first = piece.points[0].0;
            let last = piece.points[piece.points.len() - 1].0;
            sum += match piece.shape.form {
                Form::Circle { centre, normal, radius } => {
                    let mut along = DVec3::ZERO;
                    along[axis] = 1.0;
                    let across = along - to_glam(normal) * to_glam(normal)[axis];
                    if let Some(out) = across.try_normalize() {
                        for p in [to_glam(centre) + out * radius, to_glam(centre) - out * radius] {
                            if piece.holds(of_glam(p), 0.0) {
                                ends.add_point(p);
                            }
                        }
                    }
                    to_glam(centre)
                }
                _ => to_glam(first + last) * 0.5,
            };
        }
        if self.all.is_empty() {
            return Vec::new();
        }
        vec![ends.center()[axis], sum[axis] / self.all.len() as f64]
    }
}

/// Whether two faces lie on one plane or one cylinder, so that the edge between them is no
/// edge of the shape.
fn one_surface(a: &FaceCarrier, b: &FaceCarrier) -> bool {
    let parallel = |u: Vec3, v: Vec3| u.cross(v).length() <= 1e-9;
    match (a, b) {
        (
            FaceCarrier { normal: Some(n), on_plane: Some(p), .. },
            FaceCarrier { normal: Some(m), on_plane: Some(q), .. },
        ) => parallel(*n, *m) && n.dot(*m) > 0.0 && (*p - *q).dot(*n).abs() <= CONTACT_MM,
        (FaceCarrier { axis: Some(x), .. }, FaceCarrier { axis: Some(y), .. }) => {
            parallel(x.direction, y.direction)
                && (x.radius - y.radius).abs() <= CONTACT_MM
                && (x.point - y.point).cross(x.direction).length() <= CONTACT_MM
        }
        _ => false,
    }
}

/// The pieces of one body, and whether each is known closely enough.
struct Reader<'a> {
    kernel: &'a dyn Kernel,
    body: BodyId,
    exact: bool,
    close: bool,
}

impl Reader<'_> {
    fn shape(&mut self, entity: MeasuredEntity) -> KernelResult<MeasuredShape> {
        let mut shape = self.kernel.measured_shape(self.body, entity, false)?;
        let formless = |s: &MeasuredShape| matches!(s.form, Form::Other | Form::Cone { .. });
        // A body known only within a tolerance has no finer samples, and is compared as it is known.
        if self.exact && formless(&shape) && shape.within > SAMPLED_MM {
            if let Ok(finer) = self.kernel.measured_shape(self.body, entity, true) {
                shape = finer;
            }
            self.close &= shape.within <= SAMPLED_MM;
        }
        Ok(shape)
    }

    fn edges(&mut self) -> KernelResult<Vec<Piece>> {
        let topology = self.kernel.shared_topology(self.body)?;
        let carriers = self.kernel.face_carriers(self.body).unwrap_or_default();
        let carriers: HashMap<FaceId, &FaceCarrier> = carriers.iter().map(|c| (c.id, c)).collect();
        let turns = |edge: &EdgeInfo| match edge.faces[..] {
            [a, b] if a == b => false,
            [a, b] => !carriers.get(&a).zip(carriers.get(&b)).is_some_and(|(a, b)| one_surface(a, b)),
            _ => true,
        };
        let edges = topology.edges.iter().filter(|e| e.length > CONTACT_MM && turns(e));
        edges.map(|e| Ok(Piece::edge(self.shape(MeasuredEntity::Edge(e.id))?))).collect()
    }

    fn faces(&mut self) -> KernelResult<Vec<Piece>> {
        let topology = self.kernel.shared_topology(self.body)?;
        topology.faces.iter().map(|f| Ok(Piece::face(self.shape(MeasuredEntity::Face(f.id))?))).collect()
    }
}

/// The edges of a mesh where it turns. They are all there is to a shape of flat facets.
fn mesh_edges(mesh: &SharedMesh) -> Option<Vec<Piece>> {
    if mesh.indices.len() / 3 > MESH_TRIANGLES {
        return None;
    }
    let at = |i: u32| Vec3::from(mesh.positions[i as usize].map(f64::from));
    let extent = mesh.positions.iter().flatten().fold(0.0_f32, |far, v| far.max(v.abs()));
    // The positions are single precision.
    let tolerance = f64::from(extent) * 2.0_f64.powi(-21);
    let mut sides: HashMap<[[u32; 3]; 2], Vec<Vec3>> = HashMap::new();
    for [a, b, c] in mesh.indices.as_chunks::<3>().0 {
        let Some(normal) = (at(*b) - at(*a)).cross(at(*c) - at(*a)).normalized() else { continue };
        for (from, to) in [(a, b), (b, c), (c, a)] {
            // Minus zero and zero are one place.
            let mut ends = [*from, *to].map(|i| mesh.positions[i as usize].map(|v| (v + 0.0).to_bits()));
            ends.sort_unstable();
            sides.entry(ends).or_default().push(normal);
        }
    }
    let turns = |normals: &[Vec3]| !matches!(normals, [a, b] if a.dot(*b) > 0.0 && a.cross(*b).length() < 1e-5);
    let place = |bits: [u32; 3]| Vec3::from(bits.map(|v| f64::from(f32::from_bits(v))));
    let lines = sides.iter().filter(|(_, normals)| turns(normals)).filter_map(|([a, b], _)| {
        let line = MeasuredShape::line(place(*a), place(*b))?;
        Some(Piece::edge(MeasuredShape { tolerance, ..line }))
    });
    Some(lines.collect())
}

/// What a component places: its exact parts and its meshes, each where it is in the
/// component's own frame.
#[derive(Default)]
struct Placed {
    parts: Vec<(std::sync::Arc<std::sync::Mutex<PartDocument>>, Placement)>,
    meshes: Vec<(SharedMesh, Placement)>,
    /// The box of it all, for a shape without edges.
    bounds: Option<Aabb>,
}

impl Placed {
    /// The pieces `read` takes from every body, and whether all are known closely enough.
    fn pieces(&self, read: impl Fn(&mut Reader) -> KernelResult<Vec<Piece>>) -> Option<(Vec<Piece>, bool)> {
        let (mut out, mut close) = (Vec::new(), true);
        for (part, at) in &self.parts {
            let part = part.lock().ok()?;
            let kernel = part.kernel();
            for (_, body) in part.live_bodies() {
                let exact = kernel.body_accuracy(body).ok()? == BodyAccuracy::Exact;
                let mut reader = Reader { kernel: &**kernel, body, exact, close: true };
                out.extend(read(&mut reader).ok()?.into_iter().map(|piece| piece.placed(at)));
                close &= reader.close;
            }
        }
        Some((out, close))
    }

    fn hand(&self) -> Hand {
        let Some((mut edges, close)) = self.pieces(|body| body.edges()) else { return Hand::Unknown };
        for (mesh, at) in &self.meshes {
            let Some(own) = mesh_edges(mesh) else { return Hand::Unknown };
            edges.extend(own.into_iter().map(|piece| piece.placed(at)));
        }
        let edges = Pieces::new(edges);
        let mut middles: [Vec<f64>; 3] = std::array::from_fn(|axis| {
            let mut tried = edges.middles(axis);
            tried.extend(self.bounds.map(|b| b.center()[axis]));
            tried.retain(|middle| edges.mirror(axis, *middle));
            tried
        });
        if middles.iter().all(Vec::is_empty) {
            return if close { Hand::Handed } else { Hand::Unknown };
        }
        // Faces take longer to read, and most parts with a hand show it in their edges.
        let Some((faces, faces_close)) = self.pieces(|body| body.faces()) else { return Hand::Unknown };
        let faces = Pieces::new(faces);
        for (axis, tried) in middles.iter_mut().enumerate() {
            tried.retain(|middle| faces.mirror(axis, *middle));
        }
        let found = middles.map(|tried| tried.first().map(|v| (v * 1e9).round() / 1e9 + 0.0));
        match (found.iter().any(Option::is_some), close && faces_close) {
            (true, true) => Hand::Either(found),
            (false, true) => Hand::Handed,
            (_, false) => Hand::Unknown,
        }
    }
}

impl AssemblyDocument {
    /// Whether what root component `component` places has a left and a right hand.
    pub fn component_hand(&mut self, component: crate::path::ComponentId) -> Result<Hand, EditError> {
        self.finish_loading();
        let row = self.table.find(&super::root_path(component)).ok_or(EditError::NoComponent(component))?;
        Ok(self.hand_of(row))
    }

    /// Whether what the occurrence at `row` places has a hand, as its file has it: a copy
    /// places the file, not this occurrence's cuts.
    pub(super) fn hand_of(&mut self, row: OccurrenceIndex) -> Hand {
        let path = self.table.path(row);
        let assembly = self.table.flags(row).has(Flags::ASSEMBLY);
        let named = self.reference(self.table.definition(row)).cloned();
        let key = match &named {
            Some(r) if !assembly => format!("{:?} {:?} {:?}", r.id, r.pinned, r.configuration),
            _ => format!("{path} {:?}", self.revision()),
        };
        if let Some(hand) = self.proofs.hands.get(&key) {
            return *hand;
        }
        let hand = self.placed_at(row).map_or(Hand::Unknown, |placed| placed.hand());
        if self.proofs.hands.len() >= KEPT {
            self.proofs.hands.clear();
        }
        self.proofs.hands.insert(key, hand);
        hand
    }

    fn placed_at(&mut self, row: OccurrenceIndex) -> Result<Placed, EditError> {
        let worlds = self.accepted_worlds().into_owned();
        let back = worlds[row.0 as usize].inverse();
        let mut placed = Placed::default();
        let mut stack = vec![row];
        while let Some(r) = stack.pop() {
            let flags = self.table.flags(r);
            // A mirrored component may be suppressed itself; what is suppressed inside is not there.
            if r != row && (flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED)) {
                continue;
            }
            if flags.has(Flags::ASSEMBLY) {
                stack.extend(self.table.children(r));
                continue;
            }
            let at = if r == row { Placement::IDENTITY } else { back.compose(&worlds[r.0 as usize]) };
            let path = self.table.path(r);
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            match scope.part_file(&path) {
                Ok(source) => {
                    let source = self.rebased_source(&source, &scope.chain(&path));
                    placed.parts.push((self.proof_part(&source).map_err(|r| invalid(r.message))?, at));
                }
                Err(_) => {
                    let mesh = self.store.get(self.table.definition(r)).mesh.clone();
                    placed.meshes.push((mesh.ok_or_else(|| invalid("that component has no shape to mirror"))?, at));
                }
            }
        }
        if placed.parts.is_empty() && placed.meshes.is_empty() {
            return Err(invalid("that component has no shape to mirror"));
        }
        let middle = self.middle_of(row)?;
        placed.bounds = Some(Aabb { min: middle, max: middle });
        Ok(placed)
    }
}
