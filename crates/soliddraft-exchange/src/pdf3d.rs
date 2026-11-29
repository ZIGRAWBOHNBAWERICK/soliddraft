//! Interactive PDF 1.7 for one static indexed triangle mesh, named cameras and callouts
//! that each view shows or hides.
//!
//! The in-tree U3D encoder implements the uncompressed static CLOD subset of
//! [ECMA-363, 3rd edition](https://ecma-international.org/publications-and-standards/standards/ecma-363/).
//! There are no external encoders, proprietary SDKs, or embedded scripts. The PDF objects follow
//! [ISO 32000-1 §13.6](https://opensource.adobe.com/dc-acrobat-sdk-docs/pdfstandards/PDF32000_2008.pdf).
//! Activate the model in a 3D-capable reader such as Adobe Acrobat Reader; ordinary PDF readers
//! show the inactive appearance. This module does not encode textures, animation, exact surfaces,
//! or semantic PMI. It does not extract geometry or choose engineering values.
//!
//! A callout is line work beside the model: a node of its own in the 3D artwork, named, which
//! each view's node array (§13.6.4.5) shows or hides. [`lettering`] draws a callout's text,
//! frame and leader for a view. A view is a perspective camera, or a parallel one that
//! shows a stated height of model space across the lesser side of the annotation.

pub mod lettering;
mod u3d;

use std::collections::HashSet;
use std::fmt;
use std::io::Write as _;

/// Neutral model geometry and saved cameras, in a shared right-handed world coordinate system.
#[derive(Debug)]
pub struct Scene<'a> {
    /// Vertex positions in millimetres, as stored in the U3D mesh.
    pub positions_mm: &'a [[f32; 3]],
    /// Zero-based position indices. Winding is counterclockwise when viewed from the front.
    pub triangles: &'a [[u32; 3]],
    /// Saved cameras in menu order; the first is the default. At least one is required.
    pub views: &'a [View<'a>],
    /// Line work beside the model, each shown by the views it names.
    pub callouts: &'a [Callout<'a>],
}

/// Line work beside the model: a callout's leader, frame and lettering.
#[derive(Debug)]
pub struct Callout<'a> {
    /// A unique, non-blank name: the callout's node in the reader's model tree.
    pub name: &'a str,
    /// Polylines in millimetres. The first point of the first one is where the leader
    /// ends on the model.
    pub strokes: &'a [Vec<[f32; 3]>],
    /// The normal of the plane the lettering lies in.
    pub facing: [f32; 3],
    /// The width a stroke is drawn at, in millimetres.
    pub width_mm: f32,
    /// The views that show it, by index into [`Scene::views`]. Every other view hides it.
    pub views: &'a [usize],
}

/// A named camera framing the mesh.
#[derive(Debug)]
pub struct View<'a> {
    /// A unique, non-blank display name.
    pub name: &'a str,
    /// Camera position in millimetres.
    pub eye_mm: [f32; 3],
    /// Point the camera looks at and orbits, in millimetres.
    pub target_mm: [f32; 3],
    /// Up direction, not parallel to the viewing direction.
    pub up: [f32; 3],
    /// Perspective field of view in degrees, strictly between 0 and 180.
    pub fov_degrees: f32,
    /// For a parallel view, the height of model space it shows, in millimetres, more than
    /// zero. `None` for a perspective view.
    pub parallel_height_mm: Option<f32>,
}

/// A scene outside the supported 3D PDF subset.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// No triangles or positions.
    EmptyMesh,
    /// At least one position is not finite.
    NonFinitePosition,
    /// Triangle at this zero-based index has a missing corner or zero area.
    InvalidTriangle(usize),
    /// At least one named view is required.
    NoViews,
    /// View at this zero-based index has an invalid name or camera.
    InvalidView(usize),
    /// Callout at this zero-based index has an invalid or duplicate name, no stroke to
    /// draw, no width, or names a view the scene does not have.
    InvalidCallout(usize),
    /// The scene exceeds a U3D block or PDF file limit.
    TooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::EmptyMesh => f.write_str("3D PDF requires a non-empty triangle mesh"),
            Self::NonFinitePosition => f.write_str("3D PDF mesh contains a non-finite position"),
            Self::InvalidTriangle(i) => write!(f, "3D PDF triangle {i} has an invalid index or zero area"),
            Self::NoViews => f.write_str("3D PDF requires at least one named view"),
            Self::InvalidView(i) => write!(f, "3D PDF view {i} has an invalid or duplicate name or an invalid camera"),
            Self::InvalidCallout(i) => {
                write!(f, "3D PDF callout {i} has an invalid or duplicate name, nothing to draw or an unknown view")
            }
            Self::TooLarge => f.write_str("3D PDF scene exceeds the supported file size"),
        }
    }
}

impl std::error::Error for Error {}

/// Encodes a one-page PDF with a click-to-activate U3D annotation and the supplied saved views.
/// Unsupported geometry and cameras are returned as errors rather than omitted or replaced.
pub fn encode(scene: &Scene<'_>) -> Result<Vec<u8>, Error> {
    if scene.views.is_empty() {
        return Err(Error::NoViews);
    }
    // A callout's name is its node's: unique, also against the model's own node, and
    // short enough for a U3D string.
    let mut nodes = HashSet::with_capacity(scene.callouts.len() + 1);
    nodes.insert("SolidDraft model");
    for (i, callout) in scene.callouts.iter().enumerate() {
        let name = callout.name;
        if name.trim().is_empty()
            || name.len() > 200
            || name.chars().any(char::is_control)
            || !nodes.insert(name)
            || callout.views.iter().any(|view| *view >= scene.views.len())
        {
            return Err(Error::InvalidCallout(i));
        }
    }
    let mesh_size = u3d::base_mesh_size(scene)?;
    let mut pdf = Pdf { bytes: Vec::with_capacity(mesh_size.saturating_add(2048)), offsets: [0; 7] };
    pdf.bytes.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    pdf.object(1, b"<< /Type /Catalog /Pages 2 0 R >>");
    pdf.object(2, b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>");
    pdf.object(3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 612] /Resources << >> /Annots [4 0 R] >>");
    pdf.object(
        4,
        b"<< /Type /Annot /Subtype /3D /Rect [36 36 576 576] /Contents (Interactive 3D model) \
          /3DD 5 0 R /3DV 0 /3DI true /3DA << /A /XA /TB true >> /AP << /N 7 0 R >> >>",
    );
    pdf.begin(5);
    pdf.bytes.extend_from_slice(b"<< /Type /3D /Subtype /U3D /Length 6 0 R /DV 0 /VA [\n");
    let mut names = HashSet::with_capacity(scene.views.len());
    for (i, view) in scene.views.iter().enumerate() {
        if view.name.trim().is_empty() || view.name.chars().any(char::is_control) || !names.insert(view.name) {
            return Err(Error::InvalidView(i));
        }
        let (matrix, orbit) = camera(view).ok_or(Error::InvalidView(i))?;
        write_view(&mut pdf.bytes, view, matrix, orbit, i, scene.callouts);
    }
    pdf.bytes.extend_from_slice(b"] >>\nstream\n");
    let start = pdf.bytes.len();
    u3d::write(&mut pdf.bytes, scene)?;
    let length = pdf.bytes.len() - start;
    pdf.bytes.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.begin(6);
    writeln!(pdf.bytes, "{length}\nendobj").unwrap();

    // PDF readers without 3D support still show why the page is otherwise empty.
    let appearance = b"0.95 0.96 0.98 rg 0 0 540 540 re f\n\
                       0.18 0.22 0.28 rg BT /F1 18 Tf 155 264 Td (Activate 3D model in a 3D PDF reader) Tj ET";
    pdf.begin(7);
    writeln!(
        pdf.bytes,
        "<< /Type /XObject /Subtype /Form /BBox [0 0 540 540] \
         /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> \
         /Length {} >>\nstream",
        appearance.len(),
    )
    .unwrap();
    pdf.bytes.extend_from_slice(appearance);
    pdf.bytes.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.finish()
}

/// A PDF text string: UTF-16BE with its byte order mark, in hexadecimal.
fn text_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(b"<FEFF");
    for unit in text.encode_utf16() {
        write!(out, "{unit:04X}").unwrap();
    }
    out.push(b'>');
}

fn write_view(
    out: &mut Vec<u8>,
    view: &View<'_>,
    matrix: [f64; 12],
    orbit: f64,
    index: usize,
    callouts: &[Callout<'_>],
) {
    out.extend_from_slice(b"<< /Type /3DView /XN ");
    text_string(out, view.name);
    out.extend_from_slice(b" /MS /M /C2W [");
    for number in matrix {
        write!(out, " {number}").unwrap();
    }
    write!(out, " ] /CO {orbit} /P << /Type /3DProjection ").unwrap();
    match view.parallel_height_mm {
        // One unit of camera space is scaled to 1/height of the annotation's lesser
        // side (ISO 32000-1 table 302), so that height of the model fills it.
        Some(height) => write!(out, "/Subtype /O /OB /Min /OS {}", 1.0 / f64::from(height)).unwrap(),
        // The field of view spans that same lesser side (/PS). Adobe Acrobat Reader does
        // not activate a model whose perspective view leaves /PS out.
        None => write!(out, "/Subtype /P /N 0.01 /FOV {} /PS /Min", view.fov_degrees).unwrap(),
    }
    out.extend_from_slice(b" >> /LS << /Type /3DLightingScheme /Subtype /CAD >>");
    // Every callout is named in every view, shown or hidden, so a view does not depend
    // on the one seen before it.
    if !callouts.is_empty() {
        out.extend_from_slice(b" /NR false /NA [");
        for callout in callouts {
            out.extend_from_slice(b"\n<< /Type /3DNode /N ");
            text_string(out, callout.name);
            writeln!(out, " /V {} >>", callout.views.contains(&index)).unwrap();
        }
        out.push(b']');
    }
    out.extend_from_slice(b" >>\n");
}

fn camera(view: &View<'_>) -> Option<([f64; 12], f64)> {
    if !(0.0 < view.fov_degrees && view.fov_degrees < 180.0) {
        return None;
    }
    if view.parallel_height_mm.is_some_and(|height| !(height.is_finite() && height > 0.0)) {
        return None;
    }
    let eye = view.eye_mm.map(f64::from);
    let sight = difference(view.target_mm, view.eye_mm);
    let (forward, distance) = normalized(sight)?;
    if distance > f64::from(f32::MAX) {
        return None;
    }
    // PDF's camera looks along +Z, with +X screen-right and +Y screen-up.
    let (right, _) = normalized(cross(sight, view.up.map(f64::from)))?;
    let up = cross(right, forward);
    let [rx, ry, rz] = right;
    let [ux, uy, uz] = up;
    let [fx, fy, fz] = forward;
    let [ex, ey, ez] = eye;
    Some(([rx, ry, rz, ux, uy, uz, fx, fy, fz, ex, ey, ez], distance))
}

fn difference(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|i| f64::from(a[i]) - f64::from(b[i]))
}

fn cross([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> [f64; 3] {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn normalized(v: [f64; 3]) -> Option<([f64; 3], f64)> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (length.is_finite() && length > 0.0).then(|| (v.map(|x| x / length), length))
}

struct Pdf {
    bytes: Vec<u8>,
    offsets: [usize; 7],
}

impl Pdf {
    fn begin(&mut self, id: usize) {
        self.offsets[id - 1] = self.bytes.len();
        writeln!(self.bytes, "{id} 0 obj").unwrap();
    }

    fn object(&mut self, id: usize, body: &[u8]) {
        self.begin(id);
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
    }

    fn finish(mut self) -> Result<Vec<u8>, Error> {
        let xref = self.bytes.len();
        if xref as u64 > 9_999_999_999 {
            return Err(Error::TooLarge);
        }
        let size = self.offsets.len() + 1;
        writeln!(self.bytes, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
        for offset in self.offsets {
            writeln!(self.bytes, "{offset:010} 00000 n ").unwrap();
        }
        write!(self.bytes, "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",).unwrap();
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIANGLE: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    const VIEW: View<'static> = View {
        name: "Top",
        eye_mm: [0.0, 0.0, 4.0],
        target_mm: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_degrees: 35.0,
        parallel_height_mm: None,
    };

    #[test]
    fn refuses_out_of_range_and_degenerate_triangles() {
        for triangles in [[[0, 1, 3]], [[0, 1, 1]]] {
            assert_eq!(
                encode(&Scene { positions_mm: &TRIANGLE, triangles: &triangles, views: &[VIEW], callouts: &[] }),
                Err(Error::InvalidTriangle(0)),
            );
        }
    }

    #[test]
    fn refuses_parallel_camera_up_and_ambiguous_view_names() {
        let scene = Scene {
            positions_mm: &TRIANGLE,
            triangles: &[[0, 1, 2]],
            views: &[VIEW, View { name: "Parallel", up: [0.0, 0.0, 1.0], ..VIEW }],
            callouts: &[],
        };
        assert_eq!(encode(&scene), Err(Error::InvalidView(1)));
        assert_eq!(encode(&Scene { views: &[VIEW, VIEW], ..scene }), Err(Error::InvalidView(1)));
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// The names of the model nodes of a U3D stream, in file order.
    fn nodes(u3d: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        let mut at = 0;
        while at + 12 <= u3d.len() {
            let (kind, size) = (u32_at(u3d, at), u32_at(u3d, at + 4) as usize);
            if kind == 0xFFFF_FF14 {
                // A modifier chain: its blocks follow its own name, attributes and count.
                let name = u16::from_le_bytes(u3d[at + 12..at + 14].try_into().unwrap()) as usize;
                let inner = at + 12 + (2 + name + 8).next_multiple_of(4) + 4;
                if u32_at(u3d, inner) == 0xFFFF_FF22 {
                    let length = u16::from_le_bytes(u3d[inner + 12..inner + 14].try_into().unwrap()) as usize;
                    found.push(String::from_utf8(u3d[inner + 14..inner + 14 + length].to_vec()).unwrap());
                }
            }
            at += 12 + size.next_multiple_of(4);
        }
        found
    }

    /// The types of a U3D stream's blocks that lie in no other block, in file order.
    fn block_types(u3d: &[u8]) -> Vec<u32> {
        let (mut at, mut types) = (0, Vec::new());
        while at + 12 <= u3d.len() {
            types.push(u32_at(u3d, at));
            at += 12 + (u32_at(u3d, at + 4) as usize).next_multiple_of(4);
        }
        types
    }

    #[test]
    fn callouts_are_nodes_that_each_view_shows_or_hides() {
        let strokes = vec![vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2.0], [1.0, 0.0, 2.0]]];
        let callout = |name: &'static str, views: &'static [usize]| Callout {
            name,
            strokes: &strokes,
            facing: [0.0, -1.0, 0.0],
            width_mm: 0.1,
            views,
        };
        let side = View { name: "Side \u{d8}", parallel_height_mm: Some(8.0), ..VIEW };
        let scene = Scene {
            positions_mm: &TRIANGLE,
            triangles: &[[0, 1, 2]],
            views: &[VIEW, side],
            callouts: &[callout("Bore fit (Top)", &[0]), callout("Bore fit (Side)", &[1])],
        };
        let pdf = encode(&scene).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        // Each view names both callouts: its own shown, the other's hidden.
        let hex = |name: &str| name.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
        let node = |name: &str, shown: bool| format!("<< /Type /3DNode /N <FEFF{}> /V {shown} >>", hex(name));
        let views: Vec<&str> = text.split("<< /Type /3DView").skip(1).collect();
        assert_eq!(views.len(), 2);
        assert!(views[0].contains(&node("Bore fit (Top)", true)) && views[0].contains(&node("Bore fit (Side)", false)));
        assert!(views[1].contains(&node("Bore fit (Top)", false)) && views[1].contains(&node("Bore fit (Side)", true)));
        // A perspective view keeps its field of view; a parallel one fills the lesser
        // side of the annotation with its 8 mm.
        assert!(views[0].contains("/Subtype /P /N 0.01 /FOV 35 /PS /Min"));
        assert!(views[1].contains("/Subtype /O /OB /Min /OS 0.125"), "{}", views[1]);
        assert!(views[1].contains(&format!("/XN <FEFF{}>", hex("Side \u{d8}"))));

        // The artwork has the part's node and one node for each callout.
        // The header's binary marker is not text, so the stream is found in the bytes.
        let start = pdf.windows(7).position(|window| window == b"stream\n").unwrap() + 7;
        let length: usize = text.split("6 0 obj\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
        let u3d = &pdf[start..start + length];
        assert_eq!(nodes(u3d), ["SolidDraft model", "Bore fit (Top)", "Bore fit (Side)"]);

        // Each shader lies ahead of the material it names, or Adobe Acrobat Reader draws
        // the part and the callouts in its own grey.
        assert_eq!(block_types(u3d)[..5], [0x0044_3355, 0xFFFF_FF53, 0xFFFF_FF54, 0xFFFF_FF53, 0xFFFF_FF54]);

        // Without callouts the file is the part alone, with no node array.
        let bare = encode(&Scene { callouts: &[], ..scene }).unwrap();
        assert!(!String::from_utf8_lossy(&bare).contains("/NA"));
        assert!(bare.len() < pdf.len());
    }

    #[test]
    fn refuses_callouts_it_cannot_draw_or_place() {
        let strokes = vec![vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]];
        let good = Callout { name: "Fit", strokes: &strokes, facing: [0.0, 0.0, 1.0], width_mm: 0.1, views: &[0] };
        let scene = |callouts: &[Callout<'_>]| {
            encode(&Scene { positions_mm: &TRIANGLE, triangles: &[[0, 1, 2]], views: &[VIEW], callouts })
        };
        assert!(scene(&[Callout { ..good }]).is_ok());
        let point = vec![vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]];
        for (bad, at) in [
            (vec![Callout { name: " ", ..good }], 0),
            (vec![Callout { ..good }, Callout { ..good }], 1),
            (vec![Callout { name: "SolidDraft model", ..good }], 0),
            (vec![Callout { views: &[1], ..good }], 0),
            (vec![Callout { width_mm: 0.0, ..good }], 0),
            (vec![Callout { facing: [0.0; 3], ..good }], 0),
            (vec![Callout { strokes: &point, ..good }], 0),
        ] {
            assert_eq!(scene(&bad), Err(Error::InvalidCallout(at)));
        }
        let parallel = View { parallel_height_mm: Some(0.0), ..VIEW };
        assert_eq!(
            encode(&Scene { positions_mm: &TRIANGLE, triangles: &[[0, 1, 2]], views: &[parallel], callouts: &[] }),
            Err(Error::InvalidView(0))
        );
    }
}
