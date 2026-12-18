# Phase 6 app acceptance: face edits, blends, deformations and hole features

Catallax pin: [`a82cb6f2`](https://github.com/BohnBawerick/catallax/tree/a82cb6f2327174231aee21331b56c47a9991aa01). The done-when lines are from the [roadmap](../../ROADMAP.md#phase-6-additions-5-dec-2026).

`cargo test -p soliddraft-app --test p6_app_acceptance` runs every case. Each case builds its part with the assistant tools and the commands a user's clicks send. It then checks that the part is a closed solid, keeps the faces it should, writes STEP and reopens from its saved bytes unchanged.

| Item | Done when | Cases | Remaining limits |
| --- | --- | --- | --- |
| 6.7 P13: direct edits | SolidDraft deletes, moves, offsets and replaces the intended faces on imported STEP parts and heals the result where needed. | `p13_*`: Delete Face on planar neighbours, a drafted boss, a chamfered hole and a chain of rounds; Move on a cube top; Offset on a cone cap, a rounded top and two adjacent walls; Replace onto a reference plane; refusals that say what to change. The parts are built in the app and written to STEP, except the agreed boss, which is the file Catallax's own direct-edit tests write. | None found. |
| 6.13 P20: variable and G2 fillets | Each works on the agreed cases through the app. | `p20_*`: straight edges; strips on concave, oblique and curved supports; rings round hole rims, boss roots and rod rims; corners closed by curvature patches; fans, apexes of four and five edges; rolling corners at a tangent wall, square and off square by solver residue, that take a later sketched bore; setback fits on short edges; several corners in one fillet; refusals that name what to change. | The exact area and mass of a curvature-continuous face can use up the work allowance; the app then reads them from the display. |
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
