//! What an edited robot file adds beyond the model: found as the difference from
//! SolidDraft's own export, stored with the links and joints it names as a list, and laid
//! over later exports.
//!
//! Three rules hold for all of it. What the model decides is never stored, whether the file
//! changes it, adds it or gives it through a default. Each added element stays an element
//! of its own. And where a stored addition names something the robot no longer has, the
//! smallest element that does is left out, with whatever cannot stand without it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use soliddraft_assembly::{SimExtra, SimRef};

use super::values::{joint_at, joint_between, joint_count, link_of, parts_of};
use super::xml::{DEEPEST, El, Node, parse};
use super::{Articulation, Format, carry};

/// Attributes that say which element one is.
const NAMING: [&str; 7] = ["name", "reference", "joint", "joint1", "joint2", "body1", "body2"];
/// Those, and the ones that tell unnamed shapes apart.
const IDENT: [&str; 9] = ["name", "reference", "joint", "joint1", "joint2", "body1", "body2", "class", "mesh"];
/// Elements the model writes whole, or leaves out because it has nothing to say there.
const MODEL_ELEMENTS: [&str; 8] = ["inertial", "origin", "axis", "geometry", "parent", "child", "mimic", "pose"];
/// Attributes that say what the model says, written or not.
const MODEL_ATTRS: [&str; 26] = [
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
    "lower",
    "upper",
    "mass",
    "density",
    "diaginertia",
    "fullinertia",
    "inertia",
    "inertiafromgeom",
    "settotalmass",
    "boundmass",
    "boundinertia",
    "balanceinertia",
    "xyz",
    "rpy",
];
/// What the model writes of an SDF file. An axis is not among it: a simulator's own
/// settings go inside one.
const SDF_MODEL_ELEMENTS: [&str; 13] = [
    "inertial",
    "pose",
    "xyz",
    "geometry",
    "parent",
    "child",
    "mimic",
    "lower",
    "upper",
    "screw_thread_pitch",
    "mass",
    "uri",
    "scale",
];
/// The SDF elements there can be several of in one holder. A holder has one of any other.
const SDF_SEVERAL: [&str; 13] = [
    "link",
    "joint",
    "collision",
    "visual",
    "sensor",
    "plugin",
    "frame",
    "gripper",
    "model",
    "include",
    "light",
    "projector",
    "mimic",
];

/// Whether the model decides what a `tag` element of a `format` file says.
fn decides(format: Format, tag: &str) -> bool {
    match format {
        Format::Sdf => SDF_MODEL_ELEMENTS.contains(&tag),
        _ => MODEL_ELEMENTS.contains(&tag),
    }
}

/// Whether `holder` has one `tag` at most, so an added one and the model's are the same: a
/// URDF joint's parts, an MJCF file's sections and most of SDF.
fn single(format: Format, holder: &str, tag: &str) -> bool {
    if format == Format::Sdf {
        return !SDF_SEVERAL.contains(&tag);
    }
    match holder {
        "joint" => matches!(tag, "limit" | "dynamics"),
        "mujoco" => tag != "include",
        _ => false,
    }
}

/// Elements that mean nothing once one of these is gone from them.
const NEEDS: [(&str, &str); 5] =
    [("joint", "parent"), ("joint", "child"), ("transmission", "joint"), ("spatial", "site"), ("spatial", "geom")];
/// The joint values an MJCF default class can give.
const JOINT_VALUES: [&str; 4] = ["damping", "frictionloss", "actuatorfrcrange", "actuatorfrclimited"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Kind {
    Link,
    Joint,
}

/// The links and joints a file of one format names. A joint is its index and the end of
/// the file joint's name.
pub(super) struct Names {
    pub(super) links: HashMap<String, usize>,
    pub(super) joints: HashMap<String, (usize, &'static str)>,
}

impl Names {
    pub(super) fn of(a: &Articulation, format: Format) -> Names {
        // MJCF's base link is the world body, and SDF's the world: no element of its own.
        let skip = usize::from(matches!(format, Format::Mjcf | Format::Sdf));
        let links = a.links.iter().enumerate().skip(skip).map(|(i, l)| (l.name.clone(), i)).collect();
        let named = |k: usize| {
            let places = carry::places_of(a, format, k).iter();
            places.map(move |p| (format!("{}{}", joint_at(a, k).name, p.suffix), (k, p.suffix)))
        };
        Names { links, joints: (0..joint_count(a)).flat_map(named).collect() }
    }

    pub(super) fn knows(&self, kind: Kind, name: &str) -> bool {
        match kind {
            Kind::Link => self.links.contains_key(name),
            Kind::Joint => self.joints.contains_key(name),
        }
    }

    /// Whether `el` is the element of a link or joint of the robot.
    pub(super) fn is_model(&self, format: Format, el: &El) -> bool {
        let kind = match el.tag.as_str() {
            "link" if matches!(format, Format::Urdf | Format::Sdf) => Kind::Link,
            "body" if format == Format::Mjcf => Kind::Link,
            "joint" => Kind::Joint,
            _ => return false,
        };
        el.attr("name").is_some_and(|n| self.knows(kind, n))
    }
}

// ----- Names inside additions -----

/// What a word under `key`, an attribute, a tag or a parameter's name, may name.
fn kinds(key: &str) -> &'static [Kind] {
    let key = key.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| key.contains(w));
    if says(&["joint"]) {
        &[Kind::Joint]
    } else if says(&["link", "body", "frame"]) {
        &[Kind::Link]
    } else if says(&["reference", "objname", "refname", "target", "attached_to", "relative_to"]) {
        &[Kind::Link, Kind::Joint]
    } else {
        &[]
    }
}

/// `text` with each of its words that `to` has another for replaced.
fn words(text: &str, to: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let ends = |c: char| c.is_whitespace() || ",;:[]()'\"".contains(c);
    for piece in text.split_inclusive(ends) {
        let word = piece.trim_end_matches(ends);
        out.push_str(&to(word).unwrap_or_else(|| word.to_owned()));
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// Rewrites by `to` the words of `el` and what it holds that name links and joints. The
/// root element is at depth 0.
pub(super) fn rename(format: Format, el: &mut El, depth: usize, to: &mut dyn FnMut(Kind, &str) -> Option<String>) {
    // A parameter says in its name what its value or text is.
    let param = el.attr("name").unwrap_or_default().to_owned();
    let tag = el.tag.clone();
    // A URDF transmission or controller names a joint by its own `name`.
    let own = format == Format::Urdf && depth > 1 && matches!(tag.as_str(), "joint" | "link");
    let mut by = |key: &str, text: &mut String| {
        let kinds = kinds(key);
        if !kinds.is_empty() {
            *text = words(text, &mut |word| kinds.iter().find_map(|&kind| to(kind, word)));
        }
    };
    for (key, value) in el.attrs.iter_mut().filter(|(k, _)| !k.starts_with("sd-")) {
        match key.as_str() {
            "name" if own => by(&tag, value),
            "name" | "class" | "childclass" => {}
            "value" => by(&param, value),
            _ => by(key, value),
        }
    }
    if let [Node::Text(text)] = el.kids.as_mut_slice() {
        by(if kinds(&tag).is_empty() { &param } else { &tag }, text);
    }
    el.elements_mut().for_each(|c| rename(format, c, depth + 1, to));
}

const TOKEN: &str = "{sd:";

/// `text` with each reference `{sd:n}` that `to` has something for replaced.
fn tokens(text: &str, to: &mut dyn FnMut(usize) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(TOKEN) {
        let inside = &rest[at + TOKEN.len()..];
        let end = inside.find('}').unwrap_or(inside.len());
        out.push_str(&rest[..at]);
        match inside[..end].parse().ok().and_then(&mut *to) {
            Some(new) if end < inside.len() => out.push_str(&new),
            _ => {
                out.push_str(TOKEN);
                rest = inside;
                continue;
            }
        }
        rest = &inside[end + 1..];
    }
    out + rest
}

/// Rewrites every reference in `el` and what it holds.
fn retoken(el: &mut El, to: &mut dyn FnMut(usize) -> Option<String>) {
    el.attrs.iter_mut().for_each(|(_, v)| *v = tokens(v, to));
    for node in &mut el.kids {
        match node {
            Node::El(c) => retoken(c, to),
            Node::Text(t) => *t = tokens(t, to),
            Node::Comment(_) => {}
        }
    }
}

/// The link or joint `named` is now.
enum Now {
    Link(usize),
    Joint(usize),
}

fn now(a: &Articulation, named: &SimRef) -> Option<Now> {
    match named {
        SimRef::Link { parts } => link_of(a, parts).map(Now::Link),
        SimRef::Joint { ends: [x, y], .. } => joint_between(a, link_of(a, x)?, link_of(a, y)?).map(Now::Joint),
        SimRef::Gone => None,
    }
}

/// What the file calls what `named` is; none when the file does not have it.
fn name_of(a: &Articulation, names: &Names, named: &SimRef) -> Option<String> {
    match (now(a, named)?, named) {
        (Now::Joint(k), SimRef::Joint { part, .. }) => {
            Some(format!("{}{part}", joint_at(a, k).name)).filter(|n| names.knows(Kind::Joint, n))
        }
        (Now::Link(i), _) => Some(a.links[i].name.clone()).filter(|n| names.knows(Kind::Link, n)),
        _ => None,
    }
}

// ----- The difference -----

pub(super) fn numbers(text: &str) -> Option<Vec<f64>> {
    text.split_whitespace().map(|t| t.parse::<f64>().ok()).collect()
}

/// Whether two values say the same: as text, as numbers, or as files of one name.
fn same(key: &str, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // SDF names a file in a `uri` element.
    if matches!(key, "filename" | "file" | "uri") {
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
            (Some(text), Some(other)) => same(&a.tag, text, other),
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

fn alike(a: &El, b: &El) -> bool {
    a.tag == b.tag && IDENT.iter().all(|k| a.attr(k) == b.attr(k))
}

/// What `edited` adds to `base`, and into `changed` what it says of what the model
/// decides. `skip` names the elements that are compared on their own.
pub(super) fn diff(
    format: Format,
    edited: &El,
    base: &El,
    skip: &dyn Fn(&El) -> bool,
    changed: &mut Vec<String>,
) -> El {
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
        && !same(&edited.tag, e, b)
    {
        changed.push(edited.tag.clone());
    }
    let ours: Vec<&El> = edited.elements().filter(|c| !skip(c)).collect();
    let theirs: Vec<&El> = base.elements().filter(|c| !skip(c)).collect();
    // An element still as it was is that one, before any other is taken for a changed one.
    let mut used = vec![false; theirs.len()];
    let mut pairs: Vec<Option<usize>> = Vec::with_capacity(ours.len());
    for c in &ours {
        let at = (0..theirs.len()).find(|&i| !used[i] && equal(c, theirs[i]));
        at.into_iter().for_each(|i| used[i] = true);
        pairs.push(at);
    }
    let mut parts: Vec<(usize, El)> = Vec::new();
    for (c, pair) in ours.iter().zip(pairs) {
        if pair.is_some() {
            continue;
        }
        let score = |b: &El| c.attrs.iter().filter(|(k, v)| b.attr(k).is_some_and(|w| same(k, v, w))).count();
        let best = (0..theirs.len())
            .filter(|&i| !used[i] && compatible(c, theirs[i]))
            .max_by_key(|&i| (score(theirs[i]), Reverse(i)));
        let decided = decides(format, &c.tag);
        match best {
            Some(i) => {
                used[i] = true;
                if decided {
                    changed.push(c.tag.clone());
                    continue;
                }
                let part = diff(format, c, theirs[i], skip, changed);
                if !part.is_bare() {
                    parts.push((i, part));
                }
            }
            None if decided => changed.push(c.tag.clone()),
            // An element that only says a word or a number is added whole.
            None if single(format, &edited.tag, &c.tag) && c.text().is_none() => {
                // The model has it too, with nothing in it.
                let part = diff(format, c, &El::new(&c.tag), skip, changed);
                if !part.is_bare() {
                    add.push(part);
                }
            }
            None => {
                let mut new = (*c).clone();
                strip(&mut new, skip);
                add.push(new);
            }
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
        let place = theirs[..i].iter().filter(|o| alike(o, b)).count();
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

/// What each MJCF default class gives each element's attributes.
type Defaults = HashMap<String, BTreeMap<(String, String), String>>;

fn defaults(el: &El, inherited: &BTreeMap<(String, String), String>, out: &mut Defaults) {
    let mut own = inherited.clone();
    for e in el.elements().filter(|e| e.tag != "default") {
        for (k, v) in &e.attrs {
            own.insert((e.tag.clone(), k.clone()), v.clone());
        }
    }
    for e in el.elements().filter(|e| e.tag == "default") {
        defaults(e, &own, out);
    }
    out.entry(el.attr("class").unwrap_or("main").to_owned()).or_default().extend(own);
}

/// Whether a default for `tag`'s `key` is of something the model or a stored value says of
/// each joint and shape.
fn said_by_each(tag: &str, key: &str) -> bool {
    match tag {
        "joint" => MODEL_ATTRS.contains(&key) || JOINT_VALUES.contains(&key),
        "geom" => MODEL_ATTRS.contains(&key) || key == "friction",
        _ => false,
    }
}

/// Moves what an MJCF file's default classes say of joints and shapes onto the joints and
/// shapes themselves, which say the same after it, wherever that is something the model or
/// a stored value says of each: a default is one more way to say it.
pub(super) fn settle(root: &mut El) {
    fn bodies(el: &mut El, class: &str, from: &Defaults) {
        for e in el.elements_mut() {
            if matches!(e.tag.as_str(), "body" | "frame") {
                let class = e.attr("childclass").unwrap_or(class).to_owned();
                bodies(e, &class, from);
                continue;
            }
            let class = e.attr("class").unwrap_or(class).to_owned();
            for ((tag, key), value) in from.get(&class).into_iter().flatten() {
                if *tag != e.tag {
                    continue;
                }
                // Shapes only shown touch nothing.
                let idle = key == "friction" && class == "visual";
                if said_by_each(&e.tag, key) && !idle && e.attr(key).is_none() {
                    e.set(key, value.clone());
                }
            }
        }
    }
    fn clear(el: &mut El) {
        for e in el.elements_mut() {
            if e.tag == "default" {
                clear(e);
            } else {
                let tag = e.tag.clone();
                e.attrs.retain(|(k, _)| !said_by_each(&tag, k));
            }
        }
        el.kids.retain(|n| !matches!(n, Node::El(e) if e.is_bare()));
    }
    let mut from = Defaults::new();
    for e in root.elements().filter(|e| e.tag == "default") {
        defaults(e, &BTreeMap::new(), &mut from);
    }
    for world in root.elements_mut().filter(|e| e.tag == "worldbody") {
        bodies(world, "main", &from);
    }
    root.elements_mut().filter(|e| e.tag == "default").for_each(clear);
}

// ----- Storing -----

/// Whether `el`, under `above` in a stored addition, stands for an element the model has or
/// would have, so it is not an addition itself but holds some.
fn holder(format: Format, above: &str, el: &El) -> bool {
    el.attr("sd-into").is_some() || (single(format, above, &el.tag) && el.text().is_none())
}

/// `el` without what names a link or joint that was deleted, and what stood only by that.
fn alive(format: Format, el: &El, refs: &[SimRef]) -> El {
    let defined = |el: &El| Defined::of(std::iter::once(el), None, format);
    let was = defined(el);
    let mut now = el.clone();
    loop {
        let is = defined(&now);
        let children = |el: &El| -> HashSet<String> { held_links(el.elements()).collect() };
        let (held, holds) = (children(el), children(&now));
        let gone = |e: &El| {
            let mut dead = false;
            let mut own = El { kids: e.text().map(|t| Node::Text(t.to_owned())).into_iter().collect(), ..e.clone() };
            retoken(&mut own, &mut |n| {
                dead |= refs.get(n).is_none_or(|r| *r == SimRef::Gone);
                None
            });
            let loose = e.tag == "link" && e.attr("name").is_some_and(|n| held.contains(n) && !holds.contains(n));
            dead || (is.lacks(e) && !was.lacks(e)) || (format == Format::Urdf && loose)
        };
        let mut lost = Vec::new();
        prune(&mut now, &gone, &|e| in_model(e, &gone), &mut lost);
        if lost.is_empty() {
            return now;
        }
    }
}

/// The robot a file is read into, and which of its links and joints the file holds.
pub(super) struct Reading<'a> {
    pub(super) a: &'a Articulation,
    pub(super) names: &'a Names,
    pub(super) format: Format,
    /// What SolidDraft's own export has now.
    pub(super) laid: &'a Laid,
    pub(super) held: &'a dyn Fn(Kind, usize) -> bool,
    /// Whether the file holds every link and joint.
    pub(super) whole: bool,
}

/// A stored addition whose names are made current; the ones that have none now stay
/// references, to `refs`.
struct Stored<'a> {
    old: &'a [SimRef],
    refs: &'a mut Vec<SimRef>,
}

impl Stored<'_> {
    fn refer(refs: &mut Vec<SimRef>, named: &SimRef) -> String {
        let n = refs.iter().position(|r| r == named).unwrap_or_else(|| {
            refs.push(named.clone());
            refs.len() - 1
        });
        format!("{TOKEN}{n}}}")
    }

    fn current(&mut self, reading: &Reading, el: &El) -> El {
        let mut el = el.clone();
        retoken(&mut el, &mut |n| {
            let named = self.old.get(n)?;
            let name = name_of(reading.a, reading.names, named);
            Some(name.unwrap_or_else(|| Stored::refer(self.refs, named)))
        });
        el
    }
}

impl Reading<'_> {
    /// The addition to store where a file adds `told`, with current names, in place of
    /// `stored`. `file` says it is of the file itself and not of one of its links and joints.
    pub(super) fn restated(
        &self,
        part: &str,
        file: bool,
        told: &El,
        stored: &[SimExtra],
    ) -> Result<Option<SimExtra>, String> {
        let Reading { a, names, format, .. } = *self;
        let mut all = told.clone();
        let mut refs: Vec<SimRef> = Vec::new();
        for old in stored {
            let Ok(doc) = parse(&old.xml, DEEPEST) else { continue };
            let root = alive(format, &doc.root, &old.refs);
            self.restate(&mut all, &root, !file, &mut Stored { old: &old.refs, refs: &mut refs });
        }
        if all.is_bare() {
            return Ok(None);
        }
        if all.depth() > DEEPEST {
            return Err("the file nests too deeply".into());
        }
        let depth = if file { 1 } else { 2 };
        all.elements_mut().for_each(|c| {
            rename(format, c, depth, &mut |kind, word| {
                let named = match kind {
                    Kind::Link => SimRef::Link { parts: parts_of(a, *names.links.get(word)?) },
                    Kind::Joint => {
                        let &(k, suffix) = names.joints.get(word)?;
                        let j = joint_at(a, k);
                        SimRef::Joint { ends: [parts_of(a, j.parent), parts_of(a, j.child)], part: suffix.to_owned() }
                    }
                };
                Some(Stored::refer(&mut refs, &named))
            });
        });
        // Only what it still names, in the order it names it.
        let mut used = Vec::new();
        retoken(&mut all, &mut |n| Some(Stored::refer(&mut used, refs.get(n)?)));
        Ok(Some(SimExtra { format: format.key().to_owned(), part: part.to_owned(), xml: all.to_xml(), refs: used }))
    }

    /// Whether the file would show `el` if it were still there: when it holds all that `el`
    /// names, or the whole robot where it names nothing.
    fn tells(&self, el: &El, old: &[SimRef]) -> bool {
        let mut named = false;
        let mut held = true;
        retoken(&mut el.clone(), &mut |n| {
            named = true;
            held &= match now(self.a, old.get(n)?) {
                Some(Now::Link(i)) => (self.held)(Kind::Link, i),
                Some(Now::Joint(k)) => (self.held)(Kind::Joint, k),
                None => false,
            };
            None
        });
        if named { held } else { self.whole }
    }

    /// Brings into `told`, what the file says, what `stored` has and the file could not say.
    /// An element the export would have shown and the file has as it was is the stored one;
    /// one it has changed is the file's, with what the export left out of it; one it lacks
    /// was taken out, where the file `tells`. What the export left out altogether stays.
    fn restate(&self, told: &mut El, stored: &El, tells: bool, env: &mut Stored) {
        if !tells && !self.whole {
            for (k, v) in &stored.attrs {
                if told.attr(k).is_none() {
                    told.set(k, v.clone());
                }
            }
        }
        let mut used = vec![false; told.kids.len()];
        let current: Vec<El> = stored.elements().map(|c| env.current(self, c)).collect();
        let shown: Vec<Option<El>> = current.iter().map(|c| self.laid.shown(c)).collect();
        for (n, c) in stored.elements().enumerate() {
            let whole = current[n].clone();
            let find = |told: &El, used: &[bool], is: &dyn Fn(&El) -> bool| {
                (0..used.len()).find(|&i| !used[i] && matches!(&told.kids[i], Node::El(e) if is(e)))
            };
            if holder(self.format, &stored.tag, c) {
                let like = |e: &El| alike(e, &whole) && e.attr("sd-into") == whole.attr("sd-into");
                match find(told, &used, &like) {
                    Some(i) => {
                        used[i] = true;
                        if let Node::El(e) = &mut told.kids[i] {
                            self.restate(e, c, tells, env);
                        }
                    }
                    None => {
                        let mut e = El::new(&c.tag);
                        self.restate(&mut e, c, tells, env);
                        let says = |k: &str| !k.starts_with("sd-") && !IDENT.contains(&k);
                        if !e.kids.is_empty() || e.attrs.iter().any(|(k, _)| says(k)) {
                            for (k, v) in whole.attrs.iter().filter(|(k, _)| !says(k)) {
                                e.set(k, v.clone());
                            }
                            told.push(e);
                        }
                    }
                }
                continue;
            }
            let Some(was) = &shown[n] else {
                told.push(whole);
                continue;
            };
            if let Some(i) = find(told, &used, &|e| equal(e, was)) {
                used[i] = true;
                told.kids[i] = Node::El(whole);
                continue;
            }
            // Changed, unless it is another one as it was.
            let changed = |e: &El| alike(e, was) && !shown.iter().flatten().any(|other| equal(e, other));
            match find(told, &used, &changed) {
                Some(i) => {
                    used[i] = true;
                    if let Node::El(e) = &mut told.kids[i] {
                        self.restate(e, c, true, env);
                    }
                }
                None if tells || self.tells(c, env.old) => {}
                None => told.push(whole),
            }
        }
    }
}

// ----- Writing -----

/// What an addition is of.
#[derive(Clone, Debug, PartialEq)]
enum Owner {
    Link(usize),
    Joint(usize, String),
    File,
}

/// The stored additions of one format with current names.
pub(super) struct Laid {
    of: Vec<(Owner, El)>,
    defined: Defined,
    /// What names something the file does not have, so it is not among them.
    pub(super) left_out: Vec<String>,
}

impl Laid {
    pub(super) fn of(a: &Articulation, names: &Names, format: Format) -> Laid {
        let defined = Defined::of(std::iter::empty(), Some(names), format);
        let mut laid = Laid { of: Vec::new(), defined, left_out: Vec::new() };
        let mut take = |owner: &dyn Fn(&SimExtra) -> Option<Owner>, name: &str, extras: &[SimExtra]| {
            for extra in extras.iter().filter(|e| e.format == format.key()) {
                let Ok(mut doc) = parse(&extra.xml, DEEPEST) else { continue };
                let Some(owner) = owner(extra) else {
                    laid.left_out.push(format!("what was added to {name}{}", extra.part));
                    continue;
                };
                retoken(&mut doc.root, &mut |n| name_of(a, names, extra.refs.get(n)?));
                laid.of.push((owner, doc.root));
            }
        };
        for (i, l) in a.links.iter().enumerate() {
            take(&|_| names.knows(Kind::Link, &l.name).then_some(Owner::Link(i)), &l.name, &l.extras);
        }
        for k in 0..joint_count(a) {
            let j = joint_at(a, k);
            let there = |e: &SimExtra| names.knows(Kind::Joint, &format!("{}{}", j.name, e.part));
            take(&|e| there(e).then(|| Owner::Joint(k, e.part.clone())), &j.name, &j.extras);
        }
        take(&|_| Some(Owner::File), "the file", &a.extras);
        laid.stand(names, format);
        laid
    }

    pub(super) fn link(&self, i: usize) -> impl Iterator<Item = &El> {
        self.of.iter().filter(move |(o, _)| *o == Owner::Link(i)).map(|(_, el)| el)
    }

    pub(super) fn joint(&self, k: usize, part: &str) -> impl Iterator<Item = &El> {
        self.of.iter().filter(move |(o, _)| matches!(o, Owner::Joint(j, p) if *j == k && p == part)).map(|(_, el)| el)
    }

    pub(super) fn file(&self) -> impl Iterator<Item = &El> {
        self.of.iter().filter(|(o, _)| *o == Owner::File).map(|(_, el)| el)
    }

    /// Takes out what names something that is gone, until nothing does.
    fn stand(&mut self, names: &Names, format: Format) {
        loop {
            self.defined = Defined::of(self.of.iter().map(|(_, el)| el), Some(names), format);
            let before = self.left_out.len();
            for (_, el) in &mut self.of {
                let gone = |el: &El| unresolved(el) || self.defined.lacks(el);
                prune(el, &gone, &|e| in_model(e, &gone), &mut self.left_out);
            }
            if format == Format::Urdf {
                self.drop_loose_links();
            }
            if self.left_out.len() == before {
                return;
            }
        }
    }

    /// A URDF is one tree, so an added link no added joint holds to it cannot stay.
    fn drop_loose_links(&mut self) {
        let held: HashSet<String> = held_links(self.file().flat_map(El::elements)).collect();
        for (_, el) in self.of.iter_mut().filter(|(o, _)| *o == Owner::File) {
            el.kids.retain(|n| {
                let Node::El(e) = n else { return true };
                let stays = e.tag != "link" || e.attr("name").is_some_and(|n| held.contains(n));
                if !stays {
                    self.left_out.push(described(e));
                }
                stays
            });
        }
    }

    /// The stored addition `el` as the export has it, none where it is left out.
    fn shown(&self, el: &El) -> Option<El> {
        let gone = |el: &El| unresolved(el) || self.defined.lacks(el);
        let loose =
            self.defined.format == Format::Urdf && el.tag == "link" && !self.defined.has("link", el.attr("name")?);
        let mut el = el.clone();
        let out = loose || gone(&el) || prune(&mut el, &gone, &|e| in_model(e, &gone), &mut Vec::new());
        (!out).then_some(el)
    }
}

/// The links the joints among `els` hold.
fn held_links<'a>(els: impl Iterator<Item = &'a El>) -> impl Iterator<Item = String> {
    els.filter(|e| e.tag == "joint").filter_map(|j| Some(j.child("child")?.attr("link")?.to_owned()))
}

/// Whether `el` itself names something by a reference that has no name now.
fn unresolved(el: &El) -> bool {
    el.attrs.iter().any(|(_, v)| v.contains(TOKEN)) || el.text().is_some_and(|t| t.contains(TOKEN))
}

/// The things additions can name in a file: the robot's links and joints, and what the
/// additions define themselves.
struct Defined {
    format: Format,
    names: HashSet<(&'static str, String)>,
    /// Some addition makes elements of its own when the file is read, with names it alone
    /// knows.
    open: bool,
}

impl Defined {
    /// What `els` define, and the robot of `names`.
    fn of<'a>(els: impl Iterator<Item = &'a El>, names: Option<&Names>, format: Format) -> Defined {
        fn walk(el: &El, holder: &str, out: &mut Defined) {
            out.open |= matches!(el.tag.as_str(), "include" | "attach" | "replicate" | "composite" | "flexcomp");
            let what = match (holder, el.tag.as_str()) {
                ("tendon", _) => "tendon",
                ("actuator", _) => "actuator",
                (_, "body" | "link") => "link",
                (_, "joint" | "freejoint") => "joint",
                (_, "site") => "site",
                (_, "geom") => "geom",
                _ => "",
            };
            if let Some(name) = el.attr("name") {
                out.names.insert((what, name.to_owned()));
            }
            el.elements().for_each(|c| walk(c, &el.tag, out));
        }
        let mut out = Defined { format, names: HashSet::new(), open: false };
        out.names.insert(("link", "world".to_owned()));
        if let Some(names) = names {
            out.names.extend(names.links.keys().map(|n| ("link", n.clone())));
            out.names.extend(names.joints.keys().map(|n| ("joint", n.clone())));
        }
        els.for_each(|el| walk(el, "", &mut out));
        out
    }

    fn has(&self, kind: &'static str, name: &str) -> bool {
        self.names.contains(&(kind, name.to_owned()))
    }

    /// Whether `el` itself names something the file does not define.
    fn lacks(&self, el: &El) -> bool {
        let typed = |key: &str| match el.attr(key).unwrap_or_default() {
            "body" | "xbody" => "link",
            "joint" => "joint",
            "geom" => "geom",
            "site" => "site",
            "tendon" => "tendon",
            "actuator" => "actuator",
            _ => "",
        };
        let kind = |key: &str| match (self.format, key) {
            (Format::Mjcf, "body" | "body1" | "body2" | "target") => "link",
            (Format::Mjcf, "joint" | "joint1" | "joint2" | "jointinparent") => "joint",
            (Format::Mjcf, "site" | "site1" | "site2" | "sidesite" | "refsite" | "cranksite" | "slidersite") => "site",
            (Format::Mjcf, "geom" | "geom1" | "geom2") => "geom",
            (Format::Mjcf, "tendon" | "tendon1" | "tendon2") => "tendon",
            (Format::Mjcf, "actuator") => "actuator",
            (Format::Mjcf, "objname") => typed("objtype"),
            (Format::Mjcf, "refname") => typed("reftype"),
            (Format::Urdf, "link") => "link",
            _ => "",
        };
        !self.open
            && el.attrs.iter().any(|(key, value)| {
                let kind = kind(key);
                !kind.is_empty() && value.split_whitespace().any(|name| !self.has(kind, name))
            })
    }
}

/// An element in words: its tag and name.
fn described(el: &El) -> String {
    let name = ["name", "reference"].iter().find_map(|k| el.attr(k)).filter(|n| !n.contains(TOKEN));
    name.map_or_else(|| el.tag.clone(), |n| format!("{} {n}", el.tag))
}

/// Whether `el` stands for an element the model writes, and what says which one is not gone.
fn in_model(el: &El, gone: &dyn Fn(&El) -> bool) -> bool {
    let attrs = el.attrs.iter().filter(|(k, _)| IDENT.contains(&k.as_str())).cloned().collect();
    el.attr("sd-into").is_some() && !gone(&El { tag: el.tag.clone(), attrs, kids: Vec::new() })
}

/// Takes out of `el` each smallest element that is `gone`, and those that cannot stand
/// without it. One that `stays` is the model's and loses only what it said. True when `el`
/// itself cannot stand.
pub(super) fn prune(
    el: &mut El,
    gone: &dyn Fn(&El) -> bool,
    stays: &dyn Fn(&El) -> bool,
    out: &mut Vec<String>,
) -> bool {
    let (of, tag) = (described(el), el.tag.clone());
    let mut lost = false;
    let mut needed = false;
    el.kids.retain_mut(|n| {
        let Node::El(c) = n else { return true };
        if stays(c) {
            if gone(c) {
                let (own, tag) = (described(c), c.tag.clone());
                c.attrs.retain(|a| {
                    let kept = !gone(&El { tag: tag.clone(), attrs: vec![a.clone()], kids: Vec::new() });
                    if !kept {
                        out.push(format!("{} of {own}", a.0));
                    }
                    kept
                });
            }
            prune(c, gone, stays, out);
            return true;
        }
        if !gone(c) && !prune(c, gone, stays, out) {
            return true;
        }
        out.push(format!("{} of {of}", described(c)));
        lost = true;
        needed |= NEEDS.contains(&(tag.as_str(), c.tag.as_str()));
        false
    });
    lost && (needed || el.elements().next().is_none())
}

/// The element without the marks that say where it goes.
fn unmarked(el: &El) -> El {
    let mut el = el.clone();
    el.attrs.retain(|(k, _)| !k.starts_with("sd-"));
    el
}

/// Lays `add` over `into`: attributes it lacks, and elements where they were. An element
/// of the model takes at most one added element, the one that is the same thing.
pub(super) fn merge(format: Format, into: &mut El, add: &El) {
    for (k, v) in add.attrs.iter().filter(|(k, _)| !k.starts_with("sd-")) {
        if into.attr(k).is_none() {
            into.set(k, v.clone());
        }
    }
    let mut used = vec![false; into.kids.len()];
    let model = into.kids.len();
    for node in &add.kids {
        let Node::El(c) = node else {
            // What the export says in a word or a number stands.
            let said = into.kids.iter().any(|n| matches!(n, Node::Text(_)));
            if !said {
                into.kids.push(node.clone());
            }
            continue;
        };
        if let Some(place) = c.attr("sd-into") {
            // Part of an element the model writes: it cannot stand alone.
            let place = place.parse::<usize>().ok();
            let like =
                |e: &&mut El| e.tag == c.tag && IDENT.iter().all(|k| c.attr(k).is_none_or(|v| e.attr(k) == Some(v)));
            let targets = into.kids[..model].iter_mut().filter_map(|n| match n {
                Node::El(e) => Some(e),
                _ => None,
            });
            let targets = targets.filter(like);
            match place {
                Some(i) => targets.skip(i).take(1).for_each(|t| merge(format, t, c)),
                None => targets.for_each(|t| merge(format, t, c)),
            }
            continue;
        }
        let named = |e: &El| c.attr("name").is_some() && e.attr("name") == c.attr("name");
        let one = single(format, &into.tag, &c.tag);
        let same = (0..model).find(|&i| match &into.kids[i] {
            Node::El(e) => !used[i] && e.tag == c.tag && (named(e) || (one && alike(e, c)) || equal(e, c)),
            _ => false,
        });
        match same {
            Some(i) => {
                used[i] = true;
                if let Node::El(e) = &mut into.kids[i] {
                    merge(format, e, c);
                }
            }
            None => into.push(unmarked(c)),
        }
    }
}
