//! A simulator's values read back from an edited OpenUSD robot file: a joint's drive and
//! PhysX limits and a link's physics material, found by the ids the export writes and
//! compared with what SolidDraft would write now, as for the XML formats. OpenUSD takes
//! anything, so what else a file changes or adds is named and not kept.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Cursor};
use std::path::Path;

use openusd::ar::{Asset, ResolvedPath, Resolver};
use openusd::usd::{self, Prim, Stage};
use openusd::vt::Value;

use super::overlay::Edited;
use super::values::{joint_at, joint_by_id, joint_count, joint_record, link_by_id, link_record};
use super::{Articulation, Format, Quantity, carry, usd as writer};
use crate::folder::Folder;
use crate::usd::{float, token};
use crate::usd_files::Confined;

/// The one file a browser hands over, which has no folder beside it.
struct Given {
    name: String,
    bytes: Vec<u8>,
}

impl Resolver for Given {
    fn create_identifier(&self, asset_path: &str, _anchor: Option<&ResolvedPath>) -> String {
        asset_path.to_owned()
    }

    fn resolve(&self, asset_path: &str) -> Option<ResolvedPath> {
        (asset_path == self.name).then(|| ResolvedPath::new(asset_path))
    }

    fn resolve_for_new_asset(&self, _asset_path: &str) -> Option<ResolvedPath> {
        None
    }

    fn open_asset(&self, _resolved_path: &ResolvedPath) -> io::Result<Box<dyn Asset>> {
        Ok(Box::new(Cursor::new(self.bytes.clone())))
    }

    fn modification_timestamp(&self, _asset_path: &str, _resolved: &ResolvedPath) -> Option<std::time::SystemTime> {
        None
    }

    fn in_memory_identifier<'a>(&self, asset_path: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(asset_path)
    }
}

fn given(name: &str, bytes: &[u8]) -> Result<Stage, String> {
    let given = Given { name: name.to_owned(), bytes: bytes.to_vec() };
    Stage::builder().resolver(given).open(name).map_err(|e| format!("the file cannot be read: {e}"))
}

/// The stage of the edited file. On disk it may lay its changes over other files of its
/// folder, as a sublayer over the export.
fn edited_stage(path: &Path, bytes: &[u8]) -> Result<Stage, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("robot.usda");
    let on_disk = path.to_str().filter(|_| std::fs::read(path).is_ok_and(|held| held == bytes));
    let Some(file) = on_disk else { return given(name, bytes) };
    let folder = Folder::of(path).map_err(|e| e.to_string())?;
    Stage::builder()
        .resolver(Confined::new(folder, path))
        .open(file)
        .map_err(|e| format!("the file cannot be read: {e}"))
}

/// A friction as a file has it: at rest and moving.
type Pair = [Option<f64>; 2];

/// What a file says of one joint, in its own units.
#[derive(Clone, Copy, Default)]
struct Drive {
    effort: Option<f64>,
    velocity: Option<f64>,
    damping: Option<f64>,
    friction: Pair,
}

/// A value the file has that cannot be read: what is stored for it stays.
struct Unreadable {
    /// The link or joint, by index.
    of: usize,
    quantity: Quantity,
    /// What the file has.
    text: String,
}

#[derive(Default)]
struct Said {
    /// The assembly the ids are of.
    robot: Option<String>,
    links: BTreeMap<usize, Vec<Pair>>,
    joints: BTreeMap<usize, Drive>,
    /// Every other property of the file, by prim and name.
    rest: BTreeMap<(String, String), String>,
    /// Prims with an id of this assembly that the robot no longer has.
    gone: Vec<String>,
    unread_links: Vec<Unreadable>,
    unread_joints: Vec<Unreadable>,
}

fn attr(prim: &Prim, name: &str) -> Option<Value> {
    prim.attribute(name).get::<Value>().ok().flatten()
}

/// The value `name` of `prim`; none where it has none, or blocks it. The error is what it
/// has that is no such value. An endless force or speed says there is no limit.
fn number(prim: &Prim, name: &str, which: Quantity) -> Result<Option<f64>, String> {
    let Some(found) = attr(prim, name) else { return Ok(None) };
    let limit = matches!(which, Quantity::Effort | Quantity::Velocity);
    match float(&found) {
        Some(v) if v >= 0.0 && (v.is_finite() || limit) => Ok(Some(v)),
        Some(v) => Err(v.to_string()),
        None => Err(token(&found).unwrap_or_else(|| format!("{found:?}"))),
    }
}

fn targets(prim: &Prim, name: &str) -> Vec<String> {
    prim.relationship(name).targets().unwrap_or_default().iter().map(ToString::to_string).collect()
}

/// The drive a joint's stored values are on: that of its first freedom.
fn first_drive(a: &Articulation, k: usize) -> Option<&'static str> {
    writer::drives(joint_at(a, k).motion).first().copied()
}

/// The stage's links and joints. `ours` says whether ids are of this assembly.
fn read_stage(a: &Articulation, stage: &Stage, names_only: bool) -> Result<Said, String> {
    let bad = |e: &dyn std::fmt::Display| format!("the file cannot be read: {e}");
    let root = match stage.default_prim() {
        Some(name) => format!("/{}", name.as_str()),
        None => {
            let top = stage.prim("/").map_err(|e| bad(&e))?.children().map_err(|e| bad(&e))?;
            top.first().map(|p| p.path().to_string()).ok_or("the file holds no robot")?
        }
    };
    let mut paths = Vec::new();
    stage.traverse(usd::PrimPredicate::DEFAULT, |p| paths.push(p.to_string())).map_err(|e| bad(&e))?;
    let prim = |path: &str| stage.prim(path).map_err(|e| bad(&e));
    let text = |p: &Prim, name: &str| attr(p, name).as_ref().and_then(token);
    let mut said = Said { robot: text(&prim(&root)?, "soliddraft:robot"), ..Said::default() };
    let ids = !names_only && said.robot.as_ref().is_none_or(|robot| *robot == a.document);
    // Prims whose stored values are read, by path.
    let mut held: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    held.entry(root.clone()).or_default().insert("soliddraft:robot".into());
    let mut link_paths: BTreeMap<usize, String> = BTreeMap::new();
    for path in &paths {
        let p = prim(path)?;
        let Some(name) = path.rsplit('/').next() else { continue };
        let kind = p.type_name().map_err(|e| bad(&e))?.map(|t| t.as_str().to_owned()).unwrap_or_default();
        let id = text(&p, "soliddraft:id").filter(|_| ids);
        let is_joint = kind.starts_with("Physics") && kind.ends_with("Joint");
        let is_link = !is_joint && kind == "Xform" && path.rsplit_once('/').is_some_and(|(parent, _)| parent == root);
        if is_joint {
            let k = match &id {
                Some(id) => joint_by_id(a, id),
                None => (0..joint_count(a)).find(|&k| joint_at(a, k).name == name),
            };
            let Some(k) = k else {
                said.gone.extend(id.map(|_| name.to_owned()));
                continue;
            };
            let read = held.entry(path.clone()).or_default();
            read.insert("soliddraft:id".into());
            let Some(d) = first_drive(a, k) else {
                said.joints.insert(k, Drive::default());
                continue;
            };
            let mut at = |property: String, quantity: Quantity| {
                let value = number(&p, &property, quantity);
                read.insert(property);
                value.unwrap_or_else(|text| {
                    said.unread_joints.push(Unreadable { of: k, quantity, text });
                    None
                })
            };
            let drive = Drive {
                effort: at(format!("drive:{d}:physics:maxForce"), Quantity::Effort),
                velocity: at(format!("physxJointAxis:{d}:maxJointVelocity"), Quantity::Velocity),
                damping: at(format!("drive:{d}:physics:damping"), Quantity::Damping),
                friction: [
                    at(format!("physxJointAxis:{d}:staticFrictionEffort"), Quantity::Friction),
                    at(format!("physxJointAxis:{d}:dynamicFrictionEffort"), Quantity::Friction),
                ],
            };
            said.joints.insert(k, drive);
        } else if is_link {
            let i = match &id {
                Some(id) => link_by_id(a, id),
                None => a.links.iter().position(|l| l.name == name),
            };
            let Some(i) = i.filter(|&i| i > 0) else {
                said.gone.extend(id.map(|_| name.to_owned()));
                continue;
            };
            held.entry(path.clone()).or_default().insert("soliddraft:id".into());
            link_paths.insert(i, path.clone());
        }
    }
    for (i, link) in link_paths {
        let inside = format!("{link}/");
        let mut pairs: Vec<Pair> = Vec::new();
        let mut shaped = false;
        for path in paths.iter().filter(|p| p.starts_with(&inside)) {
            let p = prim(path)?;
            if !path.contains("/collisions/") {
                continue;
            }
            shaped = true;
            held.entry(path.clone()).or_default().insert("material:binding:physics".into());
            let mut pair = [None; 2];
            for material in targets(&p, "material:binding:physics") {
                let m = prim(&material)?;
                let read = held.entry(material.clone()).or_default();
                read.extend(["physics:staticFriction".into(), "physics:dynamicFriction".into()]);
                pair = ["physics:staticFriction", "physics:dynamicFriction"].map(|name| {
                    number(&m, name, Quantity::Friction).unwrap_or_else(|text| {
                        said.unread_links.push(Unreadable { of: i, quantity: Quantity::Friction, text });
                        None
                    })
                });
            }
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
        if shaped {
            said.links.insert(i, pairs);
        }
    }
    for path in &paths {
        let p = prim(path)?;
        let read = held.get(path);
        let short = path.strip_prefix(&format!("{root}/")).unwrap_or("the robot").to_owned();
        let (attributes, relationships) = p.authored_properties().map_err(|e| bad(&e))?;
        let values = attributes.iter().map(|x| (x.name(), format!("{:?}", x.get::<Value>().ok().flatten())));
        let links = relationships.iter().map(|x| (x.name(), format!("{:?}", x.targets().unwrap_or_default())));
        for (name, value) in values.chain(links) {
            if !read.is_some_and(|r| r.contains(name)) {
                said.rest.insert((short.clone(), name.to_owned()), value);
            }
        }
    }
    Ok(said)
}

/// A number a file holds in single precision, as it was typed.
fn short(value: f64) -> f64 {
    format!("{value:.6e}").parse().unwrap_or(value)
}

fn value(raw: Option<f64>, per_unit: f64) -> Option<f64> {
    raw.filter(|v| v.is_finite() && *v >= 0.0).map(|v| short(v / per_unit))
}

/// The one friction a pair gives where it says something else than `was`: the sliding one
/// where that changed. None where nothing changed.
fn friction(told: Pair, was: Pair, of: &str, notes: &mut Vec<String>) -> Option<Option<f64>> {
    if told == was {
        return None;
    }
    let [rest, sliding] = told.map(|v| value(v, 1.0));
    let new = if told[1] != was[1] { sliding } else { rest };
    if let (Some(rest), Some(sliding)) = (rest, sliding)
        && rest != sliding
        && let Some(new) = new
    {
        notes.push(format!("{of} has one stored friction: {new} was taken of {rest} at rest and {sliding} moving"));
    }
    Some(new)
}

/// What the file `bytes` changes of what is stored for `a`.
pub(super) fn read(a: &Articulation, bytes: &[u8], path: &Path) -> Result<Edited, String> {
    let written = writer::usda_text(a);
    let was = read_stage(a, &given("export.usda", written.as_bytes())?, false)?;
    let stage = edited_stage(path, bytes)?;
    let mut told = read_stage(a, &stage, false)?;
    let mut notes = Vec::new();
    if told.robot.as_ref().is_some_and(|robot| *robot != a.document) {
        told = read_stage(a, &stage, true)?;
        notes.push("the file was written from another assembly, so its links and joints were matched by name".into());
    }
    if told.joints.is_empty() && told.links.is_empty() {
        return Err("the file names none of this robot's links or joints".into());
    }
    if !told.gone.is_empty() {
        notes.push(format!("no longer in the robot, so not read: {}", carry::listed(told.gone.clone())));
    }
    // What cannot be read counts as unchanged, so that what is stored stays.
    let mut unreadable = Vec::new();
    for Unreadable { of, quantity, text } in &told.unread_links {
        if let Some(before) = was.links.get(of) {
            told.links.insert(*of, before.clone());
        }
        unreadable.push(format!("{} of {} (\"{text}\")", quantity.name(), a.links[*of].name));
    }
    for Unreadable { of, quantity, text } in &told.unread_joints {
        let before = was.joints.get(of).copied().unwrap_or_default();
        if let Some(drive) = told.joints.get_mut(of) {
            match quantity {
                Quantity::Effort => drive.effort = before.effort,
                Quantity::Velocity => drive.velocity = before.velocity,
                Quantity::Damping => drive.damping = before.damping,
                Quantity::Friction => drive.friction = before.friction,
            }
        }
        unreadable.push(format!("{} of {} (\"{text}\")", quantity.name(), joint_at(a, *of).name));
    }
    if !unreadable.is_empty() {
        unreadable.sort();
        unreadable.dedup();
        notes.push(carry::unreadable(unreadable));
    }

    let mut out = Edited { links: Vec::new(), joints: Vec::new(), file: None, given: [0; 2], notes: Vec::new() };
    let mut removed = Vec::new();
    for (&i, pairs) in &told.links {
        let mut record = link_record(a, i);
        let name = &a.links[i].name;
        let before = was.links.get(&i).and_then(|p| p.first()).copied().unwrap_or_default();
        match pairs.as_slice() {
            [one] if carry::frictions(a, Format::Usd, i) > 0 => {
                if let Some(new) = friction(*one, before, name, &mut notes) {
                    match new {
                        Some(v) if record.friction.is_empty() => record.friction = vec![v],
                        Some(v) => record.friction[0] = v,
                        None => {
                            if !record.friction.is_empty() {
                                removed.push(format!("friction of {name}"));
                            }
                            record.friction.clear();
                        }
                    }
                }
            }
            [_, _, ..] => notes.push(format!(
                "the shapes of {name} have different frictions and a link stores one, so its friction was not read"
            )),
            _ => {}
        }
        out.given[0] += usize::from(!record.friction.is_empty());
        if record != link_record(a, i) {
            out.links.push((i, record));
        }
    }
    let degrees = 1f64.to_degrees();
    for (&k, drive) in &told.joints {
        let mut record = joint_record(a, k);
        let mut next = joint_at(a, k).values;
        let name = &joint_at(a, k).name;
        let before = was.joints.get(&k).copied().unwrap_or_default();
        let angular = first_drive(a, k).is_some_and(|d| d == "angular" || d == "rotX");
        // USD counts angles in degrees: a speed is per second, a damping per degree per second.
        let (speed, damping) = if angular { (degrees, degrees.recip()) } else { (1.0, 1.0) };
        for q in Quantity::ALL.into_iter().filter(|&q| carry::holds(a, Format::Usd, k, q)) {
            let new = match q {
                Quantity::Effort => (drive.effort != before.effort).then(|| value(drive.effort, 1.0)),
                Quantity::Velocity => (drive.velocity != before.velocity).then(|| value(drive.velocity, speed)),
                Quantity::Damping => (drive.damping != before.damping).then(|| value(drive.damping, damping)),
                Quantity::Friction => friction(drive.friction, before.friction, name, &mut notes),
            };
            let Some(new) = new else { continue };
            if new.is_none() && next.get(q).is_some() {
                removed.push(format!("{} of {name}", q.name()));
            }
            next.set(q, new);
        }
        next.put(&mut record);
        out.given[1] += usize::from(next != Default::default());
        if record != joint_record(a, k) {
            out.joints.push((k, record));
        }
    }
    if !removed.is_empty() {
        notes.push(format!("the file no longer has these values, so they were removed: {}", carry::listed(removed)));
    }
    let named = |(prim, property): &(String, String)| format!("{prim}: {property}");
    let changed: Vec<String> = told
        .rest
        .iter()
        .filter(|(at, value)| was.rest.get(*at).is_some_and(|w| w != *value))
        .map(|(at, _)| named(at))
        .collect();
    if !changed.is_empty() {
        notes.push(format!("the model decides these, so they were not read from the file: {}", carry::listed(changed)));
    }
    let added: Vec<String> = told.rest.keys().filter(|at| !was.rest.contains_key(*at)).map(named).collect();
    if !added.is_empty() {
        notes.push(format!(
            "SolidDraft keeps no other OpenUSD additions, so these were not read: {}",
            carry::listed(added)
        ));
    }
    out.notes = notes;
    Ok(out)
}
