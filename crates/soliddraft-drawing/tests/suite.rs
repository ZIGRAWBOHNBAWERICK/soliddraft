//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "assembly_drawing.rs"]
mod assembly_drawing;
#[path = "d3.rs"]
mod d3;
#[path = "drawing.rs"]
mod drawing;
#[path = "fixture.rs"]
mod fixture;
#[path = "journeys.rs"]
mod journeys;
#[path = "sheet_format.rs"]
mod sheet_format;
#[path = "user_files.rs"]
mod user_files;
