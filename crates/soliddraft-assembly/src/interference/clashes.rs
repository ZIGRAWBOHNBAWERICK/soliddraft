//! Every clash of a motion, with when it begins and ends.
//!
//! The motion is the timeline's, as [`AssemblyDocument::place_at`] has it. It plays on through a
//! clash. Each pair of parts is followed from one frame to the next by the search guarded drags
//! use ([`super::sweep`]), so a clash that begins and ends between two frames is found as well.

use std::collections::HashMap;
use std::rc::Rc;

use super::motion::{CANCELLED, MotionFace, pairs};
use super::sweep::{
    Course, Found, Gap, How, Middle, Part, Sample, Side, Stretch, Through, Watch, faces_apart, inside, search,
};
use super::*;
use crate::timeline::{FRAMES_PER_SECOND, MotionKey, ends, interrupted};

/// The longest a search looks back for when two faces were still apart, in seconds.
const LOOK_BACK: f64 = 1.0;
/// How often the frame a motion cannot reach is halved, to follow it to where it stops.
const HALVINGS: usize = 5;
/// Places kept to be asked for again.
const KEPT: usize = 4096;

/// Two parts that are into each other for a while.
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
    /// Neither time is further than this from the true one, in seconds.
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
        let (places, turns) = self.doc.mated_at(&self.keys, time).map_err(|e| e.message)?;
        let poses = self.order.iter().map(|i| places[*i].1).collect();
        let sample = Rc::new(Sample { time, poses, turns, state: () });
        if self.kept.len() >= KEPT {
            self.kept.clear();
        }
        self.kept.insert(time.to_bits(), sample.clone());
        Ok(sample)
    }
}

impl Course for Played<'_> {
    type State = ();
    const MOMENT: f64 = 1e-4;

    fn at(&mut self, _: &Sample<()>, time: f64) -> Result<Rc<Sample<()>>, String> {
        self.place(time)
    }
}

/// A pair of parts on its way through the motion.
struct Pair {
    pair: [usize; 2],
    /// The clash it is in: when it began, how surely, and between which faces.
    open: Option<(f64, f64, Vec<MotionFace>)>,
    /// When its last clash ended.
    since: f64,
}

impl Pair {
    /// Follows the pair over one stretch.
    fn follow(
        &mut self,
        course: &mut Played,
        parts: &[Part],
        end: f64,
        stretch: &Stretch<()>,
        out: &mut Vec<MotionClash>,
    ) -> Result<(), String> {
        // Parts that move together stay as they are.
        if Through::of(self.pair, stretch).is_still(parts[self.pair[1]].solid()) {
            return Ok(());
        }
        let watch = [Watch { pair: self.pair, gap: Gap::Into }];
        let (from, to) = (stretch.from.time, stretch.to.time);
        if self.open.is_none() {
            let Found::Met { stretch, how, .. } = search(course, parts, &watch, stretch.clone(), Side::Start)? else {
                return Ok(());
            };
            let limit = (from - LOOK_BACK).max(self.since);
            let (first, within, faces) = self.contact(course, parts, how, stretch.from.time, limit)?;
            self.open = Some((first, within, faces));
        }
        if inside(parts, self.pair, &stretch.to, false).is_some() {
            return Ok(());
        }
        let (last, within) = match search(course, parts, &watch, stretch.clone(), Side::End)? {
            Found::Met { stretch, how, .. } => {
                let (last, within, _) = self.contact(course, parts, how, stretch.to.time, (to + LOOK_BACK).min(end))?;
                (last, within)
            }
            // Out of each other with nothing seen to cross: somewhere in this stretch.
            Found::Clear(_) => (0.5 * (from + to), 0.5 * (to - from)),
        };
        self.close(parts, last, within, out);
        Ok(())
    }

    fn close(&mut self, parts: &[Part], last: f64, unsure: f64, out: &mut Vec<MotionClash>) {
        let Some((first, within, faces)) = self.open.take() else { return };
        let [a, b] = self.pair.map(|i| &parts[i]);
        self.since = last;
        out.push(MotionClash {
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

    /// When parts seen to meet at `deep` touch, looking for it towards `limit`, how far off that
    /// may be, and the faces that touch.
    fn contact(
        &self,
        course: &mut Played,
        parts: &[Part],
        how: How,
        deep: f64,
        limit: f64,
    ) -> Result<(f64, f64, Vec<MotionFace>), String> {
        let reach = limit - deep;
        let (mut touch, mut within) = (deep, 0.0);
        match how {
            // The meshes leave a gap open either side of the touch: the faces are found apart
            // that much before it and into each other that much after it. Faces that slid along
            // each other before they met have no such moment.
            How::Crossing(triangles) => {
                let apart = |s: &Sample<()>| faces_apart(parts, self.pair, triangles, s);
                if let Some(clear) = change(course, deep, reach, &apart)? {
                    (touch, within) = (0.5 * (clear + deep), 0.5 * (clear - deep).abs());
                }
            }
            // The middle of the triangle goes through the other's surface there, and both
            // surfaces are as near to that as their meshes say.
            How::Within { of, triangle } => {
                let at = |s: &Sample<()>| Middle::of(parts, self.pair, (of, triangle), s);
                if let Some(through) = change(course, deep, reach, &|s| at(s).is_outside(0.0))? {
                    let (part, other) = (&parts[self.pair[of]], &parts[self.pair[1 - of]]);
                    let met = at(&*course.place(through)?).nearest();
                    let open = part.mesh.fine[triangle as usize] + met.map_or(0.0, |t| other.mesh.fine[t as usize]);
                    let clear = change(course, through, limit - through, &|s| at(s).is_outside(open))?;
                    (touch, within) = (through, (clear.unwrap_or(limit) - through).abs());
                }
            }
        }
        let sample = course.place(touch)?;
        Ok((touch, within + 0.1 * Played::MOMENT, self.faces(parts, how, &sample)))
    }

    fn faces(&self, parts: &[Part], how: How, sample: &Sample<()>) -> Vec<MotionFace> {
        let [a, b] = self.pair.map(|i| &parts[i]);
        let triangles = match how {
            How::Crossing([ta, tb]) => [Some(ta), Some(tb)],
            How::Within { of, triangle } => {
                let other = Middle::of(parts, self.pair, (of, triangle), sample).nearest();
                if of == 0 { [Some(triangle), other] } else { [other, Some(triangle)] }
            }
        };
        [a, b].into_iter().zip(triangles).filter_map(|(part, t)| Some(part.face(t?))).collect()
    }
}

/// The first time `holds` does, going from `from` as far as `reach`, back when that is less than
/// nothing. Taken to hold from there on.
fn change(
    course: &mut Played,
    from: f64,
    reach: f64,
    holds: &dyn Fn(&Sample<()>) -> bool,
) -> Result<Option<f64>, String> {
    let (mut near, mut step) = (from, Played::MOMENT.min(reach.abs()));
    let mut clear = loop {
        if step <= 0.0 {
            return Ok(None);
        }
        let time = from + step.copysign(reach);
        if holds(&*course.place(time)?) {
            break time;
        }
        if step == reach.abs() {
            return Ok(None);
        }
        near = time;
        step = (2.0 * step).min(reach.abs());
    };
    while (clear - near).abs() > 0.1 * Played::MOMENT {
        let middle = 0.5 * (clear + near);
        if holds(&*course.place(middle)?) {
            clear = middle;
        } else {
            near = middle;
        }
    }
    Ok(Some(clear))
}

impl AssemblyDocument {
    /// Every clash of the timeline's motion: which parts are into each other, from when to when.
    /// The motion plays on through each, as [`Self::place_at`] has it, and one between two
    /// frames is found too. It is what the mates move that is followed, not the steps of the
    /// exploded view. Hidden parts take part, suppressed ones do not. Parts that only
    /// touch, as mated ones do, do not clash: they are into each other when that is deeper than
    /// their meshes leave open, 0.02 mm for two curved faces and 0.001 mm for two flat ones.
    /// Two clashes of one pair less than a frame apart may be told as one. Changes nothing. It
    /// ends with a refusal when the thread's [`soliddraft_kernel_api::Interrupt`] is stopped.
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
        if parts.len() < 2 {
            let mut message = "a check compares two parts or more".to_owned();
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
        let (places, _) = self.mated_at(&keys, 0.0).map_err(|e| e.message)?;
        let rows: HashMap<&OccurrencePath, usize> = places.iter().map(|(path, _)| path).zip(0..).collect();
        let row = |part: &Part| rows.get(&part.path).copied().ok_or(format!("{} is not in the motion", part.label));
        let order = parts.iter().map(row).collect::<Result<_, _>>()?;
        // A value may turn back at a key, so no stretch goes over one.
        let frames = (1..).map(|k| f64::from(k) / FRAMES_PER_SECOND).take_while(|t| *t < end);
        let mut times: Vec<f64> = frames.chain(keys.iter().map(|k| k.time)).filter(|t| *t > 0.0).collect();
        times.sort_by(f64::total_cmp);
        times.dedup();
        let mut course = Played { doc: self, keys, order, kept: HashMap::new() };
        let mut here = course.place(0.0)?;
        let mut clashes = Vec::new();
        let mut watched = Vec::new();
        for pair in pairs(parts) {
            let mut start = Pair { pair, open: None, since: 0.0 };
            start.open = inside(parts, pair, &here, true).map(|how| (0.0, 0.0, start.faces(parts, how, &here)));
            watched.push(start);
        }
        let mut stops = None;
        for to in times {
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
                for stretch in Stretch::short(&mut course, &here, goal)? {
                    for pair in &mut watched {
                        pair.follow(
                            &mut course,
                            parts,
                            if stops.is_some() { goal } else { end },
                            &stretch,
                            &mut clashes,
                        )?;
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
            pair.close(parts, here.time, 0.0, &mut clashes);
        }
        clashes.sort_by(|p, q| p.first.total_cmp(&q.first).then_with(|| (&p.a, &p.b).cmp(&(&q.a, &q.b))));
        Ok(MotionClashes { clashes, until: here.time, stops, parts: parts.len(), skipped })
    }
}
