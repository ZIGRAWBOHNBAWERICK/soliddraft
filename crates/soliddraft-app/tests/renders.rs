//! Quick renders: what File > Export picture or video and `export_render` write. A crank
//! press's slider is where its mates put it in the pictures, to a pixel; a turntable and a
//! clip hold their 180 and 210 pictures; a see-through part shows what is behind it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui_wgpu::wgpu;
use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::renders;
use soliddraft_app::state::AppState;
use soliddraft_app::viewport::look::Tier;
use soliddraft_app::viewport::render::DisplayMode;
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CameraKey, ComponentId, EndpointSelector, FaceSelector, KernelSource, OccurrencePath,
    OpenOptions, Placement, TimelineEdit,
};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, SurfaceKind};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::{Appearance, AppearanceId, Srgb};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    AppearanceTarget, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind,
    ProfileSource, SketchFeature, SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

/// A 5 thick bar along X with a Ø8 hole at each of `holes`, `margin` past the outer ones,
/// `height` above its origin.
fn bar(path: &Path, holes: &[f64], margin: f64, height: f64) {
    let mut doc = Document::new("Bar", kernel());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let (first, last) = (holes[0], holes[holes.len() - 1]);
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new((first + last) / 2.0, 0.0), last - first + 2.0 * margin, 16.0).unwrap();
    for x in holes {
        sketch.circle_at(P2::new(*x, 0.0), 4.0).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: height };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 5.0 },
        reverse: false,
        options: Default::default(),
    }));
    doc.save(path).unwrap();
}

struct Press {
    dir: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

impl Press {
    fn plane(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Plane(plane.into()) }
    }

    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(self.dir.join(format!("p{i}.dwprt")), kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let holes = faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder);
        let hole = holes.min_by(|a, b| (a.centroid.x - x).abs().total_cmp(&(b.centroid.x - x).abs())).unwrap();
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    fn pin(&mut self, name: &str, (a, x): (usize, f64), (b, y): (usize, f64)) {
        let axes = [self.hole(a, x), self.hole(b, y)];
        let planes = [self.plane(a, "Top plane"), self.plane(b, "Top plane")];
        let (same, axes, planes) = (Alignment::Aligned, axes.each_ref(), planes.each_ref());
        self.doc.mate_hinge(name, axes, planes, same, same, false).unwrap();
    }
}

/// The crank press of phase 8: a crank of 30 turning from 180 degrees at 90 degrees a
/// second, a rod of 90 and a red slider whose front edge is 16 ahead of its pin, so after
/// one second it is at x = 30 cos 270 + sqrt(90² - 30² sin² 270) + 16 = 100.853. The camera
/// looks straight down on x = 40 for the 7 seconds of the timeline.
fn press(dir: &Path) -> PathBuf {
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    };
    let file = dir.join("press.dwasm");
    let mut doc = AssemblyDocument::new_with("Press", options);
    doc.save(Some(&file)).unwrap();
    let turned =
        |x: f64, degrees: f64| Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, 0.0, 0.0));
    let bars: [(&[f64], f64, Placement); 4] = [
        (&[-80.0, 0.0], 10.0, Placement::IDENTITY),
        (&[0.0, 30.0], 10.0, turned(0.0, 180.0)),
        (&[0.0, 90.0], 10.0, turned(-30.0, 0.0)),
        (&[0.0], 16.0, turned(60.0, 0.0)),
    ];
    let mut ids = Vec::new();
    for (i, (holes, margin, at)) in bars.iter().enumerate() {
        let part = dir.join(format!("p{i}.dwprt"));
        // Each bar in a layer of its own, so none shares a face with another.
        bar(&part, holes, *margin, 5.0 * i as f64);
        let identity = identify_file(&part).unwrap();
        let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
        reference.set_path(&file, &part);
        ids.push(doc.insert(reference, *at).unwrap());
    }
    doc.finish_loading();
    doc.mate_origin("O", ids[0], true, false).unwrap();
    let mut press = Press { dir: dir.to_owned(), doc, ids };
    press.pin("Crank", (0, 0.0), (1, 0.0));
    press.pin("Big end", (1, 30.0), (2, 0.0));
    press.pin("Small end", (2, 90.0), (3, 0.0));
    let rail = [press.plane(0, "Front plane"), press.plane(3, "Front plane")];
    press.doc.mate_coincident("Rail", &rail[0], &rail[1], Alignment::Aligned, false).unwrap();
    let ends = [press.plane(0, "Right plane"), press.plane(1, "Right plane"), press.plane(0, "Top plane")];
    press.doc.mate_angle("Drive", &ends[0], &ends[1], &ends[2], 180.0, false).unwrap();
    press.doc.set_motion_keys("Drive", &[(0.0, 180.0), (4.0, 540.0)]).unwrap();
    let down = |time| CameraKey { time, target: [40.0, 0.0, 0.0], distance: distance(), yaw: -90.0, pitch: 90.0 };
    let camera = Some(vec![down(0.0), down(7.0)]);
    press.doc.edit_timeline(&TimelineEdit { camera, ..TimelineEdit::default() }).unwrap();
    let red = Appearance {
        id: AppearanceId("red".into()),
        name: "Red".into(),
        base_color: Srgb::new(210, 20, 20),
        metallic: 0.0,
        roughness: 0.6,
        opacity: 1.0,
        emissive: Srgb::new(0, 0, 0),
    };
    let slider = press.ids[3].into();
    press.doc.set_colour(&[slider], Some(red)).unwrap();
    press.doc.save(None).unwrap();
    file
}

/// How far a camera of the window's 38 degrees stands for 5 pixels a millimetre in a
/// picture 1080 high: 216 mm from top to bottom.
fn distance() -> f64 {
    108.0 / (38.0_f64 / 2.0).to_radians().tan()
}

fn call(state: &mut AppState, name: &str, arguments: Value) -> Result<Value, String> {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn picture(path: &Path) -> image::RgbaImage {
    image::open(path).unwrap().into_rgba8()
}

/// The pictures of a zip, in order.
fn pictures(path: &Path) -> Vec<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut file = zip.by_index(i).unwrap();
            assert_eq!(file.name().unwrap(), format!("picture-{:05}.png", i + 1));
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            bytes
        })
        .collect()
}

/// Where the pictures of a run are kept for review.
fn kept(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/renders");
    std::fs::create_dir_all(&folder).unwrap();
    folder.join(name)
}

/// With `SOLIDDRAFT_RENDER_VIDEO` set, whether to make videos too: the runs that keep them
/// for review ask, and on Linux let Cisco's encoder be downloaded into their data folder.
fn videos() -> bool {
    let asked = std::env::var_os("SOLIDDRAFT_RENDER_VIDEO").is_some();
    #[cfg(target_os = "linux")]
    if asked {
        soliddraft_video::cisco::Store::default().install().unwrap();
    }
    asked
}

/// Where the red slider's front edge is, in pixels from the left: the right side of the
/// last column with red in it.
fn front(picture: &image::RgbaImage) -> f64 {
    let red = |p: &image::Rgba<u8>| i32::from(p[0]) > i32::from(p[1]) + 40 && i32::from(p[0]) > i32::from(p[2]) + 40;
    let last = picture.enumerate_pixels().filter(|(.., p)| red(p)).map(|(x, ..)| x).max();
    f64::from(last.expect("the red slider is in the picture")) + 1.0
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-renders-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_press_is_pictured_where_its_mates_put_it() {
    let dir = scratch("press");
    let file = press(&dir);
    // Kept too, to be opened in a browser.
    std::fs::create_dir_all(kept("press")).unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), kept("press").join(entry.file_name())).unwrap();
    }
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    call(&mut state, "open", json!({ "path": file })).unwrap();
    let session = state.assembly.session.as_mut().unwrap();
    session.viewport.camera.orthographic = true;
    session.viewport.display = DisplayMode::Shaded;

    // The slider after one second: its front at 100.853, so 304.3 pixels right of the middle.
    let right = 960.0 + (30.0 * 270.0_f64.to_radians().cos() + (90.0_f64 * 90.0 - 900.0).sqrt() + 16.0 - 40.0) * 5.0;
    let one = dir.join("one.png");
    call(&mut state, "export_render", json!({ "path": one, "time": 1.0 })).unwrap();
    let seen = picture(&one);
    assert_eq!(seen.dimensions(), (1920, 1080));
    assert!((front(&seen) - right).abs() <= 1.0, "the slider's front is at {}, not {right}", front(&seen));

    // The clip: seven seconds, 30 pictures a second, each third of the size.
    let clip = dir.join("clip.zip");
    let asked = json!({ "path": clip, "kind": "clip", "width": 640, "height": 360 });
    let made = call(&mut state, "export_render", asked).unwrap();
    assert_eq!((&made["pictures"], &made["seconds"]), (&json!(210), &json!(7.0)), "{made}");
    let all = pictures(&clip);
    assert_eq!(all.len(), 210);
    let at = |i: usize| front(&image::load_from_memory(&all[i]).unwrap().into_rgba8());
    let third = |x: f64| 320.0 + (x - 40.0) * 5.0 / 3.0;
    // Crank at 180 degrees the front is at 60 + 16, after one second at 100.853.
    assert!((at(0) - third(76.0)).abs() <= 1.0, "at the start {}", at(0));
    assert!((at(30) - third(100.853)).abs() <= 1.0, "after one second {}", at(30));

    std::fs::copy(&one, kept("press-after-1-s.png")).unwrap();
    std::fs::write(kept("press-clip-frame-031.png"), &all[30]).unwrap();
    std::fs::write(kept("press-clip-frame-001.png"), &all[0]).unwrap();
    if videos() {
        let made = json!({ "path": kept("press-motion.mp4"), "kind": "clip" });
        assert_eq!(call(&mut state, "export_render", made).unwrap()["pictures"], json!(210));
        let made = json!({ "path": kept("press-turntable.mp4"), "kind": "turntable" });
        call(&mut state, "export_render", made).unwrap();
        // From the side and above, fitted and with edges: what a product picture of the press
        // looks like.
        state.assembly.session.as_mut().unwrap().viewport.display = DisplayMode::ShadedWithEdges;
        let camera = json!({ "target": [0, 0, 0], "distance": 500, "yaw": -55, "pitch": 35 });
        let made = json!({ "path": kept("press-product.png"), "camera": camera, "fit": true });
        call(&mut state, "export_render", made).unwrap();
    }

    // A turntable goes once round in 6 seconds: 180 pictures, the last not the first again.
    let turn = dir.join("turn.zip");
    let asked = json!({ "path": turn, "kind": "turntable", "width": 320, "height": 180 });
    assert_eq!(call(&mut state, "export_render", asked).unwrap()["pictures"], json!(180));
    let all = pictures(&turn);
    assert_eq!(all.len(), 180);
    assert_ne!(all[0], all[179]);

    // Beside the window: cancelled, nothing is written; left to run, the file appears.
    let beside = dir.join("beside.zip");
    let small = renders::Shot { kind: renders::Kind::Turntable, size: [320, 180], seconds: 1.0, ..Default::default() };
    renders::begin(&mut state, &small, beside.clone()).unwrap();
    assert!(renders::begin(&mut state, &small, beside.clone()).is_err(), "one export at a time");
    renders::cancel(&mut state);
    assert!(!renders::exporting(&state) && !beside.exists());
    renders::begin(&mut state, &small, beside.clone()).unwrap();
    let began = std::time::Instant::now();
    while renders::exporting(&state) {
        assert!(began.elapsed() < std::time::Duration::from_secs(300), "the export never ended");
        std::thread::sleep(std::time::Duration::from_millis(20));
        renders::poll(&mut state);
    }
    assert_eq!(pictures(&beside).len(), 30);

    // A video too, where this computer can make one: the window starts the encoder on its own
    // thread and draws into it on the export's.
    if soliddraft_video::status() == soliddraft_video::Status::Ready {
        let video = dir.join("beside.mp4");
        renders::begin(&mut state, &small, video.clone()).unwrap();
        let began = std::time::Instant::now();
        while renders::exporting(&state) {
            assert!(began.elapsed() < std::time::Duration::from_secs(300), "the video never ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
            renders::poll(&mut state);
        }
        assert_eq!(&std::fs::read(&video).unwrap()[4..8], b"ftyp");
    }

    // A turntable at a time of the timeline holds the parts as they are then, while the view
    // goes round; a clip runs the whole timeline and takes none.
    let top = json!({ "target": [40, 0, 0], "distance": distance(), "yaw": -90, "pitch": 90, "orthographic": true });
    let mut fronts = Vec::new();
    for time in [1.0, 2.0] {
        let turn = dir.join(format!("turn-at-{time}.zip"));
        let asked = json!({
            "path": turn, "kind": "turntable", "time": time, "seconds": 1.0, "camera": top,
            "width": 640, "height": 360,
        });
        call(&mut state, "export_render", asked).unwrap();
        let first = front(&image::load_from_memory(&pictures(&turn)[0]).unwrap().into_rgba8());
        let still = dir.join(format!("still-at-{time}.png"));
        let asked = json!({ "path": still, "time": time, "camera": top, "width": 640, "height": 360 });
        call(&mut state, "export_render", asked).unwrap();
        let still = front(&picture(&still));
        assert!((first - still).abs() <= 1.0, "at {time} s the turntable has {first}, the picture {still}");
        fronts.push(first);
    }
    assert!((fronts[0] - fronts[1]).abs() > 10.0, "the slider moved between the two times: {fronts:?}");
    let asked = json!({ "path": dir.join("late.zip"), "kind": "clip", "time": 1.0 });
    assert!(call(&mut state, "export_render", asked).unwrap_err().contains("a clip runs the whole timeline"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// An assembly of a bar from `holes[0]` to `holes[1]` placed at each of `at` along X, saved.
fn row(dir: &Path, holes: [f64; 2], at: &[f64]) -> (PathBuf, Vec<ComponentId>) {
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    };
    let (file, part) = (dir.join("row.dwasm"), dir.join("bar.dwprt"));
    let mut doc = AssemblyDocument::new_with("Row", options);
    doc.save(Some(&file)).unwrap();
    bar(&part, &holes, 10.0, 0.0);
    let identity = identify_file(&part).unwrap();
    let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
    reference.set_path(&file, &part);
    let place = |x: &f64| Placement::new(DQuat::IDENTITY, DVec3::new(*x, 0.0, 0.0));
    let ids = at.iter().map(|x| doc.insert(reference.clone(), place(x)).unwrap()).collect();
    doc.finish_loading();
    doc.save(None).unwrap();
    (file, ids)
}

/// How much of the picture is not the backdrop, which changes only from top to bottom.
fn covered(picture: &image::RgbaImage) -> f64 {
    let model = picture.enumerate_pixels().filter(|(_, y, p)| {
        let back = picture.get_pixel(1, *y);
        (0..3).any(|c| p[c].abs_diff(back[c]) > 10)
    });
    model.count() as f64 / f64::from(picture.width() * picture.height())
}

#[test]
fn a_hidden_part_is_in_no_picture_and_frames_none() {
    let dir = scratch("hidden");
    let (file, ids) = row(&dir, [0.0, 30.0], &[0.0, 1000.0]);
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    call(&mut state, "open", json!({ "path": file })).unwrap();
    let shot = |state: &mut AppState, name: &str| {
        let path = dir.join(name);
        call(state, "export_render", json!({ "path": path, "width": 640, "height": 360 })).unwrap();
        picture(&path)
    };
    let far: [OccurrencePath; 1] = [ids[1].into()];
    state.assembly.session.as_mut().unwrap().doc.set_suppressed(&far, true).unwrap();
    let absent = shot(&mut state, "absent.png");
    let doc = &mut state.assembly.session.as_mut().unwrap().doc;
    doc.set_suppressed(&far, false).unwrap();
    doc.set_hidden(&far, true).unwrap();
    let hidden = shot(&mut state, "hidden.png");
    // The bar that shows fills the picture, as when the other is not there at all.
    assert!(covered(&absent) > 0.05, "{}", covered(&absent));
    assert!((covered(&hidden) - covered(&absent)).abs() < 0.01, "{} {}", covered(&hidden), covered(&absent));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_long_part_seen_end_on_is_not_cut_open() {
    let dir = scratch("long");
    let (file, _) = row(&dir, [0.0, 2980.0], &[0.0]);
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    call(&mut state, "open", json!({ "path": file })).unwrap();
    for orthographic in [false, true] {
        let path = dir.join(format!("end-{orthographic}.png"));
        let camera =
            json!({ "target": [0, 0, 0], "distance": 500, "yaw": 0, "pitch": 0, "orthographic": orthographic });
        let asked = json!({ "path": path, "camera": camera, "fit": true, "width": 640, "height": 360 });
        call(&mut state, "export_render", asked).unwrap();
        // Its 16 by 5 end, fitted, covers half the picture, its middle too.
        let seen = picture(&path);
        assert!(covered(&seen) > 0.3, "orthographic {orthographic}: {} of the picture", covered(&seen));
        assert_ne!(seen.get_pixel(320, 180), seen.get_pixel(1, 180), "orthographic {orthographic}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_picture_the_device_cannot_draw_is_refused_and_the_app_goes_on() {
    let dir = scratch("small-device");
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
    // A device whose buffers hold a small picture's pixels and not a large one's.
    let limits = wgpu::Limits { max_buffer_size: 6 << 20, ..adapter.limits() };
    let wanted = wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&wanted)).unwrap();
    let tier = Tier::of(adapter.get_info().backend, &device.limits());
    let mut state = AppState::new(soliddraft_app::command_tools::board_bracket());
    state.renders.gpu = Some(renders::Gpu { device, queue, tier, samples: 1 });
    let shot = |size| renders::Shot { size, ..Default::default() };
    let large = dir.join("large.png");
    let refused = renders::export(&mut state, &shot([1920, 1080]), &large).unwrap_err();
    assert!(refused.contains("choose a smaller size"), "{refused}");
    assert!(!large.exists());
    renders::export(&mut state, &shot([640, 360]), &dir.join("small.png")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_see_through_part_shows_what_is_behind_it() {
    let dir = scratch("part");
    let mut state = AppState::new(soliddraft_app::command_tools::board_bracket());
    let shot = |state: &mut AppState, name: &str| {
        let path = dir.join(name);
        let asked = json!({ "path": path, "width": 640, "height": 360 });
        call(state, "export_render", asked).unwrap();
        picture(&path)
    };
    let solid = shot(&mut state, "solid.png");
    let glass = Appearance {
        id: AppearanceId("glass".into()),
        name: "Glass".into(),
        base_color: Srgb::new(40, 120, 220),
        metallic: 0.0,
        roughness: 0.4,
        opacity: 0.3,
        emissive: Srgb::new(0, 0, 0),
    };
    state.doc.set_appearance(AppearanceTarget::Part, Some(glass)).unwrap();
    let seen = shot(&mut state, "see-through.png");
    call(&mut state, "save", json!({ "path": kept("see-through.dwprt") })).unwrap();
    // The part fills the middle of a fitted picture; the corner is the background, the same
    // in both.
    assert_eq!(solid.get_pixel(2, 2), seen.get_pixel(2, 2));
    let changed = solid.pixels().zip(seen.pixels()).filter(|(a, b)| a != b).count();
    assert!(changed > 640 * 360 / 20, "{changed} pixels of the part changed");

    std::fs::copy(dir.join("solid.png"), kept("part.png")).unwrap();
    std::fs::copy(dir.join("see-through.png"), kept("part-see-through.png")).unwrap();

    // Only an assembly has a timeline.
    let clip = json!({ "path": dir.join("clip.zip"), "kind": "clip" });
    assert!(call(&mut state, "export_render", clip).unwrap_err().contains("only an assembly has a timeline"));
    std::fs::remove_dir_all(dir).unwrap();
}
