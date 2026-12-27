//! What a check says of a pair of parts: one plain sentence, from what is known of them.

use super::{ClearanceOutcome, DistanceBounds, Outcome, PairResult};

/// A number known to lie from `lo` to `hi`, when that leaves no more open than it tells. A range
/// such as 0.001 to 4,000 is no size, and is not shown as one.
fn sized(lo: f64, hi: f64) -> Option<(f64, bool)> {
    let value = 0.5 * (lo + hi);
    (lo > 0.0 && hi - lo <= lo).then_some((value, hi - lo > 1e-3 * value))
}

/// The smallest number a sentence shows. What is less is said to be so, never to be nothing.
const LEAST: f64 = 1e-6;

/// A size in words: four digits, and "about" where it is not known that well.
fn words(size: (f64, bool), about: bool, unit: &str) -> String {
    let (value, rough) = size;
    if value > 0.0 && value < LEAST {
        return format!("less than {} {unit}", digits(LEAST));
    }
    format!("{}{} {unit}", if rough || about { "about " } else { "" }, digits(value))
}

/// Four digits of a number of at least [`LEAST`], or of nothing.
fn digits(value: f64) -> String {
    let places = if value > 0.0 { (3 - value.log10().floor() as i32).clamp(0, 9) as usize } else { 0 };
    let text = format!("{value:.places$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

/// How far apart parts are that are from `lo` to `hi` apart, and not touching.
fn distance(lo: f64, hi: Option<f64>, about: bool) -> String {
    let Some(hi) = hi else { return format!("at least {}", words((lo, false), about, "mm")) };
    if hi - lo <= 1e-3 * hi {
        words((hi, false), about, "mm")
    } else if lo < LEAST {
        format!("up to {}", words((hi, false), false, "mm"))
    } else {
        format!("{}{} to {} mm", if about { "about " } else { "" }, digits(lo), digits(hi))
    }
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
            let apart = distance(lo, hi, pair.about);
            match (clearance, pair.clearance) {
                (Some(asked), Some(ClearanceOutcome::Below)) => {
                    format!(
                        "{names} are {apart} apart, not more than the {} asked for.",
                        words((asked, false), false, "mm")
                    )
                }
                (Some(asked), Some(ClearanceOutcome::Undecided)) => {
                    format!(
                        "{names} are apart. Whether by more than {} is not known.",
                        words((asked, false), false, "mm")
                    )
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
        // What is there is never said to be nothing.
        assert_eq!(said(2e-9, 2e-9), "less than 0.000001 mm³");
        assert_eq!(said(2.5e-6, 2.5e-6), "0.0000025 mm³");
        let apart = |lo, hi| distance(lo, Some(hi), false);
        assert_eq!(apart(3e-15, 3e-15), "less than 0.000001 mm");
        assert_eq!(apart(0.00002, 0.00002), "0.00002 mm");
        assert_eq!(apart(0.0, 0.0003), "up to 0.0003 mm");
        assert_eq!(apart(9.98, 10.02), "9.98 to 10.02 mm");
    }
}
