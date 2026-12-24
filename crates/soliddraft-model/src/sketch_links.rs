//! Sketch curves that follow the part (see [`soliddraft_sketch::ModelLink`]): what a link
//! names, how its edge or outline is projected onto the sketch plane, and how a rebuild
//! moves the linked entities.
//!
//! A link names an edge, or a curved face whose outline it follows, by its persistent
//! name. Every rebuild of the sketch finds the source again in the body as it stands
//! before the sketch, projects it along the sketch's normal and moves the linked entities
//! there. A source that is gone, or that now projects to a different number of curves,
//! leaves its entities where they were and marks the link missing: the sketch still
//! builds, and the sketch says which curve lost its source.

use soliddraft_kernel_api::drawing::{Curve3, CurveSource};
use soliddraft_kernel_api::{Plane, Vec3};
use soliddraft_sketch::{EntityId, EntityKind, LinkContext, ModelLink, ModelLinkKind, P2, Sketch, SplineMode};

use crate::document::Document;
use crate::feature::FeatureId;
use crate::reference::{self, EdgeRef, FaceRef, View};

/// The chord tolerance, in millimetres, of a projection that is neither a line, an arc nor
/// an ellipse: a fit spline through points of the projected curve this close together.
const SAMPLE_CHORD: f64 = 0.01;

/// How close to one the cosine between two normals is for them to count as parallel.
const PARALLEL: f64 = 1e-9;

/// The shortest projected size, in millimetres, that is still a curve and not a point.
const LENGTH: f64 = 1e-7;

/// What a link follows.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkSource {
    /// An edge of the part.
    Edge(EdgeRef),
    /// The outline of a curved face.
    Silhouette(FaceRef),
}

impl LinkSource {
    /// The source a saved link names.
    pub fn read(link: &ModelLink) -> Result<Self, String> {
        let unreadable = |_| "its saved name cannot be read".to_owned();
        match link.kind {
            ModelLinkKind::Edge => serde_json::from_value(link.reference.clone()).map(Self::Edge).map_err(unreadable),
            ModelLinkKind::Silhouette => {
                serde_json::from_value(link.reference.clone()).map(Self::Silhouette).map_err(unreadable)
            }
            ModelLinkKind::Datum => Err("it is not geometry of this part".into()),
        }
    }

    /// The link that makes `entities` follow this source.
    pub fn link(&self, entities: Vec<EntityId>) -> ModelLink {
        let (kind, reference) = match self {
            Self::Edge(r) => (ModelLinkKind::Edge, serde_json::to_value(r)),
            Self::Silhouette(r) => (ModelLinkKind::Silhouette, serde_json::to_value(r)),
        };
        ModelLink {
            entities,
            kind,
            reference: reference.expect("persistent names serialise"),
            label: self.label(),
            context: None,
            missing: None,
        }
    }

    /// The source's name for people: the faces either side of an edge, or the face.
    pub fn label(&self) -> String {
        match self {
            Self::Edge(r) => r.label.to_string(),
            Self::Silhouette(r) => r.label.clone(),
        }
    }

    /// The feature whose body holds the source.
    fn feature(&self) -> FeatureId {
        match self {
            Self::Edge(r) => r.faces[0].feature,
            Self::Silhouette(r) => r.feature,
        }
    }
}

impl Document {
    /// What `source` projects to on the sketch `sketch`, in the sketch's coordinates, from
    /// the part as it stands before the sketch: the entities a new link starts with.
    pub fn link_curves(&self, sketch: FeatureId, source: &LinkSource) -> Result<Vec<EntityKind>, String> {
        let plane = self.built_sketch(sketch).map(|b| b.plane).ok_or("the sketch has no plane yet")?;
        let end = self.index_of(sketch).ok_or("the sketch is not in the part")?;
        self.project_source(source, plane, end)
    }

    /// The sketch feature `id`'s `sketch` with each linked entity moved to where its source
    /// projects now, in the body as it stands before feature `end`, and solved again so
    /// geometry joined to the linked entities follows. A link whose source is gone keeps its
    /// entities where the last rebuild that found it put them, and says why.
    pub(crate) fn refresh_links(&self, id: FeatureId, sketch: &Sketch, plane: Plane, end: usize) -> Sketch {
        let mut out = sketch.clone();
        let last = self.linked_shapes.get(&id);
        for i in 0..out.links.len() {
            // Another component's curves come from the copy the part keeps, also when the
            // component is lost.
            let context = out.links[i].context.as_deref();
            let projected = match context {
                Some(context) => Ok(project_context(context, &plane)),
                None => LinkSource::read(&out.links[i]).and_then(|s| self.project_source(&s, plane, end)),
            };
            let entities = out.links[i].entities.clone();
            let (kinds, missing) = match projected {
                Ok(kinds) if kinds.len() == entities.len() => (kinds, context.and_then(|c| c.broken.clone())),
                Ok(kinds) => (Vec::new(), Some(format!("it now gives {} curves, not {}", kinds.len(), entities.len()))),
                Err(why) => (Vec::new(), Some(why)),
            };
            let kinds = if missing.is_some() && kinds.is_empty() {
                // The curves stay where the last rebuild that found the source put them; in
                // a part opened since, where the sketch was saved.
                entities.iter().filter_map(|e| last.and_then(|s| s.entity(*e)).map(|e| e.kind.clone())).collect()
            } else {
                kinds
            };
            if kinds.len() == entities.len() {
                for (entity, kind) in entities.into_iter().zip(kinds) {
                    if let Some(e) = out.entity_mut(entity) {
                        e.kind = kind;
                    }
                }
            }
            out.links[i].missing = missing;
        }
        soliddraft_sketch::solve::solve(&mut out, None, true);
        out
    }

    fn project_source(&self, source: &LinkSource, plane: Plane, end: usize) -> Result<Vec<EntityKind>, String> {
        let feature = self.feature(source.feature()).ok_or("the feature that made it is gone")?;
        let body = self.body_at(feature.body, end).ok_or("there is no part body before the sketch")?;
        let topology = self.view_of(body).map_err(|_| "the part could not be read".to_owned())?;
        let names = self.name_map();
        let view = View { topology: &topology };
        let curves = match source {
            LinkSource::Edge(r) => {
                let edge = reference::resolve_edge(r, &view, &names).map_err(|u| u.message)?;
                vec![self.kernel.edge_curve(body, edge).map_err(|_| "its edge could not be read".to_owned())?]
            }
            LinkSource::Silhouette(r) => {
                let faces = reference::resolve_faces(r, &view, &names).map_err(|u| u.message)?;
                let outline = self
                    .kernel
                    .silhouette_curves(body, plane.normal)
                    .map_err(|_| "its outline could not be found from this side".to_owned())?;
                outline
                    .into_iter()
                    .filter(|c| matches!(c.source, CurveSource::Silhouette(f) if faces.contains(&f)))
                    .map(|c| c.curve)
                    .collect()
            }
        };
        let kinds: Vec<EntityKind> = curves.iter().filter_map(|c| project_curve(c, &plane)).collect();
        if kinds.is_empty() {
            return Err(match source {
                LinkSource::Edge(_) => "the edge runs along the sketch's normal, so it projects to nothing".into(),
                LinkSource::Silhouette(_) => "the face has no outline seen along the sketch's normal".into(),
            });
        }
        Ok(kinds)
    }
}

/// What the geometry a part keeps from another component projects to on `plane`, in the
/// plane's coordinates: its curves, then its points. A curve that projects to a point
/// gives nothing.
pub fn project_context(context: &LinkContext, plane: &Plane) -> Vec<EntityKind> {
    let points = context.points.iter().map(|p| {
        let d = *p - plane.origin;
        EntityKind::Point { p: P2::new(d.dot(plane.x_dir), d.dot(plane.y_dir())) }
    });
    context.curves.iter().filter_map(|curve| project_curve(curve, plane)).chain(points).collect()
}

/// `curve` seen along `plane`'s normal, in the plane's coordinates: a line, circle, arc,
/// ellipse or partial ellipse where the projection is one, otherwise a fit spline within
/// [`SAMPLE_CHORD`] of it. `None` for a curve that projects to a point.
pub fn project_curve(curve: &Curve3, plane: &Plane) -> Option<EntityKind> {
    let y = plane.y_dir();
    let at = |p: Vec3| {
        let d = p - plane.origin;
        P2::new(d.dot(plane.x_dir), d.dot(y))
    };
    let along = |v: Vec3| P2::new(v.dot(plane.x_dir), v.dot(y));
    // A spline the kernel uses for a line or an arc projects as that line or arc.
    let curve = curve.simplified(1e-7);
    // A circle, or an arc from `start` to `end` degrees about `normal` from `x_axis`.
    let circle = |center: Vec3, normal: Vec3, x_axis: Vec3, radius: f64, arc: Option<(f64, f64)>| {
        let y_axis = normal.cross(x_axis);
        let point = |deg: f64| {
            let t = deg.to_radians();
            center + (x_axis * t.cos() + y_axis * t.sin()) * radius
        };
        let cos = normal.dot(plane.normal);
        // An arc runs counter-clockwise about its normal; seen from the other side of the
        // sketch it runs clockwise, so its ends swap.
        let ends =
            arc.map(|(s, e)| if cos > 0.0 { (at(point(s)), at(point(e))) } else { (at(point(e)), at(point(s))) });
        let c = at(center);
        if cos.abs() >= 1.0 - PARALLEL {
            return Some(match ends {
                None => EntityKind::Circle { center: c, radius },
                Some((start, end)) => EntityKind::Arc { center: c, start, end },
            });
        }
        // The diameter across the sketch's normal keeps its length; the one along it
        // shortens by the cosine.
        let across = plane.normal.cross(normal).normalized()?;
        let axis = along(across).normalized();
        let minor = radius * cos.abs();
        if minor < LENGTH {
            // Seen edge on: the stretch the curve covers across the normal. Its reach
            // along `across` is r cos(t - phi), extreme at phi and phi + 180 degrees.
            let phi = across.dot(y_axis).atan2(across.dot(x_axis)).to_degrees();
            let (s, e) = arc.unwrap_or((0.0, 360.0));
            let mut reach = vec![s, e];
            for half in [0.0, 180.0] {
                let t = s + (phi + half - s).rem_euclid(360.0);
                if t <= e {
                    reach.push(t);
                }
            }
            let reach: Vec<f64> = reach.into_iter().map(|t| radius * (t - phi).to_radians().cos()).collect();
            let (lo, hi) =
                reach.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
            return (hi - lo >= LENGTH).then(|| EntityKind::Line { a: c + axis.scale(lo), b: c + axis.scale(hi) });
        }
        let (major, minor) = (c + axis.scale(radius), c + axis.perp().scale(minor));
        Some(match ends {
            None => EntityKind::Ellipse { center: c, major, minor },
            Some((start, end)) => EntityKind::EllipticArc { center: c, major, minor, start, end },
        })
    };
    let shaped = match &curve {
        Curve3::Line { a, b } => {
            let (a, b) = (at(*a), at(*b));
            (a.dist(b) >= LENGTH).then_some(EntityKind::Line { a, b })
        }
        Curve3::Circle { center, normal, radius } => {
            circle(*center, *normal, soliddraft_kernel_api::drawing::perpendicular(*normal), *radius, None)
        }
        Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => {
            let full = end_deg - start_deg >= 360.0 - 1e-9;
            circle(*center, *normal, *x_axis, *radius, (!full).then_some((*start_deg, *end_deg)))
        }
        Curve3::Nurbs { .. } | Curve3::Polyline { .. } => None,
    };
    shaped.or_else(|| sampled(&curve, at))
}

/// A projected curve from points along it: a line when it is seen edge on, otherwise a
/// fit spline through the points. `None` when every point projects to the same place.
fn sampled(curve: &Curve3, at: impl Fn(Vec3) -> P2) -> Option<EntityKind> {
    let mut points: Vec<P2> = Vec::new();
    for p in curve.sample(SAMPLE_CHORD).into_iter().map(at) {
        if points.last().is_none_or(|q| q.dist(p) >= SAMPLE_CHORD) {
            points.push(p);
        }
    }
    let first = *points.first()?;
    let far = points.iter().copied().max_by(|a, b| a.dist(first).total_cmp(&b.dist(first)))?;
    if far.dist(first) < LENGTH {
        return None;
    }
    let dir = (far - first).normalized();
    let off_line = points.iter().any(|p| (*p - first).cross(dir).abs() > LENGTH.max(1e-9 * far.dist(first)));
    if !off_line {
        // Seen edge on, the curve covers the stretch between its extreme points.
        let t = |p: &P2| (*p - first).dot(dir);
        let lo = points.iter().copied().min_by(|a, b| t(a).total_cmp(&t(b)))?;
        let hi = points.iter().copied().max_by(|a, b| t(a).total_cmp(&t(b)))?;
        return Some(EntityKind::Line { a: lo, b: hi });
    }
    if points.len() == 2 {
        return Some(EntityKind::Line { a: points[0], b: points[1] });
    }
    Some(EntityKind::Spline { mode: SplineMode::Fit, points })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tilted(degrees: f64) -> Plane {
        let t = degrees.to_radians();
        Plane { origin: Vec3::ZERO, normal: Vec3::new(0.0, -t.sin(), t.cos()), x_dir: Vec3::X }
    }

    #[test]
    fn a_circle_seen_obliquely_is_an_ellipse_and_edge_on_a_line() {
        let circle = Curve3::Circle { center: Vec3::new(5.0, 0.0, 0.0), normal: Vec3::Z, radius: 10.0 };
        let Some(EntityKind::Circle { center, radius }) = project_curve(&circle, &Plane::XY) else { panic!() };
        assert!(center.dist(P2::new(5.0, 0.0)) < 1e-12 && radius == 10.0);
        let Some(EntityKind::Ellipse { center, major, minor }) = project_curve(&circle, &tilted(60.0)) else {
            panic!()
        };
        assert!((center.dist(major) - 10.0).abs() < 1e-9 && (center.dist(minor) - 5.0).abs() < 1e-9);
        let edge_on = Plane { origin: Vec3::ZERO, normal: -Vec3::Y, x_dir: Vec3::X };
        let Some(EntityKind::Line { a, b }) = project_curve(&circle, &edge_on) else { panic!() };
        assert!((a.dist(b) - 20.0).abs() < 1e-6, "{a:?} {b:?}");
    }

    #[test]
    fn an_arc_seen_from_behind_keeps_its_ends_counter_clockwise() {
        let arc = Curve3::Arc {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            x_axis: Vec3::X,
            radius: 4.0,
            start_deg: 0.0,
            end_deg: 90.0,
        };
        let below = Plane { origin: Vec3::ZERO, normal: -Vec3::Z, x_dir: Vec3::X };
        let Some(EntityKind::Arc { start, end, .. }) = project_curve(&arc, &below) else { panic!() };
        // Seen from below, the quarter from +X to +Y runs clockwise: from (0, -4) to (4, 0).
        assert!(start.dist(P2::new(0.0, -4.0)) < 1e-12 && end.dist(P2::new(4.0, 0.0)) < 1e-12);
        let along = Curve3::Line { a: Vec3::ZERO, b: Vec3::new(0.0, 0.0, 9.0) };
        assert!(project_curve(&along, &Plane::XY).is_none());
    }
}
