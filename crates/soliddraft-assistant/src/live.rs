//! Whether this process may use a person's keys and reach their services.
//!
//! It may not until a program says so: the desktop app, the web app, the server and
//! `soliddraft key` call [`allow`] when they start. A test, an example or anything else built on
//! these crates never does, so it sees no key from the environment or the keychain, writes none
//! there, and sends nothing past this computer. A test meant for a real model asks for
//! [`TESTS_VAR`].

use std::sync::atomic::{AtomicBool, Ordering};

/// Set to `1`, lets the tests that can use a real model find a key and spend its credit.
pub const TESTS_VAR: &str = "SOLIDDRAFT_REAL_MODEL_TEST";

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets this process use the person's keys and services. Only a program's own start calls it.
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

/// Whether this process may.
pub fn allowed() -> bool {
    ALLOWED.load(Ordering::Relaxed) || crate::environment::var(TESTS_VAR).is_some_and(|v| v == "1")
}

/// Refuses an address this process may not reach.
pub(crate) fn check(url: &str) -> Result<(), String> {
    if allowed() || crate::service::is_local(url) {
        return Ok(());
    }
    Err("this process may not reach a service".into())
}
