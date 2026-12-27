//! The line a screw goes along: the axis of a picked hole followed through every part shown,
//! both ways, until something is in the way.

use std::sync::Arc;

use glam::DVec3;
use soliddraft_document::DocKind;
use soliddraft_kernel_api::SupportEntity;
use soliddraft_model::FaceRef;

use super::bores::{self, Bore};
use super::offer::{Catalogue, Offer, Stand};
use crate::document::AssemblyDocument;
use crate::mates::bodies::Scope;
use crate::mates::{EndpointSelector, Entity};
use crate::mesh::DisplayMesh;
use crate::occurrence::OccurrenceIndex;
use crate::path::OccurrencePath;
use crate::placement::{Aabb, Placement};

/// Parts drawn less than this apart touch. It is under the thinnest shim and over what files
/// round their places to.
const TOUCHING: f64 = 0.05;
/// How far a hole's axis may lie off the line, by its width, and still be a hole of the line.
/// ISO 273's coarse holes leave a screw this much play.
const OFF_LINE: f64 = 0.1;
/// How far off a face something that stands on it is looked for: over what drawn faces are off.
const ABOVE: f64 = 0.02;
/// Two lengths that are the same one but for rounding.
const EVEN: f64 = 1e-6;

/// A hole of a part placed in the assembly, by its number among the holes of the part as it
/// is now.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HolePick {
    /// The part's occurrence.
    pub path: OccurrencePath,
    pub(crate) hole: usize,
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadedHole {
    /// The nominal size, such as 6 for M6.
    pub size: f64,
    /// The pitch in millimetres.
    pub pitch: f64,
    /// Where it starts along the line.
    pub from: f64,
    /// Where it ends along the line.
    pub to: f64,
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
    /// How far its axis is from the line.
    pub off: f64,
    /// Whether it is open where the line enters it and where it leaves.
    pub open: [bool; 2],
    /// The thread the part says it has.
    pub thread: Option<ThreadedHole>,
    pub(crate) wall: FaceRef,
    pub(crate) flats: Vec<Seat>,
}

/// A line of holes, in the order a screw goes through them.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrewLine {
    /// Where positions along the line are counted from, in the assembly.
    pub point: DVec3,
    /// The way the screw goes in.
    pub direction: DVec3,
    /// Every hole the clear line goes through.
    pub layers: Vec<Layer>,
    /// How many parts lie one on the other, the picked one among them.
    pub touching: usize,
    /// The first thing in the way ahead, and behind: where, and what it is called.
    pub ahead: Option<(f64, String)>,
    /// The first thing in the way behind.
    pub behind: Option<(f64, String)>,
    /// How many parts on the clear line come before the first of those.
    pub(crate) before: usize,
    /// The parts beside the line whose holes cannot be read, so that the screw does not count them.
    pub unread: Vec<String>,
}

impl ScrewLine {
    /// The same line gone along the other way.
    pub(crate) fn turned(&self) -> ScrewLine {
        let turn = |layer: &Layer| Layer {
            from: -layer.to,
            to: -layer.from,
            open: [layer.open[1], layer.open[0]],
            thread: layer.thread.map(|t| ThreadedHole { from: -t.to, to: -t.from, ..t }),
            flats: layer.flats.iter().map(|f| Seat { at: -f.at, along: !f.along, ..f.clone() }).collect(),
            ..layer.clone()
        };
        let away = |stop: &Option<(f64, String)>| stop.clone().map(|(at, label)| (-at, label));
        ScrewLine {
            point: self.point,
            direction: -self.direction,
            layers: self.layers.iter().rev().map(turn).collect(),
            ahead: away(&self.behind),
            behind: away(&self.ahead),
            touching: self.touching,
            before: self.layers.len() - self.before - self.touching,
            unread: self.unread.clone(),
        }
    }

    /// The point `at` along the line, in the assembly.
    pub fn at(&self, at: f64) -> DVec3 {
        self.point + self.direction * at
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
        let id = source.id.ok_or("the part has no document id")?;
        let key = (id, source.pinned.clone(), source.configuration.clone());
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

    fn shown_part(&self, path: &OccurrencePath) -> Result<soliddraft_document::DocRef, String> {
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
        Ok(HolePick { path: selector.path.clone(), hole, along })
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
                out.push(HolePick { path: pick.path.clone(), hole, along });
            }
        }
        Ok(out)
    }

    /// The parts a screw can meet, with what is needed to look for them.
    fn parts_shown(&self) -> Vec<Shown> {
        let there = self.placed_occurrences().into_iter();
        there
            .filter(|o| o.is_active_leaf() && !o.is_hidden())
            .filter_map(|o| {
                let row = self.table.find(&o.path)?;
                let label = self.label(row);
                Some(Shown { path: o.path, row, world: self.checked_world(row), label })
            })
            .collect()
    }

    /// Follows the axis of the picked hole both ways through the parts shown.
    pub fn screw_line(&mut self, pick: &HolePick) -> Result<ScrewLine, String> {
        self.finish_loading();
        let shown = self.parts_shown();
        let own = shown.iter().find(|s| s.path == pick.path).ok_or("the part is hidden or no longer there")?;
        let bore = self.holes_of(&pick.path)?.get(pick.hole).cloned().ok_or("the hole is no longer there")?;
        let point = own.world.apply(bore.point + bore.direction * ((bore.reach[0] + bore.reach[1]) / 2.0));
        let direction = own.world.rotate(bore.direction).normalize() * if pick.along { 1.0 } else { -1.0 };

        let near: Vec<&Shown> =
            shown.iter().filter(|s| line_meets(&self.placed_bounds(s.row), point, direction, bore.diameter)).collect();
        let mut stops: [Option<(f64, String)>; 2] = [None, None];
        for part in &near {
            let Some(mesh) = self.store.get(self.table.definition(part.row)).mesh.as_deref() else { continue };
            let into = part.world.inverse();
            for (stop, way) in stops.iter_mut().zip([direction, -direction]) {
                let Some((t, leaves)) = first_met(mesh, into.apply(point), into.rotate(way)) else { continue };
                if leaves && part.path != pick.path {
                    return Err(format!("{} is in this hole already.", part.label));
                }
                if stop.as_ref().is_none_or(|(at, _)| t < *at) {
                    *stop = Some((t, part.label.clone()));
                }
            }
        }
        let [ahead, behind] = stops;
        let behind = behind.map(|(t, label)| (-t, label));
        let clear = [behind.as_ref().map_or(f64::NEG_INFINITY, |b| b.0), ahead.as_ref().map_or(f64::INFINITY, |a| a.0)];

        let mut layers: Vec<Layer> = Vec::new();
        let (mut picked, mut unread) = (None, Vec::new());
        for part in &near {
            if self.store.get(self.table.definition(part.row)).kind != DocKind::Part {
                continue;
            }
            // A part whose holes cannot be read is still in the way where its material is.
            let holes = match self.holes_of(&part.path) {
                Ok(holes) => holes,
                Err(why) if part.path == pick.path => return Err(why),
                Err(_) => {
                    unread.push(part.label.clone());
                    continue;
                }
            };
            for (hole, b) in holes.iter().enumerate() {
                let is_picked = part.path == pick.path && hole == pick.hole;
                let Some(found) = met(b, &part.world, point, direction, clear).filter(|_| b.diameter > 0.0) else {
                    continue;
                };
                let layer = self.layer(part, b, found)?;
                if is_picked {
                    picked = Some(layer.clone());
                }
                layers.push(layer);
            }
        }
        layers.sort_by(|a, b| a.from.total_cmp(&b.from).then_with(|| a.path.cmp(&b.path)));
        let picked = picked.and_then(|p| layers.iter().position(|l| *l == p)).ok_or("the hole is no longer there")?;
        // From the picked hole to the first and the last part that touch.
        let touch = |a: &Layer, b: &Layer| b.from - a.to <= TOUCHING;
        let first =
            (1..=picked).rev().take_while(|i| touch(&layers[i - 1], &layers[*i])).last().map_or(picked, |i| i - 1);
        let last =
            (picked + 1..layers.len()).take_while(|i| touch(&layers[i - 1], &layers[*i])).last().unwrap_or(picked);
        Ok(ScrewLine { point, direction, layers, touching: last + 1 - first, ahead, behind, before: first, unread })
    }

    /// Why the head, the washers or the nut of a screw offered have no room where they would
    /// stand, or nothing. The line itself is clear; this looks round it, as wide as they are.
    pub fn screw_room(&self, offer: &Offer, catalogue: &Catalogue) -> Option<String> {
        const ROUND: u32 = 16;
        let line = &offer.line;
        let shown = self.parts_shown();
        for Stand { at, along, across, height, what } in offer.stands(catalogue) {
            let up = line.direction * if along { 1.0 } else { -1.0 };
            let foot = line.at(at) + up * ABOVE;
            let side = up.any_orthonormal_vector();
            let other = up.cross(side);
            for part in shown.iter().filter(|s| line_meets(&self.placed_bounds(s.row), foot, up, across)) {
                let Some(mesh) = self.store.get(self.table.definition(part.row)).mesh.as_deref() else { continue };
                let into = part.world.inverse();
                let stopped = (0..ROUND).any(|i| {
                    let turn = f64::from(i) * std::f64::consts::TAU / f64::from(ROUND);
                    let from = foot + (side * turn.cos() + other * turn.sin()) * (across / 2.0 - ABOVE);
                    first_met(mesh, into.apply(from), into.rotate(up))
                        // Leaving something first, it starts inside it.
                        .is_some_and(|(t, leaves)| leaves || t < height - 2.0 * ABOVE)
                });
                if stopped {
                    return Some(format!("{} leaves no room for {what}.", part.label));
                }
            }
        }
        None
    }

    /// The hole `b` of `part` as the line goes through it.
    fn layer(&mut self, part: &Shown, b: &Bore, found: Met) -> Result<Layer, String> {
        let source = self.shown_part(&part.path)?;
        let document = self.proof_part(&source).map_err(|e| e.message)?;
        let document = document.lock().map_err(|_| "the part is busy")?;
        let name = |face| document.face_ref(face).map_err(|e| e.to_string());
        let Met { way, start, off } = found;
        let at = |t: f64| start + way * t;
        let span = |[a, z]: [f64; 2]| [at(a).min(at(z)), at(a).max(at(z))];
        let [from, to] = span(b.reach);
        let flats = b.flats.iter().map(|f| {
            Ok(Seat { face: name(f.face)?, at: at(f.at), along: f.along == (way > 0.0), under: f.under, room: f.room })
        });
        let thread = b.thread.map(|(size, pitch, reach)| {
            let [from, to] = span(reach);
            ThreadedHole { size, pitch, from, to }
        });
        Ok(Layer {
            path: part.path.clone(),
            label: part.label.clone(),
            from,
            to,
            diameter: b.diameter,
            off,
            open: if way > 0.0 { b.open } else { [b.open[1], b.open[0]] },
            thread,
            wall: name(b.wall)?,
            flats: flats.collect::<Result<_, String>>()?,
        })
    }
}

/// How a hole lies along a line: which way, where its own zero is, and how far off it is.
struct Met {
    way: f64,
    start: f64,
    off: f64,
}

/// How `b`, placed at `world`, lies on the line, when its axis runs along it and it is within
/// the `clear` stretch.
fn met(b: &Bore, world: &Placement, point: DVec3, direction: DVec3, clear: [f64; 2]) -> Option<Met> {
    let (own, axis) = (world.apply(b.point), world.rotate(b.direction));
    let way = axis.dot(direction);
    if way.abs() < 0.9 {
        return None;
    }
    let ends = b.reach.map(|t| own + axis * t - point);
    let off = ends.iter().map(|p| (*p - direction * p.dot(direction)).length()).fold(0.0, f64::max);
    let along = ends.map(|p| p.dot(direction));
    let (low, high) = (along[0].min(along[1]), along[0].max(along[1]));
    if off > b.diameter * OFF_LINE || low < clear[0] - TOUCHING || high > clear[1] + TOUCHING {
        return None;
    }
    let way = way.signum();
    Some(Met { way, start: along[0] - way * b.reach[0], off })
}
