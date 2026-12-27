//! The edges and apparent contours of assembly parts: each part's lines uploaded once and
//! placed by its instances, through the shader that draws a part's own.

use egui_wgpu::wgpu;
use glam::{DMat4, DVec3};
use soliddraft_assembly::{DisplayMesh, Draw, Instance};

use super::render::DisplayMode;

/// One end pair of a part's edge segment, four of them to the segment.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Segment {
    a: [f32; 3],
    b: [f32; 3],
}

/// A curved triangle whose apparent contour may show, four of them to the triangle.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Curved {
    a: [f32; 3],
    na: [i8; 4],
    b: [f32; 3],
    nb: [i8; 4],
    c: [f32; 3],
    nc: [i8; 4],
}

/// Mirrors `Placed` in assembly_lines.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Placed {
    view: [[f32; 4]; 4],
    eye: [f32; 4],
}

/// One definition's lines on the GPU: what has been asked for so far.
#[derive(Clone, Default)]
pub(super) struct PartLines {
    /// The edge segments and how many, once built; no buffer when there are none.
    edges: Option<Option<(wgpu::Buffer, u32)>>,
    /// The curved triangles and how many, the same way.
    curved: Option<Option<(wgpu::Buffer, u32)>>,
}

impl PartLines {
    fn bytes(&self) -> u64 {
        [&self.edges, &self.curved].into_iter().flatten().flatten().map(|(b, _)| b.size()).sum()
    }
}

/// The pipelines and shared buffers of assembly lines.
pub(super) struct Lines {
    edge: wgpu::RenderPipeline,
    /// The edges behind the faces.
    behind: wgpu::RenderPipeline,
    contour: wgpu::RenderPipeline,
    placed: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// Indices of the two triangles of each quad, long enough for the most quads a part
    /// has so far.
    quads: Option<(wgpu::Buffer, u32)>,
    /// What this frame draws.
    pub(super) draws: Vec<Draw>,
    /// Whether this frame draws apparent contours too.
    contours: bool,
    /// Whether this frame draws the edges behind the faces too.
    hidden: bool,
    /// Some part's lines would not fit a buffer of the device and are not drawn.
    pub(super) left_out: bool,
}

impl Lines {
    /// Pipelines for the viewport's colour target, from the scene's shader and globals.
    pub(super) fn new(
        device: &wgpu::Device,
        scene: &wgpu::ShaderModule,
        globals: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        samples: u32,
    ) -> Lines {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("assembly lines"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("assembly lines"),
            bind_group_layouts: &[Some(globals), Some(&layout)],
            immediate_size: 0,
        });
        let instance = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Uint32x4],
        };
        let segment = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Segment>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
        };
        let curved = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Curved>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Snorm8x4, 2 => Float32x3, 3 => Snorm8x4, 4 => Float32x3, 5 => Snorm8x4,
            ],
        };
        let pipeline = |label, entry, fragment, vertices: wgpu::VertexBufferLayout<'_>| {
            let behind = fragment == "fs_edge_behind";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: scene,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(vertices), Some(instance.clone())],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(!behind),
                    // Depth is reversed, as in the rest of the viewport: near is 1.
                    depth_compare: Some(if behind {
                        wgpu::CompareFunction::Less
                    } else {
                        wgpu::CompareFunction::GreaterEqual
                    }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: scene,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let edge = pipeline("assembly edges", "vs_placed_edge", "fs_placed_edge", segment.clone());
        let behind = pipeline("assembly edges behind the faces", "vs_placed_edge", "fs_edge_behind", segment);
        let contour = pipeline("assembly contours", "vs_placed_silhouette", "fs_placed_edge", curved);
        let placed = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("assembly lines"),
            size: std::mem::size_of::<Placed>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("assembly lines"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 1, resource: placed.as_entire_binding() }],
        });
        Lines {
            edge,
            behind,
            contour,
            placed,
            group,
            quads: None,
            draws: Vec::new(),
            contours: false,
            hidden: false,
            left_out: false,
        }
    }

    /// Sets the camera: `view` from the root's frame, `origin` the scene's.
    pub(super) fn set_camera(&self, queue: &wgpu::Queue, view: DMat4, eye: DVec3, origin: DVec3) {
        let view = (view * DMat4::from_translation(origin)).as_mat4().to_cols_array_2d();
        let eye = (eye - origin).as_vec3();
        queue.write_buffer(&self.placed, 0, bytemuck::bytes_of(&Placed { view, eye: [eye.x, eye.y, eye.z, 0.0] }));
    }

    /// Builds what `draws` need that is not built yet. Returns the bytes uploaded.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        parts: &mut [PartLines],
        meshes: &[Option<soliddraft_assembly::SharedMesh>],
        draws: Vec<Draw>,
        display: DisplayMode,
    ) -> u64 {
        let contours = matches!(display, DisplayMode::ShadedWithEdges | DisplayMode::HiddenEdges);
        let mut uploaded = 0;
        let mut quads = 0;
        for draw in &draws {
            let i = draw.definition.0 as usize;
            let mesh = meshes[i].as_ref().expect("the loaded standard mesh");
            let part = &mut parts[i];
            if part.edges.is_none() {
                let lines = segments(mesh);
                self.left_out |= too_large(device, &lines);
                part.edges = Some(upload(
                    device,
                    "assembly definition edges",
                    wgpu::BufferUsages::VERTEX,
                    &lines,
                    &mut uploaded,
                ));
            }
            if contours && part.curved.is_none() {
                let lines = curved(mesh);
                self.left_out |= too_large(device, &lines);
                part.curved = Some(upload(
                    device,
                    "assembly definition contours",
                    wgpu::BufferUsages::VERTEX,
                    &lines,
                    &mut uploaded,
                ));
            }
            for (_, count) in [&part.edges, &part.curved].into_iter().flatten().flatten() {
                quads = quads.max(*count);
            }
        }
        if self.quads.as_ref().is_none_or(|(_, held)| *held < quads) && quads > 0 {
            let held = quads.next_power_of_two();
            let indices: Vec<u32> = (0..held).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|k| 4 * q + k)).collect();
            self.quads = upload(device, "assembly line quads", wgpu::BufferUsages::INDEX, &indices, &mut uploaded)
                .map(|(b, _)| (b, held));
        }
        self.draws = draws;
        self.contours = contours;
        self.hidden = display == DisplayMode::HiddenEdges;
        uploaded
    }

    /// The bytes the lines of `parts` hold on the GPU.
    pub(super) fn bytes(&self, parts: &[PartLines]) -> u64 {
        parts.iter().map(PartLines::bytes).sum::<u64>() + self.quads.as_ref().map_or(0, |(b, _)| b.size())
    }

    /// Draws the lines over the faces. Binds its own group 1 and `globals` as group 0.
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        globals: &wgpu::BindGroup,
        parts: &[PartLines],
        instances: &wgpu::Buffer,
    ) {
        let Some((quads, _)) = &self.quads else { return };
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.group, &[]);
        pass.set_index_buffer(quads.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_vertex_buffer(1, instances.slice(..));
        let behind = self.hidden.then_some((&self.behind, false));
        let contours = self.contours.then_some((&self.contour, true));
        for (pipeline, contours) in behind.into_iter().chain([(&self.edge, false)]).chain(contours) {
            pass.set_pipeline(pipeline);
            for draw in &self.draws {
                let part = &parts[draw.definition.0 as usize];
                let held = if contours { &part.curved } else { &part.edges };
                if let Some(Some((buffer, count))) = held {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    let instances = draw.first_instance..draw.first_instance + draw.count;
                    pass.draw_indexed(0..*count * 6, 0, instances);
                }
            }
        }
    }
}

/// Whether `items` are more than one buffer of the device holds.
fn too_large<T: bytemuck::Pod>(device: &wgpu::Device, items: &[T]) -> bool {
    std::mem::size_of_val(items) as u64 > device.limits().max_buffer_size
}

/// A buffer of `items`, four vertices to a quad or six indices, and how many quads.
/// Give it one usage: WebGL cannot bind an index buffer as vertex data.
fn upload<T: bytemuck::Pod>(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
    items: &[T],
    uploaded: &mut u64,
) -> Option<(wgpu::Buffer, u32)> {
    use wgpu::util::DeviceExt;
    let data: &[u8] = bytemuck::cast_slice(items);
    if data.is_empty() || too_large(device, items) {
        return None;
    }
    *uploaded += data.len() as u64;
    let buffer =
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: data, usage });
    Some((buffer, (items.len() / 4) as u32))
}

fn segments(mesh: &DisplayMesh) -> Vec<Segment> {
    mesh.edges
        .iter()
        .flat_map(|line| line.windows(2))
        .flat_map(|pair| [Segment { a: pair[0], b: pair[1] }; 4])
        .collect()
}

/// The triangles whose corner normals differ, as a part's contours take them.
fn curved(mesh: &DisplayMesh) -> Vec<Curved> {
    let pack = |n: [f32; 3]| {
        let [x, y, z] = n.map(|c| (c.clamp(-1.0, 1.0) * 127.0).round() as i8);
        [x, y, z, 0]
    };
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|triangle| {
            let [a, b, c] = triangle.map(|i| i as usize);
            let (na, nb, nc) = (mesh.normals[a], mesh.normals[b], mesh.normals[c]);
            (na != nb || nb != nc).then(|| Curved {
                a: mesh.positions[a],
                na: pack(na),
                b: mesh.positions[b],
                nb: pack(nb),
                c: mesh.positions[c],
                nc: pack(nc),
            })
        })
        .flat_map(|t| [t; 4])
        .collect()
}
