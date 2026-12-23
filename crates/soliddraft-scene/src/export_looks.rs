//! The materials and textures an export carries: UsdPreviewSurface materials for
//! OpenUSD, and OBJ meshes with MTL files for URDF.

use std::fmt::Write as _;
use std::path::Path;

use soliddraft_assembly::AssemblyDocument;
use soliddraft_assembly::store::DefinitionIndex;
use soliddraft_materials::Appearance;

use crate::export::{Articulation, ExportMesh, Files, num, safe};
use crate::shown::linear;
use crate::{Channel, Image, Material, Slot, Texture, Wrap};

/// The materials and images of an export, gathered as the links are.
#[derive(Default)]
pub(crate) struct Looks {
    pub materials: Vec<Material>,
    pub images: Vec<Image>,
}

impl Looks {
    fn add(&mut self, material: Material) -> usize {
        match self.materials.iter().position(|m| *m == material) {
            Some(i) => i,
            None => {
                self.materials.push(material);
                self.materials.len() - 1
            }
        }
    }

    /// The material of a component's colour.
    pub(crate) fn appearance(&mut self, a: &Appearance) -> usize {
        let unit = |v: u8| f64::from(v) / 255.0;
        let mut material = Material::plain(
            a.name.clone(),
            [unit(a.base_color.r), unit(a.base_color.g), unit(a.base_color.b), f64::from(a.opacity)],
            f64::from(a.metallic),
            f64::from(a.roughness),
        );
        material.emissive = [unit(a.emissive.r), unit(a.emissive.g), unit(a.emissive.b)];
        self.add(material)
    }
}

/// Gives `mesh` the surface its mesh reference file keeps, and returns the appearance id
/// the import put on its component. A file with no surface changes nothing.
pub(crate) fn mesh_surface(
    doc: &AssemblyDocument,
    definition: DefinitionIndex,
    mesh: &mut ExportMesh,
    looks: &mut Looks,
) -> Result<Option<String>, String> {
    let reference = doc.mesh_reference(definition)?;
    let Some(surface) = reference.surface else { return Ok(None) };
    let display = &reference.mesh;
    mesh.positions = display.positions.iter().map(|p| glam::Vec3::from_array(*p).as_dvec3()).collect();
    mesh.triangles = display.indices.as_chunks::<3>().0.to_vec();
    mesh.uvs = surface.uvs.clone();
    let materials: Vec<usize> = surface
        .materials
        .iter()
        .map(|m| {
            let mut material = m.clone();
            for t in &mut material.textures {
                let image = &surface.images[t.image as usize];
                let at = looks.images.iter().position(|i| i == image).unwrap_or_else(|| {
                    looks.images.push(image.clone());
                    looks.images.len() - 1
                });
                t.image = at as u32;
            }
            looks.add(material)
        })
        .collect();
    mesh.faces = display
        .faces
        .iter()
        .zip(&surface.faces)
        .map(|(face, m)| (face.first, face.count, m.map(|m| materials[m as usize])))
        .collect();
    Ok(surface.colour)
}

fn image_file(a: &Articulation, image: u32) -> String {
    let i = &a.images[image as usize];
    format!("{}_{image}.{}", safe(&i.name), i.extension())
}

/// Where material `m` is in a layer whose materials are under `looks`.
pub(crate) fn material_path(a: &Articulation, looks: &str, m: usize) -> String {
    format!("{looks}/m{m}_{}", safe(&a.materials[m].name))
}

fn triple(c: [f64; 3]) -> String {
    format!("({}, {}, {})", num(c[0]), num(c[1]), num(c[2]))
}

fn wrap_token(w: Wrap) -> &'static str {
    match w {
        Wrap::Repeat => "repeat",
        Wrap::Clamp => "clamp",
        Wrap::Mirror => "mirror",
    }
}

fn channel_name(c: Option<Channel>) -> &'static str {
    match c {
        Some(Channel::G) => "g",
        Some(Channel::B) => "b",
        Some(Channel::A) => "a",
        _ => "r",
    }
}

/// The preview surface input a slot drives, its type, its texture node and the node's
/// output.
fn input(t: &Texture) -> (&'static str, &'static str, &'static str, &'static str) {
    let one = channel_name(t.channel);
    match t.slot {
        Slot::BaseColor => ("diffuseColor", "color3f", "base_color", "rgb"),
        Slot::Emissive => ("emissiveColor", "color3f", "emissive", "rgb"),
        Slot::Normal => ("normal", "normal3f", "normal_map", "rgb"),
        Slot::Opacity => ("opacity", "float", "opacity_map", one),
        Slot::Metallic => ("metallic", "float", "metallic_map", one),
        Slot::Roughness => ("roughness", "float", "roughness_map", one),
        Slot::Occlusion => ("occlusion", "float", "occlusion_map", one),
    }
}

fn usd_material(x: &mut String, a: &Articulation, looks: &str, m: usize, textures: &str) {
    let material = &a.materials[m];
    let at = material_path(a, looks, m);
    let name = at.rsplit('/').next().unwrap_or_default();
    let _ = writeln!(x, "        def Material \"{name}\"\n        {{");
    let _ = writeln!(x, "            token outputs:surface.connect = <{at}/surface.outputs:surface>");
    let _ = writeln!(x, "            def Shader \"surface\"\n            {{");
    let _ = writeln!(x, "                uniform token info:id = \"UsdPreviewSurface\"");
    let [r, g, b, opacity] = material.base_color;
    let base = [linear(r), linear(g), linear(b)];
    let emissive = material.emissive.map(linear);
    let constant = |slot: Slot| material.texture(slot).is_none();
    if constant(Slot::BaseColor) {
        let _ = writeln!(x, "                color3f inputs:diffuseColor = {}", triple(base));
    }
    for (slot, field, value) in [
        (Slot::Metallic, "metallic", material.metallic),
        (Slot::Roughness, "roughness", material.roughness),
        (Slot::Opacity, "opacity", opacity),
    ] {
        if constant(slot) {
            let _ = writeln!(x, "                float inputs:{field} = {}", num(value));
        }
    }
    if constant(Slot::Emissive) && emissive != [0.0; 3] {
        let _ = writeln!(x, "                color3f inputs:emissiveColor = {}", triple(emissive));
    }
    for t in &material.textures {
        let (field, kind, node, output) = input(t);
        let _ = writeln!(x, "                {kind} inputs:{field}.connect = <{at}/{node}.outputs:{output}>");
    }
    let _ = writeln!(x, "                token outputs:surface\n            }}");
    if !material.textures.is_empty() {
        let _ = writeln!(
            x,
            "            def Shader \"st\"\n            {{\n                uniform token info:id = \
             \"UsdPrimvarReader_float2\"\n                string inputs:varname = \"st\"\n                \
             float2 outputs:result\n            }}"
        );
    }
    for t in &material.textures {
        let (_, _, node, output) = input(t);
        let colour = matches!(t.slot, Slot::BaseColor | Slot::Emissive);
        // The factor on a texture is the node's scale, in linear light for a colour.
        let scale = match t.slot {
            Slot::BaseColor => [base[0], base[1], base[2], opacity],
            Slot::Emissive => [emissive[0], emissive[1], emissive[2], 1.0],
            Slot::Metallic => [material.metallic; 4],
            Slot::Roughness => [material.roughness; 4],
            Slot::Opacity => [opacity; 4],
            Slot::Normal => [2.0, 2.0, 2.0, 1.0],
            Slot::Occlusion => [1.0; 4],
        };
        let bias = if t.slot == Slot::Normal { "(-1, -1, -1, 0)" } else { "(0, 0, 0, 0)" };
        let _ = writeln!(x, "            def Shader \"{node}\"\n            {{");
        let _ = writeln!(x, "                uniform token info:id = \"UsdUVTexture\"");
        let _ = writeln!(x, "                asset inputs:file = @./{textures}/{}@", image_file(a, t.image));
        let _ = writeln!(x, "                float2 inputs:st.connect = <{at}/st.outputs:result>");
        let _ = writeln!(x, "                token inputs:wrapS = \"{}\"", wrap_token(t.wrap[0]));
        let _ = writeln!(x, "                token inputs:wrapT = \"{}\"", wrap_token(t.wrap[1]));
        let _ =
            writeln!(x, "                token inputs:sourceColorSpace = \"{}\"", if colour { "sRGB" } else { "raw" });
        let _ = writeln!(
            x,
            "                float4 inputs:scale = ({}, {}, {}, {})",
            num(scale[0]),
            num(scale[1]),
            num(scale[2]),
            num(scale[3])
        );
        let _ = writeln!(x, "                float4 inputs:bias = {bias}");
        let kind = if output == "rgb" { "float3" } else { "float" };
        let _ = writeln!(x, "                {kind} outputs:{output}\n            }}");
    }
    let _ = writeln!(x, "        }}");
}

/// The materials of the export as a scope under the layer's root prim, which this closes
/// after: the text goes just before the root's closing brace.
pub(crate) fn usd_looks(a: &Articulation, scope: &str, looks: &str, textures: &str) -> String {
    let mut x = String::new();
    if a.materials.is_empty() {
        return x;
    }
    let _ = writeln!(x, "    def Scope \"{scope}\"\n    {{");
    for m in 0..a.materials.len() {
        usd_material(&mut x, a, looks, m, textures);
    }
    let _ = writeln!(x, "    }}");
    x
}

/// An OpenUSD export's files: the texture images in a `<name>_textures` folder and the
/// layer, last.
pub(crate) fn usda_files(a: &Articulation, path: &Path, layer: impl FnOnce(&str) -> String) -> Files {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("robot");
    let textures = format!("{}_textures", safe(stem));
    let mut files: Files =
        (0..a.images.len()).map(|i| (dir.join(&textures).join(image_file(a, i as u32)), image_bytes(a, i))).collect();
    files.push((path.to_path_buf(), layer(&textures).into_bytes()));
    files
}

fn image_bytes(a: &Articulation, i: usize) -> Vec<u8> {
    a.images[i].data.to_vec()
}

/// Whether a mesh's own materials need more than a URDF colour: a texture, or several
/// materials.
pub(crate) fn needs_obj(a: &Articulation, mesh: &ExportMesh) -> bool {
    mesh.faces.len() > 1 || mesh.faces.iter().filter_map(|f| f.2).any(|m| !a.materials[m].textures.is_empty())
}

/// A mesh with its materials as `<name>.obj`, `<name>.mtl` and the images they use, in
/// millimetres.
pub(crate) fn obj_files(a: &Articulation, mesh: &ExportMesh, dir: &Path) -> Files {
    let mut obj = String::new();
    let _ = writeln!(obj, "# SolidDraft; millimetres\nmtllib {}.mtl\no {}", mesh.name, mesh.name);
    for p in &mesh.positions {
        let _ = writeln!(obj, "v {} {} {}", num(p.x), num(p.y), num(p.z));
    }
    for [u, v] in &mesh.uvs {
        let _ = writeln!(obj, "vt {} {}", num(f64::from(*u)), num(f64::from(*v)));
    }
    let mut used = Vec::new();
    let mut images = Vec::new();
    for &(first, count, material) in &mesh.faces {
        let _ = writeln!(obj, "usemtl {}", material.map_or_else(|| "plain".to_owned(), |m| format!("m{m}")));
        used.extend(material);
        for t in &mesh.triangles[first as usize..(first + count) as usize] {
            let corners = t.map(|i| {
                let i = i + 1;
                if mesh.uvs.is_empty() { format!("{i}") } else { format!("{i}/{i}") }
            });
            let _ = writeln!(obj, "f {}", corners.join(" "));
        }
    }
    used.sort_unstable();
    used.dedup();
    let mut mtl = String::new();
    if mesh.faces.iter().any(|f| f.2.is_none()) {
        let _ = writeln!(mtl, "newmtl plain\nKd 0.8 0.8 0.8");
    }
    for m in used {
        let material = &a.materials[m];
        let [r, g, b, opacity] = material.base_color;
        let _ = writeln!(mtl, "newmtl m{m}\nKd {} {} {}\nd {}", num(r), num(g), num(b), num(opacity));
        let _ = writeln!(mtl, "Pr {}\nPm {}", num(material.roughness), num(material.metallic));
        let [r, g, b] = material.emissive;
        if material.emissive != [0.0; 3] {
            let _ = writeln!(mtl, "Ke {} {} {}", num(r), num(g), num(b));
        }
        for t in &material.textures {
            let (word, channel) = match t.slot {
                Slot::BaseColor => ("map_Kd", false),
                Slot::Opacity => ("map_d", true),
                Slot::Metallic => ("map_Pm", true),
                Slot::Roughness => ("map_Pr", true),
                Slot::Emissive => ("map_Ke", false),
                Slot::Normal => ("norm", false),
                Slot::Occlusion => continue,
            };
            let mut options = String::new();
            if t.wrap.contains(&Wrap::Clamp) {
                options.push_str(" -clamp on");
            }
            if channel {
                // MTL names alpha "m", for matte.
                let name = if t.channel == Some(Channel::A) { "m" } else { channel_name(t.channel) };
                let _ = write!(options, " -imfchan {name}");
            }
            let _ = writeln!(mtl, "{word}{options} {}", image_file(a, t.image));
            images.push(t.image);
        }
    }
    images.sort_unstable();
    images.dedup();
    let mut files: Files =
        images.into_iter().map(|i| (dir.join(image_file(a, i)), image_bytes(a, i as usize))).collect();
    files.push((dir.join(format!("{}.mtl", mesh.name)), mtl.into_bytes()));
    files.push((dir.join(format!("{}.obj", mesh.name)), obj.into_bytes()));
    files
}
