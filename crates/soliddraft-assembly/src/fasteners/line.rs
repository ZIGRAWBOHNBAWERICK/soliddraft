//! The line a screw goes along: the axis of a picked hole followed through every part shown,
//! both ways, until something is in the way.

use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};
use soliddraft_document::{DocKind, DocRef};
use soliddraft_kernel_api::SupportEntity;
use soliddraft_model::FaceRef;

use super::bores::{self, Bore, Core, PartRead};
use super::solid::{Solid, Triangle};
use crate::document::AssemblyDocument;
use crate::mates::bodies::Scope;
use crate::mates::reach::flattened;
use crate::mates::{EndpointSelector, Entity};
use crate::mesh::DisplayMesh;
use crate::occurrence::OccurrenceIndex;
use crate::path::OccurrencePath;
use crate::placement::{Aabb, Placement};

/// Parts drawn less than this apart touch. It is under the thinnest shim and over what files
/// round their places to.
const TOUCHING: f64 = 0.05;
/// How far round the line parts are looked at, by the width of the picked hole. A screw is at the
/// most a quarter wider than its hole, and its head, nut and washers 2.4 times as wide as it.
pub(crate) const ROUND: f64 = 3.0;
/// Two lengths that are the same one but for rounding.
const EVEN: f64 = 1e-6;

/// A hole of a part placed in the assembly, by its number among the holes of the part as it
/// is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HolePick {
    /// The part's occurrence.
    pub path: OccurrencePath,
    pub(crate) hole: usize,
    /// The part as it was then.
    pub(crate) part: PartRead,
    /// Whether the screw goes in along the hole's own direction, as the pick says.
    pub(crate) along: bool,
}

impl HolePick {
    /// Whether both are one hole, whichever side they were picked from.
    pub fn same_hole(&self, other: &HolePick) -> bool {
        (&self.path, self.hole) == (&other.path, other.hole)
    }
}

/// A thread the part says a hole has. Positions are along the line.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadedHole {
    /// The nominal size, such as 6 for M6.
    pub size: f64,
    /// The pitch in millimetres.
    pub pitch: f64,
    /// Where it starts along the line.
    pub from: f64,
    /// Where it ends along the line.
    pub to: f64,
    /// What a drawing calls it.
    pub name: String,
    /// Whether it is an ISO metric thread.
    pub metric: bool,
}

/// A flat face round a hole and square to the line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seat {
    pub face: FaceRef,
    pub at: f64,
    /// Whether it looks along the line, or back at the head.
    pub along: bool,
    pub under: f64,
    pub room: Option<f64>,
}

/// One hole the line goes through. Positions are along the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// The part's occurrence.
    pub path: OccurrencePath,
    /// What the part is called.
    pub label: String,
    /// Where it starts along the line.
    pub from: f64,
    /// Where it ends along the line.
    pub to: f64,
    /// How wide it is where it is narrowest.
    pub diameter: f64,
    /// Where its axis is from the line, across it, at either end.
    pub(crate) axis: [DVec2; 2],
    /// Whether it is known to be open where the line enters it and where it leaves.
    pub open: [bool; 2],
    /// Whether one of its ends could not be read. A screw stays in it, as in one that is closed.
    pub(crate) end_unknown: bool,
    /// The thread the part says it has.
    pub thread: Option<ThreadedHole>,
    /// Which hole of the part it is.
    pub(crate) hole: usize,
    pub(crate) core: Core,
    pub(crate) wall: FaceRef,
    pub(crate) flats: Vec<Seat>,
}

impl Layer {
    /// How far its axis is from the line.
    pub fn off(&self) -> f64 {
        self.off_from(DVec2::ZERO)
    }

    /// What it looks like, with positions from `start`: its size, its thread and the faces round it.
    pub fn looks(&self, start: f64) -> String {
        let thread = self.thread.as_ref().map(|t| format!("{} {:.3}-{:.3}", t.name, t.from - start, t.to - start));
        let flats = self.flats.iter().map(|f| (f.at - start, f.along, f.under, f.room));
        let flats = flats.map(|(at, along, under, room)| format!("{at:.3} {along} {under:.3} {room:.3?}"));
        format!(
            "{:.3}-{:.3} {:.3} {:.3} {:?} {thread:?} {}",
            self.from - start,
            self.to - start,
            self.diameter,
            self.off(),
            self.open,
            flats.collect::<Vec<_>>().join(" ")
        )
    }

    pub(crate) fn off_from(&self, line: DVec2) -> f64 {
        self.axis.iter().map(|a| a.distance(line)).fold(0.0, f64::max)
    }

    /// The middle of its axis.
    pub(crate) fn middle(&self) -> DVec2 {
        (self.axis[0] + self.axis[1]) / 2.0
    }

    /// Where a screw is held by its thread, marked or not.
    pub(crate) fn threaded(&self) -> [f64; 2] {
        self.thread.as_ref().map_or(self.core.at, |t| [t.from, t.to])
    }

    /// The same with the cones the thread runs out through.
    pub(crate) fn cut(&self) -> [f64; 2] {
        let threaded = self.threaded();
        std::array::from_fn(
            |i| {
                if (threaded[i] - self.core.at[i]).abs() < EVEN { self.core.leads[i] } else { threaded[i] }
            },
        )
    }
}

/// A line of holes, in the order a screw goes through them.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrewLine {
    /// Where positions along the line are counted from, in the assembly.
    pub point: DVec3,
    /// The way the screw goes in.
    pub direction: DVec3,
    /// A direction across the line, the x of what is measured across it.
    pub(crate) side: DVec3,
    /// Every hole the clear line goes through.
    pub layers: Vec<Layer>,
    /// The one that was picked.
    pub(crate) picked: usize,
    /// What a screw here could run into.
    pub(crate) around: Vec<Arc<Solid>>,
    /// The parts beside the line whose holes cannot be read, so that the screw does not count them.
    pub unread: Vec<String>,
}

impl ScrewLine {
    /// The same line gone along the other way.
    pub(crate) fn turned(&self) -> ScrewLine {
        let back = |[a, b]: [f64; 2]| [-b, -a];
        let across = |p: DVec2| DVec2::new(p.x, -p.y);
        let turn = |layer: &Layer| Layer {
            from: -layer.to,
            to: -layer.from,
            axis: [across(layer.axis[1]), across(layer.axis[0])],
            open: [layer.open[1], layer.open[0]],
            thread: layer.thread.clone().map(|t| ThreadedHole { from: -t.to, to: -t.from, ..t }),
            core: Core { at: back(layer.core.at), leads: back(layer.core.leads), ..layer.core },
            flats: layer.flats.iter().map(|f| Seat { at: -f.at, along: !f.along, ..f.clone() }).collect(),
            ..layer.clone()
        };
        ScrewLine {
            point: self.point,
            direction: -self.direction,
            side: self.side,
            layers: self.layers.iter().rev().map(turn).collect(),
            picked: self.layers.len() - 1 - self.picked,
            around: self.around.iter().map(|s| s.placed(|p| DVec3::new(p.x, -p.y, -p.z)).into()).collect(),
            unread: self.unread.clone(),
        }
    }

    /// The same line moved across to `axis`.
    pub(crate) fn moved(self, axis: DVec2) -> ScrewLine {
        if axis.length() < EVEN {
            return self;
        }
        let point = self.point + self.side * axis.x + self.direction.cross(self.side) * axis.y;
        let layers = self.layers.into_iter().map(|l| Layer { axis: l.axis.map(|a| a - axis), ..l }).collect();
        let around = self.around.iter().map(|s| s.placed(|p| p - axis.extend(0.0)).into()).collect();
        ScrewLine { point, layers, around, ..self }
    }

    /// The point `at` along the line, in the assembly.
    pub fn at(&self, at: f64) -> DVec3 {
        self.point + self.direction * at
    }

    /// A point of the assembly as the line has it: across it and along it.
    pub(crate) fn seen(&self, point: DVec3) -> DVec3 {
        let from = point - self.point;
        DVec3::new(from.dot(self.side), from.dot(self.direction.cross(self.side)), from.dot(self.direction))
    }

    /// The holes of the parts that lie one on the other, the picked one among them.
    pub(crate) fn touching(&self) -> std::ops::Range<usize> {
        let (mut first, mut end) = (0, f64::NEG_INFINITY);
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.from - end > TOUCHING {
                if i > self.picked {
                    return first..i;
                }
                first = i;
            }
            end = end.max(layer.to);
        }
        first..self.layers.len()
    }
}

/// Where the ray leaves or enters the mesh first, how far along it, and whether it leaves.
fn first_met(mesh: &DisplayMesh, origin: DVec3, direction: DVec3) -> Option<(f64, bool)> {
    let corner = |i: u32| DVec3::from_array(mesh.positions[i as usize].map(f64::from));
    let mut best: Option<(f64, bool)> = None;
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = [corner(triangle[0]), corner(triangle[1]), corner(triangle[2])];
        let (e1, e2) = (b - a, c - a);
        let p = direction.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-14 {
            continue;
        }
        let s = origin - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = direction.dot(q) / det;
        let t = e2.dot(q) / det;
        if u < -1e-7 || v < -1e-7 || u + v > 1.0 + 1e-7 || t < 0.0 {
            continue;
        }
        if best.is_none_or(|(nearest, _)| t < nearest) {
            best = Some((t, e1.cross(e2).dot(direction) > 0.0));
        }
    }
    best
}

/// Whether the endless line through `point` comes within `near` of the box.
fn line_meets(b: &Aabb, point: DVec3, direction: DVec3, near: f64) -> bool {
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..3 {
        let (min, max) = (b.min[i] - near, b.max[i] + near);
        if direction[i].abs() < 1e-12 {
            if point[i] < min || point[i] > max {
                return false;
            }
            continue;
        }
        let ends = [(min - point[i]) / direction[i], (max - point[i]) / direction[i]];
        low = low.max(ends[0].min(ends[1]));
        high = high.min(ends[0].max(ends[1]));
    }
    low <= high
}

fn part_read(source: &DocRef) -> Result<PartRead, String> {
    let id = source.id.ok_or("the part has no document id")?;
    Ok((id, source.pinned.clone(), source.configuration.clone()))
}

/// A part shown in the assembly.
struct Shown {
    path: OccurrencePath,
    row: OccurrenceIndex,
    world: Placement,
    label: String,
}

impl AssemblyDocument {
    /// The holes of the part placed at `path`, as the assembly shows it.
    fn holes_of(&mut self, path: &OccurrencePath) -> Result<Arc<Vec<Bore>>, String> {
        let source = self.shown_part(path)?;
        let key = part_read(&source)?;
        if let Some(holes) = self.proofs.bores.get(&key) {
            return Ok(holes.clone());
        }
        let part = self.proof_part(&source).map_err(|e| e.message)?;
        let holes = {
            let part = part.lock().map_err(|_| "the part is busy")?;
            Arc::new(bores::read(&part)?)
        };
        self.proofs.bores.insert(key, holes.clone());
        Ok(holes)
    }

    fn shown_part(&self, path: &OccurrencePath) -> Result<DocRef, String> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let source = scope.part_shown(path).map_err(|e| e.message)?;
        Ok(self.rebased_source(&source, &scope.chain(path)))
    }

    /// The hole `selector` picks by its wall or its rim. The screw goes in from the side
    /// `look`, a direction in the assembly, sees it from, or from the picked rim.
    pub fn screw_hole(&mut self, selector: &EndpointSelector, look: Option<DVec3>) -> Result<HolePick, String> {
        self.finish_loading();
        let source = self.shown_part(&selector.path)?;
        let entity = self.select(&source, &selector.face).map_err(|e| e.message)?;
        let holes = self.holes_of(&selector.path)?;
        let part = self.proof_part(&source).map_err(|e| e.message)?;
        let (found, rim) = {
            let part = part.lock().map_err(|_| "the part is busy")?;
            match &entity {
                Entity::Face(face) => {
                    let (_, face) = part.find_face(face).map_err(|e| e.message)?;
                    (SupportEntity::Face(face), None)
                }
                Entity::Edge(edge) => {
                    let (body, edge) = part.find_edge(edge).map_err(|e| e.message)?;
                    let topology = part.kernel().topology(body).map_err(|e| e.to_string())?;
                    (SupportEntity::Edge(edge), topology.edge(edge).map(|e| bores::dvec(e.midpoint)))
                }
                _ => return Err("Click the wall or the rim of a round hole.".into()),
            }
        };
        let on = |b: &Bore| match found {
            SupportEntity::Face(face) => b.faces.contains(&face),
            SupportEntity::Edge(edge) => b.edges.contains(&edge),
            SupportEntity::Vertex(_) => false,
        };
        let hole = holes.iter().position(on).ok_or("That is not a round hole. Click the wall or the rim of one.")?;
        let bore = &holes[hole];
        let row = self.table.find(&selector.path).ok_or("the part is no longer there")?;
        let seen = look.map(|look| self.checked_world(row).rotate(bore.direction).dot(look));
        let along = match (rim.map(|rim| (rim - bore.point).dot(bore.direction)), seen) {
            // A rim at one of its mouths is where the head goes.
            (Some(at), _) if (at - bore.reach[0]).abs() < EVEN && bore.open[0] => true,
            (Some(at), _) if (at - bore.reach[1]).abs() < EVEN && bore.open[1] => false,
            (_, Some(seen)) if seen.abs() > 1e-3 => seen > 0.0,
            _ => bore.open[0],
        };
        Ok(HolePick { path: selector.path.clone(), hole, part: part_read(&source)?, along })
    }

    /// The holes of the same part that go with `pick`, itself first: those as wide that
    /// open on the same flat face, and those its hole feature, pattern or sketch repeats at.
    pub fn holes_like(&mut self, pick: &HolePick) -> Result<Vec<HolePick>, String> {
        let holes = self.holes_of(&pick.path)?;
        let source = self.shown_part(&pick.path)?;
        let part = self.proof_part(&source).map_err(|e| e.message)?;
        let repeats = part.lock().map_err(|_| "the part is busy")?.placed_features();
        let own = holes.get(pick.hole).ok_or("the hole is no longer there")?;
        let way = if pick.along { own.direction } else { -own.direction };
        let passes = |b: &Bore, at: DVec3| (at - b.point).cross(b.direction).length() < 1e-4;
        let groups = repeats.iter().map(|r| r.places.iter().map(|p| bores::dvec(p.at)).collect::<Vec<_>>());
        let groups: Vec<_> = groups.filter(|places| places.iter().any(|at| passes(own, *at))).collect();
        // Whether a screw going `way` through a hole goes toward the middle of its group.
        let inward = |b: &Bore, way: DVec3, places: &[DVec3]| {
            let middle = places.iter().sum::<DVec3>() / places.len() as f64;
            (middle - b.point).dot(way) - (b.reach[0] + b.reach[1]) / 2.0 * b.direction.dot(way) > 0.0
        };
        // A face the head could sit on: one that looks out of the hole on the head's side.
        let mouths = |b: &Bore, way: DVec3| -> Vec<_> {
            let back = b.direction.dot(way) < 0.0;
            b.flats.iter().filter(|f| f.along == back).map(|f| f.face).collect()
        };
        let own_mouths = mouths(own, way);
        let mut out = vec![pick.clone()];
        for (hole, b) in holes.iter().enumerate().filter(|(i, _)| *i != pick.hole) {
            if (b.diameter - own.diameter).abs() > EVEN || b.thread.is_some() != own.thread.is_some() {
                continue;
            }
            let level = b.direction.cross(way).length() < EVEN;
            let same_face = level && mouths(b, way).iter().any(|f| own_mouths.contains(f));
            let group = groups.iter().find(|places| places.iter().any(|at| passes(b, *at)));
            let along = match group {
                _ if level => b.direction.dot(way) > 0.0,
                // Round a ring each is entered from the outside when the first is.
                Some(places) => inward(b, b.direction, places) == inward(own, way, places),
                None => continue,
            };
            if same_face || group.is_some() {
                out.push(HolePick { hole, along, ..pick.clone() });
            }
        }
        Ok(out)
    }

    /// The parts a screw can meet, with what is needed to look for them.
    fn parts_shown(&self) -> Vec<Shown> {
        let there = self.placed_occurrences().into_iter();
        let labels = self.listed_labels();
        there
            .filter(|o| o.is_active_leaf() && !o.is_hidden())
            .filter_map(|o| {
                let row = self.table.find(&o.path)?;
                let label = labels[row.0 as usize].clone();
                Some(Shown { path: o.path, row, world: self.checked_world(row), label })
            })
            .collect()
    }

    /// A number that changes when a part shown moves, changes, comes or goes: what lines of
    /// holes were read from.
    pub fn shown_stamp(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        for (_, definition) in self.store.iter() {
            (&definition.key, definition.mesh.is_some()).hash(&mut hasher);
        }
        for row in (1..self.table.len() as u32).map(OccurrenceIndex) {
            let world = self.checked_world(row);
            let numbers = world.rotation.to_array().into_iter().chain(world.translation.to_array());
            (self.table.definition(row).0, self.table.flags(row)).hash(&mut hasher);
            numbers.for_each(|n| n.to_bits().hash(&mut hasher));
        }
        hasher.finish()
    }

    /// Follows the axis of the picked hole both ways through the parts shown.
    pub fn screw_line(&mut self, pick: &HolePick) -> Result<ScrewLine, String> {
        self.finish_loading();
        let shown = self.parts_shown();
        let own = shown.iter().find(|s| s.path == pick.path).ok_or("The part is hidden or no longer there.")?;
        if part_read(&self.shown_part(&pick.path)?)? != pick.part {
            return Err(format!("{} has changed. Click its hole again.", own.label));
        }
        let bore = self.holes_of(&pick.path)?.get(pick.hole).cloned().ok_or("the hole is no longer there")?;
        let point = own.world.apply(bore.point + bore.direction * ((bore.reach[0] + bore.reach[1]) / 2.0));
        let direction = own.world.rotate(bore.direction).normalize() * if pick.along { 1.0 } else { -1.0 };
        let side = direction.any_orthonormal_vector();
        let mut line =
            ScrewLine { point, direction, side, layers: Vec::new(), picked: 0, around: Vec::new(), unread: Vec::new() };

        let reach = bore.diameter * ROUND;
        let near: Vec<&Shown> =
            shown.iter().filter(|s| line_meets(&self.placed_bounds(s.row), point, direction, reach)).collect();
        // The clear stretch of the axis round the picked hole.
        let mut clear = [f64::NEG_INFINITY, f64::INFINITY];
        for part in &near {
            let Some(mesh) = self.store.get(self.table.definition(part.row)).mesh.as_deref() else { continue };
            let into = part.world.inverse();
            for (end, sign) in [1.0, -1.0].into_iter().enumerate() {
                let met = first_met(mesh, into.apply(point), into.rotate(direction * sign));
                let Some((t, leaves)) = met else { continue };
                if leaves && part.path != pick.path {
                    return Err(format!("{} is in this hole already.", part.label));
                }
                if end == 0 {
                    clear[1] = clear[1].min(t);
                } else {
                    clear[0] = clear[0].max(-t);
                }
            }
            let corners: Vec<DVec3> =
                mesh.positions.iter().map(|p| line.seen(part.world.apply(Vec3::from_array(*p).as_dvec3()))).collect();
            let triangles = mesh.indices.as_chunks::<3>().0.iter().enumerate().filter_map(|(i, t)| {
                let triangle: Triangle = t.map(|k| corners[k as usize]);
                let beside = |of: fn(&DVec3) -> f64| {
                    triangle.iter().all(|p| of(p) > reach) || triangle.iter().all(|p| of(p) < -reach)
                };
                (!beside(|p| p.x) && !beside(|p| p.y)).then(|| (triangle, flattened(mesh, i)))
            });
            line.around.extend(Solid::near(part.label.clone(), triangles, reach).map(Arc::new));
        }

        let mut layers: Vec<Layer> = Vec::new();
        for part in &near {
            if self.store.get(self.table.definition(part.row)).kind != DocKind::Part {
                continue;
            }
            // A part whose holes cannot be read is still in the way where its material is.
            let holes = match self.holes_of(&part.path) {
                Ok(holes) => holes,
                Err(why) if part.path == pick.path => return Err(why),
                Err(_) => {
                    line.unread.push(part.label.clone());
                    continue;
                }
            };
            for (hole, b) in holes.iter().enumerate().filter(|(_, b)| b.diameter > 0.0) {
                if let Some(met) = met(b, &part.world, &line, clear) {
                    layers.push(self.layer(part, hole, b, met)?);
                }
            }
        }
        layers.sort_by(|a, b| a.from.total_cmp(&b.from).then_with(|| a.path.cmp(&b.path)));
        let is_picked = |l: &Layer| l.path == pick.path && l.hole == pick.hole;
        line.picked = layers.iter().position(is_picked).ok_or("the hole is no longer there")?;
        line.layers = layers;
        Ok(line)
    }

    /// The hole `b` of `part` as the line goes through it.
    fn layer(&mut self, part: &Shown, hole: usize, b: &Bore, found: Met) -> Result<Layer, String> {
        let source = self.shown_part(&part.path)?;
        let document = self.proof_part(&source).map_err(|e| e.message)?;
        let document = document.lock().map_err(|_| "the part is busy")?;
        let name = |face| document.face_ref(face).map_err(|e| e.to_string());
        let Met { way, start, axis } = found;
        let at = |t: f64| start + way * t;
        let span = |[a, z]: [f64; 2]| [at(a).min(at(z)), at(a).max(at(z))];
        let [from, to] = span(b.reach);
        let flats = b.flats.iter().map(|f| {
            Ok(Seat { face: name(f.face)?, at: at(f.at), along: f.along == (way > 0.0), under: f.under, room: f.room })
        });
        let thread = b.thread.as_ref().map(|t| {
            let [from, to] = span(t.at);
            ThreadedHole { size: t.size, pitch: t.pitch, from, to, name: t.name.clone(), metric: t.metric }
        });
        Ok(Layer {
            path: part.path.clone(),
            label: part.label.clone(),
            from,
            to,
            diameter: b.diameter,
            hole,
            axis,
            core: Core { at: span(b.core.at), leads: span(b.core.leads), ..b.core },
            open: if way > 0.0 { b.open } else { [b.open[1], b.open[0]] },
            end_unknown: b.end_unknown,
            thread,
            wall: name(b.wall)?,
            flats: flats.collect::<Result<_, String>>()?,
        })
    }
}

/// How a hole lies along a line: which way, where its own zero is, and where its axis is at
/// either end.
struct Met {
    way: f64,
    start: f64,
    axis: [DVec2; 2],
}

/// How `b`, placed at `world`, lies on the line, when the line goes through it the long way in
/// the `clear` stretch. Whether a screw does too is for the sizing to say.
fn met(b: &Bore, world: &Placement, line: &ScrewLine, clear: [f64; 2]) -> Option<Met> {
    let (own, axis) = (world.apply(b.point), world.rotate(b.direction));
    let way = axis.dot(line.direction);
    if way.abs() < 0.9 {
        return None;
    }
    let ends = b.reach.map(|t| line.seen(own + axis * t));
    let (low, high) = (ends[0].z.min(ends[1].z), ends[0].z.max(ends[1].z));
    let inside = ends.iter().all(|p| p.truncate().length() < b.diameter / 2.0);
    if !inside || high < clear[0] + TOUCHING || low > clear[1] - TOUCHING {
        return None;
    }
    let way = way.signum();
    let across = ends.map(DVec3::truncate);
    let axis = if way > 0.0 { across } else { [across[1], across[0]] };
    Some(Met { way, start: ends[0].z - way * b.reach[0], axis })
}
