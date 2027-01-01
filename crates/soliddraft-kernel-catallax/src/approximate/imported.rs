//! Display, measuring and writing for the bodies of an opened STEP file.

use catallax_import::tolerant::Change;
use catallax_import::tolerant::edit::write_opened;
use catallax_import::tolerant::opened::OpenedStep;
use catallax_measure::weigh::{WITHIN, Weight};
use catallax_mesh::PreviewOptions;
use catallax_numbers::{Decider, Refusal};
use catallax_topology::{EdgeId as ModelEdgeId, FaceId as ModelFaceId};

use super::*;

impl Approximate {
    pub(crate) fn imported(opened: Arc<OpenedStep>, index: usize, tag: &OpTag, next: &mut u64) -> KernelResult<Self> {
        let mut id = || {
            *next += 1;
            *next
        };
        let (face_keys, edge_keys, vertex_keys, sheet): (Vec<_>, Vec<_>, Vec<_>, bool) = {
            let filled =
                opened.solid(index, &mut Decider::default()).map_err(|e| crate::query_error("import", error(e)))?;
            (
                filled.faces.iter().map(|(name, _)| name.clone()).collect(),
                filled.edges.iter().filter_map(|(name, edge)| edge.map(|_| name.clone())).collect(),
                filled
                    .model
                    .vertices_of_body(filled.body)
                    .into_iter()
                    .map(|vertex| entity_key(vertex.index()))
                    .collect(),
                opened.bodies()[index].tier() == catallax_import::tolerant::opened::Tier::SurfaceBody
                    && filled.model.body(filled.body).kind == catallax_topology::BodyKind::Surface,
            )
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
        let left_out = opened.bodies()[index].changes().iter().filter_map(|change| match change {
            Change::FacesLeftOut { faces, .. } => Some(faces),
            _ => None,
        });
        let left_out = left_out.flatten().map(|face| (FaceId::from_raw(id()), format!("{}: {}", face.face, face.why)));
        let left_out = left_out.collect();
        Ok(Self {
            geometry: Geometry::Opened(Opened { file: opened, bodies: vec![index], written: None, left_out, sheet }),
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
        let sheet = bodies.iter().all(|&index| {
            file.bodies()
                .get(index)
                .is_some_and(|body| body.tier() == catallax_import::tolerant::opened::Tier::SurfaceBody)
                && file
                    .solid(index, &mut dec)
                    .is_ok_and(|filled| filled.model.body(filled.body).kind == catallax_topology::BodyKind::Surface)
        });
        let outline = steps::Outline::of(&file, &bodies, &mut dec)?;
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
                sheet,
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

/// The display of every piece of a body as one, keyed by the interface's face and edge keys.
pub(super) fn sample_models(
    models: &[ModelBody<'_>],
    faces: &BTreeMap<String, FaceId>,
    edges: &BTreeMap<String, EdgeId>,
    options: &PreviewOptions,
    dec: &mut Decider,
) -> KernelResult<Sample> {
    let face_keys: BTreeMap<FaceId, String> = faces.iter().map(|(key, id)| (*id, key.clone())).collect();
    let edge_keys: BTreeMap<EdgeId, String> = edges.iter().map(|(key, id)| (*id, key.clone())).collect();
    let mut whole = Sample::default();
    for body in models {
        let preview = catallax_mesh::preview_body(body.model, body.body, options, dec).map_err(|refusal| {
            if refusal.code == super::INCOMPLETE {
                KernelError::Unsupported("The display of this shape is incomplete.".into())
            } else {
                crate::query_error("approximate_display", refusal)
            }
        })?;
        let face_name = |face: ModelFaceId| {
            body.face(face).and_then(|id| face_keys.get(&id).cloned()).unwrap_or_else(|| format!("face:{face:?}"))
        };
        let edge_name = |edge: ModelEdgeId| {
            body.edge(edge).and_then(|id| edge_keys.get(&id).cloned()).unwrap_or_else(|| format!("edge:{edge:?}"))
        };
        let (corners, triangles) = (whole.positions.len(), whole.triangles.len());
        whole.positions.extend(preview.positions);
        whole.triangles.extend(preview.triangles.into_iter().map(|triangle| catallax_mesh::Triangle {
            vertices: triangle.vertices.map(|vertex| vertex + corners),
            face: face_name(triangle.face),
        }));
        whole.faces.extend(preview.faces.into_iter().map(|face| catallax_mesh::PreviewFace {
            face: face_name(face.face),
            triangles: face.triangles.start + triangles..face.triangles.end + triangles,
        }));
        whole.edges.extend(preview.edges.into_iter().map(|edge| catallax_mesh::PreviewEdge {
            edge: edge_name(edge.edge),
            vertices: edge.vertices.into_iter().map(|vertex| vertex + corners).collect(),
        }));
        whole.omitted.extend(preview.omitted.into_iter().map(|omission| match omission {
            catallax_mesh::PreviewOmission::Face { face, reason } => {
                catallax_mesh::PreviewOmission::Face { face: face_name(face), reason }
            }
            catallax_mesh::PreviewOmission::Edge { edge, reason } => {
                catallax_mesh::PreviewOmission::Edge { edge: edge_name(edge), reason }
            }
        }));
    }
    Ok(whole)
}

/// The binary64 carriers of every face of `models`, by the interface's face keys.
pub(super) fn surfaces(
    models: &[ModelBody<'_>],
    faces: &BTreeMap<String, FaceId>,
    dec: &mut Decider,
) -> super::mesh::Surfaces {
    let keys: BTreeMap<FaceId, String> = faces.iter().map(|(key, id)| (*id, key.clone())).collect();
    let mut surfaces = super::mesh::Surfaces::new();
    for body in models {
        for native in body.model.faces_of_body(body.body) {
            let Some(face) = body.face(native) else { continue };
            let Some(key) = keys.get(&face) else { continue };
            if let Some(surface) = super::mesh::Surface::of(body.model, native, dec) {
                surfaces.insert(key.clone(), surface);
            }
        }
    }
    surfaces
}

/// Whether an edge is straight by the curve the model keeps for it.
pub(super) fn straight(opened: &Opened, key: &str) -> bool {
    for index in &opened.bodies {
        let Ok(filled) = opened.file.solid(*index, &mut Decider::default()) else { continue };
        let Some((_, Some(edge))) = filled.edges.iter().find(|(name, _)| name == key) else { continue };
        return in_line(filled.model.geom().curve(filled.model.edge(*edge).curve));
    }
    false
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

/// What a body of an opened file weighs, with the key of each face in the order of the weight's.
pub(super) fn weigh(opened: &OpenedStep, index: usize, dec: &mut Decider) -> Result<(Weight, Vec<String>), Refusal> {
    catallax_import::tolerant::edit::weigh_opened(opened, index, WITHIN, dec)
}

/// The faces, edges and vertices of every body `opened` holds, as one.
pub(super) fn topology(this: &Approximate, opened: &Opened) -> KernelResult<Topology> {
    let options = catallax_mesh::MeshOptions::default();
    let chord = options.chord_tolerance.to_f64_nearest();
    let sample = this.sample(&options)?;
    if sample.triangles.is_empty() {
        return Err(KernelError::InvalidInput(
            "None of the imported faces could be displayed. The file was not imported.".into(),
        ));
    }
    let mut dec = Decider::default();
    let mut faces = Vec::new();
    let mut edges = Vec::new();
    let mut vertices = Vec::new();
    let polylines: BTreeMap<&str, &catallax_mesh::PreviewEdge<String>> =
        sample.edges.iter().map(|edge| (edge.edge.as_str(), edge)).collect();
    let drawn = super::drawn(&sample);
    let point = |i: usize| Vec3::from(sample.positions[i]);
    for index in &opened.bodies {
        let filled = opened.file.solid(*index, &mut dec).map_err(|e| crate::query_error("topology", error(e)))?;
        let model = &filled.model;
        let body = filled.body;
        // The engine's edit reader names the surface of every face as its own kind; ask it
        // rather than reading a charted surface here.
        let mut cdec = Decider::default();
        let canonical = catallax_import::tolerant::edit::EditSolid::of_model(model, body, &mut cdec)
            .and_then(|solid| solid.to_model(&mut cdec))
            .ok()
            .map(|(model, body)| {
                let faces: BTreeMap<catallax_topology::FaceId, catallax_topology::FaceId> =
                    (filled.model.faces_of_body(filled.body).into_iter()).zip(model.faces_of_body(body)).collect();
                (model, faces)
            });
        let edge_names: BTreeMap<catallax_topology::EdgeId, &str> =
            filled.edges.iter().filter_map(|(name, edge)| Some(((*edge)?, name.as_str()))).collect();
        let mut adjacency: BTreeMap<catallax_topology::EdgeId, Vec<FaceId>> = BTreeMap::new();
        for (name, native) in &filled.faces {
            let id = this.faces[name];
            let triangles: Vec<_> = drawn
                .get(name.as_str())
                .into_iter()
                .flatten()
                .flat_map(|range| sample.triangles[range.clone()].iter())
                .map(|triangle| triangle.vertices.map(point))
                .collect();
            let (area, mut centroid) = area_centroid(&triangles);
            let mut bbox = bounds(triangles.iter().flatten().copied(), chord);
            if triangles.is_empty() {
                let corners: Vec<_> = model
                    .face(*native)
                    .loops
                    .iter()
                    .flat_map(|boundary| match model.loop_(*boundary) {
                        catallax_topology::Loop::Coedges(coedges) => coedges
                            .iter()
                            .flat_map(|coedge| {
                                let edge = model.edge(model.coedge(*coedge).edge);
                                [edge.start, edge.end].into_iter().flatten()
                            })
                            .map(|vertex| Vec3::from(model.geom().approx_point(model.vertex(vertex).point)))
                            .collect::<Vec<_>>(),
                        _ => Vec::new(),
                    })
                    .collect();
                if !corners.is_empty() {
                    bbox = bounds(corners.iter().copied(), chord);
                    centroid = box_middle(corners.iter().copied());
                }
            }
            let mut face_edges = Vec::new();
            for boundary in &model.face(*native).loops {
                if let catallax_topology::Loop::Coedges(coedges) = model.loop_(*boundary) {
                    for coedge in coedges {
                        let edge = model.coedge(*coedge).edge;
                        adjacency.entry(edge).or_default().push(id);
                        if let Some(edge_name) = edge_names.get(&edge) {
                            let edge_id = this.edges[*edge_name];
                            if !face_edges.contains(&edge_id) {
                                face_edges.push(edge_id);
                            }
                        }
                    }
                }
            }
            let (surface, sense) =
                match canonical.as_ref().and_then(|(model, faces)| faces.get(native).map(|face| (model, *face))) {
                    Some((model, face)) => {
                        let face = model.face(face);
                        (model.geom().surface(face.surface), face.sense)
                    }
                    None => {
                        let face = model.face(*native);
                        (model.geom().surface(face.surface), face.sense)
                    }
                };
            let (origin, normal) =
                convert::outward_plane(surface, sense, 0.0).map_err(|error| crate::query_error("face_plane", error))?;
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
                bbox,
                edges: face_edges,
                origins: this.face_origins[&id].clone(),
            });
        }
        for native in model.edges_of_body(body) {
            let Some(name) = edge_names.get(&native).copied() else { continue };
            let id = this.edges[name];
            let points: Vec<_> = match polylines.get(name) {
                Some(polyline) => polyline.vertices.iter().map(|vertex| point(*vertex)).collect(),
                None => {
                    let edge = model.edge(native);
                    [edge.start, edge.end]
                        .into_iter()
                        .flatten()
                        .map(|vertex| Vec3::from(model.geom().approx_point(model.vertex(vertex).point)))
                        .collect()
                }
            };
            let length = points.windows(2).map(|points| points[0].distance(points[1])).sum();
            let edge = model.edge(native);
            let curve = model.geom().curve(edge.curve);
            let curve = if in_line(curve) {
                CurveKind::Line
            } else {
                match curve.kind() {
                    catallax_shapes::CurveKind::Circle => CurveKind::Circle,
                    catallax_shapes::CurveKind::Ellipse => CurveKind::Ellipse,
                    catallax_shapes::CurveKind::BSpline => CurveKind::Spline,
                    _ => CurveKind::Other,
                }
            };
            edges.push(EdgeInfo {
                id,
                curve,
                length,
                midpoint: along(&points, length / 2.0),
                bbox: bounds(points.iter().copied(), chord),
                faces: adjacency.remove(&native).unwrap_or_default(),
                construction_origins: None,
                vertices: [edge.start, edge.end]
                    .into_iter()
                    .flatten()
                    .filter_map(|vertex| this.vertices.get(&entity_key(vertex.index())).copied())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
        }
        for native in model.vertices_of_body(body) {
            let Some(id) = this.vertices.get(&entity_key(native.index())).copied() else { continue };
            vertices.push(VertexInfo {
                id,
                position: Vec3::from(model.geom().approx_point(model.vertex(native).point)),
                edges: Vec::new(),
            });
        }
    }
    let mut ending = convert::ending_at(&edges);
    for vertex in &mut vertices {
        vertex.edges = ending.remove(&vertex.id).unwrap_or_default();
    }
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
    let Ok(filled) = opened.solid(index, &mut Decider::default()) else { return Vec::new() };
    filled.faces.iter().map(|(name, _)| name.clone()).collect()
}

/// The largest tolerance of an opened body, in millimetres.
pub(crate) fn imported_tolerance(opened: &OpenedStep, index: usize) -> f64 {
    let Ok(filled) = opened.solid(index, &mut Decider::default()) else { return 0.0 };
    let model = &filled.model;
    let mut largest: f64 = 0.0;
    for face in model.faces_of_body(filled.body) {
        if let Some(tolerance) = &model.face(face).tolerance {
            largest = largest.max(tolerance.mm().to_f64_nearest());
        }
    }
    for edge in model.edges_of_body(filled.body) {
        if let Some(tolerance) = &model.edge(edge).tolerance {
            largest = largest.max(tolerance.mm().to_f64_nearest());
        }
    }
    for vertex in model.vertices_of_body(filled.body) {
        if let Some(tolerance) = &model.vertex(vertex).tolerance {
            largest = largest.max(tolerance.mm().to_f64_nearest());
        }
    }
    if largest > 0.0 { largest } else { gaps::closed_by_opening(opened, index).unwrap_or(0.0) }
}

pub(super) fn export_step(opened: &Opened, options: &StepOptions) -> KernelResult<StepExport> {
    let (bytes, rename) = super::on_request_allowance(crate::RequestPolicy::Export, "export_step", |dec| {
        // What a step made is held as the file it wrote.
        if let Some(written) = &opened.written {
            return Ok((written.to_vec(), opened.bodies.len() <= 1));
        }
        if opened.bodies.is_empty() {
            return Err(Refusal::new("import.not-solid", "the selected body has no admitted solid geometry"));
        }
        Ok(match &opened.bodies[..] {
            [index] => (write_opened(&opened.file, *index, dec)?.bytes, true),
            _ => (opened.file.export_step_document(dec)?.into_bytes(), false),
        })
    })
    .map_err(|error| crate::query_error("export_step", error))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| KernelError::InvalidInput("The imported solid could not be written as STEP.".into()))?;
    let text = if rename { named_text(text, &options.product_name) } else { text };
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
        if args.len() >= 2 {
            args[0] = quoted.to_owned();
            args[1] = quoted.to_owned();
            if args.len() >= 3 && args[2].trim() == "'tolerant body-local geometry'" {
                args[2] = "''".to_owned();
            }
            true
        } else {
            false
        }
    } else if !args.is_empty() {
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
