//! A volume or a mass, never apart from whether it is an estimate.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Div, Mul, Sub};

use serde_json::Value;

use crate::MassEstimate;

/// A volume or a mass, or anything worked out from one.
///
/// Its number and its estimate mark cannot drift apart: arithmetic keeps the mark,
/// comparisons read the number, and its words carry the mark. Whoever needs the bare number,
/// to build geometry or to write a file that holds only numbers, asks for it by name with
/// [`Amount::without_mark`].
///
/// It is not serialisable, so it cannot turn a number in a report or a file into an object.
/// Whatever is written out holds the plain number under its own name, with `estimate` beside
/// it when it is one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Amount {
    number: f64,
    estimate: Option<MassEstimate>,
}

impl Amount {
    /// A number with no doubt about it, or with `estimate`'s.
    pub fn new(number: f64, estimate: Option<MassEstimate>) -> Self {
        Self { number, estimate }
    }

    /// Set when it is an estimate.
    pub fn estimate(self) -> Option<MassEstimate> {
        self.estimate
    }

    /// The same number as an estimate that is off by `estimate`.
    #[must_use]
    pub fn marked(self, estimate: MassEstimate) -> Self {
        Self { estimate: Some(estimate), ..self }
    }

    /// The number alone. Say at the call why the mark is not needed there.
    pub fn without_mark(self) -> f64 {
        self.number
    }

    /// The same amount with its number passed through `round`, for showing.
    #[must_use]
    pub fn rounded(self, round: impl FnOnce(f64) -> f64) -> Self {
        Self { number: round(self.number), ..self }
    }

    /// The amount without its sign.
    #[must_use]
    pub fn abs(self) -> Self {
        Self { number: self.number.abs(), ..self }
    }

    /// The same amount, marked as an estimate when `doubtful`, with an unknown error if it
    /// had no mark.
    #[must_use]
    pub fn doubted(self, doubtful: bool) -> Self {
        Self { estimate: self.estimate.or(doubtful.then(MassEstimate::default)), ..self }
    }

    /// The number with `decimals` places, its unit and its mark: `12.50 g (estimate)`.
    pub fn text(self, decimals: usize, unit: &str) -> String {
        format!("{:.decimals$} {unit}{}", self.number, self.mark())
    }

    /// What follows the number: ` (estimate, within about 1%)`, or nothing.
    pub fn mark(self) -> String {
        self.estimate.map(|estimate| format!(" ({})", estimate.words())).unwrap_or_default()
    }

    /// Writes the number at `key` of the object `into`, and `estimate` beside it when it is one.
    pub fn write(self, into: &mut Value, key: &str) {
        into[key] = self.number.into();
        if let Some(estimate) = self.estimate {
            into["estimate"] = estimate.words().into();
        }
    }

    /// The result `number` of arithmetic on two amounts. `off` turns their two shares of error
    /// into its absolute error.
    fn with(number: f64, one: Self, other: Self, off: impl FnOnce(f64, f64) -> f64) -> Self {
        let share = |amount: Self| amount.estimate.map_or(Some(0.0), |estimate| estimate.volume_error);
        let estimate = (one.estimate.is_some() || other.estimate.is_some()).then(|| {
            let both = share(one).zip(share(other)).filter(|_| number != 0.0);
            MassEstimate { volume_error: both.map(|(one, other)| off(one, other) / number.abs()) }
        });
        Self { number, estimate }
    }

    /// A sum or a difference, whose absolute errors add.
    fn summed(number: f64, one: Self, other: Self) -> Self {
        Self::with(number, one, other, |a, b| a * one.number.abs() + b * other.number.abs())
    }

    /// A product or a quotient, whose shares add.
    fn scaled(number: f64, one: Self, other: Self) -> Self {
        Self::with(number, one, other, |a, b| (a + b) * number.abs())
    }
}

impl From<f64> for Amount {
    fn from(number: f64) -> Self {
        Self { number, estimate: None }
    }
}

/// Sums and differences add the absolute errors.
macro_rules! sums {
    ($trait:ident, $method:ident, $op:tt) => {
        impl $trait<Amount> for Amount {
            type Output = Amount;
            fn $method(self, other: Amount) -> Amount {
                Amount::summed(self.number $op other.number, self, other)
            }
        }
        impl $trait<f64> for Amount {
            type Output = Amount;
            fn $method(self, other: f64) -> Amount {
                self.$method(Amount::from(other))
            }
        }
        impl $trait<Amount> for f64 {
            type Output = Amount;
            fn $method(self, other: Amount) -> Amount {
                Amount::from(self).$method(other)
            }
        }
    };
}

/// Products and quotients add the shares.
macro_rules! products {
    ($trait:ident, $method:ident, $op:tt) => {
        impl $trait<Amount> for Amount {
            type Output = Amount;
            fn $method(self, other: Amount) -> Amount {
                Amount::scaled(self.number $op other.number, self, other)
            }
        }
        impl $trait<f64> for Amount {
            type Output = Amount;
            fn $method(self, other: f64) -> Amount {
                Amount { number: self.number $op other, ..self }
            }
        }
        impl $trait<Amount> for f64 {
            type Output = Amount;
            fn $method(self, other: Amount) -> Amount {
                Amount::from(self).$method(other)
            }
        }
    };
}

sums!(Add, add, +);
sums!(Sub, sub, -);
products!(Mul, mul, *);
products!(Div, div, /);

impl AddAssign<Amount> for Amount {
    fn add_assign(&mut self, other: Amount) {
        *self = *self + other;
    }
}

impl AddAssign<f64> for Amount {
    fn add_assign(&mut self, other: f64) {
        *self = *self + other;
    }
}

impl Sum for Amount {
    fn sum<I: Iterator<Item = Self>>(amounts: I) -> Self {
        amounts.fold(Self::default(), Add::add)
    }
}

impl PartialEq<f64> for Amount {
    fn eq(&self, other: &f64) -> bool {
        self.number == *other
    }
}

impl PartialOrd for Amount {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.number.partial_cmp(&other.number)
    }
}

impl PartialOrd<f64> for Amount {
    fn partial_cmp(&self, other: &f64) -> Option<std::cmp::Ordering> {
        self.number.partial_cmp(other)
    }
}

impl PartialEq<Amount> for f64 {
    fn eq(&self, other: &Amount) -> bool {
        *self == other.number
    }
}

impl PartialOrd<Amount> for f64 {
    fn partial_cmp(&self, other: &Amount) -> Option<std::cmp::Ordering> {
        self.partial_cmp(&other.number)
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.number, f)?;
        f.write_str(&self.mark())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_keeps_the_mark_and_the_error() {
        let rough = Amount::new(300.0, Some(MassEstimate { volume_error: Some(0.02) }));
        let total: Amount = [rough, Amount::from(100.0)].into_iter().sum();
        assert_eq!((total.without_mark(), total.estimate().unwrap().volume_error), (400.0, Some(0.015)));
        let grams = total * 7850.0 / 1000.0;
        assert_eq!(grams.text(1, "g"), "3140.0 g (estimate, within about 2%)");
        let unknown = rough + Amount::new(1.0, Some(MassEstimate::default()));
        assert_eq!(unknown.mark(), " (estimate)");
        let mut report = serde_json::json!({});
        rough.write(&mut report, "volume_mm3");
        assert_eq!(report, serde_json::json!({ "volume_mm3": 300.0, "estimate": "estimate, within about 2%" }));
    }

    #[test]
    fn mass_properties_are_written_with_a_plain_volume() {
        let exact = crate::MassProperties {
            volume: 8.0.into(),
            area: 24.0,
            centroid: Default::default(),
            inertia: None,
            inertia_enclosure: None,
        };
        let rough = crate::MassProperties { volume: exact.volume.doubted(true), ..exact };
        for (mass, estimate) in [(exact, None), (rough, Some(serde_json::json!({ "volume_error": null })))] {
            let written = serde_json::to_value(mass).unwrap();
            assert_eq!((&written["volume"], written.get("estimate")), (&serde_json::json!(8.0), estimate.as_ref()));
            assert_eq!(serde_json::from_value::<crate::MassProperties>(written).unwrap(), mass);
        }
    }
}
