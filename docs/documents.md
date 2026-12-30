# Documents and references

Parts, assemblies and drawings are separate files. A drawing or an assembly
references the parts it shows, by id. This page is the schema of those files and the rules
for following a reference. The code is `crates/soliddraft-document`; the part and drawing
crates write their files through it.

## Kinds and file names

| Kind | Saved as | Also opens | Truth entry | Format |
|---|---|---|---|---|
| Part | `.dwprt` | `.dwpart` | `part.json` | [`soliddraft-part/2` through `/8`](modelling.md#native-files) |
| Assembly | `.dwasm` | | `assembly.json` | [`soliddraft-assembly/1` through `/8`, `/10` to `/12`](assemblies.md#assemblyjson) |
| Drawing | `.dwdrw` | `.dwdrawing` | `drawing.json` | `soliddraft-drawing/3` through `/6` |
| Mesh reference | `.dwmsh` | | `mesh.json` | `soliddraft-mesh/1` |

Drawing format 3 carries hole tables, chamfer angles, four-anchor centrelines, weld
symbols and thread sources. Format 2 drawings still open and save as format 3. A drawing
with a [flat pattern view](modelling.md#flat-pattern-on-a-drawing) is format 4, and one with
a wireframe view or a section that draws only its cut faces is format 5. One with a note at a
place on a face or beside an edge is format 6, as is any drawing of a recipe. Older versions
refuse these as newer; other drawings stay format 3.

A file under an old extension opens, and saving it writes the current name beside it. The
old file stays where it was. Assemblies and mesh references are described in
[assemblies.md](assemblies.md). Scene import writes mesh references
([exchange.md](exchange.md#scene-import)).

Files with `draftwell-document`, `draftwell-part`, `draftwell-assembly` or
`draftwell-drawing` format prefixes still open. Saving writes the SolidDraft prefixes
and keeps the document id and revision. Document settings also accept the earlier
`draftwell-settings/1` tag.

## Names

A document is called by the name of its file. Tabs, trees, drawing title blocks, bills of
materials, exports, Pack and Go and the assistant's part list all read that one name, on the
desktop and in the browser.

- A save writes the name it used into the manifest's `called`, with the size a standard part
  states (`{ "name": "Plain washer", "size": "M8" }`). While the file keeps that name, the
  part is called by both: "Plain washer M8".
- A number in brackets after that name is not part of it. A browser that saves the same file
  twice writes "Bracket (2).dwprt", or in Firefox "Bracket(2).dwprt", and the part is still
  "Bracket". Saving it again where it
  is keeps the name; a file the user names "Bracket (2)" is called that.
- A file under any other name is called by that name. Files written before `called` existed
  are called by their file names.
- A document that has no file yet keeps the name it was made with, such as "Part1" or
  "Assembly1". A drawing with no file is called as its model's file, which is the name the
  save dialog proposes.
- A part's manifest keeps its `called` whoever writes the file again: an assembly cut, Pack
  and Go, an autosave. An assembly's and a drawing's writers do the same.
- A component's name, and a standard part's size in it, come from the revision the
  assembly pins, never from a later one in the file.
- An instance in an assembly is called by its document's name and its number, "bolt<2>".
  A copy keeps its number for life: it takes the next one no copy of its part ever had there,
  and deleting, reordering or replacing another renumbers nothing. A replaced component is
  a copy of the new part and takes that part's next number. The numbers are kept in the
  assembly's `numbers.json`, outside its revision; an older assembly gets them when it is
  opened. A name stored on an instance stays until the user changes it, through a Replace
  too.
- Mates, explode steps, motion, in-context references, simulator values and drawing
  balloons hold ids and occurrence paths, never names. An in-context reference is out of
  date only when its geometry is: a name that changed rewrites nothing.
- A new drawing's title is its model's name and follows it until the user types another.
  It changes with the views: while the views wait for Rebuild, so does the title.

## Damaged and newer files

A file that is truncated, is not an archive, has an entry that does not parse or is missing one is refused with an error that says the file is damaged. A file from a newer SolidDraft (a newer envelope, a format major version this build does not read, a required section it does not know) or of another kind is refused with an error that says so. A truth entry with no format tag says that it has none. Nothing that refuses a file writes to it, replaces it or leaves a stray file beside it; the tests are in `crates/soliddraft-cli/tests/damaged_files.rs` (see [ci.md](ci.md)).

## The envelope

Every document file is a zip whose first entry is `manifest.json`:

```json
{
  "envelope": "soliddraft-document/1",
  "id": "3f0c2a4e-7b1d-4c55-9a0e-2d6f8e1b9c47",
  "kind": "part",
  "format": "soliddraft-part/2",
  "writer": "soliddraft 0.1.0",
  "called": { "name": "Bracket" },
  "kernel": "smlib c9c5979",
  "semantic_hash": "blake3:...",
  "geometry_hash": "blake3:...",
  "sections": [
    { "name": "part.json", "required": true }
  ],
  "references": []
}
```

- `id` is a random UUID (version 4) minted when the document is created. Renaming or moving
  the file keeps it. Saving under another name in the app keeps it too; only Save as copy
  mints a new one (`soliddraft_model::Document::new_identity`). The id is not the file name
  and not the part's name.
- `format` is the truth entry's format. Its major version is the number after the slash. A
  reader refuses a major version it does not know.
- `called` is what the document is called (see [Names](#names)). It is outside both hashes,
  and a reader that does not know it drops it.
- `kernel` names the backend whose results the caches hold. Opening never depends on it.
- `sections` lists every entry, or every entry under a folder when the name ends in `/`. A
  reader refuses a file with a required section it does not know, because it would damage
  it. It drops optional sections it does not know, such as a newer build's caches. The
  writer refuses to write an entry that no section covers.
- A file of a format that v0.11.2 does not read (parts after `/11`, assemblies after `/2`,
  drawings after `/3`, meshes after `/1`) also has a required section named after its format,
  such as `soliddraft-part/20`, with no entry in it. v0.11.2 and earlier answer a newer format
  with a list of the numbers they read, but they check sections first, so they say that the
  file needs a newer SolidDraft. The writer adds the section for every kind of document
  (`Manifest::marked`), so a new format number needs nothing more.
- `references` copies the references the truth holds, so an index can answer "where used"
  from manifests alone.

A part file can also have `settings.json` (optional): viewport quality, export accuracy
and whether to save display data, written only when one differs from its default. It is
outside both hashes, so changing a setting never gives the part a new revision. A reader
that cannot read it opens the part with the default settings. With "save display data"
on (the default), it also has `cache/mesh/coarse.bin` and `cache/mesh/standard.bin`
(optional): its meshes at two display levels. See [tessellation.md](tessellation.md).
A part file that reads a body from a file it holds, an imported body or a fitted scan, has
`readings.json` (required): by feature id, what the reader made of the file and the name
the part gives each of the file's faces. It is outside both hashes, outside undo and
outside configurations, since it changes with the reader and not with the part. It is
required because references need the names. See
[exchange.md](exchange.md#opening-a-saved-import).
A part file has `view.json` (optional) when the user showed or hid a feature, reference
plane or origin axis from the tree: those choices by feature id and datum, outside both
hashes and outside undo, so hiding never gives the part a new revision. A reader that
cannot read it opens the part with every item at its default.

The drawing file has `drawing.json` (required), `cache/views/<id>.json` (optional, each
view's line work) and `thumbnail.png` (optional). Entries carry a fixed timestamp, so the
same document gives the same bytes.

`thumbnail.png` is the same optional section in every kind: a small picture a start page
or a file browser can show without opening the document
(`soliddraft_document::thumbnail`). A drawing's is its first sheet, 512 pixels wide. A
part saved from the app gets a 512 by 384 picture from the viewport's own renderer,
drawn into a texture with the part fitted from the default view; a part saved without a
GPU, or from the command line, has none. Thumbnails are outside both hashes.

## Hashes

The semantic hash is the document's revision. It is BLAKE3 over the canonical JSON of the
truth entry without its `format` key: object keys sorted, no whitespace, numbers as
`serde_json` writes them. Caches, thumbnails, the writer and the format tag are not in it,
so migrating a file does not change its revision, and two files with the same design have
the same revision however they were formatted. Several truth entries hash in name order,
each preceded by its name.

The geometry hash leaves out what does not decide the shape. For a part that is the part's
name, each feature's name and `via_assistant` flag, every `label` (the words a
reference keeps for repair prompts), and the material and appearances (`material`,
`appearances` and `snapshots`, see [materials.md](materials.md)). Renaming a feature or
painting a face changes the semantic hash and not the geometry hash. The `values`
table is also excluded: bound inputs are stored as resolved feature parameters, and
renaming their expressions changes no shape. Readers check that those parameters
agree with their drivers before accepting the file.

Neither hash counts `readings.json`, which says what a reader made of a file and changes
with the reader. Parts saved before `soliddraft-part/17` kept that inside the feature and
counted it, so such a part has another hash now. An unchanged part keeps the revision its manifest
states, through opening and saving, so what pins it still finds it.

Neither hash depends on Rust `Debug` output.

## References

```json
{
  "id": "3f0c2a4e-7b1d-4c55-9a0e-2d6f8e1b9c47",
  "kind": "part",
  "path": "../parts/bracket.dwprt",
  "pinned": "blake3:...",
  "configuration": "c-long",
  "display_state": "exploded",
  "locator": "..."
}
```

- `id` is what the target must be. A reference without an id is unbound: it was migrated
  from a drawing that recorded none, or it points at a test recipe, which has none. It
  resolves by its path only and is bound the first time it resolves to a document.
- `path` is relative to the referencing file's folder, with forward slashes.
- `pinned` is the target's semantic hash when the referencing document was last rebuilt
  against it. The referencing document shows that revision until a Rebuild.
- `configuration` is the stable id of the row the revision was accepted at, left out for
  Default. A drawing sets it on creation and Rebuild, beside `pinned`. Assemblies write none
  yet and keep any value they read. A configuration is a named set of overrides on a part or
  assembly.
- `display_state` is reserved and left out when empty. A display state (visibility, colours,
  an exploded pose) is a separate mechanism, so a colour change never invalidates geometry.
- `locator` is reserved for a revision store's own address of the pinned revision, such as
  a Git commit.

A drawing also keeps `source_properties`, the part's text properties at the pinned revision
and configuration, and a sheet keeps `title_bindings`, which title fields read them. Both are
left out when empty.

A drawing's `model` is one reference. A list (`models`), one per part or assembly on the
sheet, is reserved for a later format.

## Finding a reference's target

`Resolver::resolve` tries, in order:

1. a document open in this session with the reference's id, because an edited, unsaved part
   must win over its file;
2. the stored path, accepted only when the file there has the reference's id and kind. When
   the stored path has an old extension, the file beside it under the current one comes
   first if it has the same id: it is the same document, saved since;
3. the folder index: the referencing file's folder and its subfolders, then the
   referenced-documents folders from File locations. This finds renamed and moved files.
   When copies share the id, the one at the pinned revision wins, then the nearest;
4. otherwise the reference is missing.

A file with the right name and another id is never taken. It shows up as a repair
candidate. Resolving never rewrites the stored path: a target found elsewhere reports its
new relative path (`Target::new_path`), and the referencing document stores it when it is
next saved or rebuilt (`resolve::rebind`).

A found target's status against the pin is `Current`, `NewerAvailable { now }` or
`Unverified` (a recipe, which has no revision). A missing one carries what was wrong at the
stored path and the candidates: documents of the reference's kind in reach, the same file
name first.

`resolve::repair` points a reference at a file the user picked. The file must have the
reference's kind, and the same id unless the user asked to replace the document. The
pinned revision stays, so the drawing goes on showing what it showed until a Rebuild.
`resolve::repin` is what a Rebuild does to each reference: rebind, then pin at the target's
current revision.

## Pinned revisions and Rebuild

A drawing opens with its saved line work. Each view keeps the revision it shows, which
can be older than the drawing's pin when the view is excluded from updates. Rebuild
redraws the included views, re-resolves annotations and pins the drawing to the accepted
part revision. If a view cannot be redrawn, Rebuild keeps its old line work and reports
the view and cause. The views that redrew keep their updates. While the part and drawing
are both open in the app, automatic update follows each rebuild of that part.

Export writes saved Catallax line work, preserving crops and excluded views at their saved
revisions. If a part edit is pending, export uses the drawing's saved views. An inclined
section prints when Catallax produces a drawing view from the exact cut. For example,
the aligned section through the five-hole flange prints both legs, their hatch and the
cutting line. An inclined section that falls back to the display mesh appears only on
the drawing canvas. SVG, PDF and DXF omit the view, its annotations and its
cutting-plane marks and references on every sheet. Export
counts, view revisions and revision table zones reflect the printed views. SVG records
curve accuracy in `data-accuracy`.

A sheet with a recorded refusal on a printed view reports the view and cause. SVG and
DXF can still export other eligible sheets. A PDF requires all its sheets to be eligible.
Printed views included in updates must match the drawing's pin. If export refuses older
line work without the Catallax marker, redraw the view once in the editor and check any
crop or broken-out boundary afterward. If the view is excluded from updates, choose
**Include in automatic update** before rebuilding.

Exact work on a pinned revision that is not current (measuring it, projecting a new view
of it) needs that revision's bytes. They come from a `RevisionStore`:

```rust
pub trait RevisionStore: Send + Sync {
    fn name(&self) -> &'static str;
    fn fetch(&self, id: DocumentId, revision: &ContentHash) -> Result<Vec<u8>, StoreError>;
    fn record(&self, id: DocumentId, revision: &ContentHash, bytes: &[u8]);
}
```

SolidDraft has `CacheOnlyStore`: the revisions this session opened or saved, nothing older.
When it does not have one, the error says to Rebuild. A Git store (desktop only) comes
next, and a SolidDraft PDM later; the screens stay the same whichever store is behind them.

## File locations

One setting holds, per kind of reference file, an ordered list of folders and files. The
app keeps it under `file_locations` in `settings.json`:

```json
{
  "file_locations": {
    "referenced_documents": ["/shared/parts"],
    "drawing_templates": ["/shared/templates", "/shared/templates/a3-custom.toml"],
    "drafting_styles": ["/shared/styles"]
  }
}
```

| Key | What | Files |
|---|---|---|
| `referenced_documents` | folders searched for moved references | searched, not listed |
| `material_libraries` | material libraries | `.toml` |
| `appearance_libraries` | appearance libraries | `.toml` |
| `part_templates` | templates for new parts | `.dwprt` |
| `assembly_templates` | templates for new assemblies | `.dwasm` |
| `drawing_templates` | sheet templates for new drawings | `.toml` |
| `sheet_formats` | sheet formats and title blocks | `.toml` |
| `drafting_styles` | dimension styles | `.toml` |
| `configuration_tables` | configuration tables | `.csv`, `.toml` |

Built-in content stays compiled in, and these add to it. A listed folder contributes its
files with the kind's extensions, sorted by name. Keys a newer build added are kept when an
older one saves.

## Reserved for future formats

- **Configurations and display states.** The `DocRef` fields above, and the
  `ConfigurationId` and `DisplayStateId` types.
- **Configuration scopes.** Every material and appearance assignment in a part carries a
  `ConfigScope`: `"scope": "all"` (the default) or
  `"scope": "only", "configurations": ["c1"]` (see [materials.md](materials.md)).
  Assembly-level appearances carry one too (see [assemblies.md](assemblies.md#colours)).

## Files from before the document envelope

- A `.dwpart` part (`recipe.json` with `soliddraft-part/1` and `meta.json`) opens. Its id
  is derived from its content (a version 8 UUID from the kind and the semantic hash), so
  every open of the same unchanged file agrees on it, and the first save writes it into
  the manifest. Two byte-identical old files get the same id, as two copies of a new file
  do.
- A `.dwdrawing` drawing (`meta.json` with `soliddraft-drawing/1`) opens the same way. Its
  model reference held the part's display name as the id and an FNV hash of `Debug` text
  as the digest. It becomes an unbound reference with the same path, pinned at
  `fnv64:<old digest>`, which never equals a current revision. The drawing shows its
  cached views and reads as older than its part until the first Rebuild binds the
  reference and re-pins it.
- `soliddraft doc migrate <file>...` writes old files in the current format beside them.

## Saving

Every document writer, the drawing exports and the settings file go through
`save_atomic`: the bytes go to a hidden temporary file in the target's folder, are flushed,
and the temporary file is renamed over the target. A failed save leaves the previous file
whole.

A part file is read back before it is written. The save is refused, with the reason, when
the reader would turn the file away or when the faces of a finished body cannot be listed,
since the part would then open with nothing on screen. A part with edits still building is
only read back. Recovery copies skip this check, so work is kept either way.

An edit or import built in the background has no work limit, because it can be cancelled,
while opening a part builds it with the window waiting and has one. When a feature reaches
that limit, the desktop window opens the part and finishes the feature in the background,
where Cancel leaves it failed. The browser, the command line, the MCP tools and an
assembly placing the part show that feature as failed.

So the desktop app and the MCP `save` tool open the new file again on a fresh kernel when
it may not open as the part is: with an imported file, with a feature that took over half
of that limit or could not finish, with edits still building, or with the part rolled back
for an editor or an early sketch. A feature that does not build and a body that cannot be
shown are reported. The features and the faces and edges of the bodies are compared only
when the session shows the whole saved part. The app does this in the background and says
in the status bar what the file loses, also after the part is closed or replaced. A newer
save of the same file stops the older check, and closing the window while one runs waits
for it once. The MCP `save` tool waits and returns the loss as `warning`. For a part still
building it does not wait, and its `warning` says to save again once the part is built.

The browser does not open the file again: it only warns when the part holds a feature it
could not finish itself. The parts a STEP assembly import writes are not checked.

## Backups

Saving from the app keeps the previous version of the file when the new bytes differ
(`soliddraft_document::Backups`). Backup 1 is the newest; older ones move up a number and
those past the count are deleted. Saving unchanged bytes keeps the backups as they are.
Backups sit beside the document as `bracket.dwprt.1.bak`, or in a backup folder as
`bracket.dwprt.<folder tag>.1.bak`, where the tag tells apart documents with the same
name in different folders. The `.bak` ending keeps a backup out of the folder index, so a
reference never resolves to one. A backup that cannot be made does not stop the save;
the status bar says so.

## Autosave and recovery

While a part, an assembly or a drawing has unsaved changes, a part in another tab included, autosave writes a recovery copy of it into
this run's session folder, `recovery/session-<pid>-<time>/` in the config directory. A
copy is due when the interval has passed since the first unsaved edit, or sooner after
the set number of edits (`soliddraft_document::autosave`). The interface captures an
immutable snapshot of the document data. A writer thread hashes, serializes and writes
it without a part's display meshes or the drawing's thumbnail. An assembly's copy keeps the display
copies its file keeps, for parts whose files cannot be found. A part snapshot holds no kernel
bodies, build cache or undo history. The copy is written atomically and never touches
the user's file.

An open form counts too. Once something in it was changed, the part is unsaved, each change
is an edit, and the copy keeps the form beside the part (`open_form` in `recovery.json`), so
Restore opens the part with the form as it was. The same rule (`leaving.rs`) asks "Finish
first?" before a command, another tab, another document or a save would leave the form's
changes behind, whichever form it is. Finish and Cancel are the form's own ways out and ask
nothing, and a form nobody touched gives way. Closing the tab, quitting and leaving the page
ask as they do for any unsaved document.
Saving a document, or replacing it with New or Open, deletes its copy; quitting deletes
the session folder.

A recovery copy, `<id>.dwprt.recovery`, `<id>.dwasm.recovery` or `<id>.dwdrw.recovery`, is a zip of
`recovery.json` (`soliddraft-recovery/1`: id, kind, name, the file's path, when it was
written, its revision, the open form if there was one, and `files`) and `document`, the document file's bytes.
An assembly can show parts and sub-assemblies that no file has: those a STEP file brought in or a
command made before its first save, and a part taken in with changes that are not saved. Its copy
holds their bytes in `files/0`, `files/1` and so on, and Restore holds them again as the session did, so
the assembly opens with its parts and its first save writes them.

Each running app holds a lock on its session folder's `session.lock`. At start, a session
folder whose lock is free belonged to an app that ended without quitting. Its copies are
offered for restore when the document was never saved, its file is gone or unreadable,
the file has another identity, kind or revision, a form was open with changes in it, or only how the
document is shown differs, which is in no revision. A later file timestamp does not prove
that a divergent unsaved branch was saved. Other copies matching the file's identity, kind
and revision need no recovery and are deleted. Damaged copies are reported once and moved to
`recovery/damaged/`. A restored document opens with unsaved changes at its old path, and
its copy stays protected until it is saved. Offers left undecided stay for the next
start.

Every part, assembly and drawing opens in a tab of its own, whether it is new, opened or restored, so
none takes the place of another. Opening a file that is open already goes to its tab, and says so when
that has changes that are not saved. One changed on the disk since is read again into its tab. Unsaved work is not dropped without a question: Save, Discard or Cancel is asked before a tab
closes and before quitting, once for each document with changes.

Commands, Undo and Save act on the document in front. An agent's tools do too: `model_summary` lists
the open documents and `show_document` goes to one. With several assemblies open and none in front, a
tool for assemblies asks for that first, and so for drawings.

The settings file holds the policy under `documents`:

```json
{
  "documents": {
    "autosave": { "enabled": true, "interval_seconds": 120, "edits": 10 },
    "recovery_folder": "/fast/disk/soliddraft-recovery",
    "backups": { "count": 1, "folder": "/backups/soliddraft" }
  }
}
```

Every key is optional. `edits: 0` waits for the interval only, and `count: 0` keeps no
backups. Preferences > General and documents > Autosave and recovery sets the autosave
keys: on or off, the minutes between copies, and the edits that write one sooner. The
running autosave follows a change at once.

The browser build keeps no backups: its files are downloads. Its autosave keeps the same
recovery copies in the browser's own storage (`docs/web.md`), and closing the tab with
unsaved work keeps them for the next visit. The browser asks before the page is left while
an assembly, or a part waiting in its tab, has changes no copy holds.

## Start page

With no document asked for, the app opens on the start page instead of an empty part:
New part, New assembly, New drawing and Open, then the recent documents as cards with
the file's thumbnail, its name, kind, the date it was last written and its folder. A
click opens one. When a session ended without quitting, the page also points at Recover
documents. The desktop reads the recent list (`recent.json` in the config directory) and
the files' thumbnails on a worker; the browser lists the files it keeps itself. The page
gives way as soon as a document is opened, made or restored, or the empty part is
edited; File > Start page shows it again. New drawing on a part without a body asks for a
part file first and starts the drawing's setup once it opens.

## Command line

```
soliddraft doc info <file> [--json]
soliddraft doc refs <file> [--search <folder>]... [--json]
soliddraft doc rebuild <drawing> [--search <folder>]... [--json]
soliddraft doc repair <drawing> --to <part> [--replace] [--json]
soliddraft doc migrate <file>... [--json]
soliddraft doc where-used <file> [--search <folder>]... [--json]
soliddraft locations [list] [--json]
soliddraft locations add|remove <kind> <path>
soliddraft draw <part.dwprt | recipe.json> ...
```

`doc refs` exits with status 1 when a reference is missing.

`draw --update` saves the rebuilt drawing before handling `--out` files. An ordinary
output error stops later writes and the report still lists files already written. See
[export eligibility](#pinned-revisions-and-rebuild) for the rules on incomplete sheets.

Use `draw --help` for the section, break and title block options. `--template` also
accepts the [larger template IDs](../crates/soliddraft-drawing/templates/large-paper.toml).
Set `RUST_LOG=warn` to see section diagnostics on stderr when running `draw`. The text
and JSON reports still go to stdout.

## In the app

- **Open** takes a drawing as well as a part (`File > Open`, a path on the command line,
  the recent list). The app opens the saved views and resolves their part reference at
  once (`crates/soliddraft-app/src/drawing/reference.rs`), in the
  order above, and the answer is kept until something it was made from changes: the open
  part and its revision, either file's path, the stored reference or File locations.
  When the part is a file, it opens in a part tab too, its own when the tab in front holds
  other work; a part already open comes forward as it is. That is first contact: the drawing keeps its views and marks the newer
  version instead of updating by itself. Edits to the open part
  from then on follow the drawing's automatic update setting, as before.
- **Newer version available.** When the part's revision is not the pinned one, the
  marker shows in the drawing tree (the model row under the document, with the
  out-of-date glyph, and the header), the status bar, the [banner over the
  sheet](assemblies.md#views-that-are-behind) with its Update button, and the Model
  reference panel (select the model row). A part whose last change could not be built marks
  its drawing too.
  Views that need updating show a mark in their tree row and a hatched border. The
  marker reads the resolver's answer, so it shows for a part that is not open, from its file.
- **Rebuild** sits where SolidWorks keeps it: `Edit > Rebuild drawing` (Ctrl+B, also U),
  the Model group of the Views tab, the banner over the sheet and the model row's menu. It
  applies the [rebuild rules above](#pinned-revisions-and-rebuild) and binds the reference
  to where the part was found, as one undo step. When the part is closed but its file is
  found, the file opens in the part tab first and the rebuild follows. A missing part
  asks for a repair instead. A Rebuild that cannot run says why in the banner over the sheet.
  A closed assembly is opened first in the same way.
- **Repair reference.** A part that cannot be found opens the dialog, also reachable from
  the ribbon, the model row and the banner. It says what was wrong at the stored path (no
  file, a different part, another kind, unreadable) and that nothing with the id was in
  the drawing's folder or the search folders; lists the parts in reach as cards, the same
  name first, each with Use this part; takes a path typed or browsed by hand; and links
  to File locations, so a search folder can be added. A same-named file with another id
  is taken only through Replace model or the tick box. The pinned revision is kept, so
  the drawing goes on showing what it showed until a Rebuild. A reference that resolves
  while the dialog is open (a search folder was added) closes it. **Replace model** in the
  Model group is the same dialog with any part accepted.
- **File locations** (`Tools > File locations…`) is the page of the setting above: the
  kinds on the left, the folders and files of the chosen kind on the right, with Add
  folder, Add file, a typed path, Remove, Move up and Move down. Built-in content is
  listed read-only above the user's entries. Search folders apply when the page is saved;
  templates, sheet formats and styles are read when the app starts.

### Notes on edges and faces

A dimension or note is on an edge or a face of the part, by name, and at a place on it. The
place is one of the edge's ends, its middle or centre, a position along it (kept as a fraction
of its length), a position along it and a distance off it, or a position on a face (kept as
fractions of the face's box along the part's axes). So a point put a quarter along an edge is
still a quarter along it when the part has changed, wherever that now is. A drawing saved
before places were kept has points by their coordinates. The next Rebuild gives each its place,
and marks one whose edge or face has changed too much since to say where it was. Only a datum
target stays at its coordinates, because the part states them.

A part's document names its edges and faces. A recipe has no document: there a face is named by
the step and the part of it that made the face, such as `plate/end cap`, and an edge by the two
faces it lies between (`crates/soliddraft-kernel-api/src/made.rs`). A face swept from a sketch is
named by a number that its segment gets when it is first seen, such as `plate/side 7`. The drawing
keeps these numbers with the sketch they were given in, and never gives one twice.

The next build carries the numbers over by shape, not by where a loop or segment is listed
(`made_sides.rs` beside it). So the holes can be listed in another order, and one can be added or
taken out. A hole is still the same one when only its size or only its place has changed, and an
edge of the outline when it is on the same line or between the same neighbours. When more than one
answer fits, as when two like holes in one sketch have passed each other, neither keeps its number
and the notes on them are marked. Give holes that move about on their own their own steps: a step's
name is always theirs.

An edge or face with no name of its own is read only while it is where and as it was, and marked
otherwise. It is never matched to the nearest one.

### Drawing views

- In **Section view**, choose **Offset (stepped)** and pick the centres to cut through
  in order. The jogs between parallel cuts leave the material uncut. Choose
  **Finish cutting line**, then place the view.
- For **Aligned (turned)**, pick a point on the first leg, the pivot and a point on the
  second leg. The section turns the second leg into the plane of the first. Associative
  dimensions keep the leg of each attachment when the drawing rebuilds. An older
  attachment with no saved leg uses the first leg. Use the original view to make a
  further section through the part.
- In a base or projected view, choose **Half section** and pick two points on the
  symmetry axis. The axis must cross the projected part, leaving a cut side and an
  outside side. **Flip half** swaps the sides.
- Choose **Break** in the view properties and pick the start and end of the stretch to
  omit. The longer move sets the direction. A view can have one break with a fixed
  6 mm gap on paper. Associative dimensions measure the model, so dimensions across
  the break retain their full value in the drawing and in native DXF dimensions. Use
  **Edit break** or **Remove break** to change an existing interruption.

### Paper and title blocks

The drawing picker includes landscape ISO A2 through A0 and ANSI C through E alongside
the smaller sizes. On an existing sheet, select **Sheet format** in the tree to change
**Paper**. If an item on that sheet would go off the page, SolidDraft names it and keeps
the old format.

Edit title text in the sheet properties. In **Sheet format > Title block layout**, set
the field's x, y, width and height in millimetres from the bottom-left of the title
block. The rectangle must fit inside the field's template cell with room for its content.
**Reset** restores the template cell. Undo and redo apply to title text and layout
edits. Save the drawing to keep the edits for reopening and export.

**Title from** in the sheet properties binds the title to a part property. An existing
sheet override keeps precedence until you clear it with **Use part property**. Rebuild
updates the title and views together in one undo step, using the part revision and
configuration it accepts. A binding to a missing property shows as unresolved. MCP can
bind a text field by its template key with `bind_title_property` through `drawing_command`.

### Review drawing revisions

On the desktop, open a saved drawing and choose **Compare with a saved revision** in
the sheet properties. Select the saved baseline part. The candidate is the saved part
revision the drawing shows. Select a row to see its before and after PMI and, for a
dimension, any measured difference.

If the candidate item has an annotation on that revision, choose **Attach markup to
selected item**, enter the comment and use **Save markup as** to write a new JSON file.
**Open markup** reopens the comment on the same saved drawing revision. **Show on the
sheet** takes you to the annotation. Save any drawing edits and start a new review
before attaching, opening or saving markup on a changed drawing. Markup saves separately
from both part files and the drawing.

## Named-value configurations

Part truth has an optional `configurations` entry with stable row IDs, row names, sparse named-value overrides, the selected row and a common feature base. Files with only Default omit the entry and retain their existing hashes. Each switch resolves from the common base, so reaching the same row restores its exact geometry hash. Geometry hashes exclude the configuration table and include the resolved features. Semantic hashes include the table and selection.

A row inherits file defaults except for its explicit overrides. `set_value` edits the layer supplying that value in the selected row. Rename updates override keys and expression text. Every row passes the existing value graph's unit and cycle checks before a change commits. Saves retain the selected row and its display meshes; reopening and STEP export use that row. Materials and mass still use Default.
