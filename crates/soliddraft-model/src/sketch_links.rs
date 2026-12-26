//! Sketch curves that follow the part (see [`soliddraft_sketch::ModelLink`]): what a link
//! names, how its edge or outline is projected onto the sketch plane, and how a rebuild
//! moves the linked entities.
//!
//! A link names an edge, or a curved face whose outline it follows, by its persistent
//! name. Every rebuild of the sketch finds the source again in the body as it stands
//! before the sketch, projects it along the sketch's normal and moves the linked entities
//! there. Where they land is written into the saved sketch, so what a file holds, what a
//! suppressed or rolled back sketch holds and what Delink keeps is the shape last shown. A
//! source that is gone, or that now projects to another number or order of curves, leaves its
//! entities where they were and marks the link missing: the sketch still builds, and says
//! which curve lost its source.
//!
//! Only the projected entities are written. What hangs on them is solved from them at every
//! build, from where the user drew it, so the same source always gives the same shape.
//! Opening a file writes nothing: the first command does, and undoing that command puts the
//! file's own sketch back.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::drawing::{Curve3, CurveSource};
use soliddraft_kernel_api::{Plane, Vec3};
use soliddraft_sketch::{Entity, EntityId, EntityKind, LinkContext, ModelLink, ModelLinkKind, P2, Sketch, SplineMode};

use crate::document::Document;
use crate::feature::{Feature, FeatureId, FeatureKind};
use crate::reference::{self, EdgeRef, FaceRef, VertexRef, View};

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
    /// A corner of the part, for relations to name.
    Corner(VertexRef),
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
            ModelLinkKind::Corner => {
                serde_json::from_value(link.reference.clone()).map(Self::Corner).map_err(unreadable)
            }
            ModelLinkKind::Datum => Err("it is not geometry of this part".into()),
        }
    }

    /// The link that makes `entities` follow this source.
    pub fn link(&self, entities: Vec<EntityId>) -> ModelLink {
        let (kind, reference) = match self {
            Self::Edge(r) => (ModelLinkKind::Edge, serde_json::to_value(r)),
            Self::Silhouette(r) => (ModelLinkKind::Silhouette, serde_json::to_value(r)),
            Self::Corner(r) => (ModelLinkKind::Corner, serde_json::to_value(r)),
        };
        ModelLink {
            entities,
            kind,
            reference: reference.expect("persistent names serialise"),
            label: self.label(),
            attachment: false,
            context: None,
            missing: None,
        }
    }

    /// The source's name for people: the faces either side of an edge, the face, or the
    /// faces that meet at a corner.
    pub fn label(&self) -> String {
        match self {
            Self::Edge(r) => r.label.to_string(),
            Self::Silhouette(r) => r.label.clone(),
            Self::Corner(r) => r.label.clone(),
        }
    }

    /// The feature whose body holds the source.
    fn feature(&self) -> FeatureId {
        match self {
            Self::Edge(r) => r.faces[0].feature,
            Self::Silhouette(r) => r.feature,
            Self::Corner(r) => r.faces.first().map_or(FeatureId(0), |f| f.feature),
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

    /// `sketch` with each linked entity moved to where its source projects now, in the body as
    /// it stands before feature `end`; and the same sketch as it is shown: solved again, so
    /// geometry joined to the linked entities follows, and saying why a link lost its source.
    /// The entities of a lost link stay where they are.
    pub(crate) fn place_links(&self, sketch: &Sketch, plane: Plane, end: usize) -> (Sketch, Sketch) {
        let mut placed = sketch.clone();
        let mut missing = Vec::with_capacity(placed.links.len());
        for i in 0..placed.links.len() {
            // Another component's curves come from the copy the part keeps, also when the
            // component is lost.
            let context = placed.links[i].context.as_deref();
            let broken = context.and_then(|c| c.broken.clone());
            let projected = match context {
                Some(context) => Ok(project_context(context, &plane)),
                None => LinkSource::read(&placed.links[i]).and_then(|s| self.project_source(&s, plane, end)),
            };
            let lost = projected.and_then(|kinds| place_link(&mut placed, i, kinds)).err();
            missing.push(broken.or(lost));
        }
        let mut shown = placed.clone();
        for (link, missing) in shown.links.iter_mut().zip(missing) {
            link.missing = missing;
        }
        soliddraft_sketch::solve::solve(&mut shown, None, true);
        (placed, shown)
    }

    /// Writes where the builds placed the projected curves into the sketches that hold them,
    /// and into the definitions the configurations share. Returns true when a configured sketch
    /// came out otherwise than it was built, and is to be built again.
    fn keep_placed(&mut self) -> bool {
        if self.as_opened {
            return false;
        }
        let mut moved = false;
        for (f, built) in self.features.iter_mut().zip(&self.built).take(self.dirty) {
            if let FeatureKind::Sketch(s) = &mut f.kind
                && let Some(placed) = built.sketch.as_ref().and_then(|b| b.placed.as_ref())
            {
                moved |= copy_linked(placed, &mut s.sketch);
            }
        }
        if !moved || self.configurations.is_empty() {
            return false;
        }
        // A file opens only while the tree is what its shared definitions resolve to.
        self.configurations.place_links(&self.features);
        let Ok(resolved) = self.configurations.clone().validate(&mut self.values.clone(), &self.features) else {
            return false;
        };
        let mut again = false;
        for (i, now) in resolved.into_iter().enumerate() {
            let FeatureKind::Sketch(s) = &self.features[i].kind else { continue };
            if s.sketch.links.is_empty() || same_definition(&self.features[i].kind, &now.kind) {
                continue;
            }
            let free = |kind: &FeatureKind| match kind {
                FeatureKind::Sketch(s) => {
                    s.sketch.entities.iter().filter(|e| !s.sketch.is_linked(e.id)).cloned().collect::<Vec<Entity>>()
                }
                _ => Vec::new(),
            };
            let rebuild = free(&self.features[i].kind) != free(&now.kind);
            self.features[i].kind = now.kind;
            if rebuild {
                self.touch(i);
                again = true;
            }
        }
        again
    }

    /// Keeps the projected curves where the last rebuild placed them.
    pub(crate) fn settle_links(&mut self, rebuild: impl Fn(&mut Document)) {
        if self.keep_placed() {
            rebuild(self);
            self.keep_placed();
        }
    }

    /// The linked sketches as they stand, for undo.
    pub(crate) fn linked_state(&self) -> LinkedState {
        LinkedState {
            as_opened: self.as_opened,
            sketches: linked_sketches(&self.features),
            shared: linked_sketches(self.configurations.shared()),
        }
    }

    /// Puts the linked sketches back as `state` has them, to be built again.
    pub(crate) fn restore_links(&mut self, state: LinkedState) {
        if let Some(first) = self.put_links(state) {
            self.touch(first);
        }
    }

    /// Puts the linked sketches back as `state` has them, and returns the first that differed.
    /// After a refused command their builds still stand.
    pub(crate) fn put_links(&mut self, state: LinkedState) -> Option<usize> {
        let mut first = None;
        for (id, kind) in state.sketches {
            if let Some(i) = self.index_of(id)
                && !same_definition(&self.features[i].kind, &kind)
            {
                self.features[i].kind = kind;
                first = Some(first.map_or(i, |f: usize| f.min(i)));
            }
        }
        self.configurations.restore_links(state.shared);
        self.as_opened = state.as_opened;
        first
    }

    /// The first command on an opened part: from here on the part is the user's work, and its
    /// sketches hold their projected curves where they are shown. Its references by number take
    /// the names their faces have.
    pub(crate) fn leave_opened(&mut self) {
        if std::mem::take(&mut self.as_opened) {
            self.keep_placed();
            self.settle_numbers();
        }
    }

    fn project_source(&self, source: &LinkSource, plane: Plane, end: usize) -> Result<Vec<EntityKind>, String> {
        let feature = self.feature(source.feature()).ok_or("the feature that made it is gone")?;
        let body = self.body_at(feature.body, end).ok_or("there is no part body before the sketch")?;
        let topology = self.view_of(body).map_err(|_| "the part could not be read".to_owned())?;
        if let LinkSource::Corner(r) = source {
            let vertex = self.resolve_vertex(r, body).map_err(|repair| repair.message)?;
            let at = topology.vertex(vertex).ok_or("the part could not be read")?.position;
            return Ok(vec![project_point(at, &plane)]);
        }
        let names = self.name_map();
        let view = View { topology: &topology };
        let curves = match source {
            LinkSource::Corner(_) => unreachable!("a corner is a point"),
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
                _ => "the face has no outline seen along the sketch's normal".into(),
            });
        }
        Ok(kinds)
    }
}

/// The sketches with projected curves, as they stood before a command: undo puts them back
/// exactly, with the curves of a lost source where they then were.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct LinkedState {
    /// Whether the part was still as its file has it.
    as_opened: bool,
    sketches: Vec<(FeatureId, FeatureKind)>,
    /// The same sketches in the definitions the configurations share.
    shared: Vec<(FeatureId, FeatureKind)>,
}

impl LinkedState {
    /// Whether there was no sketch to put back.
    pub(crate) fn is_empty(&self) -> bool {
        self.sketches.is_empty() && self.shared.is_empty()
    }
}

fn linked_sketches(features: &[Feature]) -> Vec<(FeatureId, FeatureKind)> {
    let linked = |f: &&Feature| matches!(&f.kind, FeatureKind::Sketch(s) if !s.sketch.links.is_empty());
    features.iter().filter(linked).map(|f| (f.id, f.kind.clone())).collect()
}

/// Whether two definitions say the same, whatever the solver last said of them.
fn same_definition(a: &FeatureKind, b: &FeatureKind) -> bool {
    let (a, b) = (crate::exact::bytes(a), crate::exact::bytes(b));
    a.is_some() && a == b
}

/// Moves the projected curves of `to` to where `from` has them. Returns true when one moved.
pub(crate) fn copy_linked(from: &Sketch, to: &mut Sketch) -> bool {
    let linked: Vec<EntityId> = to.links.iter().flat_map(|l| l.entities.iter().copied()).collect();
    let mut moved = false;
    for id in linked {
        if let (Some(at), Some(e)) = (from.entity(id), to.entity_mut(id))
            && e.kind != at.kind
        {
            e.kind = at.kind.clone();
            moved = true;
        }
    }
    moved
}

/// The features without the positions of their projected curves, which a rebuild works out:
/// two parts that agree on this are the same part.
pub(crate) fn without_positions(features: &[Feature]) -> Cow<'_, [Feature]> {
    if linked_sketches(features).is_empty() {
        return Cow::Borrowed(features);
    }
    let mut out = features.to_vec();
    for f in &mut out {
        let FeatureKind::Sketch(s) = &mut f.kind else { continue };
        for id in s.sketch.links.iter().flat_map(|l| l.entities.clone()).collect::<Vec<_>>() {
            if let Some(e) = s.sketch.entity_mut(id) {
                e.kind = EntityKind::Point { p: P2::ZERO };
            }
        }
    }
    Cow::Owned(out)
}

/// Moves the entities of `sketch`'s link number `link` to `kinds`, what its source projects to
/// now. Refused, with nothing moved, when the source now gives another number of curves or lists
/// them in another order: the link is lost and keeps its last shape.
pub fn place_link(sketch: &mut Sketch, link: usize, kinds: Vec<EntityKind>) -> Result<(), String> {
    let entities = sketch.links[link].entities.clone();
    if kinds.is_empty() {
        return Err("it now projects to nothing on the sketch".into());
    }
    if kinds.len() != entities.len() {
        let s = if kinds.len() == 1 { "" } else { "s" };
        return Err(format!("it now gives {} curve{s}, not {}", kinds.len(), entities.len()));
    }
    let was: Vec<EntityKind> = entities.iter().filter_map(|e| sketch.entity(*e)).map(|e| e.kind.clone()).collect();
    if reordered(&was, &kinds) {
        return Err("it now gives its curves in another order".into());
    }
    for (entity, kind) in entities.into_iter().zip(kinds) {
        if let Some(e) = sketch.entity_mut(entity) {
            e.kind = kind;
        }
    }
    Ok(())
}

/// Whether `now` lists the curves of `was` in another order: the same kinds, or the same kinds
/// and sizes, dealt out differently. Taking it would trade the curves, and all that is drawn
/// from them, for one another. Curves alike in both cannot be told apart, and are taken as
/// their source lists them.
fn reordered(was: &[EntityKind], now: &[EntityKind]) -> bool {
    let kinds = |of: &[EntityKind]| of.iter().map(std::mem::discriminant).collect::<Vec<_>>();
    let size = |kind: &EntityKind| marks(kind).windows(2).map(|w| w[0].dist(w[1])).sum::<f64>();
    let alike = |a: &EntityKind, b: &EntityKind| {
        std::mem::discriminant(a) == std::mem::discriminant(b) && (size(a) - size(b)).abs() <= LENGTH
    };
    let dealt = |same: &dyn Fn(usize, usize) -> bool| {
        let mut left: Vec<usize> = (0..now.len()).collect();
        let all = (0..was.len()).all(|i| left.iter().position(|j| same(i, *j)).map(|at| left.remove(at)).is_some());
        all && !(0..was.len()).all(|i| same(i, i))
    };
    let (a, b) = (kinds(was), kinds(now));
    was.len() == now.len() && (dealt(&|i, j| a[i] == b[j]) || dealt(&|i, j| alike(&was[i], &now[j])))
}

/// Points along a curve that tell how large it is.
fn marks(kind: &EntityKind) -> Vec<P2> {
    let e = Entity { id: 0, kind: kind.clone(), construction: false };
    let last = e.point_count().saturating_sub(1);
    let at: Vec<usize> = match kind {
        EntityKind::Spline { .. } => vec![0, last / 2, last],
        _ => (0..=last).collect(),
    };
    let mut out: Vec<P2> = at.into_iter().filter_map(|i| e.point(i)).collect();
    if let EntityKind::Circle { center, radius } = kind {
        out.push(*center + P2::new(*radius, 0.0));
    }
    out
}

/// What the geometry a part keeps from another component projects to on `plane`, in the
/// plane's coordinates: its curves, then its points. A curve that projects to a point
/// gives nothing.
pub fn project_context(context: &LinkContext, plane: &Plane) -> Vec<EntityKind> {
    let points = context.points.iter().map(|p| project_point(*p, plane));
    context.curves.iter().filter_map(|curve| project_curve(curve, plane)).chain(points).collect()
}

/// `point` seen along `plane`'s normal, in the plane's coordinates.
pub fn project_point(point: Vec3, plane: &Plane) -> EntityKind {
    let d = point - plane.origin;
    EntityKind::Point { p: P2::new(d.dot(plane.x_dir), d.dot(plane.y_dir())) }
}

/// True when a sketch holds what only [`crate::file::PART_RELATIONS_FORMAT`] carries: an edge
/// or a corner of the part that relations name.
pub(crate) fn needs_format(features: &[Feature]) -> bool {
    let held = |l: &ModelLink| l.attachment || l.kind == ModelLinkKind::Corner;
    features.iter().any(|f| matches!(&f.kind, FeatureKind::Sketch(s) if s.sketch.links.iter().any(held)))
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
    fn a_reading_that_lists_the_curves_in_another_order_is_refused() {
        let line = |x: f64, y: f64| EntityKind::Line { a: P2::new(x, y), b: P2::new(x + 12.0, y) };
        let round = |x: f64, radius: f64| EntityKind::Circle { center: P2::new(x, 0.0), radius };
        // The two rounds of a ring, and a side with its rim, moved and then listed otherwise.
        for (was, moved) in [
            ([round(0.0, 4.0), round(0.0, 9.0)], [round(7.0, 4.0), round(7.0, 9.0)]),
            ([line(0.0, 4.0), round(0.0, 9.0)], [line(5.0, 6.0), round(5.0, 11.0)]),
        ] {
            let mut sketch = Sketch::new();
            let entities: Vec<EntityId> = was.into_iter().map(|kind| sketch.add(kind, false)).collect();
            sketch.links.push(ModelLink {
                entities: entities.clone(),
                kind: ModelLinkKind::Silhouette,
                reference: serde_json::Value::Null,
                label: String::new(),
                attachment: false,
                context: None,
                missing: None,
            });
            place_link(&mut sketch, 0, moved.to_vec()).unwrap();
            let before = sketch.entities.clone();
            let turned: Vec<EntityKind> = moved.iter().rev().cloned().collect();
            assert!(place_link(&mut sketch, 0, turned).unwrap_err().contains("another order"));
            assert!(place_link(&mut sketch, 0, moved[..1].to_vec()).unwrap_err().contains("1 curve, not 2"));
            assert!(place_link(&mut sketch, 0, Vec::new()).unwrap_err().contains("nothing"));
            assert_eq!(sketch.entities, before, "a refused reading moves nothing");
            // Growing is no change of order.
            place_link(&mut sketch, 0, vec![moved[0].clone(), round(7.0, 20.0)]).unwrap();
        }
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
