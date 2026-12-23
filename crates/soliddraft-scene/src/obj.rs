//! Wavefront OBJ: a node per object, with the MTL file's colours and texture maps.
//! Lines, points, free-form curves and surfaces, and vertex colours are not read, and
//! say so.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use glam::{DMat4, DVec3};

use crate::folder::{Folder, Refused, note_unread};
use crate::{
    Body, Channel, Format, ImportError, Material, Mesh, Origin, Scene, Slot, Texture, UpAxis, Wrap, header_hints, stem,
    triangulate,
};

/// The objects of a file, each with its material.
pub(crate) type Objects = Vec<(Mesh, Option<Material>)>;

/// The objects of an OBJ file in the file's units, each with its material. Images and
/// notes on what is not read go into `scene`. Polygons are cut by ear clipping
/// ([`triangulate`]), not by the loader's fan, so concave faces keep their notches.
pub(crate) fn objects(scene: &mut Scene, folder: &Folder, path: &Path) -> Result<Objects, ImportError> {
    let options = tobj::LoadOptions { triangulate: false, single_index: true, ignore_points: true, ignore_lines: true };
    let text = std::fs::read(path).map_err(|e| ImportError(format!("{}: {e}", path.display())))?;
    let base = path.parent().unwrap_or(Path::new("."));
    // A missing or broken MTL file leaves the objects without colour, not the import.
    let libraries: RefCell<Vec<Library>> = RefCell::default();
    let unread: RefCell<Vec<String>> = RefCell::default();
    let loader = |name: &Path| -> tobj::MTLLoadResult {
        let name = name.to_string_lossy().into_owned();
        let what = format!("the material library {name}");
        let empty = || Ok((Vec::new(), Default::default()));
        match folder.read(base, &name) {
            Ok(bytes) => {
                let Ok(read) = tobj::load_mtl_buf(&mut bytes.as_slice()) else {
                    unread.borrow_mut().push(format!("{what} cannot be read; its objects come in without colour"));
                    return empty();
                };
                let dir = base.join(&name).parent().map(Path::to_path_buf).unwrap_or_else(|| base.to_path_buf());
                libraries.borrow_mut().push(Library { dir, extras: extras(&String::from_utf8_lossy(&bytes)) });
                Ok(read)
            }
            Err(refused) => {
                unread.borrow_mut().push(match refused {
                    Refused::Missing | Refused::Unreadable => {
                        format!("{what} cannot be read; its objects come in without colour")
                    }
                    Refused::Outside => refused.words(&what),
                });
                empty()
            }
        }
    };
    let (models, materials) = tobj::load_obj_buf(&mut text.as_slice(), &options, loader)
        .map_err(|e| ImportError(format!("{} is not a valid OBJ file: {e}", path.display())))?;
    // What the loader passes over without a word.
    for line in String::from_utf8_lossy(&text).lines() {
        match line.split_whitespace().next() {
            Some("l" | "p") => scene.note("lines and points are not imported"),
            Some("cstype" | "curv" | "curv2" | "surf") => scene.note("free-form curves and surfaces are not imported"),
            _ => {}
        }
    }
    for note in unread.into_inner() {
        scene.note(note);
    }
    let materials = materials.unwrap_or_default();
    let libraries = libraries.into_inner();
    let mut read: HashMap<usize, (Material, Option<Placement>)> = HashMap::new();
    let mut skipped = BTreeSet::new();
    let mut moved = Vec::new();
    let mut unreadable = Vec::new();
    let mut bumps = Vec::new();
    let mut out = Vec::new();
    let mut crossed = 0;
    let mut coloured = Vec::new();
    for model in models {
        let m = &model.mesh;
        let positions: Vec<DVec3> = m
            .positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| DVec3::new(f64::from(p[0]), f64::from(p[1]), f64::from(p[2])))
            .collect();
        if m.indices.iter().any(|i| *i as usize >= positions.len()) {
            return Err(ImportError(format!(
                "object {} of {} has an index past its points",
                model.name,
                path.display()
            )));
        }
        // No arities means every face is a triangle.
        let counts: Vec<usize> = if m.face_arities.is_empty() {
            vec![3; m.indices.len() / 3]
        } else {
            m.face_arities.iter().map(|a| *a as usize).collect()
        };
        let (triangles, corners, bad) = triangulate(&positions, &counts, &m.indices, false).ok_or_else(|| {
            ImportError(format!("object {} of {} has fewer indices than its faces need", model.name, path.display()))
        })?;
        crossed += bad;
        let corner_normals = (m.normals.len() == m.positions.len() && !m.normals.is_empty()).then(|| {
            corners
                .iter()
                .flat_map(|t| {
                    t.map(|c| {
                        let k = m.indices[c] as usize * 3;
                        DVec3::new(f64::from(m.normals[k]), f64::from(m.normals[k + 1]), f64::from(m.normals[k + 2]))
                    })
                })
                .collect()
        });
        if !m.vertex_color.is_empty() {
            coloured.push(model.name.clone());
        }
        let material = m.material_id.and_then(|i| materials.get(i).map(|mtl| (i, mtl))).map(|(i, mtl)| {
            read.entry(i)
                .or_insert_with(|| {
                    let found = libraries.iter().rev().find_map(|l| Some((l, l.extras.get(&mtl.name)?)));
                    let mut left = LeftOut {
                        skipped: &mut skipped,
                        moved: &mut moved,
                        unreadable: &mut unreadable,
                        bumps: &mut bumps,
                    };
                    material(scene, folder, mtl, found, &mut left)
                })
                .clone()
        });
        let place = material.as_ref().and_then(|(_, place)| *place);
        // Kept without a map too: a URDF material may put its texture on the mesh.
        let place = place.unwrap_or(Placement { scale: [1.0; 2], offset: [0.0; 2] });
        let corner_uvs = (!m.texcoords.is_empty() && m.texcoords.len() / 2 == positions.len()).then(|| {
            corners
                .iter()
                .flat_map(|t| {
                    t.map(|c| {
                        let k = m.indices[c] as usize * 2;
                        place.place(f64::from(m.texcoords[k]), f64::from(m.texcoords[k + 1]))
                    })
                })
                .collect()
        });
        let mesh =
            Mesh { name: model.name.clone(), positions, triangles, corner_normals, corner_uvs, face_materials: None };
        out.push((mesh, material.map(|(m, _)| m)));
    }
    if !coloured.is_empty() {
        scene.note_each("vertex colours are not imported", &coloured);
    }
    if crossed > 0 {
        scene.note("polygons that cross themselves or have no area are split into fans from their first corner");
    }
    scene.note_each("MTL settings that are not imported", &skipped.into_iter().collect::<Vec<_>>());
    scene.note_each("texture maps with their own offset or scale are not imported, in these materials", &moved);
    note_unread(scene, "textures", &unreadable);
    scene.note_each("map_Bump and bump maps are read as normal maps, not as height maps, in these materials", &bumps);
    Ok(out)
}

/// What an MTL file says beyond what the loader keeps.
struct Library {
    /// The folder its texture names are relative to.
    dir: std::path::PathBuf,
    extras: HashMap<String, Vec<(String, String)>>,
}

/// Each material's statements, by material name.
fn extras(text: &str) -> HashMap<String, Vec<(String, String)>> {
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut current = None;
    for line in text.lines() {
        let line = line.trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if key == "newmtl" {
            current = Some(rest.trim().to_owned());
        } else if let Some(name) = &current
            && !key.is_empty()
            && !key.starts_with('#')
        {
            out.entry(name.clone()).or_default().push((key.to_owned(), rest.trim().to_owned()));
        }
    }
    out
}

/// Where a material's maps sit: a scale and offset of the coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    scale: [f64; 2],
    offset: [f64; 2],
}

impl Placement {
    fn place(&self, u: f64, v: f64) -> [f64; 2] {
        [u * self.scale[0] + self.offset[0], v * self.scale[1] + self.offset[1]]
    }
}

/// A map statement: its file, after the options.
struct Map {
    file: String,
    at: Placement,
    wrap: Wrap,
    channel: Option<Channel>,
}

fn map(rest: &str) -> Map {
    let mut at = Placement { scale: [1.0; 2], offset: [0.0; 2] };
    let (mut wrap, mut channel) = (Wrap::Repeat, None);
    let words: Vec<&str> = rest.split_whitespace().collect();
    let mut i = 0;
    while i + 1 < words.len() && words[i].starts_with('-') {
        let option = words[i];
        i += 1;
        let numbers = words[i..words.len() - 1].iter().map_while(|w| w.parse::<f64>().ok()).take(3).collect::<Vec<_>>();
        match option {
            "-s" | "-o" | "-t" => {
                let pair = [0, 1].map(|k| numbers.get(k).copied());
                if option == "-s" {
                    at.scale = pair.map(|v| v.unwrap_or(1.0));
                } else if option == "-o" {
                    at.offset = pair.map(|v| v.unwrap_or(0.0));
                }
                i += numbers.len();
            }
            "-mm" => i += 2,
            "-clamp" => {
                if words[i] == "on" {
                    wrap = Wrap::Clamp;
                }
                i += 1;
            }
            "-imfchan" => {
                channel = match words[i] {
                    "r" => Some(Channel::R),
                    "g" => Some(Channel::G),
                    "b" => Some(Channel::B),
                    "m" => Some(Channel::A),
                    _ => None,
                };
                i += 1;
            }
            _ => i += 1,
        }
    }
    Map { file: words.get(i..).unwrap_or_default().join(" "), at, wrap, channel }
}

/// What reading the materials notes.
struct LeftOut<'a> {
    /// Settings not imported.
    skipped: &'a mut BTreeSet<String>,
    /// Materials with maps placed apart from the rest.
    moved: &'a mut Vec<String>,
    /// Maps not read.
    unreadable: &'a mut Vec<(Refused, String)>,
    /// Materials with a bump map, read as a normal map.
    bumps: &'a mut Vec<String>,
}

/// An MTL material, with the maps and factors its statements name, and where its maps
/// sit when it has any.
fn material(
    scene: &mut Scene,
    folder: &Folder,
    mtl: &tobj::Material,
    found: Option<(&Library, &Vec<(String, String)>)>,
    left: &mut LeftOut<'_>,
) -> (Material, Option<Placement>) {
    let d = mtl.diffuse.unwrap_or([0.8, 0.8, 0.8]);
    let mut material = Material::plain(
        mtl.name.clone(),
        [f64::from(d[0]), f64::from(d[1]), f64::from(d[2]), f64::from(mtl.dissolve.unwrap_or(1.0))],
        0.0,
        0.5,
    );
    material.textured = mtl.diffuse_texture.is_some();
    let mut first = None;
    let Some((library, statements)) = found else { return (material, None) };
    for (key, rest) in statements {
        let numbers: Vec<f64> = rest.split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let slot = match key.as_str() {
            "Kd" | "d" => continue,
            // The loader reads `d`, the same value the other way round, but not `Tr`.
            "Tr" if statements.iter().any(|(k, _)| k == "d") => continue,
            "Ke" => {
                if let [r, g, b] = numbers[..] {
                    material.emissive = [r, g, b].map(|c| c.clamp(0.0, 1.0));
                }
                continue;
            }
            "Pr" => {
                material.roughness = numbers.first().copied().unwrap_or(0.5).clamp(0.0, 1.0);
                continue;
            }
            "Pm" => {
                material.metallic = numbers.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
                continue;
            }
            "map_Kd" => Slot::BaseColor,
            "map_d" => Slot::Opacity,
            "map_Pr" => Slot::Roughness,
            "map_Pm" => Slot::Metallic,
            "map_Ke" => Slot::Emissive,
            "norm" | "map_Bump" | "map_bump" | "bump" => Slot::Normal,
            other => {
                left.skipped.insert(other.to_owned());
                continue;
            }
        };
        let map = map(rest);
        if first.is_some_and(|at| at != map.at) {
            if !left.moved.contains(&mtl.name) {
                left.moved.push(mtl.name.clone());
            }
            continue;
        }
        let image = folder
            .read(&library.dir, &map.file)
            .and_then(|bytes| scene.add_image(&map.file, bytes).ok_or(Refused::Unreadable));
        match image {
            Ok(image) => {
                first = Some(map.at);
                if matches!(key.as_str(), "map_Bump" | "map_bump" | "bump") && !left.bumps.contains(&mtl.name) {
                    left.bumps.push(mtl.name.clone());
                }
                let one_value = matches!(slot, Slot::Opacity | Slot::Roughness | Slot::Metallic);
                let channel = map.channel.or(one_value.then_some(Channel::R)).filter(|_| one_value);
                material.textures.push(Texture { slot, image, channel, wrap: [map.wrap; 2] });
            }
            Err(refused) => left.unreadable.push((refused, map.file)),
        }
    }
    (material, first)
}

pub(crate) fn read(path: &Path) -> Result<Scene, ImportError> {
    let text = std::fs::read(path).map_err(|e| ImportError(format!("{}: {e}", path.display())))?;
    let header: String = String::from_utf8_lossy(&text)
        .lines()
        .take_while(|l| l.trim_start().starts_with('#') || l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let (units, up) = header_hints(&header);
    let mut scene = Scene::new(stem(path), Format::Obj, units.unwrap_or(0.001), up.unwrap_or(UpAxis::Y));
    scene.units_from = if units.is_some() { Origin::Header } else { Origin::Default };
    scene.up_from = if up.is_some() { Origin::Header } else { Origin::Default };
    let folder = Folder::of(path)?;
    let objects = objects(&mut scene, &folder, path)?;
    for (i, (mesh, material)) in objects.into_iter().enumerate() {
        if mesh.triangles.is_empty() {
            continue;
        }
        let name = if mesh.name.is_empty() { format!("object {}", i + 1) } else { mesh.name.clone() };
        let material = material.map(|m| {
            scene.materials.push(m);
            scene.materials.len() - 1
        });
        let node = scene.add(0, name.clone(), format!("o {name}"), DMat4::IDENTITY);
        let mesh = scene.add_mesh(mesh);
        scene.nodes[node].body = Some(Body { mesh, material });
    }
    Ok(scene)
}
