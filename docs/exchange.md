# Part export

SolidDraft exports B-rep parts as STEP AP242, IGES 5.3, STL, 3MF or OBJ. The code is the `soliddraft-exchange` crate. The exact export calls are `Kernel::export_step` and `Kernel::export_iges`, described in [kernel-bridge.md](kernel-bridge.md). Every export returns the file and a report of how far the file may lie from the exact part.

## Formats

| Format | Made from | The report's bound |
|---|---|---|
| STEP AP242 (`.step`, `.stp`) | the exact B-rep, written by Catallax's exporter | Catallax's proven largest distance between written and exact geometry, rounded up |
| IGES 5.3 (`.iges`, `.igs`) | supported exact B-rep definitions through Catallax; a part within a tolerance as it stands | proven whole-boundary displacement, including every face and trim; a part within a tolerance has no bound |
| STL (`.stl`, binary) | Catallax's qualified print mesh, with its native certificate header | certified model, tessellation and file-rounding bound |
| 3MF (`.3mf`, core specification) | the same qualified closed mesh | the same certified bound |
| OBJ (`.obj`, Wavefront) | the same qualified mesh, retaining face groups and normals | the same certified bound |

On the desktop, File > Export writes STEP and IGES on a thread of its own behind a window with Cancel, for a part and for an assembly. An export that can be cancelled has no limit on its work, as an edit that can be cancelled has none. The assistant's tools, the command line and the browser cannot cancel one, so there it keeps the 100,000,000-unit limit.

STEP writes exact planes, cylinders, cones, spheres, tori, lines and circles. Intersection curves that have no exact STEP form are fitted splines, and the report counts them. A ring fillet between nonparallel cylinders writes one fitted band under a certificate, and the report's `fit_mm` holds its fit to the exact definition. The status line adds that fit to the file's own bound. The certified route refuses a file over the requested tolerance, and a ring with no certificate, such as a patterned copy, writes nothing. The requested tolerance is 0.0000001 mm. If decimal rounding or spline fitting cannot meet it, the app still writes the file, reports the bound over tolerance with Catallax's warning, and shows the message as an error. The CLI writes it too and says the bound.

A part with several bodies is written to STEP as an assembly under the part's name with one component for each body, each at its place. STL, 3MF and OBJ write every body into the one file, each closed by itself. A several-body part with manufacturing information is refused as STEP, and the message says to combine the bodies first.

IGES writes supported exact solids and open shells in millimetres, including trimmed spline faces. A part with several bodies exports them without joining them. IGES face colours and numbered layers carry through from an imported file. A file that would exceed the 0.0000001 mm tolerance is not written. There is no fitted-surface or mesh fallback; STEP remains available for geometry IGES export does not cover.

A part that is exact only within a tolerance is written with its faces and edges as they stand, with hollows as hollows. The file says that its deviation is not established, and so does the report. Its resolution is the widest gap measured in the part, so the file opens again within it. A surface body that closes nothing within a tolerance has no IGES; export it as STEP.

The `iges` JSON report retains the rational similarity scale, coordinate bound, trim bound and composed boundary bound, plus the decimal and `f64` bounds rounded upward for display. It counts the solids, faces, shared edges, vertices and required export-only seams and ring vertices. MCP's `export_iges {"path":"bracket.igs"}` returns the same one-line deviation summary as `export_step`. As with other formats, a CLI batch prepares all exports before replacing any destination, so an IGES refusal leaves every destination unchanged.

Meshes use the export tolerance in the part's `settings.json`, 0.01 mm and 10 degrees by default; see [tessellation.md](tessellation.md#the-four-tolerances). The chord height is proven after rounding to the file's 32-bit coordinates. Catallax certifies the chord height only, so the report lists the angle as a control it could not guarantee.

## Meshes

A body that is not exact, an imported one or one built here such as a freeform shape, is written
to STL, 3MF, OBJ and 3D PDF from a mesh of its own faces, made as close to them as the export
tolerance asks. The report states how far it was found to stray. There is no print check for it,
since that needs an exact model.

The kernel's display mesh repeats a position on every face that meets there, so each face keeps its own normals. Catallax's meshes share edges exactly, so `mesh::weld` merges vertices whose 32-bit coordinates are bit for bit equal. That restores the shared mesh without a distance tolerance. A triangle left with a repeated vertex has no area and is dropped.

A solid whose drawing does not close has no STL, 3MF, OBJ or 3D PDF, since its mesh would have a hole: a face could not be drawn, or faces do not meet. The refusal names up to six of them, and the solid can be exported as STEP. A surface body is open by nature and keeps its STL and OBJ. The mesh report says whether the welded mesh is closed: every edge joins exactly two triangles that run it in opposite directions. 3MF requires a closed mesh, so a 3MF export of an open mesh is refused. STL and OBJ have no such rule; their reports still say whether the mesh is closed.

Binary STL headers never start with `solid` in any case, because some readers then take the file for ASCII STL. 3MF packages carry a fixed timestamp, so the same mesh always gives the same bytes.

OBJ writes the part name in an `o` record and the source face IDs in `g face_<id>` groups, following Catallax's OBJ convention. It writes the existing display mesh through the same kernel boundary as STL and 3MF, without rebuilding a Catallax mesh just to call its writer. Per-face vertices and `vn` records preserve sharp-face normals. Coordinates round-trip to the display mesh's 32-bit values, and triangles retain their outward winding. A comment records the chord height in millimetres. OBJ has no standard unit field, so the header states millimetres. Control characters in the part name become spaces to keep the name on one line. As with STL and 3MF, triangles collapsed to repeated positions are dropped.

## Terminal fields

An active lattice or gyroid exports only as binary STL, through the native field stage. The stage certifies one closed, connected surface at the feature's accuracy and minimum detail settings. Its `catallax-print-stl/1` header records the field route, exact requested accuracy, caps and proven distance bound. The `field_mesh` JSON report names the label, marks the result approximate and includes the exact requested accuracy and retained minimum detail, the composed bound, the topology verdict (closed, free of self-intersection, connected, components), mesh counts, the cell and vertex caps, the deterministic work the export used and the file SHA-256. The viewport still draws a sample of the field. STEP, IGES, OBJ and 3MF are refused while the field is active. Returning before the field restores ordinary B-rep export.

A field's mass stand-in is a separate STEP output, written only when asked for: the Mass stand-in command, the `export_stand_in` tool or `soliddraft export part.dwprt --stand-in mass.step`. It is never the field's boundary and never stands in for a refused field export. The file holds the field's source region as one massless `SHELL_BASED_SURFACE_MODEL` envelope and one or two unit-density `MANIFOLD_SOLID_BREP` proxy blocks, with no density or material metadata. Catallax first proves the field's own moments to 0.01 mm³, 0.001 mm and 0.1 mm⁵; the proxy's exact moments, and then its moments after the file's coordinate rounding, must lie inside those enclosures, or the export is refused (`stand-in.properties-not-matched`, `stand-in.exchange-not-enclosed`) before any byte is written. A field read through a subtracted operand is refused with `field.stand-in-envelope-coverage`. The `stand_in` JSON report is labelled "mass stand-in — not field boundary geometry" and carries the field enclosures, the proxy's exact moments, their exchanged bounds, the inertia residual, the body counts, the file's rounding bound, the deterministic work and the file SHA-256. The proxy's file is the same, byte for byte, as Catallax's public `catallax-stand-in/1` request answers for the field's native recipe. A consumer that sums the mass of the solids alone gets the field's mass properties; the envelope carries none. `soliddraft export --max-work <units>` runs the whole request, opening and rebuilding the part included, on one deterministic allowance, refuses with `numbers.operation-budget` and writes nothing when it runs out, and adds the work used to each `--json` line.

## Print check

Desktop mesh export opens Print check before writing a destination. It shows the
requested and reached accuracy, and the model, tessellation and file-rounding
contributions. OBJ and 3MF write each binary32 position as its exact decimal value,
so text encoding adds no further coordinate error. The qualification checks closure, vertex connections, outward orientation,
and preservation of components and cavities. Field exports show their native field verdict,
minimum detail and distance bound.

An accuracy or refinement refusal offers a button labelled with a coarser accuracy. Each
choice runs a fresh check on the same representation and leaves saved settings unchanged.
Save export writes only the accepted bytes. Cancel and refusals leave an existing
file alone. Changing or reopening the part invalidates the report. MCP mesh exports accept
an optional `accuracy_mm` for the same explicit choice and return structured `evidence`
beside the summary. They never retry with a coarser accuracy automatically.
The CLI offers the same choice with `soliddraft export part.dwprt --out part.stl
--accuracy-mm 0.04`. It reports the newly certified accuracy, keeps saved settings
unchanged. It also holds the STEP and IGES files of that export to the same distance. A refused mesh
request suggests the flag and writes none of the requested files.

Inspect > [Precision](modelling.md#precision) says in its details how many of the part's
steps the boundary model and the distance field both build. Each prefix receives a
100,000,000-unit work allowance. This is construction coverage: it does not certify sampled
surface agreement, whole-boundary agreement or print accuracy.

Qualified print geometry is cached per immutable body and export controls, separately
from display meshes. Repeated formats reuse that certificate. Changed geometry or
accuracy needs a new qualification. The desktop runs these checks off the interface thread,
the browser on a kernel worker, with the same construction and per-prefix work limits.

CLI recipe export builds the result without collecting unused replay mass or display
summaries. It retains step build counters for STEP proof sidecars. Recipe validation
and expected-error input checks still run. Opening the
input, rebuilding it and preparing every output share the same 100,000,000-unit allowance.
The STL, 3MF and OBJ files of a part with several bodies are the exception: the allowance
counts for each body, so the mesh files of 60 bodies have 60 times one.

## Refusals

A part with a feature that needs a repair, is blocked or failed is refused, so no file shows a body the part does not have. Suppressed and rolled-back features are fine; the export is the body the tree shows. A refused export writes no file. An ordinary save never refuses a file for its distance from the part. The report of a STEP or IGES file whose distance was not measured, as for a part that is approximate or within a tolerance, says so. Only `--accuracy-mm` asks for a tolerance: a STEP or IGES file that may lie farther from the part than that, or whose distance was not measured, then refuses the whole batch before any destination is created or replaced, other formats included.

## Where to export

- In the app, File > Export offers STEP AP242, IGES 5.3, STL, 3MF and OBJ. Mesh formats open Print check for review before saving. The status bar shows the saved export's report in one line.
- On the command line, `soliddraft export <part.dwprt | recipe.json> --out bracket.step --out bracket.iges --out bracket.3mf --out bracket.obj` writes each file; `--json` prints each export report. It does not measure the body for acceptance checks.

## Manufacturing information in STEP

See [manufacturing information in STEP](manufacturing-information.md#in-step) and [interactive 3D PDF export](manufacturing-information.md#the-part-as-a-3d-pdf).

## The OpenCASCADE check

Hosted CI's STEP job exports the bracket and opens its STEP in OpenCASCADE through `ci/check-step.py`. The check passes when OpenCASCADE reads one valid solid with the face count of the report and of the exact body less the report's `removed_faces`, removed counts that are whole numbers from 0 to the exact body's face and edge counts, and a volume within the reported deviation of Catallax's exact volume. A surface moved by at most `d` changes the enclosed volume by at most `area * d` to first order, so the allowance is that product, plus OpenCASCADE's own integration error estimate and the exact volume's measurement width.

OpenCASCADE and the exact-body acceptance measurements are test tools only. The application never links or runs OpenCASCADE. To capture the bracket and its measurement report locally, run `SOLIDDRAFT_STEP_PROOF_DIR=/tmp/bracket-proof cargo test -p soliddraft-exchange --test bracket step_carries_the_proven_deviation_and_the_body_faces -- --exact`, then `python3 ci/check-step.py /tmp/bracket-proof/bracket.step /tmp/bracket-proof/step-report.json`.

The `iges-export` application scenario builds the bracket through MCP, exports `.igs`, saves and reopens the part, and exports `.iges` through the CLI. It requires identical bytes, checks the rational certificate and upward-rounded bounds, then uses `ci/check-iges.py` with the CI OCP 8 binding to transfer the manifold solid directly through the base `IGESToBRep` boundary tool without healing. The reader checks validity, topology counts, millimetre units and exact analytic surface kinds. Its signed volume comparison after the certified common scale is a separate numerical diagnostic, not a volume guarantee derived from the displacement bound. The scenario also checks wrong-extension refusal and an exhausted export request over an existing file.

## STEP import

STEP import opens every body of the file as a solid first, whatever its faces are, and asks nothing. A body that is exact as the file states it is exact in the part. Any other is Tolerant: its faces meet within a distance that was measured, and its display, measurements and mass are estimates. Local tolerances are not a whole-body deviation bound. Its properties show the [largest gap between its faces](modelling.md#how-closely-the-faces-meet), and what the file states where that is less. A refused body keeps the kernel's reason in plain words.

An approximate body can be made exact on request where its proof was not carried to its end: Make exact in its properties, in the Import report and in the command list, and `make_exact` over MCP. The body is then proved with 1,000,000,000 units, off the interface thread on desktop, with Cancel. If it cannot be made exact, the message says so and the part stays as it was. The request is saved with the import, and Undo takes it back. A body whose faces do not meet exactly is not offered this, because no amount of work changes it.

File > Open on a STEP file shows its solid at once when the open part is empty, and says in one notice when it is not exact. File > Import STEP, and Open in a part with work in it, first say how many bodies the file adds. Accept imports them; Cancel leaves the part unchanged. On desktop, reading the file and building an accepted import run off the interface thread, and cancelling or closing either window stops them. In the browser, Import STEP uploads the file for the same check. Open still opens saved documents.

Default STEP imports keep each body Catallax admits independently and list refused bodies with their reasons in Import report. Admitted bodies become separate import features in one undo step. Each keeps the original bytes, their hash, admission evidence and its source selector, so reordering features cannot swap solids. Part-level limits, IGES imports and replacements remain all-or-nothing.

One reader reads the file once, new or saved, in the window, the command line and the browser alike. It makes a solid of every body first, which costs a small part of the work, and spends up to 1,000,000,000 units on proofs, 100,000,000 in the browser. A proof that runs out leaves the solid as the body. The exact build of a body that was proved, with its proven mesh, has 100,000,000 units, what any exact build has. A body whose build does not fit in them, or fails, stays as it was read. A part saved with an exact body may spend 1,000,000,000 units to have it exact again, and one saved with an approximate body does not try. Inside a caller's own allowance each step takes at most half of what is left, so drawing the body has work too. The read made for a file's first body answers for its others. A read is made again only for a caller with more to spend, and not where every body is proven already. The shares count work, not time, so every machine answers the same.

Every body is weighed the same way, on its own faces; see [Mass properties](measure.md#mass-properties). Faces and edges the file writes parallel to its last digit count as parallel, for distances and for the feature finder.

The kind of each face of a tolerant body, and the way a flat one faces, are read from the file's own statement of its surface (`crates/soliddraft-kernel-catallax/src/approximate/written.rs`), so a part with a hollow has flat faces to work on like any other. A line or circle that is swept along a direction or turned about an axis is named for the plane, cylinder, cone, sphere or torus it makes. A face that cannot be drawn does not stop the part from opening. The status bar, the Import report and the `feature` and `model_summary` replies (`not_drawn`) name it, and an assembly import lists the part.

The desktop census test opens and cancels ABC file `00000030`, a large one. Download [the ABC STEP fixture](https://concept-collection.github.io/abc-step-1000/step/00000030_ad34a3f60c4a4caa99646600_step_010.step.gz) and decompress it before running the test:

```sh
SOLIDDRAFT_CENSUS_STEP=/path/to/00000030.step cargo test -p soliddraft-app --lib \
  census_step_opens_as_solid_and_cancel_stops_its_running_admission -- --ignored --nocapture
```

Changed source bytes for a selected STEP import replace the whole file only when every solid has a verified partner; see [Replace an imported file](#replace-an-imported-file). An unmatched solid, or changed IGES source bytes for a selected solid, refuses the replacement. Import the changed file as new bodies instead.

The part file keeps the original source bytes, their SHA-256 and whether the user asked for an exact body. A file of many bodies is one feature for each, and `part.json` holds its bytes once, in `sources`, under the SHA-256 that each of those features names. For each imported body it also keeps a short record in `readings.json`, beside the features (`soliddraft-part/17`): the body's name in the file, the version of the reader and whether the body was exact, its volume once it has been weighed (opening a part does not wait for that), its bounds, its largest tolerance, and the name of each face by its number in the file. See [Opening a saved import](#opening-a-saved-import). Nothing else the reader measured is saved. Command replies leave it out and shorten what remains: a reply lists the five faces that moved furthest and at most 20 entries of anything else read from a file, with the number there were beside each shortened list as `<name>_total`. The MCP `feature` tool returns the whole record with `import_evidence: true`. `preview_import`, `pmi_list`, `import_scene` and `import_step_assembly` give every entry with `full_report: true`. Nothing ever overwrites the source file. STEP export reports whether the result is certified or tolerant; tolerant output carries no whole-body certificate.

### Opening a saved import

A saved import is always built again from the bytes the part holds, by the reader this version has. The digest must match those bytes, or the part is refused as damaged. Nothing else about the import can refuse the part.

- A body that was exact is made exact again where it can be, and is otherwise kept as it was read. A body that was approximate stays so.
- When another version of the reader made the body, SolidDraft says that it read the file again. The note shows when the part opens, in the import report and as `import_note` in the `model_summary` and `feature` replies.
- The new body is compared with the saved volume and bounds. Each surface lies within its tolerance and its measuring distance (0.01 mm) of the true one. An extent may move by the sum of the two bodies' distances, and a volume by that sum times the surface area. A tolerance large enough to take up the whole body (its volume is no more than its area times the tolerance) allows nothing. A volume that can no longer be measured is a difference, and the part keeps the saved one. Within those limits the note says to what distance the bodies match. Past them the part still opens, and the note becomes a warning that says what changed.
- Every imported face is known by its number in the file, whichever reader made the body. The first reading names the faces in number order, `Face 1`, `Face 2` and so on, and the part keeps which number has which name. A later reader that finds more faces gives the new ones new names, and one that finds fewer leaves theirs unused, so no name moves to another face.
- A reader may have a name for a surface that the saved part's reader had none for, as for a cylinder written as a swept circle. A reference from the saved part then fits the kind the file states for its face. Every other reference keeps the strict check: a face that has become another kind asks for repair, one of no named kind included.
- The record is not part of the feature. Configurations and undo neither copy nor compare it, and each finds the record of the definition it restores.

A part saved before `soliddraft-part/17` holds all the reader's measurements. They are ignored, except for whether the body was exact and how its reader numbered the faces: by their numbers in the file, or for some bodies by their place in the file's order, counted 1, 2, 3 or sorted as text (1, 10, 11, 2). SolidDraft works out that order again and moves each name to the face's own number, so references in the part, in drawings and in assemblies keep their faces. This happens once, when the part opens. Unless the same reader numbered the faces by their own numbers, it also checks where each reference in the part lay when it was made. If one was taken from another face than the order gives it, only the names a reference confirms are kept, and the other references ask for their face again.

SolidDraft 0.11.2 could save a part that it could not open again, when a configuration was added to an import before the part was first reopened. Such parts open now, with nothing lost.

Further features are available where Catallax supports the imported body. Certified imports support fillet, chamfer, extrude, cut, hole, shell, pattern, mirror and draft. Their faces keep their `Import1 · Face N` names through those features, save and reopen. A tolerant body is not cast to an exact solid to enable an unsupported feature. It exports STL, 3MF, OBJ and 3D PDF from a mesh of its own: the display's triangles, with each side that leaves its face halved and carried back onto it until the mesh is within the chord height asked for (`crates/soliddraft-kernel-catallax/src/approximate/mesh.rs`). The report states the greatest distance found at the corners, side middles and inner points of every triangle, which is no proven bound. Where that misses the chord height asked for, as at a vertex written off its faces that cannot be carried onto them, the report gives both figures. A healed body is meshed by Catallax to its checked model. The part is measured and read for holes, bosses, slots, pockets and channels from its own faces, set in the frame most of them run along. It takes holes, cuts, bosses, circular fillets, chamfers, walls, offsets, patterns and mirrors like any other part, one after another, with its names and colours, and stays tolerant. An exact import, from STEP or IGES, takes the same way for a step that has no exact construction, and is tolerant from there on. A refusal that judges the shape stands on every part, wherever it came from: a result that touches itself, or a round or bevel that does not fit beside its edge. Other features are refused with what works instead, until Catallax can [go on from such a body](needs-catallax.md#features-on-bodies-within-a-tolerance). Lattice and Gyroid are available when Catallax can build a field from the imported geometry. The viewport draws a sample of the field. Export bounds the clipped field at the requested accuracy before writing STL. The `import-features` scenario replays the certified steps over MCP.

Selecting the import shows its record. It describes the import only, so later features are not covered. Output error belongs to each export.

MCP clients use `preview_import {"path":"source.step"}` to read the preview, then pass its token to `import_step {"path":"source.step","preview_token":"<token>"}`. The token binds the source digest, so a changed file requires another preview. `make_exact {"feature":"Import1"}` makes an approximate body exact where that is possible.

The focused rollout check is `CARGO_BUILD_JOBS=3 cargo test -p soliddraft-app --test suite step_import_rollout:: -- --test-threads=1`. Set `SOLIDDRAFT_STEP_IMPORT_PROOF_DIR` to keep its source files, saved parts, display screenshots, measured f32 mesh bounds and checked export reports outside the checkout. The test uses the real import dialog and renderer. It does not independently validate the export in another CAD application; the `import-block` scenario does.

## STEP assemblies

Opening a STEP file that holds an assembly makes a SolidDraft assembly. The code is `soliddraft_assembly::step`; Catallax splits the file into one single-part STEP file for each distinct part and places them, and writes the same structure back.

**Opening.** File > Open, File > Import STEP, dropping the file on the window, `soliddraft asm import <file.dwasm> <file.step>` and the MCP tool `import_step_assembly {path, out, replace}` all make the assembly. A file of one part opens as a part (see [STEP import](#step-import)), and so does a file of several products with nothing that places them, or of one part that an assembly holds once, unturned and unmoved.

- Each distinct part becomes one `.dwprt` holding its own STEP file, imported as any part is. Each sub-assembly becomes a `.dwasm`, and each occurrence a component with the instance's name and placement. Components get no mates: they stay where the file puts them until you move or mate them.
- The product name names the file (cut to 120 bytes, with `_` before a name Windows keeps for a device), the product id is the part's "Part number" property, and the part's colour is its appearance. A sub-assembly's product id is kept in its `import.json`.
- A part that cannot be read is left out and named in the status line and the Import report. A mirrored copy arrives as its own mirrored part that names the part it mirrors, and a scaled copy as its own part at its true size; both keep the occurrence's name, place and colour. The rest opens.
- In the window the assembly shows at once, unsaved, and nothing is asked or written. Its parts are held in memory, where every command finds them: they are moved, hidden, mated, cut, checked, edited in context and exported like saved ones. The first save asks for one place and writes the assembly there with its files in a new `<name>.parts` folder beside it (`AssemblyDocument::save_with_members`). A save that fails leaves nothing. The browser downloads the same files as one zip, and File > Open takes that zip back. An assembly that has parts and no file yet counts as unsaved (`AssemblyDocument::is_unsaved`): closing it, opening another in its place, New assembly and closing the window or the page ask first. No recovery copy of an assembly is kept, so a crash loses it; the STEP file is untouched.
- Whatever deserves a word is said in one notice over the view: parts that are not exact, a part that came in as surfaces, something left out, and, for a saved assembly, a file that is missing. It covers nothing that has to be answered, and OK puts it away. A file is known again by the hash of what is in it (the `files_told` setting), so its notice does not come back.
- The command line and the MCP tool write at once instead, to the assembly they are given. Nothing else is replaced, and an import that fails leaves nothing. The command line replaces an existing assembly only with `--replace`, the MCP tool only with `replace: true`.
- The desktop reads the file and builds the parts off the interface thread, the browser on its kernel worker, both with progress and Cancel.

**Saving as STEP.** File > Export > Export STEP AP242 on an assembly, `soliddraft asm export <file.dwasm> out.step` and `assembly_export_step {path}` write one AP242 file with one copy of each part and of each distinct sub-assembly arrangement. A part that is still exactly its import (every body of the file, each once, and nothing added) in its file's colour is written from the part's own STEP file; any other part is exported as a part is. A part with several bodies is written as a sub-assembly of its bodies under the part's name; one that also has manufacturing information is named and left out. Suppressed occurrences are left out, hidden ones are written and pattern members are written as occurrences. Copies of one part in different colours are written in the part's own colour. A part number is the one of the configuration placed. File > Export rebuilds and writes on a thread of its own, with progress and Cancel.

**Names.** A part or assembly still in the file its import wrote keeps the product name and id the STEP file gave it; an assembly also keeps them while its file has that name. Saved under another name, it is exported under the file's name. The file has no [precision report](#step-precision-reports).

PMI that belongs to an assembly is read with the assembly, by the reader and writer that read a part's: notes, sizes, distances, datums and tolerances that the file ties to the assembly's own product, on faces of the parts it places. It is listed with the assembly, kept on save and written back to STEP on that product. An item the reader cannot take is named in the Import report. The export names what it cannot write, such as an item whose face is no longer in the written parts or a dimension the file states no value for, and writes the file with the rest. Configurations, tessellated STEP and assemblies whose parts are in other files are not read.

## Import report

File > Import report lists every STEP, IGES and mesh file imported into the part: what each opened as and why. Solid identifies an exact result, and Solid, repaired one of an IGES file whose faces were moved to meet; Tolerant identifies local fits within local tolerances. A surface body holds open faces with no volume or mass. A surface beside the solids of a file opens as one of its own, whichever reader takes the file. A face that a body could not take is counted in the report. A refusal is listed with its plain-words reason and no tree row. A cancelled import is not a refusal. Suppressed or rolled-back imports are not evaluated. Show in tree selects an import, and Replace file reviews a new source for it.

The report opens only when asked for. An import that is not exact, or a refusal, produces a notice above the status bar with a link to the report. An exact import says only that it was imported. A refusal closes the import dialog, since answering it again cannot help. A new import is fitted in the view, however small.

## Replace an imported file

In the Edit Suite frame, select an imported feature and choose Replace file in its
properties or right-click menu. The same import dialog shows what the replacement
changes. Cancel or a refused replacement leaves the part unchanged. Acceptance
keeps the feature's identity and name, replaces its saved source
and rebuilds later features. Undo restores the previous source and references.

An unchanged source keeps its references. A changed STEP file is matched to the old
one by Catallax, by complete face definitions, never by entity numbers or order. A changed
mesh is matched by the exact boundary of each flat face, whatever order its triangles come in
or however they divide the face. A mesh and a STEP file state no face alike, so there every
match is by shape. Each
face of the new file with exactly one verified partner keeps that face's name, so every
reference to it follows: sketches on it, features that cut, fillet or chamfer its edges,
appearances, tracked measurements, mates and drawing views and dimensions, in this part
and in other documents. A file whose entity numbers alone changed therefore keeps every
reference. New faces get numbers after every face the import has had, so no new face
takes a number an old reference names.

A face that moved or changed size has no exact partner, and neither has any face whose
boundary touches it. Planes, and cylinders and spheres whose radius the kernel reads,
follow by shape instead. A candidate face of the new file has the same surface type; a
plane faces the same way, or a cylinder's axis lies parallel, within 1 degree; a
cylinder or sphere has the same radius and material side; every neighbour already paired
is still a neighbour; and its centroid lies within a quarter of the old body's diagonal.
A pair is made only when each face is the other's clear nearest among all faces eligible
for it: the only one, or less than half as far as the next. Two holes that could swap
places therefore stay unpaired, and their references are listed for repair. Pairs found
this way constrain the next round, until no more are found. Other surfaces follow only
by an exact match.

A reference to a face with no partner either way is not redirected. The review lists
each one by name, with the feature, appearance or measurement that holds it, before
Accept, references to copies and walls made from such a face included, and so does `preview_import` under `needs_repair`. After Accept those features
ask for repair, and everything else keeps building.

All imports of the old file move to the new file together, as one undo step. A STEP
file whose bodies select solids of one source file is replaced only when every solid has
a verified partner, which Catallax gives only when all of its faces are unchanged;
otherwise the replacement is refused and nothing changes. The match is made when the replacement is previewed; if the
part changes before Accept, Accept refuses and the replacement must be previewed again.

For an import of a single solid, a file that cannot be matched still replaces the
source, and the dialog says why: changed source bytes then give the import new
reference names, so existing face and edge references ask for repair. For imports
that select solids of one file, the replacement is refused and nothing changes.
Exports remain unavailable while a feature needs repair.

MCP clients preview with `feature` naming the import, then call `replace_import`
with the same `feature`, `path`, `format` and preview token.

## Closed mesh solids

In the Edit Suite frame, File > Import mesh solid accepts binary STL, ASCII STL and
OBJ. Coordinates are millimetres. The mesh must bound one solid, with at most
200,000 triangles. The kernel checks closed edges, consistent outward winding,
nonzero triangle areas and crossings without adding a tolerance or repairing the
mesh. Open, crossing, reversed or unreadable meshes receive plain messages before
the part changes.

Accept saves the source bytes and digest as an import feature and builds an exact
polyhedral solid with coplanar triangles merged into planar faces. The solid has
volume and mass properties and can be saved, reopened and exported. Each planar face has a
name that lasts, after its first triangle in the file, so sketches, holes, fillets, colours
and mates can use it. Import scene continues to load reference meshes into assemblies.

Every triangle that is a face of its own takes about 24 kB of memory while the part is open, so
200,000 of them take about 5 GB. Saving opens the written file once more to check it, which
takes as much again while it runs.

MCP clients use `preview_import` with `format: "mesh"`, then `import_mesh` with
the same path and preview token.

## IGES import

File > Import IGES reads `.igs` and `.iges` files through the same dialog as
STEP. Accept imports a supported closed solid and saves the unchanged source,
its format, digest and record. Cancel leaves the part unchanged.
A solid whose edges miss its faces by a little opens within a tolerance, as one of
a STEP file does, and a solid with a hollow keeps it. A file with a face that
cannot be opened is refused.
The command is hidden while a sketch is open in both internal frame choices.

Reopening uses the saved format even if the source filename has a different
extension. Older import features without a format field keep using STEP.
Catallax refusals appear as plain messages. For example, an unsupported transform
explains that importing it would change the shape. Files that need repair records
the app cannot retain are refused before their certificates can be lost.

MCP clients call `preview_import {"path":"source.igs","format":"iges"}`, then
`import_iges {"path":"source.igs","preview_token":"<token>"}`. The token binds
the source format as well as its bytes.

A transform whose sines and cosines were rounded when the file was written is read
as the turn it stands for. One that stretches the shape is refused.

The `iges-import` scenario uses an OpenCASCADE fixture from Catallax's corpus. It
checks the box's 30 mm³ volume, saved repair record and fresh-process reopen, and
a sphere refused because its transform stretches it. The `iges_import` app test
drives Cancel and Accept, renders the imported body, reopens it, checks refusal
leaves the part unchanged, opens the unstretched sphere, and checks the command is
hidden while sketching in both frames. This coverage does not promise all IGES surface and transform types.

## Scene import

File > Import scene, in a part's or an assembly's tab, opens an OpenUSD file from NVIDIA Omniverse or elsewhere (`.usd`, `.usda`, `.usdc`, `.usdz`), a glTF file (`.glb`, `.gltf`), a URDF robot, an OBJ file or an STL file as an assembly. This covers what [sand3d](https://github.com/Sandflow-ai/sand3d) exports. The import reads the file's tree, names, units, up axis, transforms, materials, textures and joints where the format carries them. Every mesh arrives as a mesh reference body. Measure, mass properties, mates and drawing projection refuse one, because it has no exact solid; [Convert to solid](assemblies.md#convert-to-solid) makes it a part. A USD `BrepArray` solid arrives as a part. The code is the `soliddraft-scene` crate; the app module is `crates/soliddraft-app/src/scene_import.rs`.

The import asks for the source file and shows the assembly unsaved, as [a STEP assembly](#step-assemblies) shows; its first save writes the files. The command line and MCP name the assembly to write instead. Beside it goes a folder of the same name ending in `.parts`, holding one `.dwmsh` mesh reference per distinct mesh, one part per USD solid and one sub-assembly per group in the file. The desktop reads on a thread of its own, behind a window with Cancel. The command line and MCP replace files of the same names. The status bar says how many bodies and joints came in and in what units.

| Format | Tree | Units and up axis | Materials and textures | Joints |
|---|---|---|---|---|
| OpenUSD | the composed stage under the default prim, with references, payloads, variants and instances resolved | the root layer's `metersPerUnit` and `upAxis`, or USD's fallbacks of centimetres and Y up | UsdPreviewSurface with UsdUVTexture, and OmniPBR; face subsets | UsdPhysics revolute, prismatic, fixed, spherical and planar D6 joints |
| glTF | the default scene's nodes; a mesh of several primitives gives a child per primitive | metres, Y up | metallic-roughness factors, emissive, and the base colour, metallic-roughness, normal, occlusion and emissive textures | sand3d's `s3d_joint` node extras |
| URDF | the links nested by their joints, the root link merged into the robot, each visual a child of its link | metres, Z up | `<material>` colours and textures, the robot's named ones included, else the mesh's MTL | every joint, with limits and mimics |
| OBJ | one child per object | a header comment such as sand3d's "metres, Y up" or SolidDraft's "millimetres", else millimetres and Y up | MTL `Kd`, `d`, `Ke`, `Pr`, `Pm` and the `map_Kd`, `map_d`, `map_Pr`, `map_Pm`, `map_Ke` and normal maps | none |
| STL | one body | a header such as sand3d's "metres, Z up", else millimetres and Z up | none | none |

The import converts every frame, point, normal and joint to millimetres with Z up once, as it reads the file. Y up becomes Z up by turning +Y onto +Z and +Z onto -Y. When a file names no units or names them wrongly, `units` (m, cm, mm or in) and `up` (y or z) override what the file says; the import record then says the choice came from the caller.

Assembly placements are rigid. The import splits each node's frame in the root's into its rigid part, by polar decomposition, and the rest. The rigid part places the component. The rest, a scale, shear or mirror, is baked into the mesh, and a mirrored mesh keeps its outward winding. A tree of rigid frames keeps every frame exactly as the file has it. glTF files that scale metres down to millimetres at the root, as sand3d's do, arrive at true size. One mesh placed several times with the same baked residual is one mesh reference. OpenUSD and OBJ polygons are cut into triangles by ear clipping in each polygon's own plane, so a concave face keeps its notch and every triangle keeps the face's winding. A polygon that crosses itself or has no area has no right cut: it is fanned from its first corner, and the record's notes say so.

A group becomes a sub-assembly named after it, and a body a component named after its node. A node with both a mesh and children, such as a glTF node or URDF link, holds its own mesh as a component of the same name inside its sub-assembly. Scopes and transforms with no mesh beneath them, such as USD's `Looks` and `Joints`, are left out. A USD prim marked invisible arrives as a hidden component, which hides everything below it; an invisible default prim hides every component of the assembly, and USD guide geometry is left out.

### Materials and textures

A material becomes the assembly's colour on the component (see [assemblies.md](assemblies.md#colours)). A mesh with a texture, or with several materials, also keeps them in its mesh reference: the materials, a texture coordinate per vertex and the image files as they were (see [assemblies.md](assemblies.md#mesh-references)). The viewer draws no texture maps. It shows a PNG or JPEG texture by its average colour, metallic or roughness, and opacity by the material's constant value alone, which the record says for an opacity map. It colours a mesh of several materials a face group at a time. A WebP or KTX2 image is kept and its material shown by its constant factors, which the record says. Exporting the assembly writes them again ([assemblies.md](assemblies.md#robotics-export)).

A material's textures share one set of texture coordinates and one transform. A texture placed differently is left out, and the record names its material. A texture is kept only when its bytes are an image (PNG, JPEG, WebP, KTX2, EXR, BMP, TIFF or TGA). Look data that cannot be read (a damaged embedded image, texture coordinates that are not numbers) is left out and named, and the file still opens.

An OmniPBR material's roughness and metallic maps count by their influence, as in NVIDIA's OmniPBR.mdl: 0, the default, leaves the constant and the record names the map. The influence becomes the map's factor, and a constant that a partly weighted map would mix with is named as not imported. An MTL `map_Bump` or `bump` map is read as a normal map, which is how Blender writes one, and the record names the materials.

### Files in the folder

A scene file reads only files in its own folder and the folders below it, symbolic links followed. A glTF buffer outside it refuses the import. Any other file outside it (a texture, a material library, a mesh, a USD reference, payload or sublayer) is left out and named in the record. A USD file opened through a symbolic link is read where the link leads; the files it names are still held to the link's folder.

A URDF may also read from the ROS package it is in (the nearest folder above it with a `package.xml`), from a package a `package://` name points to (a folder with a `package.xml`, where the folder or the package is of that name), and, when the URDF is in a folder named `urdf`, from the `meshes` and `materials` folders beside it. Meshes, their MTL files and textures follow the same rule, and the record names the files read from outside the URDF's folder.

A missing file is named with the prim that asked for it. USD references or sublayers that form a loop are followed once, and the record says where the loop is.

### What is left out

The record's notes name what the import leaves out, and File > Import report lists them while the imported assembly is open.

USD is read at the stage's start time code, which is the default value wherever an attribute has no time samples; an animated stage says so in the record. The table says what the reader does with each UsdGeom attribute it meets. Whatever it cannot bring in faithfully, it leaves out or shows plainly, and says so in the record's notes.

| USD | Import |
|---|---|
| `points`, `faceVertexCounts`, `faceVertexIndices` | read; each polygon cut by ear clipping |
| `orientation` | `leftHanded` turns the winding; authored normals keep their direction |
| `normals`, `primvars:normals` | read, indexed or not, per vertex, face, corner or constant |
| `holeIndices` | hole faces are not drawn; a mesh that is all holes is left out |
| `subdivisionScheme` | `none` and `bilinear` are the polygons. `catmullClark`, USD's default when a mesh names none, and `loop` are subdivided with their creases, corners and `interpolateBoundary`, and the points are put on the limit surface; the record names the meshes that took the default. A mesh that cannot be subdivided, such as one with three faces on an edge, stays as its control polygons and is named. A closed `catmullClark` surface with no crease keeps its cage, and Convert to solid gives it a [freeform part](assemblies.md#convert-to-solid) |
| `GeomSubset` materials | each face takes its subset's material |
| `primvars:st` and `UsdPrimvarReader`, `UsdTransform2d` | texture coordinates, baked with the transform |
| `BrepArray`, `PrelimBrep`, `UsdSolidBrepArray` | each solid becomes a part, with its material and its face subsets' colours; one that is no closed solid, or whose frame stretches, shears or mirrors it, is left out and named with the reason. A prim of one B-rep, as NVIDIA's [usd-brep](https://github.com/NVIDIA-Omniverse/usd-brep) writes it, is read too |
| `primvars:displayColor`, `displayOpacity` | a constant colour is the body's colour when no material it can read is bound; other interpolations give a note |
| materials | UsdPreviewSurface and OmniPBR with their textures; any other surface gives a note, as do an input fed by another shader and the inputs not read (`opacityThreshold`, `clearcoat`, `specularColor`, `ior`, `displacement`, OmniPBR opacity and emission) |
| root prims beside the default prim | left out, named, except a material library |
| `visibility` | `invisible` hides the component and everything below it, the default prim's included |
| `purpose` | `default` and `render` come in; `guide` is left out, `proxy` too with a note |
| `xformOpOrder` and its ops, `!resetXformStack!` | composed by the `openusd` crate |
| `active`, `class`, undefined `over` | left out, as on the stage |
| `instanceable` | read through the prototype; instances share one mesh reference |
| `PointInstancer` | left out with its prototypes, with a note |
| `Cube`, `Sphere`, `Cylinder` | meshed from their size, radius, height and axis |
| `Cone`, `Capsule`, `Plane`, curves, points, NURBS, `TetMesh` and any other prim type | left out, named |
| `SkelRoot` | its meshes come in at their rest pose, with a note |
| cameras, lights, `PhysicsScene` | left out, named |
| `metersPerUnit`, `upAxis` | read from the root layer, else USD's fallbacks of centimetres and Y up |

The other readers follow the same rule.

| Format | Read | Left out, with a note | Refused |
|---|---|---|---|
| glTF | the default scene's nodes and their transforms; triangles, strips and fans; normals and texture coordinates; morph targets at the node's weights, else the mesh's; metallic-roughness materials and their textures, with alpha only for `BLEND` materials; sparse accessors; quantised attributes (`KHR_mesh_quantization`); Draco (`KHR_draco_mesh_compression`) and meshopt (`EXT_` and `KHR_meshopt_compression`); `KHR_texture_transform`; sand3d's `s3d_joint` extras | Draco data that a file only uses and that does not decode (the plain data beside it is read), `MASK` cut-outs (shown opaque) and `BLEND` texture alpha in the viewer, naming each mesh; other scenes, cameras, lights, points and lines, primitives with no positions, vertex colours, skins (shown at rest), animations, `EXT_mesh_gpu_instancing` instances, other extensions | a file that requires an extension the reader does not know |
| OBJ | objects and groups, polygons by ear clipping, normals, texture coordinates, the MTL materials and maps | lines and points, free-form curves and surfaces, vertex colours, a missing or broken MTL file, other MTL settings (`Ka`, `Ks`, `Ns`, `Ni`, `illum`, `Tr` without `d` and the like) | - |
| STL | binary and ASCII, every solid of an ASCII file as its own body, a header's units and up axis | colours in a binary file's attribute bytes or a `COLOR=` header, facet normals that disagree with the winding (the winding is kept) | - |
| URDF | links nested by their joints, visual origins and scales, OBJ and STL meshes, box, cylinder and sphere, materials, their colours and textures, joints with limits and mimics | collision geometry, inertia, transmissions and simulator tags, capsules (shown as cylinders), a visual whose mesh is missing or in another format such as COLLADA | a xacro file, which must be expanded first |

The root assembly keeps the import record in `import.json`, outside both hashes. It holds the source file's name, format, size and SHA-256, the units and up axis and where each came from (the file, the format's rules, a header comment, a default, a fallback or the caller), the box around every body, and every node's name, path in the file and occurrence path. It also holds the materials, the meshes written and the notes on what was left out. Each joint is recorded in assembly terms: its kind, the occurrence paths of the parent and the child, its origin and rotation in the parent's assembly frame, its axis, and its limits in millimetres or degrees. A USD joint that names no `physics:body0` is anchored to the stage's world frame: its parent is the root, but the root's own placement does not move it. Joints are recorded and not turned into mates: assembly mates need exact faces. Nothing holds or moves the parts until they are mated, and a robot export writes them as one rigid link. The status line and the import report say how many joints that is and name them.

MCP clients call `import_scene {"path":"washer.glb","out":"washer.dwasm"}`, with `units` and `up` when needed. The reply holds the status line, the import record and the opened assembly's summary, whose occurrences carry their names and kind `mesh`.

The `scene-import` application scenario imports the sand3d bracket as `.usda`, `.glb`, `.urdf`, `.obj` and `.stl`, the sand3d washer as `.usda`, `.glb` and `.urdf`, and NVIDIA's SimReady cardboard box as binary `.usd`. It checks each tree, its names, scale and orientation against the source, and the transforms, colours and joints where the file has them. It saves and reopens the washer in a fresh process. The fixtures and their licences are in `ci/fixtures/scene-import`. `cargo test -p soliddraft-scene` runs the same files through the reader alone, and checks that the washer's three formats agree on every part's box and every joint's axis. `cargo test -p soliddraft-app --test suite scene_import_app::` imports the washer from GLB and the box from USD in the rendered window; set `SOLIDDRAFT_SCENE_IMPORT_PROOF_DIR` to keep its frames.

## Scan references and fitted parts

File > Import scan reference reads STL and OBJ coordinates in millimetres. Review
shows the point and triangle counts, open edges, reversed edge pairs and
nonmanifold edges. Accept stores the unchanged source with the part as `Scan1`.
A reference has no inside, mass or volume. Holes, crossing or reversed triangles,
degenerate triangles and isolated OBJ points stay as supplied. The limits are
200,000 triangles and 1,000,000 points.

Open Scan workspace from File or the command palette. Fit scan to part runs in
the background and offers a review before it changes the part. It needs at least
100 points and an empty solid history. The supported family is block stock with
bosses, bores and convex rounds on stock edges. Unsupported regions and surfaces
are listed explicitly, including their sample counts. Free-form regions are reported as unexplained.

The review shows maximum, RMS, 95th percentile and sample count in both
directions. Scan to part measures the supplied samples against the fitted
boundary. Part to scan also exposes gaps in the scan. Switch between their
colour maps in the viewport; the legend is in millimetres. These are sampled
distances, not bounds on the whole scanned surface. The display mesh's chord
bound is shown separately. The viewport draws up to 30,000 evenly spaced map
points from the selected map. Both complete maps stay in the saved part.
Scan-to-part statistics also include triangle-interior probes. The scan map
contains the input fitting points and does not retain those additional probes.

Accept fitted part keeps the scan and its maps and rebuilds the saved native
recipe as a solid. The statistics and maps describe that one fit, so they are kept in
`readings.json`, beside the features and outside the part's revision. Later solid features and checked exports use that solid.
Reopening replays the accepted definitions without fitting again. Undo removes
the fit and restores the reference. Cancel, a refused fit or a part changed
during fitting leaves the original part unchanged.

The `scan_workspace` application test drives reference review, cancellation,
acceptance, a fitting refusal, both maps, fit acceptance, save/reopen, downstream
editing and STEP export through the real application and renderer.

## STEP precision reports

Every STEP file written by the app or `soliddraft export` has two adjacent reports:
`part.step.precision.txt` for reading and `part.step.precision.json` for tools. The
suffix preserves the full filename, including `.stp`. Browser exports download all three
files. A report write failure prevents publication of the new STEP file. Earlier versions
named the reports `part.step.proof.txt` and `part.step.proof.json`;
`soliddraft_exchange::proof::read_report` still reads those.

The JSON format is `soliddraft-precision/1`; reports in the earlier
`soliddraft-proof/1` format still read. It records the STEP bytes' SHA-256, the
export deviation certificate, and each feature's name, id, model answer kind,
model bound, independent display bound, and work used. Suppressed features and
features below the rollback bar are inactive and contribute no geometry.

Work counts cover the original retained feature build, including its geometry
queries. They exclude rendering and STEP export. Cache reuse, undo and renaming
keep the count with that build. A null count means the backend or input did not
record it. Raw recipe exports list the contributing operation tags and their build work, excluding replay summary queries.

Pending, refused and model-bounded answers cannot export. Finish or cancel a live
feature, sketch or dimension preview first. A measured display bound does not
certify geometry. When the exact model has independent proof, STEP export uses
that model and includes the display evidence separately in the report.

Reports are written before the STEP file, with an atomic write for each desktop
file. A later write failure can leave reports for bytes that were not published;
compare their SHA-256 with the STEP file before relying on them.
