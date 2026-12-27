//! Exact lengths, angles and factors.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Why text does not read as a number.
enum Unread {
    NotANumber,
    TooLarge,
}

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

    /// Reads a decimal such as `-2.5` or `1e-3`, rounded to nine places, half away from
    /// zero. None for text that is not a decimal and for a number over ten million.
    pub fn parse(text: &str) -> Option<Num> {
        Num::read(text).ok()
    }

    fn read(text: &str) -> Result<Num, Unread> {
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().map_err(|_| Unread::NotANumber)?),
            None => (text, 0),
        };
        let (negative, unsigned) = match mantissa.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, mantissa.strip_prefix('+').unwrap_or(mantissa)),
        };
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return Err(Unread::NotANumber);
        }
        let Some(first) = digits.iter().position(|&digit| digit != b'0') else {
            return Ok(Num::ZERO);
        };
        // The digits before this place make the number of units; the one at it rounds them.
        let end = whole.len() as i64 + i64::from(exponent) + 9;
        let digit = |place: i64| {
            usize::try_from(place).ok().and_then(|place| digits.get(place)).map_or(0, |&digit| i64::from(digit - b'0'))
        };
        if end - first as i64 > 17 {
            return Err(Unread::TooLarge);
        }
        let units = (first as i64..end).fold(0, |units, place| units * 10 + digit(place)) + i64::from(digit(end) >= 5);
        Num::from_units(if negative { -units } else { units }).ok_or(Unread::TooLarge)
    }

    /// A value rounded to nine places. None when it is not finite or over ten million.
    pub(crate) fn nearest(value: f64) -> Option<Num> {
        let units = (value * SCALE as f64).round();
        if !units.is_finite() || units.abs() > LIMIT as f64 {
            return None;
        }
        Num::from_units(units as i64)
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
        Num::read(&text).map_err(|why| {
            de::Error::custom(match why {
                Unread::NotANumber => format!("{text:?} is not a number"),
                Unread::TooLarge => format!("{text:?} is more than ten million millimetres"),
            })
        })
    }
}
