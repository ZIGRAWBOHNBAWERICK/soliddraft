//! Screws into holes: which holes a pick means, what a screw through each of them goes
//! through, which standard screw fits and how long it is, and putting them in, mated.
//!
//! A part's holes are read from its shape by the feature finder ([`bores`]), so a hole is
//! the same thing whether a feature made it, an assembly cut did or a STEP file brought it.
//! From a picked hole the line of its axis is followed through every part shown, both ways,
//! until something is in the way ([`line`]). The holes met there say what the screw is: the
//! size, whether a thread or a nut holds it, and how long it has to be ([`offer`]). The whole
//! screw is then checked where it would stand, against every part shown and the screws put in
//! with it ([`solid`]), and the next kind, length or side is taken where one has no room. It is
//! put in with ordinary Concentric and Coincident mates to the hole its head sits on, so it
//! follows when the part changes ([`place`]).

mod bores;
mod line;
mod offer;
mod place;
mod solid;

pub(crate) use bores::Bores;
pub use line::{HolePick, Layer, ScrewLine, ThreadedHole};
pub use offer::{Catalogue, Given, HeadSize, Hold, LENGTHS, Offer, ScrewKind, WasherSize, Wishes, arrange};
pub use place::{Piece, PlacedScrew, ScrewIn};
