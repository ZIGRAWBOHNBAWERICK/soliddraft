//! Drawing queries for creating and rebuilding saved views. Catallax supplies hidden-line
//! views, silhouettes, sections, edge curves and face loops. Preview requests use the
//! display mesh and mark the result unproved.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use catallax_app::queries::{SectionPlane, SectionSolid, SectionSource};
use catallax_app::views::{
    self, CONTOUR_FIT_MARK, DRAWING_FIT_MARK, DrawingCurve, StrokeSource, VIEW_UNCERTAIN_MARK, Visibility,
};
use catallax_numbers::{Answer, Decider, MarkLog, Rational, Refusal};
use catallax_shapes::{RPoint3, RVector3, Surface};
use catallax_topology::{Loop, Model};
use soliddraft_kernel_api::drawing::section::{CutRegion, SectionSpec, SectionView};
use soliddraft_kernel_api::drawing::{Curve3, CurveSource, ViewCurve, ViewCurves, ViewSpec, mesh_hlr};
use soliddraft_kernel_api::*;

use crate::approximate::{ModelBody, OwnedModelBody};
use crate::{CatallaxKernel, Solid};

/// An exact body as the same Model view every drawing query takes.
pub(super) fn solid_view(solid: &Solid) -> ModelBody<'_> {
    let built = solid.app.checkpoint.built();
    ModelBody {
        model: &built.model,
        body: built.result,
        faces: Cow::Borrowed(&solid.ids.faces),
        edges: Cow::Borrowed(&solid.ids.edges),
    }
}

/// Any body kept apart from the kernel, as an assembly view or relation holds it.
pub(super) fn owned_model_body(
    k: &CatallaxKernel,
    body: BodyId,
    query: &str,
    dec: &mut Decider,
) -> KernelResult<OwnedModelBody> {
    if let Some(approximate) = k.approximate(body)? {
        if approximate.kind() != BodyKind::Solid {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no Model body")));
        }
        return approximate.model_body(query, dec);
    }
    let solid = {
        let state = k.state()?;
        if state.fields.contains_key(&body) {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no Model body")));
        }
        let solid =
            state.get(body)?.solid.clone().ok_or_else(|| {
                crate::query_error(query, Refusal::new("app.view-solid", "the body has no Model body"))
            })?;
        if solid.app.is_surface() {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no Model body")));
        }
        solid
    };
    let built = solid.app.checkpoint.built();
    Ok(OwnedModelBody {
        model: built.model.clone(),
        body: built.result,
        faces: solid.ids.faces.clone(),
        edges: solid.ids.edges.clone(),
        approximate: false,
    })
}

/// Runs `f` on every piece of any body as the one Model holds it.
pub(super) fn with_body_models<T>(
    k: &CatallaxKernel,
    body: BodyId,
    query: &str,
    f: impl for<'a> FnOnce(&[ModelBody<'a>]) -> KernelResult<T>,
) -> KernelResult<T> {
    let mut dec = Decider::default();
    if let Some(approximate) = k.approximate(body)? {
        if approximate.kind() != BodyKind::Solid {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        return approximate.with_models(query, &mut dec, |models, _| f(models));
    }
    let solid = {
        let state = k.state()?;
        if state.fields.contains_key(&body) {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        let solid = state.get(body)?.solid.clone().ok_or_else(|| {
            crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid"))
        })?;
        if solid.app.is_surface() {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        solid
    };
    let built = solid.app.checkpoint.built();
    f(&[ModelBody {
        model: &built.model,
        body: built.result,
        faces: Cow::Borrowed(&solid.ids.faces),
        edges: Cow::Borrowed(&solid.ids.edges),
    }])
}

/// Runs `f` on any body as the one Model holds it. Exact bodies and unproved bodies
/// reach the same drawing queries; a sheet or field has no drawing solid.
pub(super) fn with_body_model<T>(
    k: &CatallaxKernel,
    body: BodyId,
    query: &str,
    f: impl for<'a> FnOnce(ModelBody<'a>) -> KernelResult<T>,
) -> KernelResult<T> {
    let mut dec = Decider::default();
    if let Some(approximate) = k.approximate(body)? {
        if approximate.kind() != BodyKind::Solid {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        return approximate.with_model(query, &mut dec, |model, _| f(model));
    }
    let solid = {
        let state = k.state()?;
        if state.fields.contains_key(&body) {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        let solid = state.get(body)?.solid.clone().ok_or_else(|| {
            crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid"))
        })?;
        if solid.app.is_surface() {
            return Err(crate::query_error(query, Refusal::new("app.view-solid", "the body has no drawing solid")));
        }
        solid
    };
    let built = solid.app.checkpoint.built();
    f(ModelBody {
        model: &built.model,
        body: built.result,
        faces: Cow::Borrowed(&solid.ids.faces),
        edges: Cow::Borrowed(&solid.ids.edges),
    })
}

/// Chord of a screen view of a fitted body: Catallax's default display chord, doubled because
/// the adapter halves a requested chord. A fitted body's preview shares the certified display
/// route, whose cost grows as the chord shrinks, and a view's automatic chord is far below a pixel.
const FITTED_VIEW_CHORD: f64 = 0.02;

/// Automatic screen views use a chord of 0.02 percent of the body diagonal.
const PREVIEW_VIEW_CHORD_RATIO: f64 = 2e-4;

/// The view a request means on this body. An exported view and an explicit tolerance stay as
/// they are. The chord also sets the depth margin, so the two stay matched.
pub(super) fn resolved_view(k: &CatallaxKernel, body: BodyId, spec: &ViewSpec) -> ViewSpec {
    let fitted = k.solid(body).is_ok_and(|solid| {
        let built = solid.app.checkpoint.built();
        built.model.blend_base(built.result).is_some()
    });
    if spec.preview && spec.tolerance <= 0.0 {
        let tolerance = if fitted {
            FITTED_VIEW_CHORD
        } else if let Ok(topology) = k.topology(body) {
            PREVIEW_VIEW_CHORD_RATIO * topology.bbox.diagonal().max(1.0)
        } else {
            return *spec;
        };
        ViewSpec { tolerance, ..*spec }
    } else {
        *spec
    }
}

pub(super) fn check_exact_tolerance(spec: &ViewSpec) -> KernelResult<()> {
    if spec.tolerance != 0.0 {
        return Err(KernelError::InvalidInput("Drawing tolerance applies to mesh preview only".into()));
    }
    Ok(())
}

/// A view of `body`. A screen view comes from the display mesh and is marked unproved;
/// an exported one is Catallax's hidden-line view.
pub(super) fn view_curves(k: &CatallaxKernel, body: BodyId, spec: &ViewSpec) -> KernelResult<ViewCurves> {
    if spec.frame().is_none() {
        return Err(KernelError::InvalidInput("view direction is zero or parallel to up".into()));
    }
    if !spec.preview {
        check_exact_tolerance(spec)?;
        let approximate_body = k.approximate(body)?.is_some();
        let frame =
            spec.frame().ok_or_else(|| KernelError::InvalidInput("view direction is zero or parallel to up".into()))?;
        return with_body_models(k, body, "view_curves", |models| match models {
            [view] => exact_view(view.clone(), spec, approximate_body),
            pieces => {
                let mut curves = Vec::new();
                let mut approximate = Vec::new();
                for piece in pieces {
                    let view = exact_view(piece.clone(), spec, approximate_body)?;
                    curves.extend(view.curves);
                    for code in view.approximate {
                        if !approximate.contains(&code) {
                            approximate.push(code);
                        }
                    }
                }
                Ok(ViewCurves { catallax: true, approximate, ..ViewCurves::new(curves, &frame) })
            }
        });
    }
    if k.topology(body)?.kind != BodyKind::Solid {
        return Err(KernelError::cannot("A drawing view cannot show a surface", "thicken it or pick a solid body"));
    }
    if spec.tolerance <= 0.0 && k.solid(body).is_ok_and(|solid| solid.has_splines()) {
        let spec =
            ViewSpec { tolerance: catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest(), ..*spec };
        // Automatic screen line work shares the named mesh.
        let mut view = mesh_hlr::rendering_view_curves(k, body, &spec)?;
        view.unproved = true;
        return Ok(view);
    }
    let spec = &resolved_view(k, body, spec);
    let mut view = mesh_hlr::view_curves(k, body, spec)?;
    view.unproved = true;
    let Ok(solid) = k.solid(body) else { return Ok(view) };
    let body_view = solid_view(solid.as_ref());
    let mut counts = BTreeMap::new();
    for curve in &view.curves {
        *counts.entry(curve.source).or_insert(0) += 1;
    }
    // Keep whole lines and circles for dimensions after polygon visibility. Split edges
    // and silhouettes keep the mesh result.
    for curve in &mut view.curves {
        if let CurveSource::Edge(edge) = curve.source
            && counts[&curve.source] == 1
            && let Ok(drawn) = edge_drawing(body_view.clone(), body, edge, false)
            && matches!(drawn.curve, Curve3::Line { .. } | Curve3::Circle { .. })
        {
            curve.curve = drawn.curve;
            curve.approximate |= drawn.approximate;
        }
    }
    Ok(ViewCurves {
        unproved: view.unproved,
        ..ViewCurves::new(view.curves, &spec.frame().expect("mesh_hlr checked the frame"))
    })
}

/// The code a view of a body built within a stated tolerance carries: its whole view is
/// an estimate, even where a line of it is exact.
pub(super) const APPROXIMATE_BODY: &str = "app.approximate-body";

/// Catallax's hidden-line view of any body in the one Model, each stroke drawn as an exact
/// or fitted curve. Tangent edges are left out unless `spec.smooth_edges`, seams unless
/// `spec.seams`. A refusal reaches the caller as a refusal.
fn exact_view(view: ModelBody<'_>, spec: &ViewSpec, approximate_body: bool) -> KernelResult<ViewCurves> {
    let frame = spec.frame().ok_or_else(|| KernelError::InvalidInput("view direction is zero".into()))?;
    let model = view.model;
    let body = view.body;
    let direction = direction(spec.direction)?;
    let drawn = catallax("view_curves", |dec| {
        let found = views::hidden_line_view(model, body, &direction, dec).map_err(|q| q.refusal)?;
        let mut marks = found.marks;
        let mut drawn = Vec::new();
        for stroke in &found.value.strokes {
            if (stroke.smooth && !spec.smooth_edges) || (stroke.seam && !spec.seams) {
                continue;
            }
            let curve = views::stroke_drawing(&found.value, stroke, dec)?;
            marks.extend(&curve.marks);
            let source = match stroke.source {
                StrokeSource::Edge(edge) if stroke.seam => seam_face(model, edge)
                    .ok()
                    .and_then(|face| view.face(face))
                    .map_or(CurveSource::Unknown, CurveSource::Seam),
                StrokeSource::Edge(edge) => view.edge(edge).map_or(CurveSource::Unknown, CurveSource::Edge),
                StrokeSource::Contour(face) => view.face(face).map_or(CurveSource::Unknown, CurveSource::Silhouette),
            };
            drawn.push((source, stroke.visibility, stroke.smooth, curve.value));
        }
        Ok(Answer::with_marks(drawn, marks))
    })?;
    let curves = drawn
        .value
        .into_iter()
        .map(|(source, visibility, smooth, curve)| {
            let fitted = curve.fit.is_some() || approximate_body;
            stroke_curve(curve3(&curve.curve), source, visibility, smooth, fitted)
        })
        .collect();
    let mut approximate = view_marks(&drawn.marks);
    if approximate_body && !approximate.iter().any(|code| code == APPROXIMATE_BODY) {
        approximate.push(APPROXIMATE_BODY.into());
    }
    Ok(ViewCurves { catallax: true, approximate, ..ViewCurves::new(curves, &frame) })
}

/// One stroke of a hidden-line view. A stroke whose visibility the engine could not decide is
/// kept, drawn as seen, and marked as undecided and approximate.
fn stroke_curve(
    curve: Curve3,
    source: CurveSource,
    visibility: Visibility,
    smooth: bool,
    approximate: bool,
) -> ViewCurve {
    let undecided = visibility == Visibility::Uncertain;
    ViewCurve {
        curve,
        source,
        visible: visibility != Visibility::Hidden,
        uncertain: undecided,
        smooth,
        approximate: approximate || undecided,
    }
}

/// The outline of `body` seen from `direction`: Catallax's contour generators, each drawn
/// as an exact or fitted curve and tagged with its curved face.
pub(super) fn silhouette_curves(k: &CatallaxKernel, body: BodyId, direction: Vec3) -> KernelResult<Vec<ViewCurve>> {
    let approximate_body = k.approximate(body)?.is_some();
    with_body_model(k, body, "silhouette_curves", |view| {
        let toward = self::direction(direction)?;
        let drawn = catallax("silhouette_curves", |dec| {
            let contours = views::contour_generators(view.model, view.body, &toward, dec).map_err(|q| q.refusal)?;
            let mut marks = contours.marks;
            let mut drawn = Vec::new();
            for arc in &contours.value.arcs {
                let curve = views::drawing_curve(&contours.value.model, arc.curve, arc.start, arc.end, dec)?;
                marks.extend(&curve.marks);
                drawn.push((arc.face, arc.fit.is_some() || curve.value.fit.is_some(), curve.value.curve));
            }
            Ok(Answer::with_marks(drawn, marks))
        })?;
        let whole = !view_marks(&drawn.marks).is_empty() || approximate_body;
        drawn
            .value
            .into_iter()
            .map(|(face, fitted, curve)| {
                let source = view.face(face).map_or(CurveSource::Unknown, CurveSource::Silhouette);
                Ok(ViewCurve { approximate: fitted || whole, ..ViewCurve::new(curve3(&curve), source, true) })
            })
            .collect()
    })
}

/// Where `plane` cuts `body`: Catallax's face-by-face section, each piece drawn as an
/// exact or fitted curve and tagged with the face it cuts. An edge of the body in the
/// plane is tagged with its face that leaves the plane, not a face lying in it.
pub(super) fn section_curves(k: &CatallaxKernel, body: BodyId, plane: &Plane) -> KernelResult<Vec<ViewCurve>> {
    let approximate_body = k.approximate(body)?.is_some();
    let [x, y, z] = [plane.origin.x, plane.origin.y, plane.origin.z].map(|v| exact(v, "section origin"));
    let plane = SectionPlane { origin: RPoint3::new(x?, y?, z?), normal: vector(plane.normal, "section normal")? };
    with_body_models(k, body, "section_curves", |models| {
        let mut curves = Vec::new();
        for view in models {
            let drawn = catallax("section_curves", |dec| {
                let section =
                    catallax_app::queries::section_curves(view.model, view.body, &plane, dec).map_err(|q| q.refusal)?;
                let mut marks = section.marks;
                let in_plane: BTreeSet<_> = section.value.curves.iter().filter_map(|arc| arc.edge).collect();
                let mut drawn = Vec::new();
                for arc in &section.value.curves {
                    let curve = views::drawing_curve(&section.value.model, arc.curve, arc.start, arc.end, dec)?;
                    marks.extend(&curve.marks);
                    // A planar face whose every edge lies in the plane lies in it: a cap.
                    let face = arc
                        .faces
                        .iter()
                        .copied()
                        .find(|face| arc.edge.is_none() || !in_plane_face(view.model, *face, &in_plane))
                        .or(arc.faces.first().copied());
                    drawn.push((face, curve.value.fit.is_some(), curve.value.curve));
                }
                Ok(Answer::with_marks(drawn, marks))
            })?;
            let whole = !view_marks(&drawn.marks).is_empty() || approximate_body;
            curves.extend(drawn.value.into_iter().map(|(face, fitted, curve)| {
                let source = match face.and_then(|face| view.face(face)) {
                    Some(face) => CurveSource::Section(face),
                    None => CurveSource::Unknown,
                };
                ViewCurve { approximate: fitted || whole, ..ViewCurve::new(curve3(&curve), source, true) }
            }));
        }
        Ok(curves)
    })
}

/// Whether a section's cutting plane stands at an angle to all three axes' planes: its
/// normal is along no coordinate axis.
pub(super) fn inclined(spec: &ViewSpec) -> bool {
    let d = spec.direction;
    [d.x, d.y, d.z].into_iter().filter(|c| c.abs() > 1e-9).count() > 1
}

/// The normal, towards the eye, of the plane through `spec.origin` and `along` that
/// contains the view's up vector, in exact arithmetic: both points are on that plane to
/// the last digit. The rounded direction of view only picks the side.
fn normal_through(spec: &SectionSpec, along: Vec3) -> KernelResult<RVector3> {
    let rational = |v: Vec3, what: &str| -> KernelResult<[Rational; 3]> {
        let [x, y, z] = [v.x, v.y, v.z].map(|c| exact(c, what));
        Ok([x?, y?, z?])
    };
    let origin = rational(spec.origin, "section origin")?;
    let second = rational(along, "second point of the section line")?;
    let up = rational(spec.view.up, "view up direction")?;
    let line: [Rational; 3] = std::array::from_fn(|i| &second[i] - &origin[i]);
    let cross = |a: usize, b: usize| &(&line[a] * &up[b]) - &(&line[b] * &up[a]);
    let mut normal = [cross(1, 2), cross(2, 0), cross(0, 1)];
    let d = spec.view.direction;
    let seen = [d.x, d.y, d.z];
    let facing: f64 = normal.iter().zip(seen).map(|(n, d)| n.to_f64_nearest() * d).sum();
    let length = normal.iter().map(|n| n.to_f64_nearest().powi(2)).sum::<f64>().sqrt();
    // The two points and the up direction must give the plane the view looks at.
    if length.is_nan() || length <= 0.0 || facing.abs() < (1.0 - 1e-6) * length * d.length() {
        return Err(KernelError::InvalidInput("the section line does not lie in the cutting plane".into()));
    }
    if facing < 0.0 {
        normal = normal.map(|n| -&n);
    }
    let [x, y, z] = normal;
    // Scaled so its largest component is one, as a view direction is.
    let v = RVector3::new(x, y, z);
    let largest = [&v.x, &v.y, &v.z].into_iter().map(Rational::abs).max().expect("three components");
    let unit = |c: &Rational| c.checked_div(&largest).expect("the largest component is not zero");
    Ok(RVector3::new(unit(&v.x), unit(&v.y), unit(&v.z)))
}

/// The ids of a cut body's faces and edges as ids of the uncut body.
struct CutIds<'a, 'b> {
    view: &'a ModelBody<'b>,
    cut: &'a SectionSolid,
    /// A plane that cuts nothing leaves the body as it was, with its own ids and no
    /// record of where they came from.
    uncut: bool,
}

impl CutIds<'_, '_> {
    fn is_cap(&self, face: catallax_topology::FaceId) -> bool {
        self.cut.face_sources.get(&face).is_some_and(|sources| sources.contains(&SectionSource::Cap(face)))
    }

    /// The uncut body's face a face of the cut body is a part of. A cap is no part of one.
    fn face(&self, face: catallax_topology::FaceId) -> Option<FaceId> {
        if self.uncut {
            return self.view.face(face);
        }
        let original = self.cut.face_sources.get(&face)?.iter().find_map(|source| match source {
            SectionSource::Original(id) => Some(*id),
            SectionSource::Cap(_) => None,
        })?;
        self.view.face(original)
    }

    fn on_cap(&self, edge: catallax_topology::EdgeId) -> bool {
        self.cut
            .edge_sources
            .get(&edge)
            .is_some_and(|sources| sources.iter().any(|source| matches!(source, SectionSource::Cap(_))))
    }

    /// The uncut body's edge an edge of the cut body is a part of.
    fn edge(&self, edge: catallax_topology::EdgeId) -> Option<EdgeId> {
        if self.uncut {
            return self.view.edge(edge);
        }
        let original = self.cut.edge_sources.get(&edge)?.iter().find_map(|source| match source {
            SectionSource::Original(id) => Some(*id),
            SectionSource::Cap(_) => None,
        })?;
        self.view.edge(original)
    }

    /// The face of the uncut body the plane cut along an edge of a cap: the edge's
    /// face that is no cap.
    fn cut_face(&self, edge: catallax_topology::EdgeId) -> Option<FaceId> {
        let model = &self.cut.model;
        model
            .coedges_of_edge(edge)
            .into_iter()
            .filter_map(|coedge| model.owner_of_coedge(coedge))
            .map(|(_, face)| face)
            .find(|face| !self.is_cap(*face))
            .and_then(|face| self.face(face))
    }

    fn section(&self, edge: catallax_topology::EdgeId) -> CurveSource {
        self.cut_face(edge).map_or(CurveSource::Unknown, CurveSource::Section)
    }
}

/// A section view from Catallax's own exact cut. The body is clipped at the plane in
/// exact arithmetic, and the clipped body is seen along the plane's normal. Catallax
/// says of every face and edge of the clipped body which face or edge of the uncut body
/// it comes from, or that the cut made it, so every curve of the view names an entity of
/// the uncut body: a curve on the plane names the face it cuts.
pub(super) fn exact_section(k: &CatallaxKernel, body: BodyId, spec: &SectionSpec) -> KernelResult<SectionView> {
    let approximate_body = k.approximate(body)?.is_some();
    let bbox = k.topology(body)?.bbox;
    with_body_model(k, body, "section_view", |view| exact_section_of(view, spec, bbox, approximate_body))
}

fn exact_section_of(
    view: ModelBody<'_>,
    spec: &SectionSpec,
    bbox: Aabb,
    approximate_body: bool,
) -> KernelResult<SectionView> {
    let frame = spec
        .view
        .frame()
        .ok_or_else(|| KernelError::InvalidInput("view direction is zero or parallel to up".into()))?;
    if !spec.origin.is_finite() {
        return Err(KernelError::InvalidInput("the section origin is not a finite point".into()));
    }
    // A plane in front of the body cuts nothing away; one behind it leaves nothing.
    let n = frame.direction;
    let (mut near, mut far) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in 0..8 {
        let corner = Vec3::new(
            if i & 1 == 0 { bbox.min.x } else { bbox.max.x },
            if i & 2 == 0 { bbox.min.y } else { bbox.max.y },
            if i & 4 == 0 { bbox.min.z } else { bbox.max.z },
        );
        near = near.min(corner.dot(n));
        far = far.max(corner.dot(n));
    }
    let (at, size) = (spec.origin.dot(n), bbox.diagonal().max(1.0));
    if at >= far - 1e-9 * size {
        return Ok(SectionView { curves: exact_view(view, &spec.view, approximate_body)?, regions: Vec::new() });
    }
    if at <= near + 1e-9 * size {
        return Err(KernelError::InvalidInput("the cutting plane is behind the whole body".into()));
    }

    let model = view.model;
    let result = view.body;
    let [x, y, z] = [spec.origin.x, spec.origin.y, spec.origin.z].map(|v| exact(v, "section origin"));
    // The plane's normal points at the eye, and the side away from it is kept.
    let towards_eye = match spec.along {
        Some(along) => normal_through(spec, along)?,
        None => direction(spec.view.direction)?,
    };
    let plane = SectionPlane { origin: RPoint3::new(x?, y?, z?), normal: towards_eye.clone() };
    type Drawn = (CurveSource, Visibility, bool, bool, DrawingCurve);
    type Region = Vec<Vec<(CurveSource, bool, Curve3)>>;
    let drawn = catallax("section_view", |dec| {
        // A refusal says which step it came from, for whoever reads the log.
        let at = |step: &'static str| {
            move |refusal: Refusal| Refusal::new(refusal.code, format!("{step}: {}", refusal.detail))
        };
        let cut = catallax_app::queries::section_solid(model, result, &plane, dec)
            .map_err(|q| at("cutting the body at the plane")(q.refusal))?;
        let mut marks = cut.marks;
        let cut = cut.value;
        let uncut = cut.face_sources.is_empty() && cut.edge_sources.is_empty();
        let ids = CutIds { view: &view, cut: &cut, uncut };
        let view = views::hidden_line_view(&cut.model, cut.body, &towards_eye, dec)
            .map_err(|q| at("viewing the cut body")(q.refusal))?;
        marks.extend(&view.marks);
        let mut curves: Vec<Drawn> = Vec::new();
        for stroke in &view.value.strokes {
            if (stroke.smooth && !spec.view.smooth_edges) || (stroke.seam && !spec.view.seams) {
                continue;
            }
            let curve = views::stroke_drawing(&view.value, stroke, dec).map_err(at("drawing a curve of the view"))?;
            marks.extend(&curve.marks);
            let unknown = CurveSource::Unknown;
            let source = match stroke.source {
                StrokeSource::Edge(edge) if stroke.seam => cut
                    .model
                    .coedges_of_edge(edge)
                    .into_iter()
                    .find_map(|coedge| cut.model.owner_of_coedge(coedge))
                    .and_then(|(_, face)| ids.face(face))
                    .map_or(unknown, CurveSource::Seam),
                StrokeSource::Edge(edge) if ids.on_cap(edge) => ids.section(edge),
                StrokeSource::Edge(edge) => ids.edge(edge).map_or(unknown, CurveSource::Edge),
                StrokeSource::Contour(face) => ids.face(face).map_or(unknown, CurveSource::Silhouette),
            };
            curves.push((source, stroke.visibility, stroke.smooth, curve.value.fit.is_some(), curve.value.curve));
        }
        // Each face the cut left on the plane is a region to hatch: its loops, each
        // curve naming the face of the uncut body it cuts.
        let mut regions: Vec<Region> = Vec::new();
        for face in cut.model.faces_of_body(cut.body) {
            if !ids.is_cap(face) {
                continue;
            }
            let loops = views::face_drawing_loops(&cut.model, cut.body, face, dec)
                .map_err(|q| at("tracing a cut region")(q.refusal))?;
            marks.extend(&loops.marks);
            regions.push(
                loops
                    .value
                    .iter()
                    .map(|chain| {
                        chain
                            .iter()
                            .map(|edge| (ids.section(edge.edge), edge.drawn.fit.is_some(), curve3(&edge.drawn.curve)))
                            .collect()
                    })
                    .collect(),
            );
        }
        Ok(Answer::with_marks((curves, regions), marks))
    })?;
    let mut whole = view_marks(&drawn.marks);
    if approximate_body && !whole.iter().any(|code| code == APPROXIMATE_BODY) {
        whole.push(APPROXIMATE_BODY.into());
    }
    let marked = !whole.is_empty();
    let (curves, regions) = drawn.value;
    let curves = curves
        .into_iter()
        .map(|(source, visibility, smooth, fitted, curve)| ViewCurve {
            curve: curve3(&curve),
            source,
            visible: visibility != Visibility::Hidden,
            uncertain: visibility == Visibility::Uncertain,
            smooth,
            approximate: fitted || visibility == Visibility::Uncertain || marked,
        })
        .collect();
    let regions = regions
        .into_iter()
        .filter_map(|loops| {
            let mut loops: Vec<Vec<ViewCurve>> = loops
                .into_iter()
                .map(|chain| {
                    chain
                        .into_iter()
                        .map(|(source, fitted, curve)| ViewCurve {
                            approximate: fitted || marked,
                            ..ViewCurve::new(curve, source, true)
                        })
                        .collect::<Vec<_>>()
                })
                .filter(|chain| !chain.is_empty())
                .collect();
            // Catallax does not order loops outer-first. The largest planar loop encloses the holes.
            let area =
                |curves: &[ViewCurve]| soliddraft_kernel_api::drawing::section::loop_area_vector(curves).length();
            loops.sort_by(|a, b| area(b).total_cmp(&area(a)));
            let mut loops = loops.into_iter();
            Some(CutRegion { outer: loops.next()?, holes: loops.collect() })
        })
        .collect();
    Ok(SectionView {
        curves: ViewCurves { catallax: true, approximate: whole, ..ViewCurves::new(curves, &frame) },
        regions,
    })
}

fn in_plane_face(
    model: &Model,
    face: catallax_topology::FaceId,
    in_plane: &BTreeSet<catallax_topology::EdgeId>,
) -> bool {
    let stored = model.face(face);
    matches!(model.geom().surface(stored.surface), Surface::Plane(_))
        && stored.loops.iter().all(|lp| match model.loop_(*lp) {
            Loop::Coedges(coedges) => coedges.iter().all(|c| in_plane.contains(&model.coedge(*c).edge)),
            _ => false,
        })
}

/// The exact or fitted curve of an edge, from its start to its end.
pub(super) fn edge_drawing(
    view: ModelBody<'_>,
    body: BodyId,
    edge: EdgeId,
    approximate_body: bool,
) -> KernelResult<ViewCurve> {
    let id = view.engine_edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
    let drawn =
        catallax("edge_curve", |dec| views::edge_drawing(view.model, view.body, id, dec).map_err(|q| q.refusal))?;
    let curve = ViewCurve {
        approximate: drawn.value.fit.is_some() || !drawn.marks.is_empty() || approximate_body,
        ..ViewCurve::new(curve3(&drawn.value.curve), CurveSource::Edge(edge), true)
    };
    Ok(curve)
}

/// A face's boundary loops as exact or fitted edge curves in travel order, outer loop
/// first.
pub(super) fn face_drawing_loops(
    view: ModelBody<'_>,
    body: BodyId,
    face: FaceId,
    approximate_body: bool,
) -> KernelResult<Vec<Vec<ViewCurve>>> {
    let id = view.engine_face(face).ok_or(KernelError::UnknownFace { body, face })?;
    let drawn =
        catallax("face_loops", |dec| views::face_drawing_loops(view.model, view.body, id, dec).map_err(|q| q.refusal))?;
    let marked = !view_marks(&drawn.marks).is_empty() || approximate_body;
    let mut loops: Vec<Vec<ViewCurve>> = drawn
        .value
        .iter()
        .map(|chain| {
            chain
                .iter()
                .map(|edge| {
                    let own = view.edge(edge.edge).ok_or_else(|| missing("edge"))?;
                    Ok(ViewCurve {
                        approximate: marked || edge.drawn.fit.is_some(),
                        ..ViewCurve::new(curve3(&edge.drawn.curve), CurveSource::Edge(own), true)
                    })
                })
                .collect::<KernelResult<Vec<_>>>()
        })
        .collect::<KernelResult<_>>()?;
    loops.retain(|chain| !chain.is_empty());
    // Catallax does not order loops outer-first. The largest planar loop encloses the holes.
    let area = |curves: &[ViewCurve]| soliddraft_kernel_api::drawing::section::loop_area_vector(curves).length();
    loops.sort_by(|a, b| area(b).total_cmp(&area(a)));
    Ok(loops)
}

/// Runs a Catallax drawing query on the request's allowance, or the application's when
/// there is none. A refusal, an exhausted allowance included, comes back as an error,
/// never as a mesh view.
fn catallax<T>(query: &str, run: impl FnOnce(&mut Decider) -> Result<Answer<T>, Refusal>) -> KernelResult<Answer<T>> {
    let within = || {
        let answer = crate::numerical(query, run);
        if catallax_numbers::current_operation_work().exhausted {
            return Err(Refusal::new("numbers.operation-budget", "operation work allowance exhausted"));
        }
        answer
    };
    let answer = crate::RequestPolicy::Query.run(within).0;
    answer.map_err(|refusal| crate::query_error(query, refusal))
}

/// The marks that make a whole answer approximate. A fitted curve's own marks are
/// shown on that curve instead.
pub(super) fn view_marks(marks: &MarkLog) -> Vec<String> {
    let codes: BTreeSet<&str> = marks
        .iter()
        .map(|mark| mark.code)
        .filter(|code| ![DRAWING_FIT_MARK, CONTOUR_FIT_MARK, VIEW_UNCERTAIN_MARK].contains(code))
        .collect();
    codes.into_iter().map(str::to_owned).collect()
}

pub(super) fn curve3(curve: &DrawingCurve) -> Curve3 {
    let v = |p: &[f64; 3]| Vec3::new(p[0], p[1], p[2]);
    match curve {
        DrawingCurve::Line { a, b } => Curve3::Line { a: v(a), b: v(b) },
        DrawingCurve::Arc { center, normal, x_axis, radius, start_deg, end_deg } => Curve3::Arc {
            center: v(center),
            normal: v(normal),
            x_axis: v(x_axis),
            radius: *radius,
            start_deg: *start_deg,
            end_deg: *end_deg,
        },
        DrawingCurve::Circle { center, normal, radius } => {
            Curve3::Circle { center: v(center), normal: v(normal), radius: *radius }
        }
        DrawingCurve::Nurbs { degree, knots, points, weights } => Curve3::Nurbs {
            degree: *degree as u32,
            knots: knots.iter().map(|knot| knot - knots[0]).collect(),
            points: points.iter().map(v).collect(),
            weights: weights.clone(),
        },
    }
}

fn exact(value: f64, what: &str) -> KernelResult<Rational> {
    Rational::from_f64_exact(value).ok_or_else(|| KernelError::InvalidInput(format!("the {what} is not finite")))
}

fn vector(v: Vec3, what: &str) -> KernelResult<RVector3> {
    let [x, y, z] = [v.x, v.y, v.z].map(|c| exact(c, what));
    let v = RVector3::new(x?, y?, z?);
    if v.is_zero() {
        return Err(KernelError::InvalidInput(format!("the {what} is zero")));
    }
    Ok(v)
}

/// A view direction as an exact vector, scaled so its largest component is one: the
/// isometric view's direction is then exactly (1, -1, 1).
pub(super) fn direction(v: Vec3) -> KernelResult<RVector3> {
    let v = vector(v, "view direction")?;
    let largest = [&v.x, &v.y, &v.z].into_iter().map(Rational::abs).max().expect("three components");
    let unit = |c: &Rational| c.checked_div(&largest).expect("the largest component is not zero");
    Ok(RVector3::new(unit(&v.x), unit(&v.y), unit(&v.z)))
}

/// The face on both sides of a seam.
pub(super) fn seam_face(model: &Model, edge: catallax_topology::EdgeId) -> KernelResult<catallax_topology::FaceId> {
    model.coedges_of_edge(edge).into_iter().find_map(|c| model.owner_of_coedge(c)).map(|(_, f)| f).ok_or_else(|| {
        KernelError::QueryFailed {
            query: "view_curves".into(),
            code: 0,
            message: "a seam of the view lies on no face".into(),
        }
    })
}

fn missing(what: &str) -> KernelError {
    KernelError::QueryFailed {
        query: "drawing".into(),
        code: 0,
        message: format!("a Catallax {what} of the view has no SolidDraft id"),
    }
}

#[cfg(test)]
mod marked_strokes {
    use super::*;

    #[test]
    fn an_undecided_stroke_is_drawn_and_marked() {
        let line = || Curve3::Line { a: Vec3::ZERO, b: Vec3::X };
        let curve =
            |visibility, approximate| stroke_curve(line(), CurveSource::Unknown, visibility, false, approximate);
        let undecided = curve(Visibility::Uncertain, false);
        assert!(undecided.visible && undecided.uncertain && undecided.approximate);
        for (visibility, seen) in [(Visibility::Visible, true), (Visibility::Hidden, false)] {
            let exact = curve(visibility, false);
            assert!(exact.visible == seen && !exact.uncertain && !exact.approximate);
            assert!(curve(visibility, true).approximate);
        }
    }
}
