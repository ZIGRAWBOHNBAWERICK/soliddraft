//! Stepped holes: stages cut from either end of a hole, outside its head and its core.
//!
//! A hole is a core, the narrowest wall, with an optional head where a fastener seats.
//! Stages add steps and cones at the near end, above the head, and at the far end of a
//! through hole. Each end's stages are listed from its mouth inward. A bore or spotface
//! reaches its own depth further in; a cone sits where the next stage in starts and
//! chamfers that stage's mouth. The wizard's countersink options are stages too.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{HoleDepth, HoleHead};

use crate::feature::HoleFeature;

/// Which end of a hole a stage is cut from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoleSide {
    /// The end the hole is drilled from.
    Near,
    /// The end a through hole comes out of.
    Far,
}

/// The shape of one stage.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum StageShape {
    /// A cylindrical step, such as a second counterbore.
    Bore {
        /// Diameter, mm.
        diameter: f64,
        /// How far it reaches along the hole, mm.
        depth: f64,
    },
    /// A shallow cylindrical step that faces the surface flat for a seat.
    Spotface {
        /// Diameter, mm.
        diameter: f64,
        /// How far it reaches along the hole, mm.
        depth: f64,
    },
    /// A cone that chamfers the mouth of the next stage in.
    Cone {
        /// Diameter at its mouth, mm.
        diameter: f64,
        /// Included angle in degrees, in (0, 180).
        angle_deg: f64,
    },
}

impl StageShape {
    /// The diameter at the stage's mouth.
    pub fn diameter(&self) -> f64 {
        match *self {
            StageShape::Bore { diameter, .. }
            | StageShape::Spotface { diameter, .. }
            | StageShape::Cone { diameter, .. } => diameter,
        }
    }

    /// How far the stage moves the next one along the hole. A cone sits on the next
    /// stage's mouth, so it moves nothing.
    pub fn length(&self) -> f64 {
        match *self {
            StageShape::Bore { depth, .. } | StageShape::Spotface { depth, .. } => depth,
            StageShape::Cone { .. } => 0.0,
        }
    }

    fn problem(&self) -> Option<&'static str> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        match *self {
            StageShape::Bore { diameter, depth } | StageShape::Spotface { diameter, depth } => {
                (!positive(diameter) || !positive(depth)).then_some("Give each stage a diameter and a depth.")
            }
            StageShape::Cone { diameter, angle_deg } => (!positive(diameter)
                || !(angle_deg.is_finite() && angle_deg > 0.0 && angle_deg < 180.0))
                .then_some("Give each countersink a diameter and an angle under 180°."),
        }
    }
}

/// One stage of a stepped hole, as the feature lists it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleStage {
    /// The end it is cut from.
    pub side: HoleSide,
    /// Its shape.
    #[serde(flatten)]
    pub shape: StageShape,
}

/// Which stage of a stepped hole made a face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageId {
    /// A stage the hole lists, by its index in the list.
    Listed(u32),
    /// The wizard's countersink at the near mouth, outside a counterbore.
    NearCountersink,
    /// The wizard's countersink between a counterbore and the core.
    UnderHead,
    /// The wizard's countersink at the far mouth.
    FarCountersink,
}

impl StageId {
    /// The stage's name for people, as in "stage 2" or "far countersink".
    pub fn label(self) -> String {
        match self {
            StageId::Listed(index) => format!("stage {}", index + 1),
            StageId::NearCountersink => "near countersink".into(),
            StageId::UnderHead => "under-head countersink".into(),
            StageId::FarCountersink => "far countersink".into(),
        }
    }
}

/// One stage as the hole builds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackStage {
    /// Which stage it is.
    pub id: StageId,
    /// Its shape.
    pub shape: StageShape,
}

/// A hole's stages from each end inward, with its head, as the feature and its wizard
/// options state them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoleStack {
    /// From the near mouth inward, outside the head.
    pub near: Vec<StackStage>,
    /// Where the fastener seats; the core is built with it.
    pub head: Option<HoleHead>,
    /// How far a clearance bore reaches above a countersink head, mm.
    pub clearance: f64,
    /// The countersink between a counterbore and the core.
    pub under_head: Option<StackStage>,
    /// From the far mouth inward.
    pub far: Vec<StackStage>,
}

/// What a stage chamfers or steps down to: the next stage in, as the build sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inner {
    /// Its diameter, mm.
    pub diameter: f64,
    /// How far it reaches past the stage's start, mm, or `None` for the core, whose
    /// length the body decides.
    pub length: Option<f64>,
    /// True when it is a cone.
    pub cone: bool,
}

impl HoleStack {
    /// True when the hole has only a core and a head at its near mouth.
    pub fn is_plain(&self) -> bool {
        self.near.is_empty() && self.under_head.is_none() && self.far.is_empty() && self.clearance == 0.0
    }

    /// The depth from the near mouth where the head starts.
    pub fn head_start(&self) -> f64 {
        self.near.iter().map(|stage| stage.shape.length()).sum()
    }

    /// The depth from the near mouth where the core's own placement is: below the near
    /// stages and a countersink head's clearance.
    pub fn core_start(&self) -> f64 {
        self.head_start() + self.clearance
    }

    /// How far the far stages reach in from the far mouth.
    pub fn far_length(&self) -> f64 {
        self.far.iter().map(|stage| stage.shape.length()).sum()
    }

    /// The near stages with the depth each starts at and the stage it sits on.
    pub fn near_stages(&self, core: f64) -> Vec<(StackStage, f64, Inner)> {
        let mut inner = Vec::new();
        let mut at = 0.0;
        for (i, stage) in self.near.iter().enumerate() {
            let next = match self.near.get(i + 1) {
                Some(next) => Inner {
                    diameter: next.shape.diameter(),
                    length: Some(next.shape.length()),
                    cone: matches!(next.shape, StageShape::Cone { .. }),
                },
                None => self.head_inner(core),
            };
            inner.push((*stage, at, next));
            at += stage.shape.length();
        }
        inner
    }

    /// The countersink under a counterbore head, with the depth it starts at.
    pub fn under_head_stage(&self) -> Option<(StackStage, f64)> {
        let depth = match self.head {
            Some(HoleHead::Counterbore { depth, .. }) => depth,
            _ => return None,
        };
        self.under_head.map(|stage| (stage, self.head_start() + depth))
    }

    /// The far stages with the depth each starts at, from the far mouth, and the stage it
    /// sits on. Past the last one is the core.
    pub fn far_stages(&self, core: f64) -> Vec<(StackStage, f64, Inner)> {
        let mut out = Vec::new();
        let mut at = 0.0;
        for (i, stage) in self.far.iter().enumerate() {
            let next = match self.far.get(i + 1) {
                Some(next) => Inner {
                    diameter: next.shape.diameter(),
                    length: Some(next.shape.length()),
                    cone: matches!(next.shape, StageShape::Cone { .. }),
                },
                None => Inner { diameter: core, length: None, cone: false },
            };
            out.push((*stage, at, next));
            at += stage.shape.length();
        }
        out
    }

    fn head_inner(&self, core: f64) -> Inner {
        match self.head {
            Some(HoleHead::Counterbore { diameter, depth }) => Inner { diameter, length: Some(depth), cone: false },
            Some(HoleHead::Countersink { diameter, .. }) if self.clearance > 0.0 => {
                Inner { diameter, length: Some(self.clearance), cone: false }
            }
            Some(HoleHead::Countersink { diameter, .. }) => Inner { diameter, length: Some(0.0), cone: true },
            None => Inner { diameter: core, length: None, cone: false },
        }
    }

    /// Why this stack cannot be cut in a hole of this core and depth, for people, or
    /// `None`. Each end narrows from its mouth to the core, and a cone sits on a step.
    pub fn problem(&self, core: f64, depth: &HoleDepth) -> Option<String> {
        for stage in self.near.iter().chain(&self.under_head).chain(&self.far) {
            if let Some(problem) = stage.shape.problem() {
                return Some(problem.into());
            }
        }
        if !self.far.is_empty() && !matches!(depth, HoleDepth::Through) {
            return Some("Stages at the far end need a hole that goes through.".into());
        }
        if self.under_head.is_some() && !matches!(self.head, Some(HoleHead::Counterbore { .. })) {
            return Some("A countersink under the head needs a counterbore.".into());
        }
        // Each end from its mouth inward: every diameter is under the one before it. A
        // countersink head with clearance meets the stage outside it as a bore.
        let head = self.head.map(|head| match head {
            HoleHead::Counterbore { diameter, depth } => StageShape::Bore { diameter, depth },
            HoleHead::Countersink { diameter, .. } if self.clearance > 0.0 => {
                StageShape::Bore { diameter, depth: self.clearance }
            }
            HoleHead::Countersink { diameter, angle_deg } => StageShape::Cone { diameter, angle_deg },
        });
        let mut near: Vec<StageShape> = self.near.iter().map(|stage| stage.shape).collect();
        near.extend(head);
        near.extend(self.under_head.map(|stage| stage.shape));
        let far: Vec<StageShape> = self.far.iter().map(|stage| stage.shape).collect();
        for (end, stages) in [("near", &near), ("far", &far)] {
            for (i, stage) in stages.iter().enumerate() {
                let next = stages.get(i + 1);
                if stage.diameter() <= next.map_or(core, StageShape::diameter) {
                    return Some(format!(
                        "Each stage at the {end} end must be wider than the stage inside it and the hole."
                    ));
                }
                if matches!(stage, StageShape::Cone { .. }) && matches!(next, Some(StageShape::Cone { .. })) {
                    return Some(soliddraft_kernel_api::cannot(
                        "Two countersinks cannot sit one inside the other",
                        "put a counterbore between them",
                    ));
                }
            }
        }
        if let HoleDepth::Blind { depth } = depth
            && self.core_start() >= *depth
        {
            return Some("The hole must go deeper than its stages.".into());
        }
        None
    }
}

/// How a cone stage is cut: a countersink tool whose cone crosses the next stage's wall
/// and whose shank stays inside that stage, so it removes only the chamfer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConeCut {
    /// The tool's shank diameter, under the next stage's.
    pub shank: f64,
    /// How deep the tool goes from the cone's mouth.
    pub depth: f64,
}

/// The tool for a cone of mouth `diameter` and `angle_deg` on a stage of `inner`
/// diameter that reaches `length` past the cone's start, or why it cannot be cut.
pub fn cone_cut(diameter: f64, angle_deg: f64, inner: f64, length: f64) -> Result<ConeCut, String> {
    let slope = (angle_deg.to_radians() / 2.0).tan();
    // Where the cone meets the next stage's wall, and where it would close to a point.
    let meets = (diameter - inner) / 2.0 / slope;
    let apex = diameter / 2.0 / slope;
    if meets.is_nan() || length.is_nan() || meets >= length {
        return Err("A countersink reaches past the stage it sits on. Make it narrower.".into());
    }
    let shank_at = ((meets + length) / 2.0).min((meets + apex) / 2.0);
    Ok(ConeCut { shank: diameter - 2.0 * slope * shank_at, depth: (shank_at + length) / 2.0 })
}

impl HoleFeature {
    /// The hole's stages from each end, with its head and the wizard's countersinks among
    /// them.
    pub fn stack(&self) -> HoleStack {
        let options = self.wizard.as_ref().map(|wizard| &wizard.options);
        let near_csk = options.and_then(|options| options.near_side_csk);
        let mut stack = HoleStack { head: self.effective_head(), ..HoleStack::default() };
        if let (Some(HoleHead::Countersink { .. }), Some(_)) = (self.head, options) {
            stack.clearance = options.and_then(|options| options.head_clearance).unwrap_or(0.0).max(0.0);
        }
        // With no head of its own, the near countersink is the head; outside a
        // counterbore it is a stage of its own.
        if let (Some(HoleHead::Counterbore { .. }), Some(csk)) = (self.head, near_csk) {
            stack.near.push(StackStage {
                id: StageId::NearCountersink,
                shape: StageShape::Cone { diameter: csk.diameter, angle_deg: csk.angle_deg },
            });
        }
        if let Some(csk) = options.and_then(|options| options.far_side_csk) {
            stack.far.push(StackStage {
                id: StageId::FarCountersink,
                shape: StageShape::Cone { diameter: csk.diameter, angle_deg: csk.angle_deg },
            });
        }
        for (index, stage) in self.stages.iter().enumerate() {
            let stage_of = StackStage { id: StageId::Listed(index as u32), shape: stage.shape };
            match stage.side {
                HoleSide::Near => stack.near.push(stage_of),
                HoleSide::Far => stack.far.push(stage_of),
            }
        }
        stack.under_head = options.and_then(|options| options.under_head_csk).map(|csk| StackStage {
            id: StageId::UnderHead,
            shape: StageShape::Cone { diameter: csk.diameter, angle_deg: csk.angle_deg },
        });
        stack
    }
}
