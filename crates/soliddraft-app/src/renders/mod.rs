//! Pictures, turntables and motion clips of the open part or assembly: File > Export picture
//! or video, and `export_render` for scripts and MCP clients.
//!
//! Everything is drawn with the window's own renderer into a texture ([`crate::viewport::offscreen`]),
//! never recorded from the window, so a picture may have any size and be taken from any
//! camera. A turntable is a camera track that goes once round; a motion clip is the
//! assembly's timeline, each picture placed by
//! [`soliddraft_assembly::AssemblyDocument::place_at`].
//!
//! The work is a [`job::Job`] taken a step at a time: on the desktop on a thread of its own,
//! in the browser a step or two each frame. Both run beside the window, with how far they are
//! and a Cancel.

mod job;
pub mod registry;
pub mod tools;
mod window;

use crate::windows::Place;
use std::path::{Path, PathBuf};

use egui_wgpu::wgpu;

pub use job::Job;

use crate::behind::{Again, Over, Shown};
use crate::state::{AppState, NoteKind};
use crate::viewport::look::Tier;

/// Pictures a second of turntables and clips.
pub const FPS: u32 = 30;

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One picture.
    Picture,
    /// The model turning once round.
    Turntable,
    /// The assembly's timeline.
    Clip,
}

/// What is written, which the file's name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// One PNG picture.
    Png,
    /// An MP4 (H.264) video.
    Mp4,
    /// The video's pictures as PNG files in a zip.
    Pictures,
}

impl Format {
    /// The format of a file called `path`.
    pub fn of_path(path: &Path) -> Option<Format> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "png" => Some(Format::Png),
            "mp4" => Some(Format::Mp4),
            "zip" => Some(Format::Pictures),
            _ => None,
        }
    }

    /// The extension its files take.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Mp4 => "mp4",
            Format::Pictures => "zip",
        }
    }
}

/// A camera: where it looks and from where, as a timeline's camera keys say it, and whether
/// it draws without perspective.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// What it looks at.
    pub target: [f64; 3],
    /// How far from that it is, in millimetres.
    pub distance: f64,
    /// Degrees about +Z from +X toward +Y.
    pub yaw: f64,
    /// Degrees above the XY plane.
    pub pitch: f64,
    /// Without perspective.
    pub orthographic: bool,
}

/// What to export.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// A picture, a turntable or a clip.
    pub kind: Kind,
    /// Width and height in pixels.
    pub size: [u32; 2],
    /// How long a turntable takes to go round.
    pub seconds: f64,
    /// A picture of the assembly at this time of its timeline, not as it is shown.
    pub time: Option<f64>,
    /// The camera; `None` for the window's.
    pub view: Option<View>,
    /// Moves the camera along its view until the model fills the picture. A timeline that
    /// moves the camera is left to do so.
    pub fit: bool,
}

impl Default for Shot {
    fn default() -> Shot {
        Shot { kind: Kind::Picture, size: [1920, 1080], seconds: 6.0, time: None, view: None, fit: true }
    }
}

/// What an export wrote.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct Exported {
    /// The file.
    pub path: PathBuf,
    /// How many pictures it holds.
    pub pictures: usize,
}

/// The GPU pictures are drawn on: the window's, or one of its own where there is no window.
#[derive(Clone)]
pub struct Gpu {
    /// The device.
    pub device: wgpu::Device,
    /// Its queue.
    pub queue: wgpu::Queue,
    /// What it can draw.
    pub tier: Tier,
    /// Samples a pixel for smooth edges.
    pub samples: u32,
}

impl Gpu {
    /// A GPU without a window.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn without_window() -> Result<Gpu, String> {
        let failed = |e: &dyn std::fmt::Display| format!("there is no graphics device to draw pictures with: {e}");
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| failed(&e))?;
        let info = adapter.get_info();
        let wanted = wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::INDIRECT_FIRST_INSTANCE,
            required_limits: adapter.limits(),
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wanted)).map_err(|e| failed(&e))?;
        let tier = Tier::of(info.backend, &device.limits());
        let offers = crate::viewport::render::ViewportRenderer::graphics_device(&adapter, &device, 4);
        Ok(Gpu { device, queue, tier, samples: offers.active_samples })
    }
}

/// Renders' part of the app.
#[derive(Default)]
pub struct State {
    /// The window's GPU, or one made for calls without a window.
    pub gpu: Option<Gpu>,
    pub(crate) dialog: Option<window::Dialog>,
    running: Option<Running>,
}

/// An export under way.
struct Running {
    path: PathBuf,
    over: Over,
    done: f32,
    work: Work,
}

/// Opens the export window.
pub(crate) fn open(state: &mut AppState) {
    if can_export(state) {
        state.renders.dialog = Some(window::Dialog::new());
    }
}

/// Opens the export window with the motion clip chosen; one already open keeps what else was
/// filled in.
pub(crate) fn open_clip(state: &mut AppState) {
    if can_export(state) {
        state.renders.dialog.get_or_insert_with(window::Dialog::new).choose_clip();
    }
}

/// Whether there is something to take a picture of.
pub fn can_export(state: &AppState) -> bool {
    if state.start.is_some() || state.drawing.is_active() {
        false
    } else if state.assembly.is_active() {
        state.assembly.session.is_some()
    } else {
        !state.doc.meshes.is_empty()
    }
}

/// The open document's name, which names what is exported from it.
pub(crate) fn name(state: &AppState) -> String {
    match state.assembly.session.as_ref().filter(|_| state.assembly.is_active()) {
        Some(s) => s.doc.name().to_owned(),
        None => state.doc.name.clone(),
    }
}

fn gpu(state: &mut AppState) -> Result<Gpu, String> {
    if let Some(gpu) = &state.renders.gpu {
        return Ok(gpu.clone());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let gpu = Gpu::without_window()?;
        state.renders.gpu = Some(gpu.clone());
        Ok(gpu)
    }
    #[cfg(target_arch = "wasm32")]
    Err("there is no graphics device to draw pictures with".into())
}

/// The job for `shot` written to `path`.
fn job(state: &mut AppState, shot: &Shot, path: &Path) -> Result<Job, String> {
    let format = Format::of_path(path).ok_or("the path must end in .png, .mp4 or .zip")?;
    let gpu = gpu(state)?;
    Job::new(state, gpu, shot, format)
}

/// Draws and writes `shot` before returning, as scripts and MCP clients ask.
#[cfg(not(target_arch = "wasm32"))]
pub fn export(state: &mut AppState, shot: &Shot, path: &Path) -> Result<Exported, String> {
    let mut job = job(state, shot, path)?;
    let (shown, again) = again(state, shot);
    crate::behind::recorded(state, (shown, path, again), &Over::named(), |_| {
        let bytes = loop {
            if let Some(bytes) = job.step()? {
                break bytes;
            }
        };
        crate::platform::write_file(path, &bytes)?;
        Ok((Exported { path: path.to_owned(), pictures: job.pictures() }, vec![path.to_owned()]))
    })
}

/// Starts exporting `shot` to `path`, which the user named, beside the window.
pub fn begin(state: &mut AppState, shot: &Shot, path: PathBuf) -> Result<(), String> {
    begin_over(state, shot, path, Over::named())
}

/// [`begin`], writing over no more than `over` allows.
pub(crate) fn begin_over(state: &mut AppState, shot: &Shot, path: PathBuf, over: Over) -> Result<(), String> {
    if state.renders.running.is_some() {
        return Err("wait for the export under way, or cancel it".into());
    }
    let ctx = state.script.ctx.clone();
    let work = Work::start(&ctx, job(state, shot, &path)?)?;
    let (shown, again) = again(state, shot);
    crate::behind::writing(state, shown, &path, again, &over);
    state.renders.running = Some(Running { path, over, done: 0.0, work });
    ctx.request_repaint();
    Ok(())
}

/// The document `shot` is of, and how it is taken again: from the camera the view has now.
fn again(state: &AppState, shot: &Shot) -> (Shown, Again) {
    let assembly = state.assembly.session.as_ref().filter(|_| state.assembly.is_active());
    let shown = if assembly.is_some() { Shown::Assembly } else { Shown::Part };
    let timeline_moves_it = shot.kind == Kind::Clip && assembly.is_some_and(|s| !s.doc.timeline().camera.is_empty());
    let mut again = shot.clone();
    if shot.view.is_none() && shot.time.is_none() && !timeline_moves_it {
        let mut camera = assembly.map_or(&state.viewport, |s| &s.viewport).camera.clone();
        camera.tick(10.0);
        again.view = Some(View {
            target: camera.target.as_dvec3().to_array(),
            distance: camera.distance.into(),
            yaw: f64::from(camera.yaw).to_degrees(),
            pitch: f64::from(camera.pitch).to_degrees().clamp(-90.0, 90.0),
            orthographic: camera.orthographic,
        });
    }
    (shown, Again::Picture(again))
}

/// Whether an export is under way.
pub fn exporting(state: &AppState) -> bool {
    state.renders.running.is_some()
}

/// Stops the export under way. Nothing is written.
pub fn cancel(state: &mut AppState) {
    if let Some(running) = state.renders.running.take() {
        let said = format!("Cancelled: {} was not written", file_name(&running.path));
        crate::behind::wrote(state, &running.path, Err(said.clone()));
        state.note(said, NoteKind::Info);
    }
}

/// Takes the export on and writes its file once it is made. The window asks each frame.
pub fn poll(state: &mut AppState) {
    let Some(mut running) = state.renders.running.take() else { return };
    let Some(made) = running.work.advance(&mut running.done) else {
        state.renders.running = Some(running);
        return;
    };
    let name = file_name(&running.path);
    let path = &running.path;
    let write =
        |bytes: Vec<u8>| running.over.allows([path.as_path()]).and_then(|()| crate::platform::write_file(path, &bytes));
    let done = made.and_then(write).map_err(|why| crate::geometry_message::for_user(&why));
    crate::behind::wrote(state, path, done.clone().map(|()| vec![path.clone()]));
    match done {
        Ok(()) => state.note(format!("Wrote {name}"), NoteKind::Answer),
        Err(why) => state.note(why, NoteKind::Error),
    }
}

/// Draws the export window and, while an export runs, how far it is with its Cancel.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    window::dialog(ctx, state);
    let Some(running) = &state.renders.running else { return };
    let mut open = true;
    let mut cancelled = false;
    egui::Window::new("Exporting").collapsible(false).resizable(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        ui.label(file_name(&running.path));
        crate::look::progress(ui, egui::ProgressBar::new(running.done).desired_width(240.0).show_percentage());
        let button = ui.button("Cancel");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Cancel export", button.rect);
        cancelled = button.clicked();
    });
    ctx.request_repaint();
    // Cancel is read before the work, so a click wins even when it has just finished.
    if cancelled || !open {
        cancel(state);
    } else {
        poll(state);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The thread that draws, and what it says.
#[cfg(not(target_arch = "wasm32"))]
struct Work {
    progress: std::sync::mpsc::Receiver<f32>,
    answer: std::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
    interrupt: soliddraft_kernel_api::Interrupt,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Work {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Work {
    fn start(ctx: &egui::Context, mut job: Job) -> Result<Work, String> {
        let interrupt = soliddraft_kernel_api::Interrupt::new();
        let stop = interrupt.clone();
        let (says, progress) = std::sync::mpsc::channel();
        let (send, answer) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("render-export".into())
            .spawn(move || {
                let mut said = 0.0;
                let made = stop.run(|| {
                    loop {
                        if stop.stopped() {
                            return Err("the export was stopped".to_string());
                        }
                        if let Some(bytes) = job.step()? {
                            return Ok(bytes);
                        }
                        // Said when it moves, so the window wakes no oftener.
                        if job.done() != said {
                            said = job.done();
                            let _ = says.send(said);
                            repaint.request_repaint();
                        }
                    }
                });
                let _ = send.send(made);
                repaint.request_repaint();
            })
            .map_err(|e| format!("Could not start the export: {e}"))?;
        Ok(Work { progress, answer, interrupt })
    }

    /// The file, once it is made. `done` is how far it is.
    fn advance(&mut self, done: &mut f32) -> Option<Result<Vec<u8>, String>> {
        use std::sync::mpsc::TryRecvError;
        while let Ok(at) = self.progress.try_recv() {
            *done = at;
        }
        match self.answer.try_recv() {
            Err(TryRecvError::Empty) => None,
            Ok(made) => Some(made),
            Err(TryRecvError::Disconnected) => Some(Err("the export stopped unexpectedly".into())),
        }
    }
}

/// The page has one thread: it takes steps for this long each frame.
#[cfg(target_arch = "wasm32")]
const SLICE: std::time::Duration = std::time::Duration::from_millis(30);

#[cfg(target_arch = "wasm32")]
struct Work(Box<Job>);

#[cfg(target_arch = "wasm32")]
impl Work {
    fn start(_: &egui::Context, job: Job) -> Result<Work, String> {
        Ok(Work(Box::new(job)))
    }

    fn advance(&mut self, done: &mut f32) -> Option<Result<Vec<u8>, String>> {
        let began = web_time::Instant::now();
        while began.elapsed() < SLICE {
            match self.0.step() {
                Ok(Some(bytes)) => return Some(Ok(bytes)),
                Ok(None) if self.0.waiting() => break,
                Ok(None) => {}
                Err(why) => return Some(Err(why)),
            }
        }
        *done = self.0.done();
        None
    }
}
