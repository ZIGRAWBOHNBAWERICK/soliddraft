//! Which standard screw goes in a line of holes, and how long it is.
//!
//! The holes are read against two tables: ISO 273's clearance holes and the drill each
//! coarse thread is tapped in. A mark the part carries is taken before either. The length is
//! the next standard one (ISO 888) that goes through what the screw passes and then one
//! diameter into the thread, or through the nut and two pitches out of it.

use glam::DVec3;
use soliddraft_model::hole_wizard::{HoleStandard, HoleType, fastener_tables};
use soliddraft_model::thread::metric;

use super::line::{Layer, ScrewLine};

/// The lengths screws are sold in (ISO 888), as far as the standard screws here go.
pub const LENGTHS: [f64; 29] = [
    4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 55.0, 60.0, 65.0, 70.0, 80.0, 90.0,
    100.0, 110.0, 120.0, 130.0, 140.0, 150.0, 160.0, 180.0, 200.0,
];
/// How near a hole's width must be to a table's to be that hole. The tables' own widths lie
/// a tenth apart at the least.
const SAME: f64 = 0.03;
/// What rounding may take off a width that has to be passed.
const SLACK: f64 = 1e-3;

/// A head or a nut: how much it takes up and what it bears on, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadSize {
    /// The thread's nominal size.
    pub size: f64,
    /// The widest it is, over its corners.
    pub across: f64,
    /// The circle it bears on.
    pub bearing: f64,
    /// How far it stands off what it bears on.
    pub height: f64,
}

/// A plain washer, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WasherSize {
    /// The thread's nominal size.
    pub size: f64,
    /// Its outside diameter.
    pub outside: f64,
    /// How thick it is.
    pub thickness: f64,
}

/// One kind of screw, with its head at every size it comes in.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrewKind {
    /// What names it in code and in calls.
    pub id: String,
    /// What people call it.
    pub title: String,
    /// Its head at each size.
    pub heads: Vec<HeadSize>,
}

/// The screws, nuts and washers there are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalogue {
    /// The first that fits is offered.
    pub screws: Vec<ScrewKind>,
    /// The nuts.
    pub nuts: Vec<HeadSize>,
    /// The washers.
    pub washers: Vec<WasherSize>,
}

/// What holds a screw at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Hold {
    /// The thread of the last hole.
    Thread,
    /// A nut on the far face.
    Nut,
}

/// What the user chose. Everything left out is offered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wishes {
    /// A [`ScrewKind::id`].
    pub kind: Option<String>,
    /// The thread's nominal size.
    pub size: Option<f64>,
    /// What holds it.
    pub hold: Option<Hold>,
    /// The length, one of [`Offer::lengths`].
    pub length: Option<f64>,
    /// A washer under the head.
    pub washer: bool,
    /// A washer under the nut, where there is one.
    pub nut_washer: bool,
    /// The head on the other side from the one offered.
    pub other_side: bool,
}

/// The screw offered for one line.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The line as the screw goes along it.
    pub line: ScrewLine,
    /// A [`ScrewKind::id`].
    pub kind: String,
    /// The thread's nominal size.
    pub size: f64,
    /// What holds it.
    pub hold: Hold,
    /// How long it is under its head.
    pub length: f64,
    /// Every standard length that holds and has room.
    pub lengths: Vec<f64>,
    /// Which flat face of the first part the head side sits on.
    pub(crate) seat: usize,
    /// Which one of the last part the nut sits on.
    pub(crate) far: Option<usize>,
    /// How thick the washer under the head is, when there is one.
    pub washer: Option<f64>,
    /// How thick the washer under the nut is, when there is one.
    pub nut_washer: Option<f64>,
    /// How far the screw goes into the thread, when one holds it.
    pub engaged: Option<f64>,
    /// How much there is between the head's side and the thread or the nut's.
    pub grip: f64,
}

/// The clearance holes of ISO 273 for a size: fine, medium and coarse.
fn clearance(size: f64) -> Option<[f64; 3]> {
    let rows = fastener_tables(HoleStandard::Iso, HoleType::Simple).iter().flat_map(|t| t.sizes.iter());
    let row = rows.into_iter().find(|r| (r.nominal_mm - size).abs() < 1e-9)?;
    Some([row.close_mm, row.normal_mm, row.loose_mm])
}

/// The widths a hole for a coarse thread of this size can have: from the thread's smallest
/// minor diameter to the largest one of class 6H (ISO 965-1).
fn tapped(size: f64) -> Option<[f64; 2]> {
    let pitch = metric(size)?.coarse;
    let least = size - 1.082_532 * pitch;
    let grade_6 = if pitch < 1.0 { 0.433 * pitch - 0.19 * pitch.powf(1.22) } else { 0.23 * pitch.powf(0.7) };
    Some([least, least + grade_6])
}

/// Whether the screw goes through this hole without touching it.
fn passes(layer: &Layer, size: f64) -> bool {
    layer.thread.is_none() && size / 2.0 + layer.off <= layer.diameter / 2.0 + SLACK && layer.open == [true; 2]
}

/// Whether the hole holds the screw by its thread: one marked so, or one of the width such a
/// thread is cut in.
fn holds(layer: &Layer, size: f64) -> bool {
    match layer.thread {
        Some(t) => (t.size - size).abs() < 1e-9 && metric(size).is_some_and(|m| (m.coarse - t.pitch).abs() < 1e-9),
        None => tapped(size).is_some_and(|[low, high]| (low - SAME..=high + SAME).contains(&layer.diameter)),
    }
}

/// One way to hold a screw in the first `parts` holes of a line.
struct Fit {
    /// How likely it is what the holes were made for, zero first.
    rank: u8,
    parts: usize,
    size: f64,
    hold: Hold,
}

/// The ways a screw of these sizes goes in the holes and is held, the likeliest first.
/// `touching` of the parts lie one on the other: a nut holds those together, and a thread
/// holds from wherever it lies ahead.
fn fits(layers: &[Layer], touching: usize, sizes: &[f64]) -> Vec<Fit> {
    let mut out: Vec<Fit> = Vec::new();
    for parts in 1..=layers.len() {
        let (last, before) = (&layers[parts - 1], &layers[..parts - 1]);
        if !last.open[0] {
            break;
        }
        let narrowest = layers[..parts].iter().map(|l| l.diameter).fold(f64::INFINITY, f64::min);
        let near = |a: f64| (a - narrowest).abs() <= SAME;
        let of_clearance = sizes.iter().any(|s| clearance(*s).is_some_and(|c| c.into_iter().any(near)));
        // The first of several parts is one the screw goes through, unless it is marked.
        let may_hold = last.thread.is_some() || parts > 1 || touching == 1;
        let held = out.iter().any(|f| f.hold == Hold::Thread);
        for size in sizes {
            if may_hold && !held && holds(last, *size) && before.iter().all(|l| passes(l, *size)) {
                // One hole right through may be either. The tables tell, and a hole both of
                // them have is a clearance hole, which a nut always holds in.
                let drilled = metric(*size).is_some_and(|m| near(m.coarse_drill)) && !of_clearance;
                let sure = last.thread.is_some() || parts > 1 || !last.open[1] || drilled;
                out.push(Fit { rank: if sure { 0 } else { 2 }, parts, size: *size, hold: Hold::Thread });
            }
            if parts == touching && layers[..parts].iter().all(|l| passes(l, *size)) {
                let made_for = clearance(*size)
                    .is_some_and(|[fine, _, coarse]| (fine - SAME..=coarse + SAME).contains(&narrowest));
                // A hole drawn as wide as the screw leaves it no play, so a smaller one comes first.
                let loose = narrowest - *size > SAME;
                let rank = if made_for {
                    1
                } else if loose {
                    3
                } else {
                    4
                };
                out.push(Fit { rank, parts, size: *size, hold: Hold::Nut });
            }
        }
    }
    // The largest that goes in a hole is the one it was made for.
    out.sort_by(|a, b| a.rank.cmp(&b.rank).then(b.size.total_cmp(&a.size)));
    out
}

fn head(heads: &[HeadSize], size: f64) -> Option<&HeadSize> {
    heads.iter().find(|h| (h.size - size).abs() < 1e-9)
}

/// A number as people write it.
pub(crate) fn said(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl ScrewLine {
    /// The screw for this line as the user wants it, or why there is none, for people.
    pub fn offer(&self, catalogue: &Catalogue, wishes: &Wishes) -> Result<Offer, String> {
        let turned = self.turned();
        // The head goes on the side the hole was picked from, unless only the other side
        // leads to a thread or has room.
        let here = self.on_this_side(catalogue, wishes);
        let there = turned.on_this_side(catalogue, wishes);
        let threaded = |o: &Result<Offer, String>| o.as_ref().is_ok_and(|o| o.hold == Hold::Thread);
        let swap = (here.is_err() && there.is_ok()) || (threaded(&there) && !threaded(&here));
        if swap != wishes.other_side { there } else { here }
    }

    /// The kinds of screw that go here, and the sizes the chosen kind or any goes in.
    pub fn choices(&self, catalogue: &Catalogue, wishes: &Wishes) -> (Vec<String>, Vec<f64>) {
        let goes = |wishes: &Wishes| self.offer(catalogue, wishes).is_ok();
        let kinds = catalogue.screws.iter().map(|k| k.id.clone());
        let any = Wishes { size: None, length: None, ..wishes.clone() };
        let kinds = kinds.filter(|k| goes(&Wishes { kind: Some(k.clone()), ..any.clone() })).collect();
        let sizes = sizes(catalogue).into_iter().filter(|s| goes(&Wishes { size: Some(*s), ..any.clone() })).collect();
        (kinds, sizes)
    }

    fn on_this_side(&self, catalogue: &Catalogue, wishes: &Wishes) -> Result<Offer, String> {
        let mut choices = fits(&self.layers[self.before..], self.touching, &sizes(catalogue));
        choices.retain(|f| {
            wishes.size.is_none_or(|s| (s - f.size).abs() < 1e-9) && wishes.hold.is_none_or(|h| h == f.hold)
        });
        if choices.is_empty() {
            return Err(self.why_none(wishes));
        }
        let mut why = None;
        for Fit { parts, size, hold, .. } in choices {
            for kind in catalogue.screws.iter().filter(|k| wishes.kind.as_ref().is_none_or(|id| *id == k.id)) {
                match self.fitted(catalogue, wishes, kind, parts, size, hold) {
                    Ok(offer) => return Ok(offer),
                    Err(e) => _ = why.get_or_insert(e),
                }
            }
        }
        Err(why.unwrap_or_else(|| "There is no such screw.".into()))
    }

    /// Why no size goes with these holes.
    fn why_none(&self, wishes: &Wishes) -> String {
        let layers = &self.layers[self.before..][..self.touching];
        let odd = layers.iter().filter_map(|l| l.thread).find(|t| metric(t.size).is_none_or(|m| m.coarse != t.pitch));
        if let Some(t) = odd {
            return format!(
                "The thread is M{} x {}, and the standard screws have the coarse pitch.",
                said(t.size),
                said(t.pitch)
            );
        }
        let narrowest = layers.iter().min_by(|a, b| a.diameter.total_cmp(&b.diameter));
        let across = narrowest.map_or(0.0, |l| l.diameter);
        if let Some(size) = wishes.size {
            let held = if wishes.hold == Some(Hold::Thread) { " and holds there" } else { "" };
            return format!("No M{} screw goes through a hole {} mm wide{held}.", said(size), said(across));
        }
        if layers.iter().any(|l| l.open != [true; 2]) {
            return format!(
                "The hole is {} mm wide and closed at its end, and no standard thread is cut in that width.",
                said(across)
            );
        }
        format!("No standard screw goes with a hole {} mm wide.", said(across))
    }

    fn fitted(
        &self,
        catalogue: &Catalogue,
        wishes: &Wishes,
        kind: &ScrewKind,
        n: usize,
        size: f64,
        hold: Hold,
    ) -> Result<Offer, String> {
        let layers = &self.layers[self.before..][..n];
        let (first, last) = (&layers[0], &layers[n - 1]);
        let named = format!("{} M{}", kind.title, said(size));
        let own = head(&kind.heads, size).ok_or_else(|| format!("There is no {named}."))?;
        let washer = |wanted: bool| -> Result<Option<&WasherSize>, String> {
            let there = || catalogue.washers.iter().find(|w| (w.size - size).abs() < 1e-9);
            wanted.then(|| there().ok_or_else(|| format!("There is no washer M{}.", said(size)))).transpose()
        };
        // The outermost face the head bears on all round and has room on. `along` is how the
        // face looks.
        let seat = |layer: &Layer, along: bool, head: &HeadSize, washer: Option<&WasherSize>| {
            let bearing = washer.map_or(head.bearing, |w| w.outside);
            let across = washer.map_or(head.across, |w| w.outside.max(head.across));
            let mut order: Vec<usize> = (0..layer.flats.len()).filter(|i| layer.flats[*i].along == along).collect();
            let outward = |i: &usize| if along { -layer.flats[*i].at } else { layer.flats[*i].at };
            order.sort_by(|a, b| outward(a).total_cmp(&outward(b)));
            order.into_iter().find(|i| {
                let flat = &layer.flats[*i];
                flat.under < bearing - SLACK && flat.room.is_none_or(|room| across <= room + SLACK)
            })
        };
        let no_seat = |layer: &Layer, along: bool, what: &str| {
            if !layer.flats.iter().any(|f| f.along == along) {
                return format!("{} has no flat face round the hole for {what} to sit on.", layer.label);
            }
            format!(
                "{} has no room for {what}: the hole is too wide where it would sit, or what is round it too narrow.",
                layer.label
            )
        };
        let under = washer(wishes.washer)?;
        let head_seat =
            seat(first, false, own, under).ok_or_else(|| no_seat(first, false, &format!("the head of {named}")))?;
        let at = first.flats[head_seat].at;
        let thick = under.map_or(0.0, |w| w.thickness);
        if let Some((back, label)) = &self.behind
            && at - thick - own.height < back - SLACK
        {
            return Err(format!("{label} leaves no room for the head of {named}."));
        }
        let pitch = metric(size).map_or(0.0, |m| m.coarse);
        let clear = self.ahead.as_ref().map_or(f64::INFINITY, |(to, _)| *to);
        // Where the tip must come at the least, where it should, and how far it can.
        let (least, wanted, most, far, below) = match hold {
            Hold::Thread => {
                let [from, to] = last.thread.map_or([last.from, last.to], |t| [t.from, t.to]);
                let closed = !last.open[1] || to < last.to - SLACK;
                let most = if closed { to } else { clear };
                (from + pitch, (from + size).min(to), most, None, None)
            }
            Hold::Nut => {
                let own = head(&catalogue.nuts, size).ok_or_else(|| format!("There is no nut M{}.", said(size)))?;
                let below = washer(wishes.nut_washer)?;
                let nut = format!("a nut M{}", said(size));
                let far = seat(last, true, own, below).ok_or_else(|| no_seat(last, true, &nut))?;
                let top = last.flats[far].at + below.map_or(0.0, |w| w.thickness) + own.height;
                (top, top + 2.0 * pitch, clear, Some(far), below.map(|w| w.thickness))
            }
        };
        let tip = |length: f64| at - thick + length;
        let lengths: Vec<f64> =
            LENGTHS.into_iter().filter(|l| tip(*l) >= least - SLACK && tip(*l) <= most + SLACK).collect();
        let offered = lengths.iter().copied().find(|l| tip(*l) >= wanted - SLACK).or(lengths.last().copied());
        let Some(length) = offered else {
            let needs = least - at + thick;
            return Err(match &self.ahead {
                Some((_, label)) if most == clear => {
                    format!(
                        "{label} is in the way: the screw needs {} mm and there are {}.",
                        said(needs),
                        said(most - at)
                    )
                }
                _ if most.is_finite() => format!(
                    "No standard length fits: it takes more than {} mm and there is room for {}.",
                    said(needs),
                    said(most - at + thick)
                ),
                _ => format!("It takes a screw longer than {} mm.", said(LENGTHS[LENGTHS.len() - 1])),
            });
        };
        let length = match wishes.length {
            Some(l) if lengths.iter().any(|x| (x - l).abs() < 1e-9) => l,
            Some(l) => return Err(format!("A length of {} mm does not hold here or has no room.", said(l))),
            None => length,
        };
        let engaged = (hold == Hold::Thread).then(|| {
            let [from, to] = last.thread.map_or([last.from, last.to], |t| [t.from, t.to]);
            tip(length).min(to) - from
        });
        let end = far.map_or_else(|| last.thread.map_or(last.from, |t| t.from), |far| last.flats[far].at);
        let line = ScrewLine { layers: layers.to_vec(), touching: self.touching.min(n), before: 0, ..self.clone() };
        Ok(Offer {
            line,
            kind: kind.id.clone(),
            size,
            hold,
            length,
            lengths,
            seat: head_seat,
            far,
            washer: under.map(|w| w.thickness),
            nut_washer: below,
            engaged,
            grip: end - at,
        })
    }
}

/// Something that stands on a face round the line: where, which way, how wide and how high.
pub(crate) struct Stand {
    pub at: f64,
    /// Whether it stands along the line, or back from it.
    pub along: bool,
    pub across: f64,
    pub height: f64,
    pub what: &'static str,
}

impl Offer {
    /// What stands on either side: the head and the nut, each on its washer.
    pub(crate) fn stands(&self, catalogue: &Catalogue) -> Vec<Stand> {
        let kind = catalogue.screws.iter().find(|k| k.id == self.kind);
        let wide = |thick: Option<f64>| {
            let washer = catalogue.washers.iter().find(|w| (w.size - self.size).abs() < 1e-9);
            washer.filter(|_| thick.is_some()).map_or(0.0, |w| w.outside)
        };
        let mut out = Vec::new();
        let mut side = |at: f64, along: bool, own: Option<&HeadSize>, washer: Option<f64>, what| {
            let way = if along { 1.0 } else { -1.0 };
            if let Some(thick) = washer {
                out.push(Stand { at, along, across: wide(washer), height: thick, what: "the washer" });
            }
            if let Some(own) = own {
                let at = at + way * washer.unwrap_or(0.0);
                out.push(Stand { at, along, across: own.across, height: own.height, what });
            }
        };
        let own = kind.and_then(|k| head(&k.heads, self.size));
        side(self.line.layers[0].flats[self.seat].at, false, own, self.washer, "the head");
        if let (Some(far), Some(last)) = (self.far, self.line.layers.last()) {
            side(last.flats[far].at, true, head(&catalogue.nuts, self.size), self.nut_washer, "the nut");
        }
        out
    }

    /// The outline of the screw where it would stand, as lines in the assembly: its head, its
    /// tip and two sides.
    pub fn outline(&self, catalogue: &Catalogue) -> Vec<Vec<DVec3>> {
        let kind = catalogue.screws.iter().find(|k| k.id == self.kind);
        let Some(own) = kind.and_then(|k| head(&k.heads, self.size)) else { return Vec::new() };
        let (line, down) = (&self.line, self.line.direction);
        let side = down.any_orthonormal_vector();
        let other = down.cross(side);
        let ring = |at: f64, radius: f64| -> Vec<DVec3> {
            let turn = |i: u32| f64::from(i) * std::f64::consts::TAU / 32.0;
            (0..=32).map(|i| line.at(at) + (side * turn(i).cos() + other * turn(i).sin()) * radius).collect()
        };
        let under = line.layers[0].flats[self.seat].at - self.washer.unwrap_or(0.0);
        let (top, tip) = (under - own.height, under + self.length);
        let (wide, thin) = (own.across / 2.0, self.size / 2.0);
        let mut out = vec![ring(top, wide), ring(under, wide), ring(tip, thin)];
        for way in [side, -side, other, -other] {
            out.push(vec![line.at(top) + way * wide, line.at(under) + way * wide]);
            out.push(vec![line.at(under) + way * thin, line.at(tip) + way * thin]);
        }
        out
    }
}

/// Every size a screw comes in.
fn sizes(catalogue: &Catalogue) -> Vec<f64> {
    let mut all: Vec<f64> = catalogue.screws.iter().flat_map(|k| k.heads.iter().map(|h| h.size)).collect();
    all.sort_by(f64::total_cmp);
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::super::line::{Seat, ThreadedHole};
    use super::*;
    use crate::path::OccurrencePath;
    use glam::DVec3;
    use soliddraft_kernel_api::SurfaceKind;
    use soliddraft_model::{FaceFingerprint, FaceRef, FeatureId, Generator};

    fn face() -> FaceRef {
        FaceRef {
            feature: FeatureId(1),
            label: String::new(),
            generator: Generator::StartCap,
            ordinal: 0,
            of: Default::default(),
            fingerprint: FaceFingerprint {
                surface: SurfaceKind::Plane,
                normal: None,
                centroid: soliddraft_kernel_api::Vec3::ZERO,
                area: 0.0,
            },
        }
    }

    /// A plain hole right through a plate.
    fn plate(from: f64, to: f64, diameter: f64) -> Layer {
        let flat = |at, along| Seat { face: face(), at, along, under: diameter, room: None };
        Layer {
            path: OccurrencePath::root(),
            label: "plate".into(),
            from,
            to,
            diameter,
            off: 0.0,
            open: [true, true],
            thread: None,
            wall: face(),
            flats: vec![flat(from, false), flat(to, true)],
        }
    }

    fn blind(from: f64, to: f64, diameter: f64) -> Layer {
        let whole = plate(from, to, diameter);
        Layer { open: [true, false], flats: whole.flats[..1].to_vec(), ..whole }
    }

    fn line(layers: Vec<Layer>) -> ScrewLine {
        let touching = layers.len();
        ScrewLine {
            point: DVec3::ZERO,
            direction: -DVec3::Z,
            layers,
            touching,
            ahead: None,
            behind: None,
            before: 0,
            unread: Vec::new(),
        }
    }

    /// Hexagon and socket heads, nuts and washers of a few sizes, by their standards.
    fn catalogue() -> Catalogue {
        let size =
            |size, flats: f64, height| HeadSize { size, across: flats * 2.0 / 3f64.sqrt(), bearing: flats, height };
        let round = |size, across, height| HeadSize { size, across, bearing: across, height };
        Catalogue {
            screws: vec![
                ScrewKind {
                    id: "hexagon".into(),
                    title: "Hexagon head screw".into(),
                    heads: vec![size(5.0, 8.0, 3.5), size(6.0, 10.0, 4.0), size(8.0, 13.0, 5.3), size(10.0, 16.0, 6.4)],
                },
                ScrewKind {
                    id: "socket".into(),
                    title: "Socket head screw".into(),
                    heads: vec![
                        round(5.0, 8.5, 5.0),
                        round(6.0, 10.0, 6.0),
                        round(8.0, 13.0, 8.0),
                        round(10.0, 16.0, 10.0),
                    ],
                },
            ],
            nuts: vec![size(5.0, 8.0, 4.7), size(6.0, 10.0, 5.2), size(8.0, 13.0, 6.8), size(10.0, 16.0, 8.4)],
            washers: vec![WasherSize { size: 6.0, outside: 12.0, thickness: 1.6 }],
        }
    }

    fn offered(line: &ScrewLine, wishes: &Wishes) -> (f64, Hold, f64, String) {
        let o = line.offer(&catalogue(), wishes).unwrap();
        (o.size, o.hold, o.length, o.kind)
    }

    #[test]
    fn the_size_and_what_holds_it_are_read_from_the_holes() {
        let any = Wishes::default();
        let hexagon = |size, hold, length| (size, hold, length, "hexagon".to_owned());
        // 6.6 over 5.0 is M6 through a plate into its thread: 10 + 6, and 16 is a length.
        let tapped = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 30.0, 5.0)]);
        assert_eq!(offered(&tapped, &any), hexagon(6.0, Hold::Thread, 16.0));
        // Through two plates a nut holds it: 20 + 5.2 + 2, so 30.
        let through = line(vec![plate(0.0, 10.0, 6.6), plate(10.0, 20.0, 6.6)]);
        assert_eq!(offered(&through, &any), hexagon(6.0, Hold::Nut, 30.0));
        // Washers make it longer: 1.6 + 20 + 1.6 + 5.2 + 2 is over 30.
        let washers = Wishes { washer: true, nut_washer: true, ..any.clone() };
        assert_eq!(offered(&through, &washers), hexagon(6.0, Hold::Nut, 35.0));
        // One hole is what the tables say: 8.5 is the drill of M10, and 9 the clearance of M8.
        assert_eq!(offered(&line(vec![plate(0.0, 12.0, 8.5)]), &any).0, 10.0);
        assert_eq!(offered(&line(vec![plate(0.0, 12.0, 8.5)]), &any).1, Hold::Thread);
        assert_eq!(offered(&line(vec![plate(0.0, 12.0, 9.0)]), &any).0, 8.0);
        assert_eq!(offered(&line(vec![plate(0.0, 12.0, 9.0)]), &any).1, Hold::Nut);
        // A mark is taken before the width.
        let marked = |size, pitch| Layer {
            thread: Some(ThreadedHole { size, pitch, from: 10.0, to: 22.0 }),
            ..blind(10.0, 30.0, 5.1)
        };
        let made = line(vec![plate(0.0, 10.0, 6.6), marked(6.0, 1.0)]);
        assert_eq!(offered(&made, &any), hexagon(6.0, Hold::Thread, 16.0));
        let fine = line(vec![plate(0.0, 10.0, 9.0), marked(8.0, 1.0)]);
        assert!(fine.offer(&catalogue(), &any).unwrap_err().contains("M8 x 1"));
    }

    #[test]
    fn the_head_goes_where_the_screw_can_go_in_and_sits_flat() {
        let any = Wishes::default();
        // Picked from the tapped side, the head still goes on the plate.
        let tapped = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 30.0, 5.0)]);
        let offer = tapped.turned().offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.line.direction, offer.line.layers.len()), (-DVec3::Z, 2));
        // The other side of a plate, when asked for.
        let through = line(vec![plate(0.0, 10.0, 6.6)]);
        let other = Wishes { other_side: true, ..any.clone() };
        assert_eq!(through.offer(&catalogue(), &other).unwrap().line.direction, DVec3::Z);
        // A counterbore of 11 takes the round head of M6 and not the hexagon.
        let mut bored = plate(0.0, 20.0, 6.6);
        bored.flats[0].under = 11.0;
        bored.flats.push(Seat { face: face(), at: 6.5, along: false, under: 6.6, room: Some(11.0) });
        let bored = line(vec![bored]);
        let offer = bored.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.kind.as_str(), offer.size, offer.grip), ("socket", 6.0, 13.5));
        let hexagon = Wishes { kind: Some("hexagon".into()), size: Some(6.0), ..any };
        assert!(bored.offer(&catalogue(), &hexagon).is_err());
    }

    #[test]
    fn the_length_stops_at_what_is_in_the_way() {
        let any = Wishes::default();
        // A thread 4 deep takes 10 + 4 at the most: 12 holds by 2.
        let shallow = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 14.0, 5.0)]);
        let offer = shallow.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.length, offer.engaged), (12.0, Some(2.0)));
        let mut near = line(vec![plate(0.0, 10.0, 6.6)]);
        near.ahead = Some((14.5, "wall".into()));
        assert!(near.offer(&catalogue(), &Wishes { other_side: false, ..any.clone() }).is_ok(), "from the other side");
        near.behind = Some((-2.0, "lid".into()));
        assert!(near.offer(&catalogue(), &any).is_err());
        // A thread further on, past a gap, still holds.
        let mut gap = line(vec![plate(0.0, 10.0, 6.6), blind(15.0, 35.0, 5.0)]);
        gap.touching = 1;
        let offer = gap.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.hold, offer.length), (Hold::Thread, 25.0));
    }
}
