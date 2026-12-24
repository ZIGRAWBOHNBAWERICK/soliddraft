//! Simulator values in robot files. Each export is written from the model, then the
//! stored values and additions are laid over it; an edited file is read back as its
//! difference from that same export.
//!
//! What a file says beyond the model is kept whole: an attribute, an element or a section
//! SolidDraft does not write goes back into the next export of that format, where it was.
//! What the model itself decides (names, the tree, frames, axes, limits, mass, shapes) is
//! not read; the report names what an edited file changes of it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use soliddraft_assembly::SimExtra;

use super::values::{JointValues, joint_at, joint_by_id, joint_count, link_by_id};
use super::xml::{Doc, El, Node, parse};
use super::{Articulation, EFFORT, Format, JointMotion, VELOCITY, num};

/// Attributes that say which element one is.
const NAMING: [&str; 7] = ["name", "reference", "joint", "joint1", "joint2", "body1", "body2"];
/// Those, and the ones that tell unnamed shapes apart.
const IDENT: [&str; 9] = ["name", "reference", "joint", "joint1", "joint2", "body1", "body2", "class", "mesh"];
/// Elements the model writes whole.
const MODEL_ELEMENTS: [&str; 8] = ["inertial", "origin", "axis", "geometry", "parent", "child", "mimic", "pose"];
/// Attributes that say what the model says, written or not.
const MODEL_ATTRS: [&str; 19] = [
    "pos",
    "quat",
    "euler",
    "axisangle",
    "xyaxes",
    "zaxis",
    "size",
    "fromto",
    "type",
    "axis",
    "range",
    "limited",
    "mass",
    "density",
    "diaginertia",
    "fullinertia",
    "inertia",
    "xyz",
    "rpy",
];
/// The names SolidDraft gives its own entries of an MJCF file's custom section.
const ID_PREFIX: &str = "soliddraft_";
const VELOCITY_PREFIX: &str = "soliddraft_velocity_";
const URDF_ID: &str = "soliddraft_id";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Link,
    Joint,
}

/// The joints a file of MJCF has for one joint, by the end of their names; the values go
/// on those with `true`.
fn mjcf_joints(motion: JointMotion) -> &'static [(&'static str, bool)] {
    match motion {
        JointMotion::Revolute | JointMotion::Prismatic | JointMotion::Ball => &[("", true)],
        JointMotion::Cylindrical => &[("", true), ("_slide", false)],
        JointMotion::Screw { .. } => &[("", true), ("_advance", false)],
        JointMotion::Planar => &[("", true), ("_y", false), ("_z", false)],
        JointMotion::Universal { .. } => &[("", true), ("_second", true)],
        JointMotion::Fixed | JointMotion::Unnamed { .. } => &[],
    }
}

/// The links and joints a file of one format names.
struct Names {
    links: HashMap<String, usize>,
    joints: HashMap<String, (usize, &'static str)>,
}

impl Names {
    fn of(a: &Articulation, format: Format) -> Names {
        // MJCF's base link is the world body, which has no element of its own.
        let skip = usize::from(format == Format::Mjcf);
        let links = a.links.iter().enumerate().skip(skip).map(|(i, l)| (l.name.clone(), i)).collect();
        let mut joints = HashMap::new();
        for k in 0..joint_count(a) {
            let j = joint_at(a, k);
            if format == Format::Mjcf {
                for &(suffix, _) in mjcf_joints(j.motion) {
                    joints.insert(format!("{}{suffix}", j.name), (k, suffix));
                }
            } else {
                joints.insert(j.name.clone(), (k, ""));
            }
        }
        Names { links, joints }
    }
}

/// Runs `f` on each element of the file that stands for a link or a joint, with the
/// default class its body gives it.
fn visit(format: Format, root: &mut El, f: &mut dyn FnMut(Kind, &mut El, &str)) {
    fn bodies(el: &mut El, class: &str, f: &mut dyn FnMut(Kind, &mut El, &str)) {
        for body in el.elements_mut().filter(|e| e.tag == "body") {
            let class = body.attr("childclass").unwrap_or(class).to_owned();
            f(Kind::Link, body, &class);
            for joint in body.elements_mut().filter(|e| e.tag == "joint") {
                f(Kind::Joint, joint, &class);
            }
            bodies(body, &class, f);
        }
    }
    let parent = match format {
        Format::Mjcf => {
            for world in root.elements_mut().filter(|e| e.tag == "worldbody") {
                bodies(world, "main", f);
            }
            return;
        }
        Format::Sdf => root.child_mut("model"),
        Format::Urdf | Format::Usd => root,
    };
    for el in parent.elements_mut() {
        match el.tag.as_str() {
            "link" => f(Kind::Link, el, "main"),
            "joint" => f(Kind::Joint, el, "main"),
            _ => {}
        }
    }
}

fn number(text: Option<&str>) -> Option<f64> {
    text?.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

fn numbers(text: &str) -> Option<Vec<f64>> {
    text.split_whitespace().map(|t| t.parse::<f64>().ok()).collect()
}

fn take_number(el: &mut El, key: &str) -> Option<f64> {
    let v = number(el.attr(key))?;
    el.take(key);
    Some(v)
}

/// Removes the empty elements called `tag`.
fn drop_bare(el: &mut El, tag: &str) {
    el.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == tag && e.is_bare()));
}

// ----- MJCF defaults -----

/// What each MJCF default class gives each element's attributes.
#[derive(Default)]
struct Defaults(HashMap<String, BTreeMap<(String, String), String>>);

impl Defaults {
    fn of(root: &El) -> Defaults {
        fn walk(el: &El, inherited: &BTreeMap<(String, String), String>, out: &mut Defaults) {
            let mut own = inherited.clone();
            for e in el.elements().filter(|e| e.tag != "default") {
                for (k, v) in &e.attrs {
                    own.insert((e.tag.clone(), k.clone()), v.clone());
                }
            }
            for e in el.elements().filter(|e| e.tag == "default") {
                walk(e, &own, out);
            }
            out.0.insert(el.attr("class").unwrap_or("main").to_owned(), own);
        }
        let mut out = Defaults::default();
        for e in root.elements().filter(|e| e.tag == "default") {
            walk(e, &BTreeMap::new(), &mut out);
        }
        out
    }

    /// The attribute `el` ends up with: its own, or its class's.
    fn attr<'a>(&'a self, el: &'a El, class: &str, key: &str) -> Option<&'a str> {
        el.attr(key).or_else(|| {
            let class = el.attr("class").unwrap_or(class);
            self.0.get(class)?.get(&(el.tag.clone(), key.to_owned())).map(String::as_str)
        })
    }
}

/// The effort of an MJCF force range that is the same both ways.
fn symmetric(range: Option<&str>) -> Option<f64> {
    match numbers(range?)?.as_slice() {
        &[lo, hi] if hi >= 0.0 && lo == -hi => Some(hi),
        _ => None,
    }
}

// ----- Writing -----

/// A reference to a link or joint as stored: `{sd:link:3}`, `{sd:joint:base~3|_slide}`.
fn name_of(a: &Articulation, token: &str) -> Option<String> {
    let (id, suffix) = token.split_once('|').unwrap_or((token, ""));
    if let Some(i) = link_by_id(a, id) {
        return Some(a.links[i].name.clone());
    }
    let k = joint_by_id(a, id)?;
    Some(format!("{}{suffix}", joint_at(a, k).name))
}

fn token(value: &str) -> Option<&str> {
    value.strip_prefix("{sd:")?.strip_suffix('}')
}

/// Puts the current names in place of the references; false when one is gone.
fn resolve(a: &Articulation, el: &mut El) -> bool {
    let attrs = el.attrs.iter_mut().map(|(_, v)| v);
    let texts = el.kids.iter_mut().filter_map(|n| match n {
        Node::Text(t) => Some(t),
        _ => None,
    });
    for value in attrs.chain(texts) {
        if let Some(t) = token(value) {
            match name_of(a, t) {
                Some(name) => *value = name,
                None => return false,
            }
        }
    }
    el.elements_mut().all(|c| resolve(a, c))
}

/// A stored addition with current names, without what names something gone; the flag says
/// whether anything was left out.
fn fragment(a: &Articulation, extra: &SimExtra) -> Option<(El, bool)> {
    let mut el = parse(&extra.xml).ok()?.root;
    let had = el.kids.len();
    el.kids.retain_mut(|n| match n {
        Node::El(c) => resolve(a, c),
        _ => true,
    });
    let lost = el.kids.len() < had;
    Some((el, lost))
}

fn matches_kind(el: &El, like: &El) -> bool {
    el.tag == like.tag && IDENT.iter().all(|k| like.attr(k).is_none_or(|v| el.attr(k) == Some(v)))
}

/// The element without the marks that say where it goes.
fn unmarked(el: &El) -> El {
    let mut el = el.clone();
    el.attrs.retain(|(k, _)| !k.starts_with("sd-"));
    el
}

/// Lays `add` over `into`: attributes it lacks, and elements where they were.
fn merge(into: &mut El, add: &El) {
    for (k, v) in add.attrs.iter().filter(|(k, _)| !k.starts_with("sd-")) {
        if into.attr(k).is_none() {
            into.set(k, v.clone());
        }
    }
    for node in &add.kids {
        let Node::El(c) = node else {
            if !into.kids.contains(node) {
                into.kids.push(node.clone());
            }
            continue;
        };
        if let Some(place) = c.attr("sd-into") {
            // Part of an element the model writes: it cannot stand alone.
            let place = place.parse::<usize>().ok();
            let targets = into.elements_mut().filter(|e| matches_kind(e, c));
            match place {
                Some(i) => targets.skip(i).take(1).for_each(|t| merge(t, c)),
                None => targets.for_each(|t| merge(t, c)),
            }
            continue;
        }
        let named = NAMING.iter().any(|k| c.attr(k).is_some());
        let only = c.attr("sd-one").is_some() && into.elements().filter(|e| e.tag == c.tag).count() == 1;
        let same = into
            .elements_mut()
            .find(|e| e.tag == c.tag && (only || (named && NAMING.iter().all(|k| e.attr(k) == c.attr(k)))));
        match same {
            Some(t) => merge(t, c),
            None => into.push(unmarked(c)),
        }
    }
}

fn set_joint_urdf(joint: &mut El, v: &JointValues) {
    if joint.attr("type") == Some("fixed") {
        return;
    }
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

fn set_joint_mjcf(joint: &mut El, v: &JointValues) {
    if let Some(d) = v.damping {
        joint.set("damping", num(d));
    }
    if let Some(f) = v.friction {
        joint.set("frictionloss", num(f));
    }
    if let Some(e) = v.effort {
        joint.set("actuatorfrcrange", format!("{} {}", num(-e), num(e)));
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

fn set_link(format: Format, link: &mut El, friction: &[f64]) {
    let Some(&sliding) = friction.first() else { return };
    match format {
        Format::Mjcf => {
            let text = super::list(friction);
            for geom in link.elements_mut().filter(|e| e.tag == "geom" && e.attr("class") == Some("collision")) {
                geom.set("friction", text.clone());
            }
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

/// Adds the ids, the stored additions and the stored values to the export `xml`.
pub(super) fn apply(a: &Articulation, format: Format, xml: &str) -> String {
    let mut doc = parse(xml).expect("SolidDraft's own export reads back");
    let names = Names::of(a, format);
    let key = format.key();
    let mut ids = Vec::new();
    let mut velocities = Vec::new();
    visit(format, &mut doc.root, &mut |kind, el, _| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        let (id, extras, suffix, values) = match kind {
            Kind::Link => {
                let Some(&i) = names.links.get(&name) else { return };
                let l = &a.links[i];
                (&l.id, &l.extras, "", None)
            }
            Kind::Joint => {
                let Some(&(k, suffix)) = names.joints.get(&name) else { return };
                let j = joint_at(a, k);
                (&j.id, &j.extras, suffix, Some(j))
            }
        };
        for extra in extras.iter().filter(|e| e.format == key && e.part == suffix) {
            if let Some((add, _)) = fragment(a, extra) {
                merge(el, &add);
            }
        }
        ids.push((kind, name.clone(), id.clone()));
        match (kind, values) {
            (Kind::Link, _) => set_link(format, el, &a.links[names.links[&name]].values.friction),
            (Kind::Joint, Some(j)) => match format {
                Format::Urdf => set_joint_urdf(el, &j.values),
                Format::Sdf => set_joint_sdf(el, &j.values),
                Format::Mjcf => {
                    if mjcf_joints(j.motion).contains(&(suffix, true)) {
                        set_joint_mjcf(el, &j.values);
                        if let Some(v) = j.values.velocity {
                            velocities.push((name, v));
                        }
                    }
                }
                Format::Usd => {}
            },
            (Kind::Joint, None) => {}
        }
    });
    for extra in a.extras.iter().filter(|e| e.format == key) {
        if let Some((add, _)) = fragment(a, extra) {
            merge(&mut doc.root, &add);
        }
    }
    match format {
        Format::Urdf => {
            visit(format, &mut doc.root, &mut |kind, el, _| {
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
            for (kind, name, id) in ids {
                let mut text = El::new("text");
                let what = if kind == Kind::Link { "body" } else { "joint" };
                text.set("name", format!("{ID_PREFIX}{what}_{name}"));
                text.set("data", id);
                custom.push(text);
            }
            // MuJoCo has no speed limit of its own.
            for (name, v) in velocities {
                let mut numeric = El::new("numeric");
                numeric.set("name", format!("{VELOCITY_PREFIX}{name}"));
                numeric.set("data", num(v));
                custom.push(numeric);
            }
            drop_bare(&mut doc.root, "custom");
        }
        Format::Sdf => {
            doc.root.set("xmlns:soliddraft", "https://github.com/BohnBawerick/soliddraft");
            visit(format, &mut doc.root, &mut |kind, el, _| {
                let name = el.attr("name").unwrap_or_default().to_owned();
                if let Some((.., id)) = ids.iter().find(|(k, n, _)| *k == kind && *n == name) {
                    el.child_mut("soliddraft:id").set_text(id.clone());
                }
            });
        }
        Format::Usd => {}
    }
    doc.to_xml()
}

/// What a file of `format` cannot take of the stored additions.
pub(super) fn notes(a: &Articulation, format: Format) -> Vec<String> {
    let key = format.key();
    let extras = a.links.iter().flat_map(|l| &l.extras);
    let joints = a.joints.iter().chain(&a.loops).flat_map(|j| &j.extras);
    let lost = extras
        .chain(joints)
        .chain(&a.extras)
        .filter(|e| e.format == key)
        .any(|e| fragment(a, e).is_some_and(|(_, lost)| lost));
    lost.then(|| {
        "something added to an earlier file names a link or joint that is no longer in the robot; it is kept in the \
         assembly and left out of this file"
            .to_owned()
    })
    .into_iter()
    .collect()
}

// ----- Reading -----

/// What an edited file says of one link or joint.
#[derive(Default)]
pub(super) struct Found {
    pub(super) values: JointValues,
    pub(super) friction: Vec<f64>,
    pub(super) extras: Vec<SimExtra>,
    /// Which values a file of this format has a place for: those it gives back of an
    /// export that had them all. The others stay as stored.
    pub(super) can: JointValues,
    /// How many of a link's frictions it has a place for.
    pub(super) can_friction: usize,
}

/// What an edited file says.
pub(super) struct Edited {
    /// By link index.
    pub(super) links: BTreeMap<usize, Found>,
    /// By joint index, the tree's joints before those that close loops.
    pub(super) joints: BTreeMap<usize, Found>,
    /// What belongs to no link or joint.
    pub(super) file: Vec<SimExtra>,
    pub(super) notes: Vec<String>,
}

/// Whether two values say the same: as text, as numbers, or as files of one name.
fn same(key: &str, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if matches!(key, "filename" | "file") {
        let name = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        return name(a) == name(b);
    }
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => {
            a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= 1e-9 + 1e-6 * a.abs().max(b.abs()))
        }
        _ => false,
    }
}

fn equal(a: &El, b: &El) -> bool {
    a.tag == b.tag
        && a.attrs.len() == b.attrs.len()
        && a.attrs.iter().all(|(k, v)| b.attr(k).is_some_and(|w| same(k, v, w)))
        && match (a.text(), b.text()) {
            (Some(a), Some(b)) => same("", a, b),
            (None, None) => {
                a.elements().count() == b.elements().count() && a.elements().zip(b.elements()).all(|(a, b)| equal(a, b))
            }
            _ => false,
        }
}

fn compatible(edited: &El, base: &El) -> bool {
    edited.tag == base.tag
        && IDENT.iter().all(|k| match (edited.attr(k), base.attr(k)) {
            (e, Some(b)) => e.is_some_and(|e| same(k, e, b)),
            (Some(_), None) => !NAMING.contains(k),
            (None, None) => true,
        })
}

/// What `edited` adds to `base`, and into `changed` what it says differently. `skip`
/// names the elements that are compared on their own.
fn diff(edited: &El, base: &El, skip: &dyn Fn(&El) -> bool, changed: &mut Vec<String>) -> El {
    let mut add = El::new(&edited.tag);
    for (k, v) in &edited.attrs {
        match base.attr(k) {
            None if MODEL_ATTRS.contains(&k.as_str()) => changed.push(format!("{} {k}", edited.tag)),
            None => add.set(k, v.clone()),
            Some(b) if !same(k, v, b) => changed.push(format!("{} {k}", edited.tag)),
            Some(_) => {}
        }
    }
    if let (Some(e), Some(b)) = (edited.text(), base.text())
        && !same("", e, b)
    {
        changed.push(edited.tag.clone());
    }
    let theirs: Vec<&El> = base.elements().filter(|c| !skip(c)).collect();
    let mut used = vec![false; theirs.len()];
    let mut parts: Vec<(usize, El)> = Vec::new();
    for c in edited.elements().filter(|c| !skip(c)) {
        let score = |b: &El| c.attrs.iter().filter(|(k, v)| b.attr(k).is_some_and(|w| same(k, v, w))).count();
        let best = theirs
            .iter()
            .enumerate()
            .filter(|(i, b)| !used[*i] && compatible(c, b))
            .max_by_key(|(i, b)| (score(b), Reverse(*i)));
        let Some((i, b)) = best else {
            let mut new = c.clone();
            strip(&mut new, skip);
            let one = |el: &El| el.elements().filter(|e| e.tag == c.tag).count();
            if one(base) == 0 && one(edited) == 1 {
                new.set("sd-one", "");
            }
            add.push(new);
            continue;
        };
        used[i] = true;
        if MODEL_ELEMENTS.contains(&c.tag.as_str()) {
            if !equal(c, b) {
                changed.push(c.tag.clone());
            }
            continue;
        }
        let part = diff(c, b, skip, changed);
        if !part.is_bare() {
            parts.push((i, part));
        }
    }
    // What every shape of a kind was given belongs to the kind, however many there are
    // next time.
    let kind = |b: &El| (b.tag.clone(), b.attr("class").map(str::to_owned));
    let mut done = vec![false; parts.len()];
    for p in 0..parts.len() {
        if done[p] {
            continue;
        }
        let b = theirs[parts[p].0];
        let unnamed = NAMING.iter().all(|k| b.attr(k).is_none());
        let group: Vec<usize> = (0..theirs.len()).filter(|&i| kind(theirs[i]) == kind(b)).collect();
        let alike: Vec<usize> = (0..parts.len()).filter(|&q| parts[q].1 == parts[p].1).collect();
        if unnamed && group.iter().all(|i| alike.iter().any(|&q| parts[q].0 == *i)) {
            alike.iter().for_each(|&q| done[q] = true);
            let mut part = parts[p].1.clone();
            part.set("sd-into", "*");
            if let Some(class) = b.attr("class") {
                part.set("class", class);
            }
            add.push(part);
        }
    }
    for (p, (i, mut part)) in parts.into_iter().enumerate() {
        if done[p] {
            continue;
        }
        let b = theirs[i];
        let ident = |e: &El| IDENT.map(|k| e.attr(k).map(str::to_owned));
        let place = theirs[..i].iter().filter(|o| o.tag == b.tag && ident(o) == ident(b)).count();
        part.set("sd-into", place.to_string());
        for k in IDENT {
            if let Some(v) = b.attr(k) {
                part.set(k, v);
            }
        }
        add.push(part);
    }
    add
}

/// Removes the links and joints from inside a copied element.
fn strip(el: &mut El, skip: &dyn Fn(&El) -> bool) {
    el.kids.retain(|n| !matches!(n, Node::El(e) if skip(e)));
    el.elements_mut().for_each(|e| strip(e, skip));
}

/// The attributes, and element texts, that name links and joints, rewritten by `to`.
fn references(format: Format, el: &mut El, depth: usize, to: &dyn Fn(Kind, &str) -> Option<String>) {
    let tag = el.tag.clone();
    for (k, v) in &mut el.attrs {
        let kinds: &[Kind] = match k.as_str() {
            "link" | "reference" | "body" | "body1" | "body2" => &[Kind::Link],
            "joint" | "joint1" | "joint2" => &[Kind::Joint],
            "objname" | "target" => &[Kind::Link, Kind::Joint],
            // A transmission or controller names a joint by its own `name`.
            "name" if format == Format::Urdf && depth > 1 && tag == "joint" => &[Kind::Joint],
            "name" if format == Format::Urdf && depth > 1 && tag == "link" => &[Kind::Link],
            _ => &[],
        };
        if let Some(new) = kinds.iter().find_map(|&kind| to(kind, v)) {
            *v = new;
        }
    }
    let named = if tag.contains("joint") {
        Some(Kind::Joint)
    } else if ["link", "body", "frame"].iter().any(|w| tag.contains(w)) {
        Some(Kind::Link)
    } else {
        None
    };
    if let (Some(kind), Some(text)) = (named, el.text())
        && let Some(new) = to(kind, text)
    {
        el.set_text(new);
    }
    el.elements_mut().for_each(|c| references(format, c, depth + 1, to));
}

/// Takes the ids an export carries out of the file, by element kind and name.
fn take_ids(format: Format, root: &mut El) -> HashMap<(Kind, String), String> {
    let mut ids = HashMap::new();
    if format == Format::Mjcf {
        for custom in root.elements_mut().filter(|e| e.tag == "custom") {
            custom.kids.retain(|n| {
                let Node::El(e) = n else { return true };
                let entry = (e.tag == "text").then(|| e.attr("name")?.strip_prefix(ID_PREFIX)).flatten();
                let Some((what, name)) = entry.and_then(|n| n.split_once('_')) else { return true };
                let kind = match what {
                    "body" => Kind::Link,
                    "joint" => Kind::Joint,
                    _ => return true,
                };
                ids.insert((kind, name.to_owned()), e.attr("data").unwrap_or_default().to_owned());
                false
            });
        }
        drop_bare(root, "custom");
    } else {
        visit(format, root, &mut |kind, el, _| {
            if let Some(id) = el.take(URDF_ID) {
                ids.insert((kind, el.attr("name").unwrap_or_default().to_owned()), id);
            }
        });
    }
    ids
}

/// Takes the values out of one file, so what is left is compared as additions.
fn take_values(
    format: Format,
    root: &mut El,
    names: &Names,
    a: &Articulation,
) -> (BTreeMap<usize, Found>, BTreeMap<usize, Found>) {
    let mut links: BTreeMap<usize, Found> = BTreeMap::new();
    let mut joints: BTreeMap<usize, Found> = BTreeMap::new();
    let defaults = if format == Format::Mjcf { Defaults::of(root) } else { Defaults::default() };
    let mut velocities = HashMap::new();
    if format == Format::Mjcf {
        for custom in root.elements_mut().filter(|e| e.tag == "custom") {
            custom.kids.retain(|n| {
                let Node::El(e) = n else { return true };
                let joint = (e.tag == "numeric").then(|| e.attr("name")?.strip_prefix(VELOCITY_PREFIX)).flatten();
                match (joint, number(e.attr("data"))) {
                    (Some(joint), Some(v)) => {
                        velocities.insert(joint.to_owned(), v);
                        false
                    }
                    _ => true,
                }
            });
        }
        drop_bare(root, "custom");
    }
    visit(format, root, &mut |kind, el, class| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        match kind {
            Kind::Link => {
                let Some(&i) = names.links.get(&name) else { return };
                let found = links.entry(i).or_default();
                if format == Format::Mjcf {
                    let collision = |e: &&El| e.tag == "geom" && e.attr("class") == Some("collision");
                    let all: Vec<Option<Vec<f64>>> = el
                        .elements()
                        .filter(collision)
                        .map(|g| numbers(defaults.attr(g, class, "friction")?))
                        .collect();
                    if let Some(Some(first)) = all.first()
                        && (1..=3).contains(&first.len())
                        && first.iter().all(|v| *v >= 0.0)
                        && all.iter().all(|f| f.as_ref() == Some(first))
                    {
                        found.friction = first.clone();
                        for g in el.elements_mut().filter(|e| e.tag == "geom" && e.attr("class") == Some("collision")) {
                            g.take("friction");
                        }
                    }
                }
            }
            Kind::Joint => {
                let Some(&(k, suffix)) = names.joints.get(&name) else { return };
                let found = joints.entry(k).or_default();
                match format {
                    Format::Urdf => {
                        let v = &mut found.values;
                        if let Some(limit) = el.elements_mut().find(|e| e.tag == "limit") {
                            v.effort = take_number(limit, "effort");
                            v.velocity = take_number(limit, "velocity");
                        }
                        if let Some(dynamics) = el.elements_mut().find(|e| e.tag == "dynamics") {
                            v.damping = take_number(dynamics, "damping");
                            v.friction = take_number(dynamics, "friction");
                        }
                        drop_bare(el, "limit");
                        drop_bare(el, "dynamics");
                    }
                    Format::Mjcf if mjcf_joints(joint_at(a, k).motion).contains(&(suffix, true)) => {
                        let damping = number(defaults.attr(el, class, "damping"));
                        let friction = number(defaults.attr(el, class, "frictionloss"));
                        let effort = symmetric(defaults.attr(el, class, "actuatorfrcrange"));
                        // A joint with two turns takes what either says.
                        let v = &mut found.values;
                        v.damping = v.damping.or(damping);
                        v.friction = v.friction.or(friction);
                        v.effort = v.effort.or(effort);
                        v.velocity = v.velocity.or_else(|| velocities.get(&name).copied());
                        if damping.is_some() {
                            el.take("damping");
                        }
                        if friction.is_some() {
                            el.take("frictionloss");
                        }
                        if effort.is_some() {
                            el.take("actuatorfrcrange");
                            el.take("actuatorfrclimited");
                        }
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
                links.entry(i).or_default().friction = vec![one];
                block.kids.retain(|n| !matches!(n, Node::El(e) if e.tag == "mu1" || e.tag == "mu2"));
            }
        }
        root.kids.retain(|n| {
            !matches!(n, Node::El(e) if e.tag == "gazebo" && e.kids.is_empty()
                && e.attrs.iter().all(|(k, _)| k == "reference"))
        });
    }
    (links, joints)
}

/// Every link and joint element of the file, by name.
fn entities(format: Format, root: &mut El) -> HashMap<(Kind, String), El> {
    let mut out = HashMap::new();
    visit(format, root, &mut |kind, el, _| {
        out.insert((kind, el.attr("name").unwrap_or_default().to_owned()), el.clone());
    });
    out
}

/// The differences named for each link and joint, a few at most.
fn summary(changed: Vec<(String, Vec<String>)>) -> Option<String> {
    const MOST: usize = 6;
    let mut lines: Vec<String> = changed
        .into_iter()
        .filter(|(_, what)| !what.is_empty())
        .map(|(of, mut what)| {
            what.sort();
            what.dedup();
            format!("{of}: {}", what.join(", "))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let more = lines.len().saturating_sub(MOST);
    lines.truncate(MOST);
    let and = if more > 0 { format!(" and {more} more") } else { String::new() };
    Some(format!("the model decides these, so they were not read from the file: {}{and}", lines.join("; ")))
}

/// What the file `edited` says beyond `base`, the export of the same model without stored
/// values or additions. `full` is that export with every value set, which shows what the
/// format can say.
pub(super) fn read(a: &Articulation, format: Format, edited: &str, base: &str, full: &str) -> Result<Edited, String> {
    let mut edited = parse(edited).map_err(|e| format!("the file cannot be read: {e}"))?;
    let Doc { root: mut base, .. } = parse(base).expect("SolidDraft's own export reads back");
    let names = Names::of(a, format);
    let mut notes = Vec::new();
    let ids = take_ids(format, &mut edited.root);
    take_ids(format, &mut base);

    // Match each element to the link or joint its id or name says, and call it by the
    // name it has now.
    let mut renamed: HashMap<(Kind, String), String> = HashMap::new();
    let mut gone = Vec::new();
    visit(format, &mut edited.root, &mut |kind, el, _| {
        let Some(name) = el.attr("name").map(str::to_owned) else { return };
        let id = ids.get(&(kind, name.clone()));
        let by_id = id.and_then(|id| match kind {
            Kind::Link => link_by_id(a, id).map(|i| a.links[i].name.clone()),
            Kind::Joint => {
                let j = joint_at(a, joint_by_id(a, id)?);
                let suffix = if format == Format::Mjcf {
                    let ends = mjcf_joints(j.motion).iter().map(|s| s.0);
                    ends.filter(|s| name.ends_with(s)).max_by_key(|s| s.len())?
                } else {
                    ""
                };
                Some(format!("{}{suffix}", j.name))
            }
        });
        match by_id {
            Some(now) if now != name => {
                renamed.insert((kind, name), now);
            }
            Some(_) => {}
            None if id.is_some() => gone.push((kind, name)),
            None => {}
        }
    });
    let known = |kind: Kind, name: &str| match kind {
        Kind::Link => names.links.contains_key(name),
        Kind::Joint => names.joints.contains_key(name),
    };
    // What SolidDraft wrote and the robot no longer has is not an addition.
    for (kind, name) in &gone {
        if !known(*kind, name) {
            notes.push(format!("{name} is no longer in the robot and was not read"));
        }
    }
    remove_gone(format, &mut edited.root, &gone, &known);
    let to = |kind: Kind, name: &str| renamed.get(&(kind, name.to_owned())).cloned();
    references(format, &mut edited.root, 0, &to);
    visit(format, &mut edited.root, &mut |kind, el, _| {
        if let Some(now) = el.attr("name").and_then(|n| to(kind, n)) {
            el.set("name", now);
        }
    });
    if format == Format::Mjcf {
        // The speed limits are named after their joints.
        for custom in edited.root.elements_mut().filter(|e| e.tag == "custom") {
            for e in custom.elements_mut() {
                let joint = e.attr("name").and_then(|n| n.strip_prefix(VELOCITY_PREFIX));
                if let Some(now) = joint.and_then(|n| to(Kind::Joint, n)) {
                    e.set("name", format!("{VELOCITY_PREFIX}{now}"));
                }
            }
        }
    }

    let (mut links, mut joints) = take_values(format, &mut edited.root, &names, a);
    let mut full = parse(full).expect("SolidDraft's own export reads back").root;
    let (can_links, can_joints) = take_values(format, &mut full, &names, a);
    for (k, can) in can_joints {
        joints.entry(k).or_default().can = can.values;
    }
    for (i, can) in can_links {
        links.entry(i).or_default().can_friction = can.friction.len();
    }

    // URDF asks for an effort and a speed wherever it has a limit, so the export fills
    // placeholders in. One that is still there was never given.
    if format == Format::Urdf {
        for (k, found) in &mut joints {
            let had = joint_at(a, *k).values;
            let v = &mut found.values;
            if had.effort.is_none() && v.effort == Some(EFFORT) {
                v.effort = None;
            }
            if had.velocity.is_none() && v.velocity == Some(VELOCITY) {
                v.velocity = None;
            }
        }
    }

    // Names in additions are kept as ids, so they follow a later rename.
    let tokens = |kind: Kind, name: &str| match kind {
        Kind::Link => names.links.get(name).map(|&i| format!("{{sd:{}}}", a.links[i].id)),
        Kind::Joint => names.joints.get(name).map(|&(k, suffix)| {
            let bar = if suffix.is_empty() { "" } else { "|" };
            format!("{{sd:{}{bar}{suffix}}}", joint_at(a, k).id)
        }),
    };
    let skip = |e: &El| {
        let kind = match e.tag.as_str() {
            "link" if format == Format::Urdf => Kind::Link,
            "body" if format == Format::Mjcf => Kind::Link,
            "joint" => Kind::Joint,
            _ => return false,
        };
        e.attr("name").is_some_and(|n| known(kind, n))
    };
    let key = format.key();
    let extra = |mut add: El, part: &str| {
        add.elements_mut().for_each(|c| references(format, c, 2, &tokens));
        SimExtra { format: key.to_owned(), part: part.to_owned(), xml: add.to_xml() }
    };
    let mine = entities(format, &mut edited.root);
    let theirs = entities(format, &mut base);
    let mut changed = Vec::new();
    for ((kind, name), el) in &mine {
        let Some(b) = theirs.get(&(*kind, name.clone())) else { continue };
        let mut what = Vec::new();
        let add = diff(el, b, &skip, &mut what);
        changed.push((name.clone(), what));
        let (found, part) = match kind {
            Kind::Link => (names.links.get(name).map(|&i| links.entry(i).or_default()), ""),
            Kind::Joint => match names.joints.get(name) {
                Some(&(k, suffix)) => (Some(joints.entry(k).or_default()), suffix),
                None => (None, ""),
            },
        };
        if let Some(found) = found
            && !add.is_bare()
        {
            found.extras.push(extra(add, part));
        }
    }
    changed.sort();
    // The rest of the file, with its links and joints set aside.
    let outer = |el: &El| -> El {
        let mut el = el.clone();
        if format == Format::Urdf {
            el.kids.retain(|n| !matches!(n, Node::El(e) if skip(e)));
        }
        el
    };
    let mut what = Vec::new();
    let add = if format == Format::Mjcf {
        diff(&edited.root, &base, &skip, &mut what)
    } else {
        diff(&outer(&edited.root), &outer(&base), &|_| false, &mut what)
    };
    changed.push(("the file".to_owned(), what));
    let file = if add.is_bare() { Vec::new() } else { vec![extra(add, "")] };
    notes.extend(summary(changed));
    Ok(Edited { links, joints, file, notes })
}

/// Removes the elements an export wrote for links and joints that are gone.
fn remove_gone(format: Format, el: &mut El, gone: &[(Kind, String)], known: &dyn Fn(Kind, &str) -> bool) {
    el.kids.retain(|n| {
        let Node::El(e) = n else { return true };
        let kind = match e.tag.as_str() {
            "link" if format == Format::Urdf => Kind::Link,
            "body" if format == Format::Mjcf => Kind::Link,
            "joint" => Kind::Joint,
            _ => return true,
        };
        let name = e.attr("name").unwrap_or_default();
        !gone.iter().any(|(k, n)| *k == kind && n == name && !known(kind, name))
    });
    if format == Format::Mjcf {
        el.elements_mut().for_each(|c| remove_gone(format, c, gone, known));
    }
}
