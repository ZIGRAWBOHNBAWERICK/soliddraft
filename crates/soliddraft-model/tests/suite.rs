//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

// pmi_status_input compiles a source file of the crate, which reads these from its root.
use soliddraft_model::{Document, FaceRef};

#[path = "angled_face_cut.rs"]
mod angled_face_cut;
#[path = "blocked.rs"]
mod blocked;
#[path = "configurations.rs"]
mod configurations;
#[path = "deferred.rs"]
mod deferred;
#[path = "document.rs"]
mod document;
#[path = "exit_test.rs"]
mod exit_test;
#[path = "extrude_options.rs"]
mod extrude_options;
#[path = "features.rs"]
mod features;
#[path = "fillet_reaches.rs"]
mod fillet_reaches;
#[path = "format_chain.rs"]
mod format_chain;
#[path = "graded_fields.rs"]
mod graded_fields;
#[path = "hole_thread.rs"]
mod hole_thread;
#[path = "hole_wizard.rs"]
mod hole_wizard;
#[path = "import.rs"]
mod import;
#[path = "in_context.rs"]
mod in_context;
#[path = "journeys.rs"]
mod journeys;
#[path = "lattice.rs"]
mod lattice;
#[path = "materials.rs"]
mod materials;
#[path = "measure_pairs.rs"]
mod measure_pairs;
#[path = "multibody.rs"]
mod multibody;
#[path = "opposite.rs"]
mod opposite;
#[path = "plastic.rs"]
mod plastic;
#[path = "pmi.rs"]
mod pmi;
#[path = "pmi_face_tolerance.rs"]
mod pmi_face_tolerance;
#[path = "pmi_status_input.rs"]
mod pmi_status_input;
#[path = "references.rs"]
mod references;
#[path = "settings.rs"]
mod settings;
#[path = "shaft_thread.rs"]
mod shaft_thread;
#[path = "shell_openings.rs"]
mod shell_openings;
#[path = "sketch_attachments.rs"]
mod sketch_attachments;
#[path = "sketch_circular.rs"]
mod sketch_circular;
#[path = "sketch_corner.rs"]
mod sketch_corner;
#[path = "sketch_ellipse.rs"]
mod sketch_ellipse;
#[path = "sketch_links.rs"]
mod sketch_links;
#[path = "sketch_nesting.rs"]
mod sketch_nesting;
#[path = "sketch_pattern.rs"]
mod sketch_pattern;
#[path = "sketch_reference.rs"]
mod sketch_reference;
#[path = "sketch_spline.rs"]
mod sketch_spline;
#[path = "sketch_text.rs"]
mod sketch_text;
#[path = "sketch_transforms.rs"]
mod sketch_transforms;
#[path = "sketch_trim_bounds.rs"]
mod sketch_trim_bounds;
#[path = "sketch_values.rs"]
mod sketch_values;
#[path = "tracked.rs"]
mod tracked;
#[path = "values.rs"]
mod values;
#[path = "values_table.rs"]
mod values_table;
