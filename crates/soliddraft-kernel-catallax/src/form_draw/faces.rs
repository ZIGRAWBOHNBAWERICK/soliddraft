//! The spline faces of a cage: one bicubic face for each of its faces.

use super::cage::{CageEdge, FormCage};
use super::refine::{Net, Refinement, Round};
use catallax_numbers::Rational;

/// What the construction asks of a number.
trait Scalar: Clone {
    fn of(value: &Rational) -> Self;
    fn add(&self, other: &Self) -> Self;
    fn mul(&self, other: &Self) -> Self;
}

impl Scalar for f64 {
    fn of(value: &Rational) -> Self {
        value.to_f64_nearest()
    }
    fn add(&self, other: &Self) -> Self {
        self + other
    }
    fn mul(&self, other: &Self) -> Self {
        self * other
    }
}

impl Scalar for Rational {
    fn of(value: &Rational) -> Self {
        value.clone()
    }
    fn add(&self, other: &Self) -> Self {
        self + other
    }
    fn mul(&self, other: &Self) -> Self {
        self * other
    }
}

fn ratio(numerator: i64, denominator: i64) -> Rational {
    Rational::from_ratio(numerator, denominator).expect("a positive denominator")
}

fn part<T: Scalar>(numerator: i64, denominator: i64) -> T {
    T::of(&ratio(numerator, denominator))
}

type P<T> = [T; 3];

fn plus<T: Scalar>(a: &P<T>, b: &P<T>) -> P<T> {
    std::array::from_fn(|x| a[x].add(&b[x]))
}

fn times<T: Scalar>(a: &P<T>, s: &T) -> P<T> {
    std::array::from_fn(|x| a[x].mul(s))
}

fn sum<'a, T: Scalar + 'a>(points: impl IntoIterator<Item = &'a P<T>>) -> P<T> {
    let mut points = points.into_iter();
    let first = points.next().expect("a sum of points has one").clone();
    points.fold(first, |total, p| plus(&total, p))
}

/// The weighted sum of some points.
fn mix<'a, T: Scalar + 'a>(terms: impl IntoIterator<Item = (T, &'a P<T>)>) -> P<T> {
    let mut terms = terms.into_iter().map(|(weight, p)| times(p, &weight));
    let first = terms.next().expect("a sum of points has one");
    terms.fold(first, |total, p| plus(&total, &p))
}

/// The cosine of `step` parts of a turn cut into `parts`.
///
/// A fifth, a seventh and an eighth of a turn have no rational cosine. Those
/// are cut to twenty decimals, once, and the cosines of one turn still add up
/// to zero and pair up as they do exactly. So the rule moves and scales with
/// the cage and is the same from every face at a point; only the common
/// tangent plane is off, by about 1e-20.
fn cosine(parts: usize, step: usize) -> Rational {
    let cut = |text: &str| Rational::parse(text).expect("a decimal");
    let step = step % parts;
    let step = step.min(parts - step);
    let fifth = || cut("0.30901699437494742410");
    let seventh = || cut("0.62348980185873353053");
    let two_sevenths = || cut("-0.22252093395631440429");
    match (parts, step) {
        (_, 0) => ratio(1, 1),
        (3, _) => ratio(-1, 2),
        (4, 1) => ratio(0, 1),
        (4, _) => ratio(-1, 1),
        (5, 1) => fifth(),
        (5, _) => &ratio(-1, 2) - &fifth(),
        (6, 1) => ratio(1, 2),
        (6, 2) => ratio(-1, 2),
        (6, _) => ratio(-1, 1),
        (7, 1) => seventh(),
        (7, 2) => two_sevenths(),
        (7, _) => &(&ratio(-1, 2) - &seventh()) - &two_sevenths(),
        (8, 1) => cut("0.70710678118654752440"),
        (8, 2) => ratio(0, 1),
        (8, 3) => cut("-0.70710678118654752440"),
        (8, _) => ratio(-1, 1),
        _ => unreachable!("three to eight faces meet at a point of a legal cage"),
    }
}

/// The knots of a face of `cells` by `cells`, in cells: simple inside, and
/// double one cell in from each end, so that a change beside a corner stays
/// there.
fn knots(cells: usize) -> Vec<usize> {
    let mut knots = vec![0; 4];
    if cells > 1 {
        knots.extend([1, 1]);
        knots.extend(2..cells - 1);
        knots.extend([cells - 1; 2]);
    }
    knots.extend([cells; 4]);
    knots
}

/// The control points of those knots as sums of the uniform spline's, which
/// are numbered from one cell outside the face. Each is the uniform spline's
/// polar form at three neighbouring knots.
fn masks(cells: usize) -> Vec<Vec<(usize, Rational)>> {
    let knots = knots(cells);
    (0..knots.len() - 4)
        .map(|control| {
            let at = &knots[control + 1..control + 4];
            if at[0] + 1 == at[1] && at[1] + 1 == at[2] {
                return vec![(at[1] + 1, ratio(1, 1))];
            }
            let cell = at[0].min(cells - 1);
            let mut row: Vec<Vec<Rational>> =
                (0..4).map(|own| (0..4).map(|i| ratio(i64::from(i == own), 1)).collect()).collect();
            for (round, at) in at.iter().enumerate() {
                let width = 3 - round as i64;
                row = (0..width as usize)
                    .map(|i| {
                        let low = cell as i64 + i as i64 + round as i64 - 2;
                        let up = ratio(*at as i64 - low, width);
                        let down = &ratio(1, 1) - &up;
                        (0..4).map(|x| &(&down * &row[i][x]) + &(&up * &row[i + 1][x])).collect()
                    })
                    .collect();
            }
            row[0]
                .iter()
                .enumerate()
                .filter(|(_, weight)| !weight.is_zero())
                .map(|(i, weight)| (cell + i, weight.clone()))
                .collect()
        })
        .collect()
}

fn refined<T: Scalar>(round: &Round, points: &[P<T>]) -> Vec<P<T>> {
    let quarter = part::<T>(1, 4);
    let faces: Vec<P<T>> =
        round.faces.iter().map(|face| times(&sum(face.iter().map(|p| &points[*p as usize])), &quarter)).collect();
    let mut out: Vec<P<T>> = round
        .kept
        .iter()
        .map(|(own, [start, end])| {
            let ring = &round.rings[*start as usize..*end as usize];
            let n = ring.len() as i64;
            let beside = sum(ring.iter().flat_map(|[far, face]| [&points[*far as usize], &faces[*face as usize]]));
            mix([(part(1, n * n), &beside), (part(n - 2, n), &points[*own as usize])])
        })
        .collect();
    out.extend(round.edges.iter().map(|[a, b, f, g]| {
        times(&sum([&points[*a as usize], &points[*b as usize], &faces[*f as usize], &faces[*g as usize]]), &quarter)
    }));
    out.extend(faces);
    out
}

/// The control points of one face: rows along its first side.
#[derive(Clone, Debug)]
struct Controls<T> {
    count: usize,
    points: Vec<P<T>>,
}

impl<T> Controls<T> {
    /// The place of a control point counted from a corner: along the side
    /// that starts there, then along the side that ends there.
    fn from_corner(&self, corner: usize, along: usize, across: usize) -> usize {
        let last = self.count - 1;
        let (i, j) = match corner {
            0 => (along, across),
            1 => (last - across, along),
            2 => (last - along, last - across),
            _ => (across, last - along),
        };
        i * self.count + j
    }
}

fn tensor<T: Scalar>(net: &Net, points: &[P<T>], masks: &[Vec<(usize, T)>]) -> Controls<T> {
    let width = net.cells + 3;
    let zero = std::array::from_fn(|_| part::<T>(0, 1));
    // A corner outside a hard point has no point. Only the corner control
    // point reads it, and that one is set afterwards.
    let at = |i: usize, j: usize| net.points[i * width + j].map_or(&zero, |p| &points[p as usize]);
    let rows: Vec<Vec<P<T>>> = masks
        .iter()
        .map(|mask| (0..width).map(|j| mix(mask.iter().map(|(i, weight)| (weight.clone(), at(*i, j))))).collect())
        .collect();
    Controls {
        count: masks.len(),
        points: rows
            .iter()
            .flat_map(|row| masks.iter().map(|mask| mix(mask.iter().map(|(j, weight)| (weight.clone(), &row[*j])))))
            .collect(),
    }
}

/// What follows from the faces of a cage alone: for every position of its
/// points, how the spline faces are made. A drag moves points, so it needs
/// one layout and one [`FormLayout::surface`] for each picture.
#[derive(Clone, Debug)]
pub struct FormLayout {
    ids: Vec<u64>,
    points: usize,
    refinement: Refinement,
    fans: Vec<Vec<[usize; 2]>>,
    edges: Vec<CageEdge>,
}

/// One spline face, in rational numbers.
#[derive(Clone, Debug)]
pub struct ExactFace {
    /// The number of the cage face.
    pub id: u64,
    /// The knots of both directions, from 0 to 1.
    pub knots: Vec<Rational>,
    /// The control points of one direction. Both have as many.
    pub count: usize,
    /// The control points: rows along v, one for each control along u. u runs
    /// along the first side of the cage face.
    pub controls: Vec<[Rational; 3]>,
}

/// One bicubic spline face in binary64, for drawing and picking.
#[derive(Clone, PartialEq, Debug)]
pub struct FormFace {
    /// The number of the cage face.
    pub id: u64,
    /// The knots of both directions, from 0 to 1.
    pub knots: Vec<f64>,
    /// The control points of one direction. Both have as many.
    pub count: usize,
    /// The control points in millimetres: rows along v, one for each control
    /// along u. u runs along the first side of the cage face, and u x v points
    /// out of the body.
    pub controls: Vec<[f64; 3]>,
}

/// The spline faces of a cage in binary64, in the order of its faces.
#[derive(Clone, PartialEq, Debug)]
pub struct FormSurface {
    /// One for each face of the cage.
    pub faces: Vec<FormFace>,
}

impl FormLayout {
    /// Works out how the faces of this cage are made.
    pub fn new(cage: &FormCage) -> Self {
        Self {
            ids: cage.face_ids().to_vec(),
            points: cage.points().len(),
            refinement: Refinement::new(cage),
            fans: cage.fans().to_vec(),
            edges: cage.edges().to_vec(),
        }
    }

    /// The faces over the cage's points moved to `points`, in millimetres and
    /// in the cage's order. Faces that share an edge have the same control
    /// points along it, to the last bit, where both have as many.
    ///
    /// # Panics
    ///
    /// When there are not as many points as the cage has.
    pub fn surface(&self, points: &[[f64; 3]]) -> FormSurface {
        let faces = self
            .controls(points)
            .into_iter()
            .zip(&self.ids)
            .map(|(net, id)| {
                let cells = self.cells(net.count);
                FormFace {
                    id: *id,
                    knots: knots(cells).into_iter().map(|k| k as f64 / cells as f64).collect(),
                    count: net.count,
                    controls: net.points,
                }
            })
            .collect();
        FormSurface { faces }
    }

    /// The faces over the cage's own points, in rational numbers.
    pub fn exact(&self, cage: &FormCage) -> Vec<ExactFace> {
        self.controls(cage.points())
            .into_iter()
            .zip(&self.ids)
            .map(|(net, id)| {
                let cells = self.cells(net.count);
                ExactFace {
                    id: *id,
                    knots: knots(cells).into_iter().map(|k| ratio(k as i64, cells as i64)).collect(),
                    count: net.count,
                    controls: net.points,
                }
            })
            .collect()
    }

    fn cells(&self, count: usize) -> usize {
        if count == 4 { 1 } else { 1 << super::refine::REFINEMENTS }
    }

    fn controls<T: Scalar>(&self, points: &[P<T>]) -> Vec<Controls<T>> {
        assert_eq!(points.len(), self.points, "one position for each point");
        let mut fine: Option<Vec<P<T>>> = None;
        for round in &self.refinement.rounds {
            fine = Some(refined(round, fine.as_deref().unwrap_or(points)));
        }
        let fine = fine.unwrap_or_default();
        let as_scalars = |cells: usize| -> Vec<Vec<(usize, T)>> {
            masks(cells)
                .into_iter()
                .map(|row| row.into_iter().map(|(i, weight)| (i, T::of(&weight))).collect())
                .collect()
        };
        let [plain, split] = [1, 1 << super::refine::REFINEMENTS].map(as_scalars);
        let mut nets: Vec<Controls<T>> = self
            .refinement
            .nets
            .iter()
            .map(|net| match net.cells {
                1 => tensor(net, points, &plain),
                _ => tensor(net, &fine, &split),
            })
            .collect();
        for hard in &self.refinement.hard {
            let n = hard.beside.len() as i64;
            let whole = part::<T>(1, n * (n + 5));
            let limit = mix([
                (whole.mul(&part(n * n, 1)), &fine[hard.at as usize]),
                (whole.mul(&part(4, 1)), &sum(hard.beside.iter().map(|p| &fine[*p as usize]))),
                (whole, &sum(hard.far.iter().map(|p| &fine[*p as usize]))),
            ]);
            smooth(&mut nets, &self.fans[hard.cage_point], limit);
        }
        // The two sides of an edge add the same numbers in another order.
        // One of them stands for both.
        for edge in &self.edges {
            let [a, b] = edge.faces;
            if nets[a].count != nets[b].count {
                continue;
            }
            let count = nets[a].count;
            for i in 0..count {
                let from = nets[a].from_corner(edge.sides[0], i, 0);
                let to = nets[b].from_corner(edge.sides[1], count - 1 - i, 0);
                nets[b].points[to] = nets[a].points[from].clone();
            }
        }
        nets
    }
}

/// Peters' step at a point where `fan.len()` faces meet: the control points
/// within three of the corner move so that the faces share a tangent plane
/// along every edge from it. `limit` is the point itself.
fn smooth<T: Scalar>(nets: &mut [Controls<T>], fan: &[[usize; 2]], limit: P<T>) {
    let n = fan.len();
    let get = |nets: &[Controls<T>], along: usize, across: usize| -> Vec<P<T>> {
        fan.iter()
            .map(|[f, corner]| {
                let net = &nets[*f];
                net.points[net.from_corner(*corner, along, across)].clone()
            })
            .collect()
    };
    // Along each edge the first, second and fourth point of the refined
    // spline, and the first one inside each face.
    let [first, second, mut fourth, inside] = [(1, 0), (2, 0), (3, 0), (1, 1)].map(|(i, j)| get(nets, i, j));
    let minus = part::<T>(-1, 1);
    let sign = |i: usize| part::<T>(if i.is_multiple_of(2) { 1 } else { -1 }, 1);
    // With an even number of faces the edges' fourth points must not
    // alternate, or no inner points exist.
    let mut shift: Option<Vec<P<T>>> = None;
    if n.is_multiple_of(2) {
        let mean = times(&mix(fourth.iter().enumerate().map(|(i, p)| (sign(i), p))), &part(1, n as i64));
        let moves: Vec<P<T>> = (0..n).map(|i| times(&mean, &sign(i + 1))).collect();
        for (p, by) in fourth.iter_mut().zip(&moves) {
            *p = plus(p, by);
        }
        shift = Some(moves);
    }
    let turn: Vec<Rational> = (0..n).map(|i| cosine(n, i)).collect();
    let share: Vec<T> = turn.iter().map(|c| T::of(&(c * &ratio(2, n as i64)))).collect();
    let one = part::<T>(1, 1);
    let firsts: Vec<P<T>> = (0..n)
        .map(|i| {
            let round = mix(first.iter().enumerate().map(|(j, p)| (share[(i + n - j) % n].clone(), p)));
            plus(&limit, &round)
        })
        .collect();
    let seconds: Vec<P<T>> =
        (0..n).map(|i| mix([(part(1, 5), &fourth[i]), (part(6, 5), &firsts[i]), (part(-2, 5), &limit)])).collect();
    let bend = T::of(&(&turn[1 % n] * &ratio(1, 6)));
    let middles: Vec<P<T>> = (0..n)
        .map(|i| mix([(one.clone(), &firsts[i]), (bend.clone(), &fourth[i]), (bend.mul(&minus), &seconds[i])]))
        .collect();
    // The inner points on both sides of an edge have a known sum. Of all
    // that have it, take the ones nearest the refined spline's.
    let two = part::<T>(2, 1);
    let missing: Vec<P<T>> = (0..n)
        .map(|i| {
            mix([
                (two.clone(), &middles[(i + 1) % n]),
                (minus.clone(), &inside[i]),
                (minus.clone(), &inside[(i + 1) % n]),
            ])
        })
        .collect();
    let spread: Vec<T> = (0..n as i64)
        .map(|k| {
            let sign = if k % 2 == 0 { 1 } else { -1 };
            if n.is_multiple_of(2) { part(sign * (n as i64 - 1 - 2 * k), 2 * n as i64) } else { part(sign, 2) }
        })
        .collect();
    for (i, [f, corner]) in fan.iter().enumerate() {
        let next = (i + 1) % n;
        let by = mix(spread.iter().enumerate().map(|(k, weight)| (weight.clone(), &missing[(i + k) % n])));
        let net = &mut nets[*f];
        let mut set = |along: usize, across: usize, p: P<T>| {
            let at = net.from_corner(*corner, along, across);
            net.points[at] = p;
        };
        set(0, 0, limit.clone());
        set(1, 1, plus(&inside[i], &by));
        for (own, along) in [(i, true), (next, false)] {
            let mut put = |k: usize, p: &P<T>| {
                let (a, b) = if along { (k, 0) } else { (0, k) };
                set(a, b, p.clone());
            };
            put(1, &firsts[own]);
            put(2, &seconds[own]);
            put(3, &fourth[own]);
        }
        // The points beside a moved edge point go with it.
        let mut carry = |along: usize, across: usize, by: &P<T>| {
            let at = net.from_corner(*corner, along, across);
            net.points[at] = plus(&net.points[at], by);
        };
        for (own, along) in [(i, true), (next, false)] {
            let by = plus(&seconds[own], &times(&second[own], &minus));
            let (a, b) = if along { (2, 1) } else { (1, 2) };
            carry(a, b, &by);
            if let Some(shift) = &shift {
                let (a, b) = if along { (3, 1) } else { (1, 3) };
                carry(a, b, &shift[own]);
            }
        }
    }
}

impl FormFace {
    /// The cubic pieces along one direction: the least and greatest
    /// parameter, and the first of the four control points.
    pub fn spans(&self) -> impl Iterator<Item = (usize, [f64; 2])> + '_ {
        (3..self.count).map(|k| (k - 3, [self.knots[k], self.knots[k + 1]])).filter(|(_, [low, high])| low < high)
    }

    /// The four functions of a piece at `t`, and their first derivatives.
    fn weights(&self, first: usize, t: f64) -> [[f64; 4]; 2] {
        let k = &self.knots[first..first + 8];
        let mut value = [0.0, 0.0, 0.0, 1.0];
        let mut slope = [0.0; 4];
        for degree in 1..=3 {
            let old = value;
            for i in 3 - degree..=3 {
                let up = |i: usize| {
                    let width = k[i + degree] - k[i];
                    if width > 0.0 { 1.0 / width } else { 0.0 }
                };
                let before = if i == 3 - degree { 0.0 } else { old[i] * up(i) };
                let after = if i == 3 { 0.0 } else { old[i + 1] * up(i + 1) };
                value[i] = before * (t - k[i]) + after * (k[(i + degree + 1).min(7)] - t);
                if degree == 3 {
                    slope[i] = 3.0 * (before - after);
                }
            }
        }
        [value, slope]
    }

    /// The point at (u, v) and its derivatives by u and by v.
    pub fn jet(&self, u: f64, v: f64) -> [[f64; 3]; 3] {
        let find = |t: f64| {
            self.spans()
                .take_while(|(_, [low, _])| *low <= t)
                .last()
                .or_else(|| self.spans().next())
                .expect("a spline face has a piece")
                .0
        };
        let (i, j) = (find(u), find(v));
        self.blend((i, &self.weights(i, u)), (j, &self.weights(j, v)))
    }

    fn blend(&self, (first_u, u): (usize, &[[f64; 4]; 2]), (first_v, v): (usize, &[[f64; 4]; 2])) -> [[f64; 3]; 3] {
        let mut out = [[0.0; 3]; 3];
        for i in 0..4 {
            for j in 0..4 {
                let p = &self.controls[(first_u + i) * self.count + first_v + j];
                for (sum, weight) in out.iter_mut().zip([u[0][i] * v[0][j], u[1][i] * v[0][j], u[0][i] * v[1][j]]) {
                    for x in 0..3 {
                        sum[x] += weight * p[x];
                    }
                }
            }
        }
        out
    }

    fn with_normal([point, du, dv]: [[f64; 3]; 3]) -> ([f64; 3], [f64; 3]) {
        let n = [du[1] * dv[2] - du[2] * dv[1], du[2] * dv[0] - du[0] * dv[2], du[0] * dv[1] - du[1] * dv[0]];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let normal = if length > 0.0 { n.map(|x| x / length) } else { [0.0; 3] };
        (point, normal)
    }

    /// The points of a grid of `steps` by `steps` cells, each with the unit
    /// normal there, which points out of the body: rows along v, one for each
    /// step along u.
    pub fn grid(&self, steps: usize) -> Vec<([f64; 3], [f64; 3])> {
        let steps = steps.max(1);
        let spans: Vec<(usize, [f64; 2])> = self.spans().collect();
        let row: Vec<(usize, [[f64; 4]; 2])> = (0..=steps)
            .map(|i| {
                let t = i as f64 / steps as f64;
                let first = spans.iter().rev().find(|(_, [low, _])| *low <= t).unwrap_or(&spans[0]).0;
                (first, self.weights(first, t))
            })
            .collect();
        let mut out = Vec::with_capacity(row.len() * row.len());
        for (i, u) in &row {
            for (j, v) in &row {
                out.push(Self::with_normal(self.blend((*i, u), (*j, v))));
            }
        }
        out
    }
}
