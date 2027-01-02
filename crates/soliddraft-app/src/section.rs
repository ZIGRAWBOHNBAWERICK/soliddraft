//! A display-only half-space cut. The GPU previews the plane; the kernel settles it.

use crate::document::{DisplayMesh, Document, Selection, preview_mesh};
use crate::windows::Place;
use soliddraft_kernel_api::{
    BodyId, BodyKind, BooleanOp, Extrude, FaceId, Kernel, OpTag, Plane, Point2, Profile, SurfaceKind, Vec3,
};
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SectionPlane {
    #[default]
    XY,
    YZ,
    ZX,
    Face(FaceId),
}

impl SectionPlane {
    fn resolve(self, doc: &Document) -> Option<Plane> {
        match self {
            Self::XY => Some(Plane::XY),
            Self::YZ => Some(Plane::YZ),
            Self::ZX => Some(Plane::ZX),
            Self::Face(face) => {
                doc.faces.iter().find(|f| f.id == face && f.surface == SurfaceKind::Plane)?;
                doc.face_plane(face)
            }
        }
    }
}

#[derive(Clone, PartialEq)]
struct Request {
    document: soliddraft_document::DocumentId,
    bodies: Vec<BodyId>,
    mesh_version: u64,
    plane: Plane,
    flip: bool,
}

/// A section's mesh, and whether its cap was cut from the display mesh because the
/// kernel had no exact cut for that plane, which the window then says.
#[derive(Clone)]
struct Cut {
    mesh: Arc<DisplayMesh>,
    display_only: bool,
}

type Answer = Result<Cut, String>;

/// What the window says over a cap cut from the display mesh.
const DISPLAY_ONLY_CAP: &str = "The exact cut could not be made at this plane, so the section shown is approximate.";

struct Pending {
    request: Request,
    answer: mpsc::Receiver<Answer>,
}

#[derive(Default)]
pub struct State {
    pub enabled: bool,
    pub plane: SectionPlane,
    pub offset: f64,
    pub flip: bool,
    pub(crate) gpu_preview: bool,
    dragging: bool,
    solid_meshes: Option<(soliddraft_document::DocumentId, u64, bool)>,
    cached: Option<(Request, Answer)>,
    pending: Option<Pending>,
}

impl State {
    pub fn toggle(&mut self, doc: &Document) {
        self.enabled = !self.enabled;
        if self.enabled {
            if let Some(Selection::Face(face)) = doc.selection
                && SectionPlane::Face(face).resolve(doc).is_some()
            {
                self.plane = SectionPlane::Face(face);
                self.offset = 0.0;
            } else if self.cached.is_none() {
                self.centre(doc);
            }
        } else {
            self.cached = None;
        }
    }

    fn centre(&mut self, doc: &Document) {
        if let Some(plane) = self.plane.resolve(doc)
            && let Some((lo, hi)) = doc.bounds()
        {
            let centre = (lo + hi) * 0.5;
            let centre = Vec3::new(centre.x as f64, centre.y as f64, centre.z as f64);
            self.offset = (centre - plane.origin).dot(plane.normal);
        }
    }

    fn plane_for(&self, doc: &Document) -> Option<Plane> {
        if !self.enabled
            || !self.offset.is_finite()
            || doc.meshes.is_empty()
            || !doc.proof_state().current_proved_display()
            || !crate::tree_visibility::body_shown(doc)
        {
            return None;
        }
        let plane = self.plane.resolve(doc)?;
        Some(plane.with_origin(plane.origin + plane.normal * self.offset))
    }

    pub(crate) fn gpu_plane(&mut self, doc: &Document) -> Option<Plane> {
        if !self.gpu_preview {
            return None;
        }
        let mut plane = self.plane_for(doc)?;
        let id = doc.model().id();
        let version = doc.mesh_version;
        if self.solid_meshes.is_none_or(|(d, v, _)| (d, v) != (id, version)) {
            let solid = doc.meshes.keys().all(|&body| doc.kernel().body_kind(body) == Ok(BodyKind::Solid));
            self.solid_meshes = Some((id, version, solid));
        }
        if !self.solid_meshes.is_some_and(|(_, _, solid)| solid) {
            return None;
        }
        if self.flip {
            plane.normal = plane.normal * -1.0;
        }
        Some(plane)
    }

    fn request(&self, doc: &Document) -> Option<Request> {
        let plane = self.plane_for(doc)?;
        let bodies: Vec<_> = doc
            .model()
            .live_bodies()
            .into_iter()
            .map(|(_, body)| body)
            .filter(|body| doc.meshes.contains_key(body))
            .collect();
        if bodies.is_empty() {
            return None;
        }
        Some(Request { document: doc.model().id(), bodies, mesh_version: doc.mesh_version, plane, flip: self.flip })
    }

    /// Takes a finished cut and starts the one the section now asks for: one in flight
    /// per window. On the stencil path, offsets are only submitted after release.
    ///
    /// Any caller gets its cuts through this alone. A window calls it before
    /// [`show`](Self::show), which takes a cut that finished in between, so the mesh
    /// and what the window says about it always appear in the same frame.
    pub fn refresh(&mut self, doc: &Document, ctx: &egui::Context) {
        if self.gpu_preview && self.dragging {
            return;
        }
        let wanted = self.request(doc);
        self.receive(wanted.as_ref(), ctx);
        if self.cached.as_ref().is_some_and(|(request, _)| Some(request) != wanted.as_ref()) {
            self.cached = None;
        }
        let Some(request) = wanted else { return };
        if self.pending.is_some() || self.cached.is_some() {
            return;
        }
        self.start(doc, request, ctx);
    }

    /// Takes the answer of the cut in flight, when it has arrived and is still wanted.
    fn receive(&mut self, wanted: Option<&Request>, ctx: &egui::Context) {
        if let Some(pending) = &self.pending {
            match pending.answer.try_recv() {
                Ok(answer) => {
                    if Some(&pending.request) == wanted {
                        self.cached = Some((pending.request.clone(), answer));
                        ctx.request_repaint();
                    }
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(30));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if Some(&pending.request) == wanted {
                        self.cached =
                            Some((pending.request.clone(), Err("Could not create the section. Try again.".into())));
                        ctx.request_repaint();
                    }
                    self.pending = None;
                }
            }
        }
    }

    /// Starts the cut `request` asks for.
    fn start(&mut self, doc: &Document, request: Request, ctx: &egui::Context) {
        let model = doc.model().fork();
        let params = doc.tess_params;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (sender, answer) = mpsc::channel();
            let ctx = ctx.clone();
            let work_request = request.clone();
            let job = std::thread::Builder::new().name("section-view".into()).spawn(move || {
                // The fork keeps every source body alive through edits and document switches.
                let (result, work) = soliddraft_kernel_catallax::with_request_allowance(200_000_000, || {
                    cut_bodies(
                        model.kernel().as_ref(),
                        &work_request.bodies,
                        work_request.plane,
                        work_request.flip,
                        &params,
                    )
                });
                // A cut of the display mesh stands although the exact cut before it used up the work.
                let result = match result {
                    Err(_) if work.exhausted => Err("This section is too complex. Try another plane.".into()),
                    result => result,
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            });
            match job {
                Ok(_) => self.pending = Some(Pending { request, answer }),
                Err(_) => self.cached = Some((request, Err("Could not start the section. Try again.".into()))),
            }
        }
        // The cut runs here and is handed over like a native one.
        #[cfg(target_arch = "wasm32")]
        {
            let (sender, answer) = mpsc::channel();
            let _ =
                sender.send(cut_bodies(model.kernel().as_ref(), &request.bodies, request.plane, request.flip, &params));
            self.pending = Some(Pending { request, answer });
            ctx.request_repaint();
        }
    }

    pub fn mesh(&self, doc: &Document) -> Option<Arc<DisplayMesh>> {
        if self.gpu_preview && self.dragging {
            return None;
        }
        let (request, answer) = self.cached.as_ref()?;
        (Some(request) == self.request(doc).as_ref())
            .then(|| answer.as_ref().ok().map(|cut| cut.mesh.clone()))
            .flatten()
    }

    /// Whether the section shown has a cap cut from the display mesh.
    pub fn display_only(&self, doc: &Document) -> bool {
        self.mesh(doc).is_some()
            && self.cached.as_ref().is_some_and(|(_, answer)| answer.as_ref().is_ok_and(|cut| cut.display_only))
    }

    pub fn show(&mut self, ctx: &egui::Context, doc: &Document, view: egui::Rect) {
        self.dragging = false;
        if !self.enabled {
            return;
        }
        // A cut that finished since `refresh` shows in this frame, with its mesh.
        let wanted = self.request(doc);
        self.receive(wanted.as_ref(), ctx);
        let mut open = true;
        let mut close = false;
        egui::Window::new("Section view").open(&mut open).collapsible(false).resizable(false).beside(ctx, view).show(
            ctx,
            |ui| {
                ui.label("Display only. The part and exports stay whole.");
                ui.horizontal(|ui| {
                    for (plane, label) in [(SectionPlane::XY, "XY"), (SectionPlane::YZ, "YZ"), (SectionPlane::ZX, "ZX")]
                    {
                        if ui.selectable_value(&mut self.plane, plane, label).clicked() {
                            self.centre(doc);
                        }
                    }
                });
                let label = match self.plane {
                    SectionPlane::Face(face) => {
                        doc.faces.iter().find(|f| f.id == face).map(|f| format!("Face: {}", f.label))
                    }
                    _ => None,
                };
                egui::ComboBox::from_label("Face plane")
                    .selected_text(label.unwrap_or_else(|| "Choose a planar face".into()))
                    .show_ui(ui, |ui| {
                        for face in doc.faces.iter().filter(|f| f.surface == SurfaceKind::Plane) {
                            if ui.selectable_value(&mut self.plane, SectionPlane::Face(face.id), &face.label).clicked()
                            {
                                self.offset = 0.0;
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    let response =
                        ui.add(crate::number_field::NumberField::new(&mut self.offset).speed(0.25).suffix(" mm"));
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Section offset"));
                    self.dragging = response.dragged();
                });
                if ui.button("Flip side").clicked() {
                    self.flip = !self.flip;
                }
                ui.label(if self.flip { "Keep positive side" } else { "Keep negative side" });
                if !self.offset.is_finite() {
                    crate::look::error(ui, "Enter a finite offset.");
                } else if self.plane_for(doc).is_none() {
                    ui.label(if matches!(self.plane, SectionPlane::Face(_)) {
                        "Choose a planar face on the current part."
                    } else {
                        "A solid part is needed for a section."
                    });
                } else if self.gpu_preview && self.dragging {
                    ui.label("Previewing section");
                } else {
                    let request = self.request(doc);
                    let live_cap = self.gpu_plane(doc).is_some();
                    match self.cached.as_ref().filter(|(cached, _)| Some(cached) == request.as_ref()) {
                        Some((_, Err(_))) if live_cap => {
                            crate::look::error(ui, DISPLAY_ONLY_CAP);
                        }
                        Some((_, Err(error))) => {
                            crate::look::error(ui, error);
                        }
                        Some((_, Ok(cut))) if cut.mesh.indices.is_empty() => {
                            ui.label("Nothing of the part is on this side of the plane");
                        }
                        Some((_, Ok(cut))) if cut.display_only => {
                            crate::look::error(ui, DISPLAY_ONLY_CAP);
                        }
                        Some(_) => {}
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Updating section...");
                            });
                        }
                    }
                }
                close = ui.button("Close section").clicked();
            },
        );
        if !open || close {
            self.enabled = false;
            self.cached = None;
        }
    }
}

fn cut_bodies(
    kernel: &dyn Kernel,
    bodies: &[BodyId],
    plane: Plane,
    flip: bool,
    params: &soliddraft_kernel_api::TessellationParams,
) -> Answer {
    if let [body] = bodies {
        return cut_one(kernel, *body, plane, flip, params);
    }
    let mut mesh = DisplayMesh::default();
    let mut display_only = false;
    for body in bodies {
        let Cut { mesh: cut, display_only: from_display } = cut_one(kernel, *body, plane, flip, params)?;
        display_only |= from_display;
        let offset = mesh.positions.len() as u32;
        mesh.positions.extend_from_slice(&cut.positions);
        mesh.normals.extend_from_slice(&cut.normals);
        mesh.face_picks.extend_from_slice(&cut.face_picks);
        mesh.face_features.extend_from_slice(&cut.face_features);
        mesh.face_appearances.extend_from_slice(&cut.face_appearances);
        mesh.indices.extend(cut.indices.iter().map(|index| index + offset));
        mesh.edges.extend_from_slice(&cut.edges);
        mesh.corners.extend_from_slice(&cut.corners);
    }
    Ok(Cut { mesh: Arc::new(mesh), display_only })
}

#[cfg(test)]
fn cut_mesh(
    kernel: &dyn Kernel,
    body: BodyId,
    plane: Plane,
    flip: bool,
    params: &soliddraft_kernel_api::TessellationParams,
) -> Result<Arc<DisplayMesh>, String> {
    cut_one(kernel, body, plane, flip, params).map(|cut| cut.mesh)
}

/// One body cut on the plane: by the kernel where it can, else on its display mesh.
fn cut_one(
    kernel: &dyn Kernel,
    body: BodyId,
    plane: Plane,
    flip: bool,
    params: &soliddraft_kernel_api::TessellationParams,
) -> Answer {
    let build = || -> Result<(Arc<DisplayMesh>, bool), soliddraft_kernel_api::KernelError> {
        if !plane.is_well_formed() {
            return Err(soliddraft_kernel_api::KernelError::InvalidInput("invalid section plane".into()));
        }
        let topology = kernel.topology(body)?;
        if topology.kind != BodyKind::Solid {
            return Err(soliddraft_kernel_api::KernelError::Unsupported("section of a sheet".into()));
        }
        let bbox = topology.bbox;
        let size = bbox.diagonal().max(1.0);
        let normal = if flip { plane.normal * -1.0 } else { plane.normal };
        let at = plane.origin.dot(normal);
        let mut near = f64::INFINITY;
        let mut far = f64::NEG_INFINITY;
        for i in 0..8 {
            let corner = Vec3::new(
                if i & 1 == 0 { bbox.min.x } else { bbox.max.x },
                if i & 2 == 0 { bbox.min.y } else { bbox.max.y },
                if i & 4 == 0 { bbox.min.z } else { bbox.max.z },
            );
            near = near.min(corner.dot(normal));
            far = far.max(corner.dot(normal));
        }
        // Only conservative outside bounds can skip the cut; tangential size cannot erase a slab.
        if at <= near {
            return Ok((Arc::new(DisplayMesh::default()), false));
        }
        if at >= far {
            let whole = preview_mesh(kernel, body, params).map_err(soliddraft_kernel_api::KernelError::InvalidInput)?;
            return Ok((whole, false));
        }
        let centre = bbox.center();
        let tool_plane = Plane { origin: centre - normal * (centre.dot(normal) - at), normal, x_dir: plane.x_dir };
        let exact = || -> Result<Arc<DisplayMesh>, soliddraft_kernel_api::KernelError> {
            let profile = Profile::rectangle(tool_plane, Point2::new(0.0, 0.0), 2.0 * size + 2.0, 2.0 * size + 2.0);
            let sketch = kernel.create_body_from_profile(&OpTag::new("viewport_section_profile"), &profile)?;
            let tool = kernel.extrude(
                &OpTag::new("viewport_section_tool"),
                sketch.body,
                &Extrude { distance: far - at + size + 1.0, direction: None },
            );
            let _ = kernel.release(sketch.body);
            let tool = tool?;
            let cut = kernel.boolean(&OpTag::new("viewport_section"), BooleanOp::Subtract, body, tool.body);
            let _ = kernel.release(tool.body);
            let cut = match cut {
                // A conservative box can miss the boundary case; an empty cut is a valid view.
                Err(soliddraft_kernel_api::KernelError::Unsupported(reason))
                    if reason == "this would leave nothing of the part" =>
                {
                    return Ok(Arc::new(DisplayMesh::default()));
                }
                result => result?,
            };
            let mesh = preview_mesh(kernel, cut.body, params);
            let _ = kernel.release(cut.body);
            mesh.map_err(soliddraft_kernel_api::KernelError::InvalidInput)
        };
        let on_display = || Ok((mesh_cut(kernel, body, tool_plane.origin, normal, size, params)?, true));
        // Where the kernel cannot make the cut, the view is not lost: the display mesh is cut,
        // and the window says that what it shows is approximate.
        exact().map(|mesh| (mesh, false)).or_else(|error| {
            log::info!("Section view: cutting the display mesh instead: {error}");
            on_display()
        })
    };
    build()
        .map(|(mut mesh, display_only)| {
            let display = Arc::make_mut(&mut mesh);
            display.face_picks.fill(0);
            for ((point, normal), feature) in
                display.positions.iter().zip(&display.normals).zip(&mut display.face_features)
            {
                let point = Vec3::new(point.x as f64, point.y as f64, point.z as f64);
                let normal = Vec3::new(normal.x as f64, normal.y as f64, normal.z as f64);
                if (point - plane.origin).dot(plane.normal).abs() < 1e-5 && normal.dot(plane.normal).abs() > 0.999 {
                    *feature = crate::document::PREVIEW_MADE;
                }
            }
            Cut { mesh, display_only }
        })
        .map_err(|error| {
            log::warn!("Section view: {error}");
            "Could not cut this part on that plane. Try another plane or offset.".into()
        })
}

/// `body`'s display mesh with the side `normal` points to cut away and the cut capped,
/// and its edges clipped to the plane.
fn mesh_cut(
    kernel: &dyn Kernel,
    body: BodyId,
    origin: Vec3,
    normal: Vec3,
    size: f64,
    params: &soliddraft_kernel_api::TessellationParams,
) -> Result<Arc<DisplayMesh>, soliddraft_kernel_api::KernelError> {
    use soliddraft_kernel_api::drawing::section;
    let mesh = kernel.rendering(body, params)?;
    let cut = section::cut_and_cap(&mesh, origin, normal, size)?;
    let topology = kernel.topology(body)?;
    let mut display = crate::document::section_display_mesh(&cut, &topology);
    let at = origin.dot(normal);
    let past = |p: Vec3| p.dot(normal) - at;
    let edges = kernel.rendering_edges(body, params).unwrap_or_else(|error| {
        log::warn!("Section view: edges of body {body:?}: {error}");
        Vec::new()
    });
    let point = |p: Vec3| glam::Vec3::new(p.x as f32, p.y as f32, p.z as f32);
    for edge in &edges {
        for run in section::clip_polyline(&edge.points, &past, 1e-6 * size) {
            let segments = run.windows(2).flat_map(|w| [point(w[0]), point(w[1])]).collect();
            display.edges.push(crate::document::DisplayEdge { pick: 0, segments });
        }
    }
    Ok(Arc::new(display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Command, ExtrudeParams, ProfileKind};

    fn block() -> Document {
        let mut doc = Document::new("Section block", crate::startup::kernel());
        doc.apply(Command::AddExtrude {
            params: ExtrudeParams {
                profile: ProfileKind::Rectangle { width: 60.0, height: 40.0 },
                depth: 20.0,
                ..Default::default()
            },
            via_assistant: false,
        })
        .unwrap();
        doc
    }

    fn volume(mesh: &DisplayMesh) -> f64 {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize]);
                f64::from(a.dot(b.cross(c))) / 6.0
            })
            .sum::<f64>()
            .abs()
    }

    #[test]
    fn principal_and_oblique_cuts_are_capped_and_leave_the_source_whole() {
        let doc = block();
        let body = doc.display_body().unwrap();
        let before = doc.model().to_bytes().unwrap();
        for plane in [
            Plane::XY.with_origin(Vec3::new(0.0, 0.0, 10.0)),
            Plane::YZ,
            Plane::ZX,
            Plane {
                origin: Vec3::new(0.0, 0.0, 10.0),
                normal: Vec3::new(1.0, 0.0, 1.0).normalized().unwrap(),
                x_dir: Vec3::Y,
            },
        ] {
            for flip in [false, true] {
                let mesh = cut_mesh(doc.kernel().as_ref(), body, plane, flip, &doc.tess_params).unwrap();
                assert!((volume(&mesh) - 24_000.0).abs() < 0.1, "a capped half has half the source volume");
                let cap_area: f64 = mesh
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter_map(|t| {
                        let p = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize]);
                        p.iter()
                            .all(|p| {
                                (Vec3::new(p.x as f64, p.y as f64, p.z as f64) - plane.origin).dot(plane.normal).abs()
                                    < 1e-4
                            })
                            .then(|| f64::from((p[1] - p[0]).cross(p[2] - p[0]).length()) / 2.0)
                    })
                    .sum();
                assert!(cap_area > 100.0, "the cut has triangles on its plane");
                assert!(mesh.face_features.contains(&crate::document::PREVIEW_MADE), "the cap has its own tint");
                assert!(mesh.face_picks.iter().all(|pick| *pick == 0), "temporary faces never select model faces");
            }
        }
        assert_eq!(doc.model().to_bytes().unwrap(), before);
        assert!((doc.kernel().mass_properties(body).unwrap().volume.without_mark() - 48_000.0).abs() < 1e-4);
    }

    #[test]
    fn offsets_outside_the_part_show_whole_or_empty() {
        let doc = block();
        let body = doc.display_body().unwrap();
        for (z, flip, expected) in
            [(-10.0, false, 0.0), (30.0, false, 48_000.0), (-10.0, true, 48_000.0), (30.0, true, 0.0)]
        {
            let mesh = cut_mesh(
                doc.kernel().as_ref(),
                body,
                Plane::XY.with_origin(Vec3::new(0.0, 0.0, z)),
                flip,
                &doc.tess_params,
            )
            .unwrap();
            assert!((volume(&mesh) - expected).abs() < 0.1);
        }
    }

    #[test]
    fn the_flipped_end_face_is_an_empty_view_and_can_be_flipped_back() {
        let doc = block();
        let face = doc.faces.iter().find(|face| (face.centroid.z - 20.0).abs() < 1e-5).unwrap();
        let plane = SectionPlane::Face(face.id).resolve(&doc).unwrap();
        let body = doc.display_body().unwrap();
        let empty = cut_mesh(doc.kernel().as_ref(), body, plane, true, &doc.tess_params).unwrap();
        assert!(empty.indices.is_empty());
        let whole = cut_mesh(doc.kernel().as_ref(), body, plane, false, &doc.tess_params).unwrap();
        assert!((volume(&whole) - 48_000.0).abs() < 0.1);
    }

    #[test]
    fn a_cut_the_kernel_cannot_make_is_shown_from_the_display_and_marked() {
        let doc = block();
        let body = doc.display_body().unwrap();
        let plane = Plane::XY.with_origin(Vec3::new(0.0, 0.0, 10.0));
        // No work is left for a Boolean, as where the engine has no cut to give.
        let (cut, _) = soliddraft_kernel_catallax::with_request_allowance(1, || {
            cut_one(doc.kernel().as_ref(), body, plane, false, &doc.tess_params)
        });
        let Cut { mesh, display_only } = cut.unwrap();
        assert!(display_only, "the window says the cap is cut from the display");
        assert!((volume(&mesh) - 24_000.0).abs() < 0.1, "a capped half has half the source volume");
        assert!(mesh.face_features.contains(&crate::document::PREVIEW_MADE), "the cap has its own tint");
    }

    #[test]
    fn a_cap_keeps_the_opening_through_a_hollow_part() {
        let kernel = crate::startup::kernel();
        let mut profile = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 60.0, 40.0);
        profile.holes.push(Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 20.0, 10.0).outer);
        let sketch = kernel.create_body_from_profile(&OpTag::new("hollow_profile"), &profile).unwrap();
        let part = kernel
            .extrude(&OpTag::new("hollow_part"), sketch.body, &Extrude { distance: 20.0, direction: None })
            .unwrap();
        let mesh = cut_mesh(
            kernel.as_ref(),
            part.body,
            Plane::XY.with_origin(Vec3::new(0.0, 0.0, 10.0)),
            false,
            &Default::default(),
        )
        .unwrap();
        let cap_area: f64 = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|t| {
                let p = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize]);
                p.iter()
                    .all(|p| (p.z - 10.0).abs() < 1e-5)
                    .then(|| f64::from((p[1] - p[0]).cross(p[2] - p[0]).length()) / 2.0)
            })
            .sum();
        assert!((cap_area - 2200.0).abs() < 0.1, "the cap excludes the 200 mm² opening");
        assert!((volume(&mesh) - 22_000.0).abs() < 0.1);
        kernel.release(part.body).unwrap();
        kernel.release(sketch.body).unwrap();
    }

    #[test]
    fn a_body_built_within_a_tolerance_is_cut_on_its_mesh_and_capped() {
        let kernel = soliddraft_kernel_catallax::CatallaxKernel::with_numerical_stand_in(&[
            soliddraft_kernel_api::OpKind::Extrude,
        ]);
        let mut profile = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 60.0, 40.0);
        profile.holes.push(Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 20.0, 10.0).outer);
        let sketch = kernel.create_body_from_profile(&OpTag::new("hollow_profile"), &profile).unwrap();
        let part = kernel
            .extrude(&OpTag::new("hollow_part"), sketch.body, &Extrude { distance: 20.0, direction: None })
            .unwrap();
        assert!(matches!(
            kernel.body_accuracy(part.body).unwrap(),
            soliddraft_kernel_api::BodyAccuracy::Approximate { .. }
        ));
        let plane = Plane::XY.with_origin(Vec3::new(0.0, 0.0, 10.0));
        let Cut { mesh, display_only } = cut_one(&kernel, part.body, plane, false, &Default::default()).unwrap();
        assert!(!display_only, "the engine cuts this body itself, so the window says nothing");
        let cap: Vec<usize> = (0..mesh.triangle_count())
            .filter(|t| mesh.face_features[mesh.indices[3 * t] as usize] == crate::document::PREVIEW_MADE)
            .collect();
        let cap_area: f64 = cap
            .iter()
            .map(|t| {
                let p = [0, 1, 2].map(|k| mesh.positions[mesh.indices[3 * t + k] as usize]);
                f64::from((p[1] - p[0]).cross(p[2] - p[0]).length()) / 2.0
            })
            .sum();
        assert!((cap_area - 2200.0).abs() < 0.1, "the cap excludes the 200 mm² opening: {cap_area}");
        assert!((volume(&mesh) - 22_000.0).abs() < 0.1);
        assert!(!mesh.edges.is_empty(), "the edges are clipped to the plane, not dropped");
    }

    #[test]
    fn an_old_answer_cannot_replace_a_new_plane_or_document() {
        let doc = block();
        let mut state = State::default();
        state.toggle(&doc);
        let old = state.request(&doc).unwrap();
        let (send, answer) = mpsc::channel();
        state.pending = Some(Pending { request: old, answer });
        state.offset += 2.0;
        send.send(Ok(Cut { mesh: Arc::new(DisplayMesh::default()), display_only: false })).unwrap();
        let wanted = state.request(&doc);
        state.receive(wanted.as_ref(), &egui::Context::default());
        assert!(state.pending.is_none(), "the old answer is taken");
        assert!(state.mesh(&doc).is_none());
        assert!(state.cached.is_none());
        let other = block();
        assert!(state.mesh(&other).is_none());
        state.enabled = false;
        assert!(state.mesh(&doc).is_none());
    }
}
