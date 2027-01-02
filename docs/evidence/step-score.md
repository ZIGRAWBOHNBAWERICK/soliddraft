# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

SolidDraft 23dcd5185bebcda4cd7d4518d5ed7e24d663deee with Catallax c8075d682dc0443fdf7486a26f0fe82f7067a91b, GitHub Ubuntu runners, 2 January 2027.

Scored with program a238097918be (3439 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 305 | 17 |
| Not fetched | 0 | 2695 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **410 of 422** | **280 of 304** | **12 of 12** |
| opens | 422 of 422 | 300 of 304 | 12 of 12 |
| shape | 420 of 422 | 280 of 296 | 12 of 12 |
| draws | 422 of 422 | 301 of 304 | 12 of 12 |
| tolerance | 422 of 422 | 302 of 304 | 12 of 12 |
| reopens | 422 of 422 | 302 of 304 | 12 of 12 |
| hole | 403 of 415 | 288 of 300 | 12 of 12 |
| Not fully judged, so without full marks: OpenCASCADE could not decide | 0 | 8 | 0 |
| Opens and draws in 10 s and 2048 MB | 418 of 422 | 276 of 304 | 12 of 12 |
| Bodies, and exact ones | 890, 325 | 3723, 496 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 3 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 13: shape, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (2): aet-001, aet-003

census (11): 00000013, 00000084, 00000192, 00000193, 00000204, 00000227, 00000449, 00000497, 00000546, 00000773, 00000977

### 10: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (10): aet-002, aet-004, aet-005, aet-006, aet-007, az9-001, gas-001, gas-002, gas-003, nir-285

### 2: opens, a loose surface is left out: This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (2): 00000217, 00000402

### 2: opens, opening takes over 300 s

census (2): 00000414, 00000959

### 1: shape, the written STEP file has another volume

census (1): 00000419

## Not fully judged

OpenCASCADE could not decide something about these files, so that counts neither way.

- 4: OpenCASCADE does not read the file whole: census 00000085, census 00000194, census 00000225, census 00000803
- 1: OpenCASCADE did not read the file: census 00000533
- 1: OpenCASCADE reads another number of closed surface shells than SolidDraft takes for solids: census 00000623
- 1: a centre differs where OpenCASCADE does not find the volume well enough to say where the centre is: census 00000432
- 1: the volumes differ by no more than the doubt of OpenCASCADE's own reading: census 00000421

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00000402 | 97.02 | 1159 |
| census | 00000623 | 75.8 | 466 |
| census | 00000217 | 68.84 | 509 |
| census | 00000773 | 62.72 | 295 |
| census | 00000569 | 60.23 | 276 |
| census | 00000449 | 42.4 | 254 |
| census | 00000187 | 40.11 | 691 |
| census | 00000899 | 37.05 | 703 |
| census | 00000964 | 35.35 | 195 |
| census | 00000286 | 31.27 | 553 |
| census | 00000702 | 28.69 | 157 |
| census | 00000497 | 27.19 | 171 |
| census | 00000084 | 26.99 | 325 |
| census | 00000192 | 25.04 | 170 |
| census | 00000099 | 24.47 | 201 |
| census | 00000193 | 24.13 | 174 |
| 3d-builds | aut-001 | 23.54 | 182 |
| census | 00000482 | 22.2 | 299 |
| census | 00000677 | 20.86 | 112 |
| 3d-builds | tur-001 | 20.25 | 409 |
| census | 00000085 | 19.86 | 190 |
| census | 00000227 | 19.57 | 172 |
| census | 00000204 | 14.84 | 176 |
| census | 00000891 | 12.76 | 139 |
| 3d-builds | lou-001 | 12.25 | 156 |
| census | 00000236 | 11.97 | 407 |
| census | 00000046 | 11.96 | 706 |
| census | 00000547 | 10.96 | 549 |
| 3d-builds | gas-001 | 10.93 | 204 |
| census | 00000977 | 10.39 | 305 |
