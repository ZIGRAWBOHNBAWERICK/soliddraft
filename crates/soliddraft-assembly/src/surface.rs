//! The surface of an imported mesh: the material of each of its faces, where each vertex
//! falls in the texture images, and the images themselves.
//!
//! A mesh reference body keeps a surface only when it has a texture or more than one
//! material; a body with one plain material is coloured by the assembly, as before.
//!
//! `surface.bin` (little-endian):
//!
//! | Bytes | Field |
//! |---|---|
//! | 4 | magic `DWSF` |
//! | 4 | version, `u32` 1 |
//! | 4 + n | the description, length-prefixed JSON |
//! | 8 per vertex | texture coordinates, `2 x f32`, origin at the bottom left |
//! | per image | its bytes, as the description's lengths say |

use std::sync::Arc;

use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 4] = b"DWSF";
const VERSION: u32 = 1;

/// What a texture drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    /// The base colour.
    BaseColor,
    /// Opacity.
    Opacity,
    /// The metallic factor.
    Metallic,
    /// The roughness factor.
    Roughness,
    /// A tangent-space normal map, +Y up.
    Normal,
    /// Ambient occlusion.
    Occlusion,
    /// Emitted colour.
    Emissive,
}

/// The channel a one-value texture reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Red.
    R,
    /// Green.
    G,
    /// Blue.
    B,
    /// Alpha.
    A,
}

/// What a texture does past its edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wrap {
    /// Tiles.
    #[default]
    Repeat,
    /// Holds its edge.
    Clamp,
    /// Tiles, every other copy mirrored.
    Mirror,
}

/// One texture map of a material.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    /// What it drives.
    pub slot: Slot,
    /// Index into the images.
    pub image: u32,
    /// The channel a one-value slot reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    /// Wrapping across and up.
    #[serde(default)]
    pub wrap: [Wrap; 2],
}

/// A material: its constant factors and its texture maps. A factor multiplies the
/// texture of its slot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceMaterial {
    /// Its name in the file.
    pub name: String,
    /// Base colour, sRGB, with alpha for opacity.
    pub base_color: [f64; 4],
    /// Metallic factor, 0 to 1.
    pub metallic: f64,
    /// Roughness factor, 0 to 1.
    pub roughness: f64,
    /// True when a texture drives the colour in the file.
    pub textured: bool,
    /// Emitted colour, sRGB.
    #[serde(default, skip_serializing_if = "is_black")]
    pub emissive: [f64; 3],
    /// The texture maps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<Texture>,
}

fn is_black(c: &[f64; 3]) -> bool {
    *c == [0.0; 3]
}

impl SurfaceMaterial {
    /// A material with no texture.
    pub fn plain(name: impl Into<String>, base_color: [f64; 4], metallic: f64, roughness: f64) -> SurfaceMaterial {
        SurfaceMaterial {
            name: name.into(),
            base_color,
            metallic,
            roughness,
            textured: false,
            emissive: [0.0; 3],
            textures: Vec::new(),
        }
    }

    /// The texture driving `slot`, if any.
    pub fn texture(&self, slot: Slot) -> Option<&Texture> {
        self.textures.iter().find(|t| t.slot == slot)
    }
}

/// A texture image, as its file held it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Its name, without a folder or an extension.
    pub name: String,
    /// Its type, such as "image/png".
    pub mime: String,
    /// The image file's bytes.
    pub data: Arc<[u8]>,
}

impl Image {
    /// The file extension its type takes.
    pub fn extension(&self) -> &'static str {
        match self.mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/ktx2" => "ktx2",
            "image/bmp" => "bmp",
            "image/tiff" => "tif",
            "image/x-exr" => "exr",
            "image/x-tga" => "tga",
            _ => "img",
        }
    }

    /// The type of an image with these bytes and this file name.
    pub fn mime_of(data: &[u8], name: &str) -> &'static str {
        let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        match data {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
            [0xab, b'K', b'T', b'X', b' ', b'2', b'0', ..] => "image/ktx2",
            [0x76, 0x2f, 0x31, 0x01, ..] => "image/x-exr",
            [b'B', b'M', ..] => "image/bmp",
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "image/tiff",
            _ if ext == "tga" => "image/x-tga",
            _ => "application/octet-stream",
        }
    }
}

/// The surface of one mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    /// The materials its faces take.
    pub materials: Vec<SurfaceMaterial>,
    /// The material of each face of the mesh.
    pub faces: Vec<Option<u32>>,
    /// The id of the appearance the import gave the body's component. While the
    /// component keeps it, an export writes this surface; another appearance, chosen
    /// since, replaces it.
    pub colour: Option<String>,
    /// Texture coordinates per vertex of the mesh, origin at the bottom left; empty when
    /// no material has a texture.
    pub uvs: Vec<[f32; 2]>,
    /// The images the textures show.
    pub images: Vec<Image>,
}

#[derive(Serialize, Deserialize)]
struct Description {
    materials: Vec<SurfaceMaterial>,
    faces: Vec<Option<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    colour: Option<String>,
    uvs: usize,
    images: Vec<ImageEntry>,
}

#[derive(Serialize, Deserialize)]
struct ImageEntry {
    name: String,
    mime: String,
    bytes: usize,
}

impl Surface {
    /// The binary form. The same surface always gives the same bytes.
    pub fn encode(&self) -> Vec<u8> {
        let description = Description {
            materials: self.materials.clone(),
            faces: self.faces.clone(),
            colour: self.colour.clone(),
            uvs: self.uvs.len(),
            images: self
                .images
                .iter()
                .map(|i| ImageEntry { name: i.name.clone(), mime: i.mime.clone(), bytes: i.data.len() })
                .collect(),
        };
        let json = serde_json::to_vec(&description).expect("a surface always serialises");
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend(VERSION.to_le_bytes());
        out.extend((json.len() as u32).to_le_bytes());
        out.extend(json);
        out.extend(self.uvs.iter().flatten().flat_map(|v| v.to_le_bytes()));
        for i in &self.images {
            out.extend_from_slice(&i.data);
        }
        out
    }

    /// A surface from its binary form.
    pub fn decode(bytes: &[u8]) -> Result<Surface, String> {
        let damaged = || "the surface of the mesh is damaged".to_owned();
        let mut at = 0usize;
        let mut take = |n: usize| {
            let end = at.checked_add(n).filter(|end| *end <= bytes.len()).ok_or_else(damaged)?;
            let slice = &bytes[at..end];
            at = end;
            Ok::<&[u8], String>(slice)
        };
        let u32_of = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if take(4)? != MAGIC {
            return Err(damaged());
        }
        let version = u32_of(take(4)?);
        if version != VERSION {
            return Err(format!("the surface of the mesh needs a newer SolidDraft (version {version})"));
        }
        let len = u32_of(take(4)?) as usize;
        let description: Description = serde_json::from_slice(take(len)?).map_err(|_| damaged())?;
        let uvs = take(description.uvs.checked_mul(8).ok_or_else(damaged)?)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| [f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]])])
            .collect();
        let mut images = Vec::with_capacity(description.images.len().min(1024));
        for i in description.images {
            images.push(Image { name: i.name, mime: i.mime, data: take(i.bytes)?.into() });
        }
        let surface = Surface {
            materials: description.materials,
            faces: description.faces,
            colour: description.colour,
            uvs,
            images,
        };
        let count = surface.materials.len() as u32;
        let images = surface.images.len() as u32;
        if surface.faces.iter().flatten().any(|m| *m >= count)
            || surface.materials.iter().flat_map(|m| &m.textures).any(|t| t.image >= images)
        {
            return Err(damaged());
        }
        Ok(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_round_trip_and_damage_is_refused() {
        let mut material = SurfaceMaterial::plain("paint", [1.0, 0.5, 0.0, 1.0], 0.0, 0.5);
        material.textures.push(Texture { slot: Slot::BaseColor, image: 0, channel: None, wrap: [Wrap::Clamp; 2] });
        let surface = Surface {
            materials: vec![material],
            faces: vec![Some(0), None],
            colour: Some("import-1-paint".into()),
            uvs: vec![[0.0, 1.0], [0.25, 0.5]],
            images: vec![Image { name: "a".into(), mime: "image/png".into(), data: vec![1, 2, 3].into() }],
        };
        let bytes = surface.encode();
        assert_eq!(Surface::decode(&bytes).unwrap(), surface);
        assert!(Surface::decode(&bytes[..bytes.len() - 1]).is_err());
        let mut wrong = surface.clone();
        wrong.faces[0] = Some(7);
        assert!(Surface::decode(&wrong.encode()).is_err());
    }
}
