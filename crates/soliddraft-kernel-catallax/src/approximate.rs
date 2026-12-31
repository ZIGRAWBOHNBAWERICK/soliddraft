//! Unproved bodies: numerical constructions, tolerant imports and what steps make of them.
//!
//! Numerical bodies have no exact model. Tolerant imports may retain a checked healed
//! model, whose certificate does not cover the original source. A step on a body known
//! only within a tolerance gives an opened file back, as an import is ([`steps`]), so the
//! two are drawn, measured, written and gone on from alike. Display, picking,
//! measurements and mass properties use unproved samples and remain estimates.
//! Every one of them is drawn from its own charts.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use catallax_app::Admission;
use catallax_mesh::{PreviewMesh, PreviewOmission, PreviewOptions};
use catallax_numbers::{Decider, Rational, Refusal};
use catallax_shapes::CurveKind as CatCurve;
use catallax_topology::{BodyId as CatBodyId, EdgeId as CatEdgeId, FaceId as CatFaceId, Model};
use soliddraft_kernel_api::*;

use crate::{RequestPolicy, convert, sheet::Sheet, weight};

mod gaps;
pub(crate) mod imported;
mod mesh;
mod reading;
mod shapes;
mod steps;
mod written;

pub(crate) use imported::{imported_tolerance, listed_faces};
pub(crate) use reading::recognise_import;
pub(crate) use shapes::drawn_support;
use steps::Opened;
pub(crate) use steps::{Before, Input, Step};

enum Geometry {
    Sheet(Box<Sheet>),
    Opened(Opened),
    Direct(Arc<catallax_import::direct::DirectSolid>),
}

/// The display sample of a numerical body, keyed by its definition's face and edge keys.
pub(crate) type Sample = PreviewMesh<String, String>;

/// A body as the one solid model holds it, with the interface ids of its faces and edges.
#[derive(Clone)]
pub(crate) struct ModelBody<'a> {
    pub model: &'a Model,
    pub body: CatBodyId,
    pub faces: Cow<'a, BTreeMap<CatFaceId, FaceId>>,
    pub edges: Cow<'a, BTreeMap<CatEdgeId, EdgeId>>,
}

fn numerical_model_body<'a>(
    body: &'a Admission,
    faces: &BTreeMap<String, FaceId>,
    edges: &BTreeMap<String, EdgeId>,
) -> ModelBody<'a> {
    let (model, id) = body.solid();
    let definition = body.definition();
    let face_ids = model
        .faces_of_body(id)
        .into_iter()
        .zip(definition.faces.iter())
        .filter_map(|(face, own)| faces.get(&own.key).map(|id| (face, *id)))
        .collect();
    let edge_ids = model
        .edges_of_body(id)
        .into_iter()
        .zip(definition.edges.iter())
        .filter_map(|(edge, own)| edges.get(&own.key).map(|id| (edge, *id)))
        .collect();
    ModelBody { model, body: id, faces: Cow::Owned(face_ids), edges: Cow::Owned(edge_ids) }
}

impl ModelBody<'_> {
    pub(crate) fn face(&self, face: CatFaceId) -> Option<FaceId> {
        self.faces.get(&face).copied()
    }

    pub(crate) fn edge(&self, edge: CatEdgeId) -> Option<EdgeId> {
        self.edges.get(&edge).copied()
    }

    pub(crate) fn engine_face(&self, face: FaceId) -> Option<CatFaceId> {
        self.faces.iter().find_map(|(engine, own)| (*own == face).then_some(*engine))
    }

    pub(crate) fn engine_edge(&self, edge: EdgeId) -> Option<CatEdgeId> {
        self.edges.iter().find_map(|(engine, own)| (*own == edge).then_some(*engine))
    }

    pub(crate) fn into_owned(self) -> OwnedModelBody {
        OwnedModelBody {
            model: self.model.clone(),
            body: self.body,
            faces: self.faces.into_owned(),
            edges: self.edges.into_owned(),
            approximate: true,
        }
    }
}

/// A body kept apart from its kernel, as an assembly view holds a part.
#[derive(Clone)]
pub(crate) struct OwnedModelBody {
    pub model: Model,
    pub body: CatBodyId,
    pub faces: BTreeMap<CatFaceId, FaceId>,
    pub edges: BTreeMap<CatEdgeId, EdgeId>,
    pub approximate: bool,
}

/// A numerical body, its interface ids and what has been read from its sample.
pub(crate) struct Approximate {
    geometry: Geometry,
    /// A body built by a recipe here (a form, sweep, bend or fitted round), replayed by its recipe.
    recipe_built: bool,
    /// The rounding of the body's written file, where it has one.
    rounding_mm: Option<Rational>,
    /// The engine origins of each face, for naming an edge in a replayed recipe.
    recipe_origins: BTreeMap<FaceId, Vec<catallax_recipe::Origin>>,
    /// What a body held as an opened file states of its accuracy. Steps go on from the body
    /// as it stands, not from its recipe.
    stated: Option<BodyAccuracy>,
    pub faces: BTreeMap<String, FaceId>,
    pub edges: BTreeMap<String, EdgeId>,
    pub vertices: BTreeMap<String, VertexId>,
    /// Each face's origins in the interface's terms.
    pub face_origins: BTreeMap<FaceId, Vec<Origin>>,
    samples: crate::MeshCache<Sample>,
    // Only answers are kept. A refusal may be the caller's allowance running out, and the
    // next caller, with a fresh one, must get the answer and not that refusal again.
    topology: OnceLock<Arc<Topology>>,
    reading: OnceLock<Arc<reading::Reading>>,
    // What the body itself is the cause of is kept too: the next would be refused the same.
    mass: OnceLock<KernelResult<Arc<Weighed>>>,
    /// The body as the next step reads it.
    input: OnceLock<Arc<Input>>,
    /// How far off the file the body came from says its points may be, in millimetres.
    file_mm: Option<f64>,
    readings: OnceLock<Vec<gaps::Reading>>,
    fit: OnceLock<BodyFit>,
}

/// What a body weighs, and the area and centre of each of its faces by the face's key.
struct Weighed {
    mass: MassProperties,
    faces: BTreeMap<String, (f64, Vec3)>,
}

/// A planar face's support plane in exact numbers: its normal, a point on it, and whether
/// the face's material normal runs with the normal.
pub(crate) type FacePlane = ([Rational; 3], [Rational; 3], bool);

/// A feature that has no construction for a body built within a tolerance.
pub(crate) fn feature_after() -> KernelError {
    KernelError::Unsupported(AFTER_APPROXIMATE_BODY.into())
}

pub(super) fn entity_ids<'a, I: Copy>(
    keys: impl Iterator<Item = &'a String>,
    before: Option<&BTreeMap<String, I>>,
    mut fresh: impl FnMut() -> I,
) -> BTreeMap<String, I> {
    keys.map(|key| {
        let id = before.and_then(|old| old.get(key)).copied().unwrap_or_else(&mut fresh);
        (key.clone(), id)
    })
    .collect()
}

fn changes<I: Copy>(
    current: &BTreeMap<String, I>,
    exact: impl Iterator<Item = I>,
    before: Option<&BTreeMap<String, I>>,
) -> EntityChanges<I> {
    EntityChanges {
        created: current
            .iter()
            .filter(|(key, _)| before.is_none_or(|old| !old.contains_key(*key)))
            .map(|(_, id)| *id)
            .collect(),
        deleted: exact
            .chain(
                before
                    .into_iter()
                    .flat_map(|old| old.iter().filter(|(key, _)| !current.contains_key(*key)).map(|(_, id)| *id)),
            )
            .collect(),
        ..EntityChanges::default()
    }
}

impl Approximate {
    /// What a command that reads an exact body says of this one. The body knows whether a
    /// file or an earlier feature made it approximate, and the caller does not.
    pub(crate) fn needs_exact(&self) -> KernelError {
        if self.stated == Some(BodyAccuracy::Tolerant) {
            KernelError::cannot(
                "This operation needs a shape known exactly, and this one is known only within a tolerance",
                "use another shape",
            )
        } else {
            KernelError::cannot(
                "An earlier feature left this shape known only within a tolerance",
                "turn that feature off or use another shape",
            )
        }
    }

    pub(crate) fn from_sheet(sheet: Sheet, next: &mut u64) -> Self {
        let definition = sheet.body().definition();
        let mut id = || {
            *next += 1;
            *next
        };
        Self {
            faces: entity_ids(definition.faces.iter().map(|f| &f.key), None, || FaceId::from_raw(id())),
            edges: entity_ids(definition.edges.iter().map(|e| &e.key), None, || EdgeId::from_raw(id())),
            vertices: entity_ids(definition.vertices.iter().map(|v| &v.key), None, || VertexId::from_raw(id())),
            geometry: Geometry::Sheet(Box::new(sheet)),
            recipe_built: false,
            rounding_mm: None,
            recipe_origins: BTreeMap::new(),
            stated: None,
            face_origins: BTreeMap::new(),
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            input: OnceLock::new(),
            file_mm: None,
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        }
    }

    pub(crate) fn sheet(&self) -> Option<&Sheet> {
        if let Geometry::Sheet(sheet) = &self.geometry { Some(sheet) } else { None }
    }

    pub(crate) fn body(&self) -> KernelResult<&Admission> {
        match &self.geometry {
            Geometry::Sheet(sheet) => Ok(sheet.body()),
            Geometry::Direct(solid) => match solid.body() {
                catallax_import::tolerant::opened::BodyView::Numerical(body) => Ok(body),
                _ => unreachable!("a completed direct edit is numerical"),
            },
            Geometry::Opened(opened) => opened.numerical().ok_or_else(|| self.needs_exact()),
        }
    }

    /// Runs `f` on the body as the one solid model holds it, with its face and edge maps.
    pub(crate) fn with_model<T>(
        &self,
        query: &str,
        dec: &mut Decider,
        f: impl FnOnce(ModelBody<'_>) -> KernelResult<T>,
    ) -> KernelResult<T> {
        self.with_models(query, dec, |models| match models {
            [only] => f(only.clone()),
            _ => Err(KernelError::cannot(
                "This body is in several pieces, and its drawing or check reads it as one",
                "undo the step that parted it",
            )),
        })
    }

    /// Runs `f` on each piece of the body as the one solid model holds it.
    pub(crate) fn with_models<T>(
        &self,
        query: &str,
        dec: &mut Decider,
        f: impl FnOnce(&[ModelBody<'_>]) -> KernelResult<T>,
    ) -> KernelResult<T> {
        match &self.geometry {
            Geometry::Sheet(sheet) => f(&[numerical_model_body(sheet.body(), &self.faces, &self.edges)]),
            Geometry::Direct(solid) => match solid.body() {
                catallax_import::tolerant::opened::BodyView::Numerical(body) => {
                    f(&[numerical_model_body(body, &self.faces, &self.edges)])
                }
                _ => unreachable!("a completed direct edit is numerical"),
            },
            Geometry::Opened(opened) => {
                if let Some(body) = opened.numerical() {
                    return f(&[numerical_model_body(body, &self.faces, &self.edges)]);
                }
                if let Some((model, id)) = opened.healed() {
                    let faces = imported::face_keys(model, id)
                        .into_iter()
                        .filter_map(|(face, key)| self.faces.get(&key).map(|id| (face, *id)))
                        .collect();
                    let edges = model
                        .edges_of_body(id)
                        .into_iter()
                        .filter_map(|edge| self.edges.get(&imported::entity_key(edge.index())).map(|id| (edge, *id)))
                        .collect();
                    return f(&[ModelBody { model, body: id, faces: Cow::Owned(faces), edges: Cow::Owned(edges) }]);
                }
                let mut models = Vec::with_capacity(opened.bodies.len());
                for &index in &opened.bodies {
                    let filled = opened
                        .file
                        .solid(index, dec)
                        .map_err(|error| crate::query_error(query, imported::error(error)))?;
                    let faces = filled
                        .faces
                        .iter()
                        .filter_map(|(name, face)| self.faces.get(name).map(|id| (*face, *id)))
                        .collect();
                    let edges = filled
                        .edges
                        .iter()
                        .filter_map(|(name, edge)| {
                            let edge = (*edge)?;
                            self.edges.get(name).map(|id| (edge, *id))
                        })
                        .collect();
                    models.push(ModelBody {
                        model: &filled.model,
                        body: filled.body,
                        faces: Cow::Owned(faces),
                        edges: Cow::Owned(edges),
                    });
                }
                f(&models)
            }
        }
    }

    pub(crate) fn model_body(&self, query: &str, dec: &mut Decider) -> KernelResult<OwnedModelBody> {
        self.with_model(query, dec, |body| Ok(body.into_owned()))
    }

    pub(crate) fn accuracy(&self) -> BodyAccuracy {
        if let Some(stated) = &self.stated {
            return stated.clone();
        }
        match &self.geometry {
            Geometry::Sheet(sheet) => within(sheet.body()),
            Geometry::Opened(_) | Geometry::Direct(_) => unreachable!("an opened body states its accuracy"),
        }
    }

    /// The body's float description for a GPU preview, keyed by interface ids, or
    /// `None` where it has none to give.
    pub(crate) fn gpu_description(
        &self,
        options: &catallax_mesh::float::DisplayOptions,
    ) -> KernelResult<Option<crate::gpu_preview::Description>> {
        if matches!(self.geometry, Geometry::Opened(_)) {
            return Ok(None);
        }
        let Ok(body) = self.body() else { return Ok(None) };
        let (model, id) = body.solid();
        let face_keys: BTreeMap<_, _> = model
            .faces_of_body(id)
            .into_iter()
            .zip(body.definition().faces.iter().map(|face| self.faces[&face.key]))
            .collect();
        let edge_keys: BTreeMap<_, _> = model
            .edges_of_body(id)
            .into_iter()
            .zip(body.definition().edges.iter().map(|edge| self.edges[&edge.key]))
            .collect();
        let Ok(described) = catallax_mesh::float::describe_body(model, id, options) else { return Ok(None) };
        crate::gpu_preview::rekey(described, |face| face_keys.get(face).copied(), |edge| edge_keys.get(edge).copied())
            .map(Some)
    }

    /// Return the imported solid before or after a direct edit.
    pub(crate) fn direct_input(&self, dec: &mut Decider) -> KernelResult<Arc<catallax_import::direct::DirectSolid>> {
        use catallax_import::direct::DirectSolid;

        match &self.geometry {
            Geometry::Direct(solid) => Ok(Arc::clone(solid)),
            Geometry::Opened(opened) => {
                let [index] = opened.bodies[..] else {
                    return Err(KernelError::cannot(
                        "The faces of a body in several pieces cannot be edited",
                        "move the face edit above the feature that parted it",
                    ));
                };
                DirectSolid::from_opened(Arc::clone(&opened.file), index, dec)
                    .map(Arc::new)
                    .map_err(|_| crate::import::fixed_faces())
            }
            Geometry::Sheet(_) => Err(KernelError::InvalidInput(
                "This shape was built here, so its faces cannot be edited directly; edit its features instead".into(),
            )),
        }
    }

    pub(crate) fn direct_result(
        solid: catallax_import::direct::DirectSolid,
        previous: &BTreeMap<String, FaceId>,
        previous_origins: &BTreeMap<FaceId, Vec<Origin>>,
        tag: &OpTag,
        seq: u64,
        history: &mut Vec<HistoryRecord>,
        next: &mut u64,
    ) -> Self {
        let edited = solid.history().last().expect("a completed edit has a record");
        let body = match (solid.stated(), solid.body()) {
            (Some(stated), _) => {
                let (modified, stated) = (&edited.modified_faces, Arc::clone(stated));
                return Self::moved(&stated, modified, previous, previous_origins, tag, seq, history, next);
            }
            (None, catallax_import::tolerant::opened::BodyView::Numerical(body)) => body,
            _ => unreachable!("a completed direct edit is numerical or states its tolerance"),
        };
        let mut id = || {
            *next += 1;
            *next
        };
        let definition = body.definition();
        let faces = entity_ids(definition.faces.iter().map(|f| &f.key), Some(previous), || FaceId::from_raw(id()));
        let edges = entity_ids(definition.edges.iter().map(|e| &e.key), None, || EdgeId::from_raw(id()));
        let vertices = entity_ids(definition.vertices.iter().map(|v| &v.key), None, || VertexId::from_raw(id()));
        let face_origins =
            faces.values().map(|face| (*face, previous_origins.get(face).cloned().unwrap_or_default())).collect();
        let mut face_changes = changes(&faces, std::iter::empty(), Some(previous));
        face_changes.modified = edited.modified_faces.iter().filter_map(|key| faces.get(key).copied()).collect();
        history.push(HistoryRecord {
            seq,
            tag: tag.clone(),
            op: OpKind::DirectFace,
            faces: face_changes,
            edges: changes(&edges, std::iter::empty(), None),
            vertices: changes(&vertices, std::iter::empty(), None),
            face_roles: vec![],
        });
        let stated = Some(within(body));
        Self {
            geometry: Geometry::Direct(Arc::new(solid)),
            recipe_built: false,
            rounding_mm: None,
            recipe_origins: BTreeMap::new(),
            stated,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            input: OnceLock::new(),
            file_mm: None,
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        }
    }

    /// The body with what the file of `before` says of its accuracy.
    pub(crate) fn with_file_of(self, before: Option<&Self>) -> Self {
        Self { file_mm: before.and_then(|before| before.file_mm), ..self }
    }

    /// The opened file the body is held as, and the places of its bodies there.
    pub(crate) fn opened_file(&self) -> Option<(&Arc<catallax_import::tolerant::opened::OpenedStep>, &[usize])> {
        match &self.geometry {
            Geometry::Opened(opened) => Some((&opened.file, &opened.bodies)),
            _ => None,
        }
    }

    /// Whether a feature built this body, so that its recipe builds it again.
    pub(crate) fn numerical(&self) -> bool {
        self.recipe_built
    }

    /// Whether the body is held as an opened file: an import, or what a step made on a body
    /// known only within a tolerance.
    pub(crate) fn opened_solid(&self) -> bool {
        self.stated.is_some()
    }

    /// The support plane of a planar face, in exact numbers: its
    /// normal, a point on it, and whether the face's material normal runs with it. A face
    /// on another surface, or one whose plane is not rational, has none.
    pub(crate) fn plane(&self, body: BodyId, face: FaceId) -> KernelResult<Option<FacePlane>> {
        let key = self
            .faces
            .iter()
            .find_map(|(key, id)| (*id == face).then_some(key))
            .ok_or(KernelError::UnknownFace { body, face })?;
        if matches!(self.geometry, Geometry::Sheet(_)) {
            return Ok(None);
        }
        let Ok(definition) = self.body().map(Admission::definition) else {
            return self.stated_plane(face, key);
        };
        let Some(face) = definition.faces.iter().find(|f| &f.key == key) else { return Ok(None) };
        let catallax_shapes::Surface::Plane(plane) = &face.surface else { return Ok(None) };
        let exact = |x: &catallax_numbers::Real, y: &catallax_numbers::Real, z: &catallax_numbers::Real| {
            Some([x.as_rational()?, y.as_rational()?, z.as_rational()?])
        };
        let normal = exact(&plane.normal.x, &plane.normal.y, &plane.normal.z);
        let origin = exact(&plane.origin.x, &plane.origin.y, &plane.origin.z);
        let (Some(normal), Some(origin)) = (normal, origin) else { return Ok(None) };
        Ok(Some((normal, origin, face.sense == catallax_topology::Sense::Same)))
    }

    /// Resolves a picked edge against the numerical definition, not against a
    /// replay of its exact ancestors.
    pub(crate) fn edge_ref(&self, body: BodyId, edge: EdgeId) -> KernelResult<catallax_recipe::EdgeRef> {
        if self.recipe_origins.is_empty() {
            return Err(self.needs_exact());
        }
        let key = self
            .edges
            .iter()
            .find_map(|(key, id)| (*id == edge).then_some(key))
            .ok_or(KernelError::UnknownEdge { body, edge })?;
        let topology = self.topology()?;
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        let mut faces = info.faces.clone();
        faces.sort_unstable();
        faces.dedup();
        faces.sort_by_key(|face| self.face_origins.get(face));
        let mut origins =
            faces.iter().filter_map(|face| self.recipe_origins.get(face)?.first()).map(crate::native::pattern);
        let [Some(a), Some(b)] = [origins.next(), origins.next()] else {
            return Err(KernelError::InvalidInput("Pick an edge between two faces".into()));
        };
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let near = sample
            .edges
            .iter()
            .find(|e| &e.edge == key)
            .and_then(|e| e.vertices.get(e.vertices.len() / 2))
            .and_then(|&v| crate::native::exact_point(sample.positions[v]));
        Ok(catallax_recipe::EdgeRef { between: [a, b], touching: vec![], near })
    }

    pub(crate) fn kind(&self) -> BodyKind {
        match &self.geometry {
            Geometry::Sheet(_) => BodyKind::Sheet,
            Geometry::Opened(opened) if opened.is_sheet() => BodyKind::Sheet,
            Geometry::Opened(_) | Geometry::Direct(_) => BodyKind::Solid,
        }
    }

    /// The exact parents retire their ids. The numerical parent keeps ids for surviving keys.
    pub(crate) fn record(
        &self,
        seq: u64,
        tag: &OpTag,
        op: OpKind,
        parents: &[&convert::Ids],
        before: Option<&Self>,
    ) -> HistoryRecord {
        let faces =
            changes(&self.faces, parents.iter().flat_map(|p| p.faces.values().copied()), before.map(|b| &b.faces));
        let edges =
            changes(&self.edges, parents.iter().flat_map(|p| p.edges.values().copied()), before.map(|b| &b.edges));
        let vertices = changes(
            &self.vertices,
            parents.iter().flat_map(|p| p.vertices.values().copied()),
            before.map(|b| &b.vertices),
        );
        // The roles this operation gave its faces, as named when the body was made.
        let face_roles = self
            .faces
            .values()
            .flat_map(|face| {
                let origins = self.face_origins.get(face).into_iter().flatten();
                let mut roles: Vec<_> =
                    origins.filter(|origin| &origin.tag == tag).map(|origin| origin.role.clone()).collect();
                roles.dedup();
                if roles.is_empty() {
                    roles.push(FaceRole::Other);
                }
                roles.into_iter().map(|role| FaceOrigin { face: *face, role })
            })
            .collect();
        HistoryRecord { seq, tag: tag.clone(), op, faces, edges, vertices, face_roles }
    }

    /// Use the definition's face and edge keys for both sampling paths.
    pub(crate) fn sample(&self, options: &catallax_mesh::MeshOptions) -> KernelResult<Arc<Sample>> {
        self.samples.get(crate::display_key(options), || {
            on_request_allowance(RequestPolicy::Display, "approximate_display", |dec| {
                let options = PreviewOptions::from(options);
                match &self.geometry {
                    Geometry::Opened(opened) => imported::sample(opened, &options, dec),
                    _ => {
                        let body = self.body().map_err(|_| Refusal::new(INCOMPLETE, "the body has no display"))?;
                        imported::sample_numerical(body, &options, dec)
                    }
                }
            })
            .map_err(|refusal| match refusal.code {
                INCOMPLETE => KernelError::Unsupported("The display of this shape is incomplete.".into()),
                _ => crate::query_error("approximate_display", refusal),
            })
        })
    }

    /// The screen mesh, marked unproved.
    pub(crate) fn mesh(&self, options: &catallax_mesh::MeshOptions) -> KernelResult<Mesh> {
        let sample = self.sample(options)?;
        if sample.positions.iter().flatten().any(|v| !(*v as f32).is_finite()) {
            return Err(KernelError::Unsupported("The display coordinates cannot be represented on screen".into()));
        }
        let triangles = sample.triangles.iter().map(|t| (t.vertices, self.faces[&t.face]));
        Ok(Mesh { unproved: true, ..convert::triangles(&sample.positions, triangles) })
    }

    /// The mesh to write the body with, as close to its faces as `chord` asks
    /// where they allow, with how far it was found to stray.
    pub(crate) fn export_mesh(&self, options: &catallax_mesh::MeshOptions, chord: f64) -> KernelResult<SampledMesh> {
        // A request that names no chord height gets the display's, as `tessellate` does.
        let chord = if chord > 0.0 { chord } else { options.chord_tolerance.to_f64_nearest() };
        let mut asked = options.clone();
        asked.chord_tolerance = Rational::from_f64_exact(chord)
            .ok_or_else(|| KernelError::InvalidInput("the chord height must be a number".into()))?;
        // A healed body has a checked model, which Catallax meshes to the chord itself.
        if let Geometry::Opened(opened) = &self.geometry
            && let Some((mesh, keys, stray)) = imported::healed_mesh(opened, &asked)
        {
            let positions = mesh.positions;
            let triangles = mesh.triangles.into_iter().map(|t| (t.vertices, self.faces[&keys[&t.face]]));
            let mesh = Mesh { unproved: true, ..convert::triangles(&positions, triangles) };
            return Ok(SampledMesh { mesh, stray_mm: Some(stray), open: None });
        }
        // The screen's own sample is where the refinement starts: a finer one is no
        // closer to the faces, and may not close.
        let screen = catallax_mesh::MeshOptions::default();
        let start = if options.chord_tolerance < screen.chord_tolerance { &screen } else { options };
        let sample = self.sample(start)?;
        // Finer triangles leave a gap of the drawing where it is.
        let open = if self.kind() == BodyKind::Solid { open_faces(&sample, &self.faces) } else { None };
        // The allowance is for exact work. This ends at its triangle limit, or on Cancel.
        let policy = RequestPolicy::Limited(crate::request::UNLIMITED_WORK);
        let fitted =
            on_request_allowance(policy, "tessellate", |dec| mesh::fit(&sample, &self.surfaces(dec)?, chord, dec));
        let fitted = match fitted {
            Ok(fitted) => fitted,
            // A stopped request writes nothing. A body whose surfaces cannot be read is
            // still written, and says its distance is not known.
            Err(refusal) if refusal.code.contains("deadline") || refusal.code.contains("budget") => {
                return Err(crate::query_error("tessellate", refusal));
            }
            Err(_) => return Ok(SampledMesh { mesh: self.mesh(start)?, stray_mm: None, open }),
        };
        if fitted.positions.iter().flatten().any(|v| !(*v as f32).is_finite()) {
            return Err(KernelError::Unsupported("The display coordinates cannot be represented on screen".into()));
        }
        // The file holds 32-bit numbers, which move a point by up to half their spacing.
        let far = fitted.positions.iter().flatten().fold(0.0_f64, |far, v| far.max(v.abs()));
        let written = far * f64::from(f32::EPSILON);
        let triangles = fitted.triangles.iter().map(|(corners, key)| (*corners, self.faces[key]));
        let mesh = Mesh { unproved: true, ..convert::triangles(&fitted.positions, triangles) };
        Ok(SampledMesh { mesh, stray_mm: fitted.stray.map(|stray| stray + written), open })
    }

    pub(crate) fn edges(&self, options: &catallax_mesh::MeshOptions) -> KernelResult<Vec<EdgePolyline>> {
        let sample = self.sample(options)?;
        Ok(sample
            .edges
            .iter()
            .map(|edge| EdgePolyline {
                edge: self.edges[&edge.edge],
                points: edge.vertices.iter().map(|v| sample.positions[*v].into()).collect(),
            })
            .collect())
    }

    /// The faces the display leaves out, and those of the file the body could not take.
    pub(crate) fn undrawn_faces(&self) -> KernelResult<Vec<UndrawnFace>> {
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let unread = if let Geometry::Opened(opened) = &self.geometry { &opened.left_out[..] } else { &[] };
        let unread = unread.iter().map(|(face, why)| UndrawnFace { face: *face, empty: false, why: why.clone() });
        Ok(sample
            .omitted
            .iter()
            .filter_map(|left| match left {
                PreviewOmission::Face { face, reason } => Some(UndrawnFace {
                    face: *self.faces.get(face)?,
                    empty: reason.code == WITHOUT_AREA,
                    why: format!("{}: {}", reason.code, reason.detail),
                }),
                PreviewOmission::Edge { .. } => None,
            })
            .chain(unread)
            .collect())
    }

    /// Faces, edges and vertices, measured on the default display sample.
    pub(crate) fn topology(&self) -> KernelResult<Arc<Topology>> {
        if let Some(topology) = self.topology.get() {
            return Ok(topology.clone());
        }
        let mut computed = self.compute_topology()?;
        if self.recipe_built
            && let Some(BodyAccuracy::Approximate { tolerance_mm }) = &self.stated
            && let Ok(tolerance) = tolerance_mm.parse::<f64>()
        {
            for face in &mut computed.faces {
                face.accuracy = FaceAccuracy::Approximate { tolerance_mm: tolerance };
            }
        }
        let topology = Arc::new(computed);
        Ok(self.topology.get_or_init(|| topology).clone())
    }

    fn compute_topology(&self) -> KernelResult<Topology> {
        if let Geometry::Opened(opened) = &self.geometry {
            return imported::topology(self, opened);
        }
        self.compute_numerical_topology(self.body()?)
    }

    fn compute_numerical_topology(&self, body: &Admission) -> KernelResult<Topology> {
        let options = catallax_mesh::MeshOptions::default();
        let chord = options.chord_tolerance.to_f64_nearest();
        let sample = self.sample(&options)?;
        let definition = body.definition();
        let tolerance = body.options().tolerance_mm.to_f64_nearest();
        let point = |i: usize| Vec3::from(sample.positions[i]);
        let mut adjacency: BTreeMap<usize, Vec<FaceId>> = BTreeMap::new();
        let mut faces = Vec::new();
        let drawn = drawn(&sample);
        for face in &definition.faces {
            let id = self.faces[&face.key];
            let triangles: Vec<_> = drawn
                .get(face.key.as_str())
                .into_iter()
                .flatten()
                .flat_map(|range| sample.triangles[range.clone()].iter())
                .map(|t| t.vertices.map(point))
                .collect();
            let (area, centroid) = area_centroid(&triangles);
            if area <= 0.0 {
                return Err(KernelError::QueryFailed {
                    query: "topology".into(),
                    code: 0,
                    message: format!("the approximate display of face {} has no area", face.key),
                });
            }
            let mut edges = Vec::new();
            for trim in face.loops.iter().flatten() {
                edges.push(self.edges[&definition.edges[trim.edge].key]);
                adjacency.entry(trim.edge).or_default().push(id);
            }
            let (_, normal) = convert::outward_plane(&face.surface, face.sense, tolerance)
                .map_err(|e| crate::query_error("face_plane", e))?;
            faces.push(FaceInfo {
                id,
                surface: convert::surface_kind(&face.surface, tolerance),
                accuracy: FaceAccuracy::Approximate { tolerance_mm: tolerance },
                area,
                centroid,
                bbox: bounds(triangles.iter().flatten().copied(), chord),
                edges,
                normal,
                origins: self.face_origins.get(&id).cloned().unwrap_or_default(),
            });
        }
        let polylines: BTreeMap<&str, Vec<Vec3>> = sample
            .edges
            .iter()
            .map(|edge| (edge.edge.as_str(), edge.vertices.iter().map(|v| point(*v)).collect()))
            .collect();
        let mut edges = Vec::new();
        for (index, edge) in definition.edges.iter().enumerate() {
            let points = polylines
                .get(edge.key.as_str())
                .cloned()
                .unwrap_or_else(|| edge.vertices.iter().map(|v| position(&definition.vertices[*v].position)).collect());
            let length = points.windows(2).map(|p| p[0].distance(p[1])).sum();
            edges.push(EdgeInfo {
                id: self.edges[&edge.key],
                curve: match edge.curve.kind() {
                    CatCurve::Line => CurveKind::Line,
                    CatCurve::Circle => CurveKind::Circle,
                    CatCurve::Ellipse => CurveKind::Ellipse,
                    _ => CurveKind::Other,
                },
                length,
                midpoint: along(&points, length / 2.0),
                bbox: bounds(points.iter().copied(), chord),
                faces: adjacency.remove(&index).unwrap_or_default(),
                construction_origins: None,
                vertices: edge
                    .vertices
                    .iter()
                    .map(|v| self.vertices[&definition.vertices[*v].key])
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
        }
        let mut ending = convert::ending_at(&edges);
        let vertices: Vec<_> = definition
            .vertices
            .iter()
            .map(|vertex| {
                let id = self.vertices[&vertex.key];
                VertexInfo { id, position: position(&vertex.position), edges: ending.remove(&id).unwrap_or_default() }
            })
            .collect();
        Ok(Topology {
            kind: self.kind(),
            edges,
            vertex_count: vertices.len(),
            vertices,
            bbox: around(&faces),
            faces,
            display_chord_height: Some(chord),
            index: Default::default(),
        })
    }

    /// Volume, area, centre of mass and inertia, with the likely error of the volume.
    pub(crate) fn mass_properties(&self) -> KernelResult<MassProperties> {
        self.weighed().map(|weighed| weighed.mass)
    }

    fn weighed(&self) -> KernelResult<Arc<Weighed>> {
        if let Some(weighed) = self.mass.get() {
            return weighed.clone();
        }
        let weighed = match on_request_allowance(RequestPolicy::Query, "mass_properties", |dec| self.weigh(dec)) {
            Ok(weighed) => Ok(Arc::new(weighed)),
            Err(refusal) if weight::lasting(&refusal) => Err(weight::refused(refusal, self.unsure_face())),
            Err(refusal) => return Err(crate::query_error("mass_properties", refusal)),
        };
        self.mass.get_or_init(|| weighed).clone()
    }

    fn weigh(&self, dec: &mut Decider) -> Result<Weighed, Refusal> {
        if self.kind() == BodyKind::Sheet {
            return Err(Refusal::new(weight::NOT_SOLID, "a surface body encloses nothing"));
        }
        let mut parts = Vec::new();
        let mut faces = BTreeMap::new();
        let mut add = |weight: catallax_measure::weigh::Weight, keys: Vec<String>| {
            faces.extend(keys.into_iter().zip(weight::faces(&weight)));
            parts.push(weight);
        };
        if let Geometry::Opened(opened) = &self.geometry {
            for index in &opened.bodies {
                let (weight, keys) = imported::weigh(&opened.file, *index, dec)?;
                add(weight, keys);
            }
        } else {
            let body =
                self.body().map_err(|_| Refusal::new("measure.unread", "the body has no geometry of its own"))?;
            let (model, id) = body.solid();
            let keys: Vec<String> = model
                .faces_of_body(id)
                .into_iter()
                .zip(body.definition().faces.iter().map(|face| face.key.clone()))
                .map(|(_, key)| key)
                .collect();
            add(catallax_measure::weigh::weigh_body(model, id, catallax_measure::weigh::WITHIN, dec)?, keys);
        }
        Ok(Weighed { mass: weight::total(&parts, true), faces })
    }

    /// The face of the body's file that nothing says for sure which side of is material.
    fn unsure_face(&self) -> Option<&str> {
        let Geometry::Opened(opened) = &self.geometry else { return None };
        opened.bodies.iter().find_map(|index| opened.file.unsure_side(*index)).map(|side| side.face.as_str())
    }

    /// Each face's surface, to carry its display onto.
    fn surfaces(&self, dec: &mut Decider) -> Result<mesh::Surfaces<'_>, Refusal> {
        match &self.geometry {
            Geometry::Opened(opened) => imported::surfaces(opened, dec),
            _ => {
                let body = self.body().map_err(|_| Refusal::new("approximate.surfaces", "the body has no surfaces"))?;
                let (model, id) = body.solid();
                let keys: BTreeMap<_, _> = model
                    .faces_of_body(id)
                    .into_iter()
                    .zip(body.definition().faces.iter().map(|face| face.key.clone()))
                    .collect();
                imported::model_surfaces(model, id, |face| keys[&face].clone(), dec)
            }
        }
    }

    /// Mass properties already estimated, without starting.
    pub(crate) fn cached_mass(&self) -> Option<MassProperties> {
        self.mass.get()?.as_ref().ok().map(|weighed| weighed.mass)
    }

    /// Catallax admitted the body under its stated tolerance; an exact check has no
    /// model to run on.
    pub(crate) fn validation(&self) -> Validation {
        let kind = self.kind();
        Validation { valid: true, kind, manifold_solid: kind == BodyKind::Solid, issues: Vec::new() }
    }

    /// The length of one edge, estimated on the display sample.
    pub(crate) fn edge_length(&self, edge: EdgeId) -> KernelResult<Measurement> {
        let topology = self.topology()?;
        let edge = topology.edge(edge).ok_or_else(|| KernelError::InvalidInput(format!("no edge {edge:?}")))?;
        Ok(estimate(edge.length))
    }

    /// The area of one face.
    pub(crate) fn face_area(&self, face: FaceId) -> KernelResult<Measurement> {
        self.face_numbers(face).map(|(area, _)| estimate(area))
    }

    /// One face's area and area centroid: measured with the solid it is a face of, and estimated on
    /// the display sample for a surface body. A solid that has no weight gives none.
    pub(crate) fn face_numbers(&self, face: FaceId) -> KernelResult<(f64, Vec3)> {
        if self.kind() == BodyKind::Solid {
            let key = self.faces.iter().find(|(_, id)| **id == face).map(|(key, _)| key.as_str());
            let key = key.ok_or_else(|| KernelError::InvalidInput(format!("no face {face:?}")))?;
            if let Some(numbers) = self.weighed()?.faces.get(key) {
                return Ok(*numbers);
            }
        }
        // Read in place: this is asked on every frame a face is shown.
        if self.topology.get().is_none() {
            self.topology()?;
        }
        let found = self.topology.get().and_then(|topology| topology.face(face));
        let found = found.ok_or_else(|| KernelError::InvalidInput(format!("no face {face:?}")))?;
        Ok((found.area, found.centroid))
    }

    /// The tolerance and rounding a STEP file with PMI states for this body.
    pub(crate) fn pmi_report(&self) -> (bool, Option<ApproximateStep>) {
        if matches!(self.geometry, Geometry::Opened(_)) {
            if self.recipe_built {
                let tolerance_mm = match &self.stated {
                    Some(BodyAccuracy::Approximate { tolerance_mm }) => tolerance_mm.parse().unwrap_or(0.0),
                    _ => 0.0,
                };
                return (
                    false,
                    Some(ApproximateStep {
                        tolerance_mm,
                        max_length_rounding_mm: self.rounding_mm.as_ref().map(crate::step::f64_up).unwrap_or(0.0),
                    }),
                );
            }
            return (true, None);
        }
        let tolerance_mm = self.body().map(|body| body.options().tolerance_mm.to_f64_nearest()).unwrap_or(0.0);
        (self.opened_solid(), Some(ApproximateStep { tolerance_mm, max_length_rounding_mm: 0.0 }))
    }

    /// The body as a numerical STEP file: the file states that it is approximate. Catallax
    /// bounds the rounding of each written length, not the file's distance from the body.
    pub(crate) fn export_step(&self, options: &StepOptions) -> KernelResult<StepExport> {
        if let Geometry::Opened(opened) = &self.geometry {
            let mut export = imported::export_step(opened, options)?;
            if self.recipe_built {
                let tolerance_mm = match &self.stated {
                    Some(BodyAccuracy::Approximate { tolerance_mm }) => tolerance_mm.parse().unwrap_or(0.0),
                    _ => 0.0,
                };
                export.report.approximate = Some(ApproximateStep {
                    tolerance_mm,
                    max_length_rounding_mm: self.rounding_mm.as_ref().map(crate::step::f64_up).unwrap_or(0.0),
                });
                export.report.tolerant = false;
            }
            return Ok(export);
        }
        let limit = Rational::from_f64_exact(options.tolerance)
            .filter(|limit| limit.sign() == catallax_numbers::Sign::Positive)
            .ok_or_else(|| KernelError::InvalidInput("the STEP tolerance must be a positive number".into()))?;
        let body = self.body()?;
        let written = on_request_allowance(RequestPolicy::Export, "export_step", |dec| {
            catallax_import::tolerant::edit::write_fitted(body, Some(&limit), dec)
        })
        .map_err(|error| crate::query_error("export_step", error))?;
        let text = String::from_utf8(written.bytes).map_err(|e| KernelError::QueryFailed {
            query: "export_step".into(),
            code: 0,
            message: e.to_string(),
        })?;
        let text = imported::named_text(text, &options.product_name);
        let [faces, edges, vertices] = imported::step_counts(&text);
        Ok(StepExport {
            text,
            report: StepReport {
                max_deviation: NOT_ESTABLISHED.into(),
                max_deviation_mm: 0.0,
                fit_mm: 0.0,
                // The file's distance from the body is not established, so it is never
                // shown to meet the requested tolerance, however small the rounding.
                within_tolerance: false,
                solids: usize::from(self.kind() == BodyKind::Solid),
                faces,
                edges,
                vertices,
                fitted_curves: 0,
                added_vertices: 0,
                added_edges: 0,
                removed_faces: 0,
                removed_edges: 0,
                warnings: Vec::new(),
                tolerant: self.opened_solid(),
                approximate: Some(ApproximateStep {
                    tolerance_mm: body.options().tolerance_mm.to_f64_nearest(),
                    max_length_rounding_mm: crate::step::f64_up(&written.rounding_mm),
                }),
            },
            views: Vec::new(),
        })
    }

    /// About how many bytes this body keeps: its definition and its samples.
    pub(crate) fn retained_bytes(&self) -> usize {
        const FACE: usize = 2048;
        const EDGE: usize = 512;
        let mut bytes = self.faces.len() * FACE + self.edges.len() * EDGE;
        if let Geometry::Opened(Opened { written: Some(written), .. }) = &self.geometry {
            bytes += written.len();
        }
        self.samples.each(|m| {
            bytes += m.positions.len() * 24
                + m.triangles.len() * 32
                + m.faces.len() * 64
                + m.edges.iter().map(|e| 64 + e.vertices.len() * 8).sum::<usize>()
        });
        bytes
    }
}

pub(crate) fn stopped() -> bool {
    Interrupt::current().is_some_and(|interrupt| interrupt.stopped())
}

/// The numerical STEP writer's standalone allowance is smaller than the application's.
/// Approximations use the enclosing display or export request, including when sampled via STEP.
pub(crate) fn on_request_allowance<T>(
    policy: RequestPolicy,
    operation: &str,
    run: impl FnOnce(&mut Decider) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let observed = || crate::numerical(operation, |dec| run(dec).map(catallax_numbers::Answer::exact));
    let (result, work) = policy.run(observed);
    if work.exhausted_here() {
        return Err(Refusal::new(
            "numbers.operation-budget",
            format!("{operation} exhausted the application's work allowance"),
        ));
    }
    result.map(|answer| answer.value)
}

/// Why a display leaves out a face whose boundary runs out and back along one trace.
const WITHOUT_AREA: &str = "mesh.preview-face-without-area";

/// The faces at which the drawing of a solid does not close, or `None` where it does. Catallax
/// names the first [`SampledMesh::OPEN_NAMED`] of them by their keys, in words only.
fn open_faces(sample: &Sample, faces: &BTreeMap<String, FaceId>) -> Option<Vec<FaceId>> {
    let refusal = sample.closed().err()?;
    let named = faces.iter().filter(|(key, _)| refusal.detail.contains(&format!("face {key:?} is ")));
    Some(named.map(|(_, face)| *face).collect())
}

/// The refusal of a display sample that leaves out a face of the body.
const INCOMPLETE: &str = "approximate.display-incomplete";

/// The quoted name, as STEP text writes it, of each entity of these types, by entity
/// name such as `#12`.
fn entity_labels(step: &[u8], types: &[&str]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(step);
    let mut labels = BTreeMap::new();
    for statement in statements(&text) {
        let statement = statement.trim();
        let Some((entity, rest)) = statement.split_once('=') else { continue };
        let (entity, rest) = (entity.trim(), rest.trim_start());
        if !entity.starts_with('#') {
            continue;
        }
        let arguments = |kind: &&str| rest.strip_prefix(kind)?.trim_start().strip_prefix('(');
        let Some(argument) = types.iter().find_map(arguments) else { continue };
        let argument = argument.trim_start();
        if let Some(label) = quoted(argument) {
            labels.insert(entity.to_owned(), label);
        }
    }
    labels
}

/// The name STEP text gives each of its solids and surface models, by entity name such as
/// `#12`.
pub(crate) fn step_body_names(step: &[u8]) -> BTreeMap<String, String> {
    const BODIES: [&str; 5] = [
        "MANIFOLD_SOLID_BREP",
        "BREP_WITH_VOIDS",
        "FACETED_BREP",
        "SHELL_BASED_SURFACE_MODEL",
        "FACE_BASED_SURFACE_MODEL",
    ];
    entity_labels(step, &BODIES).into_iter().map(|(entity, literal)| (entity, spelled(&literal))).collect()
}

/// What a STEP string literal says: a doubled quote and backslash, and the encodings of
/// ISO 10303-21 for letters beyond ASCII.
fn spelled(literal: &str) -> String {
    let mut rest = literal.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(literal);
    let mut said = String::new();
    let hex = |digits: &str| u32::from_str_radix(digits, 16).ok();
    while let Some(next) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("''").or_else(|| rest.strip_prefix("\\\\")) {
            said.push(next);
            rest = after;
        } else if let Some((wide, after)) = rest
            .strip_prefix("\\X2\\")
            .map(|after| (4, after))
            .or_else(|| rest.strip_prefix("\\X4\\").map(|after| (8, after)))
        {
            let (codes, after) = after.split_once("\\X0\\").unwrap_or((after, ""));
            let units = codes.as_bytes().chunks(wide).filter_map(|code| hex(std::str::from_utf8(code).ok()?));
            if wide == 4 {
                let units = units.filter_map(|unit| u16::try_from(unit).ok());
                said.extend(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
            } else {
                said.extend(units.filter_map(char::from_u32));
            }
            rest = after;
        } else if let Some(after) = rest.strip_prefix("\\X\\")
            && let Some(code) = after.get(..2).and_then(hex)
        {
            said.extend(char::from_u32(code));
            rest = &after[2..];
        } else if let Some(after) = rest.strip_prefix("\\S\\")
            && let Some(letter) = after.chars().next()
        {
            said.extend(char::from_u32(letter as u32 + 128));
            rest = &after[letter.len_utf8()..];
        } else {
            said.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    said
}

/// The statements of STEP text: split at each `;` outside a string literal and a comment,
/// which is no part of a statement. A literal writes its own quote doubled, so a doubled
/// quote neither opens nor closes one.
fn statements(text: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut start = 0;
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(next) = text[at..].find(['\'', ';', '/']) {
        let i = at + next;
        at = i + 1;
        match text.as_bytes()[i] {
            // A doubled quote toggles twice, which leaves the state as it was.
            b'\'' => quoted = !quoted,
            b';' if !quoted => {
                spans.push((start, i));
                start = at;
            }
            b'/' if !quoted && text[at..].starts_with('*') => {
                at = text[at..].find("*/").map_or(text.len(), |end| at + end + 2);
                // Writers put comments between statements.
                if text[start..i].trim().is_empty() {
                    start = at;
                }
            }
            _ => {}
        }
    }
    spans.push((start, text.len()));
    spans.into_iter().map(move |(from, to)| &text[from..to])
}

/// A STEP string literal at the start of `text`, quotes and escapes included.
fn quoted(text: &str) -> Option<String> {
    let mut chars = text.char_indices();
    if chars.next()?.1 != '\'' {
        return None;
    }
    let mut end = None;
    let mut chars = chars.peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\'' {
            if chars.peek().is_some_and(|(_, next)| *next == '\'') {
                chars.next();
                continue;
            }
            end = Some(i);
            break;
        }
    }
    Some(text[..=end?].to_owned())
}

/// `value` as a STEP string literal, written as Catallax's STEP writer writes it.
#[cfg(test)]
fn step_string(value: &str) -> String {
    let mut out = String::from("'");
    for c in value.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            _ => {
                out.push_str("\\X2\\");
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("{unit:04X}"));
                }
                out.push_str("\\X0\\");
            }
        }
    }
    out.push('\'');
    out
}

/// A value with no claimed bound.
fn estimate(value: f64) -> Measurement {
    Measurement { value, lo: value, hi: value, certainty: Certainty::Approximate }
}

/// The accuracy of a body built within its tolerance.
fn within(body: &Admission) -> BodyAccuracy {
    BodyAccuracy::Approximate { tolerance_mm: decimal(&body.options().tolerance_mm) }
}

/// A decimal for `value`, exact when it terminates, else to 20 significant places.
pub(super) fn decimal(value: &Rational) -> String {
    let (lo, hi) = value.to_decimal_bounds(20);
    if lo == hi { lo } else { hi }
}

fn position(p: &[Rational; 3]) -> Vec3 {
    Vec3::from(p.each_ref().map(Rational::to_f64_nearest))
}

/// The point `distance` along a polyline.
fn along(points: &[Vec3], distance: f64) -> Vec3 {
    let mut left = distance;
    for pair in points.windows(2) {
        let step = pair[0].distance(pair[1]);
        if step >= left && step > 0.0 {
            return pair[0] + (pair[1] - pair[0]) * (left / step);
        }
        left -= step;
    }
    points.last().copied().unwrap_or(Vec3::ZERO)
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

/// The box around a body's faces. Its display can hold points that no face uses, which lie
/// anywhere. A face with no place has an empty box.
pub(crate) fn around(faces: &[FaceInfo]) -> Aabb {
    let placed = faces.iter().map(|face| face.bbox).filter(|bbox| bbox.min != bbox.max);
    bounds(placed.flat_map(|bbox| [bbox.min, bbox.max]), 0.0)
}

/// The triangles of each face a display drew, by the face's key.
fn drawn(sample: &Sample) -> HashMap<&str, Vec<std::ops::Range<usize>>> {
    let mut drawn: HashMap<&str, Vec<_>> = HashMap::new();
    for face in &sample.faces {
        drawn.entry(face.face.as_str()).or_default().push(face.triangles.clone());
    }
    drawn
}

/// Area and area centroid of triangles.
fn area_centroid(triangles: &[[Vec3; 3]]) -> (f64, Vec3) {
    let mut area = 0.0;
    let mut moment = Vec3::ZERO;
    for [a, b, c] in triangles {
        let weight = (*b - *a).cross(*c - *a).length() * 0.5;
        area += weight;
        moment = moment + (*a + *b + *c) * (weight / 3.0);
    }
    (area, if area > 0.0 { moment * (1.0 / area) } else { Vec3::ZERO })
}

/// The middle of the box around these points.
fn box_middle(points: impl Iterator<Item = Vec3>) -> Vec3 {
    let around = bounds(points, 0.0);
    (around.min + around.max) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_with_a_hole_names_the_faces_around_it() {
        let keys = ["a", "b", "c", "d"].map(String::from);
        let faces: BTreeMap<_, _> = keys.iter().cloned().zip((1..).map(FaceId::from_raw)).collect();
        let whole = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
        let mut sample = Sample {
            positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            triangles: whole
                .iter()
                .zip(&keys)
                .map(|(v, k)| catallax_mesh::Triangle { vertices: *v, face: k.clone() })
                .collect(),
            ..Default::default()
        };
        assert_eq!(open_faces(&sample, &faces), None);
        sample.triangles.remove(1);
        assert_eq!(open_faces(&sample, &faces), Some([1, 3, 4].map(FaceId::from_raw).to_vec()));
        sample.triangles.clear();
        assert_eq!(open_faces(&sample, &faces), Some(Vec::new()));
    }

    #[test]
    fn entity_labels_read_quoted_names_with_escaped_quotes() {
        let text =
            b"#12=ADVANCED_FACE('FaceId(3)',(#4),#5,.T.);\n#13 = EDGE_CURVE('it''s',#1,#2,#3,.T.);\n#14=PLANE('x',#9);";
        let labels = entity_labels(text, &["ADVANCED_FACE", "EDGE_CURVE"]);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels["#12"], step_string("FaceId(3)"));
        assert_eq!(labels["#13"], step_string("it's"));
        // A semicolon or a doubled quote inside the quotes ends nothing.
        let text = b"#42=ADVANCED_FACE('cap;top',(#4),#5,.T.);\n#43=EDGE_CURVE('a'';b',#1,#2,#3,.T.);";
        let labels = entity_labels(text, &["ADVANCED_FACE", "EDGE_CURVE"]);
        assert_eq!(labels["#42"], step_string("cap;top"));
        assert_eq!(labels["#43"], step_string("a';b"));
        // A comment is no statement, whatever it says. Neither does a stroke open one.
        let text = b"ENDSEC;\n/* a surface's; report */\n/* more */\n#7=ADVANCED_FACE('a/*b',(#4),#5,.T.);";
        let labels = entity_labels(text, &["ADVANCED_FACE"]);
        assert_eq!(labels["#7"], step_string("a/*b"));
    }
}
