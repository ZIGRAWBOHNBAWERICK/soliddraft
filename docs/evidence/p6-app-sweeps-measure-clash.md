# Phase 6 app evidence: sweeps, angled holes, inertia and clash

Audit at the shared [Catallax pin](https://github.com/BohnBawerick/catallax/tree/a82cb6f2327174231aee21331b56c47a9991aa01) against the [Catallax roadmap](https://github.com/BohnBawerick/catallax/blob/a82cb6f2327174231aee21331b56c47a9991aa01/ROADMAP.md). Each row names the app tests that exercise the item through the same commands as the app's forms and its agent tools.

| Item | App half of the done-when | App tests | Result at the pin |
| --- | --- | --- | --- |
| P3: edits after a fitted fillet | The owner's pocket with its rim rounded by the rolling ball takes a boss, a cut, a linear and a circular pattern of the cut, a second fillet and a chamfer, keeps face names and exports STEP. Nothing says Coming soon. | `fillet_acceptance::phase6_fitted_body_edits` | All six build as bodies within the stated accuracy, keep the rim's face names and export. |
| P6: chamfer and round corners | Three equal rounds at a block corner, the mixed-convexity chamfer triple, the four-chamfer facet and crossing chamfer ends build exactly. | `fillet_acceptance::phase6_event_model_corners` | All four build exactly. |
| P5: angled countersinks | The meeting non-coaxial cone and cylinder in the countersink scenario build exactly; equal crossing cylinders build. | `p6_analysis_exchange::modeling_and_drawing_cases`, `ci/scenarios/countersink.json` | Equal crossing cylinders build. The scenario's last hole, a 90° countersink 6 mm off an R8 boss's axis that runs out through the boss wall, still refuses `intersect.trace-native-window` in Catallax: a cone and a cylinder on parallel axes. The scenario keeps its refusal check. |
| P15: sweeps with guide, twist and helix controls; the P8 spring and threaded boss | Curved and spline profiles sweep along 3D curves, and both P8 parts build. | `sweeps_shapes`: `guided_and_twisted_sweeps_build_edit_and_reopen`, `curved_and_spline_profiles_turn_along_spline_and_arc_paths`, `turned_sweeps_that_cannot_build_yet_leave_the_part`, `p8_thread_joins_its_boss_and_the_spring_edits_its_rise`; `sweep_app::sweep_page_twists_the_profile_and_follows_a_guide` | The sweep form and the `sweep` and `edit_sweep` verbs gain Twist and a guide path. Round profiles twist along a spline and follow a guide along an arc; spline-edged profiles sweep exactly along a line. The P8 thread joins its boss and the spring's rise edits from 15 to 17.5 mm. Joining the threaded boss or the spring to the extruded plate does not finish: see below. |
| P10: inertia of fitted blends | SolidDraft shows inertia for the crossing-cylinder ring fillet and the P5 housing fixture. | `p6_analysis_exchange::modeling_and_drawing_cases`, `interface_regressions::physical_analysis_shows_the_inertia_of_fitted_blends` | Physical analysis shows the inertia range for both bodies. |
| P11: clash with causes | The Interference panel reports the 78-pair assembly and shows the cause of each unresolved pair. | `p6_analysis_exchange::clash_case` | 78 pairs reported. Each unresolved pair has both labels and a plain cause; no panel line carries a code, a kernel name or proof wording. The unresolved pairs all involve the lattice part. |

## Turned sweeps

A twist or a guide turns the profile along one line, arc or spline, and Catallax's numerical sweep builds the result within the part's accuracy, as it builds a helix. A guide starts as a copy of the path beside the profile, so a new guide turns nothing until its points move. A part saved without a guide or a twist keeps its bytes.

A Boolean whose tool is such a sweep now goes into the same recipe, which the numerical sweep builds whole, as Catallax's P8 recipe does. That is how the thread joins its boss: 6.8M work for the sweep and 18.1M for the join through the app's 100M request allowance.

Not built yet, and shown as Coming soon: a guide or twist along a path of several segments, a twist or guide on a helix, a turned spline-edged profile (`shapes.rational-patch-unproven`), ellipse and spline-edged profiles through turns, and Keep direction along an arc.

## Kernel work still needed

- P8 through the app. SolidDraft makes the plate by extruding a sketch. With an extruded plate, the threaded union exhausts a 1B allowance in about 5.5 s. With a block plate it builds in 19.6M, as Catallax's own P8 does. Neither the frame's sign, the loop's direction or start, the plate's size nor an explicit direction changes this. Adding the plate after the threaded boss refuses `intersect.parametric-surface` (a circle against a rational patch) instead.
- P5. The countersink scenario's off-axis countersink through the boss wall, above.
