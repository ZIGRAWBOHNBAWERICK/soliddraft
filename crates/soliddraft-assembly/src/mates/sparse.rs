//! Linear algebra for a solve of many bodies: each mate reads two or three of them, so the
//! rows are short. Bodies with the fewest neighbours are eliminated first, which keeps them
//! short.

use std::collections::{BTreeMap, BTreeSet};

/// A row's nonzero entries by column, in column order.
pub(super) type Row = Vec<(usize, f64)>;

/// The motions of one body.
pub(super) const MOTIONS: usize = 6;

/// Up to this many bodies are eliminated in the order given.
const SMALL: usize = 24;

/// An order of `count` bodies, fewest neighbours first, for rows that tie the bodies in
/// each of `tied` together.
pub(super) fn order(count: usize, tied: impl IntoIterator<Item = Vec<usize>>) -> Vec<usize> {
    if count <= SMALL {
        return (0..count).collect();
    }
    let mut near = vec![BTreeSet::new(); count];
    for bodies in tied {
        for &a in &bodies {
            near[a].extend(bodies.iter().copied().filter(|b| *b != a));
        }
    }
    let mut left: BTreeSet<(usize, usize)> = near.iter().enumerate().map(|(b, n)| (n.len(), b)).collect();
    let mut out = Vec::with_capacity(count);
    while let Some((_, body)) = left.pop_first() {
        out.push(body);
        let around = std::mem::take(&mut near[body]);
        for &a in &around {
            left.remove(&(near[a].len(), a));
            near[a].remove(&body);
            near[a].extend(around.iter().copied().filter(|b| *b != a));
            left.insert((near[a].len(), a));
        }
    }
    out
}

/// How many of `rows` over `bodies` bodies are independent, a pivot at or under
/// `threshold` being zero.
pub(super) fn rank(rows: &[Row], bodies: usize, threshold: f64) -> usize {
    let tied = rows.iter().map(|r| {
        let mut t: Vec<usize> = r.iter().map(|(c, _)| c / MOTIONS).collect();
        t.dedup();
        t
    });
    let mut place = vec![0; bodies];
    for (at, body) in order(bodies, tied).into_iter().enumerate() {
        place[body] = at;
    }
    let mut waiting: BTreeMap<usize, Vec<Row>> = BTreeMap::new();
    let wait = |waiting: &mut BTreeMap<usize, Vec<Row>>, row: Row| {
        if let Some((column, _)) = row.first() {
            waiting.entry(*column).or_default().push(row);
        }
    };
    for row in rows {
        let mut row: Row = row.iter().map(|(c, v)| (place[c / MOTIONS] * MOTIONS + c % MOTIONS, *v)).collect();
        row.sort_by_key(|(c, _)| *c);
        wait(&mut waiting, row);
    }
    let mut rank = 0;
    while let Some((_, mut group)) = waiting.pop_first() {
        let size = |r: &Row| r[0].1.abs();
        let best = (0..group.len()).max_by(|a, b| size(&group[*a]).total_cmp(&size(&group[*b]))).expect("a row");
        if size(&group[best]) <= threshold {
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
    rank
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

/// An eliminated body.
struct Eliminated {
    body: usize,
    /// The inverse of its block.
    inverse: Block,
    /// The bodies left that it is tied to, its block to each, and what takes it off them.
    around: Vec<(usize, Block, Block)>,
}

/// `JᵀJ + damping I` for the rows of J, broken down to solve for any right side.
pub(super) struct Normal(Vec<Eliminated>);

impl Normal {
    /// `None` when it cannot be solved.
    pub(super) fn new(bodies: usize, rows: &[Row], damping: f64) -> Option<Normal> {
        let mut diagonal = vec![ZERO; bodies];
        // The blocks between two bodies, kept both ways round.
        let mut across: Vec<BTreeMap<usize, Block>> = vec![BTreeMap::new(); bodies];
        for row in rows {
            for &(i, v) in row {
                let (a, k) = (i / MOTIONS, i % MOTIONS);
                for &(j, w) in row {
                    let (b, l) = (j / MOTIONS, j % MOTIONS);
                    let block = if a == b { &mut diagonal[a] } else { across[a].entry(b).or_insert(ZERO) };
                    block[k][l] += v * w;
                }
            }
        }
        for block in &mut diagonal {
            for (k, line) in block.iter_mut().enumerate() {
                line[k] += damping;
            }
        }
        let ties = (0..bodies).flat_map(|a| across[a].keys().map(move |b| vec![a, *b]).collect::<Vec<_>>());
        let sequence = order(bodies, ties.collect::<Vec<_>>());
        let mut eliminated: Vec<Eliminated> = Vec::with_capacity(bodies);
        for body in sequence {
            let inverse = inverted(&diagonal[body])?;
            let tied: Vec<(usize, Block)> = std::mem::take(&mut across[body]).into_iter().collect();
            for (a, _) in &tied {
                across[*a].remove(&body);
            }
            let mut around = Vec::with_capacity(tied.len());
            for (a, to) in &tied {
                // The block from `a` to `body` is the transpose of the one kept here.
                let through = product(&transposed(to), &inverse);
                for (b, onward) in &tied {
                    let change = product(&through, onward);
                    let block = if a == b { &mut diagonal[*a] } else { across[*a].entry(*b).or_insert(ZERO) };
                    for (line, by) in block.iter_mut().zip(&change) {
                        for (v, d) in line.iter_mut().zip(by) {
                            *v -= d;
                        }
                    }
                }
                around.push((*a, *to, through));
            }
            eliminated.push(Eliminated { body, inverse, around });
        }
        Some(Normal(eliminated))
    }

    /// What it takes to `right`. `None` when that is no number.
    pub(super) fn solve(&self, right: &[f64]) -> Option<Vec<f64>> {
        let mut right: Vec<Six> = right.as_chunks::<MOTIONS>().0.to_vec();
        for Eliminated { body, around, .. } in &self.0 {
            for (a, _, through) in around {
                for k in 0..MOTIONS {
                    right[*a][k] -= (0..MOTIONS).map(|l| through[k][l] * right[*body][l]).sum::<f64>();
                }
            }
        }
        let mut x: Vec<Six> = vec![[0.0; MOTIONS]; right.len()];
        for Eliminated { body, inverse, around } in self.0.iter().rev() {
            let mut rest = right[*body];
            for (other, block, _) in around {
                for (k, v) in rest.iter_mut().enumerate() {
                    *v -= (0..MOTIONS).map(|l| block[k][l] * x[*other][l]).sum::<f64>();
                }
            }
            x[*body] = std::array::from_fn(|k| (0..MOTIONS).map(|l| inverse[k][l] * rest[l]).sum());
        }
        let x: Vec<f64> = x.into_iter().flatten().collect();
        x.iter().all(|v| v.is_finite()).then_some(x)
    }
}

fn transposed(a: &Block) -> Block {
    std::array::from_fn(|i| std::array::from_fn(|j| a[j][i]))
}

fn product(a: &Block, b: &Block) -> Block {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..MOTIONS).map(|k| a[i][k] * b[k][j]).sum()))
}

/// The inverse of a positive definite block, by elimination with pivots.
fn inverted(a: &Block) -> Option<Block> {
    let mut a = *a;
    let mut out: Block = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j))));
    for k in 0..MOTIONS {
        let pivot = (k..MOTIONS).max_by(|i, j| a[*i][k].abs().total_cmp(&a[*j][k].abs()))?;
        if !a[pivot][k].is_finite() || a[pivot][k].abs() < 1e-20 {
            return None;
        }
        a.swap(k, pivot);
        out.swap(k, pivot);
        let scale = a[k][k];
        for j in 0..MOTIONS {
            a[k][j] /= scale;
            out[k][j] /= scale;
        }
        let (top, kept) = (a[k], out[k]);
        for i in (0..MOTIONS).filter(|i| *i != k) {
            let factor = a[i][k];
            for j in 0..MOTIONS {
                a[i][j] -= factor * top[j];
                out[i][j] -= factor * kept[j];
            }
        }
    }
    Some(out)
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
        let x = Normal::new(bodies, &rows, 1e-3).unwrap().solve(&right).unwrap();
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
}
