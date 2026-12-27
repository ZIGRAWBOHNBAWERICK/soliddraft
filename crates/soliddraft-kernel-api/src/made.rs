//! Names for the faces and edges of a body that no part document names, such as a recipe's.
//!
//! A face is named by an operation and the part of it that made the face, which the kernel
//! reports as its [origins](crate::FaceInfo::origins), and an edge by the two faces it lies
//! between. Neither says where the face or edge is, so the names hold while the body changes
//! size. A role that points at another face or edge by its id, as a fillet's face at the edge
//! it rounds, is named by that one's name in turn: ids last no longer than a session. This is
//! the rule a part document names by; that one also knows its sketches.
//!
//! A name is given only where it finds its one face or edge, and finds nothing where it could
//! mean several.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{CurveKind, EdgeId, FaceId, FaceRole, Origin, SurfaceKind, Topology, Vec3, VertexId};

/// A face, by what made it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MadeFace {
    /// The operation and its part, such as `base/side 0.2`.
    pub face: String,
    /// Its surface, which must not change.
    pub surface: SurfaceKind,
    /// The way a flat face faces, which must not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<Vec3>,
}

/// An edge, by the faces it lies between.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MadeEdge {
    /// What made the two faces.
    pub faces: [String; 2],
    /// What made the faces at its ends, where the two meet along several edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ends: Vec<String>,
    /// Its curve, which must not change.
    pub curve: CurveKind,
}

impl Origin {
    /// The origin in words that mean the same in every build, or `None` when its role points
    /// at another face, edge or vertex by its id.
    pub fn lasting_name(&self) -> Option<String> {
        let role = match &self.role {
            FaceRole::Region => "region".to_owned(),
            FaceRole::StartCap => "start cap".to_owned(),
            FaceRole::EndCap => "end cap".to_owned(),
            FaceRole::Side { loop_index, segment, path: None } => format!("side {loop_index}.{segment}"),
            FaceRole::Side { loop_index, segment, path: Some(path) } => {
                format!("side {loop_index}.{segment} along {path}")
            }
            FaceRole::Envelope { path } => format!("join at {path}"),
            FaceRole::Hole { placement, part } => format!("hole {placement} {}", part.label().to_lowercase()),
            FaceRole::FeatureCopy { instance, source } => format!("copy {instance} of {source}"),
            FaceRole::Imported { key } => format!("imported {key}"),
            FaceRole::Other => "face".to_owned(),
            FaceRole::Cut => "cut".to_owned(),
            FaceRole::Blend { .. }
            | FaceRole::Corner { .. }
            | FaceRole::Offset { .. }
            | FaceRole::ShellRound { .. }
            | FaceRole::ShellCorner { .. }
            | FaceRole::Copy { .. }
            | FaceRole::Rim { .. } => return None,
        };
        Some(format!("{}/{role}", self.tag.as_str()))
    }
}

#[derive(Clone, Debug)]
struct Face {
    id: FaceId,
    /// One for each of its origins, in their order.
    names: Vec<Option<String>>,
    surface: SurfaceKind,
    normal: Option<Vec3>,
    /// Places in [`MadeNames::edges`].
    edges: Vec<usize>,
}

#[derive(Clone, Debug)]
struct Edge {
    id: EdgeId,
    curve: CurveKind,
    /// Places in [`MadeNames::faces`].
    faces: [usize; 2],
    between: Option<[String; 2]>,
    /// The other faces at its ends.
    ends: Vec<usize>,
}

/// The names of one body's faces and edges.
#[derive(Clone, Debug, Default)]
pub struct MadeNames {
    faces: Vec<Face>,
    edges: Vec<Edge>,
    /// The faces with each name: several where one was split.
    named: HashMap<String, Vec<usize>>,
    /// The faces round each vertex.
    round: HashMap<VertexId, Vec<usize>>,
}

impl MadeNames {
    /// Names what `topology` holds. `name` gives an origin's name.
    pub fn new(topology: &Topology, name: impl Fn(&Origin) -> Option<String>) -> MadeNames {
        let place: HashMap<FaceId, usize> = topology.faces.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
        let mut faces: Vec<Face> = topology
            .faces
            .iter()
            .map(|f| Face {
                id: f.id,
                names: f.origins.iter().map(&name).collect(),
                surface: f.surface,
                normal: f.normal,
                edges: Vec::new(),
            })
            .collect();
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, face) in faces.iter().enumerate() {
            for name in face.names.iter().flatten() {
                let with = named.entry(name.clone()).or_default();
                if !with.contains(&i) {
                    with.push(i);
                }
            }
        }
        let mut round: HashMap<VertexId, Vec<usize>> = HashMap::new();
        for edge in &topology.edges {
            for vertex in &edge.vertices {
                let near = round.entry(*vertex).or_default();
                for face in edge.faces.iter().filter_map(|f| place.get(f)) {
                    if !near.contains(face) {
                        near.push(*face);
                    }
                }
            }
        }
        let mut edges = Vec::new();
        for edge in &topology.edges {
            let [a, b] = edge.faces.as_slice() else { continue };
            let (Some(&a), Some(&b)) = (place.get(a), place.get(b)) else { continue };
            if a == b {
                continue;
            }
            // A face merged from several has all their names. The kernel says which two of
            // them this edge lay between.
            let pair = edge.construction_origins.as_ref().and_then(|[p, q]| {
                let on = |face: usize, origin: &Origin| topology.faces[face].origins.contains(origin);
                let there = (on(a, p) && on(b, q)) || (on(a, q) && on(b, p));
                if there { Some([name(p)?, name(q)?]) } else { None }
            });
            let first = |face: usize| faces[face].names.iter().flatten().next().cloned();
            let between = pair.or_else(|| Some([first(a)?, first(b)?])).map(|mut pair| {
                pair.sort();
                pair
            });
            let mut ends: Vec<usize> = edge.vertices.iter().filter_map(|v| round.get(v)).flatten().copied().collect();
            ends.retain(|face| ![a, b].contains(face));
            ends.sort_unstable();
            ends.dedup();
            for face in [a, b] {
                faces[face].edges.push(edges.len());
            }
            edges.push(Edge { id: edge.id, curve: edge.curve, faces: [a, b], between, ends });
        }
        MadeNames { faces, edges, named, round }
    }

    /// The edges between faces with the names `faces` that end at faces with the names `ends`.
    fn between(&self, faces: &[String; 2], ends: &[String]) -> Vec<usize> {
        let [Some(a), Some(b)] = faces.each_ref().map(|name| self.named.get(name)) else { return Vec::new() };
        let ends_at =
            |edge: &Edge, end: &String| self.named.get(end).is_some_and(|w| w.iter().any(|f| edge.ends.contains(f)));
        let mut found: Vec<usize> = a.iter().flat_map(|face| &self.faces[*face].edges).copied().collect();
        found.sort_unstable();
        found.dedup();
        found.retain(|&e| {
            let edge = &self.edges[e];
            let [p, q] = &edge.faces;
            ((a.contains(p) && b.contains(q)) || (a.contains(q) && b.contains(p)))
                && ends.iter().all(|end| ends_at(edge, end))
        });
        found
    }

    /// The name of a face, when it has one of its own.
    pub fn face(&self, id: FaceId) -> Option<MadeFace> {
        let face = self.faces.iter().find(|f| f.id == id)?;
        let name = face.names.iter().flatten().find(|name| self.named[*name].len() == 1)?;
        Some(MadeFace { face: name.clone(), surface: face.surface, normal: face.normal })
    }

    /// The name of an edge, when it has one of its own.
    pub fn edge(&self, id: EdgeId) -> Option<MadeEdge> {
        let place = self.edges.iter().position(|e| e.id == id)?;
        let edge = &self.edges[place];
        let faces = edge.between.clone()?;
        let named = |ends: Vec<String>| {
            (self.between(&faces, &ends) == [place]).then(|| MadeEdge { faces: faces.clone(), ends, curve: edge.curve })
        };
        named(Vec::new()).or_else(|| {
            let ends = edge.ends.iter().filter_map(|&face| self.faces[face].names.iter().flatten().next().cloned());
            let mut ends: Vec<String> = ends.collect();
            ends.sort();
            ends.dedup();
            named(ends)
        })
    }

    /// The face a name means now, if it still means one of the same kind that faces the same
    /// way.
    pub fn find_face(&self, name: &MadeFace) -> Option<FaceId> {
        let [face] = self.named.get(&name.face)?.as_slice() else { return None };
        let face = &self.faces[*face];
        let turned = matches!((face.normal, name.normal), (Some(a), Some(b)) if a.dot(b) < 1.0 - 1e-6);
        (face.surface == name.surface && !turned).then_some(face.id)
    }

    /// The edge a name means now, if it still means one of the same kind.
    pub fn find_edge(&self, name: &MadeEdge) -> Option<EdgeId> {
        let [edge] = self.between(&name.faces, &name.ends)[..] else { return None };
        let edge = &self.edges[edge];
        (edge.curve == name.curve).then_some(edge.id)
    }

    /// The role of a face that an operation made from a face, edge or vertex of this body, in
    /// words that mean the same in every build. `None` when that one has no name.
    pub fn role_from(&self, role: &FaceRole) -> Option<String> {
        let edge = |id: EdgeId| {
            let MadeEdge { faces: [a, b], ends, .. } = self.edge(id)?;
            let at = if ends.is_empty() { String::new() } else { format!(" at {}", ends.join(" and ")) };
            Some(format!("({a} and {b}{at})"))
        };
        let vertex = |id: VertexId| {
            let round =
                self.round.get(&id)?.iter().map(|&face| self.faces[face].names.iter().flatten().next().cloned());
            let mut names = round.collect::<Option<Vec<String>>>()?;
            names.sort();
            Some(format!("({})", names.join(" and ")))
        };
        let face = |id: FaceId, origin: u32| {
            self.faces.iter().find(|f| f.id == id)?.names.get(origin as usize)?.as_ref().map(|name| format!("({name})"))
        };
        Some(match *role {
            FaceRole::Blend { edge: id } => format!("blend of {}", edge(id)?),
            FaceRole::ShellRound { edge: id } => format!("round of {}", edge(id)?),
            FaceRole::Rim { edge: id } => format!("rim of {}", edge(id)?),
            FaceRole::Corner { vertex: id } => format!("corner of {}", vertex(id)?),
            FaceRole::ShellCorner { vertex: id } => format!("inner corner of {}", vertex(id)?),
            FaceRole::Offset { face: id, origin } => format!("wall of {}", face(id, origin)?),
            FaceRole::Copy { instance, face: id, origin } => format!("copy {instance} of {}", face(id, origin)?),
            _ => return None,
        })
    }
}
