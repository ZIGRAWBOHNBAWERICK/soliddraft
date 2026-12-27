# Measure and track

Inspect > Mass props calculates the selected feature's properties on a desktop worker. The viewport stays interactive while the result is pending. The properties panel then shows volume, area, centre of mass and mass from the assigned material's density. Without a material or density, mass stays unknown. Editing or opening another part cannot attach an old refusal to the new revision. A new request uses its cached answer immediately or replaces the queued request. One calculation runs at a time; the latest request waits visibly while an active calculation finishes within its work limit. The browser measures in its kernel worker.

On a part whose shape is approximate, such as an imported STEP file that is not exact, every volume, area, mass, centre of mass and inertia says it is an estimate. The label travels with the numbers (`MassProperties::estimate`, `Mass::estimate`), so the panels, the assistant and command line answers, the assembly report formulas that read `Mass` or `Volume` and script measurements all have it. Robot export writes mass into its files and names each link whose numbers are estimates. The drawings, bill of materials and inspection sheet show none of these numbers today.

Distances between straight edges and between parallel flat faces of such a part, and its edge midpoints, come from its own faces and vertices. They are labelled approximate and carry no bound.

A body the app builds within a tolerance, and an imported one whose faces are of the same kinds, is measured over its faces and their outlines (`crates/soliddraft-kernel-catallax/src/approximate/outlines.rs`). Volume, centre of mass, inertia and area are integrals over the faces by the divergence theorem, taken in each face's own two parameters and carried to its outline by Green's theorem, piece by piece between the knots of a spline. No point is searched for, so a freeform body answers in well under a second. Over a closed body the face normals integrate to nothing; where they do not, or a face has no formula, the body is measured as below. The stated error is what is left of the normals, the body's tolerance over its area and what a curved outline followed to 0.0001 mm leaves out.

Any other body read from a file or built within a tolerance is measured on its real faces (`crates/soliddraft-kernel-catallax/src/approximate/cover.rs`). Its display triangles only divide the faces up. The middle of each side and the centre of each triangle is carried to the face's own surface, and a side shared by two faces to both, which puts it on their edge. Each search on a surface starts from a corner of the triangle, which lies on the face, because a surface can pass near a point twice, as a cone does past its tip. The integrals come from the flat triangles and from their quarters on the faces, carried on from the two. Area is taken along each face's own direction, so a triangle that is folded or stands off its face does not add to it. The stated error adds what the centres show is still missed to a twentieth of the change the faces made. A corner that is off its face counts only as far as the face curves, because the middles of the sides carry the volume of a flat one. A face that a sample of the triangles does not tell enough of adds its area times how closely it is drawn. It is a likely error from samples, not a bound. Over 0.5% of the volume, or where the display is open, the part gets no volume, area or mass, and the message says why. Each face's own area and centroid come from the same walk, so the Details pane, the hover readout, tracked rows and the assistant show the measured face, marked as an estimate, or the reason there is none. An exact body read from a file is measured the same way when proving its weight would take more than 1,000,000 units, and so is any exact body with a spline face the proof cannot take. A weight that is not proven always says that it is an estimate.

Every request, from the window, the assistant, the command line or a formula, has the same allowance (`MASS_WORK`). Where walking every triangle would take more, a sample spread over every face by area stands for all of them: at least 16 triangles a face and about 1,500 in all. The stated error then also adds three times the sampling spread, and a small badly drawn patch can be missed by the sample. A part that is refused, with the whole allowance to spend, is not measured again while it stays open.

On 303 public STEP files, walking every triangle measured 279, and against OpenCASCADE the worst of those volumes was off by 0.07%, where the triangles alone were off by up to 60%. A deck of 1.5 million triangles and a cord anchor with costly surfaces, both refused for lack of allowance then, are measured from a sample in about 4 s in a release build, within 0.002% of OpenCASCADE.

Open Inspect > Measure and pick an edge or face. The panel shows the kernel's proven length in mm or area in mm2 and labels it exact or bounded. A bounded result carries an enclosure. The MCP `measure_entity` tool returns its outward-rounded endpoints, part frame and geometry hash.

Enter a value name, or leave it blank for an automatic name, then press Track this. An optional check takes `<`, `<=`, `>` or `>=` and one limit. Bare limits use the measured unit. Length limits also accept the value model's length units. A check passes or fails only when the whole enclosure proves that answer. Otherwise it is unknown.

Tracked rows follow persistent geometry references through edits and feature renames. Each accepted rebuild re-proves the requested quantities. A missing source, pending proof or kernel refusal marks its row stale and its check unknown. The last measured number stays visible for that session. A stale row never blocks the edit or save. Reopening re-proves the definitions; a source still missing has no cached number.

Row definitions share the named values' namespace and undo history. Measured numbers live outside document truth, so reading or re-measuring changes neither revision nor geometry. Track changes the revision and leaves geometry unchanged. `rename_value` also renames tracked rows. Tracked names cannot drive geometry or appear in expressions yet.

MCP example:

```json
{"name":"block_edge","entity":"Boss-Extrude1 · Edge 9","check":"< 12 mm"}
```

Pass that object to `track`; pass only `entity` to `measure_entity`. `model_summary.values` reports the row's current source label, certainty, bounds, frame, proof geometry, stale reason and check state.

## Pairs and midpoints

With Measure open, hover a straight edge: within eight points of its midpoint the viewport marks the proven midpoint and labels its part-frame coordinates. The id buffer chooses the edge; the coordinate is the kernel's arc-length midpoint proof, never the pick ray or a display polyline. Click there to pick the point, or anywhere else on an edge or face to pick the entity. A single midpoint pick shows the coordinates beside the edge's length.

A second pick proves one scalar between the two, in the part frame, and a third replaces the second. Choose the quantity in the panel:

| Quantity | Supported pair | Result |
|---|---|---|
| Minimum distance | Two finite straight edges; two parallel planar faces of the part | The finite minimum, respecting trims and holes. Never a supporting-plane gap alone |
| Midpoint distance | Two straight edges | The distance between their proven midpoints |
| Direction angle | Two straight edges proven parallel or perpendicular | Exactly 0 or 90 deg, ignoring edge orientation |

Other pairs are refused by name and never estimated: `measure.unsupported-pair` for a mixed or mismatched pair, `measure.unsupported-curve` for a curved edge (including a closed rim's midpoint), `measure.nonparallel-faces`, `measure.nonplanar-face`, `measure.angle-domain` for an oblique angle, `measure.degenerate-edge`, and `measure.bounds-incomplete` for a proof with accuracy marks or no converged upper bound. Kernel causes such as work exhaustion stay in the message.

Track this saves a pair as one row: its quantity and both persistent references, with any midpoint selectors. The row's unit follows the quantity, mm or deg; an angle check takes a degree limit, and a bare limit on an angle row is in degrees. Either end going missing, as when a fillet removes an edge, makes the row stale with `measure.unresolved-reference` and the end's name; no nearby edge takes its place. A stale pair names both ends as they were defined. Undo, save and reopen keep the definitions; proofs are always fresh.

MCP: `measure` takes `a`, `b`, an optional `quantity` (`minimum_distance` by default, `point_distance`, `direction_angle`) and, for `point_distance`, `a_point` and `b_point` set to `midpoint`. Its result names the quantity, unit, value, bounds, certainty, frame, geometry, `source_revision` and both sources with their persistent references. `distance_mm` repeats a proven minimum distance and `gap_mm` a face gap, for the earlier callers of this tool; a refused pair returns no number. `measure_entity` with `quantity: midpoint` returns one enclosure per coordinate. `track` takes `entity_b`, `quantity`, `a_point` and `b_point` for a pair:

```json
{"name":"diagonal_gap","entity":"Boss-Extrude1 · Edge 4","entity_b":"Boss-Extrude1 · Edge 7","quantity":"minimum_distance","check":"< 32 mm"}
```

## Sketch guides

While drawing, the sketcher snaps to points, line midpoints, level or plumb alignment with the previous point and curves, in that order, and every snap a click lands becomes the relation it showed: a line started on a midpoint keeps a Midpoint relation, and one drawn plumb keeps Vertical. Coincident and horizontal or vertical relations share coordinate values when making profiles. Snaps onto an axis-aligned sketch edge inherit its constant coordinate, including through midpoint references. Fixed points and the sketch origin supply their stated values. The edges and corners of the part catch in the same way: corners, the centre of a round edge, the middle of a straight one, and anywhere along any of them, seen along the sketch's normal. At the same place the sketch's own geometry wins, and an edge the view hides behind the part does not catch. Lines also run parallel, square or tangent to the edges the pointer passed last. Such a snap becomes a relation to the edge or corner by its persistent name, so the sketch follows the part ([modelling](modelling.md#sketch-relations-to-the-part)). A chain of lines turns at a corner of the part and ends on a point of the drawing or the origin, so an outline can be traced round the part. A circle, arc or polygon that passes the place a click landed on, with no point of its own there, keeps a construction point on it. While Ctrl (Cmd on a Mac) is held the part does not catch, and the hint says so when something of the part has. Smart Dimension takes an edge or corner of the part as a pick; a size the part alone sets is placed as a reference dimension, and a point dragged onto one with Select stays attached to it. The Auto relations switch in the viewport corner turns this inference off: the point then stays under the pointer and nothing is inferred, while existing and hand-added relations still solve. Draw construction makes new entities construction geometry, outside the profile. Neither switch changes the document or adds an undo step.

Centreline in the Sketch tab's Draw group starts a construction line chain directly. Its preview and placed guides are dashed, use the usual line snaps and retain their relations, but do not enter profiles. It preserves the Draw construction preference used by Line and the other drawing tools. X toggles selected entities between construction and profile geometry while retaining their constraints. Construction flags persist in saved sketches; the drawing preference lasts for the edit session.

Other frames, oblique angles, curved pairs, cross-component picks and row removal remain follow-up work.

The pre-tracked-values fixture `crates/soliddraft-model/tests/fixtures/bracket-inch.dwprt` is copied from the `application-loop` artifact of hosted run 41034351115 on V1 merge 2 merge commit `aec6be4bc0aacc7369a1f8b778f6c3b6f9aa9fa0`. Its recorded hashes are checked without regenerating it.

The batch 1 fixture `crates/soliddraft-model/tests/fixtures/measure-batch1.dwprt` is the `measure` scenario's `measure.dwprt` from the `application-loop` artifact of hosted run 41137611800 on main `3403d2134d5f1d8e76e6f2d143eedd48648fdd5f`. U3 opens and re-saves it without regenerating it.
