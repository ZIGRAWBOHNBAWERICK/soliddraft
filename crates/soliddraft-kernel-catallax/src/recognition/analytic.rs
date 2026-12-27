//! Conservative rules for connected analytic boundaries. A refused or inexact predicate
//! leaves the candidate unclassified; numerical values are projected only after a match.

use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::collections::{BTreeMap, BTreeSet};

use catallax_numbers::{Decider, Outcome, Real, StrictSign};
use catallax_shapes::{Circle, Curve, Plane, Point3, Surface, Vector3};
use catallax_topology::{CoedgeId, EdgeId, FaceId, Loop, Model, Sense};
use soliddraft_kernel_api::recognition::{
    Channel, ChannelSection, CompoundHead, CompoundHole, EdgeTreatment, EdgeTreatmentKind, Hole, HoleEnd,
    HoleStageFound, Recess, Recognised, StageFound, SteppedHole,
};
use soliddraft_kernel_api::{FaceId as AppFace, Vec3};

pub(super) fn recognise(model: &Model, ids: &BTreeMap<FaceId, AppFace>, dec: &mut Decider) -> Recognised {
    let mut query = Query { model, ids, dec };
    let mut seen = BTreeSet::new();
    let mut rounds = Vec::new();
    let mut channels = Vec::new();
    let mut out = Recognised::default();
    for &face in ids.keys() {
        if !query.exact(face) {
            continue;
        }
        if !seen.contains(&face) && query.round_axis(face).is_some() {
            let faces = query.connected_round(face, &mut seen);
            if let Some(rims) = query.rims(&faces) {
                rounds.push(Round { faces, rims });
            }
        }
        if let Some(recess) = query.recess(face) {
            out.recesses.push(recess);
        } else if let Some(channel) = query.channel(face) {
            channels.push(channel);
        }
        if let Some(treatment) = query.edge_treatment(face) {
            out.edge_treatments.push(treatment);
        }
    }

    // A flat cut in flat stock is a recess. A recess that runs out of the part's side also
    // reads as a channel standing on its end wall; that reading is the same cut.
    let recessed: BTreeSet<AppFace> =
        out.recesses.iter().flat_map(|r| std::iter::once(r.floor).chain(r.walls.iter().copied())).collect();
    out.channels = channels
        .into_iter()
        .filter(|c| !std::iter::once(&c.floor).chain(&c.walls).any(|face| recessed.contains(face)))
        .collect();

    let mut by_wall = BTreeMap::new();
    for (index, round) in rounds.iter().enumerate() {
        for &face in &round.faces {
            by_wall.insert(face, index);
        }
    }
    // Holes with several stages come first: a compound hole never takes their faces.
    let mut staged = BTreeSet::new();
    for (core, round) in rounds.iter().enumerate() {
        if !matches!(query.surface(round.faces[0]), Surface::Cylinder(_)) {
            continue;
        }
        if let Some((hole, members)) = query.stepped_hole(&rounds, &by_wall, core) {
            staged.extend(members);
            out.stepped_holes.push(hole);
        }
    }
    let mut candidates = Vec::new();
    let mut uses = vec![0; rounds.len()];
    for (pilot_index, pilot) in rounds.iter().enumerate() {
        if staged.contains(&pilot_index) {
            continue;
        }
        if !matches!(query.surface(pilot.faces[0]), Surface::Cylinder(_)) {
            continue;
        }
        for join in 0..2 {
            let Some((head_index, feature)) = query.compound_hole(&rounds, &by_wall, pilot_index, join) else {
                continue;
            };
            uses[pilot_index] += 1;
            uses[head_index] += 1;
            candidates.push((pilot_index, head_index, feature));
        }
    }
    // A wall that belongs to two proposals does not determine a unique head and pilot.
    out.compound_holes = candidates
        .into_iter()
        .filter_map(|(p, h, f)| (uses[p] == 1 && uses[h] == 1 && !staged.contains(&h)).then_some(f))
        .collect();
    out.holes = rounds.iter().filter_map(|round| query.plain_hole(round)).collect();
    out
}

/// One end of a stepped hole as the walk from its core found it.
struct EndWalk {
    stages: Vec<HoleStageFound>,
    rounds: Vec<usize>,
    face: FaceId,
    open: bool,
    mouth: Circle,
}

struct Query<'a> {
    model: &'a Model,
    ids: &'a BTreeMap<FaceId, AppFace>,
    dec: &'a mut Decider,
}

struct Round {
    faces: Vec<FaceId>,
    rims: [Rim; 2],
}

struct Rim {
    circle: Circle,
    edges: BTreeSet<EdgeId>,
    neighbors: BTreeSet<FaceId>,
}

impl Query<'_> {
    fn sign(&mut self, n: &Real) -> Option<Ordering> {
        match self.dec.sign(n) {
            Outcome::Proven(StrictSign::Positive) => Some(Greater),
            Outcome::Proven(StrictSign::Negative) => Some(Less),
            Outcome::ProvenCoincident(_) => Some(Equal),
            Outcome::Refused(_) | Outcome::NotExact(_) => None,
        }
    }

    fn zero(&mut self, n: &Real) -> bool {
        self.sign(n) == Some(Equal)
    }

    fn parallel(&mut self, a: &Vector3, b: &Vector3) -> bool {
        let across = a.cross(b);
        self.zero(&across.x) && self.zero(&across.y) && self.zero(&across.z)
    }

    fn id(&self, face: FaceId) -> AppFace {
        self.ids[&face]
    }

    fn exact(&self, face: FaceId) -> bool {
        self.model.face(face).tolerance.is_none()
    }

    fn surface(&self, face: FaceId) -> &'_ Surface {
        self.model.geom().surface(self.model.face(face).surface)
    }

    fn plane(&self, face: FaceId) -> Option<(&'_ Plane, Vector3)> {
        let Surface::Plane(plane) = self.surface(face) else { return None };
        let normal = if self.model.face(face).sense == Sense::Same {
            plane.normal.clone()
        } else {
            plane.normal.scaled(&Real::from_i64(-1))
        };
        Some((plane, normal))
    }

    fn curve(&self, edge: EdgeId) -> &'_ Curve {
        self.model.geom().curve(self.model.edge(edge).curve)
    }

    fn edges(&self, face: FaceId) -> impl Iterator<Item = EdgeId> + '_ {
        self.model
            .face(face)
            .loops
            .iter()
            .flat_map(|&id| match self.model.loop_(id) {
                Loop::Coedges(coedges) => coedges.as_slice(),
                Loop::Vertex(_) => &[],
            })
            .map(|&coedge| self.model.coedge(coedge).edge)
    }

    fn neighbor(&self, face: FaceId, edge: EdgeId) -> Option<FaceId> {
        if self.model.edge(edge).tolerance.is_some() {
            return None;
        }
        let uses = self.model.coedges_of_edge(edge);
        let &[a, b] = uses.as_slice() else { return None };
        let (_, a) = self.model.owner_of_coedge(a)?;
        let (_, b) = self.model.owner_of_coedge(b)?;
        let other = if face == a {
            b
        } else if face == b {
            a
        } else {
            return None;
        };
        (self.ids.contains_key(&other) && self.exact(other)).then_some(other)
    }

    fn endpoints(&self, edge: EdgeId) -> Option<[Point3; 2]> {
        let edge = self.model.edge(edge);
        let point = |vertex| self.model.geom().position(self.model.vertex(vertex).point);
        Some([point(edge.start?), point(edge.end?)])
    }

    fn round_axis(&self, face: FaceId) -> Option<(&'_ Point3, &'_ Vector3)> {
        if self.model.face(face).sense != Sense::Reversed {
            return None;
        }
        match self.surface(face) {
            Surface::Cylinder(c) => Some((&c.origin, &c.axis)),
            Surface::Cone(c) => Some((&c.apex, &c.axis)),
            _ => None,
        }
    }

    fn same_round(&mut self, a: FaceId, b: FaceId) -> bool {
        let model = self.model;
        let surface = |f| model.geom().surface(model.face(f).surface);
        if model.face(b).sense != Sense::Reversed {
            return false;
        }
        match (surface(a), surface(b)) {
            (Surface::Cylinder(a), Surface::Cylinder(b)) => {
                self.zero(&(&a.radius_sq - &b.radius_sq))
                    && self.parallel(&a.axis, &b.axis)
                    && self.parallel(&b.origin.minus(&a.origin), &a.axis)
            }
            (Surface::Cone(a), Surface::Cone(b)) => {
                self.zero(&(&a.slope - &b.slope))
                    && self.zero(&b.apex.minus(&a.apex).norm_squared())
                    && self.parallel(&a.axis, &b.axis)
                    && self.sign(&a.axis.dot(&b.axis)) == Some(Greater)
            }
            _ => false,
        }
    }

    fn connected_round(&mut self, seed: FaceId, seen: &mut BTreeSet<FaceId>) -> Vec<FaceId> {
        let mut faces = vec![seed];
        seen.insert(seed);
        let mut next = 0;
        while next < faces.len() {
            let face = faces[next];
            let neighbors: Vec<_> = self.edges(face).filter_map(|e| self.neighbor(face, e)).collect();
            for other in neighbors {
                if !seen.contains(&other) && self.same_round(seed, other) {
                    seen.insert(other);
                    faces.push(other);
                }
            }
            next += 1;
        }
        faces.sort_unstable();
        faces
    }

    fn rims(&mut self, faces: &[FaceId]) -> Option<[Rim; 2]> {
        let (axis_point, axis) = self.round_axis(faces[0])?;
        let (axis_point, axis) = (axis_point.clone(), axis.clone());
        let mut boundary = Vec::new();
        for &face in faces {
            for edge in self.edges(face) {
                let other = self.neighbor(face, edge)?;
                if faces.binary_search(&other).is_err() {
                    boundary.push((edge, other));
                }
            }
        }
        let mut rings: [Option<Rim>; 2] = [None, None];
        let model = self.model;
        for (edge, other) in boundary {
            let Curve::Circle(circle) = model.geom().curve(model.edge(edge).curve) else { return None };
            if !self.parallel(&circle.normal, &axis) || !self.parallel(&circle.center.minus(&axis_point), &axis) {
                return None;
            }
            let mut placed = false;
            for ring in &mut rings {
                if let Some(rim) = ring {
                    if !self.zero(&rim.circle.center.minus(&circle.center).norm_squared()) {
                        continue;
                    }
                    if !self.zero(&(&rim.circle.radius_sq - &circle.radius_sq)) {
                        return None;
                    }
                }
                let rim = ring.get_or_insert_with(|| Rim {
                    circle: circle.clone(),
                    edges: BTreeSet::new(),
                    neighbors: BTreeSet::new(),
                });
                rim.edges.insert(edge);
                rim.neighbors.insert(other);
                placed = true;
                break;
            }
            if !placed {
                return None;
            }
        }
        let [a, b] = rings;
        Some([a?, b?])
    }

    fn loop_matches(&self, coedges: &[CoedgeId], rim: &Rim) -> bool {
        coedges.len() == rim.edges.len() && coedges.iter().all(|&c| rim.edges.contains(&self.model.coedge(c).edge))
    }

    /// A planar circular boundary is an aperture if its loop winds against the outward normal.
    fn aperture(&mut self, face: FaceId, rim: &Rim, normal: &Vector3) -> Option<bool> {
        let model = self.model;
        let coedges = model.face(face).loops.iter().find_map(|&id| match model.loop_(id) {
            Loop::Coedges(coedges) if self.loop_matches(coedges, rim) => Some(coedges.as_slice()),
            _ => None,
        })?;
        let mut aperture = None;
        for &coedge in coedges {
            let coedge = model.coedge(coedge);
            let edge = model.edge(coedge.edge);
            let Curve::Circle(circle) = model.geom().curve(edge.curve) else { return None };
            let order = self.sign(&circle.normal.dot(normal))?;
            if order == Equal {
                return None;
            }
            let inner = (order == Less) == (coedge.sense == edge.sense);
            if aperture.is_some_and(|was| was != inner) {
                return None;
            }
            aperture = Some(inner);
        }
        aperture
    }

    /// To be removed with the Catallax that finds these itself (docs/needs-catallax.md).
    ///
    /// A cylinder between two flat faces, at least one of which it opens onto. Each end is
    /// judged by the way its circle runs round the face, which needs no other edge of the face
    /// to say so. Heads and stages are cylinders of this kind too; whoever asks leaves them out.
    fn plain_hole(&mut self, round: &Round) -> Option<Hole> {
        let Surface::Cylinder(cylinder) = self.surface(round.faces[0]) else { return None };
        let radius = root(&cylinder.radius_sq)?;
        let (mut opens_onto, mut bottoms) = (Vec::new(), Vec::new());
        for rim in &round.rims {
            let face = only(&rim.neighbors)?;
            let (_, normal) = self.plane(face)?;
            let side = if self.aperture(face, rim, &normal)? { &mut opens_onto } else { &mut bottoms };
            side.push(self.id(face));
        }
        let [a, b] = &round.rims;
        let depth = length(&a.circle.center.minus(&b.circle.center));
        (!opens_onto.is_empty()).then(|| Hole {
            faces: round.faces.iter().map(|&f| self.id(f)).collect(),
            diameter: 2.0 * radius,
            through: bottoms.is_empty(),
            depth,
            opens_onto,
            bottoms,
        })
    }

    fn compound_hole(
        &mut self,
        rounds: &[Round],
        by_wall: &BTreeMap<FaceId, usize>,
        pilot_index: usize,
        join: usize,
    ) -> Option<(usize, CompoundHole)> {
        let pilot = &rounds[pilot_index];
        let [inner, end] = [&pilot.rims[join], &pilot.rims[1 - join]];
        let end_face = only(&end.neighbors)?;
        let (_, end_normal) = self.plane(end_face)?;
        let through = self.aperture(end_face, end, &end_normal)?;

        let (head_index, at, shoulder) =
            if let Some(shoulder) = only(&inner.neighbors).filter(|&f| self.plane(f).is_some()) {
                let [a, b] = self.model.face(shoulder).loops.as_slice() else { return None };
                let (Loop::Coedges(a), Loop::Coedges(b)) = (self.model.loop_(*a), self.model.loop_(*b)) else {
                    return None;
                };
                let outer = if self.loop_matches(a, inner) {
                    b
                } else if self.loop_matches(b, inner) {
                    a
                } else {
                    return None;
                };
                let c = self.model.coedge(*outer.first()?);
                let head_index = *by_wall.get(&self.neighbor(shoulder, c.edge)?)?;
                if !matches!(self.surface(rounds[head_index].faces[0]), Surface::Cylinder(_)) {
                    return None;
                }
                let at = rounds[head_index]
                    .rims
                    .iter()
                    .position(|rim| only(&rim.neighbors) == Some(shoulder) && self.loop_matches(outer, rim))?;
                (head_index, at, Some(shoulder))
            } else {
                let head_index = *by_wall.get(inner.neighbors.first()?)?;
                if !matches!(self.surface(rounds[head_index].faces[0]), Surface::Cone(_)) {
                    return None;
                }
                let at = rounds[head_index].rims.iter().position(|rim| {
                    rim.edges == inner.edges && rim.neighbors.iter().all(|f| by_wall.get(f) == Some(&pilot_index))
                })?;
                (head_index, at, None)
            };
        if pilot_index == head_index {
            return None;
        }
        let head = &rounds[head_index];
        let [near, mouth] = [&head.rims[at], &head.rims[1 - at]];
        let entry = only(&mouth.neighbors)?;
        let (_, entry_normal) = self.plane(entry)?;
        let dir = end.circle.center.minus(&mouth.circle.center);
        let neck = inner.circle.center.minus(&mouth.circle.center);
        if !self.zero(&near.circle.center.minus(&inner.circle.center).norm_squared())
            || !self.parallel(&mouth.circle.normal, &inner.circle.normal)
            || !self.parallel(&mouth.circle.normal, &dir)
            || !self.parallel(&entry_normal, &dir)
            || !self.parallel(&end_normal, &dir)
            || !self.aperture(entry, mouth, &entry_normal)?
            || self.sign(&entry_normal.dot(&dir)) != Some(Less)
            || self.sign(&end_normal.dot(&dir)) != Some(if through { Greater } else { Less })
            || self.sign(&neck.dot(&dir)) != Some(Greater)
            || self.sign(&end.circle.center.minus(&inner.circle.center).dot(&dir)) != Some(Greater)
            || self.sign(&(&mouth.circle.radius_sq - &inner.circle.radius_sq)) != Some(Greater)
        {
            return None;
        }
        if let Some(shoulder) = shoulder {
            let (_, normal) = self.plane(shoulder)?;
            if !self.parallel(&normal, &dir)
                || self.sign(&normal.dot(&dir)) != Some(Less)
                || !self.aperture(shoulder, inner, &normal)?
                || self.aperture(shoulder, near, &normal)?
            {
                return None;
            }
        }
        let depth = length(&dir)?;
        let head_depth = length(&neck)?;
        let pilot_radius = root(&inner.circle.radius_sq)?;
        let head_radius = root(&mouth.circle.radius_sq)?;
        let kind = if let Some(shoulder) = shoulder {
            CompoundHead::Counterbore { shoulder: self.id(shoulder) }
        } else {
            CompoundHead::Countersink { angle_deg: 2.0 * (head_radius - pilot_radius).atan2(head_depth).to_degrees() }
        };
        Some((
            head_index,
            CompoundHole {
                pilot_faces: pilot.faces.iter().map(|&f| self.id(f)).collect(),
                head_faces: head.faces.iter().map(|&f| self.id(f)).collect(),
                entry: self.id(entry),
                end: self.id(end_face),
                mouth_center: Vec3::new(
                    mouth.circle.center.x.to_f64(),
                    mouth.circle.center.y.to_f64(),
                    mouth.circle.center.z.to_f64(),
                ),
                direction: Vec3::new(dir.x.to_f64() / depth, dir.y.to_f64() / depth, dir.z.to_f64() / depth),
                pilot_diameter: 2.0 * pilot_radius,
                head_diameter: 2.0 * head_radius,
                depth,
                head_depth,
                through,
                head: kind,
            },
        ))
    }

    /// A core cylinder and the stages it has at its ends, when it has more than one head:
    /// several stages at one end, or stages at both. Each end is walked outward from the
    /// core, across flat shoulders into wider coaxial bores and across cones that widen,
    /// until a face the end opens onto, or a flat floor right at the core.
    fn stepped_hole(
        &mut self,
        rounds: &[Round],
        by_wall: &BTreeMap<FaceId, usize>,
        core: usize,
    ) -> Option<(SteppedHole, Vec<usize>)> {
        let ends = [self.walk_out(rounds, by_wall, core, 0)?, self.walk_out(rounds, by_wall, core, 1)?];
        let staged = ends.iter().filter(|end| !end.stages.is_empty()).count();
        let total: usize = ends.iter().map(|end| end.stages.len()).sum();
        if !(total >= 2 && staged >= 1 || staged == 2) || ends.iter().all(|end| !end.open) {
            return None;
        }
        // The first end opens.
        let [a, b] = ends;
        let [first, second] = if a.open { [a, b] } else { [b, a] };
        let along = second.mouth.center.minus(&first.mouth.center);
        let distance = length(&along)?;
        let point = |c: &Circle| Vec3::new(c.center.x.to_f64(), c.center.y.to_f64(), c.center.z.to_f64());
        let mut members = vec![core];
        members.extend(first.rounds.iter().chain(&second.rounds));
        let end = |walk: EndWalk| HoleEnd {
            face: self.id(walk.face),
            open: walk.open,
            center: point(&walk.mouth),
            stages: walk.stages,
        };
        let through = second.open;
        let hole = SteppedHole {
            core_faces: rounds[core].faces.iter().map(|&f| self.id(f)).collect(),
            core_diameter: 2.0 * root(&rounds[core].rims[0].circle.radius_sq)?,
            through,
            direction: Vec3::new(along.x.to_f64() / distance, along.y.to_f64() / distance, along.z.to_f64() / distance),
            ends: [end(first), end(second)],
        };
        Some((hole, members))
    }

    fn walk_out(
        &mut self,
        rounds: &[Round],
        by_wall: &BTreeMap<FaceId, usize>,
        core: usize,
        from: usize,
    ) -> Option<EndWalk> {
        let (axis_point, axis) = self.round_axis(rounds[core].faces[0])?;
        let (axis_point, axis) = (axis_point.clone(), axis.clone());
        // From this end toward the other: the shoulders and the mouth face against it.
        let inward = rounds[core].rims[1 - from].circle.center.minus(&rounds[core].rims[from].circle.center);
        let mut stages = Vec::new();
        let mut members = Vec::new();
        let (mut current, mut at) = (core, from);
        loop {
            let rim = &rounds[current].rims[at];
            let face = only(&rim.neighbors)?;
            if let Some(&index) = by_wall.get(&face)
                && index != current
            {
                // A cone that widens outward from this rim.
                let cone = &rounds[index];
                let Surface::Cone(_) = self.surface(cone.faces[0]) else { return None };
                let inner = cone.rims.iter().position(|r| r.edges == rim.edges)?;
                let outer = &cone.rims[1 - inner];
                let height = outer.circle.center.minus(&rim.circle.center);
                if !self.coaxial(&outer.circle, &axis_point, &axis)
                    || self.sign(&(&outer.circle.radius_sq - &rim.circle.radius_sq)) != Some(Greater)
                    || self.sign(&height.dot(&inward)) != Some(Less)
                    || members.len() > 16
                {
                    return None;
                }
                let (big, small) = (root(&outer.circle.radius_sq)?, root(&rim.circle.radius_sq)?);
                let angle_deg = 2.0 * (big - small).atan2(length(&height)?).to_degrees();
                stages.push(HoleStageFound {
                    faces: cone.faces.iter().map(|&f| self.id(f)).collect(),
                    shape: StageFound::Cone { diameter: 2.0 * big, angle_deg },
                });
                members.push(index);
                (current, at) = (index, 1 - inner);
                continue;
            }
            let (_, normal) = self.plane(face)?;
            if !self.parallel(&normal, &axis) {
                return None;
            }
            if !self.aperture(face, rim, &normal)? {
                // A flat floor closes the core itself, and nothing else.
                return (current == core && self.one_boundary(face).is_some()).then(|| EndWalk {
                    stages: Vec::new(),
                    rounds: Vec::new(),
                    face,
                    open: false,
                    mouth: rim.circle.clone(),
                });
            }
            if self.sign(&normal.dot(&inward)) != Some(Less) {
                return None;
            }
            match self.shoulder_round(rounds, by_wall, face, rim) {
                Some((index, inner)) => {
                    let bore = &rounds[index];
                    let outer = &bore.rims[1 - inner];
                    let along = outer.circle.center.minus(&bore.rims[inner].circle.center);
                    if index == current
                        || !self.coaxial(&outer.circle, &axis_point, &axis)
                        || self.sign(&(&outer.circle.radius_sq - &rim.circle.radius_sq)) != Some(Greater)
                        || self.sign(&along.dot(&inward)) != Some(Less)
                        || members.len() > 16
                    {
                        return None;
                    }
                    stages.push(HoleStageFound {
                        faces: bore.faces.iter().map(|&f| self.id(f)).collect(),
                        shape: StageFound::Bore {
                            diameter: 2.0 * root(&outer.circle.radius_sq)?,
                            depth: length(&along)?,
                            shoulder: self.id(face),
                        },
                    });
                    members.push(index);
                    (current, at) = (index, 1 - inner);
                }
                // A plane the rim opens in, with no wider bore round it: the mouth.
                None => {
                    stages.reverse();
                    return Some(EndWalk { stages, rounds: members, face, open: true, mouth: rim.circle.clone() });
                }
            }
        }
    }

    /// The wider coaxial bore a flat shoulder joins to `inner`, with the index of its rim
    /// on the shoulder: the shoulder's two loops are `inner` and that rim.
    fn shoulder_round(
        &mut self,
        rounds: &[Round],
        by_wall: &BTreeMap<FaceId, usize>,
        shoulder: FaceId,
        inner: &Rim,
    ) -> Option<(usize, usize)> {
        let [a, b] = self.model.face(shoulder).loops.as_slice() else { return None };
        let (Loop::Coedges(a), Loop::Coedges(b)) = (self.model.loop_(*a), self.model.loop_(*b)) else {
            return None;
        };
        let outer = if self.loop_matches(a, inner) {
            b
        } else if self.loop_matches(b, inner) {
            a
        } else {
            return None;
        };
        let c = self.model.coedge(*outer.first()?);
        let index = *by_wall.get(&self.neighbor(shoulder, c.edge)?)?;
        if !matches!(self.surface(rounds[index].faces[0]), Surface::Cylinder(_)) {
            return None;
        }
        let at = rounds[index]
            .rims
            .iter()
            .position(|rim| only(&rim.neighbors) == Some(shoulder) && self.loop_matches(outer, rim))?;
        Some((index, at))
    }

    /// A circle about the axis through `point` along `axis`.
    fn coaxial(&mut self, circle: &Circle, point: &Point3, axis: &Vector3) -> bool {
        self.parallel(&circle.normal, axis) && self.parallel(&circle.center.minus(point), axis)
    }

    fn one_boundary(&self, face: FaceId) -> Option<&'_ [CoedgeId]> {
        let &[id] = self.model.face(face).loops.as_slice() else { return None };
        match self.model.loop_(id) {
            Loop::Coedges(edges) => Some(edges),
            Loop::Vertex(_) => None,
        }
    }

    /// Which side of a plane contains a straight face, ignoring points on the plane.
    fn side(&mut self, points: &[[Point3; 2]], origin: &Point3, normal: &Vector3) -> Option<Ordering> {
        let mut side = Equal;
        for point in points.iter().flatten() {
            let at = self.sign(&point.minus(origin).dot(normal))?;
            if at != Equal {
                if side != Equal && at != side {
                    return None;
                }
                side = at;
            }
        }
        Some(side)
    }

    fn recess(&mut self, floor: FaceId) -> Option<Recess> {
        let (_, up) = self.plane(floor)?;
        let model = self.model;
        let boundary: Vec<_> = self.one_boundary(floor)?.iter().map(|&c| model.coedge(c).edge).collect();
        if boundary.len() < 3 || boundary.iter().any(|&e| !matches!(self.curve(e), Curve::Line(_))) {
            return None;
        }
        let points: Vec<_> = boundary.iter().map(|&edge| self.endpoints(edge)).collect::<Option<_>>()?;
        let floor_point = &points[0][0];
        let mut walls = BTreeSet::new();
        let mut openings = BTreeSet::new();
        let mut height = None;
        let mut open_sided = false;
        for (edge, [start, end]) in boundary.into_iter().zip(&points) {
            let wall = self.neighbor(floor, edge)?;
            let (_, normal) = self.plane(wall)?;
            if !self.zero(&normal.dot(&up)) {
                return None;
            }
            match self.side(&points, start, &normal)? {
                Less => {
                    // The wall may extend above the floor beyond this edge's endpoints.
                    // Its oriented coedge identifies the local material side.
                    let uses = model.coedges_of_edge(edge);
                    let &coedge =
                        uses.iter().find(|&&c| model.owner_of_coedge(c).is_some_and(|(_, face)| face == wall))?;
                    let interior = normal.cross(&end.minus(start)).dot(&up);
                    let expected = if model.coedge(coedge).sense == Sense::Same { Less } else { Greater };
                    if self.sign(&interior) != Some(expected) {
                        return None;
                    }
                    open_sided = true;
                }
                Greater => {
                    if !walls.insert(wall) {
                        return None;
                    }
                    let &[a, b, c, d] = self.one_boundary(wall)? else { return None };
                    let edges = [a, b, c, d].map(|c| model.coedge(c).edge);
                    let at = edges.iter().position(|&e| e == edge)?;
                    if edges.iter().any(|&e| !matches!(self.curve(e), Curve::Line(_))) {
                        return None;
                    }
                    let top = edges[(at + 2) % 4];
                    let opening = self.neighbor(wall, top)?;
                    let (_, top_normal) = self.plane(opening)?;
                    if !self.parallel(&up, &top_normal) || self.sign(&up.dot(&top_normal)) != Some(Greater) {
                        return None;
                    }
                    let [top_point, _] = self.endpoints(top)?;
                    let rise = top_point.minus(floor_point).dot(&up);
                    if self.sign(&rise) != Some(Greater) || height.as_ref().is_some_and(|h| !self.zero(&(&rise - h))) {
                        return None;
                    }
                    height = Some(rise);
                    openings.insert(opening);
                }
                Equal => return None,
            }
        }
        let height = height?;
        let depth_sq = height.square() / up.norm_squared();
        // The same notch can resemble a step viewed from the side. Require the
        // depth to be smaller than the floor's width across each boundary edge.
        for [start, end] in &points {
            let across = up.cross(&end.minus(start));
            let min_span_sq = &depth_sq * &across.norm_squared();
            if !points.iter().flatten().any(|point| {
                let span_sq = point.minus(start).dot(&across).square();
                self.sign(&(&span_sq - &min_span_sq)) == Some(Greater)
            }) {
                return None;
            }
        }
        let depth = root(&depth_sq)?;
        Some(Recess {
            floor: self.id(floor),
            walls: walls.into_iter().map(|f| self.id(f)).collect(),
            opens_onto: openings.into_iter().map(|f| self.id(f)).collect(),
            depth,
            open_sided,
        })
    }

    /// A cut of one straight section along a run whose floor is `floor`: a plane, or a
    /// concave half cylinder. Every section face, seam, rim and end must fit.
    fn channel(&mut self, floor: FaceId) -> Option<Channel> {
        let model = self.model;
        let runs = match model.geom().surface(model.face(floor).surface) {
            Surface::Plane(_) => {
                let edges: Vec<EdgeId> = self.one_boundary(floor)?.iter().map(|&c| model.coedge(c).edge).collect();
                let mut runs: Vec<Vector3> = Vec::new();
                for edge in edges {
                    let Curve::Line(line) = model.geom().curve(model.edge(edge).curve) else { continue };
                    if !runs.iter().any(|run| self.parallel(run, &line.dir)) {
                        runs.push(line.dir.clone());
                    }
                }
                runs
            }
            Surface::Cylinder(c) if model.face(floor).sense == Sense::Reversed => vec![c.axis.clone()],
            _ => return None,
        };
        runs.iter().find_map(|run| self.channel_along(floor, run))
    }

    fn channel_along(&mut self, floor: FaceId, run: &Vector3) -> Option<Channel> {
        let model = self.model;
        let (sides, _) = self.run_sides(floor, run)?;
        let (walked, up, section, middle, radius) = match model.geom().surface(model.face(floor).surface) {
            Surface::Plane(_) => {
                let up = self.plane(floor).map(|(_, n)| n)?;
                let walked =
                    [self.walk_from_flat(floor, &up, sides[0], run)?, self.walk_from_flat(floor, &up, sides[1], run)?];
                let section = match (&walked[0].round, &walked[1].round) {
                    (None, None) => ChannelSection::Flat,
                    (Some(a), Some(b)) if self.zero(&(a - b)) => ChannelSection::RoundedU { radius: root(a)? },
                    _ => return None,
                };
                let [a, _] = self.endpoints(sides[0])?;
                let [b, _] = self.endpoints(sides[1])?;
                let middle = [0.5 * (f(&a.x) + f(&b.x)), 0.5 * (f(&a.y) + f(&b.y)), 0.5 * (f(&a.z) + f(&b.z))];
                (walked, up, section, middle, None)
            }
            Surface::Cylinder(c) => {
                // A half circle: its two sides lie on opposite sides of the axis.
                let [p, _] = self.endpoints(sides[0])?;
                let [q, _] = self.endpoints(sides[1])?;
                let (rp, rq) = (across(&p.minus(&c.origin), run), across(&q.minus(&c.origin), run));
                if !self.parallel(&rp, &rq) || self.sign(&rp.dot(&rq)) != Some(Less) {
                    return None;
                }
                let walked = [
                    self.walk_from_round(floor, sides[0], &rp, run)?,
                    self.walk_from_round(floor, sides[1], &rq, run)?,
                ];
                // Up is square to the run and to the chord, towards the stock.
                let up = run.cross(&q.minus(&p));
                let outward = self.outward_at(walked[0].rim, &walked[0].rim_point, run)?;
                let up = match self.sign(&up.dot(&outward))? {
                    Greater => up,
                    Less => up.scaled(&Real::from_i64(-1)),
                    Equal => return None,
                };
                let radius = root(&c.radius_sq)?;
                let u = unit(&up)?;
                let o = [f(&c.origin.x), f(&c.origin.y), f(&c.origin.z)];
                let middle = [o[0] - radius * u[0], o[1] - radius * u[1], o[2] - radius * u[2]];
                (walked, up, ChannelSection::HalfRound { radius }, middle, Some(radius))
            }
            _ => return None,
        };
        let mut faces = vec![floor];
        faces.extend(walked.iter().flat_map(|side| side.faces.iter().copied()));
        // Both rims open onto stock facing up out of the channel.
        for side in &walked {
            if faces.contains(&side.rim) {
                return None;
            }
            let outward = self.outward_at(side.rim, &side.rim_point, run)?;
            if self.sign(&outward.dot(&up)) != Some(Greater) {
                return None;
            }
        }
        // Flat and rounded floors need a wall on each side, and the walls face each other.
        let width = match radius {
            Some(radius) => 2.0 * radius,
            None => {
                let (&[.., a], &[.., b]) = (walked[0].faces.as_slice(), walked[1].faces.as_slice()) else {
                    return None;
                };
                let (na, nb) = (self.plane(a).map(|(_, n)| n)?, self.plane(b).map(|(_, n)| n)?);
                if !self.parallel(&na, &nb) || self.sign(&na.dot(&nb)) != Some(Less) {
                    return None;
                }
                let gap = walked[1].rim_point.minus(&walked[0].rim_point).dot(&na);
                root(&(gap.square() / na.norm_squared()))?
            }
        };
        let starts = self.run_end(&faces, 0, run)?;
        let ends = self.run_end(&faces, 1, run)?;
        if starts.is_some_and(|face| faces.contains(&face)) || ends.is_some_and(|face| faces.contains(&face)) {
            return None;
        }
        let u = unit(&up)?;
        let along = unit(run)?;
        let mut depth = 0.0_f64;
        for side in &walked {
            depth = depth.max(self.rise(side, middle, u, along)?);
        }
        let length = match (starts, ends) {
            (Some(_), Some(_)) => {
                // The floor's two ends lie on the two end faces.
                let (_, ends) = self.run_sides(floor, run)?;
                let [a, _] = self.endpoints(*ends[0].first()?)?;
                let [b, _] = self.endpoints(*ends[1].first()?)?;
                Some(root(&(b.minus(&a).dot(run).square() / run.norm_squared()))?)
            }
            _ => None,
        };
        let opens_onto: BTreeSet<_> = walked.iter().map(|side| self.id(side.rim)).collect();
        Some(Channel {
            floor: self.id(floor),
            walls: faces[1..].iter().map(|&face| self.id(face)).collect(),
            ends: starts.into_iter().chain(ends).map(|face| self.id(face)).collect(),
            opens_onto: opens_onto.into_iter().collect(),
            section,
            width,
            depth,
            length,
            run: Vec3::new(along[0], along[1], along[2]),
            open_ends: u8::from(starts.is_none()) + u8::from(ends.is_none()),
        })
    }

    /// The two lines along `run` on a section face's one boundary, and the rest of the
    /// boundary in two groups: at the run's start, then at its end.
    fn run_sides(&mut self, face: FaceId, run: &Vector3) -> Option<([EdgeId; 2], [Vec<EdgeId>; 2])> {
        let model = self.model;
        let edges: Vec<EdgeId> = self.one_boundary(face)?.iter().map(|&c| model.coedge(c).edge).collect();
        let mut along = Vec::new();
        for (i, &edge) in edges.iter().enumerate() {
            if self.runs_along(face, edge, run) {
                along.push(i);
            }
        }
        let &[i, j] = along.as_slice() else { return None };
        let first = edges[i + 1..j].to_vec();
        let second: Vec<EdgeId> = edges[j + 1..].iter().chain(&edges[..i]).copied().collect();
        let [a, _] = self.endpoints(*first.first()?)?;
        let [b, _] = self.endpoints(*second.first()?)?;
        let ends = match self.sign(&b.minus(&a).dot(run))? {
            Greater => [first, second],
            Less => [second, first],
            Equal => return None,
        };
        Some(([edges[i], edges[j]], ends))
    }

    /// True when `edge` of `face` is a straight piece along `run`: a line along it, or
    /// where two faces that both run along it meet between two points apart along it. Such
    /// faces meet only in lines along the run, as a wall meets a bar's round face.
    fn runs_along(&mut self, face: FaceId, edge: EdgeId, run: &Vector3) -> bool {
        let model = self.model;
        if let Curve::Line(line) = model.geom().curve(model.edge(edge).curve) {
            return self.parallel(&line.dir, run);
        }
        let (Some(other), Some([a, b])) = (self.neighbor(face, edge), self.endpoints(edge)) else { return false };
        let along = b.minus(&a);
        [face, other].into_iter().all(|f| match model.geom().surface(model.face(f).surface) {
            Surface::Plane(plane) => self.zero(&plane.normal.dot(run)),
            Surface::Cylinder(cylinder) => self.parallel(&cylinder.axis, run),
            _ => false,
        }) && self.parallel(&along, run)
            && !self.zero(&along.dot(run))
    }

    /// The other line along the run on a section face, across from `from`.
    fn across_face(&mut self, face: FaceId, from: EdgeId, run: &Vector3) -> Option<EdgeId> {
        let (sides, _) = self.run_sides(face, run)?;
        if sides[0] == from {
            Some(sides[1])
        } else if sides[1] == from {
            Some(sides[0])
        } else {
            None
        }
    }

    /// One side of a flat floor out to its rim: a wall square to the floor, or a round
    /// tangent to the floor and to the wall above it.
    fn walk_from_flat(&mut self, floor: FaceId, up: &Vector3, side: EdgeId, run: &Vector3) -> Option<ChannelSide> {
        let model = self.model;
        let [corner, _] = self.endpoints(side)?;
        let next = self.neighbor(floor, side)?;
        let mut faces = Vec::new();
        let (wall, base, round) = match model.geom().surface(model.face(next).surface) {
            Surface::Cylinder(c) if model.face(next).sense == Sense::Reversed && self.parallel(&c.axis, run) => {
                // Tangent to the floor along the side: the axis lies one radius above it.
                let rise = c.origin.minus(&corner).dot(up);
                if self.sign(&rise) != Some(Greater)
                    || !self.zero(&(&rise.square() - &(&c.radius_sq * &up.norm_squared())))
                {
                    return None;
                }
                let out = self.across_face(next, side, run)?;
                faces.push(next);
                (self.neighbor(next, out)?, out, Some(c))
            }
            _ => (next, side, None),
        };
        // The wall lies along the run, square to the floor, facing into the channel.
        let normal = self.plane(wall).map(|(_, n)| n)?;
        if !self.zero(&normal.dot(run)) || !self.zero(&normal.dot(up)) {
            return None;
        }
        match round {
            Some(c) => {
                let [at, _] = self.endpoints(base)?;
                let inward = c.origin.minus(&at).dot(&normal);
                if self.sign(&inward) != Some(Greater)
                    || !self.zero(&(&inward.square() - &(&c.radius_sq * &normal.norm_squared())))
                {
                    return None;
                }
            }
            None => {
                let points: Vec<[Point3; 2]> = self.edges(floor).map(|e| self.endpoints(e)).collect::<Option<_>>()?;
                if self.side(&points, &corner, &normal)? != Greater {
                    return None;
                }
            }
        }
        let rim_edge = self.across_face(wall, base, run)?;
        faces.push(wall);
        let [rim_point, _] = self.endpoints(rim_edge)?;
        Some(ChannelSide {
            faces,
            rim: self.neighbor(wall, rim_edge)?,
            rim_point,
            round: round.map(|c| c.radius_sq.clone()),
        })
    }

    /// One side of a half-round floor out to its rim: a wall tangent to it, or the rim at
    /// once. `radial` points from the axis out to this side.
    fn walk_from_round(&mut self, floor: FaceId, side: EdgeId, radial: &Vector3, run: &Vector3) -> Option<ChannelSide> {
        let next = self.neighbor(floor, side)?;
        let wall = match self.plane(next).map(|(_, n)| n) {
            Some(normal) => {
                self.zero(&normal.dot(run))
                    && self.parallel(&normal, radial)
                    && self.sign(&normal.dot(radial)) == Some(Less)
            }
            None => false,
        };
        if !wall {
            let [rim_point, _] = self.endpoints(side)?;
            return Some(ChannelSide { faces: Vec::new(), rim: next, rim_point, round: None });
        }
        let rim_edge = self.across_face(next, side, run)?;
        let [rim_point, _] = self.endpoints(rim_edge)?;
        Some(ChannelSide { faces: vec![next], rim: self.neighbor(next, rim_edge)?, rim_point, round: None })
    }

    /// A stock face's outward normal at a point on a rim along the run: a plane's, or a
    /// cylinder's that lies along the run.
    fn outward_at(&mut self, face: FaceId, at: &Point3, run: &Vector3) -> Option<Vector3> {
        let model = self.model;
        match model.geom().surface(model.face(face).surface) {
            Surface::Plane(_) => self.plane(face).map(|(_, n)| n),
            Surface::Cylinder(c) if self.parallel(&c.axis, run) => {
                let radial = across(&at.minus(&c.origin), run);
                Some(if model.face(face).sense == Sense::Same { radial } else { radial.scaled(&Real::from_i64(-1)) })
            }
            _ => None,
        }
    }

    /// How the section faces finish at one end of the run (0 the start, 1 the end): closed
    /// by one plane facing back along the run, or running out through planes that face
    /// out of the part. `Some(None)` is open.
    fn run_end(&mut self, section: &[FaceId], end: usize, run: &Vector3) -> Option<Option<FaceId>> {
        let mut neighbors = BTreeSet::new();
        for &face in section {
            let (_, ends) = self.run_sides(face, run)?;
            for &edge in &ends[end] {
                neighbors.insert(self.neighbor(face, edge)?);
            }
        }
        let inward = if end == 0 { Greater } else { Less };
        if let Some(face) = only(&neighbors) {
            let normal = self.plane(face).map(|(_, n)| n)?;
            if self.parallel(&normal, run) && self.sign(&normal.dot(run)) == Some(inward) {
                return Some(Some(face));
            }
        }
        for &face in &neighbors {
            let normal = self.plane(face).map(|(_, n)| n)?;
            if section.contains(&face) || self.sign(&normal.dot(run)) != Some(inward.reverse()) {
                return None;
            }
        }
        Some(None)
    }

    /// How far a side's rim stock rises above the floor, over the channel's middle.
    fn rise(&mut self, side: &ChannelSide, middle: [f64; 3], up: [f64; 3], run: [f64; 3]) -> Option<f64> {
        let model = self.model;
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let at = |p: &Point3| [f(&p.x), f(&p.y), f(&p.z)];
        match model.geom().surface(model.face(side.rim).surface) {
            Surface::Plane(_) => {
                let n = self.plane(side.rim).map(|(_, n)| [f(&n.x), f(&n.y), f(&n.z)])?;
                let p = at(&side.rim_point);
                let to = [p[0] - middle[0], p[1] - middle[1], p[2] - middle[2]];
                Some(dot(to, n) / dot(up, n))
            }
            Surface::Cylinder(c) => {
                // Where the line up from the middle meets the cylinder, square to the run.
                let o = at(&c.origin);
                let q = [middle[0] - o[0], middle[1] - o[1], middle[2] - o[2]];
                let along = dot(q, run);
                let q = [q[0] - along * run[0], q[1] - along * run[1], q[2] - along * run[2]];
                let b = dot(q, up);
                let disc = b * b - dot(q, q) + f(&c.radius_sq);
                (disc >= 0.0).then(|| disc.sqrt() - b)
            }
            _ => None,
        }
    }

    fn edge_treatment(&mut self, face: FaceId) -> Option<EdgeTreatment> {
        let model = self.model;
        let &[a, b, c, d] = self.one_boundary(face)? else { return None };
        let edges = [a, b, c, d].map(|c| model.coedge(c).edge);
        let surface = model.geom().surface(model.face(face).surface);
        let mut found = None;
        for i in 0..2 {
            let [a, b, c, d] = [edges[i], edges[i + 1], edges[(i + 2) % 4], edges[(i + 3) % 4]];
            let curve = |e| model.geom().curve(model.edge(e).curve);
            let (Curve::Line(rail), Curve::Line(other)) = (curve(a), curve(c)) else { continue };
            if !self.parallel(&rail.dir, &other.dir) {
                continue;
            }
            let [Some(p), Some(q), Some(r), Some(s)] = [a, b, c, d].map(|e| self.neighbor(face, e)) else { continue };
            let (Some((_, n)), Some((_, m)), Some((_, cap_b)), Some((_, cap_d))) =
                (self.plane(p), self.plane(r), self.plane(q), self.plane(s))
            else {
                continue;
            };
            if !self.zero(&n.dot(&m)) || !self.parallel(&rail.dir, &cap_b) || !self.parallel(&rail.dir, &cap_d) {
                continue;
            }
            let kind = match surface {
                Surface::Plane(_) if matches!((curve(b), curve(d)), (Curve::Line(_), Curve::Line(_))) => {
                    let (_, bevel) = self.plane(face)?;
                    let (nn, mm) = (bevel.dot(&n), bevel.dot(&m));
                    if self.sign(&nn) != Some(Greater)
                        || self.sign(&mm) != Some(Greater)
                        || !self.zero(&(&(&nn.square() * &m.norm_squared()) - &(&mm.square() * &n.norm_squared())))
                    {
                        continue;
                    }
                    let gap = other.origin.minus(&rail.origin).dot(&n);
                    EdgeTreatmentKind::Chamfer { setback: root(&(gap.square() / n.norm_squared()))? }
                }
                Surface::Cylinder(cyl) if self.parallel(&cyl.axis, &rail.dir) => {
                    let sense = model.face(face).sense;
                    let radial_n = rail.origin.minus(&cyl.origin).cross(&cyl.axis);
                    let radial_m = other.origin.minus(&cyl.origin).cross(&cyl.axis);
                    let outward = if sense == Sense::Same { Greater } else { Less };
                    let n_cross = n.cross(&cyl.axis);
                    let m_cross = m.cross(&cyl.axis);
                    if !self.parallel(&radial_n, &n_cross)
                        || !self.parallel(&radial_m, &m_cross)
                        || self.sign(&radial_n.dot(&n_cross)) != Some(outward)
                        || self.sign(&radial_m.dot(&m_cross)) != Some(outward)
                        || !self.quarter_arc(b)
                        || !self.quarter_arc(d)
                    {
                        continue;
                    }
                    EdgeTreatmentKind::Fillet { radius: root(&cyl.radius_sq)? }
                }
                _ => continue,
            };
            if found.is_some() {
                return None;
            }
            found = Some(EdgeTreatment { face: self.id(face), supports: [self.id(p), self.id(r)], kind });
        }
        found
    }

    fn quarter_arc(&mut self, edge: EdgeId) -> bool {
        let (Curve::Circle(arc), Some([a, b])) = (self.curve(edge), self.endpoints(edge)) else { return false };
        let from = a.minus(&arc.center);
        let to = b.minus(&arc.center);
        let sweep = from.cross(&to).dot(&arc.normal);
        let minor = if self.model.edge(edge).sense == Sense::Same { Greater } else { Less };
        self.zero(&from.dot(&to)) && self.sign(&sweep) == Some(minor)
    }
}

/// One side of a channel's section, walked out from its floor.
struct ChannelSide {
    /// Section faces past the floor, outward: a round and a wall, a wall, or none.
    faces: Vec<FaceId>,
    /// The stock face along the rim.
    rim: FaceId,
    /// A point on the rim.
    rim_point: Point3,
    /// A floor round's squared radius.
    round: Option<Real>,
}

/// `v` without its part along `run`, scaled by the run's squared length.
fn across(v: &Vector3, run: &Vector3) -> Vector3 {
    v.scaled(&run.norm_squared()).minus(&run.scaled(&v.dot(run)))
}

fn f(value: &Real) -> f64 {
    value.to_f64()
}

fn unit(v: &Vector3) -> Option<[f64; 3]> {
    let length = length(v)?;
    Some([f(&v.x) / length, f(&v.y) / length, f(&v.z) / length])
}

fn only(set: &BTreeSet<FaceId>) -> Option<FaceId> {
    (set.len() == 1).then(|| *set.first().expect("one face"))
}

fn root(value: &Real) -> Option<f64> {
    let result = value.to_f64().sqrt();
    (result.is_finite() && result > 0.0).then_some(result)
}

fn length(vector: &Vector3) -> Option<f64> {
    root(&vector.norm_squared())
}
