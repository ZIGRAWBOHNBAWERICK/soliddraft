# Application scenarios

The scenario runner drives `soliddraft mcp` over its stdio protocol and captures
the live document through a retained offscreen viewport and Catallax SVG view.
It runs `soliddraft draw` only for requested drawings and the pinned verifier for
refusal replay. MCP uses the command registry and document commands the assistant
and ribbon use. The runner needs Python 3 and the two release executables. It opens
no window.

```sh
cargo build --release --locked -p soliddraft-cli
python3 ci/run-scenarios.py ci/scenarios/bracket.json \
  --soliddraft target/release/soliddraft \
  --catallax-verify /path/to/pinned/catallax-verify \
  --out /tmp/bracket-run
```

Build `catallax-verify` from `CATALLAX_REVISION` in
`crates/soliddraft-kernel-catallax/src/lib.rs`. Hosted CI checks out that exact
revision and builds its `catallax-cli` package. A verifier from a different
revision is not evidence of matching behavior. The workflow uploads both
successful and failed bundles as `application-loop`.

`bracket.json` builds the plate, flange, bored boss, four mounting holes and flange
slot. It checks volumes, changes the flange depth, undoes and redoes the edit,
makes the slot shallower and undoes that, rolls back to the plate and returns to the
end. The slot edit must rebuild only the slot, and the undo and the return to the end
must run no kernel operation. Step 25 makes a drawing. Steps 27-32 change the plate
width to 140 mm, undo and redo, save, diverge, reopen and export checked STEP.
Model commands, viewport screenshots, SVG views and drawing output use Catallax.
The view and drawing checks require that backend. The `scenario_view` SVG capture
uses an unproved polygon hidden-line preview.

The adapter uses Catallax's `build_incremental_without_display` entry. Exact
checkpoints and picking names build immediately; certified meshes enter a
per-body cache only when requested. Topology and native reference points can
still require the default mesh during an edit. The selectable viewport uses
the separate unproved preview. Memory accounting does not request a display.

`edit-display-reuse.json` checks foreground mesh calls and GPU body placements on a
rounded boss. It edits the boss diameter and the last fillet, undoes and redoes,
renames, suppresses and restores, saves, and reopens in a fresh process. Rename and
its undo and redo must make no kernel operations, mesh requests or GPU placements.
Changed shapes must upload their new meshes. The scenario also replaces the document
and checks that a refused zero-depth edit preserves the displayed result.

`straight-sweep.json` checks a polygon translated by one straight path segment.
It edits the endpoint displacement, undoes and redoes, refuses zero-length and
in-plane paths without changing the body, saves, reopens in a fresh process and
exports checked STEP. The profile stays on its authored offset plane.

`line-arc-sweep.json` turns a profile along a line, a quarter arc and a line. It
edits the run, undoes and redoes, refuses an oblique join, a zero-length line and a
reversal with no turn axis without changing the body, measures a face by name, saves,
reopens in a fresh process and exports checked STEP.

`hole-thread.json` drills two holes tapped M6 through a plate and lists the thread item
the hole states, changes the thread to M8x1 for 8 mm, undoes and redoes, refuses a drill
the thread does not fit without changing the part, mills the plate's top with a later
cut, saves, reopens in a fresh process and exports checked STEP. The thread is cosmetic:
the volumes are the tap drills'.

`spline-sweep.json` sweeps a polygon along a spatial cubic spline with fixed
orientation. It edits the controls, undoes and redoes, refuses a returning path
without changing the part, then saves and reopens in a fresh process. The spline
control points, weights, knots and segment identity stay in the saved feature.

`sphere-revolve.json` and `torus-revolve.json` retain their construction, drawing
and independent STEP checks, then edit the sphere's angle or the torus's tube
diameter. They check undo, redo, rename, suppress and restore, reuse of the exact
prior parameter value, and another fresh-process reopen. Rename must make no
kernel operations, foreground mesh requests or GPU body placements.

`references.json` is the reference survival scenario. It builds the bracket with
sketches on the plate's and the boss's top faces, splits the plate's top with a groove,
sketches on one piece, and merges the top with a flush tab. It then changes the plate
thickness and the boss diameter, renames features and the Top reference plane, suppresses
and restores the groove, undoes and redoes, and saves and reopens the part. Its
face sketches use positive and negative offsets, with boss and cut depths
adjusted to keep the same material intervals. Every reference must survive these
steps, including the datum references and the face offsets. Deleting the boss
then raises the repair prompt for the bore's missing plane. Split and merge checks
inspect the actual origin sets, not just feature statuses.

`refusal.json` sets the deterministic per-call work allowance to zero. The
extrusion is refused in words, leaves the part unchanged, records
`numbers.operation-budget` in its kernel calls,
and exports its actual Catallax recipe and allowance. The runner calls
`catallax-verify replay` and requires the same refusal code and a complete
response. A crash, timeout, invalid input or missing response fails the scenario.

The `sketch-*.json` scenarios create profiles using `sketch_geometry`, then
extrude them through Catallax and check volume and extrusion height. They cover a
regular polygon, line and arc trim, line and arc extend, a mixed line/arc offset,
mirror, linear pattern and circular pattern. `sketch-polygon-trim-extend.json` is
the profile the pointer test `crates/soliddraft-app/tests/ux_sketch_modify.rs`
draws with the mouse: a hexagon, a chord extended to two of its sides and the cap
above the chord trimmed away. The pointer test holds the volume to a millimetre
cubed, since the vertex lands where the pixel is; the scenario checks it exactly.
Rendered steps retain the SVG view and viewport PNG through the same runner as the
bracket.

`sketch_geometry` accepts `plane` and an ordered `operations` array. Operations
use the same `soliddraft_sketch::tools::Operation` implementation as the sketch
properties panel. `add` supplies line, arc, circle, ellipse, partial-ellipse or point entities;
`polygon`, `trim`, `extend`, `offset`, `mirror`, `linear_pattern` and
`circular_pattern` operate on those entities. Coordinates are `{ "u": ..., "v": ... }`
in the sketch plane, not world coordinates. Entity ids start at 1 in insertion
order and are never reused. Trim keeps the target id for the first surviving
piece and allocates another id only when it splits a curve. Copies receive new
ids. See the scenarios for complete requests, including construction boundaries.

`sketch-snaps.json` places lines at bounded guide intersections and adds parallel,
perpendicular and tangent construction lines. The shared `snapped_line` operation
accepts raw `start` and `end` points, a positive `reach` in mm, optional
`start_filter` and `end_filter` snap classes, and a `construction` flag. Omitted
filters offer all classes. The resulting profile extrudes to 240 mm³ and retains
that volume after save/reopen. The MCP stdio test replays the same scenario.

`relate` accepts a `relation` object with `type` and existing entity ids. Choices
are `collinear` and `coradial` (`a`, `b`), `intersection` (`point`, `a`, `b`),
`symmetric_points` or `symmetric_entities` (`a`, `b`, `axis`), and `fix_entity`
(`entity`). Point references use `{ "entity": id, "index": n }`; line endpoints
are indices 0 and 1, arc centre/start/end are 0/1/2, and circle centres are 0.
The same selection validation serves the native menu and property panel.
`sketch-relations.json` uses these choices on two symmetric square profiles and
construction guides, then checks a 96 mm³ extrusion before and after reopening.

`fillet` and `chamfer` take `a`, `b`, `keep_a` and `keep_b` to identify two curves
and their retained portions. Fillet adds a positive `radius` and accepts lines
or circular arcs. Chamfer accepts two lines and a `size` object, either
`{ "mode": "distances", "first": 3, "second": 4 }` or
`{ "mode": "distance_angle", "distance": 2, "angle_degrees": 45 }`.
`split` takes `entity` and `at`; circles also require a distinct `second` point.
These operations use the viewport's analytic preview and preserve construction
state. A corner treatment requires two profile curves or two construction curves.
`sketch-fillet-chamfer-split.json` combines these operations, extrudes through
Catallax to about 1179.4248 mm³, and checks that volume after reopening.

`sketch-linked-offsets.json` builds an annulus and a round-capped strip, edits the annulus distance and checks 758.36278784 mm³ after extrusion and reopen. `offset` accepts optional `options`: `chain` follows an unbranched connected component from the first seed, `both_sides` creates both signed sides, `cap` chooses `none`, `lines` or `round`, and `make_base_construction` retains originals as guides. All omitted options are false or `none`. Caps apply only to open chains. One-sided caps require the original profile boundary. Offset relations store a group id, exposed in the sketch constraints; `edit_offset` accepts that `group` and a new signed `distance`, retains entity ids and refuses incompatible constraints atomically. The native Offset panel defaults chain selection on and offers the same analytic preview.

A lone spline offsets too, on its own rather than in a chain with lines or arcs. Its offset is a control-point spline within 0.001 mm of the true offset, and a distance past the spline's tightest bend is refused. The offset stays linked: when the spline changes, the offset is refitted after the solve, and its caps follow. `fit_spline` takes `entities` and an optional `tolerance` in mm, 0.001 when left out. The entities are either points, in the order the spline passes them, or lines, arcs and splines along one chain in walking order. It adds one control-point spline within the tolerance that starts and ends on the first and last point or on the chain's ends, and it turns the chain into construction so the spline takes its place in profiles. The Fit spline command in the sketch Modify group runs it on the selection.

`mirror_linked` accepts `entities` and an `axis` object. Use
`{"type":"entity","entity":id}` to follow an existing line, or
`{"type":"points","start":{"u":0,"v":-10},"end":{"u":0,"v":10}}`
to retain a fixed construction axis. The existing `mirror` operation creates
independent copies. Linked mirrors support points, lines, circles and circular arcs.

`sketch-linked-mirror.json` reflects a half rectangle and a circle about a retained
construction axis, plus a construction arc with reversed endpoint pairing. Stored
symmetry and shared endpoints keep the profile closed. Catallax measures
745.64600329 mm³ after extrusion and again after saving and reopening. The native
`sketch_mirror` flow also draws dynamic pairs with previews, Escape and undo/redo.

Both sketch tools accept an optional signed `offset` in millimetres along a
reference plane's or planar face's normal. Omitted offsets are zero. A face
offset follows the persistently named face on rebuild, including coplanar
pieces after splits and merges. For example, `front` has normal -Y, so
`offset: -6` places the sketch at y=6. World-coordinate shapes must lie on that displaced plane;
`sketch_geometry` operations still use its local u/v coordinates.

`reference_plane` creates a named reusable offset plane from an origin plane,
an earlier plane feature or a persistent planar face. `edit_reference_plane`
changes its source and offset. Both sketch tools and `mirror` accept its feature
name. `reference-planes.json` exercises chained planes, upstream depth edits,
renames, offset edits, coplanar splits and merges, undo/redo, native reopening,
suppression/restoration and
deleted sources. The attached cut and mirrored body retain material-volume and
world-bound checks. This scenario is separate from the release acceptance set.

`datum-offset.json` exercises this control at the normal 20M allowance. It
extrudes from the displaced plane, saves and reopens the part, then edits the
extrusion and sketch dimension. Volume and world-space bounds must survive;
every displayed step retains its viewport PNG, SVG and click-budget verdict.

Sketch arithmetic remains tolerance-based. These scenarios prove the resulting
profiles work through Catallax's existing exact conversion, not that sketch
intersections, offsets or rotations use rational arithmetic.

`progressive.json` creates a 320 × 20 × 10 mm plate, then 30 separate sketches
and cuts of the same 2 × 4 mm hole at (10, 10), each 12 mm deep. Each cut is undone
and redone before the next sketch. The surface stays at ten faces after the first
cut, so the run separates recipe length from live geometry size. Volume and cached
history work are checked throughout. The four sketch/cut/undo/redo series are checked
for a feature-count latency trend.

`drawing.json` is the drawing scenario: the drawing follows the edited part through the
same tools the ribbon runs. It builds the bracket up to its slot, saves the part, makes a
drawing of it (Front, Top, Left and Isometric views, centre marks), cuts Section A-A
through the boss with `drawing_section`, and imports the part's dimensions with
`drawing_model_items`. The plate's thickness is then edited from 10 to 12 mm: the open
drawing follows inside the same command, so the step checks that every view is at the
part's revision, that the section regenerated, that the plate's thickness dimension now
reads 12 and is marked changed from 10, and that nothing dangles. Undo and redo move the
dimension back and forth. The part and the drawing are saved; SVG, PDF and DXF are
exported from the five saved Catallax views. The saved drawing is opened again with
its section, states and references, and rebuilt. Finally automatic update is turned
off and the plate is edited again. Export writes the saved revision, then Rebuild
brings the drawing to the current part before the next export. Every drawing tool runs through
the command bundle, so each step has the part's reference evidence and the drawing's
view and annotation states in `command.json`.

## Files and checks

A scenario is `soliddraft-scenario/1` with a name and ordered `steps`. Each step
has `tool` and `arguments`, using the schemas printed by `soliddraft mcp --help`.
Optional `checks` use JSON pointers into `command.json`, or `/measurement/...` for an
explicit live-body measurement requested after the edit and display have been timed.
Each check has exactly one of `equals`, `approx`, `minimum`, `tally`, `covers` or `contains`. `covers` maps a field to the exact set of values it must take in a list, however many items hold each. `approx`
accepts an absolute `tolerance`, default 0.001. `tally` maps a field to the counts its values must
have across a list, so a check does not depend on the list's order. Missing values fail. A step can request `drawing: true`
for drawing output, `export` with a list of extensions (`step`, `stl`, `3mf`) for
`soliddraft export` after the click is timed, or `refusal` with an expected stable kernel code,
which the recorded kernel calls must carry and the tool's answer must not show.
`refused` expects an application refusal instead: the tool must fail with that text, and no
kernel replay applies. `files` lists the files the step must have written, each present and
not empty, and `absent` the files a refused output must not have left behind. The tool's
own JSON answer is parsed into `command.json` as `result`, so a check can read what the
tool reported, such as an export's view count. A `label`
names the step in the result's `timings`, such as a feature's build or edit. Every step
with a displayed solid captures the live viewport and SVG, including sketches
and history changes. Unexpected tool errors fail immediately.
Volume checks request full-precision results rather than triggering measurement through
the model summary; the existing 0.005 mm³ bracket allowance is unchanged.
A step's `repair` lists the features expected
to raise the repair prompt; features that wait for them may report it, and every other
feature must build. `{bundle}` in a string argument is replaced by the run's bundle
directory, for `save` and `open`.
Each export probe may set a filename-safe `attempt` identifier.
It gives that probe its own output file, stdout/stderr labels and export timing entry, so a later same-format export preserves earlier refusal evidence.
`checked_step_faces` may declare an independent export-face count when STEP splits logical faces into patches.
The checker then requires both OpenCASCADE and the native report to match that count.
Without it, the logical-body count, less reported removals, remains required.

Every step also checks references: each reference in `command.json` must keep its
original identity and Catallax operation tag and role. A built face sketch must lie on
the plane of the input body's faces carrying that origin. The reference must resolve
unless its feature is in `repair`. A reference may disappear only when the step deletes
a feature.

Every run has `scenario.json`, `protocol.json` and `result.json`. Each executed
MCP tool call has a numbered directory under `commands/` containing:

- `command.json`: input, output, backend, the current model summary and every
  persistent reference: the feature holding it, its slot, its identity, the Catallax
  origins, carrier counts and whether the built sketch's plane matches those carriers.
  With a drawing open, the summary's `drawing` reports each view's update status and
  preview flag. It also lists annotation states, values and model attachments, including
  changed and dangling annotations. See the [MCP drawing fields](assistant.md#mcp) for
  accuracy and export revision reports.
  `resolved` is null when that feature was not built. These observations run only after
  execution when `--bundle` was requested; the scenario runner makes the assertions.
  The `rebuild` report's `features_recomputed` lists the features whose kernel
  operations the command ran, in tree order. `operations` counts those operations and
  `meshes_rebuilt` counts foreground mesh requests, including edge polylines;
  an adapter may answer a request from its own cache. Background refinement requests
  are recorded separately as `background_meshes_rebuilt`, whose count can depend on
  scheduling. `bodies_placed` counts the bodies uploaded by the retained offscreen
  viewport for this command's capture. An unchanged immutable display mesh keeps its
  GPU buffers across rename, undo and redo. Different body ids or mesh instances
  require a new upload, including a changed appearance or a newly opened document.
  The development harness derives placements from the renderer's mesh generation;
  the application's rebuild path has no counters.
- `part.json` and `part.dwprt`: the application's complete feature recipe and
  saved part after the command, including undo, rejected proposals and rollback.
  The archive omits optional display caches and thumbnails, as recovery snapshots do.
  Collecting command evidence must not request more meshes of an unchanged body.
- `recipe.json`, when a solid exists: the recipe that constructed the displayed
  body, for the existing view command.
  During an exact edit, unchanged leading profiles keep their lowered IDs when
  they can extend the previous result's checkpoint without moving ahead of rebuilt inputs.
- `kernel.json`: the command's actual kernel calls, work counts, errors and Catallax's
  `catallax-operation-log/1` entries. Entries retain decision settlement counts,
  marks, refusal codes and timings. Catallax currently reports local tolerances
  as null. Cached queries can have no numeric operations. Nested drawing queries
  share the outer call's log and work allowance, identified by `log_scope`; their
  own `work` is null rather than a second charge. `on_capture_thread` distinguishes
  the command thread from concurrent display refinement, whose time must not be
  added to the caller's external wait. `evidence.kernel.json` holds the queries
  that collecting this evidence made, such as reference topology, after the click.
- `question-*.json`: portable `catallax-question/1` inputs for kernel builds,
  including scratch builds that rejected a proposal. These contain Catallax
  recipes, not numeric body handles or paths into this machine.
- `view.svg` and `viewport.png`, when a solid exists. The PNG comes from the
  viewport's `ViewportRenderer`, shader and camera, without reopening saved input.
  `viewport.json` records the retained GPU adapter. `display.json` identifies the
  live viewport and backend; `display.kernel.json` retains only its capture calls.
  Where the renderer installed the GPU preview, `display.gpu.json` records the
  adapter's device type, the GPU preview's status, the GPU previews shown and the CPU
  previews the viewport asked for. It stays out of `display.json` and the
  `scenario_display` answer because it describes the machine, not the document, and
  paired runs compare answers byte for byte.
  The separate bundle-only `scenario_view` request writes `view.svg`, `view.json`
  and `view.kernel.json` from the same live body, without reopening saved input.
  Its external wait, phase split and work are in `view.timing.json` and the step's
  `drawing_view` result. A drawing step also writes `drawing.dwdrw`, `drawing.svg`
  and `drawing.kernel.json`, collected by `soliddraft draw --kernel-log`. An export
  step writes `part.<extension>` and keeps the export report in its check.
- `measurement.json` and `measurement.kernel.json`, when a check requests
  `/measurement/volume_mm3` or another quantity. The bundle-only `scenario_measure`
  request runs after the complete click interval, so it cannot pre-warm that display.
  It neither advances the command sequence nor changes the part. Its own elapsed time,
  work, unchanged 1000 ms ceiling and 2,000 ms gate are retained as `measurement` in the step result.
  Any measurement still performed by an edit is charged to that edit, not subtracted.
- `waits.json` and `timing.json`: external command and viewport waits, their
  disjoint phase split, deterministic work and unchanged click-budget verdict.
- `checks.json`: the observed value and pass/fail for each check. A refusal step
  also retains the verifier response, manifest and operation log under `replay/`.

A failed application check retains its feature recipe and the kernel questions
already captured. Application-only errors, such as a missing feature name, have
no equivalent kernel refusal; the recipe is evidence for application diagnosis.
Kernel refusals can be replayed directly:

```sh
catallax-verify replay /tmp/bracket-run/commands/0002/question-0000.json \
  --out /tmp/kernel-replay
```

Directories must be new. Neither MCP capture nor the runner overwrites an older
run. Commands have a timeout. An unexpected behavioral failure stops the run;
latency is a warning, not a failure, so later steps retain their measurements.
To collect the same evidence from another agent, start
`soliddraft mcp --bundle /tmp/new-agent-run`. A command's files appear after its
reply: the bundle writes them on `scenario_evidence`, before the next request other
than `scenario_display`, or when the session ends. `--max-work N` sets its per-call
kernel allowance, 100,000,000 units by default. A STEP, field STL or stand-in export
stops at 100,000,000 whatever `N` is. Until the speed phase that limit is five times
the 20,000,000-unit target: the bundle marks each call's work `over_target` when it
uses more. View, drawing and screenshot logging
impose no work allowance. Normal MCP sessions without `--bundle` keep their existing
kernel behavior and do not collect kernel diagnostic data, though a STEP or field
export still stops at the application limit.

## Command journals

Desktop and MCP document sessions write an always-on command journal under the
configured recovery folder's `journals/` directory. Browser sessions write the
same records to localStorage, one item per record. Native file locks and browser
Web Locks keep live sessions out of crash-report offers. No heartbeat is used.

A journal is `soliddraft-journal/1` JSON Lines. Each document instance starts with
its authored state, identity and settings, without part display caches. Part
baselines also keep any existing undo and redo commands. Subsequent records hold
the command intent and its returned refusal or success. The intent is written
synchronously before entering the handler, so a process crash leaves the failing
command readable. Native writes are unbuffered, not a guarantee against power
loss. An incomplete final record is ignored, including a torn UTF-8 character.
A malformed complete record is an error.

Part editors, undo, redo, rollback, drawing edits and MCP tools use these hooks.
An MCP call is recorded once, including a refused proposal. Its speculative
model calls are not separate edits in the journal. A scratch fork never writes
its own document journal. Document replacement starts a new instance in the
same session rather than losing the preceding commands.

MCP `open` and `save` also retain the filesystem inputs their commands observed.
An opening part's authored state is recorded before its rebuild, without the
archive's display caches. Replay rebuilds that state through the model loader;
it does not require the source file. Writes still serialize the document, then
consume the recorded filesystem outcome without touching the original
destination. Missing or mismatched input records fail closed. Source-file
refusals and proposal ids survive a document replacement. Path tokens keep
`.dwprt`, `.dwasm` and `.dwdrw` suffixes so exported commands remain valid.

The journal contains commands and their outcomes, not durations, rebuild counts,
survival checks or per-edit state hashes. Normal close removes only the current
session's journal. A crash leaves it for the next start, even with autosave off.
The recovery window offers **Save crash report journal** and **Discard journal**.
Browser reports download; desktop reports use a save dialog. Later keeps the
offer. Browser storage requires a secure origin with Web Locks and writable
localStorage. Storage failures are shown, and a failed writer never resumes with
a silent gap.

Browser startup discovers saved reports and installs read-only export and discard
controls before writing a new journal header. If storage cannot accept that
header, the editor does not start. The controls remain available through failed
retries and reloads. Export uses the same path-redacted download as the recovery
window and keeps the saved report. Discard removes only the selected report,
after checking that no live tab owns it. Free space, then choose **Retry journal
startup** to start editing with a new persisted header.

The report copy replaces POSIX, Windows, UNC and relative reference paths with
stable report-local tokens, including paths inside command JSON and error text.
The raw local journal is never offered or changed by export. Geometry, feature
names, notes and other authored content remain in the report. Review the copy
before sharing it.

```sh
soliddraft journal export /tmp/local-session.jsonl /tmp/crash-report.jsonl
soliddraft journal replay /tmp/crash-report.jsonl --out /tmp/replayed.json
```

Replay uses the application's document and tool handlers with Catallax, without
a window or access to the original part files. Use the same application revision
and kernel version as the crashed run. An explicitly configured deterministic
work allowance from `mcp --bundle --max-work` is restored automatically.
`replayed.json` contains the reconstructed
parts and drawings, command outcomes, the interrupted command number and any
reproduced panic. A changed refusal or reproduced panic exits unsuccessfully.
An unmatched final intent is executed, never replaced by a synthetic crash. If
it returns normally, the report keeps `interrupted` set and does not claim that
the original process failure was reproduced. Replay reports are developer
output, not automatic crash-report attachments. Existing output files are not
overwritten.

MCP's `document_command` accepts canonical part commands in `command_json`,
including `app_command`, `app_undo`, `app_redo`, `app_rebuild` and the model's
`execute`, `undo`, `redo`, `rollback`, `settings`, `group_undo` and `abandon`.
`drawing_command` accepts drawing `execute`, `undo` and `redo`.
`soliddraft mcp --open part.dwprt --drawing sheet.dwdrw` opens both documents.
Commands in the journal are the same data these tools accept.

`journal_replay` deliberately panics a child session during an extrusion edit,
then replays it through the application loop. It compares the actual mutated
part, edited drawing, earlier refusal and panic message. Storage tests cover
live-session exclusion, torn writes, path replacement and clean-close retention.
`ci/browser-journal.js` fills real Chromium localStorage until even a header is
refused, reloads the compiled application, exports or discards the saved report,
and starts the editor after storage becomes writable. It checks retained records,
path redaction and unrelated storage, including another retry while still full.

## Latency and feature-count trends

The runner's monotonic clock measures each click as the command round trip plus
the live viewport capture. Hidden-line SVG, explicit measurement and requested
drawing exports run afterward, outside the click interval. SVG and measurement
have their own checks; drawing export keeps its artifact check and elapsed time.
GPU preparation runs once, before the first step. Writing a command's evidence is
not part of the click either: the command replies, the runner times the viewport
capture, then asks `scenario_evidence` to write `command.json`, `kernel.json`, the
part files and questions. The evidence's own kernel queries go to
`evidence.kernel.json`, outside every interval. Kernel logs partition the
external waits into construction, edit, display, measurement and refusal; nested
calls are not charged twice. Concurrent background calls keep their own time/work
record rather than inflating the caller's wait. Verifier replay is also outside
the click interval.

### Intervals, replies and verdicts

Each step's `intervals` record what the user waited for, with its own verdict:

- `preview` starts when the command request is sent and ends only at a visible
  selectable edit: the `scenario_display` capture of the same request and document
  revision, with a pickable face. A step with no solid ends at the command
  reply; its display request answers `solid: false` and is not timed. This is the
  click and keeps its class budget.
- `view` is the hidden-line SVG request, timed against a 1,000 ms reference.
- `measurement` is the explicit measurement request. It keeps its unchanged 1,000 ms
  reference and also records a 2,000 ms threshold; a 4,245 ms measurement warns against both.
- `export` records each export's elapsed time. It runs after the click, as a separate request.

The bundle tags `command.json`, `display.json`, `view.json` and `measurement.json`
with the `request` number and document `revision` they describe, and `display.json`
with `selectable`, true when some vertex of the displayed mesh carries a face pick id (an early-exit
check, so the timed capture does no per-face counting). The runner accepts a reply only if it names this step's request
and the command's revision (check `answers`). A reply with no tags, an older request or
revision, a pending marker or no pickable face does not end the interval: the step fails
as `click ends at a visible selectable edit`, `view answers this request` or `measurement
answers this request`. A proof for an earlier edit therefore cannot satisfy a newer one,
and a command reply that returns before the viewport shows the edit cannot pass. A
timeout or closed pipe records `incomplete` on the step with the request that did not
answer and fails the run; it is never counted as a pass.

Timing verdicts are diagnostics under the 30 October advisory policy. The
recorded labels distinguish a `strict-pass` within its timing reference from an
`over-budget` timing overrun, listed or not. An output has no click budget and
records `output`. Timing labels do not fail a PR: each overrun is a warning and a
line in the result's `warnings` and `over_budget`. Correctness, complete evidence
and work limits remain hard acceptance checks, including when `--strict` is used.
`--strict`, the release-path verdict, also exits nonzero when `over_budget` is not empty.

### Pinned evidence

`result.json` records `catallax_revision`, the full commit sha in `CATALLAX_REVISION`,
and every command must report that same sha as its backend version
(`Catallax backend is the pinned revision`). Evidence from another revision, a branch name
or a missing version fails the step. The runner does not yet validate the replay
verifier's source commit. Hosted CI builds it from the pinned sha. Local runs should
retain its `catallax-verify about` reply, whose kernel metadata records that commit.

The baseline-reuse ledger holds no measured real-corpus time saving, so this runner
claims none and does not consume it. A reused baseline would have to arrive as pinned,
qualified evidence of its own before it could excuse a measurement.

### Independent drawing-view timing

Every step with a solid requests `scenario_display` first and records the click
before asking `scenario_view` for the hidden-line SVG. SVG time is recorded
separately against a 1,000 ms reference; an overrun is a row in the CI summary's
over-budget table.
A timing overrun is advisory; drawing correctness errors remain hard failures.
Later steps still run so the cost distribution is retained.

An open drawing follows the part inside the editing command, so the kernel calls that
regenerate its views (`view_curves`, `section_view`) are in that click. Each such call
on the command thread is also timed against the 1,000 ms reference (`drawing view calls`
in the step's checks), alongside the click timing. The drawing exports (`drawing_export_svg`,
`drawing_export_pdf`, `drawing_export_dxf`) are the `output` class: their wait is the
caller's wait for the file and is recorded in the step's timing with no
budget, as the CLI export and drawing checks are; an output listed as a known gap is a
warning to remove the listing. See [drawing export eligibility](documents.md#pinned-revisions-and-rebuild).

The timing reference was calibrated from the
[current-main baseline run](https://github.com/BohnBawerick/soliddraft/actions/runs/40229375814)
at `cfedbd7`: 183 capture-thread `view_curves` samples across ten scenarios,
with median 0.565 ms, nearest-rank p95 417.182 ms, p99 731.791 ms and maximum
769.365 ms. The 1,000 ms reference leaves about 231 ms above the observed maximum
for protocol, SVG serialization and run-to-run variation. The new check measures
that entire external request, not just the kernel call. The click budget and
existing approved-gap records are unchanged.

Faster fine meshing of curved faces for preview `view_curves` remains kernel
follow-up. The advisory timing policy does not change geometric proofs or mesh
accuracy requirements.

### Click budgets and trends

Click timings retain the command-class reference limits: 100 ms for stock
primitives, 500 ms for booleans, 1,000 ms for features and 2,000 ms for
comparisons. Under the 30 October CI policy, wall-clock budgets and the former
20% known-step regression limits are advisory. Timings are still recorded;
correctness and kernel work limits remain hard checks. Pure hang guards use a
generous ten-minute allowance.

Sample 1 after deferred certified display supports removing ten of the sixteen
legacy entries. `ci/known-over-budget.json` retains reference steps 17 and 18,
bracket steps 27, 35 (`drive`) and 43 (`set_value`), and drawing step 24.
Their original recorded times and measurement sources are unchanged. The new
measurements are in
https://github.com/BohnBawerick/soliddraft/actions/runs/41036690172.
No entry was added or re-recorded.

For this inventory cleanup, each removed entry was below 1,000 ms raw and 900 ms
when projected to the slow runner class. The projection is `elapsed_ms * 392 /
calibration_ms`, using the sole `mass_properties` call in
`bracket/commands/0019/measurement.kernel.json`, still at 92,153 work. This is
measurement evidence, not a wall-clock PR gate. Further rebuild-speed work:
https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/issues/27.

An edit step can set `max_edit_work` to a nonnegative integer. The runner checks
`timing.work.edit` against that inclusive ceiling and fails the step with
`edit-work-regression` when it exceeds the limit. The recorded ceiling is 120%
of candidate edit work, rounded down. Work guards are hard regression checks. Click timings remain recorded and
advisory.

Compare baseline and candidate runs of the same scenario files on the same
machine with:

```sh
python3 ci/compare-scenario-bundles.py /path/to/base /path/to/candidate \
  --base-pin "$BASE_PIN" --candidate-pin "$CANDIDATE_PIN"
```

The pins must be full commit SHAs. The comparison normalises only those pins and
document UUIDs, alongside the comparator's existing bundle-path, saved document
id and mesh-rebuild-count handling. It compares viewport PNGs and all STEP files
as raw bytes. A missing scenario, incomplete bundle or changed answer fails.

The paired edit timing job also accepts exact JSON field changes declared in the
PR's `ci/edit-speed-expected-differences.json`. List the scenario, command file,
JSON pointer, baseline and candidate scalar values, and reason. The file is a
kernel question, a recipe, a `command.json`, the `protocol.json` or a saved part's
manifest, written `0032/part.dwprt:manifest.json`. In the last three a pointer goes
on into JSON that a text quotes, and a field may be new or gone: leave out
`baseline` or `candidate`, and give the other as it is. Each change must
occur in every baseline-to-candidate comparison; all unlisted bytes still have
to match under the existing comparison rules. The job ignores the file when the
PR did not change it, and compares runs within a revision without exceptions.

An optional `trends` list selects comparable tool series with `tool` and
`from_step`. Each sample records its current feature count. After the scenario,
the runner fits the median pairwise slope (Theil–Sen), requiring at least ten
samples with increasing feature counts. Fitted positive growth over the full
feature-count range above the fixed 25 ms noise allowance is reported as a
warning. This identifies gradual accumulation even when every individual click
stays below 1,000 ms, while
resisting isolated shared-runner stalls. The progressive scenario excludes only
the initial empty-document sketch from its sketch trend. Its click timing is
still recorded. Missing timing or feature-count evidence fails closed.

Timing, rebuild reports and reference-survival assertions remain in the opt-in
command bundle, scenario runner and CI, not in the model build or normal edit path.

Canonical P1 to P5 scenarios and their parameter edits are described in [canonical target parts](canonical-parts.md).

## Configuration commands

`add_configuration {"name":"Narrow"}` adds an inactive row. `set_configuration_value {"configuration":"Narrow","name":"plate_w","expression":"120"}` sets an override of an existing value. `activate_configuration {"name":"Narrow"}` switches the part in one undo step. Default is implicit and reserved. Each verb follows the shared proposal, dry-run and document-command route. A refused edit preserves the current document.

`model_summary.configurations` always reports the selected row and all row overrides.

## Configuration grid

The grid shows the file's `Default` row and each named row. It holds authored expressions and text properties, never resolved numbers, and a blank cell in a named row inherits. Blank `flange_d` keeps meaning `plate_w / 2`, so changing the width also changes the depth.

People edit it in the Values pane, which shares the side area with the feature tree; the Values icon in the left strip, or View, Panels, Values, shows it there. The pane lists globals first, then every number typed into a feature, grouped by feature in tree order, with a column per configuration. A parameter's default name is its feature's name without spaces or punctuation, a dot and the parameter, such as `BossExtrude1.Depth` or `Sketch1.D2`. A cell takes a number, a name or a formula such as `=Plate*2`; Enter applies it as one undo step through `SetValueCell`, and a refusal stays on the cell in words. A plain number in the Default column edits the feature as its property panel does. A formula may read globals and other parameters, and a global's formula may read parameters. A parameter's name is saved once a formula reads it, a configuration overrides it or it is renamed; renaming rewrites every formula that reads it. The table below lists globals only, and keeps parameter overrides as they are.

Agents use the same steps:

| Tool | What it does |
|---|---|
| `configuration_grid` | Reads the live table: columns, stable row ids, authored cells, each row's resolved values and the accepted state |
| `preview_configuration_grid` | Checks a CSV or XLSX file, or `columns` and `rows`, and returns a `preview_id`, the candidate and its changes. Nothing changes in the part |
| `cancel_configuration_grid` | Discards a preview, so it cannot be applied |
| `apply_configuration_grid` | Rebuilds the selected row on a scratch copy, then publishes one undo step |
| `export_configuration_grid` | Writes the accepted table as CSV or XLSX |

A preview is bound to the document and revision it came from and is used once. Applying one after the part changed, or one that was cancelled or applied, is refused. The Values pane's Import table previews the file and applies it as one step. Previews made through these tools stay open under their own ids; the pane neither shows nor applies them. Other rows keep the rule of the single verbs: their graph is checked now and they build when activated.

Both files use the same columns, mapped by header name, in any order:

```text
configuration,value:plate_w [mm],value:flange_d [mm],value:hole_d [mm],property:title [text]
```

Every existing row must appear exactly once. `add_configuration` adds a row; the grid does not rename or delete one. CSV is UTF-8 with quoted fields and CRLF or LF records. XLSX is a workbook with one data sheet named `Configurations`. Expression cells go to the value evaluator, so a unit literal converts as it does elsewhere: `6 in` is stored as `152.4 mm`. A spreadsheet formula is refused even when it has a cached result. No spreadsheet program is involved.

Text properties have two layers: the file's default, then a row's override. A property edit changes the part's revision, keeps its geometry hash and builds nothing.

See [paper and title blocks](documents.md#paper-and-title-blocks) for binding a drawing title to a part property.

`sketch-linked-patterns.json` builds and edits a two-direction circle array and a circular pattern, skips selected positions, then checks 376.99111843 mm³ through Catallax extrusion and reopening. `pattern` takes source `entities`, a `spec` and an optional `skipped` list of zero-based `[column, row]` positions. Circular patterns use `[index, 0]`. The source position `[0, 0]` cannot be skipped. A linear spec has `type: "linear"`, `step`, `count` and optional `second` with its own step and count. A circular spec has `type: "circular"`, `center`, `angle_degrees`, `count` and optional `total_angle`. With total angle enabled, partial spans include both ends and full turns omit the repeated endpoint. Counts include the source and permit at most 1000 total positions. `edit_pattern` takes a saved definition's `group`, a new `spec` and optional `skipped`. Surviving entity ids remain stable; edits that would remove externally constrained members are refused atomically. Definitions, skipped positions and source links survive saving. Deleting a member or link directly dissolves its definition and leaves the remaining geometry independent. Legacy `linear_pattern` and `circular_pattern` operations keep their independent-copy behavior.
