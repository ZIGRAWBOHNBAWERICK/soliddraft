//! How many ids and origins have been compared, for tests that check that a step on a large body
//! does not go through its faces once for each face. Whatever searches a list of faces, edges or
//! vertices compares one of these at every item, so the count grows with the square of a body's
//! size exactly when some step does.
//!
//! Enabled by the `comparisons` feature, for tests alone.

use std::sync::atomic::{AtomicU64, Ordering};

static MADE: AtomicU64 = AtomicU64::new(0);

/// The comparisons made so far, on every thread.
pub fn made() -> u64 {
    MADE.load(Ordering::Relaxed)
}

/// `equal`, written down.
pub(crate) fn note(equal: bool) -> bool {
    MADE.fetch_add(1, Ordering::Relaxed);
    equal
}
