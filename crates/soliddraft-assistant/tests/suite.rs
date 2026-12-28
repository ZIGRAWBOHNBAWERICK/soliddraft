//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "live.rs"]
mod live;
#[path = "protocol_fuzz.rs"]
mod protocol_fuzz;
#[path = "services.rs"]
mod services;
