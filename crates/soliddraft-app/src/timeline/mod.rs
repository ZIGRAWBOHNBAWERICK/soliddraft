//! The Motion panel: the timeline of the open assembly along the bottom of the window. It plays
//! and scrubs the motion, edits its keys, and lists its clashes.
//!
//! The timeline, its frames and the search for clashes are `soliddraft-assembly`'s (see
//! `docs/assemblies.md`). This module holds what the panel is at ([`Draft`]), turns what is done
//! in it into edits, each one undo step ([`apply`]), and shows the time it is at ([`frame`]).
//! The motion is solved beside the window, so a frame of the window only puts parts where a frame
//! of the motion already has them.

pub mod panel;
pub(crate) mod registry;

use crate::assembly::AssemblyState;
use crate::geometry_message::for_user;
use crate::state::AppState;
use crate::viewport::camera::Camera;
use soliddraft_assembly::timeline::{FRAMES_PER_SECOND, LONGEST};
use soliddraft_assembly::{
    AssemblyDocument, CameraKey, MateId, MotionBasis, MotionClashes, OccurrencePath, Placement, Timeline, TimelineEdit,
};
use std::collections::BTreeMap;

/// How long an explode step takes until that is changed, in seconds.
const STEP_SECONDS: f64 = 1.0;
/// Times nearer than this are one time.
const SAME: f64 = 1e-6;
/// The most a picture goes on by, in seconds: a window that draws slowly plays slowly.
const SLOWEST: f64 = 0.1;
/// How long a clash stays lit while the motion plays, in seconds, so one between two pictures
/// is seen too.
const LIT: f64 = 0.4;

/// The colour of parts that clash, on a light and on a dark ground.
const CLASH: [u8; 3] = [0xd4, 0x22, 0x22];

/// Something on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    /// A mate's key at a time.
    Key(MateId, f64),
    /// An explode step, by its id.
    Step(u32),
    /// A key of the view at a time.
    View(f64),
}

/// What the panel and its commands ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineAction {
    /// Shows or hides the panel.
    Toggle,
    /// Plays, or stops where it is.
    Play,
    /// Goes to a time, in seconds.
    Seek(f64),
    /// Starts again at the end, or stops there.
    Repeat,
    /// How many seconds of motion go by in one.
    Speed(f64),
    /// Whether the keys of the view move it.
    MoveView,
    Select(Option<Item>),
    /// A key where the time is, with the value the mate has there.
    AddKey(MateId),
    /// A mate's value at a time, in place of the key it has there.
    SetKey(MateId, f64, f64),
    /// An explode step where the time is.
    AddStep(u32),
    /// Every explode step not on the timeline, one after the other from where the time is.
    AddSteps,
    /// The view as it is now, where the time is.
    AddView,
    /// Puts something at another time.
    Move(Item, f64),
    /// When an explode step starts and how long it takes.
    Span(u32, f64, f64),
    /// The view as it is now, in place of a key's.
    SetView(f64),
    /// Takes something off, or what is selected.
    Delete(Option<Item>),
    /// Goes on solving the motion.
    Solve,
    /// Stops solving it.
    StopSolving,
    FindClashes,
    StopClashes,
    /// Goes to where a clash of the list begins.
    ShowClash(usize),
}

/// The clashes found, and the motion they are of.
pub struct FoundClashes {
    pub clashes: MotionClashes,
    basis: MotionBasis,
}

/// Where the panel is.
pub struct Draft {
    pub open: bool,
    /// The time it is at, in seconds.
    pub time: f64,
    /// The window's time when the last picture was drawn, while it plays.
    playing: Option<f64>,
    pub repeat: bool,
    pub speed: f64,
    /// Whether the keys of the view move it.
    pub moves_view: bool,
    pub selected: Option<Item>,
    /// What was last found.
    pub clashes: Option<FoundClashes>,
    /// The clashes shown now, by their place in the list, each until a time of the window.
    pub lit: BTreeMap<usize, f64>,
    /// What went wrong last, until something goes right.
    pub error: Option<String>,
    /// The motion whose solving was stopped here.
    held: Option<MotionBasis>,
    /// The time the parts are shown at, and where that has them.
    shown: Option<(f64, Vec<(OccurrencePath, Placement)>)>,
    /// Whether an edit put the parts back since.
    outdated: bool,
    /// What the panel's drawing keeps between frames.
    sheet: panel::Sheet,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: false,
            time: 0.0,
            playing: None,
            repeat: false,
            speed: 1.0,
            moves_view: true,
            selected: None,
            clashes: None,
            lit: BTreeMap::new(),
            error: None,
            held: None,
            shown: None,
            outdated: false,
            sheet: panel::Sheet::default(),
        }
    }
}

impl Draft {
    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// The time the parts are shown at.
    pub fn shown_at(&self) -> Option<f64> {
        self.shown.as_ref().map(|(time, _)| *time)
    }

    /// The panel as another assembly finds it: open or not, and nothing of the last one.
    pub(crate) fn for_another(&self) -> Draft {
        Draft { open: self.open, repeat: self.repeat, speed: self.speed, ..Draft::default() }
    }

    fn fail(&mut self, why: &str) {
        self.error = Some(for_user(why));
        self.playing = None;
    }
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < SAME
}

/// Whether nothing is on the timeline.
fn is_blank(timeline: &Timeline) -> bool {
    timeline.motion_keys().is_empty() && timeline.explode.is_empty() && timeline.camera.is_empty()
}

/// When the last key of a mate is.
pub(crate) fn motion_end(timeline: &Timeline) -> f64 {
    timeline.motion_keys().iter().map(|k| k.time).fold(0.0, f64::max)
}

/// The view now as a key at `time`. Its turn is counted the short way from where the keys have
/// it then, so the view does not go round the long way to it.
fn view_key(camera: &Camera, timeline: &Timeline, time: f64) -> CameraKey {
    let tidy = |v: f32| (f64::from(v) * 1e3).round() / 1e3;
    let yaw = tidy(camera.yaw.to_degrees());
    let near = timeline.camera_at(time).map_or(yaw, |key| key.yaw);
    CameraKey {
        time,
        target: camera.target.to_array().map(tidy),
        distance: tidy(camera.distance),
        yaw: yaw + 360.0 * ((near - yaw) / 360.0).round(),
        pitch: tidy(camera.pitch.to_degrees()).clamp(-90.0, 90.0),
    }
}

/// The edit that puts `key` among the keys of the view, in place of one at its time.
fn views_with(timeline: &Timeline, key: CameraKey) -> TimelineEdit {
    let others = timeline.camera.iter().filter(|k| !same(k.time, key.time)).copied();
    TimelineEdit { camera: Some(others.chain([key]).collect()), ..TimelineEdit::default() }
}

fn steps(explode: Vec<(u32, Option<[f64; 2]>)>) -> TimelineEdit {
    TimelineEdit { explode, ..TimelineEdit::default() }
}

/// `mate` with its keys as `change` leaves them.
fn keyed(
    doc: &AssemblyDocument,
    mate: MateId,
    change: impl FnOnce(&mut Vec<(f64, f64)>),
) -> Result<TimelineEdit, String> {
    let name = doc.assembly().known_mates().find(|m| m.id() == mate).map(|m| m.name().to_owned());
    let own = doc.timeline().motion_keys().iter().filter(|k| k.mate == mate);
    let mut keys = own.map(|k| (k.time, k.value)).collect();
    change(&mut keys);
    let motion = vec![(name.ok_or("The mate is no longer there.")?, keys)];
    Ok(TimelineEdit { motion, ..TimelineEdit::default() })
}

fn taken(time: f64) -> String {
    format!("There is a key at {} already.", panel::seconds(time))
}

/// The edit that puts `item` at `to`, and what it then is.
fn moved(doc: &AssemblyDocument, item: Item, to: f64) -> Result<(TimelineEdit, Item), String> {
    let timeline = doc.timeline();
    match item {
        Item::Key(mate, from) => {
            let mut own = timeline.motion_keys().iter().filter(|k| k.mate == mate);
            if own.any(|k| same(k.time, to) && !same(k.time, from)) {
                return Err(taken(to));
            }
            let change = |keys: &mut Vec<(f64, f64)>| {
                keys.iter_mut().filter(|(time, _)| same(*time, from)).for_each(|(time, _)| *time = to);
            };
            Ok((keyed(doc, mate, change)?, Item::Key(mate, to)))
        }
        Item::Step(step) => {
            let span = timeline.explode.iter().find(|s| s.step == step).ok_or("The step is no longer there.")?;
            Ok((steps(vec![(step, Some([to, span.length]))]), item))
        }
        Item::View(from) => {
            if timeline.camera.iter().any(|k| same(k.time, to) && !same(k.time, from)) {
                return Err(taken(to));
            }
            let put = |k: &CameraKey| CameraKey { time: if same(k.time, from) { to } else { k.time }, ..*k };
            let camera = Some(timeline.camera.iter().map(put).collect());
            Ok((TimelineEdit { camera, ..TimelineEdit::default() }, Item::View(to)))
        }
    }
}

/// The edit that takes `item` off.
fn without(doc: &AssemblyDocument, item: Item) -> Result<TimelineEdit, String> {
    Ok(match item {
        Item::Key(mate, at) => keyed(doc, mate, |keys| keys.retain(|(time, _)| !same(*time, at)))?,
        Item::Step(step) => steps(vec![(step, None)]),
        Item::View(at) => {
            let others = doc.timeline().camera.iter().filter(|k| !same(k.time, at));
            TimelineEdit { camera: Some(others.copied().collect()), ..TimelineEdit::default() }
        }
    })
}

/// The explode steps of the configuration shown that are not on the timeline, in their order.
pub(crate) fn untimed(doc: &AssemblyDocument) -> Vec<u32> {
    let timed = |id: u32| doc.timeline().explode.iter().any(|s| s.step == id);
    doc.assembly().explode.iter().map(|s| s.id).filter(|id| !timed(*id)).collect()
}

/// The edit `action` stands for with the panel at `time`, and what is selected after it. `None`
/// when it edits nothing.
fn edit_for(
    doc: &AssemblyDocument,
    camera: &Camera,
    d: &Draft,
    action: &TimelineAction,
) -> Result<Option<(TimelineEdit, Option<Item>)>, String> {
    let timeline = doc.timeline();
    let time = d.time;
    let set = |mate, time, value| {
        let change = |keys: &mut Vec<(f64, f64)>| {
            keys.retain(|(at, _)| !same(*at, time));
            keys.push((time, value));
        };
        keyed(doc, mate, change).map(|edit| (edit, Some(Item::Key(mate, time))))
    };
    let done = match *action {
        TimelineAction::AddKey(mate) => {
            let now = || doc.drivable_mates().into_iter().find(|m| m.id == mate).map(|m| m.value);
            let value = timeline.value_at(mate, time).or_else(now);
            set(mate, time, value.ok_or("This mate cannot be driven.")?)?
        }
        TimelineAction::SetKey(mate, time, value) => set(mate, time, value)?,
        TimelineAction::AddStep(step) => (steps(vec![(step, Some([time, STEP_SECONDS]))]), Some(Item::Step(step))),
        TimelineAction::AddSteps => {
            let starts = (0..).map(|i| time + f64::from(i) * STEP_SECONDS);
            let spans = untimed(doc).into_iter().zip(starts);
            (steps(spans.map(|(step, start)| (step, Some([start, STEP_SECONDS]))).collect()), None)
        }
        TimelineAction::Span(step, start, length) => {
            (steps(vec![(step, Some([start, length]))]), Some(Item::Step(step)))
        }
        TimelineAction::AddView => (views_with(timeline, view_key(camera, timeline, time)), Some(Item::View(time))),
        TimelineAction::SetView(at) => (views_with(timeline, view_key(camera, timeline, at)), Some(Item::View(at))),
        TimelineAction::Move(item, to) => {
            let (edit, item) = moved(doc, item, to)?;
            (edit, Some(item))
        }
        TimelineAction::Delete(item) => {
            let Some(item) = item.or(d.selected) else { return Ok(None) };
            (without(doc, item)?, None)
        }
        _ => return Ok(None),
    };
    Ok(Some(done))
}

/// Does what the panel or a command asks. A change of the timeline is one undo step.
pub fn apply(state: &mut AppState, action: TimelineAction) {
    match action {
        TimelineAction::Toggle => {
            state.assembly.timeline.open = !state.assembly.timeline.open;
            if !state.assembly.timeline.open {
                close(state);
            }
            return;
        }
        TimelineAction::FindClashes => {
            state.assembly.timeline.error = None;
            if let Err(why) = crate::interference::motion::start_for_panel(state) {
                state.assembly.timeline.error = Some(for_user(&why));
            }
            return;
        }
        TimelineAction::StopClashes => return crate::interference::motion::stop_for_panel(state),
        _ => {}
    }
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    let Some(s) = session.as_mut() else { return };
    match edit_for(&s.doc, &s.viewport.camera, d, &action) {
        Ok(None) => {}
        Ok(Some((edit, selected))) => {
            match s.doc.edit_timeline(&edit) {
                Ok(()) => (d.error, d.selected) = (None, selected),
                Err(refusal) => d.fail(&refusal.message),
            }
            return;
        }
        Err(why) => return d.fail(&why),
    }
    match action {
        TimelineAction::Play if d.playing.is_some() => d.playing = None,
        TimelineAction::Play => {
            if d.time >= s.doc.timeline().length() - SAME {
                d.time = 0.0;
            }
            // The first picture starts the clock.
            d.playing = Some(f64::INFINITY);
            (d.held, d.error) = (None, None);
        }
        TimelineAction::Seek(time) => d.time = time.clamp(0.0, LONGEST),
        TimelineAction::Repeat => d.repeat = !d.repeat,
        TimelineAction::Speed(speed) => d.speed = speed,
        TimelineAction::MoveView => d.moves_view = !d.moves_view,
        TimelineAction::Select(item) => d.selected = item,
        TimelineAction::Solve => d.held = None,
        TimelineAction::StopSolving => {
            s.doc.cancel_motion();
            d.held = Some(s.doc.motion_basis());
            d.playing = None;
        }
        TimelineAction::ShowClash(index) => {
            let clash = d.clashes.as_ref().and_then(|found| found.clashes.clashes.get(index));
            if let Some(clash) = clash {
                (d.time, d.playing) = (clash.first, None);
            }
        }
        _ => {}
    }
}

/// Puts the parts back where the assembly has them, and ends what ran for the panel.
fn close(state: &mut AppState) {
    crate::interference::motion::stop_for_panel(state);
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    (d.playing, d.shown, d.outdated) = (None, None, false);
    d.lit.clear();
    if let Some(s) = session.as_mut() {
        s.doc.cancel_motion();
        s.doc.end_pose();
        s.scene.lock().expect("the scene lock").set_marked(s.doc.table(), &[], [0; 3]);
    }
}

/// Takes the clashes found of the motion as it is.
pub(crate) fn take_clashes(state: &mut AppState, clashes: MotionClashes) {
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    if let Some(s) = session.as_ref() {
        d.clashes = Some(FoundClashes { clashes, basis: s.doc.motion_basis() });
    }
}

/// Runs once a frame before the assembly is drawn: takes what was solved, lets the time go on
/// while it plays, and shows the parts as they are then.
pub(crate) fn frame(state: &mut AppState, ctx: &egui::Context) {
    if !state.assembly.timeline.open {
        return;
    }
    crate::interference::motion::poll(state);
    let active = state.assembly.active;
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    let Some(s) = session.as_mut() else { return };
    if !active {
        d.playing = None;
    }
    // A Mate Controller position plays by itself, from an assembly that is all there.
    if s.animation.is_some() || s.doc.is_loading() {
        d.playing = None;
        return;
    }
    if let Err(why) = s.doc.poll_motion() {
        d.held = Some(s.doc.motion_basis());
        d.fail(&why);
    }
    if d.held.as_ref().is_some_and(|basis| !s.doc.moves_as(basis)) {
        d.held = None;
    }
    if d.held.is_none()
        && let Err(why) = s.doc.begin_motion()
    {
        d.held = Some(s.doc.motion_basis());
        d.fail(&why);
    }
    let now = ctx.input(|i| i.time);
    let solved = s.doc.motion_solved();
    let timeline = s.doc.timeline();
    let (length, blank) = (timeline.length(), is_blank(timeline));
    // As far as there is anything to show.
    let edge = if solved.whole { length } else { solved.until.unwrap_or(0.0).min(length) };
    if let Some(last) = d.playing {
        d.playing = Some(now);
        let mut next = d.time + (now - last).clamp(0.0, SLOWEST) * d.speed;
        let end = if solved.stops.is_some() { edge } else { length };
        if next > edge && end > edge {
            // The rest is being solved; it goes on when that is there.
            next = d.time.max(edge);
        } else if next >= end {
            if d.repeat && end > 0.0 {
                next %= end;
            } else {
                (next, d.playing) = (end, None);
            }
        }
        d.time = next;
    }
    if blank {
        d.playing = None;
        if d.shown.take().is_some() {
            s.doc.end_pose();
        }
    } else {
        show(s, d, &solved, edge);
    }
    light(s, d, now);
    if d.playing.is_some() || solved.working || !d.lit.is_empty() {
        ctx.request_repaint();
    }
}

/// Shows the parts, and the view, as they are at the panel's time.
fn show(
    s: &mut crate::assembly::AssemblySession,
    d: &mut Draft,
    solved: &soliddraft_assembly::MotionSolved,
    edge: f64,
) {
    if s.doc.dragging() {
        return;
    }
    let time = d.time.min(s.doc.timeline().length());
    // While it plays it goes from one solved frame to the next.
    let time = match d.playing {
        Some(_) => (time * FRAMES_PER_SECOND + SAME).floor() / FRAMES_PER_SECOND,
        None => time,
    };
    let there = solved.whole || solved.until.is_some_and(|until| time <= until + SAME);
    // Where the mates stop the motion, it stays.
    let at = if there { Some(time) } else { solved.stops.as_ref().and(solved.until).map(|_| edge) };
    // An edit puts the parts back where the assembly has them; so does the exploded view, which
    // stays until the time goes on.
    let put_back = !s.doc.is_posed() && !s.doc.is_exploded();
    let was = d.shown_at();
    match at {
        Some(at) if put_back || d.outdated || was != Some(at) => match s.doc.show_at(at) {
            Ok(moment) => {
                let went = was.is_some_and(|was| was != at);
                if let Some(view) = moment.camera.filter(|_| went && d.moves_view) {
                    s.look_from(&view);
                }
                d.shown = Some((at, moment.parts));
                d.outdated = false;
            }
            Err(refusal) => {
                d.fail(&refusal.message);
                // Left where it is, and not asked again until something changes.
                s.doc.show_pose(&[]);
                d.shown = Some((at, Vec::new()));
                d.outdated = false;
            }
        },
        // Until the motion is solved that far the parts stay where they were last shown.
        None if put_back => {
            if let Some((_, parts)) = &d.shown {
                s.doc.show_pose(parts);
                d.outdated = true;
            }
        }
        _ => {}
    }
}

/// Colours the parts that clash at the time shown.
fn light(s: &mut crate::assembly::AssemblySession, d: &mut Draft, now: f64) {
    let playing = d.playing.is_some();
    d.lit.retain(|_, until| playing && *until > now);
    let mut rows = Vec::new();
    if let (Some(found), Some(at)) = (&d.clashes, d.shown_at())
        && s.doc.moves_as(&found.basis)
    {
        // A picture stands for the time until the next one.
        let ahead = if playing { d.speed.max(1.0) / FRAMES_PER_SECOND } else { 0.0 };
        for (i, clash) in found.clashes.clashes.iter().enumerate() {
            if clash.first <= at + ahead + SAME && clash.last >= at - SAME {
                d.lit.insert(i, now + LIT);
            }
            if d.lit.contains_key(&i) {
                rows.extend([&clash.a, &clash.b].into_iter().filter_map(|path| s.doc.table().find(path)));
            }
        }
    } else {
        d.lit.clear();
    }
    rows.sort();
    rows.dedup();
    s.scene.lock().expect("the scene lock").set_marked(s.doc.table(), &rows, CLASH);
}

/// What the panel shows, for browser checks (see `assembly::shown`).
pub(crate) fn shown(state: &AppState) -> serde_json::Value {
    let d = &state.assembly.timeline;
    let Some(s) = state.assembly.session.as_ref().filter(|_| d.open) else {
        return serde_json::json!({ "open": false });
    };
    let solved = s.doc.motion_solved();
    let timeline = s.doc.timeline();
    serde_json::json!({
        "open": true,
        "time": d.time,
        "shown": d.shown_at(),
        "playing": d.is_playing(),
        "length": timeline.length(),
        "keys": timeline.motion_keys().len(),
        "steps": timeline.explode.len(),
        "views": timeline.camera.len(),
        "solved": solved.until,
        "whole": solved.whole,
        "working": solved.working,
        "clashes": d.clashes.as_ref().map(|found| found.clashes.clashes.len()),
        "lit": d.lit.keys().collect::<Vec<_>>(),
        "error": d.error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The review's case: a view kept in half a turn either way, taken as a key past the back.
    #[test]
    fn a_view_is_reached_the_short_way_round() {
        let mut camera = Camera::default();
        let mut line = Timeline::default();
        for (time, looked, counted) in
            [(0.0, 170.0, 170.0), (1.0, -170.0, 190.0), (2.0, 100.0, 100.0), (3.0, -90.0, 270.0)]
        {
            camera.set_pose("", glam::Vec3::ZERO, 600.0, f32::to_radians(looked), 0.5);
            let key = view_key(&camera, &line, time);
            assert!((key.yaw - counted).abs() < 1e-3, "{looked} at {time} s is {} and not {counted}", key.yaw);
            line.camera = views_with(&line, key).camera.unwrap();
        }
    }
}
