//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "acceptance.rs"]
mod acceptance;
#[path = "body_relation.rs"]
mod body_relation;
#[path = "distance.rs"]
mod distance;
#[path = "feature_pattern.rs"]
mod feature_pattern;
#[path = "features.rs"]
mod features;
#[path = "fillet_contacts.rs"]
mod fillet_contacts;
#[path = "freeform_steps.rs"]
mod freeform_steps;
#[path = "graded_fields.rs"]
mod graded_fields;
#[path = "import.rs"]
mod import;
#[path = "loft.rs"]
mod loft;
#[path = "material_queries.rs"]
mod material_queries;
#[path = "numerical_bodies.rs"]
mod numerical_bodies;
#[path = "pair_readings.rs"]
mod pair_readings;
#[path = "sheet_tools.rs"]
mod sheet_tools;
#[path = "shell.rs"]
mod shell;
#[path = "sweep.rs"]
mod sweep;
#[path = "zz_probe.rs"]
mod zz_probe;
