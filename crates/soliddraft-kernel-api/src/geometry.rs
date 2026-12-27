//! Plain geometric value types that cross the kernel boundary.

use serde::{Deserialize, Serialize};

/// A point or vector in model space, in millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 3]", into = "[f64; 3]")]
pub struct Vec3 {
    /// X component.
    pub x: f64,
    /// Y component.
    pub y: f64,
    /// Z component.
    pub z: f64,
}

impl Vec3 {
    /// The origin.
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    /// The unit X axis.
    pub const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
    /// The unit Y axis.
    pub const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
    /// The unit Z axis.
    pub const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

    /// Builds a vector from its components.
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Vec3 { x, y, z }
    }

    /// Dot product.
    pub fn dot(self, o: Vec3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    /// Cross product.
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }

    /// Euclidean length.
    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    /// This vector scaled to unit length, or `None` when it is (nearly) zero or not finite.
    pub fn normalized(self) -> Option<Vec3> {
        let len = self.length();
        (len.is_finite() && len > 1e-12).then(|| self * (1.0 / len))
    }

    /// True when every component is finite.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// Distance to another point.
    pub fn distance(self, o: Vec3) -> f64 {
        (self - o).length()
    }
}

impl From<[f64; 3]> for Vec3 {
    fn from(a: [f64; 3]) -> Self {
        Vec3::new(a[0], a[1], a[2])
    }
}

impl From<Vec3> for [f64; 3] {
    fn from(v: Vec3) -> Self {
        [v.x, v.y, v.z]
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl std::ops::Mul<f64> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f64) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}

impl std::ops::Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

/// A point in the 2D coordinates of a sketch plane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 2]", into = "[f64; 2]")]
pub struct Point2 {
    /// Coordinate along the plane's X direction.
    pub u: f64,
    /// Coordinate along the plane's Y direction.
    pub v: f64,
}

impl Point2 {
    /// Builds a point from its plane coordinates.
    pub const fn new(u: f64, v: f64) -> Self {
        Point2 { u, v }
    }
}

impl From<[f64; 2]> for Point2 {
    fn from(a: [f64; 2]) -> Self {
        Point2::new(a[0], a[1])
    }
}

impl From<Point2> for [f64; 2] {
    fn from(p: Point2) -> Self {
        [p.u, p.v]
    }
}

/// A sketch plane: an origin and a right-handed frame whose Z axis is `normal`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plane {
    /// Origin of the plane's 2D coordinates.
    pub origin: Vec3,
    /// Unit normal. Extrusion goes along it by default.
    pub normal: Vec3,
    /// Unit direction of the plane's U axis, perpendicular to `normal`.
    pub x_dir: Vec3,
}

impl Plane {
    /// The world XY plane (normal +Z).
    pub const XY: Plane = Plane { origin: Vec3::ZERO, normal: Vec3::Z, x_dir: Vec3::X };
    /// The world YZ plane (normal +X).
    pub const YZ: Plane = Plane { origin: Vec3::ZERO, normal: Vec3::X, x_dir: Vec3::Y };
    /// The world ZX plane (normal +Y).
    pub const ZX: Plane = Plane { origin: Vec3::ZERO, normal: Vec3::Y, x_dir: Vec3::Z };

    /// The same plane moved so its origin is at `origin`.
    pub fn with_origin(self, origin: Vec3) -> Plane {
        Plane { origin, ..self }
    }

    /// The turn onto the plane's axes as a quaternion `[w, x, y, z]` whose largest part is 1
    /// and whose others are rounded to twelve decimals, within 1e-12 of the axes.
    pub fn turn(&self) -> [f64; 4] {
        let (x, y, z) = (self.x_dir, self.y_dir(), self.normal);
        // Each row is the quaternion times four of its parts in turn.
        let rows = [
            [1.0 + x.x + y.y + z.z, y.z - z.y, z.x - x.z, x.y - y.x],
            [y.z - z.y, 1.0 + x.x - y.y - z.z, x.y + y.x, z.x + x.z],
            [z.x - x.z, x.y + y.x, 1.0 - x.x + y.y - z.z, y.z + z.y],
            [x.y - y.x, z.x + x.z, y.z + z.y, 1.0 - x.x - y.y + z.z],
        ];
        let largest = (0..4).max_by(|&a, &b| rows[a][a].total_cmp(&rows[b][b])).expect("four rows");
        let row = rows[largest];
        std::array::from_fn(|i| if i == largest { 1.0 } else { (row[i] / row[largest] * 1e12).round() / 1e12 })
    }

    /// The plane turned by less than 1e-12 onto the axes [`turn`](Self::turn) gives. Everything
    /// drawn on such a plane has short exact numbers, and an exact backend works with them
    /// several times faster than with a frame of any sixteen digits.
    pub fn settled(self) -> Plane {
        let [w, a, b, c] = self.turn();
        let over = 1.0 / (w * w + a * a + b * b + c * c);
        let x = Vec3::new(w * w + a * a - b * b - c * c, 2.0 * (a * b + w * c), 2.0 * (a * c - w * b));
        let z = Vec3::new(2.0 * (a * c + w * b), 2.0 * (b * c - w * a), w * w - a * a - b * b + c * c);
        Plane { origin: self.origin, x_dir: x * over, normal: z * over }
    }

    /// The plane's V axis, `normal x x_dir`.
    pub fn y_dir(&self) -> Vec3 {
        self.normal.cross(self.x_dir)
    }

    /// Maps plane coordinates to model space.
    pub fn to_world(&self, p: Point2) -> Vec3 {
        self.origin + self.x_dir * p.u + self.y_dir() * p.v
    }

    /// Checks that the frame is finite, unit length and orthogonal.
    pub fn is_well_formed(&self) -> bool {
        let unit = |v: Vec3| v.is_finite() && (v.length() - 1.0).abs() < 1e-9;
        self.origin.is_finite() && unit(self.normal) && unit(self.x_dir) && self.normal.dot(self.x_dir).abs() < 1e-9
    }
}

/// An axis-aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aabb {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

impl Aabb {
    /// Length of the box diagonal.
    pub fn diagonal(&self) -> f64 {
        self.min.distance(self.max)
    }

    /// Centre of the box.
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
}

/// Which way a linear dimension between two points measures, as where its value is placed
/// says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimensionSide {
    /// Placed above or below the points: it measures across.
    Across,
    /// Placed beside them: it measures up.
    Up,
    /// Placed between them, or off a corner: it measures along the line that joins them.
    Along,
}

/// The way a dimension between `a` and `b` measures with its value at `at`. Outside the box
/// the two points span, the side the value is further out on decides, by the direction it
/// lies in from the box: within 30° of straight above or below measures across, within 30°
/// of straight beside measures up, and off a corner between them measures along. A span
/// that is narrow one way, as between a circle near an axis and the origin, is then no
/// harder to place above than a wide one.
pub fn dimension_side(a: [f64; 2], b: [f64; 2], at: [f64; 2]) -> DimensionSide {
    let beyond = |i: usize| (a[i].min(b[i]) - at[i]).max(at[i] - a[i].max(b[i])).max(0.0);
    let (beside, above) = (beyond(0), beyond(1));
    if above > beside * 3.0_f64.sqrt() {
        DimensionSide::Across
    } else if beside > above * 3.0_f64.sqrt() {
        DimensionSide::Up
    } else {
        DimensionSide::Along
    }
}

#[cfg(test)]
mod dimension_side_tests {
    use super::{DimensionSide, dimension_side};

    /// A centre 1.4 mm off the axis and 30 mm up, from the origin: above it measures across,
    /// however little to the side the value lands.
    #[test]
    fn the_side_a_value_is_placed_on_decides_what_it_measures() {
        let (origin, centre) = ([0.0, 0.0], [1.4, 30.0]);
        assert_eq!(dimension_side(origin, centre, [11.0, 70.0]), DimensionSide::Across);
        assert_eq!(dimension_side(origin, centre, [0.7, -20.0]), DimensionSide::Across);
        assert_eq!(dimension_side(origin, centre, [25.0, 36.0]), DimensionSide::Up);
        assert_eq!(dimension_side(origin, centre, [25.0, 55.0]), DimensionSide::Along);
        assert_eq!(dimension_side(origin, centre, [0.7, 15.0]), DimensionSide::Along);
    }
}
