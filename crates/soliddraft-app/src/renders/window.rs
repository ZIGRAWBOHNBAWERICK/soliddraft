//! The File menu's "Export picture or video" window.

use crate::windows::Place;
use soliddraft_video::Status;

use super::{Format, Kind, Shot};
use crate::number_field::NumberField;
use crate::state::{AppState, NoteKind};

const TITLE: &str = "Export picture or video";

/// Sizes offered by name, in pixels.
const SIZES: [(&str, [u32; 2]); 4] = [
    ("1920 x 1080", [1920, 1080]),
    ("1280 x 720", [1280, 720]),
    ("3840 x 2160", [3840, 2160]),
    ("1080 x 1080", [1080, 1080]),
];

/// The window as it is filled in.
pub(crate) struct Dialog {
    shot: Shot,
    /// A turntable or a clip as a video, not as its pictures.
    video: bool,
    custom: bool,
    /// Whether a video can be made here, as last looked up.
    status: Status,
    /// Cisco's encoder on its way.
    #[cfg(target_os = "linux")]
    download: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

impl Dialog {
    pub(crate) fn new() -> Dialog {
        let status = soliddraft_video::status();
        Dialog {
            shot: Shot::default(),
            video: !matches!(status, Status::Unavailable(_)),
            custom: false,
            status,
            #[cfg(target_os = "linux")]
            download: None,
        }
    }

    pub(super) fn choose_clip(&mut self) {
        self.shot.kind = Kind::Clip;
    }

    /// Whether Export can do what the window says.
    fn ready(&self) -> bool {
        self.shot.kind == Kind::Picture || !self.video || self.status == Status::Ready
    }

    fn format(&self) -> Format {
        match (self.shot.kind, self.video) {
            (Kind::Picture, _) => Format::Png,
            (_, true) => Format::Mp4,
            (_, false) => Format::Pictures,
        }
    }
}

/// Draws the window, and starts the export when asked.
pub(super) fn dialog(ctx: &egui::Context, state: &mut AppState) {
    let Some(mut dialog) = state.renders.dialog.take() else { return };
    if !super::can_export(state) {
        return;
    }
    let timeline = state.assembly.session.as_ref().filter(|_| state.assembly.is_active()).map(|s| s.doc.timeline());
    let clip = timeline.is_some_and(|t| t.length() > 0.0);
    let camera = timeline.is_some_and(|t| !t.camera.is_empty());
    if !clip && dialog.shot.kind == Kind::Clip {
        dialog.shot.kind = Kind::Picture;
    }
    let busy = super::exporting(state);
    let (mut open, mut export, mut closed) = (true, false, false);
    crate::look::dim_page(ctx);
    egui::Window::new(TITLE).collapsible(false).resizable(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        crate::form_keys::form(ui, |ui, accept| {
            ui.set_max_width(380.0);
            ui.horizontal(|ui| {
                control(crate::look::choice(ui, &mut dialog.shot.kind, Kind::Picture, "Picture"), "Export a picture");
                control(
                    crate::look::choice(ui, &mut dialog.shot.kind, Kind::Turntable, "Turntable"),
                    "Export a turntable",
                );
                let button = ui.add_enabled_ui(clip, |ui| {
                    crate::look::choice(ui, &mut dialog.shot.kind, Kind::Clip, "Motion clip")
                });
                control(button.inner, "Export a motion clip");
                button.response.on_disabled_hover_text("Needs an assembly with something on its timeline");
            });
            size(ui, &mut dialog);
            let timeline_camera = dialog.shot.kind == Kind::Clip && camera;
            if timeline_camera {
                ui.label("The camera moves as the timeline says.");
            } else {
                crate::look::tick(ui, &mut dialog.shot.fit, "Fit the model to the picture")
                    .on_hover_text("Off: the view as it is in the window");
            }
            if dialog.shot.kind == Kind::Turntable {
                ui.horizontal(|ui| {
                    ui.label("Seconds for a turn");
                    ui.add(NumberField::new(&mut dialog.shot.seconds).range(1.0..=60.0).speed(0.1).max_decimals(1));
                });
            }
            if dialog.shot.kind != Kind::Picture {
                ui.separator();
                let possible = !matches!(dialog.status, Status::Unavailable(_));
                let video =
                    ui.add_enabled_ui(possible, |ui| crate::look::choice(ui, &mut dialog.video, true, "Video (MP4)"));
                control(video.inner, "Export as video");
                control(
                    crate::look::choice(ui, &mut dialog.video, false, "Pictures (PNG files in a zip)"),
                    "Export as pictures",
                );
                if let Status::Unavailable(why) = &dialog.status {
                    ui.label(format!("No video: {why}."));
                }
                #[cfg(target_os = "linux")]
                if dialog.video {
                    cisco(ui, &mut dialog, state);
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                let button = ui.add_enabled(dialog.ready() && !busy, egui::Button::new("Export…"));
                export = button.clicked() || (accept && dialog.ready() && !busy);
                control(button, "Export");
                closed = ui.button("Close").clicked();
            });
        });
    });
    if export {
        match start(state, &dialog) {
            Ok(true) => return,
            Ok(false) => {}
            Err(why) => state.note(why, NoteKind::Error),
        }
    }
    if open && !closed {
        state.renders.dialog = Some(dialog);
    }
}

/// Lets a browser check find a control.
fn control(response: egui::Response, name: &str) {
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, response.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (response, name);
}

fn size(ui: &mut egui::Ui, dialog: &mut Dialog) {
    ui.horizontal(|ui| {
        ui.label("Size");
        let chosen = SIZES.iter().find(|(_, size)| *size == dialog.shot.size && !dialog.custom);
        egui::ComboBox::from_id_salt("render size").selected_text(chosen.map_or("Custom", |&(name, _)| name)).show_ui(
            ui,
            |ui| {
                for (name, size) in SIZES {
                    if ui.selectable_label(!dialog.custom && dialog.shot.size == size, name).clicked() {
                        (dialog.shot.size, dialog.custom) = (size, false);
                    }
                }
                if ui.selectable_label(dialog.custom, "Custom").clicked() {
                    dialog.custom = true;
                }
            },
        );
        if dialog.custom {
            let [width, height] = &mut dialog.shot.size;
            ui.add(NumberField::new(width).range(16..=8192).suffix(" wide"));
            ui.add(NumberField::new(height).range(16..=8192).suffix(" high"));
        }
    });
}

/// Asks where to save and starts. `false` when the user chose no file.
fn start(state: &mut AppState, dialog: &Dialog) -> Result<bool, String> {
    let format = dialog.format();
    let filter = match format {
        Format::Png => "PNG picture",
        Format::Mp4 => "MP4 video",
        Format::Pictures => "Zip of pictures",
    };
    let suffix = match dialog.shot.kind {
        Kind::Picture => "",
        Kind::Turntable => " turntable",
        Kind::Clip => " motion",
    };
    let name = format!("{}{suffix}.{}", super::name(state), format.extension());
    let Some(path) = crate::platform::save_path(TITLE, filter, format.extension(), &name) else { return Ok(false) };
    super::begin(state, &dialog.shot, path)?;
    Ok(true)
}

/// Cisco's encoder: downloaded when the user asks, turned on and off or removed here, with
/// what Cisco's terms ask to be shown beside that.
#[cfg(target_os = "linux")]
fn cisco(ui: &mut egui::Ui, dialog: &mut Dialog, state: &mut AppState) {
    use soliddraft_video::cisco::{NOTICE, Store, TERMS};
    let store = Store::default();
    let mut changed = Ok(());
    if let Some(download) = &dialog.download {
        match download.try_recv() {
            Ok(done) => {
                changed = done;
                dialog.download = None;
                dialog.status = soliddraft_video::status();
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => dialog.download = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    ui.group(|ui| {
        match dialog.status {
            _ if dialog.download.is_some() => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Downloading from Cisco…");
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            Status::Missing => {
                ui.label(
                    "Videos on Linux are made by Cisco's encoder. Your computer downloads it from \
                     Cisco, under Cisco's terms below.",
                );
                if ui.button("Download from Cisco").clicked() {
                    let (send, receive) = std::sync::mpsc::channel();
                    let ctx = ui.ctx().clone();
                    let store = store.clone();
                    std::thread::spawn(move || {
                        let _ = send.send(store.install());
                        ctx.request_repaint();
                    });
                    dialog.download = Some(receive);
                }
            }
            Status::Ready | Status::Off => {
                let mut on = dialog.status == Status::Ready;
                if crate::look::tick(ui, &mut on, "Use Cisco's encoder").changed() {
                    changed = store.set_on(on);
                    dialog.status = soliddraft_video::status();
                }
                if ui.button("Remove Cisco's encoder").clicked() {
                    changed = store.remove();
                    dialog.status = soliddraft_video::status();
                }
            }
            Status::Unavailable(_) => {}
        }
        ui.label(NOTICE);
        crate::look::fold("Cisco's terms").show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| ui.label(TERMS));
        });
    });
    if let Err(why) = changed {
        state.note(why, NoteKind::Error);
    }
}
