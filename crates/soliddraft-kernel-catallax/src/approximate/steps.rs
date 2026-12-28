//! What a step goes on from, and what it gives back, for a body known only within a tolerance.
//!
//! Such a body is an opened file: its faces, edges and corners with the tolerance stored on
//! each. An import is one as it was read, and Catallax gives the result of a cut, a join, a
//! hole, a round, a bevel, a pattern or a mirror back as one. The next step takes the file as
//! it stands, so nothing before it is built again. Any other body that is not exact is
//! written as such a file the first time a step asks for it.
//!
//! In the recipe of a step the body is an import, whose faces have their names in that file.
//! The names those stand for, with what made each face, are the ones the body here carries.

use catallax_features::TolerantEvaluation;
use catallax_import::tolerant::edit::EditSolid;
use catallax_import::tolerant::opened::{BodyView, OpenedStep};
use catallax_recipe::{EdgeName, Origin as Named, Role, StepId};
use catallax_topology::Model;

use super::*;

/// Corners this close are one corner, in a body and in what a step left of it.
const SAME_CORNER: f64 = 1e-6;

/// A corner this close to a surface is on it.
const ON_SURFACE: f64 = 1e-5;

/// Why a result that touches itself is refused, by the reason a part made here is refused for.
const TOUCHES: &str = "boolean.self-touching-shell: the result touches itself, with no thickness between";

/// Bodies of an opened file that are one body here.
pub(super) struct Opened {
    pub file: Arc<OpenedStep>,
    /// Their places in the file: one for an import, every piece for what a step made.
    pub bodies: Vec<usize>,
    /// The file as the step wrote it.
    pub written: Option<Arc<Vec<u8>>>,
}

impl Opened {
    /// The checked model of a healed import.
    pub fn healed(&self) -> Option<(&Model, catallax_topology::BodyId)> {
        match (&self.bodies[..], self.view(0)) {
            ([_], Some(BodyView::Certified { model, body })) => Some((model, body)),
            _ => None,
        }
    }

    /// The numerical definition of a body that has one.
    pub fn numerical(&self) -> Option<&NumericalBody> {
        match (&self.bodies[..], self.view(0)) {
            ([_], Some(BodyView::Numerical(body))) => Some(body),
            _ => None,
        }
    }

    /// The largest tolerance of the body, in millimetres.
    pub fn tolerance(&self) -> f64 {
        self.bodies.iter().map(|index| imported_tolerance(&self.file, *index)).fold(0.0, f64::max)
    }

    fn view(&self, place: usize) -> Option<BodyView<'_>> {
        self.file.body(*self.bodies.get(place)?)
    }
}

/// A face as its file gives it.
pub(super) struct OutlineFace {
    pub key: String,
    /// The edges round it, by their places in the outline.
    edges: Vec<usize>,
}

/// An edge as its file gives it.
pub(super) struct OutlineEdge {
    pub key: String,
    /// The corners at its ends, by their places in the outline.
    ends: Vec<usize>,
}

/// The faces, edges and corners of an opened body by its file's own statements.
#[derive(Default)]
pub(super) struct Outline {
    pub faces: Vec<OutlineFace>,
    pub edges: Vec<OutlineEdge>,
    pub vertices: Vec<(String, Vec3)>,
}

impl Outline {
    pub fn of(opened: &OpenedStep, bodies: &[usize]) -> Self {
        let mut outline = Outline::default();
        for index in bodies {
            match opened.body(*index) {
                Some(BodyView::Tolerant { import, body }) => outline.tolerant(import.bodies()[body].definition()),
                Some(BodyView::Numerical(body)) => outline.numerical(body.definition()),
                _ => {}
            }
        }
        outline
    }

    fn tolerant(&mut self, definition: &catallax_import::tolerant::TolerantBody) {
        let faces = || definition.shells().iter().flat_map(|shell| &shell.faces);
        let used: BTreeSet<usize> =
            faces().flat_map(|face| &face.loops).flat_map(|boundary| &boundary.edges).map(|usage| usage.edge).collect();
        let corners: BTreeSet<usize> = used
            .iter()
            .flat_map(|edge| definition.edges()[*edge].vertices)
            .chain(faces().flat_map(|face| &face.loops).filter_map(|boundary| boundary.vertex))
            .collect();
        let (first_edge, first_corner) = (self.edges.len(), self.vertices.len());
        let places = |used: &BTreeSet<usize>, first: usize| -> BTreeMap<usize, usize> {
            used.iter().enumerate().map(|(place, index)| (*index, first + place)).collect()
        };
        let (edges, vertices) = (places(&used, first_edge), places(&corners, first_corner));
        self.faces.extend(faces().map(|face| OutlineFace {
            key: face.name.clone(),
            edges: face.loops.iter().flat_map(|boundary| &boundary.edges).map(|usage| edges[&usage.edge]).collect(),
        }));
        self.edges.extend(used.iter().map(|edge| {
            let edge = &definition.edges()[*edge];
            OutlineEdge { key: edge.name.clone(), ends: edge.vertices.iter().map(|vertex| vertices[vertex]).collect() }
        }));
        self.vertices.extend(corners.iter().map(|vertex| {
            let vertex = &definition.vertices()[*vertex].source;
            (vertex.name.clone(), position(&vertex.point))
        }));
    }

    fn numerical(&mut self, definition: &catallax_app::NumericalDefinition) {
        let (first_edge, first_corner) = (self.edges.len(), self.vertices.len());
        self.faces.extend(definition.faces.iter().map(|face| OutlineFace {
            key: face.key.clone(),
            edges: face.loops.iter().flatten().map(|trim| first_edge + trim.edge).collect(),
        }));
        self.edges.extend(definition.edges.iter().map(|edge| OutlineEdge {
            key: edge.key.clone(),
            ends: edge.vertices.iter().map(|vertex| first_corner + vertex).collect(),
        }));
        self.vertices.extend(definition.vertices.iter().map(|v| (v.key.clone(), position(&v.position))));
    }

    fn corners(&self, edge: usize) -> Vec<Vec3> {
        self.edges[edge].ends.iter().map(|vertex| self.vertices[*vertex].1).collect()
    }
}

/// A body as the next step reads it: an opened file, and whose each of its faces is.
pub(crate) struct Input {
    pub file: Arc<OpenedStep>,
    /// The one solid of the file that is meant, where it holds others.
    pub only: Option<String>,
    /// The body's faces by their names in the file.
    faces: BTreeMap<String, FaceId>,
}

impl Input {
    /// An exact body that came from a file, as it would stand within a tolerance: for a step
    /// that has no exact construction on it.
    pub fn of_exact(solid: &crate::Solid) -> KernelResult<Self> {
        let built = solid.app.checkpoint.built();
        let written = on_request_allowance(RequestPolicy::Edit, "write_body", |dec| {
            EditSolid::of_model(&built.model, built.result, dec)?.publish(dec)
        })
        .map_err(|refusal| crate::query_error("write_body", refusal))?;
        // Faces that were made alike are listed in one order in the model and in the file.
        let mut alike: BTreeMap<&[Named], Vec<FaceId>> = BTreeMap::new();
        for face in built.model.faces_of_body(built.result) {
            alike.entry(built.model.face_origins(face)).or_default().push(solid.ids.faces[&face]);
        }
        let mut there: Vec<_> = written.origins.iter().collect();
        there.sort_by_key(|(name, _)| listed(name));
        let mut met: BTreeMap<&[Named], usize> = BTreeMap::new();
        let mut faces = BTreeMap::new();
        for (name, origins) in there {
            let Some(own) = alike.get(origins.as_slice()) else { continue };
            let place = met.entry(origins.as_slice()).or_default();
            faces.insert(name.clone(), *own.get(*place).unwrap_or(&own[0]));
            *place += 1;
        }
        Ok(Input { file: written.opened, only: None, faces })
    }

    /// The name of a picked edge for a step that goes on from the body as it stands, which the
    /// recipe has as `step`: the two `faces` it joins, in the order two setbacks go by, and a
    /// place on it.
    pub fn edge(&self, step: &StepId, edge: &EdgeInfo, faces: &[FaceId]) -> KernelResult<catallax_recipe::EdgeRef> {
        let name = |face: &FaceId| {
            let key = self.faces.iter().find_map(|(key, own)| (own == face).then_some(key))?;
            let named = Named { step: step.clone(), role: Role::Imported { key: key.clone() } };
            Some(crate::native::pattern(&named))
        };
        let [Some(a), Some(b)] = [faces.first().and_then(name), faces.get(1).and_then(name)] else {
            return Err(KernelError::InvalidInput("Pick an edge between two faces".into()));
        };
        let Vec3 { x, y, z } = edge.midpoint;
        Ok(catallax_recipe::EdgeRef { between: [a, b], touching: vec![], near: crate::native::exact_point([x, y, z]) })
    }
}

/// A body a step went on from as it stood, with the step that stands for it in the recipe.
pub(crate) struct Before {
    pub step: String,
    pub file: Arc<OpenedStep>,
    /// The one solid of the file that is meant, where it holds others.
    pub only: Option<String>,
    /// The body's faces by their names in the file, and by the names they have here.
    faces: BTreeMap<String, FaceId>,
    face_origins: BTreeMap<FaceId, Vec<Origin>>,
    topology: Arc<Topology>,
    accuracy: BodyAccuracy,
    /// How far off the file the body came from says its points may be, in millimetres.
    file_mm: Option<f64>,
}

impl Before {
    pub fn of(step: String, body: &Approximate) -> KernelResult<Self> {
        let input = body.input()?;
        Ok(Before {
            step,
            file: input.file.clone(),
            only: input.only.clone(),
            faces: input.faces.clone(),
            face_origins: body.face_origins.clone(),
            topology: body.topology()?,
            accuracy: body.accuracy(),
            file_mm: body.file_mm,
        })
    }

    /// An exact body that came from a file, as it would stand within a tolerance.
    pub fn of_exact(step: String, solid: &crate::Solid, topology: Arc<Topology>) -> KernelResult<Self> {
        let input = solid.standing()?;
        Ok(Before {
            step,
            file: input.file.clone(),
            only: None,
            faces: input.faces.clone(),
            face_origins: solid.ids.face_origins.clone(),
            topology,
            accuracy: BodyAccuracy::Tolerant,
            file_mm: None,
        })
    }

    /// Whether any of these points lies on the surface of a face. Yes where that cannot be read.
    fn holds(&self, face: FaceId, points: &[Vec3]) -> KernelResult<bool> {
        if let Some(info) = self.topology.face(face)
            && let Some(normal) = info.normal
        {
            return Ok(points.iter().any(|point| (*point - info.centroid).dot(normal).abs() <= ON_SURFACE));
        }
        let keys: BTreeSet<&String> = self.faces.iter().filter(|(_, own)| **own == face).map(|(key, _)| key).collect();
        let bodies = (0..self.file.bodies().len())
            .filter(|index| self.only.as_ref().is_none_or(|only| self.file.source().bodies()[*index].name() == only));
        on_request_allowance(RequestPolicy::Edit, "read_surfaces", |dec| {
            for index in bodies {
                let surfaces = imported::surfaces_of(&self.file, index, dec)?;
                let Some(surface) = keys.iter().find_map(|key| surfaces.get(*key)) else { continue };
                for point in points {
                    match surface.foot(*point, None, f64::INFINITY, dec)? {
                        Some(foot) if foot.point.distance(*point) > ON_SURFACE => {}
                        _ => return Ok(true),
                    }
                }
                return Ok(false);
            }
            Ok(true)
        })
        .map_err(|refusal| crate::query_error("read_surfaces", refusal))
    }
}

/// The number in a face's name, such as 17 in `#17/2`, and its piece, so that names sort as
/// their file lists them.
fn listed(key: &str) -> (u64, usize) {
    let (number, piece) = key.split_once('/').unwrap_or((key, "1"));
    (number.trim_start_matches('#').parse().unwrap_or(u64::MAX), piece.parse().unwrap_or(usize::MAX))
}

impl Approximate {
    /// The body as a step goes on from it, made the first time one asks.
    pub(crate) fn input(&self) -> KernelResult<Arc<Input>> {
        if let Some(input) = self.input.get() {
            return Ok(input.clone());
        }
        let input = Arc::new(self.as_input()?);
        Ok(self.input.get_or_init(|| input).clone())
    }

    fn as_input(&self) -> KernelResult<Input> {
        if self.kind() == BodyKind::Sheet {
            return Err(feature_after());
        }
        if let Geometry::Opened(opened) = &self.geometry
            && opened.healed().is_none()
        {
            let others = opened.bodies.len() < opened.file.bodies().len();
            let only = others.then(|| opened.file.source().bodies()[opened.bodies[0]].name().to_owned());
            return Ok(Input { file: opened.file.clone(), only, faces: self.faces.clone() });
        }
        let written = on_request_allowance(RequestPolicy::Edit, "write_body", |dec| {
            let healed = if let Geometry::Opened(opened) = &self.geometry { opened.healed() } else { None };
            let solid = match healed {
                Some((model, body)) => EditSolid::of_model(model, body, dec)?,
                None => {
                    let step = StepId::new("part").expect("a step name");
                    let origins =
                        |key: &str| vec![Named { step: step.clone(), role: Role::Imported { key: key.to_owned() } }];
                    let body = self.body().map_err(|_| Refusal::new(INCOMPLETE, "the body has no definition"))?;
                    EditSolid::of_numerical(body, &origins, dec)?
                }
            };
            solid.publish(dec)
        })
        .map_err(|refusal| crate::query_error("write_body", refusal))?;
        // The faces of the file by the face each is. A model gives the pieces of one face of
        // its own file one name, and both list them in one order.
        let mut pieces: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for (face, origins) in &written.origins {
            let key = origins.iter().find_map(|origin| match &origin.role {
                Role::Imported { key } => Some(key.clone()),
                _ => None,
            });
            pieces.entry(key.unwrap_or_default()).or_default().push(face);
        }
        let mut faces = BTreeMap::new();
        for (key, mut there) in pieces {
            there.sort_by_key(|face| listed(face));
            let mut here: Vec<&String> = match self.faces.get_key_value(&key) {
                Some((exactly, _)) if !matches!(self.geometry, Geometry::Opened(_)) => vec![exactly],
                _ => self.faces.keys().filter(|own| own.split('/').next() == Some(key.as_str())).collect(),
            };
            here.sort_by_key(|face| listed(face));
            for (place, face) in there.into_iter().enumerate() {
                if let Some(own) = here.get(place).or(here.first()) {
                    faces.insert(face.clone(), self.faces[*own]);
                }
            }
        }
        Ok(Input { file: written.opened, only: None, faces })
    }

    /// The name of a picked edge for a step that goes on from the body as it stands.
    pub(crate) fn standing_edge(
        &self,
        step: &StepId,
        body: BodyId,
        edge: EdgeId,
    ) -> KernelResult<catallax_recipe::EdgeRef> {
        let topology = self.topology()?;
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        self.input()?.edge(step, info, &self.sides(info))
    }

    /// The faces an edge joins, in the order two setbacks go by: by what the faces are, not by
    /// their places in a file that every step writes anew.
    pub(crate) fn sides(&self, edge: &EdgeInfo) -> Vec<FaceId> {
        let mut faces = edge.faces.clone();
        faces.sort_unstable();
        faces.dedup();
        faces.sort_by_key(|face| self.face_origins.get(face));
        faces
    }

    /// The plane a file states for a face, where the body has no definition of its own.
    pub(super) fn stated_plane(&self, face: FaceId, key: &str) -> KernelResult<Option<FacePlane>> {
        let Ok(reading) = self.reading() else { return Ok(None) };
        let Some(read) = reading.faces.iter().find(|read| read.key == key) else { return Ok(None) };
        let reading::Carrier::Plane { point, normal } = &read.carrier else { return Ok(None) };
        // The sense a file states can be against a surface that was turned over.
        let outward = self.topology()?.face(face).and_then(|info| info.normal);
        let along = outward.map_or(read.same_sense, |outward| outward.dot(reading::vec(normal)) > 0.0);
        Ok(Some((normal.clone(), point.clone(), along)))
    }
}

/// The names a step's result has here for the origins Catallax gives its faces.
struct Names<'a> {
    before: &'a [Before],
    exact: &'a [&'a convert::Ids],
    tags: &'a BTreeMap<String, OpTag>,
    selected: &'a [EdgeId],
}

impl Names<'_> {
    /// The face of a body before the step that an origin stands for, and which body.
    fn standing(&self, origin: &Named) -> Option<(usize, FaceId)> {
        let Role::Imported { key } = &origin.role else { return None };
        let place = self.before.iter().position(|before| before.step == origin.step.as_str())?;
        Some((place, *self.before[place].faces.get(key)?))
    }

    /// The one face before the step that a face with this origin was, if one is.
    fn was(&self, origin: &Named) -> Option<FaceId> {
        match self.standing(origin) {
            Some((_, face)) => Some(face),
            None => self.exact.iter().find_map(|ids| ids.only_face_from(origin)),
        }
    }

    fn origins(&self, place: usize, face: FaceId) -> &[Origin] {
        self.before[place].face_origins.get(&face).map_or(&[], Vec::as_slice)
    }

    fn named(&self, origin: &Named) -> Vec<Origin> {
        if let Some((place, face)) = self.standing(origin) {
            return self.origins(place, face).to_vec();
        }
        let own = |role| self.tags.get(origin.step.as_str()).map(|tag| Origin { tag: tag.clone(), role });
        match &origin.role {
            Role::Copy { instance, of } => {
                if let Some((place, face)) = self.standing(of) {
                    let names = self.origins(place, face).len().max(1) as u32;
                    let copy = |origin| own(FaceRole::Copy { instance: *instance, face, origin });
                    return (0..names).filter_map(copy).collect();
                }
            }
            Role::Blend { edge } | Role::Bevel { edge } => {
                if let Some(edge) = self.edge(edge) {
                    return own(FaceRole::Blend { edge }).into_iter().collect();
                }
            }
            _ => {}
        }
        convert::named_origin_for_edges(origin, self.exact, self.tags, self.selected).into_iter().collect()
    }

    /// The edge a round or a bevel was made on: the picked one between these faces.
    fn edge(&self, name: &EdgeName) -> Option<EdgeId> {
        let [a, b] = name.between();
        let ((place, a), (_, b)) = (self.standing(a)?, self.standing(b)?);
        let topology = &self.before[place].topology;
        let between: Vec<EdgeId> = topology
            .edges
            .iter()
            .filter(|edge| edge.faces.contains(&a) && edge.faces.contains(&b))
            .map(|edge| edge.id)
            .collect();
        let picked: Vec<EdgeId> = between.iter().copied().filter(|edge| self.selected.contains(edge)).collect();
        match (&picked[..], &between[..], self.selected) {
            ([edge], ..) | ([], [edge], _) | ([], _, [edge]) => Some(*edge),
            _ => None,
        }
    }
}

/// Corners by where they are, to find the one at a place.
struct Corners(HashMap<[i64; 3], Vec<(VertexId, Vec3)>>);

impl Corners {
    /// Wider than [`SAME_CORNER`], so a corner is in the cell of a place or in one beside it.
    const CELL: f64 = 1e-3;

    fn new<'a>(topologies: impl Iterator<Item = &'a Topology>) -> Self {
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        for vertex in topologies.flat_map(|topology| &topology.vertices) {
            cells.entry(Self::cell(vertex.position)).or_default().push((vertex.id, vertex.position));
        }
        Corners(cells)
    }

    fn cell(at: Vec3) -> [i64; 3] {
        [at.x, at.y, at.z].map(|v| (v / Self::CELL).round() as i64)
    }

    fn at(&self, at: Vec3) -> Option<VertexId> {
        let cell = Self::cell(at);
        let beside = (0..27).map(|i| [cell[0] + i % 3 - 1, cell[1] + i / 3 % 3 - 1, cell[2] + i / 9 - 1]);
        let near = beside.filter_map(|cell| self.0.get(&cell)).flatten();
        near.filter(|(_, own)| own.distance(at) <= SAME_CORNER)
            .min_by(|(_, a), (_, b)| a.distance(at).total_cmp(&b.distance(at)))
            .map(|(id, _)| *id)
    }
}

/// Whether the same corners are at these two sets of places.
fn same_places(a: &[Vec3], b: &[Vec3]) -> bool {
    let within = |a: &[Vec3], b: &[Vec3]| a.iter().all(|p| b.iter().any(|q| p.distance(*q) <= SAME_CORNER));
    a.len() == b.len() && within(a, b) && within(b, a)
}

/// A step on bodies known within a tolerance, as the names of its result are read.
pub(crate) struct Step<'a> {
    pub seq: u64,
    pub tag: &'a OpTag,
    pub op: OpKind,
    /// The bodies it went on from as they stood.
    pub before: &'a [Before],
    /// The exact bodies it went on from.
    pub exact: &'a [&'a convert::Ids],
    pub tags: &'a BTreeMap<String, OpTag>,
    pub selected: &'a [EdgeId],
}

impl Approximate {
    /// What a step made. A face, edge or corner the step left keeps its id, and a face has the
    /// names of every face it came from.
    pub(crate) fn made(
        evaluation: &TolerantEvaluation,
        step: &Step<'_>,
        next: &mut u64,
    ) -> KernelResult<(Self, HistoryRecord)> {
        let file = evaluation.opened().clone();
        let bodies: Vec<usize> = (0..file.bodies().len()).collect();
        let outline = Outline::of(&file, &bodies);
        if outline.faces.is_empty() {
            return Err(KernelError::Unsupported(NOTHING_LEFT.into()));
        }
        let names = Names { before: step.before, exact: step.exact, tags: step.tags, selected: step.selected };
        let mut id = || {
            *next += 1;
            *next
        };

        // The faces before the step that each face was, and how many each of those became.
        let mut were: Vec<Vec<FaceId>> = Vec::with_capacity(outline.faces.len());
        let mut became: BTreeMap<FaceId, Vec<usize>> = BTreeMap::new();
        for (place, face) in outline.faces.iter().enumerate() {
            let origins = evaluation.face_origins().get(&face.key).into_iter().flatten();
            let mut was: Vec<FaceId> = origins.filter_map(|origin| names.was(origin)).collect();
            was.sort_unstable();
            was.dedup();
            for old in &was {
                became.entry(*old).or_default().push(place);
            }
            were.push(was);
        }
        let mut faces = BTreeMap::new();
        let mut face_ids = Vec::with_capacity(outline.faces.len());
        let mut face_origins = BTreeMap::new();
        let mut face_changes = EntityChanges::default();
        for (place, face) in outline.faces.iter().enumerate() {
            let whole = were[place].iter().copied().find(|old| became[old].len() == 1);
            let own = whole.unwrap_or_else(|| FaceId::from_raw(id()));
            if were[place].is_empty() {
                face_changes.created.push(own);
            }
            let origins = evaluation.face_origins().get(&face.key).into_iter().flatten();
            let mut named: Vec<Origin> = origins.flat_map(|origin| names.named(origin)).collect();
            named.sort();
            named.dedup();
            faces.insert(face.key.clone(), own);
            face_ids.push(own);
            face_origins.insert(own, named);
        }
        let old_topologies = || step.before.iter().map(|before| &*before.topology);
        let old_faces = step
            .before
            .iter()
            .flat_map(|before| before.topology.faces.iter().map(|face| face.id))
            .chain(step.exact.iter().flat_map(|ids| ids.faces.values().copied()));
        for old in old_faces.collect::<BTreeSet<_>>() {
            let into: Vec<usize> = became.get(&old).cloned().unwrap_or_default();
            match into[..] {
                [place] if face_ids[place] == old => {
                    let info = old_topologies().find_map(|t| Some((t, t.face(old)?)));
                    let unchanged = info.is_some_and(|(topology, info)| {
                        let place_of = |id: &VertexId| topology.vertex(*id).map(|vertex| vertex.position);
                        let ends = |edges: &[EdgeId]| -> Vec<Vec3> {
                            let edges = edges.iter().filter_map(|edge| topology.edge(*edge));
                            let ends: BTreeSet<_> = edges.flat_map(|edge| edge.vertices.iter().copied()).collect();
                            ends.iter().filter_map(place_of).collect()
                        };
                        let edges: BTreeSet<usize> = outline.faces[place].edges.iter().copied().collect();
                        let corners: BTreeSet<usize> =
                            edges.iter().flat_map(|edge| outline.edges[*edge].ends.iter().copied()).collect();
                        let now: Vec<Vec3> = corners.iter().map(|corner| outline.vertices[*corner].1).collect();
                        let held: BTreeSet<EdgeId> = info.edges.iter().copied().collect();
                        edges.len() == held.len() && same_places(&now, &ends(&info.edges))
                    });
                    if !unchanged {
                        face_changes.modified.push(old);
                    }
                }
                [] => face_changes.deleted.push(old),
                // It was parted, or went into a face that kept another's id.
                _ => face_changes.split.push(Split { from: old, into: into.iter().map(|p| face_ids[*p]).collect() }),
            }
        }

        // An edge is the one between the same faces with the same ends.
        type Between = Vec<FaceId>;
        let mut old_edges: HashMap<Between, Vec<(EdgeId, Vec<Vec3>)>> = HashMap::new();
        for topology in old_topologies() {
            for edge in &topology.edges {
                let mut between = edge.faces.clone();
                between.sort_unstable();
                between.dedup();
                let ends = edge.vertices.iter().filter_map(|id| topology.vertex(*id)).map(|v| v.position).collect();
                old_edges.entry(between).or_default().push((edge.id, ends));
            }
        }
        let mut beside: Vec<Between> = vec![Vec::new(); outline.edges.len()];
        for (place, face) in outline.faces.iter().enumerate() {
            for edge in &face.edges {
                beside[*edge].push(were[place].first().copied().unwrap_or(face_ids[place]));
            }
        }
        let mut edges = BTreeMap::new();
        let mut edge_changes = EntityChanges::default();
        let mut kept_edges = BTreeSet::new();
        for (place, edge) in outline.edges.iter().enumerate() {
            let mut between = std::mem::take(&mut beside[place]);
            between.sort_unstable();
            between.dedup();
            let mut ends = outline.corners(place);
            ends.dedup_by(|a, b| a.distance(*b) <= SAME_CORNER);
            let same = old_edges.get(&between).into_iter().flatten().filter(|(_, own)| same_places(own, &ends));
            let same: Vec<EdgeId> = same.map(|(id, _)| *id).collect();
            // Two arcs of one circle have the same ends: neither is told from the other.
            let own = match same[..] {
                [old] if kept_edges.insert(old) => old,
                _ => {
                    let own = EdgeId::from_raw(id());
                    edge_changes.created.push(own);
                    own
                }
            };
            edges.insert(edge.key.clone(), own);
        }
        let corners = Corners::new(old_topologies());
        let mut vertices = BTreeMap::new();
        let mut vertex_changes = EntityChanges::default();
        let mut kept_vertices = BTreeSet::new();
        for (key, at) in &outline.vertices {
            let own = corners.at(*at).filter(|old| kept_vertices.insert(*old)).unwrap_or_else(|| {
                let own = VertexId::from_raw(id());
                vertex_changes.created.push(own);
                own
            });
            vertices.insert(key.clone(), own);
        }
        let exact_edges = step.exact.iter().flat_map(|ids| ids.edges.values().copied());
        let old = old_topologies().flat_map(|topology| topology.edges.iter().map(|edge| edge.id)).chain(exact_edges);
        edge_changes.deleted = old.filter(|old| !kept_edges.contains(old)).collect();
        let exact_vertices = step.exact.iter().flat_map(|ids| ids.vertices.values().copied());
        let old = old_topologies().flat_map(|topology| topology.vertices.iter().map(|v| v.id)).chain(exact_vertices);
        vertex_changes.deleted = old.filter(|old| !kept_vertices.contains(old)).collect();

        let mut face_roles = Vec::new();
        for face in &face_ids {
            let made = face_origins[face].iter().filter(|origin| &origin.tag == step.tag);
            let mut roles: Vec<FaceRole> = made.map(|origin| origin.role.clone()).collect();
            if roles.is_empty() && face_changes.created.contains(face) {
                roles.push(FaceRole::Other);
            }
            face_roles.extend(roles.into_iter().map(|role| FaceOrigin { face: *face, role }));
        }
        let record = HistoryRecord {
            seq: step.seq,
            tag: step.tag.clone(),
            op: step.op,
            faces: face_changes,
            edges: edge_changes,
            vertices: vertex_changes,
            face_roles,
        };
        let stated = stated_after(evaluation.tolerance_mm().to_f64_nearest(), step.before);
        // What is left of a file's faces is as far off as the file let it be.
        let file_mm = step.before.iter().filter_map(|before| before.file_mm).max_by(f64::total_cmp);
        let written = evaluation.step_bytes().map(|bytes| Arc::new(bytes.to_vec()));
        let made = Approximate {
            geometry: Geometry::Opened(Opened { file, bodies, written }),
            stated: Some(stated),
            fitted: None,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            input: OnceLock::new(),
            file_mm,
            facts: None,
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        };
        Ok((made, record))
    }
}

impl Approximate {
    /// Which piece of the body each of its faces is of.
    fn pieces(&self) -> BTreeMap<FaceId, usize> {
        let mut pieces = BTreeMap::new();
        if let Geometry::Opened(opened) = &self.geometry {
            for piece in &opened.bodies {
                for face in Outline::of(&opened.file, &[*piece]).faces {
                    pieces.extend(self.faces.get(&face.key).map(|own| (*own, *piece)));
                }
            }
        }
        pieces
    }

    /// How many pieces of the body have a point on them, as near as its display shows.
    fn pieces_at(&self, sample: &Sample, pieces: &BTreeMap<FaceId, usize>, at: Vec3) -> usize {
        let near = 2.0 * catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest();
        let mut found = BTreeSet::new();
        for triangle in &sample.triangles {
            let Some(piece) = self.faces.get(&triangle.face).and_then(|face| pieces.get(face)) else { continue };
            if !found.contains(piece)
                && from_triangle(at, triangle.vertices.map(|v| Vec3::from(sample.positions[v]))) <= near
            {
                found.insert(*piece);
            }
        }
        found.len()
    }

    /// Whether a round or a bevel goes past the far side of a face beside its edge: the face is gone,
    /// and the strip ends at a corner of the part instead of smoothly on a face. A round that takes
    /// up the face to its last bit still ends on it, and one that rolls on over a smooth joint, such
    /// as onto an older round above a low wall, ends on the face behind that. A bevel has its size
    /// on the face itself, so it needs some of it left, as on a part made here.
    fn runs_off(&self, step: &Step<'_>, record: &HistoryRecord, topology: &Topology) -> KernelResult<bool> {
        let blended = |face: FaceId| {
            record.face_roles.iter().any(|made| made.face == face && matches!(made.role, FaceRole::Blend { .. }))
        };
        for before in step.before {
            for edge in step.selected.iter().filter_map(|edge| before.topology.edge(*edge)) {
                let gone: Vec<FaceId> =
                    edge.faces.iter().copied().filter(|face| record.faces.deleted.contains(face)).collect();
                let strips = record.face_roles.iter().filter(|made| made.role == FaceRole::Blend { edge: edge.id });
                let sides: Vec<&EdgeInfo> = strips
                    .filter_map(|made| topology.face(made.face))
                    .flat_map(|face| &face.edges)
                    .filter_map(|side| topology.edge(*side))
                    .collect();
                if gone.is_empty() || sides.is_empty() {
                    continue;
                }
                if step.op == OpKind::Chamfer {
                    return Ok(true);
                }
                let ends: BTreeSet<VertexId> = sides.iter().flat_map(|side| side.vertices.iter().copied()).collect();
                let ends: Vec<Vec3> = ends.iter().filter_map(|end| Some(topology.vertex(*end)?.position)).collect();
                // Where the strip meets a face that is neither another strip nor beside the edge.
                let behind =
                    |side: &&EdgeInfo| side.faces.iter().any(|face| !blended(*face) && !edge.faces.contains(face));
                let behind: Vec<&EdgeInfo> = sides.into_iter().filter(behind).collect();
                for face in gone {
                    if !before.holds(face, &ends)? && !self.smooth_at(&behind)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Whether the two faces at one of these edges join smoothly there.
    fn smooth_at(&self, edges: &[&EdgeInfo]) -> KernelResult<bool> {
        /// The cosine of 2.5 degrees, for a middle read off a display.
        const SMOOTH: f64 = 0.999;
        on_request_allowance(RequestPolicy::Edit, "read_surfaces", |dec| {
            let surfaces = self.surfaces(dec)?;
            for edge in edges {
                let mut ways = Vec::new();
                for (key, _) in self.faces.iter().filter(|(_, face)| edge.faces.contains(face)) {
                    if let Some(surface) = surfaces.get(key)
                        && let Some(foot) = surface.foot(edge.midpoint, None, f64::INFINITY, dec)?
                    {
                        ways.extend(surface.outward(foot.at, dec));
                    }
                }
                if let [a, b] = ways[..]
                    && a.dot(b) >= SMOOTH
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .map_err(|refusal| crate::query_error("read_surfaces", refusal))
    }

    /// Refuses what a step made where the same step on a part made here is refused: a result that
    /// touches itself, so that a wall or a gap has no thickness there, and a round or a bevel that
    /// goes past the far side of a face beside its edge.
    pub(crate) fn judged(
        &self,
        evaluation: &TolerantEvaluation,
        step: &Step<'_>,
        record: &HistoryRecord,
    ) -> KernelResult<()> {
        let refused = |why: &str| Err(KernelError::Failed { op: step.op, code: 0, message: why.into() });
        let topology = match self.topology() {
            Ok(topology) => topology,
            Err(why) if stopped() => return Err(why),
            Err(_) if !evaluation.touches().is_empty() => return refused(TOUCHES),
            // It has no display to read, which is said where it is shown.
            Err(_) => return Ok(()),
        };
        // Two pieces may touch, as those of a part made here may. One piece may not touch itself.
        // Catallax lists a contact between two sheets of a boundary. Along an edge that was there
        // before, such as the seam of a bore, the two are one sheet with two edges in one place.
        let pieces = self.pieces();
        let of = |edge: &EdgeInfo| edge.faces.first().and_then(|face| pieces.get(face));
        let was = step.before.iter().any(|before| !doubled(&before.topology).is_empty());
        let doubled = doubled(&topology);
        if !was && doubled.iter().any(|[a, b]| of(a) == of(b)) {
            return refused(TOUCHES);
        }
        if !evaluation.touches().is_empty() {
            let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
            let two = |at: &[f64; 3]| self.pieces_at(&sample, &pieces, Vec3::from(*at)) > 1;
            if !evaluation.touches().iter().all(two) {
                return refused(TOUCHES);
            }
        }
        if matches!(step.op, OpKind::Fillet | OpKind::Chamfer) && self.runs_off(step, record, &topology)? {
            return refused(match step.op {
                OpKind::Fillet => "fillet.radius-too-large: the round runs past the far side of a face beside its edge",
                _ => "chamfer.unsupported-overflow: the bevel runs past the far side of a face beside its edge",
            });
        }
        Ok(())
    }
}

/// The edges of a body that lie on each other: it touches itself along them.
fn doubled(topology: &Topology) -> Vec<[&EdgeInfo; 2]> {
    let mut edges: Vec<&EdgeInfo> = topology.edges.iter().filter(|edge| edge.length > SAME_CORNER).collect();
    edges.sort_by(|a, b| a.midpoint.x.total_cmp(&b.midpoint.x));
    let same = |a: &EdgeInfo, b: &EdgeInfo| {
        a.midpoint.distance(b.midpoint) <= SAME_CORNER && (a.length - b.length).abs() <= SAME_CORNER
    };
    let mut pairs = Vec::new();
    for (place, edge) in edges.iter().enumerate() {
        let near = edges[place + 1..].iter().take_while(|other| other.midpoint.x - edge.midpoint.x <= SAME_CORNER);
        pairs.extend(near.filter(|other| same(edge, other)).map(|other| [*edge, *other]));
    }
    pairs
}

/// How far a point is from a triangle.
fn from_triangle(at: Vec3, [a, b, c]: [Vec3; 3]) -> f64 {
    let on_side = |a: Vec3, b: Vec3| {
        let along = b - a;
        let t = ((at - a).dot(along) / along.dot(along).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        (a + along * t).distance(at)
    };
    let sides = on_side(a, b).min(on_side(b, c)).min(on_side(c, a));
    let normal = (b - a).cross(c - a);
    let over = |from: Vec3, to: Vec3| (to - from).cross(at - from).dot(normal) >= 0.0;
    match normal.normalized() {
        Some(normal) if over(a, b) && over(b, c) && over(c, a) => (at - a).dot(normal).abs().min(sides),
        _ => sides,
    }
}

/// What a step's result states of its accuracy, with the tolerance its edges were measured to
/// hold. A part read from a file within its own tolerances goes on saying so, and one that
/// states a tolerance never states a smaller one after a step.
fn stated_after(measured: f64, before: &[Before]) -> BodyAccuracy {
    let mut widest = BodyAccuracy::Approximate { tolerance_mm: rounded_up(measured) };
    let number = |stated: &BodyAccuracy| match stated {
        BodyAccuracy::Approximate { tolerance_mm } => tolerance_mm.parse().unwrap_or(0.0),
        _ => f64::INFINITY,
    };
    for body in before {
        if number(&body.accuracy) >= number(&widest) {
            widest = body.accuracy.clone();
        }
    }
    widest
}

/// A measured tolerance to two digits, never less than it is.
fn rounded_up(tolerance: f64) -> String {
    if tolerance <= 0.0 || !tolerance.is_finite() {
        return "0".into();
    }
    let digits = (1 - tolerance.log10().floor() as i32).clamp(0, 15) as usize;
    let unit = 10f64.powi(digits as i32);
    format!("{:.digits$}", (tolerance * unit).ceil() / unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stated_tolerance_is_never_less_than_the_measured_one() {
        for (measured, said) in [(0.0, "0"), (1.234e-5, "0.000013"), (0.01, "0.010"), (0.0199, "0.020"), (2.5, "2.5")] {
            assert_eq!(rounded_up(measured), said);
        }
    }

    #[test]
    fn a_corner_is_found_across_a_cell() {
        let vertex = |id, x| VertexInfo { id: VertexId::from_raw(id), position: Vec3::new(x, 0.0, 0.0), edges: vec![] };
        let vertices = vec![vertex(1, 0.000_499_9), vertex(2, 0.02)];
        let topology = Topology {
            kind: BodyKind::Solid,
            faces: vec![],
            edges: vec![],
            vertex_count: 2,
            vertices,
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            display_chord_height: None,
            index: Default::default(),
        };
        let corners = Corners::new([&topology].into_iter());
        assert_eq!(corners.at(Vec3::new(0.000_500_1, 0.0, 0.0)), Some(VertexId::from_raw(1)));
        assert_eq!(corners.at(Vec3::new(0.01, 0.0, 0.0)), None);
    }
}
