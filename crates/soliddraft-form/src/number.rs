//! Exact lengths, angles and factors.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Units in one: nine decimal places.
pub(crate) const SCALE: i64 = 1_000_000_000;
/// The step a tool rounds to, 0.001, in units.
const STEP: i128 = SCALE as i128 / 1000;
/// The largest size a number takes, ten kilometres in millimetres. It keeps every product
/// the tools form inside 128 bits.
const LIMIT: i64 = 10_000_000 * SCALE;

/// A decimal number with at most nine places, written in files as a string.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Num(i64);

impl Num {
    /// Zero.
    pub const ZERO: Num = Num(0);
    /// One.
    pub const ONE: Num = Num(SCALE);

    /// Reads a decimal such as `-2.5` or `1e-3`. A number with more than nine places or
    /// over ten million is not taken.
    pub fn parse(text: &str) -> Option<Num> {
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let (negative, digits) = match mantissa.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, mantissa.strip_prefix('+').unwrap_or(mantissa)),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        if whole.len() + fraction.len() == 0 {
            return None;
        }
        // The power of ten that takes the digits, read as one integer, to units.
        let mut shift = exponent.checked_add(9)? - i32::try_from(fraction.len()).ok()?;
        let mut units: i64 = 0;
        for digit in whole.chars().chain(fraction.chars()) {
            units = units.checked_mul(10)?.checked_add(i64::from(digit.to_digit(10)?))?;
        }
        while units != 0 && shift < 0 {
            if units % 10 != 0 {
                return None;
            }
            units /= 10;
            shift += 1;
        }
        while units != 0 && shift > 0 {
            units = units.checked_mul(10)?;
            shift -= 1;
        }
        Num::from_units(if negative { -units } else { units })
    }

    /// A value rounded to three decimals, half away from zero. None when it is not finite
    /// or over ten million.
    pub fn round(value: f64) -> Option<Num> {
        let steps = (value * 1000.0).round();
        if !steps.is_finite() || steps.abs() > (LIMIT / STEP as i64) as f64 {
            return None;
        }
        Num::from_units(steps as i64 * STEP as i64)
    }

    /// The nearest floating point value.
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / SCALE as f64
    }

    pub(crate) fn units(self) -> i64 {
        self.0
    }

    pub(crate) fn from_units(units: i64) -> Option<Num> {
        (units.unsigned_abs() <= LIMIT as u64).then_some(Num(units))
    }

    /// `numerator / denominator` units, rounded to three decimals, half away from zero.
    /// The denominator is positive.
    pub(crate) fn from_ratio(numerator: i128, denominator: i128) -> Option<Num> {
        let step = denominator.checked_mul(STEP)?;
        let magnitude = numerator.checked_abs()?.checked_add(step / 2)? / step;
        let units = i64::try_from(magnitude.checked_mul(STEP)?).ok()?;
        Num::from_units(if numerator < 0 { -units } else { units })
    }

    pub(crate) fn negated(self) -> Num {
        Num(-self.0)
    }
}

impl From<i32> for Num {
    fn from(value: i32) -> Num {
        // Every i32 is within the limit or clamps to it.
        Num((i64::from(value)).saturating_mul(SCALE).clamp(-LIMIT, LIMIT))
    }
}

impl fmt::Display for Num {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let units = self.0.unsigned_abs();
        let (whole, fraction) = (units / SCALE as u64, units % SCALE as u64);
        if fraction == 0 {
            return write!(f, "{sign}{whole}");
        }
        let fraction = format!("{fraction:09}");
        write!(f, "{sign}{whole}.{}", fraction.trim_end_matches('0'))
    }
}

impl fmt::Debug for Num {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Num, D::Error> {
        let text = String::deserialize(deserializer)?;
        Num::parse(&text).ok_or_else(|| de::Error::custom(format_args!("{text:?} is not a length")))
    }
}
