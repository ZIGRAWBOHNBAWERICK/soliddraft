//! One export as work to take a step at a time: solve where a clip's motion goes, draw each
//! picture, keep or encode it, and hand over the file's bytes.

use std::sync::{Arc, Mutex};

use glam::Vec3;
use soliddraft_assembly::{AssemblyDocument, CameraKey, DefinitionIndex, Scene, SharedMesh, Timeline};
use soliddraft_kernel_api::BodyId;
use soliddraft_tessellation::DeviceBudget;
use soliddraft_video::{Settings, Video};

use super::{FPS, Format, Gpu, Kind, Shot, View};
use crate::document::DisplayMesh;
use crate::geometry_message::for_user;
use crate::state::AppState;
use crate::viewport::assembly::{AssemblyFrame, Detail};
use crate::viewport::camera::Camera;
use crate::viewport::offscreen::{Look, Offscreen, Picture};
use crate::viewport::render::{DisplayMode, FrameInput};

/// The longest a turntable takes to go round, in seconds.
const SLOWEST_TURN: f64 = 60.0;
/// The most pictures one export draws: ten minutes of video.
const MOST_PICTURES: usize = 10 * 60 * FPS as usize;
/// How much of a fitted picture is left clear around the model.
const MARGIN: f32 = 1.06;
/// The most the pictures of one zip come to. The page holds them all, and the archive beside
/// them, in less memory than the format's own limit.
const MOST_ZIPPED: u64 = if cfg!(target_arch = "wasm32") { 1 << 30 } else { crate::zip::LARGEST };

/// An export under way.
pub struct Job {
    gpu: Gpu,
    painter: Offscreen,
    shot: Shot,
    subject: Subject,
    look: Look,
    /// The camera where neither the turntable nor the timeline moves it.
    camera: Camera,
    /// The turntable's camera track.
    turn: Option<Timeline>,
    /// The timeline moves the camera.
    timeline_camera: bool,
    /// Each picture's time, in seconds: of the turntable's turn or of the clip.
    times: Vec<f64>,
    /// How long the zip of the pictures kept so far is.
    zipped: u64,
    /// How many of the times have been solved to find how far the motion reaches, and how
    /// many have to be: all of them for a fitted picture of the timeline, none otherwise.
    solved: usize,
    to_solve: usize,
    /// The box around the model, over the whole motion once it is solved.
    reach: Option<(Vec3, Vec3)>,
    drawn: usize,
    /// The picture on its way back from the GPU.
    pending: Option<crate::viewport::offscreen::Pending>,
    waiting: bool,
    sink: Sink,
}

/// What is drawn.
enum Subject {
    Part {
        meshes: Vec<(BodyId, Arc<DisplayMesh>)>,
        preview: Option<Arc<DisplayMesh>>,
        threads: Option<Arc<DisplayMesh>>,
    },
    Assembly(Box<Stage>),
}

/// An assembly's instances and meshes, and the copy that plays its timeline.
struct Stage {
    playing: Option<AssemblyDocument>,
    scene: Arc<Mutex<Scene>>,
    meshes: Vec<(DefinitionIndex, SharedMesh)>,
    deviations: Vec<(DefinitionIndex, [f32; 3])>,
    budget: DeviceBudget,
    display: DisplayMode,
    /// The box around the parts that are drawn, where they are now.
    bounds: Option<(Vec3, Vec3)>,
}

impl Stage {
    /// Puts the parts where the timeline has them at `time`, and says where it has the
    /// viewer.
    fn pose(&mut self, time: f64) -> Result<Option<CameraKey>, String> {
        let Some(doc) = self.playing.as_mut() else { return Ok(None) };
        let moment = doc.show_at(time).map_err(|refusal| for_user(&refusal.message))?;
        self.scene.lock().expect("the scene lock").update(doc);
        self.bounds = drawn_box(doc);
        Ok(moment.camera)
    }
}

/// The box around the parts that are drawn, where they are shown. A hidden part is in no
/// picture, so it frames none.
fn drawn_box(doc: &AssemblyDocument) -> Option<(Vec3, Vec3)> {
    let table = doc.table();
    let rows = table.all_flags().iter().zip(table.all_bounds());
    let drawn = rows.filter(|(flags, found)| flags.drawn_part() && !found.is_empty());
    around(drawn.map(|(_, found)| (found.min.as_vec3(), found.max.as_vec3())))
}

/// The box around all of `boxes`.
fn around(boxes: impl Iterator<Item = (Vec3, Vec3)>) -> Option<(Vec3, Vec3)> {
    boxes.reduce(|(low, high), (lo, hi)| (low.min(lo), high.max(hi)))
}

/// Where the pictures go.
enum Sink {
    Still(Vec<u8>),
    Video(Box<Video>),
    Files(Vec<(String, Vec<u8>)>),
}

impl Job {
    /// Takes what `shot` needs from the open document, which may then be worked on while the
    /// job runs.
    pub(super) fn new(state: &mut AppState, gpu: Gpu, shot: &Shot, format: Format) -> Result<Job, String> {
        match (shot.kind, format) {
            (Kind::Picture, Format::Png) | (Kind::Turntable | Kind::Clip, Format::Mp4 | Format::Pictures) => {}
            (Kind::Picture, _) => return Err("a picture is a .png file".into()),
            _ => return Err("a turntable or a clip is an .mp4 video, or its pictures in a .zip".into()),
        }
        if !super::can_export(state) {
            return Err("there is nothing to take a picture of".into());
        }
        let [width, height] = shot.size;
        let largest = gpu.device.limits().max_texture_dimension_2d.min(8192);
        if width.min(height) < 16 || width.max(height) > largest {
            return Err(format!("a picture here is from 16 to {largest} pixels a side, not {width} x {height}"));
        }
        let assembly = state.assembly.is_active();
        if !assembly && (shot.kind == Kind::Clip || shot.time.is_some()) {
            return Err("only an assembly has a timeline".into());
        }
        if shot.kind == Kind::Clip && shot.time.is_some() {
            return Err("a clip runs the whole timeline; a time is for a picture or a turntable".into());
        }
        let viewport = match state.assembly.session.as_ref().filter(|_| assembly) {
            Some(s) => &s.viewport,
            None => &state.viewport,
        };
        let mut look = viewport.picture_look();
        // A part shows as its active display state says; an assembly's is read below.
        if let Some(display) = state.doc.display_state().filter(|_| !assembly) {
            look.display = display.mode;
        }
        let mut camera = viewport.camera.clone();
        // A turn to a standard view still under way is finished.
        camera.tick(10.0);
        if let Some(View { target, distance, yaw, pitch, orthographic }) = shot.view {
            let numbers = target.iter().chain([&distance, &yaw, &pitch]);
            if !numbers.copied().all(f64::is_finite) || distance <= 0.0 || pitch.abs() > 90.0 {
                return Err("the camera needs a distance above 0 and a pitch from -90 to 90".into());
            }
            look_from(&mut camera, &CameraKey { time: 0.0, target, distance, yaw, pitch });
            camera.orthographic = orthographic;
        }

        // The timeline is played on a copy, for a clip, or for a picture or a turntable of one
        // of its times.
        let plays = shot.kind == Kind::Clip || shot.time.is_some();
        let (mut length, mut keys_camera) = (0.0, false);
        if let Some(s) = state.assembly.session.as_ref().filter(|_| assembly) {
            length = s.doc.timeline().length();
            keys_camera = !s.doc.timeline().camera.is_empty();
        }
        let every = |count: usize| (0..count).map(|i| i as f64 / f64::from(FPS)).collect::<Vec<_>>();
        let times = match shot.kind {
            Kind::Picture => vec![0.0],
            Kind::Turntable => {
                if !(1.0..=SLOWEST_TURN).contains(&shot.seconds) {
                    return Err(format!("a turntable takes from 1 to {SLOWEST_TURN} seconds to go round"));
                }
                // Evenly round the whole turn, also when its seconds are no whole number of
                // pictures.
                let count = (shot.seconds * f64::from(FPS)).round() as usize;
                (0..count).map(|i| i as f64 * shot.seconds / count as f64).collect()
            }
            Kind::Clip => {
                // The pictures before the end: a 7 second motion is 210 of them.
                let count = (length * f64::from(FPS) - 1e-6).ceil().max(0.0) as usize;
                if count == 0 {
                    return Err("the timeline takes no time: give it a mate's values, an explode step or \
                                a camera"
                        .into());
                }
                if count > MOST_PICTURES {
                    return Err("a clip is at most ten minutes long".into());
                }
                every(count)
            }
        };
        // A turntable's camera goes round the model, whatever the timeline says.
        let timeline_camera = plays && keys_camera && shot.view.is_none() && shot.kind != Kind::Turntable;

        // Said before any work, when this computer cannot make the video.
        let sink = match format {
            Format::Png => Sink::Still(Vec::new()),
            Format::Mp4 => Sink::Video(Box::new(Video::new(Settings { width, height, fps: FPS })?)),
            Format::Pictures => Sink::Files(Vec::with_capacity(times.len())),
        };

        let (subject, reach) = if assembly {
            let budget = state.graphics_device.display_budget;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            let display = s.doc.assembly().viewport_state().map_or(s.viewport.display, |v| v.mode);
            let (playing, scene) = if plays {
                let mut copy = s.doc.playing_copy();
                let scene = Scene::new(&mut copy);
                (Some(copy), scene)
            } else {
                // As it is shown: exploded, posed or at a time of the timeline.
                s.doc.finish_loading();
                (None, Scene::snapshot(&s.doc))
            };
            let reach = drawn_box(playing.as_ref().unwrap_or(&s.doc));
            let mut scene = scene;
            let store = playing.as_ref().unwrap_or(&s.doc).store();
            let taken = scene.take_new_meshes(usize::MAX);
            let meshes = taken.iter().filter_map(|&d| Some((d, store.get(d).mesh.clone()?))).collect();
            let deviations = taken.iter().map(|&d| (d, store.get(d).deviations())).collect();
            let scene = Arc::new(Mutex::new(scene));
            let stage = Stage { playing, scene, meshes, deviations, budget, display, bounds: reach };
            (Subject::Assembly(Box::new(stage)), reach)
        } else {
            let visible = crate::tree_visibility::visible(state);
            let hidden = state.doc.hidden_display_bodies();
            let meshes: Vec<_> = state
                .doc
                .meshes
                .iter()
                .filter(|(id, _)| !visible.hidden_bodies.contains(id) && !hidden.contains(id))
                .map(|(id, mesh)| (*id, mesh.clone()))
                .collect();
            let threads = state.graphics.cosmetic_threads.then(|| {
                crate::viewport::threads::marks_on(&state.doc, |body| meshes.iter().any(|(id, _)| *id == body))
            });
            // A section view cuts the picture as it cuts the window.
            let section = state.viewport.section_active.then(|| state.section.mesh(&state.doc)).flatten();
            let preview = section.or_else(|| state.preview_body());
            // The box of what is drawn: the preview that stands in for the bodies, else the
            // bodies that show.
            let drawn = preview
                .as_ref()
                .map(|mesh| mesh.bounds())
                .unwrap_or_else(|| around(meshes.iter().filter_map(|(_, mesh)| mesh.bounds())));
            let reach = drawn.or_else(|| state.doc.bounds());
            (Subject::Part { meshes, preview, threads: threads.flatten() }, reach)
        };

        let samples = gpu.samples;
        let painter = Offscreen::with_samples(&gpu.device, &gpu.queue, gpu.tier, samples);
        // Fitting what the timeline moves needs its parts solved first: at each time of a
        // clip, or at the one time asked for.
        let to_solve = match shot.kind {
            _ if !(plays && shot.fit) || timeline_camera => 0,
            Kind::Clip => times.len(),
            Kind::Picture | Kind::Turntable => 1,
        };
        let reach = reach.filter(|_| to_solve == 0);
        let mut job = Job {
            gpu,
            painter,
            shot: shot.clone(),
            subject,
            look,
            camera,
            turn: None,
            timeline_camera,
            times,
            zipped: 0,
            solved: 0,
            to_solve,
            reach,
            drawn: 0,
            pending: None,
            waiting: false,
            sink,
        };
        if job.to_solve == 0 {
            job.frame_the_model();
        }
        Ok(job)
    }

    /// The points a fitted picture holds: the corners of the model's box and, under a part on
    /// the ground, of the shadow that box casts.
    fn held(&self, (lo, hi): (Vec3, Vec3)) -> Vec<Vec3> {
        let mut points: Vec<Vec3> = (0..8)
            .map(|corner| {
                Vec3::new(
                    if corner & 1 == 0 { lo.x } else { hi.x },
                    if corner & 2 == 0 { lo.y } else { hi.y },
                    if corner & 4 == 0 { lo.z } else { hi.z },
                )
            })
            .collect();
        let controls = &self.look.controls;
        let (_, shadow) = controls.lighting.look(self.look.preset, self.gpu.tier, self.look.floor);
        // Only a part's own bodies cast one, and a section view casts none.
        if shadow && controls.section.is_none() && matches!(self.subject, Subject::Part { .. }) {
            let ground = if controls.lighting.shadow_follows_model { lo.z } else { 0.0 };
            let toward = crate::viewport::environment::softbox_direction();
            let cast: Vec<Vec3> = points.iter().map(|&p| p - toward * ((p.z - ground) / toward.z)).collect();
            points.extend(cast);
        }
        points
    }

    /// When on the timeline the parts of picture `i` are: the time asked for, else the
    /// clip's own.
    fn posed_at(&self, i: usize) -> f64 {
        self.shot.time.unwrap_or(self.times[i])
    }

    /// Fits the camera to the model, when asked to, and lays a turntable's track round it.
    fn frame_the_model(&mut self) {
        let turns = self.shot.kind == Kind::Turntable;
        if self.shot.fit
            && !self.timeline_camera
            && let Some((lo, hi)) = self.reach
        {
            let [width, height] = self.shot.size;
            // A turntable must hold the model from every side.
            let sides = if turns { 72 } else { 1 };
            let yaws: Vec<f32> =
                (0..sides).map(|i| self.camera.yaw + i as f32 * std::f32::consts::TAU / sides as f32).collect();
            let points = self.held((lo, hi));
            // A turntable turns about the model; a still picture is centred on all it holds.
            let (low, high) = points.iter().fold((lo, hi), |(a, b), &p| (a.min(p), b.max(p)));
            self.camera.target = if turns { (lo + hi) / 2.0 } else { (low + high) / 2.0 };
            fit(&mut self.camera, &points, width as f32 / height as f32, &yaws);
        }
        if turns {
            self.turn = Some(turntable(&self.camera, self.shot.seconds));
        }
    }

    /// How many pictures the export holds.
    pub fn pictures(&self) -> usize {
        self.times.len()
    }

    /// How far it is, from 0 to 1.
    pub fn done(&self) -> f32 {
        (self.solved + self.drawn) as f32 / (self.to_solve + self.times.len() + 1) as f32
    }

    /// Whether the last step found nothing to do until the browser has worked.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Does the next piece of work, and gives the file's bytes once it is the last.
    pub fn step(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.waiting = false;
        if self.solved < self.to_solve {
            let time = self.posed_at(self.solved);
            if let Subject::Assembly(stage) = &mut self.subject {
                stage.pose(time)?;
                self.reach = around(self.reach.into_iter().chain(stage.bounds));
            }
            self.solved += 1;
            if self.solved == self.to_solve {
                self.frame_the_model();
            }
            return Ok(None);
        }
        if let Some(mut pending) = self.pending.take() {
            // On the desktop this thread is the export's own, so it sleeps until the GPU is
            // done. The page cannot wait, and asks again a frame later.
            #[cfg(not(target_arch = "wasm32"))]
            let back = Some(pending.wait(&self.gpu.device));
            #[cfg(target_arch = "wasm32")]
            let back = pending.take(&self.gpu.device);
            match back {
                Some(picture) => self.keep(picture.map_err(|e| format!("a picture could not be drawn: {e}"))?)?,
                None => {
                    self.pending = Some(pending);
                    self.waiting = true;
                }
            }
            return Ok(None);
        }
        if self.drawn < self.times.len() {
            if matches!(&self.sink, Sink::Video(video) if video.busy()) {
                self.waiting = true;
                return Ok(None);
            }
            let input = self.input(self.times[self.drawn])?;
            // A renderer that has not held this assembly takes its meshes a frame later.
            if self.drawn == 0 && input.assembly.is_some() {
                self.painter.load(&self.gpu.device, &self.gpu.queue, &input);
            }
            self.pending = Some(self.painter.draw(&self.gpu.device, &self.gpu.queue, &input));
            if input.assembly.is_some() && self.painter.left_out() {
                return Err("the graphics device cannot hold all of this assembly's meshes, so a picture would \
                            show only part of it"
                    .into());
            }
            self.drawn += 1;
            return Ok(None);
        }
        match &mut self.sink {
            Sink::Still(png) => Ok(Some(std::mem::take(png))),
            Sink::Video(video) => match video.finish() {
                Some(file) => file.map(Some),
                None => {
                    self.waiting = true;
                    Ok(None)
                }
            },
            Sink::Files(files) => crate::zip::stored(files).map(Some),
        }
    }

    fn keep(&mut self, picture: Picture) -> Result<(), String> {
        let png = |p: &Picture| p.png().map_err(|e| format!("a picture could not be written: {e}"));
        match &mut self.sink {
            Sink::Still(still) => *still = png(&picture)?,
            Sink::Video(video) => video.push(&picture.pixels)?,
            Sink::Files(files) => {
                let number = files.len() + 1;
                let (name, bytes) = (format!("picture-{number:05}.png"), png(&picture)?);
                self.zipped += crate::zip::entry(&name, bytes.len() as u64);
                if self.zipped > MOST_ZIPPED {
                    return Err(format!(
                        "the pictures come to more than {} GB, which one zip here cannot hold: choose a smaller \
                         size, a shorter turn or an .mp4 video",
                        MOST_ZIPPED >> 30
                    ));
                }
                files.push((name, bytes));
            }
        }
        Ok(())
    }

    /// The frame of the picture at `time`.
    fn input(&mut self, time: f64) -> Result<FrameInput, String> {
        let posed = self.shot.time.unwrap_or(time);
        let moved = match &mut self.subject {
            Subject::Assembly(stage) => stage.pose(posed)?,
            Subject::Part { .. } => None,
        };
        let mut camera = self.camera.clone();
        let track = match &self.turn {
            Some(track) => track.camera_at(time),
            None => moved.filter(|_| self.timeline_camera),
        };
        if let Some(at) = &track {
            look_from(&mut camera, at);
        }
        let [width, height] = self.shot.size;
        let aspect = width as f32 / height as f32;
        let mut input = self.look.frame(&camera, self.shot.size);
        // The near and far planes hold what this picture draws, however deep that is beside
        // how large it looks.
        let drawn = match &self.subject {
            Subject::Assembly(stage) => stage.bounds,
            Subject::Part { .. } => self.reach,
        };
        let points = drawn.map(|found| self.held(found)).unwrap_or_default();
        input.proj = camera.projection_holding(aspect, &points);
        match &self.subject {
            Subject::Part { meshes, preview, threads } => {
                input.meshes = (1, meshes.clone());
                input.preview.clone_from(preview);
                input.threads.clone_from(threads);
            }
            Subject::Assembly(stage) => {
                input.display = stage.display;
                let generation = stage.scene.lock().expect("the scene lock").generation();
                input.assembly = Some(AssemblyFrame {
                    scene: stage.scene.clone(),
                    generation,
                    meshes: stage.meshes.clone(),
                    view_proj: (input.proj * input.view).as_dmat4(),
                    eye: camera.eye().as_dvec3(),
                    // Every part, each with its own shape, however small on screen.
                    detail: Detail { drop_px: 0.0, box_px: 0.0 },
                    levels: Vec::new(),
                    deviations: stage.deviations.clone(),
                    budget: stage.budget,
                    display: stage.display,
                });
            }
        }
        Ok(input)
    }
}

/// Moves `camera` where a camera key says.
fn look_from(camera: &mut Camera, at: &CameraKey) {
    let [yaw, pitch] = [at.yaw, at.pitch].map(|degrees| degrees.to_radians() as f32);
    let target = glam::DVec3::from_array(at.target).as_vec3();
    camera.set_pose("Picture", target, at.distance as f32, yaw, pitch);
}

/// The camera track of a turntable: once round what `camera` looks at, at an even speed. Its
/// last key is the first one again, which no picture is taken at.
fn turntable(camera: &Camera, seconds: f64) -> Timeline {
    let key = |time: f64, turned: f64| CameraKey {
        time,
        target: camera.target.as_dvec3().to_array(),
        distance: f64::from(camera.distance),
        yaw: f64::from(camera.yaw).to_degrees() + turned,
        pitch: f64::from(camera.pitch).to_degrees(),
    };
    Timeline { camera: vec![key(0.0, 0.0), key(seconds, 360.0)], ..Timeline::default() }
}

/// Moves `camera` along its view until every one of `points` is inside a picture of `aspect`,
/// seen from each of `yaws`.
fn fit(camera: &mut Camera, points: &[Vec3], aspect: f32, yaws: &[f32]) {
    let tan = (camera.fov_y / 2.0).tan();
    let mut seen = camera.clone();
    let mut needed: f32 = 0.0;
    for &yaw in yaws {
        seen.yaw = yaw;
        let (right, up, back) = (seen.right(), seen.up(), seen.direction());
        for &point in points {
            let at = point - camera.target;
            let across = at.dot(up).abs().max(at.dot(right).abs() / aspect) / tan * MARGIN;
            // In perspective a corner nearer the viewer also needs the eye behind it.
            let toward = if camera.orthographic { 0.0 } else { at.dot(back) };
            needed = needed.max(toward + across);
        }
    }
    camera.distance = needed.max(1.0);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::document::{Command, Document, ExtrudeParams};

    /// The export's thread sleeps while the GPU draws: one step draws a picture and one keeps
    /// it. Asking the GPU over and over held a core for as long as the export ran.
    #[test]
    fn a_picture_is_waited_for_not_asked_after_over_and_over() {
        let Ok(gpu) = Gpu::without_window() else {
            assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "no graphics device");
            return;
        };
        let mut doc = Document::new("Block", crate::startup::kernel());
        doc.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap();
        let mut state = AppState::new(doc);
        let mut job = Job::new(&mut state, gpu, &Shot::default(), Format::Png).unwrap();
        for step in 0..2 {
            assert!(job.step().unwrap().is_none(), "step {step}");
        }
        assert!(job.step().unwrap().is_some(), "the picture is made in three steps");
    }
}
