//! A kernel that writes down the work asked of it, for tests that check how much a
//! change rebuilds: the tag of every operation and the body of every tessellation.
//! It wraps another backend and answers exactly as that backend does.
//!
//! Enabled by the `counting` feature. The counting lives in the tests and bundle writers
//! that use it; the code that builds a part has none.

use std::sync::{Arc, Mutex, OnceLock};

use crate::{
    BackendInfo, BodyId, BooleanOp, Draft, EdgeId, EdgePolyline, EnclosedSupport, ExactAxisPlane, ExactSupport,
    Extrude, ExtrudeLimit, FaceCarrier, FaceEdit, FaceId, FilletStyle, HistoryRecord, Hole, Kernel, KernelResult,
    MassProperties, Measurement, Mesh, Mirror, OpResult, OpTag, PairEndpoint, PairQuantity, PatternLayout, Plane,
    PointProof, Profile, Revolve, SupportEntity, TessellationParams, Topology, UndrawnFace, Validation, Vec3, drawing,
};

/// One piece of work a kernel was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    /// An operation that makes a body, by its tag.
    Operation(String),
    /// A mesh request for a body, including display levels and edge polylines.
    Mesh(BodyId),
}

/// Which kind of mesh a request asked for. The screen's unproved display and the meshes
/// exports are made from are separate routes, so a test can tell which one a window or a
/// file came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshRoute {
    /// `preview`, `rendering` and their edges and levels: the screen's mesh.
    Display,
    /// `tessellate` and its edges and levels: a mesh within the requested controls.
    Certified,
    /// `print_mesh`: the checked mesh a mesh export writes.
    Print,
    /// `export_field_stl`, at the field's own or a chosen accuracy: a field's STL.
    FieldExport,
    /// `gpu_preview`: the float description the screen meshes on its GPU.
    GpuPreview,
    /// `checked_rendering` and its edges and levels: the checked display that replaces a
    /// GPU preview.
    Checked,
}

/// `inner`, with the work asked of it written down.
pub struct Counting {
    inner: Arc<dyn Kernel>,
    work: Mutex<Vec<(std::thread::ThreadId, Work)>>,
    routes: Mutex<Vec<(std::thread::ThreadId, BodyId, MeshRoute)>>,
    hold: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Counting {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn Kernel>) -> Counting {
        Counting { inner, work: Mutex::default(), routes: Mutex::default(), hold: OnceLock::new() }
    }

    /// Calls `hold` as each operation is asked for, before it is handed on, on the asking
    /// thread: a test can keep one thread there until another arrives. Set once.
    pub fn hold_operations(&self, hold: impl Fn() + Send + Sync + 'static) {
        assert!(self.hold.set(Box::new(hold)).is_ok(), "operations are held once");
    }

    /// The mesh routes asked for since the last call, oldest first, with their bodies.
    pub fn take_routes(&self) -> Vec<(BodyId, MeshRoute)> {
        self.drain_routes().into_iter().map(|(_, body, route)| (body, route)).collect()
    }

    /// Like [`take_routes`](Self::take_routes), keeping only this thread's requests: a
    /// background display refinement on another thread is not part of an export made here.
    pub fn take_routes_here(&self) -> Vec<(BodyId, MeshRoute)> {
        let thread = std::thread::current().id();
        self.drain_routes()
            .into_iter()
            .filter(|(id, _, _)| *id == thread)
            .map(|(_, body, route)| (body, route))
            .collect()
    }

    fn drain_routes(&self) -> Vec<(std::thread::ThreadId, BodyId, MeshRoute)> {
        std::mem::take(&mut *self.routes.lock().expect("route log lock"))
    }

    fn route(&self, body: BodyId, route: MeshRoute) {
        self.routes.lock().expect("route log lock").push((std::thread::current().id(), body, route));
    }

    /// The work asked for since the last call, oldest first.
    pub fn take(&self) -> Vec<Work> {
        self.drain().into_iter().map(|(_, work)| work).collect()
    }

    /// Drains work, separating this thread's calls from background calls.
    pub fn take_scoped(&self) -> (Vec<Work>, Vec<Work>) {
        let thread = std::thread::current().id();
        let (foreground, background): (Vec<_>, Vec<_>) = self.drain().into_iter().partition(|(id, _)| *id == thread);
        (foreground.into_iter().map(|(_, work)| work).collect(), background.into_iter().map(|(_, work)| work).collect())
    }

    fn drain(&self) -> Vec<(std::thread::ThreadId, Work)> {
        std::mem::take(&mut *self.work.lock().expect("work log lock"))
    }

    fn note(&self, work: Work) {
        self.work.lock().expect("work log lock").push((std::thread::current().id(), work));
    }

    fn op(&self, tag: &OpTag) {
        self.note(Work::Operation(tag.as_str().to_owned()));
        if let Some(hold) = self.hold.get() {
            hold();
        }
    }
}

impl Kernel for Counting {
    fn scan_reference(&self, source: &crate::scan::ScanSource) -> KernelResult<crate::scan::ScanReference> {
        self.inner.scan_reference(source)
    }

    fn fit_scan(&self, source: &crate::scan::ScanSource) -> KernelResult<crate::scan::FittedScan> {
        self.inner.fit_scan(source)
    }

    fn build_scan_fit(
        &self,
        tag: &OpTag,
        source: &crate::scan::ScanSource,
        fit: &crate::scan::ScanFit,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.build_scan_fit(tag, source, fit)
    }

    fn body_relation(
        &self,
        a: crate::PlacedBody,
        b: crate::PlacedBody,
        clearance: Option<f64>,
        contact: f64,
    ) -> KernelResult<crate::BodyRelation> {
        self.inner.body_relation(a, b, clearance, contact)
    }

    fn import_step(
        &self,
        tag: &OpTag,
        request: &crate::ImportStepRequest<'_>,
    ) -> KernelResult<crate::ImportStepResult> {
        self.op(tag);
        self.inner.import_step(tag, request)
    }

    fn source_solids(&self, format: crate::ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        self.inner.source_solids(format, source)
    }

    fn import_evidence(&self, sha256: &str, pose: Option<&crate::ImportPose>) -> Option<serde_json::Value> {
        self.inner.import_evidence(sha256, pose)
    }

    fn source_solid_names(&self, format: crate::ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        self.inner.source_solid_names(format, source)
    }

    fn source_body_labels(
        &self,
        format: crate::ImportFormat,
        source: &[u8],
    ) -> KernelResult<std::collections::BTreeMap<String, String>> {
        self.inner.source_body_labels(format, source)
    }

    fn read_import(&self, format: crate::ImportFormat, request: &crate::ImportStepRequest<'_>) -> KernelResult<()> {
        self.inner.read_import(format, request)
    }

    fn replace_import_file(&self, request: &crate::FileReplacementRequest<'_>) -> KernelResult<crate::FileReplacement> {
        self.inner.replace_import_file(request)
    }

    fn keep_builds(&self) -> KernelResult<()> {
        self.inner.keep_builds()
    }

    fn hand_over(&self) -> KernelResult<Vec<u8>> {
        self.inner.hand_over()
    }

    fn offer_builds(&self, source: u64, bytes: &[u8]) -> KernelResult<usize> {
        self.inner.offer_builds(source, bytes)
    }

    fn read_offers(&self, at_most: usize) -> KernelResult<usize> {
        self.inner.read_offers(at_most)
    }

    fn body_kind(&self, body: BodyId) -> KernelResult<crate::BodyKind> {
        self.inner.body_kind(body)
    }

    fn topology_ready(&self, body: BodyId) -> KernelResult<bool> {
        self.inner.topology_ready(body)
    }

    fn body_accuracy(&self, body: BodyId) -> KernelResult<crate::BodyAccuracy> {
        self.inner.body_accuracy(body)
    }

    fn exact_unread(&self, body: BodyId) -> KernelResult<bool> {
        self.inner.exact_unread(body)
    }

    fn read_exact(&self, body: BodyId) -> KernelResult<()> {
        self.inner.read_exact(body)
    }

    fn import_source(
        &self,
        format: crate::ImportFormat,
        tag: &OpTag,
        request: &crate::ImportStepRequest<'_>,
    ) -> KernelResult<crate::ImportStepResult> {
        self.op(tag);
        self.inner.import_source(format, tag, request)
    }

    fn backend(&self) -> BackendInfo {
        self.inner.backend()
    }

    fn body_notice(&self, body: BodyId) -> Option<&'static str> {
        self.inner.body_notice(body)
    }

    fn create_body_from_profile(&self, tag: &OpTag, profile: &Profile) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.create_body_from_profile(tag, profile)
    }

    fn create_profile_on_face(
        &self,
        tag: &OpTag,
        profile: &Profile,
        support: crate::FaceSupport,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.create_profile_on_face(tag, profile, support)
    }

    fn extrude_tapered(&self, tag: &OpTag, profile: BodyId, distance: f64, angle: f64) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.extrude_tapered(tag, profile, distance, angle)
    }

    fn extrude(&self, tag: &OpTag, profile: BodyId, params: &Extrude) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.extrude(tag, profile, params)
    }

    fn extrude_on_face(
        &self,
        tag: &OpTag,
        profile: &Profile,
        support: crate::FaceSupport,
        distance: f64,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.extrude_on_face(tag, profile, support, distance)
    }

    fn create_profile_from_face(&self, tag: &OpTag, body: BodyId, face: FaceId) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.create_profile_from_face(tag, body, face)
    }

    fn loft(&self, tag: &OpTag, profiles: &[BodyId], shape: crate::LoftShape) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.loft(tag, profiles, shape)
    }

    fn guided_loft(
        &self,
        tag: &OpTag,
        profiles: &[BodyId],
        shape: crate::LoftShape,
        rails: &[crate::Sweep],
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.guided_loft(tag, profiles, shape, rails)
    }

    fn sweep(&self, tag: &OpTag, profile: BodyId, params: &crate::Sweep) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.sweep(tag, profile, params)
    }

    fn guided_sweep(
        &self,
        tag: &OpTag,
        profile: BodyId,
        path: &crate::Sweep,
        guide: Option<&crate::Sweep>,
        twist_deg: f64,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.guided_sweep(tag, profile, path, guide, twist_deg)
    }

    fn revolve(&self, tag: &OpTag, profile: BodyId, params: &Revolve) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.revolve(tag, profile, params)
    }

    fn boolean(&self, tag: &OpTag, op: BooleanOp, target: BodyId, tool: BodyId) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.boolean(tag, op, target, tool)
    }

    fn fillet(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], radius: f64) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.fillet(tag, body, edges, radius)
    }

    fn fillet_with_style(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        radius: f64,
        style: FilletStyle,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.fillet_with_style(tag, body, edges, radius, style)
    }

    fn chamfer(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], distance: f64) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.chamfer(tag, body, edges, distance)
    }

    fn chamfer_distances(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        distance: f64,
        other_distance: Option<f64>,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.chamfer_distances(tag, body, edges, distance, other_distance)
    }

    fn edit_imported_face(&self, tag: &OpTag, body: BodyId, face: FaceId, edit: FaceEdit) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.edit_imported_face(tag, body, face, edit)
    }

    fn shell(&self, tag: &OpTag, body: BodyId, open_faces: &[FaceId], thickness: f64) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.shell(tag, body, open_faces, thickness)
    }

    fn graded_thickness_available(&self, op: crate::OpKind, body: BodyId) -> bool {
        self.inner.graded_thickness_available(op, body)
    }

    fn shell_with_grade(
        &self,
        tag: &OpTag,
        body: BodyId,
        open_faces: &[FaceId],
        thickness: crate::Grade,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.shell_with_grade(tag, body, open_faces, thickness)
    }

    fn shell_all_faces(&self, body: BodyId, thickness: f64) -> KernelResult<()> {
        self.op(&OpTag::new("shell_all_faces"));
        self.inner.shell_all_faces(body, thickness)
    }

    fn extrude_to(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        limit: &ExtrudeLimit,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.extrude_to(tag, profile, target, direction, limit)
    }

    fn extrude_from(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        start: FaceId,
        distance: f64,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.extrude_from(tag, profile, target, direction, start, distance)
    }

    fn hole(&self, tag: &OpTag, body: BodyId, params: &Hole) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.hole(tag, body, params)
    }

    fn edit_shape(&self, tag: &OpTag, body: BodyId, edit: crate::ShapeEdit<BodyId>) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.edit_shape(tag, body, edit)
    }

    fn wrap(
        &self,
        tag: &OpTag,
        body: BodyId,
        profile: BodyId,
        face: FaceId,
        params: &crate::Wrap,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.wrap(tag, body, profile, face, params)
    }

    fn fill(&self, tag: &OpTag, boundary: &crate::Sweep) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.fill(tag, boundary)
    }

    fn offset(&self, tag: &OpTag, body: BodyId, distance: f64) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.offset(tag, body, distance)
    }

    fn thicken(&self, tag: &OpTag, body: BodyId, params: &crate::Thicken) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.thicken(tag, body, params)
    }

    fn thicken_with_grade(
        &self,
        tag: &OpTag,
        body: BodyId,
        faces: Vec<FaceId>,
        thickness: crate::Grade,
        side: crate::ThickenSide,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.thicken_with_grade(tag, body, faces, thickness, side)
    }

    fn pattern_feature(
        &self,
        tag: &OpTag,
        body: BodyId,
        source: BodyId,
        before: Option<BodyId>,
        layout: &PatternLayout,
    ) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.pattern_feature(tag, body, source, before, layout)
    }

    fn pattern(&self, tag: &OpTag, body: BodyId, layout: &PatternLayout) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.pattern(tag, body, layout)
    }

    fn mirror(&self, tag: &OpTag, body: BodyId, params: &Mirror) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.mirror(tag, body, params)
    }

    fn draft(&self, tag: &OpTag, body: BodyId, faces: &[FaceId], params: &Draft) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.draft(tag, body, faces, params)
    }

    fn supports_field_source(&self, body: BodyId) -> bool {
        self.inner.supports_field_source(body)
    }

    fn lattice(&self, tag: &OpTag, body: BodyId, params: &crate::Lattice) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.lattice(tag, body, params)
    }

    fn form_surface(&self, cage: &crate::Cage) -> KernelResult<Vec<crate::FormPatch>> {
        self.inner.form_surface(cage)
    }

    fn form_crossing(&self, cage: &crate::Cage) -> KernelResult<Vec<u32>> {
        self.inner.form_crossing(cage)
    }

    fn form_solid(&self, tag: &OpTag, cage: &crate::Cage) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.form_solid(tag, cage)
    }

    fn gyroid(&self, tag: &OpTag, body: BodyId, params: &crate::Gyroid) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.gyroid(tag, body, params)
    }

    fn export_field_stl(&self, body: BodyId) -> KernelResult<crate::FieldExport> {
        self.route(body, MeshRoute::FieldExport);
        self.inner.export_field_stl(body)
    }

    fn field_grade(&self, field: crate::GradedField, kind: crate::GradeKind) -> KernelResult<()> {
        self.inner.field_grade(field, kind)
    }

    fn field_mass(&self, body: BodyId, accuracy: &crate::FieldMassAccuracy) -> KernelResult<crate::FieldMass> {
        self.inner.field_mass(body, accuracy)
    }

    fn export_field_stand_in(
        &self,
        body: BodyId,
        accuracy: &crate::FieldMassAccuracy,
    ) -> KernelResult<crate::StandInExport> {
        self.inner.export_field_stand_in(body, accuracy)
    }

    fn independent_check(&self, body: BodyId) -> KernelResult<crate::IndependentCheck> {
        self.inner.independent_check(body)
    }

    fn print_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<crate::PrintMesh>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Print);
        self.inner.print_mesh(body, params)
    }

    fn sampled_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<crate::SampledMesh>> {
        self.note(Work::Mesh(body));
        self.inner.sampled_mesh(body, params)
    }

    fn export_field_stl_at(&self, body: BodyId, accuracy_mm: f64) -> KernelResult<crate::FieldExport> {
        self.route(body, MeshRoute::FieldExport);
        self.inner.export_field_stl_at(body, accuracy_mm)
    }

    fn tessellate(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Certified);
        self.inner.tessellate(body, params)
    }

    fn tessellate_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Certified);
        self.inner.tessellate_levels(body, levels)
    }

    fn tessellate_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Certified);
        self.inner.tessellate_edges(body, params)
    }

    fn rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.rendering(body, params)
    }

    fn rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.rendering_edges(body, params)
    }

    fn display_bound(&self, body: BodyId) -> KernelResult<Option<crate::DisplayBound>> {
        self.inner.display_bound(body)
    }

    fn preview(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.preview(body, params)
    }

    fn measure_work(&self, run: &mut dyn FnMut()) -> KernelResult<Option<u64>> {
        self.inner.measure_work(run)
    }

    fn with_rebuild_source(&self, body: BodyId, input: Option<BodyId>, run: &mut dyn FnMut()) {
        self.inner.with_rebuild_source(body, input, run);
    }

    fn reserve_proof_work(&self) -> KernelResult<Box<dyn crate::ProofWork>> {
        self.inner.reserve_proof_work()
    }

    fn construction_edit(
        &self,
        body: BodyId,
        edits: &[crate::ScalarEdit],
        params: &TessellationParams,
    ) -> KernelResult<crate::ConstructionEdit> {
        self.inner.construction_edit(body, edits, params)
    }

    fn preview_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.preview_levels(body, levels)
    }

    fn preview_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.preview_edges(body, params)
    }

    fn checked_rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Checked);
        self.inner.checked_rendering(body, params)
    }

    fn checked_rendering_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Checked);
        self.inner.checked_rendering_levels(body, levels)
    }

    fn checked_rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Checked);
        self.inner.checked_rendering_edges(body, params)
    }

    fn gpu_preview(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<crate::GpuPreview>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::GpuPreview);
        self.inner.gpu_preview(body, params)
    }

    fn face_level_points(
        &self,
        body: BodyId,
        params: &TessellationParams,
    ) -> KernelResult<Option<Vec<crate::FaceLevelPoints>>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.face_level_points(body, params)
    }

    fn face_level_mesh(
        &self,
        body: BodyId,
        params: &TessellationParams,
        choose: &mut dyn FnMut(&[crate::FaceLevelPoints]) -> Option<Vec<crate::FaceLevel>>,
    ) -> KernelResult<Option<Mesh>> {
        self.note(Work::Mesh(body));
        self.route(body, MeshRoute::Display);
        self.inner.face_level_mesh(body, params, choose)
    }

    fn face_ray_point(&self, body: BodyId, face: FaceId, origin: Vec3, direction: Vec3) -> KernelResult<Option<Vec3>> {
        self.inner.face_ray_point(body, face, origin, direction)
    }

    fn body_fit(&self, body: BodyId) -> KernelResult<Option<crate::BodyFit>> {
        self.inner.body_fit(body)
    }

    fn edge_gaps(&self, body: BodyId) -> KernelResult<Vec<crate::EdgeGap>> {
        self.inner.edge_gaps(body)
    }

    fn mass_properties(&self, body: BodyId) -> KernelResult<MassProperties> {
        self.inner.mass_properties(body)
    }

    fn cached_mass_properties(&self, body: BodyId) -> Option<MassProperties> {
        self.inner.cached_mass_properties(body)
    }

    fn validate(&self, body: BodyId) -> KernelResult<Validation> {
        self.inner.validate(body)
    }

    fn topology(&self, body: BodyId) -> KernelResult<Topology> {
        self.inner.topology(body)
    }

    fn shared_topology(&self, body: BodyId) -> KernelResult<Arc<Topology>> {
        self.inner.shared_topology(body)
    }

    fn face_carriers(&self, body: BodyId) -> KernelResult<Vec<FaceCarrier>> {
        self.inner.face_carriers(body)
    }

    fn face_slopes(&self, body: BodyId, pull: Vec3) -> KernelResult<Vec<crate::slopes::FaceSlope>> {
        self.inner.face_slopes(body, pull)
    }

    fn create_profile_moved(&self, tag: &OpTag, profile: &Profile, to: &crate::ProfilePlace) -> KernelResult<OpResult> {
        self.op(tag);
        self.inner.create_profile_moved(tag, profile, to)
    }

    fn pieces(&self, body: BodyId) -> KernelResult<usize> {
        self.inner.pieces(body)
    }

    fn piece_ends(&self, body: BodyId, direction: Vec3) -> KernelResult<Vec<[Vec3; 2]>> {
        self.inner.piece_ends(body, direction)
    }

    fn pieces_holding(&self, body: BodyId, inner: BodyId) -> KernelResult<Vec<Option<usize>>> {
        self.inner.pieces_holding(body, inner)
    }

    fn measured_topology(&self, body: BodyId) -> KernelResult<Topology> {
        self.inner.measured_topology(body)
    }

    fn edge_length(&self, body: BodyId, edge: EdgeId) -> KernelResult<Measurement> {
        self.inner.edge_length(body, edge)
    }

    fn face_area(&self, body: BodyId, face: FaceId) -> KernelResult<Measurement> {
        self.inner.face_area(body, face)
    }

    fn estimated_face(&self, body: BodyId, face: FaceId) -> KernelResult<Option<(f64, Vec3)>> {
        self.inner.estimated_face(body, face)
    }

    fn undrawn_faces(&self, body: BodyId) -> KernelResult<Vec<UndrawnFace>> {
        self.inner.undrawn_faces(body)
    }

    fn edge_midpoint(&self, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
        self.inner.edge_midpoint(body, edge)
    }

    fn measured_shape(
        &self,
        body: BodyId,
        entity: crate::MeasuredEntity,
        fine: bool,
    ) -> KernelResult<crate::MeasuredShape> {
        self.inner.measured_shape(body, entity, fine)
    }

    fn exact_pair(&self, a: crate::PlacedEntity, b: crate::PlacedEntity) -> KernelResult<crate::ExactPair> {
        self.inner.exact_pair(a, b)
    }

    fn measure_pair(
        &self,
        body: BodyId,
        a: PairEndpoint,
        b: PairEndpoint,
        quantity: PairQuantity,
    ) -> KernelResult<Measurement> {
        self.inner.measure_pair(body, a, b, quantity)
    }

    fn face_support_plane(&self, body: BodyId, face: FaceId) -> KernelResult<ExactAxisPlane> {
        self.inner.face_support_plane(body, face)
    }

    fn entity_support(&self, body: BodyId, entity: SupportEntity) -> KernelResult<ExactSupport> {
        self.inner.entity_support(body, entity)
    }

    fn entity_support_enclosed(&self, body: BodyId, entity: SupportEntity) -> KernelResult<EnclosedSupport> {
        self.inner.entity_support_enclosed(body, entity)
    }

    fn history(&self, body: BodyId) -> KernelResult<Vec<HistoryRecord>> {
        self.inner.history(body)
    }

    fn release(&self, body: BodyId) -> KernelResult<()> {
        self.inner.release(body)
    }

    fn retained_bytes(&self, body: BodyId) -> KernelResult<u64> {
        self.inner.retained_bytes(body)
    }

    fn export_iges(&self, bodies: &[BodyId], options: &crate::IgesOptions) -> KernelResult<crate::IgesExport> {
        self.inner.export_iges(bodies, options)
    }

    fn export_step_as_opened(&self, bodies: &[BodyId]) -> KernelResult<Option<(Vec<BodyId>, crate::StepExport)>> {
        self.inner.export_step_as_opened(bodies)
    }

    fn export_step(&self, body: BodyId, options: &crate::StepOptions) -> KernelResult<crate::StepExport> {
        self.inner.export_step(body, options)
    }

    fn recognise(&self, body: BodyId) -> KernelResult<crate::recognition::Recognised> {
        self.inner.recognise(body)
    }

    fn pmi_nominals(&self, body: BodyId, pmi: &crate::pmi::Pmi<FaceId>) -> KernelResult<Vec<Vec<f64>>> {
        self.inner.pmi_nominals(body, pmi)
    }

    fn export_step_with_pmi(
        &self,
        body: BodyId,
        options: &crate::StepOptions,
        pmi: &crate::pmi::PmiForStep,
    ) -> KernelResult<crate::StepExport> {
        self.inner.export_step_with_pmi(body, options, pmi)
    }

    fn solid_from_mesh(&self, mesh: &crate::SceneMesh<'_>) -> KernelResult<crate::MeshSolid> {
        self.inner.solid_from_mesh(mesh)
    }

    fn solids_from_brep(&self, brep: &crate::SceneBrep<'_>) -> KernelResult<Vec<Result<crate::BrepSolid, String>>> {
        self.inner.solids_from_brep(brep)
    }

    fn read_step_structure(&self, source: &[u8]) -> KernelResult<crate::StepStructure> {
        self.inner.read_step_structure(source)
    }

    fn write_step_structure(&self, structure: &crate::StepStructure) -> KernelResult<Vec<u8>> {
        self.inner.write_step_structure(structure)
    }

    fn read_step_product_pmi(&self, source: &[u8], products: &[u64]) -> KernelResult<Vec<crate::pmi::StepPmi>> {
        self.inner.read_step_product_pmi(source, products)
    }

    fn read_step_pmi(&self, source: &[u8]) -> KernelResult<crate::pmi::StepPmi> {
        self.inner.read_step_pmi(source)
    }

    fn patch_step_pmi(&self, source: &[u8], edits: &[crate::pmi::StepPmiEdit]) -> KernelResult<Vec<u8>> {
        self.inner.patch_step_pmi(source, edits)
    }

    fn view_curves(&self, body: BodyId, spec: &drawing::ViewSpec) -> KernelResult<drawing::ViewCurves> {
        self.inner.view_curves(body, spec)
    }

    fn view_solid(&self, body: BodyId) -> KernelResult<Option<crate::ViewSolid>> {
        self.inner.view_solid(body)
    }

    fn assembly_view(
        &self,
        parts: &[crate::PlacedSolid],
        spec: &drawing::ViewSpec,
    ) -> KernelResult<crate::AssemblyViewCurves> {
        self.inner.assembly_view(parts, spec)
    }

    fn silhouette_curves(&self, body: BodyId, direction: Vec3) -> KernelResult<Vec<drawing::ViewCurve>> {
        self.inner.silhouette_curves(body, direction)
    }

    fn section_curves(&self, body: BodyId, plane: &Plane) -> KernelResult<Vec<drawing::ViewCurve>> {
        self.inner.section_curves(body, plane)
    }

    fn section_view(&self, body: BodyId, spec: &drawing::SectionSpec) -> KernelResult<drawing::SectionView> {
        self.inner.section_view(body, spec)
    }

    fn edge_drawing(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::ViewCurve> {
        self.inner.edge_drawing(body, edge)
    }

    fn face_drawing_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::ViewCurve>>> {
        self.inner.face_drawing_loops(body, face)
    }

    fn chamfer_first_face(&self, body: BodyId, edge: EdgeId) -> KernelResult<FaceId> {
        self.inner.chamfer_first_face(body, edge)
    }

    fn edge_curve(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::Curve3> {
        self.inner.edge_curve(body, edge)
    }

    fn face_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::Curve3>>> {
        self.inner.face_loops(body, face)
    }

    fn lines_and_arcs(&self, curve: &drawing::Curve3, tolerance: f64) -> KernelResult<Vec<drawing::Curve3>> {
        self.inner.lines_and_arcs(curve, tolerance)
    }
}
