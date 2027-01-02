# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

SolidDraft 23dcd5185bebcda4cd7d4518d5ed7e24d663deee with Catallax c8075d682dc0443fdf7486a26f0fe82f7067a91b, 2 January 2027. The 3D Builds files, the assemblies and 303 census files were scored on GitHub Ubuntu runners. The census archive then stopped answering, so the other 2,697 census files were scored from a copy of it on a shared 72-thread Linux build machine that was often busier than it has threads.

Scored with program a238097918be (3439 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 3000 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **410 of 422** | **2811 of 2999** | **12 of 12** |
| opens | 422 of 422 | 2978 of 2999 | 12 of 12 |
| shape | 420 of 422 | 2827 of 2890 | 12 of 12 |
| draws | 422 of 422 | 2970 of 2999 | 12 of 12 |
| tolerance | 422 of 422 | 2987 of 2999 | 12 of 12 |
| reopens | 422 of 422 | 2983 of 2999 | 12 of 12 |
| hole | 403 of 415 | 2832 of 2918 | 12 of 12 |
| Not fully judged, so without full marks: OpenCASCADE could not decide | 0 | 95 | 0 |
| Opens and draws in 10 s and 2048 MB | 417 of 422 | 2884 of 2999 | 12 of 12 |
| Bodies, and exact ones | 890, 325 | 19479, 3855 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 235 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 27: shape, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (2): aet-001, aet-003

census (25): 00000013, 00000084, 00000192, 00000193, 00000204, 00000227, 00000449, 00000497, 00000546, 00000773, 00000977, 00002285, 00003279, 00003612, 00004013, 00004028, 00004508, 00005360, 00006324, 00006340, 00007694, 00007819, 00009193, 00009848, 00009852

### 17: hole, This hole could not be made, so try another size or place

census (17): 00002141, 00002619, 00004165, 00004248, 00004479, 00004941, 00005131, 00005395, 00005831, 00006568, 00007712, 00007755, 00008710, 00008873, 00009187, 00009201, 00009679

### 17: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (10): aet-002, aet-004, aet-005, aet-006, aet-007, az9-001, gas-001, gas-002, gas-003, nir-285

census (7): 00001868, 00004166, 00004167, 00005410, 00006491, 00009394, 00009709

### 9: opens, a loose surface is left out: This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (9): 00000217, 00000402, 00002089, 00003322, 00005004, 00007084, 00007153, 00009065, 00009446

### 6: draws, a face is left out of the drawing (the face's boundary crosses itself)

census (6): 00005476, 00006605, 00007578, 00007583, 00008888, 00009790

### 6: opens, opening takes over 300 s

census (6): 00000414, 00000959, 00002986, 00003171, 00004611, 00006483

### 5: shape, The file does not say for sure on which side of one of its faces the material of this body is, so mark that face and ask for the part to be exported again

census (5): 00001804, 00002824, 00003140, 00007177, 00009203

### 4: draws, a drawn face is folded

census (4): 00003636, 00005573, 00007662, 00008660

### 4: opens, opening takes over 4096 MB

census (4): 00005586, 00005641, 00005642, 00009272

### 3: hole, after the hole a face is left out of the drawing

census (3): 00009484, 00009983, 00009985

### 2: draws, a face is left out of the drawing (a boundary comes back to its start at another place)

census (2): 00005729, 00005855

### 2: draws, the drawn mesh does not have the size of the body

census (2): 00008582, 00009442

### 2: reopens, saving and reopening takes over 4096 MB

census (2): 00009205, 00009213

### 2: shape, area differs from OpenCASCADE

census (2): 00004878, 00004880

### 1: draws, a face is left out of the drawing (source face has no previewable interior)

census (1): 00006499

### 1: draws, measuring takes over 4096 MB

census (1): 00005427

### 1: hole, The part would touch itself there, with no thickness in between. Move it or change its size

census (1): 00002768

### 1: hole, This shape could not be displayed, so try suppressing a feature

census (1): 00009771

### 1: hole, after the hole the part has no volume

census (1): 00006407

### 1: hole, reopening with the hole takes over 300 s

census (1): 00004180

### 1: hole, the hole takes over 4096 MB

census (1): 00008058

### 1: opens, This file could not be read as a STEP solid

census (1): 00003087

### 1: opens, a loose surface is left out: This STEP file could not be opened as a closed solid. Check its faces and edges, or export it again

census (1): 00009395

### 1: shape, The file does not say for sure on which side of face X the material of this body is, so mark that face and ask for the part to be exported again

census (1): 00008602

### 1: shape, a body is not where the file has it

census (1): 00006180

### 1: shape, the written STEP file has another volume

census (1): 00000419

### 1: shape, the written STEP file is not valid in OpenCASCADE

census (1): 00004576

## Not fully judged

OpenCASCADE could not decide something about these files, so that counts neither way.

- 82: OpenCASCADE does not read the file whole: census 00000085, census 00000194, census 00000225, census 00000803, census 00001032, census 00001077, census 00001355, census 00001467, census 00001576, census 00001608, census 00001731, census 00001868, census 00001878, census 00001881, census 00001889, census 00002141, census 00002382, census 00002449, census 00002484, census 00002563, census 00002619, census 00002811, census 00003148, census 00003341, census 00003608, census 00003701, census 00003752, census 00003854, census 00003875, census 00003969, census 00003985, census 00004163, census 00004165, census 00004166, census 00004167, census 00004479, census 00004483, census 00004729, census 00004941, census 00005410, census 00005485, census 00005486, census 00005583, census 00005594, census 00005606, census 00005838, census 00005860, census 00005986, census 00006257, census 00006295, census 00006325, census 00006377, census 00006402, census 00006434, census 00006499, census 00006543, census 00006613, census 00006755, census 00007248, census 00007512, census 00007623, census 00007624, census 00007627, census 00007803, census 00008292, census 00008382, census 00008487, census 00008543, census 00009202, census 00009205, census 00009206, census 00009213, census 00009261, census 00009394, census 00009401, census 00009509, census 00009511, census 00009588, census 00009590, census 00009600, census 00009721, census 00009991
- 4: OpenCASCADE reads a body otherwise, and its mesh, which could say which is right, ran out of time: census 00002490, census 00003469, census 00003650, census 00005861
- 4: the volumes differ by no more than the doubt of OpenCASCADE's own reading: census 00000421, census 00003693, census 00006407, census 00009391
- 2: OpenCASCADE reads another number of closed surface shells than SolidDraft takes for solids: census 00000623, census 00004332
- 1: OpenCASCADE did not read the file: census 00000533
- 1: OpenCASCADE takes over 900 s: census 00006256
- 1: OpenCASCADE was stopped after 59 minutes, still reading the file: census 00009119

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00005427 | 315.26 | 3747 |
| census | 00007694 | 230.34 | 837 |
| census | 00009213 | 130.51 | 1082 |
| census | 00000402 | 124.79 | 1158 |
| census | 00004180 | 120.57 | 295 |
| census | 00008660 | 90.97 | 1558 |
| census | 00007662 | 84.86 | 1020 |
| census | 00005697 | 83.22 | 202 |
| census | 00009705 | 79.08 | 1570 |
| census | 00000623 | 74.12 | 466 |
| census | 00004332 | 72.77 | 473 |
| census | 00000217 | 71.47 | 508 |
| census | 00009205 | 71.27 | 1553 |
| census | 00002490 | 70.27 | 401 |
| census | 00001355 | 69.62 | 1002 |
| census | 00003862 | 67.48 | 1635 |
| census | 00006159 | 66.88 | 281 |
| census | 00005476 | 61.06 | 581 |
| census | 00003577 | 59.58 | 716 |
| census | 00001761 | 57.57 | 276 |
| census | 00009392 | 55.58 | 298 |
| census | 00008888 | 53.36 | 626 |
| census | 00001054 | 52.21 | 1033 |
| census | 00000569 | 51.09 | 277 |
| census | 00000773 | 48.62 | 295 |
| census | 00008321 | 43.76 | 119 |
| census | 00006295 | 43.69 | 370 |
| census | 00004044 | 38.88 | 207 |
| census | 00005410 | 34.89 | 575 |
| census | 00004105 | 34.35 | 137 |
| census | 00007712 | 34.32 | 369 |
| census | 00001125 | 34.29 | 372 |
| census | 00000964 | 33.99 | 197 |
| census | 00002089 | 32.0 | 365 |
| census | 00008382 | 31.16 | 459 |
| census | 00006379 | 30.9 | 334 |
| census | 00004337 | 29.47 | 408 |
| census | 00000702 | 28.3 | 156 |
| census | 00000899 | 27.88 | 702 |
| census | 00000449 | 27.48 | 254 |
| census | 00009193 | 26.9 | 803 |
| 3d-builds | aut-001 | 25.91 | 182 |
| census | 00000187 | 25.89 | 691 |
| census | 00009852 | 25.03 | 357 |
| census | 00005604 | 24.63 | 264 |
| census | 00001576 | 24.48 | 176 |
| census | 00000193 | 24.31 | 175 |
| census | 00004508 | 24.28 | 174 |
| census | 00009848 | 23.97 | 357 |
| census | 00000084 | 23.44 | 325 |
| census | 00004179 | 23.06 | 289 |
| 3d-builds | tur-001 | 21.93 | 409 |
| census | 00000046 | 21.86 | 704 |
| census | 00009395 | 21.79 | 621 |
| census | 00003322 | 21.03 | 227 |
| census | 00009442 | 20.84 | 776 |
| census | 00000099 | 20.68 | 201 |
| census | 00000286 | 20.34 | 553 |
| census | 00009125 | 19.88 | 666 |
| census | 00004761 | 19.74 | 152 |
| census | 00009206 | 19.28 | 575 |
| census | 00000192 | 19.14 | 170 |
| census | 00000482 | 18.64 | 300 |
| census | 00005293 | 18.39 | 135 |
| census | 00000227 | 18.09 | 168 |
| 3d-builds | gas-001 | 17.99 | 204 |
| census | 00005665 | 17.68 | 109 |
| census | 00000891 | 17.47 | 138 |
| census | 00002336 | 17.32 | 200 |
| census | 00001678 | 17.09 | 416 |
| census | 00001610 | 16.69 | 361 |
| census | 00009446 | 16.5 | 355 |
| census | 00000677 | 16.22 | 112 |
| census | 00007387 | 15.92 | 130 |
| census | 00002511 | 15.87 | 104 |
| census | 00009282 | 15.87 | 406 |
| census | 00003140 | 15.52 | 538 |
| census | 00003610 | 15.45 | 146 |
| census | 00005004 | 15.41 | 162 |
| census | 00000204 | 15.16 | 175 |
| census | 00008058 | 14.44 | 777 |
| census | 00007373 | 14.34 | 144 |
| census | 00007372 | 14.3 | 143 |
| census | 00007404 | 14.18 | 124 |
| census | 00009394 | 14.0 | 183 |
| census | 00005739 | 13.9 | 152 |
| census | 00002993 | 13.59 | 264 |
| 3d-builds | gas-002 | 13.48 | 172 |
| census | 00000497 | 13.47 | 171 |
| census | 00005573 | 12.81 | 287 |
| census | 00009850 | 12.65 | 155 |
| census | 00000432 | 12.5 | 356 |
| census | 00007371 | 12.44 | 138 |
| census | 00008586 | 12.18 | 128 |
| census | 00003761 | 12.12 | 92 |
| census | 00001804 | 11.83 | 540 |
| census | 00001290 | 11.71 | 99 |
| census | 00001357 | 11.68 | 178 |
| census | 00000155 | 11.39 | 177 |
| census | 00006404 | 11.35 | 477 |
| census | 00007393 | 11.29 | 112 |
| census | 00002080 | 11.07 | 240 |
| census | 00005855 | 10.82 | 198 |
| census | 00004262 | 10.63 | 651 |
| census | 00000977 | 10.25 | 309 |
| census | 00006377 | 10.24 | 406 |
| 3d-builds | lou-001 | 10.21 | 156 |
| census | 00001226 | 10.11 | 167 |
| census | 00004028 | 10.11 | 123 |
