//! Read-only geometry interface bound to the body or placed assembly being drawn.
//!
//! Drawings never build or mutate geometry. [`DrawingGeometry`] narrows the contract to
//! the topology, history, edge curves, view projection, section cutting, face carriers
//! and occlusion meshes a drawing actually queries. Two adapters implement it:
//!
//! - [`KernelBody`]: a single body in a [`Kernel`] session, with mesh hidden-line
//!   fallback for preview views (`spec.preview == true`) only.
//! - [`crate::PlacedBodies`]: an assembly's placed parts, transforming queries into each
//!   part's frame, prefixing entity origins with the component path, naming refusals by
//!   component, and measuring inter-part occlusion against meshes.

use std::collections::HashMap;
use std::sync::Arc;

use soliddraft_kernel_api::drawing::{SectionSpec, SectionView, ViewCurve, ViewCurves, ViewSpec, mesh_hlr};
use soliddraft_kernel_api::{
    Aabb, BodyId, EdgeId, EdgePolyline, FaceCarrier, FaceInfo, HistoryRecord, Kernel, KernelError, KernelResult,
    MadeSides, Mesh, Origin, TessellationParams, Topology, ViewSolid,
};

use crate::placed::Rigid;

/// Read-only geometry queries bound to the body or placed assembly a drawing shows.
pub trait DrawingGeometry: Send + Sync {
    /// Topology (faces, edges, vertices and bounds) of the drawn geometry.
    fn topology(&self) -> KernelResult<Topology>;

    /// Operation history records used to fingerprint and name entities.
    fn history(&self) -> KernelResult<Vec<HistoryRecord>>;

    /// Analytic face carriers (planes, axes) used when placing PMI annotations.
    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        Ok(Vec::new())
    }

    /// Exact or approximate curve of an edge for drawing projection and indexing.
    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve>;

    /// Sampled edge polylines used as a fallback when an edge has no exact drawing curve.
    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>>;

    /// Projected visible and hidden curves for a view.
    ///
    /// When `spec.preview` is `true`, an adapter may fall back to an unproved mesh
    /// hidden-line view (`unproved = true`, `catallax = false`) if exact view curves are
    /// unsupported. When `spec.preview` is `false` (proved / exported line work), an
    /// unsupported view must return `Err(KernelError::Unsupported(_))` and never promote
    /// an unproved preview.
    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves>;

    /// This geometry's exact solid and a kernel that can view it with other parts, or
    /// `None` when it has no exact solid.
    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        Ok(None)
    }

    /// Cut line work and hatch regions for a section view.
    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView>;

    /// A triangle mesh of this geometry for inter-part occlusion when placed in an
    /// assembly: the preview mesh when `preview` is `true`, or a certified tessellation
    /// when `preview` is `false`.
    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh>;

    /// The box of a face of this geometry in the axes of the part it is on, and where that
    /// part stands: what a place on the face is a fraction of, however the part is turned.
    fn face_box(&self, face: &FaceInfo) -> (Rigid, Aabb) {
        (Rigid::IDENTITY, face.bbox)
    }

    /// The name of one origin of a face that holds from one build to the next, for a body
    /// that no part document names. `None` when it has none.
    fn origin_name(&self, origin: &Origin) -> Option<String> {
        origin.lasting_name()
    }

    /// The numbers behind the names of its swept sides, which the drawing keeps for the next
    /// build. `None` for geometry that has none.
    fn made_sides(&self) -> Option<&MadeSides> {
        None
    }
}

impl<T: DrawingGeometry + ?Sized> DrawingGeometry for &T {
    fn topology(&self) -> KernelResult<Topology> {
        (**self).topology()
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        (**self).history()
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        (**self).face_carriers()
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        (**self).edge_drawing(edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        (**self).rendering_edges(params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        (**self).view_curves(spec)
    }

    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        (**self).view_solid()
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        (**self).section_view(spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        (**self).occlusion_mesh(params, preview)
    }

    fn face_box(&self, face: &FaceInfo) -> (Rigid, Aabb) {
        (**self).face_box(face)
    }

    fn origin_name(&self, origin: &Origin) -> Option<String> {
        (**self).origin_name(origin)
    }

    fn made_sides(&self) -> Option<&MadeSides> {
        (**self).made_sides()
    }
}

impl<T: DrawingGeometry + ?Sized> DrawingGeometry for Arc<T> {
    fn topology(&self) -> KernelResult<Topology> {
        (**self).topology()
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        (**self).history()
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        (**self).face_carriers()
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        (**self).edge_drawing(edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        (**self).rendering_edges(params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        (**self).view_curves(spec)
    }

    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        (**self).view_solid()
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        (**self).section_view(spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        (**self).occlusion_mesh(params, preview)
    }

    fn face_box(&self, face: &FaceInfo) -> (Rigid, Aabb) {
        (**self).face_box(face)
    }

    fn origin_name(&self, origin: &Origin) -> Option<String> {
        (**self).origin_name(origin)
    }

    fn made_sides(&self) -> Option<&MadeSides> {
        (**self).made_sides()
    }
}

impl<T: DrawingGeometry + ?Sized> DrawingGeometry for Box<T> {
    fn topology(&self) -> KernelResult<Topology> {
        (**self).topology()
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        (**self).history()
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        (**self).face_carriers()
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        (**self).edge_drawing(edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        (**self).rendering_edges(params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        (**self).view_curves(spec)
    }

    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        (**self).view_solid()
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        (**self).section_view(spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        (**self).occlusion_mesh(params, preview)
    }

    fn face_box(&self, face: &FaceInfo) -> (Rigid, Aabb) {
        (**self).face_box(face)
    }

    fn origin_name(&self, origin: &Origin) -> Option<String> {
        (**self).origin_name(origin)
    }

    fn made_sides(&self) -> Option<&MadeSides> {
        (**self).made_sides()
    }
}

/// A single body in a kernel session, bound as a read-only [`DrawingGeometry`].
#[derive(Clone, Copy)]
pub struct KernelBody<'k> {
    /// The kernel session that owns the body.
    pub kernel: &'k dyn Kernel,
    /// The body being drawn.
    pub body: BodyId,
}

impl<'k> KernelBody<'k> {
    /// Binds `body` in `kernel` for read-only drawing queries.
    pub fn new(kernel: &'k dyn Kernel, body: BodyId) -> KernelBody<'k> {
        KernelBody { kernel, body }
    }
}

impl DrawingGeometry for KernelBody<'_> {
    fn topology(&self) -> KernelResult<Topology> {
        self.kernel.topology(self.body)
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        self.kernel.history(self.body)
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        self.kernel.face_carriers(self.body)
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        self.kernel.edge_drawing(self.body, edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.kernel.rendering_edges(self.body, params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        match self.kernel.view_curves(self.body, spec) {
            Err(KernelError::Unsupported(_)) if spec.preview => {
                let mut curves = mesh_hlr::view_curves(self.kernel, self.body, spec)?;
                curves.unproved = true;
                Ok(curves)
            }
            other => other,
        }
    }

    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        Ok(self.kernel.view_solid(self.body)?.map(|solid| (self.kernel, solid)))
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        self.kernel.section_view(self.body, spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        if preview { self.kernel.preview(self.body, params) } else { self.kernel.tessellate(self.body, params) }
    }
}

/// A body whose faces the caller names where the kernel's own words for them do not last, as
/// a recipe's fillets.
pub struct NamedBody<'k> {
    /// The body.
    pub body: KernelBody<'k>,
    /// The names, by the origin the kernel gives a face.
    pub names: HashMap<Origin, String>,
    /// The numbers behind the names of its swept sides.
    pub sides: MadeSides,
}

impl DrawingGeometry for NamedBody<'_> {
    fn topology(&self) -> KernelResult<Topology> {
        self.body.topology()
    }

    fn history(&self) -> KernelResult<Vec<HistoryRecord>> {
        self.body.history()
    }

    fn face_carriers(&self) -> KernelResult<Vec<FaceCarrier>> {
        self.body.face_carriers()
    }

    fn edge_drawing(&self, edge: EdgeId) -> KernelResult<ViewCurve> {
        self.body.edge_drawing(edge)
    }

    fn rendering_edges(&self, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.body.rendering_edges(params)
    }

    fn view_curves(&self, spec: &ViewSpec) -> KernelResult<ViewCurves> {
        self.body.view_curves(spec)
    }

    fn view_solid(&self) -> KernelResult<Option<(&dyn Kernel, ViewSolid)>> {
        self.body.view_solid()
    }

    fn section_view(&self, spec: &SectionSpec) -> KernelResult<SectionView> {
        self.body.section_view(spec)
    }

    fn occlusion_mesh(&self, params: &TessellationParams, preview: bool) -> KernelResult<Mesh> {
        self.body.occlusion_mesh(params, preview)
    }

    fn origin_name(&self, origin: &Origin) -> Option<String> {
        self.names.get(origin).cloned().or_else(|| origin.lasting_name())
    }

    fn made_sides(&self) -> Option<&MadeSides> {
        Some(&self.sides)
    }
}
