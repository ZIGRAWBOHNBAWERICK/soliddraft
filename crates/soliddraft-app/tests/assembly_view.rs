//! Assemblies through the real viewport renderer, headless: instanced draws, the
//! `Rg32Uint` id buffer, and a pick that names the occurrence and the face under the
//! cursor, before and after a move and a hide; and, where the GPU culls, parts drawn as
//! boxes or not at all as they get small on screen, and each placement drawn at the
//! level of detail its size on screen needs.

use std::sync::{Arc, Mutex};

use egui_wgpu::wgpu;
use glam::{DVec3, Mat4, Vec3};
use soliddraft_app::viewport::assembly::{AssemblyFrame, Detail};
use soliddraft_app::viewport::look::{Preset, Tier};
use soliddraft_app::viewport::render::{DisplayMode, FrameInput, PickSample, ViewportRenderer};
use soliddraft_assembly::{
    Assembly, AssemblyDocument, AssemblyPackage, DefinitionIndex, DisplayMesh, MeshFace, OccurrencePath, OpenOptions,
    Placement, RefCopy, Scene, SharedMesh,
};
use soliddraft_document::{ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_tessellation::{DeviceBudget, Level};

fn device() -> Option<(wgpu::Device, wgpu::Queue, Tier)> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    let features = adapter.features() & wgpu::Features::INDIRECT_FIRST_INSTANCE;
    let desc = wgpu::DeviceDescriptor { required_features: features, ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&desc)).ok()?;
    let tier = Tier::of(adapter.get_info().backend, &device.limits());
    Some((device, queue, tier))
}

/// Ten bricks in a row along x, 10 mm cubes 20 mm apart.
fn sample() -> AssemblyDocument {
    row(DisplayMesh::cuboid(DVec3::ZERO, DVec3::splat(10.0)))
}

/// Ten copies of `mesh` in that row.
fn row(mesh: DisplayMesh) -> AssemblyDocument {
    let brick = (DocumentId::new(), ContentHash::of_bytes(b"brick"));
    let mut root = Assembly::new("Row");
    let s = root.add_source(DocRef::new(brick.0, DocKind::Part, "brick.dwprt", brick.1.clone()));
    for i in 0..10 {
        root.add_component(s, Placement::translation(DVec3::new(i as f64 * 20.0, 0.0, 0.0)));
    }
    let bytes = root.to_bytes(DocumentId::new(), None, &[RefCopy::part(brick.0, brick.1, &mesh, "test")]).unwrap();
    let mut doc =
        AssemblyDocument::open_package(AssemblyPackage::from_bytes(bytes).unwrap(), None, OpenOptions::default())
            .unwrap();
    doc.finish_loading();
    doc
}

const SIZE: [u32; 2] = [256, 256];

struct View {
    renderer: ViewportRenderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pick: Arc<Mutex<PickSample>>,
    budget: DeviceBudget,
    /// Standard meshes beyond the scene's, coarse and fine meshes, and deviations for
    /// the next frame.
    meshes: Vec<(DefinitionIndex, SharedMesh)>,
    levels: Vec<(DefinitionIndex, Level, SharedMesh)>,
    deviations: Vec<(DefinitionIndex, [f32; 3])>,
    display: DisplayMode,
    /// The first `lines` frame has the standard mesh to send.
    standard_wanted: bool,
    /// Send a frame's meshes again with each frame after it, until the pick comes back.
    resend: bool,
}

impl View {
    fn new(renderer: ViewportRenderer, device: wgpu::Device, queue: wgpu::Queue) -> View {
        let pick = Arc::new(Mutex::new(PickSample::default()));
        let budget = DeviceBudget::from_buffer_limit(device.limits().max_buffer_size);
        View {
            renderer,
            device,
            queue,
            pick,
            budget,
            meshes: Vec::new(),
            levels: Vec::new(),
            deviations: Vec::new(),
            display: DisplayMode::Shaded,
            standard_wanted: true,
            resend: false,
        }
    }

    /// Renders until a pick window that this frame's scene produced has come back.
    fn frame(&mut self, scene: &Arc<Mutex<Scene>>, doc: &AssemblyDocument, new_meshes: bool) -> [u32; 2] {
        self.frame_from(scene, doc, new_meshes, 200.0, Detail::default())
    }

    /// The pixels a frame drawn in `display` has darker than the shaded frame of the same
    /// scene: its lines.
    fn lines(&mut self, scene: &Arc<Mutex<Scene>>, doc: &AssemblyDocument, display: DisplayMode) -> Vec<[u32; 2]> {
        let mut picture = |display| {
            self.display = display;
            let send = std::mem::take(&mut self.standard_wanted);
            self.frame(scene, doc, send);
            painted(&mut self.renderer, &self.device, &self.queue)
        };
        let (shaded, drawn) = (picture(DisplayMode::Shaded), picture(display));
        (0..SIZE[0] * SIZE[1])
            .filter(|&i| {
                let green = 4 * i as usize + 1;
                i32::from(drawn[green]) < i32::from(shaded[green]) - 20
            })
            .map(|i| [i % SIZE[0], i / SIZE[0]])
            .collect()
    }

    /// Renders looking straight down at the point (55, 5) from `height` above it.
    fn frame_from(
        &mut self,
        scene: &Arc<Mutex<Scene>>,
        doc: &AssemblyDocument,
        new_meshes: bool,
        height: f32,
        detail: Detail,
    ) -> [u32; 2] {
        let eye = Vec3::new(55.0, 5.0, height);
        let view = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(55.0, 5.0, 0.0), Vec3::Y);
        // Reversed depth, like the viewport's camera.
        let proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(0.5, 1.0, 1.0);
        let view_proj: Mat4 = proj * view;
        let mut meshes = std::mem::take(&mut self.meshes);
        if new_meshes {
            for d in scene.lock().unwrap().take_new_meshes(usize::MAX) {
                meshes.push((d, doc.store().get(d).mesh.clone().unwrap()));
            }
        }
        let generation = scene.lock().unwrap().generation();
        let mut input = FrameInput {
            view,
            proj,
            eye,
            basis: [Vec3::X, Vec3::Y, Vec3::Z],
            orthographic: false,
            distance: height,
            size_px: SIZE,
            pixels_per_point: 1.0,
            display: self.display,
            preset: Preset::default(),
            controls: Default::default(),
            backdrop: soliddraft_app::theme::viewport_backdrop().into(),
            backdrop_picture: None,
            floor: true,
            hover_id: 0,
            selected_id: 0,
            selected_feature: 0,
            selected_body: None,
            cursor_px: Some([SIZE[0] / 2, SIZE[1] / 2]),
            meshes: (0, Vec::new()),
            ghost: None,
            context: Vec::new(),
            preview: None,
            threads: None,
            preview_pickable: false,
            pick_revision: None,
            pick_out: self.pick.clone(),
            grid: None,
            planes: None,
            assembly: Some(AssemblyFrame {
                scene: scene.clone(),
                generation,
                meshes,
                view_proj: view_proj.as_dmat4(),
                eye: eye.as_dvec3(),
                detail,
                levels: std::mem::take(&mut self.levels),
                deviations: std::mem::take(&mut self.deviations),
                budget: self.budget,
                display: self.display,
            }),
        };
        // The pick window comes back a frame late: wait for one drawn from here.
        let serial = self.pick.lock().unwrap().serial + 1;
        for _ in 0..8 {
            self.renderer.prepare(&self.device, &self.queue, &input);
            self.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            if let Some(a) = &mut input.assembly
                && !self.resend
            {
                a.meshes.clear();
                a.levels.clear();
            }
            let p = self.pick.lock().unwrap();
            if p.serial > serial {
                return p.texel(SIZE[0] / 2, SIZE[1] / 2).unwrap();
            }
        }
        panic!("no pick came back");
    }
}

#[test]
fn picks_name_the_occurrence_and_face_under_the_cursor() {
    let Some((device, queue, tier)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    let mut v = View::new(renderer, device, queue);
    let mut doc = sample();
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));

    // The camera looks down at x = 55, the gap between the bricks at 40 and 60.
    let texel = v.frame(&scene, &doc, true);
    assert_eq!(texel, [0, 0], "the gap between bricks is empty");
    let stats = v.renderer.assembly_stats();
    assert_eq!((stats.draws, stats.instances, stats.triangles), (1, 10, 120));

    // The fourth brick (components are 2 to 11) moves under the cursor.
    let fourth: OccurrencePath = "5".parse().unwrap();
    doc.move_to(&[(fourth.clone(), Placement::translation(DVec3::new(50.0, 0.0, 0.0)))]).unwrap();
    scene.lock().unwrap().update(&mut doc);
    let texel = v.frame(&scene, &doc, false);
    let picked = scene.lock().unwrap().decode(texel).expect("a brick under the cursor");
    let sel = doc.selection(&picked);
    assert_eq!(sel.path, fourth);
    assert_eq!(sel.face.as_deref(), Some("+z"), "looking down, the top face");
    assert!(v.renderer.assembly_stats().uploaded < 1024, "a move uploads only the moved instance");

    doc.set_hidden(std::slice::from_ref(&fourth), true).unwrap();
    scene.lock().unwrap().update(&mut doc);
    assert_eq!(v.frame(&scene, &doc, false), [0, 0], "a hidden brick is not drawn or picked");
}

/// The last frame's colour picture, RGBA.
fn painted(renderer: &mut ViewportRenderer, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u8> {
    let extent = wgpu::Extent3d { width: SIZE[0], height: SIZE[1], depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let row = SIZE[0] * 4;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * SIZE[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.paint(&mut pass);
    }
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(SIZE[1]) },
        },
        extent,
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buffer.slice(..).get_mapped_range().unwrap().to_vec()
}

#[test]
fn part_edges_show_in_the_line_display_modes_and_follow_their_instances() {
    let Some((device, queue, tier)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    let mut v = View::new(renderer, device, queue);
    // The brick with the outline of its top face.
    let mut mesh = DisplayMesh::cuboid(DVec3::ZERO, DVec3::splat(10.0));
    let top = [[0.0, 0.0, 10.0], [10.0, 0.0, 10.0], [10.0, 10.0, 10.0], [0.0, 10.0, 10.0], [0.0, 0.0, 10.0]];
    mesh.edges.push(top.to_vec());
    let mut doc = row(mesh);
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));

    assert!(v.lines(&scene, &doc, DisplayMode::Shaded).is_empty());
    let with_faces = v.lines(&scene, &doc, DisplayMode::ShadedWithEdges);
    let alone = v.lines(&scene, &doc, DisplayMode::Wireframe);
    assert!(with_faces.len() > 100 && alone.len() > 100, "{} and {}", with_faces.len(), alone.len());

    // The camera looks down at x = 55, so a brick moved there puts lines around the middle
    // of the picture, and hiding it takes them away.
    let fourth: OccurrencePath = "5".parse().unwrap();
    let middle = |lines: &[[u32; 2]]| lines.iter().filter(|p| p[0].abs_diff(SIZE[0] / 2) < 4).count();
    assert_eq!(middle(&with_faces), 0, "the gap between bricks has no lines");
    doc.move_to(&[(fourth.clone(), Placement::translation(DVec3::new(50.0, 0.0, 0.0)))]).unwrap();
    scene.lock().unwrap().update(&mut doc);
    assert!(middle(&v.lines(&scene, &doc, DisplayMode::ShadedWithEdges)) > 0, "the lines moved with the brick");
    doc.set_hidden(std::slice::from_ref(&fourth), true).unwrap();
    scene.lock().unwrap().update(&mut doc);
    assert_eq!(middle(&v.lines(&scene, &doc, DisplayMode::ShadedWithEdges)), 0, "hidden, its lines go");
}

#[test]
fn small_parts_are_drawn_as_boxes_or_not_at_all() {
    let Some((device, queue, tier)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    let culls = renderer.assembly_culls();
    let mut v = View::new(renderer, device, queue);
    let mut doc = sample();
    let fourth: OccurrencePath = "5".parse().unwrap();
    doc.move_to(&[(fourth.clone(), Placement::translation(DVec3::new(50.0, 0.0, 0.0)))]).unwrap();
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));
    let row = doc.table().find(&fourth).unwrap();
    let near = v.frame_from(&scene, &doc, true, 200.0, Detail::default());
    assert_eq!(scene.lock().unwrap().decode(near).map(|p| (p.occurrence, p.face.is_some())), Some((row, true)));
    if !culls {
        eprintln!("this adapter does not cull on the GPU; the rest needs it");
        return;
    }
    // From 1.5 m the 10 mm brick is about 3 px across: drawn as its box, which picks the
    // occurrence and no face.
    let boxed = v.frame_from(&scene, &doc, false, 1500.0, Detail::default());
    assert_eq!(scene.lock().unwrap().decode(boxed).map(|p| (p.occurrence, p.face)), Some((row, None)));
    // With every detail asked for, the same view draws the mesh.
    let full = Detail { drop_px: 0.0, box_px: 0.0 };
    let meshed = v.frame_from(&scene, &doc, false, 1500.0, full);
    assert_eq!(scene.lock().unwrap().decode(meshed).map(|p| (p.occurrence, p.face.is_some())), Some((row, true)));
    // From 20 m it is under half a pixel: not drawn at all.
    assert_eq!(v.frame_from(&scene, &doc, false, 20_000.0, Detail::default()), [0, 0]);
}

/// The brick with its top face named `top` (and the face that had that name named
/// "+z"). Every level's faces are numbered by name like the standard mesh's, so a pick
/// of the top tells which level was drawn.
fn marked(top: &str) -> SharedMesh {
    let mut m = DisplayMesh::cuboid(DVec3::ZERO, DVec3::splat(10.0));
    for f in &mut m.faces {
        if f.name == "+z" {
            f.name = top.into();
        } else if f.name == top {
            f.name = "+z".into();
        }
    }
    Arc::new(m)
}

#[test]
fn each_placement_draws_the_level_its_size_on_screen_needs() {
    let Some((device, queue, tier)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    if !renderer.assembly_culls() {
        eprintln!("this adapter does not cull on the GPU; levels need it");
        return;
    }
    let mut v = View::new(renderer, device, queue);
    let mut doc = sample();
    let fourth: OccurrencePath = "5".parse().unwrap();
    doc.move_to(&[(fourth.clone(), Placement::translation(DVec3::new(50.0, 0.0, 0.0)))]).unwrap();
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));
    let def = doc.table().definition(doc.table().find(&fourth).unwrap());
    let top = |v: &mut View, height: f32, new: bool| {
        let texel = v.frame_from(&scene, &doc, new, height, Detail { drop_px: 0.0, box_px: 0.0 });
        let picked = scene.lock().unwrap().decode(texel).expect("the brick under the cursor");
        doc.selection(&picked).face.expect("a face")
    };
    // Levels a factor of four apart. From 400 mm a millimetre is about 1.3 px, so the
    // coarse level's 0.4 mm is within a pixel; from 40 mm it is about 19 px, so only the
    // fine level's 0.025 mm is.
    v.deviations = vec![(def, [0.4, 0.1, 0.025])];

    // Only the standard level is uploaded: it is drawn, and the coarse one is wanted.
    assert_eq!(top(&mut v, 400.0, true), "+z");
    let mut wanted = Vec::new();
    for _ in 0..40 {
        top(&mut v, 400.0, false);
        wanted.extend(v.renderer.take_assembly_wanted());
        if !wanted.is_empty() {
            break;
        }
    }
    assert_eq!(wanted, vec![(def, Level::Coarse)]);

    v.levels = vec![(def, Level::Coarse, marked("-x")), (def, Level::Fine, marked("-y"))];
    assert_eq!(top(&mut v, 400.0, false), "-x", "far: coarse");
    assert_eq!(top(&mut v, 40.0, false), "-y", "close: fine, at once");
    // Back out, it stays fine for a while, then steps down one level: the standard
    // level's error is above the threshold for stepping down again.
    assert_eq!(top(&mut v, 400.0, false), "-y");
    let mut seen = Vec::new();
    for _ in 0..200 {
        let face = top(&mut v, 400.0, false);
        if seen.last() != Some(&face) {
            seen.push(face.clone());
        }
        if face == "+z" {
            break;
        }
    }
    assert_eq!(seen, ["-y", "+z"]);

    let budget = v.budget;
    v.budget = DeviceBudget { triangles: 11, bytes: budget.bytes };
    assert_eq!(top(&mut v, 40.0, false), "-x", "the budget caps even a close view at coarse");
    v.budget = budget;
    assert_eq!(top(&mut v, 40.0, false), "-y", "budget headroom lets the same meshes draw fine again");
}

/// Parts A and B, distinct bricks, with A at x = 0 and B under the cursor at x = 50; and
/// a display copy of a third brick C that nothing places yet, for an insert to find.
fn two_parts() -> (AssemblyDocument, soliddraft_assembly::ComponentId, DocRef) {
    let a = (DocumentId::new(), ContentHash::of_bytes(b"a"));
    let b = (DocumentId::new(), ContentHash::of_bytes(b"b"));
    let c = (DocumentId::new(), ContentHash::of_bytes(b"c"));
    let mut root = Assembly::new("Pair");
    let sa = root.add_source(DocRef::new(a.0, DocKind::Part, "a.dwprt", a.1.clone()));
    let sb = root.add_source(DocRef::new(b.0, DocKind::Part, "b.dwprt", b.1.clone()));
    let first = root.add_component(sa, Placement::IDENTITY);
    root.add_component(sb, Placement::translation(DVec3::new(50.0, 0.0, 0.0)));
    let mesh = DisplayMesh::cuboid(DVec3::ZERO, DVec3::splat(10.0));
    let copies = [
        RefCopy::part(a.0, a.1, &mesh, "test"),
        RefCopy::part(b.0, b.1, &mesh, "test"),
        RefCopy::part(c.0, c.1.clone(), &mesh, "test"),
    ];
    let bytes = root.to_bytes(DocumentId::new(), None, &copies).unwrap();
    let mut doc =
        AssemblyDocument::open_package(AssemblyPackage::from_bytes(bytes).unwrap(), None, OpenOptions::default())
            .unwrap();
    doc.finish_loading();
    (doc, first, DocRef::new(c.0, DocKind::Part, "c.dwprt", c.1))
}

/// Deleting A and inserting C rereads the structure, which numbers the definitions
/// again: B takes A's index and C takes B's. The renderer's coarse levels follow their
/// definitions to the new numbers: B keeps its own, C has none and asks for one, and
/// neither draws a level of another part.
#[test]
fn levels_follow_their_parts_when_definitions_are_renumbered() {
    let Some((device, queue, tier)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    if !renderer.assembly_culls() {
        eprintln!("this adapter does not cull on the GPU; levels need it");
        return;
    }
    let mut v = View::new(renderer, device, queue);
    let (mut doc, first, c_ref) = two_parts();
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));
    let def_of =
        |doc: &AssemblyDocument, path: &OccurrencePath| doc.table().definition(doc.table().find(path).unwrap());
    let a_path: OccurrencePath = format!("{first}").parse().unwrap();
    let b_path: OccurrencePath = format!("{}", first.0 + 1).parse().unwrap();
    let (a, b) = (def_of(&doc, &a_path), def_of(&doc, &b_path));
    let all = Detail { drop_px: 0.0, box_px: 0.0 };
    let top = |v: &mut View, doc: &AssemblyDocument, new: bool| {
        let texel = v.frame_from(&scene, doc, new, 400.0, all);
        let picked = scene.lock().unwrap().decode(texel).expect("a brick under the cursor");
        doc.selection(&picked).face.expect("a face")
    };
    // From 400 mm the coarse level is fine enough (see the test above).
    v.deviations = vec![(a, [0.4, 0.1, 0.025]), (b, [0.4, 0.1, 0.025])];
    assert_eq!(top(&mut v, &doc, true), "+z");
    v.levels = vec![(a, Level::Coarse, marked("-x")), (b, Level::Coarse, marked("-y"))];
    assert_eq!(top(&mut v, &doc, false), "-y", "B's coarse level");

    doc.delete(&[first]).unwrap();
    let c = doc.insert(c_ref, Placement::translation(DVec3::new(200.0, 0.0, 0.0))).unwrap();
    doc.finish_loading();
    scene.lock().unwrap().update(&mut doc);
    let c_path: OccurrencePath = format!("{c}").parse().unwrap();
    let (b2, c2) = (def_of(&doc, &b_path), def_of(&doc, &c_path));
    assert_eq!((b2, c2), (a, b), "B took A's index and C took B's");
    v.deviations = vec![(b2, [0.4, 0.1, 0.025]), (c2, [0.4, 0.1, 0.025])];
    assert_eq!(top(&mut v, &doc, true), "-y", "B draws its own coarse level, not A's");

    // A new standard mesh for B's index numbers faces afresh: the coarse level made
    // with the old one is dropped, B draws the new mesh and asks for a coarse level.
    v.meshes = vec![(b2, Arc::new(DisplayMesh::cuboid(DVec3::ZERO, DVec3::splat(10.0))))];
    v.deviations = vec![(b2, [0.4, 0.1, 0.025])];
    v.renderer.take_assembly_wanted();
    let mut wanted = Vec::new();
    for _ in 0..40 {
        assert_eq!(top(&mut v, &doc, false), "+z", "B's old coarse level is gone");
        wanted.extend(v.renderer.take_assembly_wanted());
        if wanted.contains(&(b2, Level::Coarse)) {
            break;
        }
    }
    assert!(wanted.contains(&(b2, Level::Coarse)), "B asks for a coarse level again: {wanted:?}");
    v.levels = vec![(b2, Level::Coarse, marked("-y"))];
    assert_eq!(top(&mut v, &doc, false), "-y", "B's new coarse level");

    // C under the cursor: it has no coarse level of its own yet, so it draws its
    // standard mesh and asks for one.
    doc.move_to(&[
        (b_path.clone(), Placement::translation(DVec3::new(300.0, 0.0, 0.0))),
        (c_path.clone(), Placement::translation(DVec3::new(50.0, 0.0, 0.0))),
    ])
    .unwrap();
    scene.lock().unwrap().update(&mut doc);
    v.renderer.take_assembly_wanted();
    let mut wanted = Vec::new();
    for _ in 0..40 {
        assert_eq!(top(&mut v, &doc, false), "+z", "C draws its standard mesh, not B's coarse level");
        wanted.extend(v.renderer.take_assembly_wanted());
        if wanted.contains(&(c2, Level::Coarse)) {
            break;
        }
    }
    assert!(wanted.contains(&(c2, Level::Coarse)), "C asks for its coarse level: {wanted:?}");
    assert!(!wanted.contains(&(b2, Level::Coarse)), "B has its own: {wanted:?}");
}

/// A picture drawn without a window loads its first frame and then draws it, so the meshes
/// come again before they are up. Each goes up once.
#[test]
fn a_mesh_sent_again_before_it_is_up_goes_up_once() {
    let held = |resend: bool| {
        let (device, queue, tier) = device()?;
        let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
        let mut v = View::new(renderer, device, queue);
        v.resend = resend;
        let mut doc = sample();
        let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));
        v.frame(&scene, &doc, true);
        let stats = v.renderer.assembly_stats();
        assert!(!stats.left_out);
        Some(stats.mesh_bytes)
    };
    let Some(once) = held(false) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert!(once > 0);
    assert_eq!(held(true), Some(once));
}

/// Meshes past what one buffer of the device holds are not drawn, and the renderer says so:
/// an export refuses to write a picture that shows part of an assembly.
#[test]
fn meshes_the_device_cannot_hold_are_said_to_be_left_out() {
    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let limits = wgpu::Limits { max_buffer_size: 4 << 20, ..wgpu::Limits::default() };
    let desc = wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&desc)).unwrap();
    let tier = Tier::of(adapter.get_info().backend, &device.limits());
    let renderer = ViewportRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb, tier);
    let mut v = View::new(renderer, device, queue);
    // A flat sheet of 400 by 400 squares: its corners alone are more than 4 MB.
    let across = 401u32;
    let positions: Vec<[f32; 3]> =
        (0..across * across).map(|i| [(i % across) as f32 / 40.0, (i / across) as f32 / 40.0, 0.0]).collect();
    let indices: Vec<u32> = (0..400 * 400)
        .flat_map(|q| {
            let a = q / 400 * across + q % 400;
            [a, a + 1, a + across + 1, a, a + across + 1, a + across]
        })
        .collect();
    let sheet = DisplayMesh {
        normals: vec![[0.0, 0.0, 1.0]; positions.len()],
        faces: vec![MeshFace { first: 0, count: indices.len() as u32 / 3, name: "+z".into(), style: None }],
        positions,
        indices,
        edges: Vec::new(),
    };
    let mut doc = row(sheet);
    let scene = Arc::new(Mutex::new(Scene::new(&mut doc)));
    v.frame(&scene, &doc, true);
    assert!(v.renderer.assembly_stats().left_out);
}
