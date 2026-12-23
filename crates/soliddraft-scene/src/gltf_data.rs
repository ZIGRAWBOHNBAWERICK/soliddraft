//! A glTF file's binary data: its buffers, the buffer views meshopt compressed, the
//! accessors (quantised and sparse ones included) and Draco primitives.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use gltf::accessor::{DataType, Dimensions};
use serde_json::Value;

use crate::ImportError;
use crate::folder::{Folder, Refused};

/// The extensions that compress a buffer view with meshoptimizer's codecs.
const MESHOPT: [&str; 2] = ["EXT_meshopt_compression", "KHR_meshopt_compression"];

/// The most bytes one buffer view or accessor may ask for.
const LARGEST: usize = 1 << 30;

/// The most one file may make of its data, all told: what meshopt and Draco decompress,
/// and the zeros of accessors with no view. A few bytes can ask for any of them.
const DECODED: usize = LARGEST;

fn bad(what: impl std::fmt::Display) -> ImportError {
    ImportError(format!("the glTF file is damaged: {what}"))
}

/// The buffers of a file, and what has been decoded from them.
pub(crate) struct Data<'a> {
    buffers: Vec<Vec<u8>>,
    /// Decompressed meshopt views, by view index.
    decoded: HashMap<usize, Vec<u8>>,
    /// What is left of [`DECODED`].
    left: usize,
    base: &'a Path,
    folder: &'a Folder,
}

/// The bytes a URI names: a data URI, or a file in the folder.
pub(crate) fn uri_bytes(folder: &Folder, base: &Path, uri: &str, what: &str) -> Result<Vec<u8>, ImportError> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest
            .split_once(";base64,")
            .ok_or_else(|| ImportError("a glTF data URI that is not base64 is not read".into()))?;
        return base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| ImportError(format!("a glTF data URI is not valid base64: {e}")));
    }
    let name = percent_decode(uri);
    folder.read(base, &name).map_err(|refused| {
        ImportError(match refused {
            Refused::Missing | Refused::Unreadable => format!("{what} {name} cannot be read"),
            Refused::Outside => format!("{what} {name} is outside the folder of the opened file; it is not read"),
        })
    })
}

/// `%20` and the like in a relative URI.
fn percent_decode(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl<'a> Data<'a> {
    /// Loads every buffer. A meshopt fallback buffer is left empty: its views are read
    /// from the compressed data.
    pub(crate) fn load(
        document: &gltf::Document,
        mut blob: Option<Vec<u8>>,
        base: &'a Path,
        folder: &'a Folder,
    ) -> Result<Data<'a>, ImportError> {
        let mut buffers = Vec::new();
        for buffer in document.buffers() {
            let fallback =
                MESHOPT.iter().any(|e| buffer.extension_value(e).is_some_and(|v| v["fallback"] == Value::Bool(true)));
            let data = match buffer.source() {
                _ if fallback => Vec::new(),
                gltf::buffer::Source::Bin => {
                    blob.take().ok_or_else(|| ImportError("the file names a binary chunk it does not have".into()))?
                }
                gltf::buffer::Source::Uri(uri) => uri_bytes(folder, base, uri, "the glTF buffer")?,
            };
            if !fallback && data.len() < buffer.length() {
                return Err(ImportError(format!("buffer {} is shorter than it says", buffer.index())));
            }
            buffers.push(data);
        }
        Ok(Data { buffers, decoded: HashMap::new(), left: DECODED, base, folder })
    }

    /// A buffer view's bytes, decompressed when meshopt compressed it.
    pub(crate) fn view(&mut self, view: &gltf::buffer::View<'_>) -> Result<&[u8], ImportError> {
        if let Some(ext) = MESHOPT.iter().find_map(|e| view.extension_value(e)) {
            if !self.decoded.contains_key(&view.index()) {
                let bytes = self.meshopt(ext)?;
                self.decoded.insert(view.index(), bytes);
            }
            return Ok(&self.decoded[&view.index()]);
        }
        self.range(view.buffer().index(), view.offset(), view.length())
    }

    /// Takes `bytes` of decoded data from the file's limit.
    fn take(&mut self, bytes: usize) -> Result<(), ImportError> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| {
            ImportError(format!(
                "the glTF file unpacks to more than {} MiB, which this import does not read",
                DECODED >> 20
            ))
        })?;
        Ok(())
    }

    fn range(&self, buffer: usize, offset: usize, length: usize) -> Result<&[u8], ImportError> {
        let end = offset.checked_add(length).ok_or_else(|| bad("a view is out of range"))?;
        self.buffers.get(buffer).and_then(|b| b.get(offset..end)).ok_or_else(|| bad("a view is past its buffer"))
    }

    fn meshopt(&mut self, ext: &Value) -> Result<Vec<u8>, ImportError> {
        let number = |key: &str| ext[key].as_u64().and_then(|v| usize::try_from(v).ok());
        let (Some(buffer), Some(length), Some(stride), Some(count)) =
            (number("buffer"), number("byteLength"), number("byteStride"), number("count"))
        else {
            return Err(bad("a compressed view is incomplete"));
        };
        let size = count.checked_mul(stride).filter(|n| *n <= LARGEST && stride > 0 && stride <= 256);
        let size = size.ok_or_else(|| bad("a compressed view asks for too much"))?;
        self.take(size)?;
        let source = self.range(buffer, number("byteOffset").unwrap_or(0), length)?;
        let mut out = vec![0u8; size];
        let failed = |e: meshoptimizer::Error| bad(format!("a meshopt view does not decode: {e}"));
        let mode = ext["mode"].as_str().unwrap_or_default();
        match (mode, stride) {
            ("ATTRIBUTES", _) => {
                meshoptimizer::decode_vertex_buffer(&mut out, count, stride, source, source.len()).map_err(failed)?;
            }
            ("TRIANGLES" | "INDICES", 2) => {
                let mut indices = vec![0u16; count];
                if mode == "TRIANGLES" {
                    meshoptimizer::decode_index_buffer(&mut indices, count, source, source.len()).map_err(failed)?;
                } else {
                    meshoptimizer::decode_index_sequence(&mut indices, count, source, source.len()).map_err(failed)?;
                }
                out = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            }
            ("TRIANGLES" | "INDICES", 4) => {
                let mut indices = vec![0u32; count];
                if mode == "TRIANGLES" {
                    meshoptimizer::decode_index_buffer(&mut indices, count, source, source.len()).map_err(failed)?;
                } else {
                    meshoptimizer::decode_index_sequence(&mut indices, count, source, source.len()).map_err(failed)?;
                }
                out = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            }
            _ => return Err(bad("a compressed view has a mode this import does not know")),
        }
        match ext["filter"].as_str().unwrap_or("NONE") {
            "NONE" => {}
            "OCTAHEDRAL" => meshoptimizer::decode_filter_oct(&mut out, count, stride).map_err(failed)?,
            "QUATERNION" => meshoptimizer::decode_filter_quat(&mut out, count, stride).map_err(failed)?,
            "EXPONENTIAL" => meshoptimizer::decode_filter_exp(&mut out, count, stride).map_err(failed)?,
            "COLOR" => meshoptimizer::decode_filter_color(&mut out, count, stride).map_err(failed)?,
            other => return Err(bad(format!("the meshopt filter {other} is not known"))),
        }
        Ok(out)
    }

    /// An accessor's values, `count` elements of its width, normalised integers mapped to
    /// their range.
    pub(crate) fn values(&mut self, accessor: &gltf::Accessor<'_>) -> Result<Vec<f64>, ImportError> {
        let kind = accessor.data_type();
        let normalized = accessor.normalized();
        let width = width(accessor.dimensions());
        let count = accessor.count();
        let total = count.checked_mul(width).filter(|n| *n <= LARGEST / 8);
        let total = total.ok_or_else(|| bad("an accessor asks for too much"))?;
        let size = byte_size(kind);
        let element = width * size;
        let mut out = match accessor.view() {
            None => {
                self.take(total * size_of::<f64>())?;
                vec![0.0; total]
            }
            Some(view) => {
                let stride = view.stride().unwrap_or(element);
                let offset = accessor.offset();
                let bytes = self.view(&view)?;
                let mut out = Vec::with_capacity(total.min(bytes.len()));
                for i in 0..count {
                    let at = i.checked_mul(stride).and_then(|n| n.checked_add(offset));
                    let item = at.and_then(|at| bytes.get(at..at.checked_add(element)?));
                    let item = item.ok_or_else(|| bad("an accessor is past its view"))?;
                    out.extend(item.chunks_exact(size).map(|c| scalar(c, kind, normalized)));
                }
                out
            }
        };
        if let Some(sparse) = accessor.sparse() {
            let indices = sparse.indices();
            let index_kind = match indices.index_type() {
                gltf::accessor::sparse::IndexType::U8 => DataType::U8,
                gltf::accessor::sparse::IndexType::U16 => DataType::U16,
                gltf::accessor::sparse::IndexType::U32 => DataType::U32,
            };
            let step = byte_size(index_kind);
            let past = || bad("a sparse accessor is past its view");
            let at: Vec<usize> = self
                .view(&indices.view())?
                .get(indices.offset()..)
                .and_then(|b| b.get(..sparse.count().checked_mul(step)?))
                .ok_or_else(past)?
                .chunks_exact(step)
                .map(|c| scalar(c, index_kind, false) as usize)
                .collect();
            let values = sparse.values();
            let bytes = self
                .view(&values.view())?
                .get(values.offset()..)
                .and_then(|b| b.get(..sparse.count().checked_mul(element)?))
                .ok_or_else(past)?;
            for (item, index) in bytes.chunks_exact(element).zip(at) {
                let target = index.checked_mul(width).and_then(|i| out.get_mut(i..i + width)).ok_or_else(past)?;
                for (slot, c) in target.iter_mut().zip(item.chunks_exact(size)) {
                    *slot = scalar(c, kind, normalized);
                }
            }
        }
        Ok(out)
    }

    /// The mesh a Draco-compressed primitive holds.
    pub(crate) fn draco(&mut self, document: &gltf::Document, ext: &Value) -> Result<draco_core::Mesh, ImportError> {
        let view = ext["bufferView"].as_u64().and_then(|i| document.views().nth(usize::try_from(i).ok()?));
        let view = view.ok_or_else(|| bad("a Draco primitive names no buffer view"))?;
        let left = self.left as u64;
        let limits = draco_core::DecodeLimits::default()
            .with_max_decoded_bytes(left)
            .with_max_points(left)
            .with_max_faces(left / FACE_BYTES as u64);
        let bytes: Cow<'_, [u8]> = Cow::Borrowed(self.view(&view)?);
        let mesh = draco_core::MeshDecoder::new()
            .decode_bytes(&bytes, limits)
            .map_err(|e| bad(format!("a Draco primitive does not decode: {e}")))?;
        let values: usize = (0..mesh.num_attributes())
            .map(|i| {
                let a = mesh.attribute(i);
                mesh.num_points() * usize::from(a.num_components()) * a.data_type().byte_length()
            })
            .sum();
        self.take(values.saturating_add(mesh.num_faces() * FACE_BYTES))?;
        Ok(mesh)
    }

    /// A texture's bytes, from its image's URI; else why not, and its name.
    pub(crate) fn texture(&self, uri: &str) -> Result<Vec<u8>, (Refused, String)> {
        if uri.starts_with("data:") {
            return uri_bytes(self.folder, self.base, uri, "the texture")
                .map_err(|_| (Refused::Unreadable, "a texture in a data URI".to_owned()));
        }
        let name = percent_decode(uri);
        self.folder.read(self.base, &name).map_err(|refused| (refused, name))
    }
}

/// The bytes of one decoded triangle.
const FACE_BYTES: usize = 12;

/// The values of the Draco attribute with `id`, in point order, read as `accessor` says
/// its integers are normalised.
pub(crate) fn draco_values(
    mesh: &draco_core::Mesh,
    id: u64,
    accessor: &gltf::Accessor<'_>,
) -> Result<Vec<f64>, ImportError> {
    use draco_core::DataType as Draco;
    let attribute = (0..mesh.num_attributes())
        .map(|i| mesh.attribute(i))
        .find(|a| u64::from(a.unique_id()) == id)
        .ok_or_else(|| bad("a Draco primitive lacks an attribute it names"))?;
    let kind = match attribute.data_type() {
        Draco::Int8 => DataType::I8,
        Draco::Uint8 => DataType::U8,
        Draco::Int16 => DataType::I16,
        Draco::Uint16 => DataType::U16,
        Draco::Uint32 => DataType::U32,
        Draco::Float32 => DataType::F32,
        _ => return Err(bad("a Draco attribute has a type glTF does not use")),
    };
    if usize::from(attribute.num_components()) != width(accessor.dimensions()) {
        return Err(bad("a Draco attribute is not the width its accessor says"));
    }
    let bytes = attribute.read_packed_bytes(mesh.num_points()).map_err(bad)?;
    Ok(bytes.chunks_exact(byte_size(kind)).map(|c| scalar(c, kind, accessor.normalized())).collect())
}

/// How many numbers one element has.
pub(crate) fn width(d: Dimensions) -> usize {
    match d {
        Dimensions::Scalar => 1,
        Dimensions::Vec2 => 2,
        Dimensions::Vec3 => 3,
        Dimensions::Vec4 | Dimensions::Mat2 => 4,
        Dimensions::Mat3 => 9,
        Dimensions::Mat4 => 16,
    }
}

fn byte_size(kind: DataType) -> usize {
    match kind {
        DataType::I8 | DataType::U8 => 1,
        DataType::I16 | DataType::U16 => 2,
        DataType::U32 | DataType::F32 => 4,
    }
}

fn scalar(c: &[u8], kind: DataType, normalized: bool) -> f64 {
    let (value, largest) = match kind {
        DataType::I8 => (f64::from(i8::from_le_bytes([c[0]])), 127.0),
        DataType::U8 => (f64::from(c[0]), 255.0),
        DataType::I16 => (f64::from(i16::from_le_bytes([c[0], c[1]])), 32767.0),
        DataType::U16 => (f64::from(u16::from_le_bytes([c[0], c[1]])), 65535.0),
        DataType::U32 => (f64::from(u32::from_le_bytes([c[0], c[1], c[2], c[3]])), f64::from(u32::MAX)),
        DataType::F32 => return f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]])),
    };
    if normalized { (value / largest).max(-1.0) } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_data_has_one_limit_a_file() {
        // Two meshopt views of 96 bytes each: either fits in 150, both do not.
        let vertices = [0u8; 96];
        let mut packed = vec![0u8; meshoptimizer::encode_vertex_buffer_bound(8, 12).unwrap()];
        let size = packed.len();
        let used = meshoptimizer::encode_vertex_buffer(&mut packed, size, &vertices, 8, 12).unwrap();
        let view = serde_json::json!({
            "buffer": 0, "byteLength": 96,
            "extensions": { "EXT_meshopt_compression": {
                "buffer": 0, "byteLength": used, "byteStride": 12, "count": 8, "mode": "ATTRIBUTES"
            } }
        });
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "extensionsUsed": ["EXT_meshopt_compression"],
            "buffers": [{ "byteLength": used.max(96) }],
            "bufferViews": [view.clone(), view],
        });
        let document = gltf::Document::from_json(serde_json::from_value(json).unwrap()).unwrap();
        packed.resize(used.max(96), 0);
        let folder = Folder::of(&std::env::temp_dir().join("x.glb")).unwrap();
        let mut data = Data::load(&document, Some(packed), Path::new("."), &folder).unwrap();
        data.left = 150;
        let views: Vec<_> = document.views().collect();
        assert_eq!(data.view(&views[0]).unwrap().len(), 96);
        assert_eq!(data.view(&views[0]).unwrap().len(), 96, "a view decoded once is counted once");
        let refused = data.view(&views[1]).unwrap_err().to_string();
        assert!(refused.contains("unpacks to more than"), "{refused}");
    }

    #[test]
    fn percent_escapes_decode() {
        assert_eq!(percent_decode("a%20b.bin"), "a b.bin");
        assert_eq!(percent_decode("plain.bin"), "plain.bin");
        assert_eq!(percent_decode("bad%2"), "bad%2");
    }
}
