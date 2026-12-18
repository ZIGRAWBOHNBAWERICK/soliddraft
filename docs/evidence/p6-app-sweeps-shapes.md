# Phase 6: sweeps and shapes

Audit against the [Catallax roadmap at the shared revision](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/ROADMAP.md). The last two columns describe the starting point and the work needed, including limits that remain in Catallax.

`cargo test -p soliddraft-app --test sweeps_shapes` runs the command cases together. It checks both signs of a spline offset, a circular section on a line–arc path, a closed spline section, screw motion, adding and removing a rail, three or more rails, an ellipse loft, a cylinder stop, a sector cut up to a revolved cone, posts up to a Bézier extrusion's roof and a twisted loft's side, both taper signs through all, Catallax's six agreed tapers (a slot with its angle, depth and direction edits, the slot widening, a D shape, a rounded rectangle with a hole, a full ellipse and a Bézier arch), split-side edits, a split by a swept path, imprint by a body or a path, Catallax's agreed fills (a twisted quad, a sphere's octant and a pentagon with their edits, and a box top filled again), sheet extension, bend and twist, and Catallax's agreed wraps (a rectangle scribed, embossed and debossed round a rod, a slot, a parallelogram with helical sides, a deboss inside a bore, and exact wraps onto a flat face). The tests also check the split, fill and wrap panels, saved body selection, and that failed commands leave the part unchanged. The model tests cover the joined dome and cone starts and the unavailable offset-torus start.

| Item and done condition | Merged support and cases | SolidDraft before this change | Gap |
|---|---|---|---|
| P9: generated spline offsets stay within a whole-face bound; spline and oblique-cylinder shells pass solid checks. | [Signed offsets](https://github.com/BohnBawerick/catallax/pull/798) and [local bounds](https://github.com/BohnBawerick/catallax/pull/835), [sheet cases](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/SURFACE-BODIES.md#certified-spline-offset). | Imports sheets and runs Shell with selected or all faces. | Expose signed offset on a spline sheet. Keep Shell for solids; general offset trimming and stitching for mixed shells remain incomplete. |
| P15: curved and spline profiles sweep in the app and both P8 parts build. | [Span joins](https://github.com/BohnBawerick/catallax/pull/822), [screw](https://github.com/BohnBawerick/catallax/pull/828), [profile cases](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p15-sweeps.md) and [spring and thread](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p15-screw-sweep.md). | Sweep stores lines, arcs and a spline path but rejects non-polygon sections. | Pass curved sections through and add screw motion. The final P8 spring/plate union and some turning spline sections still lack a build. |
| P16: agreed valid lofts build with and without rails. | [Guide rails and section matching](https://github.com/BohnBawerick/catallax/pull/821), [station cases](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p16-guided-lofts.md). | Loft orders sketches and planar faces, starting at the first segment of each loop. | Add one or two editable guide paths without changing unguided results. |
| P17: up-to and taper build the agreed analytic and spline examples. | [Curved first hits and tapered bores](https://github.com/BohnBawerick/catallax/pull/813), [P2 extent results](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p17-extents.md). | Extrude and Cut already store face references and draft. | Preserve those commands, pass selected curved faces and distinguish misses from unsupported limits. Arbitrary spline stops and general taper corners are not covered by the analytic first-hit and bore work. |
| P19: split, imprint and extension build and edit the agreed examples. | [Plane split, tool imprint and exact extension](https://github.com/BohnBawerick/catallax/pull/816), [cube and saddle cases](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p19-imprint-split-extension.md). | Sketch extension and solid Booleans do not represent these operations. | Add editable plane and side, imprint tool body and spline sheet edge and extent. The recipe imprint takes a body, not an open wire. |
| P21: bend and twist take general bodies through the app at the C12 accuracy bar. | [General refit](https://github.com/BohnBawerick/catallax/pull/824), [enclosure and domain cases](https://github.com/BohnBawerick/catallax/blob/e7cfc6d584eae2aac854a0177edc447393c3eafd/docs/evidence/p21-bend-twist.md). | No body deformation command. | Pass the active body, axis and bend or twist parameters through rebuild. Use the numerical result with its proved tolerances, not a mesh substitute. |

## The agreed lists

The owner agreed Catallax's [guided loft list](https://github.com/BohnBawerick/catallax/blob/2dc0757dee49d5c350ac88c50a3eeea2623a9606/docs/evidence/p16-guided-lofts.md) and [surface tool examples](https://github.com/BohnBawerick/catallax/blob/2dc0757dee49d5c350ac88c50a3eeea2623a9606/docs/evidence/p19-surface-tools.md) on 17 December 2026. `cargo test -p soliddraft-app --test sweeps_shapes --test agreed_cases` runs every case through the app's commands. Each loft builds without its guides, then with them. Each surface example builds, then follows one edit.

| Case | Test | Checked |
|---|---|---|
| P16 1: frustum, one straight guide | `sweeps_shapes` `loft_rail_edit_preserves_the_unguided_path` | 280/3 mm³ both ways |
| P16 2: equal squares, one arched guide | the same test | the prism of 40 plain, 72 guided |
| P16 3: twisted loft, two guides | `agreed_cases` `p16_two_guides_turn_and_size_a_twisted_loft` | 40 plain, 128/3 guided, reopened |
| P16 4: circles, one arc guide | `p16_an_arc_guide_bulges_a_loft_between_circles` | 10π plain, π (1130/3 − 100π) guided |
| P16 5: half frustum, two guides | `p16_two_straight_guides_follow_a_half_frustum` | 875π both ways |
| P16 6: half nose, two guides | `p16_a_half_nose_on_two_guides_keeps_its_flat_sides` | exact plain loft; the guided mesh keeps x ≥ 0 and z ≥ 10 |
| P16 7: sections at right angles | `p16_sections_at_right_angles_build_with_and_without_a_guide` | 700 both ways, fitted, reopened |
| P16 8: four bulging guides | `sweeps_shapes` `three_or_more_guides_warp_each_station` | 72 |
| P16 9: circle frustum, six guides | `p16_six_guides_round_a_circle_frustum` | 1750π/3 both ways |
| P16 10: three squares, three guides | `sweeps_shapes` `three_or_more_guides_warp_each_station` | 16000, reopened |
| P16 11: three triangles, three guides | `p16_three_guides_up_a_column_of_triangles_keep_the_prism` | 4000 both ways |
| P16 12: chord to quarter arc, three guides | `p16_three_guides_join_a_chord_to_a_quarter_arc` | the section-area integral both ways |
| P16 13 and 14: eleven and sixteen guides | `p16_eleven_guides_on_quarter_arcs_one_bulging`, `p16_sixteen_guides_on_quarter_arcs_one_bulging` | 70A/3 plain, more guided |
| P16 15: fuselage, four guides | `p16_four_guides_follow_a_fuselage_of_ellipses` | 276200π plain, more guided |
| P16 refusals: seventeen guides, two from one point | `sweeps_shapes` `three_or_more_guides_warp_each_station` | plain messages, part unchanged |
| P19 A1 and B1 | `sweeps_shapes` `a_path_imprints_where_it_lies_and_projects_onto_chosen_faces` | top in two; bar wall in two |
| P19 A2: path over an edge | `agreed_cases` `p19_a_path_over_an_edge_divides_both_faces` | top and side in two, after the edit |
| P19 A3: open spline on the top | `p19_an_open_spline_on_the_top_divides_it` | top in two, after the edit |
| P19 B2: across a top and a round | `p19_a_line_projected_across_a_round_divides_the_top_and_the_round` | 9 faces, 16000 − 40 (36 − 9π), reopened |
| P19 B3: line and circle on a dome | `p19_a_line_and_a_circle_projected_onto_a_dome_divide_it_in_three` | dome in three, 2000π/3 |
| P19 B4: across a rounded rim | `p19_a_line_through_the_axis_divides_a_rounded_rim` | band in two, volume kept |
| P19 B5: onto the face a split leaves | `p19_a_line_projected_onto_a_spline_face_divides_it` | the spline face in two |
| P19 C1: arc sheet | `sweeps_shapes` `a_block_splits_by_the_sheet_a_path_sweeps` | the sides sum to the block |
| P19 C2: spline sheet | `agreed_cases` `p19_a_spline_sheet_splits_a_block` | each side, the edit, reopened |
| P19 C3: cylinder across a round bar | `p19_a_cylinder_across_a_round_bar_splits_it` | the sides sum to 1000π; each shows on screen with a display mesh that encloses its volume within 1%; lowering the arc's centre by 1 mm shrinks the side below, which still shows and reopens |
| P19 C4: wavy sheet | `p19_a_wavy_sheet_cuts_two_lenses_from_a_slab` | two lenses above, one piece below, the edit |

C5 splits by a sheet the app cannot draw, so it stays a kernel case. C3's side below displays since Catallax [938](https://github.com/BohnBawerick/catallax/pull/938), which keeps one copy of each lattice cell across a periodic face's seam.

The cases needed five app changes:

- Guides decide which corners pair. A guide that starts at a corner of the first profile meets the matching corner of each later one, so each later loop starts where that makes the guide's corners match. Before, the loft always paired the profiles by shape, and the twisted loft of case 3 was refused.
- A loft without guides that Catallax cannot prove exact is fitted within 0.01 mm, as a wrap onto a round face is. Case 7 was refused before.
- A split names the faces it leaves on its plane or sheet, `Split1 · Cut face`, so a projection can pick the spline face of B5.
- A projected imprint takes every piece of a picked face, so B3's circle divides both halves of the dome the line divided.
- A control-point spline of one span keeps its typed controls exactly. Each Bézier control is now the spline's blossom; before, it was rebuilt from the curve's derivative, and 25.95 became 25.949999999999996, so the half nose of case 6 lost its exact build.

## Offset spline curves

The owner agreed Catallax's [offset curve examples](https://github.com/BohnBawerick/catallax/blob/522948f6445024bb74070f368d19ea4a6e529a74/docs/evidence/p6-offset-curves.md) on 18 December 2026. Sweep, Split and Imprint take the offset of their path ([Split and Imprint](../modelling.md#split-and-imprint)), which Catallax builds as its `offset_path` step. `cargo test -p soliddraft-app --test offset_paths` runs O5 through the Sweep command and the other examples through the Imprint and Split commands on a 40 × 30 × 10 block. Each curve an imprint or a split leaves on the top is sampled along its exact curve and measured in plan against the path as drawn: every sample lies at the offset distance within 0.0011 mm, on the path's right for a positive distance.

| Case | Test | Checked |
|---|---|---|
| O1: open spline, offsets 3 either way, all imprinted | `o1_a_band_round_a_spline_divides_the_top_and_follows_an_edit` | top in four, volume 12000 mm³, STEP, curves at −3, 0 and 3; after the edit at −2, 0 and 2; reopened as `soliddraft-part/11` |
| O2: line, cubic, arc and line, offsets 2 either way | `o2_a_smooth_mixed_path_offsets_both_ways_and_follows_an_edit` | top in three, volume, STEP, curves at ±2, then ±5/2 |
| O3: line into a spline at a corner | `o3_corners_round_outside_and_trim_inside` | an arc of radius 3 about the corner outside it; the inside offset of the line ends short of the corner; with the corner at x = 15 and at 18 |
| O4: closed loop of four splines, offsets 2 either way | `o4_a_closed_loop_offsets_to_closed_loops_and_follows_an_edit` | top in four; the two rings between the offsets hold 2 s L of the loop's length within 0.01 mm², at 2 and 3 |
| O5: spline rising from z = 2, offset 4 square to z | `o5_a_rising_spline_offsets_square_to_the_direction_and_follows_an_edit` | a 1 mm square swept along the offset: every sample of the edges its corners trace lies within 0.0011 mm of the true offset, which keeps the path's heights and lies 4 from it in plan; volume 50 mm³; at rises 6 and 9; reopened |
| O6: refusals | `o6_offsets_that_cannot_build_refuse_in_plain_words` | past the tightest bend, a normal along the path, a distance under the fit's 0.001 mm: plain words, part unchanged |
| O7: curved wall from two splits | `o7_two_splits_cut_a_curved_wall_and_follow_an_edit` | each split leaves three or more cut faces; the wall's top lies between curves at ±3, then ±5/2; its volume is 2 s L times its height within 1% |

Split and Imprint read only a path's shadow along their direction, so O5 runs through Sweep, which keeps the offset's heights. At this pin a rising path split or imprinted along z is refused, offset or not ([Catallax backend gaps](../needs-catallax.md#phase-6-app-acceptance-at-this-pin)).

The generated set of 200 offsets checks Catallax's fit and proof directly and stays a kernel test.

The cases needed three app changes:

- A saved path keeps an optional offset, a distance and a plane normal. Sweep, Split and Imprint offer it as Offset the path, their tools take it as `offset`, and its distance is the feature's `Offset` value. Parts with one save as `soliddraft-part/11`.
- The adapter writes the path as drawn, then Catallax's offset of it, and points the sweep, split or imprint at the offset. A guide, a loft rail or a fill refuses an offset path, and so does a helix.
- Catallax's offset refusals read as plain words that say what to change.
