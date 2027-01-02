# Assemblies

An assembly places parts and other assemblies. Each stays its own file: the assembly
references them by id, pins the revision it was last rebuilt against, and keeps display
copies of what it shows, so it opens and looks as saved without opening another file.
The code is `crates/soliddraft-assembly`; the envelope, references and hashes it builds on
are in [documents.md](documents.md).

## The file

A `.dwasm` file is a document envelope with these entries:

| Entry | Section | What |
|---|---|---|
| `manifest.json` | | id, kind `assembly`, format `soliddraft-assembly/1`, hashes, a copy of every source reference |
| `assembly.json` | required | the truth, below |
| `placements.bin` | required when present | unnamed components of a large assembly, as fixed records |
| `cache/refs/<id>/<revision>/...` | optional | display copies at the pinned revisions |
| `import.json` | optional | the record of the scene import that wrote the assembly, if one did |

Writing is deterministic: the same assembly and copies give the same bytes. `import.json`
is outside both hashes and is kept as read when the assembly is saved; see
[exchange.md](exchange.md#scene-import).

## Mesh references

An assembly places parts, sub-assemblies and mesh references. A mesh reference (`.dwmsh`,
`crates/soliddraft-assembly/src/reference_mesh.rs`) is an imported mesh: it is drawn,
picked, hidden, coloured and moved like a part, and has no features and no exact solid.
Measure, mass properties, mates and drawing projection refuse it with "is a mesh
reference body; it has no exact solid". Scene import writes them
([exchange.md](exchange.md#scene-import)), and [Convert to solid](#convert-to-solid) makes
parts of them.

| Entry | Section | What |
|---|---|---|
| `manifest.json` | | id, kind `mesh`, format `soliddraft-mesh/1`; the geometry hash is the mesh's hash |
| `mesh.json` | required | the name, the source (file name, format, SHA-256, node in the file), vertex and triangle counts, and the BLAKE3 hash of `mesh.bin` |
| `mesh.bin` | required | the mesh as a [display mesh](#displaybin), in millimetres in the body's frame |
| `cage.json` | required when present | for a mesh that was a closed Catmull-Clark surface with no crease: its control cage, as a freeform feature saves one |
| `surface.bin` | required when present | for a mesh with textures or several materials: the materials, the material of each face of the mesh, a texture coordinate per vertex and the image files (`crates/soliddraft-assembly/src/surface.rs`); `mesh.json` names its BLAKE3 hash |

The revision is the semantic hash of `mesh.json`, which names the mesh's hash, so a
changed mesh is a new revision and a renamed one keeps its geometry hash. A reader refuses
a file whose `mesh.bin` is not the mesh `mesh.json` names. An assembly's display copy of a
mesh reference holds the same `mesh.bin` bytes as `display.bin`; without the copy, the
loader reads the mesh from the file itself, with no kernel. A mesh reference has one
level of detail.

## assembly.json

```json
{
  "format": "soliddraft-assembly/1",
  "name": "Conveyor",
  "units": "mm",
  "sources": [
    { "id": 1, "document": { "id": "3f0c...", "kind": "part", "path": "parts/bolt.dwprt", "pinned": "blake3:..." } }
  ],
  "components": [
    { "id": 2, "source": 1, "placement": { "translation": [10.0, 0.0, 0.0] } },
    { "id": 3, "name": "Drive end", "source": 1, "placement": { "rotation": [0.0, 0.0, 0.7071067811865476, 0.7071067811865476] }, "hidden": true }
  ],
  "patterns": [
    { "id": 4, "seeds": [2], "rule": { "kind": "linear", "direction": [1.0, 0.0, 0.0], "spacing": 20.0, "count": 8 } }
  ],
  "overrides": [
    { "path": "2:4.3", "suppressed": true }
  ],
  "next_id": 5
}
```

- **Ids.** Sources, components, patterns, mates and values take their ids from one
  counter, `next_id`, and an id is never reused. Configurations and explode steps shape
  nothing and count apart, from `next_configured_id`, which a file without them leaves out. Ids are stable for the life of the assembly; names are
  labels. A component without a name shows as its source's file name and its id.
- **Sources** are the documents the assembly places. Each is a `DocRef` (see
  [documents.md](documents.md#references)) with its pinned revision. A thousand
  placements of one bolt share one source. A source lives as long as a component places
  it: deleting its last component removes it, and Undo brings both back. A hidden or
  suppressed component still places its source. A source's `configuration` picks the
  configuration placed, and left out it is the one the file was saved in. For a part it is
  the configuration's stable id from the part file (`Default` for its Default); for a
  sub-assembly it is the number of one of its configurations. One document placed in two
  configurations is two sources.
- **Components** place a source. `placement` is rigid: `translation` in millimetres and
  `rotation` as a unit quaternion `[x, y, z, w]`, each left out when it is the identity's.
  There is no scale and no mirror: scale would change dimensions and mass, and a mirrored
  part is an opposite-hand part of its own. `hidden` components are not drawn but still
  count for mass and bills of materials. `suppressed` components are left out entirely.
  A sub-assembly's component is `rigid` when it is placed; without it the sub-assembly is
  flexible ([subassemblies.md](subassemblies.md#rigid-or-flexible)). Components are kept in id order,
  which is the tree's order.
- **Patterns** store the rule, never the copies. A linear pattern has a `direction`,
  `spacing` and `count`, and optionally a `second` direction with its own; a circular
  pattern has an axis `origin` and `axis`, an `angle` between neighbours in degrees and a
  `count`. Counts include the seed. Member 0 is the seed itself; the rule generates
  members 1 and up, numbered row by row for two directions. Each member repeats every
  seed, sub-assemblies included. `skipped` leaves members out by number; the others
  keep theirs. When an edit numbers the members afresh, as another count in a grid does,
  what was left out, coloured or moved stays at its row and column. A third kind, `driven`, follows a part: see
  [Patterns that follow a part](#patterns-that-follow-a-part).
- **Unresolved mates** (`unresolved_mates`, by id) name a face or edge that the part now
  there, replaced or shown in another configuration, does not have. They are kept and listed, and every solve leaves them out.
- **Opposite hand** (`opposite_of`) records the sub-assembly a mirrored one was made
  from, the configuration it was placed in, and in `parts` one record per occurrence
  inside it that was posed or chosen: its `placement`, `hidden`, `suppressed` and
  `flexible` where the mirrored instance had its own, and `same` with the flipped axis
  where it is the same file turned; see [Mirror](#mirror).
- **Overrides** change one occurrence below the assembly's own components: hide a part
  inside a sub-assembly, suppress one bolt of a pattern, move one member, make a sub-assembly
  inside another `flexible` or not. Unset fields
  leave the occurrence as its own assembly has it. A placement override is relative to
  the assembly that contains the occurrence. The assembly's own components are changed
  on the component, never by an override.
- **Appearances** colour occurrences (see [Colours](#colours)), with `snapshots`
  holding the appearances they use.
- **Mates and values** tie components together; see [mates.md](mates.md). A placement is
  still the truth of where a component is: a solve writes placements, and an assembly with
  no mates keeps them as authored.
  Interference and clearance checks read placements and save nothing; see
  [interference.md](interference.md).
- **Configurations and the exploded view**: see [Configurations](#configurations) and
  [Exploded views](#exploded-views).
- **Item numbers** the [bill of materials](#bill-of-materials) keeps, in `item_numbers`,
  only after an edit that would have renumbered a row. Outside the geometry hash. A file
  that holds them is written as `soliddraft-assembly/4`, which SolidDraft 0.11.x does not
  open. A file with left-out or followed pattern members, unresolved mates or an opposite
  hand is written as `soliddraft-assembly/5`, which earlier versions do not open.
  A file with chosen collision shapes is `soliddraft-assembly/6`, and one with
  [cuts or hole series](#cuts-and-hole-series) is `soliddraft-assembly/8`.
- **Collision shapes** chosen for [robot export](#robotics-export), in `collision`. Outside
  the geometry hash. A file that holds any is written as `soliddraft-assembly/6`, which
  earlier versions do not open; it also holds anything `/5` holds.
- **Fixed components** carry `"fixed": true` ([Fix and float](#fix-and-float)). A file with
  one is written as `soliddraft-assembly/7`, which earlier versions do not open; it also
  holds anything `/6` holds.
- **[Simulator values](#simulator-values)** of robot export, in `simulation`. Outside the
  geometry hash. A file with any is written as `soliddraft-assembly/10`, which earlier
  versions do not open; it also holds anything `/8` holds. `/9` is kept for a later
  feature, and a file with it is refused.
- **The [timeline](#timeline)**: mates driven over time, the exploded view's steps and the
  camera, in `timeline`. Outside the geometry hash. A file with one is written as
  `soliddraft-assembly/11`, which earlier versions do not open; it also holds anything
  `/10` holds. A [Mate Controller](mates.md#mate-controller) alone stays in
  `mate_controller` and asks for no newer number.
- **A display state with hidden edges.** A file with one is written as
  `soliddraft-assembly/12`, which earlier versions do not open; it also holds anything
  `/11` holds.
- **Instance numbers** ([Names](documents.md#names)): the number each component keeps and
  the highest each part has had, in the optional entry `numbers.json`. Outside every hash,
  so numbering an older assembly changes no revision; earlier versions open the file and
  leave the entry behind.
- **Reserved.** `display_states` is kept exactly as read until its format is defined.

## Fix and float

A fixed component stays where it is: a drag, `move` and the typed placement refuse it, and
mates and the solver treat it as held, moving the other parts. The tree writes `(f)` before
its name. Fix and Float are on the component's right-click menu, in the Placement panel,
in the command list, as `soliddraft asm fix|float`, and as the `fix` and `float` actions of
the assistant's `assembly_parts` tool (`assembly_set_fixed` over MCP). Neither moves
anything.

- The first component inserted into an assembly starts fixed; later ones float. Every
  component of an opened STEP assembly starts fixed. A file written before this says
  nothing, so it opens with every component floating, as before.
- A mate between two fixed parts that cannot hold is refused, naming the mate and the
  parts, and neither moves. After an Update moves a face, such a mate is reported the same
  way.
- A fixed sub-assembly holds its frame. Rigid, its parts stay with it. Flexible, its parts
  still move by its mates and by drag, except those fixed in its own file. A part fixed in
  a floating flexible sub-assembly is held in that sub-assembly's frame, which moves as a
  whole when a mate needs it to. Fix and Float change only the open assembly's own
  components; open a sub-assembly to change one inside it.
- A pattern's copies are as their seed. A mirrored copy takes the seed's state. A replaced
  component keeps its state. Form subassembly fixes the new sub-assembly when any part that
  went into it was fixed.
- In [robotics export](#robotics-export) the fixed parts are one link with the parts mated to
  the origin, held to `base_link`.
- The state is not part of a configuration: it holds in all of them, while each still keeps
  its own placements. A change of configuration holds each fixed part where that
  configuration places it, and is refused when the mates cannot then hold.

## Configurations

A configuration is a named state of the assembly: which components are hidden or
suppressed, where each sits, which configuration of its part or sub-assembly each shows,
the overrides below them, its mates' distances, limits and angles, the values that drive
them, which of its mates need fixing, the places of its patterns that follow a part and its
exploded view. The truth always holds the active configuration's state, so
loading, mates, interference, mass, the bill of materials, drawings and every export read
it as they read any assembly. Every other configuration keeps its own state in its row:

```json
"configurations": [
  { "id": 9, "name": "Default" },
  { "id": 10, "name": "Open", "state": {
      "components": [
        { "id": 2, "shows": { "source": 1 } },
        { "id": 4, "placement": { "translation": [10.0, 10.0, 44.0] }, "shows": { "source": 6, "configuration": "cfg1" } } ],
      "values": [ ... ],
      "mates": [ { "id": 7, "value": { "kind": "distance", "distance": { ... } } } ],
      "patterns": [ { "id": 8, "places": [ ... ] } ],
      "unresolved_mates": [] } }
]
```

- The row without a `state` is the active one. Adding the first configuration also adds
  `Default`, active, for the state the assembly had; the new one starts as a copy of it.
- Activating a configuration swaps: the truth's state goes into the row that was active
  and the chosen row's state into the truth, as one undo step. The structure is read
  again, what follows from the parts is worked out again (every mate is matched to the
  faces now there, at all its ends, and patterns that follow a part read its places), and
  the mates are solved. A mate that loses its face or edge is named and kept as
  [needing fixing](#replace) until a configuration that has it is shown. Mates that cannot
  all hold refuse the change and name themselves. A component or mate added while another
  configuration was active keeps its state; a value is matched by id, and its expression
  keeps reading the values it read when saved, under their names now. A row saved before
  configurations kept part configurations leaves what each component shows as it is. A
  part or sub-assembly configuration that its file no longer has gives way to the one the
  file was saved in, and the change says so.
- **Suppress** leaves the chosen components, or parts inside a sub-assembly, out of the active
  configuration, and **Unsuppress** takes them back. They are on a part's right-click menu, in
  the command palette and in the Configurations panel, which lists what the active one leaves
  out. Tools use `assembly_set_suppressed` or `assembly_parts`, and scripts
  `soliddraft asm suppress`.
- A mate on a suppressed part holds nothing until the part is back, and the tree and the
  message say which. Unsuppressing works
  out the same things again, and is refused when the mates cannot all hold.
- A sub-assembly placed in a configuration that is not its saved one shows what activating
  that configuration in its own file would: the row's choices, with mates, followed patterns
  and part configurations worked out from the parts at the revisions the sub-assembly pins
  (`crates/soliddraft-assembly/src/worked_out.rs`). What depends on a part that cannot be read
  stays as it was, and the rest is worked out all the same. Choosing a configuration whose
  mates cannot all hold is refused by name; an assembly that already shows it has the parts
  where they last were.
- An assembly whose mates tie parts inside such a sub-assembly follows it. When those parts are
  elsewhere than its mates were solved on, the mates are solved again: when it is opened, which
  leaves it to be saved, at any depth, at Update and after Undo. Mates that cannot follow are
  named and nothing moves.
- Where any of this leaves a doubt (`AssemblyDocument::doubts`), the tree, the notice over the
  assembly and its drawing, `soliddraft asm info` and `asm tree`, and the notes of an export say
  so. An interference check compares the parts that are where they belong, and lists a
  sub-assembly whose parts are all where they last were as left out. Such an answer is kept for
  the session, never in a file, and Update works it out again.
- Every other edit changes the active configuration. Deleting a component takes it out of
  every configuration, and Undo brings it back.
- Names are unique. The active configuration cannot be deleted; with one row left the
  assembly goes back to having none. An assembly with more than 1,024 components, or one
  with 64 configurations, refuses another.
- The geometry hash leaves out the other configurations, the exploded view and their id
  counter, so the active configuration decides the assembly's shape, and adding a
  configuration or an explode step leaves it as it was.
- The list was reserved before configurations were defined. A file whose rows this version
  cannot read keeps every row as read and shows no configurations; adding one is refused,
  so saving writes the rows back unchanged.

Each component can also show one of its own document's configurations
(`AssemblyDocument::set_configuration`, the `assembly_component_configuration` tool):

- A part placed in a configuration is rebuilt in it. Its display mesh, its exact body for
  mates, measure and drawings, and the proofs mates read are all of that configuration.
  Display copies keep each configuration's mesh under its own name in the copy folder
  (`display@<id>.bin`), so the assembly opens without the part files.
- A sub-assembly placed in a configuration shows that configuration as its parts make it
  ([Configurations](#configurations)). Its copy in the file stays the sub-assembly's own
  truth, and what was worked out is kept beside it, as `worked-1@<id>.json` with its
  `placements.bin` and `numbers.json`; `worked-1.json` is one that follows such a
  sub-assembly and is itself placed as it was saved. The copy's folder names the sub-assembly's
  revision, which pins every part's, so it is never out of date, and the assembly opens without
  reading a part. It also says that this assembly's own mates were solved on it. It is not
  written when a part could not be read or those mates cannot hold.
- The component keeps its placement, its mates are matched to the faces of that
  configuration and solved again, and a mate whose face is not there is named. A name the
  document does not have is refused with the names it has, and nothing changes. One undo
  step, in the active assembly configuration only.
- The tree shows each component with its configuration, as `Block<2> (Tall)`; the
  property panel and the component's menu change it, as do
  `assembly_component_configuration`, the assistant's `assembly_parts` and
  `soliddraft asm config <file> component <id> <name>`.
- Replace keeps each component's configuration by name when the new file has it, in every
  assembly configuration, and says when it does not; that component then shows the one the
  new file was saved in. When the old file cannot be read, a configuration is kept only if
  the new file is the same document and still has it.
- The bill of materials lists a part once per configuration placed, as `name (configuration)`.

## Exploded views

An exploded view is a list of steps in the active configuration, each moving some
occurrences, with everything under them, a distance along a direction in the root's frame,
after the steps before it:

```json
"explode": [ { "id": 11, "occurrences": ["4"], "direction": [0.0, 0.0, 1.0], "distance": 50.0 } ]
```

It is for display and drawings. Showing it moves rows of the occurrence table and never a
placement: the truth, its revision and the undo history do not change. Any edit, a drag
and an interference check show the assembled positions first. Adding, changing and
deleting steps are undo steps. Auto explode replaces the steps with one per shown
component, each moving it straight away from the middle of the assembly; the component
nearest the middle stays. A configuration made from another starts with copies of its
steps; a step's id names it within its configuration.

`AssemblyDocument::exploded_worlds` answers where each occurrence shows exploded without
showing it, for drawings.

## Timeline

The timeline says what the assembly does over time (`crates/soliddraft-assembly/src/timeline.rs`).
Times are in seconds from its start, up to an hour. It has three tracks:

```json
"timeline": {
  "motion": {
    "mates": [7],
    "keys": [ { "mate": 7, "time": 0.0, "value": 180.0 }, { "mate": 7, "time": 4.0, "value": 540.0 } ]
  },
  "explode": [ { "step": 11, "start": 4.0, "length": 1.0 } ],
  "camera": [ { "time": 0.0, "target": [0.0, 0.0, 0.0], "distance": 600.0, "yaw": -60.0, "pitch": 30.0 } ]
}
```

- **Motion** drives mates. It holds the [Mate Controller](mates.md#mate-controller)'s driven
  mates and named positions, and keys: what a mate's value is at a time, in millimetres,
  degrees or percent. The value goes evenly from one key to the next, and holds before the
  first and after the last. Degrees count on past 180, so 180 to 540 is one turn and 0 to
  720 is two.
- **Explode** gives a step of the [exploded view](#exploded-views), by its id, a start and a
  length. The step happens at an even speed between them, and a step without an entry does
  not happen. How far and which way it moves things stays with the step, so an edit of the
  step changes what plays.
- **Camera** says where the viewer is: what it looks at, how far away it is, its degrees
  about +Z from +X toward +Y, which count on past 180, and its degrees above the XY plane.
  Each goes evenly from one key to the next and holds outside them, so one key is a still
  view.

The timeline is the assembly's, the same in every configuration, while explode steps belong
to a configuration. An entry therefore names a step by its id and nothing more. Ids come from
one counter for all configurations, and a configuration made from another starts with its
steps under the same ids, so one entry times the step in both and each moves things by its own
distance. In a configuration without the step the entry moves nothing, and it stays for those
that have it. It goes with the step when no configuration has it any more. The timeline's
length is the same in all of them.

`AssemblyDocument::place_at(time)` answers where every part and the viewer are at a time. It
is the one answer to that question: `show_at` shows it in the window, and exports and pictures
read the same. A part is where its mates have it, moved on by its explode steps in the
assembly's frame, with those of the sub-assemblies that hold it.

For the motion it solves the mates thirty times a second from the start, each time from the
frame before, and proves each frame as an accepted edit is proved. A frame holds the way its
parts were going as well as where they are ([closed loops](mates.md#closed-loops)). So a closed
loop stays the way round it is and goes smoothly on through a dead centre, every gear and screw
turns as often as it has to, and the answer depends on the time alone, not on what was asked
before. A motion that starts on a dead centre has no way it was going, and takes one of the
ways out, always the same one. The frames solved are kept until the keys or something else
that moves the parts change: the view, the explode steps, colours, names and what is hidden
leave them (`moves_alike` in `timeline/beside.rs`). The truth, its revision and undo do not change: `show_pose` moves only what is shown,
and an edit shows the assembled positions again. Where the mates let the motion go no
further, any later time is refused with the time it stops.

A long motion takes time, so ask for it on a thread of its own inside
`soliddraft_kernel_api::Interrupt::run`. Stopping the interrupt ends the call at the next
solve; the frames found so far are kept, and the next call goes on from them. In a
release build on a desktop PC a crank press of five parts with a geared wheel takes 2.7 ms a
frame, so a minute of motion takes 5 seconds. A pair of 1:40 gears whose fast one turns 40
times a second takes 11 ms a frame, since its steps are as short as the fast gear needs.

`begin_motion` solves it beside the window instead, on a thread or on the browser's worker, and
`poll_motion` takes the frames as they are found. `cancel_motion` keeps those there are. On the
201-part assembly of `ci/scenarios/assembly-200.json`, in a release build on a desktop PC, four
seconds of motion take 2.2 s to solve so. The window's own work for a frame, without drawing it,
is then 1.3 ms and at most 8 ms, and while it plays 1 ms and at most 2.1 ms
(`tests/assembly_speed.rs`).

The Motion panel (`crates/soliddraft-app/src/timeline/`) shows the timeline along the bottom of
the window: a ruler, a row for each driven mate, one for the explode steps, one for the view,
and the clashes beside them. Once the timeline has something on it, the panel's **Export a motion
clip** button opens the [picture and video export](renders.md) with the motion clip chosen. Each
change made in it is one undo step. Playing goes from one
solved frame to the next, and parts that clash are coloured while the motion plays on. A clash
is lit when it was at any time since the last picture, so none is missed in a slow window. A
click on one in the list goes to where it begins, and a playing motion plays on from there.
From one key of the view to the next the view turns the short way round, whichever edit made
them neighbours. Only a script or a client can make it turn further.

Frames do not ask how many freedoms the mates leave, since a mechanism passes places, such
as a dead centre, where that has no answer.

`AssemblyDocument::motion_clashes` lists every clash of the motion: which two parts go into
each other, the faces that meet first, and the first and last time. The motion plays on
through a clash. One that begins and ends between two frames is found as well, by the search
guarded drags use ([how](interference.md#parts-that-move)). It follows what the mates move, not
the steps of the exploded view. Hidden parts take part, suppressed ones do
not, and a part that cannot be checked is named in `skipped`. Parts that only touch, as mated
parts do, do not clash. An overlap 0.05 mm thick is always listed. A thinner one, such as a press fit,
may not be; the [interference check](interference.md#into-each-other) lists those with their depth. Each
time says how far off it may
be in `within`, which is mostly well under a millisecond, and more for parts that come into
each other slowly or were touching before. Where the mates stop the motion, the clashes up to there are listed with
the reason in `stops`. `begin_clashes` and `poll_clashes` do the same on a thread of its own.

`assembly_timeline` takes an `action`:

- `show` lists the three tracks and says which explode steps the active configuration has.
- `set` changes any of the tracks, together as one undo step. `mate` with `keys` (each a `time`
  and a `value`) replaces that mate's keys; an empty list takes them away and leaves the Mate
  Controller as it is. `explode` lists steps, each a `step` with a `start` and a `length`, or
  with neither to take it off; steps it does not list keep their times. `camera` replaces the
  camera's keys.
- `at` with up to 600 `times` answers every part's placement and the camera, with the point it
  stands at in `eye`.
- `view` with a `time` shows it in the window, from the timeline's camera when it has one.
- `clashes` lists the motion's clashes.
- `end_view` shows the assembled positions again and leaves the camera where it is.

The assistant reaches it through `assembly_parts`, whose action `timeline` takes the same
fields in `timeline`.

## Export for Blender

File > Export for Blender and `assembly_export_glb {path}` write one `.glb` file
(`crates/soliddraft-scene/src/animation.rs`). The browser downloads it. The assistant
reaches it through `assembly_parts`, action `export_glb` with `path`. It holds:

- **Parts.** One node per shown part and per sub-assembly, named as the tree names them.
  Parts in sub-assemblies that are named alike each take their sub-assembly's name in front
  (`Far/Pin`, `Near/Pin`). A name past the 63 bytes Blender keeps gives up the path in front
  of it first and never the instance number. Hidden and suppressed parts are left out, and the
  reply names how many hidden ones.
- **Meshes and colours.** The display meshes in metres, with the colour the assembly gives an
  occurrence, else each face's own. The points and triangles of a definition are written
  once, however often it is placed or in how many colours.
- **Motion.** One animation of what the timeline does, from `place_at`: 30 keys a second, a
  key wherever a track turns a corner, and more wherever a straight line between two keys
  would miss by more than 0.05 mm, as with a part that turns nearly half round in a
  thirtieth of a second. A corner or the end that falls just after a thirtieth takes that
  key's place. A key the others reproduce within 0.0005 mm is left out, and a part that never
  moves further than that has none.
- **Camera.** A camera where the timeline's camera track has the viewer, with the window's
  field of view and its projection, the width of a view without perspective for a 16:9
  picture. When such a view's zoom changes, the camera is a 2° lens standing far off, which
  shows the same height at what it looks at: Blender 5.2 reads an animated orthographic size
  at half.
- **What is left out.** The reply names the parts that are see-through in their own files,
  which are written solid as the window draws them, and those whose textures are not written.

Z up becomes glTF's Y up at the one root node, so Blender shows the assembly's own
coordinates, in metres.

Blender plays the motion as soon as the file is imported. It does not take the camera or the
length from the file: select the imported camera and choose View > Cameras > Set Active
Object as Camera, and set the end frame to the length times the scene's frames a second. The
reply to an export starts by saying so and gives the numbers.

A time at which the mates let the motion go no further refuses the export, with that time.

CI writes five assemblies and opens them in the Khronos glTF validator and in Blender
without a window (`ci/check-blender.py`, both pinned in `ci/downloads.json`).

## Pack and Go

Pack and Go copies an assembly and every document it references, at any depth, into a new
or empty folder, or into one zip, so the folder or the unpacked zip opens anywhere on its
own (`soliddraft_assembly::pack_and_go` and `pack_zip`). Both make the pack in memory
first (`gather`), then write it.

- Parts and mesh references are copied byte for byte. Each assembly is written again with
  its references pointing at the copies.
- A sub-assembly whose file changes that way gets a new revision: the assemblies above it
  pin the new one, and their display copies of it are replaced. A pin that was already
  behind its file stays as it was, so the copy shows what the original showed.
- Ids are kept: a packed file is the same document in a new place.
- A prefix or a suffix goes on every copied file's name. Without `flatten` the files keep
  the folders they were in below the assembly's; with it they all land in the destination.
- Drawings in the assembly's folder whose model is packed come along when asked, pointed at
  their models' copies; their views stay current when only paths moved.
- Nothing is written unless every reference resolves, and nothing in the destination is
  replaced; two files that would land on one name are refused. A zip that exists, or a
  name that does not end in `.zip`, is refused.
- A zip holds each file at its place in the pack, stored as it is (the documents are
  compressed already), with a fixed date, so a pack gives the same bytes each time.
- The browser has no folders. It packs the files the page holds (`HeldFiles`): the
  assembly as it was opened or last saved, and the part and assembly files handed over
  with it, each reference found by its target's id. The pack downloads as one zip with
  every file at its top. The page does not hold drawings, so none come along.

## Bill of materials

The window's panel, the drawing's table and the CSV export list the same rows
(`crates/soliddraft-assembly/src/bom.rs`): item, part number, name, file and quantity.

| View | Rows |
|---|---|
| Parts only | every part at any depth, once, with how many there are |
| Top level | what the assembly places itself: parts and sub-assemblies |
| All levels | the top level, each sub-assembly followed by its contents, numbered `2.1`, `2.2` |

- In All levels a quantity counts what one of the row above holds: a bracket that holds two
  screws, placed three times, is 3 with 2 under it. Parts only counts the 6.
- Hidden parts count; suppressed ones do not.
- A part placed in another of its configurations has a row of its own, named for that
  configuration; a placement that names the configuration its file was saved in shares the
  row of one that names none. A sub-assembly occurrence whose contents differ from another's
  (one screw suppressed in it, say) has a row of its own.
- The part number is the part's text property `Part number`, typed in the part's property
  panel or in Parameters, and so it can differ between configurations. A part without one,
  a sub-assembly and a mesh reference show their file name. It is read from the revision
  the assembly pins: Update brings in a number saved since.
- Item numbers follow the tree, from 1. Deleting a component, or suppressing anything,
  first records the numbers in `assembly.json` as `item_numbers` when rows would otherwise
  renumber. The others keep theirs, the gap stays, and the same part placed again takes its
  old number. A new row, such as a sub-assembly copy with a part newly suppressed in it,
  takes the next number. Undo takes the record back with the edit. A sub-assembly's
  contents are numbered as its own file numbers them.
- A sub-assembly that cannot be read is named under the rows: its parts are in none.

## Mass properties

Mass props on the assembly's Inspect tab (`crates/soliddraft-assembly/src/mass.rs`)
measures each part once on its exact body, weighs each solid body at its material's
density, and moves the result to every place the assembly puts the part, through
sub-assemblies and patterns. It reports mass, volume, centre of mass and inertia. Surface
bodies enclose no volume and add nothing.

- The frame is the open assembly's: its origin and axes. Inertia is about the centre of
  mass.
- Hidden parts count; suppressed parts do not.
- Overlapping parts are counted as they are, and the report says so.
- A part that cannot be measured (a mesh reference, a part with no solid body or with
  features that did not build, a missing revision) is left out of every number and named,
  and so is a sub-assembly that cannot be read.
- A part with no material, or a material with no density, has an unknown mass. The
  assembly's mass, centre of mass and inertia are then unknown, and the volume still
  counts.
- An approximate part's numbers are estimates. It is named, and the totals that hold it
  say how far off they may be. One that cannot be measured closely enough is left out.

## Drawings of assemblies

A drawing's model can be an assembly (`crates/soliddraft-drawing/src/assembly.rs`). Each
shown part is rebuilt on the kernel at the revision the assembly pins. A view of the
assembly is one Catallax view of all the placed solids (`assembly_view`), so parts hide
each other by the same rules a part hides itself, and each part's own view is worked out
once however often it is placed (`crates/soliddraft-drawing/src/placed.rs`). The views of a
new drawing or a rebuild are worked out side by side, one thread each. Hidden lines
are dashed or left out by the view's setting. Each placed part is allowed the work its own
part view gets; a part the view still runs short for is drawn by its own view, as is one
behind a section that does not cut it. That view looks along the direction the part's turn
gives, which is exact for every turn that takes an axis onto an axis, so a turned part costs
no more than one that is not. Where the kernel leaves a line undecided, what hides it is
measured on meshes and the line is labelled approximate, so no part is drawn see-through. A
part whose own view left lines undecided is named in the status line, and `asm drawing`
prints it (`incomplete` with `--json`).

A part of several bodies is drawn body by body at the part's one path and place, so its bodies hide
each other, and it has one row in the bill of materials and one balloon. A surface beside its
solids is left out, as in the clash checks.

A body built within a tolerance has no exact solid: it is drawn by its own view, and
where it hides or is hidden by another part that is measured on meshes; the view then
carries the code `assembly.part-visibility`. The same measurement stands in if the kernel
cannot view the parts together. A part the kernel refuses refuses the view by name, as in
a part drawing, and so does a part with no body to draw, such as a mesh reference. Each
curve keeps the occurrence it belongs to. A view can show the exploded view. PDF, SVG and
DXF exports work as for a part drawing.

From the window, Make drawing and Rebuild rebuild the parts and work the views out off the
interface thread, with a Cancel button; in the browser the window waits. The command line
and the MCP tools wait for the same views.

Projected, section and detail views come off an assembly drawing's views as off a part
drawing's (`drawing_projected`, `drawing_section` and `drawing_detail` over MCP). A section
cuts every part with its own kernel, so its hatch regions are the kernel's, and a cutting
line that meets no part is refused. Where one part of a section hides another, that is
still measured on meshes.

The drawing's table lists the [bill of materials](#bill-of-materials) in the view the
drawing was made with (parts only unless another was chosen), and Rebuild keeps that view.
A balloon carries its row's item number and a leader to a visible edge of one occurrence
counted in that row, and sits outside the view clear of the others.
The BOM sits in the sheet's top-right corner and the views beside it at the largest of the
template's scales that fits. A BOM taller than the sheet, or views that fit at none of its
scales, refuse the drawing; Rebuild refuses a BOM that would grow off the sheet. A drawing
saved before the PART NUMBER column shows its table as saved; Rebuild adds the column and
widens the table to the left, so its right edge stays.

Rebuild brings the drawing to the open assembly as it is, saved or not, as one undo step: every base view's line
work at its scale, the BOM's rows, each balloon moved onto its occurrence and renumbered
from its row, a balloon for every new row, and the new pin. A balloon whose occurrence is
gone, or shows no edge in the view, is marked as needing attention and shows `?`: its old
number may be another row's now, so it numbers no row, and a row it numbered gets a new
balloon. A balloon stays on its point while that is still on a visible edge at least half
as long as the longest of its occurrence, and otherwise moves to the middle of the
longest. Rebuild recomputes the projected, section and detail views too, and moves each
cutting line and detail circle with the model point it went through. A view excluded from
updates keeps its line work, its balloons and its notes.

Dimensions, and other notes on edges and faces, move with their parts on Rebuild and are
read again; a dimension whose value changed is marked as changed. An edge or face is found
by its part's own name for it, as on a part drawing, so a note stays on it while the part
changes size. A point along an edge, beside one or on a face
[keeps its place there](documents.md#notes-on-edges-and-faces). One whose edge or face is
gone, or whose part is no longer in the assembly, is kept and marked. So is one on an edge or
face with no such name that is not where and as it was.
Each view records where it shows each part (`placed`). A drawing saved before views did
keeps only the notes whose edges have not moved, and marks the others to be placed again.

## Robotics export

`soliddraft_scene::export` builds one description of the assembly as a robot and writes it
as URDF, as MuJoCo's MJCF, as SDFormat 1.11, or as OpenUSD text for the SimReady
Robot-Body 2.0.0 profile. All four write from the same description, so they agree.
It is reached by **Robot export** on the Assembly tab, `soliddraft asm export` and
`soliddraft asm robot`, and the `assembly_robot`, `assembly_set_collision` and
`assembly_export_*` tools.

**Links.** Parts the mates let nothing move apart are one link, whether they are held by a
Lock, by enough face mates or by a rigid sub-assembly. Every part occurrence that is not
suppressed is in a link. `base_link` sits at the assembly's origin; the parts held to it
hang from it, as does each group no mate holds.

**Names.** A link takes its first part's name and a joint its child link's. Both are made
safe and unique in one way for all four formats, and `world`, `joints`, `base_link` and
`Looks` are kept for the files themselves. The report lists every name that changed.

**Joints** are what the mates between two links leave free, read from the solver's own
constraint rows at the saved pose (`AssemblyDocument::kinematics`), so any combination of
mates gives the joint it amounts to:

| Freedom left | URDF | MJCF | SDF | OpenUSD |
|---|---|---|---|---|
| none | fixed | welded body | fixed | fixed |
| one turn | revolute, or continuous without stops | hinge | revolute or continuous | revolute |
| one slide | prismatic | slide | prismatic | prismatic |
| turn and slide on one line | revolute or continuous, slide left out | slide and hinge | revolute or continuous, slide left out | generic joint |
| screw | revolute or continuous, advance left out | hinge and coupled slide | screw | revolute, advance left out |
| two slides and a turn | planar | two slides and a hinge | held fixed | generic joint |
| two turns | held fixed | two hinges | universal | generic joint |
| three turns about a point | held fixed | ball | ball | spherical |
| anything else | held fixed | held fixed | held fixed | held fixed |

A Screw mate on a Concentric joint makes its turn and slide one screw joint. Hinge stops,
Limit Angle and Limit Distance become limits, measured from the saved pose; a stop on a
screw's advance limits its turn. A stop that no joint can carry, such as a Width with
play, a tilted face's Limit Angle or a limit between parts that share no joint, is named in
a check, as is a stop a format cannot write. A Gear between two joints that turn, and a
Linear Coupler between slides, make one joint follow another (URDF and SDF `mimic`, an
MJCF equality, `newton:mimicJoint` in OpenUSD). Couplings that share a joint all follow one
leader. A Linear Coupler may measure from a part further up the slides, as on a telescoping
stage. OpenUSD cannot couple the turn alone of a joint that also slides and says so. Other
mechanisms are named as left out. A joint with no stored effort or speed limit gets a
placeholder (100 N or N·m, 1 m/s or rad/s) and the report says so.

**Closed loops.** The joints form a tree from `base_link`; the tree takes slides first and
turns after them, so a loop is cut at a turn. Planar motion and motion no joint names come
last, so a redundant mate does not take the place of a joint. The joint left over is a
joint in SDF, two `connect` constraints in MJCF, and a joint outside the articulation in
OpenUSD. URDF is a tree: it leaves the joint out and names it. A format that cannot close
a loop with that motion leaves it out and names it too.

**Mass.** Each link's mass, centre of mass and inertia come from the assembly's mass
report ([Mass properties](#mass-properties)), moved into the link's frame. A link with a
part of unknown mass or inertia has none in the file, and a check names the part. A link
holding an approximate part has estimated numbers, and the export says so.

**Collision shapes** are separate from the meshes shown. Each part gets a box, cylinder or
sphere where it fills one, else one convex shape where that is close, else a convex set.
The window, `asm collision` and `assembly_set_collision` choose another shape, or none; the
choice is saved in the assembly (which is then written as `soliddraft-assembly/6`), and a
sub-assembly's own choices come with it. Deleting a component drops its choices, a
sub-assembly takes none of its own, and Form Subassembly refuses a part that has one. The
report states the largest distance a part reaches outside its collision shapes.

**Checks** run before anything is written and are listed with the result: parts of
different links that overlap at the start, or whose overlap cannot be decided, mass or inertia that no body can have, sizes and
densities that look like a unit slip, collision shapes of unjointed links that start inside
each other, a part with no material, and mates that no joint can carry.

A link shows the materials its mesh reference keeps, textures included, unless it has been
given another colour since the import. OpenUSD carries colours and materials as
UsdPreviewSurface materials, with the images in a `<name>_textures` folder. URDF carries
them as `<material>` colours, or writes a mesh with textures or several materials as an OBJ
with its MTL file and images; SDF and MJCF carry flat colours. URDF has no ambient
occlusion maps, and its MTL files cannot mirror a texture past its edge, so a mirrored wrap
repeats; the report says both. Meshes are binary STL in millimetres in a `<name>_meshes`
folder beside the file. URDF, MJCF, SDF and OpenUSD lengths are metres, Z up.

### Simulator values

A joint keeps effort, speed, damping and friction, in N or N·m, m/s or rad/s, and N·s/m or
N·m·s/rad. A link keeps the friction of its surface. Type them in the Robot export window,
set them with `soliddraft asm value`, or read them from a file. The formats carry them so:

| Value | URDF | MJCF | SDF | OpenUSD |
|---|---|---|---|---|
| effort | `limit effort` | `actuatorfrcrange` | `limit/effort` | drive `maxForce` |
| speed | `limit velocity` | custom number `soliddraft_velocity_<joint>` | `limit/velocity` | `physxJointAxis:<axis>:maxJointVelocity` |
| damping | `dynamics damping` | `damping` | `dynamics/damping` | drive `damping` |
| friction | `dynamics friction` | `frictionloss` | `dynamics/friction` | `physxJointAxis:<axis>:staticFrictionEffort` and `dynamicFrictionEffort` |
| surface friction | Gazebo `mu1` and `mu2` | geom `friction` | `surface/friction/ode` | a physics material |

A joint's values are of its turn, or of its slide when it only slides; a universal joint has
them on both turns and a ball joint on all three. A format takes them where its own joint has
that motion and its simulators use the value there. The export names each stored value it
leaves out: those of planar, universal and ball joints in URDF and OpenUSD, of planar and
ball joints in SDF, the effort of a ball joint in MJCF, those of a joint that closes a loop in
URDF and MJCF, and the speed and friction of one in OpenUSD, which PhysX uses only inside an
articulation. An effort of zero is written to MJCF as 1e-9, because MuJoCo reads an empty
range as no limit.

**Ids.** Every link and joint has an id that the files and the live link use. A link's id
names one of its parts (`link:4`) and a joint's the two links it ties (`joint:2~4`), so
neither changes when a part is renamed or the mates that make the joint are redone. Deleting
the parts drops their values. A sub-assembly's values come with it, unless the assembly
stores its own for the same link or joint, and Form Subassembly refuses a part that has one.
Values of a joint the mates no longer make are kept, and a check says so.

**Reading a file back.** `Read values…` or `soliddraft asm read-values` takes an edited URDF,
MJCF, SDF or OpenUSD file. It compares the file with what SolidDraft would write for the same assembly now,
and stores what differs, for the links and joints the file holds. A file with one joint of
ten changes that joint, reading an unedited export changes nothing, and a file that names no
link or joint of the robot is refused. A value taken out of a link or joint the file holds is
removed, and the report names it. A value that cannot be read, such as a damping of
`banana-0.16`, is not removed: what is stored stays, and the report names what the file has. A
value the format has no place for stays as stored, such as the torsional and rolling friction
when a URDF is read.

Whatever else a URDF, MJCF or SDF file adds is kept and written back into later exports of that format:
attributes, elements such as `safety_controller`, and whole sections such as `transmission`,
`gazebo`, `actuator` or `sensor`. The links and joints they name are stored by their parts,
like the values, so they follow a renamed part, a changed pattern and a sub-assembly. When one
of them is gone, the smallest element that names it is left out with whatever cannot stand
without it, and the report names it. What was added to the whole of a sub-assembly's file
stays with that sub-assembly's own files.

What the model decides (names, frames, axes, limits, mass and shapes) is not read, whether the
file changes it, adds it or gives it through an MJCF default class; the report names it. A
stored value an MJCF default class gives goes to each joint or shape it applies to. Elements
match by the id the export wrote, else by name, so a file another tool has laid out again
still reads; the ids of a file written from another assembly are not used.

OpenUSD takes any prim and attribute, so from an OpenUSD file only the values are read: a
joint's drive and PhysX limits and a link's physics material. What else the file changes or
adds is named and not kept. Saved on disk, the file may be a sublayer that lays its changes
over the export.

**Live link.** The `Live link` box in the Robot export window, off until ticked, listens on
`127.0.0.1`, port 47800 or a free one. It is in the desktop app only. A simulator sends one
JSON object a line and gets one back:

```json
{"op":"robot"}
{"op":"move","joints":{"joint:2~4":0.5}}
```

`robot` lists the links and joints with their ids, values, limits, positions and poses.
`move` sets joint positions, in radians or metres from where the assembly has them (a list
for a joint with more than one freedom), shows the pose and answers with every link's frame.
The assembly does not change: an edit or a disconnect shows it as assembled. A line that is
not such an object ends the connection.

`ci/simulate-robot.py` is a worked simulator: it runs an exported MJCF arm and gripper in
MuJoCo under position servos and, with `--link`, drives the live link while it runs.

MJCF holds its couplings and loop closures stiffly (`solref="0.004 1"`), so that a light
finger does not lag the one it mirrors. A file that sets its own default for equality
constraints keeps it.

An assembly with stored values is written as `soliddraft-assembly/10`.

**Read by other programs.** The **Robot export readers** workflow exports the robot test
cases and reads every file with programs that are not SolidDraft: MuJoCo, urdfdom's
`check_urdf`, libsdformat, NVIDIA's `usd-validate` and SimReady
(`ci/check-robot-files.py`). It then runs the arm and gripper under control in MuJoCo with the
live link on.

## Occurrence paths

An occurrence is one placed instance of a part or sub-assembly, anywhere in the tree. Its
path is the steps from the root, written with `/` between them. A step is a component
id, or for a pattern member `<seed>:<pattern>.<member>`. So `4/12:9.3` is member 3 of
pattern 9 generated from component 12, inside the sub-assembly placed as component 4 of
the root. Paths never use names, so renaming a component breaks no drawing anchor or
mate. A selection is the root document, an occurrence path, and the persistent name of a
face of the part.

## placements.bin

An assembly with more than 1,024 components writes every unnamed component to
`placements.bin` and keeps named ones in `assembly.json`. Which component goes where
depends only on the component, so the bytes are deterministic; in memory they are one
list in id order. Little-endian:

| Bytes | Field |
|---|---|
| 4 | magic `DWPL` |
| 4 | version, `u32` 1 |
| 4 | record count, `u32` |
| 4 | record size, `u32` 72 |
| 72 each | component id `u32`, source id `u32`, flags `u32` (bit 0 hidden, bit 1 suppressed, bit 2 a rigid sub-assembly), zero `u32`, translation `3 x f64`, rotation `4 x f64` |

## Hashes

The semantic hash (the assembly's revision, what a parent assembly or a drawing pins) is
BLAKE3 over the canonical `assembly.json` without its format tag, and, when there is a
`placements.bin`, over a hash of its bytes, by the rule in
[documents.md](documents.md#hashes). The geometry hash leaves out the assembly's,
components' and patterns' names, hidden flags (in both entries), `appearances` and
`snapshots`, display states, mates, values and the sources' paths and locators. Hiding,
colouring or renaming a component changes the revision and not the geometry. Mates decide
placements, and the placements are hashed, so the same placements are the same geometry
however they were reached.

## Display copies

`cache/refs/<document id>/<revision>/` holds what the assembly needs to show a document
at the revision it pins. The revision is written with `-` for `:`, such as
`blake3-3f2a...`.

- A part's copy is `display.bin`, its display mesh (below), and `coarse.bin`, its coarse
  level, once the viewport has loaded one (see "Rendering and picking").
- A sub-assembly's copy is its own truth entries, `assembly.json` and `placements.bin`
  as its file holds them. The copies of its parts sit beside it in the same cache, so the
  root file alone holds everything the tree shows.

Copies are keyed by document and revision, so sources that pin the same revision share
one. The cache is optional: deleting it never changes the design, only how much has to be
read from the referenced files on open.

### display.bin

A display mesh is in the part's frame, in millimetres, with its triangles grouped by face.
Each face carries the part's persistent name for it (the model's face reference as
canonical JSON, empty when unknown), never a kernel face id. The format lives in
`soliddraft_tessellation::mesh` because part files keep the same meshes as their own
display data ([tessellation.md](tessellation.md)). Little-endian:

| Bytes | Field |
|---|---|
| 4 | magic `DWDM` |
| 4 | version, `u32` 1 |
| 4 + n | what made it (kernel and level), length-prefixed UTF-8 |
| 4 x 4 | vertex, index, face and edge counts, `u32` |
| 12 per vertex | positions, `3 x f32` |
| 12 per vertex | unit normals, `3 x f32` |
| 4 per index | indices, `u32`, three per triangle, counter-clockwise seen from outside |
| per face | first triangle `u32`, triangle count `u32`, name length-prefixed UTF-8 |
| per edge | point count `u32`, points `3 x f32` |

## The definition store

In memory, an open assembly has one definition per document, configuration and revision
it shows, however many times it is placed. Each definition has a loading state:

| State | Meaning |
|---|---|
| unresolved | known by reference only |
| metadata | kind, name and, for a sub-assembly, its structure are read; nothing to draw |
| display | its display mesh at the pinned revision is loaded: enough to draw, select, hide, show and move it |
| exact | its kernel body is built too; measure, mass, drawing projection and editing need this |
| stale | drawn from another revision's display data, because the pinned copy was missing; a Rebuild fixes it |
| failed | nothing could be loaded; the definition says why |

The display mesh never answers an engineering question. Separately, each definition
records how its pinned revision compares with the document now: unchecked (opening never
waits for this), current, newer available, or missing.

## Colours

An assembly can colour any occurrence: one of its components or anything below one.
In that assembly, every face of every part under the occurrence shows the colour,
replacing the parts' own colours; opened on its own, a part shows its own.
The nearest occurrence with a colour wins, so a part coloured inside a coloured
sub-assembly keeps its own. Like overrides, a colour set in an outer assembly wins over
one the sub-assembly's file sets on the same occurrence. Taking the outer colour away, or undoing it, shows the
sub-assembly's own again. Deleting a component takes away every colour the assembly set on
it or below it, and Undo brings them back.

```json
"appearances": [
  { "path": "4", "appearance": "anodised-red", "scope": "all" }
],
"snapshots": {
  "appearances": [
    { "id": "anodised-red", "name": "Anodised red", "base_color": "#b3261e", "metallic": 1.0, "roughness": 0.35 }
  ]
}
```

The keys and types are the part's (see [materials.md](materials.md)): the appearance is
`soliddraft_materials::Appearance`, and `snapshots` keeps a copy of every one the assembly
uses, so its look never depends on a library. Every assignment carries a configuration
scope, picked by the same rule as in parts: an assignment for named configurations wins
over one for all of them. Until configurations exist only `all` is written and shown.
Colours are not geometry: the geometry hash leaves out `appearances` and `snapshots`.

## Display quality

An assembly can show its parts at another quality than their own. The
settings live in the file's `settings.json` (`soliddraft_tessellation::Settings`, see
[tessellation.md](tessellation.md)), outside both hashes, so changing them never gives
the assembly a new revision.

- `viewport`: a quality for every part. `auto`, the default, shows each part at the
  quality saved in it.
- `overrides`: components shown at their own quality, with everything under them, by
  occurrence path. The nearest override wins over the assembly's quality.

```json
{
  "format": "soliddraft-settings/1",
  "viewport": { "mode": "slider", "value": 2 },
  "overrides": [ { "path": "4", "quality": { "mode": "slider", "value": 10 } } ]
}
```

A part shown at a quality other than its own is a definition of its own: its
`DefinitionKey` carries the quality (`Quality::key`). Two placements of one part at two
qualities are two definitions with two meshes. The scene, the culling pass and picking
draw them like any other definitions, and all placements at the same quality still
share one mesh. Its copy sits in the part's copy folder as `display-<code>.bin`
(`file::display_entry`), beside the usual `display.bin`. When an assembly opens without
that copy, the loader asks its display source for the part at that quality
(`DisplaySource::part_mesh_at`). `KernelSource` rebuilds it; a source that cannot shows
the part at its own quality instead of failing.

Only the open assembly's settings apply. A sub-assembly's own are read when it is opened
on its own, the way a part's quality applies when the part is open.

`AssemblyDocument::set_quality(paths, Some(q) | None)` and `set_viewport_quality(q)`
change them as one undo step each, re-flattening the table; `settings()` and
`quality_at(path)` read them, and `is_dirty()` counts them.

## The occurrence table

An open assembly is flattened into one table with a row per placed part or
sub-assembly, anywhere in the tree. Row 0 is the root. Each row has its parent row, the
step from the parent, its definition, its placement relative to the parent and in the
root's frame (both `f64`), its bounds in the root's frame, and its flags: hidden or
suppressed (its own and inherited), sub-assembly, removed. The renderer, the picker and
the bounding volume hierarchy read the table's columns; nothing walks the tree per frame.

Row numbers are stable while the assembly is open and are never written to a file.
Paths are what persists.

- Moving an occurrence updates the world placements and bounds of its subtree and the
  bounds of its ancestors, and nothing else.
- Hiding or showing one updates the inherited flag of its subtree.
- Suppressing or showing one updates the inherited flag of its subtree and the bounds of
  its ancestors. A sub-assembly's bounds hold every child its own component does not
  suppress, whatever is suppressed above it, so showing an ancestor again needs nothing
  redone below it.
- Deleting a component flags its rows removed instead of moving other rows.
- Inserting a component, adding a pattern, or unsuppressing a sub-assembly that was
  suppressed when the file opened rereads the structure. Meshes already loaded are kept.

A pattern member starts visible and unsuppressed whatever its seed is; an override hides
or suppresses it. Moving a seed, and undoing or redoing that move, moves its members with it
at once, except a member with a placement override, which stays where the override puts
it.

## Opening

Opening never waits for meshes or for other files.

1. **Structure.** The root's truth, every sub-assembly's structure at its pinned revision
   (from the file's copies, each level read on every core), and the occurrence table.
   The assembly can be drawn, at first with nothing in it, and edited from here. For a
   million occurrences this takes one to two seconds, so the interface opens with
   `AssemblyDocument::open_in_background`, which also builds the `Scene`, and keeps
   drawing meanwhile.
2. **Display.** Each part's display mesh at its pinned revision is decoded on worker
   threads and handed over in batches. A definition's occurrences appear when its mesh
   arrives. `AssemblyDocument::poll(budget)` takes in what has arrived within a time
   budget; call it once a frame.
3. **Freshness.** Every referenced document is resolved, once per document, from the
   file that holds the reference (sub-assemblies first, then their parts on every
   core), and its revision compared with the pin. An open document counts as it is now,
   unsaved edits included. The window does not check again unless the documents open in
   the session changed meanwhile. A `refresh_references` made while the assembly loads
   stands: what the loader still finds of the files is left out.

`poll(budget)` takes in one batch at a time and stops when the budget is spent, so a
frame never pays for more than it asked. Once loading is done the bounding volume
hierarchy is built on another thread.

`OpenOptions::same_thread` runs every phase on the caller's thread instead: each event
`poll` asks for runs the next step, one part's display mesh, the sub-assemblies'
freshness, or a batch of parts' freshness, so a frame's budget still bounds the wait. The
coarse and fine levels load one per poll, `open_in_background` reads the structure on the
first `Opening::try_take`, and the bounding volume hierarchy is built once loading is
done. The browser always loads this way; the document, its meshes and its freshness are
the same as with the loader's threads (`tests/same_thread.rs`).

When the file has no copy of a pinned revision, the loader tries, in order: the copies
of the sub-assembly files it has opened, the referenced file if it is still at that
revision, the revision store, and last the referenced file at its current revision,
which marks the definition stale. For a part, those three read the part file's own
display data first (`FileSource` reads only that and needs no kernel); `KernelSource`
rebuilds the part on a kernel when the file has none for its current shape. Without any
of them the definition fails and the rest of the assembly opens.

A document open in the session whose file cannot be read is read from the revision store
at the revision it is open at. That is how the browser works without a folder: each file
handed to the page is an open document named by its file name, and its bytes are held in
the store, so loading, freshness, Rebuild and exact work find it there
(`AssemblyDocument::open_bytes_in_background` opens an assembly from its bytes, and
`save_with` saves one to bytes).

Exact work (measure, mass, drawing projection) asks for a part's kernel body with
`AssemblyDocument::exact`. That reads the part at the pinned revision; when the document
has moved on and no revision store has the old bytes, it fails with "Rebuild to use the
current version" rather than measuring the wrong revision.

## Editing

Every edit is one undo step. An occurrence that is one of the root's own components is
changed on the component. Anything deeper, or a pattern member, is changed by an
override in the root; the sub-assembly's own file is not touched. This is how a
SolidWorks top-level assembly hides a part of a sub-assembly, or moves a part of a flexible
one. Moving a part of a rigid sub-assembly moves the sub-assembly.

| Edit | Call |
|---|---|
| move to a placement relative to the containing assembly | `move_to(&[(path, placement)])` |
| move by a rigid motion in the root's frame | `move_by(&paths, &delta)` |
| hide, show | `set_hidden(&paths, bool)` |
| colour, or remove the colour | `set_colour(&paths, Option<Appearance>)` |
| suppress, unsuppress | `set_suppressed(&paths, bool)`, `suppressed()`, `waiting_mates()` |
| insert a part or assembly | `insert(doc_ref, placement)` |
| pattern components, or change a pattern | `put_pattern(id, seeds, rule, skipped)` |
| delete a pattern | `delete_pattern(id)` |
| replace a component's file | `replace(component, doc_ref, every_copy)` |
| mirror components | `mirror(&plane, &items, &inner, &mut files)` |
| make parts of meshes | `plan_solids(&wanted)`, then `place_solids(&plan, made, on_disk)` |
| rename a component | `rename(id, name)` |
| fix or float components | `set_fixed(&ids, bool)` |
| delete components | `delete(&ids)` |
| make a sub-assembly flexible or rigid | `set_flexible(&path, bool)` |
| form parts into a sub-assembly file | `form_subassembly(&request)`, see [subassemblies.md](subassemblies.md) |
| undo, redo | `undo()`, `redo()`, `undo_label()`, `redo_label()` |

`take_changes()` returns what the renderer must re-read since it last asked: definitions
whose meshes arrived, rows that moved, rows whose flags changed, or a new structure.

## Convert to solid

Makes parts with real faces of the meshes a scene import placed. It is on the Assembly
ribbon, on the right-click menu of a mesh and of a sub-assembly that holds one, and the
`to_solid` action of `assembly_parts` (`paths`, `every_copy`, `within`). A chosen
sub-assembly stands for every mesh in it. **Every part of the same shape** also takes each
other mesh with the same corners and triangles, whatever its name or colour; the faces are
fitted once and each mesh file becomes a part file of its own.

The code is `crates/soliddraft-assembly/src/solids/` and `crates/soliddraft-app/src/to_solid.rs`.

| Step | What happens |
|---|---|
| Fit | `Kernel::solid_from_mesh` replaces triangles by planes, cylinders, cones, spheres and tori within a distance. An area none of them fits keeps flat facets, a free-form area among them. |
| Subdivision cage | A mesh with a `cage.json` becomes a freeform feature of that cage, whose faces are smooth, where they lie within the distance of the mesh (3% of the cage's mean edge when none is given). The engine's faces differ a little from Catmull and Clark's limit near a point where other than four faces meet. Where they lie farther, the faces are fitted to the mesh as above and the report says why. |
| Part file | The part imports the file that gives, as File > Import does, so its readings are kept with it ([documents.md](documents.md)) and it reopens whatever a later version makes of the file. A solid that is not exact opens within a tolerance like any STEP body. Separate solids in one mesh are bodies of one part. |
| Colours | A mesh of one colour gives its part that colour. In a mesh of several, the kernel says which triangles each face replaced, and the face takes the colour that covers most of their area. Fitted faces and flat ones take theirs the same way. The report counts the faces that had more than one. Images stay with the mesh. |
| Place | Each component keeps its id, name, flags and colour, and places the part where the mesh was. |

**Distance.** Without `within` the distance is read from the mesh: at least 0.05 mm, and as
much more as its own facets stand off the round faces they are meant for. The middle of a facet
of width `w` that turns by `t` to the next one is `w/2 · tan(t/4)` off the circle. Only facets
that turn by 31° or less into others on two sides count, so the two sides of a shallow edge do
not; in a mesh that shades some edges smooth, only those edges do. The report says the largest
distance found.

**Frames.** The part has the mesh's frame, so every record of its place holds as it is, also in
an assembly that is not open. The kernel fits a part that is turned in its file square to its own
faces; the part's import feature turns it back, exactly, by its `pose` (`soliddraft-part/18`). A
solid that opens within a tolerance is read once, in that pose, so its display, mass, measurements,
direct edits and exports have it too.

**Faces.** Every face has a lasting name, so it takes a sketch, a hole, a fillet or a mate like the
face of any imported part.

**Files.** The part files go beside the mesh files, which stay. A mesh inside a sub-assembly is
replaced in that sub-assembly's file, so every placement of it shows the part, and each assembly
above takes its new revision. It is one undo step, and undo puts the files back too. A
sub-assembly file that changed since the assembly was last updated refuses the whole step. A page
has no folder, nor has an assembly that was never saved: the new files stay with the open
assembly, and its next save writes them with it.

A mesh that encloses no volume stays a mesh, and the answer says why: open edges, triangles that
face the wrong way, or a surface that crosses itself. In the window the work runs on a thread of
its own, or on the browser's kernel worker, behind a window with Cancel; nothing changes until
every part is made. A tool call answers when it is done. The assistant's card starts the same
window and reads as applied once the parts are in place; after a cancel or a failure it can be
applied again. The assistant hears how it ended with the user's next message, or as the answer of
its call when it may apply its own proposals. The tests are `crates/soliddraft-app/tests/scene_solids.rs`.

## Replace, mirror and pattern

The code is `crates/soliddraft-assembly/src/part_ops/`. Each operation is one undo step
and acts on the assembly's own components; a pattern's copy stands for its seed. In the
app they are on the Assembly ribbon, a component's right-click menu and the
command line, and `soliddraft asm` has them too. The assistant has one tool for them,
`assembly_parts`, whose `action` is `replace`, `mirror`, `pattern` or `delete_pattern`, and
also converts meshes (`to_solid`) and chooses configurations (`component_configuration`, `add_configuration`,
`activate_configuration`);
MCP clients also have `assembly_replace`, `assembly_mirror`, `assembly_pattern` and
`assembly_delete_pattern`. An assistant's change waits on a card until the user applies
it, unless auto-apply is on. The card lists everything the call sets, replaces or clears, as
it will be and as it was. When the assembly has changed since and the call would no longer do
what the card shows, Apply refuses it.

### Replace

A component takes another part or sub-assembly file, alone or together with every
component placing the same file. It keeps its place and colour and takes the new part's name,
unless a name is stored on it (see [Names](documents.md#names)). Pattern copies follow their
seeds. Each mate on it is matched against the new file by the same persistent
face, edge or vertex name. A mate that finds it stays and is solved again; one that does
not goes to `unresolved_mates`, shows as "needs fixing" in the tree and is named in the
result. Nothing is dropped. Delete it and make it again to fix it, or replace with a file
that has the face. An Update that brings the face back clears the mark. A gear, rack or screw mate whose joint is unresolved is unresolved too.
Replace is refused when the mates that remain cannot all hold. An unresolved mate stops no
later edit or Update.

### Mirror

Components are mirrored across the Right, Front or Top plane, or a flat face. A placement
cannot reflect, so each component, and each part inside a mirrored sub-assembly, is one of
two things. Unless one is chosen, a component is whichever is its mirror image: the same
part when it is symmetric, and an opposite hand when it has a left and a right hand. A part
inside an opposite-hand sub-assembly is an opposite hand unless chosen, and a mesh is always
the same one turned.

- **The same part**, turned: one of its own axes is flipped about the plane it is symmetric
  in, then the whole is reflected. The axis is the one facing the mirror plane when the part
  is symmetric along it, or else another it is symmetric along. A flexible sub-assembly stays
  flexible and keeps its pose. Chosen for a part with a hand, the copy is flipped about the
  middle of its box and is not the mirror image. The panel says so before it is made, and
  the result, the assistant's card and `soliddraft asm mirror --same` say so too.
- **An opposite hand**: a new file, "<name> (mirrored)" beside the source unless named.
  A part's holds the source's features and a final Mirror of each body across its Right
  plane, in every configuration that has the body, and records the source and its revision
  (`opposite_of`, format `soliddraft-part/12`, or `/13` with sheet metal flanges, whose
  flat pattern is mirrored too). A sub-assembly's holds its parts mirrored,
  in the pose they show, and no mates. Colours the assembly or the sub-assembly gives are
  kept. One file serves every copy of a part, or of a sub-assembly in the same pose with
  the same choices; another pose gets a file of its own.

Whether a part is symmetric is read from its shape (`part_ops/hand.rs`), not its features.
Its edges and faces are reflected in the plane square to each of its axes, and all of them
must land on the part again. Lines, circles, planes, cylinders and spheres are compared to
1e-6 mm and other shapes on samples within 0.001 mm. A part known only within a tolerance is
compared within that. A part symmetric only in a slanted plane, or whose shape cannot be read
that closely, gets an opposite hand, which is always the mirror image.

Update makes an opposite hand again when its source has changed, keeping its identity, so
mates on it stay, and the pose and choices it was mirrored with. The source is found as a
component's file is, so a moved or renamed one is followed. One whose source cannot be
found, or that has been edited since it was made, is left alone and named; mirroring the
source again then makes a new file and says so. In the browser the files are those handed
to the page, and one made again is held there and downloaded.
Undo removes the new components; the new files stay on disk.

The panel draws each copy where it will go, over the view, before it is made.

### Patterns that follow a part

A `driven` pattern repeats its seeds after one feature of another component's part: the
points of a hole feature, the copies of a pattern feature (linear or circular), or the
points and circles of a sketch. The seed sits at one place, by default the one nearest its
middle, and each member lies from the seed as its place lies from that one, turned with it
for a circular pattern. The rule keeps those placements in the followed part's frame, so
the copies move with that component, also when a mate moves it.

The places are read again on Update, on Replace and when the component shows another
configuration. Each place keeps its number, so a member is known by its place: the sketch
point, the row and column of a part's own pattern, or the position of a hole. With as many
holes as before, the ones elsewhere are the same holes moved. In another part, put in the followed one's place, the feature is found by its name.
When some or all of as many holes have moved, they are paired with the ones before in the order
the feature has them, which each place records (`order`). The numbers do not say it, since the
seed's place is number 0 wherever it comes. A seed that mates hold goes with its hole by that
order too, so its copies do as well, also when a hole is now where another was.
If the feature is gone, or the place the seed sits at, the copies stay where they were and
the result says so; it also says when a place left out is gone.
A place the part does not have any more stays in the rule, marked `"gone": true`: no
member is placed there, and what the assembly says about that member (suppressed, left
out, coloured, moved) comes back with the place.

Counts, spacings, angles and left-out members are edited on the pattern afterwards.
Copies count in mass properties, the bill of materials and drawings as any occurrence does.

## Cuts and hole series

A cut removes material from several parts of an assembly. It starts at a point on a flat
face of one part and goes square into it. A plain cut is a circle or a rectangle, through
everything or to a depth from that face, and is always made in the assembly: the part files
do not change. A hole series drills one line through parts, each by its role along it:
clearance (ISO 273 fine, medium or coarse) in every part but the last, and tapped (ISO
metric coarse, 6H or another internal class) or clearance in the last. The code is
`crates/soliddraft-assembly/src/cuts/`; the window and tools are
`crates/soliddraft-app/src/assembly_cuts/`.

Every edit of the assembly ends in one step (`AssemblyDocument::record`) that works out what
follows from it: the parts as the cuts leave them, then the mates that read a cut part, in
turn until the mates are solved on the shapes shown. A mate on a series hole therefore holds
its part where the hole ends up, not where it was before the edit. When a mate and a cut go
round in a circle (the mate moves a part to its hole, and the hole goes back to its line) the
edit is refused and nothing changes. A mate on a face a cut made or removed is found again or
marked to fix. Writing holes into parts carries the mates on them to the written faces.

**The truth** is a list in `assembly.json`:

```json
"cuts": [
  { "id": 9, "name": "Hole series 1",
    "start": { "path": "4", "point": [10.0, 5.0, 10.0], "normal": [0.0, 0.0, 1.0], "x_dir": [1.0, 0.0, 0.0], "face": { ... } },
    "kind": { "type": "hole_series", "size": "M6" },
    "parts": ["2", "3", "4"] }
]
```

The start is kept in its part's own frame, on the face it names, and every other part is
found by the line, so the cut follows the parts when they move and follows that face when
its part changes. A start whose face is gone cuts nothing and says so. While the part it
starts on is suppressed, the holes in the other parts stay where they last were: only that
one part is gone. In the panel the start is given by its position on the face, counted from the
part's origin square onto the face as a Hole's is, or by its distances from two straight edges.
Both say where it is, also when the cut is opened again, and move it when typed. The view shows
the point and the two distances. A click on a round edge, or by its centre or the middle of the
face, starts at that centre. The distances are not kept as such: when the part changes size the
start keeps its position. Deleting that part deletes the cut. A cut on a pattern's copy stays with
that copy when the pattern changes. Suppression is per configuration (`cuts_off` in a
configuration's state). A new cut is in the active configuration only unless it is asked for
all. A sub-assembly's cuts apply wherever it is placed, and its opposite hand has them
mirrored.

**Which parts the screw goes through.** A series tries its hole on each part named and drills
only those that lose material to it; those are the parts the screw's order counts, and the
last of them gets the thread. A part beside the line, or with a wider hole there already,
gets nothing, says so and holds no thread. What was found is saved with the parts' display
copies, so opening the file does not try again. A hole starts on the first face square to the
line with material under the screw's head, taken as 1.5 times the thread across (ISO 4762). A
part of several bodies is drilled in each body the hole takes something from. The panel offers
the parts the line meets, hidden ones too but not ticked, and keeps those left out.

**The shape.** A part a cut reaches shows a definition of its own: its file rebuilt with a
Hole, or a sketch and a Cut-Extrude, added in memory. A feature that removes nothing is left
out, and a part that loses nothing is shown as it was. Which it is shows in the part's
boundary: a cut that takes material leaves a wall of its own, trims a face or removes one, so
the faces' surfaces, corners and round edges are compared and no volume is measured. The same
description tells two cut shapes apart in the bill. A part is built once and shared by all its
cuts, and cut parts are built on every core. The view, mass, the bill of materials
(a row for each shape, such as "plate (M6 tapped)"), interference, mates, drawings, STEP
and robot export all read the cut part of that very occurrence, a pattern's copy included.
Its faces are named by feature ids made from the cut's id and how many sub-assemblies lie
between the part and the assembly that holds the cut, so they keep their names when other
features or cuts come and go, and are the same whether that assembly is open or placed in
another. Saved files keep the cut parts' display copies.

**Holes in the part files.** A new series stays in this assembly unless the user asks for it
in the parts. Written into them, each hole is an ordinary Hole, and a part shows it by
showing a configuration of its file that has it. The series records, for each part, that
configuration, the hole's features and the configuration the part showed before.

Everything done to a written series (writing it, editing it, taking a part off it,
suppressing it here, taking it back into the assembly) is one operation: the holes every
part needs in every configuration of the assembly are worked out, and the files and the
assembly are changed together to match, as one undo step with the save of the files.

- A part whose placements all need the same hole gets it in the configuration it shows. When
  some need another hole or none, each set of holes gets a configuration of its own, named
  after the series, and the one shown before is left without.
- A configuration that another assembly shows (in the files' folders or the referenced
  documents folders) is not changed: the part gets a new one, unless the user writes into the
  one it shows or into a copy of the file.
- Holes nothing asks for any more are taken out of the file. A suppressed series keeps its
  features there, suppressed.
- If a file cannot be saved, every file and the assembly stay as they were.
- Undo puts the files back too, except one that was changed since, which stays as it is.
- Deleting the series leaves its holes in the files, as the parts' own.

When the parts move, the series is marked and the holes stay until it is written again. A
pattern's copies show their original's file, so the holes written there are in them too; a
series that would give the copies different holes stays in the assembly. Parts inside
sub-assemblies are written too, at any depth: every sub-assembly file that places a changed
file, or that places one of those, is saved with the assembly as one undo step. The
assembly's own sub-assembly files do not count as other users of a part, but one that an
assembly outside it also holds, directly or through a file above it, does: every part under
it is used elsewhere. Unless the user writes anyway, neither that sub-assembly nor the part
under it is changed: copies of both, such as `s (holes).dwasm`, are written beside them and
the assembly places the copies. A part open in the part tab must be closed there first. The browser has no part files to write,
and says to use the desktop app.

Tools: `assembly_hole_series`, `assembly_cut`, `assembly_suppress_cut`,
`assembly_delete_cut` and `assembly_write_holes`; the assistant reaches them through
`assembly_parts`.

## Screws in holes

**Screws** (Component) puts a standard screw in each picked hole. A click takes a hole by its
wall or its rim, and a second click on it takes it out. A pick brings the holes that go with it:
those as wide that open on the same face, and those its hole feature, pattern or sketch repeats
at. **Take the whole pattern** turns that off. The view draws each screw's outline before it is
placed.

**What is read.** The holes are the feature finder's (`Kernel::recognise`), so one made by a
feature, by a hole series of the assembly or in an imported part is the same thing, on parts
that are not exact too. From the picked hole its axis is followed through every part shown,
both ways, until a part is in the way. The holes on that line say what the screw is:

- **Size and hold.** A thread the part marks is taken first. Then the widths are read: a last
  hole as wide as a coarse thread is cut in (from its minor diameter to the 6H limit of
  ISO 965-1), with clearance before it, holds the screw. Otherwise the largest size whose
  ISO 273 clearance holes have that width goes through, and a nut holds it. A single hole right
  through that is a tap drill and no clearance hole is taken as tapped. A fine thread is
  refused, as the standard screws have the coarse one.
  Where only the width says so and an inch thread is drilled as wide, the panel says that the
  hole is taken as metric. An inch thread the part marks is refused by its name.
- **Head side.** The side the hole was picked from, unless only the other one leads to a thread
  or has room. The head sits on the outermost flat face it bears on all round and has room on:
  outside a chamfer, or on the floor of a counterbore. A washer does not make a face wide enough.
  A part whose hole the head would fall through stands round the joint and is no part of it.
- **Length.** The next ISO 888 length that goes through what the screw passes, with the
  washers, and then one diameter into the thread, or through the nut and two pitches out of it.
  The thread is that of the wall that holds the screw: it starts below a counterbore or a
  countersink. In a blind one the screw is at the most as long as the thread is deep, and the
  panel says when less than one diameter holds.
- **Room.** The whole screw is checked where it will stand: head, washers, shank to its tip and
  nut, as cylinders round its axis (`fasteners/solid.rs`), against the drawn faces of every part
  shown and against the screws of the same placement. In its thread the shank counts as wide as
  the drilled hole. Where the first screw has no room the next kind is tried, then a shorter
  length, then the other side. A smaller size is not taken instead: the lists show which sizes
  fit. Overlaps under 0.02 mm, and under what a drawn round face is off, are not seen.
- **Holes off one line.** The screw is centred on the hole its head sits on, or on the thread
  where that is off it, and goes through the others only where they leave it room. The panel
  says how far off they are.

Holes that look alike, the faces round them included, and get the same screw are one row with
one choice of kind, size, hold and length. The rows follow the assembly as it is shown: hide a
part and the screws are worked out again. A hole a screw of the placement goes through already
gets none of its own. Washers go under the head and under the nut when asked for. Holes that get
no screw say why, such as one that has its screw already.

**What is made.** Each different part is made once by its [standard part](modelling.md#standard-parts)
script, or taken from the assembly when it is there, and saved beside it. The screw is held by a
Concentric mate to the hole's wall and a Coincident one to the face it sits on, or to its
washer. Its washers and its nut are Concentric with the screw and Coincident with what they sit
on. The turn about the axis stays free.
These are ordinary mates, so the screws follow when a part changes; their length does not.
Everything is one undo step.

The code is `soliddraft_assembly::fasteners` and `crates/soliddraft-app/src/screws/`. The tool
is `assembly_screws`; the assistant reaches it through `assembly_parts`.

## Rebuild

`AssemblyDocument::rebuild` implements the app's explicit Update. It resolves every
source of the root that a component places and loads the proposed revisions before
accepting any of them. A source no component places, which a file saved by an older
version can hold, is not looked for: the Update drops it, and its undo step keeps it.
If any source is missing or cannot be shown at its proposed revision, it refuses the
whole Update. It also refuses an open part with a feature that failed, which it would show
without that feature. The report names the blocking files. Pins, displayed definitions,
placements, dirty state and undo history stay unchanged.

A successful Update accepts the new pins and moved paths together in one undo step
labelled `Update`. Saving afterwards writes the accepted revisions' display copies.
Part edits mark components out of date immediately, including unsaved edits in any
open part tab, and Update takes those edits in before they are saved. Returning the part to its pinned revision clears the warning. The assembly
keeps showing its accepted revision until Update succeeds.

A sub-assembly shows its own pins: Rebuild the sub-assembly to move its parts on, then
Rebuild the assembly above it.

## Views that are behind

A view, a list of results and a written file each show documents as they were at one moment.
`crates/soliddraft-app/src/behind.rs` holds the one rule for when that moment is past, and
`behind/banner.rs` draws what it says: a yellow banner with one **Update** button.

- **The chain.** A part feeds the assemblies that place it. An assembly feeds its drawing, its
  interference, hole and motion results, its mass properties, its [Precision](modelling.md#precision) and its parts list. `notice`
  follows the chain, so after a part changes each of these says so, wherever the user looks.
  Update brings up to date everything between the part and the view that was clicked. Results
  are worked out again only when they are asked for.
- **Where.** Over the assembly's view, exploded or not and with its motion at any time; over a
  drawing's sheet, flat patterns included; over a part whose last change is not in the view;
  above results in their panel; and in the robot export, Precision and print check windows.
- **What is remembered** between frames (a refusal, the last update with its undo, the files
  written from an old state) is kept with the document it is about. Another assembly, drawing or
  part in the same view does not show it or act on it.
- **A refusal** replaces the banner's second line, where the button is, until something it was
  judged on changes, the files on the disk included, or it is closed. A part that changed inside a sub-assembly has **Open** in place of
  Update, as the sub-assembly takes it in first and is saved.
- **By itself.** An open assembly takes in an edit of the open part once the part is saved.
  A drawing of an assembly follows the open assembly by the drawing's own Auto update. Both
  happen when the view is on screen and the last update or load took under a second. The
  banner then says what was done, with **Undo update**. An undone update is not made again,
  and what was behind when it was opened waits for the button. **Update after a part changes**
  in the property panel, with nothing selected, turns this off for assemblies.
- **Files** (`behind/files.rs`). A STEP, .glb, robot, parts list or sheet file, a picture or a
  video written while its document is behind is named in that document's banner, whether the user
  or the assistant wrote it. Update brings the document along and writes the file again. The banner
  keeps the hash of what was written: a file that is different by then was changed by someone
  else, so Update leaves it alone, says so and offers **Write over**. A file that was deleted is not
  made again, and one that could not be written stays named with the reason. An update made by
  itself writes no file.
- **A part open in two tabs** is one part: the copy edited or saved last stands for it everywhere.
  The older tab says that it is older and has a button to the newer one.
- **An edit that is in no file.** Update takes in unsaved edits. Once the assembly is saved with
  them, its banner says that the part is not saved and offers to save it, as the assembly would
  otherwise be behind when it is next opened.
- **Changes on the disk** (`behind/disk.rs`). When the window gets the focus, and every two seconds
  while it has it, the times and sizes of the files on show are read on another thread. A part
  file changed by another program then counts as a changed part. A part open without edits whose
  file was changed says so in its tab. For a drawing whose assembly is closed, the assembly's file
  and the files it places are read, so the drawing can tell that a part changed. In the browser
  there are no files to look at, and the drawing's status asks to open the assembly instead.

Saving writes a copy for every definition a live occurrence shows: carried over from the
file it was loaded from, or encoded from what is loaded. Stale and failed definitions get
no copy, because none of their pinned revision exists.

## Rendering and picking

`soliddraft_assembly::Scene` packs an open assembly for the GPU without naming a GPU
API: one 64-byte instance per part occurrence (a 3 x 4 placement, the occurrence's row,
flags for hidden, selected, hovered and coloured, and the colour), grouped by
definition. Placements stay `f64` in the table; the instances hold them as `f32`
relative to an origin in the middle of the parts, and the camera is moved to the same
origin in `f64` before it becomes `f32`, so precision does not fall off far from the
world origin.

All loaded meshes share one vertex buffer and one index buffer. Uploads follow
`take_changes`: a mesh is uploaded once when it arrives (a frame takes a bounded number,
`Scene::take_new_meshes(max)`), and a move, hide or colour rewrites only the changed
instances.

Where the device has compute, storage buffers in the vertex stage and indirect
first-instance (native and WebGPU; the app asks for the feature and for the adapter's
buffer limits), the GPU culls every frame. One thread per instance drops what the camera
cannot see and what is under `Detail::drop_px` (half a pixel of radius by default) on
screen. It draws what is under `Detail::box_px` (three pixels) as its definition's
bounding box, and writes the rest into per-definition lists. The colour pass then draws
every mesh with one `multi_draw_indexed_indirect` call and every box with one more. The
id pass draws only what may cover the 64 by 32 pixel window read back around the cursor,
and nothing when there is no cursor. `Detail` is the light-mode setting: larger values
draw less. Without those features (WebGL2) every visible instance is drawn with one
`draw_indexed` per definition and hidden instances are dropped in the vertex shader.

In the part viewport, a body with at least 200 mesh faces uses the same GPU
compute and indexed indirect draw path, one draw record per face at the current
mesh level. A face is skipped when its bounds are outside the camera frustum or
project to less than one pixel across. The uploaded mesh level and CPU mesh
bytes do not change. Shadow maps and active section views retain the full
mesh; WebGL2 keeps one direct indexed draw per body.

Each definition has three levels of detail (coarse, standard and fine, see
[tessellation.md](tessellation.md)), and where the GPU culls each placement draws the
one its size on screen needs. The cull pass applies the same rules as
`soliddraft_tessellation::select`, per instance, keeping each instance's level and how
long it has been quiet in one word that lasts from frame to frame:

- it moves to a finer level as soon as the current level's deviation covers more than a
  pixel on screen, and to a coarser one after the error has stayed under a tenth of a
  pixel for 120 frames;
- the app's `DeviceBudget` caps the level, from the triangles and bytes uploaded;
- a level not uploaded yet is drawn as the nearest one that is, coarser first, and its
  definition is marked as wanting it.

So a definition has three draws, one per level, and three lists. Every 15 frames the
wanted marks are read back (`ViewportRenderer::take_assembly_wanted`), and the app hands
them to `AssemblyDocument::request_levels`. A worker thread loads them from the file's
copies, then from the part file's display data, then from the display source
(`DisplaySource::part_mesh_level`; `KernelSource` rebuilds the fine level), and they
arrive through `poll` as `Changes::levels`, `Definition::coarse` and `Definition::fine`,
and `Scene::take_new_levels`. A level that cannot be made is not asked for again until
the structure changes. Saving keeps each definition's coarse level beside its standard
one, as `coarse.bin` (or `coarse-<code>.bin` for another quality), so the next open has
it without the part file. A coarse or fine mesh's faces are numbered like the standard
mesh's, by name, so picks name the same faces at every level.

The id buffer is `Rg32Uint`: the occurrence's row plus one, and the entity (kind 1 for a
face, and the face's index in the display mesh plus one). Both are good for this session
only. `Scene::decode` turns a texel into an occurrence and a face, and
`AssemblyDocument::selection` into what lasts: the occurrence path and the part's
persistent name for the face.

The CPU bounding volume hierarchy (`AssemblyDocument::bvh`) holds every part
occurrence's box, `f32` relative to its own origin, built with binned surface-area
splits. It answers rays (`along_ray`, for the exact point under the cursor and for
measuring), boxes (`in_box`) and the camera's view (`in_frustum`). It is built on
another thread from a copy of the boxes once loading is done (0.7 s for a million
occurrences); `bvh_ready()` returns it when it is there and never waits, `bvh()` waits
for it. A move refits the boxes of the moved occurrences' leaves and their ancestors; a
new structure starts a new build. Hidden and suppressed parts keep their leaves, so hiding,
suppressing and their Undo need no rebuild: the queries leave out what is suppressed or
deleted by its flags at the time they run.

In **Shaded with edges**, **Hidden edges** and **Wireframe** each definition's edge polylines from its
display copy are drawn at every instance, by the part viewport's shader and so with its
width and colour; the first two add the outlines of curved faces, and Hidden edges the edges behind the
faces in a lighter line
(`crates/soliddraft-app/src/viewport/assembly_lines.rs`). A definition's lines are
uploaded once. Hiding, moving and suppressing change only the instances. Seams are left
out of the display data, as the part view leaves them out; a copy saved earlier keeps
them until its part is saved again. An assembly opens drawn with edges, as a part does,
unless it has more than 10,000 instances, which opens shaded.

## Scale

The scale test is a generated assembly with 100,000 unique part files and 1,000,000 part
occurrences: a root placing 50 sub-assemblies, each placing 2,000 unique parts once
(`placements.bin`) and stacking every one of them ten times with one linear pattern. The
parts are blocks and pins of seeded random sizes, with display copies of 12 and 60
triangles; 36 million triangles at full detail. `soliddraft asm bench` opens it through
the app's own viewport renderer, headless on the machine's GPU, and uses it: frames
while it reads the structure, while meshes stream in, and while the camera orbits with
all of it on screen, then select under the cursor, move that part, move its whole
module (20,000 occurrences), hide and show both, colour the module, and undo everything.

```
soliddraft asm generate scale --unique 100000 --placements 1000000 --modules 50
soliddraft asm bench scale/root.dwasm --frames 120 --json
```

A frame's time is all of it end to end: taking in what the loader found, updating the
scene, uploading, culling, drawing the colour and id passes, reading back the pick
window, and waiting for the GPU. The machine was shared with other builds, so each
frame also records how long its thread waited for a core (Linux schedstat). The
"own" columns leave that wait out; the bench counts a stall only when a frame's own time
is over 100 ms.

Measured on 2026-10-15, RTX 2070 Max-Q (Vulkan), 12 threads with a load average of about 17 from other builds, 1280 x 800, release build:

| Phase | Result |
|---|---|
| Generate | 32 s (parts 14 s, assemblies 19 s); root 85 MB, parts 391 MB on disk |
| Read the structure (background) | 2.4 s; 248 interface frames meanwhile, own time max 6 ms |
| Stream 100,000 meshes | 7.1 s over 103 frames; own time p50 36 ms, p95 42 ms, max 99 ms; wall p50 64 ms, 11 frames over 100 ms waiting for a core |
| Orbit, everything on screen | own time p50 35 ms, p95 43 ms, max 45 ms; wall p50 45 ms, max 82 ms |
| Select under the cursor | 0.01 ms; its frame 24 ms |
| Move one part (an override) | 0.2 ms; frame 24 ms; 64 bytes uploaded |
| Move a module, 20,000 occurrences | 2.1 ms; frame 26 ms; 1.28 MB uploaded |
| Hide, show a module | 0.4 ms each; frames 26 to 27 ms |
| Colour a module | 0.3 ms; frame 26 ms |
| Undo all seven | 4.5 ms; frame 32 ms |
| Bounding volume hierarchy | built in the background, ready when loading ends; a ray 0.01 ms |
| Frames over 100 ms of their own | 0 |
| Memory | 1.07 GB resident loaded, 1.11 GB at the end; occurrence table 232 MB, definition store 237 MB, scene 66 MB; 346 MB on the GPU |

The interface pays for what it shows, not for the size of the assembly: edits touch
only their own rows and instances, and drawing is bounded by what is on screen.

### Measured speed

Roadmap step 7.13 asked whether assemblies need a speed step of their own. They did: on the
assemblies below a clash check took a minute, a cut minutes and a mate edit a quarter of a
second. The causes are fixed. Answers are the same as before or better.

`crates/soliddraft-app/tests/assembly_speed.rs` works the real window through what people do
with an assembly: the public 201-part one (`ci/scenarios/assembly-200.json`), one of 1,000 parts
made of its parts (a floor, four lines each of ten patterned 20-part stations, 50 mated posts, a
pattern of 145 washers, two configurations), and the public scenes `washer.usda` and
`cubebox_a02.usd`. It writes the times and what each step answered.

Release build, 24 December 2026, a shared 72-thread EPYC 9J14 with other builds running; the
least of the repeats, before and after. Frames are the window's own work, with no drawing on a
graphics card. Drawn on an RTX 2070 Max-Q and read back each time, on a busy machine, an orbit
frame of the 1,000 parts went from 56 to 35 ms; a scene of a few parts takes 26 to 28 ms there,
so most of that is the drawing and the reading back.

| Step | 201 parts, before | after | 1,000 parts, before | after |
|---|---|---|---|---|
| Open, all of it shown | 15 ms | 8.7 ms | 56 ms | 16 ms |
| Slowest frame while opening | 11 ms | 3.3 ms | 35 ms | 7.0 ms |
| Frame while orbiting | 2.1 ms | 1.2 ms | 9.8 ms | 1.1 ms |
| Select a part | 1.6 ms | 0.7 ms | 9.1 ms | 1.1 ms |
| Change a mate: a crank's angle, a post's distance | 235 ms | 45 ms | 133 ms | 56 ms |
| Undo that | 2.1 ms | 1.1 ms | 20 ms | 3.3 ms |
| Drag a part on its mates, each move | 153 ms | 20 ms | 87 ms | 8.8 ms |
| Change configuration |  |  | 289 ms | 74 ms |
| Clash check of every pair | 15 s | 226 ms | 67 s | 1.1 s |
| Parts list | 11 ms | 14 ms | 12 ms | 11 ms |
| Mass properties | 9.1 ms | 9.4 ms | 11 ms | 14 ms |
| Drawing, two views with hidden lines | 7.5 s | 4.0 s | 40 s | 18 s |
| Save | 42 ms | 39 ms | 97 ms | 92 ms |
| Reopen | 15 ms | 8.1 ms | 37 ms | 19 ms |
| Cut through 15 parts, and aimed at 762 | 182 s | 1.1 s | 339 s | 3.3 s |
| Undo the cut | 5.6 ms | 3.4 ms | 56 ms | 10 ms |

- **Same answers.** Placements, freedoms, mates, clash reports, the bill, mass, what each cut
  took and every line of the drawings match the build before, on all four assemblies. One
  difference is known beyond them: a drag of a flexible sub-assembly beside another mechanism
  now lands exactly, where the build before was off by under a millionth of a millimetre.
- **Memory** peaked at 273 MiB with the 201 parts open and 373 MiB with the 1,000, against 278
  and 442. The large drawing peaked at 1,319 MiB against 892, because its views are worked out
  side by side.
- **The two scenes** open in under 10 ms, import in 0.1 to 0.2 s and take under 30 ms for
  everything else. A mesh part has no exact body, so they make no drawing.
- **First time.** The first mate edit after opening takes 0.4 s and the first mass report 0.4 s,
  since each part is then built once. The first clash check takes 1.1 s and 2.3 s.

What was slow, and why:

| Step | Cause | Now |
|---|---|---|
| Clash check | the distance of every pair was measured in full, far ones too | asks only whether a pair comes within the limit, and stops at the first answer |
| Mate edits and drags | the whole assembly was solved and proved again for each move | only the mechanism that changes, with what is known of the others kept |
| Cuts | each placement read, built and meshed its part again and measured its volume twice | one build per part, shared by its cuts; the boundary shows whether a cut took anything |
| Frames of a large assembly | the whole assembly was hashed every frame to see if it had changed | hashed once a change |
| Opening | files were checked again on the window's thread, which also wrote the recent list to disk | the loader's check stands, and another thread writes the list |
| Drawings | views were worked out one after another | side by side, one thread each |

Still over the limits this was judged by (100 ms a click, 16 ms a frame, 2 s a rebuild):

- a drawing of either assembly, and the large cut. What is left of both is the exact
  hidden-line and cutting work itself ([gaps](needs-catallax.md));
- a clash check, which is now the work of telling near pairs apart;
- a move of the 201-part assembly's crank, 20 ms on that shared machine, spent solving its own
  linkage.

To measure again:

```
SPEED_OUT=out cargo test --release -p soliddraft-app --test suite assembly_speed:: -- --ignored --nocapture
```

## Command line

```
soliddraft asm new <file.dwasm> [--name <name>]
soliddraft asm info <file.dwasm> [--json]
soliddraft asm tree <file.dwasm> [--depth <n>] [--json]
soliddraft asm insert <file.dwasm> <part.dwprt | sub.dwasm> [--at x,y,z] [--rotate ax,ay,az,deg]
soliddraft asm pattern <file.dwasm> <component>... --linear dx,dy,dz --spacing <mm> --count <n>
soliddraft asm pattern <file.dwasm> <component>... --circular ox,oy,oz,ax,ay,az --angle <deg> --count <n>
soliddraft asm pattern <file.dwasm> <component>... --follow <component> --feature <name>
soliddraft asm pattern <file.dwasm> --edit <pattern> [--count <n>] [--spacing <mm>] [--angle <deg>] [--skip <n,n,...>]
soliddraft asm delete-pattern <file.dwasm> <pattern>
soliddraft asm replace <file.dwasm> <component> <part.dwprt | sub.dwasm> [--every-copy]
soliddraft asm mirror <file.dwasm> <component>... (--plane right|front|top | --face <path>=<face>) [--opposite] [--part <path>=opposite|same[:x|y|z]]...
soliddraft asm move <file.dwasm> <path>... (--to x,y,z | --by x,y,z) [--rotate ax,ay,az,deg]
soliddraft asm hide|show|suppress|unsuppress <file.dwasm> <path>...
soliddraft asm colour <file.dwasm> <path>... (--rgb '#rrggbb' [--metallic <0-1>] [--roughness <0-1>] | --none)
soliddraft asm quality <file.dwasm> [<path>... (--set <quality> | --none)] [--every <quality>] [--json]
soliddraft asm rename <file.dwasm> <component> <name>
soliddraft asm delete <file.dwasm> <component>...
soliddraft asm config <file.dwasm> (list [--json] | add <name> | activate <name> | rename <name> <new> | delete <name> | component <id> [<name> | --saved])
soliddraft asm explode <file.dwasm> (list [--json] | add <path>... --direction x,y,z --distance <mm> | edit <step> ... | delete <step> | auto [--distance <mm>])
soliddraft asm drawing <file.dwasm> <out.dwdrw> [--template <id>] [--exploded] [--json]
soliddraft asm import <file.dwasm> <file.step> [--replace] [--json]
soliddraft asm export <file.dwasm> <out.step | out.urdf | out.xml | out.sdf | out.usda> [--json]
soliddraft asm robot <file.dwasm> [--json]
soliddraft asm collision <file.dwasm> <path>... (auto | box | cylinder | sphere | hull | hulls | none)
soliddraft asm pack <file.dwasm> <folder | out.zip> [--prefix <text>] [--suffix <text>] [--flatten] [--drawings] [--json]
soliddraft asm rebuild <file.dwasm> [--search <folder>]... [--json]
soliddraft asm generate <folder> [--unique <n>] [--placements <n>] [--modules <n>] [--no-part-files] [--seed <n>]
soliddraft asm bench <file.dwasm> [--size <w>x<h>] [--frames <n>] [--json]
```

`soliddraft doc rebuild` on an assembly is `asm rebuild`; `doc info`, `doc refs` and
`doc where-used` read assemblies like any document. `asm info` reports how long each
opening phase took and roughly how much memory the open assembly holds.
Both rebuild commands use the same transactional Update as the app. A refused Update
exits with status 1 and writes nothing to the assembly file.

## In the app

Every open assembly has a tab of its own beside the parts and drawings
(`crates/soliddraft-app/src/tabs.rs` and `assembly.rs`). While its tab is in front the ribbon, the
tree, the property panel and the status bar are that assembly's. The browser app works the same
way with files handed to the page in place of a folder; see [web.md](web.md).

- **File > New assembly** starts an empty assembly. **File > Make assembly from part**
  saves the open part if it has unsaved changes, then starts an assembly that places it
  at the origin. The component is fixed. The `make_assembly` MCP tool requires a
  saved part without unsaved changes.
- **Insert component** (Ctrl+I) asks for part or assembly files; dropping files on the
  window while the assembly is active does the same. The first component goes at the
  origin; each later one sits 20 mm beside what is already placed, along x. Each is pinned
  at its file's revision now. Before the assembly's first save it has no folder to resolve
  references from, so the app hands the loader each inserted file's bytes through its
  revision store (`AssemblyDocument::new_with` with `OpenOptions::revisions`). The first
  save stores every reference relative to the new file.
- **Screws** (Component) puts standard screws in picked holes; see
  [Screws in holes](#screws-in-holes).
- **Standard part** (Component) makes a screw, nut, washer, ball bearing, spur gear, splined
  shaft or hub, belt pulley or timing belt from its sizes, saves it beside the assembly and
  places it; see [modelling.md](modelling.md#standard-parts). An assembly that is not saved
  yet holds the part until its first save.
- **Update** accepts every source together or keeps the previous assembly and says why.
  Undo and redo act only on the active document. See [Views that are
  behind](#views-that-are-behind) for the banner that offers it.
- **The tree** lists the components by `label`, with sub-assemblies opening to their own;
  a failed or stale definition shows its problem. A click in the tree or the viewport
  selects a component of the root.
- **The property panel** places the selection: x, y and z in millimetres and rotations
  about x, then y, then z in degrees, relative to the assembly that holds it. A change
  applies with `move_to` when the field lets go, as one undo step.
- **Interference** opens the panel for [interference and clearance checks](interference.md).
- **Configurations** opens a panel in the property area: the configurations with the
  active one marked, Activate and Delete for the others, a name field and Add, then the
  exploded view's steps with their distances, Explode or Collapse, Auto explode, and the
  six directions to move the chosen components along. **Explode** on the ribbon shows the
  exploded view or the assembled positions. Before there is an exploded view it opens the
  panel that makes one.
- **Mass props** (Inspect tab) and **Bill of materials** open their
  [reports](#mass-properties) in the property area; the bill has **Export CSV**.
- **Right-click** a part in the view or its row in the tree for one menu: Start sketch on
  the flat face under the pointer, Edit part, Open part, Mate, Move, Fix or Float, Hide,
  Isolate, Suppress, Colour, Replace, more under More part actions, and Delete. Mate starts with the
  face clicked. Move opens the placement fields with the keyboard in the first and puts a
  handle on the part (below). Isolate
  hides everything else and is one undo step; **Show all parts**, on the menu of empty
  space, brings back all that is hidden. The menu acts on every chosen part when the click
  is on one of them, and leaves out what takes only one. A right-click in the view takes the
  part itself, also inside a sub-assembly, and offers to select the sub-assembly. On a
  sub-assembly that is selected it keeps it: Hide, Move, Fix, Replace and Delete are for all
  of it, and Start sketch, Edit and Open for the part under the pointer, named in the row.
- **Drag a part** in the view to move it. The point taken hold of follows the pointer in the
  plane facing the viewer, as near as the part's mates allow, so a crank turns and takes its
  slider along ([how](mates.md#pull-a-part)). Alt and drag (Option on a Mac) turns the part about
  its middle. Letting go is one undo step and Escape puts everything back. A fixed part, or one
  its mates hold, stays and says so. The part held is selected; a press without movement is a
  click as before. The Placement panel's collision, clearance and push choices apply.
  - The mouse buttons of the [navigation preset](DESIGN.md) keep their work. In a preset where a
    plain left drag turns the view (SolidDraft legacy), only the selected part is taken: click a
    part, then drag it. A drag with a key or modifier that turns or moves the view always does.
  - Parts are not taken while Measure or the Mate, Form subassembly, Mirror, Hole series or
    Assembly cut panel is open, nor while the exploded view or a motion is shown.
  - The **handle** Move shows has an arrow along each axis of the assembly that holds the part and
    an arc about each. Drag one, or click it and type how far in the number box of the bar over the view. On a part of a
    rigid sub-assembly it moves the sub-assembly, as a drag does. It goes when another part is
    selected or with Escape.
  - Two fingers on a touch screen are the view's, on a part too.
- **Delete** on that menu, or the Delete key, removes the
  assembly's own components as one undo step.
- **Make drawing** makes a drawing of the saved assembly with the chosen
  [bill of materials](#bill-of-materials) and balloons and opens it; Rebuild in the drawing, and its BOM and Balloon tiles, bring it to the assembly.
- **Pack and Go** (File menu) asks for an empty folder and packs the saved assembly, its parts and the
  drawings beside it there; **Pack and Go to zip** (File menu) asks for a zip file
  instead.
- **Robot export** opens a window with the [checks](#robotics-export), each part's collision
  shape to choose, the joints and the format. **Export URDF**, **Export MJCF**, **Export
  SDF** and **Export USD** in the command search ask where to write without the window.
- **Open** or **Import STEP** on a STEP file that holds an assembly makes one, and
  **Export STEP** writes it back; see [exchange.md](exchange.md#step-assemblies).
- **Save assembly** (Ctrl+S) and **Save assembly as** (Ctrl+Shift+S) write the `.dwasm`
  with its display copies; **File > Open** and Open recent open one with
  `open_in_background`. Undo and redo follow the active tab.

### Editing a part in context

**Edit part** on the Assembly ribbon or on a component's right-click menu opens the component's part for editing where the assembly places it
(`crates/soliddraft-app/src/in_context.rs`). The part's own tab comes to the front with
the part's tree, ribbon and undo, and a bar over the view names the part and the assembly.
The other components show dimmed around the part, in the part's frame; they are never
picked as the part's geometry and never edited. A part with unsaved changes elsewhere asks
to be saved first, as Open part does.

- **Referencing another component.** A click on a dimmed face picks it. **Sketch** then
  draws on that face's plane. The sketch's plane is an in-context reference
  (`soliddraft_model::ContextFace`): the assembly's id, the part's own occurrence, the
  other component's occurrence and the face's persistent name, with the plane as last
  read in the part's frame. Only a sketch takes one; the model refuses a reference plane on
  another component's face. The part builds on the plane it keeps, so it rebuilds
  anywhere, also without the assembly. A face without a persistent name cannot be picked.
  Faces on any solid body of the other part can be. **Assembly planes** on the bar draws
  on the assembly's own Front, Top or Right plane instead.
- **Linking curves.** In a sketch, **Convert entities** takes an edge of a dimmed part, or
  every edge of a face, and **Silhouette edges** takes a curved face's outline.
  **Assembly axes** on the bar projects an axis or the origin of the assembly. Each curve
  is linked (`soliddraft_model::sketch::LinkContext` on the sketch's link): it keeps the
  names above and the curve as last read, in the part's frame, and every rebuild projects
  that copy onto the sketch and writes where it lands into the saved sketch. So the file,
  a suppressed sketch and Delink all have the shape last shown. Relations and dimensions
  to the curve follow it. A reading counts only when it still gives the sketch the same
  number of curves in the same order.
- **Finding the source again.** A name says where a face came from: the feature and the
  sketch curve that made it. When a neighbour's outline is drawn afresh, nothing comes from
  there any more. So a reference also keeps what its source is, as a face query such as
  "the right side of Boss-Extrude1" (`FaceQuery`), and for an edge the queries of the two
  faces it separates. The query is asked only when the name finds nothing. It is worked out
  afresh at every reading and kept only when it finds that face alone, so a reference to a
  deleted hole is lost once a reading has seen a second hole that fits it as well. The
  update's note says what was found again. Limit: a neighbour changed several times between
  two readings is compared with the earlier one only. When its one hole was deleted and
  another drawn by the same feature in the meantime, the reference takes the new hole, and
  the note names it.
- **Mates that may break a reference.** The bar, the note after linking and the
  **In-context references** list in the property panel name the mates on every chain that
  joins the two parts (`AssemblyDocument::mates_between`), or those on either part when no
  chain does. A [fixed](#fix-and-float) part counts as part of the assembly, so a mate
  between fixed parts is not named, and the list says when both parts are fixed. Fixing
  stops moves only: a fixed source that is redrawn is still followed. The list also says
  when the mates leave motion free, since a drag can then move the source too. While the assembly is closed the list says which one to open.
  Limit: mates are named, not checked for loops. When a mate places the source by geometry
  that the reference itself shapes, each save can move the source, and the source moves the
  sketch again at the next reading. Such a pair can drift with every save. Delink one side
  or mate the source to something else.
- **Delinking.** References are linked until **Delink** cuts them: on the options bar and
  the right-click menu for the selected sketch, and beside each component in the list,
  where it cuts only that assembly's component. The plane stays where it is and the curves
  become ordinary sketch geometry where they are shown, as one undo step. A dimension that
  disagreed with a linked curve would now pull it away, so it becomes a reference dimension
  that measures the curve; a relation that disagreed is removed.
- **No loops.** A reference that would make the part depend on itself is refused, and the
  message names the parts in order, such as "base would depend on itself: base → plate →
  base". The check follows every way one part is made from another, for each part the
  assembly holds: its in-context references, and the source of an opposite hand that still
  follows it. It runs at every reading. A loop that comes about later, through a replaced
  component or another assembly, marks the reference broken. A part this assembly does not
  hold is recognised by its id, but what it follows cannot be read from here. A part whose
  file cannot be read blocks new references through it and leaves the ones you have.
- **Following the assembly.** While the assembly is open, each new revision of it, and
  opening another part, reads the part's references to it afresh from the other parts'
  exact bodies, where the assembly's design places them: the exploded view and a drag
  being previewed move only what is shown. A moved face updates the references as one
  undo step, **Update in-context references**; undoing it keeps the old plane until the
  assembly changes again, whatever the user selects or leaves and enters meanwhile. The
  update is queued for that part only. A face or edge that cannot be found any more, that
  now gives another number or order of curves, or whose component is gone or now shows another
  document, marks its reference broken: the plane or curve stays as it was, and the tree
  and the sketch name what was lost. The curves of a suppressed or rolled back sketch are
  read when it is built again.
- **Copies.** A reference is read from the place in the assembly where it was made. A copy
  made with Save As keeps the part's identity, so wherever it is placed it reads what the
  original reads and has the same shape. When that place holds a part of another identity,
  the reference is marked broken. An opposite hand takes its source's references with the
  rest of its shape and reads none itself.
- **Saving.** Save (Ctrl+S) reads the references afresh, writes the part, then brings the
  new revision up the assembly: a sub-assembly holding the part takes it and is saved,
  then the next one up, then the open assembly. Each takes only the revision of the
  document below it; other components keep the revisions they show, newer or missing.
  The note names every file written. A refusal or a failed write is said as an error,
  naming what was saved before it. The browser cannot write a sub-assembly back yet, so
  there a part inside one is saved alone, with an error that says so.
- **Configurations.** Edit part shows the part in the configuration the assembly places.
- **Leaving.** **Exit in context** returns to the assembly; a saved part's edits come into
  the assembly at once. Making the assembly tab active, opening another part or losing
  the component also ends the editing.

A part on its own shows nothing of the assembly: its tree notes only what a sketch follows,
such as "in context: base<1> · Boss-Extrude1 · End cap" or "in context: base<1> · 4 curves".

The browser app has these commands too, loading on the page's one thread and taking files
handed to it in place of a folder ([web.md](web.md)). What it writes downloads: Pack and Go
downloads one zip, Export USD the `.usda` file (a zip when it has textures), and Export URDF one zip of the URDF and its
meshes folder. Form subassembly writes new files beside the assembly's, so it stays in the
desktop app.

## For the interface

The Assembly tab, its tree and Insert component build on:

- `AssemblyDocument::open_in_background(path, OpenOptions)`, then `Opening::try_take()`
  each frame until it yields the document and its `Scene`; then `poll(budget)` each
  frame, `Scene::update` and `Scene::take_new_meshes(max)`; `is_loading()` for a
  progress indicator; `bvh_ready()` for exact queries without waiting;
- the tree: `table().children(row)`, `label(row)`, `table().flags(row)`, `table().path(row)`,
  and for a row's definition `store().get(def)`: its `state` (the loading state) and
  `freshness` (the "newer version available" and missing markers);
- Insert component: `insert(doc_ref, placement)`, with the `DocRef` pinned at the
  inserted document's current revision;
- placement drag and numeric entry: `move_to` and `move_by`;
- the viewport: a `Scene` updated from the document each frame, handed to the renderer
  as `viewport::assembly::AssemblyFrame` in `FrameInput::assembly` with the meshes that
  arrived, the levels from `Scene::take_new_levels`, each new definition's
  `Definition::deviations` and the device budget; picks come back through
  `PickSample::texel`, `Scene::decode` and `AssemblyDocument::selection`, and the levels
  the GPU wanted through `ViewportRenderer::take_assembly_wanted`, for
  `AssemblyDocument::request_levels`;
- colours: `set_colour` with an `Appearance` from the material library;
- Rebuild: `rebuild()`, whose report fills the update banner;
- where-used: `soliddraft_document::FolderIndex`, as for drawings.
