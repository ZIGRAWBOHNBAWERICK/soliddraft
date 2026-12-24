//! Simulator values: what a robot simulator needs that the model cannot say, kept on the
//! links and joints of robot export.
//!
//! A link is found again by the parts it is made of, and a joint by the links it ties, so
//! the values survive renamed parts and re-made mates. Besides the values SolidDraft knows,
//! a record keeps what an edited robot file added to the link or joint, to be written back.

use serde::{Deserialize, Serialize};

use crate::path::OccurrencePath;

/// The simulator values of an assembly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Simulation {
    /// Values of links.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<SimLink>,
    /// Values of joints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<SimJoint>,
    /// What an edited robot file added that belongs to no link or joint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<SimExtra>,
}

/// One link's values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimLink {
    /// The link's parts, the one that names it first; none for the base link.
    pub parts: Vec<OccurrencePath>,
    /// The friction of its surface: sliding, then torsional and rolling where given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub friction: Vec<f64>,
    /// What else an edited file said of the link.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<SimExtra>,
}

/// One joint's values. Turning joints take N·m, rad/s and N·m·s/rad; sliding ones N, m/s
/// and N·s/m.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimJoint {
    /// The parts of the two links it ties, the one that names each first; none for the
    /// base link.
    pub ends: [Vec<OccurrencePath>; 2],
    /// The most force or torque its drive gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<f64>,
    /// The fastest it moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<f64>,
    /// Force against speed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f64>,
    /// Force against any motion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friction: Option<f64>,
    /// What else an edited file said of the joint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<SimExtra>,
}

/// Part of an edited robot file that SolidDraft does not know, written back into files of
/// the same format.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimExtra {
    /// `urdf` or `mjcf`.
    pub format: String,
    /// Which of a joint's several file joints, empty for its first.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub part: String,
    /// The addition, as XML.
    pub xml: String,
}

impl SimLink {
    /// Whether the record says nothing.
    pub fn is_empty(&self) -> bool {
        self.friction.is_empty() && self.extras.is_empty()
    }
}

impl SimJoint {
    /// Whether the record says nothing.
    pub fn is_empty(&self) -> bool {
        [self.effort, self.velocity, self.damping, self.friction].iter().all(Option::is_none) && self.extras.is_empty()
    }
}

impl Simulation {
    /// Whether nothing is kept.
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.joints.is_empty() && self.extras.is_empty()
    }

    /// Puts every list in its canonical order.
    pub(crate) fn normalize(&mut self) {
        fn order(extras: &mut [SimExtra]) {
            extras.sort_by(|a, b| (&a.format, &a.part).cmp(&(&b.format, &b.part)));
        }
        self.links.iter_mut().for_each(|l| order(&mut l.extras));
        self.joints.iter_mut().for_each(|j| order(&mut j.extras));
        order(&mut self.extras);
        self.links.sort_by(|a, b| a.parts.cmp(&b.parts));
        self.joints.sort_by(|a, b| a.ends.cmp(&b.ends));
    }

    fn paths_mut(&mut self) -> impl Iterator<Item = &mut Vec<OccurrencePath>> {
        self.links.iter_mut().map(|l| &mut l.parts).chain(self.joints.iter_mut().flat_map(|j| &mut j.ends))
    }

    /// Changes every part path.
    pub(crate) fn renumber(&mut self, renumber: impl Fn(&mut OccurrencePath)) {
        self.paths_mut().flatten().for_each(renumber);
    }

    /// Drops the parts that are `gone`, and the records of links that lose all of theirs.
    pub(crate) fn forget(&mut self, gone: &dyn Fn(&OccurrencePath) -> bool) {
        // A link with no part is the base link, which nothing takes away.
        let kept = |parts: &mut Vec<OccurrencePath>| {
            let had = !parts.is_empty();
            parts.retain(|p| !gone(p));
            !had || !parts.is_empty()
        };
        self.links.retain_mut(|l| kept(&mut l.parts));
        self.joints.retain_mut(|j| j.ends.iter_mut().all(kept));
    }

    /// Whether every number is one a simulator can take.
    pub(crate) fn check(&self) -> Result<(), String> {
        let joints =
            self.joints.iter().flat_map(|j| [j.effort, j.velocity, j.damping, j.friction].into_iter().flatten());
        let links = self.links.iter().flat_map(|l| l.friction.iter().copied());
        match joints.chain(links).find(|v| !v.is_finite() || *v < 0.0) {
            Some(v) => Err(format!("a simulator value is {v}; it must be zero or more")),
            None if self.links.iter().any(|l| l.friction.len() > 3) => {
                Err("a link has more than three frictions".into())
            }
            None => Ok(()),
        }
    }
}
