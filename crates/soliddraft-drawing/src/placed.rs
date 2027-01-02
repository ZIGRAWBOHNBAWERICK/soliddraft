//! A drawing of several placed bodies: an assembly's parts.
//!
//! [`PlacedBodies`] implements [`DrawingGeometry`] for an assembly's placed parts, so an
//! assembly drawing is made, rebuilt and exported by the same code as a part drawing and
//! keeps its refusal rules. A view of the parts is the kernel's one view of their exact
//! solids, where they hide each other ([`soliddraft_kernel_api::Kernel::assembly_view`]).
//! Other drawing queries are asked of each part's geometry in the part's own frame, and
//! the answers are placed in the assembly's frame; a part that refuses refuses the view,
//! named.
//!
//! A part with no exact solid, such as an approximate body, is drawn by its own view, and
//! so are all parts when the kernel cannot view them together; a section cuts each part
//! alone. Where such a part hides another or is hidden, and where the kernel left a line
//! undecided, the visibility is measured against the parts' meshes: certified meshes for
//! an exported view, the screen's meshes for a preview. A view where that measurement
//! decided a curve carries the code [`PART_VISIBILITY`] and is labelled approximate, as a
//! view is whose cuts or visibility the kernel measured.
//!
//! Entities get ids of their own. The parts' history comes back with each tag prefixed
//! by its component, so a name in the drawing says which component an entity is on:
//! `c2/f3` is the operation tagged `f3` in component `c2`.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::drawing::mesh_hlr::{self, MeshOccluder};
use soliddraft_kernel_api::drawing::section::cut_and_cap;
use soliddraft_kernel_api::drawing::{
    Curve3, CurveSource, CutRegion, SectionSpec, SectionView, ViewCurve, ViewCurves, ViewFrame, ViewSpec, sheet_bounds,
};
use soliddraft_kernel_api::{
    Aabb, BodyId, BodyKind, EdgeId, EdgeInfo, EdgePolyline, EntityChanges, FaceAxis, FaceCarrier, FaceId, FaceInfo,
    HistoryRecord, Interrupt, Kernel, KernelError, KernelResult, Mesh, OpTag, Origin, PlacedSolid, TessellationParams,
    Topology, Vec3, VertexId, VertexInfo,
};

use crate::entity::EntityRef;
use crate::geometry::{DrawingGeometry, KernelBody};
use crate::part::{Entity, Namer, Resolution};
use soliddraft_model::sheet_metal::{FlatNames, FlatPattern};

/// The code a view carries when visibility between parts was measured on meshes.
pub const PART_VISIBILITY: &str = "assembly.part-visibility";

/// Bisection steps used to place each change between visible and hidden.
const REFINE_STEPS: u32 = 16;

/// A rigid placement: a unit rotation quaternion and a translation, applied in that
/// order. A point of the part at `p` is at `rotation * p + translation` in the assembly.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rigid {
    /// The rotation as a unit quaternion `[x, y, z, w]`.
    pub rotation: [f64; 4],
    /// The translation in millimetres.
    pub translation: Vec3,
}

impl Rigid {
    /// No movement.
    pub const IDENTITY: Rigid = Rigid { rotation: [0.0, 0.0, 0.0, 1.0], translation: Vec3::ZERO };

    /// Where the rotation takes each axis of the part.
    ///
    /// A stored quaternion is only as long as one to the last digit, and a formula that takes
    /// it for a unit one leaves that digit in every direction: a face seen edge on is then
    /// seen from a hair to one side, which costs a view far more work. So each entry is
    /// divided by the squared length, as the kernel reads the same quaternion, and squares
    /// are taken off each other in pairs. A turn that takes an axis onto an axis then does so
    /// exactly, whatever other turn it was made from.
    fn axes(&self) -> [Vec3; 3] {
        let [x, y, z, w] = self.rotation;
        let n = x * x + y * y + z * z + w * w;
        let along = |a: f64, b: f64, c: f64, d: f64| ((a * a - b * b) + (c * c - d * d)) / n;
        let across = |a: f64, b: f64| 2.0 * (a + b) / n;
        [
            Vec3::new(along(w, y, x, z), across(x * y, w * z), across(x * z, -(w * y))),
            Vec3::new(across(x * y, -(w * z)), along(w, x, y, z), across(y * z, w * x)),
            Vec3::new(across(x * z, w * y), across(y * z, -(w * x)), along(w, x, z, y)),
        ]
    }

    /// A direction turned by the rotation.
    pub fn rotate(&self, v: Vec3) -> Vec3 {
        let [x, y, z] = self.axes();
        x * v.x + y * v.y + z * v.z
    }

    /// A direction turned back into the part's frame.
    pub fn unrotate(&self, v: Vec3) -> Vec3 {
        let [x, y, z] = self.axes();
        Vec3::new(x.dot(v), y.dot(v), z.dot(v))
    }

    /// A point of the part in the assembly.
    pub fn apply(&self, p: Vec3) -> Vec3 {
        self.rotate(p) + self.translation
    }

    /// A point of the assembly in the part's frame.
    pub fn unapply(&self, p: Vec3) -> Vec3 {
        self.unrotate(p - self.translation)
    }

    /// A curve of the part in the assembly. Every kind keeps its kind: a spline's
    /// control points move, which moves the spline exactly.
    pub fn curve(&self, curve: &Curve3) -> Curve3 {
        match curve {
            Curve3::Line { a, b } => Curve3::Line { a: self.apply(*a), b: self.apply(*b) },
            Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => Curve3::Arc {
                center: self.apply(*center),
                normal: self.rotate(*normal),
                x_axis: self.rotate(*x_axis),
                radius: *radius,
                start_deg: *start_deg,
                end_deg: *end_deg,
            },
            Curve3::Circle { center, normal, radius } => {
                Curve3::Circle { center: self.apply(*center), normal: self.rotate(*normal), radius: *radius }
            }
            Curve3::Nurbs { degree, knots, points, weights } => Curve3::Nurbs {
                degree: *degree,
                knots: knots.clone(),
                points: points.iter().map(|p| self.apply(*p)).collect(),
                weights: weights.clone(),
            },
            Curve3::Polyline { points } => Curve3::Polyline { points: points.iter().map(|p| self.apply(*p)).collect() },
        }
    }

    /// A mesh of the part in the assembly.
    pub fn mesh(&self, mut mesh: Mesh) -> Mesh {
        let f = |p: [f32; 3]| Vec3::new(f64::from(p[0]), f64::from(p[1]), f64::from(p[2]));
        let back = |v: Vec3| [v.x as f32, v.y as f32, v.z as f32];
        for p in &mut mesh.positions {
            *p = back(self.apply(f(*p)));
        }
        for n in &mut mesh.normals {
            *n = back(self.rotate(f(*n)));
        }
        mesh
    }
}

/// One part of an assembly as a drawing sees it. A part of several bodies is one of these for each
/// body, all with that part's component, place and namer.
#[derive(Clone)]
pub struct PlacedPart<'k> {
    /// The part's read-only drawing geometry, in its own frame.
    pub geometry: Arc<dyn DrawingGeometry + 'k>,
    /// Where the assembly places it.
    pub placement: Rigid,
    /// The component's occurrence path, such as `c2` or `c4/c1`: another part's is another. Names of the part's entities start with it.
    pub component: String,
    /// The name the interface shows, such as "Bracket<1>". Refusals name the part with it.
    pub label: String,
    /// The part document's own names for its entities, in its own frame, when it has them.
    pub namer: Option<Arc<dyn Namer + Send + Sync + 'k>>,
}

impl<'k> PlacedPart<'k> {
    /// A placed part backed by any read-only [`DrawingGeometry`].
    pub fn new(
        geometry: Arc<dyn DrawingGeometry + 'k>,
        placement: Rigid,
        component: impl Into<String>,
        label: impl Into<String>,
    ) -> PlacedPart<'k> {
        PlacedPart { geometry, placement, component: component.into(), label: label.into(), namer: None }
    }

    /// The part with its own persistent names, which keep a note on its edge or face while
    /// the part changes.
    #[must_use]
    pub fn named_by(mut self, namer: Arc<dyn Namer + Send + Sync + 'k>) -> PlacedPart<'k> {
        self.namer = Some(namer);
        self
    }

    /// A placed part backed by a body in a kernel session.
    pub fn from_kernel(
        kernel: &'k dyn Kernel,
        body: BodyId,
        placement: Rigid,
        component: impl Into<String>,
        label: impl Into<String>,
    ) -> PlacedPart<'k> {
        PlacedPart::new(Arc::new(KernelBody::new(kernel, body)), placement, component, label)
    }
}

/// The views of the parts already worked out, so that one drawing operation works out
/// each view once, and the parts a view could not finish. Clones share both.
#[derive(Clone, Default)]
pub struct ViewCache(Arc<Mutex<Cached>>);

#[derive(Default)]
struct Cached {
    views: Vec<(Vec<Rigid>, ViewSpec, ViewCurves)>,
    incomplete: BTreeSet<String>,
}

impl ViewCache {
    fn lock(&self) -> MutexGuard<'_, Cached> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The names of the parts whose lines a view could not all work out.
    pub fn incomplete(&self) -> Vec<String> {
        self.lock().incomplete.iter().cloned().collect()
    }
}

/// The parts of one view that the kernel viewed together, and what it showed of each.
struct Together {
    /// For each part, whether it was one of them, so the others' lines are already hidden
    /// where it hides them.
    member: Vec<bool>,
    /// For each part, its curves in the assembly's frame, sourced by the part's own ids.
    /// `None` for a part left to a view of its own.
    curves: Vec<Option<Vec<ViewCurve>>>,
    approximate: Vec<String>,
}

/// An assembly's parts as a read-only [`DrawingGeometry`]. See the module documentation.
pub struct PlacedBodies<'k> {
    views: ViewCache,
    parts: Vec<PlacedPart<'k>>,
    faces: Vec<(usize, FaceId)>,
    /// The box of each of `faces` in its part's own frame.
    face_boxes: Vec<Aabb>,
    edges: Vec<(usize, EdgeId)>,
    face_ids: Vec<HashMap<FaceId, FaceId>>,
    edge_ids: Vec<HashMap<EdgeId, EdgeId>>,
    /// Each part's box in the assembly's frame.
    boxes: Vec<Aabb>,
    topology: Topology,
    history: Vec<HistoryRecord>,
}

impl<'k> PlacedBodies<'k> {
    /// The parts as one drawing geometry, reading each part's topology and history once.
    /// A part whose body is not a solid is refused by name, as is an assembly with no part.
    pub fn new(parts: Vec<PlacedPart<'k>>) -> KernelResult<PlacedBodies<'k>> {
        PlacedBodies::of(parts, false)
    }

    /// [`Self::new`], taking surface bodies too where `surfaces`: a part's own drawing shows
    /// whatever the part has.
    fn of(parts: Vec<PlacedPart<'k>>, surfaces: bool) -> KernelResult<PlacedBodies<'k>> {
        if parts.is_empty() {
            return Err(KernelError::InvalidInput("the assembly places no part to draw".into()));
        }
        let mut out = PlacedBodies {
            views: ViewCache::default(),
            parts: Vec::new(),
            faces: Vec::new(),
            face_boxes: Vec::new(),
            edges: Vec::new(),
            face_ids: Vec::new(),
            edge_ids: Vec::new(),
            boxes: Vec::new(),
            topology: Topology {
                kind: BodyKind::Solid,
                faces: Vec::new(),
                edges: Vec::new(),
                vertex_count: 0,
                vertices: Vec::new(),
                bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
                display_chord_height: None,
                index: Default::default(),
            },
            history: Vec::new(),
        };
        let mut all: Option<Aabb> = None;
        let mut next_vertex = 0u64;
        for (i, part) in parts.iter().enumerate() {
            let topology = part.geometry.topology().map_err(|e| named(&part.label, e))?;
            if topology.kind != BodyKind::Solid && !surfaces {
                return Err(KernelError::Unsupported(format!("{} is not a solid, so it cannot be drawn", part.label)));
            }
            let history = part.geometry.history().map_err(|e| named(&part.label, e))?;
            let mut faces = HashMap::new();
            for f in &topology.faces {
                out.faces.push((i, f.id));
                out.face_boxes.push(f.bbox);
                faces.insert(f.id, FaceId::from_raw(out.faces.len() as u64));
            }
            let mut edges = HashMap::new();
            for e in &topology.edges {
                out.edges.push((i, e.id));
                edges.insert(e.id, EdgeId::from_raw(out.edges.len() as u64));
            }
            let mut vertices = HashMap::new();
            for v in &topology.vertices {
                next_vertex += 1;
                vertices.insert(v.id, VertexId::from_raw(next_vertex));
            }
            let at = &part.placement;
            let prefix = |tag: &OpTag| OpTag(format!("{}/{}", part.component, tag.0));
            let origin = |o: &Origin| Origin { tag: prefix(&o.tag), role: o.role.clone() };
            for f in &topology.faces {
                out.topology.faces.push(FaceInfo {
                    id: faces[&f.id],
                    surface: f.surface,
                    accuracy: f.accuracy,
                    area: f.area,
                    centroid: at.apply(f.centroid),
                    bbox: place_box(at, &f.bbox),
                    edges: f.edges.iter().filter_map(|e| edges.get(e).copied()).collect(),
                    normal: f.normal.map(|n| at.rotate(n)),
                    origins: f.origins.iter().map(origin).collect(),
                });
            }
            for e in &topology.edges {
                out.topology.edges.push(EdgeInfo {
                    id: edges[&e.id],
                    curve: e.curve,
                    length: e.length,
                    midpoint: at.apply(e.midpoint),
                    bbox: place_box(at, &e.bbox),
                    faces: e.faces.iter().filter_map(|f| faces.get(f).copied()).collect(),
                    construction_origins: e.construction_origins.as_ref().map(|[a, b]| [origin(a), origin(b)]),
                    vertices: e.vertices.iter().filter_map(|v| vertices.get(v).copied()).collect(),
                });
            }
            for v in &topology.vertices {
                out.topology.vertices.push(VertexInfo {
                    id: vertices[&v.id],
                    position: at.apply(v.position),
                    edges: v.edges.iter().filter_map(|e| edges.get(e).copied()).collect(),
                });
            }
            for r in &history {
                let faces_made = r.faces.generated().filter_map(|f| faces.get(&f).copied()).collect();
                let edges_made = r.edges.generated().filter_map(|e| edges.get(&e).copied()).collect();
                out.history.push(HistoryRecord {
                    seq: r.seq,
                    tag: prefix(&r.tag),
                    op: r.op,
                    faces: EntityChanges { created: faces_made, ..Default::default() },
                    edges: EntityChanges { created: edges_made, ..Default::default() },
                    vertices: EntityChanges::default(),
                    face_roles: Vec::new(),
                });
            }
            let placed = place_box(at, &topology.bbox);
            all = Some(match all {
                None => placed,
                Some(b) => Aabb { min: min3(b.min, placed.min), max: max3(b.max, placed.max) },
            });
            out.boxes.push(placed);
            out.topology.display_chord_height = match (out.topology.display_chord_height, topology.display_chord_height)
            {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            out.face_ids.push(faces);
            out.edge_ids.push(edges);
        }
        out.topology.vertex_count = out.topology.vertices.len();
        out.topology.bbox = all.expect("at least one part");
        out.parts = parts;
        Ok(out)
    }

    /// Keeps the views in `views`, shared with other geometry of the same parts.
    pub fn cached_in(mut self, views: ViewCache) -> PlacedBodies<'k> {
        self.views = views;
        self
    }

    /// The parts, in order.
    pub fn parts(&self) -> &[PlacedPart<'k>] {
        &self.parts
    }

    /// The part a face of this assembly geometry is on, and its id in that part.
    pub fn face_of(&self, face: FaceId) -> Option<(usize, FaceId)> {
        self.faces.get((face.raw() as usize).checked_sub(1)?).copied()
    }

    /// The part an edge of this assembly geometry is on, and its id in that part.
    pub fn edge_of(&self, edge: EdgeId) -> Option<(usize, EdgeId)> {
        self.edges.get((edge.raw() as usize).checked_sub(1)?).copied()
    }

    /// Which of `parts` are the bodies of `component`.
    fn bodies_of(&self, component: &str) -> Vec<usize> {
        (0..self.parts.len()).filter(|&i| self.parts[i].component == component).collect()
    }

    fn source(&self, i: usize, source: CurveSource) -> CurveSource {
        let face = |f: FaceId| self.face_ids[i].get(&f).copied();
        match source {
            CurveSource::Edge(e) => self.edge_ids[i].get(&e).map_or(CurveSource::Unknown, |e| CurveSource::Edge(*e)),
            CurveSource::Silhouette(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Silhouette),
            CurveSource::Seam(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Seam),
            CurveSource::Section(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Section),
            CurveSource::Unknown => CurveSource::Unknown,
        }
    }

    /// A name part `i` gives, as the assembly carries it: the feature behind the occurrence
    /// path and the point where the part stands. The persistent name stays the part's.
    fn placed_ref(&self, i: usize, mut r: EntityRef) -> EntityRef {
        r.feature = format!("{}/{}", self.parts[i].component, r.feature);
        r.fingerprint.point = self.parts[i].placement.apply(r.fingerprint.point);
        r
    }

    fn place(&self, i: usize, mut c: ViewCurve) -> ViewCurve {
        c.curve = self.parts[i].placement.curve(&c.curve);
        c.source = self.source(i, c.source);
        c
    }

    /// The view seen from the part's own frame.
    fn local_spec(&self, i: usize, spec: &ViewSpec) -> ViewSpec {
        let at = &self.parts[i].placement;
        ViewSpec { direction: at.unrotate(spec.direction), up: at.unrotate(spec.up), ..*spec }
    }

    /// A part's mesh in the assembly's frame, with the accuracy it was asked for.
    fn occluder_mesh(&self, i: usize, spec: &ViewSpec) -> KernelResult<(Mesh, f64)> {
        let part = &self.parts[i];
        let size = self.boxes[i].diagonal().max(1.0);
        let chord = if spec.tolerance > 0.0 { spec.tolerance } else { 2e-5 * size };
        let angle = if spec.preview { TessellationParams::default().surface_angle_deg } else { 2.0 };
        let params = TessellationParams {
            chord_height: chord,
            curve_angle_deg: angle,
            surface_angle_deg: angle,
            ..Default::default()
        };
        let mesh = part.geometry.occlusion_mesh(&params, spec.preview).map_err(|e| named(&part.label, e))?;
        Ok((part.placement.mesh(mesh), chord))
    }

    /// The nearest and farthest depth of each part towards the eye.
    fn depths(&self, frame: &ViewFrame) -> Vec<(f64, f64)> {
        self.boxes
            .iter()
            .map(|b| {
                let ds = corners(b).map(|c| frame.depth(c));
                (ds.iter().copied().fold(f64::INFINITY, f64::min), ds.iter().copied().fold(f64::NEG_INFINITY, f64::max))
            })
            .collect()
    }

    /// Splits each part's visible curves where another part hides them, and a curve the
    /// kernel left undecided where any part does, its own included: drawn as visible it
    /// would show the part see-through. `limit` is the
    /// depth of a section's cutting plane: nothing nearer the eye than it hides anything.
    /// Parts marked in `gone` hide nothing. `known(j, i)` says part `i`'s curves already
    /// account for part `j`. Returns the curves and whether a mesh decided any, which the
    /// caller marks with [`PART_VISIBILITY`]. That mark is all a mesh adds: the meshes are
    /// those `spec` asks for, and a part that is not exact has no finer truth than its mesh,
    /// so whether the view is the drawing's own or a preview is for the parts' views to say.
    fn occlude(
        &self,
        frame: &ViewFrame,
        spec: &ViewSpec,
        curves: Vec<Vec<ViewCurve>>,
        limit: Option<f64>,
        gone: &[bool],
        known: impl Fn(usize, usize) -> bool,
    ) -> KernelResult<(Vec<ViewCurve>, bool)> {
        let n = self.parts.len();
        let boxes: Vec<Option<[f64; 4]>> =
            curves.iter().map(|c| (!c.is_empty()).then(|| sheet_bounds(c, frame))).collect();
        let span = boxes.iter().flatten().fold(0.0f64, |s, b| s.max(b[2] - b[0]).max(b[3] - b[1])).max(1e-6);
        let margin = 1e-6 * span.max(1.0);
        let depths = self.depths(frame);
        let overlaps = |a: &[f64; 4], b: &[f64; 4]| {
            a[0] <= b[2] + margin && b[0] <= a[2] + margin && a[1] <= b[3] + margin && b[1] <= a[3] + margin
        };
        let covers = |j: usize, i: usize| {
            if j == i || gone[j] {
                return false;
            }
            let (Some(a), Some(b)) = (&boxes[i], &boxes[j]) else { return false };
            let front = limit.map_or(depths[j].1, |l| depths[j].1.min(l));
            overlaps(a, b) && front > depths[i].0
        };
        let undecided: Vec<bool> = curves.iter().map(|c| c.iter().any(|c| c.uncertain)).collect();
        let mut occluders: HashMap<usize, MeshOccluder> = HashMap::new();
        // What a part with undecided curves hides of itself: closed where a section cuts it,
        // since the cut face hides what lies behind it.
        let mut own: HashMap<usize, MeshOccluder> = HashMap::new();
        for j in 0..n {
            let others = (0..n).any(|i| covers(j, i) && (undecided[i] || !known(j, i)));
            if !others && !undecided[j] {
                continue;
            }
            let (mesh, chord) = self.occluder_mesh(j, spec)?;
            if undecided[j] {
                let cut = limit
                    .filter(|l| depths[j].1 > *l)
                    .map(|l| cut_and_cap(&mesh, frame.direction * l, frame.direction, self.boxes[j].diagonal()));
                own.insert(j, MeshOccluder::new(cut.transpose()?.as_ref().unwrap_or(&mesh), frame, chord));
            }
            if others {
                occluders.insert(j, MeshOccluder::new(&mesh, frame, chord));
            }
        }
        let step = (span / 400.0).max(spec.tolerance);
        let mut measured = false;
        let mut out = Vec::new();
        for (i, part_curves) in curves.into_iter().enumerate() {
            // Each with the depth nothing nearer the eye than hides: the cut has done that to
            // the part's own.
            let front = |undecided: bool| -> Vec<(&MeshOccluder, Option<f64>)> {
                let others = (0..n).filter(|&j| covers(j, i) && (undecided || !known(j, i)));
                let others = others.map(|j| (&occluders[&j], limit));
                others.chain(own.get(&i).filter(|_| undecided).map(|own| (own, None))).collect()
            };
            let (settled, open) = (front(false), if undecided[i] { front(true) } else { Vec::new() });
            for curve in part_curves {
                let front = if curve.uncertain { &open } else { &settled };
                if !curve.visible || front.is_empty() {
                    out.push(curve);
                    continue;
                }
                measured = true;
                let hidden = |t: f64| {
                    let p = curve.curve.point_at(t);
                    front.iter().any(|(o, limit)| o.hides(frame, p, *limit))
                };
                let samples = ((curve.curve.length() / step).ceil() as usize).clamp(1, 20_000);
                let mut cuts = vec![0.0];
                let mut states = vec![hidden(0.0)];
                let mut t_prev = 0.0;
                for k in 1..=samples {
                    let t = k as f64 / samples as f64;
                    let h = hidden(t);
                    if h != *states.last().expect("a first state") {
                        let (mut lo, mut hi) = (t_prev, t);
                        for _ in 0..REFINE_STEPS {
                            let mid = 0.5 * (lo + hi);
                            if hidden(mid) == h {
                                hi = mid;
                            } else {
                                lo = mid;
                            }
                        }
                        cuts.push(0.5 * (lo + hi));
                        states.push(h);
                    }
                    t_prev = t;
                }
                cuts.push(1.0);
                if states.len() == 1 {
                    out.push(ViewCurve { visible: !states[0], uncertain: false, approximate: true, ..curve });
                    continue;
                }
                for (k, h) in states.iter().enumerate() {
                    let (t0, t1) = (cuts[k], cuts[k + 1]);
                    if t1 <= t0 {
                        continue;
                    }
                    out.push(ViewCurve {
                        curve: curve.curve.between(t0, t1),
                        source: curve.source,
                        visible: !h,
                        uncertain: false,
                        smooth: curve.smooth,
                        approximate: true,
                    });
                }
            }
        }
        Ok((out, measured))
    }

    /// The kernel's one view of the parts that have an exact solid. `None` when there is
    /// no such part or the kernel cannot view them together: each part then has a view of
    /// its own. A cancel is an error.
    fn together(&self, spec: &ViewSpec) -> KernelResult<Option<Together>> {
        let n = self.parts.len();
        let (mut kernel, mut solids, mut members) = (None, Vec::new(), Vec::new());
        for (i, part) in self.parts.iter().enumerate() {
            let Some((of, solid)) = part.geometry.view_solid().map_err(|e| named(&part.label, e))? else { continue };
            kernel.get_or_insert(of);
            let at = part.placement;
            let translation = [at.translation.x, at.translation.y, at.translation.z];
            solids.push(PlacedSolid { solid, translation, rotation: at.rotation });
            members.push(i);
        }
        let Some(kernel) = kernel else { return Ok(None) };
        let view = match kernel.assembly_view(&solids, spec) {
            Ok(view) => view,
            Err(e) if Interrupt::current().is_some_and(|i| i.stopped()) => return Err(e),
            Err(_) => return Ok(None),
        };
        let mut out = Together { member: vec![false; n], curves: vec![None; n], approximate: view.approximate };
        for (i, instance) in members.into_iter().zip(view.instances) {
            out.member[i] = true;
            out.curves[i] = instance.curves;
        }
        Ok(Some(out))
    }

    /// Works out the views `specs` ask for side by side, where there are threads, so that each
    /// is there when it is next asked for. One that fails says so then. A cancel of the
    /// drawing reaches them all.
    pub(crate) fn work_out(&self, specs: &[ViewSpec]) {
        let mut wanted: Vec<&ViewSpec> = Vec::new();
        for spec in specs {
            if !wanted.contains(&spec) {
                wanted.push(spec);
            }
        }
        if wanted.len() < 2 || cfg!(target_arch = "wasm32") {
            return;
        }
        let interrupt = Interrupt::current();
        std::thread::scope(|scope| {
            for spec in wanted {
                let interrupt = interrupt.clone();
                scope.spawn(move || match interrupt {
                    Some(interrupt) => drop(interrupt.run(|| self.view(spec))),
                    None => drop(self.view(spec)),
                });
            }
        });
    }

    fn view(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        let frame =
            spec.frame().ok_or_else(|| KernelError::InvalidInput("view direction is zero or parallel to up".into()))?;
        let placements: Vec<Rigid> = self.parts.iter().map(|p| p.placement).collect();
        let kept =
            self.views.lock().views.iter().find(|(at, s, _)| s == spec && *at == placements).map(|v| v.2.clone());
        if let Some(view) = kept {
            return Ok(view);
        }
        let n = self.parts.len();
        let together = if spec.preview { None } else { self.together(spec)? };
        let (member, mut exact, mut codes) = match together {
            Some(t) => (t.member, t.curves, t.approximate),
            None => (vec![false; n], vec![None; n], Vec::new()),
        };
        let mut incomplete = Vec::new();
        let drawn: Vec<bool> = exact.iter().map(Option::is_some).collect();
        let mut curves = Vec::with_capacity(n);
        let (mut unproved, mut catallax) = (false, true);
        for (i, part) in self.parts.iter().enumerate() {
            // The kernel's view is in the assembly's frame already; a part's own is not.
            if let Some(exact) = exact[i].take() {
                curves.push(exact.into_iter().map(|c| ViewCurve { source: self.source(i, c.source), ..c }).collect());
                continue;
            }
            let view = part.geometry.view_curves(&self.local_spec(i, spec)).map_err(|e| named(&part.label, e))?;
            unproved |= view.unproved;
            catallax &= view.catallax;
            merge_codes(&mut codes, view.approximate);
            // Lines this view left undecided are settled on meshes below. The part is named,
            // and marked approximate as the note about it says.
            let short = view.curves.iter().any(|c| c.uncertain);
            if short {
                incomplete.push(i);
            }
            let placed = view.curves.into_iter().map(|c| self.place(i, c));
            curves.push(placed.map(|c| ViewCurve { approximate: c.approximate || short, ..c }).collect());
        }
        let gone = vec![false; n];
        let known = |j: usize, i: usize| drawn[i] && member[j];
        let (curves, measured) = self.occlude(&frame, spec, curves, None, &gone, known)?;
        if measured {
            merge_codes(&mut codes, vec![PART_VISIBILITY.to_owned()]);
        }
        let view = ViewCurves { unproved, catallax, approximate: codes, ..ViewCurves::new(curves, &frame) };
        let mut cached = self.views.lock();
        cached.incomplete.extend(incomplete.into_iter().map(|i| self.parts[i].label.clone()));
        cached.views.push((placements, *spec, view.clone()));
        Ok(view)
    }

    fn section(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        let frame = spec
            .view
            .frame()
            .ok_or_else(|| KernelError::InvalidInput("view direction is zero or parallel to up".into()))?;
        let cut = frame.depth(spec.origin);
        let depths = self.depths(&frame);
        let mut curves = Vec::with_capacity(self.parts.len());
        let mut regions = Vec::new();
        let mut gone = vec![false; self.parts.len()];
        let (mut unproved, mut catallax, mut codes) = (false, true, Vec::new());
        for (i, part) in self.parts.iter().enumerate() {
            let local = self.local_spec(i, &spec.view);
            let (near, far) = depths[i];
            if near >= cut {
                // The whole part is on the eye's side of the plane: the cut removes it.
                gone[i] = true;
                curves.push(Vec::new());
                continue;
            }
            let view = if far <= cut {
                part.geometry.view_curves(&local)
            } else {
                let section = SectionSpec {
                    view: local,
                    origin: part.placement.unapply(spec.origin),
                    along: spec.along.map(|point| part.placement.unapply(point)),
                };
                part.geometry.section_view(&section).map(|s| {
                    regions.extend(s.regions.into_iter().map(|r| CutRegion {
                        outer: r.outer.into_iter().map(|c| self.place(i, c)).collect(),
                        holes: r.holes.into_iter().map(|h| h.into_iter().map(|c| self.place(i, c)).collect()).collect(),
                    }));
                    s.curves
                })
            }
            .map_err(|e| named(&part.label, e))?;
            unproved |= view.unproved;
            catallax &= view.catallax;
            merge_codes(&mut codes, view.approximate);
            if view.curves.iter().any(|c| c.uncertain) {
                self.views.lock().incomplete.insert(part.label.clone());
            }
            curves.push(view.curves.into_iter().map(|c| self.place(i, c)).collect());
        }
        if gone.iter().all(|g| *g) {
            return Err(KernelError::InvalidInput("the cutting plane leaves no part behind it".into()));
        }
        let (curves, measured) = self.occlude(&frame, &spec.view, curves, Some(cut), &gone, |_, _| false)?;
        if measured {
            merge_codes(&mut codes, vec![PART_VISIBILITY.to_owned()]);
        }
        Ok(SectionView {
            curves: ViewCurves { unproved, catallax, approximate: codes, ..ViewCurves::new(curves, &frame) },
            regions,
        })
    }

    fn placed_polylines(&self, polylines: Vec<Vec<EdgePolyline>>) -> Vec<EdgePolyline> {
        let mut out = Vec::new();
        for (i, lines) in polylines.into_iter().enumerate() {
            let at = &self.parts[i].placement;
            for p in lines {
                if let Some(edge) = self.edge_ids[i].get(&p.edge) {
                    out.push(EdgePolyline { edge: *edge, points: p.points.into_iter().map(|q| at.apply(q)).collect() });
                }
            }
        }
        out
    }

    fn each<T>(&self, f: impl Fn(&PlacedPart<'k>) -> KernelResult<T>) -> KernelResult<Vec<T>> {
        self.parts.iter().map(|p| f(p).map_err(|e| named(&p.label, e))).collect()
    }

    fn meshes(&self, f: impl Fn(&PlacedPart<'k>) -> KernelResult<Mesh>) -> KernelResult<Mesh> {
        let mut out = Mesh::default();
        for (i, part) in self.parts.iter().enumerate() {
            let mesh = part.placement.mesh(f(part).map_err(|e| named(&part.label, e))?);
            let base = out.positions.len() as u32;
            out.positions.extend(mesh.positions);
            out.normals.extend(mesh.normals);
            out.indices.extend(mesh.indices.iter().map(|k| k + base));
            out.triangle_faces
                .extend(mesh.triangle_faces.iter().map(|f| self.face_ids[i].get(f).copied().unwrap_or(*f)));
            out.unproved |= mesh.unproved;
            for c in mesh.unavailable_controls {
                if !out.unavailable_controls.contains(&c) {
                    out.unavailable_controls.push(c);
                }
            }
        }
        Ok(out)
    }
}

/// The topology of several bodies of one kernel as one body's. Their ids are the kernel's own,
/// which no two bodies share.
pub fn merged_topology(kernel: &dyn Kernel, bodies: &[BodyId]) -> KernelResult<Topology> {
    let mut all = kernel
        .topology(*bodies.first().ok_or_else(|| KernelError::InvalidInput("the part has no body to draw".into()))?)?;
    for &body in &bodies[1..] {
        let one = kernel.topology(body)?;
        all.faces.extend(one.faces);
        all.edges.extend(one.edges);
        all.vertices.extend(one.vertices);
        all.bbox = Aabb { min: min3(all.bbox.min, one.bbox.min), max: max3(all.bbox.max, one.bbox.max) };
        all.display_chord_height = match (all.display_chord_height, one.display_chord_height) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
    all.vertex_count = all.vertices.len();
    // What the first body's places were worked out for says nothing of the others.
    all.index = Default::default();
    Ok(all)
}

/// A surface body of a part, which has no view of its own: its lines are found on its mesh.
struct Surface<'k>(KernelBody<'k>);

impl DrawingGeometry for Surface<'_> {
    fn topology(&self) -> KernelResult<Topology> {
        self.0.topology()
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        self.0.history()
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        self.0.face_carriers()
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        self.0.edge_drawing(edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.0.rendering_edges(params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        let mut view = mesh_hlr::surface_view_curves(self.0.kernel, self.0.body, spec)?;
        view.curves.iter_mut().for_each(|curve| curve.approximate = true);
        // Line work of the kernel's own mesh, so a drawing keeps and exports it: a surface
        // that is not exact has no finer truth than its mesh, as what the meshes decide
        // between parts. Only the screen's preview stays a preview.
        view.catallax = true;
        view.unproved = spec.preview;
        Ok(view)
    }

    /// A section cuts material, and a surface has none: one the plane crosses is left out.
    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        let frame = spec
            .view
            .frame()
            .ok_or_else(|| KernelError::InvalidInput("view direction is zero or parallel to up".into()))?;
        let curves = ViewCurves { catallax: true, ..ViewCurves::new(Vec::new(), &frame) };
        Ok(SectionView { curves, regions: Vec::new() })
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        self.0.occlusion_mesh(params, preview)
    }
}

/// The several bodies of one part as one geometry, in the part's own frame and under the
/// kernel's own ids, so the part's names find their faces and edges. Each body hides the
/// lines of the others, as the parts of an assembly do.
pub struct PartBodies<'k> {
    kernel: &'k dyn Kernel,
    /// Each with the name a refusal calls it.
    bodies: Vec<(BodyId, String)>,
    /// The bodies placed where they are, made when a view is first asked for.
    placed: OnceLock<KernelResult<PlacedBodies<'k>>>,
}

impl<'k> PartBodies<'k> {
    /// `bodies` of `kernel`, each with the name a refusal calls it.
    pub fn new(kernel: &'k dyn Kernel, bodies: Vec<(BodyId, String)>) -> PartBodies<'k> {
        PartBodies { kernel, bodies, placed: OnceLock::new() }
    }

    fn placed(&self) -> KernelResult<&PlacedBodies<'k>> {
        let placed = self.placed.get_or_init(|| {
            let parts = self.bodies.iter().map(|(body, name)| {
                let read = KernelBody::new(self.kernel, *body);
                let geometry: Arc<dyn DrawingGeometry + 'k> = match self.kernel.body_kind(*body) {
                    Ok(BodyKind::Sheet) => Arc::new(Surface(read)),
                    _ => Arc::new(read),
                };
                PlacedPart::new(geometry, Rigid::IDENTITY, "", name.clone())
            });
            PlacedBodies::of(parts.collect(), true)
        });
        placed.as_ref().map_err(Clone::clone)
    }

    fn concat<T>(&self, of: impl Fn(BodyId) -> KernelResult<Vec<T>>) -> KernelResult<Vec<T>> {
        let mut all = Vec::new();
        for (body, _) in &self.bodies {
            all.extend(of(*body)?);
        }
        Ok(all)
    }
}

/// A view's curves, sourced by the bodies' own ids in place of the placed ones.
fn own_sources(placed: &PlacedBodies<'_>, curves: &mut [ViewCurve]) {
    for curve in curves {
        let face = |f| placed.face_of(f).map(|(_, own)| own);
        curve.source = match curve.source {
            CurveSource::Edge(e) => placed.edge_of(e).map_or(CurveSource::Unknown, |(_, own)| CurveSource::Edge(own)),
            CurveSource::Silhouette(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Silhouette),
            CurveSource::Seam(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Seam),
            CurveSource::Section(f) => face(f).map_or(CurveSource::Unknown, CurveSource::Section),
            CurveSource::Unknown => CurveSource::Unknown,
        };
    }
}

impl DrawingGeometry for PartBodies<'_> {
    fn topology(&self) -> KernelResult<Topology> {
        let bodies: Vec<BodyId> = self.bodies.iter().map(|(body, _)| *body).collect();
        merged_topology(self.kernel, &bodies)
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        self.concat(|body| self.kernel.history(body))
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        self.concat(|body| self.kernel.face_carriers(body))
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        for (body, _) in &self.bodies {
            if self.kernel.topology(*body)?.edge(edge).is_some() {
                return self.kernel.edge_drawing(*body, edge);
            }
        }
        Err(KernelError::InvalidInput("no body of the part has this edge".into()))
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.concat(|body| self.kernel.rendering_edges(body, params))
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        let placed = self.placed()?;
        let mut view = placed.view(spec)?;
        own_sources(placed, &mut view.curves);
        Ok(view)
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        let placed = self.placed()?;
        let mut section = placed.section(spec)?;
        own_sources(placed, &mut section.curves.curves);
        for region in &mut section.regions {
            own_sources(placed, &mut region.outer);
            region.holes.iter_mut().for_each(|hole| own_sources(placed, hole));
        }
        Ok(section)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        let mut all = Mesh::default();
        for (body, _) in &self.bodies {
            let mesh = KernelBody::new(self.kernel, *body).occlusion_mesh(params, preview)?;
            let base = all.positions.len() as u32;
            all.positions.extend(mesh.positions);
            all.normals.extend(mesh.normals);
            all.indices.extend(mesh.indices.into_iter().map(|i| i + base));
            all.triangle_faces.extend(mesh.triangle_faces);
            all.unproved |= mesh.unproved;
            all.unavailable_controls.extend(mesh.unavailable_controls);
        }
        Ok(all)
    }
}

/// The component a name in an assembly drawing starts with: `c2` for `c2/f3`.
pub fn component_of(tag: &str) -> Option<&str> {
    tag.rsplit_once('/').map(|(component, _)| component)
}

/// A part's refusal with the part's name in front, so a refused view says which part
/// refused it.
fn named(label: &str, e: KernelError) -> KernelError {
    match e {
        KernelError::QueryFailed { query, code, message } => {
            KernelError::QueryFailed { query, code, message: format!("{label}: {message}") }
        }
        KernelError::Unsupported(m) => KernelError::Unsupported(format!("{label}: {m}")),
        KernelError::InvalidInput(m) => KernelError::InvalidInput(format!("{label}: {m}")),
        other => other,
    }
}

fn merge_codes(codes: &mut Vec<String>, more: Vec<String>) {
    for c in more {
        if !codes.contains(&c) {
            codes.push(c);
        }
    }
}

fn min3(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z))
}

fn max3(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z))
}

fn corners(b: &Aabb) -> [Vec3; 8] {
    let (l, h) = (b.min, b.max);
    [
        Vec3::new(l.x, l.y, l.z),
        Vec3::new(h.x, l.y, l.z),
        Vec3::new(l.x, h.y, l.z),
        Vec3::new(h.x, h.y, l.z),
        Vec3::new(l.x, l.y, h.z),
        Vec3::new(h.x, l.y, h.z),
        Vec3::new(l.x, h.y, h.z),
        Vec3::new(h.x, h.y, h.z),
    ]
}

/// The box around a placed box.
fn place_box(at: &Rigid, b: &Aabb) -> Aabb {
    let placed = corners(b).map(|c| at.apply(c));
    let mut out = Aabb { min: placed[0], max: placed[0] };
    for p in placed {
        out.min = min3(out.min, p);
        out.max = max3(out.max, p);
    }
    out
}

/// Each part's own persistent names. An entity of a part that gives none is named by the
/// drawing from its place.
impl Namer for PlacedBodies<'_> {
    fn edge_ref(&self, edge: EdgeId) -> Option<EntityRef> {
        let (i, own) = self.edge_of(edge)?;
        Some(self.placed_ref(i, self.parts[i].namer.as_deref()?.edge_ref(own)?))
    }

    fn face_ref(&self, face: FaceId) -> Option<EntityRef> {
        let (i, own) = self.face_of(face)?;
        Some(self.placed_ref(i, self.parts[i].namer.as_deref()?.face_ref(own)?))
    }

    fn flat_pattern(&self, component: &str) -> Option<Result<(FlatPattern, FlatNames), String>> {
        let bodies = self.bodies_of(component);
        let Some(&i) = bodies.first() else {
            return Some(Err("The sheet metal part is no longer in the assembly.".to_owned()));
        };
        let found = self.parts[i].namer.as_deref()?.flat_pattern("")?;
        // The pattern is the part's own, in its plane; only its names are the assembly's.
        Some(found.map(|(pattern, names)| {
            let edges = |lines: Vec<Vec<EdgeId>>| -> Vec<Vec<EdgeId>> {
                let placed = |own: &EdgeId| bodies.iter().find_map(|&i| self.edge_ids[i].get(own).copied());
                lines.into_iter().map(|line| line.iter().filter_map(placed).collect()).collect()
            };
            let placed = |own: &FaceId| bodies.iter().find_map(|&i| self.face_ids[i].get(own).copied());
            let faces = |bend: Vec<FaceId>| bend.iter().filter_map(placed).collect();
            let names = FlatNames {
                outline: edges(names.outline),
                holes: names.holes.into_iter().map(edges).collect(),
                bends: names.bends.into_iter().map(faces).collect(),
            };
            (pattern, names)
        }))
    }

    fn resolve(&self, r: &EntityRef) -> Option<Resolution> {
        let (component, feature) = r.feature.rsplit_once('/')?;
        let bodies = self.bodies_of(component);
        let own = EntityRef { feature: feature.to_owned(), ..r.clone() };
        // The part's names reach all its bodies; the entity is on one of them.
        Some(match self.parts[*bodies.first()?].namer.as_deref()?.resolve(&own)? {
            Resolution::Found(Entity::Edge(e)) => {
                Resolution::Found(Entity::Edge(*bodies.iter().find_map(|&i| self.edge_ids[i].get(&e))?))
            }
            Resolution::Found(Entity::Face(f)) => {
                Resolution::Found(Entity::Face(*bodies.iter().find_map(|&i| self.face_ids[i].get(&f))?))
            }
            lost => lost,
        })
    }
}

impl DrawingGeometry for PlacedBodies<'_> {
    fn topology(&self) -> KernelResult<Topology> {
        Ok(self.topology.clone())
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        Ok(self.history.clone())
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        let mut out = Vec::new();
        for (i, carriers) in self.each(|p| p.geometry.face_carriers())?.into_iter().enumerate() {
            let part = &self.parts[i];
            let at = &part.placement;
            for c in carriers {
                let Some(id) = self.face_ids[i].get(&c.id) else { continue };
                out.push(FaceCarrier {
                    id: *id,
                    surface: c.surface,
                    normal: c.normal.map(|n| at.rotate(n)),
                    on_plane: c.on_plane.map(|p| at.apply(p)),
                    axis: c.axis.map(|a| FaceAxis {
                        point: at.apply(a.point),
                        direction: at.rotate(a.direction),
                        radius: a.radius,
                    }),
                    origins: c
                        .origins
                        .iter()
                        .map(|o| Origin { tag: OpTag(format!("{}/{}", part.component, o.tag.0)), role: o.role.clone() })
                        .collect(),
                });
            }
        }
        Ok(out)
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        let (i, real) = self.edge_of(edge).ok_or(KernelError::UnknownEdge { body: BodyId::from_raw(0), edge })?;
        let part = &self.parts[i];
        let drawn = part.geometry.edge_drawing(real).map_err(|e| named(&part.label, e))?;
        Ok(self.place(i, drawn))
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        Ok(self.placed_polylines(self.each(|p| p.geometry.rendering_edges(params))?))
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        self.view(spec)
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        self.section(spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        self.meshes(|p| p.geometry.occlusion_mesh(params, preview))
    }

    fn face_box(&self, face: &FaceInfo) -> (Rigid, Aabb) {
        match self.face_of(face.id) {
            Some((part, _)) => (self.parts[part].placement, self.face_boxes[face.id.raw() as usize - 1]),
            None => (Rigid::IDENTITY, face.bbox),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_about_z_takes_x_to_y_and_back() {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let at = Rigid { rotation: [0.0, 0.0, h, h], translation: Vec3::new(10.0, 0.0, 0.0) };
        let p = at.apply(Vec3::X);
        assert!(p.distance(Vec3::new(10.0, 1.0, 0.0)) < 1e-12, "{p:?}");
        let back = at.unapply(p);
        assert!(back.distance(Vec3::X) < 1e-12, "{back:?}");
        assert!(at.unrotate(at.rotate(Vec3::Z)).distance(Vec3::Z) < 1e-12);
    }

    /// A turn that takes the axes onto the axes does so to the last digit, whatever it was made
    /// from, for a direction along an axis, one at equal angles to them and any other: the
    /// kernel then sees a turned part exactly as it sees the part itself.
    #[test]
    fn turns_onto_the_axes_are_exact() {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let mut turns: Vec<[f64; 4]> = Vec::new();
        for a in 0..4 {
            turns.push(std::array::from_fn(|k| f64::from(k == a)));
            for b in a + 1..4 {
                for sign in [1.0, -1.0] {
                    turns.push(std::array::from_fn(|k| if k == a { h } else { sign * h * f64::from(k == b) }));
                }
            }
        }
        for signs in 0..8 {
            turns.push(std::array::from_fn(|k| if k < 3 && signs >> k & 1 == 1 { -0.5 } else { 0.5 }));
        }
        assert_eq!(turns.len(), 24);
        let sizes = |v: Vec3| {
            let mut sizes = [v.x.abs(), v.y.abs(), v.z.abs()];
            sizes.sort_by(f64::total_cmp);
            sizes
        };
        let third = 1.0 / 3.0_f64.sqrt();
        for rotation in turns {
            let at = Rigid { rotation, ..Rigid::IDENTITY };
            for v in [-Vec3::Y, Vec3::Z, Vec3::new(third, -third, third), Vec3::new(0.1, 0.7, -0.3)] {
                assert_eq!(sizes(at.unrotate(v)), sizes(v), "{rotation:?} {v:?}");
                assert_eq!(at.rotate(at.unrotate(v)), v, "{rotation:?}");
            }
        }
        // A bolt laid along Y and then turned by any angle about it is still seen end on.
        for degrees in [17.0_f64, 60.0, 144.0] {
            let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
            let at = Rigid { rotation: [h * c, h * s, -(h * s), h * c], ..Rigid::IDENTITY };
            let seen = at.unrotate(-Vec3::Y);
            assert_eq!((seen.x, seen.y, seen.z.abs()), (0.0, 0.0, 1.0), "{degrees}: {seen:?}");
        }
    }

    #[test]
    fn a_placed_arc_keeps_its_kind_and_radius() {
        let at = Rigid { rotation: [0.0, 0.0, 0.0, 1.0], translation: Vec3::new(0.0, 0.0, 5.0) };
        let arc = Curve3::Arc {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            x_axis: Vec3::X,
            radius: 2.0,
            start_deg: 0.0,
            end_deg: 90.0,
        };
        let placed = at.curve(&arc);
        assert!(matches!(placed, Curve3::Arc { radius, .. } if radius == 2.0));
        assert!(placed.end().distance(Vec3::new(0.0, 2.0, 5.0)) < 1e-12);
    }

    #[test]
    fn names_say_their_component() {
        assert_eq!(component_of("c4/c1/f3"), Some("c4/c1"));
        assert_eq!(component_of("f3"), None);
    }
}
