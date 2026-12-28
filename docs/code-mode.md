# Code mode

A script is one TypeScript program that builds or edits the open part. It calls the same commands as the ribbon, so what it makes is ordinary features in the tree.

```ts
version(1);
const bolts = size("bolts", 6, { min: 3, max: 12, label: "Bolt holes" });

part.start_over();
part.sketch({ plane: "top", shapes: [{ shape: "circle", center: [0, 0, 0], diameter: 100 }] });
part.rename({ feature: part.extrude({ sketch: "previous", depth: 12, flip: false }).feature!, name: "Disc" });

const points: number[][] = [];
for (let i = 0; i < bolts; i++) {
  const angle = (2 * Math.PI * i) / bolts;
  points.push([37.5 * Math.cos(angle), 37.5 * Math.sin(angle), 12]);
}
part.hole({ face: part.face({ feature: "Disc", side: "top" }), points, diameter: 9 });
```

## Running one

- **In the app**, desktop or browser: type `Run script` in the command line and choose a `.ts` file. The window stays usable while it runs, and a script that takes a while shows a Cancel. The status bar shows the volume and mass, or the reason it failed and the line. Click the status for the whole text. If the part changes, or a sketch or feature is opened, before the script ends, nothing is applied.
- **On the command line**: `soliddraft script run flange.ts --save flange.dwprt --snapshot flange.png`. `--open` starts from a saved part. The report prints as JSON. `soliddraft script save plate.dwprt plate.ts` writes a part as a script.
- **From the assistant or an MCP client**: the `run_script` tool. The assistant's script becomes a card with Preview, Apply and Discard, as its other changes do. The card holds for the part as the script found it: once the part changes, Apply refuses it. With `functions` in place of `script`, the tool gives the declarations of the functions named and runs nothing; `["script"]` gives the script the part keeps. An empty list also names the [standard parts](modelling.md#standard-parts) with their sizes, and `["standard_part.bolt"]` gives the script of one, to run with other numbers.

## What a run does

The script runs on a copy of the part. When it ends without an error, its commands run on the part itself as one undo step. When anything fails, the part and its file stay as they were, and the message says why and names the script's line. A script can catch a failed command and try another: the copy goes back to before that command.

The report holds the volume, the mass, each body, bodies that share space (`clashes`) with the shared volume, the features added, changed and removed, the declared sizes, and what the script printed. A picture of the result comes with it.

## A part and its script

A script that builds the part from nothing describes all of it, and the part keeps it: one that calls `part.start_over()`, or any script run on an empty part. The part's file holds the text (`soliddraft-part/15`). A script run on a part that is there already only changes that part.

From then on the two stay in step.

- **Edit the script.** `Part script` (View, Panels) shows the text. Run rebuilds the part from it. A script that fails changes nothing, and the panel says why and names the line. Text typed while it runs stays, and a changed text waits with its part while another part is open. A feature keeps its identity when lines come or go above it, so mates, colours and drawings that name it still do. It is known by the name the script gives it, then by what uses it, then by its definition and order (`identity.rs`).
- **Edit the part.** A size changed in the app changes the number where the script writes it: in the call, or in the `const` or `size` the call names. Comments and layout stay. An item of a list, such as a picked edge or a hole's place, comes or goes by itself. A new feature becomes a line at the script's end, or before the feature it was put in front of. A deleted one goes with its lines, or is deleted at the end when something reads what they answer. What the script works out from the same number follows, such as a bore placed by the block's height, and the status bar names what changed too.
- **Values.** A line that sets a named value stands after what it reads and before what reads it. A new one goes in before its first reader, a renamed one keeps its line, and a line that comes to read a value set further down moves below it.
- **Undo** takes back the edit and the text together. Each edit is a step of its own, also when the next one came before the script said the first.

The app writes an edit into the script beside the window. When that takes more than two seconds it shows a Cancel, which takes the edit back, and it stops after 5 minutes. Edits made meanwhile go back on top of what the script made, each as the change it was: a hole added while the script was being written is added, whatever moved beneath it. So does what can be redone. A part saved before that is done is saved with each such edit as a step of its own (`unsaid_edits` in the file). It opens with those steps, which can be undone, and the edits are written as if it had stayed open.

What has to wait for the script waits for that part as it was: a text to run, a script file, the assistant's script. When another part is opened or the part is edited first, it does not run and the app says so. A text run in the panel does not replace an edit it was waiting for either: the app says that the script has changed, and a second Run replaces it. An MCP client's call that changes the part is answered when the script says the change, or with why it was taken back, and the window stays usable meanwhile. Colours, display states and other things a script does not describe never change with it.

Some edits can't be written back. The app then takes that edit back and no other, and names the line to change: a size the script works out (`2 * wall`), a step the script repeats, a feature moved in the tree, or a configuration. `Remove script` in the panel lets the part go on without its script.

**Save part as script** writes a part built by hand as a script: the same features, names and sizes. Named values become `size` lines. A sketch of circles and rectangles is a `part.sketch`; any other is a `part.draw` with all of its geometry, relations and dimensions. A feature that no command can say in full is a `part.add` with its whole definition. An imported file or a configuration can't be saved as a script yet.

### How an edit finds its number

The run records which call of the text ran each command, which features it made and what they were called. An edit is the difference between the part the script describes and the part now. For a feature that changed, the app runs the commands behind it again with each of their numbers moved a little. That shows what every number does to the feature. It then solves for the fewest numbers that explain the edit, and puts them in the text. So a radius written as a diameter, a slot given by its two centres and a depth set again by a later line need no rules of their own. The idea is from Chugh, Hempel, Spradlin and Albers, "Programmatic and Direct Manipulation, Together at Last" (PLDI 2016). These runs build no body, so forty holes take no longer than one.

The changed script then runs from nothing on a copy, and all it makes is compared with the edited part (`explained` in `back.rs`). What the user changed has to be there. Anything else that differs has to follow from a number the edit changed in the text, and the user is told of it. Otherwise the edit is taken back. The text, its commands and the part they made always come from one run and are replaced together (`PartScript` in `crates/soliddraft-model/src/script.rs`).

The edits still to be written are the undo entries since the part last was the one its script describes. That is read from the history each time and kept nowhere else. When the first is written, the later ones and the redo stack are carried over by a three-way merge (`carry.rs`): features by id, values by name, bodies by the features in them, list items by what they are. The merge and the text use one pairing of list items (`pairing.rs`): the same items first, then the cheapest alignment of the rest.

## Finding faces and edges

`part.face`, `part.faces`, `part.edge` and `part.edges` find entities by what they are:

| Question | Call |
|---|---|
| The top of a feature | `part.face({ feature: "Disc", side: "top" })` |
| Every edge of a hole | `part.edges({ feature: "Bore" })` |
| Its upright corners | `part.edges({ feature: "Block", along: "z" })` |
| The round edges around a face | `part.edges({ face: name, curve: "circle" })` |
| The edge where two faces meet | `part.edge({ between: ["Block · End cap", "Block · Side of line 1"] })` |

They use the saved origin of each face, so the same question finds the same edges after an earlier size changes. The seam of a round face is never an answer. A face that a later cut divides comes back as its pieces, each with its own name: `Plate · End cap`, `Plate · End cap (2)`.

A question can find more edges once the part changes. `between` always means the one edge, as a pick in the app does, so Save part as script writes picks that way. `ends_at` tells apart several edges between the same two faces.

A point of a `sketch` or a `hole` is `[x, y, z]` in the part or `[u, v]` on the plane or face. `[u, v]` stays with the plane when an earlier size moves it.

## Numbers that keep a face its name

A face made from a drawn curve is named by the curve's `id` in `part.draw`. Mates, drawings, colours and later features keep that name, not the face's place. So when a script draws a different number of curves at different sizes, the `id` has to say what the curve is, not where it came in the list:

- A face that means the same thing has the same `id` at every size. A bore drawn after twenty teeth, at the next free number, gets another number with twenty-one, and a mate on it then holds some other face.
- An `id` is never given to another thing at another size. When its curve is gone, what named it asks to be repaired.
- Give what there is one of a number of its own, and number what repeats by which one it is and which piece of it. In the spur gear the bore is 1 and tooth `t` holds `100 * (t + 1)` and on.
- Draw a face in the same number of pieces at every size.

```ts
const outline: { id: number; kind: object }[] = [];
for (let tooth = 0; tooth < teeth; tooth++) {
  flanks(tooth).forEach((kind, piece) => outline.push({ id: 100 * (tooth + 1) + piece, kind }));
}
outline.push({ id: 1, kind: bore });
part.draw({ plane: "top", entities: outline });
```

## Sizes and the version

`size(name, number, { min, max, choices, label })` makes a named value in the part and returns the number. A number outside its limits is refused, and so is one that is not in `choices`, the list of a standard's sizes. Sizes go at the top, each once, with the name and number written in the call, so the app can find and change the number. A number that is worked out, or `size` under another name, is refused.

`part.start_over({ name, size })` can name the part. Its file is called by the name alone. The part, the parts list, STEP assemblies and drawing titles show the name and the size, such as "Plain washer M12", and follow the size when it changes. That holds while the file keeps the name, or the name with a number such as "(2)". A file saved under another name was named by the user, and the part is called by it from then on. A part that lets go of its script is called by its file too (`StatedName` in `crates/soliddraft-model/src/script.rs`).

`version(1)` on the first line states the version of the script format. A script without it runs as version 1.

## Limits

A script reaches `part`, `size`, `version` and `print`. It has no network, no files, no timers and no other scripts to load. It stops after 5 seconds of its own time (commands do not count), 64 MB of memory, 2,000 commands, or 300 seconds in all. A program nested more than about 250 levels deep is refused before it is read.

The program says what it is running (`crates/soliddraft-script/src/steps.rs`): each statement as it begins, each function and loop as it is entered and left, and each `yield` and `await`. These records are put into the finished JavaScript as text, rewrite no expression, add no lines and do not show in a function's text. The engine looks at its clock at each one and keeps a stack of what is running. A stopped program is told the line its time went in: the statement it was in when that one step took half the limit or more, and otherwise the loop that had been going round for half the limit, whatever that loop calls. A function that calls nothing, loops nowhere and throws nothing gets no records; its caller's line stands for it.

A built-in function such as `sort` can run for good inside one statement, so the engine always runs where it can be ended from outside, and whoever ends it names the recorded line. The desktop app and the command line start themselves again as the engine (`crates/soliddraft-script/src/process.rs`): the commands still run in the first process, and the second ends itself when the program has had twice its time, so that on a slow machine the engine still stops it first. A new program that runs scripts calls `serve_when_asked` first in its `main`. In the browser the kernel worker runs the script on a copy of the part and posts its line to the page, which replaces the worker at the same point. After 10,000 such posts it posts a new line only the first time the program reaches it, and names the statement of the program itself for the rest, which is the loop or the call that the work is in.

Types are removed, not checked. An editor checks them with the declarations; when the script runs, each command checks its own input.

## Declarations

`soliddraft script types part.d.ts` writes the TypeScript declarations from the command registry. A copy is in `crates/soliddraft-app/tests/scripts/part.d.ts`. The test `the_declarations_match_the_command_list` compares the copy with the registry, so a change to a command's text or inputs needs the file written again.

The engine is QuickJS (through rquickjs), with oxc removing the types, in `crates/soliddraft-script`. The app's side is `crates/soliddraft-app/src/script/` (`sync.rs` keeps the two in step, `back.rs` finds the text that says an edit, `write.rs` writes features as calls), the text is changed by `crates/soliddraft-script/src/edit.rs`, and the queries are `crates/soliddraft-model/src/query.rs`.
