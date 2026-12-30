//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "journal.rs"]
mod journal;
#[path = "resolve.rs"]
mod resolve;
#[path = "user_folders.rs"]
mod user_folders;
