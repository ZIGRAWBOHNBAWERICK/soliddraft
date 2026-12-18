# Phase 6 app acceptance: face edits, blends, deformations and hole features

Catallax pin: [`a82cb6f2`](https://github.com/BohnBawerick/catallax/tree/a82cb6f2327174231aee21331b56c47a9991aa01). The done-when lines are from the [roadmap](../../ROADMAP.md#phase-6-additions-5-dec-2026).

`cargo test -p soliddraft-app --test p6_app_acceptance` runs every case. Each case builds its part with the assistant tools and the commands a user's clicks send. It then checks that the part is a closed solid, keeps the faces it should, writes STEP and reopens from its saved bytes unchanged.

| Item | Done when | Cases | Remaining limits |
| --- | --- | --- | --- |
| 6.7 P13: direct edits | SolidDraft deletes, moves, offsets and replaces the intended faces on imported STEP parts and heals the result where needed. | `p13_*`: Delete Face on planar neighbours, a drafted boss, a chamfered hole and a chain of rounds; Move on a cube top; Offset on a cone cap, a rounded top and two adjacent walls; Replace onto a reference plane; refusals that say what to change. The parts are built in the app and written to STEP, except the agreed boss, which is the file Catallax's own direct-edit tests write. | None found. |
| 6.13 P20: variable and G2 fillets | Each works on the agreed cases through the app. | `p20_*`: straight edges; strips on concave, oblique and curved supports; rings round hole rims, boss roots and rod rims; corners closed by curvature patches; fans, apexes of four and five edges; rolling corners at a tangent wall, square and off square by solver residue, that take a later sketched bore; setback fits on short edges; several corners in one fillet; refusals that name what to change. | The exact area and mass of a curvature-continuous face can use up the work allowance; the app then reads them from the display. |
| 6.13: curvature-continuous blends | Each works on the agreed cases through the app. | The 29 agreed `6.13-curvature` cases are P20 cases above; see [the table below](#curvature-continuous-blends). | As for P20. |
| 6.13: mesh Booleans | Each works on the agreed cases through the app. | `mesh_booleans.rs`: Combine of two imported meshes for M1 to M10; see [the table below](#mesh-booleans). | Exact mass properties of a mesh result, and building a 20,000-triangle import, are slow in a debug build; M9 runs in a release build. |
| 6.13 P21: bend and twist | The app bends or twists any body as general input, meeting the COVERAGE C12 bar. | `p21_*`: a drilled plate bent across its hole, an imported solid, a rod twisted beside its axis, a rounded bar, spline faces, a twisted bar bent again, and a bend through the body that says how to fix it. | None found. |
| 6.14 A: far-side hole stages | Edit a two-stage counterbore plus spotface and a stack with a far-side countersink. The core diameter, end identity and modified face roles hold after reopening and after STEP export. The drawing callout comes from the authored stack. | `a_stepped_holes_keep_core_ends_and_stage_faces_through_reopen_and_step` and `a_drawing_calls_out_the_authored_stack`. The received STEP is read back by feature recognition as one stepped hole per stack. | A countersink directly inside another countersink shows "Coming soon". |
| 6.14 B: two-direction grids | A single seed copied across the grid. A 3 by 4 hole grid is saved, a corner left out and one spacing changed, and every surviving instance reference holds. Grids of the slot, pocket and section-recess fixtures build. | `b_a_hole_grid_keeps_every_surviving_copy_reference` chamfers 11 copies, reopens, leaves out the corner and moves the rows; `b_complete_grids_of_slots_pockets_and_section_recesses_build` checks each grid's volume. | None found. |
| 6.14 C: slot and profile-cut presets | Straight sections only: a mounting slot, an edge-open rectangular recess, rounded-U and half-round blind slots, and a recess in cylindrical stock. Depth and stop edits keep face roles, and the recognizer identifies the cuts in exported STEP. | `c_slots_and_recesses_keep_face_roles_through_depth_and_stop_edits` and `c_a_recess_in_round_stock_keeps_its_faces_through_depth_and_stop_edits`. From the plate's STEP file, recognition reads the mounting slot as a slot, the recess as an open recess and the two blind slots as channels with their section, width, depth and length. From the bar's STEP file it reads the recess as a channel that opens onto the bar. | None found. |

## App changes

- Direct face edits pick a replacement plane as well as a face, and a fitted fillet is displayed from its charts.
- Setback fillets take a fit: keep the setback, reduce it, or taper it on short edges.
- Holes take stages at either end ([Hole stages](../modelling.md#hole-stages)), and drawing callouts list them.
- Linear patterns take a second direction and copies left out ([Grid patterns](../modelling.md#grid-patterns)).
- The Slot command cuts mounting slots, recesses, rounded-U and half-round slots ([Slots](../modelling.md#slots)).
- Feature recognition reads holes with stages at both ends and straight-section channels.
- Parts that use any of these save as `soliddraft-part/9`, which older versions refuse ([Native files](../modelling.md#native-files)).

## Curvature-continuous blends

Roadmap 6.13 lists curvature-continuous blends. The owner's agreed lists send 29 fillet cases to `6.13-curvature`, and Catallax's [evidence page](https://github.com/BohnBawerick/catallax/blob/522948f6445024bb74070f368d19ea4a6e529a74/docs/evidence/p6-curvature-blends.md) shows each building or refusing as agreed in its recipe evaluator. The Fillet command's curvature-continuous styles already reach that evaluator, so each case runs through the app in `p6_app_acceptance.rs` with no app change. Each built part is checked as above: a closed solid that keeps its earlier faces, writes STEP and reopens.

| Case | Test | Result in the app |
|---|---|---|
| `862-fillet-curvature-continuous-box-edge` | `p20_straight_edges_build_exactly` | builds exactly |
| `cov-fillet-section-curvature-box-edge-r3` | `p20_straight_edges_build_exactly` | builds exactly |
| `every-l-bracket-inside-bend-r3-curvature` | `p20_strips_on_concave_oblique_and_curved_supports` | builds |
| `2708-fillet-curvature-continuous-angled-ends` | `p20_strips_on_concave_oblique_and_curved_supports` | builds |
| `cov-fillet-section-curvature-pipe-on-plate-r2` | `p20_strips_on_concave_oblique_and_curved_supports` | builds |
| `every-hole-top-rim-r1-curvature` | `p20_rings_round_hole_rims_boss_roots_and_rod_rims` | builds |
| `cov-fillet-section-curvature-boss-root-r2` | `p20_rings_round_hole_rims_boss_roots_and_rod_rims` | builds |
| `every-block-cylinder-crease-block-top-edge-r2-curvature` | `p20_strips_running_into_curved_walls` | builds |
| `report-peg-front-curvature-round-r2` | `p20_strips_running_into_curved_walls` | builds |
| `report-fillet-curvature-three-edges-at-bar-corner` | `p20_square_corners_close_on_curvature_patches` | builds, one corner patch |
| `cov-fillet-g2-pocket-corner` | `p20_square_corners_close_on_curvature_patches` | builds, one corner patch |
| `9-fillet-corner-r5-curvature-default-setback` | `p20_square_corners_close_on_curvature_patches` | builds, one corner patch |
| `every-box-corner-three-edges-r3-curvature-setback-3-5` | `p20_square_corners_close_on_curvature_patches` | builds, one corner patch |
| `9-fillet-corner-setback-1-5-not-past-r2-curvature` | `p20_refusals_name_what_to_change` | refused: the setback must be greater than the radius |
| `9-fillet-corner-setback-2-not-past-r2-curvature` | `p20_refusals_name_what_to_change` | refused: the setback must be greater than the radius |
| `every-box-corner-three-edges-r3-curvature-setback-3-refused` | `p20_refusals_name_what_to_change` | refused: the setback must be greater than the radius |
| `cov-fillet-g2-corner-beside-a-cylinder` | `p20_fans_on_cylinders_oblique_and_mixed_corners` | builds, one corner patch |
| `cov-fillet-g2-oblique-three-edge-corner` | `p20_fans_on_cylinders_oblique_and_mixed_corners` | builds, one corner patch |
| `cov-fillet-g2-four-edge-apex-corner` | `p20_apexes_of_four_and_five_edges` | builds, one corner patch |
| `cov-fillet-g2-five-edge-apex-corner` | `p20_apexes_of_four_and_five_edges` | builds, one corner patch |
| `cov-fillet-g2-mixed-corner` | `p20_fans_on_cylinders_oblique_and_mixed_corners` | builds, one corner patch |
| `report-fillet-g2-corner-of-bar-running-into-cylinder` | `p20_rolling_corners_at_a_tangent_wall_take_a_later_bore` | builds |
| `report-fillet-g2-corner-of-bar-running-into-cylinder-outside-setback` | `p20_rolling_corners_at_a_tangent_wall_take_a_later_bore` | builds, then takes a bore outside the setback |
| `report-fillet-curvature-three-edges-at-bar-corner-solver-residues` | `p20_rolling_corners_off_square_by_solver_residue_take_a_later_bore` | builds |
| `report-fillet-curvature-three-edges-at-bar-corner-solver-residues-outside-setback` | `p20_rolling_corners_off_square_by_solver_residue_take_a_later_bore` | builds, then takes a bore outside the setback |
| `9-fillet-corner-curvature-with-reduce-fit` | `p20_setback_fits_shorten_transitions_on_short_edges` | builds |
| `9-fillet-corner-curvature-with-taper-fit` | `p20_setback_fits_shorten_transitions_on_short_edges` | builds, leaving more than the reduce fit |
| `every-fillet-after-fillet-curvature-front-then-side-r3-partial-chain` | `p20_refusals_name_what_to_change` | refused in plain words, as agreed |
| `every-fillet-after-fillet-curvature-front-then-side-r3` | `p20_refusals_name_what_to_change` | refused in plain words, as agreed |

## Mesh Booleans

Roadmap 6.13 lists mesh Booleans. The owner agreed Catallax's [cases M1 to M10](https://github.com/BohnBawerick/catallax/blob/522948f6445024bb74070f368d19ea4a6e529a74/docs/evidence/p6-mesh-booleans.md) on 18 December 2026. When both bodies are imported meshes, or Combines of them, the Combine command now builds Catallax's `mesh_boolean` step instead of its general Boolean, which on two 224-triangle sphere meshes had not finished after ten minutes ([Bodies and Combine](../modelling.md#bodies-and-combine)). `cargo test -p soliddraft-app --test mesh_booleans` imports each pair as two bodies and combines them, undoing each result before the next. Every triple that builds keeps V(A ∪ B) + V(A ∩ B) = V(A) + V(B) and V(A − B) + V(A ∩ B) = V(A). A result with no material reads "This combine would leave no solid body.", and one that touches itself only along an edge or at a point reads that the meshes would meet only there; either leaves the part as it was.

| Case | Test | Union, subtract, intersect (mm³) |
|---|---|---|
| M1: two sphere meshes in general position | `m1_spheres_in_general_position` | each one lump; the identities |
| M2: boxes 0..2 and 1..3 along x | `m2_boxes_sharing_face_planes` | 12, 4, 4, each one lump |
| M3, M6: 2 mm boxes face to face, whole and moved half a width | `m3_m6_boxes_face_to_face` | 16 in one lump, 8, nothing |
| M4: pocket and slot flush with a 4 mm box | `m4_flush_pockets_and_slots` | 64, 56, 8; 64, 48, 16 |
| M5: a box and a sphere mesh with themselves | `m5_a_mesh_with_itself` | the mesh, nothing, the mesh |
| M7: a 32-sided prism through an 8 × 8 × 4 box, caps flush | `m7_a_prism_through_a_box_with_flush_caps` | 256, 256 less the prism, the prism, from the corners the file holds |
| M8: 200 seeded box pairs | `m8_generated_box_pairs_match_a_count_of_cells` | 589 built, each the volume a count of half-unit cells gives; 11 refused, each a result the cells show touching itself |
| M8: 100 seeded mixed pairs | `m8_generated_mixed_pairs_0_to_24` and three more of 25 pairs | the identities on every built triple; Catallax's 7 refusals, the unions of pairs 13, 21, 27, 35, 59 and 98 and the intersection of pair 35 |
| M9: two sphere meshes of 19,800 triangles each | `m9_large_sphere_meshes`, on request in a release build | each import, Boolean and display within the 100M request allowance; each result a valid solid in one lump |
| M10: boxes sharing one edge | `m10_boxes_sharing_only_an_edge` | refused, 8, nothing |

The seeded sets use Catallax's generator and shapes. The tool's quarter turn and half-unit move are written into its file, which gives the corners a placed import has, and the set runs through the kernel call Combine makes rather than a part per pair. Catallax's exact mass properties of each result take most of the time, so the mixed pairs run as four tests of 25.

M9 also runs through the kernel calls an import and Combine make, and reads no volumes. In a debug build Catallax takes minutes to build each 19,800-triangle import, so the test is left out of the default suite; `cargo test --release -p soliddraft-app --test mesh_booleans -- --ignored m9` runs it in about 22 minutes. Each import used 48.5M work, the union, subtract and intersect about 22M each, and their displays 51M, 37M and 17M ([Catallax backend gaps](../needs-catallax.md#phase-6-app-acceptance-at-this-pin)).
