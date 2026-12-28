//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "broken_relations.rs"]
mod broken_relations;
#[path = "circular.rs"]
mod circular;
#[path = "diagnostics.rs"]
mod diagnostics;
#[path = "ellipse.rs"]
mod ellipse;
#[path = "finishing.rs"]
mod finishing;
#[path = "inference.rs"]
mod inference;
#[path = "journeys.rs"]
mod journeys;
#[path = "mirror_relations.rs"]
mod mirror_relations;
#[path = "offset_relations.rs"]
mod offset_relations;
#[path = "patterns.rs"]
mod patterns;
#[path = "polygon.rs"]
mod polygon;
#[path = "profile_nesting.rs"]
mod profile_nesting;
#[path = "reference_dimensions.rs"]
mod reference_dimensions;
#[path = "relations.rs"]
mod relations;
#[path = "sketch_text.rs"]
mod sketch_text;
#[path = "transforms.rs"]
mod transforms;
