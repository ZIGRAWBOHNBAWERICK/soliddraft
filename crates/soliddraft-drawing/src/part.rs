//! The part a drawing is made from, and how the drawing names its entities.
//!
//! A [`Part`] is a body in a kernel session plus what the drawing needs to know about
//! the part's definition: its digest and the dimensions of its features. A [`PartIndex`]
//! reads the body's topology, history and exact edge curves once and answers the two
//! questions associativity asks: what to call an entity ([`PartIndex::edge_ref`]) and
//! which entity a stored name means after a rebuild ([`PartIndex::resolve`]).
//!
//! A part made in the app carries a [`Namer`]: its model document names entities with
//! its persistent references ([`EntityRef::model`]) and resolves them after a rebuild.
//! Without one, as for a recipe, an entity is named by the operations that made its faces
//! ([`soliddraft_kernel_api::MadeNames`]). An entity with neither name, and one saved before
//! there were any, is found only where and as its fingerprint says it was: its midpoint (or
//! centroid) and length (or area). In words, an entity is known by the history tag of the
//! operation that generated it and its geometric class. Kernel ids never leave a session.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use soliddraft_document::ConfigurationId;
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{
    Aabb, BodyId, EdgeId, FaceId, HistoryRecord, Kernel, KernelError, MadeNames, SurfaceKind, Vec3,
};
use soliddraft_model::sheet_metal::{FlatNames, FlatPattern};

use crate::entity::{EntityKind, EntityRef, ModelEntity};
use crate::flat::Unfolded;
use crate::geometry::{DrawingGeometry, KernelBody};
use crate::model_items::ModelDimension;
use crate::placed::Rigid;
use crate::project::ViewContext;
use crate::{ContentHash, DrawingError};

/// The part or assembly a drawing shows: its read-only geometry and what its definition
/// says about it.
pub struct Part<'k> {
    /// Read-only geometry queries bound to the body or placed assembly being drawn.
    pub geometry: Box<dyn DrawingGeometry + 'k>,
    /// The part's revision: the semantic hash of its definition. A view made from
    /// another revision is out of date.
    pub digest: ContentHash,
    /// The dimensions of the part's features, for Model items.
    pub dimensions: Vec<ModelDimension>,
    /// The part document's own names for its entities, when it has them.
    pub namer: Option<&'k dyn Namer>,
    /// Draw the views from the kernel's unproved preview mesh, for the screen. Line work
    /// for an export leaves it off.
    pub preview: bool,
    /// The configuration and text properties this revision resolves to.
    pub source: PartSource,
    /// The part's manufacturing information as it stands on the body.
    pub requirements: Requirements,
}

/// The part's manufacturing information as a drawing takes it: every item with the
/// body's faces it is on and its measured values, and the notes of the whole part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Requirements {
    /// The items, in the part's order.
    pub rows: Vec<soliddraft_model::pmi::PmiRow>,
    /// The general tolerance, the material and the other notes.
    pub notes: soliddraft_kernel_api::pmi::PartNotes,
}

/// What a drawing records of its part, beside the revision.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartSource {
    /// The selected configuration; `None` for Default.
    pub configuration: Option<ConfigurationId>,
    /// Text properties, overrides over file defaults.
    pub properties: BTreeMap<String, String>,
}

/// What a part document knows about its entities beyond the kernel: persistent names,
/// the words its interface uses for them, and its hole features.
pub trait Namer {
    /// The name of an edge of the body, or `None` to use the fingerprint name.
    fn edge_ref(&self, edge: EdgeId) -> Option<EntityRef>;

    /// The name of a face of the body, or `None` to use the fingerprint name.
    fn face_ref(&self, face: FaceId) -> Option<EntityRef>;

    /// Finds the entity a reference with a model name ([`EntityRef::model`]) names, or
    /// `None` when the reference is not one of this document's.
    fn resolve(&self, r: &EntityRef) -> Option<Resolution>;

    /// The flat pattern of the sheet metal part `component` names (empty for a part's
    /// own drawing) with the body entities each of its lines came from, why it cannot
    /// be unfolded, or `None` when it is no sheet metal part.
    fn flat_pattern(&self, component: &str) -> Option<Result<(FlatPattern, FlatNames), String>> {
        let _ = component;
        None
    }

    /// Whether this circular model edge comes from a hole or cut feature.
    fn is_hole(&self, _circle: &crate::project::CircleInfo) -> bool {
        false
    }

    /// The callout of a hole whose edge a view sees face-on, such as "4× Ø9 THRU", in
    /// the drawing's symbols, or `None` when the circle is not a hole.
    fn hole_callout(
        &self,
        circle: &crate::project::CircleInfo,
        projected: &crate::project::Projected,
        symbols: &crate::library::Symbols,
    ) -> Option<String> {
        let _ = (circle, projected, symbols);
        None
    }
}

/// A model entity in the current body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Entity {
    /// An edge.
    Edge(EdgeId),
    /// A face.
    Face(FaceId),
}

/// What a stored reference means in the current body.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolution {
    /// Exactly one entity matches.
    Found(Entity),
    /// No entity matches, or several match equally well.
    Lost(String),
}

#[derive(Clone, Debug)]
struct IndexedEdge {
    id: EdgeId,
    faces: Vec<FaceId>,
    curve: Curve3,
    approximate: bool,
    origin: String,
    role: &'static str,
    point: Vec3,
    size: f64,
}

#[derive(Clone, Debug)]
struct IndexedFace {
    id: FaceId,
    origin: String,
    role: &'static str,
    point: Vec3,
    size: f64,
    /// Where its part stands, and its box in that part's axes.
    bounds: (Rigid, Aabb),
}

/// The body's entities with their names and exact curves.
#[derive(Clone)]
pub struct PartIndex<'k> {
    edges: Vec<IndexedEdge>,
    faces: Vec<IndexedFace>,
    /// Every history tag that produced the body.
    tags: BTreeSet<String>,
    /// The part document's names, when it has them.
    namer: Option<&'k dyn Namer>,
    /// The names of a body that has no document to name its entities.
    made: Arc<MadeNames>,
    /// In the index of a flat view, the pattern its edges are laid in.
    flat: Option<Arc<Unfolded>>,
}

/// How near an entity must be to where a reference left it, and how close to its size then, to
/// be the same one when no name says so, in millimetres.
pub(crate) const UNMOVED: f64 = 1e-3;

/// What is said of an entity that no name finds again.
pub(crate) const MOVED: &str = "has moved or changed since this was placed; place it again";

impl<'k> PartIndex<'k> {
    /// Reads the part's topology, history and edge curves.
    pub fn build(part: &Part<'k>) -> Result<PartIndex<'k>, DrawingError> {
        let mut index = PartIndex::of_geometry(part.geometry.as_ref())?;
        index.namer = part.namer;
        if part.namer.is_some() {
            // A document's operation tags may change with the next build; its own names do not.
            index.made = Arc::default();
        }
        Ok(index)
    }

    /// Reads a body's topology, history and edge curves, naming by what made each entity.
    pub fn of_body(kernel: &dyn Kernel, body: BodyId) -> Result<PartIndex<'k>, DrawingError> {
        PartIndex::of_geometry(&KernelBody::new(kernel, body))
    }

    /// Reads a drawing geometry's topology, history and edge curves, naming by what made each
    /// entity.
    pub fn of_geometry(geometry: &dyn DrawingGeometry) -> Result<PartIndex<'k>, DrawingError> {
        let topology = geometry.topology()?;
        let history = geometry.history()?;
        let edge_origin = origins(&history, |r| r.edges.generated().collect());
        let face_origin = origins(&history, |r| r.faces.generated().collect());
        let mut edges = Vec::with_capacity(topology.edges.len());
        let mut display_edges = None;
        for e in &topology.edges {
            let (curve, approximate) = match geometry.edge_drawing(e.id) {
                Ok(drawn) => (drawn.curve, drawn.approximate),
                Err(error @ (KernelError::QueryFailed { .. } | KernelError::Unsupported(_))) => {
                    if display_edges.is_none() {
                        display_edges = Some(geometry.rendering_edges(&Default::default())?);
                    }
                    let points = display_edges
                        .as_ref()
                        .and_then(|edges| edges.iter().find(|edge| edge.edge == e.id))
                        .ok_or(error)?
                        .points
                        .clone();
                    (Curve3::Polyline { points }, true)
                }
                Err(error) => return Err(error.into()),
            };
            edges.push(IndexedEdge {
                id: e.id,
                faces: e.faces.clone(),
                role: curve_role(&curve),
                curve,
                approximate,
                origin: edge_origin.get(&e.id).cloned().unwrap_or_default(),
                point: e.midpoint,
                size: e.length,
            });
        }
        let faces = topology
            .faces
            .iter()
            .map(|f| IndexedFace {
                id: f.id,
                origin: face_origin.get(&f.id).cloned().unwrap_or_default(),
                role: surface_role(f.surface),
                point: f.centroid,
                size: f.area,
                bounds: geometry.face_box(f),
            })
            .collect();
        Ok(PartIndex {
            edges,
            faces,
            tags: history.iter().map(|r| r.tag.as_str().to_owned()).collect(),
            namer: None,
            made: Arc::new(MadeNames::new(&topology, |origin| geometry.origin_name(origin))),
            flat: None,
        })
    }

    /// The entities `ctx`'s view draws, where it draws them: the part's, or for a flat
    /// pattern view, the same entities in the unfolded sheet.
    pub fn in_view(&self, ctx: &ViewContext) -> Cow<'_, PartIndex<'k>> {
        match &ctx.unfolded {
            Some(flat) => Cow::Owned(self.unfolded(flat.clone())),
            None => Cow::Borrowed(self),
        }
    }

    /// This index with its edges laid in the flat pattern. A flat view shows no faces,
    /// and no edge that is not a line of the pattern or a bend.
    pub(crate) fn unfolded(&self, flat: Arc<Unfolded>) -> PartIndex<'k> {
        let line = |id: EdgeId, curve: &Curve3| IndexedEdge {
            id,
            faces: Vec::new(),
            role: curve_role(curve),
            curve: curve.clone(),
            approximate: false,
            origin: String::new(),
            point: curve.point_at(0.5),
            size: curve.sample(0.0).windows(2).map(|w| w[0].distance(w[1])).sum(),
        };
        let lines = flat.lines.iter().map(|(id, curve)| {
            let body = self.edges.iter().find(|e| e.id == *id);
            IndexedEdge {
                faces: body.map(|e| e.faces.clone()).unwrap_or_default(),
                origin: body.map(|e| e.origin.clone()).unwrap_or_default(),
                ..line(*id, curve)
            }
        });
        let edges = lines.chain(flat.bends.iter().map(|bend| line(bend.id, &bend.line))).collect();
        PartIndex {
            edges,
            faces: Vec::new(),
            tags: self.tags.clone(),
            namer: self.namer,
            made: self.made.clone(),
            flat: Some(flat),
        }
    }

    /// The part document's names, when the part has them.
    pub fn namer(&self) -> Option<&'k dyn Namer> {
        self.namer
    }

    /// The exact curve of an edge of the body.
    pub fn edge_curve(&self, id: EdgeId) -> Option<&Curve3> {
        self.edges.iter().find(|e| e.id == id).map(|e| &e.curve)
    }

    pub(crate) fn exact_edge_curve(&self, id: EdgeId) -> Option<&Curve3> {
        self.edges.iter().find(|e| e.id == id && !e.approximate).map(|e| &e.curve)
    }

    pub(crate) fn entity_on_faces(&self, entity: Entity, faces: &[FaceId]) -> bool {
        match entity {
            Entity::Face(face) => faces.contains(&face),
            Entity::Edge(edge) => self
                .edges
                .iter()
                .find(|e| e.id == edge)
                .is_some_and(|e| e.faces.iter().any(|face| faces.contains(face))),
        }
    }

    pub(crate) fn edges_with_faces(&self) -> impl Iterator<Item = (EdgeId, &Curve3, &[FaceId])> {
        self.edges.iter().map(|edge| (edge.id, &edge.curve, edge.faces.as_slice()))
    }

    /// Every edge of the body with its exact curve.
    pub fn edges(&self) -> impl Iterator<Item = (EdgeId, &Curve3)> {
        self.edges.iter().map(|e| (e.id, &e.curve))
    }

    /// The name of an edge, or `None` when it is not on the body.
    pub fn edge_ref(&self, id: EdgeId) -> Option<EntityRef> {
        let e = self.edges.iter().find(|e| e.id == id)?;
        if let Some(name) = self.flat.as_ref().and_then(|flat| flat.bend(id)?.name.clone()) {
            return Some(name);
        }
        if let Some(mut r) = self.namer.and_then(|n| n.edge_ref(id)) {
            r.kernel_hint = Some(id.raw());
            return Some(r);
        }
        let ordinal = self.ordinal(EntityKind::Edge, &e.origin, e.role, e.point);
        let mut r = EntityRef::new(EntityKind::Edge, &e.origin, e.role, ordinal, round_vec(e.point), round(e.size));
        r.kernel_hint = Some(id.raw());
        r.model = self.made.edge(id).map(ModelEntity::MadeEdge);
        Some(r)
    }

    /// The name of a face, or `None` when it is not on the body.
    pub fn face_ref(&self, id: FaceId) -> Option<EntityRef> {
        let f = self.faces.iter().find(|f| f.id == id)?;
        if let Some(mut r) = self.namer.and_then(|n| n.face_ref(id)) {
            r.kernel_hint = Some(id.raw());
            return Some(r);
        }
        let ordinal = self.ordinal(EntityKind::Face, &f.origin, f.role, f.point);
        let mut r = EntityRef::new(EntityKind::Face, &f.origin, f.role, ordinal, round_vec(f.point), round(f.size));
        r.kernel_hint = Some(id.raw());
        r.model = self.made.face(id).map(ModelEntity::MadeFace);
        Some(r)
    }

    /// The name of an entity.
    pub fn entity_ref(&self, entity: Entity) -> Option<EntityRef> {
        match entity {
            Entity::Edge(id) => self.edge_ref(id),
            Entity::Face(id) => self.face_ref(id),
        }
    }

    /// Index among entities of the same origin and role, ordered by position, so a name
    /// reads "the second circle of hole1". Informative only: resolving does not use it.
    fn ordinal(&self, kind: EntityKind, origin: &str, role: &str, point: Vec3) -> u32 {
        let key = |p: Vec3| (round(p.x), round(p.y), round(p.z));
        let mut points: Vec<(f64, f64, f64)> = match kind {
            EntityKind::Edge => {
                self.edges.iter().filter(|e| e.origin == origin && e.role == role).map(|e| key(e.point)).collect()
            }
            _ => self.faces.iter().filter(|f| f.origin == origin && f.role == role).map(|f| key(f.point)).collect(),
        };
        points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        points.iter().position(|p| *p == key(point)).unwrap_or(0) as u32
    }

    /// Finds the entity a stored reference names. One without a name is found only where and
    /// as it was. It is lost when there is none, or when several fit.
    pub fn resolve(&self, r: &EntityRef) -> Resolution {
        let found = self.resolve_on_body(r);
        let Some(flat) = &self.flat else { return found };
        let gone = || match &flat.why {
            Some(why) => Resolution::Lost(why.clone()),
            None => Resolution::Lost(format!("{} is not a line of the flat pattern", feature_name(r))),
        };
        match found {
            Resolution::Found(Entity::Edge(edge)) if flat.bend(edge).is_some() => found,
            Resolution::Found(Entity::Edge(edge)) => {
                flat.edges.get(&edge).map_or_else(gone, |line| Resolution::Found(Entity::Edge(*line)))
            }
            Resolution::Found(Entity::Face(face)) => {
                flat.bend_of(face).map_or_else(gone, |bend| Resolution::Found(Entity::Edge(bend.id)))
            }
            lost => lost,
        }
    }

    fn resolve_on_body(&self, r: &EntityRef) -> Resolution {
        if r.model.is_some()
            && let Some(found) = self.namer.and_then(|n| n.resolve(r))
        {
            return found;
        }
        let made = match &r.model {
            Some(ModelEntity::MadeEdge(edge)) => Some(self.made.find_edge(edge).map(Entity::Edge)),
            Some(ModelEntity::MadeFace(face)) => Some(self.made.find_face(face).map(Entity::Face)),
            _ => None,
        };
        if let Some(Some(found)) = made {
            return Resolution::Found(found);
        }
        let feature = feature_name(r);
        let what = match r.kind {
            EntityKind::Edge => "edge",
            EntityKind::Face => "face",
            EntityKind::Vertex => "vertex",
        };
        if !r.feature.is_empty() && !self.tags.contains(&r.feature) {
            return Resolution::Lost(format!("the {what} came from {feature}, which no longer exists"));
        }
        if made.is_some() {
            return Resolution::Lost(format!("{feature} no longer has the {what} this was on"));
        }
        // A reference no name backs says only where its entity was, and after a change another
        // can be there or nearest to it: it is read where and as it was, and never guessed.
        let still = |point: Vec3, size: f64| {
            point.distance(r.fingerprint.point) <= UNMOVED && (size - r.fingerprint.size).abs() <= UNMOVED
        };
        let there: Vec<Entity> = match r.kind {
            EntityKind::Edge => self
                .edges
                .iter()
                .filter(|e| e.origin == r.feature && e.role == r.role && still(e.point, e.size))
                .map(|e| Entity::Edge(e.id))
                .collect(),
            EntityKind::Face => self
                .faces
                .iter()
                .filter(|f| f.origin == r.feature && f.role == r.role && still(f.point, f.size))
                .map(|f| Entity::Face(f.id))
                .collect(),
            EntityKind::Vertex => Vec::new(),
        };
        match there.as_slice() {
            [only] => Resolution::Found(*only),
            [] => Resolution::Lost(format!("the {what} of {feature} {MOVED}")),
            _ => Resolution::Lost(format!("several {what}s of {feature} are where this one was; place it again")),
        }
    }

    /// The place on a face of a point seen along `toward`: a fraction of the face's box along
    /// each axis of its part, so that it stays at that part of the face while the face moves,
    /// turns and changes size. A view does not say how deep the point lies. It is taken level
    /// with the middle of the face, or as near to that as the line of sight is in the box, so
    /// that the place is always seen where the point was.
    pub(crate) fn place_on_face(&self, face: FaceId, seen: Vec3, toward: Vec3) -> Option<[f64; 3]> {
        let (at, bounds) = self.faces.iter().find(|f| f.id == face)?.bounds;
        let (from, sight) = (at.unapply(seen), at.unrotate(toward).normalized()?);
        let middle = (bounds.center() - from).dot(sight);
        let axes = |v: Vec3| [v.x, v.y, v.z];
        let (p, d, lo, hi) = (axes(from), axes(sight), axes(bounds.min), axes(bounds.max));
        // The stretch of the line of sight that is in the box.
        let (mut near, mut far) = (f64::NEG_INFINITY, f64::INFINITY);
        for k in (0..3).filter(|&k| d[k].abs() > 1e-9) {
            let (a, b) = ((lo[k] - UNMOVED - p[k]) / d[k], (hi[k] + UNMOVED - p[k]) / d[k]);
            (near, far) = (near.max(a.min(b)), far.min(a.max(b)));
        }
        let depth = if near <= far {
            middle.clamp(near, far)
        } else {
            // It passes the box by: where it comes nearest.
            let off = |t: f64| -> f64 {
                (0..3).map(|k| (p[k] + d[k] * t - (p[k] + d[k] * t).clamp(lo[k], hi[k])).powi(2)).sum()
            };
            let reach = bounds.diagonal() + (from + sight * middle).distance(bounds.center());
            let (mut a, mut b) = (middle - reach, middle + reach);
            for _ in 0..100 {
                let third = (b - a) / 3.0;
                if off(a + third) <= off(b - third) { b -= third } else { a += third }
            }
            (a + b) / 2.0
        };
        let place = |k: usize| {
            let size = hi[k] - lo[k];
            if size > 1e-9 { ((p[k] + d[k] * depth - lo[k]) / size).clamp(0.0, 1.0) } else { 0.5 }
        };
        Some([place(0), place(1), place(2)])
    }

    /// The model point at a place on a face ([`PartIndex::place_on_face`]).
    pub(crate) fn point_on_face(&self, face: FaceId, place: [f64; 3]) -> Option<Vec3> {
        let (at, bounds) = self.faces.iter().find(|f| f.id == face)?.bounds;
        let size = bounds.max - bounds.min;
        Some(at.apply(bounds.min + Vec3::new(size.x * place[0], size.y * place[1], size.z * place[2])))
    }
}

/// For each entity, the tag of the first record that generated it.
fn origins<Id: Copy + Eq + std::hash::Hash>(
    history: &[HistoryRecord],
    generated: impl Fn(&HistoryRecord) -> Vec<Id>,
) -> HashMap<Id, String> {
    let mut out = HashMap::new();
    for r in history {
        for id in generated(r) {
            out.entry(id).or_insert_with(|| r.tag.as_str().to_owned());
        }
    }
    out
}

/// The role a fingerprint name gives an edge: its geometric class.
pub(crate) fn curve_role(curve: &Curve3) -> &'static str {
    match curve {
        Curve3::Line { .. } => "line",
        Curve3::Circle { .. } => "circle",
        Curve3::Arc { .. } | Curve3::Nurbs { .. } | Curve3::Polyline { .. } => "curve",
    }
}

fn surface_role(kind: SurfaceKind) -> &'static str {
    match kind {
        SurfaceKind::Plane => "plane",
        SurfaceKind::Cylinder => "cylinder",
        SurfaceKind::Cone => "cone",
        SurfaceKind::Sphere => "sphere",
        SurfaceKind::Torus => "torus",
        SurfaceKind::Spline => "spline",
        SurfaceKind::Other => "surface",
    }
}

/// Rounds to 0.1 micrometre so stored names stay short and stable across runs.
pub(crate) fn round(x: f64) -> f64 {
    let r = (x * 1e4).round() / 1e4;
    if r == 0.0 { 0.0 } else { r }
}

pub(crate) fn round_vec(p: Vec3) -> Vec3 {
    Vec3::new(round(p.x), round(p.y), round(p.z))
}

/// The name of the feature a reference came from, in the words of the part's interface
/// when the reference carries them ("Slot · Side" gives "Slot").
pub fn feature_name(r: &EntityRef) -> String {
    match r.role.split_once(" · ") {
        Some((feature, _)) => feature.to_owned(),
        None if r.feature.is_empty() => "an unknown feature".to_owned(),
        None => r.feature.clone(),
    }
}
