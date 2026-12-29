# Measure and track

## Measure

Measure is on the Inspect tab of a part and of an assembly, and on the Annotate tab of a drawing. It is also in the right-click menu of a face, an edge, a component, a view and an empty sheet or assembly. Click one thing for its size, or two for what lies between them. The answer shows beside the click and in the bar above the view.

| Clicked | Answer |
|---|---|
| A flat or free-form face | Area |
| A round face | Diameter, radius and area |
| An edge | Length; a circle or an arc leads with its diameter |
| A corner | Where it is |
| Any two of these | The shortest distance, the angle when both have a direction, and centre to centre when both are round (or the distance from the centre when one is). Axes that are not parallel give the distance between the axis lines |

X Y Z on the card shows the distance along each axis. It starts on between two points and off for other pairs, and keeps your choice until Measure closes. Clicking a number copies it; Copy or Ctrl+C copies all that is shown, with how close it is and how it was measured. Lengths and areas are in the unit the part is shown in, copied ones too. After one pick, a click on the card beside its numbers and buttons goes to what is under it. Escape drops the answer, then closes Measure. A third click replaces the second pick; a click on nothing starts again.

An edge clicked within eight points of its middle is measured from its midpoint, and the card says so.

A pick is the face, edge or corner on screen. It needs no lasting name, so a face that a later feature split is measured like any other. Only Track this needs a name, because a tracked row must find its source again after a rebuild.

A pick follows a change by what it is, or it goes. In a part it is found again by the part's own name for it. A component's face or edge is found by the very triangles or segments it was drawn with, or a face by its name. A line of a drawing is the line of the same edge. A place in a list, or lying near, counts for nothing.

### Exact and about

One method reads every pair (`crates/soliddraft-kernel-api/src/pair_reading.rs`):

1. The kernel's exact answer, where it has one: planes, cylinders, cones, spheres, tori, lines, circles and corners, trimmed as they are.
2. Otherwise the distance between the two display meshes, sharpened onto the planes, cylinders, spheres, lines and circles they lie on. Its error is the meshes' proven distance from the faces, or an import's own tolerance. An import that writes a cylinder, circle or line as a spline is read as what its points lie on.

Every number carries what it is a distance between, the space it was read in and how closely it is known. Two places decide what it may claim, and no other: `Trust::number` for what a reading knows, and `Number::said` (`crates/soliddraft-app/src/measure/answer.rs`) for the words. A number that may be off by more than half its last place (0.0005 mm, or 0.00005 in), or that comes from a body that is not exact, says "about". The card then says within how much, for every number it shows, or that the shape is not exact where nothing states an error.

- **The nearest points.** A point of a plane or cylinder counts only where the samples show it on the face itself. Closer to the rim than the samples may be off, the samples' own distance and error stand.
- **The kernel's answer** counts only between the bounds the meshes give, and between two parts only when they show the two faces apart: the exact query lists the points where two surfaces are nearest, and a crossing is not one of them.
- **Centre to centre.** Two axes are parallel or not by the angle between them and how well each direction is known. Parallel ones are as far apart as the perpendicular gap, and the angle times the length of the two things is added to its error. So a mate that left an axis a rounding step off changes nothing. Axes that are not parallel have no one gap: the card gives the distance between the two endless lines and calls it "Between the axis lines", or "Axis line to edge line" when one is a straight edge. An axis that leans on a flat face has no distance from it.
- **The rim** of a face or the end of an edge is known as closely as its samples and its body's tolerance together. A point nearer the rim than that may lie past it, and the error says so.
- **A direction** of a body with a tolerance may be turned by that tolerance over its size. The angle and the centre distance carry it.

What the shapes settle shows at once. Otherwise the card shows the drawn shapes' answer, "Working it out…" and Stop, while the closer one is worked out beside the window (`crates/soliddraft-app/src/measure/job.rs`): on a thread on the desktop, in a worker of its own in the browser. Another pick, Escape or Stop ends that work.

### In an assembly

Parts are measured where they stand, at the revision the assembly shows. The face, edge or corner under the pointer lights up. An edge or corner of any part within a few points is taken before a face, also from just outside the part's outline, unless something hides it. Triangles and lines are kept in a tree of boxes for that, made beside the window for a large mesh (`crates/soliddraft-app/src/measure/aim.rs`).

Its part is rebuilt from its file to read it, beside the window, and kept for the next pick. The rebuilt part is drawn again with the body and face behind each piece (`Document::drawn`). The same part is always drawn the same, to the bit, so the piece with the very same triangles is the one that was clicked, however close another body lies. A picture that an older build saved may differ. A face is then known by its lasting name, and an edge stays as it is drawn, which says "about". A mesh, a lattice or a part whose file is missing is measured on what is drawn. The answer follows a part that moves: while it is dragged from what is known, and exactly once it is let go.

### On a drawing

A line stands for an edge of the part, and the part is measured: its length, or the distance to another line of any view, is the part's own, however short the view draws it. The end of a line is the part's corner. Where edges lie over one another, the one that is seen where the pointer is counts, and it lights up: what a section cuts first, then the edge nearest the eye there. That holds in section and detail views too. Where the view hides or cuts the line on its way, the whole edge is measured, and the card says so, with one pick or two.

The part has to be open and as the view shows it. Otherwise, and for an outline that is no edge, a flat pattern or a drawing of an assembly, the view itself is measured. Every number then says so, as in "Length in this view", because what runs towards the reader is left out. There is no such number between two views, across a break, or for where a corner is: the card says what to do instead.

## Mass properties

Inspect > Mass props measures the selected feature, or the part's body when the body or nothing is selected, on a desktop worker. It opens the Props pane when that is closed. The viewport stays interactive while the result is pending, and a part that is still being built is measured once it is there. The pane then shows, first of its rows, volume, area, mass from the assigned material's density, centre of mass and how far off the volume and mass may be, to the same hundredths the `mass_properties` tool gives. In a part of several bodies the body is the one in hand, which the pane names. Without a material or density, mass stays unknown. Editing or opening another part cannot attach an old refusal to the new revision. A new request uses its cached answer immediately or replaces the queued request. One calculation runs at a time; the latest request waits visibly while an active calculation finishes within its work limit. The browser measures in its kernel worker.

On a part whose shape is approximate, such as an imported STEP file that is not exact, every volume, area, mass, centre of mass and inertia says it is an estimate. The label travels with the numbers (`MassProperties::estimate`, `Mass::estimate`), so the panels, the assistant and command line answers, the assembly report formulas that read `Mass` or `Volume` and script measurements all have it. Robot export writes mass into its files and names each link whose numbers are estimates. The drawings, bill of materials and inspection sheet show none of these numbers today.

Distances on such a part, and its edge midpoints, come from its own faces and vertices. They are labelled approximate, with the expected error either side.

A body the app builds within a tolerance is measured over its faces and their outlines (`crates/soliddraft-kernel-catallax/src/approximate/outlines.rs`). Volume, centre of mass, inertia and area are integrals over the faces by the divergence theorem, taken in each face's own two parameters and carried to its outline by Green's theorem, piece by piece between the knots of a spline. No point is searched for, so a freeform body answers in well under a second. Over a closed body the face normals integrate to nothing; where they do not, or a face has no formula, the body is measured as below. An imported body, and what a step made of one or of any body within a tolerance, is measured as below: its faces can stand apart by its tolerance, and outlines would count the gap as material. The stated error is what is left of the normals, the body's tolerance over its area and what a curved outline followed to 0.0001 mm leaves out.

Any other body read from a file or built within a tolerance is measured on its real faces (`crates/soliddraft-kernel-catallax/src/approximate/cover.rs`). Its display triangles only divide the faces up. The middle of each side and the centre of each triangle is carried to the face's own surface, and a side shared by two faces to both, which puts it on their edge. Each search on a surface starts from a corner of the triangle, which lies on the face, because a surface can pass near a point twice, as a cone does past its tip. The integrals come from the flat triangles and from their quarters on the faces, carried on from the two. Area is taken along each face's own direction, so a triangle that is folded or stands off its face does not add to it. The stated error adds what the centres show is still missed to a twentieth of the change the faces made. A corner that is off its face counts only as far as the face curves, because the middles of the sides carry the volume of a flat one. A face that a sample of the triangles does not tell enough of adds its area times how closely it is drawn. It is a likely error from samples, not a bound. Over 0.5% of the volume, or where the display is open, the part gets no volume, area or mass, and the message says why. Each face's own area and centroid come from the same walk, so the Details pane, the hover readout, tracked rows and the assistant show the measured face, marked as an estimate, or the reason there is none. An exact body read from a file is measured the same way when proving its weight would take more than 1,000,000 units, and so is any exact body with a spline face the proof cannot take. A weight that is not proven always says that it is an estimate.

Every request, from the window, the assistant, the command line or a formula, has the same allowance (`MASS_WORK`). Where walking every triangle would take more, a sample spread over every face by area stands for all of them: at least 16 triangles a face and about 1,500 in all. The stated error then also adds three times the sampling spread, and a small badly drawn patch can be missed by the sample. A part that is refused, with the whole allowance to spend, is not measured again while it stays open.

On 303 public STEP files, walking every triangle measured 279, and against OpenCASCADE the worst of those volumes was off by 0.07%, where the triangles alone were off by up to 60%. A deck of 1.5 million triangles and a cord anchor with costly surfaces, both refused for lack of allowance then, are measured from a sample in about 4 s in a release build, within 0.002% of OpenCASCADE.

## Track this

The MCP `measure_entity` tool returns one edge's length or face's area with its outward-rounded endpoints, part frame and geometry hash.

With Measure open on a part, Details shows the answer again with Track this. Enter a value name, or leave it blank for an automatic name, then press Track this. An optional check takes `<`, `<=`, `>` or `>=` and one limit. Bare limits use the measured unit. Length limits also accept the value model's length units. A check passes or fails only when the whole enclosure proves that answer. Otherwise it is unknown.

Tracked rows follow persistent geometry references through edits and feature renames. Each accepted rebuild re-proves the requested quantities. A missing source, pending proof or kernel refusal marks its row stale and its check unknown. The last measured number stays visible for that session. A stale row never blocks the edit or save. Reopening re-proves the definitions; a source still missing has no cached number.

Row definitions share the named values' namespace and undo history. Measured numbers live outside document truth, so reading or re-measuring changes neither revision nor geometry. Track changes the revision and leaves geometry unchanged. `rename_value` also renames tracked rows. Tracked names cannot drive geometry or appear in expressions yet.

MCP example:

```json
{"name":"block_edge","entity":"Boss-Extrude1 · Edge 9","check":"< 12 mm"}
```

Pass that object to `track`; pass only `entity` to `measure_entity`. `model_summary.values` reports the row's current source label, certainty, bounds, frame, proof geometry, stale reason and check state.

## Pairs in tools and tracked rows

A tracked row and the MCP `measure` tool read one scalar between two faces or edges:

| Quantity | Pair | Result |
|---|---|---|
| `minimum_distance` | Any two faces or edges | The shortest distance, respecting trims and holes |
| `point_distance` | Two straight edges | The distance between their midpoints |
| `direction_angle` | Two things with a direction | The acute angle: a straight edge's direction, a circle's or flat face's normal, a cylinder's or cone's axis |

`certainty` is `exact` or `bounded` where the value is proven, with `lo` and `hi` around it, and `approximate` for an estimate, with its expected error in them. A check on an estimate passes only when the whole range does. A request that makes no sense is refused by name: `measure.unsupported-pair` for points that do not suit the quantity, `measure.unsupported-curve` for the midpoint of a curved edge, `measure.angle-domain` when one of the two has no direction.

Track this saves a pair as one row: its quantity and both persistent references, with any midpoint selectors. The row's unit follows the quantity, mm or deg; an angle check takes a degree limit, and a bare limit on an angle row is in degrees. Either end going missing, as when a fillet removes an edge, makes the row stale with `measure.unresolved-reference` and the end's name; no nearby edge takes its place. A stale pair names both ends as they were defined. Undo, save and reopen keep the definitions; proofs are always fresh.

MCP: `measure` takes `a`, `b`, an optional `quantity` (`minimum_distance` by default, `point_distance`, `direction_angle`) and, for `point_distance`, `a_point` and `b_point` set to `midpoint`. Its result names the quantity, unit, value, bounds, certainty, frame, geometry, `source_revision` and both sources with their persistent references. `distance_mm` repeats a proven minimum distance and `gap_mm` a face gap, for the earlier callers of this tool; a refused pair returns no number. `measure_entity` with `quantity: midpoint` returns one enclosure per coordinate. `track` takes `entity_b`, `quantity`, `a_point` and `b_point` for a pair:

```json
{"name":"diagonal_gap","entity":"Boss-Extrude1 · Edge 4","entity_b":"Boss-Extrude1 · Edge 7","quantity":"minimum_distance","check":"< 32 mm"}
```

## Sketch guides

While drawing, the sketcher snaps to points, line midpoints, level or plumb alignment with the previous point and curves, in that order, and every snap a click lands becomes the relation it showed: a line started on a midpoint keeps a Midpoint relation, and one drawn plumb keeps Vertical. Coincident and horizontal or vertical relations share coordinate values when making profiles. Snaps onto an axis-aligned sketch edge inherit its constant coordinate, including through midpoint references. Fixed points and the sketch origin supply their stated values. The edges and corners of the part catch in the same way: corners, the centre of a round edge, the middle of a straight one, and anywhere along any of them, seen along the sketch's normal. At the same place the sketch's own geometry wins, and an edge the view hides behind the part does not catch. Lines also run parallel, square or tangent to the edges the pointer passed last. Such a snap becomes a relation to the edge or corner by its persistent name, so the sketch follows the part ([modelling](modelling.md#sketch-relations-to-the-part)). A chain of lines turns at a corner of the part and ends on a point of the drawing or the origin, so an outline can be traced round the part. A circle, arc or polygon that passes the place a click landed on, with no point of its own there, keeps a construction point on it. While Ctrl (Cmd on a Mac) is held the part does not catch, and the hint says so when something of the part has. Smart Dimension takes an edge or corner of the part as a pick; a size the part alone sets is placed as a reference dimension, and a point dragged onto one with Select stays attached to it. The Auto relations switch in the viewport corner turns this inference off: the point then stays under the pointer and nothing is inferred, while existing and hand-added relations still solve. Draw construction makes new entities construction geometry, outside the profile. Neither switch changes the document or adds an undo step.

Centreline in the Sketch tab's Draw group starts a construction line chain directly. Its preview and placed guides are dashed, use the usual line snaps and retain their relations, but do not enter profiles. It preserves the Draw construction preference used by Line and the other drawing tools. X toggles selected entities between construction and profile geometry while retaining their constraints. Construction flags persist in saved sketches; the drawing preference lasts for the edit session.

Other frames, tracked rows across components and row removal remain follow-up work.

The pre-tracked-values fixture `crates/soliddraft-model/tests/fixtures/bracket-inch.dwprt` is copied from the `application-loop` artifact of hosted run 41034351115 on V1 merge 2 merge commit `aec6be4bc0aacc7369a1f8b778f6c3b6f9aa9fa0`. Its recorded hashes are checked without regenerating it.

The batch 1 fixture `crates/soliddraft-model/tests/fixtures/measure-batch1.dwprt` is the `measure` scenario's `measure.dwprt` from the `application-loop` artifact of hosted run 41137611800 on main `3403d2134d5f1d8e76e6f2d143eedd48648fdd5f`. U3 opens and re-saves it without regenerating it.
