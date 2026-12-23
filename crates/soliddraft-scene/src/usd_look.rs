//! A USD material's constant look and texture maps: UsdPreviewSurface with its
//! UsdUVTexture, UsdPrimvarReader and UsdTransform2d shaders, and OmniPBR.

use glam::DVec3;
use openusd::sdf;
use openusd::usd::Prim;
use openusd::vt::Value;

use crate::usd::{attr_float, attr_token, attr_value, float, token, vec3};
use crate::usd_files::{Confined, short};
use crate::{Channel, Material, Scene, Slot, Texture, Wrap, srgb};

/// Which coordinates a material's textures read, and how they move them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Coordinates {
    /// The primvar holding them, "st" unless the material names another.
    pub primvar: String,
    scale: [f64; 2],
    /// Degrees, counter-clockwise.
    rotation: f64,
    translation: [f64; 2],
}

impl Coordinates {
    fn named(primvar: impl Into<String>) -> Coordinates {
        Coordinates { primvar: primvar.into(), scale: [1.0; 2], rotation: 0.0, translation: [0.0; 2] }
    }

    /// A coordinate as the textures read it.
    pub(crate) fn place(&self, [u, v]: [f64; 2]) -> [f64; 2] {
        let (u, v) = (u * self.scale[0], v * self.scale[1]);
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        [cos * u - sin * v + self.translation[0], sin * u + cos * v + self.translation[1]]
    }
}

/// A material read from the stage.
#[derive(Clone, Debug)]
pub(crate) struct Look {
    pub material: Material,
    /// Where its textures read from, when it has any.
    pub coordinates: Option<Coordinates>,
}

/// What reading a material's textures needs.
pub(crate) struct Textures<'a> {
    pub files: &'a Confined,
    /// Why a texture was left out, one line each.
    pub unread: &'a mut Vec<String>,
    /// Materials with textures placed differently from the rest, or otherwise adjusted.
    pub adjusted: &'a mut Vec<String>,
}

/// The shader or interface attribute a connected attribute reads.
fn source(prim: &Prim, name: &str) -> Option<(Prim, String)> {
    let path = prim.attribute(name).connections().ok()?.into_iter().next()?;
    let at = prim.stage().prim(path.prim_path()).ok()?;
    Some((at, path.name().unwrap_or_default().to_owned()))
}

/// Follows connections through node graphs and material interfaces to a shader, or to
/// the interface attribute that holds the value.
fn follow(mut at: (Prim, String)) -> (Prim, String) {
    for _ in 0..16 {
        if at.0.type_name().ok().flatten().is_some_and(|t| t.as_str() == "Shader") {
            break;
        }
        match source(&at.0, &at.1) {
            Some(next) => at = next,
            None => break,
        }
    }
    at
}

/// A shader input's value, from the material's interface when it is connected there.
fn input(shader: &Prim, name: &str) -> Option<Value> {
    match source(shader, name) {
        Some(at) => {
            let (prim, property) = follow(at);
            attr_value(&prim, &property)
        }
        None => attr_value(shader, name),
    }
}

/// The shader feeding a connected input, when it is a shader.
fn shader(prim: &Prim, name: &str) -> Option<(Prim, String, String)> {
    let (at, output) = follow(source(prim, name)?);
    let id = attr_token(&at, "info:id")?;
    Some((at, output, id))
}

fn pair(v: Option<Value>) -> Option<[f64; 2]> {
    match v? {
        Value::Vec2f(p) => Some([f64::from(p.x), f64::from(p.y)]),
        Value::Vec2d(p) => Some([p.x, p.y]),
        _ => None,
    }
}

fn quad(v: Option<Value>) -> Option<[f64; 4]> {
    match v? {
        Value::Vec4f(p) => Some([p.x, p.y, p.z, p.w].map(f64::from)),
        Value::Vec4d(p) => Some([p.x, p.y, p.z, p.w]),
        _ => None,
    }
}

fn asset(v: Option<Value>) -> Option<sdf::AssetPath> {
    match v? {
        Value::AssetPath(a) if !a.asset_path().is_empty() => Some(a),
        _ => None,
    }
}

/// Adds the image an asset names; `None`, with why, when it cannot be read.
fn image(scene: &mut Scene, textures: &mut Textures<'_>, asset: &sdf::AssetPath) -> Option<u32> {
    let name = asset.asset_path();
    let found = asset.resolved_path().filter(|p| !p.is_empty()).and_then(|p| textures.files.bytes(p));
    if let Some(bytes) = found {
        return Some(scene.add_image(name, bytes));
    }
    let outside = textures.files.refused().iter().any(|p| short(p) == short(name));
    let why = if outside { crate::folder::Refused::Outside } else { crate::folder::Refused::Missing };
    let words = why.words(&format!("the texture {name}"));
    if !textures.unread.contains(&words) {
        textures.unread.push(words);
    }
    None
}

/// One texture connected to a preview surface input.
struct Connected {
    texture: Texture,
    /// The factor on it: the texture node's scale.
    scale: [f64; 4],
    coordinates: Coordinates,
    biased: bool,
}

fn connected(
    scene: &mut Scene,
    textures: &mut Textures<'_>,
    surface: &Prim,
    name: &str,
    slot: Slot,
) -> Option<Connected> {
    let (node, output, id) = shader(surface, name)?;
    if id != "UsdUVTexture" {
        return None;
    }
    let file = asset(input(&node, "inputs:file"))?;
    let image = image(scene, textures, &file)?;
    let channel = match output.as_str() {
        "outputs:r" => Some(Channel::R),
        "outputs:g" => Some(Channel::G),
        "outputs:b" => Some(Channel::B),
        "outputs:a" => Some(Channel::A),
        _ => None,
    };
    let wrap = ["inputs:wrapS", "inputs:wrapT"].map(|w| match input(&node, w).as_ref().and_then(token).as_deref() {
        Some("clamp" | "black") => Wrap::Clamp,
        Some("mirror") => Wrap::Mirror,
        _ => Wrap::Repeat,
    });
    let mut coordinates = Coordinates::named("st");
    let mut st = shader(&node, "inputs:st");
    if let Some((transform, _, id)) = &st
        && id == "UsdTransform2d"
    {
        coordinates.scale = pair(input(transform, "inputs:scale")).unwrap_or([1.0; 2]);
        coordinates.translation = pair(input(transform, "inputs:translation")).unwrap_or([0.0; 2]);
        coordinates.rotation = input(transform, "inputs:rotation").as_ref().and_then(float).unwrap_or(0.0);
        st = shader(transform, "inputs:in");
    }
    if let Some((reader, _, id)) = &st
        && id.starts_with("UsdPrimvarReader")
        && let Some(primvar) = input(reader, "inputs:varname").as_ref().and_then(token)
    {
        coordinates.primvar = primvar;
    }
    let scale = quad(input(&node, "inputs:scale")).unwrap_or([1.0; 4]);
    let bias = quad(input(&node, "inputs:bias")).unwrap_or([0.0; 4]);
    Some(Connected {
        texture: Texture { slot, image, channel, wrap },
        scale,
        coordinates,
        biased: bias != [0.0; 4] && slot != Slot::Normal,
    })
}

/// The value of `channel` in `scale`.
fn of_channel(scale: [f64; 4], channel: Option<Channel>) -> f64 {
    match channel {
        Some(Channel::G) => scale[1],
        Some(Channel::B) => scale[2],
        Some(Channel::A) => scale[3],
        _ => scale[0],
    }
}

fn preview(scene: &mut Scene, textures: &mut Textures<'_>, name: String, surface: &Prim) -> Look {
    let colour = |n: &str| input(surface, n).as_ref().and_then(vec3);
    let value = |n: &str| input(surface, n).as_ref().and_then(float);
    let c = colour("inputs:diffuseColor").unwrap_or(DVec3::splat(0.18));
    let e = colour("inputs:emissiveColor").unwrap_or(DVec3::ZERO);
    let mut material = Material::plain(
        name.clone(),
        [srgb(c.x), srgb(c.y), srgb(c.z), value("inputs:opacity").unwrap_or(1.0)],
        value("inputs:metallic").unwrap_or(0.0),
        value("inputs:roughness").unwrap_or(0.5),
    );
    material.emissive = [e.x, e.y, e.z].map(srgb);
    material.textured = surface.attribute("inputs:diffuseColor").connections().is_ok_and(|c| !c.is_empty());
    let mut coordinates: Option<Coordinates> = None;
    for (n, slot) in [
        ("inputs:diffuseColor", Slot::BaseColor),
        ("inputs:opacity", Slot::Opacity),
        ("inputs:metallic", Slot::Metallic),
        ("inputs:roughness", Slot::Roughness),
        ("inputs:normal", Slot::Normal),
        ("inputs:occlusion", Slot::Occlusion),
        ("inputs:emissiveColor", Slot::Emissive),
    ] {
        let Some(found) = connected(scene, textures, surface, n, slot) else { continue };
        if found.biased || coordinates.as_ref().is_some_and(|c| *c != found.coordinates) {
            if !textures.adjusted.contains(&name) {
                textures.adjusted.push(name.clone());
            }
            if !found.biased {
                continue;
            }
        }
        coordinates.get_or_insert(found.coordinates);
        let s = found.scale;
        match slot {
            Slot::BaseColor => {
                material.base_color[..3].copy_from_slice(&[srgb(s[0]), srgb(s[1]), srgb(s[2])]);
            }
            Slot::Opacity => material.base_color[3] = of_channel(s, found.texture.channel).clamp(0.0, 1.0),
            Slot::Metallic => material.metallic = of_channel(s, found.texture.channel),
            Slot::Roughness => material.roughness = of_channel(s, found.texture.channel),
            Slot::Emissive => material.emissive = [s[0], s[1], s[2]].map(srgb),
            Slot::Normal | Slot::Occlusion => {}
        }
        material.textures.push(found.texture);
    }
    Look { material, coordinates }
}

fn omni(scene: &mut Scene, textures: &mut Textures<'_>, name: String, shader: &Prim) -> Look {
    let c = input(shader, "inputs:diffuse_color_constant").as_ref().and_then(vec3).unwrap_or(DVec3::splat(0.2));
    let mut material = Material::plain(
        name,
        [srgb(c.x), srgb(c.y), srgb(c.z), 1.0],
        attr_float(shader, "inputs:metallic_constant").unwrap_or(0.0),
        attr_float(shader, "inputs:reflection_roughness_constant").unwrap_or(0.5),
    );
    material.textured = attr_value(shader, "inputs:diffuse_texture").is_some()
        || shader.attribute("inputs:diffuse_color_constant").connections().is_ok_and(|c| !c.is_empty());
    let mut add = |material: &mut Material, scene: &mut Scene, input_name: &str, slots: &[(Slot, Option<Channel>)]| {
        let Some(file) = asset(input(shader, input_name)) else { return false };
        let Some(image) = image(scene, textures, &file) else { return false };
        for &(slot, channel) in slots {
            material.textures.push(Texture { slot, image, channel, wrap: [Wrap::Repeat; 2] });
        }
        true
    };
    if add(&mut material, scene, "inputs:diffuse_texture", &[(Slot::BaseColor, None)]) {
        let tint = input(shader, "inputs:diffuse_tint").as_ref().and_then(vec3).unwrap_or(DVec3::ONE);
        material.base_color[..3].copy_from_slice(&[srgb(tint.x), srgb(tint.y), srgb(tint.z)]);
    }
    add(&mut material, scene, "inputs:normalmap_texture", &[(Slot::Normal, None)]);
    let packed =
        [(Slot::Occlusion, Some(Channel::R)), (Slot::Roughness, Some(Channel::G)), (Slot::Metallic, Some(Channel::B))];
    let orm = matches!(input(shader, "inputs:enable_ORM_texture"), Some(Value::Bool(true)))
        && add(&mut material, scene, "inputs:ORM_texture", &packed);
    if orm {
        (material.roughness, material.metallic) = (1.0, 1.0);
    } else {
        if add(&mut material, scene, "inputs:reflectionroughness_texture", &[(Slot::Roughness, Some(Channel::R))]) {
            material.roughness = 1.0;
        }
        if add(&mut material, scene, "inputs:metallic_texture", &[(Slot::Metallic, Some(Channel::R))]) {
            material.metallic = 1.0;
        }
    }
    let coordinates = (!material.textures.is_empty()).then(|| {
        let mut c = Coordinates::named("st");
        c.scale = pair(input(shader, "inputs:texture_scale")).unwrap_or([1.0; 2]);
        c.translation = pair(input(shader, "inputs:texture_translate")).unwrap_or([0.0; 2]);
        c.rotation = input(shader, "inputs:texture_rotate").as_ref().and_then(float).unwrap_or(0.0);
        c
    });
    Look { material, coordinates }
}

/// A Material prim's look: UsdPreviewSurface or OmniPBR.
pub(crate) fn read(scene: &mut Scene, textures: &mut Textures<'_>, material: &Prim) -> Option<Look> {
    let name = material.path().name().unwrap_or_default().to_owned();
    for output in ["outputs:surface", "outputs:mdl:surface"] {
        let Ok(connections) = material.attribute(output).connections() else { continue };
        let Some(source) = connections.into_iter().next() else { continue };
        let shader = material.stage().prim(source.prim_path()).ok()?;
        let id = attr_token(&shader, "info:id").unwrap_or_default();
        if id == "UsdPreviewSurface" {
            return Some(preview(scene, textures, name, &shader));
        }
        if attr_value(&shader, "info:mdl:sourceAsset").is_some() || id.starts_with("Omni") {
            return Some(omni(scene, textures, name, &shader));
        }
    }
    None
}
