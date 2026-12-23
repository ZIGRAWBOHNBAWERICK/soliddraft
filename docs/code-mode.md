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

- **In the app**, desktop or browser: type `Run script` in the command line and choose a `.ts` file. The status bar shows the volume and mass, or the reason it failed and the line. Click the status for the whole text.
- **On the command line**: `soliddraft script run flange.ts --save flange.dwprt --snapshot flange.png`. `--open` starts from a saved part. The report prints as JSON.
- **From the assistant or an MCP client**: the `run_script` tool. The assistant's script becomes a card with Preview, Apply and Discard, as its other changes do. `script_functions` gives the declarations of the functions it names.

## What a run does

The script runs on a copy of the part. When it ends without an error, its commands run on the part itself as one undo step. When anything fails, the part and its file stay as they were, and the message says why and names the script's line. A script can catch a failed command and try another: the copy goes back to before that command.

The report holds the volume, the mass, each body, bodies that share space (`clashes`) with the shared volume, the features added, changed and removed, the declared sizes, and what the script printed. A picture of the result comes with it.

## Finding faces and edges

`part.face`, `part.faces`, `part.edge` and `part.edges` find entities by what they are:

| Question | Call |
|---|---|
| The top of a feature | `part.face({ feature: "Disc", side: "top" })` |
| Every edge of a hole | `part.edges({ feature: "Bore" })` |
| Its upright corners | `part.edges({ feature: "Block", along: "z" })` |
| The round edges around a face | `part.edges({ face: name, curve: "circle" })` |

They use the saved origin of each face, so the same question finds the same edges after an earlier size changes. The seam of a round face is never an answer.

## Sizes and the version

`size(name, number, { min, max, label })` makes a named value in the part and returns the number. A number outside its limits is refused. Sizes go at the top, each once, with the name and number written in the call, so the app can find and change the number.

`version(1)` on the first line states the version of the script format. A script without it runs as version 1.

## Limits

A script reaches `part`, `size`, `version` and `print`. It has no network, no files, no timers and no other scripts to load. It stops after 5 seconds of its own time (commands do not count), 64 MB of memory, 2,000 commands, or 300 seconds in all.

Types are removed, not checked. An editor checks them with the declarations; when the script runs, each command checks its own input.

## Declarations

`soliddraft script types part.d.ts` writes the TypeScript declarations from the command registry. A copy is in `crates/soliddraft-app/tests/scripts/part.d.ts`. The test that compares the copy with the registry, `the_declarations_match_the_command_list`, is off until the assembly branches open in December 2026 have merged; then remove its `#[ignore]`.

The engine is QuickJS (through rquickjs), with oxc removing the types, in `crates/soliddraft-script`. The app's side is `crates/soliddraft-app/src/script/`, and the queries are `crates/soliddraft-model/src/query.rs`.
