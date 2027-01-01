//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "asm_exit_test.rs"]
mod asm_exit_test;
#[path = "asm_quality.rs"]
mod asm_quality;
#[path = "bent_section_exit_test.rs"]
mod bent_section_exit_test;
#[path = "break_view_exit_test.rs"]
mod break_view_exit_test;
#[path = "commands.rs"]
mod commands;
#[path = "d3_exit_test.rs"]
mod d3_exit_test;
#[path = "damaged_files.rs"]
mod damaged_files;
#[path = "doc_exit_test.rs"]
mod doc_exit_test;
#[path = "draw_exit_test.rs"]
mod draw_exit_test;
#[path = "entry_points.rs"]
mod entry_points;
#[path = "exit_test.rs"]
mod exit_test;
#[path = "export.rs"]
mod export;
#[path = "fuzz_arguments.rs"]
mod fuzz_arguments;
#[path = "kernel_abort.rs"]
mod kernel_abort;
#[path = "material.rs"]
mod material;
#[path = "mcp_stdio.rs"]
mod mcp_stdio;
#[path = "part.rs"]
mod part;
#[path = "quality.rs"]
mod quality;
#[path = "recipe_fuzz.rs"]
mod recipe_fuzz;
#[path = "robot_values.rs"]
mod robot_values;
#[path = "run.rs"]
mod run;
#[path = "sheet_format_exit_test.rs"]
mod sheet_format_exit_test;
#[path = "user_folders.rs"]
mod user_folders;
#[path = "view_exit_test.rs"]
mod view_exit_test;
