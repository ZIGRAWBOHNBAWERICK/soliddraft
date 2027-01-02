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

use catallax_import::tolerant::Filled;
use catallax_import::tolerant::edit::EditSolid;
use catallax_import::tolerant::opened::{OpenedStep, Tier};
use catallax_recipe::{EdgeName, Origin as Named, Role, StepId};

use super::*;

/// Corners this close are one corner, in a body and in what a step left of it.
const SAME_CORNER: f64 = 1e-6;

/// Why a result that touches itself is refused, by the reason a part made here is refused for.
const TOUCHES: &str = "boolean.self-touching-shell: the result touches itself, with no thickness between";

/// Bodies of an opened file that are one body here.
pub(super) struct Opened {
    pub file: Arc<OpenedStep>,
    /// Their places in the file: one for an import, every piece for what a step made.
    pub bodies: Vec<usize>,
    /// The file as the step wrote it.
    pub written: Option<Arc<Vec<u8>>>,
    /// The faces the file has and the body does not, as they could not be read, with why.
    pub left_out: Vec<(FaceId, String)>,
    /// Whether every body of the file that is held is a surface body.
    pub sheet: bool,
    /// What the body states of its accuracy, as the one solid records it.
    pub accuracy: BodyAccuracy,
    /// Places where the body touches itself without a thickness between.
    pub touches: Vec<[f64; 3]>,
}

impl Opened {
    /// Whether the body is surfaces that close nothing.
    pub fn is_sheet(&self) -> bool {
        self.sheet
    }

    /// The largest tolerance of the body, in millimetres.
    pub fn tolerance(&self) -> f64 {
        self.bodies.iter().map(|index| imported_tolerance(&self.file, *index)).fold(0.0, f64::max)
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
    pub fn of(opened: &OpenedStep, bodies: &[usize], dec: &mut Decider) -> KernelResult<Self> {
        let mut outline = Outline::default();
        for index in bodies {
            let filled =
                opened.solid(*index, dec).map_err(|error| crate::query_error("outline", imported::error(error)))?;
            outline.filled(filled);
        }
        Ok(outline)
    }

    fn filled(&mut self, filled: &Filled) {
        let model = &filled.model;
        let body = filled.body;
        let first_corner = self.vertices.len();
        let vertices: BTreeMap<catallax_topology::VertexId, usize> = model
            .vertices_of_body(body)
            .into_iter()
            .enumerate()
            .map(|(place, vertex)| (vertex, first_corner + place))
            .collect();
        self.vertices.extend(model.vertices_of_body(body).into_iter().map(|vertex| {
            let point = model.geom().approx_point(model.vertex(vertex).point);
            (imported::entity_key(vertex.index()), Vec3::from(point))
        }));
        let edges: BTreeMap<catallax_topology::EdgeId, usize> = filled
            .edges
            .iter()
            .filter_map(|(name, edge)| {
                let edge = (*edge)?;
                let place = self.edges.len();
                let edge_info = model.edge(edge);
                let ends = [edge_info.start, edge_info.end]
                    .into_iter()
                    .flatten()
                    .filter_map(|vertex| vertices.get(&vertex).copied())
                    .collect();
                self.edges.push(OutlineEdge { key: name.clone(), ends });
                Some((edge, place))
            })
            .collect();
        for (name, face) in &filled.faces {
            let mut face_edges = Vec::new();
            for boundary in &model.face(*face).loops {
                if let catallax_topology::Loop::Coedges(coedges) = model.loop_(*boundary) {
                    for coedge in coedges {
                        let edge = model.coedge(*coedge).edge;
                        if let Some(place) = edges.get(&edge) {
                            face_edges.push(*place);
                        }
                    }
                }
            }
            self.faces.push(OutlineFace { key: name.clone(), edges: face_edges });
        }
    }

    fn corners(&self, edge: usize) -> Vec<Vec3> {
        self.edges[edge].ends.iter().map(|vertex| self.vertices[*vertex].1).collect()
    }
}

/// The opened file a tolerant body goes on from, the solid meant where it holds others, and
/// its faces by their names in that file.
type StandingFile = (Arc<OpenedStep>, Option<String>, BTreeMap<String, FaceId>);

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
        let (file, only, faces) = body.standing_file()?;
        Ok(Before {
            step,
            file,
            only,
            faces,
            face_origins: body.face_origins.clone(),
            topology: body.topology()?,
            accuracy: body.accuracy(),
            file_mm: body.file_mm,
        })
    }
}

/// The number in a face's name, such as 17 in `#17/2`, and its piece, so that names sort as
/// their file lists them.
fn listed(key: &str) -> (u64, usize) {
    let (number, piece) = key.split_once('/').unwrap_or((key, "1"));
    (number.trim_start_matches('#').parse().unwrap_or(u64::MAX), piece.parse().unwrap_or(usize::MAX))
}

impl Approximate {
    /// The body as a step goes on from it: its opened file, the solid meant where it holds
    /// others, and its faces by their names in that file.
    pub(crate) fn standing_file(&self) -> KernelResult<StandingFile> {
        if self.kind() == BodyKind::Sheet {
            return Err(feature_after());
        }
        if let Geometry::Opened(opened) = &self.geometry {
            let others = opened.bodies.len() < opened.file.bodies().len();
            let only = others.then(|| opened.file.source().bodies()[opened.bodies[0]].name().to_owned());
            return Ok((opened.file.clone(), only, self.faces.clone()));
        }
        let written = on_request_allowance(RequestPolicy::Edit, "write_body", |dec| {
            let step = StepId::new("part").expect("a step name");
            let body = self.body().map_err(|_| Refusal::new(INCOMPLETE, "the body has no definition"))?;
            let mut edit = body.edit()?;
            for face in 0..edit.faces().len() {
                let key = edit.face_key(face).to_owned();
                edit.set_origins(face, vec![Named { step: step.clone(), role: Role::Imported { key } }]);
            }
            EditSolid::of_model_within(edit.model(), body.body, &body.options.tolerance_mm, dec)?.publish(dec)
        })
        .map_err(|refusal| crate::query_error("write_body", refusal))?;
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
                Some((exactly, _)) => vec![exactly],
                _ => self.faces.keys().filter(|own| own.split('/').next() == Some(key.as_str())).collect(),
            };
            here.sort_by_key(|face| listed(face));
            for (place, face) in there.into_iter().enumerate() {
                if let Some(own) = here.get(place).or(here.first()) {
                    faces.insert(face.clone(), self.faces[*own]);
                }
            }
        }
        Ok((written.opened, None, faces))
    }

    /// The names of a picked face for a step that goes on from the body as it stands.
    pub(crate) fn face_refs(&self, step: &StepId, face: FaceId) -> KernelResult<Vec<catallax_recipe::FaceRef>> {
        let (_, _, faces) = self.standing_file()?;
        Ok(faces
            .iter()
            .filter(|(_, own)| **own == face)
            .map(|(key, _)| {
                let named = Named { step: step.clone(), role: Role::Imported { key: key.clone() } };
                catallax_recipe::FaceRef { face: Some(crate::native::pattern(&named)), touching: vec![], near: None }
            })
            .collect())
    }

    /// The vertex a variable round starts from: the same end the exact side chooses, named by
    /// the faces that meet there in the standing file.
    pub(crate) fn variable_start(
        &self,
        step: &StepId,
        body: BodyId,
        edge: EdgeId,
        reverse: bool,
    ) -> KernelResult<catallax_recipe::VertexName> {
        let topology = self.topology()?;
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        let [a, b] = match info.vertices.as_slice() {
            [a, b] if a != b => [*a, *b],
            _ => {
                return Err(KernelError::cannot("A closed edge cannot take a variable radius", "use one radius on it"));
            }
        };
        let (Some(first), Some(second)) = (topology.vertex(a), topology.vertex(b)) else {
            return Err(KernelError::cannot("A closed edge cannot take a variable radius", "use one radius on it"));
        };
        let mut order = std::cmp::Ordering::Equal;
        for (left, right) in [
            (first.position.x, second.position.x),
            (first.position.y, second.position.y),
            (first.position.z, second.position.z),
        ] {
            let next = left.total_cmp(&right);
            if !next.is_eq() {
                order = next;
                break;
            }
        }
        let chosen = if order.is_gt() == reverse { first } else { second };
        let (_, _, faces) = self.standing_file()?;
        let mut origins: Vec<Named> = Vec::new();
        for edge in &chosen.edges {
            let Some(incident) = topology.edge(*edge) else { continue };
            for face in &incident.faces {
                for (key, own) in &faces {
                    if own == face {
                        let named = Named { step: step.clone(), role: Role::Imported { key: key.clone() } };
                        if !origins.contains(&named) {
                            origins.push(named);
                        }
                    }
                }
            }
        }
        catallax_recipe::VertexName::new(origins)
            .map_err(|_| KernelError::InvalidInput("Pick an edge with two distinct ends".into()))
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
        let (_, _, faces) = self.standing_file()?;
        let name = |face: &FaceId| {
            let key = faces.iter().find_map(|(key, own)| (own == face).then_some(key))?;
            let named = Named { step: step.clone(), role: Role::Imported { key: key.clone() } };
            Some(crate::native::pattern(&named))
        };
        let sides = self.sides(info);
        let [Some(a), Some(b)] = [sides.first().and_then(name), sides.get(1).and_then(name)] else {
            return Err(KernelError::InvalidInput("Pick an edge between two faces".into()));
        };
        let Vec3 { x, y, z } = info.midpoint;
        Ok(catallax_recipe::EdgeRef { between: [a, b], touching: vec![], near: crate::native::exact_point([x, y, z]) })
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
        // A face made from another has one name for each that one has.
        let from = |of: &Named, role: &dyn Fn(FaceId, u32) -> FaceRole| -> Option<Vec<Origin>> {
            let (place, face) = self.standing(of)?;
            let names = self.origins(place, face).len().max(1) as u32;
            Some((0..names).filter_map(|origin| own(role(face, origin))).collect())
        };
        let made = match &origin.role {
            Role::Copy { instance, of } => {
                from(of, &|face, origin| FaceRole::Copy { instance: *instance, face, origin })
            }
            Role::Inner { of } | Role::Offset { of } => from(of, &|face, origin| FaceRole::Offset { face, origin }),
            Role::Blend { edge } | Role::Bevel { edge } => {
                self.edge(edge).map(|edge| own(FaceRole::Blend { edge }).into_iter().collect())
            }
            Role::Round { edge } => {
                self.edge(edge).map(|edge| own(FaceRole::ShellRound { edge }).into_iter().collect())
            }
            Role::RoundCorner { vertex } => {
                self.corner(vertex).map(|vertex| own(FaceRole::ShellCorner { vertex }).into_iter().collect())
            }
            _ => None,
        };
        if let Some(made) = made {
            return made;
        }
        convert::named_origin_for_edges(origin, self.exact, self.tags, self.selected).into_iter().collect()
    }

    /// The one corner where just these faces meet.
    fn corner(&self, name: &catallax_recipe::VertexName) -> Option<VertexId> {
        let met: Vec<_> = name.faces().iter().map(|face| self.standing(face)).collect::<Option<_>>()?;
        let place = met.first()?.0;
        let faces: BTreeSet<FaceId> = met.into_iter().map(|(_, face)| face).collect();
        let mut beside: BTreeMap<VertexId, BTreeSet<FaceId>> = BTreeMap::new();
        for edge in &self.before[place].topology.edges {
            for vertex in &edge.vertices {
                beside.entry(*vertex).or_default().extend(&edge.faces);
            }
        }
        let mut found = beside.into_iter().filter(|(_, own)| *own == faces).map(|(vertex, _)| vertex);
        found.next().filter(|_| found.next().is_none())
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
    /// A step that had to go on from an exact file body as an opened body.
    pub exact_file_tolerant: bool,
    /// Written STEP face keys mapped back to the exact file's face keys.
    pub renamed_origins: &'a BTreeMap<String, String>,
}

impl Step<'_> {
    fn names(&self) -> Names<'_> {
        Names { before: self.before, exact: self.exact, tags: self.tags, selected: self.selected }
    }
}

impl Approximate {
    /// What a step made. A face, edge or corner the step left keeps its id, and a face has the
    /// names of every face it came from.
    pub(crate) fn made(
        body: &catallax_features::model_body::ModelBody,
        step: &Step<'_>,
        next: &mut u64,
    ) -> KernelResult<(Self, HistoryRecord)> {
        let published = if body.opened().is_some() {
            None
        } else {
            Some(body.publish(&mut Decider::default()).map_err(|refusal| crate::query_error("write_body", refusal))?)
        };
        let file = match (&published, body.opened()) {
            (_, Some(file)) => file.clone(),
            (Some(published), None) => published.opened.clone(),
            (None, None) => unreachable!("just handled"),
        };
        let bodies: Vec<usize> = (0..file.bodies().len()).collect();
        let mut sheet_dec = Decider::default();
        let sheet = bodies.iter().all(|index| {
            file.bodies().get(*index).is_some_and(|body| body.tier() == Tier::SurfaceBody)
                && file
                    .solid(*index, &mut sheet_dec)
                    .is_ok_and(|filled| filled.model.body(filled.body).kind == catallax_topology::BodyKind::Surface)
        });
        let outline = Outline::of(&file, &bodies, &mut Decider::default())?;
        if outline.faces.is_empty() {
            return Err(KernelError::Unsupported(NOTHING_LEFT.into()));
        }
        let names = step.names();
        let mut origins =
            if let Some(published) = &published { published.origins.clone() } else { body.face_origins() };
        if !step.renamed_origins.is_empty() {
            for values in origins.values_mut() {
                for origin in values {
                    if let catallax_recipe::Role::Imported { key } = &mut origin.role
                        && let Some(old) = step.renamed_origins.get(key)
                    {
                        *key = old.clone();
                    }
                }
            }
        }
        let mut id = || {
            *next += 1;
            *next
        };

        // The faces before the step that each face was, and how many each of those became.
        let mut were: Vec<Vec<FaceId>> = Vec::with_capacity(outline.faces.len());
        let mut became: BTreeMap<FaceId, Vec<usize>> = BTreeMap::new();
        for (place, face) in outline.faces.iter().enumerate() {
            let origins = origins.get(&face.key).into_iter().flatten();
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
            let origins = origins.get(&face.key).into_iter().flatten();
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
        let tolerance = body.tolerance_mm();
        let mut stated = if step.exact_file_tolerant
            || step.before.iter().any(|before| matches!(before.accuracy, BodyAccuracy::Tolerant))
        {
            BodyAccuracy::Tolerant
        } else {
            BodyAccuracy::Approximate { tolerance_mm: super::decimal(tolerance) }
        };
        let stated_number = |stated: &BodyAccuracy| match stated {
            BodyAccuracy::Approximate { tolerance_mm } => tolerance_mm.parse::<f64>().unwrap_or(0.0),
            _ => f64::INFINITY,
        };
        for before in step.before {
            if stated_number(&before.accuracy) >= stated_number(&stated) {
                stated = before.accuracy.clone();
            }
        }
        let recipe_built = matches!(stated, BodyAccuracy::Approximate { .. });
        // What is left of a file's faces is as far off as the file let it be.
        let file_mm = step.before.iter().filter_map(|before| before.file_mm).max_by(f64::total_cmp);
        let written = if let Some(published) = &published {
            Some(Arc::new(published.bytes.clone()))
        } else {
            body.step_bytes().map(|bytes| Arc::new(bytes.to_vec()))
        };
        let touches =
            if let Some(published) = &published { published.touches.clone() } else { body.touches().to_vec() };
        let made = Approximate {
            geometry: Geometry::Opened(Opened {
                file,
                bodies,
                written,
                left_out: Vec::new(),
                sheet,
                accuracy: stated,
                touches,
            }),
            recipe_built,
            rounding_mm: None,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            file_mm,
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        };
        Ok((made, record))
    }
}

impl Approximate {
    /// What moving a face made where the result holds within a stated tolerance: the file it was
    /// written to. A face with a key that the body had before keeps its id and its names.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn moved(
        stated: &catallax_import::direct::Stated,
        modified: &[String],
        previous: &BTreeMap<String, FaceId>,
        previous_origins: &BTreeMap<FaceId, Vec<Origin>>,
        tag: &OpTag,
        seq: u64,
        history: &mut Vec<HistoryRecord>,
        next: &mut u64,
    ) -> Self {
        let file = Arc::clone(&stated.opened);
        let mut sheet_dec = Decider::default();
        let sheet = file.bodies().first().is_some_and(|body| body.tier() == Tier::SurfaceBody)
            && file
                .solid(0, &mut sheet_dec)
                .is_ok_and(|filled| filled.model.body(filled.body).kind == catallax_topology::BodyKind::Surface);
        let outline = Outline::of(&file, &[0], &mut Decider::default()).unwrap_or_default();
        let mut id = || {
            *next += 1;
            *next
        };
        let mut own: BTreeMap<String, FaceId> = BTreeMap::new();
        let mut faces = BTreeMap::new();
        for face in outline.faces {
            let key = stated.keys.get(&face.key).unwrap_or(&face.key);
            let known = own.get(key).or_else(|| previous.get(key)).copied();
            let face_id = known.unwrap_or_else(|| FaceId::from_raw(id()));
            own.insert(key.clone(), face_id);
            faces.insert(face.key, face_id);
        }
        let edges: BTreeMap<_, _> = outline.edges.into_iter().map(|e| (e.key, EdgeId::from_raw(id()))).collect();
        let vertices: BTreeMap<_, _> = outline.vertices.into_iter().map(|v| (v.0, VertexId::from_raw(id()))).collect();
        let face_origins =
            own.values().map(|face| (*face, previous_origins.get(face).cloned().unwrap_or_default())).collect();
        let mut face_changes = changes(&own, std::iter::empty(), Some(previous));
        face_changes.modified = modified.iter().filter_map(|key| own.get(key).copied()).collect();
        let walls = face_changes.created.iter().map(|face| FaceOrigin { face: *face, role: FaceRole::Other }).collect();
        history.push(HistoryRecord {
            seq,
            tag: tag.clone(),
            op: OpKind::DirectFace,
            faces: face_changes,
            edges: changes(&edges, std::iter::empty(), None),
            vertices: changes(&vertices, std::iter::empty(), None),
            face_roles: walls,
        });
        Self {
            geometry: Geometry::Opened(Opened {
                file,
                bodies: vec![0],
                written: Some(Arc::new(stated.bytes.clone())),
                left_out: Vec::new(),
                sheet,
                accuracy: BodyAccuracy::Tolerant,
                touches: Vec::new(),
            }),
            recipe_built: false,
            rounding_mm: None,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            file_mm: None,
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        }
    }

    /// Which piece of the body each of its faces is of.
    fn pieces(&self) -> BTreeMap<FaceId, usize> {
        let mut pieces = BTreeMap::new();
        if let Geometry::Opened(opened) = &self.geometry {
            for piece in &opened.bodies {
                if let Ok(outline) = Outline::of(&opened.file, &[*piece], &mut Decider::default()) {
                    for face in outline.faces {
                        pieces.extend(self.faces.get(&face.key).map(|own| (*own, *piece)));
                    }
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

    /// Refuses a result that touches itself, so that a wall or a gap has no thickness there. The
    /// same step on a part made here is refused for it. Two pieces may touch, as those of such a
    /// part may.
    pub(crate) fn judged(&self, step: &Step<'_>) -> KernelResult<()> {
        let touches = match &self.geometry {
            Geometry::Opened(opened) => opened.touches.as_slice(),
            _ => &[],
        };
        if touches.is_empty() {
            return Ok(());
        }
        let refused = || Err(KernelError::Failed { op: step.op, code: 0, message: TOUCHES.into() });
        let sample = match self.sample(&catallax_mesh::MeshOptions::default()) {
            Ok(sample) => sample,
            Err(why) if stopped() => return Err(why),
            Err(_) => return refused(),
        };
        let pieces = self.pieces();
        let two = |at: &[f64; 3]| self.pieces_at(&sample, &pieces, Vec3::from(*at)) > 1;
        if touches.iter().all(two) { Ok(()) } else { refused() }
    }
}

/// How far a point is from the line between two others.
fn from_segment(at: Vec3, a: Vec3, b: Vec3) -> f64 {
    let along = b - a;
    let t = ((at - a).dot(along) / along.dot(along).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
    (a + along * t).distance(at)
}

/// How far a point is from a triangle.
fn from_triangle(at: Vec3, [a, b, c]: [Vec3; 3]) -> f64 {
    let sides = from_segment(at, a, b).min(from_segment(at, b, c)).min(from_segment(at, c, a));
    let normal = (b - a).cross(c - a);
    let over = |from: Vec3, to: Vec3| (to - from).cross(at - from).dot(normal) >= 0.0;
    match normal.normalized() {
        Some(normal) if over(a, b) && over(b, c) && over(c, a) => (at - a).dot(normal).abs().min(sides),
        _ => sides,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
