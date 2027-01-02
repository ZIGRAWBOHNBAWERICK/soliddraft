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

Some of it only OpenCASCADE can tell. Where it does not read a file whole, or stops, the item is not judged: no point is lost, but the file has no full marks either, and the results list it apart. In the recorded run 95 of the 2,999 census files with a body are not fully judged, and none of the other two sets. For 82 of them OpenCASCADE does not read the file whole. It was stopped by hand on two census files that it was still reading after about an hour: `00009119` is not judged for that, and `00006483` did not open in SolidDraft within the limit, so none of its points hung on OpenCASCADE.

A difference is excused only where it lies inside the doubt of a reading. OpenCASCADE's volumes are taken by adaptive Gauss-Kronrod integration, and its areas by adaptive integration, both to a relative 1e-6 and with the error it reports. A volume is in doubt by that error and, where faces in a file do not meet, by how far the sum moves when the point it is taken about moves by the size of the solid. An area is in doubt between the integral and the fine mesh, and within the integral's error. A difference inside the doubt is not judged, and one beyond it is lost. The doubts of the reading of the source and of the written file do not add up. A doubt about a volume says nothing about a place. What SolidDraft itself cannot weigh is lost, whatever OpenCASCADE reads.

| Item | What earns the point |
| --- | --- |
| opens | Every body the file declares opens: each solid as a solid, and each shell of a surface model as a surface body, with all its faces. Both counts come from the file's text. A closed shell of a surface model bounds a volume, and SolidDraft takes it for a solid: it then counts as one, here and below. A solid that no such shell accounts for is a solid the file does not have. Surfaces in a set of curves are counted by OpenCASCADE, and only where it built every declared solid. |
| shape | OpenCASCADE finds the same solids in the file and in the STEP file SolidDraft writes back: as many, all valid and of the same volume within 0.1%, with every face of a surface body written too. The volume SolidDraft shows agrees within 0.1%, and its area within 0.5% of the integral or of the fine mesh. Each body is also where the file has it, in what SolidDraft shows and in what it writes: its box within 0.5% of its size, its centre within 0.1%, and its inertia within 0.5%, which tells of a bore that moved while every size stayed. The box comes from triangles and needs no integral. A corner of a triangle that does not lie on its own face is left out of it: OpenCASCADE's mesher can leave one at the origin. A centre that differs where no reading of OpenCASCADE's finds the body's volume is not judged. A closed shell taken for a solid is compared with OpenCASCADE's closed shells when their counts agree; where they do not, the shells are not judged, and what is written of them is held to what SolidDraft shows. Bodies are paired by box first, then by centre and size, and mirror images by inertia. An assembly's placed volume and places must agree as a whole. |
| draws | The mesh the window draws is closed, so no face is missing, no face is folded where it could be seen (over a 100,000th of the area), it is where the body is, and it encloses the body's volume within 5%, which is what a coarse mesh of a curved part may lose. |
| tolerance | Every body is exact, or gives the widest gap between its faces with every edge measured. A body with no edge, a ball in one face, has no gap to give. |
| reopens | A fresh session opens the saved part and finds the same bodies, faces, edges, size, place and stated gap, and draws them. |
| hole | One blind hole in the roomiest flat face of each part. It may take no more than the drill itself, and what OpenCASCADE takes when it drills the same hole. A body that SolidDraft does not weigh shows no volume, so the written files alone say what its hole took. No solid that was valid there before the hole may be invalid after it, and the result must draw closed and survive a save. Where OpenCASCADE reads another number of solids than the file declares, only what SolidDraft itself shows is judged, and the hole has no point to lose or win on its word. The written file must have the hole: of 400 points in and round the drill at most 2% may be wrong, however small the hole is beside the part. |

For an assembly every part must earn the item, and the shape and reopens items also look at the assembly as a whole.

OpenCASCADE is not always right either. Where the two disagree on a volume, an area or a place, or where its own doubt leaves a file unjudged, the script asks it for finer and finer meshes of the same solid, because its integral over some threads and splines is off by more than 0.1%. Each mesh is four times as near as the one before, which tells where they lead. It stops once three such answers agree: two from coarse meshes can agree short of the answer. The bodies of the written file are meshed then too, and mesh is compared with mesh. Where such a mesh runs out of time or memory, a volume or a centre that differs is not judged. Where the two disagree on a hole, it counts how many of 600 points in the drill lie in the material. SolidDraft must agree with one of its two answers.

The time and memory to open and draw are recorded beside the points and cost none. They come from whatever machine ran the score, so they are not a timing measurement. The limit on one step is different: a file that runs over it loses the points from there on, so a busy machine can cost a slow file a point that it keeps on a quiet one. In the recorded run eight census files lose a point to the 300 seconds and nine to the 4 GB. Five of the eight ran over on GitHub runners or on the build machine at a normal load. `00004180`, `00006483` and `00007694` ran while that machine was loaded past its threads, and may keep the point on a quiet one.

## Running it

`soliddraft step-check FILE --out FOLDER` takes one file through the app's own open, draw, export, save and hole, and prints what it measured. The script runs it for each file in a process of its own, stops it when one step takes over 300 seconds or it holds 4 GB, runs OpenCASCADE on the same files and compares. OpenCASCADE judges and is not judged, so it may take 900 seconds over one step.

On GitHub, for all three sets or a sample of 100:

```sh
gh workflow run step-score.yml --ref <branch>
gh workflow run step-score.yml --ref <branch> -f sample=100 -f shards='[0,1]' -f of=2
```

`shards` names the shards to run and `of` how many the files are split in, so one shard can run again by itself. `only` scores the files with the given ids and nothing else. `build_run` takes the program from an earlier run, which saves the build when only the script changed. Each shard first scores files made on the spot and stops unless each broken one loses its point and each good one keeps full marks: a missing body, solid face, surface or face of a surface, a volume 0.3% and 0.4% off, a body moved by 1 mm and by 30 mm, a bore moved with every size unchanged, two bodies fused, a solid opened as loose faces, and a solid in the place of a surface. `ci/test_step_score.py` plants the faults that show only in what the two programs say.

On your own machine:

```sh
cargo build --release -p soliddraft-cli
python3.12 -m venv ocp && python3 ci/fetch.py pip ocp-8.0 ocp/bin/python
python3 ci/step_score.py run all files results.jsonl --soliddraft target/release/soliddraft --python ocp/bin/python --jobs 8
python3 ci/step_score.py report docs/evidence/step-score.md results.jsonl --engine 'What was run'
```

The run adds one line a file, so a run that was stopped goes on where it was. Each line names the program that made it, and another program scores every file again. A result keeps what both programs said, and `report` judges it again, so a change to the judging needs no new run. `report` takes any number of result files and writes the page and one table for each set. A file scored more than once counts by its last result. The page says which programs its results come from. Run it again after an engine change and compare the tables.

## Known causes

The [recorded results](evidence/step-score.md) name every file without full marks under its cause. What lies behind each cause in SolidDraft or its engine has not been looked into for this record.

One loss is not settled. In census file `00006180` OpenCASCADE's integral puts the centre of mass 0.22% of the part's size from where SolidDraft has it. OpenCASCADE's own fine mesh puts the centre where SolidDraft does, but gives another volume and area, so it is no witness, and the file loses the shape point.

## The two misreads

For two files OpenCASCADE is shown to misread the source, and its reading gives way to what the file's own surfaces hold. The script names them in `KNOWN_MISREAD`. Everything SolidDraft shows and writes is held to these values as to any other file's reading.

`HEAD_BACK` of the assemblies set is a 1 mm hemispherical shell (radii 59 and 60 mm about x = 250 mm) with a tube (radii 17 and 18 mm) from x = 180 mm to the outer sphere. The file is in inches. Its 12 faces lie on those two spheres, on those two cylinders about the x axis and on planes at x = 180 and 250 mm, and the bore of the tube ends on a cap of the outer sphere. Those surfaces, as the file states them, hold 2/3 π (60³ - 59³) = 22,244.6 mm³ in the shell and the integral of 2πρ (70 - √(3600 - ρ²)) dρ from 17 to 18 = 1,386.7 mm³ in the tube: 23,631.2 mm³ in all, with 47,634 mm² of area, the centre at x = 218.26 mm and a box from (180, -60, -60) to (250, 60, 60). No CAD kernel is needed for any of it. OpenCASCADE takes half of the inner dome for the rest of the ball and reads 880,933 mm³. All of them stand in for its reading of this file.

Census file `00008579` is a body shaped like a computer mouse, 88 mm wide. One of its faces lies on a sphere of 2.54 mm radius about (0, -48.26, 0) mm and has one loop, round the sphere at z = 0. The face has the sense of its sphere, outward from the centre, and the loop runs anticlockwise seen from +z, so by ISO 10303-42 the face is the half above: a knob that reaches z = 2.54 mm. OpenCASCADE takes the half below, a dimple. It reads a body that ends at z = 0 and holds 68.5 mm³ less than it reads of the file SolidDraft writes, which is twice the knob. The surfaces of the file give a box from (-43.994, -50.8, -50.8) to (43.994, 88.9, 2.54) mm, and that box stands in for OpenCASCADE's. Its volume, area and centre are within the limits either way, so they stay.
