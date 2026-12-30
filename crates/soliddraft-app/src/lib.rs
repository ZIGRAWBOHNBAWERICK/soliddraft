//! SolidDraft: a parametric CAD application in Rust. Phase 3: the assistant.
//!
//! The crate is a library so the integration tests can drive the real app
//! through `egui_kittest`; `main.rs` is the thin binary.

// The interface modules are public only so the integration tests can reach them.
#![allow(missing_docs)]

pub mod ai;
mod answers;
pub mod app;
pub mod app_tools;
pub mod assembly;
pub mod assembly_cuts;
pub mod assembly_files;
pub mod assembly_report;
pub mod behind;
pub mod bottom_popovers;
mod brief;
pub mod chat;
pub mod command_line;
pub mod part_ops;
#[macro_use]
pub mod command_tools;
pub mod commands;
pub mod config_tabs;
pub mod configurations;
pub mod context_menu;
pub mod create_menu;
pub mod dimension_edit;
pub mod display_quality;
pub(crate) mod display_states;
pub mod document;
#[cfg(target_arch = "wasm32")]
pub mod documents_browser;
pub mod drag;
pub mod drawing;
pub mod feature_forms;
pub mod feature_panel;
pub mod file;
mod file_notice;
pub mod fillet_collect;
mod fit;
pub mod form;
pub mod form_bar;
mod form_keys;
pub mod form_lines;
pub mod formula_help;
pub mod generators;
pub mod geometry_message;
pub mod graphics;
mod grid;
mod handle;
pub mod history_panel;
pub mod hole_form;
pub mod icons;
pub mod import;
pub mod in_context;
pub mod interference;
pub mod journal;
#[cfg(target_arch = "wasm32")]
pub mod journal_browser;
pub mod kernel_worker;
pub mod leaving;
pub mod left_bar;
pub mod locations;
mod loft_panel;
mod look;
pub(crate) mod material_dialog;
pub mod mates;
pub mod measure;
mod menu;
mod multibody;
pub mod navigation;
pub mod number_field;
pub mod opened_files;
pub mod options_bar;
pub mod palette;
pub mod panels;
pub(crate) mod picks;
pub(crate) mod picks_table;
pub mod plastic;
pub mod platform;
pub mod pmi;
mod precision;
pub mod preferences;
pub mod print_check;
pub mod properties;
pub mod recent;
pub mod recovery;
pub mod renders;
pub mod review;
mod ring_menu;
pub mod scan;
pub mod scene_import;
pub mod screws;
pub mod script;
pub mod section;
pub mod settings;
pub mod shaft_thread;
pub mod sheet_metal;
mod shortcut_menu;
pub mod sketch_diagnostics;
pub(crate) mod sketch_links;
pub mod sketch_tools;
pub mod sketch_values;
pub mod sketcher;
pub mod start_page;
pub mod startup;
pub mod state;
mod step_assembly;
pub mod subassembly;
pub mod sweep_panel;
pub mod tabs;
pub mod theme;
pub mod timeline;
pub mod to_solid;
pub mod tool_palette;
pub mod top_bar;
pub mod tree;
pub mod tree_visibility;
pub mod values_tab;
pub mod viewport;
#[cfg(target_arch = "wasm32")]
pub mod web;
mod windows;
mod zip;

/// The sketch model, solver and profiles: the plumbing crate the sketcher draws on.
pub use soliddraft_sketch as sketch;
