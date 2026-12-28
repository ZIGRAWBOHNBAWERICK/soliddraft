//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "assembly.rs"]
mod assembly;
#[path = "component_configurations.rs"]
mod component_configurations;
#[path = "configurations.rs"]
mod configurations;
#[path = "cuts.rs"]
mod cuts;
#[path = "display_data.rs"]
mod display_data;
#[path = "drag_release.rs"]
mod drag_release;
#[path = "drag_speed.rs"]
mod drag_speed;
#[path = "drag_trees.rs"]
mod drag_trees;
#[path = "hole_alignment.rs"]
mod hole_alignment;
#[path = "interference.rs"]
mod interference;
#[path = "journeys.rs"]
mod journeys;
#[path = "mates.rs"]
mod mates;
#[path = "mates_axes.rs"]
mod mates_axes;
#[path = "mates_motion.rs"]
mod mates_motion;
#[path = "mates_path_cam.rs"]
mod mates_path_cam;
#[path = "mates_relations.rs"]
mod mates_relations;
#[path = "mates_rest.rs"]
mod mates_rest;
#[path = "motion_clashes.rs"]
mod motion_clashes;
#[path = "pack.rs"]
mod pack;
#[path = "part_ops.rs"]
mod part_ops;
#[path = "quality.rs"]
mod quality;
#[path = "same_thread.rs"]
mod same_thread;
#[path = "scene.rs"]
mod scene;
#[path = "several_bodies.rs"]
mod several_bodies;
#[path = "subassembly_form.rs"]
mod subassembly_form;
#[path = "timeline.rs"]
mod timeline;
#[path = "touching.rs"]
mod touching;
