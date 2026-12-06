# Catallax and SolidDraft roadmap

Catallax is the geometry kernel. SolidDraft is the CAD application. This is their shared plan after the v0.5.0 kernel and v0.8.0 app release. Edit the source copy in Catallax and copy it byte for byte to SolidDraft. The [previous roadmap and gap board](https://github.com/BohnBawerick/catallax/blob/main/docs/archive/ROADMAP-before-checkpoint-3.md) are historical records.

## Words we use

| Word | Meaning | Example |
| --- | --- | --- |
| Phase | Work that ends in one joint release after a checkpoint. | Phase 5 |
| Step | A numbered goal within a phase, with a done-when line. Measure it at the end. Independent steps can run in parallel. | 5.1 Profile everything |
| Task | One worker, one branch, one pull request. The worker carrying a task is its lane. | Cache display meshes per face |

A **checkpoint** is the measured report and the owner's review at the end of a phase, before release. A **coverage line** is one of 61 capabilities scored against OpenCASCADE and SMLib. Neither is a unit of work. Use phase, step and task instead of "stage", "item N", "job" or "milestone" for roadmap work. G numbers refer only to the historical gap board.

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

Give the built-in assistant access to `pmi_recognise`, `pmi_interview`, `pmi_answer`, `pmi_add`, `pmi_list` and `manufacturing_package`. Keep `soliddraft run` for headless use and `soliddraft mcp` for external clients. No separate Python API or PMI CLI is planned. A dedicated PMI assistant is deferred.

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

### Phase 6 additions (5 Dec 2026)

These items add to the steps above. None replaces a step or its done-when line. Every item keeps the working rules. Each kernel item that adapts solidcore code adds its THIRD-PARTY, NOTICE and manifest entries in the same PR.

**6.1 STEP import parity**

- **P1 Census baseline for 6.1.** Run Catallax main and OpenCASCADE 8.0.1 under the [STEP census protocol](#limits-and-measurement). Group refusals by first blocker. Use this run as the 6.1 baseline and apply the rule in D1 to calculate the checked-solid count. P1 is done when the census results are recorded and the owner confirms that count as the 6.1 target.
- **P4 STEP import quick fixes.** Leave out the named face and read again, join loops that touch at one vertex, extend a spline patch up to 5% past its knots, move a closed patch's seam, and fix orientation by shared-edge parity. SolidDraft shows left-out faces in the import panel. Done when: each fix has a small STEP fixture that refused before and now opens as a checked solid, or for the leave-out fix as a surface body naming each left-out face. Every file in D5's census cohort must meet its import requirements. The census controls lose nothing, and work on untouched cases does not rise over 10%.
- **P8 Swept and offset STEP surfaces.** Bound swept surfaces by their face, read axial circle extrusions as cylinders and revolved circles as ring tori, build exact offsets of analytic bases, and rebuild missing walls of shallow steps. Done when: census files whose first blocker is an unsupported swept or offset surface open as checked solids, with the count reported against the P1 census baseline.
- P12 under 6.10 also serves 6.1.

**6.2 Freeform cuts, joins and fillets**

- **P2 Agreed case sets from SolidCraft's collections.** Also serves 6.3, 6.4 and 6.9. Add a Catallax runner and scorer for SolidCraft's SSI corpus of 119 surface pairs (MIT OR Apache-2.0), run in moved, turned and scaled copies. Propose an agreed list for 6.3 from solidcore's 370 fillet and chamfer cases and 72 shell cases, with our own expected values, and propose the 100 SolidCraft extent test names as the 6.9 list. Done when: the SSI corpus scores answered, refused and wrong per pair for Catallax main, and the proposed 6.3 and 6.9 lists are written in the roadmap evidence for the owner to agree.
- **P7 Tracer fixes from solidcore's fork port.** Take WR-76 (tangent curves traced once) and WR-80 (no reversal of empty traces) first, then WR-74, WR-75, WR-77 and WR-79, into catallax-trace as candidate sources only. Check the fork's licence first. Done when: SSI corpus refusals drop, each of the six parts SMLib builds and Catallax refuses gets past the tracer or names a non-tracer cause, and no exact answer changes.
- P3 under 6.3 also covers the later edits in the phase 2 chains.

**6.3 Edge and wall features**

- **P3 Edits after a fitted fillet.** Use tolerant constructions per operation. Slice 1: a Boolean with a tolerant participant against exact tools (boss, cut, linear and circular pattern of a cut), solved against the round's definition with the fitted band's certified bound as slack, and new edge tolerances set to proved bounds. Slice 2: a rolling-ball fillet and a chamfer on a numerical source, such as a second fillet. Done when: on the owner's pocket part with its rim rounded by the rolling ball, a boss, a cut, a pattern of the cut, a second fillet and a chamfer each build as numerical bodies within the stated tolerance and keep face names. Each writes checked STEP that OpenCASCADE reads without healing, and SolidDraft no longer shows Coming soon for them.
- **P6 Fillet and chamfer corners from the corner event model.** Build exact chamfer corners (mitre and facet by sign tests, crossing ends) and the ball corner as one rational patch. Refusals name the largest size that builds, and fold and room checks are exact predicates. Use solidcore's generic blend as the design, not SmFilletCorner.cpp. Done when: the agreed corner cases from P2 (three equal rounds at a block corner, a mixed-convexity chamfer triple, a four-chamfer facet, crossing chamfer ends) build exactly and pass raw OpenCASCADE import. Each remaining corner refusal names a size, and SolidDraft chamfer corners stop refusing.
- **P9 Certified offsets, then shell on spline faces.** Build the certified offset net with exact Bernstein bounds, the regularity certificate with an enclosed radius and the tube fold test, then shell and offset on spline faces. Done when: a generated set of spline faces offsets within the stated tolerance with a whole-face bound, and the agreed shell cases with a spline face and an oblique cylinder build as checked solids.

**6.4 Features that meet at an angle**

- **P5 Holes and countersinks that meet at an angle.** Factor degenerate quadric pairs through the pencil, such as equal cylinders with meeting axes and a cone and cylinder sharing an inscribed sphere, giving exact conics. Done when: the meeting non-coaxial cone and cylinder pairs in SolidDraft's countersink scenario build exactly instead of refusing with intersect.traced-pair-required, the equal-radius crossing cylinders build, and the SSI corpus quadric rows lose no answer.

**6.5 Pipes, springs and threads**

- **P15 Exact sweep net along line-and-arc paths and a screw sweep for the P8 spring and threaded boss in 6.5.** P15 is done when curved and spline profiles sweep in SolidDraft and both parts build.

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
- **P19 Split and imprint as user operations, and exact surface extension.** Done when: each tool builds and edits the agreed surface examples.

**6.11 More exchange formats**

- **P18 IGES spline faces and open shells, face colours and layers.** Done when: the exchange cases keep the intended structure, colours and geometry.

**6.12 Drawings of any part**

- **P14 Drawings that always come out.** Use three-valued visibility and a per-body fallback. Done when: the agreed analytic and freeform parts produce drawings, exact where proved and marked approximate elsewhere, with no whole-view refusal.

**6.13 Rare tools**

- **P20 Variable fillets on curved edges and G2 sections.** Done when: each works on the agreed cases through the app.
- **P21 General bend and twist (decision D2).** Lift the planar-face limit with a refit of every face and edge under the deformation map, with the error enclosed and tolerances grown only to proved bounds. Adapt solidcore's deform code with attribution; the outcome is numerical. Done when: the app bends or twists any body, as general input rather than a first build, meeting the COVERAGE C12 bar.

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

## Phase 8: Windows and FEA

| Step | Work | Done when |
| --- | --- | --- |
| 8.1 Windows | Package SolidDraft for Windows and sign the downloads. | The signed packages install and run the app on Windows. |
| 8.2 Finite element analysis (FEA) | On hold until the owner gives the go-ahead. | If approved, the checkpoint demonstrates and measures the agreed FEA result on the same part the kernel exports. Set the acceptance details before starting. |

## Working rules

- Keep PRs large enough to deliver useful work and use the fewest tests that prove it. Speed work is in scope. Show before-and-after work units and instruction counts for the cases a speed PR touches.
- Do not change exact answers, loosen a limit or tolerance to pass a case, or produce different bytes at another thread count. CI fails a changed exact answer, a new refusal of a case that built before, or a thread-count difference. It flags a work or instruction increase over 10% on an untouched case for review rather than failing it.
- A speed PR may change display meshes. They must stay closed, keep the proved distance bound, share identical edge points between adjoining faces and produce the same bytes at every thread count. List the test parts whose meshes changed.
- Ship each kernel feature in SolidDraft on desktop and in the browser within the same step. Either may come first. A step owns refusals of possible geometry in its scope. There is no separate refusal queue.
- Use census and checkpoint runs to find refusals. Do not publish nightly generated-recipe counts. Port SMLib code only when a step needs it, test it in Catallax and ship it through SolidDraft.

## Open decisions

- Decide where the parts library lives when its files are available. FEA remains on hold until the owner approves it.

### Decided for phase 6 (owner, 5 Dec 2026)

- **D1 STEP parity target.** Run the P1 census once now as the 6.1 starting point, independently of checkpoint 5. The target requires checked solids on at least 75% of the files OpenCASCADE heals to valid under the same protocol, with no loss against the frozen baseline. The owner confirms the count calculated from the census in P1.
- **D2 Bend and twist (C12).** Add general bend and twist to 6.13 (P21).
- **D3 Tangent contact (I4).** It is a real gap owned by 6.2 and 6.4, answered as cell-bounded touch points and tangent curves under the bounded-answer rule.
- **D4 Curve intersections (I5).** Curve against surface is a real gap owned by 6.10 (projection, imprint, up-to-face rays). Curve against curve stays method-only, because the sketch solver covers the 2D cases.
- **D5 Non-manifold bodies (S7).** No general non-manifold modelling in phase 6. P4's leave-out fix covers the 27 non-manifold census files. Import keeps the manifold part as a checked solid and publishes the rest as named surface bodies.
- **D6 Deferred feature ideas A to K (6.14).** E, G, I and J stay inside 6.3, 6.5 and 6.8 as their app halves. A (far-side hole stages and callouts), B (two-direction grid pattern) and C (slot and profile-cut presets) join 6.14. D and F wait for later, H (sheet metal) gets its own decision for a later phase, and K is skipped.
- **D7 Taking code from solidcore.** Lanes may adapt solidcore and SolidCraft code under Apache-2.0 with attribution (licence text, NOTICE and THIRD-PARTY rows). Never take OpenCASCADE code.
