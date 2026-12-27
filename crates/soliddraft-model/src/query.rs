//! Finding faces and edges by what they are, on top of their saved origins.
//!
//! A query says where an entity comes from and how it lies: the top face of a feature,
//! every edge of a hole, the straight edges along Z. It reads the origins that
//! [`reference`](crate::reference) names entities by, so a face a later feature split, or
//! merged with another feature's, still belongs to the feature that made it, and the
//! same query finds the same entities after an earlier feature changes.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{Aabb, BodyId, CurveKind, EdgeId, FaceId, SurfaceKind, Topology, Vec3};

use crate::document::Document;
use crate::feature::FeatureId;
use crate::reference::{self, View};

/// How far from flat, or from the outermost, still counts, in millimetres.
const FLAT: f64 = 1e-4;

/// A side of the part, as the standard views name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// Every side.
    pub const ALL: [Side; 6] = [Side::Top, Side::Bottom, Side::Front, Side::Back, Side::Left, Side::Right];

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FaceQuery {
    /// Faces this feature made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<FeatureId>,
    /// Flat faces that face this way, and of those the outermost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// The surface's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
            let made: Option<HashSet<FaceId>> = query
                .feature
                .map(|f| reference::faces_of_feature(f, &View::new(&topology), &names).into_iter().collect());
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
            Some((info.faces.to_vec(), reference::end_faces(info, &View::new(&topology))))
        })
    }

    /// The edges a query finds, body by body in topology order.
    pub fn find_edges(&self, query: &EdgeQuery) -> Vec<EdgeId> {
        let names = self.name_map();
        let mut found = Vec::new();
        for (_, body) in self.live_bodies() {
            let Ok(topology) = self.view_of(body) else { continue };
            let made: Option<HashSet<FaceId>> = query
                .feature
                .map(|f| reference::faces_of_feature(f, &View::new(&topology), &names).into_iter().collect());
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
                    && made.as_ref().is_none_or(|made| edge.faces.iter().any(|face| made.contains(face)))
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

    /// The query that finds `face` and nothing else by what it is: the feature that made
    /// it with the side it faces, its surface, or both. `None` when none tells it apart.
    pub fn query_of_face(&self, face: FaceId) -> Option<FaceQuery> {
        let feature = Some(self.face_label(face)?.feature);
        let body = self.body_holding(|t| t.face(face).is_some())?;
        let topology = self.view_of(body).ok()?;
        let info = topology.face(face)?;
        let surface = Some(info.surface);
        let side = Side::ALL.into_iter().find(|s| info.normal.is_some_and(|n| n.dot(s.direction()) > 1.0 - 1e-9));
        [side.map(|_| FaceQuery { feature, side, surface: None }), Some(FaceQuery { feature, side: None, surface })]
            .into_iter()
            .flatten()
            .find(|query| self.find_faces(query) == [face])
    }

    /// What `edge` is: the queries of the two faces it separates, as its name is made of
    /// the names of both. `None` when a face is not told apart or the two share more edges.
    pub fn query_of_edge(&self, edge: EdgeId) -> Option<[FaceQuery; 2]> {
        let body = self.body_holding(|t| t.edge(edge).is_some())?;
        let topology = self.view_of(body).ok()?;
        let [a, b] = topology.edge(edge)?.faces[..] else { return None };
        let query = [self.query_of_face(a)?, self.query_of_face(b)?];
        (self.find_edge_between(&query) == Some(edge)).then_some(query)
    }

    /// The one edge between the one face each query finds.
    pub fn find_edge_between(&self, faces: &[FaceQuery; 2]) -> Option<EdgeId> {
        let [a, b] = faces.each_ref().map(|query| self.find_faces(query));
        let ([a], [b]) = (&a[..], &b[..]) else { return None };
        let around = |face: &FaceId| self.find_edges(&EdgeQuery { face: Some(*face), ..EdgeQuery::default() });
        let other: HashSet<EdgeId> = around(b).into_iter().collect();
        let shared: Vec<EdgeId> = around(a).into_iter().filter(|edge| other.contains(edge)).collect();
        if let [edge] = shared[..] { Some(edge) } else { None }
    }

    /// The live body whose topology `has` something.
    fn body_holding(&self, has: impl Fn(&Topology) -> bool) -> Option<BodyId> {
        self.live_bodies().into_iter().map(|(_, body)| body).find(|b| self.view_of(*b).is_ok_and(|t| has(&t)))
    }
}
