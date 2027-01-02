# Manufacturing information

A part carries its manufacturing information itself: datums, dimensions with their tolerances, geometric tolerances, surface finishes and the notes of the whole part. Each item sits on faces of the part. The information travels in the part file and in STEP, and a drawing shows what the part states.

## In the app

Manufacturing information has its own pane in the side column. Its button, PMI, is on the side rail below Props, for a part. The pane stacks with the tree and the other panes and folds into sections: Add item, Items, Part notes, Views, Interview and Stack. The command line and the command palette show it too.

To add an item, choose its kind and click its faces in the viewport. Each group of faces the kind needs has its own table: a row for each face, with a button that takes it out. When the kind needs two or three groups, the table with the accent edge takes the next click and hands on to the next table once it has a face; a click on another table's header gives it the clicks. While no kind is chosen, a round face picked first makes the item a diameter, and a flat face a datum. Values are picked from lists. Other, at the end of a list, takes a typed value. Each item takes its name from its kind: `Diameter`, then `Diameter 2`. Clear empties the form.

| Kind | Faces | Values |
|---|---|---|
| Datum | The face that is the datum | A letter: the next free one, or another free one |
| Diameter, Radius | The round face, or each round face of a pattern | A tolerance: a class (`H7`), a symmetric deviation (`±0.1`), two deviations (`+0.1/0`) or Basic. Through and a thread, such as `M6x1-6H`, for a diameter. Pattern makes one feature of each face |
| Hole | The head, when it has one, then the pilot | A head kind, a tolerance, a thread and Through. More holds the drill and thread depths |
| Distance | From: where it starts; To: where it ends | Where each end is taken: the face or axis, the middle of two faces, the near or the far side of a round face. A tolerance |
| Slot | The two flat sides and the two round ends | A tolerance for the length and the width |
| Width, Basic angle | Side 1, then Side 2 | A tolerance, for a width |
| Chamfer, Edge break | The bevel, then its two sides | The setbacks of an edge break |
| Geometric tolerance | The face, or each face of a pattern | The characteristic, the value, a cylindrical zone, a material condition and the datums, clicked primary first |
| Position control | Each hole, and the entry faces of a projected zone | A single, composite or projected frame, each segment's zone, material condition and datums |
| Datum target | The face where the target is | The datum, the target's number (the next free one) and the point clicked on the face. A shape, its size and its direction along an axis |
| Surface finish | The face | The requirement, such as `Ra 1.6`, and what the process may do |
| Knurl, Face note | The face | The designation or the note, as typed |

A dimension has one nominal, and its limits count from it wherever they are read: in the pane, the callout, a drawing, a stack, the STEP and QIF files and the inspection plan. Without a [design size](#how-a-face-stands) the nominal is the value measured on the body, so `Ø8 H7` becomes `Ø10 H7` when the bore is edited. A design size, under More, is the nominal in its place and stays when the body is edited: a bore of 8 mm with a design size of 7.95 and `+0.1/0` reads `Ø7.95 +0.1/0` and is held to 7.95 to 8.05 mm. The list then says what the body measures below the callout, as `Measured: 8 mm`. A slot is one item, such as `20×6 +0.1/0 R3`.

A feature under a position tolerance is located from the datums of that tolerance. The pane lists the basic distances from the datum planes, such as `25 from B, 30 from C`. They are measured unless the [design position](#how-a-face-stands) is entered as separate basic distances, which a tolerance check needs. A stated distance the body does not have is listed with both: `25 from B (measured 25.02)`.

Edit fills the form from an item; Change puts the edited item in its place under its own name. Delete removes one. A datum that a tolerance refers to stays until that tolerance lets go of it. Changing a datum's letter changes it in the tolerances that refer to it. Each change is one undo step.

Part notes hold the dimensioning standard, the general tolerance, such as `ISO 2768-m`, the material as a drawing names it, and any other notes, one a line. The standard, the general tolerance, the material and a common note are picked and apply at once; other notes apply when their field is left. A part with an assigned material offers its name, and with no material note uses it. A part under ASME Y14.5-2018 says so; otherwise it is under ISO 1101. A composite position frame needs ASME Y14.5-2018.

Save view in Views keeps the camera and the items in view as `View 1`, `View 2` and on.

## How a face stands

Select a face with the pane open and the pane says how that face stands under the tolerances that name it: in tolerance, out of tolerance or not determined, then each control on its own line with the value on the model and its limits, or the reason it is not determined. One control that is out puts the face out. One that is not determined keeps the face from reading in tolerance. A face no tolerance names has no standing.

The model is compared with a design size the part states apart from the body, never with itself. A diameter, a radius and a distance take a Design size in the form. A basic dimension with a design size is the target for a width, a slot or another size between the same faces, and a basic distance from each locating datum is the design position of a hole under a position tolerance. A control with no stated design size is not determined, and the pane says what would settle it. So is a fit class, a position at a material condition, a composite or projected position frame, a datum that does not apply and any other geometric tolerance.

This compares the model with its own requirements. It says nothing about a made part. `pmi_list` with `face` reports the same, and `pmi_add` takes `design_size`.

## In the viewport

Tick Show items in the viewport and each item is drawn beside the face it is on, joined to that face by a leader: a flat face in its middle, a round face where it comes nearest the eye. An item that does not apply has no face and is not drawn. With the switch on, each item in the list has an In view box to leave it out, and Show all items brings every item back.

A saved view keeps the camera and the items in view under a name. Type a name and press Save view. Click a view's name to show it: the camera goes back where it was and the viewport shows that view's items and no others. Update view saves the viewport as it is under the same name, and Delete view removes it. Views are saved with the part. They are not undo steps and do not change the part's revision.

A view names its items by their own names. An item the part no longer has stays named in the view, is listed under it as not in the part and shows nothing. It is never given to another item, even one on the same face. Its name stays reserved while a saved view lists it. `pmi_views` lists, saves, shows and removes views without a window.

## The part as a 3D PDF

Export 3D PDF under Views, or `export_3d_pdf` with a path, writes the part as an interactive PDF in millimetres. The body is tessellated at the document's export accuracy, the setting the STL, 3MF and OBJ exports use. A preview mesh is never written. Each saved view is a named camera, perspective or parallel as it was saved, and the first is the one the file opens on. A part with no saved view gets one isometric view of every item.

In each view the items that view shows are drawn as callouts: framed text in the lettering a STEP file's callouts use, on a sheet in front of the part as that view sees it, with a leader that ends on the item's own face. A flat face is pointed at in its middle, a round one where it comes nearest the eye. The callouts stand in two columns beside the part, in the order their faces are seen. Each callout is a named object of the file, such as Bore position (Bore), and a view of the file shows its own callouts and hides the others'. An item a view names that does not apply or is no longer in the part is not drawn, and the export's answer names it with the reason. A callout with a character the lettering has no strokes for stops the export, by name.

In Adobe Acrobat Reader, click the model to activate it, then rotate the part or switch between saved views. When checking several files, open each in a fresh Reader process. A failed activation can make Reader reject the next file in the same process. PDF readers without 3D support show a notice in place of the model. The file's callouts are drawings. Use [STEP](#in-step) to send machine-readable requirements.

## Inspection requirements as QIF

`export_qif` with a path writes the part's inspection requirements as a QIF 3.0 file in millimetres. Each datum, size, distance, position, flatness and perpendicularity tolerance and Ra finish goes in on its own faces, with its limits and its datum order. The file names the standard the part names, or ISO 1101 when it names none, and the revision when one is given. It holds no geometry, no measured results and no measurement plan. Other geometric tolerances, threads, angles, chamfer setbacks, edge breaks, datum targets, projected and composite lower position frames and notes have no place in it, nor does an item with no numeric limit. The export leaves these out and its answer lists each by ID with the reason. A part with nothing a QIF file holds gets no file.

## Stacking dimensions

Unfold Stack in the pane and it lists every size on one feature and every distance the part has. Add puts a dimension into the stack as it is; Subtract puts it in the other way round, so its limits swap ends. The pane shows what each dimension adds, with its sign, and the total: the nominal, the least and the most, in millimetres. Each dimension stands at its nominal. One without a design size is measured now, so the stack follows an edit.

The stack is a worst case of independent limits: the least is the sum of each dimension's least, the most the sum of each one's most. The P1 bracket's slot 18 ±0.1 above datum A less its boss 15 ±0.1 gives 3, from 17.9 - 15.1 = 2.8 to 18.1 - 14.9 = 3.2.

A dimension with no limits, with a fit class such as H7 in place of numbers, or with no value on the part gives a reason that names it, and no total. Nothing is estimated in its place. A size on several features, a slot and a geometric tolerance are not one linear dimension and are not offered. `pmi_stack` stacks named dimensions without a window.

## Saved views in a STEP file

A STEP export writes the part's saved view names and cameras. It draws callouts for visible datums, position tolerances, surface finishes and diameters with fits when those items can be exported. A diameter with a design size is not drawn, since the drawing would show the measured one. Other exported items stay in the file as requirements on their faces, and the export report lists them under each view as not drawn. A view uses a square camera window as tall as the saved view and keeps its perspective or parallel projection.

Importing a STEP file brings its views with its items, beside the part's own. A view from a file shows the items the file draws in it. A view whose name the part already has takes a number. The camera comes back level: a view rolled about its line of sight in another system loses the roll. A drawing in a file with no requirement behind it is listed under Not read from the file and is never taken for a requirement.

## Updating an imported STEP file

A part imported from a STEP file keeps the file. Each of its items is traced to the record of the file that states it, by the name the file gives it, each time it is asked for; `pmi_update_step` lists the records, and they are the same after a save and a reopen.

Update imported STEP under Items, or `pmi_update_step` with a path, writes each changed geometric tolerance value into the file's own records. All unrelated records keep their original bytes, including the geometry, saved views and callouts. The tolerance keeps its record number and points at a new value under a number the file did not use. If nothing changed, the pane reports that there is nothing to write. The scripted command writes a byte-for-byte copy when given a path.

The update is refused, with the reason, and writes nothing whenever the file could not then state what the part states:

- A drawing in the file is tied to the tolerance or to its face and may still show the old value. The reason names the drawing, such as the file's drawing of Datum A.
- The STEP patcher cannot prove that a record reached by the edit is safe to preserve.
- A feature changed the part's shape after the import. A sketch or a plane does not.
- The part holds more than one imported STEP file.
- An item was added, removed, renamed or changed in more than a tolerance value, or the part's notes are not the file's.

Export a new STEP file to write any of those. The update never guesses at them.

## Items follow their faces

Items name faces the way features do, so they survive edits upstream. An item whose face is gone, or whose faces no longer fit it, stays in the part and says why: a diameter on a face that became flat, a tolerance whose datum does not apply. It applies again when the face comes back. Nothing is moved to another face.

Manufacturing information is part of the part's revision and not of its shape: changing it marks drawings out of date and leaves the geometry hash alone.

## Threads

A threaded hole states its thread itself (see [threaded holes](modelling.md#threaded-holes)): each hole feature with a thread lists one item, the diameter of its walls with the designation and how deep the thread goes from where the hole starts now, such as `2× M6x1-6H DEEP 12` or `M8x1-6H THRU`, named after the hole (`Hole1 thread`). Holes of one feature that a later cut left different threads list an item each (`Hole1 thread 2`). The pane says which hole states it and offers no Edit or Delete: change the thread in the hole. The diameter it measures is the drill's.

A diameter added in the pane can carry a designation too, for a threaded hole the part did not drill, such as one of an imported part.

## In STEP

Exporting a part with manufacturing information as STEP writes the items into the file as AP242 PMI, on the faces they apply to. The export reports how many items it wrote and names every item it left out with the reason. An item that does not apply is left out. So is one a STEP file cannot hold as it stands, such as a finish that is not a parameter and a value. When the writer cannot put any information on a body, such as a surface body, the file is still written and every item is named as left out.

Every kind of item goes into the file. A hole is one item: its pilot wall, its counterbore or countersink on the head's own faces with the head's sizes as the part measures them, its drill depth, and a thread's designation and usable depth. A width, a chamfer and an edge break are sizes whose faces carry their roles, so a chamfer's setback is read along the side named first. An edge break keeps the bounds it was given. A basic angle is the angle between the two faces' outward sides and is never replaced by its complement. A datum target keeps its face, point and size. A composite position frame keeps both segments in order, each with its own value, material condition and datums, and a projected zone keeps its height, direction and entry faces. A knurl and a face note are text on their face: a reader learns no pitch from a knurl.

A composite position frame requires the part to name ASME Y14.5-2018. STEP export refuses the frame by name if that standard is missing. It also refuses a composite or projected frame on a common datum such as A-B. In either case it writes no file.

In the file a slot is three dimensions (length, width, end radius), a hole that goes through carries an attribute saying so, a threaded hole's diameter carries its designation as an attribute (AP242 edition 1 has no thread entity), and each locating distance of a position tolerance is a basic dimension. A hole item's thread carries its usable depth. A finish is also drawn on its face as a callout, a leader to the face with the finish symbol and the requirement, for readers that have no surface texture entity. The file carries the AP242 validation properties too: how many items of each kind the part has, and the text of each datum and distance, so a reader can check what it read.

Importing a STEP file reads its manufacturing information onto the imported faces, as one undo step after the import. A threaded diameter keeps its designation. A size the file states as its body has it is measured by the part from then on. One it states otherwise, such as 7.95 on a bore of 8 mm, is kept as the design size; a hole's stated depths, an edge break's bounds and a file's dimensioning standard are requirements and stay as the file gives them. A knurl or a note the file puts on several faces is left out by name, since the part attaches each to one face.

The Manufacturing information pane lists what was not read, by name, with the reason. Nothing is guessed: an item the reader cannot represent in full is left out. The locating distances a file of ours holds are not read as items, since the part measures its own. The file's notes fill only what the part does not say itself.

Replacing an imported file keeps the part's own items: they follow the faces the replacement matched.

## An imported part: recognition and the interview

A STEP file from elsewhere often has geometry and no requirements. Two things help.

**Recognition** reads the part's features off its faces: round holes, groups of equal holes, round bosses and round-ended slots. For each it gives the faces that are the feature, whether a hole or a slot goes through, the faces a hole opens onto and the ones that close it, and its sizes. It is geometry and nothing else: the same on a modelled part and on an imported one, whatever the part states. A hole whose wall is a cone is called tapered, with the diameter of its narrow end. Where a face at the end of a hole or a slot could not be read, it is not known whether it goes through: the list says so, the interview asks, and no screw is put through it. Not read yet: countersinks and counterbores as one feature, pockets, steps, fillets and chamfers.

**The interview** lists the decisions the part has not taken, one at a time, each with a proposal and the reason for it. Unfold Interview in the pane. Accept takes a proposal as it stands; to answer another way, add the item with the form, and the question goes away. A decision the part has already taken is not asked. A question about a hole, boss or slot names it by its faces, so two features of one size are asked and answered apart; its id ends with those faces' names, such as `hole Ø8 size: Import1 · Face 7`. Each hole of a pattern counts on its own: a size or position on some of its holes answers for those holes, and the question asks about the rest.

| Question | Proposal | Rule |
|---|---|---|
| Material | None | No rule can tell a material from a shape |
| General tolerance | ISO 2768-mK | The medium class for lengths and class K for form |
| Datums A, B, C | Three flat faces | The largest flat face, the largest square to it, the largest square to both |
| What a lone hole through a boss is for | H7, and Ra 1.6 | A fitted hole; H7 is the first-choice hole of ISO 286, and reaming leaves about Ra 1.6 |
| What equal holes in a pattern are for | H13 | Fastener holes; H13 is the clearance class of ISO 273, medium series |
| How closely a fastener hole is located | Position, the hole less the largest screw it clears | The floating fastener rule, with the screw from the ISO 273 table |
| How closely a fitted hole is located | Position Ø0.05 | A starting value, to set from what mates with the hole |
| A boss's size and height, a slot's size and place | The measured values, no tolerance of their own | A drawing needs them; the general tolerance covers them |

The proposals come from these rules and tables only. Nothing is inferred by a language model.

## On a drawing

Make drawing imports and places the manufacturing information it can show:

| Item | Where it goes |
|---|---|
| Diameter, radius | On the round edge, in a view that looks along its axis, with the count of a pattern before it and THRU after a through hole |
| Thread | The same way, as a callout of the designation followed by THRU or the thread's depth: `4× M6x1-6H THRU`, `M8x1-6H DEEP 12` |
| Distance | Between its two ends in a view that sees both edge on, stacked outside the view |
| Slot | One callout on a round end, where the slot is seen in true shape |
| Datum, tolerance or finish of a flat face | On the line the face shows as, in the view with the fewest annotations that sees it edge on |
| Tolerance of a feature with a size | Under that size |
| The basic distances of a position tolerance | Framed dimensions from the datum's line to each feature's centre, one for each distinct distance, on the outer side of the view |

The drawing also gets a section through the hole the part holds tightest: the one with a fit, or else the narrowest tolerance. The title block names the part's material and general tolerance, and the part's other notes go in the notes block in place of the template's.

The drawing places everything itself. Stacked dimensions settle first, nearest their views; callouts and symbols then move along their leaders, or straight across or up, until no text lies over a line, another text or the frame.

Each imported annotation links to its item in the part. A thread's callout belongs to the hole that states it, so renaming the hole keeps it in place. An imported basic angle keeps the orientation authored on the part. To change a requirement on both the part and drawing, edit it on the part and rebuild the drawing. Changing a linked note's text or a linked dimension's value or fit on the sheet detaches that annotation. Formatting changes keep the link.

A full Rebuild refreshes linked items on the views that redrew. It checks the old annotation against the item's kind and attachments, then reimports items that fail those checks. For example, adding a thread designation replaces the diameter with a thread callout. Local view edits can refresh values in place. In an aligned section, the import keeps the chosen projection's leg with each attachment.

An item no view can show is not drawn somewhere it does not belong. It is listed by name with the reason, such as a height on a drawing that has only the top view.

## Drawing and files

Inspect > Drawing and files writes five files in one action: the STEP file with the part's manufacturing information, a drawing made from that information as PDF and DXF beside it, and the inspection plan as CSV and as an AS9102 first article workbook (.xlsx). The drawing has the front, top and side views and the section, and stays open in the app.

The action reports what it wrote: how many items are in the file, which are on the drawing, which the drawing could not show, any text that lies over something, and anything on the drawing that the file does not state. The last three lists are empty for a part whose items all apply. The app summary counts approximate curves once for the sheet shared by PDF and DXF.

## Inspection plan

The CSV and the workbook list the same characteristics with the same IDs. Each PMI item is a group, and each check of it is a row: one per member of a pattern, one per segment of a composite position frame, and one per basic distance that locates a position-toleranced feature from a datum. A row carries its faces, its datum order, its nominal, unit and limits, and whether it is to be inspected, is reference information (a datum, a datum target, a basic dimension or a note) or is unresolved, with the reason.

The workbook has AS9102C Forms 1, 2 and 3. Form 1 and every form heading name the part, its revision and, when given, its part number; Form 2 names the material from the part notes; Form 3 lists the characteristics with their PMI trace. Results, dispositions, approvals, serial numbers and drawing numbers stay blank: the workbook states requirements, not an inspection.

The ribbon action has no part number or revision to give, so those fields stay blank. `manufacturing_package` takes `part_number` and `revision` when the user states them, and `inspection: false` writes only the STEP, PDF and DXF files. Items left out of STEP still appear in the inspection plan. If [STEP export](#in-step) refuses the part, the package writes no files.

## Scripted commands

MCP clients and `soliddraft run` get every tool below. The assistant gets all but `pmi_remove`, `pmi_notes`, `export_3d_pdf`, `export_qif`, `pmi_stack`, `pmi_update_step` and `pmi_views`; its `pmi_answer`, `pmi_add` and `manufacturing_package` make a card the user applies (see [the assistant](assistant.md#manufacturing-information)).

| Tool | What it does |
|---|---|
| `pmi_add` | Adds one item, or replaces the item named in `replaces` |
| `pmi_remove` | Removes the named item |
| `pmi_notes` | Sets the dimensioning standard, the general tolerance, the material note and the other notes |
| `pmi_list` | Lists every item with its callout, its faces, its measured values, its nominal values in `nominal_mm` where the part states a design size, its locating distances and any problem, and the part's notes. With `face`, also how that face stands under its tolerances |
| `export_3d_pdf` | Writes the part, its saved views and each view's callouts as an interactive 3D PDF in millimetres |
| `export_qif` | Writes the part's inspection requirements as a QIF 3.0 file, with the revision when given, and lists what it left out with the reason |
| `pmi_stack` | The signed worst-case stack of named dimensions: what each adds and the total, or the reason there is none |
| `pmi_update_step` | For a part imported from a STEP file: lists the record that states each item, and with a path writes the changed tolerance values into the file's own records, or says why it cannot |
| `pmi_views` | Lists the saved views, or saves, shows or removes one: a camera and the names of the items it shows, with any the part no longer has listed as missing |
| `pmi_recognise` | Lists the features the part's faces show, each with its faces, whether it goes through or that this is not known, what it opens onto and its sizes, and the faces that could not be read |
| `pmi_interview` | Lists the open questions with their proposals and reasons |
| `pmi_answer` | Takes the proposals named in `accept`, or all of them, and sets the material when given, as one undo step |
| `manufacturing_package` | Writes `path` (.step), a drawing of the part's manufacturing information beside it as .pdf and .dxf, and the inspection plan as .csv and an AS9102 workbook (.xlsx). Takes `part_number` and `revision` for the inspection files, and `inspection: false` to leave them out. Reports what the drawing shows and what it could not, with accuracy counts in `drawing.accuracy`, and the inspection counts and unresolved characteristics in `inspection`. |

```json
{"kind": "diameter", "name": "Bore diameter", "faces": ["Cut-Extrude1 · Wall of circle 1"], "tolerance": "H7"}
```

`export_step` reports `manufacturing_information` with the items written and left out; `import_step` reports what was read.

## What is checked

`crates/soliddraft-app/tests/pmi_bracket.rs` builds the P1 bracket, adds its fourteen items, exports it, imports the file into a new part, saves, reopens and exports again, and edits the bore from 8 to 10 mm. `crates/soliddraft-app/tests/ux_pmi_panel.rs` adds the same fourteen items by hand in the app window. `crates/soliddraft-app/tests/pmi_interview.rs` imports the bracket's bare STEP file, compares what recognition finds face by face with the bracket as built, runs the interview and draws the answered part; it also checks that a pattern with items on some of its holes is asked about the others, and that a through hole and a blind hole of one diameter are answered on their own faces, by id and with Accept all. `crates/soliddraft-app/tests/pmi_assistant.rs` has the assistant, on a scripted provider, recognise the sample bracket's features, run the interview, take its proposals and the user's material from a card, add a finish the user stated and write the package from a card; the items it leaves are the ones the same answer over MCP leaves. `crates/soliddraft-app/tests/pmi_drawing.rs` writes the three files in one action and checks the drawing: four views, every item once, the six basic distances, no overlap, nothing that the file does not state, and the title block. `crates/soliddraft-app/tests/pmi_step_kinds.rs` does the same journey for the newer kinds on a plate: a counterbored, a blind and a blind tapped hole, a chamfer read from each side, an edge break, a width, a basic distance and angle, a datum target, a composite and a projected position frame, a knurl and a face note. It exports the plate, opens the file in a new part with every item on the same face and reading the same, saves, reopens and exports again, and edits the chamfer. A countersunk hole goes out on a plate of its own, comes back as the file's exact geometry with the hole on its pilot and its cone, and exports again. `crates/soliddraft-app/tests/pmi_inspection.rs` writes the package for the bracket and for a plate with a counterbored hole, a width, a basic angle, a datum target and composite and projected position frames. A quick-xml reader checks each AS9102 workbook against its CSV, the frames' own datum orders and blank results, that a composite frame on a part with no standard named stops the package before it writes anything, that with the standard named every item is in the STEP file, and that the ribbon's action writes the same bytes as the tool. `crates/soliddraft-model/tests/check-as9102.py` runs the same comparison with openpyxl on the files the tests keep. `crates/soliddraft-app/tests/pmi_qif.rs` writes the bracket's QIF file through `export_qif`, under ISO 1101 and then under ASME Y14.5-2018, and refuses a part with no items.

See [hosted manufacturing information checks](ci.md#hosted-manufacturing-information-checks) for independent STEP, 3D PDF and QIF readback.
