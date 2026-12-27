//! Where a rib's ends go.
//!
//! A rib runs on from each drawn end to the first thing its line meets. A wall that takes in
//! the whole end hides it: the end lies between the wall's two sides, so the rib fills the room
//! up to the wall's own face, whatever shape that has, and nothing of it comes out behind.
//! Over or round anything that takes in less, the rib ends there with a face of its own.

use soliddraft_kernel_api::{
    BodyId, BooleanOp, Extrude, KernelError, KernelResult, Loop, NOTHING_LEFT, OpResult, Plane, Point2, Vec3,
};

use super::apart::{Gap, gap};
use super::build::{Site, Spot, Work, rectangle, refuse};
use super::lean;
use super::outline::tidy;

/// Nearer than this, two places along the line are one, in millimetres.
const TOUCH: f64 = 1e-6;
/// How far from the wall's sides an end drawn inside it must lie to stay where it is.
const EDGE: f64 = 0.01;
/// The half width of the blade that looks along the line.
const BLADE: f64 = 0.02;

/// A rib's centre line and size.
pub(super) struct RibLine {
    pub from: Point2,
    pub along: Point2,
    pub length: f64,
    pub foot: f64,
    pub height: f64,
}

/// How one end of a rib is made.
#[derive(Clone, Copy, Debug)]
enum End {
    /// Square to the line, this far past its drawn point.
    Square { beyond: f64, hidden: bool },
    /// Cut off inside a wall along a plane that looks out of the rib.
    Along(Plane),
}

impl End {
    fn hidden(self) -> bool {
        !matches!(self, End::Square { hidden: false, .. })
    }
}

/// A stretch along the line: where it begins and ends.
type Stretch = (f64, f64);

impl RibLine {
    /// Its foot between two places along the line, measured from its first point.
    fn outline(&self, start: f64, end: f64) -> Loop {
        rectangle((start, end), (-self.foot / 2.0, self.foot / 2.0))
    }

    /// The rib from its first drawn point to its second, or on into the walls.
    pub fn build(&self, site: &Site, work: &mut Work<'_>, into_walls: bool) -> KernelResult<(OpResult, [bool; 2])> {
        let drawn = End::Square { beyond: 0.0, hidden: false };
        let run = site.direction(self.along);
        // Past the part both ways, whatever the ends lean.
        let past = 10.0 + 2.0 * lean(site.draft, self.height);
        let (low, high) = self.reach(site, work, run)?;
        let whole = (low - past, high + past);
        let ends = if into_walls { self.ends(site, work, run, whole)? } else { [drawn; 2] };

        let place = |end: usize| match (ends[end], end) {
            (End::Square { beyond, .. }, 0) => -beyond,
            (End::Square { beyond, .. }, _) => self.length + beyond,
            (End::Along(_), 0) => whole.0,
            (End::Along(_), _) => whole.1,
        };
        let outline = self.outline(place(0), place(1));
        let mut made = work.taper(site, self.spot(), outline, Vec::new(), (0.0, self.height), "rib")?;
        for (i, end) in ends.iter().enumerate() {
            let End::Along(plane) = end else { continue };
            let size = 2.0 * (whole.1 - whole.0 + self.height + self.foot);
            made.body = cut_off(work, made.body, plane, size, &format!("rib.end{i}"))?;
        }
        Ok((made, ends.map(End::hidden)))
    }

    fn spot(&self) -> Spot {
        Spot::new(self.from, self.along)
    }

    /// How far the part and the drawn line reach along the line.
    fn reach(&self, site: &Site, work: &Work<'_>, run: Vec3) -> KernelResult<Stretch> {
        let bounds = work.kernel().topology(work.body)?.bbox;
        let first = site.at(self.from, 0.0);
        let (a, b) = (bounds.min, bounds.max);
        let pick = |i: usize, bit: usize, a: f64, b: f64| if i >> bit & 1 == 0 { a } else { b };
        let corner = |i: usize| Vec3::new(pick(i, 0, a.x, b.x), pick(i, 1, a.y, b.y), pick(i, 2, a.z, b.z));
        let reaches = (0..8).map(|i| (corner(i) - first).dot(run));
        Ok(reaches.fold((0.0, self.length), |(low, high), reach| (low.min(reach), high.max(reach))))
    }

    /// Finds what each end meets.
    ///
    /// A thin blade along the line, as high as the rib, shows the material on it and the open
    /// stretches between. The rib's whole bar with the part taken out shows which of those
    /// stretches hang together beside or above the material. Where the open room before the
    /// first wall and the room behind it are apart, the wall takes in the whole end.
    fn ends(&self, site: &Site, work: &mut Work<'_>, run: Vec3, whole: Stretch) -> KernelResult<[End; 2]> {
        let kernel = work.kernel();
        let origin = site.at(self.from, 0.0).dot(run);
        let stretches = |body: BodyId| -> KernelResult<Vec<Stretch>> {
            let ends = kernel.piece_ends(body, run)?;
            Ok(ends.into_iter().map(|[low, high]| (low.dot(run) - origin, high.dot(run) - origin)).collect())
        };

        let nothing = Ok([End::Square { beyond: 0.0, hidden: false }; 2]);
        let outline = self.outline(whole.0, whole.1);
        let bar = work.taper(site, self.spot(), outline, Vec::new(), (0.0, self.height), "rib.reach")?.body;
        // The part itself is large, so it is asked once. All else is told from what lies in the bar.
        let Some(inside) = work.apart(BooleanOp::Intersect, bar, work.body, "rib.inside")? else {
            work.used(bar);
            return nothing;
        };
        let half = BLADE.min((self.foot / 2.0 - lean(site.draft, self.height)) / 2.0);
        let blade = rectangle((whole.0 + 5.0, whole.1 - 5.0), (-half, half));
        let blade = work.leaning(site, self.spot(), (blade, Vec::new()), (0.0, self.height), 0.0, "rib.blade")?.body;
        let Some(met) = work.apart(BooleanOp::Intersect, blade, inside, "rib.met")? else {
            [blade, inside, bar].into_iter().for_each(|body| work.used(body));
            return nothing;
        };
        let open = work.apart(BooleanOp::Subtract, blade, inside, "rib.open")?.ok_or_else(no_ends)?;
        work.used(blade);
        let (material, rooms) = (stretches(met)?, stretches(open)?);
        work.used(met);

        // Places as each end sees them: from its drawn point on out.
        let seen = |way: usize, (low, high): Stretch| {
            if way == 0 { (-high, -low) } else { (low - self.length, high - self.length) }
        };
        let wall = |way: usize| {
            let ahead = material.iter().map(|at| seen(way, *at)).filter(|(_, high)| *high > -TOUCH);
            ahead.min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let walls = [wall(0), wall(1)];
        let before = |way: usize, room: Stretch, wall: Stretch| seen(way, room).0 < wall.0 - TOUCH;
        let behind = |way: usize, room: Stretch, wall: Stretch| seen(way, room).1 > wall.1 + TOUCH;
        // With a face of its own the end lies well inside what it meets, past any lean of the
        // side it meets first, or where it is drawn when that is further.
        let own = |way: usize| {
            let beyond = walls[way].map_or(0.0, |(low, high)| {
                let inside = low + site.wall / 2.0 + 2.0 * lean(site.draft, self.height);
                inside.min((low + high) / 2.0).max(0.0)
            });
            End::Square { beyond: hundredth(beyond), hidden: false }
        };
        let mut ends = [own(0), own(1)];
        // A room that shows on both sides in the blade already goes over the wall.
        let shut = [0, 1].map(|way| {
            walls[way].filter(|wall| !rooms.iter().any(|room| before(way, *room, *wall) && behind(way, *room, *wall)))
        });
        if shut == [None; 2] {
            [open, inside, bar].into_iter().for_each(|body| work.used(body));
            return Ok(ends);
        }

        let gaps = work.apart(BooleanOp::Subtract, bar, inside, "rib.gaps")?.ok_or_else(no_ends)?;
        [inside, bar].into_iter().for_each(|body| work.used(body));
        let holding: Option<Vec<usize>> = kernel.pieces_holding(gaps, open)?.into_iter().collect();
        let holding = holding.ok_or_else(no_ends)?;
        work.used(open);

        // The rib fills every room on its line up to the walls that shut it.
        let to = |way: usize| shut[way].map_or(0.0, |(low, _)| low.max(0.0));
        let filled = |(low, high): Stretch| high > -to(0) + TOUCH && low < self.length + to(1) - TOUCH;
        let kept: Vec<usize> = rooms.iter().zip(&holding).filter(|(room, _)| filled(**room)).map(|(_, i)| *i).collect();
        if kept.is_empty() {
            return refuse("The part fills this place already. Move the rib or make it longer.");
        }
        let gap_stretches = stretches(gaps)?;
        for (way, end) in ends.iter_mut().enumerate() {
            let Some(wall) = shut[way] else { continue };
            let outer = |i: usize| rooms.iter().zip(&holding).any(|(room, at)| *at == i && behind(way, *room, wall));
            if kept.iter().any(|i| outer(*i)) {
                // It comes round the wall beside the line.
                continue;
            }
            // A room the line misses is filled or left whole, by where it begins.
            let missed = |i: usize| !holding.contains(&i);
            let far = |i: usize| outer(i) || missed(i) && seen(way, gap_stretches[i]).0 > -TOUCH;
            let near = |i: usize| kept.contains(&i) || missed(i) && !far(i);
            let square = run * if way == 0 { -1.0 } else { 1.0 } + site.up() * lean(site.draft, 1.0);
            let found = gap(square, |direction| -> KernelResult<(Vec3, Vec3)> {
                let ends = kernel.piece_ends(gaps, direction)?;
                let most = |side: usize, sign: f64, of: &dyn Fn(usize) -> bool| {
                    let points = ends.iter().enumerate().filter(|(i, _)| of(*i)).map(|(_, ends)| ends[side]);
                    points.max_by(|a, b| (a.dot(direction) * sign).total_cmp(&(b.dot(direction) * sign)))
                };
                most(1, 1.0, &near).zip(most(0, -1.0, &far)).ok_or_else(no_ends)
            })?;
            let Some(found) = found else {
                return refuse(
                    "The wall is too thin here for the rib's end. Make the rib thinner, or let it end as drawn.",
                );
            };
            let drawn = site.at(self.from, 0.0) + run * if way == 0 { 0.0 } else { self.length };
            *end = self.inside(site, &found, square, drawn);
        }
        work.used(gaps);
        Ok(ends)
    }

    /// An end between the two sides of a wall, not deeper in it than half the part's wall.
    fn inside(&self, site: &Site, found: &Gap, square: Vec3, drawn: Vec3) -> End {
        let deep = (found.room() / 2.0).min(site.wall / 2.0);
        if found.normal == square {
            // Along the line, which the square end's plane crosses at its foot.
            let per = square.length();
            let [near, far] = [found.near, found.far].map(|point| (point - drawn).dot(square));
            let stays = near < -EDGE && far > EDGE;
            return End::Square { beyond: if stays { 0.0 } else { hundredth(near + deep * per) }, hidden: true };
        }
        let origin = found.near + (found.far - found.near) * (deep / found.room());
        // Short numbers, as far as the room allows.
        let round = if found.room() > EDGE { 1e4 } else { 1e6 };
        let short = |v: f64| (v * round).round() / round;
        let origin = Vec3::new(short(origin.x), short(origin.y), short(origin.z));
        let normal = found.normal * (1.0 / found.normal.length());
        let x_dir = normal.cross(site.up()).normalized().unwrap_or_else(|| site.direction(self.along));
        End::Along(Plane { origin, normal, x_dir }.settled())
    }
}

fn hundredth(v: f64) -> f64 {
    tidy((v * 100.0).round() / 100.0)
}

fn no_ends() -> KernelError {
    KernelError::cannot("The ends of this rib could not be found", "let the rib end as drawn")
}

/// Takes away what lies past a plane.
fn cut_off(work: &mut Work<'_>, body: BodyId, plane: &Plane, size: f64, step: &str) -> KernelResult<BodyId> {
    let kernel = work.kernel();
    let profile = soliddraft_kernel_api::Profile {
        plane: *plane,
        outer: rectangle((-size, size), (-size, size)),
        holes: Vec::new(),
    };
    let sheet = kernel.create_body_from_profile(&work.tag(&format!("{step}.profile")), &profile)?;
    let extrude = Extrude { distance: size, direction: Some(plane.normal) };
    let away = kernel.extrude(&work.tag(step), sheet.body, &extrude);
    let _ = kernel.release(sheet.body);
    let away = work.keep(away)?.body;
    work.combine(BooleanOp::Subtract, body, away, &format!("{step}.cut"))
}

impl Work<'_> {
    /// Combines two bodies and keeps both. `None` when nothing is left.
    fn apart(&mut self, op: BooleanOp, target: BodyId, tool: BodyId, step: &str) -> KernelResult<Option<BodyId>> {
        match self.kernel().boolean(&self.tag(step), op, target, tool) {
            Err(KernelError::Unsupported(why)) if why == NOTHING_LEFT => Ok(None),
            made => Ok(Some(self.keep(made)?.body)),
        }
    }
}
