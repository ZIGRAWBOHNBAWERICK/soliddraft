//! The viewport drawn into a texture instead of a window, with the same renderer,
//! shaders and camera: the part thumbnail a save stores, and `soliddraft screenshot`.

use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex, Weak};

use egui_wgpu::wgpu;

use super::camera::Camera;
use super::look::{Preset, Tier};
use super::render::{Controls, DisplayMode, FrameInput, ViewportRenderer};
use super::scenes::Backdrop;
use crate::document::{DisplayMesh, Document};
use soliddraft_kernel_api::BodyId;

/// The size of the thumbnail stored in a part file, in pixels.
pub const THUMBNAIL: [u32; 2] = [512, 384];

/// The texture format pictures are drawn in.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The backdrop of pictures kept in files and shown in previews: the light one whatever mode
/// the window is in.
pub(super) fn light_backdrop() -> Backdrop {
    [egui::Color32::from_rgb(0xf2, 0xf4, 0xf7), egui::Color32::from_rgb(0xd8, 0xdf, 0xe8)].into()
}

/// How a picture of a model looks: without the workspace around it, so with no grid, planes,
/// selection or hover.
pub(crate) struct Look {
    pub display: DisplayMode,
    pub preset: Preset,
    pub controls: Controls,
    pub backdrop: Backdrop,
    pub backdrop_picture: Option<Arc<image::RgbaImage>>,
    /// Whether the ground under the model shows its shadow.
    pub floor: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            display: Default::default(),
            preset: Default::default(),
            controls: Default::default(),
            backdrop: light_backdrop(),
            backdrop_picture: None,
            floor: true,
        }
    }
}

impl Look {
    /// A frame of `size` pixels seen by `camera`, with nothing in it yet. Lines are as wide on
    /// a 1080 pixel picture as in a window, and wider in proportion on a larger one.
    pub(crate) fn frame(&self, camera: &Camera, size: [u32; 2]) -> FrameInput {
        let [width, height] = size;
        FrameInput {
            view: camera.view(),
            proj: camera.projection(width as f32 / height as f32),
            eye: camera.eye(),
            basis: [camera.right(), camera.up(), camera.direction()],
            orthographic: camera.orthographic,
            distance: camera.distance,
            size_px: size,
            pixels_per_point: (height as f32 / 1080.0).max(1.0),
            display: self.display,
            preset: self.preset,
            controls: self.controls,
            backdrop: self.backdrop,
            backdrop_picture: self.backdrop_picture.clone(),
            floor: self.floor,
            hover_id: 0,
            selected_id: 0,
            selected_feature: 0,
            selected_body: None,
            cursor_px: None,
            meshes: (0, Vec::new()),
            ghost: None,
            context: None,
            preview: None,
            threads: None,
            preview_pickable: false,
            pick_revision: None,
            pick_out: Arc::new(Mutex::new(Default::default())),
            assembly: None,
            grid: None,
            planes: None,
            #[cfg(target_arch = "wasm32")]
            part_probe: None,
        }
    }
}

/// A viewport renderer of its own, for pictures drawn without a window. Making one
/// compiles the shaders, so the app keeps it between saves.
pub struct Offscreen {
    renderer: ViewportRenderer,
    /// Identifies the meshes sent to the renderer across document instances.
    uploads: u64,
    meshes: HashMap<BodyId, Weak<DisplayMesh>>,
}

/// An RGBA picture, row by row from the top.
pub struct Picture {
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
}

impl Picture {
    /// The picture as a PNG file's bytes.
    pub fn png(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        let [width, height] = self.size;
        let image = image::RgbaImage::from_raw(width, height, self.pixels.clone()).ok_or("the picture is cut short")?;
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png)?;
        Ok(png.into_inner())
    }
}

impl Offscreen {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, tier: Tier) -> Offscreen {
        Offscreen { renderer: ViewportRenderer::new(device, queue, FORMAT, tier), uploads: 0, meshes: HashMap::new() }
    }

    pub(crate) fn with_samples(device: &wgpu::Device, queue: &wgpu::Queue, tier: Tier, samples: u32) -> Offscreen {
        Offscreen {
            renderer: ViewportRenderer::with_samples(device, queue, FORMAT, tier, samples),
            uploads: 0,
            meshes: HashMap::new(),
        }
    }

    /// The version of the meshes sent to the renderer, independent of document versions.
    pub fn mesh_version(&self) -> u64 {
        self.uploads
    }

    /// Draws `doc` as a new viewport first shows it, fitted to its bounds from the
    /// default view, and reads the pixels back.
    pub fn capture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        size: [u32; 2],
    ) -> Result<Picture, Box<dyn Error>> {
        let mut camera = Camera::default();
        camera.fit(doc.bounds());
        camera.tick(10.0);
        if self.meshes.len() != doc.meshes.len()
            || doc
                .meshes
                .iter()
                .any(|(body, mesh)| !self.meshes.get(body).is_some_and(|old| old.ptr_eq(&Arc::downgrade(mesh))))
        {
            self.uploads += 1;
            self.meshes = doc.meshes.iter().map(|(body, mesh)| (*body, Arc::downgrade(mesh))).collect();
        }
        let mut input = Look::default().frame(&camera, size);
        input.meshes = (self.uploads, doc.meshes.iter().map(|(b, m)| (*b, m.clone())).collect());
        input.preview = doc.provisional_mesh();
        input.threads = super::threads::marks(doc);
        self.draw(device, queue, &input).wait(device)
    }

    /// Draws a frame of `input` and starts reading its pixels back.
    pub(crate) fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: &FrameInput) -> Pending {
        let [width, height] = input.size_px;
        self.renderer.prepare(device, queue, input);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("headless viewport"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headless pixels"),
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("viewport blit"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.paint(&mut pass);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let done = Arc::new(Mutex::new(None));
        let told = done.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |mapped| {
            *told.lock().unwrap_or_else(|e| e.into_inner()) = Some(mapped);
        });
        Pending { buffer, row, size: input.size_px, done }
    }

    /// Draws `input` without reading it back: what a new renderer only loads with.
    pub(crate) fn load(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: &FrameInput) {
        self.renderer.prepare(device, queue, input);
    }
}

/// A picture drawn and on its way back from the GPU.
pub(crate) struct Pending {
    buffer: wgpu::Buffer,
    row: u32,
    size: [u32; 2],
    done: Arc<Mutex<Option<Result<(), wgpu::BufferAsyncError>>>>,
}

impl Pending {
    /// Waits for the picture. Not for a browser, where nothing arrives while the page waits.
    pub(crate) fn wait(self, device: &wgpu::Device) -> Result<Picture, Box<dyn Error>> {
        device.poll(wgpu::PollType::wait_indefinitely())?;
        self.take(device).unwrap_or_else(|| Err("the picture did not come back".into()))
    }

    /// The picture, once it is back.
    pub(crate) fn take(&self, device: &wgpu::Device) -> Option<Result<Picture, Box<dyn Error>>> {
        let _ = device.poll(wgpu::PollType::Poll);
        let mapped = self.done.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        Some(mapped.map_err(Into::into).and_then(|()| self.read()))
    }

    fn read(&self) -> Result<Picture, Box<dyn Error>> {
        let [width, _] = self.size;
        let mapped = self.buffer.slice(..).get_mapped_range()?;
        // A row at a time: a byte at a time takes longer than drawing the picture.
        let mut pixels = Vec::with_capacity(mapped.len());
        for row in mapped.chunks(self.row as usize) {
            pixels.extend_from_slice(&row[..width as usize * 4]);
        }
        drop(mapped);
        self.buffer.unmap();
        Ok(Picture { size: self.size, pixels })
    }
}
