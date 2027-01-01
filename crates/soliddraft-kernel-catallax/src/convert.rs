//! Conversion of Catallax names, exact definitions and certified display data.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::OnceLock;

use crate::AppBody;
use catallax_recipe::{Origin, Role};
use catallax_shapes::{CurveKind as CatCurve, Surface, SurfaceKind as CatSurface};
use catallax_topology::Sense;
use soliddraft_kernel_api::*;

use crate::identity::{FaceKey, Keys, NamedEdgeKey, Told, VertexKey, same_surface};
use crate::query_error;

type CatFace = catallax_topology::FaceId;
type CatEdge = catallax_topology::EdgeId;
type CatVertex = catallax_topology::VertexId;

pub(super) struct Ids {
    pub faces: BTreeMap<CatFace, FaceId>,
    pub edges: BTreeMap<CatEdge, EdgeId>,
    pub vertices: BTreeMap<CatVertex, VertexId>,
    /// The exact identity keys, computed from `source` when a later body first needs
    /// them. A handed-over body's ids come from the kernel that built it instead.
    keys: std::sync::OnceLock<IdKeys>,
    source: Option<AppBody>,
    origins: BTreeMap<FaceId, Vec<Origin>>,
    /// The same origins in the interface's terms, by the caller's operation tags.
    pub face_origins: BTreeMap<FaceId, Vec<soliddraft_kernel_api::Origin>>,
    /// Each Catallax origin with its interface origin, kept for later bodies: a blend's
    /// edge is gone once the fillet has built, but its faces keep the name.
    named: HashMap<Origin, soliddraft_kernel_api::Origin>,
    edge_names: BTreeMap<EdgeId, String>,
    edge_origins: BTreeMap<EdgeId, [soliddraft_kernel_api::Origin; 2]>,
    vertex_names: BTreeMap<VertexId, String>,
    by_origin: Index<FaceId>,
    by_edge_name: Index<EdgeId>,
    by_vertex_name: Index<VertexId>,
    by_face_origins: Index<CatFace>,
}

/// The entities of a body by something that tells them apart, listed the first time one is
/// asked for: a body can have a hundred thousand, and each entity of the next body asks.
struct Index<I>(OnceLock<(Vec<I>, Lookup)>);

impl<I> Default for Index<I> {
    fn default() -> Self {
        Index(OnceLock::new())
    }
}

impl<I: Copy> Index<I> {
    /// Those of `items` that may have this key, in their order. The caller compares them.
    fn find<'a, 'k, K, L, F>(&'a self, key: &K, items: F) -> impl Iterator<Item = I> + use<'a, 'k, I, K, L, F>
    where
        K: Hash + ?Sized + 'k,
        L: Iterator<Item = (I, &'k K)>,
        F: FnOnce() -> L,
    {
        let (ids, places) = self.0.get_or_init(|| {
            let (ids, keys): (Vec<I>, Vec<&K>) = items().unzip();
            let places = Lookup::new(keys.into_iter().enumerate().map(|(place, key)| (key, place)));
            (ids, places)
        });
        places.places(key).map(|place| ids[place])
    }
}

/// Each entity's exact identity key, by interface id.
struct IdKeys {
    faces: Keyed<FaceId, FaceKey>,
    edges: Keyed<EdgeId, NamedEdgeKey>,
    vertices: Keyed<VertexId, VertexKey>,
}

/// Exact keys by id, and where the ones that may equal a key are.
struct Keyed<I, K> {
    keys: BTreeMap<I, K>,
    places: Index<I>,
}

impl<I: Copy + Ord, K: Told> Keyed<I, K> {
    fn new(keys: BTreeMap<I, K>) -> Self {
        Keyed { keys, places: Index::default() }
    }

    /// The first entity with this exact key.
    fn same(&self, key: &K) -> Option<I> {
        let told: OnceLock<Vec<K::By>> = OnceLock::new();
        let items = || {
            let told = told.get_or_init(|| self.keys.values().map(Told::by).collect());
            self.keys.keys().copied().zip(told)
        };
        self.places.find(&key.by(), items).find(|id| self.keys[id].same(key))
    }
}

/// Gives each Catallax entity of a new body its interface id.
trait Assign {
    fn face(&mut self, face: CatFace) -> FaceId;
    fn edge(&mut self, edge: CatEdge) -> EdgeId;
    fn vertex(&mut self, vertex: CatVertex) -> VertexId;
}

/// Ids carried over from a parent entity with the same exact key, else new ones.
struct ByKey<'a> {
    keys: Keys,
    parents: Vec<&'a IdKeys>,
    next: &'a mut u64,
    found: (BTreeMap<FaceId, FaceKey>, BTreeMap<EdgeId, NamedEdgeKey>, BTreeMap<VertexId, VertexKey>),
}

impl Assign for ByKey<'_> {
    fn face(&mut self, face: CatFace) -> FaceId {
        let key = self.keys.faces.remove(&face).expect("every named face has a key");
        let id = assign(&key, self.parents.iter().map(|p| &p.faces), self.next, FaceId::from_raw);
        self.found.0.insert(id, key);
        id
    }

    fn edge(&mut self, edge: CatEdge) -> EdgeId {
        let key = self.keys.edges.remove(&edge).expect("every named edge has a key");
        let id = assign(&key, self.parents.iter().map(|p| &p.edges), self.next, EdgeId::from_raw);
        self.found.1.insert(id, key);
        id
    }

    fn vertex(&mut self, vertex: CatVertex) -> VertexId {
        let key = self.keys.vertices.remove(&vertex).expect("every named vertex has a key");
        let id = assign(&key, self.parents.iter().map(|p| &p.vertices), self.next, VertexId::from_raw);
        self.found.2.insert(id, key);
        id
    }
}

/// Ids of a handed-over body: the handing kernel's id for each handle index, mapped to
/// the id this kernel gave the entity that kernel's id first named, else a new one. An
/// entity that kept its parent's id there keeps it here, with no exact key compared.
pub(super) struct Handed<'a> {
    pub faces: BTreeMap<u32, u64>,
    pub edges: BTreeMap<u32, u64>,
    pub vertices: BTreeMap<u32, u64>,
    /// The kernel instance that handed the body over; its ids mean nothing elsewhere.
    pub source: u64,
    pub seen: &'a mut BTreeMap<(u64, u64), u64>,
    pub next: &'a mut u64,
}

impl Handed<'_> {
    fn id(&mut self, theirs: Option<u64>) -> u64 {
        if let Some(ours) = theirs.and_then(|theirs| self.seen.get(&(self.source, theirs))) {
            return *ours;
        }
        *self.next += 1;
        if let Some(theirs) = theirs {
            self.seen.insert((self.source, theirs), *self.next);
        }
        *self.next
    }
}

impl Assign for Handed<'_> {
    fn face(&mut self, face: CatFace) -> FaceId {
        let theirs = self.faces.get(&face.index()).copied();
        FaceId::from_raw(self.id(theirs))
    }

    fn edge(&mut self, edge: CatEdge) -> EdgeId {
        let theirs = self.edges.get(&edge.index()).copied();
        EdgeId::from_raw(self.id(theirs))
    }

    fn vertex(&mut self, vertex: CatVertex) -> VertexId {
        let theirs = self.vertices.get(&vertex.index()).copied();
        VertexId::from_raw(self.id(theirs))
    }
}

fn assign<'a, I: Copy + Ord + 'a, K: Told + 'a>(
    key: &K,
    mut parents: impl Iterator<Item = &'a Keyed<I, K>>,
    next: &mut u64,
    wrap: impl Fn(u64) -> I,
) -> I {
    if let Some(id) = parents.find_map(|parent| parent.same(key)) {
        return id;
    }
    *next += 1;
    wrap(*next)
}

impl Ids {
    /// The faces whose Catallax origins include every origin of `support`, as a
    /// refusal names a face by the origins it was made from.
    pub(crate) fn faces_made_by(&self, support: &[Origin]) -> Vec<FaceId> {
        if support.is_empty() {
            return Vec::new();
        }
        self.origins.iter().filter(|(_, os)| support.iter().all(|o| os.contains(o))).map(|(id, _)| *id).collect()
    }

    /// Each interface id by its Catallax handle's index, which a hand-over keeps.
    pub fn by_index(
        &self,
    ) -> (BTreeMap<u32, FaceId>, BTreeMap<u32, EdgeId>, BTreeMap<u32, soliddraft_kernel_api::VertexId>) {
        (
            self.faces.iter().map(|(cat, id)| (cat.index(), *id)).collect(),
            self.edges.iter().map(|(cat, id)| (cat.index(), *id)).collect(),
            self.vertices.iter().map(|(cat, id)| (cat.index(), *id)).collect(),
        )
    }

    pub fn new(
        app: &AppBody,
        parents: &[&Ids],
        tags: &BTreeMap<String, OpTag>,
        next: &mut u64,
        selected_edges: &[EdgeId],
    ) -> Self {
        let mut by_key = ByKey {
            keys: Keys::new(app),
            parents: parents.iter().map(|p| p.keys()).collect(),
            next,
            found: (BTreeMap::new(), BTreeMap::new(), BTreeMap::new()),
        };
        let ids = Self::assigned(app, parents, tags, selected_edges, &mut by_key, None);
        let (faces, edges, vertices) = by_key.found;
        let keys = IdKeys { faces: Keyed::new(faces), edges: Keyed::new(edges), vertices: Keyed::new(vertices) };
        let _ = ids.keys.set(keys);
        ids
    }

    /// The ids of a handed-over body, assigned as [`Handed`] says. Its exact keys are
    /// computed from `app` only if a later body built here needs them.
    pub fn handed(
        app: &AppBody,
        parents: &[&Ids],
        tags: &BTreeMap<String, OpTag>,
        handed: &mut Handed<'_>,
        selected_edges: &[EdgeId],
    ) -> Self {
        Self::assigned(app, parents, tags, selected_edges, handed, Some(app.clone()))
    }

    fn assigned(
        app: &AppBody,
        parents: &[&Ids],
        tags: &BTreeMap<String, OpTag>,
        selected_edges: &[EdgeId],
        assign: &mut dyn Assign,
        source: Option<AppBody>,
    ) -> Self {
        let mut ids = Self {
            faces: BTreeMap::new(),
            edges: BTreeMap::new(),
            vertices: BTreeMap::new(),
            keys: std::sync::OnceLock::new(),
            source,
            origins: BTreeMap::new(),
            face_origins: BTreeMap::new(),
            named: HashMap::new(),
            edge_names: BTreeMap::new(),
            edge_origins: BTreeMap::new(),
            vertex_names: BTreeMap::new(),
            by_origin: Index::default(),
            by_edge_name: Index::default(),
            by_vertex_name: Index::default(),
            by_face_origins: Index::default(),
        };
        for face in app.names.faces.keys() {
            let origins = app.names.faces[face].clone();
            let id = assign.face(*face);
            ids.faces.insert(*face, id);
            // An origin whose role the interface cannot express is left out, never guessed.
            let mut named = Vec::new();
            for o in &origins {
                let Some(n) = named_origin_for_edges(o, parents, tags, selected_edges) else {
                    continue;
                };
                ids.named.entry(o.clone()).or_insert_with(|| n.clone());
                named.push(n);
            }
            named.sort();
            named.dedup();
            ids.face_origins.insert(id, named);
            ids.origins.insert(id, origins);
        }
        for (edge, name) in &app.names.edges {
            let id = assign.edge(*edge);
            ids.edges.insert(*edge, id);
            if let Some(name) = name {
                ids.edge_names.insert(id, serde_json::to_string(name).expect("edge name serializes"));
                let [a, b] = name.between();
                if let (Some(a), Some(b)) = (
                    named_origin_for_edges(a, parents, tags, selected_edges),
                    named_origin_for_edges(b, parents, tags, selected_edges),
                ) {
                    ids.edge_origins.insert(id, [a, b]);
                }
            }
        }
        for (vertex, name) in &app.names.vertices {
            let id = assign.vertex(*vertex);
            ids.vertices.insert(*vertex, id);
            if let Some(name) = name {
                ids.vertex_names.insert(id, serde_json::to_string(name).expect("vertex name serializes"));
            }
        }
        ids
    }

    /// The faces that carry a Catallax origin, in the order of their ids.
    fn faces_from<'a>(&'a self, origin: &'a Origin) -> impl Iterator<Item = FaceId> + 'a {
        let items = || self.origins.iter().flat_map(|(id, origins)| origins.iter().map(|origin| (*id, origin)));
        self.by_origin.find(origin, items).filter(move |id| self.origins[id].contains(origin))
    }

    /// The face that carries a Catallax origin, where only one does.
    pub(crate) fn only_face_from(&self, origin: &Origin) -> Option<FaceId> {
        let mut faces = self.faces_from(origin);
        faces.next().filter(|_| faces.next().is_none())
    }

    /// The faces with exactly these origins, in the order of their handles.
    pub fn faces_with<'a>(
        &'a self,
        origins: &'a [soliddraft_kernel_api::Origin],
    ) -> impl Iterator<Item = CatFace> + 'a {
        let items = || self.faces.iter().map(|(face, id)| (*face, self.face_origins[id].as_slice()));
        self.by_face_origins.find(origins, items).filter(move |face| self.face_origins[&self.faces[face]] == origins)
    }

    /// The edges with this name, in the order of their ids.
    fn edges_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = EdgeId> + 'a {
        let items = || self.edge_names.iter().map(|(id, name)| (*id, name.as_str()));
        self.by_edge_name.find(name, items).filter(move |id| self.edge_names[id] == *name)
    }

    /// The exact identity keys, computed from the body the first time they are needed.
    fn keys(&self) -> &IdKeys {
        self.keys.get_or_init(|| {
            let app = self.source.as_ref().expect("ids without keys keep their body");
            let mut keys = Keys::new(app);
            let faces = self.faces.iter().map(|(cat, id)| (*id, keys.faces.remove(cat).expect("a key per face")));
            let edges = self.edges.iter().map(|(cat, id)| (*id, keys.edges.remove(cat).expect("a key per edge")));
            let vertices =
                self.vertices.iter().map(|(cat, id)| (*id, keys.vertices.remove(cat).expect("a key per vertex")));
            IdKeys {
                faces: Keyed::new(faces.collect()),
                edges: Keyed::new(edges.collect()),
                vertices: Keyed::new(vertices.collect()),
            }
        })
    }

    pub fn record(&self, seq: u64, tag: &OpTag, op: OpKind, step: &str, parents: &[&Ids]) -> HistoryRecord {
        // A drafted face keeps its source origins on a new support, so it descends from
        // the face it tilts. Elsewhere a new support means a new face.
        let tilts = op == OpKind::Draft;
        let keys = self.keys();
        let faces =
            changes(self.faces.values().copied(), parents.iter().flat_map(|p| p.faces.values().copied()), |old| {
                let mut from = Vec::new();
                for p in parents {
                    let Some(origins) = p.origins.get(&old) else { continue };
                    let kept = |new: &FaceId| {
                        let key = p.keys().faces.keys.get(&old);
                        tilts || key.is_some_and(|k| same_surface(&k.support, &keys.faces.keys[new].support))
                    };
                    from.extend(origins.iter().flat_map(|origin| self.faces_from(origin)).filter(kept));
                }
                from
            });
        let edges =
            changes(self.edges.values().copied(), parents.iter().flat_map(|p| p.edges.values().copied()), |old| {
                let names = parents.iter().filter_map(|p| p.edge_names.get(&old));
                names.flat_map(|name| self.edges_named(name)).collect()
            });
        let vertices =
            changes(self.vertices.values().copied(), parents.iter().flat_map(|p| p.vertices.values().copied()), |_| {
                Vec::new()
            });
        let face_roles = self.face_roles(&faces.created, tag, op, step);
        HistoryRecord { seq, tag: tag.clone(), op, faces, edges, vertices, face_roles }
    }

    /// A handed-over body's record: the handing kernel's changes in this kernel's ids,
    /// through the map [`Handed`] kept, and the roles of its created faces named here.
    /// A change naming an entity this kernel never mapped is left out.
    pub fn handed_record(
        &self,
        theirs: &HistoryRecord,
        seen: &BTreeMap<(u64, u64), u64>,
        source: u64,
        seq: u64,
        tag: &OpTag,
        step: &str,
    ) -> HistoryRecord {
        fn mapped<I: Copy>(
            changes: &EntityChanges<I>,
            seen: &BTreeMap<(u64, u64), u64>,
            source: u64,
            raw: impl Fn(I) -> u64,
            wrap: impl Fn(u64) -> I,
        ) -> EntityChanges<I> {
            let ours = |id: I| seen.get(&(source, raw(id))).map(|ours| wrap(*ours));
            let ids = |list: &[I]| list.iter().filter_map(|id| ours(*id)).collect();
            EntityChanges {
                created: ids(&changes.created),
                modified: ids(&changes.modified),
                deleted: ids(&changes.deleted),
                split: changes
                    .split
                    .iter()
                    .filter_map(|split| Some(Split { from: ours(split.from)?, into: ids(&split.into) }))
                    .collect(),
            }
        }
        let faces = mapped(&theirs.faces, seen, source, FaceId::raw, FaceId::from_raw);
        let edges = mapped(&theirs.edges, seen, source, EdgeId::raw, EdgeId::from_raw);
        let vertices = mapped(&theirs.vertices, seen, source, VertexId::raw, VertexId::from_raw);
        let face_roles = self.face_roles(&faces.created, tag, theirs.op, step);
        HistoryRecord { seq, tag: tag.clone(), op: theirs.op, faces, edges, vertices, face_roles }
    }

    /// What each created face's origins from this step make it, in the interface's terms.
    fn face_roles(&self, created: &[FaceId], tag: &OpTag, op: OpKind, step: &str) -> Vec<FaceOrigin> {
        // A merged face keeps every origin this step gave it, so each one keeps its name.
        if op == OpKind::ScanFit {
            return created
                .iter()
                .flat_map(|face| {
                    self.face_origins[face]
                        .iter()
                        .filter(|origin| &origin.tag == tag)
                        .map(|origin| FaceOrigin { face: *face, role: origin.role.clone() })
                })
                .collect();
        }
        created
            .iter()
            .flat_map(|face| {
                let mut roles: Vec<_> = self.origins[face]
                    .iter()
                    .filter(|origin| {
                        origin.step.as_str() == step
                            || (matches!(op, OpKind::Pattern | OpKind::Mirror)
                                && origin
                                    .step
                                    .as_str()
                                    .strip_prefix(step)
                                    .is_some_and(|suffix| suffix.starts_with("_copy")))
                    })
                    .filter_map(|origin| Some(self.named.get(origin)?.role.clone()))
                    .collect();
                if roles.is_empty() {
                    roles.push(FaceRole::Other);
                }
                roles.into_iter().map(|role| FaceOrigin { face: *face, role })
            })
            .collect()
    }
}

/// `descendants` are the entities of the new body that come from an old one.
fn changes<I: Copy + Ord>(
    now: impl Iterator<Item = I>,
    before: impl Iterator<Item = I>,
    descendants: impl Fn(I) -> Vec<I>,
) -> EntityChanges<I> {
    let now: BTreeSet<_> = now.collect();
    let before: BTreeSet<_> = before.collect();
    let mut out = EntityChanges::default();
    let mut children = BTreeSet::new();
    for old in before.difference(&now) {
        let into: BTreeSet<_> = descendants(*old).into_iter().filter(|new| !before.contains(new)).collect();
        let into = Vec::from_iter(into);
        if into.is_empty() {
            out.deleted.push(*old);
        } else {
            children.extend(into.iter().copied());
            out.split.push(Split { from: *old, into });
        }
    }
    out.created = now.difference(&before).copied().filter(|n| !children.contains(n)).collect();
    out
}

pub(super) fn named_origin(
    origin: &Origin,
    parents: &[&Ids],
    tags: &BTreeMap<String, OpTag>,
) -> Option<soliddraft_kernel_api::Origin> {
    named_origin_for_edges(origin, parents, tags, &[])
}

pub(super) fn named_origin_for_edges(
    origin: &Origin,
    parents: &[&Ids],
    tags: &BTreeMap<String, OpTag>,
    selected_edges: &[EdgeId],
) -> Option<soliddraft_kernel_api::Origin> {
    if let Some(tag) = tags.get(&format!("{}__scan_origin", origin.step.as_str())) {
        let step = origin.step.as_str().split_once("_scan_").map_or("result", |(_, suffix)| suffix);
        let mut role = serde_json::to_value(&origin.role).ok()?;
        fn stable(value: &mut serde_json::Value, tags: &BTreeMap<String, OpTag>, tag: &OpTag) {
            match value {
                serde_json::Value::String(s) if tags.get(&format!("{s}__scan_origin")) == Some(tag) => {
                    *s = s.split_once("_scan_").map_or("result", |(_, suffix)| suffix).to_owned();
                }
                serde_json::Value::Array(a) => {
                    for value in a {
                        stable(value, tags, tag);
                    }
                }
                serde_json::Value::Object(o) => {
                    for value in o.values_mut() {
                        stable(value, tags, tag);
                    }
                }
                _ => {}
            }
        }
        stable(&mut role, tags, tag);
        return Some(soliddraft_kernel_api::Origin {
            tag: tag.clone(),
            role: FaceRole::Imported { key: format!("{step}:{role}") },
        });
    }
    if let Some((instance, source)) = crate::feature_pattern::instance(origin.step.as_str()) {
        let original = Origin { step: catallax_recipe::StepId::new(source).ok()?, role: origin.role.clone() };
        return Some(soliddraft_kernel_api::Origin {
            tag: tags.get(origin.step.as_str())?.clone(),
            role: FaceRole::FeatureCopy { instance, source: crate::feature_pattern::source_key(&original, tags)? },
        });
    }
    parents.iter().find_map(|parent| parent.named.get(origin)).cloned().or_else(|| {
        Some(soliddraft_kernel_api::Origin {
            tag: tags.get(origin.step.as_str())?.clone(),
            role: face_role(&origin.role, parents, selected_edges)?,
        })
    })
}

/// The interface's role for a Catallax role, when the interface has one.
fn face_role(role: &Role, parents: &[&Ids], selected_edges: &[EdgeId]) -> Option<FaceRole> {
    match role {
        Role::Start => Some(FaceRole::StartCap),
        Role::End => Some(FaceRole::EndCap),
        Role::Side { segment, path } => {
            segment.as_str().strip_prefix('l').and_then(|s| s.split_once('s')).and_then(|(a, b)| {
                Some(FaceRole::Side {
                    loop_index: a.parse().ok()?,
                    segment: b.parse().ok()?,
                    path: path.as_ref().map(|p| p.as_str().to_owned()),
                })
            })
        }
        Role::Envelope { path } => Some(FaceRole::Envelope { path: path.as_str().to_owned() }),
        Role::Hole { at, part } => at
            .as_str()
            .strip_prefix('h')
            .and_then(|i| i.parse().ok())
            .map(|placement| FaceRole::Hole { placement, part: hole_part(*part) }),
        Role::Blend { edge } | Role::Bevel { edge } => {
            let name = serde_json::to_string(edge).expect("edge name serializes");
            let candidates: BTreeSet<_> = parents.iter().flat_map(|p| p.edges_named(&name)).collect();
            // A shared origin pair names both generators. Keep the caller's selected
            // edge as the blend source instead of taking the first matching handle.
            let selected: Vec<_> = candidates.iter().filter(|id| selected_edges.contains(id)).copied().collect();
            let edge = match selected.as_slice() {
                [edge] => Some(*edge),
                [] if candidates.len() == 1 => candidates.first().copied(),
                _ => None,
            };
            edge.map(|edge| FaceRole::Blend { edge })
        }
        Role::Corner { vertex } => parent_vertex(vertex, parents).map(|vertex| FaceRole::Corner { vertex }),
        // A shell keeps its wall thickness round a concave edge or vertex with these.
        // They are offsets of the input, never blends.
        Role::Round { edge } => {
            let name = serde_json::to_string(edge).expect("edge name serializes");
            let candidates: BTreeSet<_> = parents.iter().flat_map(|p| p.edges_named(&name)).collect();
            match candidates.len() {
                1 => candidates.first().map(|edge| FaceRole::ShellRound { edge: *edge }),
                _ => None,
            }
        }
        Role::Rim { edge } => {
            let name = serde_json::to_string(edge).expect("edge name serializes");
            let candidates: BTreeSet<_> = parents.iter().flat_map(|p| p.edges_named(&name)).collect();
            (candidates.len() == 1).then(|| FaceRole::Rim { edge: *candidates.first().unwrap() })
        }
        Role::RoundCorner { vertex } => parent_vertex(vertex, parents).map(|vertex| FaceRole::ShellCorner { vertex }),
        Role::Inner { of } | Role::Offset { of } => {
            parent_face(of, parents).map(|(face, origin)| FaceRole::Offset { face, origin })
        }
        Role::Copy { instance, of } => {
            parent_face(of, parents).map(|(face, origin)| FaceRole::Copy { instance: *instance, face, origin })
        }
        Role::Imported { key } => Some(FaceRole::Imported { key: key.clone() }),
        Role::Cut => Some(FaceRole::Cut),
        Role::Form { face } => u32::try_from(*face).ok().map(|face| FaceRole::Form { face }),
        _ => None,
    }
}

/// The first input face with this origin, and the origin's place among those the interface gives
/// that face. One the interface has no name for comes after them.
fn parent_face(of: &Origin, parents: &[&Ids]) -> Option<(FaceId, u32)> {
    parents.iter().find_map(|parent| {
        let face = parent.faces_from(of).next()?;
        let named = &parent.face_origins[&face];
        let place = parent.named.get(of).and_then(|of| named.iter().position(|origin| origin == of));
        Some((face, place.unwrap_or(named.len()) as u32))
    })
}

/// The input vertex a Catallax vertex name stands for.
fn parent_vertex(vertex: &catallax_recipe::VertexName, parents: &[&Ids]) -> Option<VertexId> {
    let name = serde_json::to_string(vertex).expect("vertex name serializes");
    parents.iter().find_map(|p| {
        let items = || p.vertex_names.iter().map(|(id, name)| (*id, name));
        p.by_vertex_name.find(&name, items).find(|id| p.vertex_names[id] == name)
    })
}

fn hole_part(part: catallax_recipe::HolePart) -> HolePart {
    use catallax_recipe::HolePart as P;
    match part {
        P::Start => HolePart::Start,
        P::Entry => HolePart::Entry,
        P::CounterboreWall => HolePart::CounterboreWall,
        P::CounterboreFloor => HolePart::CounterboreFloor,
        P::Countersink => HolePart::Countersink,
        P::Wall => HolePart::Wall,
        P::Floor => HolePart::Floor,
        P::Tip => HolePart::Tip,
    }
}

pub(super) fn midpoint(value: &catallax_measure::Enclosure) -> f64 {
    ((&value.lo + &value.hi) / catallax_numbers::Rational::from_i64(2)).to_f64_nearest()
}

/// A value to a double's precision. `Real::to_f64` is the midpoint of a cached enclosure,
/// kept for display, and for an irrational such as a draft's slope it is wrong in its
/// first digits.
pub(super) fn nearest(value: &catallax_numbers::Real) -> Result<f64, catallax_numbers::Refusal> {
    use catallax_numbers::{Decider, Rational};
    match value.rational_ref() {
        Some(exact) => Ok(exact.to_f64_nearest()),
        None => {
            let width = Rational::from_i64(1) / Rational::from_i64(1 << 60);
            Ok(Decider::default().enclose(value, &width)?.mid().to_f64_nearest())
        }
    }
}

/// A point, to a double's precision.
pub(super) fn position(p: &catallax_shapes::Point3) -> Result<Vec3, catallax_numbers::Refusal> {
    Ok(Vec3::new(nearest(&p.x)?, nearest(&p.y)?, nearest(&p.z)?))
}

/// What a face lies on, to a double's precision.
pub(super) fn face_form(surface: &Surface) -> Result<Form, catallax_numbers::Refusal> {
    let unit = |v: &catallax_shapes::Vector3| -> Result<Option<Vec3>, catallax_numbers::Refusal> {
        Ok(Vec3::new(nearest(&v.x)?, nearest(&v.y)?, nearest(&v.z)?).normalized())
    };
    Ok(match surface {
        Surface::Plane(p) => {
            unit(&p.normal)?.zip(Some(position(&p.origin)?)).map(|(normal, point)| Form::Plane { point, normal })
        }
        Surface::Cylinder(c) => {
            let (point, radius) = (position(&c.origin)?, nearest(&c.radius_sq)?.sqrt());
            unit(&c.axis)?.map(|direction| Form::Cylinder { point, direction, radius })
        }
        Surface::Cone(c) => {
            unit(&c.axis)?.zip(Some(position(&c.apex)?)).map(|(direction, apex)| Form::Cone { apex, direction })
        }
        Surface::Sphere(s) => Some(Form::Sphere { centre: position(&s.center)?, radius: nearest(&s.radius)? }),
        _ => None,
    }
    .unwrap_or(Form::Other))
}

/// A plane's origin and normal, to a double's precision.
fn plane_vectors(plane: &catallax_shapes::Plane) -> Result<(Vec3, Vec3), catallax_numbers::Refusal> {
    let (o, n) = (&plane.origin, &plane.normal);
    Ok((
        Vec3::new(nearest(&o.x)?, nearest(&o.y)?, nearest(&o.z)?),
        Vec3::new(nearest(&n.x)?, nearest(&n.y)?, nearest(&n.z)?),
    ))
}

/// Control points this close to a plane, for their size, are on it: files round them.
const LEVEL: f64 = 1e-9;

/// A point and the normal of a spline sheet that is flat. `net` is its control points, u first,
/// and the normal is that of its u and v. It is flat where all of them stand within `within` of
/// one plane, or as near as rounding puts them, and no part of the net is turned over. The sheet
/// lies among its control points, so it is as flat as they are.
pub(super) fn level(net: &[Vec<Vec3>], within: f64) -> Option<(Vec3, Vec3)> {
    // The diagonals of a cell, crossed, give twice its area the way u and v turn.
    let cells: Vec<Vec3> = net
        .windows(2)
        .flat_map(|rows| {
            let pairs = rows[0].windows(2).zip(rows[1].windows(2));
            pairs.map(|(near, far)| (far[1] - near[0]).cross(near[1] - far[0]))
        })
        .collect();
    let normal = cells.iter().fold(Vec3::ZERO, |sum, cell| sum + *cell).normalized()?;
    let points: Vec<Vec3> = net.iter().flatten().copied().collect();
    let size = points.iter().fold(0.0, |size: f64, p| size.max(p.length()));
    let centre = points.iter().fold(Vec3::ZERO, |sum, p| sum + *p) * (1.0 / points.len() as f64);
    let within = within.max(LEVEL * size);
    let flat = points.iter().all(|p| (*p - centre).dot(normal).abs() <= within)
        && cells.iter().all(|cell| cell.dot(normal) >= -LEVEL * size * size);
    flat.then_some((centre, normal))
}

/// A point and the normal of a flat surface: a plane, or a spline sheet that is one.
fn flat(surface: &Surface, within: f64) -> Result<Option<(Vec3, Option<Vec3>)>, catallax_numbers::Refusal> {
    Ok(match surface {
        Surface::Plane(plane) => {
            let (origin, normal) = plane_vectors(plane)?;
            Some((origin, normal.normalized()))
        }
        Surface::BSpline(support) => {
            // A sheet read from a file is kept as one patch, or as charts of one surface.
            let spline = match support {
                catallax_shapes::SplineSupport::RationalPatch(patch) => patch.carrier(),
                catallax_shapes::SplineSupport::RationalAtlas(atlas) => atlas.source(),
                _ => return Ok(None),
            };
            let points = spline.controls().iter().map(position).collect::<Result<Vec<_>, _>>()?;
            let net: Vec<Vec<Vec3>> = points.chunks(spline.control_count()[1]).map(<[Vec3]>::to_vec).collect();
            level(&net, within).map(|(point, normal)| (point, Some(normal)))
        }
        Surface::Charted(catallax_shapes::ChartedSurface::Spline(spline)) => {
            let count = spline.control_count();
            if count[0] < 2 || count[1] < 2 {
                return Ok(None);
            }
            let points = spline.controls().iter().map(position).collect::<Result<Vec<_>, _>>()?;
            let net: Vec<Vec<Vec3>> = points.chunks(count[1]).map(<[Vec3]>::to_vec).collect();
            level(&net, within).map(|(point, normal)| (point, Some(normal)))
        }
        _ => None,
    })
}

/// A planar face's supporting point and outward unit normal. A spline sheet is a plane where it
/// is flat within `within` millimetres.
pub(super) fn outward_plane(
    surface: &Surface,
    sense: Sense,
    within: f64,
) -> Result<(Option<Vec3>, Option<Vec3>), catallax_numbers::Refusal> {
    let Some((origin, normal)) = flat(surface, within)? else { return Ok((None, None)) };
    Ok((Some(origin), normal.map(|n| if sense == Sense::Same { n } else { -n })))
}

/// A face's supporting point, outward normal and surface kind, with its flat check read once.
pub(super) fn plane_and_kind(
    surface: &Surface,
    sense: Sense,
    within: f64,
) -> Result<(Option<Vec3>, Option<Vec3>, SurfaceKind), catallax_numbers::Refusal> {
    let plane = flat(surface, within)?;
    let (origin, normal) = match &plane {
        Some((origin, normal)) => (Some(*origin), normal.map(|n| if sense == Sense::Same { n } else { -n })),
        None => (None, None),
    };
    let kind = match surface.kind() {
        CatSurface::Plane => SurfaceKind::Plane,
        CatSurface::BSpline | CatSurface::Spline if plane.is_some() => SurfaceKind::Plane,
        CatSurface::Spline => SurfaceKind::Spline,
        CatSurface::Extruded if extruded_circle(surface).is_some() => SurfaceKind::Cylinder,
        CatSurface::Cylinder => SurfaceKind::Cylinder,
        CatSurface::Cone => SurfaceKind::Cone,
        CatSurface::Sphere => SurfaceKind::Sphere,
        CatSurface::Torus => SurfaceKind::Torus,
        CatSurface::BSpline => SurfaceKind::Spline,
        _ => SurfaceKind::Other,
    };
    Ok((origin, normal, kind))
}

/// A circle swept along its normal is a cylinder, wherever the file wrote it as a charted sweep.
fn extruded_circle(surface: &Surface) -> Option<(&catallax_shapes::Circle, &catallax_shapes::Vector3)> {
    let Surface::Charted(catallax_shapes::ChartedSurface::Extruded(extruded)) = surface else { return None };
    let catallax_shapes::Curve::Circle(circle) = extruded.curve() else { return None };
    let along = extruded.direction();
    let cross = along.cross(&circle.normal);
    let small = [&cross.x, &cross.y, &cross.z].into_iter().all(|value| {
        value.rational_ref().map_or_else(
            || {
                nearest(value)
                    .is_ok_and(|x| x.abs() <= 1e-12 * nearest(&along.x).map(|x| x.abs()).unwrap_or(1.0).max(1.0))
            },
            |value| value.is_zero(),
        )
    });
    small.then_some((circle, along))
}

/// A circular cylinder's axis and radius, as the nearest doubles.
fn cylinder_axis(surface: &Surface) -> Result<Option<FaceAxis>, catallax_numbers::Refusal> {
    if let Surface::Cylinder(cylinder) = surface {
        let (o, a) = (&cylinder.origin, &cylinder.axis);
        let direction = Vec3::new(nearest(&a.x)?, nearest(&a.y)?, nearest(&a.z)?).normalized();
        return Ok(direction.map(|direction| FaceAxis {
            point: Vec3::new(nearest(&o.x).unwrap_or(0.0), nearest(&o.y).unwrap_or(0.0), nearest(&o.z).unwrap_or(0.0)),
            direction,
            radius: cylinder.radius_sq.to_f64().sqrt(),
        }));
    }
    let Some((circle, along)) = extruded_circle(surface) else { return Ok(None) };
    let direction = Vec3::new(nearest(&along.x)?, nearest(&along.y)?, nearest(&along.z)?).normalized();
    Ok(direction.map(|direction| FaceAxis {
        point: Vec3::new(
            nearest(&circle.center.x).unwrap_or(0.0),
            nearest(&circle.center.y).unwrap_or(0.0),
            nearest(&circle.center.z).unwrap_or(0.0),
        ),
        direction,
        radius: circle.radius_sq.to_f64().sqrt(),
    }))
}

pub(super) fn surface_kind(surface: &Surface, within: f64) -> SurfaceKind {
    plane_and_kind(surface, Sense::Same, within).map(|(_, _, kind)| kind).unwrap_or(SurfaceKind::Other)
}

/// Read the producer's bound, never infer accuracy from the display mesh or area.
fn face_accuracy(surface: &Surface) -> FaceAccuracy {
    use catallax_shapes::SplineSupport;
    let bound = match surface {
        Surface::BSpline(support) => match support {
            SplineSupport::EllipticOffset(fit) => Some(&fit.bound().upper),
            SplineSupport::RollingEnvelope(fit) => Some(&fit.bound().upper),
            SplineSupport::RollingSaddle(fit) => Some(&fit.bound().upper),
            SplineSupport::RollingSphere(fit) => Some(&fit.bound().upper),
            SplineSupport::SplineFillet(fit) => Some(&fit.bound().upper),
            SplineSupport::BezierExtrusion(_)
            | SplineSupport::RollingPipe(_)
            | SplineSupport::ObliqueDraft(_)
            | SplineSupport::LinearFillet(_)
            | SplineSupport::RollingMitre(_)
            | SplineSupport::RationalPatch(_)
            | SplineSupport::RationalAtlas(_) => None,
            _ => return FaceAccuracy::Unknown,
        },
        _ => None,
    };
    match bound {
        Some(bound) => FaceAccuracy::Fitted { max_deviation_mm: crate::step::f64_up(bound) },
        None => FaceAccuracy::Exact,
    }
}

// A fitted blend's rails and the faces they trim have no single-entity proof, and a piece
// of a rational patch that other edges trim, such as the end of an extrusion up to a spline
// face, has no exact measure. Those entities keep their display estimates, as an unproven
// topology does.
fn display_only(error: &catallax_numbers::Refusal) -> bool {
    matches!(error.code, "measure.unsupported-surface" | "numbers.geometric-gap-unproven")
}

/// A face whose exact area Catallax cannot enclose: a fillet's cap cut without the derivatives
/// an exact area needs, such as a cap tangent along a ruled loft, or a spline face the measure
/// cannot enclose within its budget. Its rendering mesh is still measured, so the display view
/// takes the mesh's area, as it takes its centre.
fn area_unresolved(error: &catallax_numbers::Refusal) -> bool {
    matches!(error.code, "intersect.fillet-cut-derivative" | "measure.budget-exhausted")
        || error.code == catallax_shapes::SPLINE_FILLET_CUT
}

// A face's display area and area-weighted centre.
fn display_face(positions: &[[f64; 3]], triangles: &[catallax_mesh::Triangle]) -> (f64, Vec3) {
    let mut weight_sum = 0.0;
    let mut center = Vec3::ZERO;
    for t in triangles {
        let [a, b, c] = t.vertices.map(|v| Vec3::from(positions[v]));
        let weight = (b - a).cross(c - a).length() * 0.5;
        weight_sum += weight;
        center = center + (a + b + c) * (weight / 3.0);
    }
    (weight_sum, center * (1.0 / weight_sum))
}

fn bounds(points: impl Iterator<Item = Vec3>, padding: f64) -> Aabb {
    let mut min = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut max = -min;
    let mut any = false;
    for p in points {
        any = true;
        min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
        max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
    }
    let pad = Vec3::new(padding, padding, padding);
    if any { Aabb { min: min - pad, max: max + pad } } else { Aabb { min: Vec3::ZERO, max: Vec3::ZERO } }
}

fn enclosed(value: &[catallax_measure::Enclosure; 3]) -> Vec3 {
    Vec3::from(value.each_ref().map(midpoint))
}

fn proven_box(b: &catallax_measure::BoundingBox) -> Aabb {
    let f = |v: &[catallax_numbers::Rational; 3]| Vec3::from(v.each_ref().map(|x| x.to_f64_nearest()));
    Aabb { min: f(&b.min), max: f(&b.max) }
}

/// Faces, edges and vertices. Face areas are proven. Without `proven`, centroids, face
/// and body boxes, edge lengths and midpoints are read from the display mesh, so a
/// rebuild or a display never waits for a measurement. With it, they are Catallax's
/// proven measures, for an explicit measurement request. Edge boxes are the edge's
/// display polyline grown by its chord error either way, so they enclose the edge.
pub(super) fn topology(
    app: &AppBody,
    ids: &Ids,
    mesh: &catallax_mesh::Mesh,
    proven: bool,
    areas: Option<&super::face_areas::Query<'_>>,
) -> KernelResult<Topology> {
    topology_view(
        app,
        ids,
        TopologyMesh {
            positions: &mesh.positions,
            triangles: &mesh.triangles,
            faces: mesh.faces.iter().map(|f| (f.face, f.triangles.clone())).collect(),
            edges: mesh
                .edges
                .iter()
                .map(|e| (e.edge, e.vertices.as_slice(), e.max_chord_error.to_f64_nearest()))
                .collect(),
            chord: catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest(),
        },
        proven,
        areas,
    )
}

pub(super) fn rendering_topology(
    app: &AppBody,
    ids: &Ids,
    geometry: &catallax_mesh::PreviewMesh,
    areas: Option<&super::face_areas::Query<'_>>,
) -> KernelResult<Topology> {
    let chord = catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest();
    topology_view(
        app,
        ids,
        TopologyMesh {
            positions: &geometry.positions,
            triangles: &geometry.triangles,
            faces: geometry.faces.iter().map(|f| (f.face, f.triangles.clone())).collect(),
            edges: geometry.edges.iter().map(|e| (e.edge, e.vertices.as_slice(), chord)).collect(),
            chord,
        },
        false,
        areas,
    )
}

/// The edges round a face, one for each time the boundary runs along it.
fn coedges<'a>(
    model: &'a catallax_topology::Model,
    face: &'a catallax_topology::Face,
) -> impl Iterator<Item = CatEdge> + 'a {
    face.loops
        .iter()
        .flat_map(|l| match model.loop_(*l) {
            catallax_topology::Loop::Coedges(uses) => uses.as_slice(),
            _ => &[],
        })
        .map(|used| model.coedge(*used).edge)
}

struct TopologyMesh<'a> {
    positions: &'a [[f64; 3]],
    triangles: &'a [catallax_mesh::Triangle],
    faces: Vec<(CatFace, std::ops::Range<usize>)>,
    edges: Vec<(CatEdge, &'a [usize], f64)>,
    chord: f64,
}

fn topology_view(
    app: &AppBody,
    ids: &Ids,
    mesh: TopologyMesh<'_>,
    proven: bool,
    areas: Option<&super::face_areas::Query<'_>>,
) -> KernelResult<Topology> {
    let model = &app.checkpoint.built().model;
    let chord = mesh.chord;
    let accuracy = catallax_measure::Accuracy::default();
    let query = |name: &str, e: catallax_numbers::Refusal| query_error(name, e);
    let mut faces = Vec::new();
    let mut adjacency: BTreeMap<CatEdge, Vec<FaceId>> = BTreeMap::new();
    let drawn: BTreeMap<CatEdge, &[usize]> = mesh.edges.iter().map(|(edge, vertices, _)| (*edge, *vertices)).collect();
    for (id, range) in &mesh.faces {
        let id = *id;
        let face = model.face(id);
        let triangles = &mesh.triangles[range.clone()];
        let (display_area, display_center) = display_face(mesh.positions, triangles);
        let area = match super::face_areas::measure(model, id, &accuracy, areas) {
            Ok(area) => area,
            Err(e) if display_only(&e) || (!proven && area_unresolved(&e)) => display_area,
            Err(e) => return Err(query("face_area", e)),
        };
        let measured = if proven {
            let centroid =
                super::numerical("face_centroid", |dec| catallax_measure::face_centroid(model, id, &accuracy, dec));
            let bbox = super::numerical("face_bounding_box", |dec| {
                catallax_measure::face_bounding_box(model, id, &accuracy, dec)
            });
            match (centroid, bbox) {
                (Ok(centroid), Ok(bbox)) => Some((enclosed(&centroid.value), proven_box(&bbox.value))),
                (Err(e), _) | (_, Err(e)) if display_only(&e) => None,
                (Err(e), _) => return Err(query("face_centroid", e)),
                (_, Err(e)) => return Err(query("face_bounding_box", e)),
            }
        } else {
            None
        };
        let (centroid, bbox) = match measured {
            Some(measured) => measured,
            None if display_area > 0.0 => {
                let bbox = bounds(triangles.iter().flat_map(|t| t.vertices).map(|v| mesh.positions[v].into()), chord);
                (display_center, bbox)
            }
            // A face thinner than the drawing can tell has no triangles. It lies along its edges.
            None => {
                let edges = coedges(model, face).filter_map(|edge| drawn.get(&edge));
                let rim: Vec<Vec3> = edges.flat_map(|edge| edge.iter()).map(|v| mesh.positions[*v].into()).collect();
                if rim.is_empty() {
                    return Err(KernelError::QueryFailed {
                        query: "topology".into(),
                        code: 0,
                        message: "Catallax display face has no triangles and no edges".into(),
                    });
                }
                let bbox = bounds(rim.iter().copied(), 0.0);
                ((bbox.min + bbox.max) * 0.5, bounds(rim.into_iter(), chord))
            }
        };
        let mut edges = Vec::new();
        for edge in coedges(model, face) {
            edges.push(ids.edges[&edge]);
            adjacency.entry(edge).or_default().push(ids.faces[&id]);
        }
        let surface = model.geom().surface(face.surface);
        let (on_plane, normal, kind) = plane_and_kind(surface, face.sense, 0.0).map_err(|e| query("face_plane", e))?;
        // A sketch on a planar face takes its plane's offset from the centroid, so an
        // estimate is moved onto the face's exact plane: an offset of a hair would make
        // the sketch miss faces it should meet.
        let centroid = match (normal, on_plane) {
            (Some(n), Some(origin)) if !proven => centroid + n * (origin.dot(n) - centroid.dot(n)),
            _ => centroid,
        };
        faces.push(FaceInfo {
            id: ids.faces[&id],
            surface: kind,
            accuracy: face_accuracy(surface),
            area,
            centroid,
            bbox,
            edges,
            normal,
            origins: ids.face_origins[&ids.faces[&id]].clone(),
        });
    }
    let mut edges = Vec::new();
    for (id, vertices, error) in &mesh.edges {
        let id = *id;
        let edge = model.edge(id);
        let points: Vec<Vec3> = vertices.iter().map(|v| mesh.positions[*v].into()).collect();
        let measured = if proven {
            let length =
                super::numerical("edge_length", |dec| catallax_measure::edge_length(model, id, &accuracy, dec));
            let middle =
                super::numerical("edge_midpoint", |dec| catallax_measure::edge_midpoint(model, id, &accuracy, dec));
            match (length, middle) {
                (Ok(length), Ok(middle)) => Some((midpoint(&length.value), enclosed(&middle.value))),
                (Err(e), _) | (_, Err(e)) if display_only(&e) => None,
                (Err(e), _) => return Err(query("edge_length", e)),
                (_, Err(e)) => return Err(query("edge_midpoint", e)),
            }
        } else {
            None
        };
        let (length, middle) = measured.unwrap_or_else(|| {
            let length = points.windows(2).map(|p| p[0].distance(p[1])).sum();
            let middle = if points.len() % 2 == 1 {
                points[points.len() / 2]
            } else {
                (points[points.len() / 2 - 1] + points[points.len() / 2]) * 0.5
            };
            (length, middle)
        });
        let curve = match model.geom().curve(edge.curve).kind() {
            CatCurve::Line => CurveKind::Line,
            CatCurve::Circle => CurveKind::Circle,
            CatCurve::Ellipse => CurveKind::Ellipse,
            _ => CurveKind::Other,
        };
        let vertices: BTreeSet<_> = [edge.start, edge.end].into_iter().flatten().map(|v| ids.vertices[&v]).collect();
        edges.push(EdgeInfo {
            id: ids.edges[&id],
            curve,
            length,
            midpoint: middle,
            bbox: bounds(points.into_iter(), *error),
            faces: adjacency.remove(&id).unwrap_or_default(),
            construction_origins: ids.edge_origins.get(&ids.edges[&id]).cloned(),
            vertices: vertices.into_iter().collect(),
        });
    }
    let mut ending = ending_at(&edges);
    let vertices: Vec<_> = ids
        .vertices
        .iter()
        .map(|(v, id)| VertexInfo {
            id: *id,
            position: model.geom().approx_point(model.vertex(*v).point).into(),
            edges: ending.remove(id).unwrap_or_default(),
        })
        .collect();
    let measured = if proven {
        match super::numerical("bounding_box", |dec| {
            catallax_measure::bounding_box(model, app.checkpoint.built().result, &accuracy, dec)
        }) {
            Ok(bbox) => Some(bbox.value.map(|b| proven_box(&b)).unwrap_or(Aabb { min: Vec3::ZERO, max: Vec3::ZERO })),
            Err(e) if display_only(&e) => None,
            Err(e) => return Err(query("bounding_box", e)),
        }
    } else {
        None
    };
    let (bbox, display_chord_height) = match measured {
        Some(bbox) => (bbox, None),
        None => (crate::approximate::around(&faces), Some(chord)),
    };
    Ok(Topology {
        kind: if app.is_surface() { BodyKind::Sheet } else { BodyKind::Solid },
        faces,
        edges,
        vertex_count: vertices.len(),
        vertices,
        bbox,
        display_chord_height,
        index: Default::default(),
    })
}

/// The edges that end at each vertex, in their order.
pub(super) fn ending_at(edges: &[EdgeInfo]) -> HashMap<VertexId, Vec<EdgeId>> {
    let mut ending: HashMap<VertexId, Vec<EdgeId>> = HashMap::new();
    for edge in edges {
        for vertex in &edge.vertices {
            ending.entry(*vertex).or_default().push(edge.id);
        }
    }
    ending
}

/// The exact facts of [`topology`]'s faces, read from the model with no mesh.
pub(super) fn face_carriers(app: &AppBody, ids: &Ids) -> KernelResult<Vec<FaceCarrier>> {
    let built = app.checkpoint.built();
    let model = &built.model;
    let carrier = |cat: CatFace| {
        let face = model.face(cat);
        let surface = model.geom().surface(face.surface);
        let (on_plane, normal, kind) =
            plane_and_kind(surface, face.sense, 0.0).map_err(|e| query_error("face_plane", e))?;
        let axis = cylinder_axis(surface).map_err(|e| query_error("face_axis", e))?;
        let id = ids.faces[&cat];
        Ok(FaceCarrier { id, surface: kind, normal, on_plane, axis, origins: ids.face_origins[&id].clone() })
    };
    model.faces_of_body(built.result).into_iter().map(carrier).collect()
}

pub(super) fn mesh(mesh: &catallax_mesh::Mesh, ids: &Ids, params: &TessellationParams) -> Mesh {
    let mut out = triangles(&mesh.positions, mesh.triangles.iter().map(|t| (t.vertices, ids.faces[&t.face])));
    if params.curve_angle_deg > 0.0 {
        out.unavailable_controls.push(
            "curve_angle_deg: Catallax bounds facet normals (surface_angle_deg) and chords, not the turn along an edge"
                .into(),
        );
    }
    for missing in &mesh.unavailable_controls {
        let name = match missing.control {
            catallax_mesh::MeshControl::AngularDeviation => "surface_angle_deg",
            catallax_mesh::MeshControl::EdgeLength => "max_edge_length",
            catallax_mesh::MeshControl::AspectRatio => "max_aspect_ratio",
        };
        out.unavailable_controls.push(format!("{name} on {}: {}", ids.faces[&missing.face], missing.reason));
    }
    out
}

/// An unproved preview for the screen, with no claimed bound on any control.
pub(super) fn preview(mesh: &catallax_mesh::PreviewMesh, ids: &Ids) -> Mesh {
    Mesh {
        unproved: true,
        ..triangles(&mesh.positions, mesh.triangles.iter().map(|t| (t.vertices, ids.faces[&t.face])))
    }
}

pub(super) fn triangles(positions: &[[f64; 3]], triangles: impl IntoIterator<Item = ([usize; 3], FaceId)>) -> Mesh {
    let mut out = Mesh::default();
    // Shading normals are display data, never a proof, so they come from the facets in
    // f64: each face's vertex takes the area-weighted sum of its triangles' normals.
    // Catallax winds every triangle toward its face's outward normal. Vertices are shared
    // within a face and kept apart across faces, so sharp edges stay sharp.
    let mut vertices = BTreeMap::new();
    let mut sums: Vec<Vec3> = Vec::new();
    for (triangle, face) in triangles {
        let points = triangle.map(|v| Vec3::from(positions[v]));
        let facet = (points[1] - points[0]).cross(points[2] - points[0]);
        for (vertex, point) in triangle.into_iter().zip(points) {
            let index = *vertices.entry((face, vertex)).or_insert_with(|| {
                out.positions.push([point.x as f32, point.y as f32, point.z as f32]);
                sums.push(Vec3::default());
                out.positions.len() as u32 - 1
            });
            sums[index as usize] = sums[index as usize] + facet;
            out.indices.push(index);
        }
        out.triangle_faces.push(face);
    }
    out.normals = sums
        .into_iter()
        .map(|sum| {
            let n = sum.normalized().unwrap_or(Vec3::Z);
            [n.x as f32, n.y as f32, n.z as f32]
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_net_turned_over_or_closed_on_itself_is_no_plane() {
        let row = |x: f64, ys: [f64; 2]| ys.map(|y| Vec3::new(x, y, 0.0)).to_vec();
        let net = [row(0.0, [0.0, 1.0]), row(1.0, [0.0, 1.0])];
        assert_eq!(level(&net, 0.0).unwrap().1, Vec3::Z);
        // The second cell runs back over the first, so the sheet has no one side.
        let folded = [row(0.0, [0.0, 1.0]), row(2.0, [0.0, 1.0]), row(1.0, [0.0, 1.0])];
        assert!(level(&folded, 0.0).is_none());
        // Round a whole turn the cells cancel, however near the points are to each other.
        let round = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0], [1.0, 0.0]];
        let round = round.map(|[x, y]| vec![Vec3::new(x, y, 0.0), Vec3::new(x, y, 1.0)]);
        assert!(level(&round, 0.0).is_none());
    }
}
