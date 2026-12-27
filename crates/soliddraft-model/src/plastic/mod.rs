//! Moulded plastic parts: a parting plane with one draft angle, and the ribs, bosses, lips
//! and snap hooks built from it.
//!
//! The parting plane is where the two halves of the mould meet. It lives in the tree as one
//! feature that also holds the part's draft and wall, so the plane can be sketched on and its
//! numbers can drive formulas like any other. The other features stand on that plane or on a
//! face square to its normal. Each is a sketch-free extrusion that narrows by the draft as it
//! leaves its start, and joins the part or cuts through it. Nothing tilts the faces of a
//! finished body: a wall is made at its slope.
//!
//! A feature takes the part's draft unless it states its own, and a rib the part's wall unless
//! it states a thickness, so one edit of the parting plane changes them all.

mod apart;
mod build;
mod check;
mod outline;
mod rib;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::Plane;
use soliddraft_sketch::P2;

use crate::feature::{FeatureId, SketchPlane};
use crate::reference::FaceRef;

pub use check::{AT_ANGLE, CheckedFace, DraftCheck, NOT_CHECKED, Verdict};

/// The draft a new parting plane starts with, in degrees.
pub const START_DRAFT: f64 = 1.0;
/// The wall a new parting plane starts with, in millimetres.
pub const START_WALL: f64 = 2.0;
/// The share of the wall a new rib takes, in percent. A thicker rib leaves a sink mark.
pub const START_RIB_SHARE: f64 = 60.0;
/// The gap a new lip or snap hook leaves to the other part, in millimetres.
pub const START_CLEARANCE: f64 = 0.1;

/// The commands these tools brought, as a part's script names them.
pub const COMMANDS: [&str; 6] = ["parting_plane", "rib", "boss", "lip", "snap_hook", "draft_check"];

/// Whether a part file's `key` holds a name that came with these tools. Every kind of name a
/// file writes down is here, so a file that uses one is known wherever it stands in it.
pub(crate) fn is_new_name(key: &str, name: &str) -> bool {
    match key {
        "type" => ["parting", "rib", "boss", "lip", "snap"].contains(&name),
        "kind" => name == "plastic",
        "parameter" => crate::params::WITH_PLASTIC.iter().any(|parameter| parameter.key() == name),
        "op" => COMMANDS.contains(&name),
        _ => false,
    }
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

fn draft_problem(draft: f64) -> Option<String> {
    (!(0.0..45.0).contains(&draft)).then(|| "Choose a draft from 0° to under 45°.".into())
}

/// How far a wall of `draft` degrees leans in over `height`.
fn lean(draft: f64, height: f64) -> f64 {
    draft.to_radians().tan() * height
}

/// The parting plane, with the draft and wall of the whole part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartingFeature {
    /// What the plane is taken from: a reference plane or a planar face, and an offset.
    pub plane: SketchPlane,
    /// Turns the plane about its own horizontal axis, in degrees.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tilt_x_deg: f64,
    /// Turns the plane about its own vertical axis, after the first turn, in degrees.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tilt_y_deg: f64,
    /// The draft of every feature that states none, in degrees.
    pub draft_deg: f64,
    /// The part's wall thickness, in millimetres. Ribs, lips and snaps take sizes from it.
    pub wall: f64,
}

impl PartingFeature {
    /// A parting plane on `plane` with the starting draft and wall.
    pub fn on(plane: SketchPlane) -> Self {
        PartingFeature { plane, tilt_x_deg: 0.0, tilt_y_deg: 0.0, draft_deg: START_DRAFT, wall: START_WALL }
    }

    /// Why the plane cannot be used as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        if matches!(self.plane, SketchPlane::Context { .. }) {
            return Some("A parting plane cannot take its plane from another component.".into());
        }
        if !self.plane.offset().is_finite() || self.plane.offset().abs() > 100_000.0 {
            return Some("Keep the plane's offset within 100000 mm.".into());
        }
        if [self.tilt_x_deg, self.tilt_y_deg].iter().any(|t| !t.is_finite() || t.abs() >= 90.0) {
            return Some("Tilt the parting plane by less than 90°.".into());
        }
        if !positive(self.wall) {
            return Some("Give the part a wall thickness.".into());
        }
        draft_problem(self.draft_deg)
    }

    /// `base`, the plane it is taken from, turned by the two tilts about its origin, to within
    /// 1e-12 so that what stands on it has short exact numbers.
    pub fn tilted(&self, base: Plane) -> Plane {
        if self.tilt_x_deg == 0.0 && self.tilt_y_deg == 0.0 {
            return base;
        }
        let (sx, cx) = self.tilt_x_deg.to_radians().sin_cos();
        let (sy, cy) = self.tilt_y_deg.to_radians().sin_cos();
        let (x, y, z) = (base.x_dir, base.y_dir(), base.normal);
        let z = z * cx - y * sx;
        let (x, z) = (x * cy - z * sy, x * sy + z * cy);
        let z = z.normalized().unwrap_or(base.normal);
        let x = (x - z * x.dot(z)).normalized().unwrap_or(base.x_dir);
        Plane { origin: base.origin, normal: z, x_dir: x }.settled()
    }
}

/// Where a plastic feature stands. It rises away from there, narrowing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum PlasticStart {
    /// On the parting plane, along its normal.
    Parting {
        /// Rise against the plane's normal instead.
        #[serde(default, skip_serializing_if = "is_false")]
        flip: bool,
    },
    /// On a planar face square to the pull, away from the material.
    Face {
        /// The face, by persistent name.
        face: FaceRef,
    },
}

impl PlasticStart {
    /// The face it stands on, if it stands on one.
    pub fn face(&self) -> Option<&FaceRef> {
        match self {
            PlasticStart::Face { face } => Some(face),
            PlasticStart::Parting { .. } => None,
        }
    }
}

/// How thick a rib is where it starts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum RibThickness {
    /// A share of the part's wall.
    Wall {
        /// Percent of the wall.
        percent: f64,
    },
    /// A thickness of its own.
    Length {
        /// Millimetres.
        thickness: f64,
    },
}

/// How a rib ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RibEnds {
    /// It runs on into the first wall each way, or stops as drawn where there is none.
    #[default]
    IntoWalls,
    /// It stops where it is drawn, with a drafted end.
    AsDrawn,
}

/// A thin wall that stiffens the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RibFeature {
    /// The part's parting plane.
    pub parting: FeatureId,
    /// Where it stands.
    pub start: PlasticStart,
    /// One end of its centre line, in the start's sketch frame, mm.
    pub from: P2,
    /// The other end.
    pub to: P2,
    /// How high it rises, mm.
    pub height: f64,
    /// How thick it is at its foot.
    pub thickness: RibThickness,
    /// How it ends.
    #[serde(default)]
    pub ends: RibEnds,
    /// Its own draft in degrees, instead of the part's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_deg: Option<f64>,
}

impl RibFeature {
    /// The thickness at the foot for a part with this wall, mm.
    pub fn foot(&self, wall: f64) -> f64 {
        match self.thickness {
            RibThickness::Wall { percent } => outline::tidy(wall * percent / 100.0),
            RibThickness::Length { thickness } => thickness,
        }
    }

    /// Why the rib cannot be built as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !positive(self.height) {
            return Some("Give the rib a height.".into());
        }
        if !finite(&[self.from, self.to]) || (self.to - self.from).len() <= 1e-6 {
            return Some("Place the rib's two ends apart.".into());
        }
        let thick = match self.thickness {
            RibThickness::Wall { percent } => positive(percent) && percent <= 1000.0,
            RibThickness::Length { thickness } => positive(thickness),
        };
        if !thick {
            return Some("Give the rib a thickness.".into());
        }
        self.draft_deg.and_then(draft_problem)
    }
}

fn finite(points: &[P2]) -> bool {
    points.iter().all(|p| p.u.is_finite() && p.v.is_finite())
}

/// The screw hole in a boss, measured from its top.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BossHole {
    /// Diameter at the boss's top, mm. It narrows by the draft going in.
    pub diameter: f64,
    /// Depth from the top, mm. Deeper than the boss, it goes on into the part.
    pub depth: f64,
}

/// Round posts, all of one size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BossFeature {
    /// The part's parting plane.
    pub parting: FeatureId,
    /// Where they stand.
    pub start: PlasticStart,
    /// Their centres, in the start's sketch frame, mm.
    pub points: Vec<P2>,
    /// Diameter at the foot, mm.
    pub diameter: f64,
    /// Height, mm.
    pub height: f64,
    /// The hole in each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hole: Option<BossHole>,
    /// Their own draft in degrees, instead of the part's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_deg: Option<f64>,
}

impl BossFeature {
    /// Why the bosses cannot be built as they stand, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        if self.points.is_empty() || !finite(&self.points) {
            return Some("Place at least one boss.".into());
        }
        if !positive(self.diameter) || !positive(self.height) {
            return Some("Give the boss a diameter and a height.".into());
        }
        if let Some(hole) = self.hole {
            if !positive(hole.diameter) || !positive(hole.depth) {
                return Some("Give the boss's hole a diameter and a depth.".into());
            }
            if hole.diameter >= self.diameter {
                return Some("The hole must be narrower than its boss.".into());
            }
        }
        self.draft_deg.and_then(draft_problem)
    }
}

/// A raised edge that locates one half of a housing in the other, or the groove it sits in.
/// It follows the outline of the face it stands on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LipFeature {
    /// The part's parting plane.
    pub parting: FeatureId,
    /// The face whose outline it follows.
    pub face: FaceRef,
    /// From the outline in to the lip's outer side, mm. None leaves room for the other
    /// part's wall and the clearance, so the lip sits just inside that wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inset: Option<f64>,
    /// The lip's width at its foot, mm.
    pub width: f64,
    /// Its height, mm.
    pub height: f64,
    /// The gap left to the other part, mm.
    pub clearance: f64,
    /// Cut the groove for a lip of these sizes instead, wider and deeper by the clearance.
    #[serde(default, skip_serializing_if = "is_false")]
    pub groove: bool,
    /// Its own draft in degrees, instead of the part's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_deg: Option<f64>,
}

impl LipFeature {
    /// The distance from the outline to the lip's outer side for a part with this wall, mm.
    pub fn inset_for(&self, wall: f64) -> f64 {
        self.inset.unwrap_or_else(|| outline::tidy(wall + self.clearance))
    }

    /// Why the lip cannot be built as it stands, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !positive(self.width) || !positive(self.height) {
            return Some("Give the lip a width and a height.".into());
        }
        if !(self.clearance.is_finite() && self.clearance >= 0.0) {
            return Some("The clearance cannot be negative.".into());
        }
        if self.inset.is_some_and(|inset| !(inset.is_finite() && inset >= 0.0)) {
            return Some("The inset cannot be negative.".into());
        }
        self.draft_deg.and_then(draft_problem)
    }
}

/// Where a snap hook stands and which way its catch points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapPlace {
    /// The middle of the hook's foot, in the start's sketch frame, mm.
    pub point: P2,
    /// The way the catch points, in degrees from the frame's horizontal axis.
    #[serde(default)]
    pub angle_deg: f64,
}

/// Snap hooks, all of one size, or the windows in the other part that they catch in.
///
/// The hook is a straight beam with a wedge at its free end. The wedge's flat side holds the
/// other part and its slope bends the beam aside on the way in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapFeature {
    /// The part's parting plane.
    pub parting: FeatureId,
    /// Where they stand.
    pub start: PlasticStart,
    /// Each hook.
    pub places: Vec<SnapPlace>,
    /// Width across the beam at its foot, mm.
    pub width: f64,
    /// Thickness of the beam at its foot, in the direction it bends, mm.
    pub thickness: f64,
    /// Length from the foot to the catch, mm.
    pub length: f64,
    /// How far the catch stands out from the beam, mm.
    pub catch: f64,
    /// The slope that bends the hook on the way in, in degrees from the pull.
    pub lead_deg: f64,
    /// The gap a window leaves round the hook, mm.
    pub clearance: f64,
    /// Cut the windows for hooks of these sizes instead.
    #[serde(default, skip_serializing_if = "is_false")]
    pub window: bool,
    /// Their own draft in degrees, instead of the part's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_deg: Option<f64>,
}

impl SnapFeature {
    /// How much the plastic at the beam's foot stretches as the hook snaps in, in percent: a
    /// beam of constant section bent at its end by the catch. What a plastic allows depends on
    /// the plastic.
    pub fn strain_percent(&self) -> f64 {
        150.0 * self.thickness * self.catch / (self.length * self.length)
    }

    /// The beam's height above the catch for this draft, mm: room for the lead-in slope to
    /// run out inside the beam.
    pub fn head(&self, draft: f64) -> f64 {
        let closing = self.lead_deg.to_radians().tan() - draft.to_radians().tan();
        (1.1 * (self.catch + self.thickness / 4.0) / closing * 100.0).ceil() / 100.0
    }

    /// Why the hooks cannot be built as they stand, for people, or `None`.
    pub fn problem(&self) -> Option<String> {
        let points: Vec<P2> = self.places.iter().map(|p| p.point).collect();
        if self.places.is_empty() || !finite(&points) || self.places.iter().any(|p| !p.angle_deg.is_finite()) {
            return Some("Place at least one snap hook.".into());
        }
        if ![self.width, self.thickness, self.length, self.catch].into_iter().all(positive) {
            return Some("Give the snap hook a width, a thickness, a length and a catch.".into());
        }
        if !(self.clearance.is_finite() && self.clearance >= 0.0) {
            return Some("The clearance cannot be negative.".into());
        }
        if !(10.0..=80.0).contains(&self.lead_deg) {
            return Some("Choose a lead-in slope from 10° to 80°.".into());
        }
        self.draft_deg.and_then(draft_problem)
    }

    /// Why hooks of this draft cannot be built, for people, or `None`.
    pub fn draft_fits(&self, draft: f64) -> Option<String> {
        if self.lead_deg <= draft + 1.0 {
            return Some("The lead-in slope must be steeper than the draft.".into());
        }
        let left = self.thickness.min(self.width) - 2.0 * lean(draft, self.length + self.head(draft));
        (left < self.thickness / 4.0)
            .then(|| "The draft leaves the hook too thin at its end. Make it thicker or shorter.".into())
    }
}

/// A face of a plastic feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlasticPart {
    /// A rib's side, left of its line seen from its top.
    RibLeft,
    /// A rib's other side.
    RibRight,
    /// A rib's end where its line starts.
    RibStart,
    /// A rib's far end.
    RibEnd,
    /// The outside of a boss.
    BossWall,
    /// The wall of a boss's hole.
    BossHole,
    /// The bottom of a boss's hole.
    BossHoleFloor,
    /// The free end of a rib, boss, lip or snap hook.
    Top,
    /// The side of a lip or groove toward the outline.
    LipOutside,
    /// The side of a lip or groove away from the outline.
    LipInside,
    /// The bottom of a groove.
    GrooveFloor,
    /// The side of a snap hook its catch stands on.
    SnapFront,
    /// The side behind it.
    SnapBack,
    /// A snap hook's left side, looking the way its catch points.
    SnapLeft,
    /// Its right side.
    SnapRight,
    /// The flat side of the catch, which holds the other part.
    Catch,
    /// The slope that bends the hook on the way in.
    LeadIn,
    /// The edge of a window the catch holds on.
    WindowLedge,
    /// The other edge of a window.
    WindowTop,
    /// A window's left side, looking the way its hook's catch points.
    WindowLeft,
    /// Its right side.
    WindowRight,
}

impl PlasticPart {
    /// The part's name for people.
    pub fn label(self) -> &'static str {
        match self {
            PlasticPart::RibLeft => "Left side",
            PlasticPart::RibRight => "Right side",
            PlasticPart::RibStart => "Start end",
            PlasticPart::RibEnd => "Far end",
            PlasticPart::BossWall => "Wall",
            PlasticPart::BossHole => "Hole wall",
            PlasticPart::BossHoleFloor => "Hole floor",
            PlasticPart::Top => "Top",
            PlasticPart::LipOutside => "Outside",
            PlasticPart::LipInside => "Inside",
            PlasticPart::GrooveFloor => "Floor",
            PlasticPart::SnapFront => "Front",
            PlasticPart::SnapBack => "Back",
            PlasticPart::SnapLeft => "Left side",
            PlasticPart::SnapRight => "Right side",
            PlasticPart::Catch => "Catch",
            PlasticPart::LeadIn => "Lead-in",
            PlasticPart::WindowLedge => "Window ledge",
            PlasticPart::WindowTop => "Window top",
            PlasticPart::WindowLeft => "Window left side",
            PlasticPart::WindowRight => "Window right side",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DatumPlane;
    use soliddraft_kernel_api::Vec3;

    #[test]
    fn a_tilt_turns_the_plane_about_its_own_axes() {
        let mut parting = PartingFeature::on(SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 });
        assert_eq!(parting.tilted(Plane::XY), Plane::XY);
        parting.tilt_x_deg = 30.0;
        let tilted = parting.tilted(Plane::XY);
        assert!(tilted.is_well_formed());
        assert!(tilted.normal.distance(Vec3::new(0.0, -0.5, 0.75f64.sqrt())) < 3e-12, "{tilted:?}");
        parting.tilt_y_deg = 20.0;
        let twice = parting.tilted(Plane::XY);
        assert!(twice.is_well_formed());
        assert!((twice.normal.dot(tilted.normal) - 20f64.to_radians().cos()).abs() < 3e-12);
    }

    #[test]
    fn the_agreed_hook_stretches_by_1_7_percent() {
        let hook = SnapFeature {
            parting: FeatureId(1),
            start: PlasticStart::Parting { flip: false },
            places: vec![SnapPlace { point: P2::ZERO, angle_deg: 0.0 }],
            width: 6.0,
            thickness: 1.2,
            length: 8.0,
            catch: 0.6,
            lead_deg: 30.0,
            clearance: 0.1,
            window: false,
            draft_deg: None,
        };
        assert!((hook.strain_percent() - 1.6875).abs() < 1e-12);
        assert_eq!((hook.problem(), hook.draft_fits(1.0)), (None, None));
        assert!(hook.draft_fits(5.0).is_some());
    }
}
