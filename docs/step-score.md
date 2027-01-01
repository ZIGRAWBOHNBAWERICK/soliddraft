# STEP import score

`ci/step_score.py` scores how SolidDraft takes the STEP files of three public sets. It is step 7.20 of the [roadmap](../ROADMAP.md). The [recorded results](evidence/step-score.md) list every file without full marks under its cause.

## The files

| List | Files | Source |
| --- | ---: | --- |
| [`3d-builds`](../ci/step-sets/3d-builds.tsv) | 422 | parts made with Claude 3D Builds and shared on GitHub, each at a fixed commit |
| [`census`](../ci/step-sets/census.tsv) | 3,000 | the frozen sample of ABC chunk 0000 that Catallax's STEP census uses |
| [`assemblies`](../ci/step-sets/assemblies.tsv) | 17 | the AP214 files of STEPcode |

A list holds each file's id, SHA-256 and address. The files belong to their authors, so none is stored here or kept as a CI artifact. The script fetches them and refuses a file whose hash has changed. The census comes in one archive of 1.6 GB. Some of its files also have an address of their own on a mirror, and those are fetched from there. To use a copy of the archive you already have, put it in the files folder as `census.7z`.

## The points

A file has one point for each item. An item that does not apply is not counted: a hole on a part with no flat face. A file with no body, such as an assembly that only names other files, is not scored. An item the run never reached is lost.

Some of it only OpenCASCADE can tell. Where it does not read a file whole, or stops, the item is not judged: no point is lost, but the file has no full marks either, and the results list it apart. The same holds for a volume it cannot give. A body OpenCASCADE cannot build, such as a declared solid left as loose faces, is not judged, never lost: its loose faces are not counted as loose surfaces SolidDraft left out. OpenCASCADE's volumes and areas are taken by adaptive integration (Gauss-Kronrod for volume), with the relative error it reports; a difference within that error is agreement. If its integral and fine mesh disagree on area, or a closed surface shell count differs from the solids SolidDraft takes for them, that is not judged either. Where faces in a file do not meet, its integral changes with the point it is summed about. If our volume and its differ by less than it moves when that point moves by the size of the solid, or by that instability in the written file, shape is not judged.

| Item | What earns the point |
| --- | --- |
| opens | Every body the file declares opens: each solid as a solid, and each loose surface too. The count comes from the file's text. A loose surface in a set of curves is counted by OpenCASCADE only when it built every declared solid. A closed shell of a surface model bounds a volume, and SolidDraft takes it for a solid: it then counts as one, here and below, and total bodies decide whether one is missing or extra. |
| shape | OpenCASCADE finds the same solids in the file and in the STEP file SolidDraft writes back: as many, all valid, with volume within 0.1% or OpenCASCADE's own adaptive error. The volume and area SolidDraft shows agree with the source too, and an area agrees if either OpenCASCADE reading does. Each body is also where the file has it, in what SolidDraft shows and in what it writes: its centre within 0.1% of its size, its box within 0.5%, and its inertia within 0.5%, which tells of a bore that moved while every size stayed. Where the OpenCASCADE integral puts it elsewhere, a fine mesh of the same solid has the last word, and where that mesh runs out of time, a place or a written volume that differs is left unjudged. A promoted closed shell is compared with OpenCASCADE's closed shells when their counts agree; where they do not, neither is judged. Bodies are paired by place first, then by size, and mirror images by inertia. An assembly's placed volume and places must agree as a whole. |
| draws | The mesh the window draws is closed, so no face is missing, no face is folded where it could be seen (over a 100,000th of the area), it is where the body is, and it encloses the body's volume within 5%, which is what a coarse mesh of a curved part may lose. |
| tolerance | Every body is exact, or gives the widest gap between its faces with every edge measured. A body with no edge, a ball in one face, has no gap to give. |
| reopens | A fresh session opens the saved part and finds the same bodies, faces, edges, size, place and stated gap, and draws them. |
| hole | One blind hole in the roomiest flat face of each part. It may take no more than the drill itself, and what OpenCASCADE takes when it drills the same hole. A body that SolidDraft does not weigh shows no volume, so the written files alone say what its hole took. No solid that was valid there before the hole may be invalid after it, and the result must draw closed and survive a save. Where OpenCASCADE reads another number of solids than the file declares, only what SolidDraft itself shows is judged, and the hole has no point to lose or win on its word. The written file must have the hole: of 400 points in and round the drill at most 2% may be wrong, however small the hole is beside the part. |

For an assembly every part must earn the item, and the shape and reopens items also look at the assembly as a whole.

OpenCASCADE is not always right either. Where the two disagree on a volume or a place, the script asks it for finer and finer meshes of the same solid, because its integral over some threads and splines is off by more than 0.1%. Each mesh is four times as near as the one before, which tells where they lead. It stops once three such answers agree: two from coarse meshes can agree short of the answer. Where they disagree on a hole, it counts how many of 600 points in the drill lie in the material. SolidDraft must agree with one of its two answers.

The time and memory to open and draw are recorded beside the points and cost none. They come from whatever machine ran the score, so they are not a timing measurement.

## Running it

`soliddraft step-check FILE --out FOLDER` takes one file through the app's own open, draw, export, save and hole, and prints what it measured. The script runs it for each file in a process of its own, stops it when one step takes over 300 seconds or it holds 4 GB, runs OpenCASCADE on the same files and compares.

On GitHub, for all three sets or a sample of 100:

```sh
gh workflow run step-score.yml --ref <branch>
gh workflow run step-score.yml --ref <branch> -f sample=100 -f shards='[0,1]' -f of=2
```

`shards` names the shards to run and `of` how many the files are split in, so one shard can run again by itself. `only` scores the files with the given ids and nothing else. `build_run` takes the program from an earlier run, which saves the build when only the script changed. Each shard first breaks a good file on purpose and stops if the score does not see the fault: a missing body, face or loose surface, a volume 0.4% off, a body that moved, and a bore that moved with every size unchanged.

On your own machine:

```sh
cargo build --release -p soliddraft-cli
python3.12 -m venv ocp && python3 ci/fetch.py pip ocp-8.0 ocp/bin/python
python3 ci/step_score.py run all files results.jsonl --soliddraft target/release/soliddraft --python ocp/bin/python --jobs 8
python3 ci/step_score.py report docs/evidence/step-score.md results.jsonl --engine 'What was run'
```

The run adds one line a file, so a run that was stopped goes on where it was. Each line names the program that made it, and another program scores every file again. A result keeps what both programs said, and `report` judges it again, so a change to the judging needs no new run. `report` takes any number of result files and writes the page and one table for each set. A file scored more than once counts by its last result. The page says which programs its results come from. Run it again after an engine change and compare the tables.

## Known causes

Found in the run of this record: SolidDraft d4182ae75 with Catallax 77a672a53. The [recorded results](evidence/step-score.md) name every file, and what each one loses.

| Cause | What it is | Where |
| --- | --- | --- |
| An edge has no measured gap | The part opens and draws, but the engine cannot say of every edge how far apart its two faces are there. It is the largest cause. The engine of this record misses gaps that the engine before it measured, some between two flat faces. [Catallax pull request 989](https://github.com/BohnBawerick/catallax/pull/989) fixes that, and is not in this build. | engine |
| Opening takes minutes or gigabytes | While opening, the engine also tries to prove the part exact, in very long exact numbers. That is where most of the time and the memory go. | engine |
| A loose surface is left out | Beside its solids the file holds a surface that closes nothing. It opens as a surface body where the engine's exact or numerical builder takes it. Where only a tolerance would, the engine keeps no more than the file's own words of it, and the import report says that it did not open. | engine |
| A drawn face is folded | The mesh of a curved face turns back on itself over a small area. | engine |
| A body cannot be weighed | It opens and draws. Its faces do not close, or the file does not say for sure on which side of a face the material is. | engine |
| A hole could not be made | A flat face has room for the hole and the hole is refused. | not looked into |
| A flat face is not known as flat | It is written as a flat spline sheet, so no hole could start on it. This is fixed after the build of this record. | program |

A hole that also cut what stood in front of its face was the largest cause before this engine. The drill starts at the face now.

Why some drilled parts are not valid in OpenCASCADE, or have no volume, has not been looked into.

OpenCASCADE is not always right. In `HEAD_BACK` it reads half of an inner dome as the rest of the ball: SolidDraft's volume of 23,631 mm³ is the part's, and OpenCASCADE's 880,933 mm³ is not. That known misread is named in the script's `KNOWN_MISREAD`: its source reading is no witness, and its shape is judged from the STEP file SolidDraft writes back, which the adaptive method reads at 23,630.95 mm³. In census file `00000421` its two answers are 350.9 and 344.2 mm³. The faces as the file trims them hold 357.3 mm³, and SolidDraft says 357.0; the adaptive method is used for volumes, with its own error.
