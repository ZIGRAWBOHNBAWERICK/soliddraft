//! An open assembly as one binary glTF 2.0 file (`.glb`) that carries what its timeline does,
//! for Blender and any other glTF player.
//!
//! - **Tree.** One node for the assembly, which turns SolidDraft's Z up into glTF's Y up, one
//!   for each sub-assembly and one for each part that is shown, named as the assembly tree
//!   names them. Blender finds things by name, so parts in sub-assemblies that are named alike
//!   each take their sub-assembly's name in front.
//! - **Meshes and colours.** The parts' display meshes in metres, with the colours the window
//!   shows: the colour the assembly gives an occurrence, else each face's own. The points and
//!   triangles of a definition are written once, whatever places it and however it is coloured.
//! - **Motion.** One animation. Every place and the camera's come from
//!   [`AssemblyDocument::place_at`], the one answer to where things are at a time: 30 times a
//!   second, at every time a track has a key, and between those where a counted joint turns
//!   more than a quarter or a straight line from one to the next would miss by more than
//!   [`BETWEEN_MM`], as the samples themselves show. Each time is asked for once. A key that the
//!   ones kept around it reproduce within [`STILL_MM`] is left out, and a part that never leaves
//!   its first place by more than that has no keys at all.
//! - **Camera.** A perspective camera where the timeline's camera track has the viewer.
//!
//! Sub-assembly nodes stay where the assembly has them; each part's own keys carry its motion.

use std::collections::{HashMap, HashSet, VecDeque};
use std::f64::consts::FRAC_PI_2;

use glam::{DMat3, DQuat, DVec3, DVec4};
use serde_json::{Value, json};
use soliddraft_assembly::mates::MateId;
use soliddraft_assembly::store::DefinitionIndex;
use soliddraft_assembly::timeline::FRAMES_PER_SECOND;
use soliddraft_assembly::{AssemblyDocument, OccurrencePath, PlacedOccurrence, Placement, SharedMesh, Timeline};

use crate::shown::linear;

/// A key is left out when those kept around it reproduce it within this far, in millimetres,
/// for every point of the part.
pub const STILL_MM: f64 = 0.0005;
/// Between two keys, no point of a part is further than this from where the timeline has it,
/// in millimetres, as far as the samples around show how it moves.
pub const BETWEEN_MM: f64 = 0.05;
/// The viewer's vertical field of view, in degrees.
pub const FIELD_OF_VIEW: f64 = 38.0;

/// Samples closer than this are not split.
const CLOSEST: f64 = 0.002;
/// The most samples held back while looking for the next key to keep.
const WINDOW: usize = 64;
/// The longest name Blender keeps, in bytes.
const NAME: usize = 63;
/// What the viewer draws a face in that has no colour: sRGB, metallic and roughness.
const PLAIN: ([u8; 3], f64, f64) = ([199, 204, 212], 0.0, 0.45);
/// Millimetres in a metre.
const METRE: f64 = 1000.0;

/// The file and what it holds.
#[derive(Clone, Debug)]
pub struct Glb {
    /// The `.glb` file.
    pub bytes: Vec<u8>,
    /// The parts written, by their names in the file.
    pub parts: Vec<String>,
    /// How many seconds the animation runs; 0 when nothing moves.
    pub length: f64,
    /// The camera's name in the file, when the timeline has a camera.
    pub camera: Option<String>,
    /// How many times the timeline was asked where everything is, once for each time taken.
    pub samples: usize,
    /// What the assembly has that the file does not, in words.
    pub notes: Vec<String>,
}

/// Writes the open assembly and its timeline. Refused where the mates let the motion go no
/// further, with the time it stops.
pub fn glb(doc: &mut AssemblyDocument) -> Result<Glb, String> {
    let mut export = Export::new(doc)?;
    while export.step(doc)? {}
    export.finish()
}

/// A file being made a step at a time, so that whoever makes it can show how far it is, stop
/// it, or share a thread with a window.
pub struct Export {
    tree: Tree,
    file: File,
    nodes: Vec<Value>,
    tracks: Vec<Track>,
    sampler: Sampler,
    name: String,
    notes: Vec<String>,
}

impl Export {
    /// Reads what is shown of the open assembly and its timeline. Every later step has to be
    /// given the same document, unchanged.
    pub fn new(doc: &mut AssemblyDocument) -> Result<Export, String> {
        doc.finish_loading();
        let timeline = doc.timeline().clone();
        let mut notes = Vec::new();
        let name = doc.assembly().name.clone();
        let tree = Tree::of(&name, &doc.placed_occurrences(), !timeline.camera.is_empty(), &mut notes);
        if tree.parts.is_empty() {
            return Err("the assembly has no part that is shown".into());
        }
        let mut file = File::default();
        let mut nodes = tree.nodes(&mut file);
        let tracks = tree.tracks(&timeline, &mut nodes);
        let sampler = Sampler::new(&timeline);
        Ok(Export { tree, file, nodes, tracks, sampler, name, notes })
    }

    /// Asks the timeline for one more time and takes in what that settles. False when every
    /// time has been taken and nothing more was asked.
    pub fn step(&mut self, doc: &mut AssemblyDocument) -> Result<bool, String> {
        self.sampler.step(doc, &self.tree, &mut self.tracks)
    }

    /// How much of the timeline is taken, from 0 to 1.
    pub fn done(&self) -> f64 {
        match &self.sampler.before {
            Some(before) if self.sampler.length > 0.0 => (before.time / self.sampler.length).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The file, once [`Self::step`] has answered false.
    pub fn finish(mut self) -> Result<Glb, String> {
        let length = self.file.animate(&mut self.nodes, self.tracks, self.sampler.length);
        let tree = self.tree;
        let parts = tree.parts.iter().map(|p| tree.names[p.node].clone()).collect();
        let camera = tree.camera.map(|c| tree.names[c].clone());
        let bytes = self.file.finish(self.name, self.nodes)?;
        Ok(Glb { bytes, parts, length, camera, samples: self.sampler.samples, notes: self.notes })
    }
}

/// A part that is shown.
struct Part {
    node: usize,
    occurrence: PlacedOccurrence,
    mesh: SharedMesh,
}

/// The file's nodes: the assembly's own first, then sub-assemblies and parts, parents before
/// their children, then the camera.
struct Tree {
    names: Vec<String>,
    /// Each node's parent; the first is its own.
    parents: Vec<usize>,
    /// Where each node is in the assembly's frame as the assembly has it.
    rest: Vec<Placement>,
    parts: Vec<Part>,
    camera: Option<usize>,
}

impl Tree {
    fn of(name: &str, occurrences: &[PlacedOccurrence], camera: bool, notes: &mut Vec<String>) -> Tree {
        let by_path: HashMap<&OccurrencePath, &PlacedOccurrence> = occurrences.iter().map(|o| (&o.path, o)).collect();
        // How many shown parts and sub-assemblies go by each name.
        let mut shown: HashSet<OccurrencePath> = HashSet::new();
        for o in occurrences.iter().filter(|o| o.is_active_leaf() && !o.is_hidden() && o.mesh.is_some()) {
            let mut at = Some(o.path.clone());
            while let Some(path) = at.filter(|p| !p.is_root() && shown.insert(p.clone())) {
                at = path.parent();
            }
        }
        let mut alike: HashMap<&str, usize> = HashMap::new();
        for o in occurrences.iter().filter(|o| shown.contains(&o.path)) {
            *alike.entry(o.label.as_str()).or_default() += 1;
        }
        let mut taken = HashSet::new();
        let root = unique(&mut taken, &[name, "Assembly"]);
        let camera_name = camera.then(|| unique(&mut taken, &["Camera"]));
        let mut tree = Tree {
            names: vec![root],
            parents: vec![0],
            rest: vec![Placement::IDENTITY],
            parts: Vec::new(),
            camera: None,
        };
        let mut groups: HashMap<OccurrencePath, usize> = HashMap::from([(OccurrencePath::root(), 0)]);
        let mut hidden = 0;
        for o in occurrences.iter().filter(|o| o.is_active_leaf()) {
            if o.is_hidden() {
                hidden += 1;
                continue;
            }
            let Some(mesh) = o.mesh.as_ref() else {
                notes.push(format!("{} has no display mesh loaded and is left out", o.label));
                continue;
            };
            // The sub-assemblies that hold it and have no node yet, outermost first.
            let mut above = Vec::new();
            let mut at = o.path.parent();
            while let Some(path) = at.filter(|p| !groups.contains_key(p)) {
                at = path.parent();
                above.push(path);
            }
            for path in above.into_iter().rev() {
                let Some(group) = by_path.get(&path) else { continue };
                let node = tree.add(&mut taken, group, &groups, &alike);
                groups.insert(path, node);
            }
            let node = tree.add(&mut taken, o, &groups, &alike);
            tree.parts.push(Part { node, occurrence: o.clone(), mesh: mesh.clone() });
        }
        if hidden > 0 {
            notes.push(format!("{hidden} hidden part{} left out", if hidden == 1 { " is" } else { "s are" }));
        }
        if let Some(name) = camera_name {
            tree.camera = Some(tree.names.len());
            tree.names.push(name);
            tree.parents.push(0);
            tree.rest.push(Placement::IDENTITY);
        }
        tree
    }

    fn add(
        &mut self,
        taken: &mut HashSet<String>,
        o: &PlacedOccurrence,
        groups: &HashMap<OccurrencePath, usize>,
        alike: &HashMap<&str, usize>,
    ) -> usize {
        let parent = o.path.parent().and_then(|p| groups.get(&p).copied()).unwrap_or(0);
        let inside = format!("{}/{}", self.names[parent], o.label);
        let apart = parent != 0 && alike.get(o.label.as_str()).is_some_and(|&n| n > 1);
        let candidates: [&str; 2] = if apart { [&inside, &o.label] } else { [&o.label, &inside] };
        self.names.push(unique(taken, &candidates));
        self.parents.push(parent);
        self.rest.push(o.placement);
        self.names.len() - 1
    }

    /// Where node `i` is under its parent when it is at `world` in the assembly's frame.
    fn local(&self, i: usize, world: &Placement) -> Placement {
        match self.parents[i] {
            0 => *world,
            parent => self.rest[parent].inverse().compose(world),
        }
    }

    /// The nodes, with their meshes, names and places at rest.
    fn nodes(&self, file: &mut File) -> Vec<Value> {
        let mut nodes: Vec<Value> = self.names.iter().map(|name| json!({ "name": name })).collect();
        for (i, node) in nodes.iter_mut().enumerate().skip(1) {
            if Some(i) != self.camera {
                place(node, &self.local(i, &self.rest[i]));
            }
        }
        // Z up to Y up: a quarter turn back about X.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        nodes[0]["rotation"] = json!([-half, 0.0, 0.0, half]);
        for i in 1..nodes.len() {
            let parent = &mut nodes[self.parents[i]];
            match parent["children"].as_array_mut() {
                Some(children) => children.push(json!(i)),
                None => parent["children"] = json!([i]),
            }
        }
        for part in &self.parts {
            if let Some(mesh) = file.mesh(&part.occurrence, &part.mesh) {
                nodes[part.node]["mesh"] = json!(mesh);
            }
        }
        if let Some(camera) = self.camera {
            nodes[camera]["camera"] = json!(0);
        }
        nodes
    }

    /// One track for each part and one for the camera, in that order.
    fn tracks(&self, timeline: &Timeline, nodes: &mut [Value]) -> Vec<Track> {
        let reach = |mesh: &SharedMesh| {
            let far = mesh.positions.iter().map(|p| glam::Vec3::from_array(*p).length_squared());
            f64::from(far.fold(0.0_f32, f32::max).sqrt())
        };
        let mut tracks: Vec<Track> = self.parts.iter().map(|p| Track::new(p.node, reach(&p.mesh))).collect();
        if let Some(camera) = self.camera {
            // A turn of the camera counts as far as what it looks at.
            let far = timeline.camera.iter().map(|k| k.distance).fold(0.0, f64::max);
            tracks.push(Track::new(camera, far));
            if let Some(key) = timeline.camera_at(0.0) {
                place(&mut nodes[camera], &looking(&key));
            }
        }
        tracks
    }
}

/// The first of `candidates`, cut to what Blender keeps, that `taken` does not have, else the
/// first with a number after it.
fn unique(taken: &mut HashSet<String>, candidates: &[&str]) -> String {
    let cut = |name: &str, room: usize| {
        let mut end = name.len().min(room);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name[..end].to_owned()
    };
    for name in candidates {
        let name = cut(name, NAME);
        if !name.is_empty() && taken.insert(name.clone()) {
            return name;
        }
    }
    let first = candidates.first().copied().unwrap_or_default();
    (2..)
        .find_map(|n: usize| {
            let number = format!(" {n}");
            let name = cut(first, NAME - number.len()) + &number;
            taken.insert(name.clone()).then_some(name)
        })
        .expect("a number not taken")
}

/// The camera where `key` has the viewer: glTF's camera looks along its -Z with +Y up.
fn looking(key: &soliddraft_assembly::CameraKey) -> Placement {
    let ((sy, cy), (sp, cp)) = (key.yaw.to_radians().sin_cos(), key.pitch.to_radians().sin_cos());
    let right = DVec3::new(-sy, cy, 0.0);
    let up = DVec3::new(-sp * cy, -sp * sy, cp);
    let back = DVec3::new(cp * cy, cp * sy, sp);
    Placement { rotation: DQuat::from_mat3(&DMat3::from_cols(right, up, back)).normalize(), translation: key.eye() }
}

fn place(node: &mut Value, at: &Placement) {
    node["translation"] = json!((at.translation / METRE).to_array());
    node["rotation"] = json!(at.rotation.normalize().to_array());
}

/// Where everything that has a track is at one time, in the order of the tracks.
struct Sample {
    time: f64,
    places: Vec<Placement>,
    /// How far the counted joints have turned.
    turns: Vec<(MateId, [f64; 2])>,
}

/// The times of a timeline as they are taken: each is asked for once and each asked for is
/// kept. Thirty a second and every time a track turns a corner, and halfway between two where
/// the samples themselves say a straight line would not do.
struct Sampler {
    length: f64,
    /// Where a track turns a corner: a motion or camera key, an explode step's start or end.
    corners: Vec<f64>,
    /// The regular times, and how many of them are asked for.
    times: Vec<f64>,
    asked: usize,
    /// Taken but not yet given to the tracks, the nearest first.
    ahead: VecDeque<Sample>,
    /// The last two given to the tracks.
    before: Option<Sample>,
    earlier: Option<Sample>,
    /// The row each part's track reads from a moment, found once.
    rows: Vec<usize>,
    samples: usize,
}

impl Sampler {
    fn new(timeline: &Timeline) -> Sampler {
        let still = timeline.motion_keys().is_empty() && timeline.explode.is_empty() && timeline.camera.is_empty();
        let length = if still { 0.0 } else { timeline.length() };
        let spans = timeline.explode.iter().flat_map(|s| [s.start, s.start + s.length]);
        let mut corners: Vec<f64> = (timeline.motion_keys().iter().map(|k| k.time))
            .chain(spans)
            .chain(timeline.camera.iter().map(|k| k.time))
            .collect();
        corners.sort_by(f64::total_cmp);
        let mut times = Vec::new();
        if !still {
            let frames = (length * FRAMES_PER_SECOND).floor() as usize;
            times = (0..=frames).map(|k| k as f64 / FRAMES_PER_SECOND).chain(corners.clone()).chain([length]).collect();
            times.sort_by(f64::total_cmp);
            times.dedup_by(|b, a| *b - *a < CLOSEST / 2.0);
        }
        Sampler {
            length,
            corners,
            times,
            asked: 0,
            ahead: VecDeque::new(),
            before: None,
            earlier: None,
            rows: Vec::new(),
            samples: 0,
        }
    }

    fn take(&mut self, doc: &mut AssemblyDocument, tree: &Tree, time: f64) -> Result<Sample, String> {
        let moment = doc.place_at(time).map_err(|e| e.to_string())?;
        self.samples += 1;
        if self.rows.is_empty() {
            let row: HashMap<&OccurrencePath, usize> =
                moment.parts.iter().enumerate().map(|(i, (path, _))| (path, i)).collect();
            self.rows = tree.parts.iter().map(|p| row.get(&p.occurrence.path).copied().unwrap_or(usize::MAX)).collect();
        }
        let mut places: Vec<Placement> = tree
            .parts
            .iter()
            .zip(&self.rows)
            .map(|(part, &row)| {
                let world = moment.parts.get(row).map_or(tree.rest[part.node], |(_, p)| *p);
                tree.local(part.node, &world)
            })
            .collect();
        places.extend(moment.camera.as_ref().filter(|_| tree.camera.is_some()).map(looking));
        Ok(Sample { time, places, turns: moment.turns })
    }

    /// See [`Export::step`].
    fn step(&mut self, doc: &mut AssemblyDocument, tree: &Tree, tracks: &mut [Track]) -> Result<bool, String> {
        loop {
            // The next two, so the one after can say how the motion bends.
            if self.ahead.len() < 2 && self.asked < self.times.len() {
                let time = self.times[self.asked];
                // The first time has nothing before it to be checked against.
                if self.before.is_none() {
                    let first = self.take(doc, tree, time)?;
                    push(tracks, &first);
                    self.before = Some(first);
                } else {
                    let sample = self.take(doc, tree, time)?;
                    self.ahead.push_back(sample);
                }
                self.asked += 1;
                return Ok(true);
            }
            let (Some(before), Some(next)) = (&self.before, self.ahead.front()) else { return Ok(false) };
            let halfway = 0.5 * (before.time + next.time);
            if next.time - before.time > CLOSEST && self.too_far(before, next, tracks) {
                let middle = self.take(doc, tree, halfway)?;
                self.ahead.push_front(middle);
                return Ok(true);
            }
            self.earlier = self.before.take();
            self.before = self.ahead.pop_front();
            if let Some(sample) = &self.before {
                push(tracks, sample);
            }
        }
    }

    fn corner(&self, time: f64) -> bool {
        let next = self.corners.partition_point(|c| *c < time - CLOSEST / 2.0);
        self.corners.get(next).is_some_and(|c| *c < time + CLOSEST / 2.0)
    }

    /// Whether a line from `a` to `b`, the next sample, may miss what is between by too much.
    fn too_far(&self, a: &Sample, b: &Sample, tracks: &[Track]) -> bool {
        // A joint that turns more than a quarter between two samples may show as turning
        // less, or the other way. The solver counts its turns.
        let turned = b.turns.iter().any(|(id, now)| {
            let was = a.turns.iter().find(|(other, _)| other == id);
            was.is_some_and(|(_, was)| (0..2).any(|k| (now[k] - was[k]).abs() > FRAC_PI_2))
        });
        if turned {
            return true;
        }
        // How the motion bends shows in how far a sample lies from the line between its two
        // neighbours. That is read only through a sample where no track turns a corner.
        let earlier = self.earlier.as_ref().filter(|_| !self.corner(a.time));
        let later = self.ahead.get(1).filter(|_| !self.corner(b.time));
        tracks.iter().enumerate().any(|(i, track)| {
            let radius = track.radius;
            let bowed = radius * bow(&a.places[i], &b.places[i]);
            let bent = |outer: Option<&Sample>, middle: &Sample, inner: &Sample| {
                outer.map_or(0.0, |outer| {
                    let share = (middle.time - outer.time) / (inner.time - outer.time);
                    let missed = off(&outer.places[i], &inner.places[i], share, &middle.places[i], radius);
                    // A line misses a steady bend as the square of its span.
                    missed * (inner.time - middle.time).abs() / (4.0 * (middle.time - outer.time).abs())
                })
            };
            bowed + bent(earlier, a, b).max(bent(later, b, a)) > BETWEEN_MM
        })
    }
}

fn push(tracks: &mut [Track], sample: &Sample) {
    for (track, place) in tracks.iter_mut().zip(&sample.places) {
        track.push(sample.time, *place);
    }
}

/// The angle between two rotations, in radians.
fn angle(a: DQuat, b: DQuat) -> f64 {
    let turn = a.inverse() * b;
    2.0 * DVec3::new(turn.x, turn.y, turn.z).length().atan2(turn.w.abs())
}

/// How far a part reaching `radius` from its origin is from `found` when it is drawn `share`
/// of the way from `a` to `b`, along the arc between the two turns as glTF says.
fn off(a: &Placement, b: &Placement, share: f64, found: &Placement, radius: f64) -> f64 {
    let moved = a.translation.lerp(b.translation, share).distance(found.translation);
    moved + radius * angle(a.rotation.slerp(b.rotation, share), found.rotation)
}

/// The most, in radians, that Blender's curves stray from that arc between `a` and `b`: they
/// take each of the four numbers of a turn straight to its next value. That agrees with the arc
/// at both ends and halfway, and strays furthest one over twice root three from halfway.
fn bow(a: &Placement, b: &Placement) -> f64 {
    let share = 0.5 - 0.5 / 3.0_f64.sqrt();
    let chord = DQuat::from_vec4(DVec4::from(a.rotation).lerp(DVec4::from(b.rotation), share).normalize());
    angle(a.rotation.slerp(b.rotation, share), chord)
}

/// The keys of one node as they are chosen, sample by sample.
struct Track {
    node: usize,
    /// How far from its origin a turn of it shows, in millimetres.
    radius: f64,
    keys: Vec<(f64, Placement)>,
    /// The samples since the last key, each reproduced by a line from it to the newest.
    held: Vec<(f64, Placement)>,
    moves: bool,
    turns: bool,
}

impl Track {
    fn new(node: usize, radius: f64) -> Track {
        Track { node, radius, keys: Vec::new(), held: Vec::new(), moves: false, turns: false }
    }

    fn push(&mut self, time: f64, mut place: Placement) {
        let Some(&(from, key)) = self.keys.last() else {
            self.keys.push((time, place));
            return;
        };
        // A turn has two quaternions; keep the one that goes on from the last.
        let last = self.held.last().map_or(key.rotation, |(_, p)| p.rotation);
        if last.dot(place.rotation) < 0.0 {
            place.rotation = -place.rotation;
        }
        let first = self.keys[0].1;
        self.moves |= place.translation.distance(first.translation) > STILL_MM / 2.0;
        self.turns |= self.radius * angle(first.rotation, place.rotation) > STILL_MM / 2.0;
        let room = STILL_MM - self.radius * bow(&key, &place);
        let fits = self
            .held
            .iter()
            .all(|(at, held)| off(&key, &place, (at - from) / (time - from), held, self.radius) <= room);
        if !fits || self.held.len() >= WINDOW {
            // The newest held reproduces all the others, so it is the key.
            self.keys.extend(self.held.pop());
            self.held.clear();
        } else if self.held.len() == 1 && self.held[0].1 == key && place == key {
            // Standing still, only where it last stood needs holding.
            self.held.clear();
        }
        self.held.push((time, place));
    }

    fn finish(&mut self) {
        self.keys.extend(self.held.pop());
        self.held.clear();
    }
}

/// The binary chunk and the lists that point into it.
#[derive(Default)]
struct File {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    meshes: Vec<Value>,
    materials: Vec<Value>,
    samplers: Vec<Value>,
    channels: Vec<Value>,
    /// Each definition's points and normals, and its mesh under each colour.
    geometry: HashMap<DefinitionIndex, (usize, usize)>,
    painted: HashMap<(DefinitionIndex, Option<Look>), usize>,
    /// The faces of a definition drawn with one material, by those faces.
    indices: HashMap<(DefinitionIndex, Vec<usize>), usize>,
    looks: HashMap<Look, usize>,
    times: HashMap<Vec<u8>, usize>,
    taken: HashSet<String>,
    meshes_taken: HashSet<String>,
}

/// What tells one material from another.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Look {
    name: Option<String>,
    /// sRGB and opacity.
    colour: [u8; 4],
    /// Metallic and roughness, their bits.
    finish: [u64; 2],
    emissive: [u8; 3],
}

impl Look {
    fn of_face(style: Option<[u8; 5]>) -> Look {
        let (colour, metallic, roughness) =
            style.map_or(PLAIN, |[r, g, b, m, s]| ([r, g, b], f64::from(m) / 255.0, f64::from(s) / 255.0));
        let [r, g, b] = colour;
        let name = style.is_none().then(|| "Plain".to_owned());
        Look { name, colour: [r, g, b, 255], finish: [metallic.to_bits(), roughness.to_bits()], emissive: [0; 3] }
    }

    fn of_appearance(a: &soliddraft_materials::Appearance) -> Look {
        let (c, e) = (a.base_color, a.emissive);
        let opacity = (a.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        Look {
            name: Some(a.name.clone()),
            colour: [c.r, c.g, c.b, opacity],
            finish: [f64::from(a.metallic).to_bits(), f64::from(a.roughness).to_bits()],
            emissive: [e.r, e.g, e.b],
        }
    }
}

const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const VERTICES: u32 = 34962;
const TRIANGLES: u32 = 34963;

impl File {
    /// Appends `bytes` as a view and an accessor on it.
    fn accessor(&mut self, bytes: &[u8], target: Option<u32>, mut accessor: Value) -> usize {
        let mut view = json!({ "buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.data.extend_from_slice(bytes);
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        accessor["bufferView"] = json!(self.views.len());
        self.views.push(view);
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn floats(&mut self, values: &[f32], kind: &str, width: usize, target: Option<u32>, bounds: bool) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut accessor = json!({ "componentType": FLOAT, "count": values.len() / width, "type": kind });
        if bounds {
            let limit =
                |k: usize, pick: fn(f32, f32) -> f32| values.iter().skip(k).step_by(width).copied().reduce(pick);
            accessor["min"] = json!((0..width).filter_map(|k| limit(k, f32::min)).collect::<Vec<_>>());
            accessor["max"] = json!((0..width).filter_map(|k| limit(k, f32::max)).collect::<Vec<_>>());
        }
        self.accessor(&bytes, target, accessor)
    }

    fn material(&mut self, look: Look) -> usize {
        if let Some(&i) = self.looks.get(&look) {
            return i;
        }
        let unit = |v: u8| f64::from(v) / 255.0;
        let [r, g, b, a] = look.colour;
        let hex = format!("#{r:02X}{g:02X}{b:02X}");
        let name = look.name.clone().unwrap_or_else(|| hex.clone());
        let mut material = json!({
            "name": unique(&mut self.taken, &[&name, &format!("{name} {hex}")]),
            "doubleSided": true,
            "pbrMetallicRoughness": {
                "baseColorFactor": [linear(unit(r)), linear(unit(g)), linear(unit(b)), unit(a)],
                "metallicFactor": f64::from_bits(look.finish[0]).clamp(0.0, 1.0),
                "roughnessFactor": f64::from_bits(look.finish[1]).clamp(0.0, 1.0),
            },
        });
        if look.emissive != [0; 3] {
            material["emissiveFactor"] = json!(look.emissive.map(|v| linear(unit(v))));
        }
        if a < 255 {
            material["alphaMode"] = json!("BLEND");
        }
        self.materials.push(material);
        self.looks.insert(look, self.materials.len() - 1);
        self.materials.len() - 1
    }

    /// The mesh that shows `o`'s definition as `o` is coloured; `None` for one without
    /// triangles.
    fn mesh(&mut self, o: &PlacedOccurrence, mesh: &SharedMesh) -> Option<usize> {
        if mesh.indices.is_empty() {
            return None;
        }
        let over = o.colour.as_ref().map(Look::of_appearance);
        if let Some(&made) = self.painted.get(&(o.definition, over.clone())) {
            return Some(made);
        }
        let (positions, normals) = match self.geometry.get(&o.definition) {
            Some(&made) => made,
            None => {
                let positions: Vec<f32> =
                    mesh.positions.iter().flatten().map(|&v| (f64::from(v) / METRE) as f32).collect();
                let normals: Vec<f32> = mesh
                    .normals
                    .iter()
                    .flat_map(|n| glam::Vec3::from_array(*n).try_normalize().unwrap_or(glam::Vec3::Z).to_array())
                    .collect();
                let made = (
                    self.floats(&positions, "VEC3", 3, Some(VERTICES), true),
                    self.floats(&normals, "VEC3", 3, Some(VERTICES), false),
                );
                self.geometry.insert(o.definition, made);
                made
            }
        };
        // The faces by material, in the order each material first comes.
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for (f, face) in mesh.faces.iter().enumerate().filter(|(_, f)| f.count > 0) {
            let material = self.material(over.clone().unwrap_or_else(|| Look::of_face(face.style)));
            match groups.iter_mut().find(|(m, _)| *m == material) {
                Some((_, faces)) => faces.push(f),
                None => groups.push((material, vec![f])),
            }
        }
        let primitives: Vec<Value> = groups
            .into_iter()
            .map(|(material, faces)| {
                let indices = self.triangles(o.definition, mesh, faces);
                json!({
                    "attributes": { "POSITION": positions, "NORMAL": normals },
                    "indices": indices,
                    "material": material,
                })
            })
            .collect();
        let name = unique(&mut self.meshes_taken, &[&o.definition_label, "Mesh"]);
        self.meshes.push(json!({ "name": name, "primitives": primitives }));
        self.painted.insert((o.definition, over), self.meshes.len() - 1);
        Some(self.meshes.len() - 1)
    }

    fn triangles(&mut self, definition: DefinitionIndex, mesh: &SharedMesh, faces: Vec<usize>) -> usize {
        let key = (definition, faces);
        if let Some(&made) = self.indices.get(&key) {
            return made;
        }
        let corners = key.1.iter().flat_map(|&f| {
            let face = &mesh.faces[f];
            &mesh.indices[face.first as usize * 3..(face.first + face.count) as usize * 3]
        });
        // The largest 16-bit number is not an index in glTF.
        let (kind, bytes): (u32, Vec<u8>) = if mesh.positions.len() < usize::from(u16::MAX) {
            (UNSIGNED_SHORT, corners.flat_map(|&i| (i as u16).to_le_bytes()).collect())
        } else {
            (UNSIGNED_INT, corners.flat_map(|&i| i.to_le_bytes()).collect())
        };
        let count = bytes.len() / if kind == UNSIGNED_SHORT { 2 } else { 4 };
        let accessor = json!({ "componentType": kind, "count": count, "type": "SCALAR" });
        let made = self.accessor(&bytes, Some(TRIANGLES), accessor);
        self.indices.insert(key, made);
        made
    }

    /// Writes the tracks that move as the channels of one animation, and returns how long it
    /// runs.
    fn animate(&mut self, nodes: &mut [Value], tracks: Vec<Track>, length: f64) -> f64 {
        for mut track in tracks {
            track.finish();
            if let Some((_, first)) = track.keys.first() {
                place(&mut nodes[track.node], first);
            }
            if !track.moves && !track.turns {
                continue;
            }
            let seconds: Vec<f32> = track.keys.iter().map(|(t, _)| *t as f32).collect();
            let shared: Vec<u8> = seconds.iter().flat_map(|v| v.to_le_bytes()).collect();
            let input = match self.times.get(&shared) {
                Some(&made) => made,
                None => {
                    let made = self.floats(&seconds, "SCALAR", 1, None, true);
                    self.times.insert(shared, made);
                    made
                }
            };
            if track.moves {
                let values: Vec<f32> =
                    track.keys.iter().flat_map(|(_, p)| (p.translation / METRE).to_array()).map(|v| v as f32).collect();
                let output = self.floats(&values, "VEC3", 3, None, false);
                self.channel(track.node, "translation", input, output);
            }
            if track.turns {
                let values: Vec<f32> =
                    track.keys.iter().flat_map(|(_, p)| p.rotation.normalize().to_array()).map(|v| v as f32).collect();
                let output = self.floats(&values, "VEC4", 4, None, false);
                self.channel(track.node, "rotation", input, output);
            }
        }
        if self.channels.is_empty() { 0.0 } else { length }
    }

    fn channel(&mut self, node: usize, path: &str, input: usize, output: usize) {
        self.channels.push(json!({ "sampler": self.samplers.len(), "target": { "node": node, "path": path } }));
        self.samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
    }

    /// The `.glb` file: a header, the JSON chunk and the binary chunk.
    fn finish(self, name: String, nodes: Vec<Value>) -> Result<Vec<u8>, String> {
        let camera = nodes.iter().any(|n| n.get("camera").is_some());
        let mut json = json!({
            "asset": { "version": "2.0", "generator": "SolidDraft" },
            "scene": 0,
            "scenes": [{ "name": name, "nodes": [0] }],
            "nodes": nodes,
        });
        for (key, list) in [
            ("meshes", self.meshes),
            ("materials", self.materials),
            ("accessors", self.accessors),
            ("bufferViews", self.views),
        ] {
            if !list.is_empty() {
                json[key] = Value::Array(list);
            }
        }
        if !self.data.is_empty() {
            json["buffers"] = json!([{ "byteLength": self.data.len() }]);
        }
        if !self.channels.is_empty() {
            json["animations"] = json!([{ "name": "Timeline", "channels": self.channels, "samplers": self.samplers }]);
        }
        if camera {
            let lens = json!({ "yfov": FIELD_OF_VIEW.to_radians(), "znear": 0.001 });
            json["cameras"] = json!([{ "name": "Camera", "type": "perspective", "perspective": lens }]);
        }
        let mut text = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
        text.resize(text.len().next_multiple_of(4), b' ');
        let binary = if self.data.is_empty() { 0 } else { 8 + self.data.len() };
        let whole = u32::try_from(12 + 8 + text.len() + binary)
            .map_err(|_| "the file would pass the 4 GB a .glb file can hold")?;
        let mut out = Vec::with_capacity(whole as usize);
        out.extend_from_slice(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend(whole.to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend(text);
        if !self.data.is_empty() {
            out.extend((self.data.len() as u32).to_le_bytes());
            out.extend_from_slice(b"BIN\0");
            out.extend(self.data);
        }
        Ok(out)
    }
}
