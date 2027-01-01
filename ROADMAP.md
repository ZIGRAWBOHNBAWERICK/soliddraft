# Catallax and SolidDraft roadmap

Catallax is the geometry kernel. SolidDraft is the CAD application. This is their shared plan after the v0.5.0 kernel and v0.8.0 app release. Edit the source copy in Catallax and copy it byte for byte to SolidDraft. The [previous roadmap and gap board](https://github.com/BohnBawerick/catallax/blob/main/docs/archive/ROADMAP-before-checkpoint-3.md) are historical records.

## Words we use

| Word | Meaning | Example |
| --- | --- | --- |
| Phase | Work that ends in one joint release after a checkpoint. | Phase 5 |
| Step | A numbered goal within a phase, with a done-when line. Measure it at the end. Independent steps can run in parallel. | 5.1 Profile everything |
| Task | One worker, one branch, one pull request. The worker carrying a task is its lane. | Cache display meshes per face |

A **checkpoint** is the measured report and the owner's review at the end of a phase, before release. A **coverage line** is one of 61 capabilities scored against OpenCASCADE and SMLib. Neither is a unit of work. Use phase, step and task instead of "stage", "item N", "job" or "milestone" for roadmap work. G numbers refer to the historical gap board, except G1 to G6 in the [ultimate goal](#ultimate-goal-design-overnight).

## Before phase 5

**0.1 Finish release housekeeping.** Land the SolidDraft work for in-context editing, Extrude From on curved faces, parameters and configurations, the D1 drawing shell, the feature panel and the hole wizard. Close work already on main without merging it again. Keep unfinished display work as input to 5.1. Fix stalled Rust toolchain setup in both CI configurations and make the merge path reliable.

Done when: the finished work is on main, the display notes are ready for profiling, both CI fixes and the merge-path fix are in place, and public stats match Catallax v0.5.0.

**0.2 Publish one roadmap and clean both sets of docs.** Audit current docs, label and keep useful history, and fix references. Review both codebases for maintainability separately. The owner picks any follow-up code changes.

Done when: both docs PRs have owner approval, both roadmap copies match, SolidDraft CI rejects a differing copy, and the separate architecture reports are ready for review. Do not start phase 5 implementation before the docs and roadmap approvals.

## Phase 5: speed and manufacturing information

Profile first. Reduce the work before adding cores. GPU display and the manufacturing information tools can proceed alongside independent speed work. Release once, after the checkpoint.

Status on 29 Nov 2026: [Catallax v0.6.0](https://github.com/BohnBawerick/catallax/releases/tag/v0.6.0) is published as an alpha prerelease from the phase 5 work on main. [The v0.6.0 release record](docs/checkpoints/v0.6.0.md) lists what landed for each step and the known limitations. The phase 5 checkpoint runs come after the tag and are not yet recorded. For the STEP census, the checkpoint uses P1's results under decision D1.

| Step | Work | Done when |
| --- | --- | --- |
| 5.1 Profile everything | Measure the five slow operations, six slow clicks, 13 over-budget scenarios and frozen display corpus. Include spline previews, which use the checked path. | Results cover 1 and 24 threads on a timing system and a low-end system. Use both kernels' STEP census results from P1. The GPU mesher test gives a go or no-go decision, and CI checks display answers on the frozen corpus. |
| 5.2 Skip repeated work | Rebuild from the edited feature, cache per face and feature, and reuse proofs. Use one display path for every face type, including saddles. | Point prediction matches the resulting count, independent dense checks confirm the bound, and before-and-after runs show which work the changes avoid. |
| 5.3 Use more cores | Split import by body and meshing by face. Parallelize export where the work is independent. | The timing report shows the gains and the mesh bytes match at every tested worker count on both systems. |
| 5.4 Move display work to the GPU | Keep the checked mesh on the CPU. After 5.2 provides closed meshes and per-face detail, move section caps, silhouettes, single-part culling and detail selection to the GPU. | The checked CPU mesh still passes the display gates, the GPU handles these viewer operations, and the detail budget scales with the hardware. Use a different browser path if WebGPU cannot meet the need. |
| 5.5 Decide whether to build a GPU mesher | Default to no GPU mesher. Build fast preview only if the 5.1 test supports it. Detail on zoom can come later. | The checkpoint records why we skipped it, or measured fast preview works on the tested parts, including spline bodies. Preview never replaces checked geometry. |
| 5.6 Drawings and PMI | Close the drawing, product and manufacturing information (PMI), and model-based definition gaps below. Start the assistant tools alongside the speed work. | The bracket round trip passes the NIST analyzer in CI. The agreed drawing and PMI cases work, and the built-in assistant can call all six tools while rules still determine every PMI value. |
| 5.7 Proof on demand | Add a low-priority proof button for one part. It does not hold the release. | A request runs a whole-edge proof and reports proof or "could not prove". It stores no proof request and runs no proof service. |

The kernel entry is `catallax_app::prove_edge_gaps`. It takes a retained part, a gap limit, a work cap and a cancellation flag. Exact carrier incidence proves a zero bound; numerical trims need outward range bounds over the entire edge. A proof refusal does not change sampled admission or stored tolerances.

### Drawings and PMI build order

1. Close the C1 semantic PMI round trip for the P1 bracket. Keep all 14 items and their attachments through exchange, save and reopen. Run the NIST analyzer in CI.
2. Add missing kinds: compound holes, blind and thread depth, chamfers, edge breaks, widths, composite position, projected zones, basic and angular dimensions, datum targets, knurl callouts and notes on faces.
3. Check geometric dimensioning and tolerancing (GD&T) validity and tolerance status per face.
4. Show PMI on the model, save 3D views, then read and write graphical PMI. Preserve unrelated file content when editing imported PMI.
5. Recognize features on bare imports and extend the rules-based interview to ask for missing information.
6. Produce inspection characteristics, CSV and an AS9102 first-article workbook.
7. Fill drawing gaps such as offset, aligned, half and break views, larger sheets and title block editing. Native DXF dimensions already work.
8. Add revision comparison and markup, tolerance stack-up, 3D PDF and QIF. Leave low-value gaps out unless the owner adds them.

Give the built-in assistant access to `pmi_recognise`, `pmi_interview`, `pmi_answer`, `pmi_add`, `pmi_list` and `manufacturing_package`. Keep `soliddraft run` for headless use and `soliddraft mcp` for external clients. No PMI CLI is planned. Scripting arrives in TypeScript with code mode in 8.1. A dedicated PMI assistant is deferred.

### Limits and measurement

- File open, edits and display have no app work limit. Keep cancel for file open; do not add a progress bar. Tests and speed runs flag edits and display over 20 million work units. This is a flag, not a refusal or a time target. Keep measurement in tests only if it noticeably slows the shipped app.
- For the STEP census protocol, give both Catallax and OpenCASCADE the same 3,000 frozen STEP files, no work limit and 10 minutes per file. Record time, work and outcome per file. Report when a work count is unavailable. Do not compare the new result with the old one-minute OpenCASCADE run or the old Catallax run capped at 20 million work units per file. Track checked solid exports separately from partial or surface-only results.
- Use a three-minute cutoff per speed case, not a fixed target for every Boolean or feature. Record work and instruction counts on every speed PR. At each step end, measure wall time on the timing system and run the measured cases on both systems. Do not run these timings nightly. Compare total time with the prior run. If a step saves less than about 10%, the owner decides whether to continue.

## Phase 6: parity that helps users

Ship the kernel capability and the SolidDraft command in the same step. Some groups only need an app command because the kernel already does the work. The public 61-line score remains a comparison, not a plan to hit 100%. Before decisions D2 through D5, the review found one full line, 16 method-only lines where users already get the result another way, 40 real gaps and four unclear lines.

| Step | Gap group | Done when |
| --- | --- | --- |
| 6.1 STEP import parity | Use P1's results as the post-phase-5 census baseline. Address sewing, torus, offset and extrusion surfaces, voids and repair. | A follow-up census under the same protocol meets the agreed checked-solid target and reports remaining refusals. |
| 6.2 Freeform cuts, joins and fillets | Handle spline intersections, Booleans and fillets on modeled and imported parts. | The three phase-2 target edit chains build and export as they do in both reference kernels. |
| 6.3 Edge and wall features | General shell, draft, chamfer and fillet. | The agreed imported and modeled parts take these edits, including spline faces and mixed corners. |
| 6.4 Features that meet at an angle | General cone and torus pairs and off-axis countersinks. | The checked operations build on the angled acceptance parts. |
| 6.5 Pipes, springs and threads | Sweep curved profiles along 3D curves, with guide, twist and helix controls in the app. | The sweeps work through SolidDraft and the P8 spring and threaded boss build. |
| 6.6 Measure and check | Curved-pair distance, clash, curvature and inertia for fitted blends. | The agreed cases give checked measurements and no clash pair stays unresolved. |
| 6.7 Direct edits | Bring direct edits on imported solids to the app. | The commands delete, move, offset and replace the intended faces and heal the result where needed. |
| 6.8 Guided lofts | Add guide rails and resolve valid lofts that refuse. | The agreed valid lofts build with and without rails. |
| 6.9 More extrusion options | Extrude up to a curved face and taper any outline. | Both operations build on the agreed analytic and spline examples. |
| 6.10 Surface tools | Project, wrap, offset spline curves, fill N-sided gaps, fit points, imprint and split. | Each tool builds and edits the agreed surface examples. |
| 6.11 More exchange formats | Preserve face colours and support more assembly encodings and spline faces in IGES. | The exchange cases preserve the intended structure, colours and geometry. |
| 6.12 Drawings of any part | Extend the kernel views beyond the current part families. | The agreed analytic and freeform parts produce checked drawings. |
| 6.13 Rare tools | Variable fillets on curved edges, curvature-continuous blends and mesh Booleans. | Each works on the agreed cases through the app. |
| 6.14 Selected follow-ups | Add only the deferred feature ideas the owner selects at checkpoint 5. | Each selected feature meets the acceptance line set at checkpoint 5. |

Catallax has ported the spline intersection code, about 6 to 9% of SMLib. No known scoreboard failure comes from missing SMLib code: the six parts SMLib builds and Catallax refuses fail in Catallax's own code, and OpenCASCADE builds all six. Port four pieces into Rust where needed: least-squares point fitting in 6.1 and 6.10, fillet corners and the fillet executive in 6.3, spline offset and shell in 6.3, and fixes for the remaining tracer refusals in 6.2. Skip the rest unless a step proves a need.

### Phase 6 closed

Phase 6 closed on 19 December 2026 at normal-read parity with OpenCASCADE. OpenCASCADE's normal read accepts Catallax's STEP exports of 2,689 of the 2,706 reference files, against 2,688 of its own exports ([normal-read parity](docs/evidence/p6-normal-read-parity.md#after-929-and-932)). The owner set that bar on 17 December 2026. The [closing decisions](#decided-for-the-phase-6-close-owner-17-and-18-dec-2026) record it and the other choices made at the close.

Every step and every added item is done under those decisions. The notes under each item below record how it got there. Where an older note says a line is open, the tables here give its final status. Kernel evidence is in this repository; the step table names the SolidDraft pull requests that carry each app half.

On final main, `522948f6`, the 822 census controls lose nothing against main at the 17 December decision. All 822 export checked solids with no work limit, and 784 do at the default allowance, against 782. The deep capability suite passes 116 of 176 jobs against 112, gains 4 and loses none, with no wrong answer. See the [closing census and deep suite](docs/evidence/p6-close.md).

Four results carry into phase 7 as known limits: the strict raw goal, the 17 remaining normal-read misses, the whole P8 part's properties and display, and the P8 recount among the phase-2 edit chains. The normal-read misses and the P8 part's properties and display are cured since 29 December 2026. See [carried from phase 6](#carried-from-phase-6).

| Step | Result | Evidence |
| --- | --- | --- |
| 6.1 STEP import parity | Normal read at parity: 2,689 of 2,706 against OpenCASCADE's 2,688. The strict raw goal carries to phase 7. | [Normal-read parity](docs/evidence/p6-normal-read-parity.md#results), [export headline](docs/CAPABILITIES.md#step-exports) |
| 6.2 Freeform cuts, joins and fillets | The lofted duct and the curved housing build, export and take their edits. The P8 chain builds and takes its edit inside the allowance; its scoreboard recount carries to phase 7. | [Duct lofts](docs/evidence/edit-chain-lofted-duct-lofts.md), [duct subtract](docs/evidence/edit-chain-lofted-duct-subtract.md), [housing cut](docs/evidence/edit-chain-curved-housing-cut.md), [housing round](docs/evidence/edit-chain-curved-housing-fillet.md), [P8 chain](docs/evidence/p15-spring-junction.md#what-builds) |
| 6.3 Edge and wall features | P3, P6 and P9 below. | SolidDraft [423](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/423), [429](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/429) |
| 6.4 Features that meet at an angle | P5 below. | SolidDraft [429](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/429), [432](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/432) |
| 6.5 Pipes, springs and threads | P15 and its follow-ups below. The whole P8 part's properties and display carried to phase 7 and fit 100M since 29 Dec 2026. | SolidDraft [422](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/422), [429](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/429) |
| 6.6 Measure and check | P10 and P11 below. | SolidDraft [421](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/421) |
| 6.7 Direct edits | P13 below. | SolidDraft [423](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/423), [430](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/430) |
| 6.8 Guided lofts | P16 below. | SolidDraft [422](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/422), [428](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/428), [431](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/431), [435](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/435) |
| 6.9 More extrusion options | P17 below. | SolidDraft [422](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/422), [428](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/428), [433](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/433), [434](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/434) |
| 6.10 Surface tools | P12 and P19 below, and offset paths on the agreed examples O1 to O7. | [Offset curves](docs/evidence/p6-offset-curves.md#the-examples); SolidDraft [422](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/422), [428](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/428), [431](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/431), [434](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/434), [435](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/435), [436](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/436) |
| 6.11 More exchange formats | P18 below. | [P18 evidence](docs/evidence/p18-iges-exchange.md#the-explicit-repair-route); SolidDraft [421](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/421) |
| 6.12 Drawings of any part | P14 and its follow-up below. | [Hidden-line views](docs/evidence/p14-hidden-line-views.md#after-the-change); SolidDraft [421](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/421) |
| 6.13 Rare tools | P20 and P21 below, mesh Booleans on general input for the agreed cases M1 to M10, and curvature-continuous blends on the agreed cases. | [Mesh Booleans](docs/evidence/p6-mesh-booleans.md#agreed-cases), [curvature blends](docs/evidence/p6-curvature-blends.md#the-agreed-cases); SolidDraft [422](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/422), [423](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/423), [430](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/430), [436](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/436) |
| 6.14 Selected follow-ups | A, B and C: hole stages, grid patterns and slots. | SolidDraft [430](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/430) |

| Item | Result | Evidence |
| --- | --- | --- |
| P1 Census baseline | Recorded. The owner's D1 update of 16 Dec 2026 set the headline to normal reads. | [Baseline](docs/research/step-census-phase-6/README.md), [export headline](docs/CAPABILITIES.md#step-exports) |
| P4 STEP import quick fixes | Each fix has its fixture. The controls keep all 822 passes, and D5's surface models open as named surface bodies. | [Repairs](docs/research/step-import-repairs/README.md#d5-surface-models-open-as-named-surface-bodies) |
| P8 Swept and offset STEP surfaces | Met under the normal read. Catallax reads all 13 of the 35 P8 files that OpenCASCADE heals to valid; OpenCASCADE's own export fails the other 22. Their strict raw check carries to phase 7 under D1. | [P8 census](docs/evidence/p8-swept-offset-census.md#result-against-p1), [per-file results](docs/evidence/p6-normal-read-parity-p1.csv) |
| P22 Numerical spline face family | Met under the normal read. The P8 files were measured again against P1, the controls lost nothing, and no file newly reached the deadline against main. The strict raw part carries under D1. | [Delivery replay](docs/evidence/p22-numerical-spline-family.md#finite-elliptic-rim-selectors) |
| Fair sharing of the native allowance | The sharing and the edge-sample clamp ship. | [Fair sharing](docs/evidence/p12-curve-fit.md#fair-sharing-of-the-native-allowance) |
| A native surface fit fast enough | Every file main opens with no work cap still opens; 00007512 and 00009206 now open too. | [Native surface fit](docs/evidence/p6-native-surface-fit.md#done-when) |
| Circular hole nesting | Decided by where the arc lies; the controls are unchanged. | [Decision](docs/evidence/numerical-circular-hole-nesting.md#the-decision) |
| Finite arc nesting | Nesting that true arcs disprove refuses; no valid admission is lost. | [Census](docs/evidence/numerical-finite-arc-nesting.md#census) |
| Off-surface projections | A stated foot-point rule. Both files open with no work cap, in 4.0 s and 99.4 s. | [The rule](docs/evidence/p6-native-surface-fit.md#the-rule), [done-when](docs/evidence/p6-native-surface-fit.md#done-when) |
| Memory of the late native stages | Both files open inside 4,500,000 KiB. | [Recheck](docs/evidence/p6-native-surface-fit.md#rechecking-the-historical-stops-16-dec-2026) |
| Span polynomials | 00002175 opens in 240.69 s with no work cap. | [Span construction](docs/evidence/p6-span-polynomial-construction.md#00002175) |
| P2 Agreed case sets | The owner agreed the lists on 10 Dec 2026. | [Case lists](docs/evidence/p2-case-lists.md) |
| P7 Tracer fixes | The owner accepted the result as done. | [Tracer evidence](docs/evidence/p7-tracer-fixes.md#the-tracers-candidates-on-the-corpus) |
| Exact contact proof | Corpus refusals drop and no exact answer changes. | [Follow-up](docs/evidence/p7-tracer-fixes.md#exact-contact-proof-follow-up), [isolated touch](docs/evidence/p6-isolated-touch.md) |
| Rational chart covers | A moved face keeps its chart count, and no measurement that built refuses. | [Chart covers](docs/evidence/p6-moved-chart-covers.md) |
| Circular patch sections | The four tiny plane cuts are proved. | [Four-pose replay](docs/evidence/p7-tracer-fixes.md#tiny-circular-section-follow-up) |
| P3 Edits after a fitted fillet | Kernel half here, app half under 6.3. | [Tolerant edits](docs/evidence/p6-follow-up-fillets.md#tolerant-edge-edits) |
| P6 Fillet and chamfer corners | Kernel half here, app half under 6.3. | [Corner cases](docs/evidence/p6-ball-corner.md#the-chamfer-corner-cases-on-the-same-build) |
| P9 Certified offsets and shell | Kernel half here, app half under 6.3. | [Generated offsets](docs/evidence/p9-generated-offsets.md#results) |
| P5 Holes and countersinks at an angle | Kernel half here, app half under 6.4. | [Countersinks](docs/evidence/p5-countersinks-beside-walls.md#other-done-when-parts) |
| P15 Sweeps and the screw sweep | Kernel half here, app half under 6.5. | [Screw sweep](docs/evidence/p15-screw-sweep.md#where-the-result-lives) |
| P15 The spring through the plate | The recipe builds in 82M and its edit in 87M. | [What builds](docs/evidence/p15-spring-junction.md#what-builds) |
| P15 Properties of screw-swept walls | The thread's properties take 20M, the threaded boss's 23M. | [Screw walls](docs/evidence/p15-spring-junction.md#properties-of-screw-walls) |
| P15 Properties and display of the finished P8 | The thread and the threaded boss fit 100M. The whole part's properties and display carried to phase 7 by the owner's choice of 18 Dec 2026. Since 29 Dec both fit 100M, at 94.2M and 89.7M. | [Properties](docs/evidence/p15-trimmed-patch-properties.md#the-whole-part-fits-100m), [display](docs/evidence/p15-spring-junction.md#display-of-the-whole-part) |
| P15 Bounds kept through the graph pass | Kept for the pass, with P8's answers and charged work unchanged. | [Spring junction](docs/evidence/p15-spring-junction.md#what-is-still-open) |
| P10 Inertia of fitted blends | Kernel half here, app half under 6.6. | [Interface change](docs/interface-changes/2026-12-07-fitted-blend-inertia.md) |
| P11 Clash with no unresolved pairs | Kernel half here, app half under 6.6. | [Clash assembly](docs/evidence/p11-clash-assembly.md#after) |
| P13 Direct edits | Kernel half here, app half under 6.7. | [Delete face](docs/evidence/p13-delete-face.md), [move, offset and replace](docs/evidence/p13-move-offset-replace.md) |
| P16 Guided lofts | Kernel half here, app half under 6.8. | [Case list](docs/evidence/p16-guided-lofts.md#the-case-list) |
| P17 Up to a curved face and taper | Kernel half here, app half under 6.9. | [Agreed tests](docs/evidence/p17-extents.md#the-57-agreed-tests-with-a-note) |
| P12 Curve fitting | The generated set fits with no miss, and curve-fit blockers drop. | [Generated set](docs/evidence/p12-curve-fit.md#generated-set-and-the-last-knot-data-610) |
| P19 Split, imprint and extension | Kernel half here, app half under 6.10. | [Examples](docs/evidence/p19-surface-tools.md#the-examples) |
| P18 IGES spline faces, colours and layers | Five of seven cases read strictly. The owner accepted the explicit, opt-in repair route for 3806 and 3845 on 17 Dec 2026. | [Repair route](docs/evidence/p18-iges-exchange.md#the-explicit-repair-route) |
| P14 Drawings that always come out | No whole-view refusal. | [After the change](docs/evidence/p14-hidden-line-views.md#after-the-change) |
| P14 Crossing pipes views | Both views decide every piece inside 100M. | [Crossing pipes](docs/evidence/p14-hidden-line-views.md#crossing-pipes-from-refusal-to-complete-views) |
| P20 Variable and G2 fillets | Kernel half here, app half under 6.13. | [Fourth batch](docs/evidence/p20-variable-g2-fillets.md#fourth-batch-corner-fans-and-setback-fits) |
| P21 Bend and twist | Kernel half here, app half under 6.13. | [Results](docs/evidence/p21-bend-twist.md#results) |
| P21 Sweeps beside embedded sources | Builds in the plain, seamed and explicit request forms. | [Numerical STEP output](docs/VERIFY-INTERFACE.md#numerical-step-output) |
| 6.14 A, B and C | Hole stages, grid patterns and slots. | SolidDraft [430](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/pull/430) |
| P11 and P14 follow-up | Done with P11 and P14 above. | [Clash assembly](docs/evidence/p11-clash-assembly.md#after) |

### Phase 6 additions (5 Dec 2026)

These items add to the steps above. None replaces a step or its done-when line. Every item keeps the working rules. Each kernel item that adapts solidcore code adds its THIRD-PARTY, NOTICE and manifest entries in the same PR.

**6.1 STEP import parity**

- **P1 Census baseline for 6.1.** Run Catallax main and OpenCASCADE 8.0.1 under the [STEP census protocol](#limits-and-measurement). Group refusals by first blocker. Use this run as the 6.1 baseline and apply the rule in D1 to calculate the checked-solid count. P1 is done when the census results are recorded and the owner confirms that count as the 6.1 target.
  The [published baseline](docs/research/step-census-phase-6/README.md) includes per-file results. The proposed D1 target is checked solid exports on at least 2,030 of the 2,706 files OpenCASCADE healed to valid (75%, rounded up), while preserving all 822 baseline passes. The target count still needs owner confirmation.
  D1 update (owner, 16 Dec 2026): the [export headline](docs/CAPABILITIES.md#step-exports) compares normal OpenCASCADE reads side by side: Catallax 2,655/2,706 and OpenCASCADE 2,688/2,706. The strict raw check is a separate stress score. Its 2,030/2,706 goal remains open at 846/2,706. Normal reads do not satisfy that goal.
- **P4 STEP import quick fixes.** Leave out the named face and read again, join loops that touch at one vertex, extend a spline patch up to 5% past its knots, move a closed patch's seam, and fix orientation by shared-edge parity. SolidDraft shows left-out faces in the import panel. Done when: each fix has a small STEP fixture that refused before and now opens as a checked solid, or for the leave-out fix as a surface body naming each left-out face. Every file in D5's census cohort must meet its import requirements. The census controls lose nothing, and work on untouched cases does not rise over 10%.
  The census controls keep all 822 P1 passes at `b0a626d`, and work rises by at most 0.65%. See the [fixture results, census comparison and open criteria](docs/research/step-import-repairs/README.md).
  Follow-up: the crossing tube now opens as a checked numerical solid. The short roof extends in both parameters. The [D5 replay](docs/research/step-import-repairs/README.md#d5-which-27-files) identifies 697 surface models in 27 files, none with a closed core. A box with an extra sheet exercises the separate manifold split.
- **P8 Swept and offset STEP surfaces.** Bound swept surfaces by their face, read axial circle extrusions as cylinders and revolved circles as ring tori, build exact offsets of analytic bases, and rebuild missing walls of shallow steps. Done when: census files whose first blocker is an unsupported swept or offset surface open as checked solids, with the count reported against the P1 census baseline.
  [P8 evidence](docs/evidence/p8-swept-offset-census.md): 0 of the 35 files gain against P1. Their offsets are all spline offsets, and every solid with a refused extrusion also has spline faces, which no tier that exports checked solids admits yet. P22 comes first.
  At P8, spline faces still blocked the checked export of these files. See the [P8 census](docs/evidence/p8-swept-offset-census.md).
- **P22 Numerical spline face family.** Added from the P8 evidence; it adds to P8 and replaces nothing. Admit spline faces and B-spline edges with fitted UV trims through numerical admission, and export them through the numerical STEP writer with pcurves. Then read `OFFSET_SURFACE` of a spline as the certified offset net from P9's work, with its error bound recorded as the face's deviation, and axial `ELLIPSE` extrusions as elliptic cylinders. Done when: the P8 census files without surface models are measured again against P1, the census controls lose nothing, and no file newly reaches the census deadline.
  [P22 evidence](docs/evidence/p22-numerical-spline-family.md): batch 1; the done-when stays open. Spline and offset-of-spline faces admit with proved deviations: 295 of 421 probed offset faces, one at a time. Not done: 109 offset faces stop at the 100M fit cap, offsets of revolutions do not admit, 3 probe files were not reached and 1 did not finish, 0 of 35 files gain a checked solid export, and axial `ELLIPSE` extrusions are not built. Without a work cap 3 bodies in 3 files gain, none is lost, the controls lose nothing and no file newly reaches the deadline. One gaining body passes the builder check.
  P22 remains open. See the [evidence for both batches](docs/evidence/p22-numerical-spline-family.md), including the remaining trim and ellipse cases.
  Batch 3: [paired census and remaining faces](docs/evidence/p22-numerical-spline-family.md#batch-3-periodic-trims-and-axial-ellipse-extrusions). No new checked export among the 26 solid-only P8 files; all 822 controls retained their results at both allowances. No new deadline against pre-batch main; two uncapped P8 files that finished on P1 still timed out. Five individual faces passed the raw builder. Next: the offset gap on `00004060` face `#49` and the unproved trim containment on `00008292` face `#69`.
  The delivery replay of uncapped `00001881` timed out during open at 600.022 seconds. Four interleaved runs produced identical results, with medians of 530 seconds on the delivery head and 558 seconds on main. The [adjudication](docs/evidence/p22-numerical-spline-family.md#batch-3-periodic-trims-and-axial-ellipse-extrusions) classified the timeout as near-limit timing noise.
  At kernel `8a44b5cffdddfe94b621bce8af5800f24b032ae7`, all 35 P8 files and 586 candidate controls ran against main at both allowances: no control loss, no new deadline and no checked P8 file. The other 236 planar controls retain their full-census measurements. [Final kernel results and STEP rim checks](docs/evidence/p22-numerical-spline-family.md#final-kernel-written-trim-intervals-and-offset-work).
  Kernel `b39b70a8fedd807d9e9cd5f65e6ddb92f31f677d` retained main's split-bore seam order and passed raw P21 rod and plate readback. The 1,242 [paired observations](docs/evidence/p22-numerical-spline-family.md#final-kernel-written-trim-intervals-and-offset-work) retained every checked control and added no deadline against main; uncapped `00001881` timed out on both, unlike the earlier full-census kernel.
  Four unclipped runs of `00001881` produced identical work and exports. The final kernel's median was 589.186 s versus 556.879 s on main (+5.80%, outside the 5% timing band); the two paired differences had opposite signs.
  Kernel `862f0ffd8b260a21b3800cbf4cff5dea3f1f8fe7` rejects staggered authored and derived elliptic seams at the same wall check. The [full paired census and STEP readback](docs/evidence/p22-numerical-spline-family.md#shared-generator-check-full-census) cover 35 P8 files and 822 controls at both allowances. No main-built case was refused, no control was lost, and no file newly timed out against main; three uncapped P8 files still timed out relative to P1.
  Next P22 batch: support axial elliptic extrusions with staggered rim anchors or rims split across multiple ellipse edges; preserve every authored vertex when deriving the seam.
  Next P22 batch: prove clearance against the ellipse itself when enclosing disks overlap, including caps with a D-shaped exterior; keep the split-rim and staggered-anchor cases open.
  P22 remains open pending the [delivery replay with finite elliptic rim selectors](docs/evidence/p22-numerical-spline-family.md#finite-elliptic-rim-selectors).
  [Integrated P22 census and per-body STEP proof](docs/evidence/p22-numerical-spline-family.md#integrated-kernel-selected-step-records): all 35 P8 files and 822 controls measured at both allowances. No checked control lost or new deadline against main; 0 of 35 P8 files gained a checked whole-file export. Two bodies gained numerical proof at higher open work. Every other body in the changed 30-body document is byte-identical.
  [P22 delivery replay](docs/evidence/p22-numerical-spline-family.md#delivery-replay-on-current-main): no checked control lost or new deadline against current main; the historical P1 deadline exception remains. The 30-body selected export retains main’s bytes at its exact native work limit and 140M, and changes only body 28 when uncapped.
  [Final P22 production replay](docs/evidence/p22-numerical-spline-family.md#final-production-replay): no control lost and no new deadline against main; 0/26 solid-only and 0/9 surface-model P8 files gained a checked export. The historical P1 deadline exception remains. Isolated `00004060` face `#61` still admits its winding trims but no longer exports on the rounded atlas.
  [P22 winding and selector replay](docs/evidence/p22-numerical-spline-family.md#winding-and-selector-replay): `00004060` face `#61` exports on its rounded atlas in both orientations, and all four `00008292` cylindrical neighbours export. No control loss or new deadline against main; neither P8 group gained a checked whole-file export. Uncapped `00009206` remains the sole deadline exception against P1.
  [P22 native-budget replay](docs/evidence/p22-numerical-spline-family.md#native-budget-replay): two selector-rejected ellipses and their certified sibling export at the native-only cost of 212,065 units, byte for byte. All 1,714 census rows were measured again: no control loss, no new deadline against main, and no whole-file gain for either P8 group. The `00009206` deadline exception against P1 remains.
  [P22 near-circular ellipse replay](docs/evidence/p22-numerical-spline-family.md#near-circular-ellipse-replay): distinct axes that round together retain their native selected prototype; face `#61` and both handovers export at 16 digits. No P8 whole-file gain, no control loss or new deadline against main in 1,714 paired rows. The uncapped `00009206` deadline exception against P1 remains.
  [P22 decimal representability replay](docs/evidence/p22-numerical-spline-family.md#decimal-representability-replay): selected export kept the native translated bore when present and declined short turns on small rims; the authored cylinder replacement rebuilt. All 35 P8 files and 822 controls were remeasured at both allowances. No P8 whole-file gain, control loss, or new deadline against main; `00009206` remains the uncapped deadline exception against P1.
  [P22 written-form proof replay](docs/evidence/p22-numerical-spline-family.md#written-form-proof-replay): decimal damage to an exactly proved winding seam kept the native solid; a nonproportional source seam still refused on both axes and in both directions. The 1,714 paired observations showed no P8 whole-file gain, control loss or new deadline against main. The uncapped `00009206` exception against P1 remains.
  [P22 exact-source winding replay](docs/evidence/p22-numerical-spline-family.md#exact-source-winding-replay): selected export keeps the native solid when the exact seam is broken, even when its written weights close the seam. Standalone export refuses it. All 35 P8 files and 822 controls were remeasured at both allowances: no P8 whole-file gain, control loss or new deadline against main; uncapped `00009206` remains the deadline exception against P1.
  [P22 elliptic generator replay](docs/evidence/p22-numerical-spline-family.md#elliptic-generator-replay): the rotated elliptic bore kept its native body when decimal anchors left their generator. Separate P1, main and kernel builds confirmed no P8 whole-file gain, control loss or new deadline against main. Uncapped `00009206` remains the exception against P1. Follow-up: keep receiver refits from proposing spline copies for elementary elliptic rims and seams.
  [P22 handover equivalence](docs/evidence/p22-numerical-spline-family.md#handover-fix-output-equivalence): measured `6ee35aba239ab43c095314e135f4296e5ac5965e` and fixed `128704f5eec53f389efe79e578f9ad780cccf0c9` matched on all 857 census inputs at both allowances and all 477 replay cases. The uncapped `00009206` deadline was unchanged.
  [P22 integrated kernel: STEP and work comparison](docs/evidence/p22-numerical-spline-family.md#integrated-kernel-step-and-work-comparison): measured `6ee35aba239ab43c095314e135f4296e5ac5965e` and integrated `2e31497f576937303dd131759cf506140abfbc69` matched STEP bytes, outcomes and allowance decisions on 857 files at both allowances. Eight export-work increases on seven files are recorded; five exceed 10%. All 477 saved answers and their work counts matched.
  The [finite-selector delivery replay](docs/evidence/p22-numerical-spline-family.md#finite-elliptic-rim-selectors) is complete. It retained all checked controls and added no deadline against main in the final pairing. The earlier timing exceptions and the remaining uncapped deadlines against P1 are recorded in the evidence.
- P12 under 6.10 also serves 6.1.
- **Fair sharing of the native admission allowance between bodies.** Added from the [P12 evidence](docs/evidence/p12-curve-fit.md); it adds to 6.1 and replaces nothing. Native admission runs a file's bodies one after another on one shared work allowance, so a body that stops refusing early can starve the bodies after it. Share the allowance so one body cannot use what a later body needs. The first user is P12's edge-sample fix, kept on the `fm/p6-p12-edge-sample-clamp` branch: without a work cap it took files with a curve-fit blocker from 250 to 24, but at the default 20M allowance it refused 7 bodies in 4 files that built before, and it moved files past the 600 s census deadline. Done when: that fix ships with no body that built before refused under either allowance, and the census controls lose nothing.
  The [fair sharing evidence](docs/evidence/p12-curve-fit.md#fair-sharing-of-the-native-allowance) records the sharing, which ships on its own. At the default allowance no body that built at main is refused, 9 more bodies build, and the census controls open identically under both allowances. This line is not done yet: the edge-sample fix still waits, because with no work cap it moves 74 files past the census deadline (next item).
  The edge-sample clamp landed in this PR with the faster native surface fit.

  The [20M survey](docs/evidence/p6-native-surface-fit.md#default-20m-allowance) records the integrated result against main and against sharing plus the clamp. The [control results](docs/evidence/p6-native-surface-fit.md#census-controls) include the independent builder checks.
- **A native surface fit fast enough for the edge-sample fix.** Added from the [fair sharing evidence](docs/evidence/p12-curve-fit.md#no-work-cap); it adds to 6.1 and replaces nothing. With no work cap and 300 s per file, the edge-sample fix on `fm/p6-p12-edge-sample-clamp` moves 74 files that opened at main past the deadline. In 38 of them, 206 bodies built at main; 00006985 opened in 0.65 s at main. A gdb sample shows the time in the native surface fit: `NativeSurface::project_with`, `Carrier::sample_region` and `ParameterChart::sample_box`, enclosing deep source expressions exactly. Done when: with the edge-sample fix, every file that opens at main within the census deadline still opens within it, so the fix can ship under the fair sharing line above.

  [Native surface fit evidence](docs/evidence/p6-native-surface-fit.md): the full no-cap survey at `a230d7bea` recorded 406 of 413 files against 393 at `39b437804`, built 2,727 bodies against 2,080, and took 9,886 s against 20,551 s. The 74-file deadline comparison used fair sharing plus the edge-sample clamp, not the parked clamp alone. Main recorded 71 of those files; head recorded all but two of the 71. Four files recorded at main had no head record: two ran far past 300 s and two hit the job's address-space limit. Two other files sit near the deadline and change sides across runs. At the [current integration](docs/evidence/p6-native-surface-fit.md#current-integration) (`0d6795408` / `80f6c6ae6`), all six keep their main outcomes under the default allowance; the evidence records the uncapped outcomes, times and memory limits for each. The three follow-ups below use the measurements at `7e8be9d97` / `615068df7`.

- **Nesting of a circular hole in an arc that leans out of its face's plane.** The [circular hole nesting evidence](docs/evidence/numerical-circular-hole-nesting.md#the-decision) describes the current decision and ambiguity bounds; it adds to 6.1 and replaces nothing. Its guarantee stops where comparisons tie at the 128-bit precision of clearance. Evaluate the arc's own ends under a separate work allowance to resolve ambiguous windings and precision ties. Done when: numerical admission decides those faces by where the arc lies and the census controls are unchanged.
- **Nesting between boundaries of lines and finite arcs.** This adds to 6.1 and replaces nothing. Done when: numerical admission refuses nesting that true arcs disprove without losing valid admissions at the same allowance. See the [nesting witnesses and census comparison](docs/evidence/numerical-finite-arc-nesting.md).

- **Off-surface projections in the native surface fit.** Added from the [native surface fit evidence](docs/evidence/p6-native-surface-fit.md#files-not-recorded-with-no-work-cap); it adds to 6.1 and replaces nothing. An edge sample off its surface by more than the projection tolerance costs two Newton runs, 56 to 70 enclosing samples. The runs can return different last digits. Without a work cap both 00007512 and 00009206 time out at 300 s (52 and 3,754 MiB at head). Main finishes in 0.18 s at 21 MiB and 113 s at 537 MiB respectively. Earlier uncapped runs with the fix took 1,509 s for 00007512 and passed 3,600 s for 00009206. Done when: both files open within the census deadline with no work cap, under a stated rule for what such a projection returns, and the census controls lose nothing.

- **Memory of the late native admission stages.** Added from the [native surface fit evidence](docs/evidence/p6-native-surface-fit.md#files-not-recorded-with-no-work-cap); it adds to 6.1 and replaces nothing. Without a work cap the job's 4,500,000 KiB address-space limit stops 00000623 and 00004332 after 79 and 78 s. Sharing plus the clamp also hits this limit. With 12,000,000 KiB of address space they finish in 207 and 205 s at head, peaking at 5,653 and 5,654 MiB resident, below the P1 guard of 6,144 MiB. Each builds 9 of 898 bodies; main builds 2 in 53 s at 808 and 807 MiB. Done when: both files open within 4,500,000 KiB of address space with no work cap.

- **Span polynomials of large spline surfaces.** Added from the [native surface fit evidence](docs/evidence/p6-native-surface-fit.md#files-not-recorded-with-no-work-cap); it adds to 6.1 and replaces nothing. Without a work cap 00002175 builds its one body in 235 s in the six-file rerun at `615068df7`; a previous loaded run stopped it at 300 s. Main refuses the body at curve fit after 3.5 s. A stack profile of 75 samples puts 72% of the run in `BSplineSurface::span_polynomials` for one surface of 2,470 spans, reached when the native surface is compiled, and 19% in exact reads of spans that binary64 loses. Done when: the file opens within half the census deadline with no work cap, from the same span polynomials.

**6.2 Freeform cuts, joins and fillets**

- **P2 Agreed case sets from SolidCraft's collections.** Also serves 6.3, 6.4 and 6.9. The [SSI corpus baseline](docs/evidence/p2-ssi-corpus.md) records the runner's scores for Catallax main. Propose an agreed list for 6.3 from solidcore's 370 fillet and chamfer cases and 72 shell cases, with our own expected values, and propose the 100 SolidCraft extent test names as the 6.9 list. Done when: the SSI corpus scores answered, refused and wrong per pair for Catallax main, and the proposed 6.3 and 6.9 lists are written in the roadmap evidence for the owner to agree. The [proposed case lists](docs/evidence/p2-case-lists.md) hold those lists and the fillets on spline faces for 6.2; the owner has not agreed them yet. The owner agreed these lists as proposed on 10 December 2026.
- **P7 Tracer fixes from solidcore's fork port.** Take WR-76 (tangent curves traced once) and WR-80 (no reversal of empty traces) first, then WR-74, WR-75, WR-77 and WR-79, into catallax-trace as candidate sources only. Check the fork's licence first. Done when: SSI corpus refusals drop, each of the six parts SMLib builds and Catallax refuses gets past the tracer or names a non-tracer cause, and no exact answer changes.
  The [tracer evidence](docs/evidence/p7-tracer-fixes.md) records the fork's licence check, the six fixes as switches on the tracer and the scores. None of the 32 corpus refusals starts in the tracer, so tracer fixes cannot lower that count. The owner accepted this result as done for P7: the tracer's candidates pass 57 of the 65 corpus pairs it traces, up from 35, no exact answer changes, and Catallax's callers stay on the default switches. Five of the six parts were rebuilt and each names a cause outside the tracer. ABC 00000173 was not rebuilt here, because its chain needs the private census source and the comparison tools. The evidence cites its checkpoint 3 refusal, `boolean.no-rational-point`, which is raised in catallax-boolean's point construction and calls no tracer. The refusal drop moves to the next item.
  The [tracer evidence](docs/evidence/p7-tracer-fixes.md) records the fork's licence check, the six fixes as switches on the tracer and the scores. The owner accepted this result as done for P7: the tracer's candidates pass 57 of the 65 corpus pairs it traces, up from 35, no exact answer changes, and Catallax's callers stay on the default switches. Five of the six parts were rebuilt and each names a cause outside the tracer. ABC 00000173 was not rebuilt here, because its chain needs the private census source and the comparison tools. The evidence cites its checkpoint 3 refusal, `boolean.no-rational-point`, which is raised in catallax-boolean's point construction and calls no tracer. The refusal drop moves to the next item.
- **Exact contact proof in the section and pair searches.** Added after P7. Prove the touch points, tiny loops and tangent curves that the P7 candidates propose, in the exact cell search and the spline pair search of catallax-shapes, so that a caller can switch the P7 fixes on. Done when: SSI corpus refusals drop and no exact answer changes.
  [First pair-search fix and corpus replay](docs/evidence/p7-tracer-fixes.md#exact-contact-proof-follow-up).
  [Shared straight border and corpus replay](docs/evidence/p7-tracer-fixes.md#shared-straight-border-follow-up).
- **Rational chart covers that do not grow with the distance from the origin.** Added from the [chart cover evidence](docs/evidence/p7-tracer-fixes.md#chart-cover-of-a-moved-face); it adds to 6.2 and replaces nothing. Chart admission cuts a rational face finer the farther it sits from the origin. Done when: a shifted rational face gets the chart count it has at the origin, no measurement that built before refuses, and the rounded STEP and edit work checks do not rise.
- P3 under 6.3 also covers the later edits in the phase 2 chains.

**6.3 Edge and wall features**

- **P3 Edits after a fitted fillet.** Use tolerant constructions per operation. Slice 1: a Boolean with a tolerant participant against exact tools (boss, cut, linear and circular pattern of a cut), solved against the round's definition with the fitted band's certified bound as slack, and new edge tolerances set to proved bounds. Slice 2: a rolling-ball fillet and a chamfer on a numerical source, such as a second fillet. Done when: on the owner's pocket part with its rim rounded by the rolling ball, a boss, a cut, a pattern of the cut, a second fillet and a chamfer each build as numerical bodies within the stated tolerance and keep face names. Each writes checked STEP that OpenCASCADE reads without healing, and SolidDraft no longer shows Coming soon for them.
- **P6 Fillet and chamfer corners from the corner event model.** Build exact chamfer corners (mitre and facet by sign tests, crossing ends) and the ball corner as one rational patch. Refusals name the largest size that builds, and fold and room checks are exact predicates. Use solidcore's generic blend as the design, not SmFilletCorner.cpp. Done when: the agreed corner cases from P2 (three equal rounds at a block corner, a mixed-convexity chamfer triple, a four-chamfer facet, crossing chamfer ends) build exactly and pass raw OpenCASCADE import. Each remaining corner refusal names a size, and SolidDraft chamfer corners stop refusing.
- **P9 Certified offsets, then shell on spline faces.** Build the certified offset net with exact Bernstein bounds, the regularity certificate with an enclosed radius and the tube fold test, then shell and offset on spline faces. Done when: a generated set of spline faces offsets within the stated tolerance with a whole-face bound, and the agreed shell cases with a spline face and an oblique cylinder build as checked solids. First batch: [certified spline offset for one sheet](docs/SURFACE-BODIES.md#certified-spline-offset).

**6.4 Features that meet at an angle**

- **P5 Holes and countersinks that meet at an angle.** Factor degenerate quadric pairs through the pencil, such as equal cylinders with meeting axes and a cone and cylinder sharing an inscribed sphere, giving exact conics. Done when: the meeting non-coaxial cone and cylinder pairs in SolidDraft's countersink scenario build exactly instead of refusing with intersect.traced-pair-required, the equal-radius crossing cylinders build, and the SSI corpus quadric rows lose no answer.

**6.5 Pipes, springs and threads**

- **P15 Exact sweep net along line-and-arc paths and a screw sweep for the P8 spring and threaded boss in 6.5.** P15 is done when curved and spline profiles sweep in SolidDraft and both parts build.
- **P15 follow-up: the spring through the plate.** The screw sweep and the P8 thread on its boss build ([evidence](docs/evidence/p15-screw-sweep.md)). The last union of P8 does not: the plate's top face cuts 16 wall patches of the spring at an angle, along implicit curves on rational patches of degree 2 by 2. At 0.01 mm the intersect stage of that union completes in 78M work. The imprint stage then exhausts the fixed 4096-cell sampling allowance on the plate's top face; with the allowance raised in a scratch build one cell of that face took 43M work and 14 s, and the next reserved more than 1.8G work in a two-equation solve. Done when: the whole P8 recipe and its edit (spring rise 15 to 17.5) build and admit inside the application allowance.
  [Spring junction evidence](docs/evidence/p15-spring-junction.md): the whole recipe builds and admits in 82M work and its edit in 87M, at 0.01 mm on one thread.
- **P15 follow-up: properties of screw-swept walls.** Property integration has a fast path only for walls whose weights depend on the profile parameter alone. A screw-swept wall has weights in both parameters, and properties of the P8 thread (288 wall faces) or of the threaded boss exhaust a 400M allowance after about two minutes. Display takes 143M work for the thread and 68M for the threaded boss. Done when: properties of the P8 thread and of the threaded boss return inside the 100M request allowance, and display of the thread fits it too.
  [Screw wall evidence](docs/evidence/p15-spring-junction.md#properties-of-screw-walls): properties of the thread return in 20M work at the default accuracy, and of the threaded boss in 23M at 1e-9. The two parts below are open.
- **P15 follow-up: properties and display of the finished P8.** Added from the screw wall evidence; it adds to the line above and replaces nothing. At the default accuracy of 1e-12 the centroid of the threaded boss still exhausts 100M: the boss wall is a cylinder face bounded by about 150 wall rows, and every refinement integrates each row again, at 128 bits in the end. Display of the thread alone still takes 143M, and certified display of the whole part exhausts 400M. Properties of the whole part refuse, because a wall patch cut by the plate is no whole patch. Area requests below binary64's rounding floor can exhaust their allowance refining panels. The ball integrator uses one panel depth for every face. Done when: properties at the default accuracy and certified display each fit the 100M request allowance for the thread, the threaded boss and the whole part. Met on 29 December 2026: the whole part takes 94.2M for [properties](docs/evidence/p15-trimmed-patch-properties.md#the-whole-part-fits-100m) and 89.7M for [display](docs/evidence/p15-spring-junction.md#display-of-the-whole-part).
- **P15 follow-up: bounds kept through the graph pass.** Added from the spring junction evidence; it adds to the lines above and replaces nothing. The box filters that prune section arcs and face pairs compute the bounds of unchanged curves and faces again in every search, outside the charged work. Done when: the graph pass keeps each curve's and each face's bounds, found or not, for its duration, with P8's answers and charged work unchanged.

**6.6 Measure and check**

- **P10 Inertia of fitted blends.** Adapt the certified mass and moment enclosure for bodies with fitted rolling-envelope bands, adding the fitted carrier's stated bound as slack. P10 is done when the kernel reports inertia enclosures for both the crossing-cylinder ring fillet and the P5 housing fixture, and SolidDraft shows inertia for both bodies.
- **P11 Clash with no unresolved pairs.** Run staged contact proofs before the overlap Boolean for flush planar contact, pin in bore, tenon in window, and a boundary point strictly inside the other solid. Show the report in SolidDraft's interference panel and list any unresolved pairs with their causes. P11 is done when the panel reports results for the 78-pair test assembly and either no pair remains unresolved outside the stated tolerance or the panel shows the cause for each unresolved pair.

**6.7 Direct edits**

- **P13 Direct edits in the app, with Delete Face by extending neighbours.** Done when: SolidDraft deletes, moves, offsets and replaces the intended faces on imported STEP parts and heals the result where needed.

**6.8 Guided lofts**

- **P16 Guided lofts by certified station refinement, with a section matching proposal.** Done when: the agreed valid lofts build with and without rails.

**6.9 More extrusion options**

- **P17 Up to any curved face, and taper corner rules.** Done when: both operations build on the agreed analytic and spline examples from the P2 list.

**6.10 Surface tools**

- **P12 Least-squares curve fitting and refit to a tolerance.** Adapt solidcore's curve fitting. Also serves 6.1. Done when: a generated set of point sets fits within the stated tolerance without refusing possible geometry, and curve-fit census blockers drop.
  [P12 evidence](docs/evidence/p12-curve-fit.md): the SMLib least-squares fit is ported and fits a generated set within each tolerance. Loosely written knots now read as their curves, admitting 8 bodies the curve fit refused without a work cap. The larger edge-sample fix waits for a faster native surface fit (6.1); the fair sharing it also needed has shipped.
  The edge-sample clamp landed in this PR with the [faster native surface fit](docs/evidence/p6-native-surface-fit.md).
- **P19 Split and imprint as user operations, and exact surface extension.** Done when: each tool builds and edits the agreed surface examples. First batch: [imprint and split recipe steps](docs/RECIPE.md#423-imprint) and an [exact sheet extension](docs/evidence/p19-imprint-split-extension.md#exact-sheet-extension-measured), since removed with the separate spline sheet.

**6.11 More exchange formats**

- **P18 IGES spline faces and open shells, face colours and layers.** Done when: the exchange cases keep the intended structure, colours and geometry. [P18 evidence](docs/evidence/p18-iges-exchange.md): the exchange cases are the seven IGES import cases from SolidCraft's kernel case collection. Five of the seven build exactly and keep their structure, colours and geometry through IGES export. Strict reading still refuses cases 3806 and 3845: the dome's generating arc carries binary noise, and the box's trim pieces miss by a 0.01 mm gap. Under an explicit, recorded repair policy, 3806 opens as a spherical cap with one shared rim and 3845 as the 10 x 20 x 30 box of volume 6000, and OpenCASCADE reads both STEP exports as valid closed solids. Whether that route meets the done-when line for those two is the owner's call. IGES groups and subfigures read as separate bodies or as products and occurrences, and body names and face colours and layers round-trip in IGES; face colours and layers also round-trip in STEP.

**6.12 Drawings of any part**

- **P14 Drawings that always come out.** Use three-valued visibility and a per-body fallback. Done when: the agreed analytic and freeform parts produce drawings, exact where proved and marked approximate elsewhere, with no whole-view refusal.
- **P14 follow-up: crossing pipes views.** The P0 crossing pipes' top and right views still refuse on the work limit. Add a cheaper piece classifier, or a budgeted fallback that marks the remaining pieces uncertain instead of refusing.

**6.13 Rare tools**

- **P20 Variable fillets on curved edges and G2 sections.** Done when: each works on the agreed cases through the app.
  [P20 evidence](docs/evidence/p20-variable-g2-fillets.md): the kernel half. Fitted variable and G2 strips on one open curved, concave or oblique-ended edge, and fitted G2 rings round a hole's rim or a boss's root, with OpenCASCADE volumes against closed forms. Two agreed cases still refuse while the source is embedded, and the corner and setback cases need G2 corner patches.
  The third batch embeds the two bodies that refused, cuts a strip by a tangent wall, and closes three strips at a corner of plane faces square to each other with a fitted G2 patch, for `fillet_g2` and for `fillet` with a curvature corner and setback. It covers nine of the twenty agreed seam, corner and setback cases: the two seam bodies, the bar, pocket and two box corners, and the three setback refusals. Not yet met: the corner beside a cylinder, the oblique corner, the four-edge and five-edge apex corners, the mixed corner, the rolling-ball bar corner beside a tangent wall, the two Booleans outside a setback, the two corners with SolidCraft's reduce and taper fit options, which have no recipe field, a fixture with solver residues for the squareness rule, the block-and-rod rim, several patches in one operation, and strips that run into patches at both ends. The evidence page lists each case by name.
- **P21 General bend and twist (decision D2).** Lift the planar-face limit with a refit of every face and edge under the deformation map, with the error enclosed and tolerances grown only to proved bounds. Adapt solidcore's deform code with attribution; the outcome is numerical. Done when: the app bends or twists any body, as general input rather than a first build, meeting the COVERAGE C12 bar.
  [P21 evidence](docs/evidence/p21-bend-twist.md): the kernel half. Bend and twist take analytic, spline and already numerical bodies. Each refitted face and edge carries a proved bound on its distance from the exact warp, and each edge tolerance is a proved bound. The SolidDraft half is a separate task.
- **P21 follow-up: numerical sweeps beside embedded sources.** See the current limit in [Numerical STEP output](docs/VERIFY-INTERFACE.md#numerical-step-output). Done when: such a recipe builds through sweep admission in the plain, seamed and explicit request forms.

**6.14 Selected follow-ups**

Decision D6 counts as the checkpoint 5 selection. The criteria below supply the acceptance lines for step 6.14. Record the corresponding line when work starts on each idea.

- **A. Far-side hole stages and callouts.** Edit a two-stage counterbore plus spotface and a stack with a far-side countersink. Check that the core diameter, end identity and modified face roles hold after reopening the part and after STEP export. The drawing callout comes from the authored stack.
- **B. Two-direction grid pattern.** Use a single feature as the seed and copy it across the grid. Save a 3 by 4 hole grid, omit a corner and change one spacing. Every surviving instance reference holds. Complete grids for the slot, pocket and section-recess fixtures also build.
- **C. Slot and profile-cut presets.** Use straight sections only. Build a mounting slot, an edge-open rectangular recess, separate rounded-U and half-round blind slots, and a recess in cylindrical stock. Depth and stop edits keep face roles stable, and the recognizer identifies the cuts in exported STEP.

## Phase 7: assemblies, scene parts and robotics

Build for machinists and suppliers, hobbyists and 3D printing, robotics and simulation, and scripted or CI workflows. Finish assembly depth before robot export, then add the simulation link.

| Step | Work | Done when |
| --- | --- | --- |
| 7.1 STEP assemblies | Import and export whole assemblies. | The assembly round trip preserves structure. |
| 7.2 Assembly mass | Compute assembly mass properties. | The result combines part properties in the correct frame. |
| 7.3 Subassemblies and mates | Support rigid and flexible subassemblies and more than 128 parts. | Both subassembly modes and mates work on the public 200-part test assembly. |
| 7.4 Configurations | Apply configurations in every assembly tool. | Each tool uses the selected configuration. |
| 7.5 Part operations | Replace, mirror and pattern parts. | The operations work through the app and its assistant. |
| 7.6 Bill of materials | Include subassembly levels, part numbers and CSV export. | The displayed and exported bills agree on the agreed assembly. |
| 7.7 Assembly cuts and holes | Cut across parts and add a hole series. | The three-plate stack shows the right result in each configuration and drawing. Parts shared by other assemblies keep their existing geometry by default. |
| 7.8 In-context references | Let part sketches reference other parts and assembly geometry. | References link by default, the app names mates that may break them, and the user can delink in one click. |
| 7.9 Assembly views | Show edges in assemblies and compute exact hidden lines in drawings. | The viewer and drawings show the checked edges on the test assemblies. |
| 7.10 Scene parts | Convert closed meshes to solids, fit editable faces, then add materials, textures and compressed glTF. Also read USD BrepArray solids despite their absence in a survey of 981 public USD files. | Scene solids support mechanical queries and edits, USD follows references and payloads and respects subdivision defaults, and import names everything it skips. |
| 7.11 Robot export | Export one model to URDF, MJCF, SDF and the USD SimReady profile. | The robot arm and gripper export with separate collision shapes per link and mass in the right frame. Checks catch startup overlap, bad inertia and unit errors. Closed loops use SDF or MJCF joints. |
| 7.12 Simulation round trip | Store simulator values on links and joints with stable IDs, and add a live link. | Values survive re-export and read back from edited URDF or MJCF. The live link uses those same IDs. |
| 7.13 Assembly speed, if needed | Use the phase 5 measurements to decide whether assemblies need their own speed step. | Either the measured assemblies do not need it, or a dedicated run shows the gain and preserves the checked answers. |

For 7.7, ask where the result goes when the user creates the feature. A plain cut defaults to this assembly configuration. A hole series defaults to real holes in each part, with an override. When another assembly uses a part, default to a new part configuration, name the other uses, and offer to write anyway or save a copy. Use ISO 273 clearance classes and 6H tapped tolerances; let the user adjust them. Do not insert bolts. Kernel cuts need stable new face names, and wider references need stable edge names.

An assembly interference command is out of scope unless the kernel clash work makes it cheap to add. Kernel clash and robot export overlap checks still matter.

### Opening every STEP file

Every STEP file has to open, exact or not. A file counts when it opens with every body, draws, saves, reopens and takes commands. How many bodies are exact is reported beside each count and is never the goal.

The test files are three sets: 422 public files made with Claude 3D Builds (the 3D Builds set), the 3,000 frozen census files and the public assembly files. The repository does not store other people's files, so add each set's list with hashes before measuring it. Counts in steps 7.14 to 7.16 and 7.18 are at 20 million work units, and no shape changes without a record.

| Step | Work | Done when |
| --- | --- | --- |
| 7.14 A tolerant part first | Open every body as a solid with a stated tolerance before any exact proof spends the allowance. Then make it exact where the file allows: rounded last digits, every curve and surface the kernel already has, and edges taken from the two faces that meet there. | Every body of every file in the three sets opens as a solid, saves and reopens. |
| 7.15 Commands on tolerant parts | Run hole, cut, extrude, fillet, chamfer, shell, draft, mirror, pattern, split, measure, feature finder, STL, IGES and 3D PDF on tolerant bodies. A tolerant part takes every command, and each result states its measured tolerance. Measure volume from the faces. | Every 3D Builds file with a flat face takes a hole that stays valid after save and reopen. Each command runs, or refuses only for a geometric reason that would also stop it on an exact part. No shown volume is off by more than 0.1%. |
| 7.16 Draw every tolerant part | Draw every face of a tolerant body from its own surface and trims. Opening a file does not use up the allowance for drawing it. | Every body in the three sets draws with no missing or folded face, as a closed mesh within its stated distance of the faces. |
| 7.17 Memory and time | Replace the face-pair proofs that run for minutes with better methods. Keep the file's evidence once, not once per body. | Every file in the 3D Builds set opens and draws in SolidDraft within 10 s and 2 GB on the timing system. |
| 7.18 Stated tolerance | Measure the largest gap along every edge of a tolerant body and show it on the part. The user can ask for a proof of it, which is never a condition for opening or editing. | Every body that is not exact shows its measured tolerance, also after save and reopen. A tolerance above the uncertainty the file states is reported with its cause. |
| 7.19 Open what others open | Run the three sets through SolidDraft and OpenCASCADE, and fix the cause of every difference. | No file that OpenCASCADE opens whole with the right volume fails to count in SolidDraft. |
| 7.20 A public import score | One script gives each file a point for each of: opens with every body, has the right shape by an outside check, draws, states its tolerance, takes a hole and stays valid, and survives save and reopen. | The script and the file lists are public, the results for the three sets are recorded, and every file without full marks is listed with its cause. |

### Where phase 7 stands

State on main on 29 Dec 2026. Steps 7.1 to 7.13 are done, with the limits named below. Steps 7.14 to 7.20 are open, so phase 7 stays open. Kernel figures come from this repository. Application figures come from SolidDraft, which pins Catallax `3d8a779e6`, older than the newest kernel work.

TODO(0.9.0): update this date and the pin at the freeze. Source: SolidDraft `docs/needs-catallax.md` at the release commit.

Tests and limits for 7.1 to 7.13 are in SolidDraft's [assembly, scene and robotics record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md).

| Step | State | Evidence |
| --- | --- | --- |
| 7.1 STEP assemblies | Done. A mirrored or scaled copy is left out and named. Assembly PMI is not read. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.2 Assembly mass | Done. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.3 Subassemblies and mates | Done. Forming a sub-assembly from parts inside another one is not built. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md), [201-part scenario](https://github.com/BohnBawerick/soliddraft/blob/main/ci/scenarios/assembly-200.json) |
| 7.4 Configurations | Done. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.5 Part operations | Done. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.6 Bill of materials | Done. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.7 Assembly cuts and holes | Done. A hole series does not write into parts inside sub-assemblies. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.8 In-context references | Done. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.9 Assembly views | Done. Parts within a tolerance are hidden by their meshes and marked approximate. Some strokes of turned parts stay undecided. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md), [kernel evidence](docs/evidence/p7-assembly-views.md) |
| 7.10 Scene parts | Done. Free-form areas of a mesh stay flat, subdivision meshes are read as flat facets, and no `BrepArray` written by another program was tested. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md), [kernel evidence](docs/evidence/p7-scene-solids.md) |
| 7.11 Robot export | Done. MuJoCo, urdfdom, libsdformat and two USD validators read the files. No simulator ran the robot under control. | [outside readers](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md#robot-files-read-by-other-programs) |
| 7.12 Simulation round trip | Done. SDF and OpenUSD files are written but not read back. No running simulator was connected to the live link. | [record](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/p7-assemblies.md) |
| 7.13 Assembly speed | Done. A clash check of 201 parts fell from 15 s to 226 ms. A drawing with hidden lines still takes 4 to 18 s. | [measured speed](https://github.com/BohnBawerick/soliddraft/blob/main/docs/assemblies.md#measured-speed) |
| 7.14 A tolerant part first | Open. The kernel opens every body of the 422 3D Builds files, 822 checked census files and 12 assembly files with a body. SolidDraft opens 420 of 422, 289 of 304 census files and 12 of 12, and reopens 420, 293 and 12. The whole census is not measured. | [every body opens](docs/evidence/open-every-body.md), [open first](docs/evidence/open-then-prove.md), [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.15 Commands on tolerant parts | Open. The kernel runs Booleans, holes, fillets, chamfers, shells, offsets, mirrors, patterns and flat-face moves, and weighs an opened solid over its faces with a stated error. Split, thicken and draft refuse. SolidDraft runs extrude, cut, hole, fillet, chamfer, pattern, mirror, shell and offset, and does not yet use the new weight. SolidDraft's test hole comes out right on 408 of 415 3D Builds files. | [steps after a part that is not exact](docs/RECIPE.md#4183-steps-after-a-part-that-is-not-exact), [one weight](docs/evidence/one-weight.md), [application test](https://github.com/BohnBawerick/soliddraft/blob/main/crates/soliddraft-app/tests/tolerant_steps.rs), [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.16 Draw every tolerant part | Open. SolidDraft draws 420 of 422, 290 of 304 and 12 of 12. | [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.17 Memory and time | Open. 353 of 422, 218 of 304 and 12 of 12 files open and draw within 10 s and 2 GB, measured on GitHub machines and not on the timing system. | [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.18 Stated tolerance | Open, mostly done. SolidDraft shows the largest gap with its place and cause, also after save and reopen. A wider gap than the file allows itself is stated on no 3D Builds file, 2 census files and 4 assembly files. | [application test](https://github.com/BohnBawerick/soliddraft/blob/main/crates/soliddraft-app/tests/stated_tolerance.rs), [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.19 Open what others open | Open. The shape agrees with OpenCASCADE on 419 of 422, 283 of 300 and 11 of 12. | [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |
| 7.20 A public import score | Open. The script and file lists are public. Full marks: 415 of 422, 264 of 304 and 10 of 12. Only 305 of the 3,000 census files have run. | [script](https://github.com/BohnBawerick/soliddraft/blob/main/ci/step_score.py), [file lists](https://github.com/BohnBawerick/soliddraft/blob/main/ci/step-sets), [score](https://github.com/BohnBawerick/soliddraft/blob/main/docs/evidence/step-score.md) |

TODO(0.9.0): the SolidDraft figures in 7.14 to 7.20 change with the next engine pin and with the whole census run. Source: SolidDraft `docs/evidence/step-score.md` at the release commit, written by `ci/step_score.py report`.

TODO(0.9.0): the command and drawing states in 7.15 and 7.16 change if more of that work lands before the freeze. Source: [RECIPE.md section 4.18.3](docs/RECIPE.md#4183-steps-after-a-part-that-is-not-exact) and the evidence page of each merge.

Landed on main so far in the kernel:

- At 20 million work units, every body that the file declares solid opens as one on all 422 files in the 3D Builds set, all 822 checked census files and all 12 public assembly files that hold a body ([every body opens](docs/evidence/open-every-body.md)).
- Opening 1,279 files, the 422 and 857 census files, takes 78 s in all where it took 1,473 s, and no file takes over 10 s. 7 bodies stay loose surfaces, all in one file ([open first, prove when asked](docs/evidence/open-then-prove.md)).
- 939 of those 1,279 files import with every solid exact when a recipe asks, up from 675. Opening alone proves a solid only where that takes little ([open first, prove when asked](docs/evidence/open-then-prove.md#what-is-exact-and-when)).
- Every closed solid has a volume, area, centre and inertia with a stated error. Of 1,285 solids in the 422 files all but two are weighed ([one weight](docs/evidence/one-weight.md)).
- Of the 422 files, 420 take a slot cut through the part, 417 a boss, 418 a mirrored copy and 413 a row of three ([steps on tolerant parts](docs/evidence/tolerant-parts.md)). Fillets build on 1,032 of 1,092 tries and chamfers on 975 of 1,014 ([strips](docs/evidence/tolerant-blends.md)).
- A flat face of those files moves 0.1 mm out or in on 3,619 of 4,194 tries ([moving a flat face](docs/evidence/move-flat-face.md)).

TODO(0.9.0): these counts change if import or step work lands before the freeze. Source: the evidence page each line links, or the new page of that merge.

These counts are from the kernel alone. The table above gives what SolidDraft does.

### Carried from phase 6

These phase 6 results carry into phase 7 as known limits, by the [closing decisions](#decided-for-the-phase-6-close-owner-17-and-18-dec-2026). Since then the whole P8 part is cured, and 16 of the 17 normal-read misses.

- **Strict raw STEP score.** D1's goal: checked solids that pass OpenCASCADE's raw builder check on at least 2,030 of the 2,706 reference files. Catallax stood at 1,128 in the [0.8.0 census](docs/evidence/v0.8.0-comparison.md), 902 short. The census has not run again.
- **The 17 remaining normal-read misses.** All 17 passed the normal read on 29 December 2026 ([results](docs/evidence/p6-normal-read-parity.md#the-17-files-on-29-december-2026)). On main `c1ff99d88` of 30 December 16 passed, and 00005604 had 24 of its 25 solids valid ([cause](docs/evidence/p6-normal-read-parity.md#again-on-30-december-2026)). The later work on poles reports 25 of 25 for it ([state](docs/evidence/p6-normal-read-parity.md#with-the-work-on-poles-exports-and-weights)). The 17 have not run together since, and the census has not been counted again.
- **The whole P8 part.** Cured: since 29 December 2026 its [properties](docs/evidence/p15-trimmed-patch-properties.md#the-whole-part-fits-100m) at the default accuracy take 94.2M and its certified [display](docs/evidence/p15-spring-junction.md#display-of-the-whole-part) 89.7M, each inside the 100M allowance.
- **The P8 recount.** 6.2's third phase-2 edit chain builds and takes its edit inside the allowance. Its scoreboard recount, which also displays the whole part, is still to be run.

TODO(0.9.0): replace any carried figure measured again before the freeze. Source: `docs/evidence/p15-trimmed-patch-properties.md` for the P8 part, `docs/evidence/p6-normal-read-parity.md` or the page of a new run for the census.

## Phase 8: make it, move it, show it

Let agents and users build a part with one program, add sheet metal and plastic part tools, drive assemblies on their real mates and hand the motion to Blender, then add freeform shapes and signed Windows downloads. The ten steps fall into four groups: agents and libraries (8.1 and 8.2), fabrication (8.3 and 8.4), motion and media (8.5 to 8.8), and freeform and release (8.9 and 8.10).

| Step | Work | Done when |
| --- | --- | --- |
| 8.1 Code mode | Build or edit a part with one TypeScript program run in a sandboxed engine inside the app, on desktop and in the browser build. The engine is QuickJS-class, with no network and no file access. Every command-layer verb is a typed function, with declarations generated from the command list. Editing the script rebuilds the tree, and editing a dimension in the app updates the script. Scripts select faces and edges by meaning through persistent names and queries, such as the top face of a named feature or every edge of a named hole. Each run executes on a scratch copy first and changes the part only when it runs clean. It returns volume, mass, clashes and a snapshot. A part can be saved as a script. | CI fails when the generated declarations differ from the command list. The agreed test parts build from scripts on desktop and in the browser build, with the same volume and mass as the same parts built by commands. A failing run leaves the part unchanged. A script edit and an app dimension edit each show up in the other on the agreed parts. A query such as every edge of a named hole picks the same edges after an upstream edit. A part saved as a script reopens with its history and parameters. The sandbox tests show that a script reaches no network and no file. |
| 8.2 Standard part generators | Gears, pulleys, splined shafts, fasteners and bearings, written as 8.1 scripts with sizes as inputs. | Each generator builds the agreed size range as checked solids that export to STEP. Changing a size input rebuilds the part with no other edit. The agreed gear, pulley and spline pairs fit their mates without a clash. |
| 8.3 Sheet metal | Base and edge flanges, bends, reliefs and bend tables. Unfold to a flat pattern, export it to DXF and show it in drawings. | The agreed sheet metal parts build and edit through the app. Each flat pattern's size matches the bend table's allowances, the DXF reopens with the same outline and bend lines, and the drawing shows the flat pattern beside the formed part. |
| 8.4 Plastic part tools | Ribs, bosses, snap lips and draft from a parting plane. | The agreed moulded housing takes each feature through the app and exports a checked solid. The draft check reports every drafted face at or above the set angle away from the parting plane. |
| 8.5 Motion from mates | Drive a mate value over time. Parts follow the real constraints, and clashes are flagged. | On the agreed mechanisms, every mate holds at each sampled time. A run with a planted collision flags the clash with the right parts and time. |
| 8.6 Animated exploded views and cameras | Put exploded views and cameras on the same timeline as motion, building on the existing explode steps. | The test assembly plays its explode steps in order with a moving camera alongside its motion, and a saved timeline reopens unchanged. |
| 8.7 Export for Blender | Write one .glb (glTF 2.0) file that carries the motion, exploded steps and cameras as keyframes, with part names and colours. | Blender imports the test assembly and plays the motion without setup. Part names, colours, explode steps and cameras come through, and the file passes the Khronos glTF validator with no errors. |
| 8.8 Quick renders | Product images and a turntable or motion clip from the app, for when Blender is not needed. | The app renders a product image, a turntable and a motion clip of the test assembly with no other software installed. |
| 8.9 Freeform shapes | Push and pull a control cage into organic forms, finished as exact surfaces that fillet, cut and export like any other face. This is the largest step. | The agreed organic parts build from a cage, become exact spline faces, take a fillet and a cut, and export checked solids that OpenCASCADE's normal read accepts. |
| 8.10 Signed Windows downloads | Unsigned Windows installers already ship (SolidDraft 0.11.1, 20 Dec 2026). Add code signing. | The release workflow signs every Windows download, Windows reports a valid signature, and the signed installer installs and runs the app on a clean Windows system. |

8.1, 8.3, 8.4 and 8.9 can start at once. 8.2 needs 8.1. 8.5 to 8.7 need phase 7's mates (7.3).

Code mode follows SolidCraft's code mode, where an agent sends one program instead of one command per call. Scripts use TypeScript. Python is heavy to bundle, hard to sandbox and slow in the browser build. Lua has no types, agents rarely know Rhai, and OpenSCAD has no fillets or history. A desktop-only Python binding over the same typed commands may come later.

8.3 settles deferred idea H (sheet metal) from D6. For 8.7, FBX is not the target; it often loses the animation on import.

### On hold: finite element analysis (FEA)

FEA stays on hold until the owner gives the go-ahead. If approved, the checkpoint demonstrates and measures the agreed FEA result on the same part the kernel exports. Set the acceptance details before starting.

## Phase 9: make AI-made parts real

AI tools now write solid parts as STEP files. This phase opens those files as exact parts, checks them, says whether a shop can make them and produces the paperwork a shop needs. It also makes the part itself a text file that a person or an AI can read, change and compare.

| Step | Work | Done when |
| --- | --- | --- |
| 9.1 Files from AI tools | Open STEP files written by AI design tools as exact parts. Fix the causes in this order: a plain hex nut whose chamfered corners meet its flats in hyperbolas, the parts that open but refuse to display, then modelled threads. Add an agreed set of public files to the regular import tests. | The hex nut opens as one exact solid with the right volume. Every agreed file without modelled threads opens as an exact part and displays, and the agreed threaded parts then do the same. The tests report the exact, approximate and refused counts, starting from the first count of 33 exact, 239 approximate and 10 not opened among 282 files. |
| 9.2 Checks saved with a part | Write a limit once, such as "wall at least 2 mm", "pin clears by 0.2 mm" or "under 200 g", and save it with the part. Scripts hold check lines and the app shows a checks list. Both run again after every edit. Add the wall thickness measurement that this needs. | On the agreed parts and one assembly, an edit that breaks a limit turns that check red in the feature tree and in the script result, with the measured value, the limit and the place. Undoing the edit turns it green. Checks survive save and reopen, and a check that cannot be measured says so instead of passing. |
| 9.3 Shop pack for an imported part | Turn an imported part into a dimensioned drawing, a STEP file with tolerances and an inspection sheet. The hole finder and the questions about fits and tolerances work on parts with no feature history. | Each agreed 9.1 part gives a complete pack through the app. Every recognised hole has its size, depth and position on the drawing. The drawing, the STEP file and the inspection sheet carry the same tolerances, and the STEP file passes the NIST analyzer. A part that is still approximate has its sizes marked as measured. |
| 9.4 Can this be made | Check a part against a few rules for milling, turning, drilling, sheet and print, such as a corner too tight for the cutter, a hole too deep for its drill or a thread with no clearance. Every warning gives its reason. | Each rule has one agreed part that breaks it and one that does not. The first gives a warning that names the face, the measured size, the limit and the reason. The second gives none. The user can change a limit to suit their own machine. |
| 9.5 Open part text | Save a part as a short script with its sizes and checks, and treat that text as a file format. Publish the rules, a version line and test files that anyone can use. | The agreed parts and one part from each 8.2 generator save as text and reopen with the same steps, sizes, checks, volume and mass. The test files run in CI. Someone given only the published rules can write an agreed part that opens and has the right volume. |
| 9.6 See what changed | Compare two versions of a part by steps and by shape. List the changes in words, such as "bore 12 is now 12.5", "two holes moved 3 mm" and "14 g lighter", and show old and new in two colours. | On agreed pairs with planted changes, the list names every change and nothing else. Two copies of the same version show no change. A pair of imported parts with no steps still gets the shape comparison. |
| 9.7 Bench build sheets | Print an assembly as numbered steps with pictures, parts and tools, built on the exploded view steps. | The test assembly prints as a sheet set. Every part in the parts list appears in a step, and the quantities add up to the parts list. Changing a part or the step order updates the sheets. |

9.1 and 9.4 can start at once, except that 9.4's sheet rules wait for sheet metal (8.3). 9.2 needs code mode (8.1). 9.3 needs 9.1. 9.5 needs 8.1 and 8.2, and saves checks once 9.2 lands. 9.6 is best after 9.5. 9.7 needs the exploded view timeline (8.6).

9.2 comes early because 9.5, 10.4 and the [ultimate goal](#ultimate-goal-design-overnight) all use saved checks. 9.4 starts with few rules, since wrong advice is worse than none.

## Phase 10: work where the AI works

Let an AI assistant use SolidDraft on its own hosted computer, in the user's open app and inside the chat. Give everyone a free page that checks a part, and read the text that other AI tools write.

| Step | Work | Done when |
| --- | --- | --- |
| 10.1 SolidDraft on an AI's own computer | Package the command-line app so that an assistant can install it on the hosted computer it works on, with a short instruction sheet. Offer a short tool list built around running a script. Keep answers short and leave out the full import repair record unless asked. | On a clean hosted computer with no screen and no graphics card, an assistant installs the package, builds an agreed part, runs its checks and returns a drawing and a STEP file. The user installs nothing. The tool list and each answer stay inside size limits agreed before the step starts, and CI fails when one grows past its limit. |
| 10.2 A plugin for the open app | Let the user add SolidDraft to their assistant once, then ask it to change the part open on their screen. Use 10.1's tool list and short answers. | One install connects the assistant to the desktop app. The agreed requests change the open part on screen, each change is one undo step, and a failed request leaves the part unchanged. The plugin passes the assistant directory's own checks and is submitted for listing. |
| 10.3 A SolidDraft window in the chat | Show the part inside the chat with a small version of the browser app. The user turns it, clicks a face and says what to change. | In a supported chat, the agreed part appears and turns. A clicked face reaches the assistant under the same name the script uses, and the requested change shows in the window. A chat that cannot show the window gets a picture instead. |
| 10.4 Free check page | One web page takes a part from any tool and gives a plain verdict: solid or not, thin spots, clashes, real volume and what a shop will complain about. Nothing leaves the user's computer. | The agreed good and bad parts get the right verdicts, with the same numbers as the app. A network recording during a check shows that no part data leaves the browser, and the page still checks a part when the network is cut after it loads. |
| 10.5 Public kernel comparison | Add an adapter for a public kernel test set, so that Catallax gets an outside score beside other kernels. Run it privately first. | Two runs of the same version give the same score. Every case Catallax fails has a recorded cause, and the owner has the full result. Publish only on the owner's word. |
| 10.6 Read Partdown files with their steps | Partdown is a text format that describes a part as named sizes and steps. First add the four script tools it needs and ours lack: a turned cut, sketches on a tilted plane, keep only what is inside a shape, and overlapping shapes in one sketch. They help every script. The reader starts on the owner's word. | Each of the four tools builds its agreed parts from a script, on desktop and in the browser build, with the right volume. Then every agreed Partdown file opens as an editable feature tree whose volume is within 0.1% of its published volume, and changing a named size rebuilds it. The reader names any step it cannot read and never opens part of a file silently. |
| 10.7 Write Partdown files | Save a SolidDraft part as Partdown with its steps and sizes. Starts on the owner's word. | The agreed parts reopen through 10.6's reader with the same steps, sizes and volume, and open in another app that reads Partdown. The writer names any step the format cannot hold before it saves. |

10.5 can start at once. 10.1 and the four script tools in 10.6 need only code mode (8.1). 10.2 needs 10.1's tool list, and 10.3 needs 10.2. 10.4 needs 9.1, takes its thin spots from 9.2 and is better with 9.4's rules. 10.7 waits for 10.6. The 10.6 reader, 10.7 and publishing the 10.5 score each wait for the owner's word.

## Phase 11: prove that it works

Phases 9 and 10 answer whether a part is right and can be made. This phase answers whether it holds, first for one part, then for an assembly, and states how far each answer can be trusted.

| Step | Work | Done when |
| --- | --- | --- |
| 11.1 Strength of one part | Finite element analysis of a single part. **On hold** until the owner gives the go-ahead. | The [on-hold section](#on-hold-finite-element-analysis-fea) sets the terms. Its result is demonstrated and measured on the same part the kernel exports. |
| 11.2 Strength of an assembly | Carry loads between parts through joints, contact and bolts, including bolt preload. | An agreed bolted joint, a pinned joint and a contact case each match their known answer within the error limit agreed before the step starts. The loads across the joints balance the applied load. |
| 11.3 Try it | First answer "will it tip?" from weight, centre of mass and footprint. Then push, load and drop the assembly in an open physics engine. | The tipping angle of the agreed assembly matches a hand calculation. The agreed push, load and drop runs start from the app without setup, use its mates and masses, and match their known answers within the agreed limit. Every result lists its assumptions, such as friction, and is labelled a simulation. |
| 11.4 Checked against known answers | Collect published cases and parts measured on a bench, for strength and for motion. Show the error beside every result. | Every agreed case lists the known answer, our answer and the error, and CI runs the published cases. Each strength or motion result in the app states the error of the nearest checked case, or says that no checked case covers it. |

Of these, only the tipping answer in 11.3 can start at once after phase 7's assembly mass (7.2). The rest of 11.3 needs motion from mates (8.5) and the simulator link (7.12). 11.1 waits for the owner, and 11.2 waits for 11.1. 11.4 follows each of the others: agree its cases before 11.1, 11.2 or 11.3 starts, and add their results as they land. Its motion cases do not wait for 11.1.

## Ultimate goal: design overnight

Give SolidDraft a problem in the evening and review the designs in the morning. Today an engineer draws one design after another to see what works. Here the AI writes the limits, designs many answers, tests them, improves the best and explains its choices. The engineer reviews them all at the end. This is a goal and not a dated phase.

These must be true first:

- **Exact kernel.** Scripted parts build, cut, fillet and export as checked solids with no repair by hand (phases 6 to 8).
- **Assemblies and motion.** Mates hold and clashes are flagged while a mechanism moves (7.3 and 8.5).
- **Strength.** One part, then an assembly, with known errors (11.1, 11.2 and 11.4). This waits for the owner's go-ahead on FEA.
- **Manufacturing checks.** The app can say why a part cannot be made (9.4).
- **Saved checks.** A limit is written once and runs on every version (9.2).
- **Part text.** An AI can write, read and change whole parts and assemblies as scripts (8.1, 8.2 and 9.5).

Each step below is useful on its own.

| Step | Work | Done when |
| --- | --- | --- |
| G1 Write the problem down | The AI turns a problem in plain words into written requirements, loads, limits and assumptions. The person can correct the sheet before the run, or let the run start with the sheet as it is. | On the agreed problems, the sheet covers every requirement an engineer listed separately, and marks each value as given or assumed. A correction changes the checks that run. A run on an uncorrected sheet starts without waiting and marks the sheet "not confirmed", and the morning review shows that first. |
| G2 Many different concepts | The AI writes many concepts as scripts, both parts and assemblies. They differ in how they work, not only in size. | For each agreed problem, a run gives at least the agreed number of concepts that a reviewer calls different. Every concept opens as a normal part or assembly, or is recorded as failed. |
| G3 Judge every candidate | Run exact checks, cheapest first: valid solid, saved checks, clash and motion, can it be made, mass, strength. Keep a candidate that fails, with its reason. | Planted bad candidates each fail at the right check with the right reason, and planted good ones pass. Judging the same candidates again gives the same answers. No candidate disappears, and a check that could not run does not count as a pass. |
| G4 Improve the survivors | Optimise the sizes of the survivors and keep the best trade-offs, such as lighter against stiffer, inside a set limit of time and money. | On agreed problems with known trade-offs, the kept designs come within the agreed distance of the best ones. Every kept design passes all of G3 again. The run stops at its limit and still returns the best designs so far, with the time and money spent. |
| G5 The morning review | Show ranked designs side by side with drawings, what each is good and bad at, what was rejected and why, and every assumption. One click opens a design as a normal editable part or assembly. | A reviewer who did not see the run can trace every number to its check and every rejection to its reason. Each ranked design opens with its steps, sizes and checks, takes an edit and exports a checked solid. |
| G6 Proof | Run problems with a known best answer first. Then compare one real bracket and one small mechanism with an engineer's design. | The runs come within the agreed distance of the known best answers. The bracket and the mechanism meet the same requirements as the engineer's designs, and a published report compares mass, strength, making cost and hours spent, including where the engineer did better. |

G1 can start when 9.2 lands, and G2 when 9.5 lands. G3 can start with the checks that exist and add strength when it is ready. G4 needs G3, G5 needs G3 and is better with G4, and G6 needs all of them. Until strength lands, a run says that strength was not checked. G6's bracket needs 11.1 and its mechanism needs 11.2.

The main risk is a wrong requirement, because it gives a confident wrong design. The person may not have corrected the G1 sheet before the run, so the review first says when the sheet is "not confirmed" and repeats every assumption. An optimiser also finds the gaps in its checks, so a design that passes can still be wrong. A person signs off every result before anyone makes it.

## Working rules

- Keep PRs large enough to deliver useful work and use the fewest tests that prove it. Speed work is in scope. Show before-and-after work units and instruction counts for the cases a speed PR touches.
- Do not change exact answers, loosen a limit or tolerance to pass a case, or produce different bytes at another thread count. CI fails a changed exact answer, a new refusal of a case that built before, or a thread-count difference. It flags a work or instruction increase over 10% on an untouched case for review rather than failing it.
- A speed PR may change display meshes. They must stay closed, keep the proved distance bound, share identical edge points between adjoining faces and produce the same bytes at every thread count. List the test parts whose meshes changed.
- Ship each kernel feature in SolidDraft on desktop and in the browser within the same step. Either may come first. A step owns refusals of possible geometry in its scope. There is no separate refusal queue.
- Use census and checkpoint runs to find refusals. Do not publish nightly generated-recipe counts. Port SMLib code only when a step needs it, test it in Catallax and ship it through SolidDraft.

## Open decisions

- Decide where the parts library lives when its files are available. FEA remains on hold until the owner approves it.
- Agree the test parts, cases and limits for each step of phases 8 to 11 and the ultimate goal before it starts.
- The owner gives the word before the 10.5 score is published, before the 10.6 reader starts and before 10.7 starts.

### Decided for phase 6 (owner, 5 Dec 2026)

- **D1 STEP parity target.** Run the P1 census once now as the 6.1 starting point, independently of checkpoint 5. The target requires checked solids on at least 75% of the files OpenCASCADE heals to valid under the same protocol, with no loss against the frozen baseline. The owner confirms the count calculated from the census in P1.
- **D2 Bend and twist (C12).** Add general bend and twist to 6.13 (P21).
- **D3 Tangent contact (I4).** It is a real gap owned by 6.2 and 6.4, answered as cell-bounded touch points and tangent curves under the bounded-answer rule.
- **D4 Curve intersections (I5).** Curve against surface is a real gap owned by 6.10 (projection, imprint, up-to-face rays). Curve against curve stays method-only, because the sketch solver covers the 2D cases.
- **D5 Non-manifold bodies (S7).** No general non-manifold modelling in phase 6. P4's leave-out fix covers the 27 non-manifold census files. Import keeps the manifold part as a checked solid and publishes the rest as named surface bodies.
- **D6 Deferred feature ideas A to K (6.14).** E, G, I and J stay inside 6.3, 6.5 and 6.8 as their app halves. A (far-side hole stages and callouts), B (two-direction grid pattern) and C (slot and profile-cut presets) join 6.14. D and F wait for later, H (sheet metal) waits for a later phase, now step 8.3 (20 Dec 2026), and K is skipped.
- **D7 Taking code from solidcore.** Lanes may adapt solidcore and SolidCraft code under Apache-2.0 with attribution (licence text, NOTICE and THIRD-PARTY rows). Never take OpenCASCADE code.

### Decided for the phase 6 close (owner, 17 and 18 Dec 2026)

- **Scope (17 Dec).** Every phase 6 item gets done now, kernel and SolidDraft app alike, with nothing left undone.
- **Close on normal reads (17 Dec).** Phase 6 closes on normal-read parity with OpenCASCADE. The strict raw check stays a measured stress score, and its 2,030/2,706 goal moves to phase 7. P8 and P22 count as met under the normal read, with their strict raw part carried under D1.
- **The whole P8 part (17 Dec).** Its properties and display got a lane of their own rather than waiting for phase 7.
- **IGES repair route (17 Dec).** The explicit, opt-in repair route of [PR 876](https://github.com/BohnBawerick/catallax/pull/876) meets P18's done-when for cases 3806 and 3845.
- **The whole P8 part's limit (18 Dec).** Its properties at the default accuracy are recorded as a measured limit and carried to phase 7. Its display cost stays as it is, with no more work in phase 6, and carries with it, as does the P8 recount among the phase-2 edit chains.
- **Agreed case lists (18 Dec).** The owner agreed the offset curve list O1 to O7 and the mesh Boolean list M1 to M10 ([offset curves](docs/evidence/p6-offset-curves.md#the-examples), [mesh Booleans](docs/evidence/p6-mesh-booleans.md#agreed-cases)).

## Kernel maintenance

- **Run-ahead at one thread.** A request can finish when the thread count drops to one during a loop. The [run-ahead regression](crates/catallax-numbers/src/ahead.rs) keeps the only worker busy while the writer takes back unclaimed work. The [region cache regression](crates/catallax-boolean/src/region.rs) compares exact answers and work at different thread counts in its own process.
- To stress the original hang, prebuild with `cargo test --release -p catallax-boolean --lib --no-run`, then run `CATALLAX_THREADS=1 timeout 40s cargo test --release -p catallax-boolean --lib` 120 times. Use plain Cargo so the Boolean tests share a process.
- [Exact B-spline span construction measurements](docs/evidence/p6-span-polynomial-construction.md).

### Phase 6.2 addition: circular patch sections

- Prove the four tiny closed plane cuts of biquadratic paraboloids in the public SSI corpus. Keep the remaining patch-section refusals separate; see the [four-pose replay](docs/evidence/p7-tracer-fixes.md#tiny-circular-section-follow-up).

### Phase 6 addition: P20 kernel, fourth batch

- The [fourth-batch evidence](docs/evidence/p20-variable-g2-fillets.md#fourth-batch-corner-fans-and-setback-fits) updates the third batch's list of outstanding kernel cases. Application acceptance stays separate.

### Phase 6.6 and 6.12 follow-up

- [P11](docs/evidence/p11-clash-assembly.md): the pin in the fitted housing clears the bore after construction slack. Through-window proofs exclude blind pockets. Exact Boolean answers retain priority.
- [P14](docs/evidence/p14-hidden-line-views.md): both crossing-pipe views return a marked remainder at 100M. The P5 neck has a kernel cap. The rounded loft still needs a cut between fit nodes.
