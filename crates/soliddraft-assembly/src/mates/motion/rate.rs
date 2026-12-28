//! Values that carry their rates.
//!
//! The rows of a solve need the rate of every residual with every motion of the bodies it reads.
//! Evaluated once in this arithmetic, a residual has its value and its six rates with one body's
//! motions, exact to rounding: forward differentiation (Griewank and Walther, *Evaluating
//! Derivatives*, chapter 3).

use super::super::given::Span;
use super::Pose;
use super::interval::Number;
use std::ops::{Add, Div, Mul, Neg, Sub};

/// The motions of one body: three shifts and three turns.
const MOTIONS: usize = super::sparse::MOTIONS;

#[derive(Clone, Copy, Debug)]
pub(super) struct Rate {
    pub value: f64,
    pub by: [f64; MOTIONS],
}

impl Rate {
    /// `value`, with its rates `by` times what they were.
    fn chained(self, value: f64, by: f64) -> Rate {
        Rate { value, by: self.by.map(|rate| rate * by) }
    }

    /// `value`, whose rates are `p` times those of `self` and `q` times those of `other`.
    fn combined(self, other: Rate, value: f64, p: f64, q: f64) -> Rate {
        Rate { value, by: std::array::from_fn(|k| p * self.by[k] + q * other.by[k]) }
    }
}

impl Add for Rate {
    type Output = Rate;
    fn add(self, b: Rate) -> Rate {
        self.combined(b, self.value + b.value, 1.0, 1.0)
    }
}
impl Sub for Rate {
    type Output = Rate;
    fn sub(self, b: Rate) -> Rate {
        self.combined(b, self.value - b.value, 1.0, -1.0)
    }
}
impl Neg for Rate {
    type Output = Rate;
    fn neg(self) -> Rate {
        self.chained(-self.value, -1.0)
    }
}
impl Mul for Rate {
    type Output = Rate;
    fn mul(self, b: Rate) -> Rate {
        self.combined(b, self.value * b.value, b.value, self.value)
    }
}
impl Div for Rate {
    type Output = Rate;
    fn div(self, b: Rate) -> Rate {
        let value = self.value / b.value;
        self.combined(b, value, 1.0 / b.value, -value / b.value)
    }
}

/// The rates at which an arm from the point a body turns about is swung by its turns, by coordinate.
/// Its shifts leave the arm alone.
pub(super) fn swung([x, y, z]: [f64; 3]) -> [[f64; MOTIONS]; 3] {
    [[0.0, 0.0, 0.0, 0.0, z, -y], [0.0, 0.0, 0.0, -z, 0.0, x], [0.0, 0.0, 0.0, y, -x, 0.0]]
}

impl Number for Rate {
    fn f(v: f64) -> Rate {
        Rate { value: v, by: [0.0; MOTIONS] }
    }
    fn read(v: &Span) -> Rate {
        Rate::f(v.near)
    }
    /// A length is least where it is zero, and has the rate zero there, halfway between those of
    /// its two sides.
    fn sqrt(self) -> Rate {
        let value = self.value.sqrt();
        self.chained(value, if value == 0.0 { 0.0 } else { 0.5 / value })
    }
    fn atan2(self, x: Rate, near: f64) -> Rate {
        let size = self.value * self.value + x.value * x.value;
        self.combined(x, Number::atan2(self.value, x.value, near), x.value / size, -self.value / size)
    }
    fn middle(self) -> f64 {
        self.value
    }
    fn sin_cos(self) -> (Rate, Rate) {
        let (sine, cosine) = Number::sin_cos(self.value);
        (self.chained(sine, cosine), self.chained(cosine, -sine))
    }
    fn pi() -> Rate {
        Rate::f(std::f64::consts::PI)
    }
    /// At the bound itself it is halfway between held and free, as its two sides are.
    fn positive(self) -> Rate {
        let by = if self.value > 0.0 {
            1.0
        } else if self.value < 0.0 {
            0.0
        } else {
            0.5
        };
        self.chained(self.value.positive(), by)
    }
    fn nonzero(self) -> bool {
        self.value.nonzero()
    }
    fn min(self, other: Rate) -> Rate {
        let least = if other.value < self.value { other } else { self };
        Rate { value: Number::min(self.value, other.value), ..least }
    }
    /// A turn swings what it turns, so its rates need no arithmetic of their own.
    fn rotate(p: &Pose<Rate>, v: [Rate; 3]) -> [Rate; 3] {
        let still = Pose { turn: p.turn, scale: p.scale.value, turns: false, at: [0.0; 3] };
        let value = f64::rotate(&still, v.map(|c| c.value));
        let mut by = if p.turns { swung(value) } else { [[0.0; MOTIONS]; 3] };
        if v.iter().any(|c| c.by != [0.0; MOTIONS]) {
            for k in 0..MOTIONS {
                let own = f64::rotate(&still, v.map(|c| c.by[k]));
                by.iter_mut().zip(own).for_each(|(by, own)| by[k] += own);
            }
        }
        std::array::from_fn(|i| Rate { value: value[i], by: by[i] })
    }
    fn clamp01(self) -> Rate {
        let inside = self.value > 0.0 && self.value < 1.0;
        self.chained(self.value.clamp01(), if inside { 1.0 } else { 0.0 })
    }
}
