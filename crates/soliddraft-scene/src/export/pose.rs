//! Where the links are when the joints move: forward kinematics over the joint tree, for
//! the live link. A simulator solves what closes a loop, so the positions it sends close
//! it.

use std::collections::BTreeMap;

use glam::{DMat4, DQuat, DVec3};
use soliddraft_assembly::{OccurrencePath, Placement};

use super::values::{joint_at, joint_by_id};
use super::{Articulation, ExportJoint, JointMotion};

/// How far each joint has moved from where the assembly has it, by joint index: radians
/// for a turn and metres for a slide, in the order of [`freedoms`].
pub type Positions = BTreeMap<usize, Vec<f64>>;

/// How many numbers a joint's position takes: a cylindrical joint's turn then slide, a
/// planar joint's turn then its two slides, a universal joint's two turns, a ball joint's
/// quaternion w, x, y, z.
pub fn freedoms(motion: JointMotion) -> usize {
    match motion {
        JointMotion::Fixed | JointMotion::Unnamed { .. } => 0,
        JointMotion::Revolute | JointMotion::Prismatic | JointMotion::Screw { .. } => 1,
        JointMotion::Cylindrical | JointMotion::Universal { .. } => 2,
        JointMotion::Planar => 3,
        JointMotion::Ball => 4,
    }
}

/// The joint's motion at `q`, in its own frame, millimetres.
fn moved(motion: JointMotion, q: &[f64]) -> DMat4 {
    let turn = DMat4::from_rotation_x;
    let slide = |x: f64, y: f64, z: f64| DMat4::from_translation(DVec3::new(x, y, z) * 1000.0);
    match motion {
        JointMotion::Fixed | JointMotion::Unnamed { .. } => DMat4::IDENTITY,
        JointMotion::Revolute => turn(q[0]),
        JointMotion::Prismatic => slide(q[0], 0.0, 0.0),
        JointMotion::Cylindrical => slide(q[1], 0.0, 0.0) * turn(q[0]),
        JointMotion::Screw { pitch } => slide(q[0] * pitch * 0.001, 0.0, 0.0) * turn(q[0]),
        JointMotion::Planar => slide(0.0, q[1], q[2]) * turn(q[0]),
        JointMotion::Universal { second } => turn(q[0]) * DMat4::from_axis_angle(DVec3::from_array(second), q[1]),
        JointMotion::Ball => {
            let q = DQuat::from_xyzw(q[1], q[2], q[3], q[0]);
            DMat4::from_quat(if q.length_squared() > 0.0 { q.normalize() } else { DQuat::IDENTITY })
        }
    }
}

impl Articulation {
    /// The joint `id` names, with its index in [`Positions`].
    pub fn joint_by_id(&self, id: &str) -> Option<(usize, &ExportJoint)> {
        let k = joint_by_id(self, id)?;
        Some((k, joint_at(self, k)))
    }

    /// Each joint's position, those not in `given` at zero or, for a joint that follows
    /// another, where that one takes it.
    pub fn positions(&self, given: &Positions) -> Positions {
        let mut out = Positions::new();
        for (k, j) in self.joints.iter().enumerate() {
            let leader = j.mimic.as_ref().and_then(|(name, ratio)| {
                let lead = self.joints.iter().position(|l| l.name == *name)?;
                Some((given.get(&lead)?.first()? * ratio, freedoms(j.motion)))
            });
            let at = given.get(&k).cloned().unwrap_or_else(|| {
                let mut rest = vec![0.0; freedoms(j.motion)];
                if j.motion == JointMotion::Ball {
                    rest[0] = 1.0;
                }
                if let (Some((value, _)), Some(first)) = (leader, rest.first_mut()) {
                    *first = value;
                }
                rest
            });
            out.insert(k, at);
        }
        out
    }

    /// Each link's frame in the assembly's with the joints at `positions`, millimetres.
    pub fn link_frames(&self, positions: &Positions) -> Vec<DMat4> {
        let positions = self.positions(positions);
        let mut frames: Vec<DMat4> = self.links.iter().map(|l| l.frame).collect();
        // The tree lists a joint after the one that moves its parent.
        for (k, j) in self.joints.iter().enumerate() {
            frames[j.child] = frames[j.parent] * j.frame * moved(j.motion, &positions[&k]);
        }
        frames
    }

    /// Where every part is with the links at `frames`, in the assembly's frame.
    pub fn part_places(&self, frames: &[DMat4]) -> Vec<(OccurrencePath, Placement)> {
        let parts = self.links.iter().zip(frames).flat_map(|(l, frame)| l.parts.iter().map(move |p| (p, frame)));
        parts
            .map(|(p, frame)| {
                let (_, rotation, translation) = (*frame * p.visual).to_scale_rotation_translation();
                (p.path.clone(), Placement::new(rotation.normalize(), translation))
            })
            .collect()
    }
}
