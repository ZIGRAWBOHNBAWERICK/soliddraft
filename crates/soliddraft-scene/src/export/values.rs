//! The simulator values of a robot's links and joints: found again after the model
//! changes, set one by one, and read back from an edited robot file.
//!
//! A link's id names one of its parts, and a joint's the two links it ties, so neither
//! changes with a part's name or with the mates that make the joint.

use std::path::Path;

use serde::Serialize;
use soliddraft_assembly::{AssemblyDocument, OccurrencePath, SimExtra, SimJoint, SimLink, SimRef, Simulation};

use super::{Articulation, ExportJoint, Finding, Format, Weigh, articulate, overlay};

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

    /// These values without those not in `which`.
    pub(super) fn only(mut self, which: &[Quantity]) -> JointValues {
        Quantity::ALL.into_iter().filter(|q| !which.contains(q)).for_each(|q| self.set(q, None));
        self
    }

    /// Stores these values in `record`.
    pub(super) fn put(self, record: &mut SimJoint) {
        let JointValues { effort, velocity, damping, friction } = self;
        (record.effort, record.velocity, record.damping, record.friction) = (effort, velocity, damping, friction);
    }

    pub(super) fn set(&mut self, which: Quantity, value: Option<f64>) {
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
pub(super) fn link_of(a: &Articulation, parts: &[OccurrencePath]) -> Option<usize> {
    if parts.is_empty() {
        return Some(0);
    }
    parts
        .iter()
        .find_map(|part| a.links.iter().position(|l| l.parts.iter().any(|p| p.path.steps().starts_with(part.steps()))))
}

pub(super) fn joint_between(a: &Articulation, x: usize, y: usize) -> Option<usize> {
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
pub(super) fn parts_of(a: &Articulation, i: usize) -> Vec<OccurrencePath> {
    let link = &a.links[i];
    let mut parts: Vec<OccurrencePath> = link.parts.iter().map(|p| p.path.clone()).collect();
    parts.sort_by_key(|p| (link.anchor.as_ref() != Some(p), p.clone()));
    parts
}

fn prefixed(prefix: &OccurrencePath, parts: &[OccurrencePath]) -> Vec<OccurrencePath> {
    parts.iter().map(|p| OccurrencePath([prefix.steps(), p.steps()].concat())).collect()
}

/// `lists` of parts of the assembly at `prefix` as the robot has them. None where one is a
/// sub-assembly's base link, which is not this robot's.
fn seen<const N: usize>(prefix: &OccurrencePath, lists: &[Vec<OccurrencePath>; N]) -> Option<[Vec<OccurrencePath>; N]> {
    let here = prefix.is_root() || lists.iter().all(|parts| !parts.is_empty());
    here.then(|| lists.each_ref().map(|parts| prefixed(prefix, parts)))
}

fn seen_link(a: &Articulation, prefix: &OccurrencePath, record: &SimLink) -> Option<usize> {
    let [parts] = seen(prefix, std::array::from_ref(&record.parts))?;
    link_of(a, &parts)
}

fn seen_joint(a: &Articulation, prefix: &OccurrencePath, record: &SimJoint) -> Option<usize> {
    let [x, y] = seen(prefix, &record.ends)?;
    joint_between(a, link_of(a, &x)?, link_of(a, &y)?)
}

/// What the assembly at `prefix` stores as additions, naming links and joints as the robot
/// has them.
fn seen_extras(prefix: &OccurrencePath, extras: &[SimExtra]) -> Vec<SimExtra> {
    let mut extras = extras.to_vec();
    for named in extras.iter_mut().flat_map(|e| &mut e.refs) {
        if !prefix.is_root() && named.lists().iter().any(Vec::is_empty) {
            *named = SimRef::Gone;
        }
        for parts in named.lists_mut() {
            *parts = prefixed(prefix, parts);
        }
    }
    extras
}

/// Gives the links and joints their stored values and their ids.
pub(super) fn attach(doc: &AssemblyDocument, a: &mut Articulation) {
    // The assembly, by its place in the list, whose record each link and joint took.
    let mut given_links: Vec<Option<usize>> = vec![None; a.links.len()];
    let mut given_joints: Vec<Option<usize>> = vec![None; joint_count(a)];
    // Records with no link or joint to go to, of the assembly and of its sub-assemblies.
    let mut lost = [0, 0];
    for link in &mut a.links {
        link.anchor = link.parts.iter().map(|p| p.path.clone()).min();
    }
    for (n, (prefix, held)) in doc.simulations().into_iter().enumerate() {
        // True for the first record of a link or joint. One an outer assembly has a record
        // for is hidden, and any other has nowhere to go.
        let mut take = |given: Option<&mut Option<usize>>| match given {
            Some(by @ None) => {
                *by = Some(n);
                true
            }
            Some(Some(by)) if *by != n => false,
            _ => {
                lost[n.min(1)] += 1;
                false
            }
        };
        for record in &held.links {
            let at = seen_link(a, &prefix, record);
            if take(at.map(|i| &mut given_links[i]))
                && let Some(i) = at
            {
                let link = &mut a.links[i];
                link.values = LinkValues { friction: record.friction.clone() };
                link.extras = seen_extras(&prefix, &record.extras);
                link.anchor = prefixed(&prefix, &record.parts).first().cloned();
            }
        }
        for record in &held.joints {
            let at = seen_joint(a, &prefix, record);
            if take(at.map(|k| &mut given_joints[k]))
                && let Some(k) = at
            {
                let joint = joint_at_mut(a, k);
                joint.values = JointValues {
                    effort: record.effort,
                    velocity: record.velocity,
                    damping: record.damping,
                    friction: record.friction,
                };
                joint.extras = seen_extras(&prefix, &record.extras);
            }
        }
        if prefix.is_root() {
            a.extras = held.extras.clone();
        } else if !held.extras.is_empty() {
            a.notes.push(format!(
                "what an edited robot file added to the whole of sub-assembly {prefix} is for its own files, so it is \
                 left out of this robot's"
            ));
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
    let [own, inner] = lost;
    if inner > 0 {
        a.notes.push(format!(
            "{inner} sets of simulator values in sub-assemblies belong to links or joints this robot does not have, so \
             they are left out"
        ));
    }
    if own > 0 {
        a.checks.push(Finding::warning(format!(
            "{own} sets of simulator values belong to links or joints the mates no longer make; they are kept in \
             the assembly and left out of the files"
        )));
    }
}

/// What the assembly would store for link `i` as it stands.
pub(super) fn link_record(a: &Articulation, i: usize) -> SimLink {
    let l = &a.links[i];
    SimLink { parts: parts_of(a, i), friction: l.values.friction.clone(), extras: l.extras.clone() }
}

pub(super) fn joint_record(a: &Articulation, k: usize) -> SimJoint {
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
    file: Option<Vec<SimExtra>>,
) -> Result<(), String> {
    let inherited: Vec<(OccurrencePath, Simulation)> =
        doc.simulations().into_iter().skip(1).map(|(p, s)| (p, s.clone())).collect();
    let mut next = doc.assembly().simulation.clone();
    for (i, record) in links {
        next.links.retain(|r| link_of(a, &r.parts) != Some(i));
        let hides = || inherited.iter().any(|(p, s)| s.links.iter().any(|r| seen_link(a, p, r) == Some(i)));
        if !record.is_empty() || hides() {
            next.links.push(record);
        }
    }
    for (k, record) in joints {
        next.joints.retain(|r| seen_joint(a, &OccurrencePath::root(), r) != Some(k));
        let hides = || inherited.iter().any(|(p, s)| s.joints.iter().any(|r| seen_joint(a, p, r) == Some(k)));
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
    values.put(&mut record);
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

/// Reads an edited URDF, MJCF, SDF or OpenUSD file back: where it says something else of
/// the links and joints it holds than SolidDraft's own export would now, that replaces
/// what the assembly stored for them. One undo step.
pub fn read_values(doc: &mut AssemblyDocument, path: &Path, weigh: &Weigh) -> Result<ReadBack, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    read_values_from(doc, path, &bytes, weigh)
}

/// [`read_values`] of a file already read, `path` naming it.
pub fn read_values_from(
    doc: &mut AssemblyDocument,
    path: &Path,
    bytes: &[u8],
    weigh: &Weigh,
) -> Result<ReadBack, String> {
    let ending = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let usd = matches!(ending.as_str(), "usd" | "usda" | "usdc" | "usdz") || bytes.starts_with(b"#usda");
    let (a, edited) = if usd {
        let a = articulate(doc, weigh)?;
        let edited = super::usd_read::read(&a, bytes, path)?;
        (a, edited)
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| format!("{} is not a text file", path.display()))?;
        let root = super::xml::root_tag(text).map_err(|e| format!("the file cannot be read: {e}"))?;
        let format = match root.as_str() {
            "robot" => Format::Urdf,
            "mujoco" => Format::Mjcf,
            "sdf" => Format::Sdf,
            _ => return Err("read values from a URDF, MJCF, SDF or OpenUSD robot file".into()),
        };
        let a = articulate(doc, weigh)?;
        let edited = overlay::read(&a, format, text, path)?;
        (a, edited)
    };
    let [links, joints] = edited.given;
    store(doc, &a, edited.links, edited.joints, edited.file)?;
    Ok(ReadBack { links, joints, notes: edited.notes })
}
