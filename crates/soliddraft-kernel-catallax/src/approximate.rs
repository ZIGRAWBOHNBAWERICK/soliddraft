//! Unproved bodies: numerical constructions and tolerant imports.
//!
//! Numerical bodies have no exact model. Tolerant imports may retain a checked healed
//! model, whose certificate does not cover the original source. Display, picking,
//! measurements and mass properties use unproved samples and remain estimates.
//! Use native trims for fitted sweeps, deformations and sheets. A STEP round trip
//! can lose their seam charts.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use catallax_app::{NumericalApplicationBody, NumericalBody};
use catallax_mesh::{PreviewMesh, PreviewOptions};
use catallax_numbers::{Decider, Rational, Refusal};
use catallax_shapes::CurveKind as CatCurve;
use catallax_topology::numerical::surface::SplineSurfaceBody;
use soliddraft_kernel_api::*;

use crate::{RequestPolicy, convert};

mod cover;
mod imported;
mod mesh;
mod pairs;
mod reading;

pub(crate) use imported::{earlier_faces, faces_from_checkpoint, imported_tolerance};

enum Geometry {
    Sheet(Box<SplineSurfaceBody>),
    Numerical(Arc<NumericalApplicationBody>),
    Imported { opened: Arc<catallax_import::tolerant::opened::OpenedStep>, index: usize },
    Direct(Arc<catallax_import::direct::DirectSolid>),
}

/// The display sample of a numerical body, keyed by its definition's face and edge keys.
pub(crate) type Sample = PreviewMesh<String, String>;

/// A numerical body, its interface ids and what has been read from its sample.
pub(crate) struct Approximate {
    geometry: Geometry,
    /// For a body read from a STEP file to a tolerance, as it was read or after features,
    /// what it states of its accuracy. Its recipe cannot be built again from the file.
    imported: Option<BodyAccuracy>,
    /// The rational fit a numerical body was admitted from, when the adapter built it,
    /// which measures it within Catallax's enclosures.
    fitted: Option<Arc<crate::sweep::Fitted>>,
    pub faces: BTreeMap<String, FaceId>,
    pub edges: BTreeMap<String, EdgeId>,
    pub vertices: BTreeMap<String, VertexId>,
    /// Each face's origins in the interface's terms.
    pub face_origins: BTreeMap<FaceId, Vec<Origin>>,
    samples: crate::MeshCache<Sample>,
    // Only answers are kept. A refusal may be the caller's allowance running out, and the
    // next caller, with a fresh one, must get the answer and not that refusal again.
    topology: OnceLock<Topology>,
    // A measurement's refusal is kept too, when the caller had the whole allowance: the
    // next would be refused the same, after the same work.
    mass: OnceLock<KernelResult<Arc<cover::Measured>>>,
}

/// A planar face's support plane in exact numbers: its normal, a point on it, and whether
/// the face's material normal runs with the normal.
pub(crate) type FacePlane = ([Rational; 3], [Rational; 3], bool);

/// A feature that has no construction for a body built within a tolerance.
pub(crate) fn feature_after() -> KernelError {
    KernelError::Unsupported(AFTER_APPROXIMATE_BODY.into())
}

/// What an imported body that is not exact cannot do yet: whatever Catallax has no
/// construction for on such a body.
pub(crate) fn not_yet() -> KernelError {
    KernelError::Unsupported("Coming soon".into())
}

fn entity_ids<'a, I: Copy>(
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
    /// Keeps the numerical parent's ids by definition key and names new faces through
    /// the exact parents and tags. A blend names the picked edge among `selected_edges`
    /// when two edges share its name.
    pub(crate) fn new(
        outcome: Arc<NumericalApplicationBody>,
        fitted: Option<Arc<crate::sweep::Fitted>>,
        parents: &[&convert::Ids],
        before: Option<&Self>,
        tags: &BTreeMap<String, OpTag>,
        selected_edges: &[EdgeId],
        next: &mut u64,
    ) -> Self {
        let mut id = || {
            *next += 1;
            *next
        };
        let definition = outcome.body().definition();
        let faces = entity_ids(definition.faces.iter().map(|face| &face.key), before.map(|b| &b.faces), || {
            FaceId::from_raw(id())
        });
        let edges = entity_ids(definition.edges.iter().map(|edge| &edge.key), before.map(|b| &b.edges), || {
            EdgeId::from_raw(id())
        });
        let vertices =
            entity_ids(definition.vertices.iter().map(|vertex| &vertex.key), before.map(|b| &b.vertices), || {
                VertexId::from_raw(id())
            });
        let face_origins = faces
            .iter()
            .map(|(key, face)| {
                let mut named: Vec<Origin> = outcome
                    .face_origins()
                    .get(key)
                    .into_iter()
                    .flatten()
                    .filter_map(|origin| convert::named_origin_for_edges(origin, parents, tags, selected_edges))
                    .chain(before.and_then(|b| b.face_origins.get(face)).into_iter().flatten().cloned())
                    .collect();
                named.sort();
                named.dedup();
                (*face, named)
            })
            .collect();
        Approximate {
            geometry: Geometry::Numerical(outcome),
            imported: before.and_then(|b| b.imported.clone()),
            fitted,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            mass: OnceLock::new(),
        }
    }

    pub(crate) fn from_sheet(sheet: SplineSurfaceBody, next: &mut u64) -> Self {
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
            imported: None,
            fitted: None,
            face_origins: BTreeMap::new(),
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            mass: OnceLock::new(),
        }
    }

    pub(crate) fn sheet(&self) -> Option<&SplineSurfaceBody> {
        if let Geometry::Sheet(sheet) = &self.geometry { Some(sheet) } else { None }
    }

    pub(crate) fn body(&self) -> KernelResult<&NumericalBody> {
        match &self.geometry {
            Geometry::Sheet(sheet) => Ok(sheet.body()),
            Geometry::Numerical(outcome) => Ok(outcome.body()),
            Geometry::Direct(solid) => match solid.body() {
                catallax_import::tolerant::opened::BodyView::Numerical(body) => Ok(body),
                _ => unreachable!("a completed direct edit is numerical"),
            },
            Geometry::Imported { opened, index } => match opened.body(*index) {
                Some(catallax_import::tolerant::opened::BodyView::Numerical(body)) => Ok(body),
                _ => Err(not_yet()),
            },
        }
    }

    pub(crate) fn accuracy(&self) -> BodyAccuracy {
        // A feature leaves an imported part stating what it stated.
        if let Some(stated) = &self.imported {
            return stated.clone();
        }
        match &self.geometry {
            Geometry::Numerical(outcome) => within(outcome.body()),
            Geometry::Sheet(sheet) => within(sheet.body()),
            Geometry::Imported { .. } | Geometry::Direct(_) => unreachable!("an imported body states its accuracy"),
        }
    }

    /// The body's float description for a GPU preview, keyed by interface ids, or
    /// `None` where it has none to give.
    pub(crate) fn gpu_description(
        &self,
        options: &catallax_mesh::float::DisplayOptions,
    ) -> KernelResult<Option<crate::gpu_preview::Description>> {
        let Ok(body) = self.body() else { return Ok(None) };
        let Ok(described) = catallax_mesh::float::describe_numerical_body(body, options) else { return Ok(None) };
        crate::gpu_preview::rekey(described, |key| self.faces.get(key).copied(), |key| self.edges.get(key).copied())
            .map(Some)
    }

    /// Return the imported solid before or after a direct edit.
    pub(crate) fn direct_input(&self, dec: &mut Decider) -> KernelResult<Arc<catallax_import::direct::DirectSolid>> {
        use catallax_import::direct::DirectSolid;

        match &self.geometry {
            Geometry::Direct(solid) => Ok(Arc::clone(solid)),
            Geometry::Imported { opened, index } => DirectSolid::from_opened(Arc::clone(opened), *index, dec)
                .map(Arc::new)
                .map_err(|_| crate::gap("Editing this imported solid")),
            // Faces of a drilled import are still imported faces; editing them waits.
            Geometry::Numerical(_) if self.imported_solid() => Err(not_yet()),
            Geometry::Sheet(_) | Geometry::Numerical(_) => {
                Err(KernelError::InvalidInput("Pick a face on an imported STEP body".into()))
            }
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
        let catallax_import::tolerant::opened::BodyView::Numerical(body) = solid.body() else {
            unreachable!("a completed direct edit is numerical")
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
        let edited = solid.history().last().expect("a completed edit has a record");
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
        let imported = Some(within(body));
        Self {
            geometry: Geometry::Direct(Arc::new(solid)),
            imported,
            fitted: None,
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            mass: OnceLock::new(),
        }
    }

    /// Whether a feature built this body, so that its recipe builds it again.
    pub(crate) fn numerical(&self) -> bool {
        !self.imported_solid() && matches!(self.geometry, Geometry::Numerical(_))
    }

    /// Whether the body was read from a file to a tolerance, before or after features.
    pub(crate) fn imported_solid(&self) -> bool {
        self.imported.is_some()
    }

    /// Drills `hole`, a Hole step of the body, as Catallax drills any body with tolerant
    /// entities. The answer holds the body and the origins of its new walls.
    pub(crate) fn drill(
        &self,
        hole: &catallax_recipe::Operation,
        step: &catallax_recipe::StepId,
        dec: &mut Decider,
    ) -> Result<(NumericalBody, BTreeMap<String, Vec<catallax_recipe::Origin>>), Refusal> {
        use catallax_features::hole::{HoleTool, through_tolerant};
        use catallax_numbers::Sign;
        use catallax_recipe::{HoleDepth, HolePart, Operation, Role};

        let Operation::Hole { at, diameter, depth, tip, head, .. } = hole else {
            unreachable!("a hole step");
        };
        if !matches!(depth, HoleDepth::Through) || head.is_some() {
            return Err(Refusal::new("hole.numerical-tool", "only a plain through hole has a construction here"));
        }
        let mut body = self
            .body()
            .map_err(|_| Refusal::new("hole.numerical-tool", "the body has no numerical definition"))?
            .clone();
        // The tool only has to pass the whole body: a size no coordinate exceeds serves.
        let far = body
            .definition()
            .vertices
            .iter()
            .flat_map(|vertex| &vertex.position)
            .map(|value| value.to_f64_nearest().abs())
            .fold(1.0, f64::max);
        let far = Rational::from_f64_exact((far * 4.0).ceil())
            .ok_or_else(|| Refusal::new("hole.numerical-tool", "the body has no finite size"))?;
        let mut walls = BTreeMap::new();
        for place in at {
            let tool = HoleTool::new(place, diameter.value(), depth, tip, None, &far, dec)?;
            let drilled = through_tolerant::through(&body, &format!("{step}/{}", place.id), &tool, dec)?;
            if drilled.walls.is_empty() {
                return Err(Refusal::new(MISSES, "the hole meets no material"));
            }
            for (wall, [low, high]) in drilled.walls {
                // The placement point parts the tool's entry from its wall.
                let parts = [
                    (low.sign() == Sign::Negative).then_some(HolePart::Entry),
                    (high.sign() == Sign::Positive).then_some(HolePart::Wall),
                ];
                let origin = |part| catallax_recipe::Origin {
                    step: step.clone(),
                    role: Role::Hole { at: place.id.clone(), part },
                };
                walls.insert(wall, parts.into_iter().flatten().map(origin).collect());
            }
            body = drilled.body;
        }
        Ok((body, walls))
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
        let Ok(definition) = self.body().map(NumericalBody::definition) else { return Ok(None) };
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
        let Geometry::Numerical(outcome) = &self.geometry else { return Err(not_yet()) };
        let definition = outcome.body().definition();
        let index = definition
            .edges
            .iter()
            .position(|e| self.edges[&e.key] == edge)
            .ok_or(KernelError::UnknownEdge { body, edge })?;
        let key = &definition.edges[index].key;
        let mut origins = definition
            .faces
            .iter()
            .filter(|f| f.loops.iter().flatten().any(|trim| trim.edge == index))
            .filter_map(|f| outcome.face_origins().get(&f.key)?.first())
            .map(crate::native::pattern);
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
            Geometry::Imported { .. } | Geometry::Direct(_) => BodyKind::Solid,
            Geometry::Numerical(outcome) => match outcome.body().kind() {
                catallax_topology::BodyKind::Surface => BodyKind::Sheet,
                _ => BodyKind::Solid,
            },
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
        let mut faces =
            changes(&self.faces, parents.iter().flat_map(|p| p.faces.values().copied()), before.map(|b| &b.faces));
        let edges =
            changes(&self.edges, parents.iter().flat_map(|p| p.edges.values().copied()), before.map(|b| &b.edges));
        let vertices = changes(
            &self.vertices,
            parents.iter().flat_map(|p| p.vertices.values().copied()),
            before.map(|b| &b.vertices),
        );
        if let Some(before) = before
            && (self.imported_solid() || matches!(before.geometry, Geometry::Numerical(_)))
            && let Geometry::Numerical(new) = &self.geometry
            && let Ok(old) = before.body()
        {
            // The through-hole adds an inner loop to each surviving end cap.
            let old_loops: BTreeMap<_, _> =
                old.definition().faces.iter().map(|face| (&face.key, face.loops.len())).collect();
            faces.modified = new
                .body()
                .definition()
                .faces
                .iter()
                .filter(|face| old_loops.get(&face.key).is_some_and(|count| *count != face.loops.len()))
                .map(|face| self.faces[&face.key])
                .collect();
        }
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
            on_request_allowance(RequestPolicy::Display, "approximate_display", |dec| match &self.geometry {
                Geometry::Imported { opened, index } => {
                    imported::sample(opened, *index, &PreviewOptions::from(options), dec)
                }
                Geometry::Sheet(sheet) => {
                    catallax_mesh::preview_numerical_body(sheet.body(), &PreviewOptions::from(options), dec)
                }
                Geometry::Numerical(outcome) => {
                    let recipe = outcome.recipe();
                    let preview = PreviewOptions::from(options);
                    // A fitted fillet keeps its charts, so it is drawn from them. Reading
                    // a temporary STEP file of it ran out of the display's work allowance.
                    // A wrap onto a round face is drawn from its charts too: its fitted
                    // walls came back from that file creased, and the display did not close.
                    if self.kind() == BodyKind::Sheet
                        || catallax_features::general_sweep::requires_numerical(recipe)
                        || recipe.steps.iter().any(|step| {
                            use catallax_recipe::{FilletCorner, Operation};
                            matches!(
                                step.op,
                                Operation::Bend { .. }
                                    | Operation::Twist { .. }
                                    | Operation::Wrap { .. }
                                    | Operation::Fillet { corner: Some(FilletCorner::Curvature), .. }
                                    | Operation::FilletG2 { .. }
                                    | Operation::FilletVariable { .. }
                            )
                        })
                    {
                        catallax_mesh::preview_numerical_body(outcome.body(), &preview, dec)
                    } else {
                        sample_through_step(outcome.body(), &preview, dec)
                    }
                }
                Geometry::Direct(solid) => {
                    let catallax_import::tolerant::opened::BodyView::Numerical(body) = solid.body() else {
                        unreachable!("a completed direct edit is numerical")
                    };
                    sample_through_step(body, &PreviewOptions::from(options), dec)
                }
            })
            .map_err(|refusal| match refusal.code {
                INCOMPLETE => KernelError::Unsupported("The display of this approximate body is incomplete.".into()),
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

    /// The mesh to write an imported body with, as close to its faces as `chord` asks
    /// where they allow, with how far it was found to stray.
    pub(crate) fn export_mesh(&self, options: &catallax_mesh::MeshOptions, chord: f64) -> KernelResult<SampledMesh> {
        // A request that names no chord height gets the display's, as `tessellate` does.
        let chord = if chord > 0.0 { chord } else { options.chord_tolerance.to_f64_nearest() };
        let mut asked = options.clone();
        asked.chord_tolerance = Rational::from_f64_exact(chord)
            .ok_or_else(|| KernelError::InvalidInput("the chord height must be a number".into()))?;
        // A healed body has a checked model, which Catallax meshes to the chord itself.
        if let Geometry::Imported { opened, index } = &self.geometry
            && let Some((mesh, keys, stray)) = imported::healed_mesh(opened, *index, &asked)
        {
            let positions = mesh.positions;
            let triangles = mesh.triangles.into_iter().map(|t| (t.vertices, self.faces[&keys[&t.face]]));
            let mesh = Mesh { unproved: true, ..convert::triangles(&positions, triangles) };
            return Ok(SampledMesh { mesh, stray_mm: Some(stray) });
        }
        // The screen's own sample is where the refinement starts: a finer one is no
        // closer to the faces, and may not close.
        let screen = catallax_mesh::MeshOptions::default();
        let start = if options.chord_tolerance < screen.chord_tolerance { &screen } else { options };
        let sample = self.sample(start)?;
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
            Err(_) => return Ok(SampledMesh { mesh: self.mesh(start)?, stray_mm: None }),
        };
        if fitted.positions.iter().flatten().any(|v| !(*v as f32).is_finite()) {
            return Err(KernelError::Unsupported("The display coordinates cannot be represented on screen".into()));
        }
        // The file holds 32-bit numbers, which move a point by up to half their spacing.
        let far = fitted.positions.iter().flatten().fold(0.0_f64, |far, v| far.max(v.abs()));
        let written = far * f64::from(f32::EPSILON);
        let triangles = fitted.triangles.iter().map(|(corners, key)| (*corners, self.faces[key]));
        let mesh = Mesh { unproved: true, ..convert::triangles(&fitted.positions, triangles) };
        Ok(SampledMesh { mesh, stray_mm: fitted.stray.map(|stray| stray + written) })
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

    /// Faces, edges and vertices, measured on the default display sample.
    pub(crate) fn topology(&self) -> KernelResult<Topology> {
        if let Some(topology) = self.topology.get() {
            return Ok(topology.clone());
        }
        let topology = self.compute_topology()?;
        Ok(self.topology.get_or_init(|| topology).clone())
    }

    fn compute_topology(&self) -> KernelResult<Topology> {
        if let Geometry::Imported { opened, index } = &self.geometry {
            return imported::topology(self, opened, *index);
        }
        self.compute_numerical_topology(self.body()?)
    }

    fn compute_numerical_topology(&self, body: &NumericalBody) -> KernelResult<Topology> {
        let options = catallax_mesh::MeshOptions::default();
        let chord = options.chord_tolerance.to_f64_nearest();
        let sample = self.sample(&options)?;
        let definition = body.definition();
        let tolerance = body.options().tolerance_mm.to_f64_nearest();
        let point = |i: usize| Vec3::from(sample.positions[i]);
        let mut adjacency: BTreeMap<usize, Vec<FaceId>> = BTreeMap::new();
        let mut faces = Vec::new();
        for face in &definition.faces {
            let id = self.faces[&face.key];
            let triangles: Vec<_> = sample
                .faces
                .iter()
                .filter(|f| f.face == face.key)
                .flat_map(|f| sample.triangles[f.triangles.clone()].iter())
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
            let (_, normal) =
                convert::outward_plane(&face.surface, face.sense).map_err(|e| crate::query_error("face_plane", e))?;
            faces.push(FaceInfo {
                id,
                surface: convert::surface_kind(&face.surface),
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
        let vertices: Vec<_> = definition
            .vertices
            .iter()
            .map(|vertex| {
                let id = self.vertices[&vertex.key];
                VertexInfo {
                    id,
                    position: position(&vertex.position),
                    edges: edges.iter().filter(|e| e.vertices.contains(&id)).map(|e| e.id).collect(),
                }
            })
            .collect();
        Ok(Topology {
            kind: self.kind(),
            faces,
            edges,
            vertex_count: vertices.len(),
            vertices,
            bbox: bounds(sample.positions.iter().copied().map(Vec3::from), chord),
            display_chord_height: Some(chord),
        })
    }

    /// Volume, area, centroid and inertia of the closed display sample.
    pub(crate) fn mass_properties(&self) -> KernelResult<MassProperties> {
        self.measured().map(|measured| measured.mass)
    }

    fn measured(&self) -> KernelResult<Arc<cover::Measured>> {
        if let Some(measured) = self.mass.get() {
            return measured.clone();
        }
        let lasting = whole_allowance();
        let measured = self.measure().map(Arc::new);
        // Numbers from no sample are the answer, however little the caller had left.
        let complete = matches!(&measured, Ok(measured) if !measured.sampled);
        if complete || (lasting && !stopped()) {
            return self.mass.get_or_init(|| measured).clone();
        }
        measured
    }

    fn measure(&self) -> KernelResult<cover::Measured> {
        if self.kind() == BodyKind::Sheet {
            return Err(KernelError::Unsupported(
                "A surface body encloses no volume, so it has no mass properties.".into(),
            ));
        }
        if self.imported_solid() {
            return self.measure_faces();
        }
        let mass = match self.fitted_mass() {
            Some(mass) => mass,
            None => self.display_mass()?,
        };
        Ok(cover::Measured { mass, faces: cover::Faces::Display, sampled: false })
    }

    /// An imported body measured on its real faces. The display only divides them up, and
    /// one that strays from them gets no numbers.
    fn measure_faces(&self) -> KernelResult<cover::Measured> {
        let shown = |mass| cover::Measured { mass, faces: cover::Faces::Display, sampled: false };
        if let Geometry::Imported { opened, index } = &self.geometry {
            if let Some(mass) = imported::healed_mass(opened, *index) {
                return Ok(shown(mass));
            }
            // A healed body's display is Catallax's mesh of a checked model, which follows it.
            if imported::healed(opened, *index) {
                return Ok(shown(self.display_mass()?));
            }
        }
        self.on_faces(|sample, surfaces, chord, dec| cover::measure(sample, surfaces, chord, cover::WALK_WORK, dec))
    }

    /// Each face's surface of an imported body, to carry its display onto.
    fn surfaces(&self, dec: &mut Decider) -> Result<cover::Surfaces<'_>, Refusal> {
        match &self.geometry {
            Geometry::Imported { opened, index } => imported::surfaces(opened, *index, dec),
            _ => imported::written_surfaces(
                self.body().map_err(|_| Refusal::new("approximate.surfaces", "the body has no surfaces"))?,
                dec,
            ),
        }
    }

    /// Runs `run` over the display sample and the surface of each face of an imported body.
    fn on_faces<T>(
        &self,
        run: impl FnOnce(&Sample, &cover::Surfaces<'_>, f64, &mut Decider) -> Result<T, cover::Gap>,
    ) -> KernelResult<T> {
        let options = catallax_mesh::MeshOptions::default();
        let sample = self.sample(&options)?;
        let measured = on_request_allowance(RequestPolicy::Mass, "mass_properties", |dec| {
            let surfaces = self.surfaces(dec)?;
            match run(&sample, &surfaces, options.chord_tolerance.to_f64_nearest(), dec) {
                Err(cover::Gap::Refused(refusal)) => Err(refusal),
                answer => Ok(answer),
            }
        })
        .map_err(|refusal| crate::query_error("mass_properties", refusal))?;
        measured.map_err(|gap| {
            KernelError::Unsupported(match gap {
                cover::Gap::Display(why) => why.into(),
                cover::Gap::Costly => TOO_DETAILED.into(),
                _ => UNCOVERED.into(),
            })
        })
    }

    /// Volume, area and centroid measured on the rational fit the body was admitted from,
    /// with the display sample's inertia when that sample closes. None when the body has
    /// no fit, or the measure does not answer within the query allowance.
    fn fitted_mass(&self) -> Option<MassProperties> {
        let fitted = self.fitted.as_ref()?;
        let measured = on_request_allowance(RequestPolicy::Mass, "mass_properties", |dec| {
            let accuracy = catallax_measure::Accuracy::default();
            catallax_measure::swept_volume_area_centroid(&fitted.model, fitted.body, &accuracy, dec)
                .map(|answer| answer.value)
        })
        .ok()?;
        let middle = |e: &catallax_measure::Enclosure| (e.lo.to_f64_nearest() + e.hi.to_f64_nearest()) / 2.0;
        let [x, y, z] = measured.centroid.as_ref()?.each_ref().map(middle);
        Some(MassProperties {
            volume: middle(&measured.volume),
            area: middle(&measured.area),
            centroid: Vec3::new(x, y, z),
            inertia: self.display_mass().ok().and_then(|sampled| sampled.inertia),
            inertia_enclosure: None,
            // The enclosures bound the fit, not how far the fit is from the shape asked for.
            estimate: Some(MassEstimate::default()),
        })
    }

    /// Volume, area, centroid and inertia of the closed display sample.
    fn display_mass(&self) -> KernelResult<MassProperties> {
        let options = catallax_mesh::MeshOptions::default();
        let sample = self.sample(&options)?;
        let positions: Vec<Vec3> = sample.positions.iter().copied().map(Vec3::from).collect();
        let triangles: Vec<[usize; 3]> = sample.triangles.iter().map(|t| t.vertices).collect();
        mass_of_closed(&positions, &triangles, options.chord_tolerance.to_f64_nearest())
            .map_err(|why| KernelError::Unsupported(why.into()))
    }

    /// Mass properties already estimated, without starting.
    pub(crate) fn cached_mass(&self) -> Option<MassProperties> {
        self.mass.get()?.as_ref().ok().map(|measured| measured.mass)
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

    /// One face's area and area centroid: measured on the real face of an imported solid,
    /// and otherwise estimated on the display sample. A body that is refused gives none.
    pub(crate) fn face_numbers(&self, face: FaceId) -> KernelResult<(f64, Vec3)> {
        if self.kind() == BodyKind::Solid && self.imported_solid() {
            let key = self.faces.iter().find(|(_, id)| **id == face).map(|(key, _)| key.as_str());
            let key = key.ok_or_else(|| KernelError::InvalidInput(format!("no face {face:?}")))?;
            if let cover::Faces::Measured(faces) = &self.measured()?.faces {
                return faces.get(key).copied().ok_or_else(|| KernelError::Unsupported(FACE_NOT_MEASURED.into()));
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

    /// The body as a numerical STEP file: the file states that it is approximate. Catallax
    /// bounds the rounding of each written length, not the file's distance from the body.
    pub(crate) fn export_step(&self, options: &StepOptions) -> KernelResult<StepExport> {
        if let Geometry::Imported { opened, index } = &self.geometry {
            return imported::export_step(opened, *index, options);
        }
        let limit = Rational::from_f64_exact(options.tolerance)
            .filter(|limit| limit.sign() == catallax_numbers::Sign::Positive)
            .ok_or_else(|| KernelError::InvalidInput("the STEP tolerance must be a positive number".into()))?;
        let body = self.body()?;
        let product = if options.product_name.trim().is_empty() { "part" } else { options.product_name.as_str() };
        let step_options = catallax_step::numerical::NumericalStepOptions {
            product_name: product.to_owned(),
            max_scalar_rounding_error_mm: limit.clone(),
            ..Default::default()
        };
        let step = on_request_allowance(RequestPolicy::Export, "export_step", |dec| {
            catallax_step::numerical::build(body, &step_options, dec)
        })
        .map_err(|error| crate::query_error("export_step", error))?;
        let report = step.report();
        let rounding = &report.max_scalar_rounding_error_mm;
        let [faces, edges, vertices] = report.counts;
        Ok(StepExport {
            text: String::from_utf8(step.bytes().to_vec()).map_err(|e| KernelError::QueryFailed {
                query: "export_step".into(),
                code: 0,
                message: e.to_string(),
            })?,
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
                tolerant: self.imported_solid(),
                approximate: Some(ApproximateStep {
                    tolerance_mm: body.options().tolerance_mm.to_f64_nearest(),
                    max_length_rounding_mm: crate::step::f64_up(rounding),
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
        self.samples.each(|m| {
            bytes += m.positions.len() * 24
                + m.triangles.len() * 32
                + m.faces.len() * 64
                + m.edges.iter().map(|e| 64 + e.vertices.len() * 8).sum::<usize>()
        });
        bytes
    }
}

/// Whether this request may spend what a measurement is given, so that what it answers, a
/// refusal included, any other such request would too.
fn whole_allowance() -> bool {
    let whole = crate::MASS_WORK - crate::MASS_WORK / 20;
    !stopped() && catallax_numbers::operation_work_left().is_none_or(|left| left >= whole)
}

fn stopped() -> bool {
    Interrupt::current().is_some_and(|interrupt| interrupt.stopped())
}

/// The numerical STEP writer's standalone allowance is smaller than the application's.
/// Approximations use the enclosing display or export request, including when sampled via STEP.
fn on_request_allowance<T>(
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

/// Preserve the STEP preview for bodies it can draw. For unresolved trims use the
/// retained body's charts, which do not have to be reconstructed from STEP.
fn sample_through_step(body: &NumericalBody, options: &PreviewOptions, dec: &mut Decider) -> Result<Sample, Refusal> {
    let step = catallax_step::numerical::build(body, &Default::default(), dec)?;
    let step = step.bytes();
    let definition = body.definition();
    let preview = match catallax_mesh::preview_step(step, options, dec) {
        Err(error) if error.code == "mesh.import-preview-unresolved" => {
            let sample = catallax_mesh::preview_numerical_body(body, options, dec)?;
            for face in &definition.faces {
                if !sample.faces.iter().any(|f| f.face == face.key && !f.triangles.is_empty()) {
                    return Err(Refusal::new(INCOMPLETE, format!("face {} has no display triangles", face.key)));
                }
            }
            return Ok(sample);
        }
        result => result?,
    };
    let labels = entity_labels(step, &["ADVANCED_FACE", "EDGE_CURVE"]);
    let keys: BTreeMap<String, &str> = definition
        .faces
        .iter()
        .map(|face| face.key.as_str())
        .chain(definition.edges.iter().map(|edge| edge.key.as_str()))
        .map(|key| (step_string(key), key))
        .collect();
    let key = |entity: &str| -> Result<String, Refusal> {
        labels.get(entity).and_then(|label| keys.get(label)).map(|key| (*key).to_owned()).ok_or_else(|| {
            Refusal::new("approximate.display-names", format!("STEP entity {entity} names no body entity"))
        })
    };
    let mesh = preview.mesh;
    // A preview that leaves a face out would display, pick and measure less than the body.
    for face in &definition.faces {
        let shown = mesh.faces.iter().any(|f| {
            !f.triangles.is_empty() && labels.get(&f.face).and_then(|l| keys.get(l)) == Some(&face.key.as_str())
        });
        if !shown {
            return Err(Refusal::new(INCOMPLETE, format!("face {} has no display triangles", face.key)));
        }
    }
    Ok(PreviewMesh {
        positions: mesh.positions,
        triangles: mesh
            .triangles
            .into_iter()
            .map(|t| Ok(catallax_mesh::Triangle { vertices: t.vertices, face: key(&t.face)? }))
            .collect::<Result<_, Refusal>>()?,
        faces: mesh
            .faces
            .into_iter()
            .map(|f| Ok(catallax_mesh::PreviewFace { face: key(&f.face)?, triangles: f.triangles }))
            .collect::<Result<_, Refusal>>()?,
        edges: mesh
            .edges
            .into_iter()
            .map(|e| Ok(catallax_mesh::PreviewEdge { edge: key(&e.edge)?, vertices: e.vertices }))
            .collect::<Result<_, Refusal>>()?,
    })
}

/// The refusal of a hole whose tool passes the body by.
pub(crate) const MISSES: &str = "hole.misses";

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
        let Some(kind) = types.iter().find(|kind| rest.starts_with(&format!("{kind}("))) else { continue };
        let argument = rest[kind.len() + 1..].trim_start();
        if let Some(label) = quoted(argument) {
            labels.insert(entity.to_owned(), label);
        }
    }
    labels
}

/// The statements of STEP text: split at each `;` outside a string literal. A literal
/// writes its own quote doubled, so a doubled quote neither opens nor closes one.
fn statements(text: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut start = 0;
    let mut ends = Vec::new();
    for (i, c) in text.char_indices() {
        match c {
            // A doubled quote toggles twice, which leaves the state as it was.
            '\'' => quoted = !quoted,
            ';' if !quoted => {
                ends.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
    }
    ends.push((start, text.len()));
    ends.into_iter().map(move |(from, to)| &text[from..to])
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

/// Said of an imported part whose display strays from its faces.
const UNCOVERED: &str = "The drawing of this imported part does not follow its faces closely enough to measure it, \
                         so its volume, area and mass are not given.";

/// Said of an imported part that takes more than the allowance to measure.
const TOO_DETAILED: &str = "This imported part is too detailed to measure closely enough, so its volume, area and \
                            mass are not given.";

/// Said of a face of an imported part that was not measured with the rest.
const FACE_NOT_MEASURED: &str = "This face could not be measured, so its area is not given.";

/// A value with no claimed bound.
fn estimate(value: f64) -> Measurement {
    Measurement { value, lo: value, hi: value, certainty: Certainty::Approximate }
}

/// The accuracy of a body built within its tolerance.
fn within(body: &NumericalBody) -> BodyAccuracy {
    BodyAccuracy::Approximate { tolerance_mm: decimal(&body.options().tolerance_mm) }
}

/// A decimal for `value`, exact when it terminates, else to 20 significant places.
fn decimal(value: &Rational) -> String {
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

/// The least height of a triangle: twice its area over its longest side.
fn width([a, b, c]: [Vec3; 3]) -> f64 {
    let longest = [a.distance(b), b.distance(c), c.distance(a)].into_iter().fold(0.0, f64::max);
    if longest > 0.0 { (b - a).cross(c - a).length() / longest } else { 0.0 }
}

/// The triangles that close the mesh, by index. Points at the same position are one vertex.
/// The mesh must be closed and consistently wound: every edge used once in each direction.
/// A sliver no wider than `fold_tolerance` whose every side is used more often forward
/// than back is a fold of the display over its neighbour, and is left out first.
fn closing(
    positions: &[Vec3],
    triangles: &[[usize; 3]],
    fold_tolerance: f64,
) -> Result<(Vec<usize>, Vec<usize>), &'static str> {
    const OPEN: &str = "The approximate display of this body is not closed, so its mass is not estimated.";
    // Weld points at the same position, as faces sample their shared edges alike.
    let mut welded: BTreeMap<[u64; 3], usize> = BTreeMap::new();
    let ids: Vec<usize> = positions
        .iter()
        .map(|p| {
            let next = welded.len();
            *welded.entry([p.x, p.y, p.z].map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let sides = |triangle: usize| {
        let [a, b, c] = triangles[triangle].map(|v| ids[v]);
        [(a, b), (b, c), (c, a)]
    };
    let mut used: Vec<usize> = (0..triangles.len()).filter(|t| sides(*t).iter().all(|(a, b)| a != b)).collect();
    let mut directed: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for side in used.iter().flat_map(|t| sides(*t)) {
        *directed.entry(side).or_default() += 1;
    }
    // A face's display can fold a sliver over the boundary it shares with its neighbour,
    // within the display tolerance: three boundary samples taken as one more triangle.
    // Each of its sides is then used more often forward than back.
    used.retain(|&triangle| {
        let count = |directed: &BTreeMap<(usize, usize), usize>, side| directed.get(&side).copied().unwrap_or(0);
        let fold = sides(triangle).iter().all(|&(a, b)| count(&directed, (a, b)) > count(&directed, (b, a)))
            && width(triangles[triangle].map(|v| positions[v])) <= fold_tolerance;
        if fold {
            for side in sides(triangle) {
                *directed.entry(side).or_default() -= 1;
            }
        }
        !fold
    });
    directed.retain(|_, n| *n > 0);
    if used.is_empty() || directed.iter().any(|(&(a, b), &n)| n != 1 || directed.get(&(b, a)) != Some(&1)) {
        return Err(OPEN);
    }
    Ok((used, ids))
}

/// The middle of the box around these points.
fn box_middle(points: impl Iterator<Item = Vec3>) -> Vec3 {
    let around = bounds(points, 0.0);
    (around.min + around.max) * 0.5
}

/// The axis pairs of the second moments, in the order they are kept.
const SECOND: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (1, 2), (2, 0)];

/// Integrals over the solid inside a closed triangle mesh, by the divergence theorem over
/// signed tetrahedra from `origin`. The middle of the mesh's box as the origin lets a part
/// far from the world's keep its digits.
#[derive(Clone, Copy)]
struct Moments {
    origin: Vec3,
    volume: f64,
    first: Vec3,
    /// Second moments about `origin`: integrals of xx, yy, zz, xy, yz, zx.
    second: [f64; 6],
    area: f64,
}

impl Moments {
    fn about(origin: Vec3) -> Self {
        Self { origin, volume: 0.0, first: Vec3::ZERO, second: [0.0; 6], area: 0.0 }
    }

    /// Adds the integrals of another, about its own origin, `times` over. What it holds
    /// must be closed, so that they count alike from any origin.
    fn add_moved(&mut self, other: &Moments, times: f64) {
        let by = other.origin - self.origin;
        let (first, volume) = (other.first, other.volume);
        self.volume += times * volume;
        self.first = self.first + (first + by * volume) * times;
        let (d, f) = ([by.x, by.y, by.z], [first.x, first.y, first.z]);
        for (k, (i, j)) in SECOND.into_iter().enumerate() {
            self.second[k] += times * (other.second[k] + d[i] * f[j] + d[j] * f[i] + d[i] * d[j] * volume);
        }
    }

    /// Adds the tetrahedron from the origin to a triangle, `times` over.
    fn add(&mut self, corners: [Vec3; 3], times: f64) {
        let [a, b, c] = corners.map(|corner| corner - self.origin);
        self.area += times * (b - a).cross(c - a).length() * 0.5;
        let six = times * a.dot(b.cross(c));
        self.volume += six / 6.0;
        self.first = self.first + (a + b + c) * (six / 24.0);
        let p = [[a.x, a.y, a.z], [b.x, b.y, b.z], [c.x, c.y, c.z]];
        let co = |i: usize, j: usize| -> f64 {
            // Integral of x_i x_j over the tetrahedron (0, a, b, c): its signed volume
            // over 20, times the sum of products plus the product of sums.
            let sum_i: f64 = p.iter().map(|v| v[i]).sum();
            let sum_j: f64 = p.iter().map(|v| v[j]).sum();
            let products: f64 = p.iter().map(|v| v[i] * v[j]).sum();
            (products + sum_i * sum_j) / 120.0 * six
        };
        for (k, (i, j)) in SECOND.into_iter().enumerate() {
            self.second[k] += co(i, j);
        }
    }

    /// Properties at unit density. A mesh wound inward gives the same answer. The reason in
    /// words when there is none.
    fn properties(self) -> Result<MassProperties, &'static str> {
        let Self { origin, mut volume, mut first, mut second, area } = self;
        if !volume.is_finite() || volume.abs() <= f64::EPSILON * area.max(1.0) {
            return Err("The approximate display of this body encloses no volume to measure.");
        }
        // An inward winding flips every signed integral together.
        if volume < 0.0 {
            volume = -volume;
            first = -first;
            second = second.map(|s| -s);
        }
        let local = first * (1.0 / volume);
        let (cx, cy, cz) = (local.x, local.y, local.z);
        // Second moments about the centroid.
        let xx = second[0] - volume * cx * cx;
        let yy = second[1] - volume * cy * cy;
        let zz = second[2] - volume * cz * cz;
        let xy = second[3] - volume * cx * cy;
        let yz = second[4] - volume * cy * cz;
        let zx = second[5] - volume * cz * cx;
        let inertia = [[yy + zz, -xy, -zx], [-xy, xx + zz, -yz], [-zx, -yz, xx + yy]];
        let centroid = origin + local;
        let finite = [volume, area, centroid.x, centroid.y, centroid.z].iter().all(|v| v.is_finite())
            && inertia.iter().flatten().all(|v| v.is_finite());
        if !finite {
            return Err("The mass of this approximate body could not be estimated in floating point.");
        }
        Ok(MassProperties {
            volume,
            area,
            centroid,
            inertia: Some(inertia),
            inertia_enclosure: None,
            estimate: Some(MassEstimate::default()),
        })
    }
}

/// Mass properties at unit density of the solid a closed triangle mesh encloses. The reason
/// in words when it cannot answer.
pub(crate) fn mass_of_closed(
    positions: &[Vec3],
    triangles: &[[usize; 3]],
    fold_tolerance: f64,
) -> Result<MassProperties, &'static str> {
    let (used, _) = closing(positions, triangles, fold_tolerance)?;
    let corners = |t: &usize| triangles[*t].map(|v| positions[v]);
    let mut moments = Moments::about(box_middle(used.iter().flat_map(corners)));
    for triangle in &used {
        moments.add(corners(triangle), 1.0);
    }
    moments.properties()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube of side `size` from `corner`, each face with its own four points, as a
    /// display samples faces apart, wound outward.
    fn cube(corner: Vec3, size: f64) -> (Vec<Vec3>, Vec<[usize; 3]>) {
        let v = |x: f64, y: f64, z: f64| corner + Vec3::new(x * size, y * size, z * size);
        let quads = [
            [v(0., 0., 0.), v(0., 1., 0.), v(1., 1., 0.), v(1., 0., 0.)],
            [v(0., 0., 1.), v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.)],
            [v(0., 0., 0.), v(1., 0., 0.), v(1., 0., 1.), v(0., 0., 1.)],
            [v(0., 1., 0.), v(0., 1., 1.), v(1., 1., 1.), v(1., 1., 0.)],
            [v(0., 0., 0.), v(0., 0., 1.), v(0., 1., 1.), v(0., 1., 0.)],
            [v(1., 0., 0.), v(1., 1., 0.), v(1., 1., 1.), v(1., 0., 1.)],
        ];
        let positions = quads.iter().flatten().copied().collect();
        let triangles = (0..6).flat_map(|f| [[4 * f, 4 * f + 1, 4 * f + 2], [4 * f, 4 * f + 2, 4 * f + 3]]).collect();
        (positions, triangles)
    }

    fn assert_cube(mass: &MassProperties, corner: Vec3, size: f64) {
        let volume = size.powi(3);
        assert!((mass.volume - volume).abs() <= 1e-12 * volume, "{mass:?}");
        assert!((mass.area - 6.0 * size * size).abs() <= 1e-9 * size * size, "{mass:?}");
        let middle = corner + Vec3::new(size, size, size) * 0.5;
        assert!(mass.centroid.distance(middle) <= 1e-9 * size, "{mass:?}");
        // A cube of side s and volume V: V s^2 / 6 about each centroidal axis.
        let inertia = mass.inertia.unwrap();
        for (i, row) in inertia.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                let expected = if i == j { volume * size * size / 6.0 } else { 0.0 };
                assert!((value - expected).abs() <= 1e-9 * volume * size * size, "{inertia:?}");
            }
        }
    }

    #[test]
    fn a_closed_cube_has_its_volume_centroid_and_inertia() {
        let (positions, triangles) = cube(Vec3::ZERO, 2.0);
        let mass = mass_of_closed(&positions, &triangles, 0.0).unwrap();
        assert_cube(&mass, Vec3::ZERO, 2.0);
        let inward: Vec<_> = triangles.iter().map(|[a, b, c]| [*a, *c, *b]).collect();
        assert_eq!(mass_of_closed(&positions, &inward, 0.0).unwrap().volume, mass.volume);
    }

    /// Integrated about the world origin, a unit cube 1e6 mm away had a centroidal inertia
    /// near 174 rather than 1/6, and 1e9 mm away it lost its volume.
    #[test]
    fn a_cube_far_from_the_origin_keeps_its_mass_properties() {
        for offset in [1e6, 1e9] {
            let corner = Vec3::new(offset, -offset, offset);
            let (positions, triangles) = cube(corner, 1.0);
            assert_cube(&mass_of_closed(&positions, &triangles, 0.0).unwrap(), corner, 1.0);
        }
    }

    /// Refused with the fold repair off and with it free to leave out any over-used
    /// triangle: the flipped triangle is over-used on every side and left out, which opens
    /// the cube rather than closing it.
    #[test]
    fn an_open_or_inconsistently_wound_mesh_has_no_mass_estimate() {
        for fold_tolerance in [0.0, 10.0] {
            let (positions, mut triangles) = cube(Vec3::ZERO, 1.0);
            let open = &triangles[1..];
            assert!(mass_of_closed(&positions, open, fold_tolerance).unwrap_err().contains("not closed"));
            triangles[0] = [triangles[0][0], triangles[0][2], triangles[0][1]];
            assert!(mass_of_closed(&positions, &triangles, fold_tolerance).unwrap_err().contains("not closed"));
            assert!(mass_of_closed(&positions, &[], fold_tolerance).is_err());
        }
    }

    /// The front and top faces of a unit cube share an edge sampled at its middle, 4 nm off
    /// the line, as a curved edge is: the closed mesh's points and triangles, and the
    /// sliver of the first face's fan that folds over the second.
    fn cube_with_a_sampled_edge() -> (Vec<Vec3>, Vec<[usize; 3]>, [usize; 3]) {
        let (mut positions, quads) = cube(Vec3::ZERO, 1.0);
        let (a, b) = (Vec3::new(0., 0., 1.), Vec3::new(1., 0., 1.));
        let middle = positions.len();
        positions.push(Vec3::new(0.5, -4e-6, 1.0));
        let mut triangles = Vec::new();
        let mut fold = None;
        for face in quads.chunks(2) {
            let q = [face[0][0], face[0][1], face[0][2], face[1][2]];
            let side = (0..4).find(|&i| {
                let ends = [positions[q[i]], positions[q[(i + 1) % 4]]];
                ends == [a, b] || ends == [b, a]
            });
            match side {
                // A fan from the middle sample keeps the face's winding.
                Some(i) => {
                    let [p0, p1, p2, p3] = std::array::from_fn(|k| q[(i + k) % 4]);
                    triangles.extend([[middle, p1, p2], [middle, p2, p3], [middle, p3, p0]]);
                    fold.get_or_insert([p0, middle, p1]);
                }
                None => triangles.extend_from_slice(face),
            }
        }
        (positions, triangles, fold.unwrap())
    }

    /// The reopened R2 rim's display folded one sliver of its torus face, three samples of
    /// the edge it shares with a plane, over that plane.
    #[test]
    fn a_sliver_folded_over_a_shared_boundary_is_left_out() {
        let (positions, mut triangles, fold) = cube_with_a_sampled_edge();
        let closed = mass_of_closed(&positions, &triangles, 0.0).unwrap();
        assert!((closed.volume - 1.0).abs() < 1e-5, "{closed:?}");
        triangles.push(fold);
        assert!(mass_of_closed(&positions, &triangles, 0.0).unwrap_err().contains("not closed"));
        assert!(mass_of_closed(&positions, &triangles, 1e-6).unwrap_err().contains("not closed"));
        assert_eq!(mass_of_closed(&positions, &triangles, 1e-5).unwrap(), closed);
    }

    /// Where the fold sits in the triangle list, and which face it folds over, does not
    /// change what is left out.
    #[test]
    fn a_fold_first_in_the_list_or_over_the_other_face_is_left_out() {
        let (positions, triangles, fold) = cube_with_a_sampled_edge();
        let closed = mass_of_closed(&positions, &triangles, 0.0).unwrap();
        let first: Vec<_> = std::iter::once(fold).chain(triangles.iter().copied()).collect();
        assert!(mass_of_closed(&positions, &first, 0.0).unwrap_err().contains("not closed"));
        assert_eq!(mass_of_closed(&positions, &first, 1e-5).unwrap(), closed);
        let [p0, middle, p1] = fold;
        let over_the_other: Vec<_> = triangles.iter().copied().chain([[p1, middle, p0]]).collect();
        assert!(mass_of_closed(&positions, &over_the_other, 0.0).unwrap_err().contains("not closed"));
        assert_eq!(mass_of_closed(&positions, &over_the_other, 1e-5).unwrap(), closed);
    }

    /// Leaving out a fold does not excuse a hole elsewhere in the display.
    #[test]
    fn a_folded_mesh_with_a_hole_has_no_mass_estimate() {
        let (positions, mut triangles, fold) = cube_with_a_sampled_edge();
        triangles.push(fold);
        // The first triangle is on the bottom face, away from the sampled top edge.
        let holed = &triangles[1..];
        for fold_tolerance in [1e-5, 10.0] {
            assert!(mass_of_closed(&positions, holed, fold_tolerance).unwrap_err().contains("not closed"));
        }
    }

    /// A 10 x 8 x 6 mm block's numerical definition, the index of its top face and its
    /// recipe.
    fn block_definition() -> (catallax_app::NumericalDefinition, usize, catallax_recipe::Recipe) {
        use crate::CatallaxKernel;
        let kernel = CatallaxKernel::new();
        let profile = kernel
            .create_body_from_profile(&OpTag::new("p"), &Profile::rectangle(Plane::XY, [0.0, 0.0].into(), 10.0, 8.0))
            .unwrap()
            .body;
        let block = kernel.extrude(&OpTag::new("e"), profile, &Extrude { distance: 6.0, direction: None }).unwrap();
        let solid = kernel.solid(block.body).unwrap();
        let built = solid.app.checkpoint.built();
        let options = catallax_app::NumericalOptions::default();
        let mut dec = Decider::default();
        let (definition, trims) = catallax_features::numerical_embedding::definition_from_exact_model(
            &built.model,
            built.result,
            "block".into(),
            &options.tolerance_mm,
            &mut dec,
        )
        .unwrap();
        assert!(trims.is_empty(), "a planar block has no native trims");
        let top = definition
            .faces
            .iter()
            .position(|face| {
                let catallax_shapes::Surface::Plane(plane) = &face.surface else { return false };
                plane.normal.z.to_f64().abs() > 0.5 && plane.origin.z.to_f64() > 3.0
            })
            .unwrap();
        (definition, top, built.recipe().clone())
    }

    /// A block without its top face displays as a sheet and encloses no volume.
    #[test]
    fn an_open_numerical_sheet_displays_without_a_volume() {
        let (mut definition, top, recipe) = block_definition();
        definition.faces.remove(top);
        let options = catallax_app::NumericalOptions::default();
        let sheet = catallax_topology::numerical::build_surface(definition, options, &mut Decider::default()).unwrap();
        let outcome = NumericalApplicationBody::new(sheet, Arc::new(recipe), std::collections::BTreeMap::new());
        let approximate = Approximate::new(Arc::new(outcome), None, &[], None, &BTreeMap::new(), &[], &mut 0);
        assert_eq!(approximate.kind(), BodyKind::Sheet);
        assert_eq!(approximate.accuracy(), BodyAccuracy::Approximate { tolerance_mm: "0.01".into() });
        let options = catallax_mesh::MeshOptions::default();
        assert!(approximate.mesh(&options).unwrap().unproved);
        assert_eq!(approximate.edges(&options).unwrap().len(), 12);
        assert_eq!(approximate.topology().unwrap().faces.len(), 5);
        let mass = approximate.mass_properties().unwrap_err().to_string();
        assert!(mass.contains("surface body encloses no volume"), "{mass}");
    }

    /// A query that runs out of its caller's work allowance is refused, and that refusal is
    /// not kept: the next query, with allowance enough, gets the body's topology and mass.
    #[test]
    fn a_query_refused_for_lack_of_allowance_does_not_stay_refused() {
        let (definition, _, recipe) = block_definition();
        let options = catallax_app::NumericalOptions::default();
        let block = catallax_topology::numerical::build(definition, options, &mut Decider::default()).unwrap();
        let outcome = NumericalApplicationBody::new(block, Arc::new(recipe), std::collections::BTreeMap::new());
        let approximate = Approximate::new(Arc::new(outcome), None, &[], None, &BTreeMap::new(), &[], &mut 0);
        let (starved, work) = catallax_numbers::with_operation_budget(1, || approximate.topology());
        assert!(work.exhausted, "{work:?}");
        assert!(starved.unwrap_err().to_string().contains("numbers.operation-budget"));
        let (starved, work) = catallax_numbers::with_operation_budget(1, || approximate.mass_properties());
        assert!(work.exhausted && starved.is_err(), "{work:?}");
        assert!(approximate.mass.get().is_none());
        assert_eq!(approximate.topology().unwrap().faces.len(), 6);
        let mass = approximate.mass_properties().unwrap();
        assert!((mass.volume - 480.0).abs() < 1e-6, "{mass:?}");
        assert_eq!(approximate.cached_mass(), Some(mass));
    }

    /// A face key is any string, and STEP quotes it. A semicolon inside the quotes must not
    /// end the statement, or that face would go unnamed and the display be refused.
    #[test]
    fn a_face_key_with_a_semicolon_still_names_its_face() {
        let (mut definition, top, recipe) = block_definition();
        definition.faces[top].key = "cap;top".into();
        let options = catallax_app::NumericalOptions::default();
        let body = catallax_topology::numerical::build(definition, options, &mut Decider::default()).unwrap();
        let outcome = NumericalApplicationBody::new(body, Arc::new(recipe), std::collections::BTreeMap::new());
        let approximate = Approximate::new(Arc::new(outcome), None, &[], None, &BTreeMap::new(), &[], &mut 0);
        let topology = approximate.topology().unwrap();
        let top = topology.face(approximate.faces["cap;top"]).unwrap();
        assert!((top.area - 80.0).abs() < 1e-6 && (top.centroid.z - 6.0).abs() < 1e-6, "{top:?}");
        assert!((approximate.mass_properties().unwrap().volume - 480.0).abs() < 1e-6);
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
    }
}
