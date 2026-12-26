//! The cage and what makes it legal.

use catallax_numbers::{Rational, Refusal, Sign};
use std::collections::{BTreeMap, BTreeSet};

/// The most faces a cage may have.
pub const MAX_CAGE_FACES: usize = 2000;

/// A cage that is not legal: which rule it breaks, and where.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CageFault {
    /// Stable code of the form `form.reason`.
    pub code: &'static str,
    /// What is wrong, for people.
    pub detail: String,
    /// The ids of the points it is about, in ascending order.
    pub points: Vec<u64>,
    /// The ids of the faces it is about, in ascending order.
    pub faces: Vec<u64>,
}

impl From<CageFault> for Refusal {
    fn from(fault: CageFault) -> Self {
        Self::new(fault.code, fault.detail)
    }
}

/// A mirror plane through the origin, with each point of the cage paired
/// with its image. A point on the plane is its own image.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CageMirror {
    /// The axis square to the plane: 0, 1 or 2 for x, y or z.
    pub axis: usize,
    /// Every point once, as a position in the cage's list.
    pub pairs: Vec<[usize; 2]>,
}

/// An edge of a cage and its two faces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CageEdge {
    /// The end points, in the direction the first face runs along it.
    pub ends: [usize; 2],
    /// The two faces. The first comes earlier in the cage's list.
    pub faces: [usize; 2],
    /// Which side of each face it is. Side `i` runs from corner `i` to the
    /// next.
    pub sides: [usize; 2],
}

/// A legal cage: one closed body of four-sided faces.
#[derive(Clone, Debug)]
pub struct FormCage {
    points: Vec<[Rational; 3]>,
    point_ids: Vec<u64>,
    faces: Vec<[usize; 4]>,
    face_ids: Vec<u64>,
    edges: Vec<CageEdge>,
    fans: Vec<Vec<[usize; 2]>>,
}

fn listed(ids: &[u64]) -> String {
    const SHOWN: usize = 8;
    let mut text = ids.iter().take(SHOWN).map(u64::to_string).collect::<Vec<_>>().join(", ");
    if ids.len() > SHOWN {
        text.push_str(&format!(" and {} more", ids.len() - SHOWN));
    }
    text
}

fn named(kind: &str, ids: &[u64]) -> String {
    let s = if ids.len() == 1 { "" } else { "s" };
    format!("{kind}{s} {}", listed(ids))
}

/// Six times the volume inside the cage, each face taken as the four
/// triangles round its middle.
fn six_volumes(points: &[[Rational; 3]], faces: &[[usize; 4]]) -> Rational {
    let quarter = Rational::from_ratio(1, 4).expect("a quarter");
    let mut sum = Rational::zero();
    for face in faces {
        let corners = face.map(|p| &points[p]);
        let middle: [Rational; 3] = std::array::from_fn(|x| {
            let total = corners.iter().fold(Rational::zero(), |total, p| &total + &p[x]);
            &total * &quarter
        });
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let minor = |x: usize, y: usize| &(&a[x] * &b[y]) - &(&a[y] * &b[x]);
            for (x, n) in [minor(1, 2), minor(2, 0), minor(0, 1)].iter().enumerate() {
                sum = &sum + &(n * &middle[x]);
            }
        }
    }
    sum
}

impl FormCage {
    /// Checks a cage. The ids name points and faces in a refusal and have to
    /// be as many as there are points and faces, each once.
    pub fn new(
        points: Vec<[Rational; 3]>,
        point_ids: Vec<u64>,
        faces: Vec<[usize; 4]>,
        face_ids: Vec<u64>,
        mirrors: &[CageMirror],
    ) -> Result<Self, CageFault> {
        let written = |detail: String| CageFault { code: "form.cage", detail, points: Vec::new(), faces: Vec::new() };
        for (what, count, ids) in [("point", points.len(), &point_ids), ("face", faces.len(), &face_ids)] {
            if ids.len() != count || ids.iter().collect::<BTreeSet<_>>().len() != count {
                return Err(written(format!("each {what} of the cage needs one {what} number of its own")));
            }
        }
        if faces.is_empty() || faces.len() > MAX_CAGE_FACES {
            return Err(written(format!("a cage has 1 to {MAX_CAGE_FACES} faces, and this one has {}", faces.len())));
        }
        if faces.iter().flatten().any(|p| *p >= points.len()) {
            return Err(written("a face of the cage uses a point that is not in its list".into()));
        }
        let mut cage = Self { points, point_ids, faces, face_ids, edges: Vec::new(), fans: Vec::new() };
        cage.connect()?;
        cage.outward()?;
        for mirror in mirrors {
            cage.mirrored(mirror)?;
        }
        Ok(cage)
    }

    fn fault(
        &self,
        code: &'static str,
        points: impl IntoIterator<Item = usize>,
        faces: impl IntoIterator<Item = usize>,
        say: impl FnOnce(&str, &str) -> String,
    ) -> CageFault {
        let sorted = |ids: BTreeSet<u64>| ids.into_iter().collect::<Vec<_>>();
        let points = sorted(points.into_iter().map(|p| self.point_ids[p]).collect());
        let faces = sorted(faces.into_iter().map(|f| self.face_ids[f]).collect());
        CageFault { code, detail: say(&named("point", &points), &named("face", &faces)), points, faces }
    }

    fn connect(&mut self) -> Result<(), CageFault> {
        let short: Vec<usize> =
            (0..self.faces.len()).filter(|f| self.faces[*f].iter().collect::<BTreeSet<_>>().len() < 4).collect();
        if !short.is_empty() {
            return Err(self.fault("form.face-sides", [], short, |_, faces| {
                format!("{faces} of the cage: each face needs four different points")
            }));
        }
        // Who runs from one point to another.
        let mut runs: BTreeMap<[usize; 2], Vec<[usize; 2]>> = BTreeMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            for side in 0..4 {
                runs.entry([face[side], face[(side + 1) % 4]]).or_default().push([f, side]);
            }
        }
        let mut loose = [BTreeSet::new(), BTreeSet::new()];
        for ([a, b], users) in &runs {
            let back = runs.get(&[*b, *a]).map_or(&[][..], Vec::as_slice);
            if users.len() != 1 || back.len() != 1 {
                loose[0].extend([*a, *b]);
                loose[1].extend(users.iter().chain(back).map(|user| user[0]));
            }
        }
        let [points, faces] = loose;
        if !points.is_empty() {
            return Err(self.fault("form.not-closed", points, faces, |points, faces| {
                format!(
                    "the cage is not closed at {points}, in {faces}: each edge needs two faces that run along it in opposite directions"
                )
            }));
        }
        for (run, users) in &runs {
            let back = runs[&[run[1], run[0]]][0];
            let this = users[0];
            if this[0] < back[0] {
                self.edges.push(CageEdge { ends: *run, faces: [this[0], back[0]], sides: [this[1], back[1]] });
            }
        }
        let mut uses = vec![Vec::new(); self.points.len()];
        for (f, face) in self.faces.iter().enumerate() {
            for (corner, p) in face.iter().enumerate() {
                uses[*p].push([f, corner]);
            }
        }
        let crowded: Vec<usize> = (0..uses.len()).filter(|p| !(3..=8).contains(&uses[*p].len())).collect();
        if !crowded.is_empty() {
            return Err(self.fault("form.point-faces", crowded, [], |points, _| {
                format!("{points} of the cage: three to eight faces have to meet at a point")
            }));
        }
        // Counter-clockwise round each point, seen from outside. The spoke
        // that ends a face starts the next.
        for (p, uses) in uses.iter().enumerate() {
            let mut fan = vec![uses[0]];
            loop {
                let [f, corner] = *fan.last().expect("a first face");
                let next = runs[&[p, self.faces[f][(corner + 3) % 4]]][0];
                if next == fan[0] {
                    break;
                }
                fan.push(next);
            }
            if fan.len() != uses.len() {
                let faces: Vec<usize> = uses.iter().map(|u| u[0]).collect();
                return Err(self.fault("form.not-closed", [p], faces, |points, _| {
                    format!("two parts of the cage touch only at {points}")
                }));
            }
            self.fans.push(fan);
        }
        let mut reached = vec![false; self.faces.len()];
        let mut open = vec![0];
        reached[0] = true;
        let mut beside = vec![Vec::new(); self.faces.len()];
        for edge in &self.edges {
            beside[edge.faces[0]].push(edge.faces[1]);
            beside[edge.faces[1]].push(edge.faces[0]);
        }
        while let Some(f) = open.pop() {
            for next in &beside[f] {
                if !std::mem::replace(&mut reached[*next], true) {
                    open.push(*next);
                }
            }
        }
        let apart: Vec<usize> = (0..reached.len()).filter(|f| !reached[*f]).collect();
        if !apart.is_empty() {
            return Err(self.fault("form.not-closed", [], apart, |_, faces| {
                format!("the cage has more than one body: {faces} are not joined to the rest")
            }));
        }
        Ok(())
    }

    fn outward(&self) -> Result<(), CageFault> {
        if six_volumes(&self.points, &self.faces).sign() == Sign::Positive {
            return Ok(());
        }
        Err(
            self.fault("form.face-sides", [], 0..self.faces.len(), |_, _| {
                "the cage is inside out or holds no space: seen from outside, the points of each face run counter-clockwise".into()
            }),
        )
    }

    fn mirrored(&self, mirror: &CageMirror) -> Result<(), CageFault> {
        let axis = mirror.axis;
        let mut image = vec![None; self.points.len()];
        let mut wrong = BTreeSet::new();
        for pair in &mirror.pairs {
            for (from, to) in [(pair[0], pair[1]), (pair[1], pair[0])] {
                if from >= image.len() || to >= image.len() || axis > 2 {
                    return Err(self.fault("form.mirror", [], [], |_, _| {
                        "the mirror pairs a point that is not in the cage's list".into()
                    }));
                }
                if image[from].is_some_and(|known| known != to) {
                    wrong.insert(from);
                }
                image[from] = Some(to);
            }
            let [a, b] = pair.map(|p| &self.points[p]);
            let matches = (0..3).all(|x| if x == axis { (&a[x] + &b[x]).is_zero() } else { a[x] == b[x] });
            if !matches {
                wrong.extend(pair);
            }
        }
        wrong.extend((0..image.len()).filter(|p| image[*p].is_none()));
        if !wrong.is_empty() {
            return Err(self.fault("form.mirror", wrong, [], |points, _| {
                format!("{points} of the cage: the two sides of the mirror do not match")
            }));
        }
        // The image of a face runs the other way round.
        let key = |mut face: [usize; 4]| {
            let first = (0..4).min_by_key(|i| face[*i]).expect("four corners");
            face.rotate_left(first);
            face
        };
        let known: BTreeSet<[usize; 4]> = self.faces.iter().map(|face| key(*face)).collect();
        let alone: Vec<usize> = (0..self.faces.len())
            .filter(|f| {
                let mut other = self.faces[*f].map(|p| image[p].expect("every point has one"));
                other.reverse();
                !known.contains(&key(other))
            })
            .collect();
        if alone.is_empty() {
            return Ok(());
        }
        Err(self.fault("form.mirror", [], alone, |_, faces| {
            format!("{faces} of the cage have no matching face across the mirror")
        }))
    }

    /// The points, in millimetres.
    pub fn points(&self) -> &[[Rational; 3]] {
        &self.points
    }

    /// The lasting number of each point.
    pub fn point_ids(&self) -> &[u64] {
        &self.point_ids
    }

    /// The faces, as positions in the list of points.
    pub fn faces(&self) -> &[[usize; 4]] {
        &self.faces
    }

    /// The lasting number of each face.
    pub fn face_ids(&self) -> &[u64] {
        &self.face_ids
    }

    /// The edges, each once.
    pub fn edges(&self) -> &[CageEdge] {
        &self.edges
    }

    /// The faces round each point, counter-clockwise from outside: the face
    /// and which of its corners the point is.
    pub fn fans(&self) -> &[Vec<[usize; 2]>] {
        &self.fans
    }

    /// Whether other than four faces meet at a point.
    pub fn is_hard(&self, point: usize) -> bool {
        self.fans[point].len() != 4
    }
}
