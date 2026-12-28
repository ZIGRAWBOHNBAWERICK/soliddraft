//! MCP evidence is captured after execution, including proposals rejected on scratch parts.
//!
//! Writing it is not part of what a user waits for, so a command replies first. Its kernel
//! calls and work are set aside then, and the files are written after the click: on
//! `scenario_evidence`, before any other request except the timed `scenario_display`, or
//! when the session ends. The queries the evidence itself makes go to `evidence.kernel.json`.

use std::collections::BTreeSet;
use std::{path::PathBuf, sync::Arc};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_assistant::{Caller, ToolHost, ToolOutput, ToolSpec};
use soliddraft_kernel_api::counting::{Counting, Work};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::{
    Document, EndCondition, FaceRef, FeatureKind, FeatureStatus, PlaneRef, PullRef, ReferenceSlot, SketchPlane,
    feature_of_tag,
};

pub(crate) struct Evidence<'a> {
    host: AppTools<'a>,
    kernel: Option<Arc<CatallaxKernel>>,
    /// The kernel calls each command makes, counted outside the application.
    work: Option<Arc<Counting>>,
    directory: Option<PathBuf>,
    sequence: usize,
    max_work: u64,
    failed: bool,
    renderer: Option<crate::screenshot::Renderer>,
    /// The last command, whose evidence is not written yet.
    pending: Option<Pending>,
}

/// What a command's evidence needs from the moment it replied.
struct Pending {
    name: String,
    input: Value,
    output: ToolOutput,
    work: Vec<Work>,
    background_work: Vec<Work>,
    bodies_placed: usize,
    /// The command's kernel calls, without the evidence's own queries.
    diagnostics: Value,
}

impl<'a> Evidence<'a> {
    pub(crate) fn new(
        host: AppTools<'a>,
        kernel: Option<Arc<CatallaxKernel>>,
        work: Option<Arc<Counting>>,
        directory: Option<PathBuf>,
        max_work: u64,
    ) -> Result<Self, String> {
        if let Some(dir) = &directory {
            std::fs::create_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // Opening a part is not a command's work.
        if let Some(w) = &work {
            w.take();
            w.take_routes();
        }
        Ok(Self { host, kernel, work, directory, sequence: 0, max_work, failed: false, renderer: None, pending: None })
    }

    /// Sets the command's kernel calls and work aside and opens its evidence directory,
    /// so the display capture of the same request can write there.
    fn command_done(
        &mut self,
        name: &str,
        input: &Value,
        output: &ToolOutput,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (Some(root), Some(kernel)) = (&self.directory, &self.kernel) else { return Ok(()) };
        let (work, background_work) = self
            .work
            .as_ref()
            .map(|w| {
                w.take_routes();
                w.take_scoped()
            })
            .unwrap_or_default();
        self.sequence += 1;
        std::fs::create_dir(root.join(format!("{:04}", self.sequence)))?;
        let diagnostics = kernel.take_diagnostics()?;
        self.pending = Some(Pending {
            name: name.to_owned(),
            input: input.clone(),
            output: output.clone(),
            work,
            background_work,
            bodies_placed: 0,
            diagnostics,
        });
        Ok(())
    }

    /// Writes the last command's evidence, if it is not written yet.
    fn write_pending(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let Some(pending) = self.pending.take() else { return Ok(()) };
        let result = self.snapshot(pending);
        // Writing the evidence is not the next command's work.
        if let Some(w) = &self.work {
            w.take();
            w.take_routes();
        }
        result
    }

    fn snapshot(&mut self, pending: Pending) -> Result<(), Box<dyn std::error::Error>> {
        let (Some(root), Some(kernel)) = (&self.directory, &self.kernel) else { return Ok(()) };
        let Pending { name, input, output, work, background_work, bodies_placed, diagnostics: command } = pending;
        let dir = root.join(format!("{:04}", self.sequence));
        let summary = self.host.summary();
        let doc = &self.host.state.doc;
        std::fs::write(dir.join("part.json"), doc.model().part_json())?;
        let (_, bytes) = doc.model().snapshot().encode()?;
        soliddraft_document::save_atomic(&dir.join("part.dwprt"), &bytes)?;
        if let Some(body) = doc.display_body() {
            write_json(dir.join("recipe.json"), &kernel.body_recipe(body)?)?;
        }
        let references = references(doc.model());
        // The evidence's own queries ran after the click, so they are not the command's.
        write_json(dir.join("evidence.kernel.json"), &kernel.take_diagnostics()?)?;
        let mut diagnostics = command;
        if let Some(questions) = diagnostics["questions"].as_array_mut() {
            for (i, question) in questions.iter_mut().enumerate() {
                question["max_work"] = json!(self.max_work);
                write_json(dir.join(format!("question-{i:04}.json")), question)?;
            }
        }
        write_json(dir.join("kernel.json"), &diagnostics)?;
        write_json(
            dir.join("command.json"),
            &json!({
                "tool":name,"arguments":input,"is_error":output.is_error,"output":output.content,
                "backend":doc.kernel().backend(),"summary":summary,"references":references,
                "request":self.sequence,"revision":doc.revision(),
                "rebuild":rebuild_report(doc.model(), &work, &background_work, bodies_placed),
            }),
        )?;
        Ok(())
    }

    fn scenario_capture(&mut self, prepare: bool) -> Result<Value, Box<dyn std::error::Error>> {
        let root = self.directory.as_ref().ok_or("scenario capture requires --bundle")?;
        if prepare {
            self.renderer = Some(pollster::block_on(crate::screenshot::Renderer::new())?);
            return Ok(json!({"prepared":true}));
        }
        let dir = root.join(format!("{:04}", self.sequence));
        let doc = &self.host.state.doc;
        if doc.display_body().is_none() {
            // Nothing to show: the click ended at the command's reply.
            return Ok(json!({"solid":false,"request":self.sequence,"revision":doc.revision()}));
        }
        let bodies_placed = self
            .renderer
            .as_mut()
            .ok_or("call scenario_prepare before capture")?
            .capture(doc, &dir.join("viewport.png"))?;
        if let Some(pending) = &mut self.pending {
            pending.bodies_placed += bodies_placed;
        }
        // The viewport and drawing views show preview meshes, which claim no bounds.
        // The request and revision let the runner tell this capture from an older one.
        let result = json!({
            "backend":doc.kernel().backend(),"method":"viewport","mesh":"unproved preview","live_document":true,
            "request":self.sequence,"revision":doc.revision(),"selectable":selectable(doc),
            "bodies_placed":bodies_placed,
        });
        write_json(dir.join("display.json"), &result)?;
        // How this machine delivered the display stays out of display.json and the answer:
        // it depends on the adapter, not the document, and paired runs compare answers.
        // Only a capture whose renderer installed the GPU preview has this record.
        if soliddraft_app::viewport::gpu_preview::active().is_some() {
            let mut delivery = soliddraft_app::viewport::gpu_preview::counts();
            delivery["request"] = json!(self.sequence);
            delivery["revision"] = json!(doc.revision());
            delivery["adapter"] = self.renderer.as_ref().map_or(Value::Null, |r| r.adapter.clone());
            write_json(dir.join("display.gpu.json"), &delivery)?;
        }
        Ok(result)
    }

    fn scenario_view(&self) -> Result<Value, Box<dyn std::error::Error>> {
        let root = self.directory.as_ref().ok_or("scenario view requires --bundle")?;
        let dir = root.join(format!("{:04}", self.sequence));
        let doc = &self.host.state.doc;
        if doc.model().active_field().is_some() {
            return Err("a lattice or gyroid part has no drawing view".into());
        }
        let body = doc.display_body().ok_or("part has no displayed solid")?;
        // The live hidden-line view stands for a drawing view on screen, so it reads the preview.
        let spec = soliddraft_kernel_api::drawing::ViewSpec {
            preview: true,
            ..soliddraft_kernel_api::drawing::ViewSpec::standard(
                soliddraft_kernel_api::drawing::StandardView::Isometric,
            )
        };
        let curves = doc.kernel().view_curves(body, &spec)?;
        let frame = spec.frame().ok_or("invalid scenario view frame")?;
        std::fs::write(dir.join("view.svg"), crate::view::svg(&curves, &[], &frame).0)?;
        let result = json!({
            "backend":doc.kernel().backend(),"method":"mesh","mesh":"unproved preview","live_document":true,
            "request":self.sequence,"revision":doc.revision(),
        });
        write_json(dir.join("view.json"), &result)?;
        Ok(result)
    }

    fn scenario_measure(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let root = self.directory.as_ref().ok_or("scenario measurement requires --bundle")?;
        let dir = root.join(format!("{:04}", self.sequence));
        let doc = &self.host.state.doc;
        let (mass, work) =
            soliddraft_kernel_catallax::with_request_allowance(soliddraft_app::measure::MASS_WORK_LIMIT, || {
                doc.display_body().map(|body| doc.kernel().mass_properties(body)).transpose()
            });
        if work.exhausted {
            return Err(
                format!("mass_properties: numbers.operation-budget: {} work units exhausted", work.limit).into()
            );
        }
        let mass = mass?;
        let mut result = json!({
            "backend":doc.kernel().backend(), "live_document":true,
            "request":self.sequence, "revision":doc.revision(),
            "volume_mm3":mass.map(|m| m.volume.without_mark()),
            "area_mm2":mass.map(|m| m.area),
            "centre_of_mass":mass.map(|m| [m.centroid.x,m.centroid.y,m.centroid.z]),
            "inertia":mass.and_then(|m| m.inertia),
        });
        if let Some(estimate) = mass.and_then(|m| m.estimate()) {
            result["estimate"] = json!(estimate);
        }
        write_json(dir.join("measurement.json"), &result)?;
        Ok(result)
    }
}

/// Whether the displayed body has a face a click can pick. This runs inside the timed
/// display capture, so it stops at the first pick id instead of counting faces.
fn selectable(doc: &soliddraft_app::document::Document) -> bool {
    doc.display_body().and_then(|body| doc.meshes.get(&body)).is_some_and(|mesh| pickable(&mesh.face_picks))
}

/// Pick id 0 means no face; any other id is a face a click can select.
fn pickable(face_picks: &[u32]) -> bool {
    face_picks.iter().any(|pick| *pick != 0)
}

/// What a command rebuilt: the features whose kernel operations ran, in tree order
/// (with the ids of features of scratch parts, such as a rejected proposal's, after
/// them), foreground mesh requests, background refinement requests and GPU uploads.
fn rebuild_report(doc: &Document, work: &[Work], background: &[Work], bodies_placed: usize) -> Value {
    let mut ids = BTreeSet::new();
    let mut operations = 0;
    let mut meshes = 0;
    for w in work {
        match w {
            Work::Operation(tag) => {
                operations += 1;
                ids.extend(feature_of_tag(tag));
            }
            Work::Mesh(_) => meshes += 1,
        }
    }
    let mut features: Vec<String> =
        doc.features().iter().filter(|f| ids.remove(&f.id)).map(|f| f.name.clone()).collect();
    features.extend(ids.into_iter().map(|id| id.to_string()));
    let background_meshes = background.iter().filter(|w| matches!(w, Work::Mesh(_))).count();
    json!({"features_recomputed":features,"operations":operations,"meshes_rebuilt":meshes,
        "background_meshes_rebuilt":background_meshes,"bodies_placed":bodies_placed})
}

/// Reference evidence is collected only for an explicitly requested command bundle,
/// after the edit. Survival assertions live in the scenario runner, not in rebuild.
fn references(doc: &soliddraft_model::Document) -> Value {
    fn origin(r: &FaceRef) -> String {
        format!("{} {} #{}", r.feature, r.generator, r.ordinal + 1)
    }
    fn plane(p: &PlaneRef) -> Option<(ReferenceSlot, String, Vec<&FaceRef>)> {
        match p {
            PlaneRef::Face { face } => Some((ReferenceSlot::Plane, origin(face), vec![face])),
            PlaneRef::Feature { feature } => Some((ReferenceSlot::Plane, format!("plane:{feature}"), Vec::new())),
            PlaneRef::Datum { .. } => None,
        }
    }
    let mut out = Vec::new();
    for f in doc.features() {
        let refs: Vec<(ReferenceSlot, String, Vec<&FaceRef>)> = match &f.kind {
            FeatureKind::Rib(soliddraft_model::plastic::RibFeature { parting, start, .. })
            | FeatureKind::Boss(soliddraft_model::plastic::BossFeature { parting, start, .. })
            | FeatureKind::Snap(soliddraft_model::plastic::SnapFeature { parting, start, .. }) => {
                let face = start.face().map(|face| (ReferenceSlot::Start, origin(face), vec![face]));
                let plane = (ReferenceSlot::Plane, format!("plane:{parting}"), Vec::new());
                std::iter::once(plane).chain(face).collect()
            }
            FeatureKind::Lip(lip) => vec![
                (ReferenceSlot::Plane, format!("plane:{}", lip.parting), Vec::new()),
                (ReferenceSlot::Start, origin(&lip.face), vec![&lip.face]),
            ],
            FeatureKind::ReferencePlane(p)
            | FeatureKind::Parting(soliddraft_model::plastic::PartingFeature { plane: p, .. }) => match p {
                SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => {
                    vec![(ReferenceSlot::Plane, origin(face), vec![face])]
                }
                SketchPlane::Datum { datum, .. } => {
                    vec![(ReferenceSlot::Plane, format!("datum:{datum:?}"), Vec::new())]
                }
                SketchPlane::Feature { feature, .. } => {
                    vec![(ReferenceSlot::Plane, format!("plane:{feature}"), Vec::new())]
                }
                SketchPlane::Context { context, .. } => {
                    vec![(ReferenceSlot::Plane, format!("context:{}", context.label()), Vec::new())]
                }
            },
            FeatureKind::Sketch(s) => match &s.plane {
                SketchPlane::Feature { feature, .. } => {
                    vec![(ReferenceSlot::SketchPlane, format!("plane:{feature}"), Vec::new())]
                }
                SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => {
                    vec![(ReferenceSlot::SketchPlane, origin(face), vec![face])]
                }
                SketchPlane::Datum { datum, .. } => {
                    vec![(ReferenceSlot::SketchPlane, format!("datum:{datum:?}"), Vec::new())]
                }
                SketchPlane::Context { context, .. } => {
                    vec![(ReferenceSlot::SketchPlane, format!("context:{}", context.label()), Vec::new())]
                }
            },
            FeatureKind::Fillet(b) | FeatureKind::Chamfer(b) => b
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let text = format!("{} | {}", origin(&e.faces[0]), origin(&e.faces[1]));
                    (ReferenceSlot::Edge { index: i as u32 }, text, e.faces.iter().collect())
                })
                .collect(),
            FeatureKind::Extrude(e) => match &e.end {
                EndCondition::UpToFace { face } => vec![(ReferenceSlot::Limit, origin(face), vec![face])],
                _ => Vec::new(),
            },
            FeatureKind::Loft(l) => l
                .profiles
                .iter()
                .enumerate()
                .filter_map(|(i, p)| match p {
                    soliddraft_model::LoftProfile::Face { face } => {
                        Some((ReferenceSlot::Face { index: i as u32 }, origin(face), vec![face]))
                    }
                    _ => None,
                })
                .collect(),
            FeatureKind::Hole(h) => vec![(ReferenceSlot::Plane, origin(&h.face), vec![&h.face])],
            FeatureKind::Mirror(m) => plane(&m.plane).into_iter().collect(),
            FeatureKind::Slot(s) => plane(&s.plane).into_iter().collect(),
            FeatureKind::EdgeFlange(e) => vec![(
                ReferenceSlot::Edge { index: 0 },
                format!("{} | {}", origin(&e.edge.faces[0]), origin(&e.edge.faces[1])),
                e.edge.faces.iter().collect(),
            )],
            FeatureKind::Thread(t) => vec![(
                ReferenceSlot::Edge { index: 0 },
                format!("{} | {}", origin(&t.edge.faces[0]), origin(&t.edge.faces[1])),
                t.edge.faces.iter().collect(),
            )],
            FeatureKind::Thicken(t) => t
                .faces
                .iter()
                .enumerate()
                .map(|(i, face)| (ReferenceSlot::Face { index: i as u32 }, origin(face), vec![face]))
                .collect(),
            FeatureKind::Wrap(w) => {
                w.face.iter().map(|face| (ReferenceSlot::Face { index: 0 }, origin(face), vec![face])).collect()
            }
            FeatureKind::Shell(s) => s
                .open_faces
                .picked()
                .iter()
                .enumerate()
                .map(|(i, face)| (ReferenceSlot::Face { index: i as u32 }, origin(face), vec![face]))
                .collect(),
            FeatureKind::Draft(d) => d
                .faces
                .iter()
                .enumerate()
                .map(|(i, face)| (ReferenceSlot::Face { index: i as u32 }, origin(face), vec![face]))
                .chain(plane(&d.neutral))
                .chain(d.pull.as_ref().and_then(|pull| match pull {
                    PullRef::Face { face } => Some((ReferenceSlot::Pull, origin(face), vec![face])),
                    PullRef::Edge { edge } => Some((
                        ReferenceSlot::Pull,
                        format!("{} | {}", origin(&edge.faces[0]), origin(&edge.faces[1])),
                        edge.faces.iter().collect(),
                    )),
                    PullRef::Axis { .. } => None,
                }))
                .collect(),
            FeatureKind::DirectFace(d) => d
                .face
                .iter()
                .chain(match &d.edit {
                    soliddraft_model::DirectFaceOperation::Replace { support, .. } => support.as_ref(),
                    _ => None,
                })
                .enumerate()
                .map(|(i, face)| (ReferenceSlot::Face { index: i as u32 }, origin(face), vec![face]))
                .collect(),
            FeatureKind::Combine { .. }
            | FeatureKind::Offset(_)
            | FeatureKind::Shape(_)
            | FeatureKind::Pattern(_)
            | FeatureKind::Revolve(_)
            | FeatureKind::Sweep(_)
            | FeatureKind::Scan(_)
            | FeatureKind::ImportStep(_)
            | FeatureKind::Lattice(_)
            | FeatureKind::Gyroid(_)
            | FeatureKind::Form(_)
            | FeatureKind::BaseFlange(_) => Vec::new(),
        };
        if refs.is_empty() {
            continue;
        }
        let status = doc.status(f.id);
        let topology = doc.body_before(f.id).and_then(|b| doc.kernel().topology(b).ok());
        for (slot, text, faces) in refs {
            let repair = match status {
                Some(FeatureStatus::RepairNeeded(items)) => items.iter().find(|r| r.slot == slot),
                _ => None,
            };
            // A sketch on another component's face keeps why its last update could not
            // follow the face; the plane it builds on is then the last one read.
            let broken = match slot {
                ReferenceSlot::SketchPlane | ReferenceSlot::Plane => soliddraft_model::context::of_feature(&f.kind)
                    .and_then(|c| {
                        c.broken.as_ref().map(|why| format!("in-context reference to {} broken: {why}", c.label()))
                    }),
                _ => None,
            };
            let built =
                matches!(status, Some(FeatureStatus::Ok | FeatureStatus::RepairNeeded(_) | FeatureStatus::Failed(_)));
            let origins: Vec<_> = faces
                .iter()
                .map(|r| doc.generated_faces(r.feature).iter().find(|n| r.names(n)).map(|n| &n.origin))
                .collect();
            let carriers: Vec<Vec<_>> = origins
                .iter()
                .map(|origin| {
                    topology
                        .as_ref()
                        .map(|t| t.faces.iter().filter(|f| origin.is_some_and(|o| f.origins.contains(o))).collect())
                        .unwrap_or_default()
                })
                .collect();
            let matches_origin = if !matches!(status, Some(FeatureStatus::Ok)) {
                None
            } else {
                Some(match &f.kind {
                    FeatureKind::Sketch(s) => doc.built_sketch(f.id).is_some_and(|built| match &s.plane {
                        SketchPlane::Feature { feature, offset } => doc
                            .reference_plane(*feature)
                            .is_some_and(|p| built.plane == p.with_origin(p.origin + p.normal * *offset)),
                        SketchPlane::Datum { datum, offset } => {
                            let p = datum.plane();
                            built.plane == p.with_origin(p.origin + p.normal * *offset)
                        }
                        SketchPlane::Context { context, offset } => {
                            context.plane().is_ok_and(|p| built.plane == p.with_origin(p.origin + p.normal * *offset))
                        }
                        SketchPlane::Face { .. } | SketchPlane::FaceOffset { .. } => carriers.iter().all(|set| {
                            !set.is_empty()
                                && set.iter().all(|f| {
                                    f.normal == Some(built.plane.normal)
                                        && ((built.plane.origin - f.centroid).dot(built.plane.normal)
                                            - s.plane.offset())
                                        .abs()
                                            <= 1e-6
                                })
                        }),
                    }),
                    FeatureKind::ReferencePlane(source)
                    | FeatureKind::Parting(soliddraft_model::plastic::PartingFeature { plane: source, .. }) => {
                        // A parting plane turns about its origin on the plane it is taken from.
                        let turned = |p: soliddraft_kernel_api::Plane| match &f.kind {
                            FeatureKind::Parting(parting) => parting.tilted(p),
                            _ => p,
                        };
                        let tilts =
                            matches!(&f.kind, FeatureKind::Parting(p) if (p.tilt_x_deg, p.tilt_y_deg) != (0.0, 0.0));
                        doc.reference_plane(f.id).is_some_and(|plane| match source {
                            SketchPlane::Datum { datum, offset } => {
                                let p = datum.plane();
                                plane == turned(p.with_origin(p.origin + p.normal * *offset))
                            }
                            SketchPlane::Feature { feature, offset } => doc
                                .reference_plane(*feature)
                                .is_some_and(|p| plane == turned(p.with_origin(p.origin + p.normal * *offset))),
                            SketchPlane::Context { context, offset } => context
                                .plane()
                                .is_ok_and(|p| plane == turned(p.with_origin(p.origin + p.normal * *offset))),
                            SketchPlane::Face { .. } | SketchPlane::FaceOffset { .. } => carriers.iter().all(|set| {
                                !set.is_empty()
                                    && set.iter().all(|face| {
                                        face.normal.is_some_and(|normal| {
                                            let off = (plane.origin - face.centroid).dot(normal);
                                            (tilts || normal == plane.normal) && (off - source.offset()).abs() <= 1e-6
                                        })
                                    })
                            }),
                        })
                    }
                    _ => carriers.iter().all(|set| !set.is_empty()),
                })
            };
            out.push(json!({
                "feature_id": f.id.to_string(),
                "feature": f.name,
                "slot": slot.to_string(),
                "origin": text,
                "of": faces.iter().map(|r| doc.feature(r.feature).map(|g| g.name.clone())).collect::<Vec<_>>(),
                "resolved": built.then_some(repair.is_none() && broken.is_none()),
                "kernel_origins": origins,
                "carrier_counts": carriers.iter().map(Vec::len).collect::<Vec<_>>(),
                "carrier_origin_counts": carriers.iter().map(|set| set.iter().map(|f| f.origins.len()).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "matches_origin": matches_origin,
                "repair": repair.map(|r| r.message.clone()).or(broken),
            }));
        }
    }
    Value::Array(out)
}

fn write_json(path: PathBuf, value: &Value) -> Result<(), std::io::Error> {
    std::fs::write(path, serde_json::to_vec_pretty(value)?)
}

impl ToolHost for Evidence<'_> {
    fn tools(&self) -> Vec<ToolSpec> {
        let mut tools = self.host.tools();
        if self.directory.is_some() {
            for (name, description) in [
                ("scenario_prepare", "Prepare the retained offscreen renderer before scenario timing."),
                ("scenario_display", "Capture the live document's viewport without reopening a file."),
                ("scenario_view", "Compute the live body's hidden-line SVG, separately from the click's viewport."),
                ("scenario_measure", "Explicitly measure the live body after the timed edit and display."),
                ("scenario_evidence", "Write the last command's evidence, after its click is timed."),
            ] {
                tools.push(ToolSpec {
                    name: name.into(),
                    description: description.into(),
                    input_schema: json!({"type":"object","properties":{},"required":[],"additionalProperties":false}),
                });
            }
        }
        tools
    }

    fn call(&mut self, name: &str, input: Value, caller: &Caller) -> ToolOutput {
        if self.failed {
            return ToolOutput::error("bundle write failed; start a new run");
        }
        // The timed display capture comes before the evidence; every other request after it.
        if name != "scenario_display"
            && let Err(error) = self.write_pending()
        {
            self.failed = true;
            return ToolOutput::error(format!("bundle write failed: {error}"));
        }
        if self.directory.is_some() && name == "scenario_evidence" {
            return ToolOutput::json(&json!({"request":self.sequence,"written":true}));
        }
        if self.directory.is_some()
            && matches!(name, "scenario_prepare" | "scenario_display" | "scenario_view" | "scenario_measure")
        {
            let capture = (|| {
                let result = match name {
                    "scenario_measure" => self.scenario_measure(),
                    "scenario_view" => self.scenario_view(),
                    _ => self.scenario_capture(name == "scenario_prepare"),
                };
                let shown = result.as_ref().is_ok_and(|r| r.get("solid") != Some(&json!(false)));
                if name != "scenario_prepare" && shown {
                    let root = self.directory.as_ref().ok_or("scenario capture requires --bundle")?;
                    let dir = root.join(format!("{:04}", self.sequence));
                    let stem = match name {
                        "scenario_measure" => "measurement",
                        "scenario_view" => "view",
                        _ => "display",
                    };
                    let diagnostics = self.kernel.as_ref().ok_or("capture kernel missing")?.take_diagnostics()?;
                    write_json(dir.join(format!("{stem}.kernel.json")), &diagnostics)?;
                }
                result
            })();
            // Evidence rendering is not the next command's rebuild work.
            if let Some(work) = &self.work {
                work.take();
                work.take_routes();
            }
            return match capture {
                Ok(result) => ToolOutput::json(&result),
                Err(error) => ToolOutput::error(format!("scenario capture failed: {error}")),
            };
        }
        let result = self.host.call(name, input.clone(), caller);
        if let Err(error) = self.command_done(name, &input, &result) {
            self.failed = true;
            return ToolOutput::error(format!("bundle write failed after {name}: {error}"));
        }
        result
    }
}

impl Drop for Evidence<'_> {
    /// A client that stops without asking still gets the last command's evidence.
    fn drop(&mut self) {
        if let Err(error) = self.write_pending() {
            eprintln!("mcp: bundle write failed: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppTools, Arc, Caller, CatallaxKernel, Counting, Evidence, ToolHost, Work, json, pickable};
    use soliddraft_app::state::AppState;
    use soliddraft_kernel_catallax::APP_REQUEST_WORK;

    #[test]
    fn mcp_bundle_drains_mesh_routes_at_each_request() {
        let dir =
            std::env::temp_dir().join(format!("soliddraft-mesh-routes-{}", soliddraft_document::DocumentId::new()));
        let kernel = Arc::new(CatallaxKernel::with_diagnostics(APP_REQUEST_WORK));
        let counting = Arc::new(Counting::new(kernel.clone()));
        let doc = soliddraft_app::document::Document::new("Mesh route evidence", counting.clone());
        let mut state = AppState::new(doc);
        let mut bundle = Evidence::new(
            AppTools { state: &mut state },
            Some(kernel),
            Some(counting.clone()),
            Some(dir.clone()),
            APP_REQUEST_WORK,
        )
        .unwrap();
        let caller = Caller::Mcp { client: "mesh-route-evidence".into() };
        let sketch = bundle.call(
            "sketch",
            json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,0,0],"width":20,"height":20}]}),
            &caller,
        );
        assert!(!sketch.is_error, "{}", sketch.content);
        let commands = [
            ("extrude", json!({"sketch":"Sketch1","depth":10,"flip":false})),
            ("edit_extrude", json!({"feature":"Boss-Extrude1","depth":11,"flip":false})),
            ("edit_extrude", json!({"feature":"Boss-Extrude1","depth":12,"flip":false})),
        ];
        for (tool, input) in commands {
            let built = bundle.call(tool, input, &caller);
            assert!(!built.is_error, "{tool}: {}", built.content);
            let pending = bundle.pending.as_ref().unwrap();
            assert!(pending.work.iter().any(|w| matches!(w, Work::Mesh(_))), "the command requested a mesh");
            // The command's own mesh requests run on this thread. A display refinement on a
            // background thread can land at any moment; the next boundary drains it.
            let routes = counting.take_routes_here();
            assert!(routes.is_empty(), "the evidence host retained command mesh routes after {tool}: {routes:?}");
            let view = bundle.call("scenario_view", json!({}), &caller);
            assert!(!view.is_error, "{}", view.content);
            let routes = counting.take_routes_here();
            assert!(routes.is_empty(), "the evidence host retained view mesh routes after {tool}: {routes:?}");
        }
        drop(bundle);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_in_context_reference_is_reported_unresolved_with_its_reason() {
        use soliddraft_kernel_api::{Plane, Vec3};
        use soliddraft_model::sketch::{EntityKind, P2, Sketch, solve::solve};
        use soliddraft_model::{Command, ContextFace, FeatureKind, SketchFeature, SketchPlane};
        let mut doc = soliddraft_model::Document::new("Plate", Arc::new(CatallaxKernel::new()));
        let plane = Plane { origin: Vec3::new(0.0, 0.0, -20.0), normal: Vec3::Z, x_dir: Vec3::X };
        let face = ContextFace::new(("asm", "Rig"), "2", ("1", "base<1>"), ("{}", "Extrude1 · End cap"), plane)
            .broken("base<1> is no longer in the assembly");
        let mut sketch = Sketch::new();
        sketch.add(EntityKind::Circle { center: P2::ZERO, radius: 5.0 }, false);
        solve(&mut sketch, None, true);
        let kind =
            FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Context { context: face, offset: 0.0 }, sketch });
        doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false }).unwrap();
        let rows = super::references(&doc);
        let row = &rows.as_array().unwrap()[0];
        assert_eq!(row["resolved"], json!(false), "{row}");
        assert!(row["repair"].as_str().is_some_and(|r| r.contains("no longer in the assembly")), "{row}");
    }

    #[test]
    fn a_mesh_is_selectable_only_if_some_vertex_belongs_to_a_face() {
        assert!(!pickable(&[]));
        assert!(!pickable(&[0, 0, 0]));
        assert!(pickable(&[0, 0, 7]));
        assert!(pickable(&[3]));
    }
}
