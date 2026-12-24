//! Which feature of a new run is which feature of the part.
//!
//! Mates, colours, drawings and manufacturing information name a feature by its id, so a
//! feature has to keep its id when the script that makes it changes. What a feature is does
//! not depend on how many come before it: features are matched by the name the user gave
//! them, then by what uses them and what they use, and the rest by how alike their
//! definitions are, in order. The steps are those of tree differencing: sure anchors first,
//! then what hangs on them, then an alignment of the rest (Falleri, Morandat, Blanc, Martinez
//! and Monperrus, "Fine-grained and Accurate Source Code Differencing", ASE 2014).

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use soliddraft_model::{Feature, FeatureId, ScriptCall};

use super::definition::plain;

/// Where the features a run makes get their ids from.
pub(crate) enum Keep {
    /// The features the part has, matched by what they are.
    Alike(Vec<Feature>),
    /// The features the script was written for: it makes them by the same names. `plan` is the
    /// order it should make them in.
    Named {
        /// The features.
        features: Vec<Feature>,
        /// Their ids in the order they are made, as far as it is known.
        plan: Vec<FeatureId>,
    },
}

impl Keep {
    /// The ids a first run gives. When they turn out right, that run is all it takes.
    pub(super) fn plan(&self, calls: &[ScriptCall]) -> Vec<FeatureId> {
        match self {
            Self::Alike(features) if features.is_empty() => Vec::new(),
            Self::Alike(_) => calls.iter().flat_map(|call| call.made.iter().copied()).collect(),
            Self::Named { plan, .. } => plan.clone(),
        }
    }

    /// The ids the features a run made should have, in the order it made them. None when they
    /// have them.
    pub(super) fn right(&self, made: &[Feature], calls: &[ScriptCall], next: FeatureId) -> Option<Vec<FeatureId>> {
        let (own, found) = match self {
            Self::Alike(features) => (features, matched(features, made)),
            Self::Named { features, .. } => {
                let same = |f: &Feature| features.iter().find(|own| own.name == f.name);
                (features, made.iter().filter_map(|f| Some((f.id, same(f)?.id))).collect())
            }
        };
        if own.is_empty() {
            return None;
        }
        let taken: HashSet<FeatureId> = found.values().copied().collect();
        let mut fresh = next.0;
        let given: Vec<FeatureId> = calls.iter().flat_map(|call| call.made.iter().copied()).collect();
        let right = given.iter().map(|id| match found.get(id) {
            Some(own) => *own,
            // A feature of its own, or one the script takes out again.
            None if !taken.contains(id) && own.iter().all(|f| f.id != *id) => *id,
            None => {
                while given.contains(&FeatureId(fresh)) {
                    fresh += 1;
                }
                fresh += 1;
                FeatureId(fresh - 1)
            }
        });
        let right: Vec<FeatureId> = right.collect();
        (right != given).then_some(right)
    }
}

/// A feature as the matching sees it.
struct Seen<'f> {
    feature: &'f Feature,
    /// Its kind, as saved.
    kind: String,
    /// The values in its definition, each with where it is. Which features it reads is left out.
    says: Vec<(String, String)>,
    reads: Vec<FeatureId>,
}

impl<'f> Seen<'f> {
    fn of(feature: &'f Feature) -> Self {
        fn walk(value: &Value, at: &mut String, out: &mut Vec<(String, String)>) {
            let len = at.len();
            match value {
                Value::Object(fields) => {
                    let id = |key: &str, value: &Value| matches!(key, "feature" | "sketch") && value.is_number();
                    for (key, value) in fields.iter().filter(|(key, value)| !id(key, value)) {
                        at.push('.');
                        at.push_str(key);
                        walk(value, at, out);
                        at.truncate(len);
                    }
                }
                Value::Array(items) => {
                    for (i, value) in items.iter().enumerate() {
                        at.push_str(&format!(".{i}"));
                        walk(value, at, out);
                        at.truncate(len);
                    }
                }
                other => out.push((at.clone(), other.to_string())),
            }
        }
        let value = plain(&feature.kind);
        let mut says = Vec::new();
        walk(&value, &mut String::new(), &mut says);
        says.sort();
        let kind = value["type"].as_str().unwrap_or_default().to_owned();
        Self { feature, kind, says, reads: feature.kind.dependencies() }
    }

    /// Whether the user gave its name. A name the app gave is its kind's word and a number.
    fn is_named(&self) -> bool {
        let word = self.feature.kind.base_name();
        let number = self.feature.name.strip_prefix(word);
        !number.is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    }

    /// How alike two features of one kind are, from just over 0 to 2.
    fn like(&self, other: &Self) -> f64 {
        let (mut a, mut b, mut same) = (self.says.iter().peekable(), other.says.iter().peekable(), 0.0);
        while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
            match x.cmp(y) {
                std::cmp::Ordering::Less => drop(a.next()),
                std::cmp::Ordering::Greater => drop(b.next()),
                std::cmp::Ordering::Equal => {
                    same += 1.0;
                    a.next();
                    b.next();
                }
            }
        }
        let all = self.says.len().max(other.says.len()).max(1) as f64;
        let name = if self.feature.name == other.feature.name { 0.01 } else { 0.0 };
        0.5 + same / all + name
    }
}

/// The id of the old feature each new one is.
fn matched(old: &[Feature], new: &[Feature]) -> HashMap<FeatureId, FeatureId> {
    let (old, new): (Vec<Seen<'_>>, Vec<Seen<'_>>) =
        (old.iter().map(Seen::of).collect(), new.iter().map(Seen::of).collect());
    let (mut of_new, mut of_old) = (vec![None; new.len()], vec![None; old.len()]);
    // By the name the user gave.
    for (n, seen) in new.iter().enumerate().filter(|(_, seen)| seen.is_named()) {
        let same = |o: &Seen<'_>| o.feature.name == seen.feature.name && o.kind == seen.kind;
        if let Some(o) = old.iter().position(same).filter(|o| of_old[*o].is_none()) {
            (of_new[n], of_old[o]) = (Some(o), Some(n));
        }
    }
    // By what they use: the sketch of a matched extrusion is the sketch of the other.
    let place = |all: &[Seen<'_>], id: FeatureId| all.iter().position(|seen| seen.feature.id == id);
    for n in (0..new.len()).rev() {
        let Some(o) = of_new[n] else { continue };
        for (a, b) in new[n].reads.iter().zip(&old[o].reads) {
            let (Some(a), Some(b)) = (place(&new, *a), place(&old, *b)) else { continue };
            if of_new[a].is_none() && of_old[b].is_none() && new[a].kind == old[b].kind && !new[a].is_named() {
                (of_new[a], of_old[b]) = (Some(b), Some(a));
            }
        }
    }
    // The rest in order, as alike as can be. Two different given names are two features only
    // when something else fits better.
    let open = |matches: &[Option<usize>]| (0..matches.len()).filter(|i| matches[*i].is_none()).collect::<Vec<_>>();
    let (left, right) = (open(&of_old), open(&of_new));
    // The best sum from each pair of places on.
    let mut best = vec![vec![0.0_f64; right.len() + 1]; left.len() + 1];
    let score = |o: usize, n: usize| (old[o].kind == new[n].kind).then(|| old[o].like(&new[n]));
    let scores: Vec<Vec<Option<f64>>> = left.iter().map(|o| right.iter().map(|n| score(*o, *n)).collect()).collect();
    for i in (0..left.len()).rev() {
        for j in (0..right.len()).rev() {
            let pair = scores[i][j].map_or(0.0, |score| score + best[i + 1][j + 1]);
            best[i][j] = pair.max(best[i + 1][j]).max(best[i][j + 1]);
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if scores[i][j].is_some_and(|score| score + best[i + 1][j + 1] >= best[i][j]) {
            of_new[right[j]] = Some(left[i]);
            (i, j) = (i + 1, j + 1);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let pairs = new.iter().zip(of_new).filter_map(|(n, o)| Some((n.feature.id, old[o?].feature.id)));
    pairs.collect()
}
