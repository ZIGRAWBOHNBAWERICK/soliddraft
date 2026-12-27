# SolidDraft interface design

The interface is Edit Suite, approved as a merged prototype on 13 November 2026. It combines B3's frame, sketch mode and tool palette with A2's
right-click ring, navigation bar and scene gallery. This guide records that target.
It does not claim that every panel below has shipped.

Edit Suite is the only frame. Settings saved with the old `classic` `frame_layout`
open in Edit Suite.

## Frame

One frame holds parts, assemblies and drawings. At the 1440 by 900 reference size,
the title bar is 34 px tall. A 40 px icon strip runs down the window's left edge
below it. The options bar, 46 px tall, starts right of the strip, and the tool
palette is 250 px wide beside the strip. The side area, when shown, sits between the
palette and the viewport. The viewport fills the remaining space down to a 30 px
command line at the bottom, right of the palette. There is no history strip: the
feature tree is the part's history. These measurements exclude the prototype's guide
strip, which is review furniture.

The title bar holds menus at the left and the open document's name at the right.
Below 1280 points wide, Menu groups the menus. It has no search field.

The icon strip starts with the side area's panes: the feature tree first, then
Values. A short line divides them from the document's workspaces, one icon each, top
to bottom. Hovering an icon names it, and the active ones are marked. A pane icon
shows its pane in the side area; clicking the icon of the pane already shown hides
the area. The part's strip keeps the stable Solid, Sketch, Assembly, Inspect and View
ids and drives the palette without a tab row. There is no Surface workspace.

| Document | Workspaces | Side area |
|---|---|---|
| Part | Solid, Sketch, Assembly, Inspect, View | Feature tree, open by default |
| Assembly | Assembly, Inspect, View | Assembly tree, open by default |
| Drawing | Views, Annotate, Sheet, View | Drawing tree, open by default |

The palette exposes named commands in two columns. Every tool remains reachable by
scrolling at shorter window heights. Keep the name visible beside its icon. Smart
Dimension, Move entities, Copy entities, Rotate entities and Scale entities are
visible tools. Do not hide sketch tools inside Modify or Transform dropdowns.
A command, card or page appears only once it works. A refusal says in one sentence what
cannot be done and what to do instead; `soliddraft_kernel_api::cannot` writes it and
`geometry_message::for_user` keeps codes and ids off the screen. "Coming soon" needs an
entry in `ci/coming-soon.json` that names an open roadmap step (`ci/test_user_text.py`).
Do not show implementation details or ticket numbers.

## Options and forms

The options bar follows the active tool, selection or feature editor. For a selection it
shows the numbers that make it, each in a field: typing over one changes the part as its
row in Values does, a formula included. What can only be read, such as an area, has no box. With nothing
selected, it holds pick filters and view controls. Display style belongs on the
viewport navigation bar.

A feature form puts model picks and its main size on the bar. OK and Cancel stay at
the right. Enter accepts and Escape cancels. A More button with a count opens a
sheet below the bar for the remaining fields. The sheet never contains the only
way to finish the operation. Short forms such as Extrude and Fillet need no sheet.
Extrude and Cut carry Draft as a tick box with its angle and Outward, as SOLIDWORKS
does; it builds as a draft linked to the extrusion, shown as one tree row. A form
whose OK the kernel refuses stays open, adds nothing to the tree and says why in its
message area under the bar, right of the palette.

Every form previews its result before OK in one look: material added or reshaped is
amber with dark edges, material removed is red. Extrude and Cut add a depth arrow on
the profile, which drags, and the depth at its tip. Pattern and Mirror number their
copies; Draft outlines its neutral plane and draws its pull.
Fillet asks for edges and radius; corner treatment belongs to the kernel.
A form's picks are a table under its Picks heading: a count in the header, a row for
each pick with its own remove button, and a grip under the rows that drags the table
taller. Every form that takes picks uses the same table. A form that needs several
groups of picks shows a table for each; the one with the accent edge takes the next
click.

Use the same bar and sheet pattern for Mate, drawing sheet properties, Repair and
plane picking. Start sketch with a flat face, an origin plane or a plane feature
selected opens the sketch on it at once. With nothing usable selected, it offers the
three origin planes in the viewport and on the bar, and accepts a flat face. It is also
the first row of the right-click menu on a plane or a flat face. Choosing
a sketch tool outside a sketch first asks for its plane and then arms that tool.

The tree and Values share one side area between the palette and viewport, with no
tab row: the strip's tree and Values icons choose which one it shows. F9, the View
workspace and the View menu also show or hide it. There is no separate Properties
pane in Edit Suite. The tree holds structure, origin planes, visibility, the Material
row and the rollback bar. Values holds named inputs and expressions. A part's
manufacturing information has its own pane, PMI, whose button is on the rail below
Props; it stacks in the side column with the other panes and never floats over the
viewport or the tree. Its values are picked from lists and its items name themselves.

## Theme tokens

`crates/soliddraft-app/src/theme.rs` is the source of shared colours, bundled fonts
and egui styling. `theme::edit_suite` contains the approved prototype values.
`theme::palette()` and the existing accessors return that palette.

Edit Suite's charcoal chrome and amber accent do not change with the saved light
or dark appearance preference. Viewport
scenes are a separate choice; a dark frame does not imply a dark modelling space.

| Role | Token | Value |
|---|---|---|
| Options bar and command line | `PALETTE.chrome` | `#2a2c30` |
| Title bar, timeline and recessed strips | `BAR`, `PALETTE.panel_header` | `#222427` |
| Palette and tree pane | `PALETTE.panel` | `#303338` |
| Frame separators | `PALETTE.line` | `#191a1d` |
| Strong borders | `PALETTE.line_strong` | `#474b52` |
| Primary text | `PALETTE.ink` | `#e6e8ec` |
| Secondary text | `PALETTE.muted` | `#9da2ab` |
| Active tool, focus and command prompt | `PALETTE.accent` | `#f5a524` |
| Selected fill | `PALETTE.selection_bg`, `PALETTE.accent_soft` | Amber at 20% |
| Selected text | `PALETTE.selection_ink` | `#f5a524` |
| Text on filled amber actions | `PALETTE.on_accent` | `#231600` |
| Hovered amber action | `PRIMARY_HOVER` | `#ffbc4d` |
| Fields and raised chips | `PALETTE.field_bg`, `PALETTE.chip` | `#3a3d43` |
| Chip and popup borders | `CHIP_LINE` | `#4a4e55` |
| Menus, popups and sketch strips | `theme::popup()`, `popup_line()`, `popup_shadow()` | The active theme's panel, line and popup shadow |
| Hovered menu row | `theme::hover()` | The active theme's hover |
| First menu row, at rest and hovered | `theme::accent_soft()`, `theme::accent()` | The active theme's accent |
| Viewport toolbar | `PALETTE.hud_bg` | `#2a2c30` at 95% |
| Successful state | `PALETTE.ok` | `#63d68f` |
| Destructive action and Close sketch | `DANGER`, `ON_DANGER` | `#e03a2e`, white |
| Error text on charcoal | `PALETTE.error` | `#ffb4ad` |
| AI session | `PALETTE.terminal_bg`, `PALETTE.terminal_ink` | `#17181b`, `#e6e9ee` |
| AI links and prompt | `PALETTE.terminal_accent` | `#f5a524` |
| Drawing surround | `PALETTE.canvas_bg` | `#565a62` |

The dark red action fill and pale red error text are separate roles. Use dark ink
on amber actions and white on red actions. Keep focus visible with an amber stroke.
Hover, focus and selection must remain distinguishable without changing a label.

Inter Regular, Medium and SemiBold are bundled. Use `theme::font`,
`theme::font_medium` and `theme::font_semibold`; egui's fonts supply missing symbols.
Use `theme::mono` for entered values, measurements and the command prompt.

| Type role | Size |
|---|---|
| Body | `BODY_SIZE`, 12.5 px |
| Palette tool label | `TOOL_LABEL_SIZE`, 11.5 px |
| Secondary label | `SMALL_SIZE`, 10.5 px |
| Numeric value and prompt | `VALUE_SIZE`, 12 px |
| Palette group caption | `GROUP_LABEL_SIZE`, 9 px |

The frame constants in `edit_suite` name title, options, palette, pane and
command-line dimensions. `TOOL_HEIGHT` is 23 px, `ROW_HEIGHT` is 25 px and
`CONTROL_HEIGHT` is 28 px. `ICON_SIZE` is 16 px. Palette columns have a 2 px gap,
tools have 5 px horizontal padding, and options groups have a 12 px gap. Allow a
wrapped label more height instead of clipping its name.

Use 6 px corners for ordinary controls and popups, 4 px for value fields, 5 px for
palette tools and 10 px for the floating navigation bar. These are `RADIUS`,
`FIELD_RADIUS`, `TOOL_RADIUS` and `FLOATING_RADIUS`. New panels should consume these tokens rather than
copying prototype literals.

## Viewport scenes and navigation

The Scene gallery opens above the Scene button on the bottom-centred navigation
bar. It shows favourites as thumbnails. Manage favourites lists all nine scenes.
Below the thumbnails, Show grid hides the modelling grid and the screen grid of Night
grid and Blueprint. Show floor hides the shadow the part casts on the ground. Both
are the same choices as in Preferences, Grid and planes, and they persist.
There is no second backdrop grid in the palette or swatch row on the options bar.
The empty-space right-click menu, under Scene, and the command line also offer scenes.

The scenes are Plain white, Studio fade, 3 point faded, Soft spotlight, Graphite,
Night grid, 3 point beige, Blueprint and Lightbox studio. Their backgrounds live in
`viewport/scenes.rs`. Plain white is the default. A scene changes the backdrop,
not the frame palette or the geometric meaning of sketch colours.

The navigation bar holds orbit, pan, zoom, fit, display style, Scene, origin axes
and all dimensions. Drag Orbit, Pan or Zoom to move the camera directly. Favourite
choices persist across sessions, including an empty gallery. A drawing uses pan, zoom, fit, grid and snap instead. The view
cube remains at the upper right. View changes animate over about 150 ms.
Z is up; Front looks from -Y toward +Y, Top down -Z with +Y up, Right along -X,
and Isometric from +X, -Y, +Z.

Mouse gestures follow the saved navigation preset. A fresh installation uses
Fusion 360: middle drag pans and Shift plus middle drag orbits. The wheel zooms
toward the cursor. A click without a drag selects. Grid, reference visibility,
projection and rendering quality retain their existing preferences.

## Which tools stay on the strip

Every tile has a rank in the command registry (`commands::Rank`), one for each tab it is on.
When a strip is too narrow, the lowest rank folds first, and among equals the last tile on
the strip. Nothing else decides it. What folds goes into one More menu at the end of the
strip, in columns under the names of its groups. Sheet metal and plastic tools fold into
menus of their own names, because who makes such parts looks for those names. A tile whose label changes is as wide
as its widest label (`CommandSpec::labels`), so the strip stays still.

| Rank | Give it to a tool that |
|---|---|
| Core | nearly every sketch, part, assembly or drawing needs |
| Often | most jobs need once or twice |
| Sometimes | some jobs need |
| Rare | one job in many needs, or that has another place that is always on screen |

The order follows what SolidWorks, Fusion and Onshape put first. The core tools of a tab must
fit together at a window 1280 wide; a test measures every tab, so a new core tool that does
not fit fails it. Save, Save as and Pack and Go have no tile on the Assembly tab: the File
menu has them, and Save is on the top bar.

## Sketch mode

Edit Suite leads its sketch palette with a full-width Smart
Dimension tile. Entity tools use Edit and Move and copy groups, and Relations opens
beside its palette tile. Canceling plane picking restores plane visibility and drops
the pending tool.

L, R, C, A, D, T, O and M select line, rectangle, circle, arc, Smart Dimension, trim,
offset and move across all shortcut presets. Custom bindings take precedence, and
typing in a field leaves the tool alone. A sketch tool's key wins in a sketch over a key that
works in the whole part, which keeps working outside it. A key the user saved outlives a
default that is added or reaches further later: the default gives way.

An open sketch locks the icon strip to its Sketch workspace. The strip holds the sketch
tools and, at its end, the features built from a sketch. A red Close sketch action
occupies the right end of the strip. It stays visible while a tool or dimension editor is
active.

Extrude, Cut, Revolve and the other features built from a sketch close the open sketch and
start on it in one click, and E does the same for Extrude. Cancel or Escape in the feature's
form opens the sketch again with the same tool, view and half-drawn shape, also when another
form was opened in its place. Undo with any form open closes the form and takes back nothing
else, so it never takes a curve out of a sketch that is closed. With nothing
drawn, or with a sketch another feature already uses, the tile is grey and says why. Onshape
takes an open sketch the same way. A feature that works on the body, such as Fillet or Hole,
is not offered in a sketch, and asks to close the sketch first when it is typed.

Sketch geometry uses its own semantic tokens, independent of the amber interface:
`UNDER_DEFINED` is blue `#1d4fe0`, `FULLY_DEFINED` is black `#0b0d11`, and conflicts
are red. The sheet under an open sketch never hides the part: on a light scene it is
an amber tint, on a dark scene `SKETCH_SHEET`, `#f1f3f7`, at 30%, and on both it has
a border, so the plane shows however the view turns. On a dark scene the curves get a
light casing, so black remains black and readable. The sketch renderer consumes these
geometry tokens rather than the frame's `theme::ink()` or `theme::accent()` colours.

Convert entities and Silhouette edges, in the Modify group, project the part onto the
open sketch, as SOLIDWORKS's tools of the same names do. Convert entities takes a
picked edge, or every edge of a picked face; Silhouette edges takes the outline of a
picked curved face, seen along the sketch's normal. The projections are ordinary
profile geometry, held fixed and linked to their source by persistent name: every
rebuild moves them to where the part is now. While a part is edited in an assembly both
tools take the dimmed parts too ([assemblies.md](assemblies.md#editing-a-part-in-context)).
A projection whose source is gone keeps
its last shape, turns `LOST_LINK`, `#9a6a16`, and the sketch status names it. Unlink
from part keeps a projection as free geometry. Use in a sketch, on a flat face's
right-click menu, opens a sketch on the face with its edges projected.

Snapping to the part needs no projection first. The edge the pointer has caught lights up
in the accent under the snap marker. The part already draws that edge, so the sketch does
not draw it again: it shows, dashed, while a relation on it is pointed at or selected. When
the part loses the edge, the sketch shows it in `LOST_LINK` where it was, the relation's
mark turns red, the status says what is gone and how to mend it, and the sketch's tree row
and the browser's badge count it as something to fix. Dragging the point onto another edge
or corner attaches it there and drops the lost relation.

Smart Dimension chooses the measurement from the picks and placement. A line
placed above or below measures its horizontal extent; beside it, its vertical
extent; inside its bounds, its length. Circles give diameters, arcs give radii,
and two lines give an angle or parallel distance. A new driving dimension opens
its value editor. Reference dimensions show measured values without driving the
solver. Solver results determine definition and conflict colours.

Tools preview their result before committing. Escape cancels the unfinished step,
then puts the tool down, then clears the selection. It never closes the sketch:
Close sketch or Enter does. Line and Centreline retain their existing chain
rules. Relations, dimensions, construction flags and undo remain document behavior;
changing the frame must not change them. See [modelling.md](modelling.md) for the
model and persistent-reference rules.

## Freeform shapes

Freeform, in Create, opens a box or a ring to pull. Its panel is the ordinary feature panel
with Finish in place of OK, and the shape takes the pointer as an open sketch does.

There is no mode for points, edges or faces: a click takes the one under the pointer, a
point before an edge before a face, and only what the viewer can see. Shift-click adds or
takes away, a double-click on an edge takes its loop, and a drag over empty space takes
what the box covers, right through the shape. Dragging a thing moves it straight out or
in. Picked things that look one way move that way together; of faces that look different
ways, such as the front and the back, each goes along its own normal. Alt or Ctrl held while pulling a face adds faces behind it; Pull out in the panel does
the same for one pull. Add loop shows the new loop dashed under the pointer before the
click. The mirrors repeat every change on the other side, whose picks show paler.

When a pull comes to rest, faces that pass through each other turn red and the line under
the view says so. Box, Both and Smooth sit over the view. The smooth body is the kernel's own surface at
every moment of a pull, so nothing changes on Finish. Escape puts an unfinished pull back,
then puts the tool down, then lets go of the picks. It never closes the shape: Finish or
Enter keeps it and Cancel leaves the part as it was. Undo steps through the shape's own
changes while it is open, and Finish is one step of the part. A pull and the number typed
after it are one change. A typed number that cannot be done stays in its field with the
reason, and Finish waits until it is put right. The part's other bodies, and the assembly
around it, stay in the view, dimmed.

A finished shape is a body like any other for cuts, holes, joins, rounds, bevels, patterns and
mirrors. Open the shape again and pull it, and those steps follow. It cannot be hollowed yet.

Two fingers zoom and carry the view, here and wherever the view is shown. While they are
down nothing is pulled, drawn or picked, and what the first finger began is taken back.

`handle.rs` is the app's one move handle: an arrow along each axis, an arc about each, a
square on each arrow that scales along it and a square across from them that scales evenly.
Its middle stays free, so pulling a picked thing again from where it stands is the same pull.
The caller says which of these to offer and applies the number. A field beside the handle,
clear of its letters, shows the number and takes a typed one. Do not draw another handle.

## Right-click and history

Every right-click menu in the app is the one component in `menu.rs`: the part's menus,
the assembly's and the drawing's, in the view and in the tree alike, the part header, the
configuration and sheet tabs and the command bar's chips. It is a single narrow list on the active theme's popup ground,
light or dark, with these parts from top to bottom:

- the name of the thing clicked, in small quiet text;
- the most likely action on a taller row tinted with the accent, solid when hovered;
- the other actions in groups of a few rows, split by thin lines;
- an action that deletes, last and in the error colour.

Icons, names and shortcuts each keep their own column. Longer lists, such as View,
Scene and More body actions, open beside their row. A switch that is on carries a check.
A command that means nothing for the thing clicked is left out; one that cannot run just
now is greyed and says why. Up and down arrows go round the rows, right or Enter goes
into a list beside a row and left comes back. Sizes are the `MENU_` constants in
`theme::edit_suite`. Do not add a menu with its own colours, a header bar or columns of
commands.

| Right-click on | First row |
|---|---|
| Origin plane, plane feature or flat face | Start sketch, which opens the sketch there at once |
| Edge | Fillet |
| Feature | Edit feature, or Repair references when one is missing |
| Empty space | Start sketch, which asks for its plane |
| Sketch geometry | Smart Dimension |
| Empty space in a sketch | Close sketch |
| Flat face of a part in an assembly | Start sketch, which edits the part in place and opens the sketch on that face |
| Rest of a part in an assembly, or its row | Edit part |
| Empty space in an assembly, or the assembly's row | Insert part |
| Mate | Flip direction |
| View on a drawing sheet | Projected view |
| Empty paper | Smart Dimension |

A right-click selects what is under it, and the menu acts on the selection. A right-click
on one of several chosen parts keeps them all, and one inside a chosen sub-assembly keeps
that whole. Every row then acts on all that is chosen: a row that takes one thing, such as
Edit part or Move, is left out when there are more. A
thing has the same menu in the view and in the tree; only the view knows which face was
met. About ten rows come before a "More" row. With a drawing tool in hand, a right-click on
the sheet puts the tool down first, as it does in a sketch.

Empty space also offers Mouse buttons, with the program they follow now (Fusion,
SolidWorks, Onshape and others) at its right. It opens Preferences on that choice.

A plane has the same menu in the viewport and in the tree: Start sketch, Normal to,
Offset plane and Show or Hide, and for a plane feature also its edit, rename, suppress,
roll back and delete. A suppressed or rolled-back plane keeps only the second list. In the
viewport the model under the pointer comes first. An origin plane takes the click anywhere
on it, and a plane feature on its outline, or anywhere on it once selected. An outline
wins over the selected plane under it.

In a part and a sketch, Shift and a right-click open the ring of up to eight commands around the cursor instead,
a marking menu for those who know it, on the same ground and colours. The menu and the
ring stay inside the window near an edge.

The feature tree is history. Clicking a row selects; double-clicking shows the
feature's own dimensions on the part, as a double-click on one of its faces does, or
edits a feature that has none;
F2 or a slow second click on the selected row renames it, and a double-click never does;
right-clicking opens its context menu, which includes Roll back to here. Dragging a
row reorders it. Dragging the rollback bar between rows displays that history
position, and double-clicking the bar restores every feature. An under-defined
sketch carries a `(-)` prefix. A mark before each feature's eye says whether it is
proved, pending, refused or answered within a stated bound, and hovering it gives
the reason. Suppression and missing references retain text explanations alongside
their status marks. Visibility choices remain saved with the document.

## Command line and assistant

The bottom line holds tool chips, a command prompt and document status. Tab
completes commands, Up and Down recall history, and a typed command runs the same
registry action as its button. Status details remain available when the line is
short of room.

Typing `ai` opens a session above the command line. Its dark console uses the terminal
tokens. Preview, Apply, Discard and Undo retain their existing proposal semantics.
After 30 seconds idle the session folds into an `ai · 1 turn` chip; its countdown
stays visible. There is no docked Assistant pane or drawing Assistant workspace.

## Shared behavior and implementation boundaries

Menus, palette entries, shortcuts and the command line use the same command
registry. Preferences keeps Navigation and Interface shortcut settings shared
across document types. Every settings category has a page.
Keyboard focus and edited bindings remain visible in menus and shortcut help.

Icons come from `assets/icons` and `icons.rs`. The catalogue generator owns the
SVG files. Use registry icons or the shared painter instead of text glyphs.
Raster treatments follow the actual chrome brightness, including Edit Suite when
the retained appearance preference is Light.

The frame does not change the kernel boundary. The app talks through
`soliddraft_kernel_api::Kernel`; geometry, proof, persistent references, undo and
file formats keep their current contracts. Picking retains vertex, edge and face
priority. Rendering quality and display style remain separate from scenes.
See [kernel-bridge.md](kernel-bridge.md), [documents.md](documents.md),
[assemblies.md](assemblies.md), [materials.md](materials.md) and [web.md](web.md)
for those contracts. Drawings retain their model references, explicit repair and
vector export behavior while adopting the shared frame.
