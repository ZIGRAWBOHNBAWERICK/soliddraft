//! The part under an open sketch, as something to snap to.
//!
//! The edges and corners of the bodies before the sketch are projected onto its plane and
//! offered to [`inference::infer`] beside the sketch's own geometry, under ids of their own
//! ([`inference::PART`] and up). Only what a placement lands on enters the sketch, named the
//! way every other reference to the part is ([`LinkSource`]), so the relation follows the part
//! and says so when its edge is gone.
//!
//! What cannot be seen does not catch: an edge behind the part is offered only where the view
//! shows it. What cannot be named does not catch either, since its relation would not hold.
//!
//! A part can have thousands of edges. Their boxes are projected once; an edge's curve is read
//! when the pointer first comes near its box, and no frame spends more than [`READ_BUDGET`] on
//! reading. What hides a place is looked for among the few triangles under the pointer, picked
//! out once for each place it points at.

use super::{CURVE_REACH, Frame, POINT_REACH};
use crate::document::{DisplayMesh, Document, model_id};
use crate::sketch::{Constraint, Entity, EntityId, EntityKind, ORIGIN, P2, PointRef, Sketch, SolveStatus, solve};
use crate::state::{SketchSel, SketchSession, Snap};
use crate::theme;
use egui::{Pos2, Stroke, vec2};
use glam::Vec3;
use soliddraft_kernel_api::{BodyId, EdgeId, EdgeInfo, Plane, VertexId};
use soliddraft_model::{LinkSource, project_curve, project_point};
use soliddraft_sketch::ModelLink;
use soliddraft_sketch::inference::{self, InferenceOptions, PART, SnapFilter};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use web_time::{Duration, Instant};

/// The most time one frame gives to reading curves of the part.
const READ_BUDGET: Duration = Duration::from_millis(4);
/// The most edges and corners around the pointer that are compared with each other.
const NEAREST: usize = 64;
/// How many edges the pointer passed last stay there for parallel, square and tangent lines.
const AWAKE: usize = 4;
/// How far from the sketch plane, in millimetres, an edge may lie and count as in it.
const IN_PLANE: f64 = 1e-6;

/// What of the part the view shows.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    /// Whether the part is shown at all.
    pub part: bool,
    /// Bodies the view leaves out.
    pub hidden: HashSet<BodyId>,
    /// Whether edges behind the part show, as in a wireframe or a section.
    pub through: bool,
}

/// The part's edges and corners as the open sketch sees them.
#[derive(Default)]
pub struct PartGeometry {
    /// What the view shows, set before each frame.
    pub shown: Shown,
    /// Whether a held key keeps the part from catching.
    pub ignored: bool,
    /// What the pointer would attach to, for the tools that do not place points.
    pub hover: Vec<Snap>,
    /// The plane and bodies `items` were read from.
    from: Option<(Plane, Vec<BodyId>)>,
    /// Nearest to the sketch plane first, so of two edges in one place the nearer one wins.
    items: Vec<Item>,
    /// Ids given out so far. None is used twice, so a snap waiting for its second click never
    /// names another edge after the part changes.
    given: EntityId,
    /// Edges passed last, the latest first.
    awake: Vec<EntityId>,
    /// What the snaps in use name.
    named: HashMap<EntityId, (EntityKind, ModelLink)>,
    /// The part's triangles under the pointer.
    over: Over,
}

type Meshes = Vec<(BodyId, Arc<DisplayMesh>)>;

/// The part's triangles around one place of the view.
#[derive(Default)]
pub(crate) struct Over {
    /// The mesh shown, where it is seen from and the place on screen.
    from: Option<(u64, Vec3, Vec3, Pos2)>,
    /// The bodies' triangles, with the mesh they are of. A preview the graphics card draws has
    /// none to read, so the body is meshed again, once.
    meshes: Option<(u64, Meshes)>,
    triangles: Vec<[Vec3; 3]>,
}

/// How many pixels around a place its triangles are kept for: the edges the pointer can
/// catch are all this close to it, so one look serves them all, and the next moves too.
const LOOK: f32 = 24.0;

impl Over {
    /// Picks out what lies around `pos`, unless the last look took it in.
    pub(super) fn look(&mut self, doc: &Document, hidden: &HashSet<BodyId>, frame: &Frame<'_>, pos: Pos2) {
        let (mesh, eye, forward) = (doc.mesh_version, frame.camera.eye(), frame.camera.forward());
        let taken =
            |(m, e, f, p): (u64, Vec3, Vec3, Pos2)| (m, e, f) == (mesh, eye, forward) && p.distance(pos) <= LOOK;
        if self.from.is_some_and(taken) {
            return;
        }
        self.from = Some((mesh, eye, forward, pos));
        self.triangles.clear();
        let (origin, sight) = frame.camera.ray(pos, frame.rect);
        let reach = (LOOK + 4.0) * frame.camera.mm_per_point(frame.rect.height());
        if self.meshes.as_ref().is_none_or(|(of, _)| *of != mesh) {
            let read = doc.meshes.keys().filter_map(|body| Some((*body, doc.readable_mesh(*body)?)));
            self.meshes = Some((mesh, read.collect()));
        }
        let meshes = self.meshes.iter().flat_map(|(_, meshes)| meshes);
        for (_, mesh) in meshes.filter(|(body, _)| !hidden.contains(body)) {
            self.triangles.extend(crate::viewport::pick::along_ray(mesh, origin, sight, reach));
        }
    }

    /// Whether the view shows a place of the part, with nothing of the part in front of it.
    pub(super) fn shows(&self, frame: &Frame<'_>, at: Vec3) -> bool {
        let Some(screen) = frame.camera.project(at, frame.rect) else { return false };
        let pixel = frame.camera.mm_per_point(frame.rect.height());
        // An edge borders what hides it as often as not, so a step to any side may clear it.
        [vec2(0.0, 0.0), vec2(1.5, 0.0), vec2(-1.5, 0.0), vec2(0.0, 1.5), vec2(0.0, -1.5)].into_iter().any(|step| {
            let (eye, forward) = frame.camera.ray(screen + step, frame.rect);
            let depth = (at - eye).dot(forward) - 3.0 * pixel;
            !crate::viewport::pick::blocked(&self.triangles, eye, forward, depth)
        })
    }
}

/// One edge or corner.
struct Item {
    id: EntityId,
    what: What,
    /// The box around it on the sketch plane.
    lo: P2,
    hi: P2,
    /// How far it reaches from the sketch plane.
    off: f64,
    shape: Shape,
    /// The link that follows it. The inner value is none when it has no name to follow.
    link: Option<Option<ModelLink>>,
    /// Whether a round edge shows anywhere, seen from the direction beside it.
    round: Option<(Vec3, bool)>,
}

#[derive(Clone, Copy)]
enum What {
    Edge { body: BodyId, edge: EdgeId, round: bool },
    Corner(VertexId),
}

enum Shape {
    /// Not read yet.
    Unread,
    /// It projects to nothing the sketch can use.
    Nothing,
    Read {
        entity: Entity,
        /// Points along it on the plane, each with its height over the plane.
        path: Vec<(P2, f64)>,
    },
}

/// Whether `p` is within `reach` of the box from `lo` to `hi`.
fn near_box(p: P2, lo: P2, hi: P2, reach: f64) -> bool {
    p.u >= lo.u - reach && p.u <= hi.u + reach && p.v >= lo.v - reach && p.v <= hi.v + reach
}

fn grow(lo: &mut P2, hi: &mut P2, p: P2) {
    *lo = P2::new(lo.u.min(p.u), lo.v.min(p.v));
    *hi = P2::new(hi.u.max(p.u), hi.v.max(p.v));
}

/// A place on `plane` and its height over it.
fn on_plane(at: soliddraft_kernel_api::Vec3, plane: &Plane) -> (P2, f64) {
    let EntityKind::Point { p } = project_point(at, plane) else { unreachable!("a point projects to a point") };
    (p, (at - plane.origin).dot(plane.normal))
}

impl Item {
    fn new(id: EntityId, what: What, box_: &[(P2, f64)], shape: Shape) -> Self {
        let (mut lo, mut hi) = (box_[0].0, box_[0].0);
        box_.iter().for_each(|(p, _)| grow(&mut lo, &mut hi, *p));
        let off = box_.iter().map(|(_, h)| h.abs()).fold(0.0, f64::max);
        Item { id, what, lo, hi, off, shape, link: None, round: None }
    }

    /// Reads an edge's curve.
    fn read(&mut self, doc: &Document, plane: &Plane) {
        let What::Edge { body, edge, .. } = self.what else { return };
        self.shape = Shape::Nothing;
        let Ok(curve) = doc.kernel().edge_curve(body, edge) else { return };
        let Some(kind) = project_curve(&curve, plane) else { return };
        let entity = Entity { id: self.id, kind, construction: true };
        let chord = (curve.length() * 0.01).max(1e-3);
        let path: Vec<(P2, f64)> = curve.sample(chord).into_iter().map(|p| on_plane(p, plane)).collect();
        let Some(first) = path.first() else { return };
        self.off = path.iter().map(|(_, height)| height.abs()).fold(0.0, f64::max);
        (self.lo, self.hi) = (first.0, first.0);
        for p in path.iter().map(|(p, _)| *p).chain(centre(&entity)) {
            grow(&mut self.lo, &mut self.hi, p);
        }
        self.shape = Shape::Read { entity, path };
    }

    /// The height over the plane of the place on the edge that shows at `p`.
    fn height(&self, p: P2) -> f64 {
        let Shape::Read { path, .. } = &self.shape else { return 0.0 };
        let mut best = (f64::INFINITY, path[0].1);
        for w in path.windows(2) {
            let ((a, ha), (b, hb)) = (w[0], w[1]);
            let along = b - a;
            let length2 = along.dot(along);
            let t = if length2 > 0.0 { ((p - a).dot(along) / length2).clamp(0.0, 1.0) } else { 0.0 };
            let d = a.lerp(b, t).dist(p);
            if d < best.0 {
                best = (d, ha + (hb - ha) * t);
            }
        }
        best.1
    }
}

/// The centre of a round edge.
fn centre(e: &Entity) -> Option<P2> {
    match e.kind {
        EntityKind::Line { .. } | EntityKind::Spline { .. } | EntityKind::Point { .. } | EntityKind::Text { .. } => {
            None
        }
        _ => e.point(0),
    }
}

impl PartGeometry {
    /// Reads the part again when the sketch stands on another plane or part than before.
    fn refresh(&mut self, doc: &Document, sketch: crate::document::FeatureId, plane: Plane) {
        let mut bodies: Vec<BodyId> = Vec::new();
        if self.shown.part {
            // A hole's positions are drawn before their sketch is in the part, on the part as shown.
            let model = doc.model();
            let drawn_on = if doc.index_of(sketch).is_some() {
                model.bodies_before(model_id(sketch))
            } else {
                model.live_bodies()
            };
            bodies.extend(drawn_on.into_iter().map(|(_, body)| body));
            // The browser reads a body built in its worker before a sketch opens on it.
            let read = |body: &BodyId| !doc.kernel().exact_unread(*body).unwrap_or(false);
            bodies.retain(|body| !self.shown.hidden.contains(body) && read(body));
        }
        if self.from.as_ref().is_some_and(|(p, b)| *p == plane && *b == bodies) {
            return;
        }
        self.items.clear();
        self.awake.clear();
        for body in &bodies {
            let Ok(t) = doc.kernel().topology(*body) else { continue };
            // A seam is where a round face's own boundary meets itself; no edge shows there.
            let seam = |e: &EdgeInfo| matches!(e.faces.as_slice(), [a, b] if a == b);
            let mut ends: HashMap<VertexId, usize> = HashMap::new();
            for e in t.edges.iter().filter(|e| !seam(e)) {
                let corners: Vec<(P2, f64)> = (0..8)
                    .map(|i| {
                        let pick = |bit: usize, lo: f64, hi: f64| if i & bit == 0 { lo } else { hi };
                        let (lo, hi) = (e.bbox.min, e.bbox.max);
                        let at = (pick(1, lo.x, hi.x), pick(2, lo.y, hi.y), pick(4, lo.z, hi.z));
                        on_plane(soliddraft_kernel_api::Vec3::new(at.0, at.1, at.2), &plane)
                    })
                    .collect();
                let round = e.curve != soliddraft_kernel_api::CurveKind::Line;
                let what = What::Edge { body: *body, edge: e.id, round };
                self.items.push(Item::new(PART + self.given, what, &corners, Shape::Unread));
                self.given += 1;
                e.vertices.iter().for_each(|v| *ends.entry(*v).or_default() += 1);
            }
            // Where a closed edge starts is no corner: one edge ends there, itself.
            for v in t.vertices.iter().filter(|v| ends.get(&v.id).is_some_and(|n| *n > 1)) {
                let at = on_plane(v.position, &plane);
                let entity = Entity { id: PART + self.given, kind: EntityKind::Point { p: at.0 }, construction: true };
                let shape = Shape::Read { entity, path: vec![at] };
                self.items.push(Item::new(PART + self.given, What::Corner(v.id), &[at], shape));
                self.given += 1;
            }
        }
        self.items.sort_by(|a, b| a.off.total_cmp(&b.off));
        self.from = Some((plane, bodies));
    }

    fn item(&self, id: EntityId) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The edges and corners within `reach` millimetres of `raw`, and the edges still awake.
    fn near(&mut self, doc: &Document, plane: &Plane, raw: P2, reach: f64) -> Vec<Entity> {
        let start = Instant::now();
        let mut found: Vec<(f64, usize)> = Vec::new();
        for (i, item) in self.items.iter_mut().enumerate() {
            // The centre of a round edge can lie far from it, so those are read without waiting
            // for the pointer.
            let round = matches!(item.what, What::Edge { round: true, .. });
            if matches!(item.shape, Shape::Unread)
                && (round || near_box(raw, item.lo, item.hi, reach))
                && start.elapsed() < READ_BUDGET
            {
                item.read(doc, plane);
            }
            let Shape::Read { entity, .. } = &item.shape else { continue };
            if !near_box(raw, item.lo, item.hi, reach) {
                continue;
            }
            let d = centre(entity).map_or(f64::INFINITY, |c| c.dist(raw)).min(entity.nearest(raw).1);
            if d <= reach {
                found.push((d, i));
            }
        }
        if found.len() > NEAREST {
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.truncate(NEAREST);
            found.sort_by_key(|(_, i)| *i);
        }
        let near: Vec<EntityId> = found.iter().map(|(_, i)| self.items[*i].id).collect();
        let awake = self.awake.iter().filter(|id| !near.contains(id)).filter_map(|id| self.item(*id));
        let shapes = found.iter().map(|(_, i)| &self.items[*i]).chain(awake);
        shapes
            .filter_map(|item| if let Shape::Read { entity, .. } = &item.shape { Some(entity.clone()) } else { None })
            .collect()
    }

    /// Whether `id` can be landed on at `p`: it shows there and has a name to follow.
    fn usable(&mut self, doc: &Document, frame: &Frame<'_>, id: EntityId, p: P2) -> bool {
        let Some(i) = self.items.iter().position(|item| item.id == id) else { return false };
        self.item_shows(doc, frame, i, p) && self.follow(doc, i)
    }

    /// Whether the view shows the item at `p`. A place in the sketch plane always shows: the
    /// sketch is drawn there.
    fn item_shows(&mut self, doc: &Document, frame: &Frame<'_>, i: usize, p: P2) -> bool {
        let item = &self.items[i];
        let Shape::Read { entity, path } = &item.shape else { return false };
        if self.shown.through || item.off <= IN_PLANE {
            return true;
        }
        let normal = super::gv(frame.plane.normal);
        let place = |p: P2, height: f64| frame.world(p) + normal * height as f32;
        if centre(entity).is_none_or(|c| c.dist(p) > 1e-9) {
            let height = item.height(p);
            if height.abs() <= IN_PLANE {
                return true;
            }
            let at = place(p, height);
            let Some(pos) = frame.camera.project(at, frame.rect) else { return false };
            self.over.look(doc, &self.shown.hidden, frame, pos);
            return self.over.shows(frame, at);
        }
        // The centre of a round edge is no place on the part: some of the edge has to show.
        let forward = frame.camera.forward();
        if let Some((_, shows)) = item.round.filter(|(from, _)| *from == forward) {
            return shows;
        }
        let shows = path.iter().step_by((path.len() / 6).max(1)).any(|(q, height)| {
            let at = place(*q, *height);
            let mut over = Over::default();
            let Some(pos) = frame.camera.project(at, frame.rect) else { return false };
            over.look(doc, &self.shown.hidden, frame, pos);
            over.shows(frame, at)
        });
        self.items[i].round = Some((forward, shows));
        shows
    }

    /// Names the item so that a link can follow it. False when it has no name of its own.
    fn follow(&mut self, doc: &Document, i: usize) -> bool {
        let item = &mut self.items[i];
        let what = item.what;
        let link = item.link.get_or_insert_with(|| {
            let source = match what {
                What::Edge { edge, .. } => LinkSource::Edge(doc.model().edge_ref(edge).ok()?),
                What::Corner(vertex) => LinkSource::Corner(doc.model().vertex_ref(vertex).ok()?),
            };
            Some(source.link(Vec::new()))
        });
        let (Some(link), Shape::Read { entity, .. }) = (link, &item.shape) else { return false };
        self.named.insert(item.id, (entity.kind.clone(), link.clone()));
        true
    }

    /// Keeps the edges under the pointer in mind for lines parallel, square or tangent to them.
    fn wake(&mut self, doc: &Document, frame: &Frame<'_>, near: &[Entity], raw: P2, reach: f64) {
        let under =
            near.iter().filter(|e| !e.is_point()).map(|e| (e, e.nearest(raw))).filter(|(_, (_, d))| *d <= reach);
        for (e, (at, _)) in under.take(AWAKE) {
            if !self.awake.contains(&e.id) && self.usable(doc, frame, e.id, at) {
                self.awake.insert(0, e.id);
            }
        }
        self.awake.truncate(AWAKE);
    }

    /// The names of the edges and corners `snaps` need, for a copy of the session.
    pub fn named_in(&self, snaps: &[Snap]) -> PartGeometry {
        let ids = snaps.iter().flat_map(Snap::entities);
        let named = ids.filter_map(|id| Some((id, self.named.get(&id)?.clone()))).collect();
        PartGeometry { named, ..Default::default() }
    }

    /// Whether anything of the part has caught, at `snaps` or for a tool that picks.
    pub fn caught(&self, snaps: &[Snap]) -> bool {
        snaps.iter().chain(&self.hover).flat_map(Snap::entities).any(|id| id >= PART)
    }

    /// `snap` on the sketch's own entities, with the edges and corners it names attached.
    fn attach(&self, sketch: &mut Sketch, snap: &Snap, attached: &mut Attached) -> Snap {
        for id in snap.entities().into_iter().filter(|id| *id >= PART) {
            if let Some((kind, link)) = self.named.get(&id) {
                attached.insert(id, sketch.attach(kind.clone(), link.clone()));
            }
        }
        snap.renamed(|id| attached.get(&id).copied().unwrap_or(id))
    }
}

/// The sketch's own entity for each edge and corner of the part attached, by its id here. An
/// edge has another id after the bodies shown have changed, and the same entity.
type Attached = HashMap<EntityId, EntityId>;

/// How many millimetres of the sketch plane `pixels` cover around `pos`, at most.
fn reach_at(frame: &Frame<'_>, pos: Pos2, raw: P2, pixels: f32) -> f64 {
    [vec2(pixels, 0.0), vec2(-pixels, 0.0), vec2(0.0, pixels), vec2(0.0, -pixels)]
        .into_iter()
        .filter_map(|step| frame.plane_at(pos + step))
        .map(|p| p.dist(raw))
        .fold(0.0, f64::max)
}

/// Snaps the pointer to the sketch `own` and to the part it is drawn on.
fn infer_on(
    s: &mut SketchSession,
    doc: &Document,
    frame: &Frame<'_>,
    (own, raw, previous): (&Sketch, P2, Option<P2>),
    options: InferenceOptions,
) -> (P2, Vec<Snap>) {
    let Some(pos) = frame.screen(raw).filter(|_| options.filter != SnapFilter::None) else { return (raw, Vec::new()) };
    let mut near = Vec::new();
    if !s.part.ignored {
        s.part.refresh(doc, s.feature, s.plane);
        near = s.part.near(doc, &s.plane, raw, reach_at(frame, pos, raw, POINT_REACH * 1.25));
    }
    let metric = |a, b| match (frame.screen(a), frame.screen(b)) {
        (Some(a), Some(b)) => f64::from((a - b).length()),
        _ => f64::INFINITY,
    };
    loop {
        let (p, snaps) = inference::infer(own, &near, raw, previous, options, metric);
        let missed = snaps.iter().find_map(|snap| {
            let along = matches!(snap, Snap::Parallel(_) | Snap::Perpendicular(_) | Snap::Tangent(_));
            snap.entities().into_iter().filter(|id| *id >= PART).find(|id| {
                // A direction is taken from an edge the pointer passed, which showed then.
                !(along && s.part.awake.contains(id)) && !(s.part.usable(doc, frame, *id, p))
            })
        });
        let Some(id) = missed else {
            let reach = reach_at(frame, pos, raw, CURVE_REACH);
            s.part.wake(doc, frame, &near, raw, reach);
            return (p, snaps);
        };
        near.retain(|e| e.id != id);
    }
}

/// Snaps the pointer to the sketch and to the part it is drawn on.
pub(super) fn infer(
    s: &mut SketchSession,
    doc: &Document,
    frame: &Frame<'_>,
    raw: P2,
    previous: Option<P2>,
    options: InferenceOptions,
) -> (P2, Vec<Snap>) {
    let own = std::mem::take(&mut s.sketch);
    let found = infer_on(s, doc, frame, (&own, raw, previous), options);
    s.sketch = own;
    found
}

/// Runs `edit`, a placement that lands with `snaps`, on a sketch that holds the edges and
/// corners of the part the placement names. Those it did not use after all leave again, and
/// the snaps of a shape still being drawn go back to naming the part.
pub(super) fn placing<R>(
    s: &mut SketchSession,
    snaps: Vec<Snap>,
    edit: impl FnOnce(&mut SketchSession, Vec<Snap>) -> R,
) -> R {
    let mut attached = Attached::new();
    let snaps = snaps.iter().map(|snap| s.part.attach(&mut s.sketch, snap, &mut attached)).collect();
    for (_, waiting) in &mut s.pending {
        *waiting = waiting.iter().map(|snap| s.part.attach(&mut s.sketch, snap, &mut attached)).collect();
    }
    let result = edit(s, snaps);
    if !attached.is_empty() {
        let part = |id| attached.iter().filter(|(_, own)| **own == id).map(|(part, _)| *part).max().unwrap_or(id);
        for (_, waiting) in &mut s.pending {
            *waiting = waiting.iter().map(|snap| snap.renamed(part)).collect();
        }
        s.sketch.drop_unused_attachments();
    }
    result
}

/// The part's own edge or corner at `raw`, for a tool that picks instead of placing.
fn part_at(s: &mut SketchSession, doc: &Document, frame: &Frame<'_>, raw: P2) -> Option<(P2, Snap)> {
    let nothing = Sketch::default();
    [SnapFilter::Point, SnapFilter::On].into_iter().find_map(|filter| {
        let options = super::options(filter, false);
        let (p, snaps) = infer_on(s, doc, frame, (&nothing, raw, None), options);
        snaps.into_iter().next().map(|snap| (p, snap))
    })
}

/// What Smart Dimension takes of the part at `pos`, shown while the pointer is there.
pub(super) fn dimension_hover(s: &mut SketchSession, doc: &Document, frame: &Frame<'_>, pos: Pos2) {
    let found = frame.plane_at(pos).and_then(|raw| part_at(s, doc, frame, raw));
    s.part.hover = found.map(|(_, snap)| snap).into_iter().collect();
}

/// Attaches what the pointer is over, so a dimension can name it.
pub(super) fn dimension_pick(s: &mut SketchSession) -> Option<SketchSel> {
    let snap = s.part.hover.first()?.clone();
    match s.part.attach(&mut s.sketch, &snap, &mut Attached::new()) {
        Snap::Point(p) => Some(SketchSel::Point(p)),
        Snap::On(e) => Some(SketchSel::Entity(e)),
        _ => None,
    }
}

/// While a point is dragged: the edge or corner of the part it would be let go on.
pub(super) fn drag_hover(s: &mut SketchSession, doc: &Document, frame: &Frame<'_>, point: PointRef, pointer: Pos2) {
    s.part.hover.clear();
    if !s.auto_relations || point.entity == ORIGIN || s.sketch.is_linked(point.entity) {
        return;
    }
    // Where relations hold the point back from the pointer, the pointer says nothing about it.
    let Some(at) = s.sketch.point(point) else { return };
    if frame.screen(at).is_some_and(|p| p.distance(pointer) <= POINT_REACH)
        && let Some((_, snap)) = part_at(s, doc, frame, at)
    {
        s.part.hover = vec![snap];
    }
}

/// Frees a point being dragged from what it was attached to that the part has lost. Nothing is
/// there to hold it to any more, and moving it is how the sketch is mended.
pub(super) fn let_go(s: &mut SketchSession, point: PointRef) {
    if s.sketch.missing_links().next().is_none() {
        return;
    }
    let joined = s.sketch.coincident_group(point);
    let holds = |c: &&Constraint| !c.is_dimension() && c.points().iter().any(|p| joined.contains(p));
    let held = s.sketch.constraints.iter().filter(holds).filter(|c| s.sketch.lost_its_source(c));
    let lost: Vec<_> = held.map(|c| c.id).collect();
    lost.into_iter().for_each(|id| s.sketch.remove_constraint(id));
    s.sketch.drop_unused_attachments();
}

/// Attaches a dragged point to the edge or corner of the part it was let go on.
pub(super) fn drop_point(s: &mut SketchSession, point: PointRef) {
    let Some(snap) = std::mem::take(&mut s.part.hover).into_iter().next() else { return };
    let before = s.sketch.clone();
    let snap = s.part.attach(&mut s.sketch, &snap, &mut Attached::new());
    inference::apply_snaps(&mut s.sketch, point, &[snap], None);
    s.sketch.drop_unused_attachments();
    solve::solve(&mut s.sketch, None, true);
    if matches!(s.sketch.status, SolveStatus::Failed(_) | SolveStatus::OverDefined { .. }) {
        s.sketch = before;
        s.say("The point is held elsewhere, so it was not attached to the part");
    }
}

/// Lights up the edges of the part the pointer has caught.
pub(super) fn paint(painter: &egui::Painter, frame: &Frame<'_>, s: &SketchSession) {
    for id in s.snaps.iter().chain(&s.part.hover).flat_map(Snap::entities) {
        let Some((kind, _)) = s.part.named.get(&id) else { continue };
        let e = Entity { id, kind: kind.clone(), construction: false };
        if let Some(at) = e.point(0).filter(|_| e.is_point()).and_then(|p| frame.screen(p)) {
            painter.circle_stroke(at, 6.0, Stroke::new(1.5, theme::highlight()));
            continue;
        }
        for path in e.polylines(96) {
            let points: Vec<Pos2> = path.into_iter().filter_map(|p| frame.screen(p)).collect();
            painter.add(egui::Shape::line(points.clone(), Stroke::new(6.0, theme::selection_bg())));
            painter.add(egui::Shape::line(points, Stroke::new(2.0, theme::highlight())));
        }
        if let Some(at) = centre(&e).and_then(|c| frame.screen(c)) {
            let arm = Stroke::new(1.2, theme::highlight());
            painter.line_segment([at - vec2(4.0, 0.0), at + vec2(4.0, 0.0)], arm);
            painter.line_segment([at - vec2(0.0, 4.0), at + vec2(0.0, 4.0)], arm);
        }
    }
}
