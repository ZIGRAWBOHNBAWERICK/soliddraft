//! The cage as it is saved, and the rules a legal one keeps.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::number::Num;
use crate::topology::{Topology, edge, next};

/// The most faces a cage takes.
pub const MAX_FACES: usize = 2000;

/// The version of the file form this crate reads and writes.
const FORM: u32 = 1;

/// A point, in millimetres in the part's own axes.
pub type Point = [Num; 3];

/// One of the part's axes. A mirror on an axis reflects across the plane through the
/// origin that the axis is normal to.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// The plane x = 0.
    X,
    /// The plane y = 0.
    Y,
    /// The plane z = 0.
    Z,
}

impl Axis {
    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// A mirror the cage keeps: every point has an image, and every face too.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mirror {
    pub(crate) axis: Axis,
    /// The position of each point's image.
    pub(crate) image: Vec<u32>,
}

impl Mirror {
    /// The axis reflected.
    pub fn axis(&self) -> Axis {
        self.axis
    }

    /// The position in the point list of each point's image.
    pub fn image(&self) -> &[u32] {
        &self.image
    }
}

/// Why a cage or an edit is not taken. `Display` is the sentence for the user; points and
/// faces are named by their lasting ids.
#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
pub enum Refusal {
    /// Some edge is not shared by two faces that run along it in opposite directions, or
    /// the faces do not make one body.
    #[error("The cage is not one closed body at {}.", named("face", faces))]
    NotClosed {
        /// Faces where it is open, doubled or separate.
        faces: Vec<u32>,
    },
    /// A face without four different corners.
    #[error("A face takes four different points: see {}.", named("face", faces))]
    FaceSides {
        /// The faces.
        faces: Vec<u32>,
    },
    /// A point with fewer than three faces or more than eight.
    #[error("Three to eight faces meet at a point: see {}.", named("point", points))]
    PointFaces {
        /// The points.
        points: Vec<u32>,
    },
    /// A mirror the two sides do not agree with.
    #[error("The two sides of the mirror do not match at {}.", named("point", points))]
    Mirror {
        /// The points without a matching image.
        points: Vec<u32>,
    },
    /// Fields of a file that do not agree with each other.
    #[error("The cage cannot be read: {0}.")]
    Format(String),
    /// An edit that cannot be made as asked.
    #[error("{0}")]
    Edit(String),
}

impl Refusal {
    /// The code the shared file form gives this refusal, where it gives one.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Refusal::NotClosed { .. } => Some("form.not-closed"),
            Refusal::FaceSides { .. } => Some("form.face-sides"),
            Refusal::PointFaces { .. } => Some("form.point-faces"),
            Refusal::Mirror { .. } => Some("form.mirror"),
            Refusal::Format(_) | Refusal::Edit(_) => None,
        }
    }

    pub(crate) fn edit(message: impl Into<String>) -> Refusal {
        Refusal::Edit(message.into())
    }

    pub(crate) fn too_large() -> Refusal {
        Refusal::edit("A cage takes at most 2,000 faces.")
    }

    pub(crate) fn out_of_range() -> Refusal {
        Refusal::edit("That takes the cage more than ten million millimetres from the origin.")
    }
}

fn named(noun: &str, ids: &[u32]) -> String {
    const SHOWN: usize = 6;
    let listed: Vec<String> = ids.iter().take(SHOWN).map(u32::to_string).collect();
    let plural = if ids.len() == 1 { "" } else { "s" };
    let more = match ids.len().saturating_sub(SHOWN) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!("{noun}{plural} {}{more}", listed.join(", "))
}

/// A legal cage: one closed body of four-cornered faces, three to eight of them at each
/// point, whose mirrors agree. Its points and faces carry ids that are never used again.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct Cage {
    pub(crate) points: Vec<Point>,
    pub(crate) point_ids: Vec<u32>,
    /// Corners by position in `points`, counter-clockwise seen from outside. The first two
    /// set the face's u direction.
    pub(crate) faces: Vec<[u32; 4]>,
    pub(crate) face_ids: Vec<u32>,
    pub(crate) next_id: u32,
    /// At most one per axis, in axis order.
    pub(crate) mirrors: Vec<Mirror>,
    /// For each face a loop made: its id and the id of the face it was cut from.
    pub(crate) split_from: Vec<[u32; 2]>,
}

/// The cage as the file spells it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    form: u32,
    points: Vec<Point>,
    point_ids: Vec<u32>,
    faces: Vec<Vec<u32>>,
    face_ids: Vec<u32>,
    next_id: u32,
    #[serde(default)]
    mirror: Vec<WrittenMirror>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    split_from: Vec<[u32; 2]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenMirror {
    axis: Axis,
    points: Vec<[u32; 2]>,
}

impl From<Cage> for Written {
    fn from(cage: Cage) -> Written {
        let mirror = cage
            .mirrors
            .iter()
            .map(|mirror| WrittenMirror {
                axis: mirror.axis,
                points: (0u32..)
                    .zip(&mirror.image)
                    .filter(|(point, image)| point <= *image)
                    .map(|(point, &image)| [point, image])
                    .collect(),
            })
            .collect();
        Written {
            form: FORM,
            points: cage.points,
            point_ids: cage.point_ids,
            faces: cage.faces.iter().map(|face| face.to_vec()).collect(),
            face_ids: cage.face_ids,
            next_id: cage.next_id,
            mirror,
            split_from: cage.split_from,
        }
    }
}

impl TryFrom<Written> for Cage {
    type Error = Refusal;

    fn try_from(written: Written) -> Result<Cage, Refusal> {
        if written.form != FORM {
            return Err(Refusal::Format(format!("form {} is from a newer version", written.form)));
        }
        if written.faces.len() != written.face_ids.len() {
            return Err(Refusal::Format("faces and face ids differ in number".into()));
        }
        let mut faces = Vec::with_capacity(written.faces.len());
        let mut odd = Vec::new();
        for (face, &id) in written.faces.iter().zip(&written.face_ids) {
            match <[u32; 4]>::try_from(face.as_slice()) {
                Ok(face) => faces.push(face),
                Err(_) => odd.push(id),
            }
        }
        if !odd.is_empty() {
            return Err(Refusal::FaceSides { faces: odd });
        }
        let count = written.points.len();
        if written.point_ids.len() != count {
            return Err(Refusal::Format("points and point ids differ in number".into()));
        }
        let mut mirrors = Vec::with_capacity(written.mirror.len());
        for mirror in written.mirror {
            let mut image = vec![None; count];
            // Points paired two ways, then points in no pair.
            let mut wrong = BTreeSet::new();
            for [a, b] in mirror.points {
                if a as usize >= count || b as usize >= count {
                    return Err(Refusal::Format("a mirror names a point that is not there".into()));
                }
                for (from, to) in [(a, b), (b, a)] {
                    let had = *image[from as usize].get_or_insert(to);
                    if had != to {
                        wrong.extend([from, to, had].map(|point| written.point_ids[point as usize]));
                    }
                }
            }
            let unpaired = image.iter().zip(&written.point_ids).filter(|(to, _)| to.is_none());
            wrong.extend(unpaired.map(|(_, &id)| id));
            if !wrong.is_empty() {
                return Err(Refusal::Mirror { points: wrong.into_iter().collect() });
            }
            mirrors.push(Mirror { axis: mirror.axis, image: image.into_iter().flatten().collect() });
        }
        mirrors.sort_by_key(|mirror| mirror.axis);
        Cage::checked(Cage {
            points: written.points,
            point_ids: written.point_ids,
            faces,
            face_ids: written.face_ids,
            next_id: written.next_id,
            mirrors,
            split_from: written.split_from,
        })
    }
}

impl Cage {
    /// Reads a cage in its file form. A refusal keeps its code and the ids it names, which
    /// reading through `serde` turns into text.
    pub fn from_json(text: &str) -> Result<Cage, Refusal> {
        let written: Written = serde_json::from_str(text).map_err(|error| Refusal::Format(error.to_string()))?;
        Cage::try_from(written)
    }

    /// The cage in its file form.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("strings and numbers always write")
    }

    /// The cage as it takes the place of `earlier`, the one a part holds. Numbers are never
    /// used again: the next one does not go down, and a number below `earlier`'s next one
    /// is taken only if `earlier` has it. What loops have cut from what is never forgotten.
    pub fn in_place_of(mut self, earlier: &Cage) -> Result<Cage, Refusal> {
        let had: BTreeSet<u32> = earlier.point_ids.iter().chain(&earlier.face_ids).copied().collect();
        let mut ids = self.point_ids.iter().chain(&self.face_ids);
        if let Some(&id) = ids.find(|&&id| id < earlier.next_id && !had.contains(&id)) {
            return Err(Refusal::edit(format!(
                "Number {id} belonged to something this cage no longer has. A new point or face takes a number from {} up.",
                earlier.next_id
            )));
        }
        self.next_id = self.next_id.max(earlier.next_id);
        for &[face, from] in &earlier.split_from {
            if self.split_from.iter().all(|&[own, _]| own != face) {
                self.split_from.push([face, from]);
            }
        }
        self.split_from.sort_unstable();
        Cage::checked(self)
    }

    /// For each face a loop has made: its id and the id of the face it was cut from.
    pub fn split_from(&self) -> &[[u32; 2]] {
        &self.split_from
    }

    /// The points.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// The lasting id of each point.
    pub fn point_ids(&self) -> &[u32] {
        &self.point_ids
    }

    /// The faces, as positions in the point list, counter-clockwise seen from outside.
    pub fn faces(&self) -> &[[u32; 4]] {
        &self.faces
    }

    /// The lasting id of each face.
    pub fn face_ids(&self) -> &[u32] {
        &self.face_ids
    }

    /// The next id a new point or face takes.
    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    /// The mirrors the cage keeps.
    pub fn mirrors(&self) -> &[Mirror] {
        &self.mirrors
    }

    /// The position of the point with this id.
    pub fn point_index(&self, id: u32) -> Option<usize> {
        self.point_ids.iter().position(|&other| other == id)
    }

    /// The position of the face with this id.
    pub fn face_index(&self, id: u32) -> Option<usize> {
        self.face_ids.iter().position(|&other| other == id)
    }

    /// The cage if it keeps every rule.
    pub(crate) fn checked(cage: Cage) -> Result<Cage, Refusal> {
        cage.check_fields()?;
        cage.check_body()?;
        cage.check_mirrors()?;
        Ok(cage)
    }

    fn check_fields(&self) -> Result<(), Refusal> {
        let format = |what: &str| Err(Refusal::Format(what.into()));
        if self.points.len() != self.point_ids.len() {
            return format("points and point ids differ in number");
        }
        if self.faces.len() > MAX_FACES {
            return Err(Refusal::too_large());
        }
        for ids in [&self.point_ids, &self.face_ids] {
            let mut seen = BTreeSet::new();
            if !ids.iter().all(|&id| id < self.next_id && seen.insert(id)) {
                return format("an id is repeated or not below next_id");
            }
        }
        let count = self.points.len();
        let mut odd = Vec::new();
        for (face, &id) in self.faces.iter().zip(&self.face_ids) {
            if face.iter().any(|&corner| corner as usize >= count) {
                return format("a face names a point that is not there");
            }
            if face.iter().collect::<BTreeSet<_>>().len() != 4 {
                odd.push(id);
            }
        }
        if !odd.is_empty() {
            return Err(Refusal::FaceSides { faces: odd });
        }
        if self.mirrors.windows(2).any(|pair| pair[0].axis == pair[1].axis) {
            return format("a mirror axis is listed twice");
        }
        // A piece's number is newer than the number of the face it was cut from, so following
        // them back always ends.
        let mut pieces = BTreeSet::new();
        let older = |&[face, from]: &[u32; 2]| from < face && face < self.next_id && pieces.insert(face);
        if !self.split_from.iter().all(older) {
            return format("split_from must pair a face with an older one, once each");
        }
        Ok(())
    }

    fn check_body(&self) -> Result<(), Refusal> {
        if self.faces.is_empty() {
            return Err(Refusal::Format("there are no faces".into()));
        }
        // Each directed edge once, and its reverse once.
        let topology = Topology::new(self.points.len(), &self.faces);
        let mut open = BTreeSet::new();
        for (index, face) in self.faces.iter().enumerate() {
            for corner in 0..4 {
                let (a, b) = (face[corner], face[(corner + 1) % 4]);
                if topology.face_along(a, b) != Some(index) {
                    open.extend(topology.face_along(a, b).map(|other| self.face_ids[other]));
                    open.insert(self.face_ids[index]);
                }
                if topology.face_along(b, a).is_none() {
                    open.insert(self.face_ids[index]);
                }
            }
        }
        if !open.is_empty() {
            return Err(Refusal::NotClosed { faces: open.into_iter().collect() });
        }
        let odd: Vec<u32> = (0..self.points.len())
            .filter(|&point| !(3..=8).contains(&topology.around(point).len()))
            .map(|point| self.point_ids[point])
            .collect();
        if !odd.is_empty() {
            return Err(Refusal::PointFaces { points: odd });
        }
        // The faces at a point make one ring, not two that only touch there.
        for point in 0..self.points.len() {
            if topology.ring(&self.faces, point as u32).len() != topology.around(point).len() {
                return Err(Refusal::NotClosed {
                    faces: topology.around(point).iter().map(|&f| self.face_ids[f]).collect(),
                });
            }
        }
        // One body.
        let mut reached = vec![false; self.faces.len()];
        let mut queue = vec![0];
        reached[0] = true;
        while let Some(face) = queue.pop() {
            for &corner in &self.faces[face] {
                let back = topology.face_along(next(&self.faces[face], corner), corner);
                if let Some(other) = back.filter(|&other| !reached[other]) {
                    reached[other] = true;
                    queue.push(other);
                }
            }
        }
        let apart: Vec<u32> =
            (0..self.faces.len()).filter(|&face| !reached[face]).map(|face| self.face_ids[face]).collect();
        if !apart.is_empty() {
            return Err(Refusal::NotClosed { faces: apart });
        }
        Ok(())
    }

    fn check_mirrors(&self) -> Result<(), Refusal> {
        let count = self.points.len();
        let faces: HashSet<[u32; 4]> = if self.mirrors.is_empty() {
            HashSet::new()
        } else {
            self.faces.iter().map(|&face| turned(face)).collect()
        };
        let mut wrong = BTreeSet::new();
        for (position, mirror) in self.mirrors.iter().enumerate() {
            let image = &mirror.image;
            let pairs = image.len() == count
                && image.iter().enumerate().all(|(point, &to)| image.get(to as usize) == Some(&(point as u32)));
            if !pairs {
                return Err(Refusal::Format("a mirror does not pair the points".into()));
            }
            for (point, &to) in image.iter().enumerate() {
                if reflect(1 << mirror.axis.index(), self.points[point]) != self.points[to as usize]
                    || self.mirrors[..position]
                        .iter()
                        .any(|other| image[other.image[point] as usize] != other.image[to as usize])
                {
                    wrong.insert(self.point_ids[point]);
                }
            }
            // The image of a face runs the other way round.
            for face in &self.faces {
                let [a, b, c, d] = face.map(|corner| image[corner as usize]);
                if !faces.contains(&turned([a, d, c, b])) {
                    wrong.extend(face.iter().map(|&corner| self.point_ids[corner as usize]));
                }
            }
        }
        if !wrong.is_empty() {
            return Err(Refusal::Mirror { points: wrong.into_iter().collect() });
        }
        Ok(())
    }

    /// The edges whose two ends are in one place.
    pub(crate) fn closed_edges(&self) -> BTreeSet<(u32, u32)> {
        self.faces
            .iter()
            .flat_map(|face| (0..4).map(|k| edge(face[k], face[(k + 1) % 4])))
            .filter(|&(a, b)| self.points[a as usize] == self.points[b as usize])
            .collect()
    }

    /// The position of the face with these corners, read in either direction.
    pub(crate) fn faces_by_corners(&self) -> BTreeMap<[u32; 4], usize> {
        self.faces.iter().enumerate().map(|(index, face)| (sorted(*face), index)).collect()
    }

    /// Every combination of the mirrors, the identity first: the axes each one reflects,
    /// as bits, and the position it takes each point to.
    pub(crate) fn mirror_group(&self) -> Vec<(u8, Vec<u32>)> {
        let mut group = vec![(0u8, (0..self.points.len() as u32).collect::<Vec<_>>())];
        for mirror in &self.mirrors {
            for index in 0..group.len() {
                let (flips, image) = &group[index];
                let composed = image.iter().map(|&p| mirror.image[p as usize]).collect();
                group.push((flips | 1 << mirror.axis.index(), composed));
            }
        }
        group
    }
}

/// The corners in increasing order, which names a face whatever way it is read.
pub(crate) fn sorted(mut face: [u32; 4]) -> [u32; 4] {
    face.sort_unstable();
    face
}

/// The corners starting at the smallest, which keeps the direction.
fn turned(mut face: [u32; 4]) -> [u32; 4] {
    let first = (0..4).min_by_key(|&corner| face[corner]).unwrap_or(0);
    face.rotate_left(first);
    face
}

/// The point with the coordinates of the axes in `flips` negated.
pub(crate) fn reflect(flips: u8, point: Point) -> Point {
    std::array::from_fn(|axis| if flips & 1 << axis == 0 { point[axis] } else { point[axis].negated() })
}
