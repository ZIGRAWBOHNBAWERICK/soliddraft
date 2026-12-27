//! The control cage of a freeform shape.
//!
//! A cage is a closed body of flat-sided, four-cornered faces. The user pulls its points,
//! edges and faces and a smooth body follows. This crate holds the cage as it is saved, the
//! rules a legal cage keeps and the tools that change it. The smooth surface is the
//! kernel's work; nothing here evaluates it.
//!
//! A [`Cage`] is always legal, and an [`Edit`] returns a new one, so undoing an edit is
//! keeping the cage it started from.
//!
//! Lengths are millimetres in the part's own axes, held exactly ([`Num`]) on a grid of
//! nine decimals. What a tool works out is rounded to three decimals, the same way on both
//! sides of a mirror. [`Cage::from_json`] reads a file and keeps a refusal's code and ids.

mod cage;
mod edit;
mod number;
mod offset;
mod pull;
mod split;
mod start;
mod topology;

pub use cage::{Axis, Cage, MAX_FACES, Mirror, Point, Refusal};
pub use edit::{Edit, Pull, Selection};
pub use number::Num;
