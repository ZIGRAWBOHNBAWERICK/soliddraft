//! Linear algebra for a solve of many bodies: each mate reads two or three of them, so the
//! rows are short. Bodies with the fewest neighbours are eliminated first, which keeps them
//! short.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::Arc;

/// A row's nonzero entries by column, in column order.
pub(super) type Row = Vec<(usize, f64)>;

/// The motions of one body.
pub(super) const MOTIONS: usize = 6;

/// Up to this many bodies are eliminated in the order given.
const SMALL: usize = 24;

/// The order bodies are eliminated in, and what each is tied to when its turn comes: the pattern of
/// a breakdown. It rests on which bodies are tied, so one does for every pose and any damping.
#[derive(Debug)]
pub(super) struct Plan {
    bodies: Vec<usize>,
    /// The turn of each body.
    turn: Vec<usize>,
    /// For each turn the later ones it is tied to, in order, and where the block between them is.
    later: Vec<Vec<(usize, usize)>>,
    blocks: usize,
}

impl Plan {
    /// For `count` bodies, of which those in each of `tied` are tied together. Those with the fewest
    /// neighbours left go first.
    pub(super) fn new(count: usize, tied: impl IntoIterator<Item = Vec<usize>>) -> Plan {
        let mut near = vec![BTreeSet::new(); count];
        for bodies in tied {
            for &a in &bodies {
                near[a].extend(bodies.iter().copied().filter(|b| *b != a));
            }
        }
        // Few bodies go in the order given.
        let rank = |near: &BTreeSet<usize>| if count <= SMALL { 0 } else { near.len() };
        let mut left: BTreeSet<(usize, usize)> = near.iter().enumerate().map(|(b, n)| (rank(n), b)).collect();
        let (mut bodies, mut around) = (Vec::with_capacity(count), Vec::with_capacity(count));
        while let Some((_, body)) = left.pop_first() {
            let beside = std::mem::take(&mut near[body]);
            for &a in &beside {
                left.remove(&(rank(&near[a]), a));
                near[a].remove(&body);
                near[a].extend(beside.iter().copied().filter(|b| *b != a));
                left.insert((rank(&near[a]), a));
            }
            bodies.push(body);
            around.push(beside);
        }
        let mut turn = vec![0; count];
        bodies.iter().enumerate().for_each(|(at, body)| turn[*body] = at);
        let mut blocks = 0;
        let later = around.into_iter().map(|beside| {
            let mut later: Vec<usize> = beside.into_iter().map(|b| turn[b]).collect();
            later.sort_unstable();
            let first = blocks;
            blocks += later.len();
            later.into_iter().zip(first..).collect()
        });
        let later = later.collect();
        Plan { bodies, turn, later, blocks }
    }

    fn block(&self, from: usize, to: usize) -> usize {
        self.later[from].iter().find(|(turn, _)| *turn == to).expect("a tie in the plan").1
    }
}

/// How many of `rows` over `bodies` bodies are independent, a pivot at or under
/// `threshold` being zero.
pub(super) fn rank(rows: &[Row], bodies: usize, threshold: f64) -> usize {
    counted(rows, bodies, threshold).0
}

/// The same when it is one whether a pivot has to be above `least` or above `most`.
pub(super) fn sure_rank(rows: &[Row], bodies: usize, [least, most]: [f64; 2]) -> Option<usize> {
    let (rank, dropped) = counted(rows, bodies, most);
    // With nothing dropped that is above the lower one, that would drop the same.
    (dropped <= least || counted(rows, bodies, least).0 == rank).then_some(rank)
}

/// How many of `rows` are independent, and the largest pivot that was taken for zero.
fn counted(rows: &[Row], bodies: usize, threshold: f64) -> (usize, f64) {
    let tied = rows.iter().map(|r| {
        let mut t: Vec<usize> = r.iter().map(|(c, _)| c / MOTIONS).collect();
        t.dedup();
        t
    });
    let place = Plan::new(bodies, tied).turn;
    // By the column each starts at.
    let mut waiting: Vec<Vec<Row>> = vec![Vec::new(); bodies * MOTIONS];
    let wait = |waiting: &mut Vec<Vec<Row>>, row: Row| {
        if let Some((column, _)) = row.first() {
            waiting[*column].push(row);
        }
    };
    for row in rows {
        let mut row: Row = row.iter().map(|(c, v)| (place[c / MOTIONS] * MOTIONS + c % MOTIONS, *v)).collect();
        row.sort_by_key(|(c, _)| *c);
        wait(&mut waiting, row);
    }
    let (mut rank, mut dropped) = (0, 0.0_f64);
    for column in 0..waiting.len() {
        let mut group = std::mem::take(&mut waiting[column]);
        let size = |r: &Row| r[0].1.abs();
        let largest = (0..group.len()).max_by(|a, b| size(&group[*a]).total_cmp(&size(&group[*b])));
        let Some(best) = largest else { continue };
        if size(&group[best]) <= threshold {
            dropped = dropped.max(size(&group[best]));
            for mut row in group {
                row.remove(0);
                wait(&mut waiting, row);
            }
            continue;
        }
        let top = group.swap_remove(best);
        rank += 1;
        for row in group {
            let factor = row[0].1 / top[0].1;
            wait(&mut waiting, combined(&row[1..], &top[1..], factor));
        }
    }
    (rank, dropped)
}

/// `row - factor * top`.
fn combined(row: &[(usize, f64)], top: &[(usize, f64)], factor: f64) -> Row {
    let mut out = Vec::with_capacity(row.len() + top.len());
    let (mut i, mut j) = (0, 0);
    while i < row.len() || j < top.len() {
        let (a, b) = (row.get(i).map_or(usize::MAX, |e| e.0), top.get(j).map_or(usize::MAX, |e| e.0));
        let column = a.min(b);
        let mut value = 0.0;
        if a == column {
            value = row[i].1;
            i += 1;
        }
        if b == column {
            value -= factor * top[j].1;
            j += 1;
        }
        if value != 0.0 {
            out.push((column, value));
        }
    }
    out
}

type Block = [[f64; MOTIONS]; MOTIONS];
type Six = [f64; MOTIONS];
const ZERO: Block = [[0.0; MOTIONS]; MOTIONS];

/// `JᵀJ + damping I` for the rows of J, broken down to solve for any right side: the Cholesky factor,
/// a block for each body and each tie. What the rows leave free has pivots as small as the damping.
/// The factor is as good as its numbers there, where the inverse of a body's block is not and turns
/// its rounding into a way to go (Higham, *Accuracy and Stability of Numerical Algorithms*,
/// chapters 10 and 14).
pub(super) struct Normal {
    plan: Arc<Plan>,
    /// The lower triangle of each body's own block, by turn.
    own: Vec<Block>,
    /// The block of each tie, from the earlier body to the later.
    ties: Vec<Block>,
}

impl Normal {
    /// `None` when it cannot be solved.
    pub(super) fn new(plan: &Arc<Plan>, rows: &[Row], damping: f64) -> Option<Normal> {
        let mut own = vec![ZERO; plan.bodies.len()];
        let mut ties = vec![ZERO; plan.blocks];
        for row in rows {
            for one in row.chunk_by(|(i, _), (j, _)| i / MOTIONS == j / MOTIONS) {
                let a = plan.turn[one[0].0 / MOTIONS];
                for other in row.chunk_by(|(i, _), (j, _)| i / MOTIONS == j / MOTIONS) {
                    let b = plan.turn[other[0].0 / MOTIONS];
                    let block = match a.cmp(&b) {
                        Ordering::Equal => &mut own[a],
                        Ordering::Less => &mut ties[plan.block(a, b)],
                        Ordering::Greater => continue,
                    };
                    for (i, v) in one {
                        for (j, w) in other {
                            block[i % MOTIONS][j % MOTIONS] += v * w;
                        }
                    }
                }
            }
        }
        for block in &mut own {
            for (k, line) in block.iter_mut().enumerate() {
                line[k] += damping;
            }
        }
        for (turn, later) in plan.later.iter().enumerate() {
            let root = rooted(&own[turn])?;
            for &(_, tie) in later {
                ties[tie] = root_taken(&root, &ties[tie]);
            }
            for (at, &(a, tie)) in later.iter().enumerate() {
                let first = ties[tie];
                for &(b, onward) in &later[at..] {
                    let second = ties[onward];
                    let block = if a == b { &mut own[a] } else { &mut ties[plan.block(a, b)] };
                    for (p, q) in first.iter().zip(&second) {
                        for (line, p) in block.iter_mut().zip(p) {
                            line.iter_mut().zip(q).for_each(|(v, q)| *v -= p * q);
                        }
                    }
                }
            }
            own[turn] = root;
        }
        Some(Normal { plan: plan.clone(), own, ties })
    }

    /// What it takes to `right`. `None` when that is no number.
    pub(super) fn solve(&self, right: &[f64]) -> Option<Vec<f64>> {
        let given = right.as_chunks::<MOTIONS>().0;
        let mut rest: Vec<Six> = self.plan.bodies.iter().map(|body| given[*body]).collect();
        for (turn, later) in self.plan.later.iter().enumerate() {
            let root = &self.own[turn];
            let mut own = rest[turn];
            for i in 0..MOTIONS {
                own[i] = (own[i] - (0..i).map(|k| root[i][k] * own[k]).sum::<f64>()) / root[i][i];
            }
            for &(a, tie) in later {
                for (line, v) in self.ties[tie].iter().zip(own) {
                    rest[a].iter_mut().zip(line).for_each(|(to, w)| *to -= w * v);
                }
            }
            rest[turn] = own;
        }
        for (turn, later) in self.plan.later.iter().enumerate().rev() {
            let root = &self.own[turn];
            let mut own = rest[turn];
            for &(a, tie) in later {
                for (v, line) in own.iter_mut().zip(&self.ties[tie]) {
                    *v -= line.iter().zip(&rest[a]).map(|(p, q)| p * q).sum::<f64>();
                }
            }
            for i in (0..MOTIONS).rev() {
                own[i] = (own[i] - (i + 1..MOTIONS).map(|k| root[k][i] * own[k]).sum::<f64>()) / root[i][i];
            }
            rest[turn] = own;
        }
        let mut x = vec![0.0; right.len()];
        for (body, own) in self.plan.bodies.iter().zip(rest) {
            x[body * MOTIONS..][..MOTIONS].copy_from_slice(&own);
        }
        x.iter().all(|v| v.is_finite()).then_some(x)
    }
}

/// The lower triangle L of a positive definite block L·Lᵀ. `None` for one that is not.
fn rooted(a: &Block) -> Option<Block> {
    let mut root = ZERO;
    for i in 0..MOTIONS {
        for j in 0..=i {
            let left = a[i][j] - (0..j).map(|k| root[i][k] * root[j][k]).sum::<f64>();
            if i > j {
                root[i][j] = left / root[j][j];
            } else if left.is_finite() && left > 1e-20 {
                root[i][i] = left.sqrt();
            } else {
                return None;
            }
        }
    }
    Some(root)
}

/// What `root` times it is `b`.
fn root_taken(root: &Block, b: &Block) -> Block {
    let mut out = *b;
    for i in 0..MOTIONS {
        for k in 0..i {
            let above = out[k];
            out[i].iter_mut().zip(above).for_each(|(v, w)| *v -= root[i][k] * w);
        }
        out[i].iter_mut().for_each(|v| *v /= root[i][i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chain and a star of bodies, enough of them to be reordered, against what the
    /// normal equations say of the answer, and the rank of a repeated row.
    #[test]
    fn a_large_sparse_system_solves_and_counts() {
        let bodies = 60;
        let mut rows: Vec<Row> = Vec::new();
        for b in 1..bodies {
            let to = if b % 2 == 0 { 0 } else { b - 1 };
            for k in 0..MOTIONS {
                let mut row = vec![(to * MOTIONS + k, -1.0), (b * MOTIONS + k, 1.0 + k as f64 * 0.1)];
                if k > 0 {
                    row.push((b * MOTIONS + k - 1, 0.25));
                }
                row.sort_by_key(|(c, _)| *c);
                rows.push(row);
            }
        }
        assert_eq!(rank(&rows, bodies, 1e-9), (bodies - 1) * MOTIONS);
        let mut twice = rows.clone();
        twice.push(rows[7].clone());
        assert_eq!(rank(&twice, bodies, 1e-9), (bodies - 1) * MOTIONS);
        let residuals: Vec<f64> = (0..rows.len()).map(|i| ((i * 7) % 11) as f64 - 5.0).collect();
        let mut right = vec![0.0; bodies * MOTIONS];
        for (row, r) in rows.iter().zip(&residuals) {
            for (c, v) in row {
                right[*c] -= v * r;
            }
        }
        let tied = rows.iter().map(|row| row.iter().map(|(c, _)| c / MOTIONS).collect());
        let plan = Arc::new(Plan::new(bodies, tied));
        let x = Normal::new(&plan, &rows, 1e-3).unwrap().solve(&right).unwrap();
        // The gradient of |Jx + r|² + damping |x|² is zero.
        let mut gradient: Vec<f64> = x.iter().map(|v| v * 1e-3).collect();
        for (row, r) in rows.iter().zip(&residuals) {
            let value = r + row.iter().map(|(c, v)| v * x[*c]).sum::<f64>();
            for (c, v) in row {
                gradient[*c] += v * value;
            }
        }
        assert!(gradient.iter().all(|g| g.abs() < 1e-8), "{gradient:?}");
    }

    /// Links pinned end to end can still turn, so what holds them is nearly singular at every link.
    /// What the pins leave of a pull has to be what they leave, whichever link is pulled.
    #[test]
    fn a_long_loose_chain_is_told_what_its_pins_leave() {
        let (links, damping) = (200, 1e-9);
        let mut rows: Vec<Row> = Vec::new();
        for b in 0..links {
            let (sine, cosine) = (0.6 * b as f64).sin_cos();
            // Each link shifts with its far end as the next does with its near end, and lies flat.
            for (k, arm) in [(0, sine), (1, cosine)] {
                let mut row = vec![(b * MOTIONS + k, 1.0), (b * MOTIONS + 5, arm)];
                if b > 0 {
                    row.splice(0..0, [((b - 1) * MOTIONS + k, -1.0), ((b - 1) * MOTIONS + 5, arm)]);
                }
                rows.push(row);
            }
            rows.extend((2..5).map(|k| vec![(b * MOTIONS + k, 1.0)]));
        }
        let tied = rows.iter().map(|row| row.iter().map(|(c, _)| c / MOTIONS).collect());
        let plan = Arc::new(Plan::new(links, tied));
        let normal = Normal::new(&plan, &rows, damping).unwrap();
        let times = |v: &[f64]| -> Vec<f64> { rows.iter().map(|r| r.iter().map(|(c, w)| w * v[*c]).sum()).collect() };
        for pulled in [0, links / 2, links - 1] {
            let mut left = vec![0.0; links * MOTIONS];
            left[pulled * MOTIONS + 1] = 1.0;
            let asked = left.clone();
            for _ in 0..2 {
                let mut right = vec![0.0; left.len()];
                for (row, r) in rows.iter().zip(times(&left)) {
                    row.iter().for_each(|(c, v)| right[*c] -= v * r);
                }
                left.iter_mut().zip(normal.solve(&right).unwrap()).for_each(|(v, by)| *v += by);
            }
            let broken = times(&left).into_iter().fold(0.0, |most: f64, v| most.max(v.abs()));
            assert!(broken < 1e-7, "link {pulled} breaks its pins by {broken}");
            // Taking out what is held leaves the shadow of the pull, no longer than its part along it.
            let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
            let (along, size) = (dot(&left, &asked), dot(&left, &left));
            assert!((along - size).abs() < 1e-5 * size, "link {pulled}: {along} against {size}");
        }
    }
}
