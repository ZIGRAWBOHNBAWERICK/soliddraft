//! glTF 2.0, binary (`.glb`) or JSON (`.gltf`): the default scene's node tree.
//!
//! glTF is metres with Y up. A node keeps its transform; a mesh of one primitive is the
//! node's body, and a mesh of several gives the node a child per primitive. Morph
//! targets are applied at the node's weights, or else the mesh's. Quantised attributes,
//! meshopt-compressed views and Draco-compressed primitives are decoded. Materials keep
//! their metallic-roughness factors and texture maps; alpha counts only for blended
//! ones, and the record names the meshes whose material masks or blends, as neither is
//! drawn. A file that requires an extension this reader does not know is refused.
//! sand3d writes each joint in the extras of a node that holds what the joint moves
//! (`s3d_joint`): that node's frame is the joint's.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use glam::{DMat4, DVec3};
use gltf::mesh::{Mode, Semantic};
use gltf::texture::WrappingMode;
use serde_json::Value;

use crate::folder::{Folder, Refused, note_unread};
use crate::gltf_data::{Data, draco_values};
use crate::{
    Body, Channel, Format, ImportError, Joint, JointKind, Material, Mesh, Mimic, Scene, Slot, Texture, UpAxis, Wrap,
    srgb, stem,
};

const DRACO: &str = "KHR_draco_mesh_compression";

/// The extensions this reader applies, so a file may require them.
const READ: [&str; 8] = [
    DRACO,
    "EXT_meshopt_compression",
    "KHR_meshopt_compression",
    "KHR_mesh_quantization",
    "KHR_texture_transform",
    "KHR_materials_emissive_strength",
    "KHR_texture_basisu",
    "EXT_texture_webp",
];

/// Extensions that change only the look or add what is not a body: a file that requires
/// one still opens, and the record names it.
fn dispensable(extension: &str) -> bool {
    extension.starts_with("KHR_materials_") || extension == "KHR_lights_punctual"
}

pub(crate) fn read(path: &Path) -> Result<Scene, ImportError> {
    let invalid = |e: &dyn std::fmt::Display| ImportError(format!("{} is not a valid glTF file: {e}", path.display()));
    let bytes = std::fs::read(path).map_err(|e| ImportError(format!("{}: {e}", path.display())))?;
    let (mut json, blob): (Value, Option<Vec<u8>>) = if bytes.starts_with(b"glTF") {
        let glb = gltf::binary::Glb::from_slice(&bytes).map_err(|e| invalid(&e))?;
        (serde_json::from_slice(&glb.json).map_err(|e| invalid(&e))?, glb.bin.map(|b| b.into_owned()))
    } else {
        (serde_json::from_slice(&bytes).map_err(|e| invalid(&e))?, None)
    };
    let names = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect()
    };
    let used: BTreeSet<String> =
        names(&json["extensionsUsed"]).into_iter().chain(names(&json["extensionsRequired"])).collect();
    let unknown: Vec<String> = names(&json["extensionsRequired"])
        .into_iter()
        .filter(|e| !READ.contains(&e.as_str()) && !dispensable(e))
        .collect();
    if !unknown.is_empty() {
        return Err(ImportError(format!(
            "{} requires {}, which this import does not read",
            path.display(),
            unknown.join(", ")
        )));
    }
    let draco_required = names(&json["extensionsRequired"]).iter().any(|e| e == DRACO);
    if let Some(o) = json.as_object_mut() {
        o.remove("extensionsRequired");
    }
    // A texture may name its image only in an extension, for an image type core glTF
    // does not have.
    // `get_mut`, as indexing would add a null "textures" to a file that has none.
    for texture in json.get_mut("textures").and_then(Value::as_array_mut).into_iter().flatten() {
        if texture.get("source").is_none() {
            let source = ["EXT_texture_webp", "KHR_texture_basisu"]
                .iter()
                .find_map(|e| texture["extensions"][e]["source"].as_u64());
            if let Some(source) = source {
                texture["source"] = source.into();
            }
        }
    }
    let draco = Draco { required: draco_required, only: place_draco_accessors(&mut json) };
    let root: gltf::json::Root = serde_json::from_value(json).map_err(|e| invalid(&e))?;
    let document = gltf::Document::from_json(root).map_err(|e| invalid(&e))?;
    let folder = Folder::of(path)?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mut data = Data::load(&document, blob, base, &folder)?;
    let scene_def = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or_else(|| ImportError(format!("{} has no scene", path.display())))?;
    let name = scene_def.name().map(str::to_owned).unwrap_or_else(|| stem(path));
    let mut scene = Scene::new(name, Format::Gltf, 1.0, UpAxis::Y);
    let others: Vec<String> = used
        .iter()
        .filter(|e| !READ.contains(&e.as_str()) && *e != "EXT_mesh_gpu_instancing" && *e != "KHR_lights_punctual")
        .cloned()
        .collect();
    scene.note_each("glTF extensions that are not imported", &others);
    if document.scenes().len() > 1 {
        scene.note("only the default scene is imported");
    }
    if used.contains("EXT_mesh_gpu_instancing") {
        scene.note("EXT_mesh_gpu_instancing instances are not imported; each mesh is shown once, at its node");
    }
    let looks = materials(&mut scene, &document, &mut data)?;
    let mut left = LeftOut::default();
    // Each mesh read once per set of morph weights its nodes give it.
    let mut meshes: HashMap<(usize, Vec<u32>), Vec<Primitive>> = HashMap::new();
    let mut stack: Vec<(gltf::Node<'_>, usize)> =
        scene_def.nodes().collect::<Vec<_>>().into_iter().rev().map(|n| (n, 0)).collect();
    while let Some((node, parent)) = stack.pop() {
        let local = DMat4::from_cols_array_2d(&node.transform().matrix().map(|c| c.map(f64::from)));
        let label = node.name().map(str::to_owned).unwrap_or_else(|| format!("node {}", node.index()));
        let me = scene.add(parent, label.clone(), format!("nodes[{}]", node.index()), local);
        if let Some(mesh) = node.mesh() {
            let weights: Vec<f32> = node.weights().or(mesh.weights()).unwrap_or_default().to_vec();
            let key = (mesh.index(), weights.iter().map(|w| w.to_bits()).collect());
            let bodies = match meshes.get(&key) {
                Some(b) => b.clone(),
                None => {
                    let b = read_mesh(&mut scene, &document, &mut data, &mesh, &weights, &looks, &draco, &mut left)?;
                    meshes.insert(key, b.clone());
                    b
                }
            };
            match bodies.as_slice() {
                [] => {}
                [(m, material)] => scene.nodes[me].body = Some(Body { mesh: *m, material: *material }),
                many => {
                    for (k, (m, material)) in many.iter().enumerate() {
                        let c = scene.add(
                            me,
                            format!("{label} {}", k + 1),
                            format!("nodes[{}] primitive {k}", node.index()),
                            DMat4::IDENTITY,
                        );
                        scene.nodes[c].body = Some(Body { mesh: *m, material: *material });
                    }
                }
            }
        }
        if node.skin().is_some() {
            scene.note("skins are not imported; skinned meshes are shown at rest");
        }
        if node.camera().is_some() {
            left.cameras.push(label.clone());
        }
        if node.extension_value("KHR_lights_punctual").is_some() {
            left.lights.push(label.clone());
        }
        if let Some(extras) = node.extras() {
            joint(&mut scene, extras.get(), parent, me, local);
        }
        stack.extend(node.children().collect::<Vec<_>>().into_iter().rev().map(|c| (c, me)));
    }
    scene.note_each("cameras are not imported", &left.cameras);
    scene.note_each("lights are not imported", &left.lights);
    scene.note_each("vertex colours are not imported", &left.colours);
    scene.note_each("points and lines are not imported", &left.lines);
    scene.note_each("primitives with no positions are not imported", &left.empty);
    scene.note_each("Draco data that does not decode is left out; these are read from their plain data", &left.plain);
    scene
        .note_each("alphaMode MASK is not applied; these meshes are shown opaque, whatever their cutoff", &left.masked);
    scene
        .note_each("alphaMode BLEND is shown as the material's constant opacity, without texture alpha", &left.blended);
    let animations: Vec<String> = document
        .animations()
        .map(|a| a.name().map_or_else(|| format!("animation {}", a.index()), str::to_owned))
        .collect();
    scene.note_each("animations are not imported; the scene is shown at its rest pose", &animations);
    Ok(scene)
}

/// What says whether a primitive's Draco data may be passed over.
struct Draco {
    /// The file requires the extension.
    required: bool,
    /// The accessors with no data but the Draco stream.
    only: HashSet<usize>,
}

/// An accessor a Draco primitive fills has no buffer view, which the `gltf` crate's
/// validation refuses. It is pointed at the compressed data, which is never read through
/// it: its values come out of the Draco mesh. Returns the accessors so pointed.
fn place_draco_accessors(json: &mut Value) -> HashSet<usize> {
    let mut filled = Vec::new();
    for mesh in json["meshes"].as_array().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            let ext = &primitive["extensions"][DRACO];
            let Some(view) = ext["bufferView"].as_u64() else { continue };
            let attributes = ext["attributes"].as_object().into_iter().flatten();
            let accessors = attributes.map(|(name, _)| &primitive["attributes"][name]).chain([&primitive["indices"]]);
            filled.extend(accessors.filter_map(Value::as_u64).map(|a| (a, view)));
        }
    }
    let mut placed = HashSet::new();
    let Some(accessors) = json.get_mut("accessors").and_then(Value::as_array_mut) else { return placed };
    for (accessor, view) in filled {
        let Ok(i) = usize::try_from(accessor) else { continue };
        if let Some(accessor) = accessors.get_mut(i).and_then(Value::as_object_mut)
            && !accessor.contains_key("bufferView")
        {
            accessor.insert("bufferView".into(), view.into());
            placed.insert(i);
        }
    }
    placed
}

/// What the walk leaves out, by name.
#[derive(Default)]
struct LeftOut {
    cameras: Vec<String>,
    lights: Vec<String>,
    colours: Vec<String>,
    lines: Vec<String>,
    empty: Vec<String>,
    masked: Vec<String>,
    blended: Vec<String>,
    plain: Vec<String>,
}

fn once(list: &mut Vec<String>, name: &str) {
    if !list.iter().any(|n| n == name) {
        list.push(name.to_owned());
    }
}

/// A primitive's mesh and material, as indices into the scene.
type Primitive = (usize, Option<usize>);

/// Where a material's textures sit on a primitive: which set of coordinates, moved how.
#[derive(Clone, Copy, PartialEq)]
struct Placement {
    set: u32,
    offset: [f32; 2],
    rotation: f32,
    scale: [f32; 2],
}

impl Placement {
    /// A coordinate as the texture reads it, its origin moved to the bottom left.
    fn place(&self, u: f64, v: f64) -> [f64; 2] {
        let (u, v) = (u * f64::from(self.scale[0]), v * f64::from(self.scale[1]));
        let (sin, cos) = f64::from(self.rotation).sin_cos();
        // KHR_texture_transform's rotation matrix: the image turns counter-clockwise, v
        // running down it.
        let (u, v) = (cos * u + sin * v, cos * v - sin * u);
        [u + f64::from(self.offset[0]), 1.0 - (v + f64::from(self.offset[1]))]
    }
}

/// One texture reference of a material.
struct Map<'a> {
    slot: Slot,
    channel: Option<Channel>,
    texture: gltf::Texture<'a>,
    at: Placement,
}

/// A `KHR_texture_transform` on a normal or occlusion texture.
fn moved(set: u32, ext: Option<&Value>) -> Placement {
    let pair = |v: &Value, or: f32| [0, 1].map(|k| v[k].as_f64().map_or(or, |x| x as f32));
    match ext {
        None => Placement { set, offset: [0.0; 2], rotation: 0.0, scale: [1.0; 2] },
        Some(t) => Placement {
            set: t["texCoord"].as_u64().map_or(set, |s| s as u32),
            offset: pair(&t["offset"], 0.0),
            rotation: t["rotation"].as_f64().unwrap_or(0.0) as f32,
            scale: pair(&t["scale"], 1.0),
        },
    }
}

fn of_info<'a>(slot: Slot, channel: Option<Channel>, info: &gltf::texture::Info<'a>) -> Map<'a> {
    let at = match info.texture_transform() {
        None => moved(info.tex_coord(), None),
        Some(t) => Placement {
            set: t.tex_coord().unwrap_or(info.tex_coord()),
            offset: t.offset(),
            rotation: t.rotation(),
            scale: t.scale(),
        },
    };
    Map { slot, channel, texture: info.texture(), at }
}

/// Every material, in the file's order, with its textures; where each one's textures
/// sit, for those that have any.
fn materials(
    scene: &mut Scene,
    document: &gltf::Document,
    data: &mut Data<'_>,
) -> Result<Vec<Option<Placement>>, ImportError> {
    let mut placements = Vec::new();
    let mut images: HashMap<usize, Option<u32>> = HashMap::new();
    let mut unread = Vec::new();
    let mut moved_apart = Vec::new();
    let mut scaled = Vec::new();
    for m in document.materials() {
        let pbr = m.pbr_metallic_roughness();
        let [r, g, b, a] = pbr.base_color_factor().map(f64::from);
        // Alpha is coverage only when the material blends. A mask cuts away whatever
        // falls below its cutoff, which a mesh reference does not draw: it is shown
        // opaque, and the record names its meshes.
        let blend = m.alpha_mode() == gltf::material::AlphaMode::Blend;
        let name = m.name().map(str::to_owned).unwrap_or_else(|| format!("material {}", m.index().unwrap_or(0)));
        let strength = f64::from(m.emissive_strength().unwrap_or(1.0));
        let mut material = Material::plain(
            name.clone(),
            [srgb(r), srgb(g), srgb(b), if blend { a } else { 1.0 }],
            f64::from(pbr.metallic_factor()),
            f64::from(pbr.roughness_factor()),
        );
        material.emissive = m.emissive_factor().map(|c| srgb(f64::from(c) * strength));
        material.textured = pbr.base_color_texture().is_some();
        let mut maps = Vec::new();
        if let Some(t) = pbr.base_color_texture() {
            maps.push(of_info(Slot::BaseColor, None, &t));
            if blend {
                maps.push(of_info(Slot::Opacity, Some(Channel::A), &t));
            }
        }
        if let Some(t) = pbr.metallic_roughness_texture() {
            maps.push(of_info(Slot::Metallic, Some(Channel::B), &t));
            maps.push(of_info(Slot::Roughness, Some(Channel::G), &t));
        }
        if let Some(t) = m.normal_texture() {
            if t.scale() != 1.0 {
                once(&mut scaled, &name);
            }
            let at = moved(t.tex_coord(), t.extension_value("KHR_texture_transform"));
            maps.push(Map { slot: Slot::Normal, channel: None, texture: t.texture(), at });
        }
        if let Some(t) = m.occlusion_texture() {
            if t.strength() != 1.0 {
                once(&mut scaled, &name);
            }
            let at = moved(t.tex_coord(), t.extension_value("KHR_texture_transform"));
            maps.push(Map { slot: Slot::Occlusion, channel: Some(Channel::R), texture: t.texture(), at });
        }
        if let Some(t) = m.emissive_texture() {
            maps.push(of_info(Slot::Emissive, None, &t));
        }
        let first = maps.first().map(|m| m.at);
        for map in maps {
            // One set of coordinates a mesh: a texture placed differently is left out.
            if Some(map.at) != first {
                once(&mut moved_apart, &name);
                continue;
            }
            let index = map.texture.source().index();
            let image = match images.get(&index) {
                Some(i) => *i,
                None => {
                    let i = image(scene, data, &map.texture.source(), &mut unread);
                    images.insert(index, i);
                    i
                }
            };
            let Some(image) = image else { continue };
            let sampler = map.texture.sampler();
            let wrap = [sampler.wrap_s(), sampler.wrap_t()].map(|w| match w {
                WrappingMode::Repeat => Wrap::Repeat,
                WrappingMode::ClampToEdge => Wrap::Clamp,
                WrappingMode::MirroredRepeat => Wrap::Mirror,
            });
            material.textures.push(Texture { slot: map.slot, image, channel: map.channel, wrap });
        }
        placements.push(first.filter(|_| !material.textures.is_empty()));
        scene.materials.push(material);
    }
    note_unread(scene, "textures", &unread);
    scene.note_each(
        "textures on their own texture coordinates or transform are not imported, in these materials",
        &moved_apart,
    );
    scene.note_each("normal map and occlusion strengths are not imported, in these materials", &scaled);
    Ok(placements)
}

/// An image's bytes as a scene image; `None`, named in `unread`, when it cannot be read.
fn image(
    scene: &mut Scene,
    data: &mut Data<'_>,
    image: &gltf::Image<'_>,
    unread: &mut Vec<(Refused, String)>,
) -> Option<u32> {
    let label = image.name().map(str::to_owned);
    let (name, bytes) = match image.source() {
        gltf::image::Source::Uri { uri, .. } => {
            let file = if uri.starts_with("data:") { None } else { Some(uri.to_owned()) };
            let name = label.or_else(|| file.clone()).unwrap_or_else(|| "texture".into());
            match data.texture(uri) {
                Ok(bytes) => (file.unwrap_or(name), bytes),
                Err(refused) => {
                    unread.push(refused);
                    return None;
                }
            }
        }
        gltf::image::Source::View { view, .. } => {
            let name = label.unwrap_or_else(|| format!("texture {}", image.index()));
            // A texture is only the look: one that cannot be read does not refuse the file.
            let Ok(bytes) = data.view(&view) else {
                unread.push((Refused::Unreadable, name));
                return None;
            };
            (name, bytes.to_vec())
        }
    };
    let added = scene.add_image(&name, bytes);
    if added.is_none() {
        unread.push((Refused::Unreadable, name));
    }
    added
}

/// The meshes of each triangle primitive of `mesh` with its morph targets applied at
/// `weights`, with their materials.
#[allow(clippy::too_many_arguments)]
fn read_mesh(
    scene: &mut Scene,
    document: &gltf::Document,
    data: &mut Data<'_>,
    mesh: &gltf::Mesh<'_>,
    weights: &[f32],
    looks: &[Option<Placement>],
    optional: &Draco,
    left: &mut LeftOut,
) -> Result<Vec<Primitive>, ImportError> {
    let name = mesh.name().map(str::to_owned).unwrap_or_else(|| format!("mesh {}", mesh.index()));
    let mut out = Vec::new();
    for primitive in mesh.primitives() {
        let part =
            if mesh.primitives().len() == 1 { name.clone() } else { format!("{name} {}", primitive.index() + 1) };
        let Some(position) = primitive.get(&Semantic::Positions) else {
            once(&mut left.empty, &part);
            continue;
        };
        let draco = match primitive.extension_value(DRACO) {
            Some(ext) => match data.draco(document, ext) {
                Ok(mesh) => Some((ext, mesh)),
                // A file that only uses Draco keeps the same data plain beside it.
                Err(e) => {
                    let mut accessors = primitive.attributes().map(|(_, a)| a).chain(primitive.indices());
                    if optional.required || accessors.any(|a| optional.only.contains(&a.index())) {
                        return Err(e);
                    }
                    once(&mut left.plain, &part);
                    None
                }
            },
            None => None,
        };
        // An attribute's values: from the Draco mesh when it holds them.
        let attribute = |data: &mut Data<'_>, semantic: &Semantic, accessor: &gltf::Accessor<'_>| {
            let key = semantic.to_string();
            match &draco {
                Some((ext, mesh)) if ext["attributes"][&key].is_u64() => {
                    draco_values(mesh, ext["attributes"][&key].as_u64().unwrap_or_default(), accessor)
                }
                _ => data.values(accessor),
            }
        };
        let vectors = |values: Vec<f64>| -> Vec<DVec3> {
            values.as_chunks::<3>().0.iter().map(|p| DVec3::from_array(*p)).collect()
        };
        if crate::gltf_data::width(position.dimensions()) != 3 {
            return Err(ImportError(format!("mesh {name} has positions that are not points")));
        }
        let mut positions = vectors(attribute(data, &Semantic::Positions, &position)?);
        let mut normals = match primitive.get(&Semantic::Normals) {
            Some(a) => Some(vectors(attribute(data, &Semantic::Normals, &a)?)),
            None => None,
        };
        for (k, target) in primitive.morph_targets().enumerate() {
            let w = f64::from(weights.get(k).copied().unwrap_or(0.0));
            if w == 0.0 {
                continue;
            }
            if let Some(a) = target.positions() {
                for (p, d) in positions.iter_mut().zip(vectors(data.values(&a)?)) {
                    *p += w * d;
                }
            }
            if let (Some(a), Some(normals)) = (target.normals(), &mut normals) {
                for (n, d) in normals.iter_mut().zip(vectors(data.values(&a)?)) {
                    *n += w * d;
                }
            }
        }
        if primitive.get(&Semantic::Colors(0)).is_some() {
            once(&mut left.colours, &part);
        }
        let material = primitive.material().index();
        let place = material.and_then(|m| looks.get(m).copied().flatten());
        let mut uvs: Option<Vec<[f64; 2]>> = None;
        if let Some(place) = place {
            let semantic = Semantic::TexCoords(place.set);
            if let Some(a) = primitive.get(&semantic) {
                let values = attribute(data, &semantic, &a)?;
                uvs = Some(values.as_chunks::<2>().0.iter().map(|[u, v]| place.place(*u, *v)).collect());
            }
        }
        let indices: Vec<u32> = match (&draco, primitive.indices()) {
            (Some((_, mesh)), _) => {
                (0..mesh.num_faces()).flat_map(|f| mesh.face(draco_core::FaceIndex(f as u32)).map(|p| p.0)).collect()
            }
            (None, Some(a)) => data.values(&a)?.into_iter().map(|v| v as u32).collect(),
            (None, None) => (0..positions.len() as u32).collect(),
        };
        let mode = if draco.is_some() { Mode::Triangles } else { primitive.mode() };
        let triangles: Vec<[u32; 3]> = match mode {
            Mode::Triangles => indices.as_chunks::<3>().0.to_vec(),
            Mode::TriangleStrip => (2..indices.len())
                .map(|i| {
                    if i % 2 == 0 {
                        [indices[i - 2], indices[i - 1], indices[i]]
                    } else {
                        [indices[i - 1], indices[i - 2], indices[i]]
                    }
                })
                .collect(),
            Mode::TriangleFan => (2..indices.len()).map(|i| [indices[0], indices[i - 1], indices[i]]).collect(),
            _ => {
                once(&mut left.lines, &part);
                continue;
            }
        };
        if triangles.iter().flatten().any(|i| *i as usize >= positions.len()) {
            return Err(ImportError(format!("mesh {name} has an index past its points")));
        }
        let corner_normals = normals.map(|normals| {
            triangles
                .iter()
                .flat_map(|t| t.map(|i| normals.get(i as usize).copied().unwrap_or(DVec3::Z).normalize_or(DVec3::Z)))
                .collect()
        });
        let corner_uvs = uvs.map(|uvs| {
            triangles.iter().flat_map(|t| t.map(|i| uvs.get(i as usize).copied().unwrap_or_default())).collect()
        });
        let m =
            scene.add_mesh(Mesh { name: part, positions, triangles, corner_normals, corner_uvs, face_materials: None });
        match primitive.material().alpha_mode() {
            gltf::material::AlphaMode::Mask => once(&mut left.masked, &scene.meshes[m].name),
            gltf::material::AlphaMode::Blend => once(&mut left.blended, &scene.meshes[m].name),
            gltf::material::AlphaMode::Opaque => {}
        }
        out.push((m, material));
    }
    Ok(out)
}

/// The joint sand3d writes in a node's extras: `{"s3d_joint": {"name", "type", "axis",
/// "lower", "upper", "mimic"}}`, in metres and radians, its axis in the node's frame.
fn joint(scene: &mut Scene, extras: &str, parent: usize, node: usize, frame: DMat4) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(extras) else { return };
    let j = &value["s3d_joint"];
    if !j.is_object() {
        return;
    }
    let kind = match j["type"].as_str() {
        Some("revolute") => JointKind::Revolute,
        Some("continuous") => JointKind::Continuous,
        Some("prismatic") => JointKind::Prismatic,
        Some("fixed") => JointKind::Fixed,
        Some("floating") => JointKind::Floating,
        Some("planar") => JointKind::Planar,
        Some("spherical") => JointKind::Spherical,
        _ => JointKind::Other,
    };
    let axis = j["axis"]
        .as_array()
        .filter(|a| a.len() == 3)
        .map(|a| DVec3::new(a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0), a[2].as_f64().unwrap_or(0.0)))
        .unwrap_or(DVec3::Z)
        .normalize_or_zero();
    let turn = matches!(kind, JointKind::Revolute | JointKind::Continuous);
    let limits = match (j["lower"].as_f64(), j["upper"].as_f64()) {
        (Some(lo), Some(hi)) if turn => Some([lo.to_degrees(), hi.to_degrees()]),
        (Some(lo), Some(hi)) => Some([lo, hi]),
        _ => None,
    };
    let mimic = j["mimic"].as_object().and_then(|m| {
        Some(Mimic {
            joint: m.get("joint")?.as_str()?.to_owned(),
            multiplier: m.get("multiplier").and_then(serde_json::Value::as_f64).unwrap_or(1.0),
            offset: m
                .get("offset")
                .and_then(serde_json::Value::as_f64)
                .map(|o| if turn { o.to_degrees() } else { o })
                .unwrap_or(0.0),
        })
    });
    let name = j["name"].as_str().map(str::to_owned).unwrap_or_else(|| scene.nodes[node].name.clone());
    scene.joints.push(Joint { name, kind, parent, child: node, frame, axis, limits, mimic });
}
