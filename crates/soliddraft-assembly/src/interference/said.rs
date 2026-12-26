//! What a check says of a pair of parts: one plain sentence, from what is known of them.

use super::{ClearanceOutcome, DistanceBounds, Outcome, PairResult, mm, span};

/// A number known to lie from `lo` to `hi`, when that leaves no more open than it tells. A range
/// such as 0.001 to 4,000 is no size, and is not shown as one.
fn sized(lo: f64, hi: f64) -> Option<(f64, bool)> {
    let value = 0.5 * (lo + hi);
    (lo > 0.0 && hi - lo <= lo).then_some((value, hi - lo > 1e-3 * value))
}

/// A size in words: four digits, and "about" where it is not known that well.
fn words(size: (f64, bool), about: bool, unit: &str) -> String {
    let (value, rough) = size;
    let places = (3 - value.log10().floor() as i32).clamp(0, 6) as usize;
    let text = format!("{value:.places$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{}{text} {unit}", if rough || about { "about " } else { "" })
}

/// The answer for `pair`, compared for `clearance` when one was asked for.
pub(super) fn sentence(pair: &PairResult, clearance: Option<f64>) -> String {
    let names = format!("{} and {}", pair.a_label, pair.b_label);
    let ran_out = pair.exact_refused.iter().any(|r| r.code == "numbers.operation-budget");
    match pair.outcome {
        Outcome::Interferes => {
            let volume = pair.overlap_mm3.and_then(|v| sized(v.lo, v.hi)).map(|v| words(v, pair.about, "mm³"));
            let depth = pair.depth_mm.and_then(|d| sized(d.lo, d.hi?)).map(|d| words(d, pair.about, "mm"));
            match (volume, depth) {
                (Some(volume), Some(depth)) => {
                    format!("{names} overlap: they share {volume}, {depth} thick at its thickest.")
                }
                (Some(volume), None) => format!("{names} overlap: they share {volume}."),
                (None, Some(depth)) => format!("{names} overlap: what they share is {depth} thick at its thickest."),
                (None, None) => format!("{names} overlap. How much is not known."),
            }
        }
        Outcome::Touching => format!("{names} touch and do not overlap."),
        Outcome::Clear => {
            let DistanceBounds { lo, hi } = pair.distance;
            let apart = hi.map_or_else(|| format!("at least {}", mm(lo)), |hi| span(lo, hi));
            let apart = if pair.about { format!("about {apart}") } else { apart };
            match (clearance, pair.clearance) {
                (Some(asked), Some(ClearanceOutcome::Below)) => {
                    format!("{names} are {apart} apart, not more than the {} asked for.", mm(asked))
                }
                (Some(asked), Some(ClearanceOutcome::Undecided)) => {
                    format!("{names} are apart. Whether by more than {} is not known.", mm(asked))
                }
                _ => format!("{names} are {apart} apart."),
            }
        }
        Outcome::TouchingOrUndecided if ran_out => {
            format!("Comparing {names} took too long, so whether they touch or overlap is not known.")
        }
        Outcome::TouchingOrUndecided if pair.overlap_mm3.is_some_and(|v| v.hi == 0.0) => {
            format!("{names} do not overlap. Whether they touch is not known.")
        }
        Outcome::TouchingOrUndecided if pair.distance.hi.is_none() => {
            format!("Whether {names} touch or overlap is not known.")
        }
        Outcome::TouchingOrUndecided => format!("{names} are too close to tell whether they touch or overlap."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_size_is_given_as_one() {
        assert_eq!(sized(0.0012, 4056.0), None);
        assert_eq!(sized(0.0, 0.0), None);
        let said = |lo, hi| words(sized(lo, hi).unwrap(), false, "mm³");
        assert_eq!(said(200.0, 200.0), "200 mm³");
        assert_eq!(said(0.99996, 1.00004), "1 mm³");
        assert_eq!(said(1200.0, 1300.0), "about 1250 mm³");
        assert_eq!(said(0.01234, 0.01234), "0.01234 mm³");
    }
}
