//! ECMA-363 §§9.2, 9.4, 9.5.2, 9.6.1, 9.7.5 and 9.8.3–4. Each model node references one
//! CLOD generator at its base resolution. The part is lit with flat face normals under
//! one opaque shader. Each callout is a node of its own: flat ribbons along its strokes,
//! seen from both sides, under a shader that gives one dark colour whatever the light.

use super::{Callout, Error, Scene, cross, difference, normalized};

const FILE_HEADER: u32 = 0x0044_3355;
const MODIFIER_CHAIN: u32 = 0xFFFF_FF14;
const MODEL_NODE: u32 = 0xFFFF_FF22;
const CLOD_MESH: u32 = 0xFFFF_FF31;
const CLOD_BASE_MESH: u32 = 0xFFFF_FF3B;
const SHADING_MODIFIER: u32 = 0xFFFF_FF45;
const LIT_TEXTURE_SHADER: u32 = 0xFFFF_FF53;
const MATERIAL_RESOURCE: u32 = 0xFFFF_FF54;

const MODEL: &str = "SolidDraft model";
const MESH: &str = "Mesh";
const SHADER: &str = "Shader";
const MATERIAL: &str = "Material";
const INK_SHADER: &str = "Callout shader";
const INK_MATERIAL: &str = "Callout material";

/// One triangle mesh under one node.
struct Part<'a> {
    node: &'a str,
    mesh: String,
    shader: &'a str,
    /// 1 shows front faces, 3 both sides.
    sides: u32,
    positions: std::borrow::Cow<'a, [[f32; 3]]>,
    triangles: std::borrow::Cow<'a, [[u32; 3]]>,
}

/// A mesh's positions and its triangles.
type Ribbons = (Vec<[f32; 3]>, Vec<[u32; 3]>);

/// A callout's strokes as flat ribbons in the plane it faces. The first two positions
/// straddle the first point of the first stroke: the point the leader ends on.
fn ribbons(callout: &Callout<'_>, index: usize) -> Result<Ribbons, Error> {
    let bad = Error::InvalidCallout(index);
    let facing = callout.facing.map(f64::from);
    let half = f64::from(callout.width_mm) / 2.0;
    if !(half.is_finite() && half > 0.0) || normalized(facing).is_none() {
        return Err(bad);
    }
    let (mut positions, mut triangles) = (Vec::new(), Vec::new());
    for stroke in callout.strokes {
        for pair in stroke.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if !a.iter().chain(&b).all(|x| x.is_finite()) {
                return Err(Error::NonFinitePosition);
            }
            // A stroke of no length has no ribbon. One along the facing lies in no plane
            // square to it, and takes a side of its own.
            let along = difference(b, a);
            let side = [facing, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
                .into_iter()
                .find_map(|across| normalized(cross(across, along)));
            let Some((side, _)) = side else { continue };
            let offset = |point: [f32; 3], sign: f64| -> [f32; 3] {
                std::array::from_fn(|i| (f64::from(point[i]) + sign * half * side[i]) as f32)
            };
            let first = positions.len() as u32;
            positions.extend([offset(a, -1.0), offset(a, 1.0), offset(b, 1.0), offset(b, -1.0)]);
            triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
        }
    }
    if triangles.is_empty() { Err(bad) } else { Ok((positions, triangles)) }
}

fn parts<'a>(scene: &'a Scene<'_>) -> Result<Vec<Part<'a>>, Error> {
    if scene.triangles.is_empty() || scene.positions_mm.is_empty() {
        return Err(Error::EmptyMesh);
    }
    let mut parts = vec![Part {
        node: MODEL,
        mesh: MESH.to_owned(),
        shader: SHADER,
        sides: 1,
        positions: scene.positions_mm.into(),
        triangles: scene.triangles.into(),
    }];
    for (index, callout) in scene.callouts.iter().enumerate() {
        let (positions, triangles) = ribbons(callout, index)?;
        parts.push(Part {
            node: callout.name,
            mesh: format!("Callout mesh {}", index + 1),
            shader: INK_SHADER,
            sides: 3,
            positions: positions.into(),
            triangles: triangles.into(),
        });
    }
    Ok(parts)
}

/// The bytes of the base mesh blocks, to size the file before it is written.
pub(super) fn base_mesh_size(scene: &Scene<'_>) -> Result<usize, Error> {
    let mut bytes = 0_u64;
    for part in parts(scene)? {
        // String, chain index, six counts, positions, then a normal and seven index
        // fields per face (the shading ID and a position/normal pair at each corner).
        bytes += 2
            + part.mesh.len() as u64
            + 7 * 4
            + 12 * part.positions.len() as u64
            + (12 + 7 * 4) * part.triangles.len() as u64;
    }
    if bytes > u64::from(u32::MAX) || bytes + 2048 > isize::MAX as u64 {
        return Err(Error::TooLarge);
    }
    Ok(bytes as usize)
}

pub(super) fn write(out: &mut Vec<u8>, scene: &Scene<'_>) -> Result<(), Error> {
    let parts = parts(scene)?;
    let start = out.len();
    let header = begin(out, FILE_HEADER);
    // ECMA-363 §9.4.1: negative major version before formal compliance validation.
    u16s(out, [0xFFFF, 0]);
    u32s(out, [0x0000_000C]); // No arithmetic compression; defined units.
    let sizes = out.len();
    out.extend_from_slice(&[0; 12]); // Declaration size (U32), file size (U64).
    u32s(out, [106]); // IANA UTF-8.
    out.extend_from_slice(&0.001_f64.to_le_bytes()); // Millimetres to metres.
    end(out, header);

    // The part: a lit blue grey. Callouts: one dark ink, given off rather than reflected,
    // so it reads the same from every side.
    write_shader(out, SHADER, MATERIAL, [0.17, 0.24, 0.34], [0.28, 0.49, 0.77], [0.15; 3], [0.0; 3]);
    if parts.len() > 1 {
        write_shader(out, INK_SHADER, INK_MATERIAL, [0.0; 3], [0.0; 3], [0.0; 3], [0.05, 0.07, 0.25]);
    }
    for part in &parts {
        let faces = part.triangles.len() as u32;
        let positions = part.positions.len() as u32;
        let chain = begin_chain(out, &part.mesh, 1, 1);
        let mesh = begin(out, CLOD_MESH);
        string(out, &part.mesh);
        // Chain index, mesh attributes, faces, positions, normals, colour and texture counts,
        // followed by one shading description without colours or textures.
        u32s(out, [0, 0, faces, positions, faces, 0, 0, 0, 1, 0, 0, 0]);
        u32s(out, [positions, positions]); // Minimum and maximum CLOD resolutions are equal.
        u32s(out, [1000, 1000, 1000]); // Quality factors; no progressive updates use them.
        f32s(out, [1.0; 5]); // Inverse quantization; the base mesh stores raw floats.
        f32s(out, [0.9, 0.5, 0.985]); // CLOD normal crease, update, and tolerance parameters.
        u32s(out, [0]); // No skeleton.
        end(out, mesh);
        end(out, chain);

        let chain = begin_chain(out, part.node, 0, 2);
        let node = begin(out, MODEL_NODE);
        string(out, part.node);
        u32s(out, [1]);
        string(out, ""); // The implicit world parent.
        f32s(out, [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        string(out, &part.mesh);
        u32s(out, [part.sides]);
        end(out, node);
        let shading = begin(out, SHADING_MODIFIER);
        string(out, part.node);
        u32s(out, [1, 1, 1, 1]); // Chain index, mesh flag, one shader list with one shader.
        string(out, part.shader);
        end(out, shading);
        end(out, chain);
    }
    let declarations = (out.len() - start) as u32;

    for part in &parts {
        let faces = part.triangles.len() as u32;
        let positions = part.positions.len() as u32;
        let mesh = begin(out, CLOD_BASE_MESH);
        string(out, &part.mesh);
        u32s(out, [0, faces, positions, faces, 0, 0, 0]);
        for &position in part.positions.iter() {
            if !position.iter().all(|x| x.is_finite()) {
                return Err(Error::NonFinitePosition);
            }
            f32s(out, position);
        }
        for (i, &[a, b, c]) in part.triangles.iter().enumerate() {
            let get = |index: u32| part.positions.get(index as usize).copied();
            let (Some(a), Some(b), Some(c)) = (get(a), get(b), get(c)) else {
                return Err(Error::InvalidTriangle(i));
            };
            let (normal, _) = normalized(cross(difference(b, a), difference(c, a))).ok_or(Error::InvalidTriangle(i))?;
            f32s(out, normal.map(|x| x as f32));
        }
        for (i, &[a, b, c]) in part.triangles.iter().enumerate() {
            // The no-compression profile replaces the range-coded face fields with raw U32s.
            let n = i as u32;
            u32s(out, [0, a, n, b, n, c, n]);
        }
        end(out, mesh);
    }
    let file_size = (out.len() - start) as u64;
    out[sizes..sizes + 4].copy_from_slice(&declarations.to_le_bytes());
    out[sizes + 4..sizes + 12].copy_from_slice(&file_size.to_le_bytes());
    Ok(())
}

fn write_shader(
    out: &mut Vec<u8>,
    shader_name: &str,
    material_name: &str,
    ambient: [f32; 3],
    diffuse: [f32; 3],
    specular: [f32; 3],
    emissive: [f32; 3],
) {
    // The shader comes first. Adobe Acrobat Reader leaves out a material that comes
    // before the shader naming it, and draws the mesh in its own grey.
    let shader = begin(out, LIT_TEXTURE_SHADER);
    string(out, shader_name);
    u32s(out, [1]); // Lighting on, no alpha test or vertex colours.
    f32s(out, [0.0]); // Alpha test reference.
    u32s(out, [0x617, 0x606, 1, 0, 0]); // Always pass, alpha blend, pass 0, no texture channels.
    string(out, material_name);
    end(out, shader);
    let material = begin(out, MATERIAL_RESOURCE);
    string(out, material_name);
    u32s(out, [0x3F]); // All six colour/surface attributes are present.
    f32s(out, ambient);
    f32s(out, diffuse);
    f32s(out, specular);
    f32s(out, emissive);
    f32s(out, [0.2, 1.0]); // Reflectivity, opacity.
    end(out, material);
}

fn begin_chain(out: &mut Vec<u8>, name: &str, kind: u32, count: u32) -> usize {
    let start = begin(out, MODIFIER_CHAIN);
    string(out, name);
    u32s(out, [kind, 0]); // No optional bounding data.
    pad(out, start);
    u32s(out, [count]);
    start
}

fn begin(out: &mut Vec<u8>, block_type: u32) -> usize {
    u32s(out, [block_type, 0, 0]); // Data size patched by end; metadata is empty.
    out.len()
}

fn end(out: &mut Vec<u8>, start: usize) {
    let size = (out.len() - start) as u32; // The variable-size base meshes were bounded up front.
    out[start - 8..start - 4].copy_from_slice(&size.to_le_bytes());
    pad(out, start);
}

fn pad(out: &mut Vec<u8>, start: usize) {
    let len = out.len();
    out.resize(len + (len - start).wrapping_neg() % 4, 0);
}

fn string(out: &mut Vec<u8>, s: &str) {
    // A name is UTF-8, as the file header says, with its length in bytes. Names are
    // bounded where the scene is taken in.
    u16s(out, [s.len() as u16]);
    out.extend_from_slice(s.as_bytes());
}

fn u16s<const N: usize>(out: &mut Vec<u8>, values: [u16; N]) {
    for x in values {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

fn u32s<const N: usize>(out: &mut Vec<u8>, values: [u32; N]) {
    for x in values {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

fn f32s<const N: usize>(out: &mut Vec<u8>, values: [f32; N]) {
    for x in values {
        out.extend_from_slice(&x.to_le_bytes());
    }
}
