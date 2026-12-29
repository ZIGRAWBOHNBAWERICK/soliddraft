# SolidDraft 0.12.0 release qualification

[GitHub prerelease and downloads](https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases/tag/v0.12.0) · [Public browser app](https://soliddraft.zigrawbohnbawerick.org/app/)

This is a draft written from main at `22d4d1f04` on 29 Dec 2026, before the freeze. Every `TODO(0.12.0)` names what is missing and where it comes from. The links above work once the release is published.

| Source | Tag | Commit |
| --- | --- | --- |
| SolidDraft | `v0.12.0` | not tagged yet |
| Catallax | `v0.9.0` | not tagged yet |

TODO(0.12.0): the two tag commits and the freeze date. Source: the pushed tags `v0.12.0` and `v0.9.0`.

## What is new since 0.11.2

### Opening STEP files

- STEP assemblies import and export with their part names and places.
- A part known only within a tolerance takes extrusions, cuts, holes, rounds, bevels, patterns, mirrors, hollowing and growing.
- Such a part states its largest gap, with the place and the cause.
- Surfaces beside the solids that close nothing are kept and shown, where they can be read.
- STEP export runs behind a window with Cancel.

### Assemblies

- Parts can be fixed or float. Sub-assemblies are rigid or flexible.
- A part pulled in the view moves as its mates allow, also in closed loops and large assemblies.
- Replace and mirror parts, and patterns that follow a part.
- A bill of materials in a panel, on drawings and as CSV, and mass properties.
- Cuts and hole series through several parts, and standard screws, washers and nuts put into picked holes.
- A part edited in its assembly can follow the faces and edges of other parts.
- Parts that move or are known only within a tolerance are checked for clashes. A clash check of 201 parts went from 15 s to 226 ms.
- Closed meshes and USD boundary data become solids.
- Values changed in a URDF or MJCF file read back, and a live link shows a simulator's pose.

### Motion, pictures and video

- A timeline drives mates, plays exploded view steps and moves the camera.
- Export for Blender writes one `.glb` file with the motion, names and colours.
- Pictures as PNG, and turntables and motion clips as MP4 or PNG frames.

### Making parts

- [Code mode](../code-mode.md): one TypeScript program builds or edits a part, on the desktop, in the browser and on the command line.
- Sheet metal: base and edge flanges, the flat pattern, its DXF file and its drawing view.
- Moulded plastic parts: a parting plane, ribs, bosses, lips, snap hooks and a draft check.
- Standard part generators, sized by their inputs: gears (spur), pulleys (XL belt pulleys, with their belts), splines (shafts and hubs), fasteners (screws, nuts and washers) and bearings (ball).
- Threads marked on shafts.
- Freeform shapes, pulled from a box or a ring.
- A drafted extrusion slopes its shape before it joins or cuts.

### In the app

- Connect your own AI service, on the desktop and in the browser.
- One number box and one Tab order in every tool, a new default look, and a tool strip ordered by use.

## STEP import score

SolidDraft scores three public sets of STEP files ([how](../step-score.md), [results and causes](step-score.md)). The recorded run used the engine at Catallax `3d8a779e6`.

| Set | Files scored | Full marks |
| --- | ---: | ---: |
| Parts made with Claude 3D Builds | 422 | 415 |
| Census files with an address of their own | 304 | 264 |
| Assemblies with a body | 12 | 10 |

The census has 3,000 files. The others could not be fetched, so the 304 are not a fair sample.

TODO(0.12.0): run the score again at the release commit and copy its figures. Source: `docs/evidence/step-score.md`, written by `ci/step_score.py report`.

## What is left

- Some STEP files still do not open every body, draw, match the outside check of their shape, take a hole or reopen. The [score page](step-score.md) names each one and its cause.
- Opening some large files takes minutes or gigabytes.
- On a part known only within a tolerance, split, draft, thicken and extrude up to a face do not work yet.
- A freeform shape cannot be hollowed. TODO(0.12.0): work on this is open. Drop the line if it lands before the freeze. Source: the merges before the freeze.
- A drawing of an assembly with hidden lines takes 4 s for 201 parts and 18 s for 1,000.
- A sub-assembly cannot be formed from parts inside another one, and a hole series does not write into parts inside sub-assemblies.
- STEP assembly import leaves out mirrored or scaled copies and names them. It does not read assembly manufacturing information.
- Free-form areas of an imported mesh stay flat.
- No simulator has run an exported robot under control. SDF and USD robot files are written but not read back.
- The engine's harder goals on its reference files are not met: raw validity of exported STEP, two files that still do not open correctly, and the full properties and display of one large part.
- Windows and macOS downloads are unsigned.

TODO(0.12.0): drop what landed before the freeze and add what it brought. Source: `git log --first-parent 22d4d1f04..<release commit>`, and the "Where phase 7 stands" table in [ROADMAP.md](../../ROADMAP.md#where-phase-7-stands).

The roadmap's phase 7 is not closed by this release. Its assembly, scene part and robotics steps are in ([record](p7-assemblies.md)). Its STEP file steps are not finished.

## Source qualification

TODO(0.12.0): what differs between the pin `3d8a779e6` this draft was written on and Catallax `v0.9.0`, and any changed acceptance expectation. Source: `git log 3d8a779e6..v0.9.0` in Catallax and `docs/needs-catallax.md`.

TODO(0.12.0): formatting, Clippy, test counts on Linux, macOS and Windows, doctests and application scenarios, with the run link. Source: the Hosted CI push run on `release/0.12.0`.

TODO(0.12.0): release dry run link and what its two smoke screenshots show. Source: `release.yml` run by hand on `release/0.12.0`.

TODO(0.12.0): ignored or failed cases that this release does not qualify. Source: the logs of the two runs above.

## Published files and browser app

TODO(0.12.0): publishing run link, number of files, `SHA256SUMS` entries matched and attestations verified. Source: the run of tag `v0.12.0` and the downloaded assets.

TODO(0.12.0): what each downloaded package did when opened on Windows, Linux and macOS. Name what was not opened by hand. Source: the checks of [RELEASING.md](../RELEASING.md#release-checklist).

TODO(0.12.0): public Pages deployment and the version the public site reports. Source: `ci/deploy-pages.sh v0.12.0`.

Unsigned builds trigger Windows SmartScreen and macOS Gatekeeper warnings.
