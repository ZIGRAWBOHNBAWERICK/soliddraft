# Phase 7 record: assemblies, scene parts and robotics (7.1 to 7.13)

The done-when lines are from the [roadmap](../../ROADMAP.md#phase-7-assemblies-scene-parts-and-robotics). The code is on main as of `78417906`, with the Catallax pin in [needs-catallax.md](../needs-catallax.md). The inertia and unit test of 7.11 and the outside readers come with this record. This page covers steps 7.1 to 7.13. Phase 7 stays open: steps 7.14 to 7.20, on STEP files, are recorded [with the score](step-score.md).

Test paths are under `crates/`. `cargo test -p <crate> --test suite <file>::` runs one file.

## Steps

| Step | Done when | Proved by | Limits |
| --- | --- | --- | --- |
| 7.1 STEP assemblies | The assembly round trip preserves structure. | `soliddraft-app/tests/journeys_files.rs`, `a_nested_assembly_comes_back_from_step_with_each_part_named_and_in_place` | A mirrored or scaled copy is left out and named. Assembly PMI is not read ([STEP assemblies](../exchange.md#step-assemblies)). |
| 7.2 Assembly mass | The result combines part properties in the correct frame. | `soliddraft-app/tests/assembly_reports.rs`, `a_rig_with_a_subassembly_used_twice_reports_hand_checked_mass_and_bill` | None found. |
| 7.3 Subassemblies and mates | Both subassembly modes and mates work on the public 200-part test assembly. | `ci/scenarios/assembly-200.json`: 201 parts, stations rigid and flexible, driven loops, a clash check over all parts. The full test's application scenarios run it. | Forming a sub-assembly from parts inside another one is not built ([limits](../subassemblies.md#limits-for-later-batches)). |
| 7.4 Configurations | Each tool uses the selected configuration. | `soliddraft-app/tests/assembly_configurations_everywhere.rs`, `every_assembly_tool_uses_the_selected_configurations` | None found. |
| 7.5 Part operations | The operations work through the app and its assistant. | `soliddraft-app/tests/part_ops.rs`, `replace_mirror_and_pattern_from_the_ribbon_and_the_right_click_menu` and `the_assistants_change_waits_on_a_card_and_is_one_step` | None found. |
| 7.6 Bill of materials | The displayed and exported bills agree on the agreed assembly. | `soliddraft-app/tests/assembly_reports.rs`, the same rig as 7.2: the panel, the drawing table and the CSV read one row source (`soliddraft-assembly/src/bom.rs`) | None found. |
| 7.7 Assembly cuts and holes | The three-plate stack shows the right result in each configuration and drawing. Parts shared by other assemblies keep their existing geometry by default. | `soliddraft-app/tests/assembly_cuts.rs`, `a_hole_series_through_three_plates_shows_in_each_configuration_and_its_drawing`; `soliddraft-assembly/tests/cuts.rs`, `holes_written_into_shared_parts_leave_the_other_assembly_alone` | A hole series does not write into parts inside sub-assemblies ([cuts and hole series](../assemblies.md#cuts-and-hole-series)). |
| 7.8 In-context references | References link by default, the app names mates that may break them, and the user can delink in one click. | `soliddraft-app/tests/edit_in_context.rs`, `a_part_edited_in_its_assembly_takes_and_follows_a_face_of_another_component` and `a_sketch_follows_the_edges_of_another_part_until_it_is_delinked` | None that breaks the done-when line. |
| 7.9 Assembly views | The viewer and drawings show the checked edges on the test assemblies. | `soliddraft-app/tests/assembly_view.rs`, `part_edges_show_in_the_line_display_modes_and_follow_their_instances`; `soliddraft-app/tests/assembly_drawing_files.rs`, `parts_of_an_assembly_hide_each_other_exactly`; `soliddraft-drawing/tests/assembly_drawing.rs`. The kernel half is [Catallax's evidence](https://github.com/BohnBawerick/catallax/blob/main/docs/evidence/p7-assembly-views.md). | Parts known within a tolerance are hidden by their meshes and the lines marked approximate. Some strokes of parts turned by odd angles stay undecided and are marked. |
| 7.10 Scene parts | Scene solids support mechanical queries and edits, USD follows references and payloads and respects subdivision defaults, and import names everything it skips. | `soliddraft-app/tests/scene_solids.rs`; `soliddraft-scene/tests/scene_parts.rs`, `draco_and_meshopt_files_read_whole`, `usd_follows_references_and_payloads_inside_the_folder`, `brep_prims_are_read_into_arrays_and_every_skip_is_named` and `what_is_skipped_is_named`; `soliddraft-scene/tests/assemble.rs`, `subdivision_surfaces_follow_their_scheme_creases_and_boundaries`; `soliddraft-app/tests/scene_solids.rs`, `a_subdivision_surface_converts_to_the_smooth_faces_of_its_cage` and `brep_files_another_program_wrote_open_as_the_shapes_they_hold` | Free-form areas of a mesh that is no subdivision surface stay flat. Of the `BrepArray` files [usd-brep](../../ci/fixtures/scene-import/README.md#usd-brep) wrote, the mouse is refused: its faces and edges miss by 0.020001 mm, just over what it states. |
| 7.11 Robot export | The robot arm and gripper export with separate collision shapes per link and mass in the right frame. Checks catch startup overlap, bad inertia and unit errors. Closed loops use SDF or MJCF joints. | `soliddraft-scene/tests/robot.rs`, `an_arm_and_gripper_export_with_their_joints_masses_and_collision_shapes`; `soliddraft-scene/src/export/check.rs`, `impossible_inertia_and_unit_slips_are_named`; [outside readers](#robot-files-read-by-other-programs) | URDF has no closed loops and names the joint it leaves out. See [outside readers](#robot-files-read-by-other-programs). |
| 7.12 Simulation round trip | Values survive re-export and read back from edited URDF or MJCF. The live link uses those same IDs. | `soliddraft-scene/tests/robot.rs`, `simulator_values_come_back_from_edited_urdf_and_mjcf_files_and_follow_renamed_parts`; `soliddraft-cli/tests/robot_values.rs` for SDF and OpenUSD; `soliddraft-app/tests/app_tools.rs`, `the_live_link_shows_a_simulators_pose_and_leaves_the_assembly_alone`; `soliddraft-app/tests/live_link_simulator.rs`, a running MuJoCo | From OpenUSD only the values are read; other additions are named. |
| 7.13 Assembly speed | Either the measured assemblies do not need it, or a dedicated run shows the gain and preserves the checked answers. | [Measured speed](../assemblies.md#measured-speed): a clash check of 201 parts went from 15 s to 226 ms. `soliddraft-app/tests/assembly_speed.rs` takes the times. | A drawing with two views and hidden lines still takes 4 s for 201 parts and 18 s for 1,000. |

## Robot files read by other programs

The **Robot export readers** workflow (`.github/workflows/robot-files.yml`) runs the robot tests with `SD_ROBOT_PROOF` set. That writes the arm and gripper, and the other robot test cases, as URDF, MJCF, SDF and OpenUSD. `ci/check-robot-files.py` then reads every file with programs that are not SolidDraft, pinned in `ci/downloads.json` or taken from the Ubuntu and Gazebo archives.

| Program | What it has to do | Result |
| --- | --- | --- |
| MuJoCo 4.2.0 | Load each MJCF with no startup overlap and its loops closed, and step it 500 times. Load each URDF, keeping every link | Passes |
| urdfdom `check_urdf` | Parse each URDF without an error or a warning | Passes |
| libsdformat 14 | Load each SDF, with a possible inertia, poses and axes that resolve and meshes that exist | Passes |
| `usd-validate` 1.24.0 | No failure under its own rules | Passes |
| SimReady validator 2026.10.0 | Each `.usda` meets the profile it declares | Passes `Robot-Body` 2.0.0 |

For the arm and gripper, each link's mass and centre of mass and each moving joint's place and axis, as each of the four formats was read, match the assembly's within 1e-6 kg and 1e-6 m.

One real error came out of it. The OpenUSD file declared the SimReady profile `Robot-Body-Neutral` 1.1.0, which SimReady has folded into `Robot-Body` and no longer knows. It now declares `Robot-Body` 2.0.0.

What the readers say that is left as it is:

- `usd-validate` asks for large arrays in a binary file. The export is text, so this one speed rule is off.
- `usd-validate` with the SimReady rules installed asks for a model's origin at the bottom centre of its bounds. The export keeps the assembly's origin, so that all four formats agree. No profile the file declares asks for it, so this rule is off too.
- `usd-validate` warns that visual meshes have points in the same place: each face of a part has its own points, so the meshes are not welded.
- SimReady's `Robot-Body` 2.1.0 and later ask for package metadata, and 4.0.0 also for Newton physics and visual materials on every part. The export claims neither. The optional Isaac Sim features of 2.0.0 are not met.

## The arm and gripper under control

The same workflow then runs `ci/simulate-robot.py` on the arm and gripper with limits on what
their drives give, as the app exports them, with the live link on
(`soliddraft-app/tests/live_link_simulator.rs`). In MuJoCo 4.2.0:

- nothing starts inside anything else, and each link weighs what the assembly says;
- each joint, driven on its own, goes to a target and back, the child turning or sliding the
  way the assembly's axis says, with the loop and the coupling holding;
- a joint stops at its limit, and its servo gives no more than its stored effort;
- the gripper holds a block, carries it when the shoulder turns and drops it when it opens;
- SolidDraft puts every link where MuJoCo has it, by the ids in the file.

It found one fault. With MuJoCo's own softness a finger of a few grams lagged the finger it
mirrors by 0.7 mm under a light grip, so MJCF now holds couplings and loops stiffly.
