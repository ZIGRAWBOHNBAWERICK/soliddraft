//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

#[path = "agreed_cases.rs"]
mod agreed_cases;
#[path = "ai_settings.rs"]
mod ai_settings;
#[path = "answers_in_place.rs"]
mod answers_in_place;
#[path = "app_tools.rs"]
mod app_tools;
#[path = "appearance_panel.rs"]
mod appearance_panel;
#[path = "assembly_app.rs"]
mod assembly_app;
#[path = "assembly_checks_loop.rs"]
mod assembly_checks_loop;
#[path = "assembly_configurations_everywhere.rs"]
mod assembly_configurations_everywhere;
#[path = "assembly_cuts.rs"]
mod assembly_cuts;
#[path = "assembly_drawing_files.rs"]
mod assembly_drawing_files;
#[path = "assembly_reports.rs"]
mod assembly_reports;
#[path = "assembly_speed.rs"]
mod assembly_speed;
#[path = "assembly_view.rs"]
mod assembly_view;
#[path = "assistant_exit_test.rs"]
mod assistant_exit_test;
#[path = "behind_views.rs"]
mod behind_views;
#[path = "body_dimensions.rs"]
mod body_dimensions;
#[path = "cancel_refused.rs"]
mod cancel_refused;
#[path = "canonical_parts.rs"]
mod canonical_parts;
#[path = "catallax_exit.rs"]
mod catallax_exit;
#[path = "chrome_contrast.rs"]
mod chrome_contrast;
#[path = "code_mode.rs"]
mod code_mode;
#[path = "command_fuzz.rs"]
mod command_fuzz;
#[path = "command_line_test.rs"]
mod command_line_test;
#[path = "command_reachability.rs"]
mod command_reachability;
#[path = "command_workflows.rs"]
mod command_workflows;
#[path = "commands_test.rs"]
mod commands_test;
#[path = "configuration_grid.rs"]
mod configuration_grid;
#[path = "configurations_panel.rs"]
mod configurations_panel;
#[path = "context_menu.rs"]
mod context_menu;
#[path = "d1_clear_bench.rs"]
mod d1_clear_bench;
#[path = "dimensions_3d.rs"]
mod dimensions_3d;
#[path = "display_failure.rs"]
mod display_failure;
#[path = "display_quality.rs"]
mod display_quality;
#[path = "distance_pattern.rs"]
mod distance_pattern;
#[path = "documents_kept.rs"]
mod documents_kept;
#[path = "documents_start.rs"]
mod documents_start;
#[path = "drag_preview.rs"]
mod drag_preview;
#[path = "drag_preview_interface.rs"]
mod drag_preview_interface;
#[path = "drawing_cut_tools.rs"]
mod drawing_cut_tools;
#[path = "drawing_edits.rs"]
mod drawing_edits;
#[path = "drawing_exit.rs"]
mod drawing_exit;
#[path = "drawing_proof.rs"]
mod drawing_proof;
#[path = "drawing_review.rs"]
mod drawing_review;
#[path = "drawing_save_history.rs"]
mod drawing_save_history;
#[path = "drawing_sheet_history.rs"]
mod drawing_sheet_history;
#[path = "edit_cancel.rs"]
mod edit_cancel;
#[path = "edit_in_context.rs"]
mod edit_in_context;
#[path = "edit_suite_release.rs"]
mod edit_suite_release;
#[path = "exit_test.rs"]
mod exit_test;
#[path = "explode_pull.rs"]
mod explode_pull;
#[path = "export_allowance.rs"]
mod export_allowance;
#[path = "extrude_from_faces.rs"]
mod extrude_from_faces;
#[path = "feature_panel_sections.rs"]
mod feature_panel_sections;
#[path = "feature_sketch_order.rs"]
mod feature_sketch_order;
#[path = "feature_tree.rs"]
mod feature_tree;
#[path = "field_preview_acceptance.rs"]
mod field_preview_acceptance;
#[path = "fillet_acceptance.rs"]
mod fillet_acceptance;
#[path = "fillet_corner_names.rs"]
mod fillet_corner_names;
#[path = "fillet_face.rs"]
mod fillet_face;
#[path = "form_feature.rs"]
mod form_feature;
#[path = "frame_layout.rs"]
mod frame_layout;
#[path = "freeform.rs"]
mod freeform;
#[path = "generators.rs"]
mod generators;
#[path = "gpu_preview.rs"]
mod gpu_preview;
#[path = "gpu_viewport_acceptance.rs"]
mod gpu_viewport_acceptance;
#[path = "graded_fields_app.rs"]
mod graded_fields_app;
#[path = "hole_thread.rs"]
mod hole_thread;
#[path = "hole_wizard.rs"]
mod hole_wizard;
#[path = "icons_test.rs"]
mod icons_test;
#[path = "iges_import.rs"]
mod iges_import;
#[path = "import_dialog.rs"]
mod import_dialog;
#[path = "import_features.rs"]
mod import_features;
#[path = "import_fields.rs"]
mod import_fields;
#[path = "import_file_replacement.rs"]
mod import_file_replacement;
#[path = "import_release.rs"]
mod import_release;
#[path = "import_report.rs"]
mod import_report;
#[path = "interface_regressions.rs"]
mod interface_regressions;
#[path = "interference_panel.rs"]
mod interference_panel;
#[path = "journal_replay.rs"]
mod journal_replay;
#[path = "journeys.rs"]
mod journeys;
#[path = "journeys_files.rs"]
mod journeys_files;
#[path = "journeys_window.rs"]
mod journeys_window;
#[path = "kernel_handover.rs"]
mod kernel_handover;
#[path = "large_mesh.rs"]
mod large_mesh;
#[path = "lattice_app.rs"]
mod lattice_app;
#[path = "leaving.rs"]
mod leaving;
#[path = "live_link_simulator.rs"]
mod live_link_simulator;
#[path = "loft_app.rs"]
mod loft_app;
#[path = "look_test.rs"]
mod look_test;
#[path = "mate_by_picking.rs"]
mod mate_by_picking;
#[path = "mate_distance.rs"]
mod mate_distance;
#[path = "mate_drag_loop.rs"]
mod mate_drag_loop;
#[path = "mate_edit.rs"]
mod mate_edit;
#[path = "mate_panel.rs"]
mod mate_panel;
#[path = "measure_answers.rs"]
mod measure_answers;
#[path = "measure_guides.rs"]
mod measure_guides;
#[path = "measure_pairs.rs"]
mod measure_pairs;
#[path = "measure_panel.rs"]
mod measure_panel;
#[path = "mesh_booleans.rs"]
mod mesh_booleans;
#[path = "more_grades_app.rs"]
mod more_grades_app;
#[path = "motion_panel.rs"]
mod motion_panel;
#[path = "multibody.rs"]
mod multibody;
#[path = "multisolid_import.rs"]
mod multisolid_import;
#[path = "must_hold.rs"]
mod must_hold;
#[path = "named_scenes.rs"]
mod named_scenes;
#[path = "navigation_app.rs"]
mod navigation_app;
#[path = "navigation_preferences.rs"]
mod navigation_preferences;
#[path = "navigation_presets.rs"]
mod navigation_presets;
#[path = "navigation_routing.rs"]
mod navigation_routing;
#[path = "navigation_settings.rs"]
mod navigation_settings;
#[path = "navigation_view_keys.rs"]
mod navigation_view_keys;
#[path = "number_box.rs"]
mod number_box;
#[path = "number_fields.rs"]
mod number_fields;
#[path = "numerical_bodies.rs"]
mod numerical_bodies;
#[path = "numerical_fillet.rs"]
mod numerical_fillet;
#[path = "offset_paths.rs"]
mod offset_paths;
#[path = "origin_axes_test.rs"]
mod origin_axes_test;
#[path = "p5_blend_reference.rs"]
mod p5_blend_reference;
#[path = "p6_analysis_exchange.rs"]
mod p6_analysis_exchange;
#[path = "p6_app_acceptance.rs"]
mod p6_app_acceptance;
#[path = "palette_test.rs"]
mod palette_test;
#[path = "panels_test.rs"]
mod panels_test;
#[path = "part_drag.rs"]
mod part_drag;
#[path = "part_ops.rs"]
mod part_ops;
#[path = "plain_messages.rs"]
mod plain_messages;
#[path = "plastic.rs"]
mod plastic;
#[path = "pmi_3d_pdf.rs"]
mod pmi_3d_pdf;
#[path = "pmi_assistant.rs"]
mod pmi_assistant;
#[path = "pmi_bracket.rs"]
mod pmi_bracket;
#[path = "pmi_drawing.rs"]
mod pmi_drawing;
#[path = "pmi_face_status.rs"]
mod pmi_face_status;
#[path = "pmi_inspection.rs"]
mod pmi_inspection;
#[path = "pmi_interview.rs"]
mod pmi_interview;
#[path = "pmi_qif.rs"]
mod pmi_qif;
#[path = "pmi_stack.rs"]
mod pmi_stack;
#[path = "pmi_step_kinds.rs"]
mod pmi_step_kinds;
#[path = "pmi_step_update.rs"]
mod pmi_step_update;
#[path = "print_check.rs"]
mod print_check;
#[path = "proof_export.rs"]
mod proof_export;
#[path = "recovery_test.rs"]
mod recovery_test;
#[path = "references_test.rs"]
mod references_test;
#[path = "release_geometry.rs"]
mod release_geometry;
#[path = "renders.rs"]
mod renders;
#[path = "review_revisions.rs"]
mod review_revisions;
#[path = "revolve_collar.rs"]
mod revolve_collar;
#[path = "ring_fillet.rs"]
mod ring_fillet;
#[path = "ring_menu.rs"]
mod ring_menu;
#[path = "saved_names.rs"]
mod saved_names;
#[path = "scan_workspace.rs"]
mod scan_workspace;
#[path = "scene_grid_floor.rs"]
mod scene_grid_floor;
#[path = "scene_import_app.rs"]
mod scene_import_app;
#[path = "scene_joint_types.rs"]
mod scene_joint_types;
#[path = "scene_solids.rs"]
mod scene_solids;
#[path = "screws.rs"]
mod screws;
#[path = "script_sync.rs"]
mod script_sync;
#[path = "section_scale.rs"]
mod section_scale;
#[path = "section_view.rs"]
mod section_view;
#[path = "settings_storage.rs"]
mod settings_storage;
#[path = "several_documents.rs"]
mod several_documents;
#[path = "sheet_drawing.rs"]
mod sheet_drawing;
#[path = "sheet_ink.rs"]
mod sheet_ink;
#[path = "sheet_metal.rs"]
mod sheet_metal;
#[path = "sheet_metal_app.rs"]
mod sheet_metal_app;
#[path = "shell_commands.rs"]
mod shell_commands;
#[path = "shell_tool.rs"]
mod shell_tool;
#[path = "shortcut_menu.rs"]
mod shortcut_menu;
#[path = "sketch_box_select.rs"]
mod sketch_box_select;
#[path = "sketch_circular.rs"]
mod sketch_circular;
#[path = "sketch_circular_tools.rs"]
mod sketch_circular_tools;
#[path = "sketch_construction.rs"]
mod sketch_construction;
#[path = "sketch_corner.rs"]
mod sketch_corner;
#[path = "sketch_diagnostics.rs"]
mod sketch_diagnostics;
#[path = "sketch_dimension_delete.rs"]
mod sketch_dimension_delete;
#[path = "sketch_display_grid.rs"]
mod sketch_display_grid;
#[path = "sketch_driven.rs"]
mod sketch_driven;
#[path = "sketch_ellipse.rs"]
mod sketch_ellipse;
#[path = "sketch_finishing.rs"]
mod sketch_finishing;
#[path = "sketch_line_chains.rs"]
mod sketch_line_chains;
#[path = "sketch_link_values.rs"]
mod sketch_link_values;
#[path = "sketch_mirror.rs"]
mod sketch_mirror;
#[path = "sketch_offsets.rs"]
mod sketch_offsets;
#[path = "sketch_pair_menu.rs"]
mod sketch_pair_menu;
#[path = "sketch_part_snaps.rs"]
mod sketch_part_snaps;
#[path = "sketch_pattern_tools.rs"]
mod sketch_pattern_tools;
#[path = "sketch_patterns.rs"]
mod sketch_patterns;
#[path = "sketch_polygon.rs"]
mod sketch_polygon;
#[path = "sketch_rectangles.rs"]
mod sketch_rectangles;
#[path = "sketch_relation_help.rs"]
mod sketch_relation_help;
#[path = "sketch_relation_inspection.rs"]
mod sketch_relation_inspection;
#[path = "sketch_relation_sets.rs"]
mod sketch_relation_sets;
#[path = "sketch_relations.rs"]
mod sketch_relations;
#[path = "sketch_slots.rs"]
mod sketch_slots;
#[path = "sketch_snaps.rs"]
mod sketch_snaps;
#[path = "sketch_spline.rs"]
mod sketch_spline;
#[path = "sketch_spline_tools.rs"]
mod sketch_spline_tools;
#[path = "sketch_text.rs"]
mod sketch_text;
#[path = "sketch_transform_tools.rs"]
mod sketch_transform_tools;
#[path = "sketch_trim.rs"]
mod sketch_trim;
#[path = "sketch_trim_bounds.rs"]
mod sketch_trim_bounds;
#[path = "spline_display.rs"]
mod spline_display;
#[path = "spline_display_ui.rs"]
mod spline_display_ui;
#[path = "split_edge_names.rs"]
mod split_edge_names;
#[path = "stated_tolerance.rs"]
mod stated_tolerance;
#[path = "step_assembly.rs"]
mod step_assembly;
#[path = "step_import_rollout.rs"]
mod step_import_rollout;
#[path = "step_opens_first.rs"]
mod step_opens_first;
#[path = "subassembly_form.rs"]
mod subassembly_form;
#[path = "subassembly_panel.rs"]
mod subassembly_panel;
#[path = "surface_import.rs"]
mod surface_import;
#[path = "sweep_app.rs"]
mod sweep_app;
#[path = "sweeps_shapes.rs"]
mod sweeps_shapes;
#[path = "theme_test.rs"]
mod theme_test;
#[path = "tolerant_exports.rs"]
mod tolerant_exports;
#[path = "tolerant_step_import.rs"]
mod tolerant_step_import;
#[path = "tolerant_steps.rs"]
mod tolerant_steps;
#[path = "tool_keys.rs"]
mod tool_keys;
#[path = "tool_palette.rs"]
mod tool_palette;
#[path = "tracked_proof.rs"]
mod tracked_proof;
#[path = "unsaved_work.rs"]
mod unsaved_work;
#[path = "user_folders.rs"]
mod user_folders;
#[path = "ux_feature_forms.rs"]
mod ux_feature_forms;
#[path = "ux_feature_panel.rs"]
mod ux_feature_panel;
#[path = "ux_fillet_preview.rs"]
mod ux_fillet_preview;
#[path = "ux_import_features.rs"]
mod ux_import_features;
#[path = "ux_in_place_dimensions.rs"]
mod ux_in_place_dimensions;
#[path = "ux_numerical_body.rs"]
mod ux_numerical_body;
#[path = "ux_options_bar.rs"]
mod ux_options_bar;
#[path = "ux_owner_fillet.rs"]
mod ux_owner_fillet;
#[path = "ux_pmi_panel.rs"]
mod ux_pmi_panel;
#[path = "ux_pmi_stack.rs"]
mod ux_pmi_stack;
#[path = "ux_pmi_views.rs"]
mod ux_pmi_views;
#[path = "ux_settings.rs"]
mod ux_settings;
#[path = "ux_sketch_copy.rs"]
mod ux_sketch_copy;
#[path = "ux_sketch_links.rs"]
mod ux_sketch_links;
#[path = "ux_sketch_modify.rs"]
mod ux_sketch_modify;
#[path = "ux_sketch_transforms.rs"]
mod ux_sketch_transforms;
#[path = "ux_tree_visibility.rs"]
mod ux_tree_visibility;
#[path = "ux_values_tab.rs"]
mod ux_values_tab;
#[path = "view_names.rs"]
mod view_names;
#[path = "viewport_grid.rs"]
mod viewport_grid;
#[path = "viewport_origin.rs"]
mod viewport_origin;
#[path = "viewport_planes.rs"]
mod viewport_planes;
#[path = "viewport_settings.rs"]
mod viewport_settings;
#[path = "viewport_silhouette.rs"]
mod viewport_silhouette;
#[path = "wall_thickness.rs"]
mod wall_thickness;
#[path = "works_regressions.rs"]
mod works_regressions;
