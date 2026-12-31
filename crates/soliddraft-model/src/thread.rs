//! Cosmetic threads in holes and on shafts: ISO metric sizes and pitches, the designation a
//! drawing and a STEP file write, and the tap drill a threaded hole is drilled with.
//!
//! A thread here is a mark, not geometry. A hole keeps the plain cylinder of its drill and
//! a shaft its own; the part says that the cylinder is threaded, how far, and to which
//! size. The viewport draws the mark on the wall, a drawing calls it out by its designation
//! (`M6x1-6H` in a hole, `M8x1.25-6g` on a shaft), and a STEP file carries the designation
//! on the cylinder's diameter.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{
    BodyId, CurveKind, EdgeId, EnclosedSupport, ExactSupport, FaceId, HoleDepth, HoleHead, HolePart, SupportEntity,
    SurfaceKind, Topology, Vec3,
};

use crate::document::{Document, FeatureStatus};
use crate::evaluate::Built;
use crate::feature::{Feature, FeatureId, FeatureKind, PlaneRef};
use crate::reference::{self, EdgeRef, FaceFingerprint, FaceRef, Generator, NameMap, ReferenceSlot, View};

/// One ISO metric size: its nominal diameter, coarse pitch, the fine pitches ISO 262
/// selects for it, and the drill ISO 2306 gives for the coarse thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetricSize {
    /// Nominal (major) diameter in millimetres.
    pub nominal: f64,
    /// The coarse pitch.
    pub coarse: f64,
    /// The fine pitches, coarsest first.
    pub fine: &'static [f64],
    /// The tap drill for the coarse pitch.
    pub coarse_drill: f64,
}

impl MetricSize {
    /// Every pitch of the size, coarse first.
    pub fn pitches(&self) -> impl Iterator<Item = f64> + '_ {
        std::iter::once(self.coarse).chain(self.fine.iter().copied())
    }

    /// True when `pitch` is one of the size's pitches.
    pub fn has_pitch(&self, pitch: f64) -> bool {
        self.pitches().any(|p| same(p, pitch))
    }
}

const fn size(nominal: f64, coarse: f64, fine: &'static [f64], coarse_drill: f64) -> MetricSize {
    MetricSize { nominal, coarse, fine, coarse_drill }
}

/// ISO 262 selected sizes for screws, bolts and nuts, M1.6 to M64.
pub const METRIC: &[MetricSize] = &[
    size(1.6, 0.35, &[], 1.25),
    size(2.0, 0.4, &[], 1.6),
    size(2.5, 0.45, &[], 2.05),
    size(3.0, 0.5, &[], 2.5),
    size(3.5, 0.6, &[], 2.9),
    size(4.0, 0.7, &[], 3.3),
    size(5.0, 0.8, &[], 4.2),
    size(6.0, 1.0, &[], 5.0),
    size(8.0, 1.25, &[1.0], 6.8),
    size(10.0, 1.5, &[1.25, 1.0], 8.5),
    size(12.0, 1.75, &[1.5, 1.25], 10.2),
    size(14.0, 2.0, &[1.5], 12.0),
    size(16.0, 2.0, &[1.5], 14.0),
    size(18.0, 2.5, &[2.0, 1.5], 15.5),
    size(20.0, 2.5, &[2.0, 1.5], 17.5),
    size(22.0, 2.5, &[2.0, 1.5], 19.5),
    size(24.0, 3.0, &[2.0], 21.0),
    size(27.0, 3.0, &[2.0], 24.0),
    size(30.0, 3.5, &[2.0], 26.5),
    size(33.0, 3.5, &[2.0], 29.5),
    size(36.0, 4.0, &[3.0], 32.0),
    size(39.0, 4.0, &[3.0], 35.0),
    size(42.0, 4.5, &[3.0], 37.5),
    size(45.0, 4.5, &[3.0], 40.5),
    size(48.0, 5.0, &[3.0], 43.0),
    size(52.0, 5.0, &[4.0], 47.0),
    size(56.0, 5.5, &[4.0], 50.5),
    size(60.0, 5.5, &[4.0], 54.5),
    size(64.0, 6.0, &[4.0], 58.0),
];

/// Tolerance classes of an internal thread (ISO 965-1), the medium class first.
pub const INTERNAL_CLASSES: &[&str] = &["6H", "4H", "5H", "7H", "6G"];

/// Tolerance classes of an external thread (ISO 965-1), the medium class first.
pub const EXTERNAL_CLASSES: &[&str] = &["6g", "4h", "6h", "6e", "8g"];

/// True for a class as ISO 965-1 writes one: a grade and a position, for the pitch diameter
/// alone or for it and then the crest, in the same position.
fn is_class(class: &str, grade: std::ops::RangeInclusive<u8>, position: std::ops::RangeInclusive<u8>) -> bool {
    match *class.as_bytes() {
        [g, p] => grade.contains(&g) && position.contains(&p),
        [g, p, crest, q] => grade.contains(&g) && position.contains(&p) && grade.contains(&crest) && p == q,
        _ => false,
    }
}

/// True for a tolerance class of an internal thread as ISO 965-1 writes it: a grade from
/// 4 to 8 and the position G or H (`6H`), or the pitch diameter's class and then the minor
/// diameter's, in the same position (`5H6H`).
pub fn is_internal_class(class: &str) -> bool {
    is_class(class, b'4'..=b'8', b'G'..=b'H')
}

/// True for a tolerance class of an external thread as ISO 965-1 writes it: a grade from 3
/// to 9 and a position from a to h (`6g`), or the pitch diameter's class and then the major
/// diameter's, in the same position (`5g6g`).
pub fn is_external_class(class: &str) -> bool {
    is_class(class, b'3'..=b'9', b'a'..=b'h')
}

/// True for the designation of a metric thread on a shaft, such as `M8x1.25-6g`: ISO 965-1
/// writes the class of an external thread in small letters.
pub fn is_external(designation: &str) -> bool {
    designation.trim().rsplit_once('-').is_some_and(|(_, class)| is_external_class(class))
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The ISO metric size with this nominal diameter.
pub fn metric(nominal: f64) -> Option<&'static MetricSize> {
    METRIC.iter().find(|s| same(s.nominal, nominal))
}

/// A number as a designation writes it: `6`, `1.25`, `0.35`.
fn number(value: f64) -> String {
    let text = format!("{:.3}", value);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A cosmetic thread, in a hole or on a shaft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleThread {
    /// Nominal (major) diameter in millimetres: 6 for M6.
    pub size: f64,
    /// Pitch in millimetres.
    pub pitch: f64,
    /// Tolerance class, such as `6H` or `2B`.
    pub class: String,
    /// How far the thread goes from the face the hole starts on, or from the edge a shaft's
    /// thread starts at, in millimetres. `None` threads the whole wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    /// Explicit callout designation for non-ISO threads (e.g. `1/4-20 UNC-2B`, `1/4-18 NPT`).
    /// `None` formats as ISO metric `M{size}x{pitch}-{class}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designation_override: Option<String>,
}

impl HoleThread {
    /// The coarse thread of a size, in the medium class, along the whole wall.
    pub fn coarse(size: &MetricSize) -> HoleThread {
        HoleThread {
            size: size.nominal,
            pitch: size.coarse,
            class: INTERNAL_CLASSES[0].to_owned(),
            length: None,
            designation_override: None,
        }
    }

    /// The coarse thread of a size on a shaft, in the medium class, along the whole wall.
    pub fn coarse_on_shaft(size: &MetricSize) -> HoleThread {
        HoleThread { class: EXTERNAL_CLASSES[0].to_owned(), ..HoleThread::coarse(size) }
    }

    /// The designation as a drawing and a STEP file write it, such as `M6x1-6H`,
    /// `M8x1-6H`, or `1/4-20 UNC-2B`. For ISO metric threads the pitch is always
    /// written, coarse or fine, so nobody has to know which pitch is the coarse one.
    pub fn designation(&self) -> String {
        if let Some(custom) = self.designation_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return custom.to_owned();
        }
        let class = self.class.trim();
        let mut text = format!("M{}x{}", number(self.size), number(self.pitch));
        if !class.is_empty() {
            text.push('-');
            text.push_str(class);
        }
        text
    }

    /// The table entry of the size, when it is an ISO metric size.
    pub fn metric(&self) -> Option<&'static MetricSize> {
        metric(self.size)
    }

    /// True for the coarse pitch of the size.
    pub fn is_coarse(&self) -> bool {
        self.metric().is_some_and(|s| same(s.coarse, self.pitch))
    }

    /// The drill the thread is tapped in: ISO 2306's drill for a coarse thread, else the
    /// nominal diameter less the pitch, to a tenth of a millimetre.
    pub fn tap_drill(&self) -> f64 {
        match self.metric() {
            Some(size) if self.is_coarse() => size.coarse_drill,
            _ => ((self.size - self.pitch) * 10.0).round() / 10.0,
        }
    }

    /// The basic minor diameter of the internal thread (ISO 724): the smallest hole
    /// the thread can be cut in.
    pub fn minor(&self) -> f64 {
        self.size - 1.082_532 * self.pitch
    }

    /// The basic pitch diameter (ISO 724), which is about what a shaft is turned to before
    /// its thread is rolled.
    pub fn pitch_diameter(&self) -> f64 {
        self.size - 0.649_519 * self.pitch
    }

    /// Why the size, the pitch or the class is not one of the standard's, for people.
    fn size_problem(&self, is_class: fn(&str) -> bool, classes: &str) -> Option<String> {
        if self.designation_override.is_some() {
            if !(self.size.is_finite() && self.size > 0.0 && self.pitch.is_finite() && self.pitch > 0.0) {
                return Some("Thread major diameter and pitch must be positive.".to_owned());
            }
        } else {
            let Some(size) = self.metric() else {
                return Some(format!("M{} is not an ISO metric thread size.", number(self.size)));
            };
            if !size.has_pitch(self.pitch) {
                let pitches: Vec<String> = size.pitches().map(number).collect();
                return Some(format!(
                    "M{} has no {} mm pitch; its pitches are {}.",
                    number(self.size),
                    number(self.pitch),
                    pitches.join(", ")
                ));
            }
            // An ISO metric thread takes an ISO 965-1 class; a thread with its own
            // designation (UNC, NPT and the like) carries its standard's class instead.
            if !is_class(self.class.trim()) {
                return Some(format!("{} is not a tolerance class of {classes}", self.class.trim()));
            }
        }
        None
    }

    /// Why the thread is none a shaft can have, for people, or `None`.
    pub fn shaft_problem(&self) -> Option<String> {
        const CLASSES: &str = "an external thread: a grade from 3 to 9 and a letter from a to h, such as 6g, or the \
                               pitch and crest classes, such as 5g6g.";
        let length = self.length.is_some_and(|length| !(length.is_finite() && length > 0.0));
        self.size_problem(is_external_class, CLASSES)
            .or_else(|| length.then(|| "The thread length must be more than zero.".to_owned()))
    }

    /// Why the thread cannot be on a shaft of this diameter whose wall is `wall` long, for
    /// people, or `None` when it can.
    pub fn problem_on_shaft(&self, diameter: f64, wall: f64) -> Option<String> {
        if let Some(problem) = self.shaft_problem() {
            return Some(problem);
        }
        if diameter > self.size + 1e-6 || diameter < self.pitch_diameter() - 1e-6 {
            return Some(format!(
                "A {} thread goes on a shaft from Ø{} to Ø{}; this shaft is Ø{}.",
                self.designation(),
                number(self.pitch_diameter()),
                number(self.size),
                number(diameter)
            ));
        }
        self.length.filter(|length| *length > wall + 1e-6).map(|length| {
            format!("The thread is {} mm long but this length of the shaft is {} mm.", number(length), number(wall))
        })
    }

    /// Why the thread cannot be cut in this hole, for people, or `None` when it can.
    pub fn problem(&self, diameter: f64, depth: &HoleDepth, head: Option<&HoleHead>) -> Option<String> {
        const CLASSES: &str = "an internal thread: a grade from 4 to 8 and G or H, such as 6H, or the pitch and crest \
                               classes, such as 5H6H.";
        if let Some(problem) = self.size_problem(is_internal_class, CLASSES) {
            return Some(problem);
        }
        let tapered_pipe = matches!(self.class.trim(), "NPT" | "Rc" | "PT");
        let min_drill = if tapered_pipe { 0.0 } else { self.minor() - 1e-6 };
        if diameter >= self.size - 1e-9 || diameter <= 0.0 || diameter < min_drill {
            return Some(format!(
                "A {} thread is cut in a hole from Ø{} to under Ø{}; this hole is Ø{}.",
                self.designation(),
                number(if tapered_pipe { 0.0 } else { self.minor() }),
                number(self.size),
                number(diameter)
            ));
        }
        if let Some(length) = self.length {
            if !(length.is_finite() && length > 0.0) {
                return Some("The thread length must be more than zero.".to_owned());
            }
            if let HoleDepth::Blind { depth } = depth
                && length > depth + 1e-9
            {
                return Some(format!(
                    "The thread is {} mm long but the hole is {} mm deep.",
                    number(length),
                    number(*depth)
                ));
            }
            // The straight wall starts under the head: a thread that ends in the head
            // has no wall to be cut in.
            let start = match head {
                Some(HoleHead::Counterbore { depth, .. }) => Some(("counterbore", *depth)),
                Some(HoleHead::Countersink { diameter: sink, angle_deg }) => {
                    Some(("countersink", (sink - diameter) / 2.0 / (angle_deg.to_radians() / 2.0).tan()))
                }
                None => None,
            };
            if let Some((head, start)) = start
                && length <= start + 1e-9
            {
                return Some(format!("The thread ends inside the {} mm {head}.", number(start)));
            }
        }
        None
    }
}

/// The mark of a thread on a shaft, whose round wall keeps its plain cylinder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaftThread {
    /// The round edge the thread starts at, where the shaft's wall meets its end or a
    /// chamfer.
    pub edge: Box<EdgeRef>,
    /// The thread. Its length is measured along the wall from the edge.
    pub thread: HoleThread,
}

impl ShaftThread {
    /// The name of the shaft's wall: the round face beside the edge.
    pub fn wall(&self) -> Option<&FaceRef> {
        self.edge.faces.iter().find(|face| face.fingerprint.surface == SurfaceKind::Cylinder)
    }
}

/// One threaded wall as the part's body has it now, of a hole or of a shaft: where the
/// thread runs, for a viewport to draw its mark and for the part's manufacturing
/// information to state. Lengths are in millimetres along `direction` from `entry`.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadedWall {
    /// True for a shaft's wall and false for a hole's.
    pub on_shaft: bool,
    /// The hole or thread feature.
    pub feature: FeatureId,
    /// Which of its holes, from zero.
    pub placement: usize,
    /// The thread.
    pub thread: HoleThread,
    /// The point of the axis in the face the hole starts on, or level with the edge a
    /// shaft's thread starts at.
    pub entry: Vec3,
    /// The drilling direction, or the way a shaft's wall goes from there: a unit vector.
    pub direction: Vec3,
    /// The radius of the wall.
    pub radius: f64,
    /// The body that has the wall: in a part of several bodies, the one the hole is in.
    pub body: BodyId,
    /// The faces of the wall on that body.
    pub faces: Vec<FaceId>,
    /// Where the hole starts now: zero, or deeper where a later cut took material off
    /// the face it was drilled from.
    pub top: f64,
    /// Where the thread runs on what is left of the wall, in order: one stretch, or
    /// several where later cuts took the wall away all round between them. A cut that
    /// takes away part of the way round leaves the stretch whole; the wall's faces say
    /// which part is left.
    pub spans: Vec<(f64, f64)>,
    /// True when the thread runs out at the far end of a through hole.
    pub through: bool,
}

impl ThreadedWall {
    /// Where the thread starts on the wall.
    pub fn start(&self) -> f64 {
        self.spans.first().map_or(self.top, |span| span.0)
    }

    /// Where the thread ends on the wall.
    pub fn end(&self) -> f64 {
        self.spans.last().map_or(self.top, |span| span.1)
    }

    /// How deep the thread goes from the face the hole starts on now, to the micrometre,
    /// for a thread that does not run out through the hole.
    pub fn depth(&self) -> Option<f64> {
        (!self.through).then(|| ((self.end() - self.top) * 1e6).round() / 1e6)
    }
}

/// The surviving drilled wall measured from its original entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoleExtent {
    /// Distance to the current opening, including a surviving head.
    pub top: f64,
    /// Whether the bore exits the body, or ends at a floor or drill point.
    pub depth: HoleDepth,
}

/// The stretch of the hole's axis a face covers, from its edges' ends and middles, in
/// millimetres along `direction` from `entry`.
fn reach(topology: &Topology, face: FaceId, entry: Vec3, direction: Vec3) -> Option<(f64, f64)> {
    let info = topology.face(face)?;
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for edge in info.edges.iter().filter_map(|e| topology.edge(*e)) {
        let points = edge
            .vertices
            .iter()
            .filter_map(|v| topology.vertices.iter().find(|x| x.id == *v))
            .map(|v| v.position)
            .chain([edge.midpoint]);
        for p in points {
            let along = (p - entry).dot(direction);
            low = low.min(along);
            high = high.max(along);
        }
    }
    (low <= high).then_some((low, high))
}

/// Stretches that overlap or touch, as one.
fn merged(mut spans: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (low, high) in spans {
        match out.last_mut() {
            Some(last) if low <= last.1 + 1e-6 => last.1 = last.1.max(high),
            _ => out.push((low, high)),
        }
    }
    out
}

impl Document {
    /// The persistent name of part `part` of hole `placement` of feature `feature`, a face
    /// of the surface `surface`.
    fn hole_face(&self, feature: &Feature, placement: usize, part: HolePart, surface: SurfaceKind) -> FaceRef {
        Self::named_face(feature, Generator::Hole { placement: placement as u32, part }, surface)
    }

    fn named_face(feature: &Feature, generator: Generator, surface: SurfaceKind) -> FaceRef {
        FaceRef {
            feature: feature.id,
            label: format!("{} \u{b7} {generator}", feature.name),
            generator,
            ordinal: 0,
            of: Default::default(),
            fingerprint: FaceFingerprint { surface, normal: None, centroid: Vec3::ZERO, area: 0.0 },
        }
    }

    /// The persistent name of the main wall of hole `placement` of feature `feature`.
    pub(crate) fn hole_wall(&self, feature: &Feature, placement: usize) -> FaceRef {
        self.hole_face(feature, placement, HolePart::Wall, SurfaceKind::Cylinder)
    }

    /// The point of each of a hole feature's holes in the face it starts on, with the
    /// drilling direction, a unit vector, as the body the hole was drilled in had them.
    fn hole_axes(&self, feature: &Feature, hole: &crate::feature::HoleFeature) -> Option<(Vec<Vec3>, Vec3)> {
        let (_, drilled) = self.bodies_before(feature.id).into_iter().find(|(key, _)| *key == feature.body)?;
        let plane = self.plane_of(&PlaneRef::Face { face: hole.face.clone() }, drilled).ok()?;
        // A Hole Wizard hole can be drilled along the face normal, and takes its points
        // from its position sketch.
        let flip = hole.wizard.as_ref().is_some_and(|w| w.flip_direction);
        let direction = if flip { plane.normal } else { -plane.normal };
        let points = self.hole_points(hole).ok()?;
        let entries = points.iter().map(|p| plane.origin + plane.x_dir * p.u + plane.y_dir() * p.v).collect();
        Some((entries, direction))
    }

    /// The part's bodies with their faces: the one body, or each of several.
    fn body_views(&self) -> Vec<(BodyId, Arc<Topology>)> {
        self.live_bodies().into_iter().filter_map(|(_, body)| Some((body, self.view_of(body).ok()?))).collect()
    }

    /// What is left of the wall of hole `placement` of `feature`, on the body that has it.
    fn drilled(
        &self,
        feature: &Feature,
        placement: usize,
        entry: Vec3,
        direction: Vec3,
        bodies: &[(BodyId, Arc<Topology>)],
        names: &reference::NameMap,
    ) -> Option<Drilled> {
        let wall = self.hole_wall(feature, placement);
        let (body, topology, faces) = bodies.iter().find_map(|(body, topology)| {
            let faces = reference::resolve_faces(&wall, &View::new(topology), names).ok()?;
            (!faces.is_empty()).then_some((*body, topology, faces))
        })?;
        let view = View::new(topology);
        // Where the hole starts now: the top of what is left of its near stages, its head
        // and its wall.
        let stack = match &feature.kind {
            FeatureKind::Hole(hole) => hole.stack(),
            _ => Default::default(),
        };
        let stages = stack.near.iter().chain(&stack.under_head).flat_map(|stage| {
            [(HolePart::Wall, SurfaceKind::Cylinder), (HolePart::Countersink, SurfaceKind::Cone)].map(
                |(part, surface)| {
                    let generator = Generator::HoleStage { placement: placement as u32, stage: stage.id, part };
                    Self::named_face(feature, generator, surface)
                },
            )
        });
        // A countersink's clearance bore is the core's entry, above the cone.
        let clearance = (stack.clearance > 0.0).then_some((HolePart::Entry, SurfaceKind::Cylinder));
        let head = [(HolePart::CounterboreWall, SurfaceKind::Cylinder), (HolePart::Countersink, SurfaceKind::Cone)]
            .into_iter()
            .chain(clearance)
            .map(|(part, surface)| self.hole_face(feature, placement, part, surface))
            .chain(stages)
            .filter_map(|face| reference::resolve_faces(&face, &view, names).ok())
            .flatten();
        let reach_of_wall: Vec<(f64, f64)> =
            faces.iter().filter_map(|face| reach(topology, *face, entry, direction)).collect();
        let top = head
            .filter_map(|face| reach(topology, face, entry, direction))
            .chain(reach_of_wall.iter().copied())
            .map(|(low, _)| low)
            .fold(f64::INFINITY, f64::min)
            .max(0.0);
        let spans = merged(reach_of_wall);
        let bottom = spans.last()?.1;
        let has_cap = [(HolePart::Floor, SurfaceKind::Plane), (HolePart::Tip, SurfaceKind::Cone)].into_iter().any(
            |(part, surface)| {
                reference::resolve_faces(&self.hole_face(feature, placement, part, surface), &view, names).is_ok()
            },
        );
        let depth = if has_cap { HoleDepth::Blind { depth: bottom } } else { HoleDepth::Through };
        Some(Drilled { body, faces, extent: HoleExtent { top, depth }, spans })
    }

    /// Where hole `placement` of hole feature `id` starts now, in millimetres along its
    /// drilling direction from the face it was drilled from: zero, or deeper where a later
    /// cut took material off that face. `None` when the hole's wall is gone.
    pub fn hole_top(&self, id: FeatureId, placement: usize) -> Option<f64> {
        self.hole_extents(id).get(placement).copied().flatten().map(|extent| extent.top)
    }

    /// The bore depth and opening of each placement on the current bodies.
    pub fn hole_extents(&self, id: FeatureId) -> Vec<Option<HoleExtent>> {
        self.hole_extents_on(id, &self.body_views())
    }

    /// What the hole made before a later edit removed its walls.
    pub(crate) fn original_hole_extents(&self, id: FeatureId) -> Vec<Option<HoleExtent>> {
        self.body_after(id)
            .and_then(|body| self.view_of(body).ok().map(|topology| (body, topology)))
            .map_or_else(Vec::new, |body| self.hole_extents_on(id, &[body]))
    }

    fn hole_extents_on(&self, id: FeatureId, bodies: &[(BodyId, Arc<Topology>)]) -> Vec<Option<HoleExtent>> {
        let Some(feature) = self.feature(id) else { return Vec::new() };
        let FeatureKind::Hole(hole) = &feature.kind else { return Vec::new() };
        let Some((entries, direction)) = self.hole_axes(feature, hole) else { return Vec::new() };
        let names = self.name_map();
        entries
            .into_iter()
            .enumerate()
            .map(|(placement, entry)| {
                self.drilled(feature, placement, entry, direction, bodies, &names).map(|d| d.extent)
            })
            .collect()
    }

    /// Every threaded wall that the body still has, with the stretches the thread covers on
    /// it: those of the threaded holes, then those of the shafts. A wall a later feature took away has none, and neither has
    /// one whose threaded part a later feature took away; one it shortened has what is
    /// left. In a part of several bodies, each wall is on the body that has it.
    pub fn threaded_walls(&self) -> Vec<ThreadedWall> {
        let threaded_holes: Vec<_> = self
            .features()
            .iter()
            .filter_map(|feature| {
                let FeatureKind::Hole(hole) = &feature.kind else { return None };
                let thread = hole.thread.as_ref()?;
                (self.status(feature.id) == Some(&FeatureStatus::Ok)).then_some((feature, hole, thread))
            })
            .collect();
        let shafts: Vec<(&Feature, &ShaftThread)> = self
            .features()
            .iter()
            .filter_map(|feature| {
                let FeatureKind::Thread(thread) = &feature.kind else { return None };
                (self.status(feature.id) == Some(&FeatureStatus::Ok)).then_some((feature, thread))
            })
            .collect();
        if threaded_holes.is_empty() && shafts.is_empty() {
            return Vec::new();
        }
        let bodies = self.body_views();
        let names = self.name_map();
        let mut radii: std::collections::HashMap<BodyId, std::collections::HashMap<FaceId, f64>> = Default::default();
        let mut out = Vec::new();
        for (feature, hole, thread) in threaded_holes {
            let Some((entries, direction)) = self.hole_axes(feature, hole) else { continue };
            for (placement, entry) in entries.into_iter().enumerate() {
                let Some(Drilled { body, faces, extent, spans: wall }) =
                    self.drilled(feature, placement, entry, direction, &bodies, &names)
                else {
                    continue;
                };
                let bottom = wall.last().map_or(0.0, |span| span.1);
                let length = thread.length.unwrap_or(f64::INFINITY);
                let spans: Vec<(f64, f64)> = wall
                    .iter()
                    .map(|(low, high)| (low.max(0.0), high.min(length)))
                    .filter(|(low, high)| *high > low + 1e-6)
                    .collect();
                if spans.is_empty() {
                    continue;
                }
                let through = matches!(extent.depth, HoleDepth::Through) && length >= bottom - 1e-6;
                let radius = radii.entry(body).or_insert_with(|| {
                    self.kernel
                        .face_carriers(body)
                        .map(|carriers| carriers.into_iter().filter_map(|c| Some((c.id, c.axis?.radius))).collect())
                        .unwrap_or_default()
                });
                let radius = faces.iter().find_map(|face| radius.get(face).copied());
                out.push(ThreadedWall {
                    on_shaft: false,
                    feature: feature.id,
                    placement,
                    thread: thread.clone(),
                    entry,
                    direction,
                    radius: radius.unwrap_or(hole.diameter / 2.0),
                    body,
                    faces,
                    top: extent.top,
                    spans,
                    through,
                });
            }
        }
        out.extend(
            shafts.into_iter().filter_map(|(feature, thread)| self.shaft_wall(feature, thread, &bodies, &names)),
        );
        out
    }

    /// What is left of a shaft's threaded wall, on the body that has it.
    fn shaft_wall(
        &self,
        feature: &Feature,
        marked: &ShaftThread,
        bodies: &[(BodyId, Arc<Topology>)],
        names: &NameMap,
    ) -> Option<ThreadedWall> {
        // The edge is where the feature found it. A later one may have taken it away.
        let (_, before) = self.bodies_before(feature.id).into_iter().find(|(key, _)| *key == feature.body)?;
        let topology = self.view_of(before).ok()?;
        let edge = reference::resolve_edge(&marked.edge, &View::new(&topology), names).ok()?;
        let shaft = self.shaft_at(before, &topology, edge).ok()?;
        let wall = marked.wall()?;
        let (body, topology, faces) = bodies.iter().find_map(|(body, topology)| {
            let faces = reference::resolve_faces(wall, &View::new(topology), names).ok()?;
            (!faces.is_empty()).then_some((*body, topology, faces))
        })?;
        // A collar or a groove leaves pieces of the same wall beyond it and behind the edge.
        // Only what lies on the shaft the thread was put on is its wall.
        let (faces, reaches): (Vec<FaceId>, Vec<(f64, f64)>) =
            faces.into_iter().filter_map(|face| Some((face, shaft.stretch(topology, face)?))).unzip();
        let length = marked.thread.length.unwrap_or(shaft.length);
        let left: Vec<(f64, f64)> = merged(reaches);
        let top = left.first()?.0;
        let spans: Vec<(f64, f64)> = left
            .into_iter()
            .map(|(low, high)| (low, high.min(length)))
            .filter(|(low, high)| *high > low + 1e-6)
            .collect();
        (!spans.is_empty()).then(|| ThreadedWall {
            on_shaft: true,
            feature: feature.id,
            placement: 0,
            thread: marked.thread.clone(),
            entry: shaft.entry,
            direction: shaft.direction,
            radius: shaft.radius,
            body,
            faces,
            top,
            spans,
            through: false,
        })
    }

    /// The diameter of the shaft beside an edge of the part, and how long its wall is from
    /// there. `None` when the edge is no end of a shaft's wall.
    pub fn shaft_beside(&self, edge: &EdgeRef) -> Option<(f64, f64)> {
        let names = self.name_map();
        self.body_views().into_iter().find_map(|(body, topology)| {
            let edge = reference::resolve_edge(edge, &View::new(&topology), &names).ok()?;
            let shaft = self.shaft_at(body, &topology, edge).ok()?;
            Some((shaft.radius * 2.0, shaft.length))
        })
    }

    /// The shaft whose wall begins at a round edge, or why there is none, for people.
    pub(crate) fn shaft_at(&self, body: BodyId, topology: &Topology, edge: EdgeId) -> Result<Shaft, String> {
        const PICK: &str = "Pick the round edge at an end of the shaft, where the thread starts.";
        let edge = topology.edge(edge).filter(|edge| edge.curve == CurveKind::Circle).ok_or(PICK)?;
        let carriers = self.kernel.face_carriers(body).map_err(|_| PICK)?;
        let wall = edge.faces.iter().find_map(|face| {
            let carrier = carriers.iter().find(|carrier| carrier.id == *face)?;
            Some((*face, carrier.axis?))
        });
        let (face, axis) = wall.ok_or(PICK)?;
        match self.faces_away_from_axis(body, face) {
            Some(true) => {}
            Some(false) => return Err("This edge is a hole's. Give the hole a thread instead.".into()),
            None => return Err("A thread mark needs a round face whose outside can be told; this one cannot.".into()),
        }
        let entry = axis.point + axis.direction * (edge.midpoint - axis.point).dot(axis.direction);
        let (low, high) = reach(topology, face, entry, axis.direction).ok_or(PICK)?;
        let (direction, length) = if high >= -low { (axis.direction, high) } else { (-axis.direction, -low) };
        Ok(Shaft { entry, direction, radius: axis.radius, length })
    }

    /// Whether a round face looks away from its axis, as a shaft's does, or towards it, as
    /// a hole's does. `None` when the kernel cannot say.
    fn faces_away_from_axis(&self, body: BodyId, face: FaceId) -> Option<bool> {
        let entity = SupportEntity::Face(face);
        match self.kernel.entity_support(body, entity) {
            Ok(ExactSupport::Axis(axis)) => return axis.radius?.outward,
            Ok(ExactSupport::Enclosed(support)) => {
                if let EnclosedSupport::Axis { outward, .. } = *support {
                    return outward;
                }
            }
            _ => {}
        }
        // A shaft at an angle to the axes of the part has no exact support, only an enclosed one.
        match self.kernel.entity_support_enclosed(body, entity) {
            Ok(EnclosedSupport::Axis { outward, .. }) => outward,
            _ => None,
        }
    }

    /// Checks a thread mark against the shaft it is on. The body stays as it is.
    pub(crate) fn build_thread(&self, marked: &ShaftThread, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "A thread needs a shaft to go on.") };
        let topology = match self.view_of(body) {
            Ok(topology) => topology,
            Err(error) => return Built::failed(current, error.to_string()),
        };
        let view = View::new(&topology);
        let edge = match reference::resolve_edge(&marked.edge, &view, &self.name_map()) {
            Ok(edge) => edge,
            Err(lost) => {
                let repair = lost.into_repair(ReferenceSlot::Edge { index: 0 }, &view);
                return Built::pass(FeatureStatus::RepairNeeded(vec![repair]), current);
            }
        };
        let problem = match self.shaft_at(body, &topology, edge) {
            Ok(shaft) => marked.thread.problem_on_shaft(shaft.radius * 2.0, shaft.length),
            Err(why) => Some(why),
        };
        match problem {
            Some(problem) => Built::failed(current, problem),
            None => Built::pass(FeatureStatus::Ok, current),
        }
    }
}

/// A shaft as a thread on it is measured.
pub(crate) struct Shaft {
    /// The point of its axis level with the edge the thread starts at.
    entry: Vec3,
    /// The way its wall goes from there, a unit vector.
    direction: Vec3,
    /// Its radius.
    radius: f64,
    /// How long its wall is from there.
    length: f64,
}

impl Shaft {
    /// The stretch of this shaft that a face covers, or `None` when it covers none of it.
    fn stretch(&self, topology: &Topology, face: FaceId) -> Option<(f64, f64)> {
        let (low, high) = reach(topology, face, self.entry, self.direction)?;
        let (low, high) = (low.max(0.0), high.min(self.length));
        (high > low + 1e-6).then_some((low, high))
    }
}

/// What is left of a hole's wall on the body that has it.
struct Drilled {
    body: BodyId,
    faces: Vec<FaceId>,
    extent: HoleExtent,
    /// The stretches the wall covers, in order.
    spans: Vec<(f64, f64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designations_write_the_pitch_and_class() {
        let m6 = HoleThread::coarse(metric(6.0).unwrap());
        assert_eq!(m6.designation(), "M6x1-6H");
        let fine = HoleThread { pitch: 1.0, ..HoleThread::coarse(metric(8.0).unwrap()) };
        assert_eq!(fine.designation(), "M8x1-6H");
        let small = HoleThread::coarse(metric(1.6).unwrap());
        assert_eq!(small.designation(), "M1.6x0.35-6H");
    }

    #[test]
    fn tap_drills_follow_iso_2306_and_d_minus_p() {
        assert_eq!(HoleThread::coarse(metric(6.0).unwrap()).tap_drill(), 5.0);
        assert_eq!(HoleThread::coarse(metric(8.0).unwrap()).tap_drill(), 6.8);
        assert_eq!(HoleThread::coarse(metric(12.0).unwrap()).tap_drill(), 10.2);
        let fine = |nominal, pitch| HoleThread { pitch, ..HoleThread::coarse(metric(nominal).unwrap()) };
        assert_eq!(fine(8.0, 1.0).tap_drill(), 7.0);
        assert_eq!(fine(10.0, 1.25).tap_drill(), 8.8);
        assert_eq!(fine(12.0, 1.25).tap_drill(), 10.8);
        // Every tap drill lies where the thread can be cut.
        for size in METRIC {
            for pitch in size.pitches() {
                let thread = HoleThread { pitch, ..HoleThread::coarse(size) };
                assert_eq!(
                    thread.problem(thread.tap_drill(), &HoleDepth::Through, None),
                    None,
                    "{}",
                    thread.designation()
                );
            }
        }
    }

    #[test]
    fn only_internal_tolerance_classes_are_taken() {
        let m6 = HoleThread::coarse(metric(6.0).unwrap());
        for class in INTERNAL_CLASSES.iter().copied().chain(["4G", "8H", "5H6H", "4G6G", " 6H "]) {
            let thread = HoleThread { class: class.into(), ..m6.clone() };
            assert_eq!(thread.problem(5.0, &HoleDepth::Through, None), None, "{class}");
        }
        // A number, a word, an external class, a grade or position ISO 965-1 has not got
        // for a nut, and two classes in different positions.
        for class in ["99", "6NOPE", "6h", "6g", "3H", "9H", "6E", "6F", "H6", "5G6H", "6H6", "6H6H6H", ""] {
            let thread = HoleThread { class: class.into(), ..m6.clone() };
            assert!(thread.problem(5.0, &HoleDepth::Through, None).is_some(), "{class:?} is refused");
            assert!(!is_internal_class(class), "{class:?}");
        }
    }

    #[test]
    fn problems_are_named() {
        let m6 = HoleThread::coarse(metric(6.0).unwrap());
        let through = HoleDepth::Through;
        assert!(m6.problem(6.0, &through, None).unwrap().contains("this hole is Ø6"));
        assert!(m6.problem(4.5, &through, None).is_some());
        let odd = HoleThread { pitch: 0.75, ..m6.clone() };
        assert_eq!(odd.problem(5.0, &through, None).unwrap(), "M6 has no 0.75 mm pitch; its pitches are 1.");
        let long = HoleThread { length: Some(14.0), ..m6.clone() };
        assert_eq!(
            long.problem(5.0, &HoleDepth::Blind { depth: 12.0 }, None).unwrap(),
            "The thread is 14 mm long but the hole is 12 mm deep."
        );
        let short = HoleThread { length: Some(3.0), ..m6.clone() };
        let counterbore = HoleHead::Counterbore { diameter: 11.0, depth: 4.0 };
        assert!(short.problem(5.0, &through, Some(&counterbore)).unwrap().contains("counterbore"));
        // A Ø12 90° countersink on a Ø5 drill reaches 3.5 mm down: a 3 mm thread ends in it.
        let countersink = HoleHead::Countersink { diameter: 12.0, angle_deg: 90.0 };
        assert_eq!(
            short.problem(5.0, &through, Some(&countersink)).unwrap(),
            "The thread ends inside the 3.5 mm countersink."
        );
        let past = HoleThread { length: Some(4.0), ..m6.clone() };
        assert_eq!(past.problem(5.0, &through, Some(&countersink)), None);
        let class = HoleThread { class: "H".into(), ..m6 };
        assert!(class.problem(5.0, &through, None).is_some());
        let named = HoleThread { class: "99".into(), ..class.clone() };
        assert_eq!(
            named.problem(5.0, &through, None).unwrap(),
            "99 is not a tolerance class of an internal thread: a grade from 4 to 8 and G or H, such as 6H, or the \
             pitch and crest classes, such as 5H6H."
        );
        assert_eq!(
            HoleThread { size: 7.0, ..class }.problem(5.0, &through, None).unwrap(),
            "M7 is not an ISO metric thread size."
        );
    }
}
