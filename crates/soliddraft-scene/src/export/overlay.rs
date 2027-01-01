//! Simulator values in robot files. Each export is written from the model, then the stored
//! values and additions are laid over it.
//!
//! An edited file is read back as what it says differently from the file SolidDraft would
//! write now, for the links and joints it holds. So a file that holds few of them, or none,
//! changes few or none, and an export read straight back changes nothing. What a value is
//! read from and written to is [`carry`]'s table; what a file says beyond the values and
//! the model is [`additions`]'.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use soliddraft_assembly::{SimExtra, SimJoint, SimLink};

use super::additions::{Kind, Laid, Names, Reading, diff, merge, numbers, prune, rename, settle};
use super::mjcf::HELD;
use super::values::{joint_at, joint_by_id, joint_record, link_by_id, link_record};
use super::xml::{DEEPEST, El, Node, parse};
use super::{Articulation, EFFORT, Format, JointValues, Quantity, VELOCITY, carry, num, written};

/// SDF's ids are elements of their own namespace: the assembly's on the model, and each
/// link's and joint's on it.
const SDF_ID: &str = "soliddraft:id";
const SDF_ROBOT: &str = "soliddraft:robot";
/// The names SolidDraft gives its own entries of an MJCF file's custom section.
const ID_PREFIX: &str = "soliddraft_";
const VELOCITY_PREFIX: &str = "soliddraft_velocity_";
/// The entry that says which assembly the ids are of.
const ROBOT: &str = "soliddraft_robot";
const URDF_ID: &str = "soliddraft_id";
/// The effort written for zero in MJCF, N or N·m: MuJoCo takes an empty range for no limit.
const NO_EFFORT: f64 = 1e-9;

/// Runs `f` on each element of the file that stands for a link or a joint.
fn visit(format: Format, root: &mut El, f: &mut dyn FnMut(Kind, &mut El)) {
    fn bodies(el: &mut El, f: &mut dyn FnMut(Kind, &mut El)) {
        for body in el.elements_mut().filter(|e| e.tag == "body") {
            f(Kind::Link, body);
            for joint in body.elements_mut().filter(|e| e.tag == "joint") {
                f(Kind::Joint, joint);
            }
            bodies(body, f);
        }
    }
    let parent = match format {
        Format::Mjcf => {
            root.elements_mut().filter(|e| e.tag == "worldbody").for_each(|world| bodies(world, f));
            return;
        }
        Format::Sdf => root.child_mut("model"),
        Format::Urdf | Format::Usd => root,
    };
    for el in parent.elements_mut() {
        match el.tag.as_str() {
            "link" => f(Kind::Link, el),
            "joint" => f(Kind::Joint, el),
            _ => {}
        }
    }
}

/// Removes the empty elements called `tag`.
fn drop_bare(el: &mut El, tag: &str) {
    el.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == tag && e.is_bare()));
}

// ----- Writing -----

fn set_joint_urdf(joint: &mut El, v: &JointValues) {
    if v.effort.is_some() || v.velocity.is_some() {
        // URDF asks for both where it has a limit.
        let limit = joint.child_mut("limit");
        for (key, value, else_) in [("effort", v.effort, EFFORT), ("velocity", v.velocity, VELOCITY)] {
            match value {
                Some(value) => limit.set(key, num(value)),
                None if limit.attr(key).is_none() => limit.set(key, num(else_)),
                None => {}
            }
        }
    }
    for (key, value) in [("damping", v.damping), ("friction", v.friction)] {
        if let Some(value) = value {
            joint.child_mut("dynamics").set(key, num(value));
        }
    }
}

/// Where a joint is several in the file, what an addition says of one past the `first` is
/// what a file said of that one alone, and stays.
fn set_joint_mjcf(joint: &mut El, v: &JointValues, first: bool) {
    for (key, value) in [("damping", v.damping), ("frictionloss", v.friction)] {
        if let Some(value) = value.filter(|_| first || joint.attr(key).is_none()) {
            joint.set(key, num(value));
        }
    }
    let own = joint.attr("actuatorfrcrange").is_some() || joint.attr("actuatorfrclimited").is_some();
    if let Some(e) = v.effort.filter(|_| first || !own) {
        let e = e.max(NO_EFFORT);
        joint.set("actuatorfrcrange", format!("{} {}", num(-e), num(e)));
        joint.take("actuatorfrclimited");
    }
}

fn set_joint_sdf(joint: &mut El, v: &JointValues) {
    for axis in joint.elements_mut().filter(|e| e.tag == "axis" || e.tag == "axis2") {
        for (group, key, value) in [
            ("limit", "effort", v.effort),
            ("limit", "velocity", v.velocity),
            ("dynamics", "damping", v.damping),
            ("dynamics", "friction", v.friction),
        ] {
            if let Some(value) = value {
                axis.child_mut(group).child_mut(key).set_text(num(value));
            }
        }
    }
}

fn is_collision(el: &El) -> bool {
    el.tag == "geom" && el.attr("class") == Some("collision")
}

fn set_link(format: Format, link: &mut El, friction: &[f64]) {
    let Some(&sliding) = friction.first() else { return };
    match format {
        Format::Mjcf => {
            let text = super::list(friction);
            link.elements_mut().filter(|e| is_collision(e)).for_each(|geom| geom.set("friction", text.clone()));
        }
        Format::Sdf => {
            for collision in link.elements_mut().filter(|e| e.tag == "collision") {
                let ode = collision.child_mut("surface").child_mut("friction").child_mut("ode");
                ode.child_mut("mu").set_text(num(sliding));
                ode.child_mut("mu2").set_text(num(sliding));
            }
        }
        // URDF has it outside the link, and OpenUSD is written by its own writer.
        Format::Urdf | Format::Usd => {}
    }
}

/// The URDF's friction of link `name`: Gazebo's block, which the ROS tools read.
fn set_gazebo(root: &mut El, name: &str, friction: f64) {
    let own = root.elements_mut().find(|e| e.tag == "gazebo" && e.attr("reference") == Some(name));
    let block = match own {
        Some(block) => block,
        None => {
            let mut block = El::new("gazebo");
            block.set("reference", name);
            root.push(block);
            root.elements_mut().last().expect("the block just added")
        }
    };
    block.child_mut("mu1").set_text(num(friction));
    block.child_mut("mu2").set_text(num(friction));
}

/// Takes the export's own default for equality constraints out of an MJCF file that has
/// it as written, or whatever it says of one when `any`.
fn drop_held(root: &mut El, any: bool) {
    let own = |e: &El| {
        e.tag == "equality"
            && e.kids.is_empty()
            && (any || e.attrs.len() == HELD.len() && HELD.iter().all(|(k, v)| e.attr(k) == Some(*v)))
    };
    for default in root.elements_mut().filter(|e| e.tag == "default") {
        default.kids.retain(|n| !matches!(n, Node::El(e) if own(e)));
    }
}

/// Adds the ids, the stored additions and the stored values to the export `xml`.
pub(super) fn apply(a: &Articulation, format: Format, xml: &str) -> String {
    let mut doc = parse(xml, usize::MAX).expect("SolidDraft's own export reads back");
    let names = Names::of(a, format);
    let laid = Laid::of(a, &names, format);
    let mut ids = Vec::new();
    let mut velocities = Vec::new();
    visit(format, &mut doc.root, &mut |kind, el| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        match kind {
            Kind::Link => {
                let Some(&i) = names.links.get(&name) else { return };
                laid.link(i).for_each(|add| merge(format, el, add));
                set_link(format, el, &a.links[i].values.friction);
                ids.push((kind, name, a.links[i].id.clone()));
            }
            Kind::Joint => {
                let Some(&(k, suffix)) = names.joints.get(&name) else { return };
                let j = joint_at(a, k);
                laid.joint(k, suffix).for_each(|add| merge(format, el, add));
                let place = carry::places_of(a, format, k).iter().find(|p| p.suffix == suffix);
                let values = j.values.only(place.map_or(&[][..], |p| p.holds));
                match format {
                    Format::Urdf => set_joint_urdf(el, &values),
                    Format::Sdf => set_joint_sdf(el, &values),
                    Format::Mjcf => {
                        set_joint_mjcf(el, &values, suffix.is_empty());
                        velocities.extend(values.velocity.map(|v| (name.clone(), v)));
                    }
                    Format::Usd => {}
                }
                ids.push((kind, name, j.id.clone()));
            }
        }
    });
    // A stored default for equality constraints stands in the export's place.
    let said = |add: &El| add.child("default").is_some_and(|d| d.child("equality").is_some());
    if format == Format::Mjcf && laid.file().any(said) {
        drop_held(&mut doc.root, true);
    }
    laid.file().for_each(|add| merge(format, &mut doc.root, add));
    match format {
        Format::Urdf => {
            doc.root.set(URDF_ID, a.document.clone());
            visit(format, &mut doc.root, &mut |kind, el| {
                let name = el.attr("name").unwrap_or_default();
                if let Some((.., id)) = ids.iter().find(|(k, n, _)| *k == kind && n == name) {
                    el.set(URDF_ID, id.clone());
                }
            });
            for l in &a.links {
                if let Some(&f) = l.values.friction.first() {
                    set_gazebo(&mut doc.root, &l.name, f);
                }
            }
        }
        Format::Mjcf => {
            // MJCF takes no attribute it does not know, so ids go in its custom section.
            let custom = doc.root.child_mut("custom");
            let mut text = |name: String, data: String| {
                let mut text = El::new("text");
                text.set("name", name);
                text.set("data", data);
                custom.push(text);
            };
            text(ROBOT.to_owned(), a.document.clone());
            for (kind, name, id) in ids {
                let what = if kind == Kind::Link { "body" } else { "joint" };
                text(format!("{ID_PREFIX}{what}_{name}"), id);
            }
            // MuJoCo has no speed limit of its own.
            for (name, v) in velocities {
                let mut numeric = El::new("numeric");
                numeric.set("name", format!("{VELOCITY_PREFIX}{name}"));
                numeric.set("data", num(v));
                custom.push(numeric);
            }
        }
        Format::Sdf => {
            doc.root.set("xmlns:soliddraft", "https://github.com/BohnBawerick/soliddraft");
            doc.root.child_mut("model").child_mut(SDF_ROBOT).set_text(a.document.clone());
            visit(format, &mut doc.root, &mut |kind, el| {
                let name = el.attr("name").unwrap_or_default().to_owned();
                if let Some((.., id)) = ids.iter().find(|(k, n, _)| *k == kind && *n == name) {
                    el.child_mut(SDF_ID).set_text(id.clone());
                }
            });
        }
        Format::Usd => {}
    }
    doc.to_xml()
}

/// What a file of `format` leaves out of the stored values and additions.
pub(super) fn notes(a: &Articulation, format: Format) -> Vec<String> {
    let left_out = Laid::of(a, &Names::of(a, format), format).left_out;
    let gone = (!left_out.is_empty()).then(|| {
        format!(
            "earlier files added things that name a link or joint this robot does not have now, so they are left out: {}",
            carry::listed(left_out)
        )
    });
    carry::notes(a, format).into_iter().chain(gone).collect()
}

// ----- Reading -----

/// What an edited file changes of what is stored.
pub(super) struct Edited {
    /// The records of the links it changes, by link index.
    pub(super) links: Vec<(usize, SimLink)>,
    /// Those of the joints, the tree's joints counted before those that close loops.
    pub(super) joints: Vec<(usize, SimJoint)>,
    /// The additions that belong to no link or joint, when it changes them.
    pub(super) file: Option<Vec<SimExtra>>,
    /// How many links, and joints, it gives values or additions.
    pub(super) given: [usize; 2],
    pub(super) notes: Vec<String>,
}

/// The ids an export carries.
#[derive(Default)]
struct Ids {
    robot: Option<String>,
    of: HashMap<(Kind, String), String>,
}

/// Takes the ids out of a file, by element kind and name.
fn take_ids(format: Format, root: &mut El) -> Ids {
    let mut ids = Ids::default();
    if format == Format::Mjcf {
        for custom in root.elements_mut().filter(|e| e.tag == "custom") {
            custom.kids.retain(|n| {
                let Node::El(e) = n else { return true };
                let Some(name) = e.attr("name").filter(|_| e.tag == "text") else { return true };
                let data = e.attr("data").unwrap_or_default().to_owned();
                if name == ROBOT {
                    ids.robot = Some(data);
                    return false;
                }
                let Some((what, name)) = name.strip_prefix(ID_PREFIX).and_then(|n| n.split_once('_')) else {
                    return true;
                };
                let kind = match what {
                    "body" => Kind::Link,
                    "joint" => Kind::Joint,
                    _ => return true,
                };
                ids.of.insert((kind, name.to_owned()), data);
                false
            });
        }
        drop_bare(root, "custom");
    } else if format == Format::Sdf {
        ids.robot = take_child_text(root.child_mut("model"), SDF_ROBOT);
        visit(format, root, &mut |kind, el| {
            if let Some(id) = take_child_text(el, SDF_ID) {
                ids.of.insert((kind, el.attr("name").unwrap_or_default().to_owned()), id);
            }
        });
    } else {
        ids.robot = root.take(URDF_ID);
        visit(format, root, &mut |kind, el| {
            if let Some(id) = el.take(URDF_ID) {
                ids.of.insert((kind, el.attr("name").unwrap_or_default().to_owned()), id);
            }
        });
    }
    ids
}

/// Removes the elements called `tag` from `el`, and gives the text of the first.
fn take_child_text(el: &mut El, tag: &str) -> Option<String> {
    let text = el.child(tag).and_then(El::text).map(|t| t.trim().to_owned());
    el.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == tag));
    text
}

/// Moves the bodies `ours` out of the bodies that are `gone`, which hold them in the file.
fn lift(el: &mut El, gone: &dyn Fn(&El) -> bool, ours: &dyn Fn(&El) -> bool) {
    let mut out = Vec::new();
    for e in el.elements_mut() {
        lift(e, gone, ours);
        if gone(e) {
            out.extend(e.elements().filter(|c| ours(c)).cloned());
            e.kids.retain(|n| !matches!(n, Node::El(c) if ours(c)));
        }
    }
    out.into_iter().for_each(|e| el.push(e));
}

/// Calls each link and joint of `edited` by the name it has now, found by its id, and takes
/// out those the robot no longer has, with what names them.
fn recall(a: &Articulation, format: Format, names: &Names, ids: &Ids, edited: &mut El) -> Vec<String> {
    let mut renamed: HashMap<(Kind, String), String> = HashMap::new();
    let mut gone: HashSet<(Kind, String)> = HashSet::new();
    visit(format, edited, &mut |kind, el| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        let Some(id) = ids.of.get(&(kind, name.clone())) else { return };
        let now = match kind {
            Kind::Link => link_by_id(a, id).map(|i| a.links[i].name.clone()),
            Kind::Joint => joint_by_id(a, id).and_then(|k| {
                let ends = carry::places_of(a, format, k).iter().map(|p| p.suffix);
                let suffix = ends.filter(|s| name.ends_with(s)).max_by_key(|s| s.len())?;
                Some(format!("{}{suffix}", joint_at(a, k).name))
            }),
        };
        match now {
            Some(now) if now != name => drop(renamed.insert((kind, name), now)),
            Some(_) => {}
            None if !names.knows(kind, &name) => drop(gone.insert((kind, name))),
            None => {}
        }
    });
    let to = |kind: Kind, name: &str| renamed.get(&(kind, name.to_owned())).cloned();
    let mut left_out = Vec::new();
    if !gone.is_empty() {
        if format == Format::Mjcf {
            let is = |set: &dyn Fn(&(Kind, String)) -> bool, e: &El| {
                e.tag == "body" && e.attr("name").is_some_and(|n| set(&(Kind::Link, n.to_owned())))
            };
            for world in edited.elements_mut().filter(|e| e.tag == "worldbody") {
                lift(world, &|e| is(&|k| gone.contains(k), e), &|e| is(&|k| ids.of.contains_key(k), e));
            }
        }
        let lost = |el: &El| {
            let mut found = false;
            let mut bare = El { kids: el.text().map(|t| Node::Text(t.to_owned())).into_iter().collect(), ..el.clone() };
            // At this depth a name of its own counts only where it names another element.
            rename(format, &mut bare, 0, &mut |kind, name| {
                found |= gone.contains(&(kind, name.to_owned()));
                None
            });
            let kind = match el.tag.as_str() {
                "link" | "body" => Some(Kind::Link),
                "joint" => Some(Kind::Joint),
                _ => None,
            };
            let own = el.attr("name").zip(kind).is_some_and(|(n, kind)| gone.contains(&(kind, n.to_owned())));
            found || own
        };
        prune(edited, &lost, &|e| names.is_model(format, e) && !lost(e), &mut left_out);
    }
    rename(format, edited, 0, &mut |kind, name| to(kind, name));
    visit(format, edited, &mut |kind, el| {
        if let Some(now) = el.attr("name").and_then(|n| to(kind, n)) {
            el.set("name", now);
        }
    });
    // MJCF's speed limits are named after their joints.
    for custom in edited.elements_mut().filter(|e| e.tag == "custom" && format == Format::Mjcf) {
        for e in custom.elements_mut() {
            let joint = e.attr("name").and_then(|n| n.strip_prefix(VELOCITY_PREFIX));
            if let Some(now) = joint.and_then(|n| to(Kind::Joint, n)) {
                e.set("name", format!("{VELOCITY_PREFIX}{now}"));
            }
        }
    }
    left_out
}

fn number(text: Option<&str>) -> Option<f64> {
    text?.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

/// The effort of an MJCF joint whose force range is the same both ways.
fn mjcf_effort(joint: &El) -> Option<f64> {
    if joint.attr("actuatorfrclimited") == Some("false") {
        return None;
    }
    match numbers(joint.attr("actuatorfrcrange")?)?.as_slice() {
        &[lo, hi] if hi > 0.0 && lo == -hi => Some(if hi <= NO_EFFORT { 0.0 } else { hi }),
        _ => None,
    }
}

/// Where SDF keeps a value under a joint's axis.
fn sdf_group(which: Quantity) -> &'static str {
    if matches!(which, Quantity::Effort | Quantity::Velocity) { "limit" } else { "dynamics" }
}

/// The value `which` an axis of an SDF joint has.
fn sdf_value(axis: &El, which: Quantity) -> Option<f64> {
    number(axis.child(sdf_group(which))?.child(which.name())?.text())
}

/// The value `which` a URDF, MJCF or SDF joint element has.
fn value(format: Format, joint: &El, which: Quantity) -> Option<f64> {
    if format == Format::Sdf {
        return sdf_value(joint.child("axis")?, which);
    }
    if format == Format::Mjcf {
        return match which {
            Quantity::Effort => mjcf_effort(joint),
            Quantity::Velocity => None,
            Quantity::Damping => number(joint.attr("damping")),
            Quantity::Friction => number(joint.attr("frictionloss")),
        };
    }
    let group = if matches!(which, Quantity::Effort | Quantity::Velocity) { "limit" } else { "dynamics" };
    number(joint.child(group)?.attr(which.name()))
}

/// Takes the value `which` out of a joint element that has it. A second SDF axis loses
/// it where it says the same as the first.
fn take_value(format: Format, joint: &mut El, which: Quantity) {
    if format == Format::Sdf {
        let own = value(format, joint, which);
        for axis in joint.elements_mut().filter(|e| e.tag == "axis" || e.tag == "axis2") {
            if sdf_value(axis, which) != own {
                continue;
            }
            let group = sdf_group(which);
            if axis.child(group).is_some() {
                axis.child_mut(group).kids.retain(|n| !matches!(n, Node::El(e) if e.tag == which.name()));
                drop_bare(axis, group);
            }
        }
        return;
    }
    match (format, which) {
        (Format::Mjcf, Quantity::Effort) => {
            joint.take("actuatorfrcrange");
            joint.take("actuatorfrclimited");
        }
        (Format::Mjcf, Quantity::Damping) => drop(joint.take("damping")),
        (Format::Mjcf, Quantity::Friction) => drop(joint.take("frictionloss")),
        (Format::Mjcf, Quantity::Velocity) => {}
        _ => {
            let group = if matches!(which, Quantity::Effort | Quantity::Velocity) { "limit" } else { "dynamics" };
            joint.child_mut(group).take(which.name());
            drop_bare(joint, group);
        }
    }
}

/// Where an element holds a value: the elements down to it, and the attribute, or none for
/// the element's own text.
type Spot = (Vec<&'static str>, Option<&'static str>);

/// Where a URDF, MJCF or SDF joint element holds `which`.
fn joint_spots(format: Format, which: Quantity) -> Vec<Spot> {
    let group = sdf_group(which);
    match (format, which) {
        (Format::Urdf, _) => vec![(vec![group], Some(which.name()))],
        (Format::Mjcf, Quantity::Effort) => vec![(Vec::new(), Some("actuatorfrcrange"))],
        (Format::Mjcf, Quantity::Damping) => vec![(Vec::new(), Some("damping"))],
        (Format::Mjcf, Quantity::Friction) => vec![(Vec::new(), Some("frictionloss"))],
        (Format::Sdf, _) => ["axis", "axis2"].map(|axis| (vec![axis, group, which.name()], None)).to_vec(),
        (Format::Mjcf, Quantity::Velocity) | (Format::Usd, _) => Vec::new(),
    }
}

/// What `el` has at a spot; none where it has nothing there.
fn said<'a>(el: &'a El, (path, attr): &Spot) -> Option<&'a str> {
    let el = path.iter().try_fold(el, |el, tag| el.child(tag))?;
    match attr {
        Some(key) => el.attr(key),
        None => Some(el.text().unwrap_or_default()),
    }
}

/// Writes `value` at a spot, or takes what is there out, with the elements that only held it.
fn say(el: &mut El, path: &[&str], attr: Option<&str>, value: Option<&str>) {
    let Some((tag, rest)) = path.split_first() else {
        match (attr, value) {
            (Some(key), Some(value)) => el.set(key, value),
            (Some(key), None) => drop(el.take(key)),
            (None, Some(value)) => el.set_text(value),
            (None, None) => {}
        }
        return;
    };
    if rest.is_empty() && attr.is_none() && value.is_none() {
        el.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == *tag));
        return;
    }
    say(el.child_mut(tag), rest, attr, value);
    if value.is_none() {
        drop_bare(el, tag);
    }
}

/// Whether `text` reads as a value of `which`. Two things an export does not write say
/// there is no limit, and read as no value: an MJCF force range that is not the same both
/// ways, and an SDF effort or speed that is negative or endless.
fn reads(format: Format, which: Quantity, text: &str) -> bool {
    let Some(found) = numbers(text) else { return false };
    let limit = matches!(which, Quantity::Effort | Quantity::Velocity);
    match (format, which) {
        (Format::Mjcf, Quantity::Effort) => !found.is_empty() && found.iter().all(|v| !v.is_nan()),
        (Format::Sdf, _) if limit => matches!(found.as_slice(), [v] if !v.is_nan()),
        _ => matches!(found.as_slice(), [v] if v.is_finite() && *v >= 0.0),
    }
}

/// The friction spots of a link's elements: a URDF's Gazebo blocks, and the collision
/// shapes of an SDF link or an MJCF body. A link has one friction, so they are read as one.
fn friction_spots(format: Format) -> Vec<Spot> {
    match format {
        Format::Urdf => vec![(vec!["mu1"], None), (vec!["mu2"], None)],
        Format::Sdf => ["mu", "mu2"].map(|mu| (vec!["surface", "friction", "ode", mu], None)).to_vec(),
        Format::Mjcf => vec![(Vec::new(), Some("friction"))],
        Format::Usd => Vec::new(),
    }
}

/// Puts what SolidDraft's own export says now, `ours`, in the place of each value of
/// `edited` that cannot be read, so that what is stored stays as it is. Names them.
fn keep_unreadable(a: &Articulation, format: Format, names: &Names, edited: &mut El, ours: &El) -> Vec<String> {
    let mine = entities(format, &mut ours.clone());
    let mut found = Vec::new();
    visit(format, edited, &mut |kind, el| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        let mine = mine.get(&(kind, name.clone()));
        match kind {
            Kind::Joint => {
                let Some(&(k, _)) = names.joints.get(&name) else { return };
                for q in Quantity::ALL {
                    for spot in joint_spots(format, q) {
                        let Some(text) = said(el, &spot).filter(|text| !reads(format, q, text)) else { continue };
                        found.push(format!("{} of {} (\"{text}\")", q.name(), joint_at(a, k).name));
                        say(el, &spot.0, spot.1, mine.and_then(|m| said(m, &spot)));
                    }
                }
            }
            Kind::Link => {
                let Some(&i) = names.links.get(&name) else { return };
                let tag = match format {
                    Format::Sdf => "collision",
                    Format::Mjcf => "geom",
                    Format::Urdf | Format::Usd => return,
                };
                let shape = |e: &El| e.tag == tag && (format == Format::Sdf || is_collision(e));
                let shapes = el.elements_mut().filter(|e| shape(e)).collect();
                let stored = mine.and_then(|m| m.elements().find(|e| shape(e)));
                keep_friction(format, shapes, stored, &a.links[i].name, &mut found);
            }
        }
    });
    if format == Format::Urdf {
        for (link, &i) in &names.links {
            let of = |e: &El| e.tag == "gazebo" && e.attr("reference") == Some(link.as_str());
            let stored = ours.elements().find(|e| of(e));
            let blocks = edited.elements_mut().filter(|e| of(e)).collect();
            keep_friction(format, blocks, stored, &a.links[i].name, &mut found);
        }
    }
    // MJCF has each speed outside its joint.
    for custom in edited.elements_mut().filter(|e| e.tag == "custom" && format == Format::Mjcf) {
        let mine: Vec<&El> = ours.elements().filter(|e| e.tag == "custom").flat_map(El::elements).collect();
        custom.kids.retain_mut(|n| {
            let Node::El(e) = n else { return true };
            let name = e.attr("name").filter(|_| e.tag == "numeric").unwrap_or_default().to_owned();
            let joint = name.strip_prefix(VELOCITY_PREFIX).and_then(|joint| names.joints.get(joint));
            let (Some(&(k, _)), Some(text)) = (joint, e.attr("data")) else { return true };
            if reads(format, Quantity::Velocity, text) {
                return true;
            }
            found.push(format!("velocity of {} (\"{text}\")", joint_at(a, k).name));
            let stored = mine.iter().find(|m| m.attr("name") == Some(&name)).and_then(|m| m.attr("data"));
            stored.map(|data| e.set("data", data)).is_some()
        });
    }
    found.sort();
    found
}

/// [`keep_unreadable`] of one link's friction, which `shapes` of the file hold and `stored`,
/// one of ours, has as it is now.
fn keep_friction(format: Format, mut shapes: Vec<&mut El>, stored: Option<&El>, link: &str, found: &mut Vec<String>) {
    let spots = friction_spots(format);
    let most = if format == Format::Mjcf { 3 } else { 1 };
    let reads = |text: &str| {
        numbers(text).is_some_and(|v| (1..=most).contains(&v.len()) && v.iter().all(|v| v.is_finite() && *v >= 0.0))
    };
    let all = shapes.iter().flat_map(|shape| spots.iter().filter_map(|spot| said(shape, spot)));
    let Some(text) = all.filter(|text| !reads(text)).map(str::to_owned).next() else { return };
    found.push(format!("friction of {link} (\"{text}\")"));
    for shape in &mut shapes {
        for spot in &spots {
            say(shape, &spot.0, spot.1, stored.and_then(|s| said(s, spot)));
        }
    }
}

/// What one file says: the values and the additions of each link and joint in it, and of
/// the file itself.
struct Told {
    frictions: BTreeMap<usize, Vec<f64>>,
    values: BTreeMap<usize, JointValues>,
    links: BTreeMap<usize, El>,
    joints: BTreeMap<(usize, &'static str), El>,
    file: El,
    /// What it says of what the model decides, by what it says it of.
    changed: Vec<(String, Vec<String>)>,
}

impl Told {
    /// Reads `root` against `base`, the export of the same model with nothing stored. An
    /// MJCF file comes with its default classes settled.
    fn of(a: &Articulation, format: Format, names: &Names, mut root: El, base: &El) -> Told {
        let (frictions, values) = Told::take_values(a, format, names, &mut root);
        let mut told = Told {
            frictions,
            values,
            links: BTreeMap::new(),
            joints: BTreeMap::new(),
            file: El::new(&root.tag),
            changed: Vec::new(),
        };
        let skip = |e: &El| names.is_model(format, e);
        let theirs = entities(format, &mut base.clone());
        for ((kind, name), el) in entities(format, &mut root) {
            let Some(b) = theirs.get(&(kind, name.clone())) else { continue };
            let mut what = Vec::new();
            let add = diff(format, &el, b, &skip, &mut what);
            match kind {
                Kind::Link => drop(names.links.get(&name).map(|&i| told.links.insert(i, add))),
                Kind::Joint => drop(names.joints.get(&name).map(|&at| told.joints.insert(at, add))),
            }
            told.changed.push((name, what));
        }
        let mut what = Vec::new();
        told.file = if format == Format::Mjcf {
            diff(format, &root, base, &skip, &mut what)
        } else {
            // The rest of the file, with its links and joints set aside. Deeper down an
            // element of a joint's name is about the joint and not the joint itself.
            let outer = |el: &El| {
                let mut el = el.clone();
                el.kids.retain(|n| !matches!(n, Node::El(e) if skip(e)));
                // SDF keeps them under its model.
                for model in el.elements_mut().filter(|e| format == Format::Sdf && e.tag == "model") {
                    model.kids.retain(|n| !matches!(n, Node::El(e) if skip(e)));
                }
                el
            };
            diff(format, &outer(&root), &outer(base), &|_| false, &mut what)
        };
        told.changed.push(("the file".to_owned(), what));
        told
    }

    /// Takes the values out of one file, so what is left is compared as additions.
    fn take_values(
        a: &Articulation,
        format: Format,
        names: &Names,
        root: &mut El,
    ) -> (BTreeMap<usize, Vec<f64>>, BTreeMap<usize, JointValues>) {
        let mut frictions = BTreeMap::new();
        let mut at: HashMap<(usize, &'static str), JointValues> = HashMap::new();
        visit(format, root, &mut |kind, el| {
            let Some(name) = el.attr("name") else { return };
            match kind {
                Kind::Link => {
                    let Some(&i) = names.links.get(name) else { return };
                    let friction = match format {
                        Format::Mjcf => shared_friction(el),
                        Format::Sdf => sdf_friction(el),
                        Format::Urdf | Format::Usd => None,
                    };
                    if friction.is_some() {
                        match format {
                            Format::Sdf => take_sdf_friction(el),
                            _ => el.elements_mut().filter(|e| is_collision(e)).for_each(|g| drop(g.take("friction"))),
                        }
                    }
                    frictions.insert(i, friction.unwrap_or_default());
                }
                Kind::Joint => {
                    let Some(&place) = names.joints.get(name) else { return };
                    let mut found = JointValues::default();
                    Quantity::ALL.into_iter().for_each(|q| found.set(q, value(format, el, q)));
                    at.insert(place, found);
                }
            }
        });
        for custom in root.elements_mut().filter(|e| e.tag == "custom" && format == Format::Mjcf) {
            custom.kids.retain(|n| {
                let Node::El(e) = n else { return true };
                let joint = (e.tag == "numeric").then(|| e.attr("name")?.strip_prefix(VELOCITY_PREFIX)).flatten();
                let found = joint.and_then(|j| at.get_mut(names.joints.get(j)?)).zip(number(e.attr("data")));
                found.map(|(values, v)| values.velocity = Some(v)).is_none()
            });
        }
        drop_bare(root, "custom");
        // A joint's values are those of its first joint in the file. One of the others that
        // says something else keeps it for itself.
        let mut values = BTreeMap::new();
        for &(k, _) in at.keys() {
            values.insert(k, at.get(&(k, "")).copied().unwrap_or_default());
        }
        visit(format, root, &mut |kind, el| {
            let at = el.attr("name").filter(|_| kind == Kind::Joint).and_then(|n| names.joints.get(n));
            let Some(&(k, suffix)) = at else { return };
            let holds = carry::places_of(a, format, k).iter().find(|p| p.suffix == suffix).map_or(&[][..], |p| p.holds);
            for &q in holds {
                let (own, joint) = (value(format, el, q), values.get(&k).and_then(|v: &JointValues| v.get(q)));
                if own.is_some() && (suffix.is_empty() || own == joint) {
                    take_value(format, el, q);
                } else if own.is_none() && joint.is_some() && !suffix.is_empty() {
                    match q {
                        Quantity::Damping => el.set("damping", "0"),
                        Quantity::Friction => el.set("frictionloss", "0"),
                        Quantity::Effort if el.attr("actuatorfrcrange").is_none() => {
                            el.set("actuatorfrclimited", "false")
                        }
                        _ => {}
                    }
                }
            }
        });
        if format == Format::Urdf {
            for block in root.elements_mut().filter(|e| e.tag == "gazebo") {
                let Some(&i) = block.attr("reference").and_then(|n| names.links.get(n)) else { continue };
                let mu = |key: &str| number(block.child(key).and_then(El::text));
                if let (Some(one), Some(two)) = (mu("mu1"), mu("mu2"))
                    && one == two
                {
                    frictions.insert(i, vec![one]);
                    block.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == "mu1" || e.tag == "mu2"));
                }
            }
            root.kids.retain(|n| {
                !matches!(n, Node::El(e) if e.tag == "gazebo" && e.kids.is_empty()
                    && e.attrs.iter().all(|(k, _)| k == "reference"))
            });
        }
        (frictions, values)
    }
}

/// The friction all of a body's collision shapes have.
fn shared_friction(body: &El) -> Option<Vec<f64>> {
    let all: Vec<_> =
        body.elements().filter(|e| is_collision(e)).map(|g| g.attr("friction").and_then(numbers)).collect();
    let first = all.first()?.clone()?;
    let takes = (1..=3).contains(&first.len()) && first.iter().all(|v| *v >= 0.0);
    (takes && all.iter().all(|f| f.as_ref() == Some(&first))).then_some(first)
}

/// The friction all of an SDF link's collision shapes have, the same both ways.
fn sdf_friction(link: &El) -> Option<Vec<f64>> {
    let of = |collision: &El| {
        let ode = collision.child("surface")?.child("friction")?.child("ode")?;
        let mu = |key: &str| number(ode.child(key).and_then(El::text));
        mu("mu").filter(|one| mu("mu2") == Some(*one))
    };
    let all: Vec<Option<f64>> = link.elements().filter(|e| e.tag == "collision").map(of).collect();
    let first = (*all.first()?)?;
    all.iter().all(|f| *f == Some(first)).then(|| vec![first])
}

/// Takes the friction out of each collision shape of an SDF link, with what only held it.
fn take_sdf_friction(link: &mut El) {
    for collision in link.elements_mut().filter(|e| e.tag == "collision") {
        let ode = collision.child_mut("surface").child_mut("friction").child_mut("ode");
        ode.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == "mu" || e.tag == "mu2"));
        let friction = collision.child_mut("surface").child_mut("friction");
        drop_bare(friction, "ode");
        drop_bare(collision.child_mut("surface"), "friction");
        drop_bare(collision, "surface");
    }
}

/// Every link and joint element of the file, by name.
fn entities(format: Format, root: &mut El) -> BTreeMap<(Kind, String), El> {
    let mut out = BTreeMap::new();
    visit(format, root, &mut |kind, el| {
        out.insert((kind, el.attr("name").unwrap_or_default().to_owned()), el.clone());
    });
    out
}

/// The differences named for each link and joint.
fn summary(changed: Vec<(String, Vec<String>)>) -> Option<String> {
    let lines: Vec<String> = changed
        .into_iter()
        .filter(|(_, what)| !what.is_empty())
        .map(|(of, mut what)| {
            what.sort();
            what.dedup();
            format!("{of}: {}", what.join(", "))
        })
        .collect();
    let left = "the model decides these, so they were not read from the file:";
    (!lines.is_empty()).then(|| format!("{left} {}", carry::listed(lines)))
}

/// What the file `text` changes of what is stored for `a`, `path` naming it.
pub(super) fn read(a: &Articulation, format: Format, text: &str, path: &Path) -> Result<Edited, String> {
    let mut bare = a.clone();
    bare.extras.clear();
    for link in &mut bare.links {
        (link.values, link.extras) = Default::default();
    }
    for j in bare.joints.iter_mut().chain(&mut bare.loops) {
        (j.values, j.extras) = Default::default();
    }
    let ours = |a: &Articulation| {
        let mut root = parse(&written(a, format, path), usize::MAX).expect("SolidDraft's own export reads back").root;
        take_ids(format, &mut root);
        drop_held(&mut root, false);
        root
    };
    let mut base = ours(&bare);
    let mut edited = parse(text, base.depth() + DEEPEST).map_err(|e| format!("the file cannot be read: {e}"))?.root;
    drop_held(&mut edited, false);
    let names = Names::of(a, format);
    let mut notes = Vec::new();

    let mut ids = take_ids(format, &mut edited);
    if ids.robot.as_ref().is_some_and(|robot| *robot != a.document) {
        // Another assembly's ids say nothing of this one's parts.
        ids.of.clear();
        notes.push("the file was written from another assembly, so its links and joints were matched by name".into());
    }
    let gone = recall(a, format, &names, &ids, &mut edited);
    if !gone.is_empty() {
        notes.push(format!("no longer in the robot, so not read: {}", carry::listed(gone)));
    }

    let mut mine = ours(a);
    if format == Format::Mjcf {
        // A default class says a value as much as the joint or shape itself does.
        [&mut base, &mut mine, &mut edited].into_iter().for_each(settle);
    }
    let unreadable = keep_unreadable(a, format, &names, &mut edited, &mine);
    if !unreadable.is_empty() {
        notes.push(carry::unreadable(unreadable));
    }
    let was = Told::of(a, format, &names, mine, &base);
    let told = Told::of(a, format, &names, edited, &base);

    // Every robot has a base link, so only its id shows a file that has it to be of this one.
    let ours = |i: usize| i > 0 || ids.of.values().any(|id| *id == a.links[0].id);
    if told.values.is_empty() && !told.frictions.keys().any(|&i| ours(i)) {
        return Err("the file names none of this robot's links or joints".into());
    }
    let held = |kind: Kind, at: usize| match kind {
        Kind::Link => told.links.contains_key(&at),
        Kind::Joint => told.values.contains_key(&at),
    };
    let whole =
        names.links.values().all(|&i| held(Kind::Link, i)) && names.joints.values().all(|&(k, _)| held(Kind::Joint, k));
    let laid = Laid::of(a, &names, format);
    let reading = Reading { a, names: &names, format, laid: &laid, held: &held, whole };
    let key = format.key();
    // `extras` with what the file says in place of what it held of `part`.
    let restate = |extras: &mut Vec<SimExtra>, part: &str, file: bool, el: &El| -> Result<(), String> {
        let (stored, mut rest): (Vec<SimExtra>, Vec<SimExtra>) =
            extras.drain(..).partition(|e| e.format == key && e.part == part);
        rest.extend(reading.restated(part, file, el, &stored)?);
        *extras = rest;
        Ok(())
    };

    let mut removed = Vec::new();
    let mut out = Edited { links: Vec::new(), joints: Vec::new(), file: None, given: [0; 2], notes: Vec::new() };
    for (&i, friction) in &told.frictions {
        let mut record = link_record(a, i);
        let takes = carry::frictions(a, format, i);
        // A URDF has it outside the link, so only a whole one tells that it is gone.
        let silent = friction.is_empty() && format == Format::Urdf && !whole;
        if takes > 0 && !silent && was.frictions.get(&i) != Some(friction) {
            // Frictions past those the format says stay as stored, while it has any.
            let rest: Vec<f64> = record.friction.iter().skip(takes).copied().collect();
            if friction.is_empty() {
                removed.push(format!("friction of {}", a.links[i].name));
            }
            let rest = if friction.is_empty() { Vec::new() } else { rest };
            record.friction = friction.iter().copied().chain(rest).collect();
        }
        if let Some(add) = told.links.get(&i).filter(|add| was.links.get(&i) != Some(add)) {
            restate(&mut record.extras, "", false, add)?;
        }
        out.given[0] += usize::from(!record.friction.is_empty() || record.extras.iter().any(|e| e.format == key));
        if record != link_record(a, i) {
            out.links.push((i, record));
        }
    }
    for (&k, values) in &told.values {
        let mut record = joint_record(a, k);
        let mut next = joint_at(a, k).values;
        for q in Quantity::ALL.into_iter().filter(|&q| carry::holds(a, format, k, q)) {
            let new = values.get(q);
            // MJCF has the speed outside the joint, as URDF has the friction outside the link.
            let silent = new.is_none() && format == Format::Mjcf && q == Quantity::Velocity && !whole;
            if !silent && new != was.values.get(&k).and_then(|v| v.get(q)) {
                if new.is_none() && next.get(q).is_some() {
                    removed.push(format!("{} of {}", q.name(), joint_at(a, k).name));
                }
                next.set(q, new);
            }
        }
        next.put(&mut record);
        for place in carry::places_of(a, format, k) {
            let at = (k, place.suffix);
            let none = El::new("joint");
            let add = told.joints.get(&at).unwrap_or(&none);
            if was.joints.get(&at).unwrap_or(&none) != add {
                restate(&mut record.extras, place.suffix, false, add)?;
            }
        }
        out.given[1] += usize::from(next != JointValues::default() || record.extras.iter().any(|e| e.format == key));
        if record != joint_record(a, k) {
            out.joints.push((k, record));
        }
    }
    if told.file != was.file {
        let mut file = a.extras.clone();
        restate(&mut file, "", true, &told.file)?;
        out.file = Some(file).filter(|f| *f != a.extras);
    }
    if !removed.is_empty() {
        notes.push(format!("the file no longer has these values, so they were removed: {}", carry::listed(removed)));
    }
    notes.extend(summary(told.changed));
    out.notes = notes;
    Ok(out)
}
