# Testing

Tests protect what must never break. This page lists those things, the parts and steps that prove each one, and where the expected value comes from. It also says which tests run when, and how a test is added or removed.

One person or agent owns this list, the test designer. Everyone else proposes tests.

## What runs when

| Run | When | What | Where |
|---|---|---|---|
| Merge test | Every pull request, every push to `main` | Format, lint, a type check of the app as shipped, every quick test, the `journeys` and the tests in `ci/merge-tests.json` whatever they take, the main journeys in a real browser | `.github/workflows/merge.yml` |
| Branch check | By hand | Format, lint and a build of the app, for a branch with no pull request | `.github/workflows/branch-check.yml` |
| Full test | Every night on `main`, every push to a `release/` branch, or by hand | Every test, scenario, browser check, outside reader, package and platform | `.github/workflows/hosted.yml` |
| Edit speed | Every night on `main`, and by hand on a branch | Five ordinary edits on two builds, turn about on one machine | `.github/workflows/edit-speed.yml` |
| Planted faults | Every Sunday, and by hand | The merge test once for each fault in `ci/faults.json`; the browser journeys for those marked `browser` | `.github/workflows/faults.yml` |

The merge test has one goal: an answer within 20 minutes of a push. A release needs a green full test on its own commit.

A test is quick when `ci/test-durations.json` has it at two seconds or less, or does not have it yet. The few that cannot run in the merge test are in the list's `left_out`, each with its reason. They run at night. When new slow tests make the merge test longer, record the times of a full test again; [the CI page](ci.md) says how.

**Why all the quick tests, and not only a chosen few.** We tried a chosen few first. They saw every fault we had thought of ourselves, and 1 of 20 that someone else wrote without seeing the list. No one can pick the tests for the mistakes they do not think of.

When the nightly run fails, the summary of the `Nightly report` run that follows names the failed tests and the merges since the last night without them. Fixing main comes before new work.

## What must never break

Each line is an item in `ci/merge-tests.json`, with the tests that guard it. Those tests may never go missing: lint fails when one is renamed or removed. An expected value comes from a formula, a published standard, another program or a public part. A number our own code once printed is not an expected value.

Only the present version counts. The app has no users yet, so no test opens a file, reads a setting or expects an answer from an earlier version. A part saved and reopened by the version under test must be right.

<!-- merge-tests -->
| What must never break | How it is proved | Expected value from | Tests |
| --- | --- | --- | --- |
| Every ordinary feature has the shape and place its choices say | Blocks with each kind of hole, rounds, bevels, a hollow, slopes, turned and swept bodies, rows, grids and mirror images with copies left out, bodies joined, cut and split, each way they can go | A formula per part, in the test | `must_hold::holes_take_what_their_sizes_say`<br>`must_hold::edges_walls_and_slopes_take_what_their_sizes_say`<br>`must_hold::turned_copied_and_cut_shapes_have_their_volume`<br>`hole_wizard::iso_m6_four_hole_counterbore_edit_positions_switch_to_ansi_inch_save_reopen_and_later_feature`<br>`journeys::bodies_go_the_way_that_was_chosen`<br>`journeys::copies_stand_where_they_were_asked_for`<br>`journeys::turned_and_drawn_out_bodies_have_their_size`<br>`journeys::a_twist_turns_the_way_its_sign_says` |
| A part or an assembly is the same in every file it is written to | A block with a round, a bore and a blind hole goes out as its own file, STEP, STL and 3MF and is read back; a real STEP part with loose edges is meshed closed; an assembly in an assembly is packed and exported with a part left out | The formula; the triangles summed by the test itself | `must_hold::a_part_is_the_same_when_opened_again_and_as_a_mesh`<br>`must_hold::a_part_is_the_same_when_read_from_its_step_file`<br>`tolerant_step_import::a_tolerant_part_is_measured_read_and_written_as_a_mesh`<br>`import_features::shell_hollows_an_imported_block_through_its_top`<br>`step_assembly::a_step_assembly_keeps_its_structure_through_open_save_and_export`<br>`journeys::a_nested_assembly_is_packed_and_exported_as_it_stands` |
| What was put on a part is still there when it is opened again | Materials, colours, tolerances and callouts, saved and reopened | What the test put in | `multibody::body_materials_and_appearances_survive_rebuild_and_reopen`<br>`pmi::a_saved_part_reopens_with_its_items`<br>`pmi_drawing::hole_requirements_round_trip_through_panel_tools_and_drawing` |
| Sizes, weights and distances are right | Areas and volumes of plain bodies, the gap and centres of two shafts, the weight of a steel part, inches | Formulas and published densities | `acceptance::supported_queries_keep_the_existing_contract`<br>`pair_readings::shafts_a_rounding_step_off_parallel_keep_their_centre_distance`<br>`material::a_part_gets_a_material_a_colour_and_a_mass`<br>`must_hold::inches_and_feet_are_what_the_standard_says` |
| A change goes where it should and undo takes it back | Sizes changed, undone and redone; a face named before an edit is the same face after it; formulas drive a depth | The volumes before and after | `document::sketch_dimensions_drive_the_part`<br>`document::undo_and_redo_walk_the_command_stack`<br>`features::patterns_and_mirrors_build_edit_and_keep_later_references`<br>`saved_names::a_reference_to_a_copied_face_stays_there_when_faces_come_and_go`<br>`journeys::formulas_follow_ordinary_arithmetic` |
| What cannot be built is refused in plain words and changes nothing | A round too large for its wall; a sketch extruded from a face it does not fit | The part before | `fillet_acceptance::owner_pocket_rim_at_r5_names_the_face_it_reaches_and_the_radius_that_fits`<br>`import_fields::the_named_face_extrusion_keeps_catallax_field_refusal` |
| Parts of an assembly stay where the mates put them | A lid held 5 mm over a base and another sunk 2 mm into it; a crank press; sub-assemblies and configurations; the first save beside its parts | Positions and overlap worked out by hand | `must_hold::parts_keep_their_distance_and_a_clash_is_told_with_its_volume`<br>`must_hold::a_mate_does_not_turn_a_part_over`<br>`timeline::a_crank_press_turns_with_its_wheel_and_changes_nothing`<br>`component_configurations::a_configuration_left_long_ago_is_worked_out_from_the_parts`<br>`cuts::what_another_assembly_shows_changes_only_when_the_user_says_so`<br>`interference::a_rotated_part_is_checked_where_it_is_placed`<br>`assembly_app::an_assembly_is_made_from_two_parts_saved_and_reopened`<br>`subassembly_form::a_part_edit_reaches_the_root_through_its_sub_assembly`<br>`robot::a_step_file_written_while_a_pose_shows_has_the_assembled_places` |
| The bill of materials counts and weighs every part | A rig with a sub-assembly used twice, a hidden and a suppressed part | Counts, masses and inertia worked out by hand | `assembly_reports::a_rig_with_a_subassembly_used_twice_reports_hand_checked_mass_and_bill` |
| A drawing shows the part as it is now | A bored block from the front; views with dimensions at two scales; hole callouts; a hole through three plates; a part changed after its drawing | Lines and lengths of the block | `must_hold::a_drawing_shows_what_is_in_front_and_hides_what_is_behind`<br>`must_hold::a_drawing_of_a_changed_part_says_it_is_old`<br>`drawing::a_drawing_places_aligned_views_and_dimensions_each_once`<br>`drawing::views_move_along_their_alignment_and_rescale_with_their_parent`<br>`hole_thread::a_hole_callout_names_the_head_of_the_hole_it_is_put_on`<br>`assembly_cuts::a_hole_series_through_three_plates_shows_in_each_configuration_and_its_drawing` |
| Every command is found, the view turns, and what is seen is what is picked and typed | Every command found and run by its name, a key that redoes; drags of three presets that turn, move and zoom; clicks on faces of drawn parts, a pick on a round bar, two numbers typed in one box | The face under the pointer and the number typed | `must_hold::a_pick_on_a_round_face_lands_on_the_near_side`<br>`hole_thread::the_first_hole_goes_where_the_click_that_picked_the_face_ended`<br>`fillet_face::fillet_a_picked_face_rounds_all_its_edges`<br>`dimensions_3d::a_counterbore_takes_both_typed_values_in_one_step`<br>`sweep_app::line_arc_chain_edits_undoes_reopens_selects_and_exports`<br>`command_reachability::every_app_command_is_reachable_without_legacy_menu_bar`<br>`commands_test::ctrl_shift_z_redoes`<br>`navigation_app::fusion_solidworks_onshape_end_to_end` |
| No work is lost | Quitting and closing with unsaved work, an app killed in the middle of an edit, copies kept beside a save; the recent files; Cancel in Preferences | The question asked, the copy offered | `unsaved_work::quitting_asks_about_a_part_waiting_in_its_tab`<br>`unsaved_work::quitting_asks_about_a_drawing_that_was_not_saved`<br>`unsaved_work::no_drawing_takes_the_place_of_one_with_unsaved_changes`<br>`recovery_test::copies_follow_saves_and_only_newer_ones_are_offered`<br>`documents_start::an_app_killed_mid_edit_offers_its_work_at_the_next_start`<br>`journeys::a_file_opened_again_is_first_in_the_recent_files_and_there_once`<br>`journeys::cancel_in_preferences_takes_every_change_back`<br>`leaving::no_command_closes_a_form_that_holds_work_without_asking` |
| The assistant changes a part only when asked, and every tool works | The three agreed exchanges with a stand-in model, a script, every tool once, and what each tool refuses | The agreed exchanges | `assistant_exit_test::the_three_board_exchanges_with_the_mock_provider`<br>`code_mode::c1_a_bolted_flange_builds_from_a_loop_as_one_undo_step`<br>`app_tools::every_tool_runs_without_a_window_and_undoes_as_its_row_says`<br>`journeys::tools_refuse_what_they_do_not_have` |
| Sheet metal unfolds and special parts keep their sizes | A sensor mount and its flat pattern, a print check, freeform shapes from their cages, steps on a part known within a tolerance | Bend allowance by formula | `sheet_metal::s4_sensor_mount`<br>`print_check::mesh_exports_show_the_native_certificate_before_writing`<br>`form_feature::the_planned_cages_build_to_their_volumes_and_reopen`<br>`tolerant_steps::every_step_goes_on_from_a_tolerant_part_and_from_each_other` |
<!-- /merge-tests -->

## Planted faults

A test that cannot fail proves nothing. `ci/faults.json` holds small faults of the kinds that reached `main` or a review: a hole that goes through, a face left out of the picture, a number typed into the wrong field. `ci/plant-faults.py` puts them all in the code at once, each asleep until `SOLIDDRAFT_FAULT` names it, so one build serves every fault. `ci/run-faults.py` runs the tests under each and says which ones saw it.

```sh
python3 ci/plant-faults.py           # is every fault still in its place?
python3 ci/plant-faults.py --write   # plant them, in a checkout to throw away
SOLIDDRAFT_FAULT=hole-tip-lost cargo nextest run -p soliddraft-model
```

Lint fails when a fault has lost its place, because the code around it changed. Move it to where the same mistake could be made now.

Our own faults only show what we thought of. Now and then, let someone who has seen neither the tests nor the list write some twenty new ones, and count how many the merge test sees. That share is the honest measure of the tests: 54 of 66 and then 18 of 24 when this began, about three in four. The night's full test stands behind the rest. Add those faults to the list, and for each one missed, a test of its whole kind.

**A fault that reached `main` adds its kind here first.** Plant it, see that no merge test notices, then add the test that does.

## Adding a test

1. Name the item it protects. If it protects none, either the item is missing here or the test is not needed.
2. Take the expected value from outside the code, and say where from in the test. For most parts that is a formula on paper.
3. Go through the choices, not only the usual one: each direction, reversed, flipped, the first and the last, one skipped, one left out. Most faults that nobody saw were there. The `journeys` files are tables of such choices; add a line to one before you write a new test.
4. Use parts that are not symmetrical and stand away from the origin, so a wrong sign shows.
5. Plant the fault and watch the test fail.
6. Keep it under two seconds, or it runs only at night.

A test must not pin:

- how much work the engine did, or how long it took. The edit speed check compares two builds on one machine instead;
- digits, hashes or bytes that may change while the answer stays right. Compare within a tolerance you can justify;
- where a button sits. Find a command by its name through `tests/support/ribbon.rs`;
- a refusal that is only there because the engine cannot do it yet. Test that the part is left as it was and that the message says what to do.

## Removing a test

A test goes when it repeats another, only holds an old number, or cannot fail. First plant the fault it was there for and see which remaining test catches it. Name both in the commit message. The only guard of something a user can see never goes.

## The user's folders

One function finds the folders of the person running SolidDraft: `user_folder` in `crates/soliddraft-document/src/user_folders.rs`. Settings, the recent list, recovery copies, the material library, the agents' key and the video encoder all go through it. Only the app and the CLI ask for the real folders, when they start.

A test never gets them. Each thread has a temporary folder of its own, so tests that share a process share nothing, and `set_config_dir` and `settings::store::use_store` hold on the calling thread only. The programs `cargo test` builds have the `test-folders` feature and stay out too. A test that names the real folder, or saves into it, fails with the path.

A script that drives a built program sets `SOLIDDRAFT_CONFIG_DIR` to a folder of its own. So does anyone who benchmarks or screenshots the app with settings; without it `--bench` and `--screenshot` use a temporary folder.

## One program per crate

A crate's integration tests build as one program, `tests/suite.rs`, which has a line for every file. As a program each, the application's files took most of the build time in linking the same code again and again. To run one file:

```sh
cargo test -p soliddraft-app --test suite --all-features sweep_app::
```

A file that `suite.rs` does not name would never run, so lint checks that every file is there.
