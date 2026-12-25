//! Draws the result of a run as a small picture, without a window or a graphics card, so
//! the command line, an MCP client and the browser all get the same one.

use glam::{Vec2, Vec3};

use crate::document::{DisplayMesh, Document};

const WIDTH: usize = 640;
const HEIGHT: usize = 480;
/// Drawn this much larger, then averaged down.
const FINE: usize = 2;
const MARGIN: f32 = 0.08;
const PAPER: Vec3 = Vec3::new(247.0, 248.0, 250.0);
const LINE: Vec3 = Vec3::new(38.0, 44.0, 54.0);
/// One colour for each body in turn.
const BODIES: [Vec3; 4] = [
    Vec3::new(166.0, 178.0, 194.0),
    Vec3::new(226.0, 163.0, 92.0),
    Vec3::new(126.0, 178.0, 146.0),
    Vec3::new(186.0, 146.0, 190.0),
];

struct Canvas {
    width: usize,
    height: usize,
    colour: Vec<Vec3>,
    depth: Vec<f32>,
}

/// The isometric view from the front right, from above.
struct View {
    right: Vec3,
    up: Vec3,
    toward: Vec3,
    centre: Vec2,
    scale: f32,
}

impl View {
    fn around(points: impl Iterator<Item = Vec3>, width: f32, height: f32) -> Option<Self> {
        let toward = Vec3::new(1.0, -1.0, 1.0).normalize();
        let right = Vec3::new(1.0, 1.0, 0.0).normalize();
        let up = toward.cross(right);
        let flat = points.map(|p| Vec2::new(p.dot(right), p.dot(up))).filter(|p| p.is_finite());
        let (low, high) = flat.fold(None, |box_: Option<(Vec2, Vec2)>, p| {
            Some(box_.map_or((p, p), |(low, high)| (low.min(p), high.max(p))))
        })?;
        let size = (high - low).max(Vec2::splat(1e-3));
        let scale = (width / size.x).min(height / size.y) * (1.0 - 2.0 * MARGIN);
        Some(Self { right, up, toward, centre: (low + high) / 2.0, scale })
    }

    /// The pixel a point falls on, with its height toward the viewer as z.
    fn place(&self, p: Vec3, canvas: &Canvas) -> Vec3 {
        let flat = (Vec2::new(p.dot(self.right), p.dot(self.up)) - self.centre) * self.scale;
        Vec3::new(canvas.width as f32 / 2.0 + flat.x, canvas.height as f32 / 2.0 - flat.y, p.dot(self.toward))
    }
}

impl Canvas {
    fn put(&mut self, x: usize, y: usize, depth: f32, colour: Vec3) {
        let at = y * self.width + x;
        if depth > self.depth[at] {
            self.depth[at] = depth;
            self.colour[at] = colour;
        }
    }

    fn triangle(&mut self, [a, b, c]: [Vec3; 3], colour: Vec3) {
        let area = (b - a).truncate().perp_dot((c - a).truncate());
        if !area.is_finite() || area.abs() < 1e-9 {
            return;
        }
        let low = a.min(b).min(c).max(Vec3::ZERO);
        let high = a.max(b).max(c);
        for y in low.y as usize..=(high.y.max(0.0) as usize).min(self.height - 1) {
            for x in low.x as usize..=(high.x.max(0.0) as usize).min(self.width - 1) {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let share = |q: Vec3, r: Vec3| (q.truncate() - p).perp_dot(r.truncate() - p) / area;
                let (u, v, w) = (share(b, c), share(c, a), share(a, b));
                if u >= 0.0 && v >= 0.0 && w >= 0.0 {
                    self.put(x, y, u * a.z + v * b.z + w * c.z, colour);
                }
            }
        }
    }

    /// A line two pixels wide, drawn just in front of the faces it bounds.
    fn line(&mut self, a: Vec3, b: Vec3, lift: f32) {
        let steps = (b - a).truncate().abs().max_element().ceil().clamp(1.0, 4096.0);
        for i in 0..=steps as usize {
            let p = a.lerp(b, i as f32 / steps);
            for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let (x, y) = (p.x + dx, p.y + dy);
                if x >= 0.0 && y >= 0.0 && (x as usize) < self.width && (y as usize) < self.height {
                    self.put(x as usize, y as usize, p.z + lift, LINE);
                }
            }
        }
    }

    fn png(&self) -> Option<Vec<u8>> {
        let mut image = image::RgbImage::new(WIDTH as u32, HEIGHT as u32);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let mut sum = Vec3::ZERO;
            for dy in 0..FINE {
                for dx in 0..FINE {
                    sum += self.colour[(y as usize * FINE + dy) * self.width + x as usize * FINE + dx];
                }
            }
            *pixel = image::Rgb((sum / (FINE * FINE) as f32).to_array().map(|c| c.round().clamp(0.0, 255.0) as u8));
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(png.into_inner())
    }
}

/// A picture of every body of the part, as a PNG. `None` when it has none to draw.
pub(super) fn snapshot(doc: &mut Document) -> Option<Vec<u8>> {
    doc.show();
    let bodies = doc.display_bodies();
    let meshes: Vec<_> = bodies.iter().filter_map(|(_, body)| doc.readable_mesh(*body)).collect();
    draw(&meshes.iter().map(std::convert::AsRef::as_ref).collect::<Vec<&DisplayMesh>>())
}

fn draw(meshes: &[&DisplayMesh]) -> Option<Vec<u8>> {
    let (width, height) = (WIDTH * FINE, HEIGHT * FINE);
    let points = meshes.iter().flat_map(|m| m.positions.iter().copied());
    let view = View::around(points, width as f32, height as f32)?;
    let mut canvas =
        Canvas { width, height, colour: vec![PAPER; width * height], depth: vec![f32::NEG_INFINITY; width * height] };
    let light = (view.toward + view.up * 0.6 - view.right * 0.35).normalize();
    for (i, mesh) in meshes.iter().enumerate() {
        for corner in mesh.indices.as_chunks::<3>().0 {
            let at = |k: usize| mesh.positions.get(corner[k] as usize).copied();
            let (Some(a), Some(b), Some(c)) = (at(0), at(1), at(2)) else { continue };
            let normal = mesh.normals.get(corner[0] as usize).copied().unwrap_or(Vec3::Z);
            let shade = 0.5 + 0.5 * normal.dot(light).max(0.0);
            canvas.triangle([a, b, c].map(|p| view.place(p, &canvas)), BODIES[i % BODIES.len()] * shade);
        }
    }
    let lift = 1.5 / view.scale;
    for edge in meshes.iter().flat_map(|m| &m.edges) {
        for [start, end] in edge.segments.as_chunks::<2>().0 {
            canvas.line(view.place(*start, &canvas), view.place(*end, &canvas), lift);
        }
    }
    canvas.png()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_part_is_drawn_and_an_empty_one_is_not() {
        let png = snapshot(&mut crate::command_tools::board_bracket().scratch()).expect("a picture");
        let picture = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (WIDTH as u32, HEIGHT as u32));
        let paper = image::Rgb([247, 248, 250]);
        let drawn = picture.pixels().filter(|p| **p != paper).count();
        assert!((WIDTH * HEIGHT / 6..WIDTH * HEIGHT).contains(&drawn), "{drawn} pixels drawn");
        assert_eq!(*picture.get_pixel(0, 0), paper);
        assert!(snapshot(&mut Document::new("Part1", crate::startup::kernel())).is_none());
    }
}
