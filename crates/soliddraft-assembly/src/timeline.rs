//! The timeline: what an assembly does over time.
//!
//! It has three tracks. The **motion** track drives mates: each key says what a mate's value
//! is at a time, and between keys the value goes evenly from one to the next. It holds the
//! Mate Controller's driven mates and named positions too. The **explode** track says when
//! each step of the exploded view starts and how long it takes. The **camera** track says
//! where the viewer is.
//!
//! The timeline belongs to the assembly and is the same in every configuration, while the
//! steps of the exploded view belong to a configuration. A step is therefore timed by its id
//! alone, and what it moves, which way and how far is read from the configuration shown. A
//! configuration made from another has its steps under the same ids, so one entry times the
//! step in both, each by its own distance. A step the configuration shown does not have moves
//! nothing there and keeps its time for those that have it.
//!
//! [`AssemblyDocument::place_at`] is the one answer to where everything is at a time, the
//! viewer included: a part is where its mates have it, moved on by the explode steps as far as
//! they have come. It solves the mates from one frame to the next, thirty a second from the
//! start. A frame holds the way its mechanisms were going as well as where they are, so a loop
//! goes on the way round it is through a dead centre and a joint keeps count of its turns: an
//! angle may be driven past half a turn and through any number of turns. What it finds depends
//! on the time alone, not on what was asked before, and changes neither the assembly nor its
//! undo.
//!
//! A long motion is worked out beside the window ([`beside`]), or on a thread of the caller's own
//! under a [`soliddraft_kernel_api::Interrupt`]: stopping either ends it at the next solve, and
//! the frames found so far are kept for the next one.

pub(crate) mod beside;

use glam::DVec3;
use serde::{Deserialize, Deserializer, Serialize};
use soliddraft_kernel_api::Interrupt;
use std::collections::BTreeSet;

use crate::AssemblyDocument;
use crate::mates::bodies::{self, Scope};
use crate::mates::controller::{degrees_driven, drive, driven_mate};
use crate::mates::mechanism::Moves;
use crate::mates::{ControllerPosition, Heading, MateId, MateRefusal, RefusalCode};
use crate::path::{ComponentId, OccurrencePath};
use crate::placement::Placement;
use crate::schema::{Assembly, Override};

/// Frames solved in a second of motion.
pub const FRAMES_PER_SECOND: f64 = 30.0;
/// The longest a timeline may run, in seconds.
pub const LONGEST: f64 = 3600.0;
/// The most a driven angle turns between two solves, in degrees: less than the half turn
/// past which a pose no longer says which way it went.
const TURN: f64 = 90.0;
/// How often the frame a motion cannot reach is halved to find when it stops: to 2 ms.
const HALVINGS: usize = 4;

/// An assembly's timeline. Times are in seconds from its start.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    /// The mates that are driven, and how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionTrack>,
    /// When the steps of the exploded view happen, in order of their start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explode: Vec<ExplodeSpan>,
    /// Where the viewer is, in order of time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<CameraKey>,
}

/// The driven mates, their named positions and their values over time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionTrack {
    /// The driven mates, in order.
    pub mates: Vec<MateId>,
    /// The saved positions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<ControllerPosition>,
    /// The values at times, by mate and then by time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<MotionKey>,
}

/// What a driven mate's value is at one time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionKey {
    /// The mate.
    pub mate: MateId,
    /// Seconds from the start.
    pub time: f64,
    /// Millimetres, degrees or percent. Degrees count on past 180, so 0 to 720 is two turns.
    pub value: f64,
}

/// When one step of the exploded view happens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplodeSpan {
    /// The step, by its id. How far and which way it moves things stays with the step.
    pub step: u32,
    /// When it starts.
    pub start: f64,
    /// How many seconds it takes.
    pub length: f64,
}

/// Where the viewer is at one time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraKey {
    /// Seconds from the start.
    pub time: f64,
    /// What it looks at, in the assembly's frame.
    pub target: [f64; 3],
    /// How far from that it is, in millimetres.
    pub distance: f64,
    /// Degrees about +Z from +X toward +Y. They count on past 180.
    pub yaw: f64,
    /// Degrees above the XY plane.
    pub pitch: f64,
}

/// Where everything is at one time of a timeline.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Moment {
    /// The time, in seconds.
    pub time: f64,
    /// The driven mates' values then, as the keys count them.
    pub values: Vec<(MateId, f64)>,
    /// Every part that is not suppressed, in the assembly's frame.
    pub parts: Vec<(OccurrencePath, Placement)>,
    /// Where the viewer is, when the timeline moves it.
    pub camera: Option<CameraKey>,
    /// How far, in radians, each joint whose turns are counted has turned: a driven angle's,
    /// and the two joints of each gear, screw and rack, in mate order. They count on past half
    /// a turn, which the places cannot show.
    pub turns: Vec<(MateId, [f64; 2])>,
}

/// What [`AssemblyDocument::edit_timeline`] sets. What it leaves out stays as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineEdit {
    /// By a mate's name, its value at times, in place of the keys it had. None takes them away.
    pub motion: Vec<(String, Vec<(f64, f64)>)>,
    /// By an explode step's id, when it starts and how long it takes. `None` takes it off.
    pub explode: Vec<(u32, Option<[f64; 2]>)>,
    /// The camera's keys, in place of those there were.
    pub camera: Option<Vec<CameraKey>>,
}

impl TimelineEdit {
    fn apply(&self, truth: &mut Assembly) -> Result<(), MateRefusal> {
        let bad = |m: String| MateRefusal::new(RefusalCode::InvalidValue, m);
        for (mate, keys) in &self.motion {
            let found = truth.known_mates().find(|m| m.name() == mate);
            let id = found.ok_or_else(|| MateRefusal::invalid(format!("no mate named {mate}")))?.id();
            if !keys.is_empty() {
                crate::mates::controller::join(truth, id)?;
            }
            let Some(motion) = truth.timeline.motion.as_mut() else { continue };
            motion.keys.retain(|k| k.mate != id);
            motion.keys.extend(keys.iter().map(|&(time, value)| MotionKey { mate: id, time, value }));
            truth.timeline.normalize();
            truth.timeline.check().map_err(|m| bad(format!("{mate}: {m}")))?;
        }
        let steps = truth.explode_ids();
        for &(step, times) in &self.explode {
            if !steps.contains(&step) {
                return Err(MateRefusal::invalid(format!("there is no explode step {step}")));
            }
            truth.timeline.explode.retain(|s| s.step != step);
            truth.timeline.explode.extend(times.map(|[start, length]| ExplodeSpan { step, start, length }));
        }
        if let Some(camera) = &self.camera {
            truth.timeline.camera.clone_from(camera);
        }
        truth.timeline.normalize();
        truth.timeline.check().map_err(bad)
    }
}

impl CameraKey {
    /// Where the viewer stands, in the assembly's frame.
    pub fn eye(&self) -> DVec3 {
        let ((sy, cy), (sp, cp)) = (self.yaw.to_radians().sin_cos(), self.pitch.to_radians().sin_cos());
        DVec3::from_array(self.target) + self.distance * DVec3::new(cp * cy, cp * sy, sp)
    }
}

/// Reads a timeline, or the Mate Controller that files kept before there was one.
pub(crate) fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Timeline, D::Error> {
    let kept = serde_json::Value::deserialize(from)?;
    // Only a controller has its mates at the top. Either is then read as what it is, so what is
    // wrong with it is said of that one.
    let read = if kept.get("mates").is_some() {
        serde_json::from_value(kept).map(|motion| Timeline { motion: Some(motion), ..Timeline::default() })
    } else {
        serde_json::from_value(kept)
    };
    read.map_err(|e| serde::de::Error::custom(format!("the timeline: {e}")))
}

impl Timeline {
    /// Whether it says nothing.
    pub fn is_empty(&self) -> bool {
        *self == Timeline::default()
    }

    /// Its motion track when it holds no more than a Mate Controller: files keep that as they
    /// did before there was a timeline.
    pub(crate) fn controller_only(&self) -> Option<&MotionTrack> {
        let motion = self.motion.as_ref()?;
        (motion.keys.is_empty() && self.explode.is_empty() && self.camera.is_empty()).then_some(motion)
    }

    /// The keys of the motion track, by mate and then by time.
    pub fn motion_keys(&self) -> &[MotionKey] {
        self.motion.as_ref().map_or(&[], |m| &m.keys)
    }

    /// What the timeline has `mate` at `time`, evenly between the keys around it. `None` when it
    /// does not drive it.
    pub fn value_at(&self, mate: MateId, time: f64) -> Option<f64> {
        let keys = self.motion_keys();
        let own = &keys[keys.partition_point(|k| k.mate < mate)..keys.partition_point(|k| k.mate <= mate)];
        around(own, |k| k.time, time).map(|(a, b, share)| between(a.value, b.value, share))
    }

    /// When the last thing on it is over.
    pub fn length(&self) -> f64 {
        let keys = self.motion_keys().iter().map(|k| k.time);
        let spans = self.explode.iter().map(|s| s.start + s.length);
        keys.chain(spans).chain(self.camera.iter().map(|c| c.time)).fold(0.0, f64::max)
    }

    /// Where the viewer is at `time`, evenly between the keys around it. `None` when the
    /// timeline does not say.
    pub fn camera_at(&self, time: f64) -> Option<CameraKey> {
        let (a, b, share) = around(&self.camera, |k| k.time, time)?;
        Some(CameraKey {
            time,
            target: [0, 1, 2].map(|i| between(a.target[i], b.target[i], share)),
            distance: between(a.distance, b.distance, share),
            yaw: between(a.yaw, b.yaw, share),
            pitch: between(a.pitch, b.pitch, share),
        })
    }

    /// How much of explode step `step` has happened at `time`, from 0 to 1, at an even speed.
    /// A step that is not on the timeline does not happen.
    pub fn exploded_at(&self, step: u32, time: f64) -> f64 {
        let span = self.explode.iter().find(|s| s.step == step);
        span.map_or(0.0, |s| ((time - s.start) / s.length).clamp(0.0, 1.0))
    }

    pub(crate) fn normalize(&mut self) {
        if let Some(motion) = &mut self.motion {
            motion.keys.sort_by(|a, b| a.mate.cmp(&b.mate).then(a.time.total_cmp(&b.time)));
        }
        self.explode.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.step.cmp(&b.step)));
        self.camera.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// Drops what times an explode step no configuration has any more.
    pub(crate) fn keep_steps(&mut self, steps: &BTreeSet<u32>) {
        self.explode.retain(|span| steps.contains(&span.step));
    }

    /// Checks what the schema cannot.
    pub(crate) fn check(&self) -> Result<(), String> {
        let timed = |t: f64| (0.0..=LONGEST).contains(&t);
        let late = |what: &str| Err(format!("{what} is outside the timeline, from 0 to {LONGEST} seconds"));
        if let Some(motion) = &self.motion {
            for key in &motion.keys {
                if !motion.mates.contains(&key.mate) {
                    return Err(format!("the timeline drives mate {}, which is not among its driven mates", key.mate));
                }
                if !timed(key.time) {
                    return late("a motion key");
                }
                if !key.value.is_finite() || key.value.abs() > 1e7 {
                    return Err(format!("a motion key at {} s has no usable value", key.time));
                }
            }
            if !motion.keys.is_sorted_by(|a, b| a.mate < b.mate || (a.mate == b.mate && a.time < b.time)) {
                return Err("motion keys are not in order, or a mate has two at one time".into());
            }
        }
        for span in &self.explode {
            if span.length <= 0.0 {
                return Err(format!("explode step {} needs a length of more than 0 seconds", span.step));
            }
            if !timed(span.start) || !timed(span.start + span.length) {
                return late("an explode step");
            }
        }
        let steps: BTreeSet<u32> = self.explode.iter().map(|s| s.step).collect();
        if steps.len() != self.explode.len() {
            return Err("the timeline has an explode step twice".into());
        }
        for key in &self.camera {
            if !timed(key.time) {
                return late("a camera key");
            }
            let numbers = key.target.iter().chain([&key.distance, &key.yaw, &key.pitch]);
            if !numbers.copied().all(f64::is_finite) || key.distance <= 0.0 || key.pitch.abs() > 90.0 {
                return Err(format!("the camera at {} s has no usable place", key.time));
            }
        }
        if !self.camera.is_sorted_by(|a, b| a.time < b.time) {
            return Err("camera keys are not in order, or two are at one time".into());
        }
        if !self.explode.is_sorted_by(|a, b| a.start <= b.start) {
            return Err("the timeline is not in order of time".into());
        }
        Ok(())
    }
}

/// The two of `track`, which is in order of time, on either side of `time`, and how far it is
/// from one to the other, from 0 to 1. Outside the track both are the one at that end.
fn around<T>(track: &[T], when: impl Fn(&T) -> f64, time: f64) -> Option<(&T, &T, f64)> {
    let next = track.partition_point(|k| when(k) <= time);
    match (next.checked_sub(1).map(|i| &track[i]), track.get(next)) {
        (Some(a), Some(b)) => Some((a, b, (time - when(a)) / (when(b) - when(a)))),
        (Some(only), None) | (None, Some(only)) => Some((only, only, 0.0)),
        (None, None) => None,
    }
}

fn between(a: f64, b: f64, share: f64) -> f64 {
    a + (b - a) * share
}

/// The value of each mate `keys` drive at `time`, evenly between the keys around it. Before a
/// mate's first key it has that key's value, and after its last one that one's.
fn values_at(keys: &[MotionKey], time: f64) -> Vec<(MateId, f64)> {
    let tracks = keys.chunk_by(|a, b| a.mate == b.mate);
    tracks
        .filter_map(|track| around(track, |k| k.time, time))
        .map(|(a, b, share)| (a.mate, between(a.value, b.value, share)))
        .collect()
}

/// When the last of `keys` is.
pub(crate) fn ends(keys: &[MotionKey]) -> f64 {
    keys.iter().map(|k| k.time).fold(0.0, f64::max)
}

/// The last frame at or before `time`. A time a rounding short of a frame is that frame.
fn frame_before(time: f64) -> usize {
    (time * FRAMES_PER_SECOND + 1e-9).floor() as usize
}

/// Whether whoever asked for the motion no longer wants it.
pub(crate) fn interrupted() -> bool {
    Interrupt::current().is_some_and(|i| i.stopped())
}

fn cancelled() -> MateRefusal {
    MateRefusal::invalid("the motion was cancelled")
}

/// Where a motion or a drag has the parts, as it differs from the assembly it moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Frame {
    components: Vec<(ComponentId, Placement)>,
    overrides: Vec<Override>,
    turns: Vec<(MateId, [f64; 2])>,
    values: Vec<(MateId, f64)>,
    /// The way the parts were going there.
    heading: Heading,
}

impl Frame {
    pub(crate) fn of(base: &Assembly, state: &Assembly, values: Vec<(MateId, f64)>) -> Frame {
        let placed = base.components.iter().zip(&state.components).filter(|(a, b)| a.placement != b.placement);
        let turned = base.known_mates().zip(state.known_mates());
        Frame {
            components: placed.map(|(_, c)| (c.id, c.placement)).collect(),
            overrides: state.overrides.clone(),
            turns: turned
                .filter_map(|(a, b)| b.turns().filter(|t| a.turns() != Some(*t)).map(|t| (b.id(), t)))
                .collect(),
            values,
            heading: state.heading.clone(),
        }
    }

    /// `base` as this frame has it.
    pub(crate) fn onto(&self, base: &Assembly) -> Result<Assembly, MateRefusal> {
        let mut state = base.clone();
        for (id, placement) in &self.components {
            if let Some(c) = state.component_mut(*id) {
                c.placement = *placement;
            }
        }
        state.overrides.clone_from(&self.overrides);
        for (id, turns) in &self.turns {
            if let Some(mate) = driven_mate(&mut state, *id) {
                mate.set_turns(*turns);
            }
        }
        drive(&mut state, &self.values)?;
        state.heading = self.heading.clone();
        Ok(state)
    }
}

/// Where every part is, and what counts turns, in radians.
pub(crate) type Mated = (Vec<(OccurrencePath, Placement)>, Vec<f64>, Vec<crate::mates::Foot>);

/// A motion as far as it has been solved. Derived: dropping it changes nothing but how soon
/// the next answer comes. It rests on what moves the parts alone, so an edit of anything else,
/// the camera and the explode steps' times among them, keeps it.
pub(crate) struct Played {
    base: Assembly,
    /// Whether it goes on from the way the assembly was going.
    onward: bool,
    keys: Vec<MotionKey>,
    parts: Vec<OccurrencePath>,
    /// One for each thirtieth of a second from the start.
    frames: Vec<Frame>,
    /// Why there is no next frame.
    stopped: Option<MateRefusal>,
}

impl Played {
    /// Whether it is the motion along `keys` of `truth`.
    fn is(&self, truth: &Assembly, keys: &[MotionKey], onward: bool) -> bool {
        self.keys == keys
            && self.onward == onward
            && if onward {
                // Its end becomes the truth, so it rests on all of that.
                self.base == *truth && self.base.heading.agrees(&truth.heading)
            } else {
                beside::moves_alike(&self.base, truth)
            }
    }
}

impl AssemblyDocument {
    /// The assembly's timeline.
    pub fn timeline(&self) -> &Timeline {
        &self.assembly().timeline
    }

    /// Sets when `mate` has which values on the timeline, in place of the keys it had: each a
    /// time in seconds and a value in millimetres, degrees or percent. Degrees count on past
    /// 180. No keys leaves the mate undriven over time; the Mate Controller keeps it if it had
    /// it. One undo step.
    pub fn set_motion_keys(&mut self, mate: &str, keys: &[(f64, f64)]) -> Result<(), MateRefusal> {
        let motion = vec![(mate.to_owned(), keys.to_vec())];
        self.edit_timeline(&TimelineEdit { motion, ..TimelineEdit::default() })
    }

    /// Changes the timeline's tracks together, as one undo step. An explode step may be one of
    /// any configuration.
    pub fn edit_timeline(&mut self, edit: &TimelineEdit) -> Result<(), MateRefusal> {
        let label = match (edit.motion.is_empty(), edit.explode.is_empty(), edit.camera.is_none()) {
            (false, true, true) => "Motion keys",
            (true, false, true) => "Explode times",
            (true, true, false) => "Camera keys",
            _ => "Timeline",
        };
        self.finish_loading();
        let mut candidate = self.assembly().clone();
        edit.apply(&mut candidate)?;
        if candidate == self.assembly {
            return Ok(());
        }
        // No mate changes, so none is solved again and how they are solved stays as it was.
        let status = self.solver_status.take();
        if !self.publish(label, candidate)? {
            self.solver_status = status;
        }
        Ok(())
    }

    /// The timeline `edit` would leave, or why it cannot be made. Changes nothing.
    pub fn timeline_after(&self, edit: &TimelineEdit) -> Result<Timeline, MateRefusal> {
        let mut truth = self.assembly().clone();
        edit.apply(&mut truth)?;
        Ok(std::mem::take(&mut truth.timeline))
    }

    /// Where every part and the viewer are at `time` on the timeline, in seconds: what the
    /// window, exports and pictures all show. A time before the start or past the end is that
    /// end's. Refused, with the time, where the mates let the motion go no further, and when
    /// the [`Interrupt`] it runs under is stopped.
    pub fn place_at(&mut self, time: f64) -> Result<Moment, MateRefusal> {
        let timeline = self.timeline().clone();
        let keys = timeline.motion_keys();
        if keys.is_empty() && timeline.explode.is_empty() && timeline.camera.is_empty() {
            let empty = "the timeline is empty; give it a mate's values, an explode step or a camera";
            return Err(MateRefusal::invalid(empty));
        }
        let mut moment = self.moved_at(keys, time, timeline.length(), false)?;
        let shifts = self.explode_shifts(|step| timeline.exploded_at(step, moment.time));
        for (path, placement) in &mut moment.parts {
            if let Some(row) = self.table.find(path) {
                placement.translation += shifts[row.0 as usize];
            }
        }
        moment.camera = timeline.camera_at(moment.time);
        Ok(moment)
    }

    /// Shows the assembly as it is at `time` on its timeline, as [`Self::show_pose`] does.
    pub fn show_at(&mut self, time: f64) -> Result<Moment, MateRefusal> {
        let moment = self.place_at(time)?;
        self.show_pose(&moment.parts);
        Ok(moment)
    }

    /// Shows the assembly `time` seconds into a motion that is on no timeline, such as one from
    /// the driven mates' values now to a saved position. `keys` are by mate and then by time.
    pub fn show_motion(&mut self, keys: &[MotionKey], time: f64) -> Result<Moment, MateRefusal> {
        let moment = self.moved_at(keys, time, ends(keys), true)?;
        self.show_pose(&moment.parts);
        Ok(moment)
    }

    /// Leaves the assembly as [`Self::show_motion`] has it at the end of `keys`, as one undo
    /// step: every part where the last picture had it, however often it turned on the way.
    pub fn finish_motion(&mut self, keys: &[MotionKey]) -> Result<(), MateRefusal> {
        let state = self.played_to(keys, ends(keys), true, |_, _, _, state| Ok(state))?;
        self.transact("Edit mate", false, |_, truth| {
            *truth = state;
            Ok(())
        })
    }

    fn moved_at(&mut self, keys: &[MotionKey], time: f64, length: f64, onward: bool) -> Result<Moment, MateRefusal> {
        if !time.is_finite() {
            return Err(MateRefusal::new(RefusalCode::InvalidValue, "a time is a number of seconds"));
        }
        let time = time.clamp(0.0, length);
        // After its last key a motion holds, so there is no more of it to solve.
        self.played_to(keys, time.min(ends(keys)), onward, |doc, parts, frame, state| {
            let scope = Scope::new(&state, &doc.table, &doc.store);
            let parts = parts.iter().filter_map(|p| Some((p.clone(), scope.world(p)?))).collect();
            let driven = frame.values.iter().filter(|(id, _)| degrees_driven(&state, *id));
            let coupled = state.known_mates().filter_map(|m| Some((m.id(), m.turns()?)));
            let turns = driven.map(|&(id, degrees)| (id, [degrees.to_radians(), 0.0])).chain(coupled).collect();
            Ok(Moment { time, values: frame.values.clone(), parts, camera: None, turns })
        })
    }

    /// Where [`Self::place_at`] has every part at `time`, as its mates move it, and what counts
    /// turns there, in radians: the angles couplings count and the values that drive angles.
    pub(crate) fn mated_at(&mut self, keys: &[MotionKey], time: f64) -> Result<Mated, MateRefusal> {
        self.played_to(keys, time, false, |doc, parts, frame, state| {
            let (mut turns, feet) = doc.joints(&state)?;
            let degrees = frame.values.iter().filter(|(id, _)| degrees_driven(&state, *id));
            turns.extend(degrees.map(|(_, value)| value.to_radians()));
            let scope = Scope::new(&state, &doc.table, &doc.store);
            Ok((parts.iter().filter_map(|p| Some((p.clone(), scope.world(p)?))).collect(), turns, feet))
        })
    }

    /// What `read` makes of the motion `time` seconds into `keys`. `onward` starts it the way the
    /// assembly was going when it came where it is, which only a motion from there may ask: a
    /// timeline says the same whatever was done before.
    fn played_to<T>(
        &mut self,
        keys: &[MotionKey],
        time: f64,
        onward: bool,
        read: impl FnOnce(&AssemblyDocument, &[OccurrencePath], &Frame, Assembly) -> Result<T, MateRefusal>,
    ) -> Result<T, MateRefusal> {
        self.finish_loading();
        let mut played = self.take_played(keys, onward);
        let found = self.play(&mut played, time).and_then(|frame| {
            let state = frame.onto(&played.base)?;
            read(self, &played.parts, &frame, state)
        });
        self.played = Some(played);
        found
    }

    /// The motion along `keys` as far as it is solved, taken out of the document: what was kept
    /// when it is still that motion, or else none of it yet.
    fn take_played(&mut self, keys: &[MotionKey], onward: bool) -> Played {
        let kept = self.played.take().filter(|p| p.is(self.assembly(), keys, onward));
        kept.unwrap_or_else(|| {
            self.mechanism = None;
            self.unplayed(keys, onward)
        })
    }

    /// The motion along `keys` with nothing of it solved.
    fn unplayed(&self, keys: &[MotionKey], onward: bool) -> Played {
        let mut base = self.assembly().clone();
        if !onward {
            base.heading = Heading::default();
        }
        Played {
            base,
            onward,
            keys: keys.to_vec(),
            parts: self.placed_occurrences().into_iter().filter(|o| o.is_active_leaf()).map(|o| o.path).collect(),
            frames: Vec::new(),
            stopped: None,
        }
    }

    /// The motion `time` seconds in.
    fn play(&mut self, played: &mut Played, time: f64) -> Result<Frame, MateRefusal> {
        let whole = frame_before(time);
        self.play_through(played, whole)?;
        let from = whole as f64 / FRAMES_PER_SECOND;
        if time <= from + 1e-9 {
            return Ok(played.frames[whole].clone());
        }
        let found = self.advance(played, &played.frames[whole], from, time);
        if found.is_err() {
            if interrupted() {
                return Err(cancelled());
            }
            // It stops before the next frame, which says when.
            self.play_through(played, whole + 1)?;
        }
        found
    }

    /// Solves the frames up to `last` that are not solved yet.
    fn play_through(&mut self, played: &mut Played, last: usize) -> Result<(), MateRefusal> {
        while played.frames.len() <= last {
            if let Some(refusal) = &played.stopped {
                return Err(refusal.clone());
            }
            match self.frame(played, played.frames.last(), played.frames.len()) {
                Ok(frame) => played.frames.push(frame),
                // Stopped from outside, it goes on from here when it is asked again.
                Err(_) if interrupted() => return Err(cancelled()),
                Err(refusal) => played.stopped = Some(refusal),
            }
        }
        Ok(())
    }

    /// Frame `k` of the motion, from the one `before` it. Refused with when the motion stops,
    /// where the mates let it go no further.
    fn frame(&mut self, played: &Played, before: Option<&Frame>, k: usize) -> Result<Frame, MateRefusal> {
        let at = |k: usize| k as f64 / FRAMES_PER_SECOND;
        let next = match before {
            None => {
                let values = values_at(&played.keys, 0.0);
                self.step_to(&played.base, &values).map(|state| Frame::of(&played.base, &state, values))
            }
            Some(frame) => self.advance(played, frame, at(k - 1), at(k)),
        };
        let refusal = match next {
            Err(refusal) if !interrupted() => refusal,
            other => return other,
        };
        let time = before.map_or(0.0, |frame| self.stop(played, frame, at(k - 1), at(k)));
        Err(MateRefusal { message: format!("the motion stops at {time:.2} s: {}", refusal.message), ..refusal })
    }

    /// When the motion stops between `frame`, at `from`, and `to`, which it cannot reach.
    fn stop(&mut self, played: &Played, frame: &Frame, from: f64, to: f64) -> f64 {
        let (mut good, mut bad) = (from, to);
        for _ in 0..HALVINGS {
            let middle = 0.5 * (good + bad);
            if self.advance(played, frame, from, middle).is_ok() {
                good = middle;
            } else {
                bad = middle;
            }
        }
        good
    }

    /// The motion at `to`, from `frame`, where it is at `from`: through every key between, in
    /// turns short enough to tell which way they go.
    fn advance(&mut self, played: &Played, frame: &Frame, from: f64, to: f64) -> Result<Frame, MateRefusal> {
        let keys = &played.keys;
        let mut stops: Vec<f64> = keys.iter().map(|k| k.time).filter(|t| *t > from && *t < to).collect();
        stops.push(to);
        stops.sort_by(f64::total_cmp);
        stops.dedup();
        let (mut state, mut values) = (frame.onto(&played.base)?, frame.values.clone());
        let mut since = from;
        for stop in stops {
            let target = values_at(keys, stop);
            let turns = values.iter().zip(&target).filter(|((id, _), _)| degrees_driven(&played.base, *id));
            let most = turns.map(|((_, a), (_, b))| (b - a).abs()).fold(0.0, f64::max);
            let steps = (most / TURN).ceil().max(1.0) as usize;
            for i in 1..=steps {
                let time = if i == steps { stop } else { since + (stop - since) * i as f64 / steps as f64 };
                values = values_at(keys, time);
                state = self.step_to(&state, &values)?;
            }
            since = stop;
        }
        Ok(Frame::of(&played.base, &state, values))
    }

    /// `from`, where the mates hold, with driven mates at `values`: solved and proved.
    fn step_to(&mut self, from: &Assembly, values: &[(MateId, f64)]) -> Result<Assembly, MateRefusal> {
        if interrupted() {
            return Err(cancelled());
        }
        let mut next = from.clone();
        drive(&mut next, values)?;
        if next == *from {
            return Ok(next);
        }
        self.moving(Moves::Values(values.iter().map(|(id, _)| *id).collect()), |doc| {
            let went = doc.solve_step(from, &next)?;
            let kept = bodies::locals(&Scope::new(&next, &doc.table, &doc.store), &went.poses);
            bodies::keep(&mut next, kept);
            next.heading = went.heading;
            doc.refresh_mechanical(&mut next, None)?;
            doc.certify_truth(&next)?;
            Ok(next)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(mate: u32, time: f64, value: f64) -> MotionKey {
        MotionKey { mate: MateId(mate), time, value }
    }

    #[test]
    fn values_go_evenly_between_keys_and_hold_outside_them() {
        let keys = [key(3, 1.0, 10.0), key(3, 2.0, 30.0), key(3, 4.0, 0.0), key(7, 0.0, 180.0), key(7, 4.0, 540.0)];
        let at = |t: f64| values_at(&keys, t).into_iter().map(|(_, v)| v).collect::<Vec<_>>();
        assert_eq!(at(0.0), [10.0, 180.0]);
        assert_eq!(at(1.5), [20.0, 315.0]);
        assert_eq!(at(2.0), [30.0, 360.0]);
        assert_eq!(at(3.0), [15.0, 450.0]);
        assert_eq!(at(9.0), [0.0, 540.0]);
    }

    /// A file that holds a Mate Controller and nothing newer keeps its bytes, number and
    /// revision; the first key makes it a file of this version.
    #[test]
    fn a_mate_controller_of_an_older_file_stays_as_it_was() {
        let mut old = serde_json::to_value(Assembly::new("Rig")).unwrap();
        old["mate_controller"] = serde_json::json!({ "mates": [7], "positions": [{ "name": "Low", "values": [1.5] }] });
        let mut read = Assembly::from_truth(old.to_string().as_bytes(), None).unwrap();
        assert_eq!(read.timeline.motion.as_ref().unwrap().positions[0].values, [1.5]);
        let written = |a: &Assembly| serde_json::from_slice::<serde_json::Value>(&a.truth_entries().json).unwrap();
        assert_eq!(written(&read), old);

        read.timeline.motion.as_mut().unwrap().keys.push(key(7, 1.0, 2.0));
        let new = written(&read);
        assert_eq!(
            (&new["format"], new.get("mate_controller")),
            (&serde_json::json!(crate::schema::TIMELINE_FORMAT), None)
        );
        assert_eq!(Assembly::from_truth(new.to_string().as_bytes(), None).unwrap().timeline, read.timeline);
        assert_eq!(read.geometry_hash(), Assembly::new("Rig").geometry_hash());
    }

    /// A damaged timeline is refused with what is wrong in it, an old Mate Controller too.
    #[test]
    fn a_damaged_timeline_says_what_is_wrong() {
        let read = |field: &str, value: serde_json::Value| {
            let mut file = serde_json::to_value(Assembly::new("Rig")).unwrap();
            file[field] = value;
            Assembly::from_truth(file.to_string().as_bytes(), None).unwrap_err().to_string()
        };
        let key = |time: serde_json::Value| serde_json::json!({ "mate": 7, "time": time, "value": 1.0 });
        let motion = |time| serde_json::json!({ "motion": { "mates": [7], "keys": [key(time)] } });
        let said = [
            (read("timeline", serde_json::json!({ "sound": [] })), "unknown field `sound`"),
            (read("timeline", motion(serde_json::json!("late"))), "invalid type: string \"late\""),
            (read("timeline", serde_json::json!([1])), "invalid type"),
            (read("mate_controller", serde_json::json!({ "mates": [7], "position": [] })), "unknown field `position`"),
        ];
        for (message, wanted) in said {
            assert!(message.contains(wanted) && message.contains("the timeline: "), "{message}");
            assert!(!message.contains("Kept") && !message.contains("variant"), "{message}");
        }
    }

    #[test]
    fn a_timeline_is_checked_and_put_in_order() {
        let mut t = Timeline {
            motion: Some(MotionTrack {
                mates: vec![MateId(7), MateId(3)],
                positions: Vec::new(),
                keys: vec![key(7, 4.0, 540.0), key(7, 0.0, 180.0), key(3, 1.0, 5.0)],
            }),
            explode: vec![
                ExplodeSpan { step: 2, start: 5.0, length: 1.0 },
                ExplodeSpan { step: 1, start: 4.0, length: 1.0 },
            ],
            camera: vec![CameraKey { time: 0.0, target: [0.0; 3], distance: 600.0, yaw: -60.0, pitch: 30.0 }],
        };
        assert!(t.check().is_err());
        t.normalize();
        t.check().unwrap();
        assert_eq!(t.length(), 6.0);
        let written = serde_json::to_value(&t).unwrap();
        assert_eq!(serde_json::from_value::<Timeline>(written).unwrap(), t);

        let changed = |edit: fn(&mut Timeline)| {
            let mut bad = t.clone();
            edit(&mut bad);
            bad.check().unwrap_err()
        };
        assert!(changed(|t| t.motion.as_mut().unwrap().keys[0].time = -1.0).contains("outside the timeline"));
        assert!(changed(|t| t.motion.as_mut().unwrap().keys[2].time = 0.0).contains("two at one time"));
        assert!(changed(|t| t.motion.as_mut().unwrap().mates.truncate(1)).contains("not among its driven mates"));
        assert!(changed(|t| t.explode[1].step = 1).contains("twice"));
        assert!(changed(|t| t.camera[0].distance = 0.0).contains("no usable place"));
        t.keep_steps(&BTreeSet::from([2]));
        assert_eq!(t.explode.iter().map(|s| s.step).collect::<Vec<_>>(), [2]);
    }
}
