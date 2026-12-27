//! Slots and straight-section recesses, cut along a straight run.
//!
//! A slot is drawn on a plane by the centres of its two ends and its width, and cut
//! against the plane's normal. In plan its ends are round, as a mounting slot's are, or
//! square to the run, as a recess's or a channel's are. Across the run its floor is flat,
//! flat with a round at each wall, or a half circle as wide as the slot. A run that ends
//! past the edge of the part leaves that end open.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{HoleDepth, Loop, Plane, Point2, Profile, Segment, Vec3};
use soliddraft_sketch::P2;

use crate::feature::PlaneRef;

/// The section across a slot's run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SlotSection {
    /// Flat walls and a flat floor.
    #[default]
    Flat,
    /// Flat walls and a flat floor joined by a round on each side.
    RoundedU {
        /// The rounds' radius, mm: under half the width and under the depth.
        radius: f64,
    },
    /// A floor that is a half circle as wide as the slot, with straight walls above it
    /// when the slot is deeper than half its width.
    HalfRound,
}

/// How a slot's run ends, seen from above.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotEnds {
    /// Half circles, as a mounting slot has.
    #[default]
    Round,
    /// Flat and square to the run, as a recess or a channel has.
    Square,
}

/// A face of a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotPart {
    /// The floor: flat, or the half circle of a half-round slot.
    Floor,
    /// The wall on the left of the run, seen from above.
    LeftWall,
    /// The wall on the right of the run.
    RightWall,
    /// The round between the floor and the left wall.
    LeftRound,
    /// The round between the floor and the right wall.
    RightRound,
    /// The end at the run's start.
    StartEnd,
    /// The end at the run's far end.
    FarEnd,
}

impl SlotPart {
    /// The part's name for people.
    pub fn label(self) -> &'static str {
        match self {
            SlotPart::Floor => "Floor",
            SlotPart::LeftWall => "Left wall",
            SlotPart::RightWall => "Right wall",
            SlotPart::LeftRound => "Left round",
            SlotPart::RightRound => "Right round",
            SlotPart::StartEnd => "Start end",
            SlotPart::FarEnd => "Far end",
        }
    }
}

/// A slot or straight-section recess.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotFeature {
    /// The plane it is drawn on: a planar face of the part, a reference plane or a datum.
    pub plane: PlaneRef,
    /// The centre of the run's start, in the plane's sketch frame, mm.
    pub start: P2,
    /// The centre of the run's far end, in the plane's sketch frame, mm.
    pub end: P2,
    /// The width across the run, mm.
    pub width: f64,
    /// The section across the run.
    #[serde(default)]
    pub section: SlotSection,
    /// The run's ends in plan.
    #[serde(default)]
    pub ends: SlotEnds,
    /// How deep it cuts from the plane, or through the part.
    pub depth: HoleDepth,
    /// Cut along the plane's normal instead of against it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

impl SlotFeature {
    /// A mounting slot on `plane`: round ends, a flat floor, through the part.
    pub fn mounting(plane: PlaneRef, start: P2, end: P2, width: f64) -> Self {
        SlotFeature {
            plane,
            start,
            end,
            width,
            section: SlotSection::Flat,
            ends: SlotEnds::Round,
            depth: HoleDepth::Through,
            flip: false,
        }
    }

    /// The run's length between the two end centres, mm.
    pub fn length(&self) -> f64 {
        (self.end - self.start).len()
    }

    /// Why the slot cannot be cut as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !positive(self.width) {
            return Some("Give the slot a width.".into());
        }
        // Finite ends give a length that is a number.
        if ![self.start.u, self.start.v, self.end.u, self.end.v].iter().all(|v| v.is_finite()) || self.length() <= 1e-9
        {
            return Some("Place the slot's two ends apart.".into());
        }
        let depth = match self.depth {
            HoleDepth::Blind { depth } if positive(depth) => Some(depth),
            HoleDepth::Blind { .. } => return Some("Give the slot a depth.".into()),
            HoleDepth::Through => None,
        };
        match self.section {
            SlotSection::Flat => None,
            _ if self.ends == SlotEnds::Round => Some(soliddraft_kernel_api::cannot(
                "A slot with a shaped floor needs square ends",
                "choose Square ends or a flat floor",
            )),
            _ if depth.is_none() => Some("A slot with a shaped floor needs a depth.".into()),
            SlotSection::RoundedU { radius } => {
                (!(positive(radius) && radius < self.width / 2.0 && depth.is_some_and(|depth| radius < depth)))
                    .then(|| "The floor rounds must be under half the width and under the depth.".into())
            }
            SlotSection::HalfRound => depth
                .is_some_and(|depth| depth < self.width / 2.0)
                .then(|| "A half-round slot must be at least half its width deep.".into()),
        }
    }

    /// The tool's outline seen from above, on `plane` lifted `lift` along its normal,
    /// with the part each side makes. It is swept down past the floor.
    pub fn plan(&self, plane: &Plane, lift: f64) -> (Profile, Vec<Option<SlotPart>>) {
        let (c1, c2) = (Point2::new(self.start.u, self.start.v), Point2::new(self.end.u, self.end.v));
        let length = self.length();
        let (du, dv) = ((c2.u - c1.u) / length, (c2.v - c1.v) / length);
        // To the left of the run, seen from the plane's normal.
        let r = self.width / 2.0;
        let (lu, lv) = (-dv * r, du * r);
        let p1 = Point2::new(c1.u - lu, c1.v - lv);
        let p2 = Point2::new(c2.u - lu, c2.v - lv);
        let p3 = Point2::new(c2.u + lu, c2.v + lv);
        let p4 = Point2::new(c1.u + lu, c1.v + lv);
        let segments = match self.ends {
            SlotEnds::Round => vec![
                Segment::Line { from: p1, to: p2 },
                Segment::Arc { center: c2, from: p2, to: p3, clockwise: false },
                Segment::Line { from: p3, to: p4 },
                Segment::Arc { center: c1, from: p4, to: p1, clockwise: false },
            ],
            SlotEnds::Square => vec![
                Segment::Line { from: p1, to: p2 },
                Segment::Line { from: p2, to: p3 },
                Segment::Line { from: p3, to: p4 },
                Segment::Line { from: p4, to: p1 },
            ],
        };
        let lifted = Plane { origin: plane.origin + plane.normal * lift, normal: plane.normal, x_dir: plane.x_dir };
        let parts =
            vec![Some(SlotPart::RightWall), Some(SlotPart::FarEnd), Some(SlotPart::LeftWall), Some(SlotPart::StartEnd)];
        (Profile { plane: lifted, outer: Loop(segments), holes: Vec::new() }, parts)
    }

    /// The tool's section across the run at its start, reaching `lift` above `plane`,
    /// `depth` below it, with the part each side makes. It is swept along the run.
    /// `down` is the way the slot cuts.
    pub fn section(&self, plane: &Plane, down: Vec3, lift: f64, depth: f64) -> (Profile, Vec<Option<SlotPart>>) {
        let start = plane.origin + plane.x_dir * self.start.u + plane.y_dir() * self.start.v;
        let end = plane.origin + plane.x_dir * self.end.u + plane.y_dir() * self.end.v;
        let run = (end - start) * (1.0 / self.length());
        let up = -down;
        // Across the run, x to the left; y up out of the cut.
        let left = up.cross(run);
        let frame = Plane { origin: start, normal: run, x_dir: left };
        let w = self.width / 2.0;
        let p = Point2::new;
        let (segments, parts) = match self.section {
            SlotSection::RoundedU { radius: r } => (
                vec![
                    Segment::Line { from: p(-w, lift), to: p(-w, r - depth) },
                    Segment::Arc {
                        center: p(r - w, r - depth),
                        from: p(-w, r - depth),
                        to: p(r - w, -depth),
                        clockwise: false,
                    },
                    Segment::Line { from: p(r - w, -depth), to: p(w - r, -depth) },
                    Segment::Arc {
                        center: p(w - r, r - depth),
                        from: p(w - r, -depth),
                        to: p(w, r - depth),
                        clockwise: false,
                    },
                    Segment::Line { from: p(w, r - depth), to: p(w, lift) },
                    Segment::Line { from: p(w, lift), to: p(-w, lift) },
                ],
                vec![
                    Some(SlotPart::RightWall),
                    Some(SlotPart::RightRound),
                    Some(SlotPart::Floor),
                    Some(SlotPart::LeftRound),
                    Some(SlotPart::LeftWall),
                    None,
                ],
            ),
            SlotSection::HalfRound => (
                vec![
                    Segment::Line { from: p(-w, lift), to: p(-w, w - depth) },
                    Segment::Arc {
                        center: p(0.0, w - depth),
                        from: p(-w, w - depth),
                        to: p(w, w - depth),
                        clockwise: false,
                    },
                    Segment::Line { from: p(w, w - depth), to: p(w, lift) },
                    Segment::Line { from: p(w, lift), to: p(-w, lift) },
                ],
                vec![Some(SlotPart::RightWall), Some(SlotPart::Floor), Some(SlotPart::LeftWall), None],
            ),
            SlotSection::Flat => (
                vec![
                    Segment::Line { from: p(-w, lift), to: p(-w, -depth) },
                    Segment::Line { from: p(-w, -depth), to: p(w, -depth) },
                    Segment::Line { from: p(w, -depth), to: p(w, lift) },
                    Segment::Line { from: p(w, lift), to: p(-w, lift) },
                ],
                vec![Some(SlotPart::RightWall), Some(SlotPart::Floor), Some(SlotPart::LeftWall), None],
            ),
        };
        (Profile { plane: frame, outer: Loop(segments), holes: Vec::new() }, parts)
    }
}
