# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

SolidDraft 23dcd5185bebcda4cd7d4518d5ed7e24d663deee with Catallax c8075d682dc0443fdf7486a26f0fe82f7067a91b, GitHub Ubuntu runners, 1 January 2027; re-judged fairly from the kept results and HEAD_BACK, 00006407 and 00002831 run again with the adaptive method on 2 January 2027.

Scored with program a238097918be (3439 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 3000 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **409 of 422** | **2754 of 2999** | **12 of 12** |
| opens | 422 of 422 | 2979 of 2999 | 12 of 12 |
| shape | 419 of 422 | 2766 of 2878 | 12 of 12 |
| draws | 422 of 422 | 2970 of 2999 | 12 of 12 |
| tolerance | 422 of 422 | 2987 of 2999 | 12 of 12 |
| reopens | 422 of 422 | 2983 of 2999 | 12 of 12 |
| hole | 403 of 415 | 2832 of 2917 | 12 of 12 |
| Not fully judged, so without full marks: OpenCASCADE gave no answer | 0 | 122 | 0 |
| Opens and draws in 10 s and 2048 MB | 416 of 422 | 2888 of 2999 | 12 of 12 |
| Bodies, and exact ones | 890, 325 | 19479, 3855 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 235 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 39: shape, the written STEP file has another volume

census (39): 00000023, 00000419, 00000421, 00001581, 00001610, 00001945, 00002048, 00002447, 00002559, 00002622, 00002700, 00002804, 00002952, 00003584, 00003977, 00004070, 00004248, 00004337, 00004544, 00004560, 00005169, 00005395, 00005687, 00005769, 00005789, 00005794, 00006612, 00007020, 00007869, 00008034, 00008189, 00008288, 00008375, 00009119, 00009391, 00009586, 00009594, 00009596, 00009900

### 27: shape, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (2): aet-001, aet-003

census (25): 00000013, 00000084, 00000192, 00000193, 00000204, 00000227, 00000449, 00000497, 00000546, 00000773, 00000977, 00002285, 00003279, 00003612, 00004013, 00004028, 00004508, 00005360, 00006324, 00006340, 00007694, 00007819, 00009193, 00009848, 00009852

### 17: hole, This hole could not be made, so try another size or place

census (17): 00001804, 00002141, 00002619, 00003140, 00004165, 00004479, 00004941, 00005131, 00005831, 00006568, 00007712, 00007755, 00008710, 00008873, 00009187, 00009201, 00009679

### 17: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (10): aet-002, aet-004, aet-005, aet-006, aet-007, az9-001, gas-001, gas-002, gas-003, nir-285

census (7): 00001868, 00004166, 00004167, 00005410, 00006491, 00009394, 00009709

### 9: opens, a loose surface is left out: This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (9): 00000217, 00000402, 00002089, 00003322, 00005004, 00007084, 00007153, 00009065, 00009446

### 7: shape, the written STEP file has a body in another place

3d-builds (1): tur-001

census (6): 00001645, 00003575, 00005510, 00006319, 00007503, 00007524

### 6: draws, a face is left out of the drawing (the face's boundary crosses itself)

census (6): 00005476, 00006605, 00007578, 00007583, 00008888, 00009790

### 6: opens, opening takes over 300 s

census (6): 00000414, 00000959, 00002986, 00003171, 00004611, 00006483

### 6: shape, volume differs from OpenCASCADE

census (6): 00003463, 00003469, 00003590, 00003622, 00003650, 00008388

### 4: draws, a drawn face is folded

census (4): 00003636, 00005573, 00007662, 00008660

### 3: hole, after the hole a face is left out of the drawing

census (3): 00009484, 00009983, 00009985

### 3: opens, opening takes over 4096 MB

census (3): 00005641, 00005642, 00009272

### 3: shape, The file does not say for sure on which side of one of its faces the material of this body is, so mark that face and ask for the part to be exported again

census (3): 00002824, 00007177, 00009203

### 2: draws, a face is left out of the drawing (a boundary comes back to its start at another place)

census (2): 00005729, 00005855

### 2: draws, measuring takes over 4096 MB

census (2): 00005427, 00005586

### 2: draws, the drawn mesh does not have the size of the body

census (2): 00008582, 00009442

### 2: reopens, saving and reopening takes over 4096 MB

census (2): 00009205, 00009213

### 2: shape, area differs from OpenCASCADE

census (2): 00004878, 00004880

### 1: draws, a face is left out of the drawing (source face has no previewable interior)

census (1): 00006499

### 1: hole, The part would touch itself there, with no thickness in between. Move it or change its size

census (1): 00002768

### 1: hole, This shape could not be displayed, so try suppressing a feature

census (1): 00009771

### 1: hole, after the hole the part has no volume

census (1): 00006407

### 1: hole, the hole takes over 4096 MB

census (1): 00008058

### 1: opens, This file could not be read as a STEP solid

census (1): 00003087

### 1: opens, a loose surface is left out: This STEP file could not be opened as a closed solid. Check its faces and edges, or export it again

census (1): 00009395

### 1: shape, The file does not say for sure on which side of face X the material of this body is, so mark that face and ask for the part to be exported again

census (1): 00008602

### 1: shape, a body is not where the file has it

census (1): 00008579

### 1: shape, the written STEP file is not valid in OpenCASCADE

census (1): 00004576

## Not fully judged

OpenCASCADE gave no answer here, which says nothing about SolidDraft.

- 84: OpenCASCADE does not read the file whole: census 00000085, census 00000194, census 00000225, census 00000803, census 00001032, census 00001077, census 00001355, census 00001467, census 00001576, census 00001608, census 00001731, census 00001804, census 00001868, census 00001878, census 00001881, census 00001889, census 00002141, census 00002382, census 00002449, census 00002484, census 00002563, census 00002619, census 00002811, census 00003140, census 00003148, census 00003341, census 00003608, census 00003701, census 00003752, census 00003854, census 00003875, census 00003969, census 00003985, census 00004163, census 00004165, census 00004166, census 00004167, census 00004479, census 00004483, census 00004729, census 00004941, census 00005410, census 00005485, census 00005486, census 00005583, census 00005594, census 00005606, census 00005838, census 00005860, census 00005986, census 00006257, census 00006295, census 00006325, census 00006377, census 00006402, census 00006434, census 00006499, census 00006543, census 00006613, census 00006755, census 00007248, census 00007512, census 00007623, census 00007624, census 00007627, census 00007803, census 00008292, census 00008382, census 00008487, census 00008543, census 00009202, census 00009205, census 00009206, census 00009213, census 00009261, census 00009394, census 00009401, census 00009509, census 00009511, census 00009588, census 00009590, census 00009600, census 00009721, census 00009991
- 22: OpenCASCADE's volume moves with the point it is summed about by more than the two differ: census 00000419, census 00000421, census 00000977, census 00002089, census 00002101, census 00002433, census 00002831, census 00003693, census 00004337, census 00005170, census 00005263, census 00005687, census 00005861, census 00005985, census 00006180, census 00006407, census 00007583, census 00007662, census 00008058, census 00008600, census 00009119, census 00009790
- 8: OpenCASCADE reads a body otherwise, and its mesh, which could say which is right, ran out of time: census 00000286, census 00001589, census 00002182, census 00002490, census 00003469, census 00003650, census 00005677, census 00006159
- 4: OpenCASCADE reads another number of closed surface shells than SolidDraft takes for solids: census 00000402, census 00000623, census 00004332, census 00009395
- 2: OpenCASCADE's area readings do not agree with each other: census 00004463, census 00007196
- 1: OpenCASCADE did not read the file: census 00000533
- 1: OpenCASCADE takes over 300 s: census 00003057

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00005427 | 251.41 | 3311 |
| census | 00007694 | 244.31 | 822 |
| census | 00009213 | 141.24 | 1077 |
| census | 00000402 | 113.31 | 1159 |
| census | 00004180 | 101.87 | 293 |
| census | 00005586 | 97.66 | 3998 |
| census | 00008660 | 97.03 | 1560 |
| census | 00007662 | 91.59 | 1011 |
| census | 00000773 | 73.15 | 295 |
| census | 00009205 | 70.43 | 1537 |
| census | 00008888 | 68.85 | 627 |
| census | 00004332 | 67.57 | 466 |
| census | 00005697 | 66.15 | 187 |
| census | 00009705 | 65.49 | 1581 |
| census | 00003862 | 64.49 | 1635 |
| census | 00009392 | 63.05 | 296 |
| census | 00008321 | 62.32 | 121 |
| census | 00000623 | 58.3 | 466 |
| census | 00001054 | 57.37 | 1019 |
| census | 00000217 | 56.71 | 510 |
| census | 00001761 | 56.24 | 279 |
| census | 00003577 | 48.01 | 716 |
| census | 00002490 | 46.72 | 399 |
| census | 00001355 | 45.82 | 992 |
| census | 00006159 | 45.74 | 275 |
| census | 00000899 | 42.84 | 704 |
| census | 00006295 | 38.91 | 372 |
| census | 00005476 | 38.36 | 576 |
| census | 00000187 | 37.34 | 691 |
| census | 00000964 | 36.53 | 197 |
| census | 00009193 | 35.66 | 802 |
| census | 00000569 | 33.96 | 276 |
| census | 00007712 | 32.52 | 377 |
| census | 00009125 | 30.44 | 653 |
| census | 00002089 | 30.28 | 364 |
| census | 00000286 | 29.12 | 538 |
| census | 00004105 | 28.61 | 136 |
| census | 00001125 | 28.44 | 371 |
| census | 00006379 | 27.69 | 333 |
| census | 00000192 | 25.94 | 171 |
| census | 00000099 | 25.79 | 201 |
| census | 00008382 | 25.37 | 444 |
| census | 00000449 | 24.65 | 254 |
| census | 00009442 | 24.22 | 766 |
| census | 00009282 | 23.62 | 411 |
| census | 00005665 | 22.87 | 108 |
| census | 00008058 | 22.74 | 765 |
| census | 00005410 | 21.44 | 571 |
| census | 00009848 | 21.37 | 363 |
| census | 00000497 | 20.99 | 171 |
| census | 00009206 | 20.95 | 568 |
| census | 00004337 | 20.33 | 409 |
| census | 00009852 | 19.87 | 356 |
| census | 00004179 | 19.64 | 291 |
| census | 00004044 | 19.56 | 205 |
| census | 00000227 | 19.22 | 170 |
| census | 00000204 | 18.99 | 174 |
| census | 00000046 | 18.97 | 701 |
| 3d-builds | tur-001 | 18.61 | 410 |
| census | 00007372 | 18.58 | 145 |
| census | 00004508 | 18.58 | 175 |
| census | 00002511 | 18.5 | 107 |
| census | 00009446 | 18.33 | 355 |
| census | 00003322 | 18.32 | 228 |
| census | 00004761 | 17.96 | 152 |
| census | 00009395 | 17.6 | 611 |
| census | 00007387 | 17.53 | 130 |
| census | 00000085 | 17.35 | 190 |
| census | 00000482 | 16.93 | 300 |
| census | 00000702 | 16.34 | 157 |
| census | 00000084 | 16.05 | 325 |
| census | 00008586 | 15.93 | 128 |
| census | 00009394 | 15.51 | 173 |
| census | 00002993 | 15.41 | 270 |
| census | 00000193 | 15.4 | 175 |
| 3d-builds | aut-001 | 15.33 | 183 |
| census | 00005739 | 14.71 | 151 |
| 3d-builds | gas-001 | 14.5 | 205 |
| census | 00005004 | 14.35 | 160 |
| census | 00007393 | 14.24 | 115 |
| census | 00005604 | 14.08 | 267 |
| census | 00007373 | 13.58 | 146 |
| census | 00000547 | 13.36 | 548 |
| census | 00007404 | 13.33 | 125 |
| census | 00002336 | 13.29 | 202 |
| census | 00003610 | 13.13 | 146 |
| census | 00000677 | 13.01 | 111 |
| census | 00006377 | 12.62 | 398 |
| census | 00002080 | 12.41 | 246 |
| census | 00000432 | 12.08 | 355 |
| census | 00000891 | 11.93 | 138 |
| census | 00005293 | 11.82 | 133 |
| census | 00004262 | 11.68 | 629 |
| census | 00003761 | 11.63 | 93 |
| census | 00001576 | 11.39 | 178 |
| 3d-builds | lou-001 | 11.29 | 156 |
| census | 00008802 | 11.29 | 145 |
| 3d-builds | pri-001 | 10.97 | 141 |
| 3d-builds | gas-003 | 10.96 | 122 |
| census | 00000236 | 10.89 | 407 |
| census | 00006404 | 10.79 | 462 |
| census | 00007803 | 10.62 | 243 |
| census | 00000977 | 10.44 | 305 |
| census | 00007593 | 10.28 | 88 |
| census | 00006729 | 10.23 | 105 |
| census | 00001804 | 10.1 | 529 |
| census | 00001357 | 10.04 | 180 |
