//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "animation.rs"]
mod animation;
#[path = "assemble.rs"]
mod assemble;
#[path = "export.rs"]
mod export;
#[path = "fixtures.rs"]
mod fixtures;
#[path = "readers.rs"]
mod readers;
#[path = "robot.rs"]
mod robot;
#[path = "scene_parts.rs"]
mod scene_parts;
