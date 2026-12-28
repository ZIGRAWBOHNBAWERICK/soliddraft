# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

Recorded on 28 Dec 2026. SolidDraft with the engine pinned at Catallax 016de28c7; what these numbers show of the engine is the limit of that version. The two complete sets ran on GitHub machines with this branch's program. The census was stopped part way, because it runs again from the start once SolidDraft has the next engine. The files that ran are the first of the list and those with an address of their own, so they are not a fair sample of the 3,000. The earlier ones ran before the last fixes to opening and export, and their times come from two kinds of machine. Known causes are explained in [step-score.md](../step-score.md#known-causes).

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 752 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 0 | 5 |
| **Full marks** | **386 of 422** | **581 of 752** | **10 of 12** |
| opens | 422 of 422 | 719 of 752 | 12 of 12 |
| shape | 419 of 422 | 654 of 730 | 11 of 12 |
| draws | 417 of 422 | 691 of 752 | 12 of 12 |
| tolerance | 420 of 422 | 702 of 752 | 12 of 12 |
| reopens | 420 of 422 | 707 of 752 | 12 of 12 |
| hole | 380 of 413 | 587 of 744 | 11 of 12 |
| Shape not judged: OpenCASCADE does not read the file whole | 0 | 22 | 0 |
| Opens and draws in 10 s and 2048 MB | 317 of 422 | 525 of 752 | 12 of 12 |
| Bodies, and exact ones | 733, 357 | 2614, 426 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 28 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 51: hole, the hole also cuts what stands in front of its face

3d-builds (25): gas-001, gas-002, gas-003, lou-001, nir-012, nir-045, nir-048, nir-049, nir-098, nir-135, nir-139, nir-160, nir-191, nir-192, nir-278, nir-279, nir-280, nir-281, pok-002, pok-003, pri-011, umb-003, umb-004, umb-005, umb-006

census (26): 00000040, 00000113, 00000157, 00000165, 00000166, 00000574, 00000597, 00000666, 00000989, 00001005, 00001040, 00001083, 00001142, 00001203, 00001226, 00001233, 00001327, 00001484, 00001526, 00001604, 00001814, 00001938, 00001955, 00002039, 00002254, 00002277

### 31: hole, This hole could not be made, so try another size or place

3d-builds (1): nir-071

census (30): 00000023, 00000064, 00000081, 00000223, 00000236, 00000290, 00000341, 00000489, 00000646, 00000916, 00000964, 00000987, 00001074, 00001175, 00001200, 00001353, 00001365, 00001681, 00001721, 00001752, 00001868, 00001878, 00001945, 00001997, 00002143, 00002371, 00002382, 00002423, 00002447, 00002454

### 14: opens, opening takes over 300 s

census (14): 00000286, 00000402, 00000432, 00000569, 00001125, 00001281, 00001761, 00001861, 00002042, 00002175, 00002176, 00002182, 00002349, 00002449

### 13: draws, a face is left out of the drawing (native preview trim constraints cross or collapse)

census (13): 00000011, 00000013, 00000094, 00000192, 00000193, 00000204, 00000205, 00000207, 00000227, 00000229, 00000497, 00000546, 00000756

### 10: opens, opening takes over 4096 MB

census (10): 00000194, 00000217, 00000414, 00000623, 00000773, 00000959, 00000977, 00001054, 00001355, 00002089

### 7: shape, The approximate display of this body is not closed, so its mass is not estimated

census (7): 00000449, 00000771, 00000866, 00001192, 00001290, 00001802, 00001848

### 5: draws, a face is left out of the drawing (source triangle preview refinement limit reached)

census (5): 00000086, 00000388, 00000460, 00000565, 00001087

### 5: draws, a face is left out of the drawing (the face's boundaries leave no finite part of its turning surface in one piece)

census (5): 00000775, 00000776, 00000781, 00000788, 00000792

### 5: hole, after the hole the written STEP file holds no solid

census (5): 00000533, 00000899, 00001501, 00001678, 00002080

### 5: shape, The mass properties of this body could not be calculated, so try turning off its last feature

census (5): 00000097, 00000984, 00001781, 00001822, 00001826

### 4: draws, a drawn face is folded

3d-builds (3): pri-001, pri-002, pri-021

census (1): 00001448

### 4: hole, This operation reached its calculation limit. Try a simpler shape or suppress a feature

3d-builds (2): nir-019, nir-040

census (2): 00000008, 00002303

### 4: hole, after the hole the solid is not valid in OpenCASCADE

census (4): 00000803, 00001467, 00002141, 00002484

### 4: reopens, saving and reopening takes over 300 s

census (4): 00000313, 00001513, 00001725, 00002336

### 4: tolerance, an edge has no measured gap

census (4): 00000095, 00001603, 00002274, 00002281

### 3: draws, measuring takes over 300 s

census (3): 00000454, 00001197, 00001610

### 3: hole, after the hole the part has no volume

census (3): 00000085, 00000445, 00001576

### 3: hole, the hole takes over 300 s

3d-builds (1): fin-020

census (2): 00000549, 00001598

### 3: opens, This STEP body is open surfaces, not a closed solid

census (3): 00001058, 00001136, 00001222

### 3: shape, volume differs from OpenCASCADE

census (2): 00000419, 00002433

assemblies (1): HEAD_BACK

### 2: draws, a face is left out of the drawing

census (2): 00000482, 00002101

### 2: hole, The part would touch itself there, with no thickness in between. Move it or change its size

census (2): 00000648, 00002543

### 2: hole, a flat face is not known as flat

census (1): 00002285

assemblies (1): dm1-id-214

### 2: hole, reopening with the hole takes over 300 s

census (2): 00000046, 00000087

### 2: hole, the hole does not have the size OpenCASCADE drills

census (2): 00000583, 00002394

### 2: opens, This STEP body's surfaces or curves could not be read. Export it again as a STEP solid

census (2): 00000092, 00001762

### 2: shape, STEP export: This shape cannot be written as STEP, so export STL or try a simpler shape

3d-builds (1): aut-001

census (1): 00002357

### 2: shape, the written STEP file has another volume

census (2): 00001581, 00001589

### 1: draws, a face is left out of the drawing (a sample of edge X is N mm from face X, past the N mm recorded for the edge)

census (1): 00001731

### 1: draws, drawing takes over 300 s

3d-builds (1): az9-001

### 1: draws, drawing takes over 4096 MB

3d-builds (1): tur-001

### 1: hole, after the hole a face is left out of the drawing

census (1): 00001194

### 1: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (1): nir-285

### 1: opens, This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (1): 00000225

### 1: opens, This STEP body's faces do not form a consistently closed solid

census (1): 00001198

### 1: opens, a body is missing

census (1): 00001111

### 1: opens, more bodies than the file declares

census (1): 00001570

### 1: reopens, STEP export takes over 4096 MB

census (1): 00001804

### 1: reopens, saving and reopening takes over 4096 MB

census (1): 00000084

### 1: shape, STEP export: This operation reached its calculation limit. Try a simpler shape or suppress a feature

census (1): 00000644

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00002336 | 291.86 | 783 |
| census | 00001357 | 290.55 | 1185 |
| census | 00001610 | 271.42 | 2836 |
| census | 00002085 | 259.94 | 1733 |
| census | 00000084 | 225.47 | 2720 |
| census | 00000781 | 209.35 | 760 |
| census | 00000565 | 198.47 | 475 |
| 3d-builds | az9-001 | 197.9 | 418 |
| census | 00001111 | 191.19 | 447 |
| census | 00000677 | 188.5 | 1728 |
| census | 00001513 | 177.97 | 2037 |
| census | 00000482 | 177.37 | 1539 |
| census | 00000236 | 175.73 | 1771 |
| census | 00001087 | 175.59 | 295 |
| census | 00000205 | 173.64 | 1037 |
| census | 00000533 | 173.55 | 1219 |
| census | 00000086 | 169.23 | 549 |
| census | 00000964 | 163.72 | 2059 |
| census | 00000094 | 163.25 | 1036 |
| census | 00000449 | 151.54 | 2923 |
| census | 00000313 | 147.34 | 1154 |
| census | 00001725 | 144.14 | 909 |
| census | 00001678 | 143.89 | 1782 |
| census | 00001197 | 135.74 | 774 |
| census | 00000454 | 135.04 | 1109 |
| census | 00002446 | 127.53 | 1283 |
| census | 00000891 | 120.68 | 802 |
| census | 00000207 | 120.57 | 1036 |
| census | 00000011 | 117.19 | 1037 |
| census | 00000187 | 116.51 | 798 |
| census | 00000788 | 115.34 | 349 |
| 3d-builds | tur-001 | 109.85 | 2997 |
| census | 00000792 | 109.84 | 411 |
| census | 00001771 | 103.62 | 269 |
| census | 00001226 | 102.72 | 1033 |
| census | 00000085 | 95.34 | 1146 |
| census | 00001576 | 94.12 | 1678 |
| census | 00000899 | 92.64 | 742 |
| 3d-builds | nir-049 | 90.87 | 75 |
| 3d-builds | nir-048 | 89.87 | 76 |
| census | 00000497 | 82.87 | 669 |
| census | 00000087 | 81.3 | 765 |
| census | 00000192 | 79.25 | 669 |
| census | 00000023 | 75.84 | 555 |
| 3d-builds | fen-016 | 75.79 | 319 |
| census | 00000046 | 75.27 | 1508 |
| census | 00001881 | 74.75 | 234 |
| census | 00000702 | 73.77 | 1016 |
| census | 00002101 | 72.71 | 247 |
| census | 00000644 | 68.58 | 1129 |
| 3d-builds | aut-001 | 68.4 | 785 |
| census | 00001804 | 68.01 | 3790 |
| census | 00002382 | 66.23 | 440 |
| 3d-builds | lou-001 | 65.69 | 354 |
| census | 00000776 | 64.6 | 369 |
| census | 00001868 | 63.56 | 453 |
| census | 00001940 | 63.51 | 437 |
| census | 00000435 | 63.26 | 456 |
| 3d-builds | nir-215 | 61.78 | 618 |
| 3d-builds | nir-046 | 61.49 | 86 |
| census | 00000547 | 61.42 | 395 |
| census | 00001464 | 60.04 | 1015 |
| 3d-builds | nir-050 | 57.18 | 69 |
| census | 00001117 | 56.81 | 214 |
| 3d-builds | gas-001 | 56.66 | 348 |
| census | 00000193 | 55.3 | 679 |
| census | 00002080 | 53.21 | 669 |
| 3d-builds | gas-002 | 53.09 | 355 |
| 3d-builds | nir-131 | 52.29 | 137 |
| census | 00001945 | 51.82 | 235 |
| census | 00000595 | 49.83 | 722 |
| census | 00001271 | 48.86 | 205 |
| census | 00001731 | 47.64 | 310 |
| census | 00000040 | 47.62 | 608 |
| census | 00002151 | 47.05 | 921 |
| 3d-builds | tur-009 | 46.4 | 331 |
| census | 00000097 | 46.2 | 479 |
| 3d-builds | pri-002 | 45.85 | 305 |
| census | 00000546 | 45.63 | 490 |
| census | 00000204 | 45.04 | 679 |
| census | 00001367 | 44.9 | 317 |
| census | 00001290 | 44.76 | 393 |
| census | 00000227 | 43.74 | 669 |
| census | 00000803 | 43.14 | 1308 |
| 3d-builds | nir-216 | 42.19 | 783 |
| 3d-builds | nir-008 | 41.86 | 792 |
| census | 00000360 | 41.74 | 525 |
| 3d-builds | nir-127 | 41.44 | 135 |
| census | 00001786 | 40.76 | 363 |
| census | 00001743 | 40.36 | 202 |
| census | 00002048 | 39.95 | 1026 |
| census | 00001365 | 39.94 | 280 |
| census | 00000723 | 39.22 | 62 |
| census | 00000917 | 38.28 | 727 |
| census | 00000017 | 37.42 | 505 |
| 3d-builds | pri-001 | 37.32 | 305 |
| census | 00001805 | 37.18 | 240 |
| census | 00000156 | 36.43 | 565 |
| census | 00000416 | 36.18 | 537 |
| census | 00000208 | 34.91 | 537 |
| census | 00001521 | 34.88 | 505 |
| 3d-builds | nir-051 | 34.59 | 69 |
| census | 00002433 | 34.55 | 110 |
| census | 00000281 | 33.97 | 476 |
| 3d-builds | nir-107 | 33.82 | 142 |
| census | 00001949 | 33.61 | 608 |
| census | 00001669 | 33.49 | 535 |
| census | 00001753 | 33.24 | 319 |
| census | 00000448 | 33.19 | 536 |
| census | 00001137 | 33.16 | 736 |
| census | 00000916 | 32.88 | 434 |
| 3d-builds | nir-055 | 32.56 | 71 |
| census | 00001192 | 32.37 | 237 |
| census | 00001076 | 32.22 | 448 |
| census | 00001839 | 31.41 | 1329 |
| census | 00001810 | 31.04 | 338 |
| census | 00001802 | 29.87 | 204 |
| census | 00000936 | 29.84 | 128 |
| census | 00000735 | 29.67 | 401 |
| census | 00000033 | 29.62 | 579 |
| 3d-builds | gas-003 | 29.2 | 375 |
| census | 00000155 | 29.1 | 584 |
| census | 00001426 | 29.02 | 474 |
| census | 00001359 | 28.86 | 281 |
| census | 00001096 | 28.26 | 354 |
| census | 00001379 | 27.95 | 215 |
| 3d-builds | nir-137 | 27.46 | 174 |
| census | 00001608 | 27.22 | 587 |
| 3d-builds | nir-111 | 27.05 | 138 |
| 3d-builds | nir-059 | 27.05 | 69 |
| 3d-builds | nir-054 | 26.85 | 71 |
| census | 00001074 | 26.84 | 200 |
| census | 00001418 | 26.49 | 263 |
| census | 00000433 | 26.31 | 401 |
| census | 00002480 | 26.26 | 166 |
| census | 00000398 | 26.12 | 326 |
| census | 00001397 | 25.93 | 145 |
| census | 00000640 | 25.85 | 358 |
| census | 00000465 | 25.3 | 110 |
| census | 00000666 | 25.28 | 266 |
| census | 00000495 | 25.27 | 411 |
| 3d-builds | pok-003 | 25.13 | 257 |
| census | 00001194 | 24.37 | 444 |
| census | 00001878 | 24.34 | 119 |
| census | 00000226 | 24.31 | 537 |
| census | 00001089 | 24.22 | 465 |
| census | 00001448 | 23.38 | 374 |
| 3d-builds | nir-140 | 23.22 | 348 |
| census | 00001955 | 22.09 | 262 |
| census | 00002125 | 22.01 | 180 |
| 3d-builds | nir-017 | 21.77 | 352 |
| census | 00001088 | 21.52 | 497 |
| census | 00000483 | 21.49 | 256 |
| 3d-builds | nir-123 | 21.18 | 135 |
| 3d-builds | nir-146 | 20.87 | 410 |
| census | 00000992 | 20.84 | 335 |
| census | 00001754 | 20.37 | 187 |
| 3d-builds | nir-058 | 20.05 | 68 |
| census | 00000756 | 20.05 | 322 |
| census | 00001388 | 19.99 | 184 |
| census | 00001362 | 19.91 | 228 |
| 3d-builds | nir-139 | 19.9 | 373 |
| 3d-builds | nir-152 | 19.72 | 161 |
| 3d-builds | nir-151 | 19.69 | 412 |
| 3d-builds | nir-150 | 19.45 | 433 |
| census | 00000150 | 19.26 | 381 |
| census | 00002457 | 19.22 | 329 |
| 3d-builds | nir-047 | 18.9 | 69 |
| 3d-builds | fin-019 | 18.86 | 336 |
| census | 00002328 | 18.78 | 198 |
| census | 00002337 | 18.73 | 110 |
| 3d-builds | nir-157 | 18.67 | 349 |
| census | 00002247 | 18.63 | 132 |
| census | 00000814 | 18.62 | 240 |
| 3d-builds | nir-218 | 18.56 | 356 |
| 3d-builds | nir-149 | 18.43 | 339 |
| 3d-builds | nir-144 | 18.4 | 387 |
| census | 00001077 | 18.4 | 342 |
| census | 00000656 | 18.03 | 300 |
| census | 00000604 | 18.02 | 214 |
| census | 00001683 | 17.99 | 251 |
| census | 00000818 | 17.64 | 148 |
| census | 00001059 | 17.5 | 205 |
| census | 00000118 | 17.42 | 214 |
| 3d-builds | nir-143 | 17.39 | 325 |
| census | 00000690 | 17.24 | 295 |
| 3d-builds | nir-110 | 17.22 | 106 |
| 3d-builds | nir-221 | 17.17 | 213 |
| census | 00001166 | 16.96 | 144 |
| 3d-builds | nir-191 | 16.95 | 183 |
| 3d-builds | nir-156 | 16.84 | 348 |
| census | 00001604 | 16.84 | 372 |
| census | 00001903 | 16.8 | 99 |
| 3d-builds | nir-010 | 16.71 | 351 |
| 3d-builds | nir-222 | 16.52 | 214 |
| census | 00001035 | 16.26 | 143 |
| census | 00001815 | 16.25 | 60 |
| 3d-builds | nir-145 | 16.24 | 406 |
| census | 00000064 | 16.23 | 171 |
| census | 00000817 | 16.02 | 82 |
| census | 00000648 | 15.92 | 288 |
| census | 00001526 | 15.69 | 552 |
| census | 00000775 | 15.64 | 118 |
| census | 00001956 | 15.61 | 198 |
| 3d-builds | nir-011 | 15.55 | 281 |
| census | 00000244 | 15.41 | 206 |
| census | 00001325 | 15.37 | 169 |
| 3d-builds | nir-158 | 15.3 | 287 |
| census | 00001326 | 14.69 | 165 |
| census | 00000989 | 14.67 | 236 |
| 3d-builds | nir-153 | 14.66 | 160 |
| 3d-builds | nir-155 | 14.58 | 275 |
| census | 00002141 | 14.55 | 373 |
| census | 00000771 | 14.5 | 213 |
| 3d-builds | nir-162 | 14.43 | 305 |
| census | 00002447 | 14.37 | 116 |
| 3d-builds | nir-053 | 14.32 | 65 |
| 3d-builds | nir-035 | 14.25 | 107 |
| 3d-builds | nir-023 | 14.2 | 113 |
| census | 00000232 | 14.2 | 204 |
| 3d-builds | nir-200 | 14.13 | 193 |
| 3d-builds | nir-141 | 14.01 | 180 |
| census | 00000764 | 13.99 | 138 |
| census | 00000839 | 13.98 | 261 |
| 3d-builds | nir-037 | 13.91 | 154 |
| census | 00001216 | 13.86 | 145 |
| census | 00000765 | 13.84 | 139 |
| census | 00001803 | 13.76 | 116 |
| 3d-builds | tur-005 | 13.71 | 118 |
| 3d-builds | nir-220 | 13.67 | 365 |
| 3d-builds | nir-178 | 13.63 | 232 |
| census | 00000766 | 13.6 | 224 |
| census | 00002454 | 13.57 | 210 |
| 3d-builds | nir-148 | 13.56 | 358 |
| census | 00000548 | 13.51 | 307 |
| census | 00001889 | 13.46 | 94 |
| 3d-builds | nir-134 | 13.44 | 96 |
| 3d-builds | nir-160 | 13.42 | 322 |
| census | 00002460 | 13.39 | 113 |
| census | 00000304 | 13.17 | 231 |
| census | 00001085 | 13.17 | 210 |
| census | 00001593 | 13.13 | 236 |
| census | 00000898 | 13.12 | 396 |
| census | 00000670 | 13.08 | 84 |
| census | 00000471 | 13.06 | 304 |
| census | 00000223 | 12.96 | 214 |
| census | 00002435 | 12.96 | 192 |
| 3d-builds | nir-114 | 12.91 | 106 |
| census | 00002044 | 12.9 | 113 |
| census | 00002192 | 12.89 | 194 |
| 3d-builds | nir-018 | 12.67 | 386 |
| 3d-builds | nir-170 | 12.66 | 267 |
| 3d-builds | pok-002 | 12.6 | 160 |
| census | 00001721 | 12.59 | 96 |
| 3d-builds | nir-036 | 12.54 | 153 |
| 3d-builds | nir-188 | 12.53 | 189 |
| 3d-builds | nir-118 | 12.44 | 105 |
| 3d-builds | nir-251 | 12.4 | 91 |
| 3d-builds | nir-142 | 12.37 | 308 |
| 3d-builds | nir-167 | 12.23 | 113 |
| census | 00000216 | 12.14 | 230 |
| census | 00001501 | 12.13 | 156 |
| 3d-builds | nir-031 | 11.97 | 117 |
| 3d-builds | nir-161 | 11.91 | 121 |
| census | 00002504 | 11.9 | 114 |
| 3d-builds | nir-203 | 11.87 | 202 |
| 3d-builds | nir-163 | 11.8 | 272 |
| 3d-builds | fen-008 | 11.8 | 65 |
| 3d-builds | fen-014 | 11.61 | 69 |
| 3d-builds | nir-168 | 11.54 | 298 |
| 3d-builds | nir-219 | 11.5 | 363 |
| 3d-builds | nir-045 | 11.46 | 153 |
| 3d-builds | nir-098 | 11.45 | 289 |
| 3d-builds | nir-100 | 11.43 | 293 |
| census | 00002204 | 11.34 | 115 |
| 3d-builds | nir-029 | 11.32 | 84 |
| census | 00001912 | 11.26 | 124 |
| 3d-builds | nir-196 | 11.14 | 201 |
| census | 00000129 | 11.13 | 111 |
| census | 00001781 | 11.05 | 202 |
| census | 00000229 | 11.04 | 279 |
| 3d-builds | nir-217 | 11.02 | 313 |
| 3d-builds | nir-119 | 10.97 | 136 |
| 3d-builds | nir-138 | 10.89 | 300 |
| census | 00000341 | 10.88 | 403 |
| 3d-builds | nir-052 | 10.79 | 65 |
| 3d-builds | nir-016 | 10.58 | 285 |
| 3d-builds | nir-166 | 10.54 | 323 |
| census | 00001752 | 10.49 | 125 |
| 3d-builds | nir-126 | 10.46 | 98 |
| 3d-builds | nir-102 | 10.42 | 286 |
| 3d-builds | nir-257 | 10.41 | 87 |
| 3d-builds | nir-056 | 10.38 | 97 |
| census | 00000099 | 10.3 | 211 |
| census | 00002293 | 10.29 | 148 |
| census | 00000472 | 10.23 | 140 |
| census | 00000478 | 10.23 | 205 |
| 3d-builds | nir-014 | 10.22 | 141 |
| 3d-builds | nir-034 | 10.18 | 105 |
| 3d-builds | nir-130 | 10.06 | 97 |
| 3d-builds | nir-164 | 10.01 | 274 |
