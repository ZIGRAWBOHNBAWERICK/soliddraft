# Modelling

SolidDraft is a parametric modeller: sketches with constraints, extrusions that
add or cut material, fillets and chamfers, persistent references that survive edits,
undo and redo, and a native file. This page covers the crates that do it. The screens on
top of them are described in [DESIGN.md](DESIGN.md).

## Bodies and Combine

Use New body before adding the first feature of a separate solid. Select a body in the
tree, or select one of its faces, to target later features at that body. The tree and
history show which body each feature acts on. Each body rebuilds independently.

Combine takes a target body, a tool body and Union, Subtract or Intersect. The result
replaces the target and consumes the tool. Other bodies stay unchanged. Undo restores
both inputs. Edit the Combine feature to change its operation or tool. A refused
Combine leaves the part and its undo history unchanged. In a script or a tool call the
operations are `join`, `cut` and `common`.

When both bodies are imported meshes, or Combines of them, Combine joins and cuts them
triangle by triangle and the result stays a mesh. Faces of the two that lie in one plane
are kept once or dropped, as the operation needs. A result that would touch itself only
along an edge or at a point is refused, since no solid holds it, and so is one with no
material left. A mesh combined with a modelled body, or with a body that has later
features, combines as any two solids do.

Part files save every body's features and their stable body identities. Existing
single-body files keep their format and load into the original body. Parts with new
bodies use `soliddraft-part/3`, so older applications refuse them instead of joining
the bodies by mistake. A part of
several bodies is exported and drawn with every body: STEP writes them as an assembly,
IGES, STL, 3MF and OBJ put them all in the one file, and a drawing's views show each body
hiding the others. Combine the bodies into one solid before exporting STEP with
manufacturing information or a 3D PDF.

## Feature property panel

While a feature is created or edited, the side area turns into its property panel. OK,
Cancel and Preview sit at the top. The fields below come in sections that fold. The
common choices start open and the rest start folded. Direction 2 and Thin feature have a
tick box. Ticking one opens it, and untick it to drop the choice. A section you open stays
open for that kind of feature until the app closes. Enter applies the feature and
Escape cancels it. When the side area is hidden, it shows for the panel and hides again
when the feature closes.

The Create menu at the top of the palette's Create group lists every command that adds
or removes material, with its shortcut. The pin on a row puts the command in the palette
or takes it out. Every command starts pinned. The pins are kept in the settings file.

## Precision

**Precision** on the Inspect tab says how precise the part is, and the whole assembly on an
assembly's Inspect tab, imported or made here. One press measures it while you keep working,
with progress and Cancel, and answers in one sentence:

- A part that is exact is said to be. Faces fitted to a shape no face can hold exactly are
  named with how far off they are.
- Of a part that is not, it says how well its faces meet: at points along each edge, how far
  the edge is from the faces that join there. The largest distance is marked on the model, and
  **Show** brings it into view. It is measured, so it reads "about"; for a part built here the
  sentence adds the distance no edge exceeds, where one can be given.
- Of an assembly, it says how many of the parts shown are exact and which is the least
  precise. Each distinct part is measured once, with the holes and cuts the assembly makes in
  it. Parts that are surfaces, a part whose faces could not be measured everywhere, a lattice
  and a part that could not be measured, as a mesh or one whose file is gone, are each counted
  apart, and the volume says how many parts it leaves out.

Volume and area follow, each with how sure it is. **Details** has the ten worst places, the
kinds of faces, the mass where the density is known, each part of an assembly, and how many of
the part's own steps a second method, the distance field, could build too. That last count
says how the part was built, not how closely it was printed or cut.

Precision measures and changes nothing: it does not make an imported part exact, and the
answer is not saved. After an edit the window has [the same banner](assemblies.md#views-that-are-behind)
as every view that is behind, and Update measures again. The code is `crates/soliddraft-app/src/precision/`; the kernel measures the
edges in `Kernel::edge_gaps`.

### How closely the faces meet

The properties of a part that is not exact show the same measurement without asking for it:
with nothing selected under the part number, and as rows of a selected body or feature.

- **Largest gap** is the largest distance found between an edge and a face it joins. It is
  measured along every edge when the part opens or a step is built, so it is there again after
  saving and reopening. The edge's own curve is followed, at 17 places and then between them,
  and not the line the display draws for it. A number the file carries about itself is never
  taken for it.
- **File states** appears only when that gap is larger than the file says its points may be
  off. It names the edge and says what is off: the edge from one of its faces or from all of
  them, or the corner at its end. A part keeps what its file states through later steps. Where
  the widest gap of a part is one its file allows and another body's is not, the line for the
  part gives both.

Neither keeps a part from opening or being edited. `model_summary`, `feature` and
`mass_properties` give the assistant the same as `accuracy`. The words are in
`crates/soliddraft-app/src/fit.rs` and the measurement in `Kernel::body_fit`.

## Extrusion options

An extrusion or cut has these choices besides its end and depth:

- From starts it on the sketch plane, on a plane or planar face, on the plane through a
  vertex, or at an offset from the sketch plane. The offset is measured along the first
  direction, and Reverse offset measures it the other way. A plane or face at an angle
  to the sketch starts each point of the profile where the line along the first
  direction meets it, so the start and a blind end lean with it. Blind, Through all, Up
  to face and Direction 2 work from it. A curved face starts each line of the profile
  where it first crosses the face along the first direction, and the end is the face
  moved the depth along that direction. This works on the round face of a rod made from
  one circle, on a revolved dome or cone, and on spline faces. On the wall of a spline
  extrusion the profile can also join the part or cut it along that face; on other spline
  faces use Merge result off. Flip turns
  the direction, so the crossing may change. Blind, Through all and Direction 2 work from
  a curved face. A face or vertex of another body works as a start when Merge result is
  off.
- Some starts are refused by name: a plane that contains the extrusion direction, Up to
  next from a plane at an angle, and Up to next or Up to face from a curved face. A
  curved face that the sketch reaches past, and a cylinder with other features on it,
  are refused with the reason. A start on a ring (torus) face is refused.
- Up to face stops where each line of the profile first meets the picked face: a planar
  face at any angle, a cylinder, a sphere, a cone without its tip, or a spline face such
  as the wall of a spline extrusion or the side of a loft. The face may lie on another
  body, so a new body with Merge result off can grow up to a face of the part. A profile
  that reaches past the face is refused with the reason, as are a ring (torus) face and the
  tip of a cone. The new solid can join the part, or cut it, along the wall of a spline
  extrusion. Along another spline face, joining and cutting are refused with the reason;
  with Merge result off the new solid is a body of its own.
- Flip direction turns the first direction round. An offset start turns with it.
- Merge result joins an extrusion or revolve to the body it grows from. Off makes it the
  first feature of a new body. Turning it on again moves it back into the body of the
  nearest solid feature above it.
- Direction 2 also goes against the first direction from the same start, blind, through
  all, up to the next face or up to a face. With a length both ways the extrusion is one
  sweep through its start. With a face limit, a draft or a sharp taper it is one sweep each
  way.
- Thin feature sweeps a wall along the sketch's lines, arcs and circles instead of the
  closed regions: on one side (outside a closed contour unless reversed), centred, or on
  both sides with two thicknesses. An open chain's wall gets a straight end at each end.
  A wall along a spline or an ellipse is refused.
- Selected contours extrudes only the ticked closed regions. None ticked extrudes every
  region. A contour is named by the sketch curves around it, so moving them keeps it and
  deleting one loses it.

Draft slopes the sides by its angle from where the extrusion starts, inward as it goes, or
outward. The shape is sloped first and then joins or cuts the part, so a boss that starts on
a face, a cut that starts in the air and a cut from inside the part all keep the profile's
size at their start. With Direction 2 each way slopes from the start. It is refused from a
curved start, with a thin feature and beside a sharp taper, with what to use instead, and
when the sides meet before the extrusion reaches its end.

Sharp taper narrows the sides by its angle as they leave the start, with sharp corners
where they meet; a negative angle widens them, and each hole in the profile widens as
the outside narrows. It starts on the sketch plane, at an offset, or on a parallel plane
or face, goes a set depth or through all, and with Direction 2 tapers each way from the
start. Outlines of lines, arcs and full circles, with or without holes, taper exactly:
each line wall is a plane and each arc wall a cone of the taper angle, and two walls
that meet at a sharp corner share the curve where they cross. Outlines with an ellipse
or a spline taper too, with each wall fitted within 0.01 mm of the true tapered wall.
A sharp taper up to the next face or up to a face, one from a tilted or curved start,
and one on a thin feature are refused with what to use instead.

Hole stops Up to surface on a curved face or on a planar face at any angle, where each
hole's sweep first meets it, as Up to face does for an extrusion. Offset from surface on
a planar face at an angle
ends on that face's plane moved the offset across it. Holes with a counterbore build
both ways; a countersink or drill point with these ends, and an offset from a curved
face, are refused with what to use instead.

From, Direction 2, Thin feature and Selected contours require `soliddraft-part/6` or
later. See [Native files](#native-files) for the full version chain.

## Loft

Loft joins two or more closed sketch regions or planar faces, in the order shown in
its profile list. Add profiles from the list or select sketches and faces while the
Loft editor is open. Use Up and Down to change their order. Ruled uses straight sides
between each pair; Smooth passes a smooth curve through all profiles. The preview
uses the same exact build as Apply. Loft is hidden while a sketch is open.

Each sketch must contain one closed region, including any holes. Corresponding holes
must have the same nesting. Face profiles accept exact boundaries of lines, arcs and
full circles with an exact frame. Other faces need a closed sketch instead.

Loft pairs the profiles by shape. Each later loop starts at the point that best matches
where the first profile's loop starts, so profiles drawn from different corners, or read
from faces, loft without a twist.

Guide rails steer the sides between profiles. Add them in the Loft editor or with the
`rails` list of the `loft` and `edit_loft` commands. Each rail is one line, spline or
arc of less than a half turn. It starts on the first profile and meets the matching
point of every later profile. A rail that starts at a corner of the first profile decides
which corner of each later profile it matches, so rails through corners a quarter turn
apart twist the loft with them. A loft takes up to sixteen rails, each from its own point;
with three or more, each section between the profiles bends to meet every rail. A guided
loft is fitted within 0.01 mm. Removing the rails gives the exact loft back.
Where Catallax cannot prove a loft without rails exact, as between profiles at right
angles, it fits that loft within 0.01 mm instead.
Catallax refuses profiles it cannot verify as a solid without crossing or folding.
The editor explains the refusal and keeps the existing part.

Spline displays try certification first.
When the native result instead meets its preset measured display rule, the feature shows no status mark.
Its Details row "Answered within a stated bound" records the 0.01 mm limit, measured surface deviation and measurement method against the retained boundary.
This display result remains separate from the exact part's proof and from certified exports.
A deviation above the limit or a request that cannot finish within its work allowance still refuses and retains the part.

The `loft` and `edit_loft` commands accept `profiles` as an ordered list of sketch names
or face labels, and `shape` as `ruled` or `smooth`. For example,
`{"op":"loft","profiles":["Sketch1","Sketch2"],"shape":"ruled"}`.
Profile sources, order, and shape are saved in the part and restored by undo and redo.
`ci/scenarios/loft.json` retains the two-profile checks and adds a bulged Smooth loft
through square profiles of width 2, 4 and 2 mm at z = 0, 3 and 6 mm. It checks the
`4596/70 mm³` volume, refused edits, fresh-process reopening and STEP export.

## Sweep

Sweep carries a closed sketch along a path: a chain of lines and arcs, one spline, or
one helix. The path starts on the profile, and the profile keeps its placement. Round
profiles sweep through chains of lines and arcs as polygons do. Ellipse and spline-edged
profiles sweep along a line or along a spline that keeps direction. Through an arc, or
turned by a twist or a guide, they are refused with what to draw instead.

The Profile setting says how the profile turns. Keep direction moves it without
turning it. Turn with the path turns it only as much as the path turns, with a turn
axis to set where the path doubles back. A helix turns the profile about the helix
axis as it rises, which a thread or a spring needs. Keep direction along an arc and
Turn with the path along a spline are grey and say what to use instead.

Along one line, arc or spline, the profile can also turn by a twist or follow a guide.
Twist adds a rotation about the path, in degrees, spread evenly along it. A guide is a
second path that the profile keeps facing at the same fraction of their lengths. Add
guide starts it as a copy of the path beside the profile, so nothing turns until its
points move. A twisted or guided sweep builds within the part's accuracy rather than
exactly, like a helix. Twist and Add guide need
a path of one piece; along several segments or a helix they are grey and say so.

Offset the path sweeps along the path's offset instead of the path as drawn, measured as
for Split and Imprint below. The profile keeps its placement and moves as the offset does,
so draw it where the offset starts for a body that runs beside the path. A helix has no
offset, and a guide is always used as drawn.

The `sweep` and `edit_sweep` commands take `twist_deg` and a `guide`, given as
`{"start":[...],"end":[...]}` or `{"start":[...],"segments":[...]}` with one line, arc or
spline. `edit_sweep` keeps the saved guide and twist unless they are given again, and
`clear_guide` removes the guide. A part saved with neither keeps the bytes it had. Both
take an optional `offset`, as `split` does; `edit_sweep` without it uses the path as drawn.

## Crates

| Crate | What it holds |
|---|---|
| `soliddraft-sketch` | Sketches: points, lines, arcs, circles and construction geometry with relations and dimensions, solved by ezpz behind an app-owned interface, and the closed regions they make. It depends on the kernel interface's profile types only, not on a kernel. |
| `soliddraft-model` | The part document: features, the command layer with undo and redo, rebuild, persistent references, native files. It talks to a kernel only through the `Kernel` trait. |
| `soliddraft-cli` | Adds `soliddraft part [--json] <part.dwprt>...`, which opens part files, rebuilds them and reports every feature's state. |

## Sketches

The sketch model is the one the sketcher was built on, moved into `soliddraft-sketch` so
the model crate stores what the interface edits. Entities own their points: a line has
two, an arc a centre and two ends (counter-clockwise from start to end), a circle a
centre and a radius. Points of different entities are joined by coincident relations,
the SolidWorks and ezpz way, so an entity can be deleted without rewriting its
neighbours. Entity 0 is the origin, a fixed point. Ids are never reused.

| Entities | Relations and dimensions |
|---|---|
| point, line, arc, circle; any of them can be construction geometry | coincident, point on a curve, horizontal, vertical, parallel, perpendicular, tangent, equal, midpoint, concentric, fixed; aligned, horizontal and vertical distance, point-to-line distance, angle, radius or diameter |

`solve::solve(sketch, drag, analyse)` moves the geometry until the relations hold and
leaves a `SolveStatus` on the sketch: empty, under defined (with the entities that can
still move), fully defined, over defined (with the relations that could not hold), or
failed. It never fails on an inconsistent sketch: it keeps the solver's best compromise
and names the relations that do not hold. A dragged point is a low-priority wish, so real
relations win.

The status is measured, in one place: `Sketch::broken_relations` (`holds.rs`) takes each
relation's error from the solved geometry and lists those out by more than 1e-6 mm, the
distance within which the ends of a profile join. Far from the origin it allows for the
rounding of the coordinates themselves, up to 1e-4 mm. A relation on something that came to
nothing, a line of no length or a circle of no radius, does not hold either. What the solver
says of its own equations is not asked.

Shape builders (`rectangle`, `rounded_rectangle`, `circle_at`, `slot`, `polyline_loop`) add
fully defined geometry and return the dimensions a user edits.

A line given only by its two ends loses its direction when they meet, and every equation on
that direction is then met by a line of no length. So directions are dealt with before
positions (`solve/direction.rs`):

- Lines, radii and axes with known angles between them turn as one, as in Bouma and others,
  "Geometric constraint solver", Computer-Aided Design 27(6), 1995. A set with something
  level, upright or held in it has no turn left. A relation that contradicts those before it
  is left out of the solve and named.
- What does not lie the way it is asked to is turned there at its own length, then the joints
  are closed with as little change of lengths and slopes as possible, as in Sorkine and Alexa,
  "As-rigid-as-possible surface modeling", Symposium on Geometry Processing, 2007. Of lines
  that turn as one the longest stays.
- The solver starts from there. It finds one direction for each set that can still turn, held
  by a point at a fixed distance, so nothing can shrink out of its relations.

Points joined by coincident relations are one point to the solver. What is held, the origin
and curves projected from the part, is never moved, and what is joined to it is exactly there.
A drag is undone when it leaves a relation further out than it would be without it.

The solver keeps each point on the side of a line where it was drawn, or where turning the
line leaves it, so a sketch whose every solution has it on the other side reports the relation
as not holding.

The solver is [ezpz](https://github.com/KittyCAD/ezpz) (MIT), pinned to commit
`915882cc731da31042ce494c89b10334ee57837a` (release 0.2.29) since it has no tagged
releases. Only `solve.rs` uses it, and no ezpz type is public, so planegcs or a
home-grown Gauss-Newton solver can replace it. It converges to 1e-11, so solved corners
land within 1e-9. A line and an arc that share an end are tangent through a right angle
between the line and the radius at that end: ezpz's line-to-circle tangency lets a
shared end slide along the circle with almost no change in the residual.

`Sketch::regions` turns the non-construction curves into closed regions: ends join
through coincident relations or within 1e-6, loops nest by containment, outer loops run
counter-clockwise and holes clockwise, and regions and loops are ordered by entity id so
the same sketch always gives the same order. A region becomes a kernel `Profile` on the
sketch's plane, and every profile segment remembers the sketch entity it came from. An
arc traversed against its own direction, such as a concave bite out of an edge, becomes
`Segment::Arc { clockwise: true }`.

## Features

| Feature | Parameters |
|---|---|
| Reference plane | an origin plane, earlier reference plane or persistently named planar face, plus a signed offset in millimetres |
| Sketch | an origin plane, reference plane feature or planar face by persistent name, optionally offset along its normal, and a sketch |
| Extrude | a profile (a sketch, or a built-in rectangle or circle on a reference plane), boss or cut, blind depth or through all, reversed or not |
| Revolve | a sketch, an axis by point and direction, an angle, and boss or cut |
| Extrude end | blind, through all, up to the next boundary, or up to a face by persistent name |
| Fillet, Chamfer | edges by persistent name, radius or distance |
| Hole | a planar face by persistent name, centres in the face's sketch frame, diameter, blind depth or through, flat or drill-point tip, counterbore or countersink, stages at either end, and a cosmetic thread |
| Thread | the round edge of a shaft by persistent name, and the same cosmetic thread as a hole |
| Slot | a reference plane or planar face, the centres of the run's two ends in its sketch frame, a width, a flat, rounded-U or half-round floor, round or square ends, and a blind depth or through |
| Parting plane | an origin plane, reference plane or planar face with an offset, two tilts, the part's draft and its wall |
| Rib | the parting plane, a planar face or the parting plane to stand on, a line's two ends in its sketch frame, a height, a thickness or a share of the wall, how it ends, and its own draft or none |
| Boss | the same start, centres in its sketch frame, a diameter, a height, a hole's diameter and depth, and its own draft or none |
| Lip | a planar face, an inset or none, a width, a height, a clearance, lip or groove, and its own draft or none |
| Snap hook | the same start as a rib, places with a direction each, a width, a thickness, a length, a catch, a lead-in slope, a clearance, hooks or windows, and its own draft or none |
| Base flange | a sketch, a thickness, an inside radius, a K factor or bend table, a width for an open sketch, and a side |
| Edge flange | an edge by persistent name, a length, an angle, an offset and width along the edge, a setback, a relief and a direction |
| Linear and circular pattern | a direction and spacing, or an axis and angle, and the number of copies; a linear pattern can add a second direction and leave copies out; copies the body and unites the copies with it |
| Mirror | a reference plane or a planar face, and the features to mirror or none for the whole body; for the whole body, whether the original stays |
| Draft | faces by persistent name, a neutral plane (reference plane or planar face), an angle and the pull's sense |

The first boss creates a solid in the target body. Later bosses add material to that
body, and cuts remove material from it. See [Bodies and Combine](#bodies-and-combine)
for how to create and select another body. Every closed region of the sketch is swept;
four circles make four holes. Through all reaches past the far side of the body's bounding box.

A sketch on a face of the part lies on the face's plane with its normal pointing out of
the material. Its X axis is horizontal when the face is not, and the world X axis
projected onto the face when it is; its origin is the world origin projected onto the
face. Both datum and face sketches can store a signed offset along that normal.
Face offsets follow the named origin through edits and coplanar splits and merges.

The Solid ribbon's Plane button creates a reusable plane. Select its source in the
tree or click a planar face, then set the signed Offset. Each plane has its own name
and visibility eye. Hiding a plane keeps the part visible. Select the plane and start
Sketch, or choose it in the Mirror editor. References store the plane's identity,
so renaming it keeps its sketches and mirrors attached. An unavailable source raises
a repair prompt. Plane definitions, names and visibility survive save and reopen.

For sketches attached directly to a face, blind and through-all extrusions retain that
face in the kernel recipe. Their start plane and normal stay exact, including on angled faces with irrational unit
normals. Without an offset, the tool starts on that face; no epsilon moves it outside.
The kernel's coplanar Boolean rules decide the shared face. Boundary-limited extrusions
and sketches on separate reference-plane features still use the world-space frame path.

A hole's faces are named by the hole's place in the point list and the part of the hole: entry, counterbore wall and floor, countersink, wall, floor or tip. A stage's faces add the stage: `Hole 1 stage 2 wall`, `Hole 1 far countersink`. A slot's faces are named by the part of the slot they are: floor, left and right wall, left and right round, start end and far end. Left is on the left of the run seen from the side the slot is cut from. A pattern's or mirror's copy faces are named by the copy number and ranked by the names of the faces they copy, so editing the spacing, the count or an earlier feature keeps them. A face merged from several has all of their names, and so do its copies and its shell or offset wall. Parts saved before these names were kept refer to such a face by its number alone. The first edit after opening gives those references the names, so a face that is removed later is asked for again and its reference moves to no other. A part with configurations keeps the numbers, since each configuration counts its faces its own way, and so do features that are not built, mates and drawings. A grid's copy in row `j` is `Copy i,j`; the first row keeps the plain number. A drafted face keeps the name of the face it tilts. An extrusion up to a boundary starts on its sketch face like every other extrusion.

### Mirror

Mirror takes a Source, as the patterns do. A feature selected when the command starts is
the source, and clicking features in the tree while the form is open adds or removes them.
A source is a boss, cut, hole, chamfer or round, and each one is added beside its original,
in the tree's order. A mirrored cut or boss copies the shape the original built. A mirrored
hole is drilled again at the mirrored place. A mirrored chamfer or round is made on the edges
that are the images of its own, so a chamfer round a hole needs the hole too, unless the
part already has that edge. A chamfer with two distances and a round with two radii cannot
be mirrored.

With no source the whole body is mirrored, and Keep original says whether the two are
joined. A mirror is refused when an image misses the part, when a mirrored boss does not
touch it, and when material would go into a hole or a cut.

Scripts and MCP use `mirror` with `plane`, `keep_original` and `features`, a list of feature
names that is empty for the whole body.

### Hole stages

A hole can carry stages at its near end, where it starts, and at its far end, where a
through hole comes out. Each stage is a bore, a spotface or a countersink with its own
diameter and depth or angle. Open Stages in the Hole form and use Add near stage or Add
far stage. Near stages are listed from the face inward and far stages from the far
face inward. The Hole Wizard's head, its countersink under a counterbore, its clearance
above a countersink and its far side countersink become stages of the same stack.

Each end's diameters shrink toward the core, and the stages from both ends must not
meet. Far stages need a through hole. The app refuses a countersink directly
inside another countersink, and stages on a slot hole or on a hole that ends at the
next face or on a curved or tilted face. The core keeps its diameter and its faces keep their
names when a stage changes, and a stage keeps its name when another stage at the same end
changes size.

A drawing's hole callout lists the stack from the near face: the core, then each stage
with its symbol, then the far stages after `FAR SIDE`. Bores show the counterbore
symbol, spotfaces `SF` and countersinks their diameter and angle. A style can change
the spotface and far-side text.

### Grid patterns

A linear pattern can copy its seed in a second direction. Tick Second direction in the
pattern's form and set the rows, the row spacing and the row direction. The seed is one
feature, such as a hole, a slot or a cut. Leave out lists every copy as a check box; clear
a box to leave that copy out. A grid of more than 400 copies shows how many are left out
instead, and the `edit_pattern` verb's `skip` list sets them. The original cannot be left out. A grid copies at most 1000
times in each direction.

Copies are numbered by column and row from the seed. A reference to a copy holds through
a spacing or count edit, and so does a reference to any copy that is left in when another
is left out.

### Slots

The Remove group's Slot command cuts a slot, a recess or a channel along a straight run.
Pick a planar face or a reference plane, or the command starts on the face that is
selected. The run goes between two centres in the plane's sketch frame. Kind chooses:

| Kind | Ends | Floor |
|---|---|---|
| Mounting slot | Round | Flat, or through |
| Recess | Square | Flat, or through |
| Rounded U | Square | Flat, joined to the walls by rounds |
| Half round | Square | A half circle as wide as the slot |

A rounded U or half round needs a depth, and a half round must be at least half its
width deep. A run whose end lies past the edge of the part leaves that end open. Cut the
other way cuts along the plane's normal instead of into it. The `slot` assistant verb
takes the same choices.

Feature recognition reads these cuts back from a STEP file without the part's history:
a mounting slot as a slot, a flat recess in flat stock as a recess, and the others as
channels with their section, width, depth and length. A channel's depth is measured
from the highest point of the stock above its middle, so a recess along a round bar
reads from the top of the bar.

### Sheet metal

A sheet metal part starts with one base flange, which holds the sheet settings for the
whole part: the thickness, the inside radius, and a K factor or a bend table. Edge flanges
fold from its edges.

The Sheet metal group on the Solid tab has Base flange, Edge flange, Flatten and Flat DXF.
Flatten shows the flat pattern on screen, with its size and every bend line, and exports it
from there. Base
flange starts from a sketch, and its form holds the sheet settings and the bend table. Edge
flange folds from the edge you click, also offered in that edge's right-click menu. Edit
feature opens either form again. A setting the flange works out for itself, such as its
relief, has a box: ticking it starts from the value in use. A flange with a setback of 0
that is narrower than its edge has no notch beside it, so its relief box is off. Ticking "Use
a bend table" starts with a row for each bend the part has, holding what the K factor
gives, so the flat size stays as it was until you type your own numbers. Switching the
table between Deduction and Allowance converts each row, so the flat size stays; a switch
that would need a number below zero is off. Base flange is off once the active body has a
solid.

| Command | What it does |
|---|---|
| `base_flange` | Starts the part from a sketch. |
| `edit_base_flange` | Changes the thickness, radius, K factor, bend table, width or side. |
| `edge_flange` | Folds a flange from a straight outside edge. |
| `edit_edge_flange` | Changes a flange's size, angle, position or relief. |
| `flat_pattern` | Returns the unfolded part. |
| `export_flat_dxf` | Writes the unfolded part as DXF. |

Flat DXF, also in the File menu and the body's right-click menu, writes the flat pattern at
full size in millimetres. The outline and holes are on layer `OUTLINE`, and the bend lines
on `BEND_UP` and `BEND_DOWN`. A spline in the outline goes out as short lines.

### Flat pattern on a drawing

A new drawing of a sheet metal part shows the flat pattern beside the formed views, with
its width and height. Flat pattern, on the drawing's Views tab, places another; in an
assembly drawing, click an edge of the sheet metal part first. Over MCP and in scripts the
tool is `drawing_flat_pattern`.

The view is the same flat pattern the DXF is written from. A line that folds up is a chain
line and one that folds down a phantom line, each with a note such as `UP 90° R2`. Bend
table, on the Annotate tab, lists every bend's direction, angle, radius and allowance.
Dimensions hang on the part's edges and bends, so the view, its notes, its table and its
dimensions follow the thickness, the radius, the flanges and the configuration after
Rebuild. A part that cannot be unfolded says why where the pattern would be. A flat view
can be cropped, broken and magnified in a detail view; it cannot be sectioned or projected
from. A drawing's PDF, DXF and SVG sheets carry it, with the bend lines on `BEND_UP` and
`BEND_DOWN` in the DXF.

A closed outline makes a flat plate, thickened along the sketch's normal. An open chain of
lines makes a strip `width` wide with a bend at each corner, and its sheet lies on the left
of the first line drawn. `flip` puts the thickness on the other side.

An edge flange folds towards the face its edge is on, or away from it with `flip`. Its
length runs to the outside of the bend, or covers only the straight part with
`"length_from": "flat"`. The bend normally starts far enough in that the outside of the
part stays where the edge was. For a bend past 90° that is the outermost point of the
bend. `setback` sets where the bend starts instead. `offset` and `width` make a flange
narrower than its edge. Each end with sheet beside it then gets a square relief notch,
one thickness wide and one thickness past the start of the bend unless `relief` gives its
size. That includes an end where the sheet carries on past the end of the edge: round a
rounded or chamfered corner, at an inside corner or round a window. A shallow flange can
lie past its edge there, and the notch then reaches out as far. Where the sheet carries on,
the unfolded flange can lie against it with no gap, so the two share one cut line.

The solid is made of flat pieces and round bend pieces, so holes, cuts and fillets work on
it as on any other solid.

A new part starts with a K factor of 0.44. A bend takes up angle × (inside radius + K ×
thickness) of flat sheet, with the angle in radians. A bend table replaces the K factor.
Each row gives a thickness, an inside radius, an angle and a measured number: a deduction,
which is how much shorter the flat sheet is than the two outside lengths, or an allowance,
which is the flat length of the bend. A bend uses the row that matches it exactly. With no
such row there is no flat pattern, and the message names the row to add.

The flat pattern is worked out from the finished part each time it is asked for, so it
follows every edit. It holds the size, the outline, the holes, and each bend line with its
direction, angle and radius. It is seen from the base flange's upper side, the side its
sketch's normal points to. For an open chain that is the side of the drawn lines. Only
cuts through the sheet are in it, and a countersink counts at its smaller size. A pocket,
a boss or a mirrored copy of a flange has no place in it, and the pattern is refused. A
mirror that replaces the part, as in an [opposite hand](assemblies.md#mirror), turns the
whole sheet over, and the pattern is then the mirror image. It is also refused when two parts of the sheet would unfold onto each other, and the message names
the flanges.

A hole or cut that crosses a bend is refused, also when the flange or an edit puts the
bend over it. So is a flange whose bend would take more than the sheet behind its edge, a
flange that no relief can free from what stands beside it, and a relief that cuts the part
into pieces. So is a flange that starts right where another bend ends, since the two need a
relief between them. The app refuses a
flange from an edge that runs at an angle to the model's axes, or from a tilted piece of
the sheet. An open chain can still have bends at any angle.

Parts with flanges save as `soliddraft-part/13`.

### Plastic parts

A moulded part has one parting plane, where the halves of its mould meet. It is a plane in
the tree, so sketches can lie on it, and it holds two numbers for the whole part: the draft
and the wall. A new one lies on the Top plane with 1° and 2 mm. It can sit on any reference
plane or flat face, at an offset, and tilt about both of its axes. Its normal is the pull,
the way the mould opens.

The Plastic group on the Solid tab has Parting plane, Rib, Boss, Lip and Snap hook. Where the
window has no room for every tool, this group and Sheet metal fold into a menu each first. Each of
the last four stands on the parting plane or on a flat face square to the pull, rises away
from the material and narrows by the draft. Click the face, and for a rib, boss or hook
click it again to place the end of the rib or one more of the others. A face at another
angle to the pull is refused with the reason.

| Feature | Sizes |
|---|---|
| Rib | A centre line, a height, and a thickness at the foot: 60% of the wall, another share, or its own millimetres. Each end runs on from where it is drawn to the first thing on its line. A wall as high and as wide as the rib takes the end in, and the rib fills the room up to the wall's face, also where the wall leans or curves. At something lower or narrower, such as a low rib or boss, the rib ends inside it with a face of its own. Where nothing is in the way it stops as drawn. |
| Boss | Centres, a diameter at the foot and a height, with or without a hole. The hole's diameter is at the boss's top, and it can go deeper than the boss. It is cut through whatever the boss stands on or in. |
| Lip | A width and a height. It follows the outline of the face it stands on, inside it by the wall and the clearance, or by an inset of its own. As a groove it is cut, wider and deeper by the clearance. It goes round the holes in its way at the same distance as from the outline. Outlines of lines and circular arcs only. |
| Snap hook | Places with the way each catch points, a width, a thickness, a length to the catch, how far the catch stands out, and the slope that bends the hook on the way in. As windows it cuts the openings for those hooks through the other part's wall, flat or round, at any angle. |

Each of them stays one piece with the part. One that would stand apart, a cut that takes
nothing away or parts the body, and a window that does not go through the wall are refused with
the reason. A foot may lie partly over an edge.

A size is measured where the feature starts. Each feature takes the part's draft unless it
sets its own, so one edit of the parting plane changes them all. An extrusion's taper is a
value like any other: set it to `=PartingPlane1.Draft` in the values table and the wall
follows too. Nothing tilts the faces of a finished body; a wall is made at its slope.

Snap hook shows how far the plastic stretches at the foot as the hook snaps in, for a beam
of constant section: 1.5 × thickness × catch / length². Compare it with what the plastic
allows, which differs from one to another.

In scripts and over MCP the commands are `parting_plane`, `rib`, `boss`, `lip` and
`snap_hook`. The last four take `feature` to change a saved one, and `start`, a face's name
or `parting`. `crates/soliddraft-app/tests/scripts/moulded-housing.ts` makes a housing.

**Draft check** (Inspect, Surface quality) colours the part's faces and lists those that lean
from the pull by less than the part's draft, or than another angle you type. A face at the
angle passes. The angle is read from each face's own surface; a spline face or an
approximate body is read from its display and says "about". The catches of snap hooks are
always listed, since the mould needs a slide or a window to form one, in mirrored and
patterned copies too. The check reads how far a face leans and not which way, so a wall that
narrows toward the wrong half passes. Nor does it look for other places the mould cannot
reach. The answer says so. Over
MCP and in scripts it is `draft_check`. The assistant asks `measure_entity` for `draft` of
`part` or of one face.

### Threaded holes

A hole can be tapped. Set Thread to Tapped in the hole's form and pick an ISO metric
size from M1.6 to M64 and its coarse or fine pitch (ISO 262). The drill becomes the
tap drill: the ISO 2306 drill for a coarse thread, such as Ø5 for M6, and the nominal
diameter less the pitch for a fine one, such as Ø7 for M8x1. The drill stays editable.
The thread's tolerance class (6H unless chosen) and its depth are in the form's sheet. A
class is one ISO 965-1 gives an internal thread: a grade from 4 to 8 and G or H, such as
6H, or the pitch and crest classes in the same position, such as 5H6H.
Full depth threads the whole wall, or the thread stops at a depth measured from the face
the hole starts on.

The thread is cosmetic: the hole keeps the plain cylinder of its drill, and no teeth are
modelled. The viewport draws the thread on the wall, a helix at its pitch over the part
of the wall it covers, a circle where it ends and a circle of its major diameter where
it starts. The marks follow the body: a later feature that removes part of the wall
leaves the thread on what is left of it, and where a cut takes the wall away, all round
or part of the way round, no mark is drawn. In a part of several bodies the thread
stays on the body that has the hole.

The hole states the thread as an item of the part's manufacturing information: the
diameter of its walls with the designation, such as `2× M6x1-6H DEEP 12` (see
[manufacturing information](manufacturing-information.md)). The part stores no item of
its own for it; editing the thread changes the item and taking the thread out removes
it. The item states the thread that is left: its depth counts from where the hole starts
now, so a later cut that mills the top makes it shallower, and a thread that runs out of
a through hole is THRU. Holes of one feature that a later cut left different threads get
an item each. A hole whose thread a later feature took away states its item with the
reason, and the item goes on no drawing and into no file.

A thread that does not fit its hole stops the hole with the reason: a drill that is not
between the thread's minor and major diameters (`A M6x1-6H thread is cut in a hole from
Ø4.917 to under Ø6; this hole is Ø6.6.`), a thread deeper than a blind hole, a thread
that ends inside the counterbore or the countersink, a tolerance class no internal
thread has, or a size or pitch that is not in the table. The
scripted `hole` and `edit_hole` lines take a `thread` with `size`, and optionally
`pitch`, `class` and `length`; `edit_hole` takes `plain: true` to take a thread out.

Mass properties are requested explicitly from Inspect, Mass props, of the selected
feature or of the part. Editing or displaying the hole does not request this proof. The
kernel request includes volume, surface area, centre of mass and centroidal
unit-density inertia. The application response exposes volume, area and centroid
as midpoints of the kernel's proven enclosures. A measurement does not alter the
hole's feature definition or history.

`ci/scenarios/drill-point.json` keeps the 118-degree drill-point build and its
diameter/depth edit under the ordinary 20-million-work policy. Its volume checks
request full mass properties only after the changed body has reached the viewport.
The complete requested measurement has its own elapsed time, separate from the
hole click. Both the original and edited case must retain their existing values.

### Threads on shafts

**Thread** (Solid, Modify) marks a thread on a shaft. Pick the round edge where the shaft
meets its end or a chamfer, then a size and a pitch from the same table as a tapped hole's.
The thread runs from that edge along the shaft, over its whole wall or to a length. The
class is one ISO 965-1 gives an external thread, a grade from 3 to 9 and a letter from a
to h, and 6g unless chosen.

The shaft keeps its plain cylinder. The viewport marks it as it marks a hole, with the
circle of the minor diameter on the shaft's end. The part's manufacturing information
states it as `M8x1.25-6g × 22`, which drawings show. The length is what later cuts leave of
the thread on that stretch of shaft: a collar or a groove ends it. STEP files carry the
designation without the length, as for a tapped hole. The shaft is as thick as the thread's nominal diameter or thinner,
down to its pitch diameter, since a shaft whose thread is rolled is turned to about that.
Another shaft, a hole's edge or a thread longer than the shaft is refused with the reason.

The `thread` line takes `edge`, `size` and optionally `pitch`, `class` and `length`. With
`feature` it changes a saved thread.

### Freeform shapes

A freeform shape is a smooth body that follows a cage, a box or a ring of flat faces around
it. Use it for handles, shells, bottles and other shapes that no sketch describes.

1. Choose **Freeform** in Create and start with a box or a ring. Give its size.
2. Pull the cage. Drag a point, an edge or a face, or use the handle to move, turn or scale
   what is picked, or type the number. Hold Alt while pulling a face to grow new faces from
   it. **Add loop** makes the cage finer where you point. The mirrors keep two sides the same.
3. Press **Finish**. The shape is now an ordinary body. In a part that already has one it is
   joined to it. Where the two cannot be joined, the shape is kept as a body of its own and
   the app says so.

Then work on it as on any other body. For a flat face, sketch a rectangle on the Top plane at
the height you want, larger than the shape, and **Cut** through all. **Hole** drills into a
flat face. **Extrude** joins a plate or a boss to it. **Fillet** rounds the edges you pick.
**Shell** hollows it to the wall you give and leaves the picked faces open. **Export STEP**
writes it as a solid for other CAD programs, and STL, 3MF and OBJ
write it as a mesh for printing. Double-click the shape in the tree to open the
cage again. The cuts, holes and rounds after it follow.

Hollow before you round: hollowing a shape whose edge is already rounded can be refused.
Hollowing takes much longer than the other steps, up to a minute or more on a large shape,
and so does working out the volume of the hollowed part.

In a script, `part.form` makes a shape from a box, a ring or a whole cage, and
`part.edit_form` pulls it ([code mode](code-mode.md)). The scripts
`crates/soliddraft-app/tests/scripts/form-*.ts` make a palm stone, a grip, a pod on a plate,
a three-way joint, a mouse shell and a bottle from their cages.

### Shell

Shell hollows the body with a wall of the given thickness and opens the picked faces. The
editor picks openings by persistent face reference and previews a wall change through the
same kernel operation as the committed feature. Inner walls are named after the faces they
offset, so they keep their names through edits and reopening. An invalid thickness reports
an error in the editor and leaves the part as it was. See
[backend limits](needs-catallax.md) for the shapes Catallax shells today.

The editor's Open every face choice saves as `[{}]`, and no faces as `[]`. It is one
choice, not a list of the faces there are, so it means the same after an upstream edit. It
leaves nothing of the part, so the part has no body to display or export until the choice
is undone or cleared.

Scripts and MCP use two commands. `shell` takes `open_faces`, an array of persistent face
labels (empty for a closed shell), and a positive `thickness` in mm. Setting `all_faces`
to true with an empty `open_faces` opens every face; naming faces as well is refused.
`edit_shell` takes the shell `feature` name and a positive `thickness`, and keeps the
openings. Missing faces, invalid thickness, wrong feature kinds and malformed arguments
are refused without changing the part.


### Wrap

Wrap lays a sketch's closed region onto one face of the body by arc length. The face is
a flat face, with the sketch on a plane parallel to it, or a whole round face between two
circular edges, with the sketch on a plane parallel to its axis. Distances across the
sketch become distances round the face. Emboss raises the region off the face by its
height and Deboss sinks it into the body. Scribe draws the outline on the face and
divides it, with no height. Start Wrap with the sketch selected, or pick the sketch when
the panel asks for it, then click the face. A sketch with more than one region is
refused: put each region in a sketch of its own.

A wrap onto a flat face is exact. On a round face arc length becomes an angle, so the
wrapped faces are fitted within 0.01 mm of the true ones, as described in
[Precision](#precision).

Scripts and MCP use `wrap` with `sketch`, `face` (a persistent face label), `mode`
(`emboss`, `deboss` or `scribe`, emboss by default) and `height`, which a scribe leaves
out. Give `feature` to edit a saved Wrap; an edit that leaves out `face` keeps the face
it has. Parts with a wrap save as `soliddraft-part/10`.

### Split and Imprint

Split keeps one side of the body. It cuts at a plane, or at the sheet a path sweeps both
ways along a direction. The path is lines, arcs or a spline in model millimetres, edited
in the property panel like a sweep's path. Keep above keeps the side the sheet faces: the
path's direction turned toward the sweep direction. The sheet must cut all the way
through: a path that ends inside the body, or one that leaves a piece on both sides of the
sheet, is refused and the part stays as it was. The faces the cut leaves are named after
the split, such as `Split1 · Cut face`, so later features can pick them.

Split and Imprint, like Sweep, can use the path's offset instead of the path as drawn:
turn on Offset the path and give a signed distance and a plane normal. Each point moves
square to the normal and keeps its height along it, so seen along the normal the offset
is the plane offset of the path. A positive distance moves the path to its right, seen
from the tip of the normal. Outside a corner an arc about the corner joins the two
offsets; inside, both stop where they cross. A spline's offset is fitted within 0.001 mm,
so the distance must be larger than that. An offset that reaches past the tightest bend
of the path, a normal along the path, or a path that doubles back at a corner is refused
in plain words. To mark a band round a path, imprint the path and its offsets either way
as three Imprints; to cut a wall along it, split by the offset either way and keep the
side between. The offset distance is the feature's `Offset` value in the values table.

Imprint divides faces and keeps the volume. It cuts where a second body meets the faces,
or along a path. A path with no direction divides the faces its curves lie on, and each
cut must close or run from edge to edge of its face. With a direction, the path is
projected both ways along it. Click faces in the viewport to divide only those; with none
picked, every face the projection meets is divided. A picked face takes all of its pieces,
so after an earlier imprint divided it, the projection divides each piece. A picked face that
a later edit removes asks for repair like other face references.

Scripts and MCP use `split` and `imprint`. `split` takes `point` and `normal` for a
plane, or `path` and `direction` for a sheet, and `keep_above`. `imprint` takes a
`tool_body`, or a `path` with an optional `direction` and `faces`, an array of
persistent face labels. A `path` is a `start` with an `end`, or a `start` with
`segments`, as for a loft's rails, and for a split or an imprint an optional `offset`
with a `distance` and a `direction`, the plane normal. Give `feature` to edit a saved
Split or Imprint; an Imprint edit that leaves out `faces` keeps the ones it has. Parts
with an offset path, or a Sweep with one, save as `soliddraft-part/11`.

### Fill

Fill spans a closed path with a sheet of patches, or fills a face of the body again from
its edges. The path is three or more lines and quarter-turn arcs in model millimetres,
edited in the property panel like a sweep's path, and it must end where it starts. Four
sides fill with one patch; any other number fills with one patch from each side, meeting
in the middle. The sheet meets its path exactly and is a body of its own. To fill a face,
click it in the viewport: Fill leaves it out and spans its four edges again, so the body
stays closed. A new Fill switches between the two; a Fill in the tree keeps its kind.

Scripts and MCP use `fill` with a `path`, as for Split, or a `face`, a persistent face
label. Give `feature` to edit a saved Fill. Parts with a fill save as `soliddraft-part/10`.

## Commands, undo and redo

Every change is a `Command`: add, insert, edit, set a sketch dimension, rename, delete,
move, suppress, roll back, or a batch of these as one undo entry. The ribbon, the
assistant and scripts all issue the same commands, and commands serialise to
JSON for the assistant and MCP.

`Document::execute` applies a command, records its exact inverse and rebuilds. Undo is a
stack of those inverses over the document, not over kernel state: undoing an add deletes
the feature, and redoing it puts back the same feature with the same id, so later
entries that name it still apply. A refused command changes nothing; a batch that fails
part-way is unwound.

Moves are refused when a feature would come before one it reads. Deleting a feature is
allowed; the features that read it report what broke.

## Rebuild

A command rebuilds from the first feature it changed, and editing a fillet keeps the
bodies above it. Every feature build is also kept by its exact inputs: the feature, the
exact bytes of its definition, the body it starts from and, for an extrusion, the build
of the sketch it sweeps. Floats count by bit pattern and are never rounded. Kernel bodies are
immutable and a body handle is never reused, so the input body stands for everything
that built it. A rebuild asks for the kept build before building, so:

- renaming a feature builds nothing; checks whose messages name another feature run
  again, without the kernel;
- undo, redo, a value put back, unsuppressing and rolling forward reuse the bodies built
  for those inputs;
- the result is the one a full replay of the saved part gives.

The document owns the kept bodies and releases them when it drops a build. It keeps
them within a budget of retained bytes, 256 MiB unless `Document::set_rebuild_budget`
says otherwise, using the kernel's `retained_bytes` estimate for each body. The builds of the
current tree are always kept; beyond the budget the least recently used others go, with
every build that started from a body they held.

`Document::fork` copies a part and shares its kept builds, so the copy builds only what
changes in it. An assistant proposal's dry run uses a fork and keeps its new builds
until Apply or Discard. Apply imports those builds by exact inputs instead of building
the same geometry again. Import translates the fork's local sketch-build versions;
an intervening edit cannot make an unrelated cached sketch match. Undo still records
the actual commands, and a body is released when the last cache holding it lets go.
The application's proposal copy also shares the current display buffers and cached
LOD meshes, so a sketch-only dry run does not convert or pack the solid's mesh again.

Asynchronous consumers use `execute_deferred`, `undo_deferred` and `redo_deferred`
to change definitions through that same command stack without running the kernel.
`is_dirty()` identifies definitions that have not been rebuilt; body and status getters
still describe the preceding rebuild. A worker rebuilds a fork of the pending document.
After rejecting an obsolete application revision, the caller passes its completed fork
to `rebuild_reusing`. Adoption requires the same document and kernel, a completed
source, and bit-exact feature and rollback definitions. It translates the fork's local
build versions and makes those builds live before trimming the cache. No geometry is
evaluated again, even with a zero-byte reuse budget. History, identity, materials and
settings stay on the receiving document.

Export refuses dirty definitions rather than emitting their preceding body. Saving
authored definitions is still possible, but omits display caches while dirty so an old
mesh cannot acquire the pending definition's geometry hash. Deferred transitions and
explicit `rebuild` operations have distinct journal intents; replay preserves the
unbuilt interval and its export refusal.

Tests count the work, not the rebuild. `soliddraft_kernel_api::counting::Counting`,
behind the `counting` feature, wraps a backend and writes down every operation's tag
and every tessellation. The bracket exit test edits the last feature and checks that only it
was built, that a value put back, undo, redo and renames build nothing, and that each
result, save and reopen included, matches a full replay in statuses, face names,
measures, validation and mesh.

Suppressed features and features below the rollback bar pass the body through
unchanged. A feature's state after a rebuild is one of:

| State | Meaning |
|---|---|
| `Ok` | built |
| `Suppressed`, `RolledBack` | not built, on purpose |
| `RepairNeeded` | a reference did not resolve to exactly one matching entity |
| `Blocked` | an input feature, such as its sketch, needs a repair, failed or is suppressed |
| `Failed` | bad parameters, a missing input, or a kernel error |

Every state but `Ok` passes the body through, so the rest of the tree still builds.

## Persistent references

A feature never stores a kernel id. It names a face by origin: the feature that
generated it, the generator (start cap, end cap, the side swept from sketch entity 5,
the blend of the feature's edge 2) and an ordinal among that feature's faces with the
same generator, ranked by the sketch region that made them. An edge is named by the two
faces it separates.

A copy in a pattern or a mirror, and a wall, round, corner or rim of a shell, an offset or a
thickened face, is named by the face or faces it was made from (`of`), each by its own name. So
the name holds whatever other faces the body gains or loses. It has an ordinal too, for its
label. References saved before `of` was kept (26 December 2026) have only the ordinal, which
goes by the order of all those names. Those builds had one name for all the faces of an imported
mesh. So `derived.rs` gives every face they told apart the number they gave it, keeps the number
their one name had, which finds every face it found, and numbers the faces of the mesh after
them. `saved_names.rs` opens parts of 0.11.2 and of the formats 17 and 18 and compares every name
those builds gave. An ordinal alone can still come to mean another face when the body is
edited. When the face the reference was taken from is where it was, under another number, the
reference does not resolve and that face is the candidate. A colour that is lost this way is said
when the part opens. The copies of one feature's faces, rather than of a body, have only the
ordinal.

The origin is the identity. Catallax records on every face the operations that made it
and the part each one played (its role), and keeps them through later operations: every
piece of a split face keeps the origin, and a face merged from coplanar faces carries
all of their origins. The kernel interface reports them as `FaceInfo::origins`, with the
document's operation tags. On every rebuild each feature says which origin each of its
names stands for, and a name resolves to the faces of the input body that carry that
origin. Renames, splits, merges and dimension edits keep a reference without following
history or comparing geometry. No face role is guessed: a face whose role the interface
cannot express has no name.

What a reference needs from those faces depends on its use:

- a sketch plane needs one plane, so it accepts the pieces of a split face when they lie
  in one plane;
- an appearance follows every piece;
- a drawing anchor or a fillet edge needs exactly one face or edge.

The result is checked against a fingerprint taken when the reference was made: the
surface or curve type must not change, and a planar face must still face the same way.
The fingerprint never chooses a face. Its position and size only rank the candidates
offered when a reference breaks.

A reference that resolves to no entity, to several, or to one that fails the check stops
its feature with `RepairNeeded`: which reference broke, why (`Missing`, `Ambiguous`,
`Mismatch`), and candidates ranked by fingerprint. It never re-attaches silently, picks
the nearest face or guesses an identity from geometry. A repair is an ordinary edit with
a new reference.

`Document::face_ref` and `Document::edge_ref` make a reference from a picked kernel id,
and check that it resolves back to that entity. `Document::plane_ref` makes a sketch
plane reference and also accepts a piece of a split face. `Document::face_label` names a
face for people, such as "Boss-Extrude1 · End cap".

`tests/references.rs` checks survival on the bracket. It edits the plate thickness and
the boss diameter, renames features and the Top datum, splits the plate's top with a
groove, merges it with a flush tab, suppresses and restores the groove, undoes and redoes,
and saves and reopens the part. Every reference survives these steps. Deleting the boss
then raises the repair prompt for the bore's missing plane instead of choosing another.
The same steps run through MCP as the `references` application scenario
([application-loop.md](application-loop.md)).

Datum references store `DatumPlane`, never its display name. `RenameDatumPlane` changes
the label without rebuilding geometry; it is undoable and saved in `part.json` as
`datum_names`. Files without labels use Top, Front and Right. Labels affect the semantic
hash, not the geometry hash.

## Standard parts

**Standard part** (Solid, Create, and Component in an assembly) makes a part from its
sizes:

| Part | Standard | Sizes |
| --- | --- | --- |
| Hexagon head screw | ISO 4017 | M3 to M24, any length from 4 to 200 |
| Socket head screw | ISO 4762 | M3 to M24, any length from 4 to 200 |
| Hexagon nut | ISO 4032 | M3 to M24 |
| Plain washer | ISO 7089 | M3 to M24 |
| Ball bearing | ISO 15, 62 series | bore 10 to 50 |
| Spur gear | ISO 53 profile A, ISO 21771 | module 1 to 5, 17 to 100 teeth, any width and bore |
| Splined shaft and hub | ISO 14, light and medium | bore 23 to 62 |
| XL belt pulley | ISO 19347 | 10 to 72 teeth |
| XL timing belt | ISO 19347 | 30 to 130 teeth, round two pulleys |

A size that its standard lists is a list, any other is a number. In a part the new part opens
in a tab. In an assembly it is saved beside the assembly and placed in it; the browser
downloads it. **Screws** puts screws, washers and nuts where they go, in picked holes:
[Screws in holes](assemblies.md#screws-in-holes).

A screw's thread and a nut's are marks, as a tapped hole has: the shank and the hole stay
plain. A bearing's inside is the generator's own, since ISO 15 sets only the outer sizes:
balls, two grooved rings and no cage. A gear's teeth are each 0.05 thinner than the basic rack
allows, and a belt is drawn with 0.05 of play, so that a
pair turns without touching. Two gears of one module stand at half the module times the sum
of their teeth; a belt's name states how far apart its pulleys stand, and a gear's and a pulley's
name states the bore.

What comes of it is an ordinary part that keeps its script ([code mode](code-mode.md)). Its
sizes are its named values: change one in the values table and the part rebuilds. Its name
follows, such as "Plain washer M12", in the parts list and the drawing too, until the user
saves the part under another file name. The file's own name leaves the size out. Placing a
part of the same sizes again in one assembly uses the part that is there.

Each is a script in `crates/soliddraft-app/generators/` with its standard's table in its
text, and a line in `GENERATORS` (`crates/soliddraft-app/src/generators/mod.rs`). The form
is made from the script's `size` lines, so a new one needs no code of its own.

## Native files

A part file (`.dwprt`) is a zip archive with two required entries:

- `manifest.json`: the part's id, kind and format, the application and kernel backend
  that saved it, its semantic and geometry hashes and its sections (see
  [documents.md](documents.md)).
- `part.json`: format tag, name, units, every feature with its
  parameters, sketch and references, the rollback bar and the next feature id. No
  kernel ids, no computed geometry: it rebuilds on Catallax.
- `readings.json`, in a part with an imported body or a fitted scan: what the reader made
  of the file the part holds (see [exchange.md](exchange.md#opening-a-saved-import)).

The manifest and `part.json` carry the part format. A save uses the highest version required by the
part, including features that are suppressed or below the rollback bar.

| Version | Data it adds |
| --- | --- |
| `soliddraft-part/1` | Pre-envelope recipe in a `.dwpart` file. The reader derives its id from its content. |
| `soliddraft-part/2` | Base envelope, including whole-part materials and appearances. |
| `soliddraft-part/3` | Explicit body identities. |
| `soliddraft-part/4` | Historical development files. The reader accepts the part options, extrusion options and Hole Wizard data written under this shared tag. |
| `soliddraft-part/5` | Parameter formulas and comments, configuration suppression, body-level materials and appearances, extended material data and display states. |
| `soliddraft-part/6` | Extrusion options and references to Thin feature walls and ends. |
| `soliddraft-part/7` | Hole Wizard features. |
| `soliddraft-part/8` | Graded Shell and Thicken thicknesses. Constant thicknesses still use a number. |
| `soliddraft-part/9` | Slots, stepped holes, linear patterns with a second direction or left-out copies, fillet setback fits and faces replaced onto a plane. |
| `soliddraft-part/10` | Wraps, fills and references to the faces a split leaves. |
| `soliddraft-part/11` | Sweep, Split and Imprint paths with an offset. |
| `soliddraft-part/12` | An opposite-hand part's record of its source ([assemblies](assemblies.md#mirror)). |
| `soliddraft-part/13` | Sheet metal base and edge flanges, also in an opposite-hand part. |
| `soliddraft-part/14` | One copy of a STEP file's import evidence for the bodies that share it, in `import_evidence`. Still opens; no longer written. |
| `soliddraft-part/15` | The script a part keeps ([code mode](code-mode.md#a-part-and-its-script)). |
| `soliddraft-part/16` | Sketch planes and curves that follow other parts of an assembly ([assemblies](assemblies.md#editing-a-part-in-context)). A sketch on another part's face saved before format 16 still opens and keeps its older format until it is delinked or made again. |
| `soliddraft-part/17` | Every part with an imported body or a fitted scan. What a reader made of the file, and the names of the file's faces by their numbers in it, are in `readings.json` and not in the feature ([opening a saved import](exchange.md#opening-a-saved-import)). |
| `soliddraft-part/18` | An import that puts its solid somewhere other than where its file has it, by an exact turn and move (`pose`), as [Convert to solid](assemblies.md#convert-to-solid) makes of a mesh turned in its file. |
| `soliddraft-part/19` | Threads on shafts and revolved cuts. A part without either keeps the format it had. |
| `soliddraft-part/20` | Sketch relations to edges and corners of the part ([below](#sketch-relations-to-the-part)). A part without one keeps the format it had. |
| `soliddraft-part/21` | A parting plane, ribs, bosses, lips and snap hooks, a formula that drives or reads an extrusion's taper, and a script that ran one of the plastic part commands. A part without any keeps the format it had. |
| `soliddraft-part/22` | A display state that draws hidden edges. A part without one keeps the format it had. |
| `soliddraft-part/23` | Freeform shapes. The feature keeps the control cage (points and faces with lasting numbers, and any mirrors), never the surface, which every rebuild makes again. Each face of the solid is named after its cage face. A part without one keeps the format it had. |

A sketch's projected curves are saved where the last build placed them, so a curve whose
source is lost opens where it was last shown. Files from before that hold them where they
were linked. Such a file opens as it always did and is not changed by opening it; the first
command writes the curves where they are shown.

### Sketch relations to the part

A relation or dimension of a sketch can name an edge or a corner of the part. The sketch then
holds that edge or corner as an entity with a link to its source, as Convert entities makes,
marked `attachment`: relations name it, and it is no part of the drawing, its profile or its
extent. An edge is named by the two faces it separates and a corner by the faces that meet
there, whole or split, so a cut that splits a face loses none of its corners. Where the same
faces meet at several corners, as at the two ends of a round cut across an edge, the name also
holds the faces each one's edges run to (`piece`), and only a corner that nothing tells apart
is looked for where it was. Every rebuild finds the source again in the body before the sketch, projects it and
solves the sketch against it, so what is joined to it has its coordinates to the last digit.
The entity leaves with the last relation that names it. When the source is gone the entity
stays where it last was, and the sketch builds and reports it.

A size between things of the part alone, or of the part and the origin, is saved as a reference
dimension: the part sets it, so it is measured and follows the part.

From format 5 onward, a file whose payload requires a newer version is refused.
Graded walls in files tagged /1 through /4 still open and resave as format 8, including
recovery copies. A legacy unstyled display mesh still provides a part's geometry when the
kernel is unavailable.

Writing is deterministic and floats round-trip bit for bit. Saving an unchanged file
in the same format gives the same bytes. A file with an unsupported major version is
refused, as is a recipe with repeated ids or a feature that reads one below it. Saving
writes next to the target and renames over it.

Application file, byte-upload/recovery and MCP loaders can seed the new document's
existing build cache from the current model. Reuse requires the same document id and
kernel instance, preserves the source's retention budget, and still runs the ordinary
rebuild checks against the incoming definitions. Authored input is journaled before
kernel work; imported builds become live before trimming, so a zero-byte retention
budget does not discard the current tree during handoff. The new cache shares ownership
of retained bodies, not the source's history or built statuses. Changed inputs invalidate
their dependent builds; names and refusals are resolved by the new rebuild.
`Document::from_bytes` and `Document::open` remain cold constructors for fresh replay.


## Exit test

`crates/soliddraft-model/tests/exit_test.rs` builds the sample L-bracket through the command layer, saves and reopens it, edits its base thickness and checks undo, redo and reference repair. Its saved inside fillet builds through Catallax's elementary fillet strips. Supported downstream features keep building.

The document tests also reopen a part containing a chamfer and check that it rebuilds to the same body. Ribbon tests check that everything the window offers has an action and that the switched-on commands are enabled. These run in the workspace CI suite. The application scenarios in `ci/scenarios` build and edit each switched-on feature through MCP.

## Chamfer setbacks and face accuracy

In the internal Edit Suite layout, the Chamfer editor offers Two distances. Enable it
and enter Distance 2 to set independent setbacks on the adjacent faces.
Disable it to use the first distance on both faces. Both distances must be positive
and finite. The `chamfer` and `edit_chamfer` verbs accept `other_distance`; omitting it
uses equal distances. Saved parts, previews, undo/redo and the values table retain
both distances. Older equal-distance parts keep their original behaviour.

Select a face in Edit Suite to read its Carrier accuracy. Exact means the carrier
has no approximation relative to its retained surface definition. Fitted reports
the producer's measured upper deviation bound in millimetres. Unknown means the
backend supplied no bound, as for a field's display region. Carrier accuracy is
separate from viewport quality, measurement accuracy and STEP export rounding.
An unchanged repaired import also shows Import deviation, its attained whole-face
bound against the source, and Approved import limit as a separate value. That bound
covers the original import only and is not copied onto a later modified body.

## Terminal lattice

With a finished body, choose Lattice on the Features ribbon. Cell size and the beam radius, which controls density, are in millimetres. The radius can be constant or [graded](#graded-fields). The cell grid uses the part's origin and axes. Edit Suite adds a Cell type selector for cubic, body-centred, face-centred and octet beams. Accuracy and minimum detail control STL export. The viewport draws the lattice from a sample of its field, and the tree row gives the export accuracy. The additional named cells use a bounded sample of the native field for display. Sampling does not set the export accuracy, and exports still use the native field definition.

The lattice stays last. Edit an earlier feature to rebuild it, or return before the lattice to continue CAD work without losing its settings. The `lattice` and `edit_lattice` agent verbs use the same document commands. Both accept `cell` as `cubic`, `body_centred`, `face_centred` or `octet`. A partial edit that omits `cell` keeps the current type. Old two-setting lattice files open with their earlier body visible and a message naming the missing cell size and density. Configure those inputs to build the field.

## Terminal network gyroid

With a finished body, choose Gyroid on the Features ribbon. The body becomes the part of it where `sin X cos Y + sin Y cos Z + sin Z cos X` is at most the level, with `X = 2πx/a` and `a` the period. Period, accuracy and minimum detail are in millimetres. The level is dimensionless, not a wall thickness or a volume fraction, and zero and negative levels are valid. The level can be constant or [graded](#graded-fields). The gyroid uses the part's origin and axes. The viewport draws the gyroid from a sample of its field, which gives the part no volume or mass.

A gyroid stays last like a lattice, and a part has one terminal field. The `gyroid` and `edit_gyroid` agent verbs use the same document commands. Only the network is available; sheet gyroids come later.

Export can refuse a valid gyroid. The certified STL must be one closed, connected surface, and some levels leave separate pieces. At period 10 mm and level 1/2, the box from (-10, -10, -5) to (10, 10, 15) leaves a separate corner piece, so the export refuses instead of dropping it.

## Graded fields

Choose Constant for a single lattice beam radius or gyroid level. To vary it, choose Linear along an axis, pick x, y or z, and give two anchor coordinates in millimetres with the value at each. The value stays at the start or end value outside the anchors and varies linearly between them. The anchors are part coordinates, so editing an upstream size leaves them where they are. Equal start and end values give the same field as Constant. The `grade_field` MCP tool sets a grade. Use `edit_lattice` with a radius or `edit_gyroid` with a level to make it one value again.

Catallax certifies a radius grade whose endpoints are positive and at most a quarter of the cell size, with a slope of at most 1/2, and a level grade with endpoints in [-1/4, 1/4] and a slope of at most 1/10 per millimetre. Other grades keep the edit, and the field shows Catallax's typed coverage refusal (`lattice.grade-range-unsupported`, `gyroid.grade-range-unsupported`). A grade whose anchors coincide is refused before the document changes. Files store a constant as a number and a grade as `{"linear": {"axis", "from", "to", "start", "end"}}`; a file with a grade form or a field setting this version does not know is refused rather than read as a constant.

The pinned Catallax also supports these choices in both field editors.

- **Distance from faces** varies the value over a span measured from the whole skin or selected faces. Selected faces follow upstream edits by persistent reference. Files store this as `{"distance": {"faces", "near", "far", "span"}}`, with `faces` set to `"skin"` or `{"picked": [...]}`.
- **Radial from an axis** measures distance from a line parallel to a part axis through a point you enter. Files store this as `{"radial": {"axis", "through", "from", "to", "start", "end"}}`.
- **From a point** measures distance from a point you enter in part coordinates. Files store this as `{"point": {"centre", "from", "to", "start", "end"}}`.

Each grade holds its endpoint values outside its distance range. The same endpoint and slope limits apply. A grade with no span, no faces, a negative distance or two equal distances is refused before the document changes.

The labels say what each value is: the lattice's "Beam radius (mm), controls density" and the gyroid's "Network level (dimensionless)". Neither is a wall thickness or a density percentage.

A field part has two explicit outputs besides its certified STL, each computed only when asked for and within one application allowance of 100,000,000 work units. The `field_mass` tool proves the field's own unit-density volume, centre of gravity and centroidal inertia as exact rational enclosures, within 0.01 mm³, 0.001 mm and 0.1 mm⁵; no preview or mesh contributes, and the display region's placeholder area and centroid are never reported as measured. The Mass stand-in command (in the command palette), the `export_stand_in` tool and `soliddraft export --stand-in` write a STEP file with the field's source envelope as a massless surface and unit-density proxy solids whose proven moments, after the file's rounding, lie inside the field's; see [exchange](exchange.md).

While a field is last, every CAD command (sketch, extrude, revolve, sweep, cut, hole, fillet, chamfer, shell, draft, patterns, mirror) and a second field are disabled with the field's reason, and their agent verbs refuse with it before reading any named input. The reason is Catallax's terminal-field policy, `lattice.cad-after-lattice`; Catallax also refuses a CAD operation that reads a field body. Return before the field to continue CAD work.

## Field preview and first display

What the screen draws and what an export writes come from separate routes, and the app says which one you are looking at.

- Only a lattice or a gyroid draws from a sample of its distance field. Its tree row gives the accuracy the export will be held to. Every other feature, early preview included, draws from the boundary model: each face is drawn and can be picked.
- A feature shows at once. Its first display is the screen's mesh and never waits for a certified one.
- A feature row carries a mark only while it is unfinished: an amber ring, "Working", while it or an earlier feature rebuilds, and a red cross, "Refused", with Catallax's reason when it was refused. While a field waits on an edit before it, the screen keeps the field it last built and export waits.
- A preview never stands in for an export. A mesh export of a boundary-model part runs the print route at the export accuracy, whatever the viewport quality. A field part exports only its certified field STL; STEP, IGES, 3MF and OBJ are refused before any mesh is made. When Catallax refuses the certified STL, the Print check window names the refusal, offers no Save and leaves the file as it was, though the screen still shows the preview.

Two limits remain. The Lattice and Gyroid editors show nothing until OK, where other features preview as you type. A field whose preview needs more sample cells than the preview limit, such as thin beams with a coarse minimum detail, is refused at once with `field.print-budget`, and the part keeps its earlier body.

`crates/soliddraft-app/tests/field_preview_acceptance.rs` holds these rules in the desktop app, with the route of every mesh request logged. `ci/browser-field-preview.mjs` holds them in the browser build.

## Named values

The `set_value` tool creates or changes a named expression. `drive` binds a sketch
dimension, numbered from 1, or an extrusion's depth to that expression. For example,
`plate_w = 140` can drive Sketch1 dimension 1 and `plate_w / 2` can drive a depth.
`rename_value` preserves references and updates their displayed text.

Values and bindings persist in the part and participate in undo. A value edit resolves
all its dependents before committing. A cycle, unknown unit or incompatible driver
unit leaves the accepted document unchanged. Change a driven input through its value.

Bare literals use millimetres; bare factors in multiplication and division are scalars.
Length literals support mm, cm, m and in, with exact decimal conversion before rounding
to the stored number. A plain `6 in` is stored as `152.4 mm`. Angle literals use deg.
Expressions with names or operators keep their text. Names are ASCII identifiers,
excluding unit symbols. This increment supports 256 values, dependency depth 32 and 64 tokens per expression.
Automatic dotted names, functions and configuration overrides remain for later slices.
