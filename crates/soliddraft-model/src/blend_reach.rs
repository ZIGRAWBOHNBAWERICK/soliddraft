//! What a refused fillet or chamfer runs into, where the kernel says only that there is no room.
//!
//! A blend meets each face of its edge along a line set back from the edge: by `r tan(φ/2)`
//! for a rolling ball of radius `r`, `φ` being the angle between the outward normals of the
//! two faces, and by that face's own distance for a chamfer. Another boundary of a flat face
//! nearer than that lies across the line. The distance is measured from the edge's own line or
//! circle, so what is named is a fact of the part. Where no boundary is that near, the
//! kernel's words stand.

use std::collections::HashMap;

use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{
    Aabb, BodyId, EdgeId, EdgeInfo, FaceId, FaceInfo, FilletStyle, OpTag, SurfaceKind, Topology, Vec3,
};

use crate::document::{BLENDS_MEET, Document, FITS_BETWEEN, RUNS_INTO};
use crate::feature::BlendFeature;

/// The kernel's refusals of a blend for want of room.
const NO_ROOM: [&str; 2] = ["fillet.unsupported-overflow", "chamfer.unsupported-overflow"];

/// The kernel's refusal of a radius that misses one face of an edge altogether.
const TOO_LARGE: &str = "fillet.radius-too-large";

/// What the kernel and this model write before the size a refused blend has to stay under.
const LIMIT: &str = "; radius limit ";

/// What the message of a refused fillet or chamfer has before a smaller size that was built on
/// the same edges, ahead of the limit: "...; builds at 3.99 mm; radius limit 4 mm".
const BUILDS_AT: &str = "; builds at ";

/// The sizes in `message` that follow `marker`.
fn sizes(message: &str, marker: &str) -> impl Iterator<Item = f64> {
    message.split(marker).skip(1).filter_map(|rest| {
        let (size, _) = rest.split_once(" mm")?;
        size.parse().ok().filter(|size: &f64| size.is_finite() && *size > 0.0)
    })
}

/// The smaller size that was built on the edges of a refused fillet or chamfer, if one was: the
/// radius or setback to suggest. One under the limit it states can still be refused for another
/// reason.
pub fn builds_at(message: &str) -> Option<f64> {
    sizes(message, BUILDS_AT).next()
}

/// How many sizes just under a limit are tried. Each refused one may state a smaller limit.
const SIZES: usize = 3;

/// A size just short of the contact that sets `limit`.
fn short_of(limit: f64) -> f64 {
    let size = ((limit - 0.01) * 100.0).round() / 100.0;
    if size > 0.0 { size } else { limit / 2.0 }
}

/// How many points of a boundary are tried before closing in on the nearest.
const TRIES: usize = 64;

/// How far from its edge a blend meets a face, from the edge's parameter 0 to 1.
#[derive(Clone, Copy)]
struct Setback {
    from: f64,
    to: f64,
}

impl Setback {
    fn at(self, t: f64) -> f64 {
        self.from + (self.to - self.from) * t
    }

    fn most(self) -> f64 {
        self.from.max(self.to)
    }
}

/// What a blend reaches first as its sizes grow together.
struct Reached {
    /// The share of the asked sizes at which it gets there.
    share: f64,
    /// The faces beyond the boundaries reached there; none where another picked edge's blend
    /// is what it meets.
    faces: Vec<FaceId>,
    /// The faces beyond the two picked edges whose blends meet there.
    pair: Vec<FaceId>,
}

impl Document {
    /// Why the fillet or chamfer `b` of `edges` on `body` was refused with `message`: what it
    /// runs into, and a smaller size that builds there, where one was found.
    pub(crate) fn blend_refusal(
        &self,
        message: String,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        b: &BlendFeature,
        chamfer: bool,
    ) -> String {
        let mut message = self.with_what_blocks(message, body, edges, b, chamfer);
        // Two setbacks have no one number to stay under.
        if chamfer && b.other_distance.is_some_and(|other| other != b.size) {
            return message;
        }
        // A limit is where one contact ends. Below it the blend can be refused for another reason,
        // which may state a limit of its own, so a size is named only once it was built.
        let stated =
            |message: &str, size: f64| sizes(message, LIMIT).min_by(f64::total_cmp).filter(|limit| *limit <= size);
        let trial = OpTag::new(format!("{tag}.smaller"));
        let mut tried = BlendFeature { other_distance: None, ..b.clone() };
        let mut limit = stated(&message, b.size);
        let mut built = None;
        for _ in 0..SIZES {
            let Some(under) = limit else { break };
            tried.size = short_of(under);
            match self.builds(&trial, &tried, chamfer, edges, body) {
                Ok(()) => built = Some(tried.size),
                Err(why) => limit = stated(&self.with_what_blocks(why, body, edges, &tried, chamfer), tried.size),
            }
            if built.is_some() {
                break;
            }
        }
        // Well clear of every contact, where none of those was built.
        if built.is_none() && tried.size < b.size {
            tried.size = (tried.size * 50.0).floor() / 100.0;
            if tried.size > 0.0 && self.builds(&trial, &tried, chamfer, edges, body).is_ok() {
                built = Some(tried.size);
            }
        }
        if let Some(size) = built
            && let Some(at) = message.find(LIMIT)
        {
            message.insert_str(at, &format!("{BUILDS_AT}{size} mm"));
        }
        message
    }

    /// Whether the fillet or chamfer `b` is made on `edges` of `body`, or why not.
    fn builds(
        &self,
        tag: &OpTag,
        b: &BlendFeature,
        chamfer: bool,
        edges: &[EdgeId],
        body: BodyId,
    ) -> Result<(), String> {
        let made = self.blended(tag, b, chamfer, edges, body);
        let made = made.map_err(|e| self.fillet_reaches(&e, body).unwrap_or_else(|| e.to_string()))?;
        self.kernel().release(made.body).map_err(|e| e.to_string())
    }

    /// `message`, the refusal of the fillet or chamfer `b` of `edges` on `body`, with what
    /// the blend runs into and, where one size says it, the size to stay under. Left as it is
    /// when the kernel refused for another reason or the part's edges show no cause.
    fn with_what_blocks(
        &self,
        message: String,
        body: BodyId,
        edges: &[EdgeId],
        b: &BlendFeature,
        chamfer: bool,
    ) -> String {
        let too_large = message.contains(TOO_LARGE);
        if !too_large && !NO_ROOM.iter().any(|code| message.contains(code)) {
            return message;
        }
        let Ok(topology) = self.view_of(body) else { return message };
        let Some(reached) = self.first_reached(&topology, body, edges, b, chamfer) else { return message };
        // Which face the ball misses says more than what a smaller one reaches, unless the
        // blends meet before that.
        let mut message = message;
        if too_large {
            let stated = sizes(&message, LIMIT).fold(f64::INFINITY, f64::min);
            if reached.pair.is_empty() || reached.share * b.size > stated + 1e-3 {
                return message;
            }
            let ends = [RUNS_INTO, FITS_BETWEEN].into_iter().filter_map(|marker| message.find(marker)).min();
            message.truncate(ends.unwrap_or(message.len()));
        }
        let named = |faces: &[FaceId]| {
            let mut names: Vec<String> = Vec::new();
            for label in faces.iter().filter_map(|face| self.face_label(*face)) {
                if !names.contains(&label.text) {
                    names.push(label.text);
                }
            }
            names
        };
        let names = named(&reached.faces);
        if names.is_empty() && !reached.faces.is_empty() {
            return message;
        }
        // Two sizes or a radius that varies have no one number to stay under.
        let size = match b.fillet_style {
            _ if chamfer => b.other_distance.is_none_or(|d| d == b.size).then_some(b.size),
            FilletStyle::Circular => Some(b.size),
            _ => None,
        };
        let limit = size
            .map_or_else(String::new, |size| format!("{LIMIT}{} mm", (reached.share * size * 1000.0).round() / 1000.0));
        match names.is_empty() {
            true => match named(&reached.pair) {
                at if at.is_empty() => format!("{message}{limit}{BLENDS_MEET}"),
                at => format!("{message}{limit}{BLENDS_MEET} at {}", at.join(" and ")),
            },
            false => format!("{message}{limit}{RUNS_INTO}{}", names.join(" and ")),
        }
    }

    /// The boundary, or other picked blend, that the blend of `edges` reaches first, if it
    /// reaches one at the asked sizes.
    fn first_reached(
        &self,
        topology: &Topology,
        body: BodyId,
        edges: &[EdgeId],
        b: &BlendFeature,
        chamfer: bool,
    ) -> Option<Reached> {
        let infos: HashMap<EdgeId, &EdgeInfo> = topology.edges.iter().map(|e| (e.id, e)).collect();
        let mut curves: HashMap<EdgeId, Option<Curve3>> = HashMap::new();
        let mut curve =
            |id: EdgeId| curves.entry(id).or_insert_with(|| self.kernel().edge_curve(body, id).ok()).clone();
        // The setbacks of the picked edges, by edge and face.
        let mut setbacks: HashMap<(EdgeId, FaceId), Setback> = HashMap::new();
        for e in edges.iter().filter_map(|id| infos.get(id).copied()) {
            let Some(line) = curve(e.id) else { continue };
            for face in e.faces.iter().filter_map(|&f| topology.face(f)).filter(|f| f.surface == SurfaceKind::Plane) {
                if let Some(setback) = self.setback(topology, body, (e, &line), face, b, chamfer) {
                    setbacks.insert((e.id, face.id), setback);
                }
            }
        }
        let mut first: Option<Reached> = None;
        for e in edges.iter().filter_map(|id| infos.get(id).copied()) {
            let Some(line) = curve(e.id) else { continue };
            for face in e.faces.iter().filter_map(|&f| topology.face(f)) {
                let Some(&own) = setbacks.get(&(e.id, face.id)) else { continue };
                for other in face.edges.iter().filter_map(|id| infos.get(id)) {
                    if other.id == e.id || other.vertices.iter().any(|v| e.vertices.contains(v)) {
                        continue;
                    }
                    let Some(&beyond) = other.faces.iter().find(|&&f| f != face.id) else { continue };
                    if topology.face(beyond).is_some_and(|b| continues(face, b)) {
                        continue;
                    }
                    let toward = setbacks.get(&(other.id, face.id)).copied();
                    let within = first.as_ref().map_or(1.0, |r| r.share) + 1e-6;
                    if gap(&e.bbox, &other.bbox) > within * (own.most() + toward.map_or(0.0, Setback::most)) {
                        continue;
                    }
                    let Some(boundary) = curve(other.id) else { continue };
                    let share = share((&line, own), &boundary, toward);
                    if share <= 1e-6 || share > 1.0 + 1e-9 {
                        continue;
                    }
                    let (faces, pair) = match toward {
                        Some(_) => {
                            let own = e.faces.iter().copied().filter(|&f| f != face.id);
                            (Vec::new(), own.chain([beyond]).collect())
                        }
                        None => (vec![beyond], Vec::new()),
                    };
                    match &mut first {
                        Some(r) if (share - r.share).abs() <= 1e-6 => r.faces.extend(faces),
                        Some(r) if share > r.share => {}
                        _ => first = Some(Reached { share, faces, pair }),
                    }
                }
            }
        }
        first
    }

    /// How the blend of the picked edge comes onto `face`. `None` where that is not known.
    fn setback(
        &self,
        topology: &Topology,
        body: BodyId,
        (e, line): (&EdgeInfo, &Curve3),
        face: &FaceInfo,
        b: &BlendFeature,
        chamfer: bool,
    ) -> Option<Setback> {
        let both = |size: f64| Some(Setback { from: size, to: size });
        if chamfer {
            return match b.other_distance.filter(|d| *d != b.size) {
                Some(other) if self.kernel().chamfer_first_face(body, e.id).ok()? != face.id => both(other),
                _ => both(b.size),
            };
        }
        let [a, c] = e.faces[..] else { return None };
        let (a, c) = (topology.face(a)?, topology.face(c)?);
        let tan = match (a.normal, c.normal) {
            (Some(a), Some(c)) => (a.dot(c).clamp(-1.0, 1.0).acos() / 2.0).tan(),
            // A plane meets a cylinder in a circle only when square to its axis.
            _ if [a.surface, c.surface].contains(&SurfaceKind::Cylinder)
                && matches!(line, Curve3::Circle { .. } | Curve3::Arc { .. }) =>
            {
                1.0
            }
            _ => return None,
        };
        if !(tan.is_finite() && tan > 1e-6) {
            return None;
        }
        match b.fillet_style {
            FilletStyle::Circular => both(b.size * tan),
            FilletStyle::Variable { end_radius, reverse } => {
                // The first radius is at the end lower in X, then Y, then Z, or the higher
                // one when reversed.
                let (start, end) = (line.point_at(0.0), line.point_at(1.0));
                let along = [end.x - start.x, end.y - start.y, end.z - start.z];
                let starts_low = along.into_iter().find(|d| d.abs() > 1e-9)? > 0.0;
                let (from, to) = if starts_low != reverse { (b.size, end_radius) } else { (end_radius, b.size) };
                Some(Setback { from: from * tan, to: to * tan })
            }
            _ => None,
        }
    }
}

/// The share of the asked sizes at which the blend of an edge reaches `boundary`, whose own
/// blend, when it is picked too, comes to meet it with the setback `toward`.
fn share((edge, own): (&Curve3, Setback), boundary: &Curve3, toward: Option<Setback>) -> f64 {
    let at = |s: f64| match foot(edge, boundary.point_at(s)) {
        Some((t, distance)) => distance / (own.at(t) + toward.map_or(0.0, |w| w.at(s))),
        None => f64::INFINITY,
    };
    let step = 1.0 / TRIES as f64;
    let (mut least, best) = (0..=TRIES)
        .map(|i| (at(i as f64 * step), i as f64 * step))
        .fold((f64::INFINITY, 0.0), |a, b| if b.0 < a.0 { b } else { a });
    if least.is_infinite() {
        return least;
    }
    let (mut low, mut high) = ((best - step).max(0.0), (best + step).min(1.0));
    for _ in 0..50 {
        let (a, c) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
        let (at_a, at_c) = (at(a), at(c));
        least = least.min(at_a).min(at_c);
        // Past an end of the edge on both sides: the nearest is toward the best try.
        if at_a < at_c || (at_a == at_c && best < c) {
            high = c;
        } else {
            low = a;
        }
    }
    least
}

/// The nearest point of `edge` to `p`, as the edge's parameter there and the distance. `None`
/// past the edge's ends, where its blend does not go, and for a curve with no blend of its own.
fn foot(edge: &Curve3, p: Vec3) -> Option<(f64, f64)> {
    const END: f64 = 1e-9;
    let from_circle = |out: Vec3, normal: Vec3, radius: f64| {
        let height = out.dot(normal);
        ((out - normal * height).length() - radius).hypot(height)
    };
    match *edge {
        Curve3::Line { a, b } => {
            let along = b - a;
            let t = (p - a).dot(along) / along.dot(along);
            (-END..=1.0 + END).contains(&t).then(|| (t.clamp(0.0, 1.0), p.distance(a + along * t)))
        }
        Curve3::Circle { center, normal, radius } => Some((0.0, from_circle(p - center, normal, radius))),
        Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => {
            let out = p - center;
            let angle = out.dot(normal.cross(x_axis)).atan2(out.dot(x_axis)).to_degrees();
            let turned = (angle - start_deg).rem_euclid(360.0);
            let turned = if turned > 360.0 - 1e-7 { 0.0 } else { turned };
            let t = turned / (end_deg - start_deg);
            (t <= 1.0 + END).then(|| (t.min(1.0), from_circle(out, normal, radius)))
        }
        _ => None,
    }
}

/// How far apart two boxes are.
fn gap(a: &Aabb, b: &Aabb) -> f64 {
    let along = |a: (f64, f64), b: (f64, f64)| (b.0 - a.1).max(a.0 - b.1).max(0.0);
    Vec3::new(
        along((a.min.x, a.max.x), (b.min.x, b.max.x)),
        along((a.min.y, a.max.y), (b.min.y, b.max.y)),
        along((a.min.z, a.max.z), (b.min.z, b.max.z)),
    )
    .length()
}

/// Whether `b` is the same plane as `a` going on, as a piece of a split face is.
fn continues(a: &FaceInfo, b: &FaceInfo) -> bool {
    match (a.normal, b.normal) {
        (Some(n), Some(m)) => n.dot(m) > 1.0 - 1e-9 && (b.centroid - a.centroid).dot(n).abs() < 1e-6,
        _ => false,
    }
}
