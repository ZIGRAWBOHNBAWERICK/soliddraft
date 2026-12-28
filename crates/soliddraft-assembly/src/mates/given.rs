//! The numbers mates hold, with what the bounded solver reads of each worked out once.
//!
//! A solve moves the parts and leaves the numbers of its mates alone, and it reads those thousands
//! of times. Rounding a fraction and enclosing it cost far more than the arithmetic they go into.

use std::fmt;
use std::ops::{Add, Deref, Mul, Sub};
use std::sync::Arc;

use num_rational::BigRational;
use soliddraft_kernel_api::{EnclosedSupport, SupportBounds};

use super::motion::Interval;
use super::solver::{nearest, rational};

/// What the bounded solver reads of a number: the nearest double and an enclosure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Span {
    pub near: f64,
    pub within: Interval,
}

impl From<&SupportBounds> for Span {
    fn from(v: &SupportBounds) -> Span {
        let ends = rational(&v.lo).zip(rational(&v.hi)).filter(|(lo, hi)| lo <= hi);
        let Some((lo, hi)) = ends else { return Span { near: f64::NAN, within: Interval::whole() } };
        let near = nearest(&lo) * 0.5 + nearest(&hi) * 0.5;
        Span { near, within: Interval { lo: Interval::of(&lo).lo, hi: Interval::of(&hi).hi } }
    }
}

/// An exact number, with its span.
#[derive(Clone)]
pub(crate) struct Fraction {
    exact: Arc<BigRational>,
    pub span: Span,
}

impl From<BigRational> for Fraction {
    fn from(exact: BigRational) -> Fraction {
        let span = Span { near: nearest(&exact), within: Interval::of(&exact) };
        Fraction { exact: Arc::new(exact), span }
    }
}

impl Default for Fraction {
    fn default() -> Fraction {
        BigRational::default().into()
    }
}

impl Deref for Fraction {
    type Target = BigRational;

    fn deref(&self) -> &BigRational {
        &self.exact
    }
}

impl PartialEq for Fraction {
    fn eq(&self, other: &Fraction) -> bool {
        self.exact == other.exact
    }
}

impl fmt::Debug for Fraction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.exact.fmt(f)
    }
}

/// Exact arithmetic takes a fraction as it takes the number it holds.
macro_rules! exactly {
    ($($op:ident $method:ident),*) => {$(
        impl $op<&Fraction> for BigRational {
            type Output = BigRational;
            fn $method(self, other: &Fraction) -> BigRational {
                $op::$method(self, &**other)
            }
        }
        impl $op<&Fraction> for &BigRational {
            type Output = BigRational;
            fn $method(self, other: &Fraction) -> BigRational {
                $op::$method(self, &**other)
            }
        }
        impl $op<BigRational> for &Fraction {
            type Output = BigRational;
            fn $method(self, other: BigRational) -> BigRational {
                $op::$method(&**self, other)
            }
        }
    )*};
}
exactly!(Add add, Sub sub, Mul mul);

/// An off-axis or algebraic support, as [`EnclosedSupport`] has it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Enclosed {
    Plane {
        normal: [Span; 3],
        through: [Span; 3],
    },
    Axis {
        direction: [Span; 3],
        through: [Span; 3],
        radius_squared: Option<Span>,
        outward: Option<bool>,
        slope: Option<Span>,
    },
    Point {
        at: [Span; 3],
        radius_squared: Option<Span>,
        outward: Option<bool>,
    },
}

impl From<&EnclosedSupport> for Enclosed {
    fn from(support: &EnclosedSupport) -> Enclosed {
        let three = |v: &[SupportBounds; 3]| v.each_ref().map(Span::from);
        let one = |v: &Option<SupportBounds>| v.as_ref().map(Span::from);
        match support {
            EnclosedSupport::Plane { normal, through } => {
                Enclosed::Plane { normal: three(normal), through: three(through) }
            }
            EnclosedSupport::Axis { direction, through, radius_squared, outward, slope } => Enclosed::Axis {
                direction: three(direction),
                through: three(through),
                radius_squared: one(radius_squared),
                outward: *outward,
                slope: one(slope),
            },
            EnclosedSupport::Point { at, radius_squared, outward } => {
                Enclosed::Point { at: three(at), radius_squared: one(radius_squared), outward: *outward }
            }
        }
    }
}
