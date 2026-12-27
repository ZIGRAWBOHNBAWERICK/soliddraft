//! Compressed glTF, materials and textures through import and export, USD references and
//! payloads, files outside the opened folder, B-rep prims, and what a look does or names.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use glam::DVec3;
use serde_json::{Value, json};
use soliddraft_assembly::reference_mesh::MeshDocument;
use soliddraft_assembly::surface::{Channel, Slot};
use soliddraft_assembly::{AssemblyDocument, KernelSource, OpenOptions};
use soliddraft_document::DocKind;
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_scene::export::Weigh;
use soliddraft_scene::{BrepValues, Options, Scene, assemble, export, read};

fn weigh<R>(f: impl FnOnce(&Weigh) -> R) -> R {
    let source = KernelSource::new(std::sync::Arc::new(CatallaxKernel::new()));
    f(&Weigh { source: &source, measure: &|k, b| k.mass_properties(b).map_err(|e| e.to_string()) })
}

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/scene-import").join(rel)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-parts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

fn noted(scene: &Scene, what: &str) -> bool {
    scene.notes.iter().any(|n| n.contains(what))
}

/// A millimetre, Z-up stage whose default prim `World` holds `body`.
fn stage(body: &str) -> String {
    format!(
        "#usda 1.0\n(\n    defaultPrim = \"World\"\n    metersPerUnit = 0.001\n    upAxis = \"Z\"\n)\n\
         def Xform \"World\"\n{{\n{body}\n}}\n"
    )
}

/// Each body's box in its own frame, by node name.
fn sizes(scene: &Scene) -> Vec<(String, DVec3)> {
    scene
        .nodes
        .iter()
        .filter_map(|n| {
            let mesh = &scene.meshes[n.body?.mesh];
            let lo = mesh.positions.iter().fold(DVec3::INFINITY, |a, p| a.min(*p));
            let hi = mesh.positions.iter().fold(DVec3::NEG_INFINITY, |a, p| a.max(*p));
            Some((n.name.clone(), hi - lo))
        })
        .collect()
}

#[test]
fn draco_and_meshopt_files_read_whole() {
    // Files another encoder wrote: a 1 m cube in Draco, and 20 cubes in every meshopt
    // mode and filter beside their labels.
    let cube = DVec3::splat(1000.0);
    let draco = read(&fixture("khronos-box-draco/Box.gltf"), &Options::default()).unwrap();
    assert_eq!(draco.meshes.iter().map(|m| m.triangles.len()).sum::<usize>(), 12);
    assert!(sizes(&draco)[0].1.abs_diff_eq(cube, 0.5), "{:?}", sizes(&draco));
    let meshopt = read(&fixture("khronos-meshopt-cube/MeshoptCubeTest.gltf"), &Options::default()).unwrap();
    let cubes: Vec<_> = sizes(&meshopt).into_iter().filter(|(n, _)| n.starts_with("Cube_")).collect();
    assert_eq!(cubes.len(), 25);
    assert!(cubes.iter().all(|(_, s)| s.abs_diff_eq(cube, 0.5)), "{cubes:?}");
    // The labels keep their textures.
    assert_eq!(meshopt.images.len(), 10);
}

/// The surface of the one mesh reference of the assembly at `out` that keeps one.
fn surfaced(out: &Path) -> MeshDocument {
    let parts = out.with_extension("parts");
    let mut found: Vec<MeshDocument> = std::fs::read_dir(parts)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dwmsh"))
        .map(|p| MeshDocument::open(p).unwrap())
        .filter(|d| d.surface.is_some())
        .collect();
    assert_eq!(found.len(), 1);
    found.remove(0)
}

fn import(source: &Path, out: &Path) -> Scene {
    let scene = read(source, &Options::default()).unwrap();
    assemble::write(&scene, source, out).unwrap();
    scene
}

#[test]
fn materials_and_textures_survive_import_and_both_exports() {
    let dir = scratch("textures");
    // A 2 x 1 image, black and white: its mean is mid-grey in linear light.
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_raw(2, 1, vec![0, 0, 0, 255, 255, 255])
        .unwrap()
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    write(&dir.join("in/checks.png"), &png);
    // One mesh, two faces: a textured one and a red one, by face subsets.
    let texture = "def Shader \"st\"\n{\n uniform token info:id = \"UsdPrimvarReader_float2\"\n string inputs:varname = \"st\"\n float2 outputs:result\n}\n\
         def Shader \"map\"\n{\n uniform token info:id = \"UsdUVTexture\"\n asset inputs:file = @./checks.png@\n float2 inputs:st.connect = </World/Looks/Checks/st.outputs:result>\n float3 outputs:rgb\n}\n";
    let material = |name: &str, colour: &str, more: &str| {
        format!(
            "def Material \"{name}\"\n{{\n token outputs:surface.connect = </World/Looks/{name}/surface.outputs:surface>\n \
             def Shader \"surface\"\n {{\n uniform token info:id = \"UsdPreviewSurface\"\n {colour}\n float inputs:roughness = 0.25\n \
             token outputs:surface\n }}\n {more}\n}}\n"
        )
    };
    let subset = |name: &str, face: u32| {
        format!(
            "def GeomSubset \"{name}\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{{\n uniform token elementType = \"face\"\n \
             uniform token familyName = \"materialBind\"\n int[] indices = [{face}]\n rel material:binding = </World/Looks/{name}>\n}}\n"
        )
    };
    let body = format!(
        "def Mesh \"Two\"\n{{\n uniform token subdivisionScheme = \"none\"\n int[] faceVertexCounts = [3, 3]\n \
         int[] faceVertexIndices = [0, 1, 2, 0, 2, 3]\n point3f[] points = [(0, 0, 0), (10, 0, 0), (10, 10, 0), (0, 10, 0)]\n \
         texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1)] (interpolation = \"vertex\")\n {}{}}}\n\
         def Scope \"Looks\"\n{{\n{}{}}}\n",
        subset("Checks", 0),
        subset("Red", 1),
        material("Checks", "color3f inputs:diffuseColor.connect = </World/Looks/Checks/map.outputs:rgb>", texture),
        material("Red", "color3f inputs:diffuseColor = (1, 0, 0)", ""),
    );
    let source = write(&dir.join("in/two.usda"), stage(&body));
    let out = dir.join("two.dwasm");
    let scene = import(&source, &out);
    assert!(scene.notes.is_empty(), "{:?}", scene.notes);
    let check = |out: &Path| {
        let doc = surfaced(out);
        let surface = doc.surface.as_ref().unwrap();
        assert_eq!(surface.images.len(), 1);
        assert_eq!(&*surface.images[0].data, png.as_slice(), "the image is kept as the file had it");
        assert_eq!(surface.materials.len(), 2);
        let textured = surface.materials.iter().find(|m| m.texture(Slot::BaseColor).is_some()).unwrap();
        assert!((textured.roughness - 0.25).abs() < 1e-6);
        assert!(surface.uvs.contains(&[1.0, 0.0]) && surface.uvs.contains(&[1.0, 1.0]), "{:?}", surface.uvs);
        // The viewer's colours: the texture's mean, sRGB 188, and red.
        let mut shown: Vec<[u8; 3]> =
            doc.mesh.faces.iter().map(|f| f.style.map(|s| [s[0], s[1], s[2]]).unwrap()).collect();
        shown.sort_unstable();
        assert_eq!(shown, [[188, 188, 188], [255, 0, 0]]);
    };
    check(&out);
    // Written from the assembly, OpenUSD reads back to the same surface.
    let mut doc = AssemblyDocument::open(&out, OpenOptions::default()).unwrap();
    doc.finish_loading();
    let usd = dir.join("usd/two.usda");
    std::fs::create_dir_all(usd.parent().unwrap()).unwrap();
    weigh(|w| export::export(&mut doc, &usd, w)).unwrap();
    let again = dir.join("again.dwasm");
    let scene = import(&usd, &again);
    // The collision shapes are physics, not parts, and the import says it passes them.
    let unexpected: Vec<_> = scene.notes.iter().filter(|n| !n.starts_with("guide geometry")).collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    check(&again);
    // And URDF, as an OBJ with its MTL: a part per material, the image with it.
    let urdf = dir.join("urdf/two.urdf");
    std::fs::create_dir_all(urdf.parent().unwrap()).unwrap();
    weigh(|w| export::export(&mut doc, &urdf, w)).unwrap();
    let robot = read(&urdf, &Options::default()).unwrap();
    assert_eq!(robot.images.len(), 1);
    assert_eq!(&*robot.images[0].data, png.as_slice());
    assert_eq!(robot.meshes.iter().map(|m| m.triangles.len()).sum::<usize>(), 2);
    assert!(robot.materials.iter().any(|m| m.texture(Slot::BaseColor).is_some()), "{:?}", robot.materials);
    assert!(robot.materials.iter().any(|m| m.base_color[..3] == [1.0, 0.0, 0.0]), "{:?}", robot.materials);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn usd_follows_references_and_payloads_inside_the_folder() {
    let dir = scratch("references");
    let part = |name: &str| stage(&format!("def Cube \"{name}\"\n{{\n double size = 2\n}}"));
    write(&dir.join("in/parts/a.usda"), part("Referenced"));
    write(&dir.join("in/parts/b.usda"), part("Loaded"));
    write(&dir.join("outside.usda"), part("Outside"));
    // c and d reference each other.
    let link = |to: &str, name: &str| {
        format!(
            "#usda 1.0\n(\n    defaultPrim = \"World\"\n)\ndef Xform \"World\" (prepend references = @./{to}@)\n\
             {{\n def Cube \"{name}\"\n {{\n }}\n}}\n"
        )
    };
    write(&dir.join("in/c.usda"), link("d.usda", "FromC"));
    write(&dir.join("in/d.usda"), link("c.usda", "FromD"));
    let arc = |name: &str, kind: &str, to: &str| format!("def Xform \"{name}\" (prepend {kind} = @{to}@)\n{{\n}}\n");
    let body = [
        arc("A", "references", "./parts/a.usda"),
        arc("B", "payload", "./parts/b.usda"),
        arc("Gone", "references", "./parts/gone.usda"),
        arc("Loop", "references", "./c.usda"),
        arc("Out", "references", "../outside.usda"),
    ]
    .concat();
    let scene = read(&write(&dir.join("in/root.usda"), stage(&body)), &Options::default()).unwrap();
    let paths: Vec<String> =
        (0..scene.nodes.len()).filter(|i| scene.nodes[*i].body.is_some()).map(|i| scene.path(i)).collect();
    assert!(paths.contains(&"A/Referenced".to_owned()) && paths.contains(&"B/Loaded".to_owned()), "{paths:?}");
    assert!(!paths.iter().any(|p| p.contains("Outside")), "{paths:?}");
    let notes = scene.notes.join("\n");
    assert!(notes.contains("parts/gone.usda, which /World/Gone loads as a reference cannot be found"), "{notes}");
    assert!(notes.contains("in a loop at /World/Loop"), "{notes}");
    assert!(notes.contains("outside.usda, which /World/Out loads as a reference is outside the folder"), "{notes}");

    // The other formats are kept to their folder too.
    write(&dir.join("secret.mtl"), "newmtl red\nKd 1 0 0\n");
    let obj = "mtllib ../secret.mtl\no t\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl red\nf 1 2 3\n";
    let scene = read(&write(&dir.join("in/t.obj"), obj), &Options::default()).unwrap();
    assert!(scene.materials.is_empty() && noted(&scene, "outside the folder"), "{:?}", scene.notes);
    write(&dir.join("secret.bin"), [0u8; 36]);
    let gltf =
        r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"../secret.bin","byteLength":36}],"scenes":[{"nodes":[]}]}"#;
    let refused = read(&write(&dir.join("in/t.gltf"), gltf), &Options::default()).unwrap_err();
    assert!(refused.to_string().contains("outside the folder"), "{refused}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn brep_prims_are_read_into_arrays_and_every_skip_is_named() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let dir = scratch("brep");
    let body = "def Xform \"Moved\"\n{\n double3 xformOp:translate = (5, 0, 0)\n uniform token[] xformOpOrder = [\"xformOp:translate\"]\n \
        def BrepArray \"Solid\" (prepend apiSchemas = [\"BrepPointAPI:vertexPoint\"])\n {\n \
        uniform double[] brep:intersectTol3d = [0.001]\n uniform point3d[] brep:vertexPoint:point:position = [(0, 0, 0), (1, 2, 3)]\n \
        uniform token[] face:surfaceType = [\"BrepSurfacePlaneAPI\"]\n uniform int2[] edge:vertexIndices = [(0, 1)]\n \
        uniform uint[] loop:edgeuseCount = [4]\n }\n}\n\
        def Camera \"Eye\"\n{\n}\ndef SphereLight \"Lamp\"\n{\n}\ndef Points \"Dust\"\n{\n}\ndef Cube \"Kept\"\n{\n}\n";
    let mut scene = read(&write(&dir.join("brep.usda"), stage(body)), &Options::default()).unwrap();
    let [brep] = scene.breps.as_slice() else { panic!("one B-rep: {:?}", scene.breps) };
    assert_eq!(
        (brep.source.as_str(), brep.schemas.as_slice()),
        ("/World/Moved/Solid", &["BrepPointAPI:vertexPoint".to_owned()][..])
    );
    let array = |name: &str| brep.arrays.get(name).unwrap_or_else(|| panic!("no {name}: {:?}", brep.arrays.keys()));
    assert_eq!(array("brep:vertexPoint:point:position"), &BrepValues::Triples(vec![[0.0; 3], [1.0, 2.0, 3.0]]));
    assert_eq!(array("face:surfaceType"), &BrepValues::Tokens(vec!["BrepSurfacePlaneAPI".into()]));
    assert_eq!(array("edge:vertexIndices"), &BrepValues::IntegerPairs(vec![[0, 1]]));
    assert_eq!(array("loop:edgeuseCount"), &BrepValues::Integers(vec![4]));
    assert_eq!(array("brep:intersectTol3d"), &BrepValues::Reals(vec![0.001]));
    assert!(brep.to_root.transform_point3(DVec3::ZERO).abs_diff_eq(DVec3::new(5.0, 0.0, 0.0), 1e-9));
    // It has no faces to close, so no part comes of it and its group goes with it.
    scene.make_solids(&kernel, &|_, _, _| true).unwrap();
    assert!(scene.breps.is_empty() && scene.parts.is_empty());
    assert_eq!(scene.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["World", "Kept"]);
    for what in ["left out: /World/Moved/Solid (", "/World/Eye", "/World/Lamp", "/World/Dust"] {
        assert!(noted(&scene, what), "{what}: {:?}", scene.notes);
    }
    // With nothing to show, the refusal says what was there.
    let only = stage("def BrepArray \"Solid\"\n{\n}");
    let file = write(&dir.join("only.usda"), only);
    let mut scene = open(&file);
    scene.make_solids(&kernel, &|_, _, _| true).unwrap();
    let refused = assemble::write(&scene, &file, &dir.join("only.dwasm")).unwrap_err().to_string();
    assert!(refused.contains("no mesh bodies or solids") && refused.contains("/World/Solid ("), "{refused}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A drum as a `BrepArray` prim holds it, in centimetres: a wall with its seam and two caps, 4 cm
/// across and 3 cm tall, with the top cap in a colour of its own.
const DRUM: &str = r#"
def Xform "Stand"
{
    double3 xformOp:translate = (10, 0, 0)
    float3 xformOp:scale = (2, 2, 2)
    uniform token[] xformOpOrder = ["xformOp:translate", "xformOp:scale"]
    def BrepArray "Drum" (prepend apiSchemas = ["MaterialBindingAPI"])
    {
        rel material:binding = </World/Looks/grey>
        uniform uint[] brep:regionCount = [2]
        uniform uint[] region:shellCount = [1, 1]
        uniform token[] region:type = ["voidRegion", "solidRegion"]
        uniform uint[] shell:faceuseCount = [3, 3]
        uniform uint[] faceuse:faceIndex = [0, 1, 2, 0, 1, 2]
        uniform token[] faceuse:orientationType = ["same", "same", "same", "opposite", "opposite", "opposite"]
        uniform uint[] face:loopCount = [1, 1, 1]
        uniform token[] face:surfaceType = ["BrepSurfaceCylinderAPI", "BrepSurfacePlaneAPI", "BrepSurfacePlaneAPI"]
        uniform uint[] loop:edgeuseCount = [4, 1, 1]
        uniform uint[] loop:vertexIndex = [0, 0, 0]
        uniform uint[] edgeuse:edgeIndex = [0, 2, 1, 2, 0, 1]
        uniform token[] edgeuse:orientationType = ["same", "same", "opposite", "opposite", "opposite", "same"]
        uniform token[] edge:curveType = ["BrepCurve3dCircleAPI", "BrepCurve3dCircleAPI", "BrepCurve3dLineAPI"]
        uniform double2[] edge:range = [(0, 6.283185307179586), (0, 6.283185307179586), (0, 3)]
        uniform int2[] edge:vertexIndices = [(0, 0), (1, 1), (0, 1)]
        uniform point3d[] brep:vertexPoint:point:position = [(2, 0, 0), (2, 0, 3)]
        uniform point3d[] brep:surface:cylinder:origin = [(0, 0, 0)]
        uniform vector3d[] brep:surface:cylinder:axis = [(0, 0, 1)]
        uniform vector3d[] brep:surface:cylinder:refDirection = [(1, 0, 0)]
        uniform double[] brep:surface:cylinder:radius = [2]
        uniform point3d[] brep:surface:plane:origin = [(0, 0, 0), (0, 0, 3)]
        uniform vector3d[] brep:surface:plane:axis = [(0, 0, -1), (0, 0, 1)]
        uniform vector3d[] brep:surface:plane:refDirection = [(1, 0, 0), (1, 0, 0)]
        uniform point3d[] brep:edge3dCircle:curve3d:circle:center = [(0, 0, 0), (0, 0, 3)]
        uniform vector3d[] brep:edge3dCircle:curve3d:circle:axis = [(0, 0, 1), (0, 0, 1)]
        uniform vector3d[] brep:edge3dCircle:curve3d:circle:refDirection = [(1, 0, 0), (1, 0, 0)]
        uniform double[] brep:edge3dCircle:curve3d:circle:radius = [2, 2]
        uniform point3d[] brep:edge3dLine:curve3d:line:origin = [(2, 0, 0)]
        uniform vector3d[] brep:edge3dLine:curve3d:line:direction = [(0, 0, 1)]
        def GeomSubset "lid" (prepend apiSchemas = ["MaterialBindingAPI"])
        {
            uniform token elementType = "face"
            uniform token familyName = "materialBind"
            int[] indices = [2]
            rel material:binding = </World/Looks/red>
        }
    }
}
def Scope "Looks"
{
    def Material "grey"
    {
        token outputs:surface.connect = </World/Looks/grey/S.outputs:surface>
        def Shader "S"
        {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor = (0.5, 0.5, 0.5)
            token outputs:surface
        }
    }
    def Material "red"
    {
        token outputs:surface.connect = </World/Looks/red/S.outputs:surface>
        def Shader "S"
        {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor = (1, 0, 0)
            token outputs:surface
        }
    }
}
"#;

/// A USD solid comes in as a part with its own faces: in millimetres, standing where the file has
/// it with Y up turned to Z up, its scale in the part and its lid in its own colour.
#[test]
fn a_usd_solid_comes_in_as_a_part_in_its_place() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let dir = scratch("drum");
    let stage = stage(DRUM).replace("metersPerUnit = 0.001", "metersPerUnit = 0.01").replace("\"Z\"", "\"Y\"");
    let file = write(&dir.join("drum.usda"), stage);
    let mut scene = open(&file);
    scene.make_solids(&kernel, &|_, _, _| true).unwrap();
    let out = dir.join("drum.dwasm");
    let written = assemble::write(&scene, &file, &out).unwrap();
    assert_eq!(written.record["notes"], json!([]), "{:?}", scene.notes);
    let mut doc = AssemblyDocument::open(&out, OpenOptions::default()).unwrap();
    doc.finish_loading();
    let table = doc.table();
    let rows = (1..table.len() as u32).map(soliddraft_assembly::OccurrenceIndex);
    let row = rows.into_iter().find(|r| doc.store().get(table.definition(*r)).kind == DocKind::Part).unwrap();
    assert_eq!(doc.tree_label(row), "Drum");
    // Two times as large, 100 mm along X, its axis along the file's Z, which is -Y here.
    let b = table.bounds(row);
    let (lo, hi) = (DVec3::new(60.0, -60.0, -40.0), DVec3::new(140.0, 0.0, 40.0));
    assert!(b.min.abs_diff_eq(lo, 0.5) && b.max.abs_diff_eq(hi, 0.5), "{b:?}");
    let part = std::fs::read(dir.join("drum.parts/Drum.dwprt")).unwrap();
    let part = soliddraft_model::Document::from_bytes(&part, kernel.clone()).unwrap();
    let body = part.body().unwrap();
    let volume = kernel.mass_properties(body).unwrap().volume.without_mark();
    let expected = std::f64::consts::PI * 40.0 * 40.0 * 60.0;
    assert!((volume - expected).abs() < 1e-3 * expected, "{volume} for {expected}");
    let colours = part.appearance_table(None);
    let faces = kernel.topology(body).unwrap().faces;
    let mut red: Vec<f64> = Vec::new();
    for face in &faces {
        if colours.of(face.id).base_color.g == 0 {
            red.push(face.centroid.z);
        }
    }
    assert_eq!(faces.len(), 3);
    assert!(red.len() == 1 && (red[0] - 60.0).abs() < 1e-6, "the lid alone is red: {red:?}");
    let _ = std::fs::remove_dir_all(dir);
}

fn open(path: &Path) -> Scene {
    read(path, &Options::default()).unwrap()
}

/// A PNG one pixel high.
fn png(pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_raw(pixels.len() as u32, 1, pixels.concat())
        .unwrap()
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// The unit square with texture coordinates.
const QUAD: &str = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n";

/// A URDF of one link with one mesh, textured by each of `textures` in turn.
fn robot(mesh: &str, textures: &[String]) -> String {
    let mut visuals: String = textures
        .iter()
        .enumerate()
        .map(|(i, t)| {
            format!(
                "<visual><geometry><mesh filename=\"{mesh}\"/></geometry>\
                 <material name=\"m{i}\"><texture filename=\"{t}\"/></material></visual>"
            )
        })
        .collect();
    if textures.is_empty() {
        visuals = format!("<visual><geometry><mesh filename=\"{mesh}\"/></geometry></visual>");
    }
    format!("<robot name=\"r\"><link name=\"base\">{visuals}</link></robot>")
}

#[test]
fn a_urdf_takes_no_file_by_a_folder_name_and_keeps_only_images() {
    let top = scratch("urdf-reads");
    let secret = png(&[[1, 2, 3, 255]]);
    write(&top.join("private/key.png"), &secret);
    let bot = top.join("Downloads/bot");
    write(&bot.join("quad.obj"), QUAD);
    write(&bot.join("notes.png"), "TOP-SECRET");
    write(&top.join("shared_pkg/package.xml"), "<package><name>shared</name></package>");
    write(&top.join("shared_pkg/a.png"), png(&[[9, 9, 9, 255]]));
    let name = top.file_name().unwrap().to_str().unwrap();
    let textures =
        [format!("package://{name}/private/key.png"), "notes.png".to_owned(), "package://shared_pkg/a.png".to_owned()];
    let scene = open(&write(&bot.join("r.urdf"), robot("quad.obj", &textures)));
    assert_eq!(scene.images.len(), 1, "{:?}", scene.notes);
    assert!(
        noted(&scene, &format!("{name}/private/key.png")) && noted(&scene, "outside the folder"),
        "{:?}",
        scene.notes
    );
    assert!(noted(&scene, "not images of a type this import keeps are left out: notes.png"), "{:?}", scene.notes);
    assert!(noted(&scene, "from a ROS package, outside the URDF's folder: shared_pkg/a.png"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(top);
}

#[cfg(unix)]
#[test]
fn a_usd_file_opens_through_a_link_from_another_folder() {
    let dir = scratch("usd-link");
    let real = write(&dir.join("store/scene.usda"), stage("def Cube \"c\"\n{\n}"));
    std::fs::create_dir_all(dir.join("open")).unwrap();
    let link = dir.join("open/scene.usda");
    std::os::unix::fs::symlink(real, &link).unwrap();
    assert_eq!(sizes(&open(&link)).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// A UsdPreviewSurface material at `root`/`name`, its surface shader holding `inputs`.
fn preview(root: &str, name: &str, inputs: &str, more: &str) -> String {
    format!(
        "def Material \"{name}\"\n{{\n token outputs:surface.connect = <{root}/{name}/S.outputs:surface>\n \
         def Shader \"S\"\n {{\n uniform token info:id = \"UsdPreviewSurface\"\n {inputs}\n \
         token outputs:surface\n }}\n {more}\n}}\n"
    )
}

/// A mesh of two quads whose first face takes the material at `gold`.
fn two_faces(name: &str, subset: &[u32], material: &str) -> String {
    let faces: Vec<String> = subset.iter().map(u32::to_string).collect();
    format!(
        "def Mesh \"{name}\"\n{{\n uniform token subdivisionScheme = \"none\"\n \
         point3f[] points = [(0,0,0),(1,0,0),(1,1,0),(0,1,0),(2,0,0),(2,1,0)]\n int[] faceVertexCounts = [4,4]\n \
         int[] faceVertexIndices = [0,1,2,3,1,4,5,2]\n \
         def GeomSubset \"some\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n {{\n \
         uniform token elementType = \"face\"\n uniform token familyName = \"materialBind\"\n \
         int[] indices = [{}]\n rel material:binding = <{material}>\n }}\n}}\n",
        faces.join(",")
    )
}

#[test]
fn usd_instances_keep_their_own_material_beside_a_face_subset() {
    let dir = scratch("instances");
    let colour =
        |root: &str, name: &str, c: &str| preview(root, name, &format!("color3f inputs:diffuseColor = {c}"), "");
    let instance = |name: &str, material: &str| {
        format!(
            "def \"{name}\" (instanceable = true\n prepend references = </Proto>\n \
             prepend apiSchemas = [\"MaterialBindingAPI\"])\n {{\n rel material:binding = </World/{material}>\n }}\n"
        )
    };
    let body = [
        colour("/World", "red", "(1, 0, 0)"),
        colour("/World", "blue", "(0, 0, 1)"),
        instance("A", "red"),
        instance("B", "blue"),
    ]
    .concat();
    let proto = format!(
        "class Xform \"Proto\"\n{{\n{}{}}}\n",
        colour("/Proto", "gold", "(1, 1, 0)"),
        two_faces("m", &[0], "/Proto/gold")
    );
    let scene = open(&write(&dir.join("i.usda"), stage(&body) + &proto));
    let faces: Vec<Vec<String>> = scene
        .nodes
        .iter()
        .filter_map(|n| scene.meshes[n.body?.mesh].face_materials.as_ref())
        .map(|f| f.iter().map(|m| scene.materials[m.unwrap()].name.clone()).collect())
        .collect();
    assert_eq!(faces, [["gold", "gold", "red", "red"], ["gold", "gold", "blue", "blue"]]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_urdf_folder_reads_its_meshes_and_materials_and_a_package_reads_its_own() {
    let dir = scratch("urdf-parts");
    let mtl = "newmtl paint\nKd 1 0 0\nmap_Kd t.png\n";
    let red = |robot_dir: &Path, mesh: &str| {
        write(&robot_dir.join("meshes/quad.obj"), format!("mtllib ../materials/q.mtl\nusemtl paint\n{QUAD}"));
        write(&robot_dir.join("materials/q.mtl"), mtl);
        write(&robot_dir.join("materials/t.png"), png(&[[255, 255, 255, 255]]));
        let scene = open(&write(&robot_dir.join("urdf/r.urdf"), robot(mesh, &[])));
        assert_eq!(scene.images.len(), 1, "{:?}", scene.notes);
        assert_eq!(scene.materials[0].base_color[..3], [1.0, 0.0, 0.0]);
        scene
    };
    // No package.xml: the two folders beside urdf/, named; a renamed download too.
    for mesh in ["../meshes/quad.obj", "package://was_named/meshes/quad.obj"] {
        let scene = red(&dir.join("loose"), mesh);
        let note = "beside the URDF's folder: materials/q.mtl, materials/t.png, meshes/quad.obj";
        assert!(noted(&scene, note), "{:?}", scene.notes);
    }
    // In a package, the package's folder.
    write(&dir.join("arm/package.xml"), "<package><name>arm</name></package>");
    let scene = red(&dir.join("arm"), "package://arm/meshes/quad.obj");
    assert!(noted(&scene, "from a ROS package") && noted(&scene, "arm/materials/q.mtl"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(dir);
}

/// A glTF of the unit square with texture coordinates and material 0; `edit` changes the
/// JSON.
fn square(edit: impl FnOnce(&mut Value)) -> String {
    let mut bin = Vec::new();
    let corners: [f32; 20] =
        [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    bin.extend(corners.iter().flat_map(|v| v.to_le_bytes()));
    bin.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()));
    let data = base64::engine::general_purpose::STANDARD.encode(&bin);
    let mut v = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0, "name": "q"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0}]}],
        "buffers": [{"byteLength": bin.len(), "uri": format!("data:application/octet-stream;base64,{data}")}],
        "bufferViews": [{"buffer": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 32},
                        {"buffer": 0, "byteOffset": 80, "byteLength": 12}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2"},
            {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "textures": [{"source": 0}],
        "images": [{"uri": "a.png"}],
    });
    edit(&mut v);
    v.to_string()
}

#[test]
fn look_data_that_cannot_be_read_does_not_refuse_the_file() {
    let dir = scratch("bad-looks");
    let obj = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt nan nan\nvt 0 0\nvt 1 0\nf 1/1 2/2 3/3\n";
    let scene = open(&write(&dir.join("n.obj"), obj));
    assert!(noted(&scene, "texture coordinates that are not numbers"), "{:?}", scene.notes);
    // An embedded image whose view runs past its buffer.
    let text = square(|v| {
        v["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 0, "byteLength": 4096}));
        v["images"] = json!([{"bufferView": 3, "mimeType": "image/png"}]);
    });
    let scene = open(&write(&dir.join("v.gltf"), text));
    assert!(noted(&scene, "damaged or not images"), "{:?}", scene.notes);
    // Draco the file only uses, its stream no Draco at all, beside the plain accessors.
    write(&dir.join("a.png"), png(&[[255; 4]]));
    let draco = |v: &mut Value| {
        v["extensionsUsed"] = json!(["KHR_draco_mesh_compression"]);
        v["meshes"][0]["primitives"][0]["extensions"] =
            json!({"KHR_draco_mesh_compression": {"bufferView": 0, "attributes": {"POSITION": 0}}});
    };
    let scene = open(&write(&dir.join("d.gltf"), square(draco)));
    assert_eq!(scene.meshes[0].triangles.len(), 2);
    assert!(noted(&scene, "read from their plain data"), "{:?}", scene.notes);
    // Required, or with no plain data, it still refuses.
    let required = square(|v| {
        draco(v);
        v["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    });
    let refused = read(&write(&dir.join("r.gltf"), required), &Options::default()).unwrap_err().to_string();
    assert!(refused.contains("does not decode"), "{refused}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_usd_input_fed_by_a_missing_texture_keeps_its_value() {
    let dir = scratch("usd-fallback");
    let material = |name: &str, authored: &str, fallback: &str| {
        let inputs = format!("{authored}color3f inputs:diffuseColor.connect = </World/{name}/T.outputs:rgb>");
        let texture = format!(
            "def Shader \"T\"\n {{\n uniform token info:id = \"UsdUVTexture\"\n asset inputs:file = @./gone.png@\n \
             {fallback}\n float3 outputs:rgb\n }}"
        );
        preview("/World", name, &inputs, &texture)
    };
    let cube = |name: &str| {
        format!(
            "def Cube \"on_{name}\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{{\n \
             rel material:binding = </World/{name}>\n}}\n"
        )
    };
    // A value on the material's interface, and one channel of a texture that is there.
    write(&dir.join("r.png"), png(&[[255, 128, 0, 255]]));
    let shared = preview(
        "/World",
        "shared",
        "color3f inputs:diffuseColor.connect = </World/shared.inputs:tint>\n \
         float inputs:roughness.connect = </World/shared/T.outputs:g>",
        "def Shader \"T\"\n {\n uniform token info:id = \"UsdUVTexture\"\n asset inputs:file = @./r.png@\n \
         float outputs:g\n }\n color3f inputs:tint = (0, 0, 1)",
    );
    let body = [
        material("authored", "color3f inputs:diffuseColor = (1, 0, 0)\n ", ""),
        material("fallback", "", "float4 inputs:fallback = (0, 1, 0, 1)"),
        shared,
        cube("authored"),
        cube("fallback"),
        cube("shared"),
    ]
    .concat();
    let scene = open(&write(&dir.join("m.usda"), stage(&body)));
    let colour = |name: &str| scene.materials.iter().find(|m| m.name == name).unwrap().base_color;
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    assert!(near(colour("authored"), [1.0, 0.0, 0.0, 1.0]), "{:?}", colour("authored"));
    assert!(near(colour("fallback"), [0.0, 1.0, 0.0, 1.0]), "{:?}", colour("fallback"));
    assert!(near(colour("shared"), [0.0, 0.0, 1.0, 1.0]), "{:?}", colour("shared"));
    let roughness = scene.materials.iter().find(|m| m.name == "shared").unwrap().texture(Slot::Roughness);
    assert_eq!(roughness.map(|t| t.channel), Some(Some(Channel::G)));
    let _ = std::fs::remove_dir_all(dir);
}

/// The opacity of each part that has a colour in the assembly written from `source`.
fn opacities(source: &Path, dir: &Path) -> Vec<f32> {
    let out = dir.join("out.dwasm");
    import(source, &out);
    let doc = AssemblyDocument::open(&out, OpenOptions::default()).unwrap();
    doc.placed_occurrences().iter().filter_map(|o| o.colour.as_ref().map(|a| a.opacity)).collect()
}

#[test]
fn a_blended_gltf_shows_its_constant_opacity() {
    let dir = scratch("blend");
    write(&dir.join("a.png"), png(&[[255, 0, 0, 255], [255, 0, 0, 0], [255, 0, 0, 0], [255, 0, 0, 0]]));
    let text = square(|v| v["materials"][0]["alphaMode"] = json!("BLEND"));
    assert_eq!(opacities(&write(&dir.join("d.gltf"), text), &dir), [1.0]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gltf_texture_rotation_turns_as_the_extension_says() {
    let dir = scratch("turned");
    write(&dir.join("a.png"), png(&[[255; 4]]));
    // The extension's own example: this is the lower left quadrant of the image.
    let text = square(|v| {
        v["extensionsUsed"] = json!(["KHR_texture_transform"]);
        v["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] = json!({"KHR_texture_transform":
            {"offset": [0, 1], "rotation": std::f64::consts::FRAC_PI_2, "scale": [0.5, 0.5]}});
    });
    let scene = open(&write(&dir.join("t.gltf"), text));
    // Stored with the origin at the bottom left, so that quadrant is from 0 to a half.
    let uvs = scene.meshes[0].corner_uvs.as_ref().unwrap();
    assert!(uvs.iter().flatten().all(|v| (-1e-6..=0.5 + 1e-6).contains(v)), "{uvs:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_glass_face_subset_over_a_whole_mesh_is_glass() {
    let dir = scratch("glass");
    let body = two_faces("m", &[0, 1], "/World/glass") + &preview("/World", "glass", "float inputs:opacity = 0.2", "");
    assert_eq!(opacities(&write(&dir.join("g.usda"), stage(&body)), &dir), [0.2]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_skipped_is_named() {
    let dir = scratch("named");
    let reader =
        "def Shader \"R\"\n {\n uniform token info:id = \"UsdPrimvarReader_float3\"\n float3 outputs:result\n }";
    let inputs = "color3f inputs:diffuseColor.connect = </World/paint/R.outputs:result>\n \
        float inputs:clearcoat = 1\n float inputs:opacityThreshold = 0.5\n float inputs:ior = 1.5";
    let glass = "def Material \"omni\"\n{\n token outputs:mdl:surface.connect = </World/omni/S.outputs:out>\n \
        def Shader \"S\"\n {\n uniform asset info:mdl:sourceAsset = @OmniPBR.mdl@\n bool inputs:enable_opacity = 1\n \
        bool inputs:enable_emission = 1\n token outputs:out\n }\n}\n";
    let cube = |name: &str| {
        format!(
            "def Cube \"on_{name}\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{{\n \
             rel material:binding = </World/{name}>\n}}\n"
        )
    };
    let body = [preview("/World", "paint", inputs, reader), glass.to_owned(), cube("paint"), cube("omni")].concat();
    // A second root prim, and a material library that is not named: it is read through
    // its bindings.
    let beside = "def Xform \"Fixture\"\n{\n def Cube \"f\"\n {\n }\n}\ndef Scope \"Looks\"\n{\n}\n";
    let scene = open(&write(&dir.join("s.usda"), stage(&body) + beside));
    let notes = scene.notes.join("\n");
    assert!(notes.contains("root prims beside the default prim are not imported: /Fixture"), "{notes}");
    assert!(!notes.contains("/Looks"), "{notes}");
    for what in [
        "paint: diffuseColor (fed by a shader",
        "paint: clearcoat",
        "paint: opacityThreshold",
        "omni: opacity",
        "omni: emission",
    ] {
        assert!(notes.contains(what), "{what}: {notes}");
    }
    assert!(!notes.contains("paint: ior"), "the schema's own value changes nothing: {notes}");
    write(&dir.join("m.mtl"), "newmtl clear\nTr 0.7\n");
    let scene = open(&write(&dir.join("q.obj"), format!("mtllib m.mtl\nusemtl clear\n{QUAD}")));
    assert!(noted(&scene, "MTL settings that are not imported: Tr"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_bump_map_read_as_a_normal_map_is_named() {
    let dir = scratch("bump");
    write(&dir.join("h.png"), png(&[[10, 10, 10, 255], [200, 200, 200, 255]]));
    write(&dir.join("m.mtl"), "newmtl brick\nmap_bump -bm 0.2 h.png\n");
    let scene = open(&write(&dir.join("q.obj"), format!("mtllib m.mtl\nusemtl brick\n{QUAD}")));
    assert!(scene.materials[0].texture(Slot::Normal).is_some());
    assert!(noted(&scene, "read as normal maps, not as height maps, in these materials: brick"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn omnipbr_maps_count_by_their_influence() {
    let dir = scratch("omni");
    write(&dir.join("r.png"), png(&[[128, 128, 128, 255]]));
    let material = |name: &str, influence: &str| {
        format!(
            "def Material \"{name}\"\n{{\n token outputs:mdl:surface.connect = </World/{name}/S.outputs:out>\n \
             def Shader \"S\"\n {{\n uniform asset info:mdl:sourceAsset = @OmniPBR.mdl@\n \
             asset inputs:reflectionroughness_texture = @./r.png@\n {influence}\n token outputs:out\n }}\n}}\n\
             def Cube \"on_{name}\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{{\n \
             rel material:binding = </World/{name}>\n}}\n"
        )
    };
    let body = material("unset", "") + &material("full", "float inputs:reflection_roughness_texture_influence = 1");
    let scene = open(&write(&dir.join("o.usda"), stage(&body)));
    let of = |name: &str| scene.materials.iter().find(|m| m.name == name).unwrap();
    assert!(of("unset").texture(Slot::Roughness).is_none() && of("unset").roughness == 0.5);
    assert!(of("full").texture(Slot::Roughness).is_some() && of("full").roughness == 1.0);
    assert!(noted(&scene, "unset: reflectionroughness_texture (its influence is 0)"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn both_decoders_are_credited() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
    for file in ["NOTICE", "THIRD-PARTY.md"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        for name in ["meshopt-pure", "draco-core"] {
            let (_, rest) = lock.split_once(&format!("name = \"{name}\"\nversion = \"")).unwrap();
            let version = rest.split('"').next().unwrap();
            assert!(text.contains(&format!("{name} {version}")), "{file} does not name {name} {version}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_file_missing_from_a_linked_folder_is_missing_not_outside() {
    let dir = scratch("linked-folder");
    write(&dir.join("real/q.obj"), format!("mtllib gone.mtl\n{QUAD}"));
    std::os::unix::fs::symlink(dir.join("real"), dir.join("alias")).unwrap();
    let scene = open(&dir.join("alias/q.obj"));
    assert!(noted(&scene, "gone.mtl cannot be read"), "{:?}", scene.notes);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_urdf_export_names_the_mirrored_wraps_it_loses() {
    let dir = scratch("mirror");
    write(&dir.join("in/a.png"), png(&[[255, 0, 0, 255]]));
    let texture = "def Shader \"T\"\n {\n uniform token info:id = \"UsdUVTexture\"\n asset inputs:file = @./a.png@\n \
        token inputs:wrapS = \"mirror\"\n float3 outputs:rgb\n }";
    let paint =
        preview("/World", "paint", "color3f inputs:diffuseColor.connect = </World/paint/T.outputs:rgb>", texture);
    let mesh = "def Mesh \"m\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{\n \
        uniform token subdivisionScheme = \"none\"\n point3f[] points = [(0,0,0),(1,0,0),(0,1,0)]\n \
        int[] faceVertexCounts = [3]\n int[] faceVertexIndices = [0,1,2]\n \
        texCoord2f[] primvars:st = [(0,0),(2,0),(0,1)] (interpolation = \"vertex\")\n \
        rel material:binding = </World/paint>\n}\n";
    let out = dir.join("m.dwasm");
    import(&write(&dir.join("in/m.usda"), stage(&(paint + mesh))), &out);
    let mut doc = AssemblyDocument::open(&out, OpenOptions::default()).unwrap();
    doc.finish_loading();
    let (articulation, _) = weigh(|w| export::export_files(&mut doc, &dir.join("m.urdf"), w)).unwrap();
    let notes = articulation.notes.join("\n");
    assert!(notes.contains("cannot mirror a texture past its edge; it repeats instead, for: paint"), "{notes}");
    let _ = std::fs::remove_dir_all(dir);
}
