//! Binary STL: an 80-byte header, a triangle count, then 50 bytes per triangle.

use std::collections::HashMap;

use soliddraft_kernel_api::{FaceId, Mesh};

use crate::Welded;

/// The binary STL of `mesh`. The header names the part and the program; it never starts
/// with `solid` in any case, which some readers take for ASCII STL.
pub(crate) fn write(mesh: &Welded, name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(84 + 50 * mesh.triangles.len());
    let mut header = format!("Binary STL from SolidDraft, millimetres: {name}").into_bytes();
    header.resize(80, b' ');
    out.extend_from_slice(&header[..80]);
    out.extend_from_slice(&(mesh.triangles.len() as u32).to_le_bytes());
    for &t in &mesh.triangles {
        for v in std::iter::once(mesh.normal(t)).chain(t.map(|i| mesh.positions[i as usize])) {
            for c in v {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

/// The mesh of a kernel's binary STL, with one vertex per position, normals averaged over
/// the triangles that meet there, and one face for the whole field.
pub(crate) fn read_field(bytes: &[u8]) -> Option<Mesh> {
    let count = u32::from_le_bytes(bytes.get(80..84)?.try_into().ok()?) as usize;
    let (records, rest) = bytes[84..].as_chunks::<50>();
    if records.len() != count || !rest.is_empty() {
        return None;
    }
    let mut mesh = Mesh::default();
    let mut index: HashMap<[u32; 3], u32> = HashMap::new();
    let mut sums: Vec<[f64; 3]> = Vec::new();
    for record in records {
        let corner = |k: usize| -> [f32; 3] {
            std::array::from_fn(|i| {
                let at = 12 * (k + 1) + 4 * i;
                f32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
            })
        };
        let corners = [corner(0), corner(1), corner(2)];
        let [a, b, c] = corners.map(|p| p.map(f64::from));
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for p in corners {
            let id = *index.entry(p.map(f32::to_bits)).or_insert_with(|| {
                mesh.positions.push(p);
                sums.push([0.0; 3]);
                mesh.positions.len() as u32 - 1
            });
            mesh.indices.push(id);
            for (sum, n) in sums[id as usize].iter_mut().zip(normal) {
                *sum += n;
            }
        }
        mesh.triangle_faces.push(FaceId::from_raw(0));
    }
    mesh.normals = sums
        .into_iter()
        .map(|n| {
            let size = n.iter().map(|x| x * x).sum::<f64>().sqrt();
            if size > 0.0 { n.map(|x| (x / size) as f32) } else { [0.0; 3] }
        })
        .collect();
    Some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_mesh_reads_back_with_its_shared_vertices() {
        let positions = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let triangles = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let mesh = read_field(&write(&Welded { positions, triangles }, "tetrahedron")).unwrap();
        assert_eq!((mesh.positions.len(), mesh.indices.len()), (4, 12));
        assert!(crate::mesh::weld(&mesh).is_closed());
        assert!(read_field(&[0; 90]).is_none());
    }

    #[test]
    fn one_triangle_is_134_bytes() {
        let mesh = Welded { positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], triangles: vec![[0, 1, 2]] };
        let bytes = write(&mesh, "a name longer than the header has room for, which is cut at eighty bytes");
        assert_eq!(bytes.len(), 84 + 50);
        assert!(bytes.starts_with(b"Binary STL"));
        assert_eq!(u32::from_le_bytes(bytes[80..84].try_into().unwrap()), 1);
        let float = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert_eq!([float(84), float(88), float(92)], [0.0, 0.0, 1.0], "normal");
        assert_eq!([float(108), float(112), float(116)], [1.0, 0.0, 0.0], "second corner");
    }
}
