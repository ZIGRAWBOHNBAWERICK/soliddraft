# Development

SolidDraft uses Catallax as its only geometry backend. Start with the build and run commands in the [README](../README.md). For a local browser build, see [web.md](web.md).

## Running the desktop app

A part, assembly or drawing file on the command line opens it. Without a file, the app opens the start page with recent documents.

- `--demo` loads a sample part.
- `--bench` measures frame times on a dense body and exits.
- `--screenshot out.png` saves the window and exits.
- `--help` lists the remaining options.

Inspect > Section and the viewport navigation bar cut the display on XY, YZ, ZX or a planar face. Drag Offset to move the cut, Flip side to switch the retained half, and Close section to restore the view. The cap preserves openings. Saving and exporting keep the whole part.

Fillet and Chamfer accept picked edges or a picked face's boundary edges. A face pick leaves out smooth edges, where the face meets its neighbour tangentially, such as a seam or the line where a slot's straight wall meets its round end. Only planar, cylindrical and spherical faces are tested for this, so an edge on any other face is kept. A refused operation leaves the part unchanged and shows the kernel's reason. Desktop depth, fillet-radius and chamfer-distance drags show provisional construction before exact proof finishes. One drag is one undo step. A failed edit leaves the failed feature red with its reason, and the view shows the part without that feature. See [backend limits](needs-catallax.md).

## Command line

Run these examples from the repository root. The `part` example needs an existing saved part named `bracket.dwprt`.

```sh
cargo run --release -p soliddraft-cli -- replay --steps recipes/union.json
cargo run --release -p soliddraft-cli -- view recipes/bracket.json --dir front,top,right,iso --svg 'bracket-{view}.svg'
cargo run --release -p soliddraft-cli -- part bracket.dwprt
cargo run --release -p soliddraft-cli -- export recipes/bracket.json --out bracket.step --out bracket.3mf --out bracket.obj
cargo run --release -p soliddraft-cli -- draw recipes/bracket.json --template iso-a3
```

Replay prints each step's face, edge and vertex counts, volume, area, validity and geometric digest. Export chooses its format from each output filename and reports its deviation. Part rebuilds a saved part and prints each feature's state. Draw makes a drawing of the recipe's result. Each subcommand has `--help`.

`soliddraft view` writes Catallax hidden-line views. The text and JSON reports and the SVG identify the method and whether the result contains approximations. The former `--tolerance` and `--mesh` options return a mesh-preview-only error when supplied.

See [assistant.md](assistant.md) for API keys, the desktop assistant, MCP and scripted commands. See [application-loop.md](application-loop.md) for agent scenarios, per-command evidence and windowless viewport captures.

## Tests and contributions

Pull requests are welcome. Agent-written code is fine and expected. Say so in the pull request and stay accountable for what it does.

Read [DESIGN.md](DESIGN.md) for the kernel interface and [modelling.md](modelling.md) for the document model before changing either. Keep document and viewport code behind the existing kernel interface. If a change needs a new kernel operation, describe it in an issue before changing the bridge.

Run these checks before opening a code pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The app's exit tests drive the real interface through `egui_kittest` on wgpu. They skip themselves when no GPU adapter is available. See [ci.md](ci.md) for the full checks.

CI check consumers live in per-feature fragments under `ci/check-consumers/`. Add a new script to the matching feature fragment, or add a fragment for a new feature. Every tracked file under `ci/` needs exactly one entry. When adding or changing a check, update `ci/check-registry.json` as needed.

Register each new Rust module in its parent module before using it.

### Merging `Cargo.lock`

In each clone that assembles branches, enable the opt-in lockfile driver. Run this from
the repository root with Python 3.11 or newer:

```sh
git config merge.cargo-lock.driver 'python3 ci/cargo-lock-merge.py %O %A %B %L'
```

Git invokes the driver before it writes the merged manifests. The driver combines locked
package changes from both sides without resolving new versions. It leaves overlapping
changes it cannot reconcile as conflicts. After merging, validate the result against the
merged manifests with `cargo metadata --locked --format-version 1` or the existing CI
builds that pass `--locked`. If Cargo reports a stale lockfile, run
`cargo update --workspace`, review `Cargo.lock`, and repeat the locked check.

## Documents

[ROADMAP.md](../ROADMAP.md) is the plan, by phase, step and task; [glossary.md](glossary.md) defines those words. Catallax holds the source of the roadmap, and SolidDraft keeps a byte-identical copy that the `Roadmap` workflow compares with Catallax's default branch. Change the roadmap in Catallax first, then copy it here.

Current docs live in `docs/`, one topic per file. `docs/archive/` holds history: slice reports and superseded plans, each marked by its first line. Agents must not read `docs/archive/` unless asked for history. When a doc stops being true, fix it or move it there with the archive banner and a link to the current doc.

## Project background

The free-market and anti-IP position in the README follows the argument that ideas are not scarce: copying code does not take it away from its author. See the [patents and copyrights section of Man, Economy, and State](https://mises.org/online-book/man-economy-and-state-power-and-market/10-monopoly-and-competition/7-patents-and-copyrights) and Against Intellectual Property, Journal of Libertarian Studies 15:2, 2001, section "Scarcity and Ideas". The first treats patents as state monopoly grants while retaining copyright as contract; the second rejects intellectual property more broadly. A public kernel lets small vendors, scripts, plug-ins and individual products compete without renting a closed kernel.

SolidDraft and Catallax also test whether AI coding agents, directed and reviewed by humans, can build and maintain a CAD application and geometry kernel. That remains an open question.

SolidDraft is not affiliated with, sponsored by or endorsed by Dassault Systèmes, Autodesk, Siemens or NVIDIA. SolidWorks, DraftSight, Parasolid and other product names belong to their owners.
