//! Compressed glTF, materials and textures through import and export, USD references and
//! payloads, files outside the opened folder, and B-rep prims.

use std::path::{Path, PathBuf};

use glam::DVec3;
use soliddraft_assembly::reference_mesh::MeshDocument;
use soliddraft_assembly::surface::Slot;
use soliddraft_assembly::{AssemblyDocument, OpenOptions};
use soliddraft_scene::{BrepValues, Options, Scene, assemble, export, read};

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
    export::export(&mut doc, &usd).unwrap();
    let again = dir.join("again.dwasm");
    let scene = import(&usd, &again);
    assert!(scene.notes.is_empty(), "{:?}", scene.notes);
    check(&again);
    // And URDF, as an OBJ with its MTL: a part per material, the image with it.
    let urdf = dir.join("urdf/two.urdf");
    std::fs::create_dir_all(urdf.parent().unwrap()).unwrap();
    export::export(&mut doc, &urdf).unwrap();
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
    let dir = scratch("brep");
    let body = "def Xform \"Moved\"\n{\n double3 xformOp:translate = (5, 0, 0)\n uniform token[] xformOpOrder = [\"xformOp:translate\"]\n \
        def BrepArray \"Solid\" (prepend apiSchemas = [\"BrepPointAPI:vertexPoint\"])\n {\n \
        uniform double[] brep:intersectTol3d = [0.001]\n uniform point3d[] brep:vertexPoint:point:position = [(0, 0, 0), (1, 2, 3)]\n \
        uniform token[] face:surfaceType = [\"BrepSurfacePlaneAPI\"]\n uniform int2[] edge:vertexIndices = [(0, 1)]\n \
        uniform uint[] loop:edgeuseCount = [4]\n }\n}\n\
        def Camera \"Eye\"\n{\n}\ndef SphereLight \"Lamp\"\n{\n}\ndef Points \"Dust\"\n{\n}\ndef Cube \"Kept\"\n{\n}\n";
    let scene = read(&write(&dir.join("brep.usda"), stage(body)), &Options::default()).unwrap();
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
    for what in ["/World/Moved/Solid. Coming soon", "/World/Eye", "/World/Lamp", "/World/Dust"] {
        assert!(noted(&scene, what), "{what}: {:?}", scene.notes);
    }
    // With nothing to show, the refusal says what was there.
    let only = stage("def BrepArray \"Solid\"\n{\n}");
    let refused = read(&write(&dir.join("only.usda"), only), &Options::default()).unwrap_err().to_string();
    assert!(refused.contains("no mesh bodies") && refused.contains("BrepArray"), "{refused}");
    let _ = std::fs::remove_dir_all(dir);
}
