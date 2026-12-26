//! The assembly as a .glb file for Blender: a few assemblies, what each file holds, and the
//! places, names, colours and camera Blender has to show for it.
//!
//! With `SOLIDDRAFT_BLENDER_PROOF_DIR` set, each case writes `<name>.glb` and `<name>.json`
//! there for `ci/check-blender.py`, which opens the files in Blender and in the Khronos
//! validator. The JSON's places come from `place_at`, the one answer to where things are.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CameraKey, ComponentId, EndpointSelector, FaceSelector, KernelSource, OccurrencePath,
    OpenOptions, Placement, TimelineEdit,
};
use soliddraft_document::{CacheOnlyStore, ConfigScope, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, SurfaceKind};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::{Appearance, AppearanceId, Catalog};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    AppearanceTarget, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind,
    ProfileSource, SketchFeature, SketchPlane,
};
use soliddraft_scene::animation::{BETWEEN_MM, Glb, Lens, glb};
use soliddraft_scene::{Options, read};

/// How near Blender has to be to the timeline at a key, in millimetres.
const AT_A_KEY_MM: f64 = 0.001;

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        ..OpenOptions::default()
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-animation-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn colour(id: &str) -> Appearance {
    Catalog::built_in().appearance(&AppearanceId(id.into())).unwrap().1.clone()
}

/// A 5 thick bar along X with a Ø8 hole at each of `holes`, painted blue with its top face
/// in `paint`.
fn bar(path: &Path, holes: &[f64], paint: Option<&str>) {
    let mut doc = Document::new("Bar", kernel());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let (first, last) = (holes[0], holes[holes.len() - 1]);
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new((first + last) / 2.0, 0.0), last - first + 20.0, 16.0).unwrap();
    for x in holes {
        sketch.circle_at(P2::new(*x, 0.0), 4.0).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 5.0 },
        reverse: false,
        options: Default::default(),
    }));
    if let Some(paint) = paint {
        let faces = doc.kernel().topology(doc.body().unwrap()).unwrap().faces;
        let top = faces.iter().filter(|f| f.surface == SurfaceKind::Plane);
        let top = top.max_by(|a, b| a.centroid.z.total_cmp(&b.centroid.z)).unwrap().id;
        let top = AppearanceTarget::Face { face: doc.face_ref(top).unwrap() };
        for (target, id) in [(AppearanceTarget::Part, "paint-blue"), (top, paint)] {
            let command = Command::SetAppearance { target, appearance: Some(colour(id)), scope: ConfigScope::All };
            doc.execute(command).unwrap();
        }
    }
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

fn assembly(dir: &Path, name: &str) -> (AssemblyDocument, PathBuf) {
    let file = dir.join(format!("{name}.dwasm"));
    let mut doc = AssemblyDocument::new_with(name, options());
    doc.save(Some(&file)).unwrap();
    (doc, file)
}

/// Puts the file `part` into `doc` at `at` under `name`.
fn put(doc: &mut AssemblyDocument, file: &Path, part: &Path, name: &str, at: Placement) -> ComponentId {
    let id = doc.insert(reference(file, part), at).unwrap();
    doc.rename(id, Some(name.into())).unwrap();
    id
}

fn turned(x: f64, y: f64, degrees: f64) -> Placement {
    Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, y, 0.0))
}

struct Bars {
    dir: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

impl Bars {
    fn plane(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Plane(plane.into()) }
    }

    /// The hole of bar `i` at `x`.
    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(self.dir.join(format!("p{i}.dwprt")), kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let away = |f: &&soliddraft_kernel_api::FaceInfo| (f.centroid.x - x).abs();
        let holes = faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder);
        let hole = holes.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    /// Pins bar `b` by its hole at `y` to bar `a`'s at `x`.
    fn pin(&mut self, name: &str, (a, x): (usize, f64), (b, y): (usize, f64)) {
        let axes = [self.hole(a, x), self.hole(b, y)];
        let planes = [self.plane(a, "Top plane"), self.plane(b, "Top plane")];
        let same = Alignment::Aligned;
        self.doc.mate_hinge(name, axes.each_ref(), planes.each_ref(), same, same, false).unwrap();
    }

    /// Holds bar `i` at a signed angle from the first bar.
    fn drive(&mut self, name: &str, i: usize, degrees: f64) {
        let ends = [self.plane(0, "Right plane"), self.plane(i, "Right plane"), self.plane(0, "Top plane")];
        self.doc.mate_angle(name, &ends[0], &ends[1], &ends[2], degrees, false).unwrap();
    }
}

/// Bars with holes, each named and where it is put; the first held on the origin.
fn bars(name: &str, list: &[(&str, &[f64], Option<&str>, Placement)]) -> Bars {
    let dir = folder(name);
    let (mut doc, file) = assembly(&dir, name);
    let mut ids = Vec::new();
    for (i, (part_name, holes, paint, at)) in list.iter().enumerate() {
        let part = dir.join(format!("p{i}.dwprt"));
        bar(&part, holes, *paint);
        ids.push(put(&mut doc, &file, &part, part_name, *at));
    }
    doc.finish_loading();
    doc.mate_origin("O", ids[0], true, false).unwrap();
    Bars { dir, doc, ids }
}

/// The crank press of the test parts: a bed, a crank of radius 30, its rod of 90, the slider
/// it pushes along X, a hand wheel geared to turn twice for the crank's once, and a cover
/// and a screw. It turns for 4 s, then comes apart in three 1 s steps while the camera moves
/// round 90°.
fn press() -> Bars {
    let lid = |z: f64| Placement::translation(DVec3::new(0.0, 60.0, z));
    let mut r = bars(
        "Press",
        &[
            ("Bed", &[-80.0, 0.0], None, Placement::IDENTITY),
            ("Crank", &[0.0, 30.0], Some("paint-yellow"), turned(0.0, 0.0, 180.0)),
            ("Rod", &[0.0, 90.0], None, turned(-30.0, 0.0, 0.0)),
            ("Slider", &[0.0], None, turned(60.0, 0.0, 0.0)),
            ("Wheel", &[0.0], None, turned(-80.0, 0.0, 0.0)),
            ("Cover", &[0.0], None, lid(20.0)),
            ("Screw", &[0.0], None, lid(25.0)),
        ],
    );
    r.pin("Crank", (0, 0.0), (1, 0.0));
    r.pin("Big end", (1, 30.0), (2, 0.0));
    r.pin("Small end", (2, 90.0), (3, 0.0));
    let (a, b) = (r.plane(0, "Front plane"), r.plane(3, "Front plane"));
    r.doc.mate_coincident("Rail", &a, &b, Alignment::Aligned, false).unwrap();
    r.pin("Wheel", (0, -80.0), (4, 0.0));
    r.doc.mate_gear("Gears", ["Crank", "Wheel"], [1.0, 2.0], false, false).unwrap();
    r.drive("Drive", 1, 180.0);
    let paths: Vec<OccurrencePath> = r.ids.iter().map(|id| (*id).into()).collect();
    r.doc.set_colour(&paths[5..6], Some(colour("anodised-red"))).unwrap();
    let lift = r.doc.add_explode_step(vec![paths[5].clone(), paths[6].clone()], DVec3::Z, 80.0).unwrap();
    let up = r.doc.add_explode_step(vec![paths[2].clone()], DVec3::Z, 40.0).unwrap();
    let out = r.doc.add_explode_step(vec![paths[3].clone()], DVec3::X, 60.0).unwrap();
    r.doc.set_motion_keys("Drive", &[(0.0, 180.0), (4.0, 540.0)]).unwrap();
    let camera = |time, yaw| CameraKey { time, target: [0.0; 3], distance: 600.0, yaw, pitch: 30.0 };
    r.doc
        .edit_timeline(&TimelineEdit {
            explode: vec![(lift, Some([4.0, 1.0])), (up, Some([5.0, 1.0])), (out, Some([6.0, 1.0]))],
            camera: Some(vec![camera(0.0, -60.0), camera(7.0, 30.0)]),
            ..TimelineEdit::default()
        })
        .unwrap();
    r
}

/// Nothing turns and no mate drives: a sub-assembly placed twice, askew in space, one of them
/// recoloured; a loose part of the same file; a hidden one. The second sub-assembly lifts off
/// askew while the camera looks straight down and comes closer.
fn stacks() -> (PathBuf, AssemblyDocument) {
    let dir = folder("Stacks");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    bar(&plate, &[0.0, 40.0], None);
    bar(&pin, &[0.0], Some("paint-red"));
    let (mut clamp, clamp_file) = assembly(&dir, "Clamp");
    put(&mut clamp, &clamp_file, &plate, "Plate", Placement::IDENTITY);
    let askew = Placement::new(DQuat::from_rotation_y(0.4), DVec3::new(0.0, 0.0, 12.0));
    put(&mut clamp, &clamp_file, &pin, "Pin", askew);
    clamp.finish_loading();
    clamp.save(None).unwrap();

    let (mut doc, file) = assembly(&dir, "Stacks");
    let at = |axis: DVec3, angle: f64, x: f64| {
        Placement::new(DQuat::from_axis_angle(axis.normalize(), angle), DVec3::new(x, -30.0, 15.0))
    };
    put(&mut doc, &file, &clamp_file, "Near", at(DVec3::new(1.0, 2.0, 3.0), 0.7, -100.0));
    let far = put(&mut doc, &file, &clamp_file, "Far", at(DVec3::new(-2.0, 1.0, 0.5), 2.1, 100.0));
    let loose = put(&mut doc, &file, &plate, "Spare", at(DVec3::X, 3.0, 0.0));
    let out_of_sight = put(&mut doc, &file, &pin, "Out of sight", Placement::IDENTITY);
    doc.finish_loading();
    doc.set_colour(&[OccurrencePath::from(far)], Some(colour("anodised-blue"))).unwrap();
    doc.set_hidden(&[OccurrencePath::from(out_of_sight)], true).unwrap();
    let away = doc.add_explode_step(vec![far.into(), loose.into()], DVec3::new(1.0, 1.0, 2.0), 70.0).unwrap();
    let above = |time, distance| CameraKey { time, target: [10.0, 0.0, 0.0], distance, yaw: -90.0, pitch: 90.0 };
    doc.edit_timeline(&TimelineEdit {
        explode: vec![(away, Some([0.5, 2.0]))],
        camera: Some(vec![above(0.0, 500.0), above(2.0, 350.0)]),
        ..TimelineEdit::default()
    })
    .unwrap();
    (dir, doc)
}

/// A crank driven two turns in a second and a wheel geared to it seven to one: 14 turns a
/// second, so the wheel turns 168° from one thirtieth of a second to the next.
fn gears(name: &str) -> Bars {
    let mut r = bars(
        name,
        &[
            ("Bed", &[-60.0, 0.0], None, Placement::IDENTITY),
            ("Arm", &[0.0, 30.0], None, Placement::IDENTITY),
            ("Fan", &[0.0, 25.0], None, turned(-60.0, 0.0, 0.0)),
        ],
    );
    r.pin("Arm", (0, 0.0), (1, 0.0));
    r.pin("Fan", (0, -60.0), (2, 0.0));
    r.doc.mate_gear("Gearing", ["Arm", "Fan"], [1.0, 7.0], false, false).unwrap();
    r.drive("Drive", 1, 0.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 0.0), (1.0, 720.0)]).unwrap();
    r
}

/// What Blender has to show of one part at one time: where its own origin and three points
/// along its axes, as far out as the part reaches, are, and the box of its mesh's points, all
/// in millimetres in the assembly's frame.
fn seen(at: &Placement, mesh: &[[f32; 3]]) -> Value {
    let reach = mesh.iter().map(|p| f64::from(glam::Vec3::from_array(*p).length())).fold(0.0, f64::max);
    let probes: Vec<[f64; 3]> =
        [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z].map(|p| at.apply(p * reach).to_array()).to_vec();
    let placed = mesh.iter().map(|p| at.apply(glam::Vec3::from_array(*p).as_dvec3()));
    let (low, high) = placed.fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(l, h), p| (l.min(p), h.max(p)));
    json!({ "reach": reach, "probes": probes, "low": low.to_array(), "high": high.to_array() })
}

/// The file of `doc` and what Blender has to show for it at the `times`, each with how near.
fn expect(name: &str, doc: &mut AssemblyDocument, times: &[(f64, f64)]) -> (Glb, Value) {
    expect_through(name, doc, Lens::default(), times)
}

/// [`expect`] for a window whose camera has `lens`.
fn expect_through(name: &str, doc: &mut AssemblyDocument, lens: Lens, times: &[(f64, f64)]) -> (Glb, Value) {
    let made = glb(doc, lens).unwrap();
    let shown: Vec<_> = doc.placed_occurrences().into_iter().filter(|o| o.is_active_leaf() && !o.is_hidden()).collect();
    assert_eq!(made.parts.len(), shown.len());
    let mut colours = BTreeMap::new();
    for (part, o) in made.parts.iter().zip(&shown) {
        // The window's rule: the colour the assembly gives, else each face's own.
        let mesh = o.mesh.as_ref().unwrap();
        let hex = |r: u8, g: u8, b: u8| format!("#{r:02X}{g:02X}{b:02X}");
        let set: BTreeSet<String> = match &o.colour {
            Some(a) => [hex(a.base_color.r, a.base_color.g, a.base_color.b)].into(),
            None => mesh.faces.iter().map(|f| f.style.map_or("#C7CCD4".into(), |[r, g, b, ..]| hex(r, g, b))).collect(),
        };
        colours.insert(part.clone(), set);
    }
    let mut moments = Vec::new();
    for &(time, within) in times {
        let moment = doc.place_at(time).unwrap();
        let mut parts = BTreeMap::new();
        for (part, o) in made.parts.iter().zip(&shown) {
            let at = moment.parts.iter().find(|(path, _)| *path == o.path).unwrap().1;
            parts.insert(part.clone(), seen(&at, &o.mesh.as_ref().unwrap().positions));
        }
        let camera = moment.camera.map(|c| {
            let forward = (DVec3::from_array(c.target) - c.eye()).normalize();
            // What it sees at what it looks at, from the middle to the top, in millimetres.
            let half = c.distance * (lens.fov_y / 2.0).tan();
            json!({ "eye": c.eye().to_array(), "target": c.target, "forward": forward.to_array(), "half_height": half })
        });
        moments.push(json!({ "time": time, "within": within, "parts": parts, "camera": camera }));
    }
    let expected = json!({
        "length": made.length,
        "camera": made.camera,
        "lens": { "fov": lens.fov_y.to_degrees(), "orthographic": lens.orthographic },
        "parts": made.parts,
        "colours": colours,
        "moments": moments,
    });
    if let Some(dir) = std::env::var_os("SOLIDDRAFT_BLENDER_PROOF_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.glb")), &made.bytes).unwrap();
        std::fs::write(dir.join(format!("{name}.json")), serde_json::to_vec_pretty(&expected).unwrap()).unwrap();
    }
    (made, expected)
}

/// The JSON chunk of a .glb file.
fn chunk(bytes: &[u8]) -> Value {
    assert_eq!(
        (&bytes[..4], u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize),
        (&b"glTF"[..], bytes.len())
    );
    let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&bytes[20..20 + length]).unwrap()
}

/// The nodes that have keys, by name.
fn moving(file: &Value) -> BTreeSet<String> {
    let channels = file["animations"][0]["channels"].as_array().cloned().unwrap_or_default();
    let name =
        |c: &Value| file["nodes"][c["target"]["node"].as_u64().unwrap() as usize]["name"].as_str().unwrap().to_owned();
    channels.iter().map(name).collect()
}

fn keys(at: &[f64]) -> Vec<(f64, f64)> {
    at.iter().map(|&t| (t, AT_A_KEY_MM)).collect()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|&s| s.to_owned()).collect()
}

#[test]
fn a_press_is_written_with_its_motion_steps_camera_names_and_colours() {
    let mut r = press();
    // The same press in a window without perspective, its camera going round at one distance.
    let flat = Lens { orthographic: true, ..Lens::default() };
    let (round, _) = expect_through("flat", &mut r.doc, flat, &keys(&[1.0, 4.5]));
    assert_eq!(chunk(&round.bytes)["cameras"][0]["type"], "orthographic");
    let (made, expected) = expect("press", &mut r.doc, &keys(&[0.0, 1.0, 2.0, 3.5, 4.5, 7.0]));
    let all = ["Bed", "Crank", "Rod", "Slider", "Wheel", "Cover", "Screw"];
    assert_eq!(made.parts, all);
    assert_eq!((made.length, made.camera.as_deref(), made.notes.len()), (7.0, Some("Camera"), 0));
    // Thirty a second and the end, each asked for once.
    assert_eq!(made.samples, 211);

    // The worked numbers: the slider after 1 and 2 s, the cover halfway up, the camera.
    let origin = |moment: usize, part: &str, k: usize| {
        expected["moments"][moment]["parts"][part]["probes"][0][k].as_f64().unwrap()
    };
    assert!((origin(1, "Slider", 0) - 84.852_813_742).abs() < 1e-6);
    assert!((origin(2, "Slider", 0) - 120.0).abs() < 1e-6);
    assert!((origin(4, "Cover", 2) - 60.0).abs() < 1e-6, "the cover is 40 of its 80 up");
    let eye = &expected["moments"][3]["camera"]["eye"];
    for (k, wanted) in [501.91, -134.49, 300.0].iter().enumerate() {
        assert!((eye[k].as_f64().unwrap() - wanted).abs() < 0.01);
    }
    assert_eq!(expected["colours"]["Cover"], json!([hex(&colour("anodised-red"))]));
    assert_eq!(expected["colours"]["Bed"], json!(["#C7CCD4"]));
    let painted: BTreeSet<String> = [hex(&colour("paint-blue")), hex(&colour("paint-yellow"))].into();
    assert_eq!(expected["colours"]["Crank"], json!(painted), "a face of its own colour");

    // One animation; the bed never moves and has no keys.
    let file = chunk(&made.bytes);
    assert_eq!(file["animations"].as_array().unwrap().len(), 1);
    assert_eq!(moving(&file), names(&["Crank", "Rod", "Slider", "Wheel", "Cover", "Screw", "Camera"]));
    // A screw that only lifts keeps the two keys of its step and the ends; a steady turn needs
    // a key every few thirtieths of a second.
    let keys_of = |name: &str| {
        let channel = file["animations"][0]["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| file["nodes"][c["target"]["node"].as_u64().unwrap() as usize]["name"] == name)
            .unwrap();
        let sampler = &file["animations"][0]["samplers"][channel["sampler"].as_u64().unwrap() as usize];
        file["accessors"][sampler["input"].as_u64().unwrap() as usize]["count"].as_u64().unwrap()
    };
    assert!(keys_of("Screw") <= 6, "{}", keys_of("Screw"));
    assert!((20..=121).contains(&keys_of("Crank")), "{}", keys_of("Crank"));

    // This crate's own reader finds the parts that have not moved where the assembly has them.
    let path = r.dir.join("press.glb");
    std::fs::write(&path, &made.bytes).unwrap();
    let scene = read(&path, &Options::default()).unwrap();
    let bed = scene.nodes.iter().position(|n| n.name == "Bed").unwrap();
    let mut world = scene.nodes[bed].local;
    let mut at = scene.nodes[bed].parent;
    while let Some(i) = at {
        world = scene.nodes[i].local * world;
        at = scene.nodes[i].parent;
    }
    let points = &scene.meshes[scene.nodes[bed].body.expect("the bed has a mesh").mesh].positions;
    let (low, high) = points
        .iter()
        .map(|p| world.transform_point3(*p))
        .fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)));
    for (found, side) in [(low, "low"), (high, "high")] {
        let wanted = &expected["moments"][0]["parts"]["Bed"][side];
        let wanted = DVec3::from_array([0, 1, 2].map(|k| wanted[k].as_f64().unwrap()));
        assert!(found.distance(wanted) < 0.001, "{side}: {found} is not {wanted}");
    }
    std::fs::remove_dir_all(r.dir).unwrap();
}

fn hex(a: &Appearance) -> String {
    format!("#{:02X}{:02X}{:02X}", a.base_color.r, a.base_color.g, a.base_color.b)
}

#[test]
fn shared_meshes_are_written_once_and_sub_assemblies_keep_their_names() {
    let (dir, mut doc) = stacks();
    // A window without perspective, 60° high, with the camera coming closer.
    let lens = Lens { fov_y: 60f64.to_radians(), orthographic: true };
    let mut times = keys(&[0.0, 1.0, 2.0, 2.5]);
    times.extend([(0.7351, BETWEEN_MM), (1.6283, BETWEEN_MM)]);
    let (made, expected) = expect_through("stacks", &mut doc, lens, &times);
    assert_eq!(chunk(&made.bytes)["cameras"][0]["type"], "perspective", "a changing zoom takes the long lens");
    // Names inside the two sub-assemblies are alike, so each takes its own in front.
    assert_eq!(made.parts, ["Spare", "Far/Plate", "Far/Pin", "Near/Plate", "Near/Pin"]);
    assert_eq!((made.length, made.notes.clone()), (2.5, vec!["1 hidden part is left out".to_owned()]));
    assert_eq!(expected["colours"]["Far/Pin"], json!([hex(&colour("anodised-blue"))]));
    assert_eq!(
        expected["colours"]["Near/Pin"],
        json!(BTreeSet::from([hex(&colour("paint-blue")), hex(&colour("paint-red"))]))
    );

    let file = chunk(&made.bytes);
    // Plate and pin, each in its own colour and in the colour given to "Far"; the points of
    // each once.
    assert_eq!(file["meshes"].as_array().unwrap().len(), 4);
    let points: BTreeSet<u64> = file["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap())
        .collect();
    assert_eq!(points.len(), 2);
    // Only what lifts off has keys, and the camera.
    assert_eq!(moving(&file), names(&["Far/Plate", "Far/Pin", "Spare", "Camera"]));
    std::fs::remove_dir_all(dir).unwrap();
}

/// Corners a moment after a thirtieth of a second, the end among them, on parts that move
/// fast: nothing is left short of where it goes, and between the frames it is on its way.
#[test]
fn corners_just_after_a_frame_are_keys_of_their_own() {
    let mut r = gears("Corners");
    let cover = r.dir.join("glass.dwprt");
    bar(&cover, &[0.0], None);
    let mut part = Document::open(&cover, kernel()).unwrap();
    let glass = Some(colour("glass-clear"));
    part.execute(Command::SetAppearance { target: AppearanceTarget::Part, appearance: glass, scope: ConfigScope::All })
        .unwrap();
    part.save(&cover).unwrap();
    let file = r.dir.join("Corners.dwasm");
    let above = Placement::translation(DVec3::new(0.0, 60.0, 0.0));
    let lid = put(&mut r.doc, &file, &cover, "Glass", above);
    r.doc.finish_loading();
    // Off after 0.667 s, the turn stopping at 1.0009 s and the file ending at 2.667 s, each
    // less than a thousandth of a second after a frame.
    let step = r.doc.add_explode_step(vec![lid.into()], DVec3::Z, 500.0).unwrap();
    r.doc.set_motion_keys("Drive", &[(0.0, 0.0), (1.0009, 720.0), (2.667, 720.0)]).unwrap();
    let camera = |time, yaw| CameraKey { time, target: [0.0; 3], distance: 900.0, yaw, pitch: 20.0 };
    r.doc
        .edit_timeline(&TimelineEdit {
            explode: vec![(step, Some([0.0, 0.667]))],
            camera: Some(vec![camera(0.0, 0.0), camera(2.0004, 90.0)]),
            ..TimelineEdit::default()
        })
        .unwrap();
    let mut times = keys(&[0.667, 1.0009, 2.0004, 2.667]);
    times.extend([0.1234, 0.6668, 0.9999, 1.5555, 2.3456].map(|t| (t, BETWEEN_MM)));
    let lens = Lens { fov_y: 60f64.to_radians(), orthographic: false };
    let (made, _) = expect_through("corners", &mut r.doc, lens, &times);
    assert_eq!(made.notes, ["See-through in their own files and written solid: Glass"]);
    let file = chunk(&made.bytes);
    // The last key of the whole file is its end.
    let last = file["animations"][0]["samplers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| file["accessors"][s["input"].as_u64().unwrap() as usize]["max"][0].as_f64().unwrap())
        .fold(0.0, f64::max);
    assert_eq!((made.length, last as f32), (2.667, 2.667_f32));
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn an_assembly_without_a_timeline_is_written_still() {
    let mut r = bars("Still", &[("Bed", &[-60.0, 0.0], None, Placement::IDENTITY)]);
    let (made, _) = expect("still", &mut r.doc, &[]);
    assert_eq!((made.parts, made.length, made.camera), (vec!["Bed".to_owned()], 0.0, None));
    let file = chunk(&made.bytes);
    assert_eq!((file.get("animations"), file.get("cameras")), (None, None));
    std::fs::remove_dir_all(r.dir).unwrap();
}

#[test]
fn a_wheel_that_turns_nearly_half_round_a_frame_stays_on_its_way() {
    let mut r = gears("Gears");
    // At keys, and between them, where only the stated distance is promised.
    let mut times = keys(&[0.0, 0.5, 1.0]);
    times.extend([0.0121, 0.3377, 0.51, 0.7213, 0.9049].map(|t| (t, BETWEEN_MM)));
    let (made, _) = expect("gears", &mut r.doc, &times);
    // More than thirty a second, where the wheel's own count of turns says so.
    assert!(made.samples > 31 * 4, "{}", made.samples);
    assert_eq!((made.parts.len(), made.length, made.camera), (3, 1.0, None));
    std::fs::remove_dir_all(r.dir).unwrap();
}
