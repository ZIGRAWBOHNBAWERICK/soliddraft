//! Display and picking for the default STEP reader's separately admitted bodies.

use catallax_import::geometry_source::{AngleUnit, EntityId, ParsedStep, Topology as Source};
use catallax_import::tolerant::admission::TolerantImport;
use catallax_import::tolerant::edit::EditSolid;
use catallax_import::tolerant::native::NativeSurface;
use catallax_import::tolerant::opened::{self, BodyView, OpenedStep};
use catallax_mesh::PreviewOptions;
use catallax_numbers::{Decider, Refusal};

use super::*;

impl Approximate {
    pub(crate) fn imported(
        opened: Arc<OpenedStep>,
        index: usize,
        facts: Arc<FileFacts>,
        tag: &OpTag,
        next: &mut u64,
    ) -> KernelResult<Self> {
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
        let file_mm = facts.states_mm;
        let repairs = opened.bodies()[index].source_repairs().iter();
        let left_out = repairs.filter_map(|repair| match repair {
            opened::SourceRepair::LeftOutFace { face, refusal } => {
                Some((FaceId::from_raw(id()), format!("{face}: {refusal}")))
            }
            opened::SourceRepair::SeparatedFace { face, .. } => {
                Some((FaceId::from_raw(id()), format!("{face}: it closes nothing with the others")))
            }
            _ => None,
        });
        let left_out = left_out.collect();
        Ok(Self {
            geometry: Geometry::Opened(Opened { file: opened, bodies: vec![index], written: None, left_out }),
            stated: Some(BodyAccuracy::Tolerant),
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
            facts: Some(facts),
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
            let preview = catallax_mesh::preview_mesh_body(model, body, options, dec)?;
            let keys = face_keys(model, body);
            let shown: BTreeSet<_> =
                preview.faces.iter().filter(|face| !face.triangles.is_empty()).map(|face| face.face).collect();
            if model.faces_of_body(body).into_iter().any(|face| !shown.contains(&face)) {
                return Err(Refusal::new(INCOMPLETE, "the healed model has an undisplayed face"));
            }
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
                omitted: Vec::new(),
            })
        }
        Some(BodyView::Tolerant { import, body }) => catallax_mesh::preview_tolerant_body(import, body, options, dec),
        Some(BodyView::Numerical(body)) => catallax_mesh::preview_numerical_body(body, options, dec),
        _ => Err(Refusal::new(INCOMPLETE, "the selected source body has no admitted display geometry")),
    }
}

/// The file's number for the surface under the face it numbers `face`.
pub(super) fn written_surface(import: &TolerantImport, face: &str, dec: &mut Decider) -> Option<EntityId> {
    match import.parsed_source().topology(face.strip_prefix('#')?.parse().ok()?, dec) {
        Ok(Source::Face { surface, .. }) => surface,
        _ => None,
    }
}

/// The file's number for the curve of the edge it numbers `edge`.
pub(super) fn written_curve(import: &TolerantImport, edge: &str, dec: &mut Decider) -> Option<EntityId> {
    match import.parsed_source().topology(edge.strip_prefix('#')?.parse().ok()?, dec) {
        Ok(Source::Edge { curve, .. }) => curve,
        _ => None,
    }
}

/// Every face's surface, to measure the body on. A face without one is left out.
pub(super) fn surfaces<'a>(opened: &'a Opened, dec: &mut Decider) -> Result<cover::Surfaces<'a>, Refusal> {
    let mut surfaces = cover::Surfaces::new();
    for index in &opened.bodies {
        surfaces.extend(surfaces_of(&opened.file, *index, dec)?);
    }
    Ok(surfaces)
}

pub(super) fn surfaces_of<'a>(
    opened: &'a OpenedStep,
    index: usize,
    dec: &mut Decider,
) -> Result<cover::Surfaces<'a>, Refusal> {
    let mut surfaces = cover::Surfaces::new();
    match opened.body(index) {
        Some(BodyView::Tolerant { import, body }) => {
            // An opening leaves a body's surfaces unread until someone asks for them.
            import.compile_carriers(body, dec).map_err(error)?;
            for face in import.bodies()[body].definition().shells().iter().flat_map(|shell| &shell.faces) {
                if let Some(surface) = written_surface(import, &face.name, dec)
                    && let Some(surface) = import.native_surface(surface)
                {
                    let along = face.same_sense != surface.faces_back();
                    let surface = cover::Surface::new(cover::Source::Held(surface), along);
                    surfaces.insert(face.name.clone(), surface);
                }
            }
        }
        Some(BodyView::Numerical(body)) => return written_surfaces(body, dec),
        Some(BodyView::Certified { model, body }) => {
            let keys = face_keys(model, body);
            return model_surfaces(model, body, |face| keys[&face].clone(), dec);
        }
        _ => {}
    }
    Ok(surfaces)
}

/// Every face's surface as its STEP file holds it, which is where it can be sampled.
pub(super) fn written_surfaces(body: &NumericalBody, dec: &mut Decider) -> Result<cover::Surfaces<'static>, Refusal> {
    let mut surfaces = cover::Surfaces::new();
    let step = catallax_step::numerical::build(body, &Default::default(), dec)?;
    let source = ParsedStep::read(step.bytes(), dec)
        .map_err(|_| Refusal::new("approximate.surfaces", "the written body could not be read back"))?;
    let keys: BTreeMap<String, &str> =
        body.definition().faces.iter().map(|face| (step_string(&face.key), face.key.as_str())).collect();
    let millimetre = Rational::from_ratio(1, 1).expect("one");
    for (entity, label) in entity_labels(step.bytes(), &["ADVANCED_FACE"]) {
        let Some(key) = keys.get(&label) else { continue };
        let Some(entity) = entity.strip_prefix('#').and_then(|name| name.parse().ok()) else { continue };
        if let Ok(Source::Face { surface: Some(surface), same_sense: Some(sense), .. }) = source.topology(entity, dec) {
            let surface =
                NativeSurface::from_source(&source, surface, &millimetre, AngleUnit::Radians, dec).map_err(error)?;
            let along = sense != surface.faces_back();
            let surface = cover::Surface::new(cover::Source::Read(Box::new(surface)), along);
            surfaces.insert((*key).to_owned(), surface);
        }
    }
    Ok(surfaces)
}

/// Every face's surface of a checked model, as its STEP file holds it, by `key`. The writer
/// keeps the body's face order, and gives each further piece of a face a copy of its surface. So
/// the faces that follow each other on one surface are a group in the model and in the file.
/// Where the groups differ there is no telling whose each piece is, and there are no surfaces.
pub(crate) fn model_surfaces(
    model: &catallax_topology::Model,
    body: catallax_topology::BodyId,
    key: impl Fn(catallax_topology::FaceId) -> String,
    dec: &mut Decider,
) -> Result<cover::Surfaces<'static>, Refusal> {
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
    let mut surfaces = cover::Surfaces::new();
    for (face, place) in faces.into_iter().zip(places) {
        let (surface, sense) = written[place];
        let surface =
            NativeSurface::from_source(&source, surface, &millimetre, AngleUnit::Radians, dec).map_err(error)?;
        let along = sense != surface.faces_back();
        surfaces.insert(key(face), cover::Surface::new(cover::Source::Read(Box::new(surface)), along));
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
        Some(catallax_import::Curve::BSpline(spline)) => {
            let point = |p: &[Rational; 3]| Vec3::from(p.each_ref().map(Rational::to_f64_nearest));
            written::in_line(&spline.geometry.controls().iter().map(point).collect::<Vec<_>>())
        }
        Some(catallax_import::Curve::Retained(kept)) => {
            written::straight(kept.source(), kept.entity(), &mut Decider::default())
        }
        _ => false,
    }
}

/// Whether the edge of a numerical body is straight.
pub(super) fn straight_edge(body: &NumericalBody, key: &str) -> bool {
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

/// The mass of a healed body whose model Catallax can measure within `work`, and whether all of
/// that was there to spend. The model is not proof of the file's own shape, so the numbers stay an
/// estimate, with no error to state.
pub(super) fn healed_mass(opened: &Opened, work: u64) -> (Option<MassProperties>, bool) {
    let Some((model, body)) = opened.healed() else { return (None, true) };
    let accuracy = catallax_measure::Accuracy::default();
    let (mass, share) = crate::request::within_share(work, || {
        let mut dec = Decider::default();
        let measured = catallax_measure::mass_properties(model, body, &accuracy, &mut dec).ok()?;
        convert::mass(&measured.value)
    });
    let mass = mass.flatten().map(|mass| {
        let volume = Amount::new(mass.volume.without_mark(), Some(MassEstimate::default()));
        MassProperties { volume, ..mass }
    });
    let tried = mass.is_some() || share == work;
    (mass, tried)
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
        kind: BodyKind::Solid,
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

/// The number in `#17`.
fn entity_number(key: &str) -> u64 {
    key.trim_start_matches('#').parse().unwrap_or(u64::MAX)
}

/// The faces of the exact checkpoint `written` of an opened body, by their numbers there, to
/// their numbers in the file the user imported. The writer keeps the body's face order. When
/// it writes a face in several pieces, which piece is whose is not known, so each keeps its
/// number there, marked with the checkpoint's hash. It is then never taken for a number in
/// the user's file, or for one in a checkpoint written otherwise.
pub(crate) fn faces_from_checkpoint(opened: &OpenedStep, index: usize, written: &[u8]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(written);
    let mut there: Vec<&str> = statements(&text)
        .filter_map(|statement| statement.split_once('='))
        .filter(|(_, definition)| definition.trim_start().starts_with("ADVANCED_FACE("))
        .map(|(entity, _)| entity.trim())
        .collect();
    there.sort_by_key(|key| entity_number(key));
    let here = listed_faces(opened, index);
    if there.len() != here.len() {
        let checkpoint = catallax_import::sha256_hex(written);
        return there.into_iter().map(|key| (key.to_owned(), format!("{key}/written/{checkpoint}"))).collect();
    }
    there.into_iter().map(str::to_owned).zip(here).collect()
}

/// An opened body's faces in the order a part saved with `numbering` gave them. Such a part
/// kept only a face's place in that order, which is the file's own whatever read it.
/// `checkpoint` maps the numbers a listed face had in the body's exact checkpoint.
pub(crate) fn earlier_faces(
    opened: &OpenedStep,
    index: usize,
    numbering: EarlierNumbering,
    checkpoint: Option<&BTreeMap<String, String>>,
) -> Vec<EarlierFace> {
    let listed = listed_faces(opened, index).into_iter();
    match (numbering, checkpoint) {
        (EarlierNumbering::Listed, Some(faces)) => {
            let mut faces: Vec<_> = faces.iter().collect();
            faces.sort_by_key(|(there, _)| entity_number(there));
            faces
                .into_iter()
                .map(|(there, here)| EarlierFace { key: Some(there.clone()), source: here.clone() })
                .collect()
        }
        (EarlierNumbering::Listed, None) => listed.map(|source| EarlierFace { key: None, source }).collect(),
        (EarlierNumbering::Text, _) => {
            // Bodies read into one model counted their faces on from one another.
            let first = match opened.body(index) {
                Some(BodyView::Certified { model, body }) => {
                    model.faces_of_body(body).iter().map(|face| face.index()).min().unwrap_or(0) as usize
                }
                _ => 0,
            };
            by_text(first, listed)
        }
    }
}

/// Faces listed from place `first` on, in the order of their places written as text.
fn by_text(first: usize, listed: impl Iterator<Item = String>) -> Vec<EarlierFace> {
    let mut faces: Vec<(String, String)> =
        listed.enumerate().map(|(place, source)| (format!("checked:{}", first + place), source)).collect();
    faces.sort();
    faces.into_iter().map(|(key, source)| EarlierFace { key: Some(key), source }).collect()
}

/// The largest tolerance of an opened body, in millimetres.
pub(crate) fn imported_tolerance(opened: &OpenedStep, index: usize) -> f64 {
    let largest = match opened.body(index) {
        Some(BodyView::Tolerant { import, body }) => {
            import.bodies()[body].definition().maximum_tolerance_mm().to_f64_nearest()
        }
        Some(BodyView::Numerical(body)) => body.tolerances().largest_mm().to_f64_nearest(),
        // A healed body is exact in itself, and as far from the file as healing moved it.
        _ => opened.bodies()[index]
            .healing()
            .and_then(|healed| healed.bodies().first())
            .map_or(0.0, |body| body.maximum_tolerance_mm().to_f64_nearest()),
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
        let curve = match model.geom().curve(edge.curve).kind() {
            catallax_shapes::CurveKind::Line => CurveKind::Line,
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
            Some(BodyView::Numerical(body)) => catallax_step::numerical::build(
                body,
                &catallax_step::numerical::NumericalStepOptions {
                    product_name: options.product_name.clone(),
                    ..Default::default()
                },
                dec,
            )?
            .bytes()
            .to_vec(),
            _ => return Err(Refusal::new("import.not-solid", "the selected body has no admitted solid geometry")),
        };
        Ok(bytes)
    })
    .map_err(|error| crate::query_error("export_step", error))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| KernelError::InvalidInput("The imported solid could not be written as STEP.".into()))?;
    let mut counts = [0; 3];
    for statement in super::statements(&text) {
        let Some((_, definition)) = statement.split_once('=') else { continue };
        for (index, kind) in ["ADVANCED_FACE(", "EDGE_CURVE(", "VERTEX_POINT("].iter().enumerate() {
            if definition.trim_start().starts_with(kind) {
                counts[index] += 1;
            }
        }
    }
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

pub(super) fn error(error: catallax_import::tolerant::Error) -> Refusal {
    match error {
        catallax_import::tolerant::Error::Numerical(error) => error,
        catallax_import::tolerant::Error::Source(_) => {
            Refusal::new("import.tolerant-export", "the admitted source body could not be written")
        }
    }
}
