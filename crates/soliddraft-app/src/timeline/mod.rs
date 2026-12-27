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

use crate::assembly::{AssemblySession, AssemblyState};
use crate::geometry_message::for_user;
use crate::interference::motion::Asker;
use crate::state::AppState;
use crate::viewport::camera::Camera;
use soliddraft_assembly::timeline::{FRAMES_PER_SECOND, LONGEST};
use soliddraft_assembly::{
    AssemblyDocument, CameraKey, MateId, MotionBasis, MotionClashes, MotionSolved, OccurrencePath, Placement, Timeline,
    TimelineEdit,
};
use std::collections::BTreeMap;

/// How long an explode step takes until that is changed, in seconds.
const STEP_SECONDS: f64 = 1.0;
/// Times nearer than this are one time.
const SAME: f64 = 1e-6;
/// The most two views are apart, in degrees, before the way from one to the other is further than
/// it need be.
const HALF_TURN: f64 = 180.001;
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
    /// Opens the export window with the motion clip chosen.
    ExportClip,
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
    /// What went wrong last, until something else is done or the timeline changes.
    pub error: Option<String>,
    /// The timeline that was said of.
    said_of: Option<Timeline>,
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
            said_of: None,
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

    /// What the pointer has hold of.
    pub fn grabbed(&self) -> Option<Item> {
        self.sheet.grabbed()
    }

    /// The time the parts are shown at.
    pub fn shown_at(&self) -> Option<f64> {
        self.shown.as_ref().map(|(time, _)| *time)
    }

    /// The panel as another assembly finds it: open or not, and nothing of the last one.
    pub(crate) fn for_another(&self) -> Draft {
        Draft { open: self.open, repeat: self.repeat, speed: self.speed, ..Draft::default() }
    }

    /// Lets the time go on by `by` while it plays, as far as `edge` until the rest is solved, and to
    /// `end`. The times it passed, from one to another.
    fn go_on(&mut self, by: f64, edge: f64, end: f64) -> Vec<[f64; 2]> {
        let from = self.time;
        self.time = from + by;
        if self.time > edge && end > edge {
            // The rest is being solved; it goes on when that is there.
            self.time = from.max(edge);
        } else if self.time >= end {
            if self.repeat && end > 0.0 {
                self.time %= end;
                return vec![[from, end], [0.0, if by < end { self.time } else { end }]];
            }
            (self.time, self.playing) = (end, None);
        }
        vec![[from, self.time]]
    }

    fn unsay(&mut self) {
        (self.error, self.said_of) = (None, None);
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

/// How far there is anything to show, and where playing ends. Where the mates stop the motion,
/// both are there.
fn ends(doc: &AssemblyDocument, solved: &MotionSolved) -> (f64, f64) {
    let length = doc.timeline().length();
    let edge = if solved.whole { length } else { solved.until.unwrap_or(0.0).min(length) };
    (edge, if solved.stops.is_some() { edge } else { length })
}

/// When `item` starts and how long it takes. `None` when the panel has it no more.
fn span_of(doc: &AssemblyDocument, item: Item) -> Option<[f64; 2]> {
    let timeline = doc.timeline();
    match item {
        Item::Key(mate, at) => {
            let key = timeline.motion_keys().iter().find(|k| k.mate == mate && same(k.time, at))?;
            doc.drivable_mates().iter().any(|m| m.id == mate).then_some([key.time, 0.0])
        }
        Item::Step(step) => timeline.explode.iter().find(|s| s.step == step).map(|s| [s.start, s.length]),
        Item::View(at) => timeline.camera.iter().find(|k| same(k.time, at)).map(|k| [k.time, 0.0]),
    }
}

/// Selects `item`. Either it or components are selected, never both, so Delete has one meaning.
fn select(s: &mut AssemblySession, d: &mut Draft, item: Option<Item>) {
    if item.is_some() {
        s.select(None);
    }
    d.selected = item;
}

/// Drops what the panel keeps of the timeline that is not so any more. An undo, a configuration
/// or another panel may have changed it, and a component may have been selected in many ways.
fn settle(s: &AssemblySession, d: &mut Draft) {
    let there = |item| span_of(&s.doc, item);
    if d.selected.is_some_and(|item| s.selected.is_some() || there(item).is_none()) {
        d.selected = None;
    }
    d.sheet.settle(there);
    match (&d.error, &d.said_of) {
        (Some(_), None) => d.said_of = Some(s.doc.timeline().clone()),
        (Some(_), Some(of)) if of != s.doc.timeline() => d.unsay(),
        _ => {}
    }
}

/// The view now as a key at `time`.
fn view_key(camera: &Camera, time: f64) -> CameraKey {
    let tidy = |v: f32| (f64::from(v) * 1e3).round() / 1e3;
    CameraKey {
        time,
        target: camera.target.to_array().map(tidy),
        distance: tidy(camera.distance),
        yaw: tidy(camera.yaw.to_degrees()),
        pitch: tidy(camera.pitch.to_degrees()).clamp(-90.0, 90.0),
    }
}

/// The edit that leaves `keys` as the keys of the view. Every edit of them comes through here, as
/// each may change which key comes after which: from each to the next the view turns the short way
/// round. Only where the timeline turned further already, as a script may ask, it still does.
fn views(timeline: &Timeline, mut keys: Vec<CameraKey>) -> TimelineEdit {
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    let further = |from: f64, to: f64| {
        let mut ways = timeline.camera.windows(2).filter(|w| (w[1].yaw - w[0].yaw).abs() > HALF_TURN);
        ways.any(|w| w[0].time < to - SAME && w[1].time > from + SAME)
    };
    let turned = |time: f64| timeline.camera_at(time).map_or(0.0, |key| key.yaw);
    // Whole turns, so a key keeps the angle it was given.
    let mut turns = 0.0;
    for i in 1..keys.len() {
        let [from, to] = [keys[i - 1], keys[i]];
        // The key before has its turns already.
        let by = to.yaw - (from.yaw - turns);
        let wanted = if further(from.time, to.time) { turned(to.time) - turned(from.time) } else { 0.0 };
        if (wanted - by).abs() > HALF_TURN {
            turns += 360.0 * ((wanted - by) / 360.0).round();
        }
        keys[i].yaw += turns;
    }
    TimelineEdit { camera: Some(keys), ..TimelineEdit::default() }
}

/// The edit that puts `key` among the keys of the view, in place of one at its time.
fn views_with(timeline: &Timeline, key: CameraKey) -> TimelineEdit {
    let others = timeline.camera.iter().filter(|k| !same(k.time, key.time)).copied();
    views(timeline, others.chain([key]).collect())
}

fn views_without(timeline: &Timeline, at: f64) -> TimelineEdit {
    views(timeline, timeline.camera.iter().filter(|k| !same(k.time, at)).copied().collect())
}

/// The edit that puts the key of the view at `from` at `to`.
fn views_moved(timeline: &Timeline, from: f64, to: f64) -> TimelineEdit {
    let put = |k: &CameraKey| CameraKey { time: if same(k.time, from) { to } else { k.time }, ..*k };
    let keys: Vec<CameraKey> = timeline.camera.iter().map(put).collect();
    if keys.is_sorted_by(|a, b| a.time <= b.time) {
        // Each comes after the one it did, and turns from it as it did.
        return TimelineEdit { camera: Some(keys), ..TimelineEdit::default() };
    }
    views(timeline, keys)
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
            Ok((views_moved(timeline, from, to), Item::View(to)))
        }
    }
}

/// The edit that takes `item` off.
fn without(doc: &AssemblyDocument, item: Item) -> Result<TimelineEdit, String> {
    Ok(match item {
        Item::Key(mate, at) => keyed(doc, mate, |keys| keys.retain(|(time, _)| !same(*time, at)))?,
        Item::Step(step) => steps(vec![(step, None)]),
        Item::View(at) => views_without(doc.timeline(), at),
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
        TimelineAction::AddView => (views_with(timeline, view_key(camera, time)), Some(Item::View(time))),
        TimelineAction::SetView(at) => (views_with(timeline, view_key(camera, at)), Some(Item::View(at))),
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
    state.assembly.timeline.unsay();
    match action {
        TimelineAction::Toggle => {
            state.assembly.timeline.open = !state.assembly.timeline.open;
            if !state.assembly.timeline.open {
                close(state);
            }
            return;
        }
        TimelineAction::FindClashes => {
            // Starting says first how a search that is out of date ended, which is no news here.
            let begun = crate::interference::motion::start(state, Asker::Panel);
            state.assembly.timeline.error = begun.err().map(|why| for_user(&why));
            return;
        }
        TimelineAction::StopClashes => return crate::interference::motion::stop_for_user(state),
        TimelineAction::ExportClip => return crate::renders::open_clip(state),
        _ => {}
    }
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    let Some(s) = session.as_mut() else { return };
    match edit_for(&s.doc, &s.viewport.camera, d, &action) {
        Ok(None) => {}
        Ok(Some((edit, selected))) => {
            match s.doc.edit_timeline(&edit) {
                Ok(()) => select(s, d, selected),
                Err(refusal) => d.fail(&refusal.message),
            }
            return;
        }
        Err(why) => return d.fail(&why),
    }
    match action {
        TimelineAction::Play if d.playing.is_some() => d.playing = None,
        TimelineAction::Play => {
            if d.time >= ends(&s.doc, &s.doc.motion_solved()).1 - SAME {
                d.time = 0.0;
            }
            // The first picture starts the clock.
            d.playing = Some(f64::INFINITY);
            d.held = None;
        }
        TimelineAction::Seek(time) => d.time = time.clamp(0.0, LONGEST),
        TimelineAction::Repeat => d.repeat = !d.repeat,
        TimelineAction::Speed(speed) => d.speed = speed,
        TimelineAction::MoveView => d.moves_view = !d.moves_view,
        TimelineAction::Select(item) => select(s, d, item),
        TimelineAction::Solve => d.held = None,
        TimelineAction::StopSolving => {
            s.doc.cancel_motion();
            d.held = Some(s.doc.motion_basis());
            d.playing = None;
        }
        TimelineAction::ShowClash(index) => {
            // While it plays it plays on from there.
            if let Some(clash) = d.clashes.as_ref().and_then(|found| found.clashes.clashes.get(index)) {
                d.time = clash.first;
            }
        }
        _ => {}
    }
}

/// Puts the parts back where the assembly has them, and ends what ran for the panel.
fn close(state: &mut AppState) {
    crate::interference::motion::stop(state, Asker::Panel);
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

/// Whether the clashes listed are of another motion than the assembly's now; `None` when none
/// are listed or they are being looked for.
pub(crate) fn clashes_are_old(state: &AppState) -> Option<bool> {
    let s = state.assembly.session.as_ref().filter(|s| !s.doc.clashes_pending())?;
    state.assembly.timeline.clashes.as_ref().map(|found| !s.doc.moves_as(&found.basis))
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
    settle(s, d);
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
        d.unsay();
    }
    if d.held.is_none()
        && let Err(why) = s.doc.begin_motion()
    {
        d.held = Some(s.doc.motion_basis());
        d.fail(&why);
    }
    let now = ctx.input(|i| i.time);
    let solved = s.doc.motion_solved();
    let blank = is_blank(s.doc.timeline());
    let (edge, end) = ends(&s.doc, &solved);
    let mut passed = Vec::new();
    if let Some(last) = d.playing {
        d.playing = Some(now);
        passed = d.go_on((now - last).clamp(0.0, SLOWEST) * d.speed, edge, end);
    }
    if blank {
        d.playing = None;
        if d.shown.take().is_some() {
            s.doc.end_pose();
        }
    } else {
        show(s, d, &solved, edge);
    }
    light(s, d, now, &passed);
    if d.playing.is_some() || solved.working || !d.lit.is_empty() {
        ctx.request_repaint();
    }
}

/// Shows the parts, and the view, as they are at the panel's time.
fn show(s: &mut AssemblySession, d: &mut Draft, solved: &MotionSolved, edge: f64) {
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

/// Colours the parts that clash at the time shown, or while it plays at any time `passed` since the
/// last picture.
fn light(s: &mut AssemblySession, d: &mut Draft, now: f64, passed: &[[f64; 2]]) {
    let playing = d.playing.is_some();
    d.lit.retain(|_, until| playing && *until > now);
    let mut rows = Vec::new();
    if let (Some(found), Some(at)) = (&d.clashes, d.shown_at())
        && s.doc.moves_as(&found.basis)
    {
        let there = [[at, at]];
        let times: &[[f64; 2]] = if passed.is_empty() { &there } else { passed };
        for (i, clash) in found.clashes.clashes.iter().enumerate() {
            if times.iter().any(|[from, to]| clash.first <= to + SAME && clash.last >= from - SAME) {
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

    fn looking(degrees: f32, time: f64) -> CameraKey {
        let mut camera = Camera::default();
        camera.set_pose("", glam::Vec3::ZERO, 600.0, degrees.to_radians(), 0.5);
        view_key(&camera, time)
    }

    /// A timeline whose view is turned to angles at times, as a script counts them.
    fn turned(keys: &[(f64, f64)]) -> Timeline {
        let camera = keys.iter().map(|&(time, yaw)| CameraKey { yaw, ..looking(0.0, time) }).collect();
        Timeline { camera, ..Timeline::default() }
    }

    /// The angles of the keys an edit leaves, in order of time.
    fn yaws(edit: TimelineEdit) -> Vec<f64> {
        edit.camera.unwrap().iter().map(|k| k.yaw.round()).collect()
    }

    /// Whichever edit makes two views neighbours, the way between them is the short one.
    #[test]
    fn a_view_is_reached_the_short_way_round() {
        let mut line = Timeline::default();
        for (time, looked) in [(0.0, 170.0), (1.0, -170.0), (2.0, 100.0), (3.0, -90.0)] {
            line.camera = views_with(&line, looking(looked, time)).camera.unwrap();
        }
        assert_eq!(line.camera.iter().map(|k| k.yaw.round()).collect::<Vec<_>>(), [170.0, 190.0, 100.0, 270.0]);

        // One put in place of another, one put between two, and the first one replaced.
        let two = turned(&[(0.0, 0.0), (2.0, 170.0)]);
        assert_eq!(yaws(views_with(&two, looking(-170.0, 2.0))), [0.0, -170.0]);
        assert_eq!(yaws(views_with(&two, looking(-100.0, 1.0))), [0.0, -100.0, -190.0]);
        assert_eq!(yaws(views_with(&two, looking(-170.0, 0.0))), [-170.0, -190.0]);

        // Those between taken away, and one moved past another.
        let mut line = turned(&[(0.0, 0.0), (1.0, 170.0), (2.0, 300.0), (3.0, 420.0), (4.0, 540.0)]);
        for at in [1.0, 2.0, 3.0] {
            line.camera = views_without(&line, at).camera.unwrap();
        }
        assert_eq!((line.camera[1].yaw - line.camera[0].yaw).abs().round(), 180.0);
        let line = turned(&[(0.0, 0.0), (1.0, 170.0), (2.0, 340.0)]);
        assert_eq!(yaws(views_moved(&line, 1.0, 3.0)), [0.0, -20.0, -190.0]);

        // Two turns a script asked for are two still.
        let spun = turned(&[(0.0, 0.0), (4.0, 720.0), (5.0, 800.0)]);
        assert_eq!(yaws(views_with(&spun, looking(0.0, 2.0))), [0.0, 360.0, 720.0, 800.0]);
        assert_eq!(yaws(views_with(&spun, looking(90.0, 4.0))), [0.0, 810.0, 800.0]);
        assert_eq!(yaws(views_moved(&spun, 4.0, 1.0)), [0.0, 720.0, 800.0]);
        assert_eq!(yaws(views_without(&spun, 5.0)), [0.0, 720.0]);
    }

    /// The clash of 17 ms the review missed: four times as fast, in a window of 14 pictures a
    /// second, wherever the pictures fall and round the end.
    #[test]
    fn no_time_goes_by_between_two_pictures_unseen() {
        for late in 0..20 {
            let mut d = Draft { time: f64::from(late) * 0.05, repeat: true, ..Draft::default() };
            let (mut seen, mut went) = (0, 0.0);
            while went < 8.0 {
                let by = 4.0 / 14.0;
                let passed = d.go_on(by, 4.0, 4.0);
                let long: f64 = passed.iter().map(|[from, to]| to - from).sum();
                assert!((long - by).abs() < 1e-9, "{passed:?}");
                seen += passed.iter().filter(|[from, to]| 1.008 <= *to && 1.025 >= *from).count();
                went += by;
            }
            assert!(seen >= 2, "seen {seen} times from {} s", f64::from(late) * 0.05);
        }
        // A motion shorter than a picture is all passed, and one not solved yet waits at its edge.
        let mut d = Draft { repeat: true, ..Draft::default() };
        assert_eq!(d.go_on(0.4, 0.1, 0.1)[1], [0.0, 0.1]);
        d.time = 1.0;
        assert_eq!((d.go_on(0.4, 1.2, 4.0), d.time), (vec![[1.0, 1.2]], 1.2));
    }
}
