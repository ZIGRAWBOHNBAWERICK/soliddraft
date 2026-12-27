//! Every clash of a motion, with when it begins and ends.
//!
//! The motion is the timeline's, as [`AssemblyDocument::place_at`] has it. It plays on through a
//! clash. Each pair of parts is followed from one frame to the next by the search guarded drags
//! use ([`super::sweep`]), so a clash that begins and ends between two frames is found as well.

use std::collections::HashMap;
use std::rc::Rc;

use super::depth::Level;
use super::motion::{CANCELLED, MotionFace, pairs};
use super::sweep::{
    BLINK, Course, Found, Gap, Part, Sample, Stretch, Through, Watch, faces_apart, into, parting, search,
};
use super::*;
use crate::timeline::{FRAMES_PER_SECOND, MotionKey, ends, interrupted};

/// How often the frame a motion cannot reach is halved, to follow it to where it stops.
const HALVINGS: usize = 5;
/// Places kept to be asked for again.
const KEPT: usize = 4096;

/// Two parts that are into each other for a while, from touch to touch: at some time in it by
/// [`super::CLASH_MM`] or, as far as their meshes show, less.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionClash {
    /// The first part's occurrence.
    pub a: OccurrencePath,
    /// The second part's occurrence.
    pub b: OccurrencePath,
    /// Their labels in the tree.
    pub a_label: String,
    /// See `a_label`.
    pub b_label: String,
    /// When they meet, in seconds from the motion's start: 0 when they begin that way.
    pub first: f64,
    /// When they part again: the motion's end when they are still into each other there.
    pub last: f64,
    /// Neither time is further than this from the true one, in seconds. Parts that had been
    /// touching before leave no time at which they were surely apart, and this says so.
    pub within: f64,
    /// The faces that meet first, one of each part.
    pub faces: Vec<MotionFace>,
}

/// The clashes of a motion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionClashes {
    /// Every clash, in order of its first time.
    pub clashes: Vec<MotionClash>,
    /// How far the motion was followed, in seconds from its start.
    pub until: f64,
    /// Why the mates let it go no further, when they do not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stops: Option<String>,
    /// How many parts were looked at.
    pub parts: usize,
    /// The parts that were not, and why.
    pub skipped: Vec<SkippedPart>,
}

/// The timeline's motion.
struct Played<'d> {
    doc: &'d mut AssemblyDocument,
    keys: Vec<MotionKey>,
    /// Where each part followed is among those the timeline answers for.
    order: Vec<usize>,
    kept: HashMap<u64, Rc<Sample<()>>>,
}

impl Played<'_> {
    fn place(&mut self, time: f64) -> Result<Rc<Sample<()>>, String> {
        if let Some(kept) = self.kept.get(&time.to_bits()) {
            return Ok(kept.clone());
        }
        let (places, turns, feet) = self.doc.mated_at(&self.keys, time).map_err(|e| e.message)?;
        let poses = self.order.iter().map(|i| places[*i].1).collect();
        let sample = Rc::new(Sample { time, poses, turns, feet, state: () });
        if self.kept.len() >= KEPT {
            self.kept.clear();
        }
        self.kept.insert(time.to_bits(), sample.clone());
        Ok(sample)
    }
}

impl Course for Played<'_> {
    type State = ();
    const MOMENT: f64 = MOMENT;

    fn at(&mut self, _: &Sample<()>, time: f64) -> Result<Rc<Sample<()>>, String> {
        self.place(time)
    }
}

impl Timed for Played<'_> {
    fn place(&mut self, time: f64) -> Result<Rc<Sample<()>>, String> {
        Played::place(self, time)
    }
}

/// A course that says where everything is at a time whatever it was asked before.
pub(super) trait Timed: Course<State = ()> {
    fn place(&mut self, time: f64) -> Result<Rc<Sample<()>>, String>;
}

/// The longest stretch of a motion that still counts as one moment, in seconds.
const MOMENT: f64 = 1e-4;

/// A clash that has begun.
struct Begun {
    first: f64,
    /// How surely.
    within: f64,
    faces: Vec<MotionFace>,
}

/// A pair of parts on its way through the motion.
struct Pair {
    pair: [usize; 2],
    /// The clash it is in.
    open: Option<Begun>,
    /// Its last clash, kept until it is known that the parts were apart after it.
    ended: Option<MotionClash>,
}

impl Pair {
    /// Follows the pair over one stretch.
    fn follow(
        &mut self,
        course: &mut impl Timed,
        parts: &[Part],
        end: f64,
        stretch: &Stretch<()>,
        out: &mut Vec<MotionClash>,
    ) -> Result<(), String> {
        let watch = [Watch { pair: self.pair, gap: Gap::Into }];
        let end_of_stretch = stretch.to.time;
        let mut rest = stretch.clone();
        loop {
            // Parts that move together stay as they are.
            if Through::of(self.pair, &rest).is_still(parts[self.pair[1]].solid()) {
                return Ok(());
            }
            let here = if self.open.is_none() {
                let Found::Met { stretch, triangles, .. } = search(course, parts, &watch, rest)? else {
                    return Ok(());
                };
                let deep = stretch.to;
                match self.ended.take_if(|e| e.last >= deep.time) {
                    // They touched all the time since the last one, which so goes on.
                    Some(e) => self.open = Some(Begun { first: e.first, within: e.within, faces: e.faces }),
                    None => {
                        let since = self.ended.as_ref().map_or(0.0, |e| e.last);
                        out.extend(self.ended.take());
                        let (first, within) = self.contact(course, parts, triangles, deep.time, since)?;
                        let faces = self.faces(parts, triangles);
                        self.open = Some(Begun { first, within, faces });
                    }
                }
                deep
            } else {
                let Some([into_yet, clear]) = parting(course, parts, self.pair, &rest, PARTINGS, &mut None)? else {
                    return Ok(());
                };
                // As near as can be to where they come out of each other, where what they share is
                // thin and the faces that bound it are those that part.
                let out = |s: &Sample<()>| into(parts, self.pair, s, Level::Lasting).is_none();
                let deep = between(course, into_yet.time, clear.time, &out)?[0];
                let place = course.place(deep)?;
                let (last, within) = match into(parts, self.pair, &place, Level::Lasting) {
                    Some(triangles) => self.contact(course, parts, triangles, deep, end)?,
                    None => (deep, clear.time - into_yet.time),
                };
                self.close(parts, last, within);
                clear
            };
            if here.time >= end_of_stretch {
                return Ok(());
            }
            rest = Stretch::of(course, &here, end_of_stretch)?;
        }
    }

    fn close(&mut self, parts: &[Part], last: f64, unsure: f64) {
        let Some(Begun { first, within, faces }) = self.open.take() else { return };
        let [a, b] = self.pair.map(|i| &parts[i]);
        self.ended = Some(MotionClash {
            a: a.path.clone(),
            b: b.path.clone(),
            a_label: a.label.clone(),
            b_label: b.label.clone(),
            first,
            last: last.max(first),
            within: within.max(unsure),
            faces,
        });
    }

    /// When parts that are into each other by these triangles at `deep` touch, looking for it
    /// towards `limit`, and how far off that may be.
    ///
    /// Their meshes begin to meet a little to one side of the touch. What it can be off by is the
    /// way from there to where the parts are surely into each other, and to where the two faces
    /// are surely apart when they are at any time.
    fn contact(
        &self,
        course: &mut impl Timed,
        parts: &[Part],
        triangles: [u32; 2],
        deep: f64,
        limit: f64,
    ) -> Result<(f64, f64), String> {
        // Not while other faces of theirs still are into each other.
        let apart = |s: &Sample<()>| {
            faces_apart(parts, self.pair, triangles, s) && into(parts, self.pair, s, Level::Lasting).is_none()
        };
        let clear = change(course, deep, limit, &apart)?;
        let bound = clear.unwrap_or(limit);
        let meets = change(course, deep, bound, &|s| into(parts, self.pair, s, Level::Trace).is_none())?;
        let (touch, within) = match (meets, clear) {
            (Some(meets), Some(clear)) => (meets, (deep - meets).abs().max((meets - clear).abs())),
            (Some(meets), None) => (meets, (deep - meets).abs()),
            (None, Some(clear)) => (0.5 * (clear + deep), 0.5 * (clear - deep).abs()),
            (None, None) => (deep, (deep - limit).abs()),
        };
        Ok((touch, within + 0.1 * MOMENT))
    }

    fn faces(&self, parts: &[Part], triangles: [u32; 2]) -> Vec<MotionFace> {
        self.pair.into_iter().zip(triangles).map(|(i, t)| parts[i].face(t)).collect()
    }
}

/// How often a stretch is halved to find where two parts part.
const PARTINGS: u32 = 40;

/// The first time `holds` does, going from `from` as far as `limit`, before or after it. Taken to
/// hold from there on. It goes no farther than the motion does.
fn change(
    course: &mut impl Timed,
    from: f64,
    mut limit: f64,
    holds: &dyn Fn(&Sample<()>) -> bool,
) -> Result<Option<f64>, String> {
    let (mut near, mut step) = (from, MOMENT);
    let clear = loop {
        let left = (limit - from).abs();
        if (limit - near).abs() <= 0.0 {
            return Ok(None);
        }
        let time = if step < left { from + step.copysign(limit - from) } else { limit };
        match course.place(time) {
            Ok(sample) if holds(&sample) => break time,
            Ok(_) => {
                near = time;
                step *= 2.0;
            }
            Err(why) if interrupted() => return Err(why),
            // The mates stop the motion on the way there.
            Err(_) if (time - near).abs() <= 0.1 * MOMENT => return Ok(None),
            Err(_) => limit = 0.5 * (near + time),
        }
    };
    Ok(Some(between(course, near, clear, holds)?[1]))
}

/// The two times between `near`, where `holds` does not, and `clear`, where it does, that are
/// closest to where it begins to.
fn between(
    course: &mut impl Timed,
    mut near: f64,
    mut clear: f64,
    holds: &dyn Fn(&Sample<()>) -> bool,
) -> Result<[f64; 2], String> {
    while (clear - near).abs() > 0.1 * MOMENT {
        let middle = 0.5 * (clear + near);
        if holds(&*course.place(middle)?) {
            clear = middle;
        } else {
            near = middle;
        }
    }
    Ok([near, clear])
}

impl AssemblyDocument {
    /// Every clash of the timeline's motion: which parts are into each other, from when to when.
    /// The motion plays on through each, as [`Self::place_at`] has it, and one between two
    /// frames is found too. It is what the mates move that is followed, not the steps of the
    /// exploded view. Hidden parts take part, suppressed ones do not. Parts that only touch, as
    /// mated ones do, do not clash. How deep they are into each other is what
    /// [`Self::check_interference`] measures too: a pair clashes at any time it finds an overlap
    /// [`CLASH_MM`] thick or more, and one it finds a thinner overlap in, such as a press fit, may
    /// not be listed. Two clashes of one pair less than a
    /// thousandth of a second apart may be told as one. Changes nothing. It ends with a refusal
    /// when the thread's [`soliddraft_kernel_api::Interrupt`] is stopped.
    pub fn motion_clashes(&mut self) -> Result<MotionClashes, CheckRefusal> {
        self.clashes_told(&|_| {})
    }

    /// [`Self::motion_clashes`], telling `reached` how far it has followed the motion.
    pub(crate) fn clashes_told(&mut self, reached: &dyn Fn(f64)) -> Result<MotionClashes, CheckRefusal> {
        self.collapse();
        self.finish_loading();
        let keys = self.timeline().motion_keys().to_vec();
        if keys.is_empty() {
            return Err(invalid("the timeline moves nothing; give a mate its values at two times"));
        }
        let (parts, skipped) = self.moving_parts().map_err(invalid)?;
        if count(&parts) < 2 {
            let mut message = if skipped.is_empty() {
                "a check compares two parts or more".to_owned()
            } else {
                format!("nothing could be compared: {} left out", left_out(&skipped))
            };
            skipped.iter().for_each(|part| message += &format!("; {}: {}", part.label, part.message));
            return Err(CheckRefusal::new(CheckCode::TooFewParts, message));
        }
        self.followed(keys, &parts, skipped, reached).map_err(invalid)
    }

    fn followed(
        &mut self,
        keys: Vec<MotionKey>,
        parts: &[Part],
        skipped: Vec<SkippedPart>,
        reached: &dyn Fn(f64),
    ) -> Result<MotionClashes, String> {
        let end = ends(&keys);
        let (places, ..) = self.mated_at(&keys, 0.0).map_err(|e| e.message)?;
        let rows: HashMap<&OccurrencePath, usize> = places.iter().map(|(path, _)| path).zip(0..).collect();
        let row = |part: &Part| rows.get(&part.path).copied().ok_or(format!("{} is not in the motion", part.label));
        let order = parts.iter().map(row).collect::<Result<_, _>>()?;
        // A value may turn back at a key, so no stretch goes over one.
        let frames = (1..).map(|k| f64::from(k) / FRAMES_PER_SECOND).take_while(|t| *t < end);
        let mut times: Vec<f64> = frames.chain(keys.iter().map(|k| k.time)).filter(|t| *t > 0.0).collect();
        times.sort_by(f64::total_cmp);
        times.dedup();
        let mut course = Played { doc: self, keys, order, kept: HashMap::new() };
        let (clashes, until, stops) = listed(&mut course, parts, &times, reached)?;
        Ok(MotionClashes { clashes, until, stops, parts: count(parts), skipped })
    }
}

/// How many parts these are the bodies of, which come part by part.
fn count(parts: &[Part]) -> usize {
    parts.chunk_by(|a, b| a.path == b.path).count()
}

/// The clashes of parts from those of their bodies, in order of their first times: two parts are
/// into each other as long as any two bodies of theirs are.
fn of_parts(bodies: Vec<MotionClash>) -> Vec<MotionClash> {
    let mut out: Vec<MotionClash> = Vec::new();
    for clash in bodies {
        let same = |c: &&mut MotionClash| c.a == clash.a && c.b == clash.b && clash.first <= c.last + BLINK;
        match out.iter_mut().rfind(same) {
            Some(whole) if clash.last > whole.last => {
                whole.within = whole.within.max(clash.within);
                whole.last = clash.last;
            }
            Some(_) => {}
            None => out.push(clash),
        }
    }
    out
}

/// The clashes of the parts on a course through these times, how far it goes, and why no farther.
/// Tells `reached` how far it has come.
pub(super) fn listed(
    course: &mut impl Timed,
    parts: &[Part],
    times: &[f64],
    reached: &dyn Fn(f64),
) -> Result<(Vec<MotionClash>, f64, Option<String>), String> {
    let end = times.last().copied().unwrap_or(0.0);
    let mut here = course.place(0.0)?;
    let mut clashes = Vec::new();
    let mut watched = Vec::new();
    for pair in pairs(parts) {
        let mut start = Pair { pair, open: None, ended: None };
        let met = into(parts, pair, &here, Level::Clash);
        start.open = met.map(|t| Begun { first: 0.0, within: 0.0, faces: start.faces(parts, t) });
        watched.push(start);
    }
    let mut stops = None;
    for &to in times {
        let mut goal = to;
        // Where the motion stops it is followed as far as it goes.
        if let Err(why) = course.place(to) {
            if interrupted() {
                return Err(CANCELLED.into());
            }
            stops = Some(why);
            let (mut good, mut bad) = (here.time, to);
            for _ in 0..HALVINGS {
                let middle = 0.5 * (good + bad);
                if course.place(middle).is_ok() {
                    good = middle;
                } else {
                    bad = middle;
                }
            }
            goal = good;
        }
        if goal > here.time {
            for stretch in Stretch::short(course, &here, goal)? {
                for pair in &mut watched {
                    pair.follow(course, parts, if stops.is_some() { goal } else { end }, &stretch, &mut clashes)?;
                }
                here = stretch.to.clone();
            }
        }
        if stops.is_some() {
            break;
        }
        reached(here.time);
    }
    for pair in &mut watched {
        clashes.extend(pair.ended.take());
        pair.close(parts, here.time, 0.0);
        clashes.extend(pair.ended.take());
    }
    clashes.sort_by(|p, q| p.first.total_cmp(&q.first).then_with(|| (&p.a, &p.b).cmp(&(&q.a, &q.b))));
    Ok((of_parts(clashes), here.time, stops))
}
