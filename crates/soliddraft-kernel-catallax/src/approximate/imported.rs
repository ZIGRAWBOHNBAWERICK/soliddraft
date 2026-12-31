//! Display and picking for the default STEP reader's separately admitted bodies.

use catallax_import::geometry_source::{AngleUnit, EntityId, ParsedStep, Topology as Source};
use catallax_import::tolerant::admission::TolerantImport;
use catallax_import::tolerant::edit::{EditSolid, write_fitted};
use catallax_import::tolerant::healing::HealingChange;
use catallax_import::tolerant::native::NativeSurface;
use catallax_import::tolerant::opened::{BodyView, OpenedStep};
use catallax_measure::weigh::{WITHIN, Weight};
use catallax_mesh::PreviewOptions;
use catallax_numbers::{Decider, Refusal};

use super::*;

impl Approximate {
    pub(crate) fn imported(opened: Arc<OpenedStep>, index: usize, tag: &OpTag, next: &mut u64) -> KernelResult<Self> {
        let mut id = || {
            *next += 1;
            *next
        };
        let (face_keys, edge_keys, vertex_keys): (Vec<_>, Vec<_>, Vec<_>) = match opened.body(index) {
            Some(BodyView::Certified { model, body }) => (
                face_keys(model, body).into_values().collect(),
                model.edges_of_body(body).into_iter().map(|edge| entity_key(edge.index())).collect(),
                model.vertices_of_body(body).into_iter().map(|vertex| entity_key(vertex.index())).collect(),
            ),
            Some(BodyView::Tolerant { .. } | BodyView::Numerical(_)) => {
                let outline = steps::Outline::of(&opened, &[index]);
                (
                    outline.faces.into_iter().map(|face| face.key).collect(),
                    outline.edges.into_iter().map(|edge| edge.key).collect(),
                    outline.vertices.into_iter().map(|(key, _)| key).collect(),
                )
            }
            _ => return Err(KernelError::InvalidInput("This imported body has no admitted solid geometry.".into())),
        };
        let faces: BTreeMap<_, _> = face_keys.into_iter().map(|key| (key, FaceId::from_raw(id()))).collect();
        let edges = edge_keys.into_iter().map(|key| (key, EdgeId::from_raw(id()))).collect();
        let vertices = vertex_keys.into_iter().map(|key| (key, VertexId::from_raw(id()))).collect();
        let face_origins = faces
            .iter()
            .map(|(key, face)| {
                (*face, vec![Origin { tag: tag.clone(), role: FaceRole::Imported { key: key.clone() } }])
            })
            .collect();
        let file_mm = opened.stated_accuracy_mm().map(|mm| mm.to_f64_nearest());
        let changes = opened.bodies()[index].changes().iter();
        let left_out = changes.filter_map(|change| match change {
            HealingChange::FacesLeftOut { faces, .. } => Some(faces),
            _ => None,
        });
        let left_out = left_out.flatten().map(|face| (FaceId::from_raw(id()), format!("{}: {}", face.face, face.why)));
        let left_out = left_out.collect();
        Ok(Self {
            geometry: Geometry::Opened(Opened { file: opened, bodies: vec![index], written: None, left_out }),
            recipe_built: false,
            rounding_mm: None,
            recipe_origins: BTreeMap::new(),
            stated: Some(BodyAccuracy::Tolerant),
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
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        })
    }
}

impl Approximate {
    /// A fitted body held as one body of the model, kept as the file every solid
    /// built within a tolerance is written to.
    pub(crate) fn fitted_model(
        body: &catallax_features::model_body::ModelBody,
        parents: &[&crate::convert::Ids],
        before: Option<&Self>,
        tags: &BTreeMap<String, OpTag>,
        selected_edges: &[EdgeId],
        next: &mut u64,
    ) -> KernelResult<Self> {
        let mut dec = Decider::default();
        let (published, _) = crate::RequestPolicy::Edit.run(|| body.publish(&mut dec));
        let published = published.map_err(|refusal| crate::query_error("model_body", refusal))?;
        let file = Arc::clone(&published.opened);
        let bodies: Vec<usize> = (0..file.bodies().len()).collect();
        let outline = steps::Outline::of(&file, &bodies);
        if outline.faces.is_empty() {
            return Err(KernelError::Unsupported(NOTHING_LEFT.into()));
        }
        let mut id = || {
            *next += 1;
            *next
        };
        let faces =
            entity_ids(outline.faces.iter().map(|face| &face.key), before.map(|b| &b.faces), || FaceId::from_raw(id()));
        let edges =
            entity_ids(outline.edges.iter().map(|edge| &edge.key), before.map(|b| &b.edges), || EdgeId::from_raw(id()));
        let vertices = entity_ids(outline.vertices.iter().map(|vertex| &vertex.0), before.map(|b| &b.vertices), || {
            VertexId::from_raw(id())
        });
        let recipe_origins: BTreeMap<FaceId, Vec<catallax_recipe::Origin>> =
            faces.iter().filter_map(|(key, face)| Some((*face, published.origins.get(key)?.clone()))).collect();
        let before_origins: BTreeMap<catallax_recipe::Origin, Vec<Origin>> = before
            .into_iter()
            .flat_map(|before| {
                before.recipe_origins.iter().flat_map(|(face, origins)| {
                    let named = before.face_origins.get(face).cloned().unwrap_or_default();
                    origins.iter().map(move |origin| (origin.clone(), named.clone()))
                })
            })
            .collect();
        let face_origins = faces
            .iter()
            .map(|(key, face)| {
                let mut named = Vec::new();
                for origin in published.origins.get(key).into_iter().flatten() {
                    if let Some(origin) = convert::named_origin_for_edges(origin, parents, tags, selected_edges) {
                        named.push(origin);
                    } else if let Some(carried) = before_origins.get(origin) {
                        named.extend(carried.iter().cloned());
                    }
                }
                named.extend(before.and_then(|b| b.face_origins.get(face)).into_iter().flatten().cloned());
                named.sort();
                named.dedup();
                (*face, named)
            })
            .collect();
        Ok(Self {
            geometry: Geometry::Opened(Opened {
                file,
                bodies,
                written: Some(Arc::new(published.bytes)),
                left_out: Vec::new(),
            }),
            recipe_built: true,
            rounding_mm: Some(published.rounding_mm),
            recipe_origins,
            stated: Some(BodyAccuracy::Approximate { tolerance_mm: super::decimal(body.tolerance_mm()) }),
            faces,
            edges,
            vertices,
            face_origins,
            samples: crate::MeshCache::new(),
            topology: OnceLock::new(),
            reading: OnceLock::new(),
            mass: OnceLock::new(),
            input: OnceLock::new(),
            file_mm: Some(published.tolerance_mm.to_f64_nearest()),
            readings: OnceLock::new(),
            fit: OnceLock::new(),
        })
    }
}

/// The display of every body `opened` holds, as one.
pub(super) fn sample(opened: &Opened, options: &PreviewOptions, dec: &mut Decider) -> Result<Sample, Refusal> {
    let mut whole = Sample::default();
    for index in &opened.bodies {
        let part = sample_of(&opened.file, *index, options, dec)?;
        let (corners, triangles) = (whole.positions.len(), whole.triangles.len());
        whole.positions.extend(part.positions);
        whole.triangles.extend(part.triangles.into_iter().map(|triangle| catallax_mesh::Triangle {
            vertices: triangle.vertices.map(|vertex| vertex + corners),
            face: triangle.face,
        }));
        whole.faces.extend(part.faces.into_iter().map(|face| catallax_mesh::PreviewFace {
            face: face.face,
            triangles: face.triangles.start + triangles..face.triangles.end + triangles,
        }));
        whole.edges.extend(part.edges.into_iter().map(|edge| catallax_mesh::PreviewEdge {
            edge: edge.edge,
            vertices: edge.vertices.into_iter().map(|vertex| vertex + corners).collect(),
        }));
        whole.omitted.extend(part.omitted);
    }
    Ok(whole)
}

fn sample_of(
    opened: &OpenedStep,
    index: usize,
    options: &PreviewOptions,
    dec: &mut Decider,
) -> Result<Sample, Refusal> {
    match opened.body(index) {
        Some(BodyView::Certified { model, body }) => {
            // The checked model is the actual healed geometry, not a certificate against the source.
            let preview = catallax_mesh::preview_body(model, body, options, dec)?;
            let keys = face_keys(model, body);
            Ok(catallax_mesh::PreviewMesh {
                positions: preview.positions,
                triangles: preview
                    .triangles
                    .into_iter()
                    .map(|triangle| catallax_mesh::Triangle {
                        vertices: triangle.vertices,
                        face: keys[&triangle.face].clone(),
                    })
                    .collect(),
                faces: preview
                    .faces
                    .into_iter()
                    .map(|face| catallax_mesh::PreviewFace {
                        face: keys[&face.face].clone(),
                        triangles: face.triangles,
                    })
                    .collect(),
                edges: preview
                    .edges
                    .into_iter()
                    .map(|edge| catallax_mesh::PreviewEdge {
                        edge: entity_key(edge.edge.index()),
                        vertices: edge.vertices,
                    })
                    .collect(),
                omitted: preview
                    .omitted
                    .into_iter()
                    .map(|omission| match omission {
                        catallax_mesh::PreviewOmission::Face { face, reason } => {
                            catallax_mesh::PreviewOmission::Face { face: keys[&face].clone(), reason }
                        }
                        catallax_mesh::PreviewOmission::Edge { edge, reason } => {
                            catallax_mesh::PreviewOmission::Edge { edge: entity_key(edge.index()), reason }
                        }
                    })
                    .collect(),
            })
        }
        Some(BodyView::Tolerant { import, body }) => {
            let filled = import.filled_to_draw(body, dec)?;
            let preview = catallax_mesh::preview_body(&filled.model, filled.body, options, dec)?;
            Ok(preview.named(&filled))
        }
        Some(BodyView::Numerical(body)) => sample_numerical(body, options, dec),
        _ => Err(Refusal::new(INCOMPLETE, "the selected source body has no admitted display geometry")),
    }
}

/// The display of a numerical body through the one model drawing, by its definition keys.
pub(super) fn sample_numerical(
    body: &Admission,
    options: &PreviewOptions,
    dec: &mut Decider,
) -> Result<Sample, Refusal> {
    let (model, id) = body.solid();
    let face_keys: BTreeMap<_, _> =
        model.faces_of_body(id).into_iter().zip(body.definition().faces.iter().map(|face| face.key.clone())).collect();
    let edge_keys: BTreeMap<_, _> =
        model.edges_of_body(id).into_iter().zip(body.definition().edges.iter().map(|edge| edge.key.clone())).collect();
    let preview = catallax_mesh::preview_body(model, id, options, dec)?;
    Ok(catallax_mesh::PreviewMesh {
        positions: preview.positions,
        triangles: preview
            .triangles
            .into_iter()
            .map(|triangle| catallax_mesh::Triangle {
                vertices: triangle.vertices,
                face: face_keys[&triangle.face].clone(),
            })
            .collect(),
        faces: preview
            .faces
            .into_iter()
            .map(|face| catallax_mesh::PreviewFace { face: face_keys[&face.face].clone(), triangles: face.triangles })
            .collect(),
        edges: preview
            .edges
            .into_iter()
            .map(|edge| catallax_mesh::PreviewEdge {
                edge: edge_keys.get(&edge.edge).cloned().unwrap_or_else(|| entity_key(edge.edge.index())),
                vertices: edge.vertices,
            })
            .collect(),
        omitted: preview
            .omitted
            .into_iter()
            .map(|omission| match omission {
                catallax_mesh::PreviewOmission::Face { face, reason } => {
                    catallax_mesh::PreviewOmission::Face { face: face_keys[&face].clone(), reason }
                }
                catallax_mesh::PreviewOmission::Edge { edge, reason } => catallax_mesh::PreviewOmission::Edge {
                    edge: edge_keys.get(&edge).cloned().unwrap_or_else(|| entity_key(edge.index())),
                    reason,
                },
            })
            .collect(),
    })
}

/// The file's number for the surface under the face it numbers `face`.
pub(super) fn written_surface(import: &TolerantImport, face: &str, dec: &mut Decider) -> Option<EntityId> {
    match import.parsed_source().topology(face.strip_prefix('#')?.parse().ok()?, dec) {
        Ok(Source::Face { surface, .. }) => surface,
        _ => None,
    }
}

/// Every face's surface, to carry the body's display onto. A face without one is left out.
pub(super) fn surfaces<'a>(opened: &'a Opened, dec: &mut Decider) -> Result<mesh::Surfaces<'a>, Refusal> {
    let mut surfaces = mesh::Surfaces::new();
    for index in &opened.bodies {
        surfaces.extend(surfaces_of(&opened.file, *index, dec)?);
    }
    Ok(surfaces)
}

pub(super) fn surfaces_of<'a>(
    opened: &'a OpenedStep,
    index: usize,
    dec: &mut Decider,
) -> Result<mesh::Surfaces<'a>, Refusal> {
    let mut surfaces = mesh::Surfaces::new();
    match opened.body(index) {
        Some(BodyView::Tolerant { import, body }) => {
            // An opening leaves a body's surfaces unread until someone asks for them.
            import.compile_carriers(body, dec).map_err(error)?;
            for face in import.bodies()[body].definition().shells().iter().flat_map(|shell| &shell.faces) {
                if let Some(surface) = written_surface(import, &face.name, dec)
                    && let Some(surface) = import.native_surface(surface)
                {
                    surfaces.insert(face.name.clone(), mesh::Surface::Held(surface));
                }
            }
        }
        Some(BodyView::Numerical(body)) => {
            let (model, id) = body.solid();
            let keys: BTreeMap<_, _> = model
                .faces_of_body(id)
                .into_iter()
                .zip(body.definition().faces.iter().map(|face| face.key.clone()))
                .collect();
            return model_surfaces(model, id, |face| keys[&face].clone(), dec);
        }
        Some(BodyView::Certified { model, body }) => {
            let keys = face_keys(model, body);
            return model_surfaces(model, body, |face| keys[&face].clone(), dec);
        }
        _ => {}
    }
    Ok(surfaces)
}

/// Every face's surface as its STEP file holds it, which is where it can be sampled.
/// Every face's surface of a checked model, as its STEP file holds it, by `key`. The writer
/// keeps the body's face order, and gives each further piece of a face a copy of its surface. So
/// the faces that follow each other on one surface are a group in the model and in the file.
/// Where the groups differ there is no telling whose each piece is, and there are no surfaces.
pub(super) fn model_surfaces(
    model: &catallax_topology::Model,
    body: catallax_topology::BodyId,
    key: impl Fn(catallax_topology::FaceId) -> String,
    dec: &mut Decider,
) -> Result<mesh::Surfaces<'static>, Refusal> {
    let unread = || Refusal::new("approximate.surfaces", "the written body could not be read back");
    let mut bytes = Vec::new();
    catallax_step::write_step(model, &[body], &Default::default(), dec, &mut bytes)?;
    let source = ParsedStep::read(&bytes, dec).map_err(|_| unread())?;
    let text = String::from_utf8_lossy(&bytes);
    let says: BTreeMap<EntityId, &str> = super::statements(&text)
        .filter_map(|statement| {
            let (number, what) = statement.split_once('=')?;
            Some((number.trim().strip_prefix('#')?.trim().parse().ok()?, what.trim()))
        })
        .collect();
    let mut written = Vec::new();
    for entity in source.entities() {
        if let Ok(Source::Face { surface: Some(surface), same_sense: Some(sense), .. }) = source.topology(entity, dec) {
            written.push((surface, sense));
        }
    }
    let faces = model.faces_of_body(body);
    // The written face that has each face's surface.
    let mut places: Vec<usize> = (0..faces.len()).collect();
    if faces.len() != written.len() {
        let here = groups(faces.iter().map(|face| (model.face(*face).surface, model.face(*face).sense)));
        let there = groups(written.iter().map(|(surface, sense)| (says.get(surface), *sense)));
        if here.last() != there.last() {
            return Err(unread());
        }
        places = here.iter().map(|group| there.partition_point(|other| other < group)).collect();
    }
    let millimetre = Rational::from_ratio(1, 1).expect("one");
    let mut surfaces = mesh::Surfaces::new();
    for (face, place) in faces.into_iter().zip(places) {
        let (surface, _) = written[place];
        let surface =
            NativeSurface::from_source(&source, surface, &millimetre, AngleUnit::Radians, dec).map_err(error)?;
        surfaces.insert(key(face), mesh::Surface::Read(Box::new(surface)));
    }
    Ok(surfaces)
}

/// The group each item is in, counted from nothing: items that follow each other and are equal
/// are one group.
fn groups<T: PartialEq>(items: impl Iterator<Item = T>) -> Vec<usize> {
    let (mut last, mut group) = (None, 0);
    items
        .map(|item| {
            if last.as_ref().is_some_and(|last| *last != item) {
                group += 1;
            }
            last = Some(item);
            group
        })
        .collect()
}

/// Whether an edge is straight by the curve the body keeps for it, a line or a spline that is
/// one. A file is read as one of several kinds of body, whichever its faces allow.
pub(super) fn straight(opened: &Opened, key: &str) -> bool {
    opened.bodies.iter().any(|index| straight_in(&opened.file, *index, key))
}

fn straight_in(opened: &OpenedStep, index: usize, key: &str) -> bool {
    let (import, body) = match opened.body(index) {
        Some(BodyView::Tolerant { import, body }) => (import, body),
        Some(BodyView::Certified { model, body }) => {
            let edge = model.edges_of_body(body).into_iter().find(|edge| entity_key(edge.index()) == key);
            return edge.is_some_and(|edge| in_line(model.geom().curve(model.edge(edge).curve)));
        }
        Some(BodyView::Numerical(body)) => return straight_edge(body, key),
        _ => return false,
    };
    let edges = import.bodies()[body].definition().edges();
    match edges.iter().find(|edge| edge.name == key).map(|edge| &edge.curve) {
        Some(catallax_import::Curve::Line(..)) => true,
        Some(catallax_import::Curve::BSpline(spline)) => spline_in_line(spline),
        Some(catallax_import::Curve::Retained(kept)) => {
            written::straight(kept.source(), kept.entity(), &mut Decider::default())
        }
        _ => false,
    }
}

/// Whether a spline edge of an opened file is straight.
fn spline_in_line(spline: &catallax_import::StepSplineCurve) -> bool {
    let point = |p: &[Rational; 3]| Vec3::from(p.each_ref().map(Rational::to_f64_nearest));
    written::in_line(&spline.geometry.controls().iter().map(point).collect::<Vec<_>>())
}

/// Whether the edge of a numerical body is straight.
pub(super) fn straight_edge(body: &Admission, key: &str) -> bool {
    body.definition().edges.iter().find(|edge| edge.key == key).is_some_and(|edge| in_line(&edge.curve))
}

fn in_line(curve: &catallax_shapes::Curve) -> bool {
    match curve {
        catallax_shapes::Curve::Line(_) => true,
        catallax_shapes::Curve::BSpline(spline) => {
            let controls: Result<Vec<_>, _> = spline.controls().map(convert::position).collect();
            controls.is_ok_and(|controls| written::in_line(&controls))
        }
        _ => false,
    }
}

/// A healed body's model meshed to the chord asked for, with the bound Catallax proves
/// against that model and its faces' keys. `None` where the body is not healed or the mesher
/// refuses it.
pub(super) fn healed_mesh(
    opened: &Opened,
    options: &catallax_mesh::MeshOptions,
) -> Option<(catallax_mesh::Mesh, BTreeMap<catallax_topology::FaceId, String>, f64)> {
    let (model, body) = opened.healed()?;
    let mesh = super::on_request_allowance(crate::RequestPolicy::Export, "tessellate", |dec| {
        catallax_numbers::refund_on_refusal(|| catallax_mesh::mesh_body(model, body, options, dec))
            .map(|answer| answer.value)
    })
    .ok()?;
    let stray = mesh.faces.iter().map(|face| crate::step::f64_up(&face.max_chord_error)).fold(0.0, f64::max);
    Some((mesh, face_keys(model, body), stray))
}

/// What a body of an opened file weighs, with the key of each face in the order of the weight's.
pub(super) fn weigh(opened: &OpenedStep, index: usize, dec: &mut Decider) -> Result<(Weight, Vec<String>), Refusal> {
    let Some(BodyView::Certified { model, body }) = opened.body(index) else {
        return catallax_import::tolerant::edit::weigh_opened(opened, index, WITHIN, dec);
    };
    let keys = face_keys(model, body);
    let weight = catallax_measure::weigh::weigh_body(model, body, WITHIN, dec)?;
    Ok((weight, model.faces_of_body(body).iter().map(|face| keys[face].clone()).collect()))
}

/// The faces, edges and vertices of every body `opened` holds, as one.
pub(super) fn topology(this: &Approximate, opened: &Opened) -> KernelResult<Topology> {
    let mut parts = opened.bodies.iter().map(|index| topology_of(this, &opened.file, *index));
    let mut whole = parts.next().ok_or_else(undrawn)??;
    for part in parts {
        let part = part?;
        whole.faces.extend(part.faces);
        whole.edges.extend(part.edges);
        whole.vertices.extend(part.vertices);
        whole.vertex_count += part.vertex_count;
    }
    Ok(whole)
}

fn topology_of(this: &Approximate, opened: &OpenedStep, index: usize) -> KernelResult<Topology> {
    let (import, body) = match opened.body(index) {
        Some(BodyView::Certified { model, body }) => return checked_topology(this, model, body),
        Some(BodyView::Numerical(body)) => return this.compute_numerical_topology(body),
        Some(BodyView::Tolerant { import, body }) => (import, body),
        _ => return Err(this.needs_exact()),
    };
    let definition = import.bodies()[body].definition();
    let options = catallax_mesh::MeshOptions::default();
    let chord = options.chord_tolerance.to_f64_nearest();
    let sample = this.sample(&options)?;
    if sample.triangles.is_empty() {
        return Err(KernelError::InvalidInput(
            "None of the imported faces could be displayed. The file was not imported.".into(),
        ));
    }
    let mut dec = Decider::default();
    let point = |i: usize| Vec3::from(sample.positions[i]);
    let polylines: BTreeMap<_, _> = sample.edges.iter().map(|edge| (edge.edge.as_str(), edge)).collect();
    let mut adjacency: BTreeMap<usize, Vec<FaceId>> = BTreeMap::new();
    let mut faces = Vec::new();
    let drawn = super::drawn(&sample);
    // How near one plane a spline sheet's points must stand, in the file's unit, to be that plane:
    // as near as the file says its points may be.
    let unit = written::unit_mm(import.parsed_source(), &mut dec);
    let level = this.file_mm.zip(unit).map_or(0.0, |(stated, unit)| stated / unit);
    for face in definition.shells().iter().flat_map(|shell| &shell.faces) {
        let id = this.faces[&face.name];
        let triangles: Vec<_> = drawn
            .get(face.name.as_str())
            .into_iter()
            .flatten()
            .flat_map(|range| sample.triangles[range.clone()].iter())
            .map(|triangle| triangle.vertices.map(point))
            .collect();
        let (area, mut centroid) = area_centroid(&triangles);
        let mut bbox = bounds(triangles.iter().flatten().copied(), chord);
        if triangles.is_empty() {
            // A face the display leaves out is placed by its boundary.
            let uses = face.loops.iter().flat_map(|boundary| &boundary.edges);
            let drawn = uses.filter_map(|usage| polylines.get(definition.edges()[usage.edge].name.as_str()));
            let rim: Vec<Vec3> = drawn.flat_map(|edge| &edge.vertices).map(|vertex| point(*vertex)).collect();
            centroid = box_middle(rim.iter().copied());
            bbox = bounds(rim.into_iter(), chord);
        }
        let mut edges = Vec::new();
        for usage in face.loops.iter().flat_map(|boundary| &boundary.edges) {
            // A seam lies between a face and itself, and names that face twice.
            adjacency.entry(usage.edge).or_default().push(id);
            let edge = this.edges[&definition.edges()[usage.edge].name];
            if !edges.contains(&edge) {
                edges.push(edge);
            }
        }
        let (surface, normal) = match written_surface(import, &face.name, &mut dec) {
            Some(entity) => {
                match written::surface(import.parsed_source(), entity, level, &mut dec) {
                    written::Stated::Plane(normal) => {
                        // A trim can turn a surface over, and the face's sense is against the trimmed one.
                        let turned = import.native_surface(entity).is_some_and(|surface| surface.faces_back());
                        let outward = |normal: Vec3| if face.same_sense != turned { normal } else { -normal };
                        (SurfaceKind::Plane, normal.map(outward))
                    }
                    // The triangles drawn on the face look out of the body.
                    written::Stated::Turned(axis) => {
                        let out: f64 = triangles.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a).dot(axis)).sum();
                        match out {
                            0.0 => (SurfaceKind::Other, None),
                            out => (SurfaceKind::Plane, Some(axis * out.signum())),
                        }
                    }
                    written::Stated::Curved(kind) => (kind, None),
                }
            }
            None => (SurfaceKind::Other, None),
        };
        faces.push(FaceInfo {
            id,
            surface,
            normal,
            accuracy: FaceAccuracy::Unknown,
            area,
            centroid,
            bbox,
            edges,
            origins: this.face_origins[&id].clone(),
        });
    }
    let mut edges = Vec::new();
    for (index, edge) in definition.edges().iter().enumerate() {
        if !this.edges.contains_key(&edge.name) {
            continue;
        }
        let points: Vec<_> = match polylines.get(edge.name.as_str()) {
            Some(polyline) => polyline.vertices.iter().map(|vertex| point(*vertex)).collect(),
            None => edge
                .vertices
                .iter()
                .map(|vertex| {
                    Vec3::from(definition.vertices()[*vertex].source.point.each_ref().map(|v| v.to_f64_nearest()))
                })
                .collect(),
        };
        let length = points.windows(2).map(|points| points[0].distance(points[1])).sum();
        edges.push(EdgeInfo {
            id: this.edges[&edge.name],
            curve: match &edge.curve {
                catallax_import::Curve::Retained(kept) => written::curve(kept.source(), kept.entity(), &mut dec),
                catallax_import::Curve::Line(..) => CurveKind::Line,
                catallax_import::Curve::Circle(..) => CurveKind::Circle,
                catallax_import::Curve::Ellipse(..) => CurveKind::Ellipse,
                catallax_import::Curve::BSpline(spline) if spline_in_line(spline) => CurveKind::Line,
                catallax_import::Curve::BSpline(..) => CurveKind::Spline,
                catallax_import::Curve::Hyperbola(..) => CurveKind::Other,
            },
            length,
            midpoint: along(&points, length / 2.0),
            bbox: bounds(points.iter().copied(), chord),
            faces: adjacency.remove(&index).unwrap_or_default(),
            construction_origins: None,
            vertices: edge
                .vertices
                .iter()
                .map(|vertex| this.vertices[&definition.vertices()[*vertex].source.name])
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        });
    }
    let mut ending = convert::ending_at(&edges);
    let vertices: Vec<_> = definition
        .vertices()
        .iter()
        .filter(|vertex| this.vertices.contains_key(&vertex.source.name))
        .map(|vertex| {
            let id = this.vertices[&vertex.source.name];
            VertexInfo {
                id,
                position: Vec3::from(vertex.source.point.each_ref().map(|v| v.to_f64_nearest())),
                edges: ending.remove(&id).unwrap_or_default(),
            }
        })
        .collect();
    Ok(Topology {
        kind: this.kind(),
        edges,
        vertex_count: vertices.len(),
        vertices,
        bbox: around(&faces),
        faces,
        display_chord_height: Some(chord),
        index: Default::default(),
    })
}

/// The key of an edge or vertex of a checked model. Nothing saved holds one: an edge is
/// known by the faces it joins.
pub(super) fn entity_key(index: u32) -> String {
    format!("entity:{index}")
}

/// The number the file gives each face of a checked model, such as `#17`. A file face read
/// as several keeps its number on the first, and the others count on from it.
pub(super) fn face_keys(
    model: &catallax_topology::Model,
    body: catallax_topology::BodyId,
) -> BTreeMap<catallax_topology::FaceId, String> {
    let mut pieces: BTreeMap<String, usize> = BTreeMap::new();
    let number = |face| {
        let numbers = model.face_origins(face).iter().find_map(|origin| match &origin.role {
            catallax_recipe::Role::Imported { key } => Some(key.clone()),
            _ => None,
        });
        numbers.unwrap_or_else(|| format!("unnumbered:{}", face.index()))
    };
    model
        .faces_of_body(body)
        .into_iter()
        .map(|face| {
            let number = number(face);
            let piece = pieces.entry(number.clone()).or_default();
            *piece += 1;
            (face, if *piece == 1 { number } else { format!("{number}/{piece}") })
        })
        .collect()
}

/// The faces of an opened body by their numbers in the file, in the order the file lists them.
pub(crate) fn listed_faces(opened: &OpenedStep, index: usize) -> Vec<String> {
    match opened.body(index) {
        Some(BodyView::Certified { model, body }) => {
            let keys = face_keys(model, body);
            model.faces_of_body(body).iter().map(|face| keys[face].clone()).collect()
        }
        Some(BodyView::Tolerant { import, body }) => {
            let shells = import.bodies()[body].definition().shells();
            shells.iter().flat_map(|shell| &shell.faces).map(|face| face.name.clone()).collect()
        }
        Some(BodyView::Numerical(body)) => body.definition().faces.iter().map(|face| face.key.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The largest tolerance of an opened body, in millimetres.
pub(crate) fn imported_tolerance(opened: &OpenedStep, index: usize) -> f64 {
    let largest = match opened.body(index) {
        Some(BodyView::Tolerant { import, body }) => {
            import.bodies()[body].definition().maximum_tolerance_mm().to_f64_nearest()
        }
        Some(BodyView::Numerical(body)) => body.tolerances().largest_mm().to_f64_nearest(),
        // A healed body is exact in itself, and as far from the file as healing moved it.
        _ => gaps::closed_by_opening(opened, index).unwrap_or(0.0),
    };
    largest.max(0.0)
}

/// A face or an edge the display mesh has no piece for.
fn undrawn() -> KernelError {
    KernelError::cannot(
        "A face or an edge of this imported body could not be drawn",
        "export the file again and import that",
    )
}

fn checked_topology(
    this: &Approximate,
    model: &catallax_topology::Model,
    body: catallax_topology::BodyId,
) -> KernelResult<Topology> {
    let options = catallax_mesh::MeshOptions::default();
    let chord = options.chord_tolerance.to_f64_nearest();
    let sample = this.sample(&options)?;
    let keys = face_keys(model, body);
    let ranges: BTreeMap<_, _> = sample.faces.iter().map(|face| (face.face.as_str(), &face.triangles)).collect();
    let mut adjacency: BTreeMap<catallax_topology::EdgeId, Vec<FaceId>> = BTreeMap::new();
    let mut faces = Vec::new();
    for native in model.faces_of_body(body) {
        let key = &keys[&native];
        let id = this.faces[key];
        let range = ranges.get(key.as_str()).ok_or_else(undrawn)?;
        let triangles: Vec<_> = sample.triangles[(*range).clone()]
            .iter()
            .map(|triangle| triangle.vertices.map(|vertex| Vec3::from(sample.positions[vertex])))
            .collect();
        let (area, centroid) = area_centroid(&triangles);
        if area <= 0.0 {
            return Err(KernelError::InvalidInput("One of the healed faces could not be displayed.".into()));
        }
        let face = model.face(native);
        let mut edges = Vec::new();
        for boundary in &face.loops {
            if let catallax_topology::Loop::Coedges(coedges) = model.loop_(*boundary) {
                for coedge in coedges {
                    let edge = model.coedge(*coedge).edge;
                    let edge_id = this.edges[&entity_key(edge.index())];
                    if !edges.contains(&edge_id) {
                        edges.push(edge_id);
                    }
                    adjacency.entry(edge).or_default().push(id);
                }
            }
        }
        let surface = model.geom().surface(face.surface);
        let (origin, normal) = convert::outward_plane(surface, face.sense, 0.0)
            .map_err(|error| crate::query_error("face_plane", error))?;
        let centroid = match (origin, normal) {
            (Some(origin), Some(normal)) => centroid + normal * (origin.dot(normal) - centroid.dot(normal)),
            _ => centroid,
        };
        faces.push(FaceInfo {
            id,
            surface: convert::surface_kind(surface, 0.0),
            normal,
            accuracy: FaceAccuracy::Unknown,
            area,
            centroid,
            bbox: bounds(triangles.iter().flatten().copied(), chord),
            edges,
            origins: this.face_origins[&id].clone(),
        });
    }
    let polylines: BTreeMap<_, _> = sample.edges.iter().map(|edge| (edge.edge.as_str(), edge)).collect();
    let mut edges = Vec::new();
    for native in model.edges_of_body(body) {
        let key = entity_key(native.index());
        let polyline = polylines.get(key.as_str()).ok_or_else(undrawn)?;
        let points: Vec<_> = polyline.vertices.iter().map(|vertex| Vec3::from(sample.positions[*vertex])).collect();
        let length = points.windows(2).map(|points| points[0].distance(points[1])).sum();
        let edge = model.edge(native);
        let curve = model.geom().curve(edge.curve);
        let curve = match curve.kind() {
            _ if in_line(curve) => CurveKind::Line,
            catallax_shapes::CurveKind::Circle => CurveKind::Circle,
            catallax_shapes::CurveKind::Ellipse => CurveKind::Ellipse,
            catallax_shapes::CurveKind::BSpline => CurveKind::Spline,
            _ => CurveKind::Other,
        };
        edges.push(EdgeInfo {
            id: this.edges[&key],
            curve,
            length,
            midpoint: along(&points, length / 2.0),
            bbox: bounds(points.iter().copied(), chord),
            faces: adjacency.remove(&native).unwrap_or_default(),
            construction_origins: None,
            vertices: [edge.start, edge.end]
                .into_iter()
                .flatten()
                .map(|vertex| this.vertices[&entity_key(vertex.index())])
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        });
    }
    let mut ending = convert::ending_at(&edges);
    let vertices: Vec<_> = model
        .vertices_of_body(body)
        .into_iter()
        .map(|native| {
            let id = this.vertices[&entity_key(native.index())];
            VertexInfo {
                id,
                position: model.geom().approx_point(model.vertex(native).point).into(),
                edges: ending.remove(&id).unwrap_or_default(),
            }
        })
        .collect();
    Ok(Topology {
        kind: this.kind(),
        edges,
        vertex_count: vertices.len(),
        vertices,
        bbox: around(&faces),
        faces,
        display_chord_height: Some(chord),
        index: Default::default(),
    })
}

pub(super) fn export_step(opened: &Opened, options: &StepOptions) -> KernelResult<StepExport> {
    let bytes = super::on_request_allowance(crate::RequestPolicy::Export, "export_step", |dec| {
        // What a step made is held as the file it wrote.
        if let Some(written) = &opened.written {
            return Ok(written.to_vec());
        }
        let only = opened.bodies.first().and_then(|index| opened.file.body(*index));
        let bytes = match only {
            Some(BodyView::Certified { model, body }) => {
                let mut bytes = Vec::new();
                let exact = catallax_numbers::refund_on_refusal(|| {
                    catallax_step::write_step(model, &[body], &Default::default(), dec, &mut bytes)
                });
                match exact {
                    Ok(_) => bytes,
                    // It goes into the file as the next step on it would read it.
                    Err(refusal) => match EditSolid::of_model(model, body, dec).and_then(|solid| solid.publish(dec)) {
                        Ok(written) => written.bytes,
                        Err(_) => return Err(refusal),
                    },
                }
            }
            Some(BodyView::Tolerant { import, body }) => import.export_body(body, dec).map_err(error)?.into_bytes(),
            Some(BodyView::Numerical(body)) => write_fitted(body, None, dec)?.bytes,
            _ => return Err(Refusal::new("import.not-solid", "the selected body has no admitted solid geometry")),
        };
        Ok(bytes)
    })
    .map_err(|error| crate::query_error("export_step", error))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| KernelError::InvalidInput("The imported solid could not be written as STEP.".into()))?;
    let text = named_text(text, &options.product_name);
    let counts = step_counts(&text);
    Ok(StepExport {
        text,
        report: StepReport {
            max_deviation: NOT_ESTABLISHED.into(),
            max_deviation_mm: 0.0,
            fit_mm: 0.0,
            within_tolerance: false,
            solids: if opened.is_sheet() { 0 } else { opened.bodies.len() },
            faces: counts[0],
            edges: counts[1],
            vertices: counts[2],
            fitted_curves: 0,
            added_vertices: 0,
            added_edges: 0,
            removed_faces: 0,
            removed_edges: 0,
            warnings: Vec::new(),
            approximate: None,
            tolerant: true,
        },
        views: Vec::new(),
    })
}

/// Puts `name` in the STEP body's product and representation names, leaving the header alone.
pub(super) fn named_text(text: String, name: &str) -> String {
    let Some((header, data)) = text.split_once("DATA;") else { return text };
    let quoted = format!("'{}'", name.replace('\'', "''"));
    let mut rewritten = String::with_capacity(data.len());
    for statement in step_statements(data) {
        rewritten.push_str(&renamed_statement(statement, &quoted));
    }
    format!("{header}DATA;{rewritten}")
}

/// Splits STEP data at each `;` outside a string literal and a comment.
fn step_statements(data: &str) -> Vec<&str> {
    let mut quoted = false;
    let mut start = 0;
    let mut at = 0;
    let mut out = Vec::new();
    while let Some(next) = data[at..].find(['\'', ';', '/']) {
        let i = at + next;
        at = i + 1;
        match data.as_bytes()[i] {
            b'\'' => quoted = !quoted,
            b';' if !quoted => {
                out.push(&data[start..=i]);
                start = at;
            }
            b'/' if !quoted && data[at..].starts_with('*') => {
                at = data[at..].find("*/").map_or(data.len(), |end| at + end + 2);
            }
            _ => {}
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

fn renamed_statement(statement: &str, quoted: &str) -> String {
    let trimmed = statement.trim_start();
    let lead = &statement[..statement.len() - trimmed.len()];
    let Some((id, definition)) = trimmed.split_once('=') else { return statement.to_owned() };
    let (kind, rest) = if let Some(rest) = definition.strip_prefix("PRODUCT(") {
        ("PRODUCT(", rest)
    } else if let Some(rest) = definition.strip_prefix("ADVANCED_BREP_SHAPE_REPRESENTATION(") {
        ("ADVANCED_BREP_SHAPE_REPRESENTATION(", rest)
    } else if let Some(rest) = definition.strip_prefix("SHAPE_REPRESENTATION(") {
        ("SHAPE_REPRESENTATION(", rest)
    } else {
        return statement.to_owned();
    };
    let Some(close) = closing_call(rest) else { return statement.to_owned() };
    let (inside, after) = rest.split_at(close);
    let mut args = split_args(inside);
    let changed = if kind == "PRODUCT(" {
        if args.len() >= 3 && args[2].trim() == "'tolerant body-local geometry'" {
            args[0] = quoted.to_owned();
            args[1] = quoted.to_owned();
            args[2] = "''".to_owned();
            true
        } else if args.len() >= 2 && (matches!(args[0].trim(), "'part'" | "'catallax'") || entity_name(&args[0])) {
            args[0] = quoted.to_owned();
            args[1] = quoted.to_owned();
            true
        } else {
            false
        }
    } else if args.first().is_some_and(|first| {
        let first = first.trim();
        matches!(first, "''" | "'part'" | "'catallax'") || entity_name(first)
    }) {
        args[0] = quoted.to_owned();
        true
    } else {
        false
    };
    if !changed {
        return statement.to_owned();
    }
    format!("{lead}{id}={kind}{}{after}", args.join(","))
}

fn closing_call(text: &str) -> Option<usize> {
    let mut quoted = false;
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        if c == '\'' {
            quoted = !quoted;
        } else if !quoted {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return Some(i),
                ')' => depth -= 1,
                _ => {}
            }
        }
    }
    None
}

fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        if c == '\'' {
            quoted = !quoted;
        } else if !quoted {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    args.push(text[start..i].to_owned());
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    args.push(text[start..].to_owned());
    args
}

fn entity_name(arg: &str) -> bool {
    arg.trim()
        .strip_prefix("'#")
        .and_then(|rest| rest.strip_suffix('\''))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Counts the faces, edges and vertices written in STEP text.
pub(super) fn step_counts(text: &str) -> [usize; 3] {
    let mut counts = [0; 3];
    for statement in super::statements(text) {
        let Some((_, definition)) = statement.split_once('=') else { continue };
        for (index, kind) in ["ADVANCED_FACE(", "EDGE_CURVE(", "VERTEX_POINT("].iter().enumerate() {
            if definition.trim_start().starts_with(kind) {
                counts[index] += 1;
            }
        }
    }
    counts
}

pub(crate) fn error(error: catallax_import::tolerant::Error) -> Refusal {
    match error {
        catallax_import::tolerant::Error::Numerical(error) => error,
        catallax_import::tolerant::Error::Source(_) => {
            Refusal::new("import.tolerant-export", "the admitted source body could not be written")
        }
    }
}
