//! Finding faces and edges by what they are, on top of their saved origins.
//!
//! A query says where an entity comes from and how it lies: the top face of a feature,
//! every edge of a hole, the straight edges along Z. It reads the origins that
//! [`reference`](crate::reference) names entities by, so a face a later feature split, or
//! merged with another feature's, still belongs to the feature that made it, and the
//! same query finds the same entities after an earlier feature changes.

use soliddraft_kernel_api::{Aabb, CurveKind, EdgeId, FaceId, SurfaceKind, Vec3};

use crate::document::Document;
use crate::feature::FeatureId;
use crate::reference::{self, View};

/// How far from flat, or from the outermost, still counts, in millimetres.
const FLAT: f64 = 1e-4;

/// A side of the part, as the standard views name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// +Z.
    Top,
    /// -Z.
    Bottom,
    /// -Y, toward the viewer of the Front view.
    Front,
    /// +Y.
    Back,
    /// -X.
    Left,
    /// +X.
    Right,
}

impl Side {
    /// The way the side faces.
    pub fn direction(self) -> Vec3 {
        match self {
            Side::Top => Vec3::new(0.0, 0.0, 1.0),
            Side::Bottom => Vec3::new(0.0, 0.0, -1.0),
            Side::Front => Vec3::new(0.0, -1.0, 0.0),
            Side::Back => Vec3::new(0.0, 1.0, 0.0),
            Side::Left => Vec3::new(-1.0, 0.0, 0.0),
            Side::Right => Vec3::new(1.0, 0.0, 0.0),
        }
    }

    /// The least and greatest reach of a box this way.
    fn reach(self, bbox: &Aabb) -> (f64, f64) {
        let (a, b) = (bbox.min.dot(self.direction()), bbox.max.dot(self.direction()));
        (a.min(b), a.max(b))
    }
}

/// Which faces to find. Every part that is set must hold.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceQuery {
    /// Faces this feature made.
    pub feature: Option<FeatureId>,
    /// Flat faces that face this way, and of those the outermost.
    pub side: Option<Side>,
    /// The surface's type.
    pub surface: Option<SurfaceKind>,
}

/// Which edges to find. Every part that is set must hold. The seam of a round face, where
/// it meets itself, is never one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeQuery {
    /// Edges around the faces this feature made.
    pub feature: Option<FeatureId>,
    /// Edges around this face.
    pub face: Option<FaceId>,
    /// Edges that lie flat on the outermost level this way.
    pub side: Option<Side>,
    /// The curve's type.
    pub curve: Option<CurveKind>,
    /// Straight edges along the axis this side faces.
    pub along: Option<Side>,
}

/// Keeps the entities at the greatest height, and drops the heights.
fn outermost<T>(found: Vec<(T, f64)>) -> Vec<T> {
    let top = found.iter().map(|(_, height)| *height).fold(f64::NEG_INFINITY, f64::max);
    found.into_iter().filter(|(_, height)| *height >= top - FLAT).map(|(id, _)| id).collect()
}

impl Document {
    /// The faces a query finds, body by body in topology order.
    pub fn find_faces(&self, query: &FaceQuery) -> Vec<FaceId> {
        let names = self.name_map();
        let mut found = Vec::new();
        for (_, body) in self.live_bodies() {
            let Ok(topology) = self.view_of(body) else { continue };
            let made = query.feature.map(|f| reference::faces_of_feature(f, &View { topology: &topology }, &names));
            for face in &topology.faces {
                let faces = |side: Side| face.normal.is_some_and(|n| n.dot(side.direction()) > 1.0 - 1e-9);
                if made.as_ref().is_none_or(|made| made.contains(&face.id))
                    && query.surface.is_none_or(|surface| surface == face.surface)
                    && query.side.is_none_or(faces)
                {
                    found.push((face.id, query.side.map_or(0.0, |side| face.centroid.dot(side.direction()))));
                }
            }
        }
        outermost(found)
    }

    /// The faces an edge separates, and the others that meet its ends.
    pub fn edge_faces(&self, edge: EdgeId) -> Option<(Vec<FaceId>, Vec<FaceId>)> {
        self.live_bodies().into_iter().find_map(|(_, body)| {
            let topology = self.view_of(body).ok()?;
            let info = topology.edge(edge)?;
            Some((info.faces.to_vec(), reference::end_faces(info, &View { topology: &topology })))
        })
    }

    /// The edges a query finds, body by body in topology order.
    pub fn find_edges(&self, query: &EdgeQuery) -> Vec<EdgeId> {
        let names = self.name_map();
        let mut found = Vec::new();
        for (_, body) in self.live_bodies() {
            let Ok(topology) = self.view_of(body) else { continue };
            let made = query.feature.map(|f| reference::faces_of_feature(f, &View { topology: &topology }, &names));
            // A round wall can come in halves: two faces of one origin, with a seam between.
            // Two flat faces of one origin are pieces of a divided face, and the edge between
            // them is one the part really has.
            let seam = |faces: &[FaceId]| match faces {
                [a, b] if a == b => true,
                [a, b] => match (topology.face(*a), topology.face(*b)) {
                    (Some(a), Some(b)) => a.normal.is_none() && !a.origins.is_empty() && a.origins == b.origins,
                    _ => false,
                },
                _ => false,
            };
            for edge in &topology.edges {
                let around = |face: &FaceId| edge.faces.contains(face);
                let straight_along = |side: Side| {
                    let (low, high) = side.reach(&edge.bbox);
                    edge.curve == CurveKind::Line && (high - low - edge.length).abs() <= FLAT
                };
                // On a flat face that faces this way or the other, or level by itself.
                let level = query.side.map(|side| {
                    let faces = edge.faces.iter().filter_map(|face| topology.face(*face));
                    let across = |n: Vec3| n.dot(side.direction()).abs() > 1.0 - 1e-9;
                    faces
                        .filter(|face| face.normal.is_some_and(across))
                        .map(|face| face.centroid.dot(side.direction()))
                        .next()
                        .map_or_else(|| side.reach(&edge.bbox), |height| (height, height))
                });
                if !seam(&edge.faces)
                    && made.as_ref().is_none_or(|made| made.iter().any(around))
                    && query.face.as_ref().is_none_or(around)
                    && query.curve.is_none_or(|curve| curve == edge.curve)
                    && query.along.is_none_or(straight_along)
                    && level.is_none_or(|(low, high)| high - low <= FLAT)
                {
                    found.push((edge.id, level.map_or(0.0, |(_, high)| high)));
                }
            }
        }
        outermost(found)
    }
}
