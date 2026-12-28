//! The round holes of a part, each with its walls along one axis and the flat faces square
//! to it, read from the shape and not from the features that made it.

use std::collections::HashMap;
use std::sync::Arc;

use glam::DVec3;
use soliddraft_document::{ConfigurationId, ContentHash, DocumentId};
use soliddraft_kernel_api::recognition::{CompoundHead, Recognised, StageFound};
use soliddraft_kernel_api::{
    BodyId, EdgeId, EnclosedSupport, FaceId, Kernel, SupportBounds, SupportEntity, Topology, Vec3,
};
use soliddraft_model::Document as PartDocument;
use soliddraft_model::thread::ThreadedWall;

use crate::mates::solver::{nearest, rational};

/// How far a face's normal may lean from a hole's axis and the face still be square to it.
const SQUARE: f64 = 1e-6;

/// A part as its holes were read: which one, its revision and its configuration.
pub(crate) type PartRead = (DocumentId, ContentHash, Option<ConfigurationId>);

/// The holes read so far.
pub(crate) type Bores = HashMap<PartRead, Arc<Vec<Bore>>>;

/// One round hole. Positions are millimetres along `direction` from `point`, in the part's
/// own frame.
#[derive(Clone, Debug)]
pub(crate) struct Bore {
    pub point: DVec3,
    pub direction: DVec3,
    /// Its narrowest wall, which a screw is centred on.
    pub wall: FaceId,
    pub diameter: f64,
    /// From its first mouth to its last, heads included.
    pub reach: [f64; 2],
    /// Whether it is known to open at either end.
    pub open: [bool; 2],
    /// Whether one of its ends could not be read, so that it may go through or not.
    pub end_unknown: bool,
    pub flats: Vec<Flat>,
    /// The wall that would hold a screw: the one the part says is threaded, else the narrowest.
    pub core: Core,
    /// The thread the part says it has.
    pub thread: Option<Marked>,
    /// Every face of its walls.
    pub faces: Vec<FaceId>,
    /// The edges of those faces.
    pub edges: Vec<EdgeId>,
}

/// The wall of a hole that holds a screw by its thread. Heads and other stages are no part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Core {
    pub width: f64,
    /// Where it starts and ends.
    pub at: [f64; 2],
    /// The same with the cones beside it, which a thread runs out through.
    pub leads: [f64; 2],
}

/// A thread the part says a hole has.
#[derive(Clone, Debug)]
pub(crate) struct Marked {
    pub size: f64,
    pub pitch: f64,
    pub at: [f64; 2],
    /// What a drawing calls it.
    pub name: String,
    /// Whether it is an ISO metric thread.
    pub metric: bool,
}

/// A flat face round the hole and square to it: a mouth or the floor of a counterbore.
#[derive(Clone, Debug)]
pub(crate) struct Flat {
    pub face: FaceId,
    pub at: f64,
    /// Whether it looks along the hole's direction, or against it.
    pub along: bool,
    /// How wide the hole is behind the face, where the screw goes on.
    pub under: f64,
    /// How wide it is in front of the face, or none where nothing stands round it.
    pub room: Option<f64>,
}

pub(super) fn dvec(v: Vec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// A hole's walls as the finder lists them.
struct Walls {
    /// The narrowest first: its faces, its width at its mouth and whether it is a cone.
    walls: Vec<(Vec<FaceId>, f64, bool)>,
    /// None when it is not known.
    through: Option<bool>,
}

fn listed(found: Recognised) -> Vec<Walls> {
    // A tapered hole takes a pin or a plug of its taper, and no screw.
    let plain = found.holes.into_iter().filter(|h| !h.tapered);
    let plain = plain.map(|h| Walls { walls: vec![(h.faces, h.diameter, false)], through: h.through });
    let compound = found.compound_holes.into_iter().map(|h| Walls {
        walls: vec![
            (h.pilot_faces, h.pilot_diameter, false),
            (h.head_faces, h.head_diameter, matches!(h.head, CompoundHead::Countersink { .. })),
        ],
        through: Some(h.through),
    });
    let stepped = found.stepped_holes.into_iter().map(|h| {
        let mut walls = vec![(h.core_faces, h.core_diameter, false)];
        walls.extend(h.ends.into_iter().flat_map(|end| end.stages).map(|stage| {
            let (StageFound::Bore { diameter, .. } | StageFound::Cone { diameter, .. }) = stage.shape;
            (stage.faces, diameter, matches!(stage.shape, StageFound::Cone { .. }))
        }));
        Walls { walls, through: Some(h.through) }
    });
    plain.chain(compound).chain(stepped).collect()
}

/// The stretch of the axis the edges of `faces` cover.
fn reach(topology: &Topology, faces: &[FaceId], along: impl Fn(Vec3) -> f64) -> [f64; 2] {
    let mut out = [f64::INFINITY, f64::NEG_INFINITY];
    let edges = faces.iter().filter_map(|f| topology.face(*f)).flat_map(|f| &f.edges);
    for edge in edges.filter_map(|e| topology.edge(*e)) {
        let ends = edge.vertices.iter().filter_map(|v| topology.vertices.iter().find(|x| x.id == *v));
        for t in ends.map(|v| along(v.position)).chain([along(edge.midpoint)]) {
            out = [out[0].min(t), out[1].max(t)];
        }
    }
    out
}

/// What the faces of a body are to a hole, asked for once each: what a mate would hold them by,
/// so that a hole is only read where a screw can be mated.
struct Faces<'a> {
    kernel: &'a dyn Kernel,
    body: BodyId,
    topology: Topology,
    read: HashMap<FaceId, Option<EnclosedSupport>>,
}

fn middle(b: &SupportBounds) -> Option<f64> {
    Some((nearest(&rational(&b.lo)?) + nearest(&rational(&b.hi)?)) / 2.0)
}

fn middles(b: &[SupportBounds; 3]) -> Option<DVec3> {
    Some(DVec3::new(middle(&b[0])?, middle(&b[1])?, middle(&b[2])?))
}

impl Faces<'_> {
    fn support(&mut self, face: FaceId) -> Option<&EnclosedSupport> {
        let (kernel, body) = (self.kernel, self.body);
        let read = || kernel.entity_support_enclosed(body, SupportEntity::Face(face)).ok();
        self.read.entry(face).or_insert_with(read).as_ref()
    }

    /// The axis of a round face: a point of it and its direction.
    fn axis(&mut self, face: FaceId) -> Option<(DVec3, DVec3)> {
        match self.support(face)? {
            EnclosedSupport::Axis { direction, through, .. } => {
                Some((middles(through)?, middles(direction)?.try_normalize()?))
            }
            _ => None,
        }
    }

    /// The plane of a flat face: a point of it and the way it looks.
    fn plane(&mut self, face: FaceId) -> Option<(DVec3, DVec3)> {
        match self.support(face)? {
            EnclosedSupport::Plane { normal, through } => Some((middles(through)?, middles(normal)?.try_normalize()?)),
            _ => None,
        }
    }
}

/// One wall of a hole and the stretch of the axis it covers.
struct Wall {
    faces: Vec<FaceId>,
    width: f64,
    cone: bool,
    at: [f64; 2],
}

/// The flat faces that share an edge with a wall and are square to the axis.
fn flats(faces_of: &mut Faces, walls: &[Wall], point: DVec3, direction: DVec3) -> Vec<Flat> {
    let mut out: Vec<Flat> = Vec::new();
    for Wall { faces, width, at: [low, high], .. } in walls {
        let topology = &faces_of.topology;
        let edges = faces.iter().filter_map(|f| topology.face(*f)).flat_map(|f| &f.edges);
        let beside: Vec<FaceId> = edges.filter_map(|e| topology.edge(*e)).flat_map(|e| e.faces.clone()).collect();
        for face in beside {
            let Some((on, normal)) = faces_of.plane(face) else { continue };
            let lean = normal.dot(direction);
            if lean.abs() < 1.0 - SQUARE {
                continue;
            }
            let (along, at) = (lean > 0.0, (on - point).dot(direction));
            // The wall lies behind the face, where a screw through it goes on, or stands in
            // front of it, round what sits on it.
            let behind = ((low + high) / 2.0 > at) != along;
            let there = out.iter().position(|f| f.face == face && (f.at - at).abs() < 1e-9);
            let i = there.unwrap_or_else(|| {
                out.push(Flat { face, at, along, under: 0.0, room: None });
                out.len() - 1
            });
            if behind {
                out[i].under = out[i].under.max(*width);
            } else {
                out[i].room = Some(out[i].room.map_or(*width, |room| room.min(*width)));
            }
        }
    }
    // The floor of a blind hole has nothing behind it for a screw to go into.
    out.retain(|f| f.under > 0.0);
    out
}

/// Every round hole of `part`, or why they cannot be read.
pub(crate) fn read(part: &PartDocument) -> Result<Vec<Bore>, String> {
    let threads = part.threaded_walls();
    let kernel = part.kernel();
    let mut out = Vec::new();
    for (_, body) in part.live_bodies() {
        let found = kernel.recognise(body).map_err(|e| e.to_string())?;
        let holes = listed(found);
        if holes.is_empty() {
            continue;
        }
        let topology = kernel.topology(body).map_err(|e| e.to_string())?;
        let mut faces = Faces { kernel: kernel.as_ref(), body, topology, read: HashMap::new() };
        out.extend(holes.into_iter().filter_map(|hole| bore(hole, &mut faces, &threads)));
    }
    Ok(out)
}

fn bore(hole: Walls, of: &mut Faces, threads: &[ThreadedWall]) -> Option<Bore> {
    let (narrowest, diameter, _) = hole.walls.first()?;
    let (wall, diameter) = (*narrowest.first()?, *diameter);
    let (point, direction) = narrowest.iter().find_map(|f| of.axis(*f))?;
    let along = |p: Vec3| (dvec(p) - point).dot(direction);
    let walls: Vec<_> = hole
        .walls
        .into_iter()
        .map(|(faces, width, cone)| {
            let at = reach(&of.topology, &faces, along);
            Wall { faces, width, cone, at }
        })
        .collect();
    let whole =
        walls.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], w| [low.min(w.at[0]), high.max(w.at[1])]);
    let flats = flats(of, &walls, point, direction);
    // A hole that is not known to go through opens at the end that has a mouth: a face there
    // looks out of it.
    let mouth = |end: usize| flats.iter().any(|f| f.along == (end == 1) && (f.at - whole[end]).abs() < 1e-6);
    let open = if hole.through == Some(true) { [true, true] } else { [mouth(0), mouth(1)] };
    let end_unknown = hole.through.is_none() && open != [true; 2];
    let marked = walls.iter().enumerate().find_map(|(i, w)| {
        let on = |t: &&ThreadedWall| !t.on_shaft && t.body == of.body && t.faces.iter().any(|f| w.faces.contains(f));
        threads.iter().find(on).map(|t| (i, t))
    });
    let holding = &walls[marked.map_or(0, |(i, _)| i)];
    let mut core = Core { width: holding.width, at: holding.at, leads: holding.at };
    for cone in walls.iter().filter(|w| w.cone) {
        if (cone.at[1] - core.at[0]).abs() < 1e-6 {
            core.leads[0] = cone.at[0];
        }
        if (cone.at[0] - core.at[1]).abs() < 1e-6 {
            core.leads[1] = cone.at[1];
        }
    }
    let thread = marked.map(|(_, t)| {
        let (entry, way) = (along(t.entry), dvec(t.direction).dot(direction).signum());
        let ends = [entry + way * t.start(), entry + way * t.end()];
        Marked {
            size: t.thread.size,
            pitch: t.thread.pitch,
            at: [ends[0].min(ends[1]).max(core.at[0]), ends[0].max(ends[1]).min(core.at[1])],
            name: t.thread.designation(),
            metric: t.thread.designation_override.is_none(),
        }
    });
    let faces: Vec<FaceId> = walls.into_iter().flat_map(|w| w.faces).collect();
    let mut edges: Vec<EdgeId> =
        faces.iter().filter_map(|f| of.topology.face(*f)).flat_map(|f| f.edges.iter().copied()).collect();
    edges.sort();
    edges.dedup();
    Some(Bore { point, direction, wall, diameter, reach: whole, open, end_unknown, flats, core, thread, faces, edges })
}
