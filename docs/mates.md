# Mates

A mate is an authored relationship between components. Solving it writes placements, and a
component's placement stays the truth of where it is. Mates, values and their expressions
are saved in `assembly.json`. Proofs, solver status and diagnostics are derived and never
saved. The code is `crates/soliddraft-assembly/src/mates/`; the commands and the Mate panel
are in `crates/soliddraft-app/src/mates/`.

## What this version supports

| Family | Fixes |
|---|---|
| Origin | A component's origin on the assembly's. With `align_axes` its axes match too |
| Distance | Plane-plane and plane-point/axis gaps; Euclidean point-point distance; perpendicular separation between axes with their directions kept parallel |
| Coincident | The same as a distance of zero: two planar faces on one supporting plane |
| Parallel | The relation between two planar faces' normals, and no translation: two turns |
| Perpendicular | One turn: two planar faces' normals at right angles |
| Width | Parallel faces support all modes. Nonparallel faces support centered bisectors only. For parallel faces: two turns and the translation across the groove, or with `free` the two turns only, the tab kept between the groove's faces |
| Lock | Every motion of one component relative to another: its relative placement is stored |
| Concentric | Two axes on one line (two turns, two translations), a point on an axis (two translations) or two points on one (three translations). With Lock rotation, the turn about the axis too |
| Tangent | Plane-cylinder, plane-sphere, cylinder-cylinder, cylinder-sphere and sphere-sphere contact |
| Angle | A signed angle between two projected directions about an explicit reference direction |
| Limit Angle | The same signed angle, free between inclusive angular stops |
| Hinge | A Concentric between two axes and a Coincident between two planes, under one name: everything but the turn about the axis, optionally between signed angular stops |
| Gear | Rotation of two existing Hinge or unlocked Concentric joints, in a ratio, opposite by default |
| Rack and Pinion | A pinion joint rotation coupled to translation along the rack's selected plane normal or axis |
| Screw | Rotation and axial translation of an unlocked Concentric joint, at a positive pitch |
| Universal Joint | Rotation of two shafts through a Hooke's joint: one turn, uneven when the shafts meet at an angle |
| Symmetric | One part's plane, line or point the mirror image of another's about a plane: two turns and a translation for planes, two turns and two translations for lines, three translations for points |
| Linear Coupler | One translation: how far one part slides along its plane's normal or axis is a ratio of how far another slides |
| Limit Distance | The turns a Distance fixes; its translation stays free between a least and a greatest distance |
| Profile Center | Two rectangles, regular polygons or circles centred on each other, their planes a distance apart: everything for polygons, everything but the spin for circles unless Lock rotation holds it |
| Slot | A pin's axis in a straight or arc slot: two turns and the translation across the slot, and along it a bound between the ends or a position |
| Path | A point (a vertex or a sphere's centre) on the outline of a planar face: two translations, the point sliding along the outline's lines, arcs and splines, or three when it holds a position along the path; its part turns freely about it unless the path steers its pitch, yaw and roll |
| Cam | A follower touching a cam's profile, the outline of the cam's flat end face swept along its normal: one translation for a ball or a vertex, and for a roller also the two turns that keep its axis parallel to the cam's |

Coincident and Distance also take a plane with a line, a point or a round edge. The line lies in
the plane, the point sits on it, and a round edge lies in it all round; or each is a distance in
front of it. On a cylinder, Coincident puts a corner, a straight edge or a round edge of the same
size on the wall, and on a ball a corner. Between two axes it is the same as a Concentric.
A cylinder, cone or ball meets a plane as a Tangent; a cone touches it along one line of its wall.
A Distance from a cylinder or ball is measured to its centre. These are the pairs SolidWorks lists
under "Standard Mates by Entity" and the default its cylindrical distances have.
Parallel and Perpendicular also take two axes.

A mate's planes are faces or reference planes. A reference plane is one of the part's Top,
Front and Right planes, or a plane feature built on one of them. Commands name a root part by
its component id, or a part inside a sub-assembly by its path, such as `"5/3"`. A sub-assembly
is rigid unless it is made flexible; [Rigid and flexible sub-assemblies](#rigid-and-flexible-sub-assemblies)
says what each moves. A mate reads its part in the [configuration](assemblies.md#configurations) the
assembly shows. It is refused only for a configuration the part lacks or cannot be built in.

Axis-aligned groups keep the original exact solver, rational measurements, placements and
serialized bytes. The exact path retains its exact-or-refused rule. It never retries a
conflict as a numerical solve. Independent exact groups keep that path when another group
needs bounded motions.

A group with general rotations, an Angle or Limit Angle, a curved-curved Tangent, a
point-point or axis-axis Distance, a mechanical coupling or Universal Joint, a Path or a Cam,
or enclosed native supports uses the bounded solver.
Every accepted mate in that group reports a `proof` with `certainty: "bounded"`,
`bound_mm: 1e-9`, `bound_angle: 1e-9`, and the certified residuals. The angular bound is in
radians. These are residual bounds at the stored pose, not an exact-coincidence claim or a
bound on distance to a unique solution. Free motions may leave many valid solutions.

The bounded solver reads Catallax's analytic definitions, never display centroids or mesh
vertices. On an imported part that is not exact it reads the flat and round faces as the file
states them, and a face the file writes as a spline by the plane or cylinder its points lie on
(`crates/soliddraft-kernel-catallax/src/approximate/shapes.rs`), as Measure and the hole finder
do; how far such a part's faces lie from one another is the part's tolerance and no part of the
proof. Its edges and corners are not taken. Off-axis or algebraic plane normals, axis directions, explicit points and radii
come as rational enclosures. Its quaternion transform includes the stored binary64
components and their normalization. Outward-rounded arithmetic checks the final pose before
commit, including frame composition for nested occurrences. A successful numerical iteration
alone does not permit a commit.

Locks accept general relative turns. Rotation locks on Concentric, circular Profile Center
and Slot mates keep the legacy cube-matrix representation when possible, otherwise a
quaternion. General turns and offsets carry bounded claims. Existing cube locks keep their
saved representation.

## General motions

`assembly_mate_angle` takes `a`, `b`, `reference` and signed `degrees` in [-180, 180]. Each
endpoint is a plane normal or axis direction. The reference is the positive rotation axis
in its own part's frame. The solver projects the first two directions perpendicular to it
and measures from `a` to `b` by the right-hand rule. A direction parallel to the reference
has no projected angle and is refused by name.

`assembly_mate_limit_angle` takes the same endpoints and `min_degrees` and `max_degrees`.
The limits must be ordered within [-180, 180]. They may include either 180-degree endpoint.
A pose already inside the range stays there. An outside pose starts from its nearest stop.
Limits count the bounded turn as free, as Limit Distance counts its bounded slide.
`assembly_edit_mate` accepts `degrees` or `angle_limits: [min_degrees, max_degrees]`.

Point-point Distance fixes the Euclidean length between the selected points. Axis-axis
Distance keeps their directions parallel according to `alignment` and fixes the length
perpendicular to the first axis. Both use nonnegative lengths and report bounded proofs.
The point-on-axis and coincident-axis forms retain their existing meanings.
At exactly zero distance, point pairs use coincidence equations and parallel axes use
transverse equations, so the freedom count and strict admission keep all constraints.
Positive distances keep their length equations.

Curved Tangent accepts cylindrical and spherical faces with material sides. `alignment`
relates their outward normals at contact. External contact uses the sum of radii; internal
contact uses their absolute difference. Equal-radius internal contact is degenerate and is
refused in favor of Concentric. Parallel cylinders also keep their axes parallel; skew
cylinders use their transverse separation. Edges have no material side and cannot stand in
for a curved face.

For nonparallel Width, Centered aligns the selected pairs' bisector planes and puts them on
one plane. The other modes return `unsupported_reference` with the message
"the faces of this groove or tab are not parallel, so the tab can only be centred". Free, angular Dimension and
Percent for nonparallel selections are follow-up work. Parallel Width keeps Free, Centered,
Dimension and Percent unchanged for its existing rational local supports. Width selected
from enclosed native supports currently accepts Centered only, including parallel pairs.

The numerical solve uses a fixed iteration order, pure-Rust `libm` trigonometry and at most
120 damped iterations. There is no cap on the number of bodies. A certified authored pose
stays byte for byte unchanged. Failure to find or enclose a solution returns `uncertified`.
It names a smallest set of mates that has no pose near the parts' own, and says by how much
the nearest pose misses. It does not claim the system is over-constrained everywhere. A Jacobian whose ranks at 1e-6 and
1e-9 disagree returns `uncertain_rank`. Every refusal leaves truth, placements and undo/redo
history unchanged.

## Path and Cam

Both read an outline: the outer loop of a planar face, read exactly from the kernel as
straight edges, circular arcs and splines between exact corners. The face's plane must be
axis-aligned in its part, as other exact supports are; a spline's control points must lie
in it. Ellipses and other curves are refused by name. A loop of one whole circle is one
piece. Which way each arc turns is read from a point the kernel samples on it, away from
its ends. A spline is stored with its degree, knots, control points and weights, running
from one corner to the next.

`assembly_mate_path` takes `path`, the planar face, and `point`, a vertex or a sphere.
The point stays in the face's plane and on its outline. By default it slides freely along
it and its part turns freely about it. Its options:

- `mode` holds a position along the path, as a Slot's does: `center` halfway round,
  `distance` a length and `percent` a share of the path's length, each measured from the
  outline's first corner the way the outline runs, or the other way round with `flipped`.
  A distance past the path's length is refused by name. `assembly_edit_mate` takes a new
  `distance`, `percent` or `flipped`, and the distance can be driven by values.
- `follow` (pitch and yaw) names a plane or axis of the point's part kept along the path's
  tangent where the point is, the way the outline runs; `follow_alignment: "opposed"`
  turns it against that way.
- `up` (roll) names a plane or axis of the point's part kept along the path plane's
  normal, with `up_alignment`.

With a position, follow and up the part is fully placed. Where the first corner falls is the
kernel's order of the outline's corners; it can change when the part is edited.

`assembly_mate_cam` takes `cam`, the cam's flat end face, and `follower`: a cylinder whose
axis is parallel to the face's normal (a roller), a sphere or a vertex. The profile is the
end face's outline swept along its normal, so the follower may sit at any height along the
cam. The follower keeps to the side of the profile it is on when the mate is made: outside
for a disc cam, inside for a groove. A roller's surface touches the profile; its axis
stays parallel to the cam's.

The residual is the signed distance from the point or the follower's centre to the
outline in its plane, positive outside: the least distance to any piece, less the
follower's radius. Each line's and arc's distance is enclosed in outward-rounded
arithmetic, and the least of the enclosures encloses the least distance, so the
certificate holds wherever the nearest piece changes. Which side the point lies on is
decided once, in doubles: by the nearest piece away from a corner, and by the winding of a
fine polygon round the outline at a corner.

A spline's distance is the distance to its point at the foot parameter, found in doubles
by sampling and Newton's method, and evaluated at that exact parameter by de Boor's
algorithm in the same arithmetic. An outline with a spline adds one row: the follower's
offset along the tangent at that foot, zero where the foot is a nearest point. The
certificate then says the follower's centre is within the bound of the spline's normal
through a point of it, at the follower's radius; that the foot is the spline's globally
nearest point is decided in doubles, not certified. A position along a spline is measured
by Gauss-Legendre quadrature of its length, eight pieces to a knot span, then found by
bisection; the point sits exactly on the spline at that parameter.

A position along a path is the point at that length round the outline, its tangent there
the way the outline runs. Lines and arcs are measured exactly; the residual is the
point's offset from it, three rows.

## Arc slots

A Slot reads an arc slot when the slot's faces are two round walls about one axis closed
by two equal round ends: the walls' radii must be rational and two end radii apart, and
the ends centred on the line halfway between them. The slot runs from the first end to
the second anticlockwise about its depth direction, past the walls' middle. A pin's axis
stays parallel to the slot's axes and crosses the slot's plane on the centre line. Free
keeps it between the ends, as stops; Center, Distance and Percent measure along the centre
line from the first end, or from the second with `flipped`. A distance past the run is
refused by name. Lock rotation holds the pin's turn in the slot's part's frame. Arc slots
solve with the bounded solver and report bounded proofs.

## Mate Controller

The Mate Controller drives chosen mates through named positions
(`crates/soliddraft-assembly/src/mates/controller.rs`). It drives Distance and Angle mates,
a Width by dimension or percentage, a Profile Center's distance, and a Slot's or a Path's
distance or percentage. A mate driven by values is refused: drive the value instead. A distance
counts from the side its mate is on, here and on the timeline, so one less than zero is that far on
the other side.

`assembly_mate_controller` takes an `action`:

- `set` with `mates`: the driven mates, in order. Saved positions keep the values of
  mates still driven and take the current value of a new one; no mates removes the
  controller.
- `save` with `position`: the driven mates' current values, replacing a position of that
  name.
- `apply` with `position`, or `values` (one per driven mate): sets the values as Edit mate
  does, one undo step. A value that cannot be met is refused and changes nothing.
- `delete` with `position`.
- `show`: the controller, its positions and the driven values now.

The controller is part of the motion track of the [timeline](assemblies.md#timeline), which
drives the same mates over time. An assembly without anything newer on its timeline saves the
controller in `assembly.json` as `mate_controller`, as before: the driven mates' ids and
each position's values, in millimetres, degrees or percent. Deleting a driven mate takes it
out of the controller, every position and the timeline. The geometry hash leaves it out. The Mate panel's
details have a Mate Controller section, on the desktop and in the browser: the driven
mates' values to type and apply, and each position to apply, animate to or delete. An
animation plays as the timeline does, from the values now to the position's, and keeps the
pose it ends in as one undo step. A nut turned from -170 to 170 degrees has climbed most of a
pitch when it stops; Apply goes the short way round instead.

## Move and rotate under mates

Drag the Placement fields to preview a component's translation or rotation while its mates
hold. Release commits one undo step. Escape cancels the preview. Typed placements use the
same solve on acceptance. A fixed component stays at its accepted pose.

`assembly_drag` takes an occurrence `path` and a `placement` in its parent's frame.
A placement has `translation: [x,y,z]` in millimetres and `rotation: [x,y,z,w]`, a unit
quaternion. With the default `phase: "move"` it solves and commits once. For a continuous
drag, send `phase: "begin"` with the path, then `phase: "update"` with each target placement,
then `phase: "commit"` on release or `phase: "cancel"` to restore the accepted pose.
Updates change the displayed occurrence table. They leave saved truth and undo/redo history
unchanged. A refused update retains the previous preview. Saving during a preview saves the
accepted assembly. An ordinary assembly edit cancels the preview before reading placements or capturing history.

A part inside a rigid sub-assembly takes the sub-assembly along. A part of a flexible one moves
within it while its mates let it, and takes the sub-assembly along only when nothing in it gives.
Every target of one drag is in the frame the part's parent had when the drag began, even after
the drag has moved that parent.

A sub-assembly that is dragged, or pushed by Physical Dynamics, takes along everything in it, at every
level, and what is mated to that from outside follows where it can. What a mate holds from outside
stays where that mate has it. When that is something fixed in a flexible sub-assembly inside, the inner
one stays with it, and what is loose in the inner one stays there too.

Letting go tests every mate where the parts are then, those the drag did not reach too. One that held
before the drag and does not now refuses it, the parts go back, and the note at the bottom names the
mate. A drag solved beside the window is tested once its last step is there; until then `assembly_drag`
answers `pending`, and the next `poll` is refused if it was not kept (`Pulls::unkept`). One that did
not hold before either does not stop the drag: it is kept, and the solver's status names the mate in
`broken`.

Drag targets are wishes. Mates correct constrained motions, while free translations and
turns follow the target. Limit Distance, Limit Angle, free Width and straight Slot bounds
act as inclusive stops. Axis-aligned cases keep the exact solver and its refusals. General
rotations and Hinge stops use the bounded solver and the same certified residual bounds.
Collision detection, Dynamic Clearance and Physical Dynamics use the mesh-certified tier described below. The Mate Controller is described above.

Set a Hinge's stops with `assembly_edit_mate` and `angle_limits: [min,max]`, in signed degrees
within [-180,180]. The angle runs about the first selected axis by the right-hand rule.
Each component's zero direction is its local axis crossed with the local coordinate axis
least parallel to it, with X first on ties. This definition comes from the selected analytic
axis, independently of the pick position. Hinges without stops keep their existing bytes.

### Pull a part

A placement asks for six numbers and a pointer has two or three. A crank asked to move and keep its
turn can do neither, so a drag in the view does not ask for a placement. It takes hold of a point
of the part and asks for that point to come under the pointer, on the line the viewer sees it on, or
for how the part should turn about it
(`Pull`, `AssemblyDocument::pull_drag`). A turn says how far round as well as where it ends, and is
followed in steps of an eighth of a turn. So 240 degrees go the way they were asked, a full turn
takes what is geared to the part along, and a part held at a stop is not brought round from behind. The mates are equations that hold all the way:

1. The rates of the mates at the pose give the ways they leave open
   (`crates/soliddraft-assembly/src/mates/motion/pull.rs`). The step is the one along those ways
   that brings the point nearest to first order. It is then put back on the mates by the bounded
   solver, and kept only when the point came nearer. This is the Gauss-Newton method on the poses
   the mates allow (Absil, Mahony and Sepulchre, *Optimization Algorithms on Matrix Manifolds*,
   chapters 4 and 8). Poses it only passes lie near each other, so putting them back reuses one
   breakdown of the rates for as long as that takes nine tenths of the miss off at a time: the
   simplified Newton method (Deuflhard, *Newton Methods for Nonlinear Problems*, chapter 2).
2. Several answers can bring the point to one place. A part that can come there without turning does
   not turn, and one that can turn about the point does not slide. The other parts move as little
   as they can.
3. A stop is not a row of the rates: the step is put back on it, so a part goes along a stop
   and comes off it again.
4. Steps are short, so a loop keeps the way round it is. At the end of a stroke nothing moves the
   point to first order. There the loop goes on the way it was going over the whole pull, and
   either way when it was drawn in line and has not moved.

The final pose is proved as every other one is. `pulls` says what came of it: whether the mates leave
the part what was asked, only something else or nothing at all, and why a pull was refused. The view
says that of a part that stays. When a step takes longer
than a frame the rest of the drag is solved beside the window (`drag_beside`): on a thread, or on the
browser's motion worker. While that worker still reads the assembly the window solves on.

The first solve after opening rebuilds the parts to read the faces their mates are on, which takes
far longer than a frame. Such a drag is left to the thread or the worker from its first step
(`solve_reads_parts`), and the answer brings what was read, so letting go does not wait for it
either.

A drag that was let go is final. While its last step is still being solved the parts follow, and
whatever comes next, an edit, an undo or a save, first keeps it (`settle_drag`).

## Mechanical motion

`assembly_mate_gear` takes `joint_a` and `joint_b`, the names of two existing Hinge or unlocked
axis-axis Concentric mates. `ratio: [a,b]` means the first turns through `a` revolutions while
the second turns through `b`. The default direction is opposite. `reverse: true` makes their
rotations have the same sign. The joints must represent different pairs of components.

`assembly_mate_rack_and_pinion` takes a pinion `joint`, a `rack` endpoint and positive
`travel_per_turn` in millimetres. The rack endpoint is a plane or an axis whose local normal
or direction defines positive travel. `reference` optionally names the part whose origin
is the rack's reference, by its component id or its path inside a sub-assembly; otherwise the
holding assembly's origin is used. Positive travel
goes with positive pinion rotation, and `reverse` changes its sign. Use ordinary mates to
hold the rack's orientation and other translations.

`assembly_mate_screw` takes an unlocked axis-axis Concentric `joint` and positive `pitch` in
millimetres per revolution. Positive rotation about the joint's first axis advances the second
component along that axis. `reverse` reverses this travel. Screw cannot use a Hinge, which
already holds axial travel.

`assembly_mate_universal_joint` takes `input` and `output`, a cylinder or axis on each of two
shafts. It models the cross of a Hooke's joint. The input arm is fixed in the input shaft
along its zero direction, the one Hinge stops use. The output arm is fixed in the output shaft
at right angles to its axis and to the input arm, in the pose when the mate is made. The arms
stay at right angles while either shaft turns. With the shafts at an angle b, this gives
tan(output turn) = tan(input turn) / cos(b), with both turns counted from the pose where the
input arm lies in the plane of both shafts (the Hooke joint in Uicker, Pennock and Shigley,
*Theory of Machines and Mechanisms*). Parallel shafts turn together evenly. The relation
only couples the turns: hold each shaft with a Hinge or Concentric, and keep the axes
meeting with other mates if the joint centre matters. Two arms on one component are refused.
The joint has no direction, so `reverse` is refused. Shafts at right angles lock a real
joint. Making the mate, or a drag that would put the shafts there, is refused by name
whenever the shafts are not proved off a right angle.

These relations capture the current pose as their initial phase. They reference the source
joint ids and analytic endpoints. Deleting a referenced source joint or enabling a source
Concentric's Lock rotation is refused atomically. `assembly_edit_mate` accepts a Gear's `ratio`,
any mechanical relation's `reverse`,
and a Rack or Screw's `pitch`. Editing these settings captures the current pose as the new
phase, as editing a Linear Coupler's ratio does.

The angle uses the same local transverse frames as Hinge stops. Each relation saves its last
accepted unwrapped angles, so continuous dragging follows multiple revolutions and resumes
that motion after reopen. For nested joints, the parent saves these angles in occurrence
overrides. Each occurrence keeps its own winding, and the child file stays unchanged.
One edit or drag may turn a coupled part any number of times: half a turn of a crank geared
2 to 1 takes its wheel a whole turn, and a nut lifted 20 mm on a 5 mm pitch turns four times.
A mate that is new, or changed in more than its value, does the same. The solver gets there
in steps too short to hide a turn. At each it counts the turns by the
relation itself, since a nut's height or the other gear's angle says how many went before
(`turns_at` in `mates/motion/native.rs`). The part being dragged is the exception. Its
target is an orientation, which says nothing of whole turns, so one update turns it less than
180 degrees; an Angle mate edited by half a turn or more likewise goes the short way. The
timeline drives angles past both limits. A rotation drag can advance a screw axially; a translation drag can turn it.
Gear, Rack, Screw and Universal Joint report bounded proofs under B5's residual contract.
Their stored file entry has `kind: "mechanical"` and `mechanism: "gear"`, `"rack_and_pinion"`,
`"screw"` or `"universal_joint"`. A Universal Joint stores no joints and its two shaft axes as
`ends`.

Linear Coupler remains exact on axis-aligned supports. Dragging either component drives its
partner. Scalar coefficients in bounds are divided out exactly, so a scaled slide can stop
at a Limit Distance. Bounds that cannot reduce to a coordinate or a difference after this
normalization remain refused by name. Exact drag wishes beyond a stop approach the nearest
feasible point along the requested translation; every accepted pose still uses the exact solve.

These are kinematic relations. They do not model teeth, thread contact, collision or dynamics.

## In assembly.json

```json
{
  "mates": [
    { "kind": "origin", "id": 5, "name": "O", "component": 2, "align_axes": true },
    {
      "kind": "distance", "id": 8, "name": "Z",
      "a": { "path": "2", "document": "3f0c...", "face": { "feature": 3, "generator": { "kind": "end_cap" } } },
      "b": { "path": "4", "document": "91ab...", "face": { "feature": 3, "generator": { "kind": "start_cap" } } },
      "alignment": "opposed",
      "distance": { "text": "gap", "tree": { "Ref": 9 } }
    },
    {
      "kind": "coincident", "id": 10, "name": "Cx",
      "a": { "path": "2", "document": "3f0c...", "face": { "feature": 3, "generator": { "kind": "side", "entity": 2 } } },
      "b": { "path": "4", "document": "91ab...", "plane": { "on": "datum", "datum": "right" } },
      "alignment": "aligned"
    },
    {
      "kind": "perpendicular", "id": 11, "name": "R",
      "a": { "path": "2", "document": "3f0c...", "plane": { "on": "feature", "feature": 6, "normal": [0, 0, 1] } },
      "b": { "path": "4", "document": "91ab...", "face": { "feature": 3, "generator": { "kind": "end_cap" } } }
    },
    {
      "kind": "width", "id": 12, "name": "W",
      "groove": [{ "path": "2", "...": "..." }, { "path": "2", "...": "..." }],
      "tab": [{ "path": "4", "...": "..." }, { "path": "4", "...": "..." }],
      "alignment": "aligned",
      "constraint": { "mode": "percent", "percent": 25.0, "flipped": true }
    },
    {
      "kind": "lock", "id": 13, "name": "L",
      "a": { "path": "2", "document": "3f0c..." },
      "b": { "path": "4", "document": "91ab..." },
      "relative": { "rotation": [0.0, 0.0, 0.7071067811865476, 0.7071067811865476], "translation": [10.0, 10.0, 30.0] }
    },
    {
      "kind": "concentric", "id": 14, "name": "C",
      "a": {
        "path": "2", "document": "3f0c...", "face": { "feature": 5, "generator": { "kind": "side", "entity": 1 } },
        "support": { "kind": "axis", "direction": [0, 0, 1], "through": [10.0, 5.0, 0.0], "radius": 4.0, "outward": false }
      },
      "b": {
        "path": "6", "document": "77de...", "face": { "feature": 3, "generator": { "kind": "side", "entity": 1 } },
        "support": { "kind": "axis", "direction": [0, 0, 1], "through": [0.0, 0.0, 0.0], "radius": 4.0, "outward": true }
      },
      "alignment": "aligned",
      "lock_rotation": [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
    },
    {
      "kind": "coincident", "id": 15, "name": "P",
      "a": { "path": "2", "document": "3f0c...", "vertex": { "faces": ["..."], "position": [20.0, 15.0, 10.0] },
             "support": { "kind": "point", "at": [20.0, 15.0, 10.0] } },
      "b": { "path": "4", "document": "91ab...", "edge": { "faces": ["...", "..."], "fingerprint": { "...": "..." } },
             "support": { "kind": "axis", "direction": [1, 0, 0], "through": [0.0, -5.0, 0.0] } },
      "alignment": "aligned"
    },
    {
      "kind": "tangent", "id": 16, "name": "T",
      "a": { "path": "2", "...": "a planar face" },
      "b": { "path": "6", "...": "a cylinder or sphere, with its support" },
      "alignment": "opposed"
    },
    {
      "kind": "hinge", "id": 17, "name": "H",
      "axes": [{ "path": "2", "...": "..." }, { "path": "6", "...": "..." }],
      "planes": [{ "path": "2", "...": "..." }, { "path": "6", "...": "..." }],
      "alignment": "aligned",
      "plane_alignment": "aligned"
    },
    {
      "kind": "symmetric", "id": 18, "name": "S",
      "a": { "path": "4", "...": "a plane, an axis or a point" },
      "b": { "path": "6", "...": "one of the same kind" },
      "plane": { "path": "2", "document": "3f0c...", "plane": { "on": "datum", "datum": "right" } },
      "alignment": "aligned"
    },
    {
      "kind": "linear_coupler", "id": 19, "name": "K",
      "a": { "path": "4", "...": "a plane or an axis" },
      "b": { "path": "6", "...": "a plane or an axis" },
      "reference_a": { "path": "2", "document": "3f0c..." },
      "ratio": [1.0, 2.0],
      "reverse": true,
      "offset": "-381/5"
    },
    {
      "kind": "limit_distance", "id": 20, "name": "L",
      "a": { "path": "2", "...": "a plane" },
      "b": { "path": "4", "...": "a plane, an axis or a point" },
      "alignment": "opposed",
      "min": { "text": "5 mm", "tree": { "Number": [5.0, 1, 0] } },
      "max": { "text": "1 cm", "tree": { "Number": [10.0, 1, 0] } }
    },
    {
      "kind": "profile_center", "id": 21, "name": "P",
      "a": { "path": "2", "document": "3f0c...", "face": { "...": "..." },
             "support": { "kind": "profile", "normal": [0, 0, 1], "centre": [0.0, 0.0, 10.0], "sides": 4 } },
      "b": { "path": "4", "document": "91ab...", "face": { "...": "..." },
             "support": { "kind": "profile", "normal": [0, 0, -1], "centre": [0.0, 0.0, 0.0], "sides": 4 } },
      "alignment": "opposed",
      "distance": { "text": "2 mm", "tree": { "Number": [2.0, 1, 0] } }
    },
    {
      "kind": "slot", "id": 22, "name": "SL",
      "slot": { "path": "2", "document": "3f0c...", "face": { "...": "a wall or a round end" },
                "support": { "kind": "slot", "depth": [0, 0, 1], "ends": [[-11.0, 0.0, 0.0], [11.0, 0.0, 0.0]], "radius": 4.0 } },
      "pin": { "path": "4", "...": "an axis" },
      "alignment": "aligned",
      "constraint": { "mode": "distance", "distance": { "text": "4 mm", "tree": { "Number": [4.0, 1, 0] } }, "flipped": true },
      "lock_rotation": [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
    }
  ],
  "values": [
    { "id": 9, "name": "gap", "expression": { "text": "1.2 cm", "tree": { "Number": [12.0, 1, 0] } } }
  ]
}
```

- **Endpoints** name a face by occurrence path, part document, optional configuration and
  the part's persistent `FaceRef`, which is a feature id and what that feature made. Labels
  and kernel handles are never saved as identities. The face reference's own label and
  fingerprint are kept as written; only a repair message reads them.
- **Edge and vertex endpoints** carry `edge` or `vertex` instead of `face`. An edge is named
  by the two faces it separates, as a fillet names one. A vertex is named by every face that
  meets at it, and resolves to the one vertex all of them touch; its `position` is kept for
  messages only.
- **Supports.** An endpoint read as an axis or a point keeps what its proof found when the
  mate was made: the axis's signed direction and a point on it, or the point, with a radius
  and its material side where there is one. They are the nearest doubles and only the
  solver's status reads them, so the status needs no part. A solve reads exact values from a
  new proof, and a proof whose kind or direction differs from the stored one is refused as
  `dangling_reference`. A profile keeps its plane's normal, its centre and a polygon's number
  of sides; a slot keeps its depth, its two ends' centres and its radius. A planar face keeps
  none, so the status of a file just opened counts what a mate between such faces leaves free, and
  tells whether it holds once a solve has read them.
- **Plane endpoints** carry `plane` instead of `face`: a datum by name, or a plane feature by
  id with the normal it had when it was mated. A plane feature that now faces another way is
  refused as `dangling_reference`, as a face whose normal changed is. A plane feature built on
  a face is refused as `unsupported_plane`; mate the face itself.
- **Alignment** is the vector relation between the two outward normals: `aligned` when they
  agree, `opposed` when they oppose. The window may call one of them flipped. The saved word
  is always one of these two.
- **Distance** is measured from `a`'s plane toward `b`'s along `a`'s outward normal, or against
  the normal with `flipped`, which is written only when it is set. The number itself is not
  negative: a negative one that is typed or sent is kept as the same distance with `flipped`
  turned over. A value of the assembly or a Mate Controller position can still take it through
  zero. Between points and between axes there is no side to flip. These are supporting planes: the faces need not overlap, so this is not the minimum
  distance between two trimmed faces unless their projections overlap.
- **Coincident** puts `b`'s plane on `a`'s, with the normals as `alignment` says. It removes
  the two turns and the one translation a zero distance removes; it does not line up origins,
  hold the faces' in-plane positions or their spin about the normal. It stores no distance
  and has no expression, so it cannot be driven, and a distance edit on it is refused as
  `invalid`. The solver takes it as a distance of zero. A distance of zero stays a distance:
  nothing rewrites one family as the other.
- **Parallel** keeps `b`'s plane parallel to `a`'s, the normals as `alignment` says. It stores
  no distance. Its measurement is the signed gap along `a`'s normal, as a Distance's is.
- **Perpendicular** keeps the two normals at right angles. It has no alignment, because the
  normals are at right angles either way.
- **Width** names the groove's two faces, on one part, and the tab's two, on another. The four
  use all modes when each pair is parallel. Nonparallel selections use centered bisectors
  only, as described above. `alignment` relates
  `tab[0]`'s normal to `groove[0]`'s; flipping it turns the tab round. `constraint` is
  `free`, which keeps the tab's faces between the groove's and fixes no translation;
  `centered`, which puts the tab's mid-plane on the groove's; `dimension`, the gap from
  `groove[0]` to the tab face nearest it; or `percent`, that gap as a share of the play, the
  groove's width less the tab's, so 0 is against `groove[0]`, 50 is centred and 100 is
  against `groove[1]`. With `flipped` the gap and the share are measured from `groove[1]`.
  A dimension is an expression and can be driven like a distance. The mid-plane of the
  groove and of the tab are averages of exact offsets, so a width is one exact difference.
- **Concentric** reads each end as an axis or a point. Between two axes `alignment` relates
  their directions, as a cylinder's or circle's direction is the kernel's own; it is absent
  where a point is involved. `lock_rotation`, when present, is `b`'s turn in `a`'s frame as
  a cube matrix by rows or a bounded quaternion, taken where the solve leaves it
  when Lock rotation is turned on. It is allowed between two axes only. Planes are refused.
- **Tangent** reads a plane and a cylinder or sphere, or two curved faces as described above.
  On the exact plane-curved path, The radius is the
  kernel's square root of its squared radius, which must be a rational square, or the mate is
  refused as `unsupported_reference` with the square it found. `alignment` relates the
  curved face's outward normal at the contact to the plane's: `opposed` for a shaft lying on a
  table, `aligned` for one pressed against the plane from behind it. A bore's wall looks
  towards its axis, so the side flips for it.
- **Hinge** reads `axes` as a Concentric between two axes and `planes` as a Coincident, the
  first of each on one part and the second on the other. `alignment` relates the axes and
  `plane_alignment` the planes. Angle limits are not supported.
- **`picked`** on a Coincident, Distance or Limit Distance says its ends are the round edge or
  wall itself. It is written where that differs from the centre line. Without it, as in every
  assembly saved before it was added, a round edge or wall is read as its centre line, or a ball
  as its centre, and the mate keeps the answer it had. A flat face is stored first with it, a
  round edge is read as the plane of its circle, and `alignment` relates the two normals.
- **Coincident and Distance with an axis or a point** put the point, or the axis through its
  point, at the signed distance along the plane's outward normal, whichever end the plane is;
  an axis also lies parallel to the plane. Their `alignment` is kept but reads nothing. A
  Distance between two points fixes their Euclidean length. Between axes it keeps their
  directions parallel and fixes the transverse length. These two forms are bounded.
- **Symmetric** reads `a` and `b` as two planes, two axes or two points, of one kind, on two
  parts, and `plane` as a planar face or reference plane of any part. `b` is `a` mirrored
  about it. `alignment` relates `b`'s outward normal or direction to `a`'s mirrored: `aligned`
  for two faces that look away from each other across the mirror, as a mirrored part's do.
  It is absent for points. A plane or line square to the mirror is its own image, so `b`
  lies on `a`'s and the mirror may slide along its normal. Two cylinders or spheres must have
  equal radii.
- **Linear Coupler** reads `a` and `b` as planes or axes. Each part slides along its plane's
  outward normal or its axis's direction, measured from `reference_a` or `reference_b`'s
  origin when one is named, else from the origin of the assembly that holds the mate.
  `ratio[0]` of `a`'s slide goes with `ratio[1]` of `b`'s, the other way with `reverse`.
  `offset` is `ratio[0]` times how far `b` lies along its direction, less (plus, with
  `reverse`) `ratio[1]` times how far `a` does, taken where the parts are when it is made and
  written as an exact rational. Editing the ratio or `reverse` takes it again where the parts
  are then. The two directions may lie on different world axes.
- **Limit Distance** reads its ends as a Distance does: a plane, and a plane, an axis or a
  point. The distance from `a`'s plane may be anywhere from `min` to `max`, literal
  lengths with `min` no more than `max`, on the side `flipped` says. Planes are kept parallel as `alignment` says.
- **Profile Center** reads two profiles of one kind: two circles, or two polygons with as many
  sides. `b`'s centre goes on the line through `a`'s along `a`'s plane normal, and `b`'s plane
  `distance` from `a`'s along `a`'s outward normal, or the other way with `flipped`, the normals as `alignment` says.
  A polygon's edges line up with the other's: the solve takes the quarter turn about the
  normal nearest the authored one that does. Two circles keep their spin unless
  `lock_rotation` holds `b`'s turn in `a`'s frame, as a Concentric's does. The `distance` is
  an expression and can be driven.
- **Slot** reads `slot` as a straight slot and `pin` as an axis. The pin is parallel to the
  slot's round ends' axes, its direction as `alignment` says, and on the slot's mid-plane.
  Along the slot `constraint` is `free`, anywhere from the first end's centre to the second's;
  `center`, halfway; `distance`, that far from the first end's centre towards the second, or
  from the second with `flipped`; or `percent` of the run between them. `lock_rotation` holds
  the pin's turn in the slot part's frame. A distance is an expression and can be driven.
- **Lock** stores `b`'s placement in `a`'s frame, taken from where both are when it is added.
  Quarter turns use the existing exact integer-matrix and rational-offset path. General
  relative placements use the bounded path.
- **Values** use the part's expression grammar, units, decimal conversion and cycle checks
  (`soliddraft_model::ValueTable`). There is one evaluator. A value keeps its text as typed.
- **A driver** is a distance whose expression reads a value. It reads by stable id, so
  renaming the value changes the text and nothing else. A distance has one expression, so
  it has one driver; replacing it is an explicit request.
- **Mates of a later version** are kept exactly as read. While one is present, `solver.state`
  is `error` and nothing that would solve can commit, Update included.

The geometry hash leaves out `mates` and `values`, because the placements they decide are
hashed. An assembly with neither writes neither key, so old files keep their hashes.

## Solving

In the exact tier, plane normals are signed axes, which splits a solve in two:

1. **Rotations.** Parts joined by Locks, or by a Concentric with Lock rotation, turn as one
   rigid group, so the unknowns are the groups' turns. An Origin mate with axes fixes a
   group's turn. Each mate between planes relates two normals: equal or opposite for a
   Distance, Coincident, Parallel or Width, at right angles for a Perpendicular. Two axes
   relate their directions the same way, and an axis held in or at a distance from a plane,
   or a Tangent cylinder, lies at right angles to the plane's normal. A Symmetric relates
   three groups: `b`'s normal or direction is `a`'s mirrored across the mirror's normal, by
   its alignment. A Slot relates the pin's direction to the slot's depth, and a Profile
   Center between polygons asks that some edge of `b` lie along some edge of `a`. Every turn the exact solver can prove takes the normals
   it reads onto axes, so each group's candidates are the 24 quarter-turn rotations. One
   unlocked part held along a single axis may also keep its own spin about that axis, unless
   a mate places one of its axes or points: then it takes quarter turns only. A group no
   mate turns keeps its authored turn, unless a lock in it places parts by that turn; it
   then tries its authored turn and then every quarter turn. All
   groups are solved together, as a search over those candidates. Each group tries its
   candidates nearest its authored turn first, in a fixed order among equals, so an
   authored pose that already holds is kept and one that does not moves by the smallest
   turn that works. The answer does not depend on the order the mates were added. When no
   assignment exists, the refusal names a smallest set of mates that still cannot hold
   together. The search refuses as `too_large` past 200,000 steps.
2. **Translations.** Each distance, width and lock becomes an exact difference of one world
   coordinate, so each axis is a graph of differences. A lock adds one on each axis. Two axes
   on one line add one on each of the two world axes across their direction, a point on an
   axis does the same, two points on one add one on each world axis, and a point or axis at a
   distance from a plane adds one along the plane's normal. A Slot adds one across the slot
   and, with a position, one along it; a Profile Center adds a distance and a point on an axis;
   a Symmetric between points adds one on each world axis along the mirror. Each reads the
   quarter-turn matrix of its part's turn, so the difference stays rational. Walking the graph
   places everything connected to the origin, or to the group's first component. An edge that
   disagrees by more than 1e-9 mm is a conflict.

   Some relations are not differences. A Symmetric puts `a + b = 2 s` along the mirror's
   normal, three parts at once, and a Linear Coupler relates two parts by a ratio, across two
   world axes when their directions differ. These are solved over the graphs' roots by exact
   elimination in rationals, the unknowns ordered so that a later component's root moves
   before an earlier one's; whatever stays free keeps its authored place. A relation that
   reduces to a nonzero constant is a conflict, named with the mates it came from.

   Bounds come last: a Limit Distance, a free Width and a free Slot each ask `lo <= t_b - t_a
   <= hi` along one world axis. Over what elimination leaves free these are difference
   constraints, decided exactly by Bellman-Ford; a negative cycle is a conflict that names its
   mates. Each free coordinate then keeps its authored value where the bounds allow it and
   otherwise takes the nearest value they allow, earlier components first, so the same file
   always gives the same placements. Scalar coefficients are divided out exactly. A bound
   that still cannot reduce to a coordinate or a difference is refused as `unsupported_reference`.

The two steps are solved together. Which axis a distance's planes face decides which
coordinate it moves, so a turn that keeps every normal right can still leave a distance
that cannot hold, while another turn holds it exactly. The search therefore accepts turns
only when the translations they leave also hold, checking each mate's translation as soon
as its parts' turns are chosen, and backtracks otherwise. While some mates still wait for
their parts' turns, a bound that reads a ratio is left out of that check, because a mate not
yet in may make it a difference or a constant; it is refused only if it cannot reduce to a coordinate or a difference
once every mate is in. Turns that take a group's mated
normals onto the same axes decide the same, so only one of them is tried. An assembly is
over-constrained only when no supported turns work. The refusal then names a smallest set
of mates that cannot hold together under any of them, with what each mate asks in the pose
nearest the authored one.

An unconstrained coordinate keeps its authored value. A group with no Origin mate keeps its
first component where it is, because something has to stay put, and it still reports its
freedoms. Nothing is ever a hidden fixed flag.

### Rigid and flexible sub-assemblies

A solve moves *movers* (`crates/soliddraft-assembly/src/mates/bodies.rs`):

- a part placed in the root or in a flexible sub-assembly;
- a rigid sub-assembly, whole. It has six freedoms however many parts it holds. Its own mates
  are not read, because nothing in it moves;
- the frame of a flexible sub-assembly, when one of its mates reads it. The sub-assembly's own
  mates join the solve, each with the sub-assembly's path in front.

A mate on a part inside a rigid sub-assembly is a mate on the sub-assembly. Where the part
sits in it at a quarter turn, the plane, axis or point the mate reads is carried into the
sub-assembly's frame in rationals, so the exact tier stays exact. Otherwise the bounded tier
keeps the part's own geometry and moves the part with its mover, and the certificate is taken
at the part's final pose. A mate between two parts of one rigid sub-assembly is refused when
it is made.

An Origin mate inside a flexible sub-assembly ties a part to the sub-assembly's frame, not to
a place in the root. So the root can move the sub-assembly by its mates in both modes. It does
so only when it has to: every solve first holds each such frame where it is, and only when the
mates cannot hold that way does it let a frame slide without turning, then move freely, one
frame at a time. A mate that drives a part inside a sub-assembly nothing else holds therefore
moves the part and leaves the sub-assembly. A
coupler or a rack measured from that assembly's origin follows the frame too. A turn or slide
of a frame that no mate sees moves no part, so it is not counted as a freedom.

What a solve moves inside a flexible sub-assembly is kept as an override in the root, never
written to the sub-assembly's file. Each instance has its own overrides and so its own pose.

### Large assemblies

A body its Origin mate holds whole separates what hangs on it: each side is solved apart, so
a machine on a fixed bed is many small problems. Inside one problem each mate reads two or
three movers, so the Jacobian is kept as sparse rows. Bodies with the fewest neighbours are
eliminated first, both to count freedoms and to take a numerical step. Up to 16 movers a step
uses plain elimination.

An edit pays for the mechanism it changes. The freedoms and residual proofs found
for each side are kept until its poses or mates change (`Groups` in
`crates/soliddraft-assembly/src/mates/motion.rs`). A face's proof belongs to a revision, so a
part's file is looked for only when a proof is missing.

A drag and a motion ask for many steps of the same mates. The mates are read and proved at the first
one, and only those that can bear on what moves are kept (`Mechanism` in
`crates/soliddraft-assembly/src/mates/mechanism.rs`): the ones connected to it without passing through a
part that is held whole, with the frames of flexible sub-assemblies around them. What moves is what
was taken hold of with all that is under it (`carried`), or the parts a driven mate is between. A step reads
where those parts are, the turns of their coupled joints and the values that are driven, solves and
proves them, and writes them back. Nothing else is read, moved or tested until the drag is let go,
when every mate is. On the desktop the steps of one drag run on one thread, which keeps its
copy of the assembly; the browser's worker does the same.

A step first finds where what was taken hold of goes by its own mates. The sub-assemblies around it stay,
and give one after another when it cannot move otherwise: first those beside it, then the smallest it is
in. The rest then follows from the outside in (`ProvenProblem::taken_along` in `mates/command.rs`): each
group that hangs together goes as one with what holds it where its mates to the outside let it, and only
else as near as they do. Loops and coupled joints are led there in short steps.
`crates/soliddraft-assembly/tests/drag_trees.rs` builds random assemblies in assemblies, drags anything in
them and checks this from where the parts are.

The rates of the mates are carried along by the arithmetic that evaluates them (`Rate` in
`mates/motion/rate.rs`), so they are exact to rounding and cost one evaluation for each mover a mate
reads. This is forward differentiation (Griewank and Walther, *Evaluating Derivatives*, chapter 3).
A Path and a Cam search for the nearest point of an outline, and their rates are read from values to
either side. A mate's exact numbers are rounded and enclosed once, when it is read (`Fraction` in
`mates/given.rs`).

The normal equations of a step are broken down by the block Cholesky method (`Normal` in
`mates/sparse.rs`). What the mates leave free is nearly singular there, and a Cholesky factor stays
as good as its numbers where an inverted block does not (Higham, *Accuracy and Stability of Numerical
Algorithms*, chapters 10 and 14). They can hardly tell how a chain of a thousand links is bent out of
its plane, so such a chain is dragged several times slower than anything else of its size.

`crates/soliddraft-assembly/tests/drag_speed.rs` times a step of a chain, a train of gears, closed
loops, loose parts and a rigid sub-assembly at 200 and 1,000 parts, and a frame of a motion.

### Closed loops

A four-bar or a slider-crank holds in more than one arrangement: with the crank where it is,
the other links can sit on either side. A solve from far away may land in either, and
certifying the residuals cannot tell them apart. So a closed loop is driven
(`crates/soliddraft-assembly/src/mates/motion/track.rs`) rather than solved at its end:

1. An edited angle, distance or position in a loop, a Mate Controller position and a drag all
   run from the old value to the new one in steps of at most 5 degrees, or an eighth of a
   length. An angle goes the short way round.
2. Each step starts from where the mates point, to first order. At a dead centre, where a
   parallelogram lies flat and could cross over, they point more than one way, and the way the
   loop was going says which.
3. A step counts only when the answer is near that start and no body turned more than 20
   degrees. Otherwise it is halved and tried again.

The way a loop was going is part of where it is. The open assembly keeps it for each part
(`Heading` in `mates/motion/heading.rs`), and every edit, drag, frame of a motion, undo and
redo takes it along. It is a line, not a direction: a value that turns back at a dead centre
takes the loop back the way it came. A part that was moved some other way has none, and no
file keeps it, so a loop saved exactly at a dead centre and opened again may take either way
out.

A mate that is new, or changed in more than its value, has no old value to go from. When the
mates that hold already close a loop or couple joints, the parts go in the same short steps the
way that brings the new one nearest while the others go on holding. Where that ends short of
it, the mates are solved at once from where the parts were, as in an open chain.

An edit that cannot finish is refused, saying how far it got and naming the loop's mates. A
drag stops at the last pose reached.
Loops with nothing turning in them stay in the exact tier.

A bound fixes no motion: a Limit Distance, a free Width or a free Slot counts the slide it
bounds as free.

Freedoms come from the rank of the rigid-body constraint Jacobian at the solved pose, so a
shared rotation about an anchored origin counts. Every mover has six, wherever it is in the
tree; a pattern member follows its seed. The assembly's property panel and the Mate panel show
how many are left. A partial mate is valid: mates go on one at
a time. `require_fully_constrained` refuses a result with any freedom left.

## Commands

| Command | What it does |
|---|---|
| `insert_component` | Places a file, optionally at a placement |
| `assembly_measure_planes` | Reads the proven signed distance between two faces' planes |
| `assembly_mate_origin` | Adds an Origin mate |
| `assembly_mate_distance` | Adds a distance mate |
| `assembly_mate_coincident` | Puts two planar faces on one plane, `aligned` or `opposed` |
| `assembly_mate_parallel` | Keeps two planar faces parallel, `aligned` or `opposed` |
| `assembly_mate_perpendicular` | Keeps two planar faces at right angles |
| `assembly_mate_width` | Holds a tab's two faces between a groove's, `centered`, by `dimension` or by `percent` |
| `assembly_mate_lock` | Locks a part where it is relative to another |
| `assembly_set_flexible` | Makes the sub-assembly at `path` flexible, or rigid with `flexible: false` |
| `assembly_mate_concentric` | Puts two axes on one line, a point on an axis or two points on one; `alignment` between axes, optional `lock_rotation` |
| `assembly_mate_tangent` | Plane-curved or curved-curved contact, `aligned` or `opposed` |
| `assembly_mate_angle` | Sets signed `degrees` about an explicit `reference` direction |
| `assembly_mate_limit_angle` | Bounds that angle by `min_degrees` and `max_degrees` |
| `assembly_mate_hinge` | Puts two axes on one line and two planes on one plane, under one name |
| `assembly_mate_symmetric` | Mirrors `a` onto `b` about `plane`; `alignment` between planes or axes |
| `assembly_mate_gear` | Couples two joint rotations by a ratio |
| `assembly_mate_rack_and_pinion` | Couples a pinion joint to rack translation in millimetres per revolution |
| `assembly_mate_universal_joint` | Couples two shafts' turns through a Hooke's joint, by their axes |
| `assembly_mate_screw` | Couples a Concentric joint's rotation and axial travel by pitch |
| `assembly_drag` | Begins, updates, commits or cancels a placement preview, or performs one complete move |
| `assembly_mate_linear_coupler` | Couples `b`'s slide to `a`'s by `ratio`, with `reverse` and optional `reference_a` and `reference_b` parts, by component id or by path inside a sub-assembly |
| `assembly_mate_limit_distance` | Holds a distance between `min` and `max`, `aligned` or `opposed` |
| `assembly_mate_profile_center` | Centres two profiles `distance` apart; `lock_rotation` for circles |
| `assembly_mate_slot` | Puts `pin` in `slot`: `free`, `center`, `distance` or `percent`, with `flipped` and `lock_rotation` |
| `assembly_mate_path` | Keeps `point` on the outline of the planar face `path` |
| `assembly_mate_cam` | Keeps `follower` touching the profile of `cam`, the cam's flat end face |
| `assembly_edit_mate` | Changes a literal distance, an alignment, `align_axes`, a width's or slot's `percent`, `flipped`, a hinge's `plane_alignment`, a `lock_rotation`, a limit's `min` or `max`, or a coupler's `ratio` or `reverse` |
| `assembly_delete_mate` | Removes a mate; components stay where they are |
| `assembly_set_value` | Adds or changes a value |
| `assembly_rename_value` | Renames a value |
| `assembly_drive_mate` | Binds a distance to values |
| `assembly_update` | Accepts the current source revisions and solves on them |

A face is named by its label, or by `feature`, `generator` and, for a side, `normal`. A
reference plane is named by `plane`: "Top plane", "Front plane", "Right plane" (or the name
the part gave its datum) or a plane feature's name. An edge is named by `edge`, the labels of
the two faces it separates, and a vertex by `vertex`, the labels of the faces that meet there.
Each must find exactly one face, plane, edge or vertex. The stored result is the `FaceRef`,
the plane's reference, the `EdgeRef` or the `VertexRef`, with the support its proof found.

Every change runs one transaction: copy the truth, change the copy, prove and solve it, then
publish truth, placements and display as one undo step. A refusal changes nothing and keeps
the redo stack. Refusals are JSON: `refused` holds the code, with `message`, `mates`,
`remaining_dof` and `free` where they apply.

| Code | Why |
|---|---|
| `under_constrained` | A strict request left freedom |
| `over_constrained` | The mates cannot all hold |
| `dangling_reference` | A stored face is gone at the proposed revision |
| `ambiguous_reference` | A selector or reference finds several faces |
| `no_such_face` | A selector finds nothing |
| `unsupported_configuration` | A mate or its source names a configuration the part lacks or cannot be built in |
| `unsupported_plane` | The kernel will not prove this face's plane |
| `unsupported_reference` | A support or pair is outside the family's contract, a profile or slot lacks a proof, a nonparallel Width uses a mode other than Centered, or an exact bound cannot reduce to a coordinate or a difference |
| `unsupported_placement` | The exact tier cannot prove the requested placement |
| `uncertified` | The bounded solver could not find or enclose an acceptable stored pose |
| `uncertain_rank` | The numerical constraint rank is uncertain near a singular pose |
| `unsupported_motion` | A mechanical relation references an unsupported or locked joint |
| `not_parallel` | The two planes are not parallel, or a Width's groove or tab faces are not |
| `proof_unavailable` | The pinned revision's bytes or a kernel are not available |
| `unknown_mate` | The assembly holds a mate this version cannot solve |
| `driven_input` | A literal edit of a driven distance |
| `already_driven` | A second driver, without `replace` |
| `unit_mismatch`, `value_cycle`, `invalid_value` | The expression cannot be used, a percentage is outside 0 to 100, a coupler's ratio is not positive, or a limit's least distance passes its greatest |
| `too_large` | Turns that take too long to decide |
| `both_fixed` | Every part the mate is between is fixed, so none can move |
| `invalid` | A request that names nothing usable, such as a distance edit of a mate without one, or Lock rotation on a polygon's Profile Center |

## The Mate panel

Two picks choose the mate. `mates/fit.rs` holds one function, `takes`, from a family and what its
ends are (a plane, a centre line or a point, and whether it belongs to a curved face) to whether
the family takes them. The solver refuses by it, and `mates_for` ranks by it what the panel
offers, so nothing is listed that would be refused for its kind:

| Picks, in either order | Chosen | Also offered |
|---|---|---|
| Two flat faces or planes | Coincident | Distance, Parallel, Perpendicular, Limit Distance |
| A round face, cone, ball or round edge with one of them, a straight edge or a corner | Concentric | Coincident for an edge or corner on a wall and a corner on a ball, Tangent between curved faces, and Distance, Parallel or Perpendicular where they apply |
| A flat face and a round face or ball | Tangent | Distance, Limit Distance |
| A flat face and a cone | Tangent | |
| A flat face and an edge or corner | Coincident | Distance, Limit Distance |
| Straight edges and corners | Coincident | Distance, and Parallel and Perpendicular between edges |

Lock is offered for every pair. "More types" lists the families that take other picks or joints. A
pick is a face, or a round or straight edge or a corner within a few points of the pointer; a part's
Front, Top and Right planes are in the details. What the pointer is on lights, not its part. Another
face of a part that is picked takes the first one's place, and a pick clicked again is let go.

The mate is worked out as soon as its picks are made. `AssemblyDocument::preview` runs the command
that OK stands for on a copy of the truth and draws the parts where it puts them.
`accept_preview` publishes that copy as one undo step. Every other edit, Cancel and Escape put
the accepted placements back exactly. A pair that cannot be solved says why at once and draws
nothing. The alignment starts as the one that turns the part least, and as faces meeting where
neither turns it less; Symmetric compares with the mirror image, and a Tangent to a reference plane
keeps the part on its side. Flip is there where the mate reads which way both picks point, so not
for a corner, nor for a line in a plane. A Distance starts at what it is now, unless one was typed.
A distance from a flat face has a side: its Flip puts the part on the other one, and turning the part
over is called Turn over there. OK and Clear put the settings back, so none reaches the next mate. After OK the form stays open with
nothing picked, and pressing **Mate** then leaves it open.

Each mate's row in the tree says its value. A double-click on the row, or **Edit mate** on its
right-click menu, opens the form on that mate (`mates/edit.rs`) with the keyboard in its value. What
is typed shows on the parts as a new mate does, through `edit_mates` in place of the command that
adds one. OK keeps it as one undo step and closes the form. The mate keeps its type and its faces.
What is typed over a distance that a value drives takes that value's place.

Until OK the assembly is as it was. `AssemblyDocument::placed_local`, `placed_world`,
`placed_bounds` and `accepted_worlds` give the accepted placements whatever the view shows: a mate
before OK, a drag, a simulator's pose or the exploded view. Everything that writes or checks the
assembly reads them, and a check asked for during a drag is about the drag. The occurrence table has
what is shown. `model_summary` lists the occurrences as shown, exploded or dragged, but never with a
mate that is not accepted.

Mates can put a part inside another one. `mates/reach.rs` compares each part that mates move with how
it lay before, on every road: a new mate, another value, a flip, the Mate Controller and its
animation, Update, another configuration, a replaced part and a sub-assembly made flexible. Two parts
are compared as a pair, so an overlap that was there hides no new one. When a part comes to lie deeper
in another than its display mesh can be out by, or no straight line runs from it to the outside, it
slides along what the mates leave free by the least that clears the other parts' boxes. Parts that
slide along with it count as one with it, and none of them may end up worse than it was. Where the
mates leave no way out it stays. A part moved by hand stays where it is put, and so do parts that cuts
moved: those are only told of. The window says what moved and what is left inside. A tool or a script
gets just the placement its command asks for, so the same commands always give the same assembly;
`note` in its answer or in `model_summary` says what the last command buried.

Whether two parts share space is asked of their meshes as solids, by the search guarded drags use, and
each mesh is made ready for that once. At the window a mate shows as soon as it is solved. The
comparing runs beside it, on a thread or the browser's worker (`poll_reach`), and what then moves
clear belongs to the edit's own undo step.

Universal Joint takes the input shaft, then the output shaft. Slot takes a wall or round end of the
slot, then the pin. Path takes the flat face whose outline is the path, then a ball or a corner,
then what follows it. Cam takes the cam's flat end face, then the roller, ball or corner. Symmetric
takes the face, its mirror image, then the symmetry plane. Angle and Limit Angle take two
directions, then the positive reference direction. Width takes the groove's two faces, then the
tab's. Hinge takes the two axes' faces, then the two planes. Origin has its own button in the
details. Hinge also shows its planes' alignment, and Concentric, Profile Center and Slot a Lock
rotation box. A coupler's reference components are named through the MCP tools.

The Conflicts list shows the last refusal that named mates or freedoms, from a mate command or
from Update. It says what kind of refusal it was, lists each named mate with its family, and
offers Delete for it and Flip when that gives another answer. A refusal that left freedom lists the
free motions. The list reads only what the refusal already carries; it solves nothing of its
own. A success clears it.

## Proofs and Update

A face, edge or vertex can be on any body of its part. Its name says which feature made it, so it
is looked for in all the part's bodies (`Document::find_face`, `find_edge` and `find_vertex` in
`crates/soliddraft-model/src/document.rs`) and found there after a size changes; one that two
bodies now have is refused as `ambiguous_reference`.

A proof belongs to a document, a revision and a face, edge or vertex. It comes from the part
rebuilt from that revision's bytes on the kernel. `Kernel::entity_support` reads supported
rational, axis-aligned definitions exactly, without numerical work. The bounded path uses
`Kernel::entity_support_enclosed` for off-axis or algebraic analytic definitions. Its rational
endpoints enclose each native coordinate to a requested width of 2^-60. A profile or slot
still needs its existing topology proof. Torus and spline supports and intersection-only
vertices remain refused by name.

Exact gaps use rational local offsets and stored placements. `measurement.rational` holds
the exact value and `lo` and `hi` round outward. A bounded plane-gap measurement has
`certainty: "bounded"`, an outward enclosure, and no `rational` claim. Mate residual proofs
are separate: `solver.bounded` lists every certified mate in a bounded connected group, and
MCP mate rows copy the corresponding entry to `proof`. The Mate panel shows its bounds.

Editing or saving a part moves nothing. The accepted pin, pose and proof stand, and a
measurement whose source moved on says `retained`. Update is the only way forward: it loads
every source's proposed revision, proves the mates on them, solves, and commits pins, display
and pose together. A face whose feature is gone refuses Update even when a new feature made an
identical box with the same label, because the reference is to the feature, not the shape.

A proof needs the pinned revision's bytes. They come from the file while it is at that
revision, otherwise from the session's revision store. A part whose file is missing or has moved
on still shows, and its measurements report `proof_unavailable` until the file is back or Update.

A solve does not wait for such a part. A mate that reads it still holds as long as its parts stay
as they are to each other, so the solve keeps them so and solves every other mate as usual: what is
mated to the part goes where it goes. The status says which part cannot be read and which mates are
kept. A mate is kept only while it asks the same of the same faces at the same revisions as when it
was accepted. A new mate on the part, another value for one, a new revision of the part at its other
end, or a configuration that has the two elsewhere refuses as `proof_unavailable`, naming the
mate, and changes nothing. When a part mated to it was suppressed in this session and comes back,
it goes where the mate last held it.

## Limits for later batches

A Path follows face outlines only, not sketch curves or open chains of edges. Collision
uses the mesh-certified tier while dragging. Physical Dynamics is kinematic: it pushes, with
no forces, masses or friction. Mechanical relations add kinematics without contact
simulation.

Nonparallel Width Free, angular Dimension and Percent; Distance limits across two points or
two axes; the misaligned Concentric option; Parallel or Perpendicular between a plane and an
axis; a slot in a slot; profiles or slots whose local topology cannot yet be
proved; rounded or chamfered profiles; panel picking of edges and vertices; coupler and rack
reference parts inside sub-assemblies; pattern members; configurations; torus and spline supports; and
vertices defined only as intersections remain follow-up work.

B5 scenarios cover signed Angle, Limit Angle, curved Tangent, Euclidean distances,
nonparallel centered Width, and the earlier mate families on rotated parts. The exact
regression scenarios continue to check axis-aligned placements and rational measurements.

## Static assembly checks

The Assembly tab's Interference button opens the check panel. See [Interference Detection
and Clearance Verification](interference.md) for the static checks, proofs and refusals.

Choose Hole alignment in the same panel to inspect internal cylindrical axes, including
native cylinders in imported parts. Set the maximum lateral deviation and check the whole
assembly or chosen components. Results identify coaxial axes as aligned and parallel axes
with nonzero offsets within the maximum as misaligned. Clicking a row selects both parts.
The command is `assembly_check_hole_alignment`, with `max_deviation` as a length, optional
`paths`, and `include_hidden`. The check changes no placements, mates, pins or undo history.

Hole results use the `exact_axes` tier. Cylinder definitions and the stored placements are
read as rationals, so zero offset and the maximum-deviation boundary are exact comparisons.
Only axes exactly parallel to a world axis are supported. Nonparallel pairs and pairs beyond
the maximum are counted separately. Coaxial faces of one part share a single axis entry.
External cylinders are excluded. An unsupported cylinder, configuration or unavailable pin
marks its part unchecked and the report incomplete. Suppressed parts are excluded; hidden
parts are optional. One check takes at most 4,096 distinct bore axes.

This compares infinite bore axes, so separated holes on one line are aligned regardless of
their depth. It does not certify hole fit, diameter, fastener passage, angular deviation or
contact. Drag collision checks use the same certified meshes.


## Collision detection and dynamic clearance while dragging

In the Placement panel, enable **Collision detection** to stop
before penetration, or **Dynamic clearance** to keep a minimum distance
in millimetres. Both use B7's certified meshes at pinned revisions. They include hidden
parts and parts moved indirectly by mates. Suppressed parts do not participate. The check
omits pairs that do not move against each other, those inside one rigid sub-assembly among
them. It reports
the minimum across the remaining pairs. Unknown or unsupported geometry refuses the
update and leaves the previous preview in place.

Checks and mate solves run on a copy of the assembly: on a thread of its own, or in the browser
on a worker, which gets the assembly with its part files once for each drag and keeps it from one
move to the next. The interface keeps showing the last
accepted preview while work is pending. New wishes replace queued wishes. Release waits
for the latest wish before committing one undo step. Escape, undo and ordinary edits
cancel pending work; late results cannot change a cancelled drag. Saving always writes
the accepted assembly, including while a released drag is still being checked.

The drag follows the way to the wish, mate-solved all along it, with the search described under
[parts that move](interference.md#parts-that-move), and stops at the first contact. This checks
the path even when the target lies clear on the other side of an obstacle, and a coupled full
turn cannot hide behind a pose that looks the same. A pair that already touches, or is nearer
than the clearance, may go on sliding and turning, but not into each other; a pair that is into
each other when the drag begins may only come out.

The panel shows the nearest moving pair's distance interval. At a stop it names the
nearest faces and highlights one nearest face per part in orange. These are nearest
mesh faces, not a claim of exact B-rep contact. The default chord bound is 0.01 mm per
part, so a stop normally leaves a small gap above the requested distance. Exact contact
and exact threshold checks during motion remain follow-up work.

## Physical Dynamics

Physical Dynamics is a guarded drag in which the dragged component pushes what it meets
instead of stopping (`AssemblyDocument::begin_dynamic_drag`; the Placement
panel's **Physical Dynamics** box; over MCP `assembly_drag` with `push: true`, or
`assembly_physical_dynamics`). When a guarded step cannot be divided further short of
contact, the root component met is carried: it moves by the dragged component's
translation in every later step of that wish, as a wish its own mates still correct. A
part held by its mates, such as one locked to the base, does not move, and the drag stops
against it as a collision does. A pushed part can push another, up to 16 in one wish.

The dragged component and the parts it pushes move together, so nothing between them is
checked. Every other pair is. The report
names the pushed parts in `pushed`. Release commits the dragged and pushed components'
placements as one undo step.

It is kinematic: no forces, masses, friction, bounce or rotation of the pushed part. Only
one of the root's own components is dragged this way, and what it pushes is a root
component.

For MCP, set `collision: true` or `clearance: "2 mm"` on `assembly_drag` with
`phase: "begin"` or `phase: "move"`. Updates return `pending: true` while the worker
runs. Call `phase: "poll"` until `pending` is false to inspect the completed preview.
`motion` reports `tier: "certified_mesh"`, `stopped`, `clearance_mm`, the minimum
`distance` bounds, nearest `faces` and any `error`. Each face has a readable `face` label
and a persistent `reference` for display lookup. A `commit` during pending work
requests release; poll until completion before relying on the committed assembly.
