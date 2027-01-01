# Sub-assemblies

A sub-assembly is placed in an assembly as a component. Each instance is rigid or flexible on
its own, as [below](#rigid-or-flexible).

Form subassembly moves chosen parts of the open assembly into a new assembly file of their
own, and places that file in the root where the parts were. Nothing moves in the world.
The code is `crates/soliddraft-assembly/src/subassembly/`; the command is
`crates/soliddraft-app/src/subassembly/`. The file format is [assemblies.md](assemblies.md)'s
and mates are [mates.md](mates.md)'s.

## Rigid or flexible

| | Rigid, the default | Flexible |
|---|---|---|
| Moves as | One body with six freedoms | Its parts, each on its own |
| Its own mates | Not solved here; nothing inside moves | Solved together with this assembly's |
| Its pose | The one its own file has | Its own, kept in this assembly for this instance |
| Dragging a part of it | Moves the whole sub-assembly | Moves the part as its mates allow |
| A mate to a part of it | Places the whole sub-assembly | Places the part |

Right-click a sub-assembly in the assembly tree and choose Make flexible or Make rigid. The
command palette has the same command for the selected one. A flexible one says so in its tree
row. Over MCP it is `assembly_set_flexible {path, flexible}`, and `model_summary` gives each
sub-assembly's `flexible` under `occurrences`. Switching is one undo step, and is refused,
changing nothing, when the mates cannot hold in the new mode; the refusal names them.

Making a sub-assembly rigid drops the pose it had while flexible: its parts go back where its
own file has them, and the mates on them place it again. Its own file is never written in either
mode. A sub-assembly inside a flexible one keeps the mode its own file gives it, unless this
assembly sets another. Everything inside a rigid one moves with it, whatever its mode. A
pattern's copies are rigid.

The mode is saved as `"rigid": true` on the component, or as `flexible` on the override of a
sub-assembly deeper down. A file that uses either has the format `soliddraft-assembly/3`, or
`/4` once it also holds [item numbers](assemblies.md#bill-of-materials). A
file saved before modes existed has neither, and its sub-assemblies open flexible, which is
how they always behaved: their mates still hold here and their free parts stay free. One
placed in such a file afterwards is rigid like any new one. The first files with modes marked
the flexible components instead; they still open, with their other sub-assemblies rigid.

`ci/scenarios/assembly-200.json` proves both modes on 201 parts. `ci/assembly-200.py` writes it:
ten copies of a 20-part station, each with a four-bar and a slider-crank on one crank, on one
bed. The scenario switches modes, mates to parts inside, drives and drags cranks against the
closed form of the loops, saves, reopens and checks interference across every pair.

## What it takes

An ordered list of distinct part occurrences, all placed directly by the root or all by one
sub-assembly at any depth, the new file's path, and which of the parts gives the new file its
frame. This version forms:

- part components, not sub-assemblies or pattern members, and not parts from different
  sub-assemblies or levels;
- in their default state: not hidden or suppressed, without an assembly colour, a display
  quality of their own, overrides, an explode step, a cut or a pattern seeded on them, in
  an assembly without configurations of its own. A part placed in one of its configurations
  moves with that choice: its source keeps the configuration;
- with mates the new file can hold whole: a Coincident between two chosen parts moves, and
  a distance between them moves only when its distance is a literal. One that reads a root
  value, an Origin mate on a chosen part, or a mate of a later version is refused, never
  dropped.

Anything else is refused by name before anything is made.

Forming inside a sub-assembly writes that sub-assembly's file, and every file of the tree that
places it, at any depth, follows: its mates, colours and other references to the moved parts
name them through the new sub-assembly, wherever else the changed one is placed.

## What it makes

Let E be the accepted placement of the origin part. The new file's frame is E: each part
keeps its component id and is placed at `E⁻¹ ∘ W` in it, where W is its root placement,
so the origin part sits at the new file's origin and every part's world pose is the same.
The root places the new file once, at E, under a source and a component taken from its own
id counter.

| Reference | After |
|---|---|
| A chosen part | Its id and source move into the new file. The source keeps its id, document, configuration and pin; its path points, relative to the new file, where the root finds the document now, even when that is not where the root's stored path says. Parts that shared a source still share one |
| A mate between two chosen parts | Moves into the new file under the same id, with the same endpoints |
| A mate between a chosen part and another | Stays in the root under the same id; the chosen end's path gains the new component in front, such as `4` to `16/4` |
| Any other mate, every value and binding | Unchanged in the root |
| The root's sources | Only those its remaining components place, and the new file |

The new file's `next_id` is above every id it carries. The command returns the whole map:
each occurrence's path before, after and in the new file, and each mate's id with its
owner before and after (`Migration`), so whatever else names them can follow.

No mate, fixed flag or Origin relation is added, in the new file or in the root. The new
sub-assembly is rigid in the root, so a part no mate held now moves with the others. Make it
flexible to have each part as free as it was.

## Solving across the boundary

[mates.md](mates.md#rigid-and-flexible-sub-assemblies) says what the root solves. A root mate
on a part inside a rigid sub-assembly moves the whole of it. In a flexible one it moves that
part and whatever the sub-assembly's own mates tie to it, and leaves the free parts alone. What
moves inside is kept as an override in the root, relative to the sub-assembly.

## Updating across files

A part edit reaches the root only through the sub-assembly that places it, each file
accepting what it places with its own Update, the way assemblies always work
([assemblies.md](assemblies.md#rebuild)):

1. The part is saved. Nothing else changes: the sub-assembly and the root keep showing,
   proving and solving on the revisions they pinned. A session that recorded the old bytes
   keeps proving on them.
2. The root's Update accepts only its own sources. With only a part inside the sub-assembly
   newer, it accepts nothing, records no step, and `assembly_update` lists those parts under
   `nested_newer` with the sub-assembly (`holder`) that has to update first.
3. The sub-assembly, opened on its own, updates and is saved.
4. The root's Update then accepts the sub-assembly's new revision with its parts' new pins,
   proving the mates that cross into it on them, in one step.

No Update writes a file; each file is written by its own Save. A session that keeps the root
open sees the part move on too: the status of every reference, inside sub-assemblies as well,
is refreshed from the file that holds it, which changes no pin, pose or history.

## Publication and history

Both candidate truths are made, flattened and solved before anything is written: the root
with the new file placed in it, and the new file on its own. Neither may move anything.
Committing then checks that the root and every chosen source are still at the revisions the
plan was prepared on, and each source still where it was found (the new file's bytes name
that place; a source moved meanwhile, even at the same revision, makes the plan stale), writes the new file with `soliddraft_document::save_new`, which never
replaces a file (even one made a moment before), and only then makes the formed root the
accepted one, in one undo step labelled `Form subassembly`. The root's own file is written
when it is saved.

A refusal at any point leaves the accepted root, its history and every file as they were.
Undo restores the root exactly, flat, and leaves the new file where it is: undo deletes no
file. Redo brings back the same new file's id and pin and writes nothing; if the file was
edited meanwhile the root says it has moved on, and only Update accepts it.

Inserting a component reads the new structure before accepting it, so a sub-assembly
cannot place an assembly that places it: that is refused as `cycle`, naming the occurrence
the cycle runs through, and nothing changes.

| Code | Why |
|---|---|
| `invalid` | An empty, repeated or unknown selection, an origin outside it, or a name not ending in `.dwasm` |
| `unsupported` | Something the new file could not carry whole (see above) |
| `cycle` | The new structure would contain itself |
| `missing_reference` | A chosen part's document cannot be found; the copy the root shows does not stand in for it |
| `stale_revision` | The root or a chosen source changed after the plan was prepared |
| `destination_exists` | The new file's name is taken |
| `io` | The new file could not be written |

A crash after the new file is written and before the root changes leaves a complete new file
that nothing references, beside the root's file as last saved. Both open; forming again
needs a new name.

## In the window

In the assembly tree a click chooses one part and a Ctrl-click (Cmd on a Mac) adds another
or takes it away, in order. Form subassembly…, under More part actions on their right-click menu, opens a panel with
the chosen parts, the first giving the frame, and a field for the new file, relative to the
assembly's folder unless absolute. Apply runs the same command as the tool; a refusal stays
in the panel. The panel belongs to the assembly it was opened on: opening or making another
assembly in its place closes it, and Apply forms nothing in an assembly it was not opened on. The selection and the chosen parts follow into the new file, and the tree
opens on it. A click in the viewport names the occurrence and the part's persistent face
under it at any depth, such as `16/4` and B's underside. The placement fields of a part inside a
flexible sub-assembly move the part, and the root keeps the move as an override; inside a
rigid one they move the sub-assembly.

A root whose sub-assembly file cannot be found opens from its own copies and says so; its
Update is refused as `missing_reference`, naming the file, and changes nothing.

## Command

`assembly_form_subassembly {paths, path, origin}` forms the open assembly's parts named by
`paths` (such as `["4", "5", "6"]`) into `path`, with the frame of `origin`. Its result holds
`formed` (the file, the migration and both solver statuses), `child` (the new file's id,
revision and truth) and `selected`, the selection after the move: a selected part is
selected again at its nested path. `model_summary`'s assembly lists every occurrence at any
depth under `occurrences`, keyed by path, with its source, pin, local and root placement,
box, the mates it takes part in and the motions it keeps.

`ci/scenarios/subassembly-form.json` runs the V6 batch 1 design's manifest through MCP.

## Limits for later batches

Sub-assemblies or pattern members as selected occurrences, configurations, values passed
into a sub-assembly, and dissolving or reorganising a tree (M10).
