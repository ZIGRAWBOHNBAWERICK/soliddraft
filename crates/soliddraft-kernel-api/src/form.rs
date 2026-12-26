//! Freeform shapes: the cage a user pulls, and the smooth body that follows it.
//!
//! A cage is a closed mesh of four-sided faces. Each face becomes one smooth bicubic face of
//! the solid. [`Kernel::form_surface`](crate::Kernel::form_surface) gives those faces quickly,
//! in floating point, for drawing and picking;
//! [`Kernel::form_solid`](crate::Kernel::form_solid) builds the checked solid. Parts save
//! the cage, never the surface.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// The cage format this version reads and writes. It fixes the surface rule too: a change to
/// how a cage becomes a surface is a new format, and old parts keep the old rule.
pub const CAGE_FORM: u32 = 1;
/// The most faces a cage may have.
pub const MOST_CAGE_FACES: usize = 2000;
/// The furthest a cage point may be from the part's origin on any axis, in millimetres.
const FURTHEST_MM: f64 = 100_000.0;

/// A control cage in the part's own axes, in millimetres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cage {
    /// The format, [`CAGE_FORM`].
    pub form: u32,
    /// The points, each as three decimal numbers. The editor writes at most three decimals.
    pub points: Vec<[String; 3]>,
    /// The lasting number of each point.
    pub point_ids: Vec<u64>,
    /// The faces: four positions in `points`, counter-clockwise seen from outside. The first
    /// two set the face's u direction.
    pub faces: Vec<[u32; 4]>,
    /// The lasting number of each face. A face of the solid is named after it.
    pub face_ids: Vec<u64>,
    /// The next unused number. A number is never used again after its item is deleted.
    pub next_id: u64,
    /// The planes the cage is symmetric about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror: Vec<CageMirror>,
}

/// A plane of symmetry through the part's origin, with each point's image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CageMirror {
    /// The axis the plane is square to.
    pub axis: CageAxis,
    /// Pairs of positions in `points`. A point on the plane pairs with itself.
    pub points: Vec<[u32; 2]>,
}

/// An axis of the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CageAxis {
    /// The x axis.
    X,
    /// The y axis.
    Y,
    /// The z axis.
    Z,
}

impl CageAxis {
    /// The axis as an index into a point.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// One face of a cage's surface: a bicubic B-spline, in ordinary floating point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormPatch {
    /// The lasting number of the cage face.
    pub face: u64,
    /// The knots along u, from the face's first point to its second.
    pub knots_u: Vec<f64>,
    /// The knots along v.
    pub knots_v: Vec<f64>,
    /// The control points: `points[i][j]`, `i` along u and `j` along v. The normal
    /// `du x dv` points out of the body.
    pub points: Vec<Vec<Vec3>>,
}

/// What is wrong with a cage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CageFault {
    /// The lists do not fit together, or a number is not one this version reads.
    Unreadable,
    /// The faces do not bound one closed body.
    NotClosed,
    /// A face does not have four different points.
    FaceSides,
    /// Fewer than three or more than eight faces meet at a point.
    PointFaces,
    /// The two sides of a mirrored cage disagree.
    Mirror,
    /// The surface passes through itself.
    CrossesItself,
}

impl CageFault {
    /// The stable code of the refusal.
    pub fn code(self) -> &'static str {
        match self {
            CageFault::Unreadable => "form.unreadable",
            CageFault::NotClosed => "form.not-closed",
            CageFault::FaceSides => "form.face-sides",
            CageFault::PointFaces => "form.point-faces",
            CageFault::Mirror => "form.mirror",
            CageFault::CrossesItself => "form.crosses-itself",
        }
    }
}

/// Why a cage is refused, naming the points or faces at fault by their lasting numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CageRefusal {
    /// What is wrong.
    pub fault: CageFault,
    /// The points at fault.
    pub points: Vec<u64>,
    /// The faces at fault.
    pub faces: Vec<u64>,
}

impl CageRefusal {
    fn of(fault: CageFault) -> Self {
        CageRefusal { fault, points: Vec::new(), faces: Vec::new() }
    }

    fn at_points(fault: CageFault, points: Vec<u64>) -> Self {
        CageRefusal { points, ..Self::of(fault) }
    }

    fn at_faces(fault: CageFault, faces: Vec<u64>) -> Self {
        CageRefusal { faces, ..Self::of(fault) }
    }
}

impl fmt::Display for CageRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.fault {
            CageFault::Unreadable => "The cage could not be read",
            CageFault::NotClosed => "The cage is not one closed body",
            CageFault::FaceSides => "Each cage face needs four different points",
            CageFault::PointFaces => "Three to eight cage faces can meet at a point",
            CageFault::Mirror => "The two mirrored sides of the cage do not match",
            CageFault::CrossesItself => "The shape passes through itself",
        })?;
        for (what, ids) in [("point", &self.points), ("face", &self.faces)] {
            if let Some((last, rest)) = ids.split_last() {
                match rest {
                    [] => write!(f, " at {what} {last}")?,
                    _ => {
                        let rest: Vec<String> = rest.iter().take(8).map(u64::to_string).collect();
                        write!(f, " at {what}s {} and {last}", rest.join(", "))?
                    }
                }
            }
        }
        f.write_str(".")
    }
}

/// The value of a decimal number as a cage writes it: digits, with an optional sign and
/// fraction, within reach of the part.
fn number(text: &str) -> Option<f64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').map_or((unsigned, None), |(w, f)| (w, Some(f)));
    if text.len() > 32 || !digits(whole) || !fraction.is_none_or(digits) {
        return None;
    }
    text.parse().ok().filter(|v: &f64| v.abs() <= FURTHEST_MM)
}

impl Cage {
    /// Where point `index` is. `None` for no such point or a number that is not one.
    pub fn point(&self, index: usize) -> Option<Vec3> {
        let [x, y, z] = self.points.get(index)?;
        Some(Vec3::new(number(x)?, number(y)?, number(z)?))
    }

    /// Writes where point `index` is, to three decimals.
    pub fn set_point(&mut self, index: usize, to: Vec3) {
        let text = |v: f64| {
            let text = format!("{v:.3}");
            let text = text.trim_end_matches('0').trim_end_matches('.');
            if text == "-0" { "0".to_owned() } else { text.to_owned() }
        };
        if let Some(point) = self.points.get_mut(index) {
            *point = [text(to.x), text(to.y), text(to.z)];
        }
    }

    /// Checks that the cage is one closed body of four-sided faces, with three to eight
    /// faces at each point and matching mirrored sides. Whether the surface crosses itself
    /// is only known when the solid is built.
    pub fn check(&self) -> Result<(), CageRefusal> {
        let unreadable = || CageRefusal::of(CageFault::Unreadable);
        let distinct = |ids: &[u64]| {
            ids.iter().all(|id| *id < self.next_id) && ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
        };
        if self.form != CAGE_FORM
            || self.points.len() != self.point_ids.len()
            || self.faces.len() != self.face_ids.len()
            || self.faces.is_empty()
            || self.faces.len() > MOST_CAGE_FACES
            || self.points.len() > 4 * self.faces.len()
            || !distinct(&self.point_ids)
            || !distinct(&self.face_ids)
        {
            return Err(unreadable());
        }
        let points: Vec<Vec3> =
            (0..self.points.len()).map(|i| self.point(i)).collect::<Option<_>>().ok_or_else(unreadable)?;
        let id = |point: u32| self.point_ids[point as usize];

        // Each edge is run once each way, by the two faces beside it.
        let mut runs: BTreeMap<(u32, u32), usize> = BTreeMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            if face.iter().any(|p| *p as usize >= points.len()) {
                return Err(unreadable());
            }
            if face.iter().collect::<BTreeSet<_>>().len() != 4 {
                return Err(CageRefusal::at_faces(CageFault::FaceSides, vec![self.face_ids[f]]));
            }
            for k in 0..4 {
                let edge = (face[k], face[(k + 1) % 4]);
                if runs.insert(edge, f).is_some() {
                    return Err(CageRefusal::at_points(CageFault::NotClosed, vec![id(edge.0), id(edge.1)]));
                }
            }
        }
        if let Some((a, b)) = runs.keys().find(|(a, b)| !runs.contains_key(&(*b, *a))) {
            return Err(CageRefusal::at_points(CageFault::NotClosed, vec![id(*a), id(*b)]));
        }
        let mut around: Vec<Vec<usize>> = vec![Vec::new(); points.len()];
        for (f, face) in self.faces.iter().enumerate() {
            for p in face {
                around[*p as usize].push(f);
            }
        }
        for (p, faces) in around.iter().enumerate() {
            if !(3..=8).contains(&faces.len()) {
                return Err(CageRefusal::at_points(CageFault::PointFaces, vec![id(p as u32)]));
            }
            // The faces at a point make one ring; two rings are two sheets pinched together.
            let next = |f: usize| {
                let face = &self.faces[f];
                let k = face.iter().position(|q| *q as usize == p).expect("a face at the point");
                runs[&(p as u32, face[(k + 3) % 4])]
            };
            let mut ring = 1;
            let mut at = next(faces[0]);
            while at != faces[0] && ring <= faces.len() {
                ring += 1;
                at = next(at);
            }
            if ring != faces.len() {
                return Err(CageRefusal::at_points(CageFault::NotClosed, vec![id(p as u32)]));
            }
        }
        let mut reached = vec![false; self.faces.len()];
        let mut todo = vec![0];
        while let Some(f) = todo.pop() {
            if !std::mem::replace(&mut reached[f], true) {
                let face = &self.faces[f];
                todo.extend((0..4).map(|k| runs[&(face[(k + 1) % 4], face[k])]));
            }
        }
        if let Some(f) = reached.iter().position(|r| !r) {
            return Err(CageRefusal::at_faces(CageFault::NotClosed, vec![self.face_ids[f]]));
        }
        // Six times the volume the faces enclose. A cage turned inside out encloses less
        // than nothing.
        let volume: f64 = self
            .faces
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .map(|t| {
                let [a, b, c] = t.map(|p| points[p as usize]);
                a.dot(b.cross(c))
            })
            .sum();
        if volume <= 0.0 {
            return Err(unreadable());
        }
        self.check_mirrors(&points)
    }

    fn check_mirrors(&self, points: &[Vec3]) -> Result<(), CageRefusal> {
        // A face as the cycle of its points, from the lowest.
        let cycle = |face: [u32; 4]| {
            let first = (0..4).min_by_key(|k| face[*k]).expect("four points");
            [0, 1, 2, 3].map(|k| face[(first + k) % 4])
        };
        let faces: BTreeSet<[u32; 4]> = self.faces.iter().map(|f| cycle(*f)).collect();
        for mirror in &self.mirror {
            let axis = mirror.axis.index();
            let mut image: Vec<Option<u32>> = vec![None; points.len()];
            for [a, b] in &mirror.points {
                for (from, to) in [(*a, *b), (*b, *a)] {
                    let Some(slot) = image.get_mut(from as usize) else {
                        return Err(CageRefusal::of(CageFault::Unreadable));
                    };
                    if slot.replace(to).is_some_and(|before| before != to) {
                        let ids = vec![self.point_ids[from as usize]];
                        return Err(CageRefusal::at_points(CageFault::Mirror, ids));
                    }
                }
            }
            for (p, to) in image.iter().enumerate() {
                let matches = to.is_some_and(|to| {
                    let (here, there) = (points[p], points[to as usize]);
                    let (here, there) = ([here.x, here.y, here.z], [there.x, there.y, there.z]);
                    (0..3).all(|k| there[k] == if k == axis { -here[k] } else { here[k] })
                });
                if !matches {
                    return Err(CageRefusal::at_points(CageFault::Mirror, vec![self.point_ids[p]]));
                }
            }
            for (f, face) in self.faces.iter().enumerate() {
                // A reflection turns the face round, so its image runs the other way.
                let mut mirrored = face.map(|p| image[p as usize].expect("every point has an image"));
                mirrored.reverse();
                if !faces.contains(&cycle(mirrored)) {
                    return Err(CageRefusal::at_faces(CageFault::Mirror, vec![self.face_ids[f]]));
                }
            }
        }
        Ok(())
    }
}
