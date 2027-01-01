//! OpenUSD (`.usd`, `.usda`, `.usdc`, `.usdz`): the composed stage under its default prim.
//!
//! The stage is composed by the `openusd` crate (references, payloads, variants,
//! instancing), which reads only files in the folder of the opened one. A file it cannot
//! find and references that loop are named in the record. Every imageable prim under the
//! default prim is a node at its local transform; meshes and the cube, sphere and
//! cylinder shapes are bodies. Material bindings, a mesh's and its face subsets',
//! resolve to UsdPreviewSurface or OmniPBR materials with their textures. UsdPhysics
//! joints become joints between the nodes of their two bodies; one with no body0 hangs
//! from the root at its frame in the stage's world. B-rep prims are read into plain
//! arrays ([`crate::BrepArray`]), with their materials. Stage units and up axis come
//! from the root layer's `metersPerUnit` and `upAxis`, or USD's fallbacks of
//! centimetres and Y up.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use glam::{DMat4, DQuat, DVec3};
use openusd::sdf;
use openusd::usd::{self, Prim, Stage};
use openusd::vt::Value;
use openusd_schemas::geom::XformCache;

use crate::folder::{Folder, Refused, note_unread};
use crate::subdivide::{self, Boundary, Control, Scheme};
use crate::usd_files::Confined;
use crate::usd_look::{self, Coordinates, Textures};
use crate::{
    Body, BrepArray, BrepValues, Format, ImportError, Joint, JointKind, Material, Mesh, Mimic, Origin, Scene,
    SubdivisionCage, UpAxis, shapes, srgb, triangulate,
};

thread_local! {
    /// The time code every attribute is read at: the stage's start time code, which is
    /// the default value wherever an attribute has no time samples.
    static TIME: Cell<f64> = const { Cell::new(0.0) };
}

fn time() -> usd::TimeCode {
    usd::TimeCode::new(TIME.get())
}

fn err(path: &Path, e: impl std::fmt::Display) -> ImportError {
    ImportError(format!("{}: {e}", path.display()))
}

pub(crate) fn read(path: &Path) -> Result<Scene, ImportError> {
    let file = path.to_str().ok_or_else(|| ImportError(format!("{} is not a UTF-8 path", path.display())))?;
    let files = Confined::new(Folder::of(path)?, path);
    let stage = Stage::builder()
        .schema_registry(openusd_schemas::schema_registry())
        .resolver(files.clone())
        .open(file)
        .map_err(|e| ImportError(format!("{} is not a USD file this import reads: {e}", path.display())))?;
    let root_path = sdf::Path::abs_root();
    let mpu = stage.field::<Value>(root_path.clone(), "metersPerUnit").ok().flatten().as_ref().and_then(float);
    let up =
        stage.field::<Value>(root_path.clone(), "upAxis").ok().flatten().as_ref().and_then(token).and_then(|t| match t
            .as_str()
        {
            "Y" => Some(UpAxis::Y),
            "Z" => Some(UpAxis::Z),
            _ => None,
        });
    let pseudo = stage.prim(root_path).map_err(|e| err(path, e))?;
    let mut beside = Vec::new();
    let top: Vec<Prim> = match stage.default_prim() {
        Some(name) => {
            let default = stage.prim(format!("/{}", name.as_str())).map_err(|e| err(path, e))?;
            let others = pseudo.children().map_err(|e| err(path, e))?;
            beside.extend(
                others
                    .iter()
                    .filter(|p| p.path() != default.path() && more_than_materials(p))
                    .map(|p| p.path().to_string()),
            );
            vec![default]
        }
        None => pseudo.children().map_err(|e| err(path, e))?,
    };
    let name = match top.as_slice() {
        [one] => one.path().name().unwrap_or_default().to_owned(),
        _ => crate::stem(path),
    };
    let mut scene = Scene::new(name, Format::Usd, mpu.filter(|m| *m > 0.0).unwrap_or(0.01), up.unwrap_or(UpAxis::Y));
    scene.units_from = if mpu.is_some() { Origin::File } else { Origin::Fallback };
    scene.up_from = if up.is_some() { Origin::File } else { Origin::Fallback };
    TIME.set(stage.start_time_code());
    if stage.has_authored_time_code_range() && stage.end_time_code() != stage.start_time_code() {
        scene.note(format!("the stage is animated; it was read at its start time code, {}", stage.start_time_code()));
    }
    let mut reader = Reader {
        xforms: XformCache::new(time()),
        materials: HashMap::new(),
        coordinates: HashMap::new(),
        meshes: HashMap::new(),
        nodes: HashMap::new(),
        skipped: BTreeMap::new(),
        unread: Vec::new(),
        adjusted: Vec::new(),
        ignored: Vec::new(),
        files: &files,
        file: path,
    };
    match top.as_slice() {
        [one] => {
            let (local, _) = reader.xforms.local_transform(one).map_err(|e| err(path, e))?;
            scene.nodes[0].local = matrix(&local);
            scene.nodes[0].source = one.path().to_string();
            reader.nodes.insert(one.path().to_string(), 0);
            // The default prim may be a mesh itself, or bind the material its children use.
            let kind = one.type_name().ok().flatten().map(|t| t.as_str().to_owned()).unwrap_or_default();
            let binding = bound_material(one);
            let at = one.path().to_string();
            if BREPS.contains(&kind.as_str()) {
                reader.brep(&mut scene, one, &at, 0, &binding)?;
            } else {
                scene.nodes[0].body = reader.body(&mut scene, one, &at, &kind, &binding)?;
            }
            scene.nodes[0].hidden = attr_token(one, "visibility").as_deref() == Some("invisible");
            reader.visit_children(&mut scene, one, one, 0, binding)?;
        }
        many => {
            for p in many {
                reader.visit(&mut scene, p, p, 0, None)?;
            }
        }
    }
    reader.joints(&mut scene, &stage)?;
    for at in beside {
        reader.skip("root prims beside the default prim are not imported", &at);
    }
    let (mut said, mut named) = files.composition(&stage.composition_errors());
    let textures = reader.unread.iter().filter(|(why, _)| *why == Refused::Outside);
    named.extend(textures.map(|(_, name)| crate::usd_files::short(name)));
    for outside in files.refused() {
        if !named.contains(&crate::usd_files::short(&outside)) {
            said.push(Refused::Outside.words(&format!("the file {outside}")));
        }
    }
    // The files come first: what is missing from the stage explains the rest.
    for note in said {
        scene.note(note);
    }
    for (what, names) in std::mem::take(&mut reader.skipped) {
        scene.note_each(&what, &names);
    }
    note_unread(&mut scene, "textures", &reader.unread);
    scene.note_each(
        "textures with their own coordinates, or a bias, are not imported as the file has them, in these materials",
        &reader.adjusted,
    );
    scene.note_each("material inputs that are not imported", &reader.ignored);
    Ok(scene)
}

/// What the walk keeps between prims.
struct Reader<'a> {
    xforms: XformCache,
    /// Materials read, by prim path.
    materials: HashMap<String, Option<usize>>,
    /// Where each material's textures read from, by material index.
    coordinates: HashMap<usize, Coordinates>,
    /// Meshes read, by the prim path that holds them and what its materials make of
    /// them, so instances share one.
    meshes: HashMap<String, Option<usize>>,
    /// The node made for each prim path.
    nodes: HashMap<String, usize>,
    /// What the import leaves out: the prims of each kind, by path.
    skipped: BTreeMap<String, Vec<String>>,
    /// The textures that were not read.
    unread: Vec<(Refused, String)>,
    /// Materials whose textures are not imported as the file places them.
    adjusted: Vec<String>,
    /// Material inputs the import does not read.
    ignored: Vec<String>,
    files: &'a Confined,
    file: &'a Path,
}

/// Prim types that are part of a material or a mesh, not of the tree.
const PARTS: &[&str] = &["Material", "Shader", "NodeGraph", "GeomSubset"];

/// Whether a prim or one below it is on the stage and is something other than a
/// material library.
fn more_than_materials(prim: &Prim) -> bool {
    if !prim.is_active().unwrap_or(true) || prim.is_abstract().unwrap_or(false) || !prim.is_defined().unwrap_or(true) {
        return false;
    }
    let kind = prim.type_name().ok().flatten().map(|t| t.as_str().to_owned()).unwrap_or_default();
    match kind.as_str() {
        k if PARTS.contains(&k) => false,
        "" | "Scope" | "Xform" => {
            prim.is_instance().unwrap_or(false) || prim.children().is_ok_and(|c| c.iter().any(more_than_materials))
        }
        _ => true,
    }
}

/// The B-rep prim types: omniSolid's, and the AOUSD proposal's.
const BREPS: &[&str] = &["BrepArray", "PrelimBrep", "UsdSolidBrepArray", "PrelimUsdSolidBrepArray"];

/// The namespaces of a B-rep prim's arrays.
const BREP_ARRAYS: &[&str] =
    &["brep:", "region:", "shell:", "faceuse:", "face:", "loop:", "edgeuse:", "edge:", "wireEdge:", "vertex:"];

impl Reader<'_> {
    /// Records that the prim at `path` is left out, under `what`.
    fn skip(&mut self, what: impl Into<String>, path: &str) {
        let paths = self.skipped.entry(what.into()).or_default();
        if !paths.iter().any(|p| p == path) {
            paths.push(path.to_owned());
        }
    }

    /// Reads a B-rep prim's arrays and materials.
    fn brep(
        &mut self,
        scene: &mut Scene,
        prim: &Prim,
        path: &str,
        node: usize,
        binding: &Option<String>,
    ) -> Result<(), ImportError> {
        let mut arrays = BTreeMap::new();
        for name in prim.property_names().unwrap_or_default() {
            let name = name.as_str();
            if BREP_ARRAYS.iter().any(|p| name.starts_with(p))
                && let Some(values) = attr_value(prim, name).as_ref().and_then(brep_values)
            {
                arrays.insert(name.to_owned(), values);
            }
        }
        // A prim of one B-rep, as NVIDIA's usd-brep writes it now, leaves out how many regions
        // it has: all of them are that B-rep's.
        if !arrays.contains_key("brep:regionCount")
            && let Some(BrepValues::Integers(shells)) = arrays.get("region:shellCount")
        {
            let regions = shells.len() as i64;
            arrays.insert("brep:regionCount".to_owned(), BrepValues::Integers(vec![regions]));
        }
        let schemas = prim.api_schemas().unwrap_or_default().iter().map(|t| t.as_str().to_owned()).collect();
        let name = prim.path().name().unwrap_or_default().to_owned();
        let to_root = scene.world(node);
        let material = self.body_material(scene, prim, binding)?;
        let mut face_materials = BTreeMap::new();
        for (faces, own) in self.subsets(scene, prim, material)? {
            if let Some(own) = own.filter(|own| Some(*own) != material) {
                face_materials.extend(faces.into_iter().filter_map(|f| Some((u32::try_from(f).ok()?, own))));
            }
        }
        let source = path.to_owned();
        scene.breps.push(BrepArray { node, name, source, to_root, schemas, arrays, material, face_materials });
        Ok(())
    }

    fn visit_children(
        &mut self,
        scene: &mut Scene,
        prim: &Prim,
        // The prim whose path names the nodes: an instance, while its prototype is read.
        named: &Prim,
        node: usize,
        binding: Option<String>,
    ) -> Result<(), ImportError> {
        // An instance's children are its prototype's.
        let source = match prim.is_instance() {
            Ok(true) => match prim.prototype() {
                Ok(Some(proto)) => prim.stage().prim(proto).map_err(|e| err(self.file, e))?,
                _ => prim.clone(),
            },
            _ => prim.clone(),
        };
        for child in source.children().map_err(|e| err(self.file, e))? {
            let name = child.path().name().unwrap_or_default().to_owned();
            let named_child = named.stage().prim(format!("{}/{name}", named.path())).map_err(|e| err(self.file, e))?;
            self.visit(scene, &child, &named_child, node, binding.clone())?;
        }
        Ok(())
    }

    fn visit(
        &mut self,
        scene: &mut Scene,
        prim: &Prim,
        named: &Prim,
        parent: usize,
        binding: Option<String>,
    ) -> Result<(), ImportError> {
        // Inactive prims, classes and `over`s that nothing defines are not on the stage.
        if !prim.is_active().unwrap_or(true)
            || prim.is_abstract().unwrap_or(false)
            || !prim.is_defined().unwrap_or(true)
        {
            return Ok(());
        }
        let kind = prim.type_name().ok().flatten().map(|t| t.as_str().to_owned()).unwrap_or_default();
        let at = named.path().to_string();
        let left = match kind.as_str() {
            k if PARTS.contains(&k) => return Ok(()),
            // Joints are read from the whole stage.
            k if k.starts_with("Physics") && k.ends_with("Joint") => return Ok(()),
            k if k.starts_with("Physics") => Some("physics settings are not imported"),
            "Camera" => Some("cameras are not imported"),
            k if k.ends_with("Light") || k.ends_with("LightFilter") => Some("lights are not imported"),
            "Skeleton" | "SkelAnimation" | "BlendShape" => Some("skeletons and their animation are not imported"),
            // Its children are the prototypes it scatters, not geometry where they stand.
            "PointInstancer" => Some("point instancers are not imported, with their prototypes"),
            _ => None,
        };
        if let Some(what) = left {
            self.skip(what, &at);
            return Ok(());
        }
        if prim.api_schemas().unwrap_or_default().iter().any(|s| s.as_str() == "PhysicsMassAPI") {
            self.skip("mass and inertia are not imported", &at);
        }
        if kind == "SkelRoot" {
            scene.note("skinned meshes are shown in their rest pose; skeletons and animation are not imported");
        }
        match attr_token(prim, "purpose").as_deref() {
            Some("guide") => {
                self.skip("guide geometry is not imported", &at);
                return Ok(());
            }
            Some("proxy") => {
                self.skip("proxy geometry is left out; render and default geometry come in", &at);
                return Ok(());
            }
            _ => {}
        }
        let (local, resets) = self.xforms.local_transform(prim).map_err(|e| err(self.file, e))?;
        let mut local = matrix(&local);
        if resets {
            // The prim ignores its parents' frames: make its frame relative to the parent's.
            local = scene.world(parent).inverse() * local;
        }
        let name = named.path().name().unwrap_or_default().to_owned();
        let node = scene.add(parent, name, named.path().to_string(), local);
        self.nodes.insert(named.path().to_string(), node);
        scene.nodes[node].hidden = attr_token(prim, "visibility").as_deref() == Some("invisible");
        let binding = bound_material(prim).or(binding);
        if BREPS.contains(&kind.as_str()) {
            self.brep(scene, prim, &at, node, &binding)?;
        } else {
            scene.nodes[node].body = self.body(scene, prim, &at, &kind, &binding)?;
        }
        self.visit_children(scene, prim, named, node, binding)
    }

    /// The body of a gprim: its mesh, read once per prim (and once per prototype prim),
    /// and its material.
    fn body(
        &mut self,
        scene: &mut Scene,
        prim: &Prim,
        path: &str,
        kind: &str,
        binding: &Option<String>,
    ) -> Result<Option<Body>, ImportError> {
        if matches!(kind, "" | "Xform" | "Scope" | "SkelRoot") {
            return Ok(None);
        }
        if !matches!(kind, "Mesh" | "Cube" | "Sphere" | "Cylinder") {
            self.skip(format!("{kind} prims are not imported"), path);
            return Ok(None);
        }
        let material = self.body_material(scene, prim, binding)?;
        let subsets = if kind == "Mesh" { self.subsets(scene, prim, material)? } else { Vec::new() };
        // Textures read the coordinates the body's material names, or else a subset's.
        let coordinates = material
            .into_iter()
            .chain(subsets.iter().filter_map(|(_, m)| *m))
            .find_map(|m| self.coordinates.get(&m))
            .cloned();
        // The faces no subset covers take the body's material, which instances of one
        // prim may bind differently.
        let rest = (!subsets.is_empty()).then_some(material);
        let key = format!("{} {coordinates:?} {subsets:?} {rest:?}", prim.path());
        if let Some(mesh) = self.meshes.get(&key) {
            return Ok(mesh.map(|mesh| Body { mesh, material }));
        }
        let name = prim.path().name().unwrap_or_default().to_owned();
        let mut cage = None;
        let mesh = match kind {
            "Mesh" => {
                let made = mesh(scene, prim, &name, coordinates.as_ref())?;
                made.map(|(read, subdivided)| {
                    if let Some(Subdivided { defaulted, cage: found, refused }) = subdivided {
                        if let Some(why) = refused {
                            self.skip(
                                format!("these subdivision surfaces are shown as their control polygons, as {why}"),
                                path,
                            );
                        } else if defaulted {
                            self.skip(
                                "these meshes name no subdivision scheme, so USD's default, catmullClark, rounds them \
                                 into smooth surfaces"
                                    .to_owned(),
                                path,
                            );
                        }
                        cage = found;
                    }
                    faces(read, material, &subsets)
                })
            }
            "Cube" => {
                let size = attr_float(prim, "size").unwrap_or(2.0);
                Some(shapes::cuboid(&name, DVec3::splat(size)))
            }
            "Sphere" => Some(shapes::sphere(&name, attr_float(prim, "radius").unwrap_or(1.0))),
            _ => {
                let (r, h) = (attr_float(prim, "radius").unwrap_or(1.0), attr_float(prim, "height").unwrap_or(2.0));
                let mut m = shapes::cylinder(&name, r, h);
                turn_to_axis(&mut m, attr_token(prim, "axis").as_deref());
                Some(m)
            }
        };
        let index = mesh.map(|m| scene.add_mesh(m));
        if let (Some(index), Some(cage)) = (index, cage) {
            scene.cages.insert(index, cage);
        }
        self.meshes.insert(key, index);
        Ok(index.map(|mesh| Body { mesh, material }))
    }

    /// The faces of each material subset of a mesh, with the subset's material.
    fn subsets(&mut self, scene: &mut Scene, prim: &Prim, body: Option<usize>) -> Result<Vec<Subset>, ImportError> {
        let mut out = Vec::new();
        for child in prim.children().unwrap_or_default() {
            let is_subset = child.type_name().ok().flatten().is_some_and(|t| t.as_str() == "GeomSubset");
            let binding = bound_material(&child);
            let family = attr_token(&child, "familyName");
            if !is_subset || (family.as_deref() != Some("materialBind") && binding.is_none()) {
                continue;
            }
            let indices = attr_value(&child, "indices").as_ref().and_then(ints).unwrap_or_default();
            let material = match &binding {
                Some(path) => self.material(scene, prim, path)?.or(body),
                None => body,
            };
            out.push((indices.into_iter().filter_map(|i| usize::try_from(i).ok()).collect(), material));
        }
        Ok(out)
    }

    /// A body's material: the one bound to it when this import reads it, else its
    /// constant display colour.
    fn body_material(
        &mut self,
        scene: &mut Scene,
        prim: &Prim,
        binding: &Option<String>,
    ) -> Result<Option<usize>, ImportError> {
        if let Some(path) = binding
            && let Some(m) = self.material(scene, prim, path)?
        {
            return Ok(Some(m));
        }
        Ok(display_color(scene, prim).map(|m| match scene.materials.iter().position(|x| *x == m) {
            Some(i) => i,
            None => {
                scene.materials.push(m);
                scene.materials.len() - 1
            }
        }))
    }

    /// The material at `path` bound to `prim`, read once.
    fn material(&mut self, scene: &mut Scene, prim: &Prim, path: &str) -> Result<Option<usize>, ImportError> {
        if let Some(m) = self.materials.get(path) {
            return Ok(*m);
        }
        let mut textures = Textures {
            files: self.files,
            unread: &mut self.unread,
            adjusted: &mut self.adjusted,
            ignored: &mut self.ignored,
        };
        let look = prim.stage().prim(path).ok().and_then(|m| usd_look::read(scene, &mut textures, &m));
        if look.is_none() {
            self.skip(
                "materials whose surface is neither UsdPreviewSurface nor OmniPBR are not read; their bodies take \
                 their display colour or the default colour",
                path,
            );
        }
        let index = look.map(|look| {
            scene.materials.push(look.material);
            let index = scene.materials.len() - 1;
            if let Some(c) = look.coordinates {
                self.coordinates.insert(index, c);
            }
            index
        });
        self.materials.insert(path.to_owned(), index);
        Ok(index)
    }

    /// Every UsdPhysics joint on the stage between two imported nodes.
    fn joints(&mut self, scene: &mut Scene, stage: &Stage) -> Result<(), ImportError> {
        let mut paths = Vec::new();
        stage.traverse(usd::PrimPredicate::DEFAULT, |p| paths.push(p.clone())).map_err(|e| err(self.file, e))?;
        let mut by_name: HashMap<String, String> = HashMap::new();
        for path in &paths {
            let prim = stage.prim(path.clone()).map_err(|e| err(self.file, e))?;
            let kind = prim.type_name().ok().flatten().map(|t| t.as_str().to_owned()).unwrap_or_default();
            let planar = if kind == "PhysicsJoint" { planar_axis(&prim) } else { None };
            let joint_kind = match kind.as_str() {
                "PhysicsRevoluteJoint" => JointKind::Revolute,
                "PhysicsPrismaticJoint" => JointKind::Prismatic,
                "PhysicsFixedJoint" => JointKind::Fixed,
                "PhysicsSphericalJoint" => JointKind::Spherical,
                "PhysicsJoint" if planar.is_some() => JointKind::Planar,
                "PhysicsJoint" | "PhysicsDistanceJoint" => JointKind::Other,
                _ => continue,
            };
            let body = |rel: &str| {
                prim.relationship(rel).targets().ok().and_then(|t| t.into_iter().next()).map(|p| p.to_string())
            };
            let (b0, b1) = (body("physics:body0"), body("physics:body1"));
            let find = |p: &Option<String>| -> Option<usize> {
                let mut at = p.clone()?;
                loop {
                    if let Some(n) = self.nodes.get(&at) {
                        return Some(*n);
                    }
                    at = at.rsplit_once('/').map(|(head, _)| head.to_owned()).filter(|h| !h.is_empty())?;
                }
            };
            let parent = if b0.is_none() { Some(0) } else { find(&b0) };
            let (Some(parent), Some(child)) = (parent, find(&b1)) else {
                scene.note("joints whose bodies were not imported were left out");
                continue;
            };
            let pos = attr_value(&prim, "physics:localPos0").as_ref().and_then(vec3).unwrap_or(DVec3::ZERO);
            let rot = attr_value(&prim, "physics:localRot0").as_ref().and_then(quat).unwrap_or(DQuat::IDENTITY);
            let frame = DMat4::from_rotation_translation(rot.normalize(), pos);
            // With no body0 the joint is anchored to the stage's world frame, which the
            // root's own placement does not move; with the root as body0 it is the root's.
            let root = scene.world(0);
            let frame = if b0.is_none() && root.determinant() != 0.0 { root.inverse() * frame } else { frame };
            let axis = planar.unwrap_or_else(|| match attr_token(&prim, "physics:axis").as_deref() {
                Some("Y") => DVec3::Y,
                Some("Z") => DVec3::Z,
                _ => DVec3::X,
            });
            let lo = attr_float(&prim, "physics:lowerLimit");
            let hi = attr_float(&prim, "physics:upperLimit");
            let (kind, limits) = match (joint_kind, lo, hi) {
                (JointKind::Revolute, Some(a), Some(b)) if a.is_finite() && b.is_finite() => {
                    (JointKind::Revolute, Some([a, b]))
                }
                (JointKind::Revolute, ..) => (JointKind::Continuous, None),
                (JointKind::Prismatic, Some(a), Some(b)) if a.is_finite() && b.is_finite() => {
                    (JointKind::Prismatic, Some([a, b]))
                }
                (k, ..) => (k, None),
            };
            let name = path.name().unwrap_or_default().to_owned();
            let mimic = prim.relationship("newton:mimicJoint").targets().ok().and_then(|t| t.into_iter().next()).map(
                |leader| Mimic {
                    joint: leader.name().unwrap_or_default().to_owned(),
                    multiplier: attr_float(&prim, "newton:mimicCoef1").unwrap_or(1.0),
                    offset: attr_float(&prim, "newton:mimicCoef0").unwrap_or(0.0),
                },
            );
            by_name.insert(path.to_string(), name.clone());
            scene.joints.push(Joint { name, kind, parent, child, frame, axis, limits, mimic });
        }
        Ok(())
    }
}

/// A D6 joint is planar when it locks translation along its normal and rotation
/// about the other two axes. Any additional limit changes those freedoms.
fn planar_axis(prim: &Prim) -> Option<DVec3> {
    let applied = prim.api_schema_instance_names("PhysicsLimitAPI").ok()?;
    if applied.len() != 3 {
        return None;
    }
    [
        (DVec3::X, ["transX", "rotY", "rotZ"]),
        (DVec3::Y, ["transY", "rotX", "rotZ"]),
        (DVec3::Z, ["transZ", "rotX", "rotY"]),
    ]
    .into_iter()
    .find_map(|(normal, locks)| {
        locks
            .iter()
            .all(|axis| {
                let low = attr_float(prim, &format!("limit:{axis}:physics:low"));
                let high = attr_float(prim, &format!("limit:{axis}:physics:high"));
                applied.iter().any(|name| name.as_str() == *axis)
                    && matches!((low, high), (Some(lo), Some(hi)) if lo > hi)
            })
            .then_some(normal)
    })
}

/// A USD row-vector matrix as a column-vector one.
fn matrix(m: &openusd::gf::Mat4d) -> DMat4 {
    DMat4::from_cols_array(&m.0)
}

/// Turns a Z-axis cylinder to USD's `axis` token.
fn turn_to_axis(mesh: &mut Mesh, axis: Option<&str>) {
    let turn = match axis {
        Some("X") => DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
        Some("Y") => DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2),
        _ => return,
    };
    for p in &mut mesh.positions {
        *p = turn * *p;
    }
}

/// The faces of a material subset, and its material.
type Subset = (Vec<usize>, Option<usize>);

/// A mesh and, for each triangle, the face of the file it was cut from.
struct Read {
    mesh: Mesh,
    face_of_triangle: Vec<usize>,
}

/// The mesh with the material of each triangle, when its subsets give it more than one.
fn faces(read: Read, body: Option<usize>, subsets: &[Subset]) -> Mesh {
    let mut mesh = read.mesh;
    if subsets.is_empty() {
        return mesh;
    }
    let mut of_face: HashMap<usize, Option<usize>> = HashMap::new();
    for (faces, material) in subsets {
        for f in faces {
            of_face.insert(*f, *material);
        }
    }
    let materials: Vec<Option<usize>> =
        read.face_of_triangle.iter().map(|f| of_face.get(f).copied().unwrap_or(body)).collect();
    if materials.windows(2).any(|w| w[0] != w[1]) || materials.first() != Some(&body) {
        mesh.face_materials = Some(materials);
    }
    mesh
}

/// What became of a mesh that is a subdivision surface.
struct Subdivided {
    /// The file names no scheme, so USD's default applies.
    defaulted: bool,
    /// The control mesh the engine's freeform faces can follow.
    cage: Option<SubdivisionCage>,
    /// Why it could not be refined and is shown as its control polygons.
    refused: Option<&'static str>,
}

/// A Mesh prim's creases or corners: each named point or chain and how sharp it is.
fn creases(prim: &Prim) -> (BTreeMap<(u32, u32), f64>, BTreeMap<u32, f64>) {
    let numbers = |name: &str| -> Vec<u32> {
        let found = attr_value(prim, name).as_ref().and_then(ints).unwrap_or_default();
        found.into_iter().map(|i| u32::try_from(i).unwrap_or(u32::MAX)).collect()
    };
    let sharpness = |name: &str| attr_value(prim, name).as_ref().and_then(floats).unwrap_or_default();
    let (indices, lengths) = (numbers("creaseIndices"), numbers("creaseLengths"));
    let sharp = sharpness("creaseSharpnesses");
    // One sharpness for each chain, or one for each of their edges.
    let edges: usize = lengths.iter().map(|&n| (n as usize).saturating_sub(1)).sum();
    let per_edge = sharp.len() == edges && edges != lengths.len();
    let mut out = BTreeMap::new();
    let (mut at, mut edge) = (0, 0);
    for (chain, &length) in lengths.iter().enumerate() {
        let Some(points) = indices.get(at..at + length as usize) else { break };
        at += length as usize;
        for pair in points.windows(2) {
            if let Some(&s) = sharp.get(if per_edge { edge } else { chain }) {
                out.insert((pair[0].min(pair[1]), pair[0].max(pair[1])), s);
            }
            edge += 1;
        }
    }
    let corners = numbers("cornerIndices").into_iter().zip(sharpness("cornerSharpnesses")).collect();
    (out, corners)
}

/// The triangles of a Mesh prim, with the normals and texture coordinates it authors, or
/// of the surface it subdivides to.
fn mesh(
    scene: &mut Scene,
    prim: &Prim,
    name: &str,
    coordinates: Option<&Coordinates>,
) -> Result<Option<(Read, Option<Subdivided>)>, ImportError> {
    let Some(points) = attr_value(prim, "points").as_ref().and_then(vec3s) else { return Ok(None) };
    let counts: Vec<usize> = attr_value(prim, "faceVertexCounts")
        .as_ref()
        .and_then(ints)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.max(0) as usize)
        .collect();
    let indices: Vec<u32> = attr_value(prim, "faceVertexIndices")
        .as_ref()
        .and_then(ints)
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.max(0) as u32)
        .collect();
    let left = attr_token(prim, "orientation").as_deref() == Some("leftHanded");
    if indices.iter().any(|i| *i as usize >= points.len()) {
        return Err(ImportError(format!("mesh {} has an index past its points", prim.path())));
    }
    let Some((mut triangles, mut corners, crossed)) = triangulate(&points, &counts, &indices, left) else {
        return Err(ImportError(format!("mesh {} has fewer indices than its faces need", prim.path())));
    };
    if crossed > 0 {
        scene.note("polygons that cross themselves or have no area are split into fans from their first corner");
    }
    // Which polygon each flat corner belongs to.
    let mut face_of = Vec::with_capacity(indices.len());
    for (f, &n) in counts.iter().enumerate() {
        face_of.extend(std::iter::repeat_n(f, n));
    }
    // Faces named in `holeIndices` are not drawn.
    let holes: std::collections::HashSet<usize> = attr_value(prim, "holeIndices")
        .as_ref()
        .and_then(ints)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|h| usize::try_from(h).ok())
        .collect();
    if !holes.is_empty() {
        let keep: Vec<bool> = corners.iter().map(|c| !holes.contains(&face_of[c[0]])).collect();
        let mut k = keep.iter();
        triangles.retain(|_| *k.next().unwrap());
        let mut k = keep.iter();
        corners.retain(|_| *k.next().unwrap());
    }
    if triangles.is_empty() {
        scene.note("meshes with no faces to draw were left out");
        return Ok(None);
    }
    // A mesh is a Catmull-Clark surface unless it says otherwise; bilinear is the polygons.
    let named = attr_token(prim, "subdivisionScheme");
    let scheme = match named.as_deref() {
        None | Some("catmullClark") => Some(Scheme::CatmullClark),
        Some("loop") => Some(Scheme::Loop),
        _ => None,
    };
    let mut subdivided = None;
    if let Some(scheme) = scheme {
        // Each flat corner, as a triangle of its own for spreading primvars over.
        let each: Vec<[u32; 3]> = indices.iter().map(|&i| [i; 3]).collect();
        let flat: Vec<[usize; 3]> = (0..indices.len()).map(|c| [c; 3]).collect();
        let spread = Corners { triangles: &each, corners: &flat, face_of: &face_of };
        let uvs: Option<Vec<[f64; 2]>> = coordinates.and_then(|c| {
            let found = primvar(prim, &format!("primvars:{}", c.primvar), vec2s)?;
            Some(spread.spread(&found)?.into_iter().step_by(3).map(|uv| c.place(uv)).collect())
        });
        let mut control = Control {
            points: points.clone(),
            faces: Vec::with_capacity(counts.len()),
            uvs: uvs.as_ref().map(|_| Vec::with_capacity(counts.len())),
            creases: BTreeMap::new(),
            corners: BTreeMap::new(),
            holes: (0..counts.len()).map(|f| holes.contains(&f)).collect(),
        };
        (control.creases, control.corners) = creases(prim);
        let mut at = 0;
        for &n in &counts {
            let mut face = indices[at..at + n].to_vec();
            let mut coordinates = uvs.as_ref().map(|uvs| uvs[at..at + n].to_vec());
            if left {
                face.reverse();
                coordinates.iter_mut().for_each(|c| c.reverse());
            }
            control.faces.push(face);
            if let (Some(all), Some(own)) = (&mut control.uvs, coordinates) {
                all.push(own);
            }
            at += n;
        }
        let boundary = match attr_token(prim, "interpolateBoundary").as_deref() {
            Some("none") => Boundary::None,
            Some("edgeOnly") => Boundary::EdgeOnly,
            _ => Boundary::EdgeAndCorner,
        };
        if attr_token(prim, "triangleSubdivisionRule").as_deref() == Some("smooth") {
            scene.note("the smooth rule for triangles is not followed; their subdivision takes Catmull and Clark's");
        }
        // The schema gives a fallback for a scheme the file does not write.
        let authored = prim.authored_properties().is_ok_and(|(a, _)| a.iter().any(|a| a.name() == "subdivisionScheme"));
        let defaulted = !authored;
        match subdivide::surface(&control, scheme, boundary) {
            Ok(surface) if surface.triangles.is_empty() => {
                scene.note("meshes with no faces to draw were left out");
                return Ok(None);
            }
            Ok(surface) => {
                let cage = subdivide::cage(&control, scheme).map(|(points, faces)| SubdivisionCage { points, faces });
                if coordinates.is_some() && surface.uvs.is_none() {
                    scene.note("meshes with no texture coordinates are shown by their material's constant colour");
                }
                let mesh = Mesh {
                    name: name.to_owned(),
                    positions: surface.points,
                    triangles: surface.triangles,
                    corner_normals: Some(surface.normals),
                    corner_uvs: surface.uvs,
                    face_materials: None,
                };
                let read = Read { mesh, face_of_triangle: surface.face_of };
                return Ok(Some((read, Some(Subdivided { defaulted, cage, refused: None }))));
            }
            Err(why) => subdivided = Some(Subdivided { defaulted, cage: None, refused: Some(why) }),
        }
    }
    let corner = Corners { triangles: &triangles, corners: &corners, face_of: &face_of };
    // Normals: `primvars:normals` wins over `normals`. An authored normal is a direction
    // in the mesh's frame: the orientation turns the winding, not the normals.
    let corner_normals = ["primvars:normals", "normals"]
        .into_iter()
        .find_map(|n| primvar(prim, n, vec3s))
        .and_then(|p| corner.spread(&p));
    let corner_uvs = coordinates.and_then(|c| {
        let found = primvar(prim, &format!("primvars:{}", c.primvar), vec2s)?;
        Some(corner.spread(&found)?.into_iter().map(|uv| c.place(uv)).collect())
    });
    if coordinates.is_some() && corner_uvs.is_none() {
        scene.note("meshes with no texture coordinates are shown by their material's constant colour");
    }
    if prim.property_names().unwrap_or_default().iter().any(|n| n.as_str().starts_with("material:binding:collection")) {
        scene.note("materials bound through collections are not imported");
    }
    let face_of_triangle = corners.iter().map(|c| face_of[c[0]]).collect();
    let mesh =
        Mesh { name: name.to_owned(), positions: points, triangles, corner_normals, corner_uvs, face_materials: None };
    Ok(Some((Read { mesh, face_of_triangle }, subdivided)))
}

/// A primvar: its values, what they are per, and its indices.
struct Primvar<T> {
    values: Vec<T>,
    interpolation: String,
    indices: Option<Vec<i64>>,
}

fn primvar<T>(prim: &Prim, name: &str, read: fn(&Value) -> Option<Vec<T>>) -> Option<Primvar<T>> {
    let attr = prim.attribute(name);
    let values = attr.get_at::<Value>(time()).ok().flatten().as_ref().and_then(read)?;
    let interpolation = attr.metadata::<Value>("interpolation").ok().flatten().as_ref().and_then(token);
    let indices = attr_value(prim, &format!("{name}:indices")).as_ref().and_then(ints);
    Some(Primvar { values, interpolation: interpolation.unwrap_or_else(|| "vertex".into()), indices })
}

/// The triangles' corners, for spreading a primvar over them.
struct Corners<'a> {
    triangles: &'a [[u32; 3]],
    corners: &'a [[usize; 3]],
    face_of: &'a [usize],
}

impl Corners<'_> {
    /// A value per triangle corner, three per triangle; `None` when the primvar does not
    /// cover them.
    fn spread<T: Copy>(&self, p: &Primvar<T>) -> Option<Vec<T>> {
        let at = |k: usize| -> Option<T> {
            let k = match &p.indices {
                Some(i) => usize::try_from(*i.get(k)?).ok()?,
                None => k,
            };
            p.values.get(k).copied()
        };
        let mut out = Vec::with_capacity(self.triangles.len() * 3);
        for (t, c) in self.triangles.iter().zip(self.corners) {
            for k in 0..3 {
                out.push(match p.interpolation.as_str() {
                    "faceVarying" => at(c[k]),
                    "vertex" | "varying" => at(t[k] as usize),
                    "uniform" => at(*self.face_of.get(c[k])?),
                    "constant" => at(0),
                    _ => None,
                }?);
            }
        }
        Some(out)
    }
}

fn vec2s(v: &Value) -> Option<Vec<[f64; 2]>> {
    match v {
        Value::Vec2fVec(ps) => Some(ps.iter().map(|p| [f64::from(p.x), f64::from(p.y)]).collect()),
        Value::Vec2dVec(ps) => Some(ps.iter().map(|p| [p.x, p.y]).collect()),
        Value::Vec2hVec(ps) => Some(ps.iter().map(|p| [p.x.to_f64(), p.y.to_f64()]).collect()),
        _ => None,
    }
}

/// A B-rep attribute's values as plain arrays.
fn brep_values(v: &Value) -> Option<BrepValues> {
    Some(match v {
        Value::IntVec(v) => BrepValues::Integers(v.iter().map(|i| i64::from(*i)).collect()),
        Value::UintVec(v) => BrepValues::Integers(v.iter().map(|i| i64::from(*i)).collect()),
        Value::Int64Vec(v) => BrepValues::Integers(v.clone()),
        Value::DoubleVec(v) => BrepValues::Reals(v.clone()),
        Value::FloatVec(v) => BrepValues::Reals(v.iter().map(|f| f64::from(*f)).collect()),
        Value::Double(d) => BrepValues::Reals(vec![*d]),
        Value::Vec2dVec(_) | Value::Vec2fVec(_) | Value::Vec2hVec(_) => BrepValues::Pairs(vec2s(v)?),
        Value::Vec3dVec(_) | Value::Vec3fVec(_) | Value::Vec3hVec(_) => {
            BrepValues::Triples(vec3s(v)?.into_iter().map(|p| p.to_array()).collect())
        }
        Value::Vec2iVec(v) => BrepValues::IntegerPairs(v.iter().map(|p| [i64::from(p.x), i64::from(p.y)]).collect()),
        Value::TokenVec(v) => BrepValues::Tokens(v.iter().map(|t| t.as_str().to_owned()).collect()),
        _ => return None,
    })
}

/// A gprim's constant `primvars:displayColor` and `displayOpacity` as a material.
fn display_color(scene: &mut Scene, prim: &Prim) -> Option<Material> {
    let attr = prim.attribute("primvars:displayColor");
    let colours = attr.get_at::<Value>(time()).ok().flatten().as_ref().and_then(vec3s)?;
    let interp = attr.metadata::<Value>("interpolation").ok().flatten().as_ref().and_then(token);
    let constant = interp.as_deref().is_none_or(|i| i == "constant") || colours.len() == 1;
    let (Some(c), true) = (colours.first(), constant) else {
        scene.note("per-face and per-vertex display colours are not imported");
        return None;
    };
    let opacity = attr_value(prim, "primvars:displayOpacity")
        .as_ref()
        .and_then(|v| match v {
            Value::FloatVec(f) => f.first().map(|x| f64::from(*x)),
            Value::DoubleVec(d) => d.first().copied(),
            v => float(v),
        })
        .unwrap_or(1.0);
    let base_color = [srgb(c.x), srgb(c.y), srgb(c.z), opacity];
    let hex = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let name = format!("displayColor #{:02x}{:02x}{:02x}", hex(base_color[0]), hex(base_color[1]), hex(base_color[2]));
    Some(Material::plain(name, base_color, 0.0, 0.5))
}

/// The path of the material bound directly to `prim`, if any.
fn bound_material(prim: &Prim) -> Option<String> {
    let targets = prim.relationship("material:binding").targets().ok()?;
    targets.into_iter().next().map(|p| p.to_string())
}

pub(crate) fn attr_value(prim: &Prim, name: &str) -> Option<Value> {
    prim.attribute(name).get_at::<Value>(time()).ok().flatten()
}

pub(crate) fn attr_float(prim: &Prim, name: &str) -> Option<f64> {
    attr_value(prim, name).as_ref().and_then(float)
}

pub(crate) fn attr_token(prim: &Prim, name: &str) -> Option<String> {
    attr_value(prim, name).as_ref().and_then(token)
}

pub(crate) fn float(v: &Value) -> Option<f64> {
    match v {
        Value::Float(f) => Some(f64::from(*f)),
        Value::Double(d) => Some(*d),
        Value::Half(h) => Some(h.to_f64()),
        Value::Int(i) => Some(f64::from(*i)),
        _ => None,
    }
}

pub(crate) fn token(v: &Value) -> Option<String> {
    match v {
        Value::Token(t) => Some(t.as_str().to_owned()),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn ints(v: &Value) -> Option<Vec<i64>> {
    match v {
        Value::IntVec(v) => Some(v.iter().map(|i| i64::from(*i)).collect()),
        Value::Int64Vec(v) => Some(v.clone()),
        Value::UintVec(v) => Some(v.iter().map(|i| i64::from(*i)).collect()),
        _ => None,
    }
}

pub(crate) fn vec3(v: &Value) -> Option<DVec3> {
    match v {
        Value::Vec3f(p) => Some(DVec3::new(f64::from(p.x), f64::from(p.y), f64::from(p.z))),
        Value::Vec3d(p) => Some(DVec3::new(p.x, p.y, p.z)),
        Value::Vec3h(p) => Some(DVec3::new(p.x.to_f64(), p.y.to_f64(), p.z.to_f64())),
        _ => None,
    }
}

fn floats(v: &Value) -> Option<Vec<f64>> {
    match v {
        Value::FloatVec(v) => Some(v.iter().map(|f| f64::from(*f)).collect()),
        Value::DoubleVec(v) => Some(v.to_vec()),
        _ => None,
    }
}

fn vec3s(v: &Value) -> Option<Vec<DVec3>> {
    match v {
        Value::Vec3fVec(ps) => {
            Some(ps.iter().map(|p| DVec3::new(f64::from(p.x), f64::from(p.y), f64::from(p.z))).collect())
        }
        Value::Vec3dVec(ps) => Some(ps.iter().map(|p| DVec3::new(p.x, p.y, p.z)).collect()),
        Value::Vec3hVec(ps) => Some(ps.iter().map(|p| DVec3::new(p.x.to_f64(), p.y.to_f64(), p.z.to_f64())).collect()),
        _ => None,
    }
}

fn quat(v: &Value) -> Option<DQuat> {
    match v {
        Value::Quatf(q) => Some(DQuat::from_xyzw(f64::from(q.x), f64::from(q.y), f64::from(q.z), f64::from(q.w))),
        Value::Quatd(q) => Some(DQuat::from_xyzw(q.x, q.y, q.z, q.w)),
        Value::Quath(q) => Some(DQuat::from_xyzw(q.x.to_f64(), q.y.to_f64(), q.z.to_f64(), q.w.to_f64())),
        _ => None,
    }
}
