//! The simulator values of a robot's links and joints: found again after the model
//! changes, set one by one, and read back from an edited robot file.
//!
//! A link's id names one of its parts, and a joint's the two links it ties, so neither
//! changes with a part's name or with the mates that make the joint.

use std::path::Path;

use serde::Serialize;
use soliddraft_assembly::{AssemblyDocument, OccurrencePath, SimJoint, SimLink};

use super::{Articulation, ExportJoint, Finding, Format, Weigh, articulate, overlay, written};

/// A link's values.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LinkValues {
    /// The friction of its surface: sliding, then torsional and rolling where given.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub friction: Vec<f64>,
}

/// A joint's values. Turning joints take N·m, rad/s and N·m·s/rad; sliding ones N, m/s
/// and N·s/m.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct JointValues {
    /// The most force or torque its drive gives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<f64>,
    /// The fastest it moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<f64>,
    /// Force against speed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damping: Option<f64>,
    /// Force against any motion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friction: Option<f64>,
}

/// One of the values a link or joint has. A link has only friction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quantity {
    /// [`JointValues::effort`].
    Effort,
    /// [`JointValues::velocity`].
    Velocity,
    /// [`JointValues::damping`].
    Damping,
    /// [`JointValues::friction`], or a link's sliding friction.
    Friction,
}

impl Quantity {
    /// Every quantity, in the order they are shown.
    pub const ALL: [Quantity; 4] = [Quantity::Effort, Quantity::Velocity, Quantity::Damping, Quantity::Friction];

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Quantity::Effort => "effort",
            Quantity::Velocity => "velocity",
            Quantity::Damping => "damping",
            Quantity::Friction => "friction",
        }
    }
}

impl std::str::FromStr for Quantity {
    type Err = String;

    fn from_str(text: &str) -> Result<Quantity, String> {
        let found = Quantity::ALL.into_iter().find(|q| q.name() == text);
        found.ok_or_else(|| format!("{text} is none of effort, velocity, damping and friction"))
    }
}

impl JointValues {
    /// The value of one quantity.
    pub fn get(&self, which: Quantity) -> Option<f64> {
        match which {
            Quantity::Effort => self.effort,
            Quantity::Velocity => self.velocity,
            Quantity::Damping => self.damping,
            Quantity::Friction => self.friction,
        }
    }

    fn set(&mut self, which: Quantity, value: Option<f64>) {
        *match which {
            Quantity::Effort => &mut self.effort,
            Quantity::Velocity => &mut self.velocity,
            Quantity::Damping => &mut self.damping,
            Quantity::Friction => &mut self.friction,
        } = value;
    }
}

pub(super) fn joint_count(a: &Articulation) -> usize {
    a.joints.len() + a.loops.len()
}

/// Joint `k`, counting the tree's joints before those that close loops.
pub(super) fn joint_at(a: &Articulation, k: usize) -> &ExportJoint {
    a.joints.get(k).unwrap_or_else(|| &a.loops[k - a.joints.len()])
}

fn joint_at_mut(a: &mut Articulation, k: usize) -> &mut ExportJoint {
    let tree = a.joints.len();
    if k < tree { &mut a.joints[k] } else { &mut a.loops[k - tree] }
}

/// The link that holds any of `parts`, or a part inside one of them; the base link for
/// none.
fn link_of(a: &Articulation, parts: &[OccurrencePath]) -> Option<usize> {
    if parts.is_empty() {
        return Some(0);
    }
    parts
        .iter()
        .find_map(|part| a.links.iter().position(|l| l.parts.iter().any(|p| p.path.steps().starts_with(part.steps()))))
}

fn joint_between(a: &Articulation, x: usize, y: usize) -> Option<usize> {
    (0..joint_count(a)).find(|&k| {
        let j = joint_at(a, k);
        (j.parent, j.child) == (x, y) || (j.parent, j.child) == (y, x)
    })
}

/// The link `id` names.
pub(super) fn link_by_id(a: &Articulation, id: &str) -> Option<usize> {
    if let Some(i) = a.links.iter().position(|l| l.id == id) {
        return Some(i);
    }
    let part = id.strip_prefix("link:")?.parse().ok()?;
    link_of(a, &[part])
}

/// The joint `id` names.
pub(super) fn joint_by_id(a: &Articulation, id: &str) -> Option<usize> {
    if let Some(k) = (0..joint_count(a)).find(|&k| joint_at(a, k).id == id) {
        return Some(k);
    }
    let (x, y) = id.strip_prefix("joint:")?.split_once('~')?;
    let end = |end: &str| link_by_id(a, &format!("link:{end}"));
    joint_between(a, end(x)?, end(y)?)
}

/// The parts of link `i`, the one that names it first.
fn parts_of(a: &Articulation, i: usize) -> Vec<OccurrencePath> {
    let link = &a.links[i];
    let mut parts: Vec<OccurrencePath> = link.parts.iter().map(|p| p.path.clone()).collect();
    parts.sort_by_key(|p| (link.anchor.as_ref() != Some(p), p.clone()));
    parts
}

fn prefixed(prefix: &OccurrencePath, parts: &[OccurrencePath]) -> Vec<OccurrencePath> {
    parts.iter().map(|p| OccurrencePath([prefix.steps(), p.steps()].concat())).collect()
}

/// Gives the links and joints their stored values and their ids.
pub(super) fn attach(doc: &AssemblyDocument, a: &mut Articulation) {
    let mut given_links = vec![false; a.links.len()];
    let mut given_joints = vec![false; joint_count(a)];
    let mut lost = 0;
    for link in &mut a.links {
        link.anchor = link.parts.iter().map(|p| p.path.clone()).min();
    }
    for (prefix, held) in doc.simulations() {
        let own = prefix.is_root();
        for record in &held.links {
            let parts = prefixed(&prefix, &record.parts);
            // A sub-assembly's base link is not this robot's.
            if !own && parts.is_empty() {
                continue;
            }
            match link_of(a, &parts) {
                Some(i) if !given_links[i] => {
                    given_links[i] = true;
                    let link = &mut a.links[i];
                    link.values = LinkValues { friction: record.friction.clone() };
                    link.extras = record.extras.clone();
                    link.anchor = parts.first().cloned();
                }
                _ => lost += usize::from(own),
            }
        }
        for record in &held.joints {
            let ends = record.ends.each_ref().map(|end| link_of(a, &prefixed(&prefix, end)));
            let found = match ends {
                [Some(x), Some(y)] => joint_between(a, x, y),
                _ => None,
            };
            match found {
                Some(k) if !given_joints[k] => {
                    given_joints[k] = true;
                    let joint = joint_at_mut(a, k);
                    joint.values = JointValues {
                        effort: record.effort,
                        velocity: record.velocity,
                        damping: record.damping,
                        friction: record.friction,
                    };
                    joint.extras = record.extras.clone();
                }
                _ => lost += usize::from(own),
            }
        }
        if own {
            a.extras = held.extras.clone();
        }
    }
    let anchor = |link: &super::Link| link.anchor.as_ref().map_or_else(|| "base".to_owned(), ToString::to_string);
    let anchors: Vec<String> = a.links.iter().map(anchor).collect();
    for (link, anchor) in a.links.iter_mut().zip(&anchors) {
        link.id = format!("link:{anchor}");
    }
    for k in 0..joint_count(a) {
        let joint = joint_at_mut(a, k);
        let mut ends = [&anchors[joint.parent], &anchors[joint.child]];
        ends.sort();
        joint.id = format!("joint:{}~{}", ends[0], ends[1]);
    }
    if lost > 0 {
        a.checks.push(Finding::warning(format!(
            "{lost} sets of simulator values belong to links or joints the mates no longer make; they are kept in \
             the assembly and left out of the files"
        )));
    }
}

/// What the assembly would store for link `i` as it stands.
fn link_record(a: &Articulation, i: usize) -> SimLink {
    let l = &a.links[i];
    SimLink { parts: parts_of(a, i), friction: l.values.friction.clone(), extras: l.extras.clone() }
}

fn joint_record(a: &Articulation, k: usize) -> SimJoint {
    let j = joint_at(a, k);
    let JointValues { effort, velocity, damping, friction } = j.values;
    let ends = [parts_of(a, j.parent), parts_of(a, j.child)];
    SimJoint { ends, effort, velocity, damping, friction, extras: j.extras.clone() }
}

/// Puts `records` in the assembly's values in place of what was stored for their links
/// and joints. An empty record stays only where it hides a sub-assembly's.
fn store(
    doc: &mut AssemblyDocument,
    a: &Articulation,
    links: Vec<(usize, SimLink)>,
    joints: Vec<(usize, SimJoint)>,
    file: Option<Vec<soliddraft_assembly::SimExtra>>,
) -> Result<(), String> {
    let inherited: Vec<(OccurrencePath, soliddraft_assembly::Simulation)> =
        doc.simulations().into_iter().skip(1).map(|(p, s)| (p, s.clone())).collect();
    let mut next = doc.assembly().simulation.clone();
    for (i, record) in links {
        next.links.retain(|r| link_of(a, &r.parts) != Some(i));
        let hides = || {
            inherited.iter().any(|(p, s)| {
                s.links.iter().any(|r| !r.parts.is_empty() && link_of(a, &prefixed(p, &r.parts)) == Some(i))
            })
        };
        if !record.is_empty() || hides() {
            next.links.push(record);
        }
    }
    let between = |ends: [Vec<OccurrencePath>; 2]| {
        let [x, y] = ends.map(|end| link_of(a, &end));
        joint_between(a, x?, y?)
    };
    for (k, record) in joints {
        next.joints.retain(|r| between(r.ends.clone()) != Some(k));
        let hides = || {
            inherited.iter().any(|(p, s)| {
                s.joints.iter().any(|r| between(r.ends.each_ref().map(|end| prefixed(p, end))) == Some(k))
            })
        };
        if !record.is_empty() || hides() {
            next.joints.push(record);
        }
    }
    if let Some(file) = file {
        next.extras = file;
    }
    doc.set_simulation(next).map_err(|e| e.to_string())
}

/// Sets values of the link or joint `id` names, one undo step. `None` takes a value away.
pub fn set_values(
    doc: &mut AssemblyDocument,
    a: &Articulation,
    id: &str,
    changes: &[(Quantity, Option<f64>)],
) -> Result<(), String> {
    if let Some(i) = link_by_id(a, id) {
        let mut record = link_record(a, i);
        for &(which, value) in changes {
            if which != Quantity::Friction {
                return Err(format!("a link has no {}; its joint does", which.name()));
            }
            match value {
                Some(v) if record.friction.is_empty() => record.friction = vec![v],
                Some(v) => record.friction[0] = v,
                None => record.friction.clear(),
            }
        }
        return store(doc, a, vec![(i, record)], Vec::new(), None);
    }
    let k = joint_by_id(a, id).ok_or_else(|| format!("the robot has no link or joint {id}"))?;
    let mut record = joint_record(a, k);
    let mut values = joint_at(a, k).values;
    for &(which, value) in changes {
        values.set(which, value);
    }
    let JointValues { effort, velocity, damping, friction } = values;
    (record.effort, record.velocity, record.damping, record.friction) = (effort, velocity, damping, friction);
    store(doc, a, Vec::new(), vec![(k, record)], None)
}

/// What reading an edited robot file did.
#[derive(Clone, Debug, Serialize)]
pub struct ReadBack {
    /// How many links now have values or additions of this file.
    pub links: usize,
    /// How many joints do.
    pub joints: usize,
    /// What of the file was not read, and why.
    pub notes: Vec<String>,
}

impl ReadBack {
    /// The result in words.
    pub fn words(&self) -> String {
        format!("Read the simulator values of {} links and {} joints", self.links, self.joints)
    }
}

/// Reads an edited URDF or MJCF file back: the values of the links and joints it names,
/// and whatever else it adds to the robot, replace what the assembly stored for them. One
/// undo step.
pub fn read_values(doc: &mut AssemblyDocument, path: &Path, weigh: &Weigh) -> Result<ReadBack, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    read_values_from(doc, path, &text, weigh)
}

/// [`read_values`] of a file already read, `path` naming it.
pub fn read_values_from(
    doc: &mut AssemblyDocument,
    path: &Path,
    text: &str,
    weigh: &Weigh,
) -> Result<ReadBack, String> {
    let root = super::xml::parse(text).map_err(|e| format!("the file cannot be read: {e}"))?.root.tag;
    let format = match root.as_str() {
        "robot" => Format::Urdf,
        "mujoco" => Format::Mjcf,
        _ => return Err("read values from a URDF or MJCF robot file".into()),
    };
    let a = articulate(doc, weigh)?;
    let mut bare = a.clone();
    bare.extras.clear();
    for link in &mut bare.links {
        (link.values, link.extras) = Default::default();
    }
    for j in bare.joints.iter_mut().chain(&mut bare.loops) {
        (j.values, j.extras) = Default::default();
    }
    let base = written(&bare, format, path);
    // The same with every value, each unlike the placeholders.
    let mut full = bare.clone();
    for link in &mut full.links {
        link.values.friction = vec![0.5, 0.25, 0.125];
    }
    for j in full.joints.iter_mut().chain(&mut full.loops) {
        j.values = JointValues { effort: Some(2.0), velocity: Some(3.0), damping: Some(4.0), friction: Some(5.0) };
    }
    let edited = overlay::read(&a, format, text, &base, &written(&full, format, path))?;
    let key = format.key();
    let mut links = Vec::new();
    let mut joints = Vec::new();
    let (mut with_links, mut with_joints) = (0, 0);
    for (&i, found) in &edited.links {
        let mut record = link_record(&a, i);
        // Frictions past those the format says stay as stored, while it has any.
        if found.can_friction > 0 {
            let rest = record.friction.iter().skip(found.can_friction).copied();
            let rest: Vec<f64> = if found.friction.is_empty() { Vec::new() } else { rest.collect() };
            record.friction = found.friction.iter().copied().chain(rest).collect();
        }
        record.extras.retain(|e| e.format != key);
        record.extras.extend(found.extras.iter().cloned());
        with_links += usize::from(!found.friction.is_empty() || !found.extras.is_empty());
        links.push((i, record));
    }
    for (&k, found) in &edited.joints {
        let mut record = joint_record(&a, k);
        let mut values = joint_at(&a, k).values;
        for which in Quantity::ALL {
            if found.can.get(which).is_some() {
                values.set(which, found.values.get(which));
            }
        }
        let JointValues { effort, velocity, damping, friction } = values;
        (record.effort, record.velocity, record.damping, record.friction) = (effort, velocity, damping, friction);
        record.extras.retain(|e| e.format != key);
        record.extras.extend(found.extras.iter().cloned());
        let given = found.values != JointValues::default() || !found.extras.is_empty();
        with_joints += usize::from(given);
        joints.push((k, record));
    }
    if links.len() + joints.len() == 0 {
        return Err("the file names none of this robot's links or joints".into());
    }
    let mut file = a.extras.clone();
    file.retain(|e| e.format != key);
    file.extend(edited.file);
    store(doc, &a, links, joints, Some(file))?;
    Ok(ReadBack { links: with_links, joints: with_joints, notes: edited.notes })
}
