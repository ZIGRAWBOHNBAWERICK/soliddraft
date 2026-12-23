//! URDF: links nested by their joints, each link's visuals inside it.
//!
//! The root link is the scene's root: its visuals sit directly under the robot. Every
//! other link is a node at its joint's origin in its parent link, and every visual a node
//! at its own origin in its link. Meshes are OBJ or STL files beside the URDF, in metres
//! like the URDF, scaled by the visual's `scale`; a visual whose mesh is missing or in
//! another format is left out with a note. A file is read from the URDF's folder and
//! below, or from the ROS package the URDF is in, which the record then says. Collision
//! geometry, inertia, transmissions and simulator tags are not geometry: they are left
//! out, and the record names them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use glam::{DMat4, DQuat, DVec3, EulerRot};

use crate::folder::{Folder, Refused, note_unread};
use crate::{
    Body, Format, ImportError, Joint, JointKind, Material, Mimic, Scene, Slot, Texture, UpAxis, Wrap, obj, shapes, stl,
};

/// Where the files a URDF names are.
struct Files<'a> {
    base: &'a Path,
    folder: Folder,
    /// Names read from the ROS package, outside the URDF's folder.
    from_package: Vec<String>,
    /// Textures that were not read.
    textures: Vec<(Refused, String)>,
}

/// The frame of a URDF origin: `xyz` then roll, pitch, yaw about the fixed axes.
fn pose(p: &urdf_rs::Pose) -> DMat4 {
    let [x, y, z] = p.xyz.0;
    let [roll, pitch, yaw] = p.rpy.0;
    DMat4::from_rotation_translation(DQuat::from_euler(EulerRot::ZYX, yaw, pitch, roll), DVec3::new(x, y, z))
}

pub(crate) fn read(path: &Path) -> Result<Scene, ImportError> {
    let text = std::fs::read_to_string(path).map_err(|e| ImportError(format!("{}: {e}", path.display())))?;
    if text.contains("xmlns:xacro") {
        return Err(ImportError(format!("{} is a xacro file; expand it to URDF with xacro first", path.display())));
    }
    let robot = urdf_rs::read_from_string(&text)
        .map_err(|e| ImportError(format!("{} is not a valid URDF file: {e}", path.display())))?;
    let name = if robot.name.is_empty() { crate::stem(path) } else { robot.name.clone() };
    let mut scene = Scene::new(name, Format::Urdf, 1.0, UpAxis::Z);
    let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut files = Files { base, folder: Folder::of(path)?, from_package: Vec::new(), textures: Vec::new() };
    let left: Vec<String> =
        ["inertial", "transmission", "gazebo", "sensor", "safety_controller", "calibration", "dynamics"]
            .iter()
            .filter(|tag| {
                text.match_indices(&format!("<{tag}")).any(|(at, open)| {
                    text[at + open.len()..].starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace())
                })
            })
            .map(|tag| (*tag).to_owned())
            .collect();
    scene.note_each("URDF elements that are not imported", &left);
    let named: HashMap<&str, &urdf_rs::Material> = robot.materials.iter().map(|m| (m.name.as_str(), m)).collect();
    let children: HashMap<&str, Vec<&urdf_rs::Joint>> = robot.joints.iter().fold(HashMap::new(), |mut map, j| {
        map.entry(j.parent.link.as_str()).or_default().push(j);
        map
    });
    let is_child: std::collections::HashSet<&str> = robot.joints.iter().map(|j| j.child.link.as_str()).collect();
    let roots: Vec<&urdf_rs::Link> = robot.links.iter().filter(|l| !is_child.contains(l.name.as_str())).collect();
    let links: HashMap<&str, &urdf_rs::Link> = robot.links.iter().map(|l| (l.name.as_str(), l)).collect();
    let mut cache: HashMap<PathBuf, Option<Vec<Loaded>>> = HashMap::new();
    let mut node_of: HashMap<String, usize> = HashMap::new();
    // One root link merges into the robot; several sit side by side under it.
    let mut stack: Vec<(&urdf_rs::Link, usize)> = Vec::new();
    match roots.as_slice() {
        [one] => {
            scene.nodes[0].source = format!("link {}", one.name);
            node_of.insert(one.name.clone(), 0);
            stack.push((one, 0));
        }
        many => {
            for l in many {
                let n = scene.add(0, l.name.clone(), format!("link {}", l.name), DMat4::IDENTITY);
                node_of.insert(l.name.clone(), n);
                stack.push((l, n));
            }
        }
    }
    while let Some((link, node)) = stack.pop() {
        for (i, visual) in link.visual.iter().enumerate() {
            let label = visual.name.clone().unwrap_or_else(|| {
                if link.visual.len() == 1 { link.name.clone() } else { format!("{} visual {}", link.name, i + 1) }
            });
            let material = visual.material.as_ref().and_then(|m| material(&mut scene, &mut files, m, &named));
            let v =
                scene.add(node, label.clone(), format!("link {} visual {}", link.name, i + 1), pose(&visual.origin));
            match &visual.geometry {
                urdf_rs::Geometry::Mesh { filename, scale } => {
                    let file = match resolve(&mut files, filename) {
                        Ok(file) => file,
                        Err(refused) => {
                            scene.note(refused.words(&format!("the mesh {filename} of link {}", link.name)));
                            continue;
                        }
                    };
                    let loaded = match cache.get(&file) {
                        Some(l) => l.clone(),
                        None => {
                            let l = load(&mut scene, &files.folder, &file)?;
                            cache.insert(file.clone(), l.clone());
                            l
                        }
                    };
                    let Some(loaded) = loaded else {
                        scene.note(format!(
                            "the mesh {filename} of link {} is in a format URDF import does not read (it reads OBJ \
                             and STL); it is left out",
                            link.name
                        ));
                        continue;
                    };
                    if let Some(s) = scale {
                        scene.nodes[v].local *= DMat4::from_scale(DVec3::from_array(s.0));
                    }
                    match loaded.as_slice() {
                        [(mesh, own)] => scene.nodes[v].body = Some(Body { mesh: *mesh, material: material.or(*own) }),
                        many => {
                            for (k, (mesh, own)) in many.iter().enumerate() {
                                let part = scene.meshes[*mesh].name.clone();
                                let name = if part.is_empty() { format!("{label} {}", k + 1) } else { part };
                                let c = scene.add(v, name, format!("{} object {}", filename, k + 1), DMat4::IDENTITY);
                                scene.nodes[c].body = Some(Body { mesh: *mesh, material: material.or(*own) });
                            }
                        }
                    }
                }
                urdf_rs::Geometry::Box { size } => {
                    let mesh = scene.add_mesh(shapes::cuboid(&label, DVec3::from_array(size.0)));
                    scene.nodes[v].body = Some(Body { mesh, material });
                }
                urdf_rs::Geometry::Cylinder { radius, length } => {
                    let mesh = scene.add_mesh(shapes::cylinder(&label, *radius, *length));
                    scene.nodes[v].body = Some(Body { mesh, material });
                }
                urdf_rs::Geometry::Sphere { radius } => {
                    let mesh = scene.add_mesh(shapes::sphere(&label, *radius));
                    scene.nodes[v].body = Some(Body { mesh, material });
                }
                urdf_rs::Geometry::Capsule { radius, length } => {
                    scene.note("capsules are shown as cylinders of the same length and radius");
                    let mesh = scene.add_mesh(shapes::cylinder(&label, *radius, length + 2.0 * radius));
                    scene.nodes[v].body = Some(Body { mesh, material });
                }
            }
        }
        if !link.collision.is_empty() {
            scene.note("collision geometry is not imported");
        }
        // Child links are numbered in file order and pushed the other way, so they pop in
        // file order too.
        let mut next = Vec::new();
        for joint in children.get(link.name.as_str()).into_iter().flatten() {
            let Some(child) = links.get(joint.child.link.as_str()) else {
                return Err(ImportError(format!(
                    "joint {} moves link {}, which is not in the file",
                    joint.name, joint.child.link
                )));
            };
            if node_of.contains_key(&child.name) {
                return Err(ImportError(format!("link {} has two parents; a URDF is a tree", child.name)));
            }
            let c = scene.add(node, child.name.clone(), format!("link {}", child.name), pose(&joint.origin));
            node_of.insert(child.name.clone(), c);
            next.push((*child, c));
        }
        stack.extend(next.into_iter().rev());
    }
    if node_of.len() < robot.links.len() {
        scene.note("links that no joint reaches from the root were left out");
    }
    for joint in &robot.joints {
        let (Some(&parent), Some(&child)) = (node_of.get(&joint.parent.link), node_of.get(&joint.child.link)) else {
            continue;
        };
        let kind = match joint.joint_type {
            urdf_rs::JointType::Revolute => JointKind::Revolute,
            urdf_rs::JointType::Continuous => JointKind::Continuous,
            urdf_rs::JointType::Prismatic => JointKind::Prismatic,
            urdf_rs::JointType::Fixed => JointKind::Fixed,
            urdf_rs::JointType::Floating => JointKind::Floating,
            urdf_rs::JointType::Planar => JointKind::Planar,
            urdf_rs::JointType::Spherical => JointKind::Spherical,
        };
        let limits = match kind {
            JointKind::Revolute => Some([joint.limit.lower.to_degrees(), joint.limit.upper.to_degrees()]),
            JointKind::Prismatic => {
                let limits = [joint.limit.lower, joint.limit.upper];
                (limits != [f64::NEG_INFINITY, f64::INFINITY]).then_some(limits)
            }
            _ => None,
        };
        let mimic = joint.mimic.as_ref().map(|m| {
            let offset = m.offset.unwrap_or(0.0);
            Mimic {
                joint: m.joint.clone(),
                multiplier: m.multiplier.unwrap_or(1.0),
                offset: if kind == JointKind::Prismatic { offset } else { offset.to_degrees() },
            }
        });
        scene.joints.push(Joint {
            name: joint.name.clone(),
            kind,
            parent,
            child,
            frame: scene.nodes[child].local,
            axis: DVec3::from_array(joint.axis.xyz.0).normalize_or_zero(),
            limits,
            mimic,
        });
    }
    note_unread(&mut scene, "textures", &files.textures);
    scene.note_each("files read from the robot's ROS package, outside the URDF's folder", &files.from_package);
    Ok(scene)
}

/// A visual's material: its own colour and texture, or those of the robot's material of
/// that name.
fn material(
    scene: &mut Scene,
    files: &mut Files<'_>,
    m: &urdf_rs::Material,
    named: &HashMap<&str, &urdf_rs::Material>,
) -> Option<usize> {
    let shared = named.get(m.name.as_str());
    let color = m.color.as_ref().or_else(|| shared.and_then(|n| n.color.as_ref()));
    let texture = m.texture.as_ref().or_else(|| shared.and_then(|n| n.texture.as_ref()));
    if color.is_none() && texture.is_none() {
        return None;
    }
    let color = color.map_or([1.0; 4], |c| c.rgba.0);
    let mut material = Material::plain(m.name.clone(), color, 0.0, 0.5);
    material.textured = texture.is_some();
    if let Some(t) = texture {
        match resolve(files, &t.filename).and_then(|file| std::fs::read(file).map_err(|_| Refused::Missing)) {
            Ok(bytes) => {
                let image = scene.add_image(&t.filename, bytes);
                let slot = Slot::BaseColor;
                material.textures.push(Texture { slot, image, channel: None, wrap: [Wrap::Repeat; 2] });
            }
            Err(refused) => files.textures.push((refused, t.filename.clone())),
        }
    }
    // A texture that cannot be read, with no colour beside it, leaves the mesh its own.
    let bare = m.color.is_none() && shared.and_then(|n| n.color.as_ref()).is_none() && material.textures.is_empty();
    (!bare).then(|| scene.add_material(material))
}

/// A mesh a visual's file holds, and the material the file gives it, as scene indices.
type Loaded = (usize, Option<usize>);

/// Loads a mesh file a visual names: its meshes, each with the material its file gives;
/// `None` for a format this import does not read.
fn load(scene: &mut Scene, folder: &Folder, file: &Path) -> Result<Option<Vec<Loaded>>, ImportError> {
    match crate::Format::of_path(file) {
        Some(Format::Obj) => {
            // A mesh from the ROS package reads its own materials beside itself.
            let folder = if folder.allow(file).is_ok() { folder.clone() } else { Folder::of(file)? };
            Ok(Some(
                obj::objects(scene, &folder, file)?
                    .into_iter()
                    .filter(|(m, _)| !m.triangles.is_empty())
                    .map(|(mesh, material)| {
                        let material = material.map(|m| {
                            scene.materials.push(m);
                            scene.materials.len() - 1
                        });
                        (scene.add_mesh(mesh), material)
                    })
                    .collect(),
            ))
        }
        Some(Format::Stl) => {
            let (meshes, _, notes) = stl::solids(file)?;
            for n in notes {
                scene.note(n);
            }
            Ok(Some(
                meshes.into_iter().filter(|m| !m.triangles.is_empty()).map(|m| (scene.add_mesh(m), None)).collect(),
            ))
        }
        _ => Ok(None),
    }
}

/// Where a URDF file name points: relative to the URDF, a `file://` path, or a
/// `package://` path found in a folder of that package's name above the URDF. Outside the
/// URDF's folder, only a file of a ROS package is read: the package named, or the one
/// the URDF is in.
fn resolve(files: &mut Files<'_>, filename: &str) -> Result<PathBuf, Refused> {
    let base = files.base.canonicalize().map_err(|_| Refused::Missing)?;
    // Each file the name could mean, with the package folder that holds it.
    let mut candidates: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let own = base.ancestors().find(|d| d.join("package.xml").is_file()).map(Path::to_path_buf);
    if let Some(rest) = filename.strip_prefix("file://") {
        candidates.push((PathBuf::from(rest), own));
    } else if let Some(rest) = filename.strip_prefix("package://") {
        let (package, inner) = rest.split_once('/').ok_or(Refused::Missing)?;
        for d in base.ancestors() {
            let named = |dir: &Path| {
                (dir.join("package.xml").is_file() || dir.file_name().and_then(|n| n.to_str()) == Some(package))
                    .then(|| dir.to_path_buf())
            };
            candidates.push((d.join(package).join(inner), named(&d.join(package))));
            candidates.push((d.join(inner), named(d)));
        }
    } else {
        candidates.push((base.join(filename), own));
    }
    let mut refused = Refused::Missing;
    for (candidate, package) in candidates {
        match files.folder.allow(&candidate) {
            Ok(real) => return Ok(real),
            Err(Refused::Missing) => {}
            Err(Refused::Outside) => {
                let real = candidate.canonicalize().ok().filter(|r| r.is_file());
                let within =
                    |p: &PathBuf| p.canonicalize().is_ok_and(|p| real.as_ref().is_some_and(|r| r.starts_with(p)));
                if package.as_ref().is_some_and(within)
                    && let Some(real) = real
                {
                    if !files.from_package.iter().any(|f| f == filename) {
                        files.from_package.push(filename.to_owned());
                    }
                    return Ok(real);
                }
                refused = Refused::Outside;
            }
        }
    }
    Err(refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_turn_about_fixed_axes_in_roll_pitch_yaw_order() {
        let p = urdf_rs::Pose {
            xyz: urdf_rs::Vec3([1.0, 2.0, 3.0]),
            rpy: urdf_rs::Vec3([0.0, 0.0, std::f64::consts::FRAC_PI_2]),
        };
        let m = pose(&p);
        assert!(m.transform_vector3(DVec3::X).abs_diff_eq(DVec3::Y, 1e-12));
        assert!(m.transform_point3(DVec3::ZERO).abs_diff_eq(DVec3::new(1.0, 2.0, 3.0), 1e-12));
        let p = urdf_rs::Pose {
            xyz: urdf_rs::Vec3([0.0; 3]),
            rpy: urdf_rs::Vec3([std::f64::consts::FRAC_PI_2, 0.0, std::f64::consts::FRAC_PI_2]),
        };
        // Roll first about X, then yaw about Z: Y goes to Z, then stays.
        assert!(pose(&p).transform_vector3(DVec3::Y).abs_diff_eq(DVec3::Z, 1e-12));
    }
}
