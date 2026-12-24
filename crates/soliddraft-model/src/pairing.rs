//! Which item of a list is which item of another version of it.
//!
//! The write-back of an edit into a script's text and the carrying over of a later edit ask
//! the same question, and both take the answer from here. Items that are the same are
//! paired first, as many as can be, and what lies between them is aligned so that the least
//! changes: sure anchors first and the rest between them, as in tree differencing (Falleri,
//! Morandat, Blanc, Martinez and Monperrus, "Fine-grained and Accurate Source Code
//! Differencing", ASE 2014).

use serde_json::Value;

/// How far apart two numbers may be and still be the same size: a solver's last digits.
const NOISE: f64 = 1e-6;

/// Whether two numbers are the same size.
pub fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= NOISE
}

/// Whether two values say the same, but for the last digits of a number.
pub fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            a == b || near(a.as_f64().unwrap_or(f64::NAN), b.as_f64().unwrap_or(f64::NAN))
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| alike(a, b)))
        }
        _ => a == b,
    }
}

/// What it costs to make one item of a list the other: less than taking one out and putting
/// the other in when they are of one form, and less the more they have in common.
fn distance(a: &Value, b: &Value) -> f64 {
    fn count(a: &Value, b: &Value, all: &mut f64, other: &mut f64) -> bool {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(key, x)| y.get(key).is_some_and(|y| count(x, y, all, other)))
            }
            (Value::Array(x), Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(x, y)| count(x, y, all, other))
            }
            _ => {
                *all += 1.0;
                // Of two items that both differ, the one with the nearer number is the same one.
                *other += match (a.as_f64(), b.as_f64()) {
                    _ if alike(a, b) => 0.0,
                    (Some(a), Some(b)) => 0.5 + 0.5 * ((a - b).abs() / (a.abs() + b.abs())).min(1.0),
                    _ => 1.0,
                };
                std::mem::discriminant(a) == std::mem::discriminant(b)
            }
        }
    }
    let (mut all, mut other) = (0.0, 0.0);
    if count(a, b, &mut all, &mut other) { 1.5 * other / f64::max(all, 1.0) } else { 2.0 }
}

/// The number an item goes by, for lists whose items have one.
fn number(item: &Value) -> Option<u64> {
    item.get("id")?.as_u64()
}

/// Which items of a list stay, each with its place before and after, the rest having gone or
/// come. Items that have a number of their own are known by it, wherever they stand.
pub fn aligned(a: &[Value], b: &[Value]) -> Vec<(usize, usize)> {
    if a.iter().chain(b).all(|item| number(item).is_some()) {
        let place = |item: &Value| b.iter().position(|other| number(other) == number(item));
        return a.iter().enumerate().filter_map(|(i, item)| Some((i, place(item)?))).collect();
    }
    let start = a.iter().zip(b).take_while(|(a, b)| alike(a, b)).count();
    let (x, y) = (&a[start..], &b[start..]);
    let end = x.iter().rev().zip(y.iter().rev()).take_while(|(a, b)| alike(a, b)).count();
    let (x, y) = (&x[..x.len() - end], &y[..y.len() - end]);
    // From each pair of places on: how many items are the same, at most, and what the rest
    // costs then.
    let better = |a: (usize, f64), b: (usize, f64)| if a.0 > b.0 || a.0 == b.0 && a.1 <= b.1 { a } else { b };
    let pair = |i: usize, j: usize| if alike(&x[i], &y[j]) { (1, 0.0) } else { (0, distance(&x[i], &y[j])) };
    let pairs: Vec<Vec<(usize, f64)>> = (0..x.len()).map(|i| (0..y.len()).map(|j| pair(i, j)).collect()).collect();
    let mut best = vec![vec![(0_usize, 0.0_f64); y.len() + 1]; x.len() + 1];
    let plus = |a: (usize, f64), b: (usize, f64)| (a.0 + b.0, a.1 + b.1);
    for i in (0..=x.len()).rev() {
        for j in (0..=y.len()).rev() {
            best[i][j] = match (i < x.len(), j < y.len()) {
                (true, true) => {
                    let changed = better(plus((0, 1.0), best[i + 1][j]), plus((0, 1.0), best[i][j + 1]));
                    if pairs[i][j].1 < 2.0 { better(plus(pairs[i][j], best[i + 1][j + 1]), changed) } else { changed }
                }
                _ => (0, (x.len() - i + y.len() - j) as f64),
            };
        }
    }
    let mut found: Vec<(usize, usize)> = (0..start).map(|i| (i, i)).collect();
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if pairs[i][j].1 < 2.0 && plus(pairs[i][j], best[i + 1][j + 1]) == best[i][j] {
            found.push((start + i, start + j));
            (i, j) = (i + 1, j + 1);
        } else if plus((0, 1.0), best[i + 1][j]) == best[i][j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found.extend((0..end).rev().map(|k| (a.len() - 1 - k, b.len() - 1 - k)));
    found
}

/// A list changed on two sides. `edited` and `now` were both made from `base`, whose items
/// are paired with theirs in `to_edited` and `to_now`. The order is the edit's, and what only
/// `now` has goes after what it follows there. `merge` makes one item of three. `gone` says
/// what becomes of an item the edit has and `now` has lost.
pub(crate) fn merged_list<T: Clone, E>(
    (base, edited, now): (&[T], &[T], &[T]),
    to_edited: &[(usize, usize)],
    to_now: &[(usize, usize)],
    mut merge: impl FnMut(&T, &T, &T) -> Result<T, E>,
    mut gone: impl FnMut(&T, &T) -> Result<Option<T>, E>,
) -> Result<Vec<T>, E> {
    let mut out: Vec<(T, Option<usize>)> = Vec::with_capacity(edited.len());
    for (j, item) in edited.iter().enumerate() {
        let Some((was, _)) = to_edited.iter().find(|(_, place)| *place == j) else {
            out.push((item.clone(), None));
            continue;
        };
        match to_now.iter().find(|(place, _)| place == was) {
            Some((_, k)) => out.push((merge(&base[*was], item, &now[*k])?, Some(*k))),
            None => out.extend(gone(&base[*was], item)?.map(|item| (item, None))),
        }
    }
    for (k, item) in now.iter().enumerate() {
        if to_now.iter().any(|(_, place)| *place == k) {
            continue;
        }
        let before = out.iter().enumerate().filter_map(|(at, (_, place))| Some((place.filter(|p| *p < k)?, at)));
        let at = before.max().map_or(0, |(_, at)| at + 1);
        out.insert(at, (item.clone(), Some(k)));
    }
    Ok(out.into_iter().map(|(item, _)| item).collect())
}

/// `edited`, which was made from `base`, as the same edit makes it from `now`: a three-way
/// merge, where the edit wins.
pub(crate) fn merged(base: &Value, edited: &Value, now: &Value) -> Value {
    if base == edited || edited == now {
        return now.clone();
    }
    if base == now {
        return edited.clone();
    }
    match (base, edited, now) {
        (Value::Object(a), Value::Object(b), Value::Object(c)) => {
            let field = |key: &String| match (a.get(key), b.get(key), c.get(key)) {
                // The number the next item gets is above both.
                (_, Some(b), Some(c)) if key.starts_with("next_") => {
                    Some(if b.as_f64() > c.as_f64() { b } else { c }.clone())
                }
                (Some(a), Some(b), Some(c)) => Some(merged(a, b, c)),
                (a, b, now) => if a == b { now } else { b }.cloned(),
            };
            let more = c.keys().filter(|key| !b.contains_key(*key));
            b.keys().chain(more).filter_map(|key| Some((key.clone(), field(key)?))).collect()
        }
        (Value::Array(a), Value::Array(b), Value::Array(c)) => {
            let plain = |items: &[Value]| items.iter().all(|item| !item.is_object() && !item.is_array());
            // A place in space, such as a direction, and not a list that grows.
            if a.len() == b.len() && b.len() == c.len() && plain(a) && plain(b) && plain(c) {
                return a.iter().zip(b).zip(c).map(|((a, b), c)| merged(a, b, c)).collect();
            }
            let list = merged_list(
                (a, b, c),
                &aligned(a, b),
                &aligned(a, c),
                |a, b, c| Ok::<_, std::convert::Infallible>(merged(a, b, c)),
                |was, item| Ok((was != item).then(|| item.clone())),
            );
            let Ok(list) = list;
            Value::Array(list)
        }
        _ => edited.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn at(points: &[(i32, i32)]) -> Value {
        points.iter().map(|(u, v)| json!({ "u": u, "v": v })).collect()
    }

    #[test]
    fn a_list_changed_on_two_sides_keeps_both_changes() {
        // Two points that follow a height from 5 to 10, and an edit made before they did.
        let (base, now) = (at(&[(-30, 5), (30, 5)]), at(&[(-30, 10), (30, 10)]));
        for (edited, wanted) in [
            // One more, one less, and one of each: the new one stays where it was put.
            (at(&[(-30, 5), (30, 5), (55, 5)]), at(&[(-30, 10), (30, 10), (55, 5)])),
            (at(&[(-30, 5), (0, 5), (30, 5)]), at(&[(-30, 10), (0, 5), (30, 10)])),
            (at(&[(30, 5)]), at(&[(30, 10)])),
            (at(&[(30, 5), (0, 5)]), at(&[(30, 10), (0, 5)])),
            (at(&[]), at(&[])),
            (at(&[(-31, 5), (30, 5)]), at(&[(-31, 10), (30, 10)])),
        ] {
            assert_eq!(merged(&base, &edited, &now), wanted, "{edited}");
        }
        // The script's list grew or shrank while the edit moved a point.
        let edited = at(&[(-30, 5), (31, 5)]);
        assert_eq!(merged(&base, &edited, &at(&[(-30, 5), (0, 5), (30, 5)])), at(&[(-30, 5), (0, 5), (31, 5)]));
        assert_eq!(merged(&base, &edited, &at(&[(30, 5)])), at(&[(31, 5)]));
        assert_eq!(merged(&base, &at(&[(30, 5)]), &at(&[(-30, 5), (30, 5), (60, 5)])), at(&[(30, 5), (60, 5)]));
    }

    #[test]
    fn items_with_a_number_are_known_by_it() {
        let items = |all: &[(u32, i32)]| -> Value { all.iter().map(|(id, r)| json!({ "id": id, "r": r })).collect() };
        let base = json!({ "entities": items(&[(1, 5), (2, 5)]), "next_entity": 3 });
        let edited = json!({ "entities": items(&[(2, 5), (3, 5)]), "next_entity": 4 });
        let now = json!({ "entities": items(&[(1, 8), (2, 8)]), "next_entity": 3 });
        let wanted = json!({ "entities": items(&[(2, 8), (3, 5)]), "next_entity": 4 });
        assert_eq!(merged(&base, &edited, &now), wanted);
        // A direction is one value of three numbers, not a list.
        let turned = merged(&json!([0, 0, 1]), &json!([0, 1, 0]), &json!([0, 0, 2]));
        assert_eq!(turned, json!([0, 1, 0]));
    }
}
