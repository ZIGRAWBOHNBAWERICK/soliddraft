//! Which standard screw goes in a line of holes, and how long it is.
//!
//! The holes are read against two tables: ISO 273's clearance holes and the drill each
//! coarse thread is tapped in. A mark the part carries is taken before either. The length is
//! the next standard one (ISO 888) that goes through what the screw passes and then one
//! diameter into the thread, or through the nut and two pitches out of it. A screw is only
//! offered where the whole of it has room ([`super::solid`]): beside the parts, and beside the
//! screws put in with it.

use std::sync::Arc;

use glam::{DVec2, DVec3};
use soliddraft_model::hole_wizard::{HoleStandard, HoleType, fastener_tables};
use soliddraft_model::thread::metric;

use super::line::{HolePick, Layer, ScrewLine};
use super::solid::{Rod, Solid};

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
/// Axes this near are one: a screw is centred on the hole its head sits on and is in the thread too.
const ONE_AXIS: f64 = 0.01;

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
    /// Whose hole it is centred on: the one its head sits on, or the thread's where that is off it.
    pub(crate) centre: usize,
    /// All of it as it stands along the line.
    pub(crate) rods: Vec<Rod>,
    /// How thick the washer under the head is, when there is one.
    pub washer: Option<f64>,
    /// How thick the washer under the nut is, when there is one.
    pub nut_washer: Option<f64>,
    /// How far the screw goes into the thread, when one holds it.
    pub engaged: Option<f64>,
    /// How much there is between the head's side and the thread or the nut's.
    pub grip: f64,
    /// The inch thread its last hole could be drilled for as well, where only the width says.
    pub or_inch: Option<&'static str>,
}

/// What a hole of a placement gets.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    /// This screw.
    Screw(Box<Offer>),
    /// None of its own: a screw of the same placement goes through it.
    Same,
    /// None, and why, for people.
    None(String),
}

/// The screws of one placement, in the order the holes were picked. Each has room beside the
/// ones before it, and holes on one line that one screw goes through get that one.
pub fn arrange<'a>(
    holes: impl Iterator<Item = (&'a HolePick, &'a Result<ScrewLine, String>, Wishes)>,
    catalogue: &Catalogue,
) -> Vec<Given> {
    let mut out: Vec<Given> = Vec::new();
    for (pick, line, wishes) in holes {
        let there: Vec<&Offer> = out.iter().filter_map(Given::screw).collect();
        let given = if there.iter().any(|o| o.goes_through(pick)) {
            Given::Same
        } else {
            let offer = line.as_ref().map_err(Clone::clone).and_then(|l| l.among(&there).offer(catalogue, &wishes));
            offer.map_or_else(Given::None, |offer| Given::Screw(Box::new(offer)))
        };
        out.push(given);
    }
    out
}

impl Given {
    /// The screw, when it gets one.
    pub fn screw(&self) -> Option<&Offer> {
        match self {
            Given::Screw(offer) => Some(offer),
            _ => None,
        }
    }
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

/// Whether a screw about `axis` goes through this hole without touching it.
fn passes(layer: &Layer, size: f64, axis: DVec2) -> bool {
    layer.thread.is_none()
        && size / 2.0 + layer.off_from(axis) <= layer.diameter / 2.0 + SLACK
        && layer.open == [true; 2]
}

/// Whether the hole holds the screw by its thread: one marked so, or one of the width such a
/// thread is cut in.
fn holds(layer: &Layer, size: f64) -> bool {
    match &layer.thread {
        Some(t) => {
            t.metric && (t.size - size).abs() < 1e-9 && metric(size).is_some_and(|m| (m.coarse - t.pitch).abs() < 1e-9)
        }
        None => tapped(size).is_some_and(|[low, high]| (low - SAME..=high + SAME).contains(&layer.diameter)),
    }
}

/// The inch thread (ASME B1.1) this width is drilled for, when it is nearer to that drill than to
/// the metric one of `size`.
fn inch_drill(width: f64, size: f64) -> Option<&'static str> {
    let off = metric(size).map_or(f64::INFINITY, |m| (m.coarse_drill - width).abs());
    let rows = fastener_tables(HoleStandard::AnsiInch, HoleType::StraightTap).iter().flat_map(|t| t.sizes.iter());
    let drills = rows.filter_map(|r| Some((r.name, (r.tap_drill_mm? - width).abs())));
    let nearest = drills.min_by(|a, b| a.1.total_cmp(&b.1))?;
    (nearest.1 <= SAME && nearest.1 < off).then_some(nearest.0)
}

/// One way to hold a screw in some holes of a line.
struct Fit {
    /// How likely it is what the holes were made for, zero first.
    rank: u8,
    /// The holes it goes through, in order.
    through: Vec<usize>,
    /// The one of them it is centred on.
    centre: usize,
    size: f64,
    hold: Hold,
}

/// The ways a screw of this size goes in the holes and is held. A nut holds together what lies
/// one on the other, and a thread holds from wherever it lies ahead. A part whose hole the head
/// falls through stands round the joint, or keeps its parts apart: it is no part of it.
fn fits(line: &ScrewLine, size: f64, own: &HeadSize, sizes: &[f64]) -> Vec<Fit> {
    let layers = &line.layers;
    let holds_the_head = |i: &usize| layers[*i].diameter / 2.0 - layers[*i].off() < own.bearing / 2.0 - SLACK;
    let touching = line.touching();
    let order: Vec<usize> = (touching.start..layers.len()).filter(holds_the_head).collect();
    let touching = order.iter().filter(|i| touching.contains(i)).count();
    let mut out: Vec<Fit> = Vec::new();
    for parts in 1..=order.len() {
        let through = &order[..parts];
        let (first, last, before) = (&layers[through[0]], &layers[through[parts - 1]], &through[..parts - 1]);
        if !last.open[0] {
            break;
        }
        if !through.contains(&line.picked) {
            continue;
        }
        let narrowest = through.iter().map(|i| layers[*i].diameter).fold(f64::INFINITY, f64::min);
        let near = |a: f64| (a - narrowest).abs() <= SAME;
        let of_clearance = sizes.iter().any(|s| clearance(*s).is_some_and(|c| c.into_iter().any(near)));
        // The first of several parts is one the screw goes through, unless it is marked.
        let may_hold = last.thread.is_some() || parts > 1 || touching == 1;
        // A thread leaves no play, so a screw is where the thread is.
        let centre = if first.middle().distance(last.middle()) > ONE_AXIS { parts - 1 } else { 0 };
        let axis = layers[through[centre]].middle();
        if may_hold && holds(last, size) && before.iter().all(|i| passes(&layers[*i], size, axis)) {
            // One hole right through may be either. The tables tell, and a hole both of
            // them have is a clearance hole, which a nut always holds in.
            let drilled = metric(size).is_some_and(|m| near(m.coarse_drill)) && !of_clearance;
            let sure = last.thread.is_some() || parts > 1 || (!last.open[1] && !last.end_unknown) || drilled;
            out.push(Fit {
                rank: if sure { 0 } else { 2 },
                through: through.to_vec(),
                centre,
                size,
                hold: Hold::Thread,
            });
        }
        if parts == touching && through.iter().all(|i| passes(&layers[*i], size, first.middle())) {
            let made_for =
                clearance(size).is_some_and(|[fine, _, coarse]| (fine - SAME..=coarse + SAME).contains(&narrowest));
            // A hole drawn as wide as the screw leaves it no play, so a smaller one comes first.
            let loose = narrowest - size > SAME;
            let rank = if made_for {
                1
            } else if loose {
                3
            } else {
                4
            };
            out.push(Fit { rank, through: through.to_vec(), centre: 0, size, hold: Hold::Nut });
        }
    }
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

    /// The same line with the screws `there` standing beside it.
    pub fn among(&self, there: &[&Offer]) -> ScrewLine {
        let mut line = self.clone();
        let reach = self.layers[self.picked].diameter * super::line::ROUND;
        for offer in there {
            let placed = |p: DVec3| {
                let (across, down) = (offer.line.side, offer.line.direction);
                self.seen(offer.line.point + across * p.x + down.cross(across) * p.y + down * p.z)
            };
            let triangles = offer.rods.iter().flat_map(Rod::drawn).map(|t| (t.map(placed), 0.0));
            line.around.extend(Solid::near("Another of these screws".into(), triangles, reach).map(Arc::new));
        }
        line
    }

    fn on_this_side(&self, catalogue: &Catalogue, wishes: &Wishes) -> Result<Offer, String> {
        let sizes = sizes(catalogue);
        let mut choices: Vec<(Fit, &ScrewKind)> = Vec::new();
        for kind in catalogue.screws.iter().filter(|k| wishes.kind.as_ref().is_none_or(|id| *id == k.id)) {
            for own in kind.heads.iter().filter(|h| wishes.size.is_none_or(|s| (s - h.size).abs() < 1e-9)) {
                choices.extend(fits(self, own.size, own, &sizes).into_iter().map(|fit| (fit, kind)));
            }
        }
        choices.retain(|(f, _)| wishes.hold.is_none_or(|h| h == f.hold));
        // The largest that goes in a hole is the one it was made for. Where that has no room, a
        // smaller one is for the user to choose.
        choices.sort_by(|(a, _), (b, _)| a.rank.cmp(&b.rank).then(b.size.total_cmp(&a.size)));
        let Some(size) = choices.first().map(|(f, _)| f.size) else {
            return Err(self.why_none(catalogue, wishes));
        };
        let mut why = None;
        for (fit, kind) in choices.iter().filter(|(f, _)| f.size == size) {
            match self.fitted(catalogue, wishes, kind, fit) {
                Ok(offer) => return Ok(offer),
                Err(e) => _ = why.get_or_insert(e),
            }
        }
        Err(why.unwrap_or_else(|| "There is no such screw.".into()))
    }

    /// Why no size goes with these holes.
    fn why_none(&self, catalogue: &Catalogue, wishes: &Wishes) -> String {
        let layers = &self.layers[self.touching()];
        let narrowest = layers.iter().map(|l| l.diameter).fold(f64::INFINITY, f64::min);
        let picked = self.layers[self.picked].diameter;
        // No head of the sizes that go on along the line would sit on the picked part.
        let mut heads = catalogue.screws.iter().flat_map(|k| &k.heads).filter(|h| h.size < narrowest * 1.3);
        if narrowest < picked && heads.all(|h| h.bearing <= picked) {
            return format!("No standard screw goes with a hole {} mm wide.", said(picked));
        }
        let coarse = |size: f64| metric(size).map(|m| m.coarse);
        let odd = layers.iter().filter_map(|l| l.thread.as_ref());
        if let Some(t) = odd.clone().find(|t| !t.metric) {
            return format!("The thread is {}, and the standard screws here are metric.", t.name);
        }
        if let Some(t) = odd.clone().find(|t| coarse(t.size) != Some(t.pitch)) {
            return format!(
                "The thread is M{} x {}, and the standard screws have the coarse pitch.",
                said(t.size),
                said(t.pitch)
            );
        }
        let off = layers.iter().map(Layer::off).fold(0.0, f64::max);
        if off > ONE_AXIS && wishes.size.is_none() {
            return format!("The holes are {} mm off one line, and no standard screw goes through them.", said(off));
        }
        if let Some(size) = wishes.size {
            let held = if wishes.hold == Some(Hold::Thread) { " and holds there" } else { "" };
            return format!("No M{} screw goes through a hole {} mm wide{held}.", said(size), said(narrowest));
        }
        if layers.iter().any(|l| l.end_unknown) {
            return format!(
                "The hole is {} mm wide, and it is not known whether it goes through: the face at its end could not be read.",
                said(narrowest)
            );
        }
        if layers.iter().any(|l| l.open != [true; 2]) {
            return format!(
                "The hole is {} mm wide and closed at its end, and no standard thread is cut in that width.",
                said(narrowest)
            );
        }
        format!("No standard screw goes with a hole {} mm wide.", said(narrowest))
    }

    /// The first thing one of the rods runs into.
    fn in_the_way(&self, rods: &[Rod]) -> Option<&str> {
        self.around.iter().find(|solid| rods.iter().any(|rod| solid.meets(rod))).map(|solid| solid.label.as_str())
    }

    fn fitted(&self, catalogue: &Catalogue, wishes: &Wishes, kind: &ScrewKind, fit: &Fit) -> Result<Offer, String> {
        let (size, hold) = (fit.size, fit.hold);
        // The line as this screw goes along it: about its own axis, through its own parts.
        let picked = fit.through.iter().position(|i| *i == self.picked).unwrap_or(0);
        let layers = fit.through.iter().map(|i| self.layers[*i].clone()).collect();
        let line = ScrewLine { layers, picked, ..self.clone() }.moved(self.layers[fit.through[fit.centre]].middle());
        let (first, last) = (&line.layers[0], &line.layers[line.layers.len() - 1]);
        let named = format!("{} M{}", kind.title, said(size));
        let own = head(&kind.heads, size).ok_or_else(|| format!("There is no {named}."))?;
        let washer = |wanted: bool| -> Result<Option<&WasherSize>, String> {
            let there = || catalogue.washers.iter().find(|w| (w.size - size).abs() < 1e-9);
            wanted.then(|| there().ok_or_else(|| format!("There is no washer M{}.", said(size)))).transpose()
        };
        // The outermost face the head bears on all round and has room on. A washer does not
        // bridge a hole the head would fall in. `along` is how the face looks.
        let seat = |layer: &Layer, along: bool, head: &HeadSize, washer: Option<&WasherSize>| {
            let (off, across) = (layer.off(), washer.map_or(head.across, |w| w.outside.max(head.across)));
            let mut order: Vec<usize> = (0..layer.flats.len()).filter(|i| layer.flats[*i].along == along).collect();
            let outward = |i: &usize| if along { -layer.flats[*i].at } else { layer.flats[*i].at };
            order.sort_by(|a, b| outward(a).total_cmp(&outward(b)));
            order.into_iter().find(|i| {
                let flat = &layer.flats[*i];
                flat.under / 2.0 + off < head.bearing / 2.0 - SLACK
                    && flat.room.is_none_or(|room| across / 2.0 + off <= room / 2.0 + SLACK)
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
        let no_room = |label: &str, what: &str| format!("{label} leaves no room for {what}.");

        let under = washer(wishes.washer)?;
        let the_head = format!("the head of {named}");
        let head_seat = seat(first, false, own, under).ok_or_else(|| no_seat(first, false, &the_head))?;
        let at = first.flats[head_seat].at;
        let thick = under.map_or(0.0, |w| w.thickness);
        let top = at - thick;
        let mut rods = vec![Rod { from: top - own.height, to: top, radius: own.across / 2.0 }];
        rods.extend(under.map(|w| Rod { from: top, to: at, radius: w.outside / 2.0 }));
        if let Some(label) = line.in_the_way(&rods) {
            return Err(no_room(label, &the_head));
        }

        let pitch = metric(size).map_or(0.0, |m| m.coarse);
        // Where the tip must come at the least, where it should, and how far it can.
        let (least, wanted, most, far, below) = match hold {
            Hold::Thread => {
                let [from, to] = last.threaded();
                let closed = !last.open[1] || to < last.core.at[1] - SLACK;
                (from + pitch, (from + size).min(to), if closed { to } else { f64::INFINITY }, None, None)
            }
            Hold::Nut => {
                let own = head(&catalogue.nuts, size).ok_or_else(|| format!("There is no nut M{}.", said(size)))?;
                let below = washer(wishes.nut_washer)?;
                let nut = format!("a nut M{}", said(size));
                let far = seat(last, true, own, below).ok_or_else(|| no_seat(last, true, &nut))?;
                let on = last.flats[far].at;
                let foot = on + below.map_or(0.0, |w| w.thickness);
                let mut held = vec![Rod { from: foot, to: foot + own.height, radius: own.across / 2.0 }];
                held.extend(below.map(|w| Rod { from: on, to: foot, radius: w.outside / 2.0 }));
                if let Some(label) = line.in_the_way(&held) {
                    return Err(no_room(label, &nut));
                }
                rods.extend(held);
                let end = foot + own.height;
                (end, end + 2.0 * pitch, f64::INFINITY, Some(far), below.map(|w| w.thickness))
            }
        };
        // The shank down to its tip. In the thread that holds it, it is as wide as the drilled hole:
        // what is over that is the thread.
        let shank = |tip: f64| {
            let rod = |from: f64, to: f64, width: f64| Rod { from, to: to.min(tip), radius: width / 2.0 };
            match hold {
                Hold::Nut => vec![rod(top, tip, size)],
                Hold::Thread => {
                    let [from, to] = last.cut();
                    vec![
                        rod(top, from, size),
                        rod(from.max(top), to, last.core.width.min(size)),
                        rod(to.max(top), tip, size),
                    ]
                }
            }
        };
        let (mut lengths, mut stopped) = (Vec::new(), None);
        for length in LENGTHS.into_iter().filter(|l| top + l >= least - SLACK && top + l <= most + SLACK) {
            // What stops one stops every longer one.
            stopped = line.in_the_way(&shank(top + length));
            if stopped.is_some() {
                break;
            }
            lengths.push(length);
        }
        let offered = lengths.iter().copied().find(|l| top + l >= wanted - SLACK).or(lengths.last().copied());
        let Some(length) = offered else {
            let needs = said(least - top);
            return Err(match stopped {
                Some(label) => format!("{label} is in the way: {named} has to be over {needs} mm long to hold."),
                None if most.is_finite() => format!(
                    "No standard length fits: it takes more than {needs} mm and there is room for {}.",
                    said(most - top)
                ),
                None => format!("It takes a screw longer than {} mm.", said(LENGTHS[LENGTHS.len() - 1])),
            });
        };
        let length = match wishes.length {
            Some(l) if lengths.iter().any(|x| (x - l).abs() < 1e-9) => l,
            Some(l) => return Err(format!("A length of {} mm does not hold here or has no room.", said(l))),
            None => length,
        };
        rods.extend(shank(top + length).into_iter().filter(|rod| rod.to > rod.from));
        let [from, to] = last.threaded();
        let engaged = (hold == Hold::Thread).then(|| (top + length).min(to) - from.max(top));
        let end = far.map_or(from.max(at), |far| last.flats[far].at);
        let unmarked = hold == Hold::Thread && last.thread.is_none();
        let or_inch = unmarked.then(|| inch_drill(last.core.width, size)).flatten();
        Ok(Offer {
            kind: kind.id.clone(),
            size,
            hold,
            length,
            lengths,
            seat: head_seat,
            far,
            centre: fit.centre,
            rods,
            washer: under.map(|w| w.thickness),
            nut_washer: below,
            engaged,
            grip: end - at,
            or_inch,
            line,
        })
    }
}

impl Offer {
    /// Whether the screw goes through this hole, or into it.
    pub fn goes_through(&self, pick: &HolePick) -> bool {
        self.line.layers.iter().any(|l| (&l.path, l.hole) == (&pick.path, pick.hole))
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
    use super::super::bores::Core;
    use super::super::line::{Seat, ThreadedHole};
    use super::super::solid::tests::block;
    use super::*;
    use crate::path::OccurrencePath;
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
            axis: [DVec2::ZERO; 2],
            open: [true, true],
            end_unknown: false,
            thread: None,
            hole: 0,
            core: Core { width: diameter, at: [from, to], leads: [from, to] },
            wall: face(),
            flats: vec![flat(from, false), flat(to, true)],
        }
    }

    fn blind(from: f64, to: f64, diameter: f64) -> Layer {
        let whole = plate(from, to, diameter);
        Layer { open: [true, false], flats: whole.flats[..1].to_vec(), ..whole }
    }

    /// A hole of 5 whose core starts 8 deep, under a counterbore of 11.
    fn counterbored(from: f64) -> Layer {
        let mut whole = blind(from, from + 20.0, 5.0);
        whole.flats[0].under = 11.0;
        whole.flats.push(Seat { face: face(), at: from + 8.0, along: false, under: 5.0, room: Some(11.0) });
        whole.core = Core { width: 5.0, at: [from + 8.0, from + 20.0], leads: [from + 8.0, from + 20.0] };
        whole
    }

    fn line(layers: Vec<Layer>) -> ScrewLine {
        ScrewLine {
            point: DVec3::ZERO,
            direction: -DVec3::Z,
            side: DVec3::X,
            layers,
            picked: 0,
            around: Vec::new(),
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
        let marked = |size, pitch, name: &str, metric| Layer {
            thread: Some(ThreadedHole { size, pitch, from: 10.0, to: 22.0, name: name.into(), metric }),
            ..blind(10.0, 30.0, 5.1)
        };
        let made = line(vec![plate(0.0, 10.0, 6.6), marked(6.0, 1.0, "M6x1-6H", true)]);
        assert_eq!(offered(&made, &any), hexagon(6.0, Hold::Thread, 16.0));
        let why = |thread| line(vec![plate(0.0, 10.0, 9.0), thread]).offer(&catalogue(), &any).unwrap_err();
        assert!(why(marked(8.0, 1.0, "M8x1-6H", true)).contains("M8 x 1"));
        // An inch thread is called what it is, also one as wide as a metric one.
        for size in [6.35, 8.0] {
            assert!(why(marked(size, 1.25, "1/4-20 UNC-2B", false)).contains("1/4-20 UNC-2B"));
        }
        // By its width alone 5.105 is a hole for M6 and for 1/4-20, and the offer says so.
        let or_inch = |width| {
            let taken = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 30.0, width)]).offer(&catalogue(), &any).unwrap();
            (taken.size, taken.or_inch)
        };
        assert_eq!(or_inch(5.105), (6.0, Some("1/4-20")));
        assert_eq!(or_inch(5.0), (6.0, None));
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
        let hexagon = Wishes { kind: Some("hexagon".into()), size: Some(6.0), ..any.clone() };
        assert!(bored.offer(&catalogue(), &hexagon).is_err());
        // A washer of 12 has no room in it and does not bridge it.
        assert!(bored.on_this_side(&catalogue(), &Wishes { washer: true, ..any.clone() }).is_err());
        // A housing round the joint is no part of it.
        let inside = line(vec![plate(-5.0, 40.0, 50.0), plate(0.0, 10.0, 6.6), blind(10.0, 30.0, 5.0)]);
        let offer = ScrewLine { picked: 1, ..inside.clone() }.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.length, offer.line.layers.len()), (16.0, 2));
        assert!(inside.offer(&catalogue(), &any).is_err(), "its own hole takes none");
    }

    /// A hole whose far end could not be read is taken for neither: no screw goes through it, and
    /// the refusal does not call it closed.
    #[test]
    fn a_hole_with_an_end_that_could_not_be_read_is_not_called_closed() {
        let any = Wishes::default();
        let unknown = |width| line(vec![Layer { end_unknown: true, ..blind(0.0, 20.0, width) }]);
        let refused = unknown(6.6).offer(&catalogue(), &any).unwrap_err();
        assert!(refused.contains("not known whether it goes through"), "{refused}");
        assert!(line(vec![blind(0.0, 20.0, 6.6)]).offer(&catalogue(), &any).unwrap_err().contains("closed at its end"));
        // One of a thread's width still holds a screw, which ends before the end of the hole.
        let held = unknown(5.0).offer(&catalogue(), &any).unwrap();
        assert!(held.hold == Hold::Thread && held.length <= 20.0, "{held:?}");
    }

    #[test]
    fn a_screw_is_where_its_thread_is() {
        let shifted = |layer: Layer, x| Layer { axis: [DVec2::new(x, 0.0); 2], ..layer };
        let offered = |second| line(vec![plate(0.0, 10.0, 6.6), second]).offer(&catalogue(), &Wishes::default());
        let threaded = offered(shifted(blind(10.0, 30.0, 5.0), 0.25)).unwrap();
        assert_eq!((threaded.centre, threaded.line.point), (1, DVec3::X * 0.25));
        // A nut goes with the screw, and that with the hole of its head.
        let nut = offered(shifted(plate(10.0, 20.0, 6.6), 0.25)).unwrap();
        assert_eq!((nut.centre, nut.line.point), (0, DVec3::ZERO));
        assert!(offered(shifted(plate(10.0, 20.0, 6.6), 1.0)).unwrap_err().contains("1 mm off"));
    }

    #[test]
    fn the_length_stops_at_what_is_in_the_way() {
        let any = Wishes::default();
        // A thread 4 deep takes 10 + 4 at the most: 12 holds by 2.
        let shallow = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 14.0, 5.0)]);
        let offer = shallow.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.length, offer.engaged), (12.0, Some(2.0)));
        // Under a counterbore the thread starts at its floor.
        let sunk = line(vec![counterbored(0.0)]).offer(&catalogue(), &any).unwrap();
        assert_eq!((sunk.kind.as_str(), sunk.length, sunk.engaged, sunk.grip), ("socket", 6.0, Some(6.0), 0.0));
        let below = line(vec![plate(0.0, 10.0, 6.6), counterbored(10.0)]).offer(&catalogue(), &any).unwrap();
        assert_eq!((below.length, below.engaged), (25.0, Some(7.0)));
        // A wall ahead leaves the head room and not the nut, and a lid behind neither.
        let mut near = line(vec![plate(0.0, 10.0, 6.6)]);
        near.around.push(block("wall", [-20.0, -20.0, 14.5], [20.0, 20.0, 30.0]).into());
        assert_eq!(near.offer(&catalogue(), &any).unwrap().line.direction, DVec3::Z, "from the other side");
        near.around.push(block("lid", [-20.0, -20.0, -9.0], [20.0, 20.0, -2.0]).into());
        assert!(near.offer(&catalogue(), &any).unwrap_err().contains("lid leaves no room"));
        // What stands beside the axis stops the shank: 16 would go 2 into it.
        let mut narrow = line(vec![plate(0.0, 10.0, 6.6), plate(10.0, 14.0, 5.0)]);
        narrow.around.push(block("pin", [2.5, -5.0, 14.0], [20.0, 5.0, 24.0]).into());
        let offer = narrow.on_this_side(&catalogue(), &any).unwrap();
        assert_eq!((offer.length, offer.engaged, offer.lengths.as_slice()), (12.0, Some(2.0), &[12.0][..]));
        // Beside the hole it leaves room for the narrower head only.
        let mut beside = line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 30.0, 5.0)]);
        beside.around.push(block("wall", [5.4, -20.0, -30.0], [9.0, 20.0, 0.0]).into());
        assert_eq!(offered(&beside, &any), (6.0, Hold::Thread, 16.0, "socket".to_owned()));
        // A second screw in the same line stands where the first one is.
        let first = tapped().offer(&catalogue(), &any).unwrap();
        assert!(tapped().among(&[&first]).offer(&catalogue(), &any).unwrap_err().contains("these screws"));
        // A thread further on, past a gap, still holds.
        let gap = line(vec![plate(0.0, 10.0, 6.6), blind(15.0, 35.0, 5.0)]);
        let offer = gap.offer(&catalogue(), &any).unwrap();
        assert_eq!((offer.hold, offer.length), (Hold::Thread, 25.0));
    }

    /// A clearance plate on a tapped block.
    fn tapped() -> ScrewLine {
        line(vec![plate(0.0, 10.0, 6.6), blind(10.0, 30.0, 5.0)])
    }
}
