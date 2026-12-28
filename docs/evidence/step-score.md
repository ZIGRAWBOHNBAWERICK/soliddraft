# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

Recorded on 29 Dec 2026. SolidDraft with the engine pinned at Catallax 016de28c7; what these numbers show of the engine is the limit of that version. All of it ran on GitHub machines. Of the census only the 305 files with an address of their own are here, so they are no fair sample of the 3,000. The whole census runs once SolidDraft has the next engine. Known causes are explained in [step-score.md](../step-score.md#known-causes).

Scored with program 79063ac1ded4 (744 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 305 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **386 of 422** | **222 of 304** | **10 of 12** |
| opens | 420 of 422 | 281 of 304 | 12 of 12 |
| shape | 419 of 422 | 260 of 301 | 11 of 12 |
| draws | 417 of 422 | 268 of 304 | 12 of 12 |
| tolerance | 420 of 422 | 281 of 304 | 12 of 12 |
| reopens | 420 of 422 | 283 of 304 | 12 of 12 |
| hole | 380 of 415 | 226 of 301 | 11 of 12 |
| Not fully judged, so without full marks: OpenCASCADE gave no answer | 0 | 3 | 0 |
| Opens and draws in 10 s and 2048 MB | 315 of 422 | 189 of 304 | 11 of 12 |
| Bodies, and exact ones | 733, 357 | 1339, 152 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 2 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 34: hole, the hole also cuts what stands in front of its face

3d-builds (25): gas-001, gas-002, gas-003, lou-001, nir-012, nir-045, nir-048, nir-049, nir-098, nir-135, nir-139, nir-160, nir-191, nir-192, nir-278, nir-279, nir-280, nir-281, pok-002, pok-003, pri-011, umb-003, umb-004, umb-005, umb-006

census (9): 00000040, 00000113, 00000157, 00000165, 00000166, 00000574, 00000597, 00000666, 00000989

### 13: draws, a face is left out of the drawing (native preview trim constraints cross or collapse)

census (13): 00000011, 00000013, 00000094, 00000192, 00000193, 00000204, 00000205, 00000207, 00000227, 00000229, 00000497, 00000546, 00000756

### 11: hole, This hole could not be made, so try another size or place

3d-builds (1): nir-071

census (10): 00000023, 00000064, 00000223, 00000236, 00000290, 00000489, 00000646, 00000916, 00000964, 00000987

### 8: opens, opening takes over 4096 MB

census (8): 00000194, 00000217, 00000402, 00000414, 00000623, 00000773, 00000959, 00000977

### 5: draws, a face is left out of the drawing (the face's boundaries leave no finite part of its turning surface in one piece)

census (5): 00000775, 00000776, 00000781, 00000788, 00000792

### 5: opens, a loose surface is left out: This STEP body's faces do not form a consistently closed solid

census (5): 00000454, 00000533, 00000662, 00000761, 00000810

### 4: opens, a loose surface is left out: This STEP body is open surfaces, not a closed solid

census (4): 00000081, 00000087, 00000584, 00000677

### 4: opens, opening takes over 300 s

census (4): 00000286, 00000432, 00000565, 00000569

### 3: draws, a drawn face is folded

3d-builds (3): pri-001, pri-002, pri-021

### 3: draws, a face is left out of the drawing (source triangle preview refinement limit reached)

census (3): 00000086, 00000388, 00000460

### 3: hole, This operation reached its calculation limit. Try a simpler shape or suppress a feature

3d-builds (2): nir-019, nir-040

census (1): 00000008

### 3: shape, The approximate display of this body is not closed, so its mass is not estimated

census (3): 00000449, 00000771, 00000866

### 2: hole, after the hole the part has no volume

census (2): 00000085, 00000445

### 2: hole, reopening with the hole takes over 300 s

census (2): 00000046, 00000644

### 2: hole, the hole takes over 300 s

3d-builds (1): fin-020

census (1): 00000549

### 2: shape, The mass properties of this body could not be calculated, so try turning off its last feature

census (2): 00000097, 00000984

### 2: shape, volume differs from OpenCASCADE

census (1): 00000419

assemblies (1): HEAD_BACK

### 1: draws, a face is left out of the drawing

census (1): 00000482

### 1: hole, The part would touch itself there, with no thickness in between. Move it or change its size

census (1): 00000648

### 1: hole, a flat face is not known as flat

assemblies (1): dm1-id-214

### 1: hole, after the hole the solid is not valid in OpenCASCADE

census (1): 00000803

### 1: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (1): nir-285

### 1: hole, the hole does not have the size OpenCASCADE drills

census (1): 00000583

### 1: opens, This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (1): 00000225

### 1: opens, a loose surface is left out: This STEP body's surfaces or curves could not be read. Export it again as a STEP solid

census (1): 00000341

### 1: opens, drawing takes over 300 s

3d-builds (1): az9-001

### 1: opens, drawing takes over 4096 MB

3d-builds (1): tur-001

### 1: reopens, saving and reopening takes over 300 s

census (1): 00000313

### 1: reopens, saving and reopening takes over 4096 MB

census (1): 00000084

### 1: shape, STEP export: This shape cannot be written as STEP, so export STL or try a simpler shape

3d-builds (1): aut-001

### 1: tolerance, an edge has no measured gap

census (1): 00000095

## Not fully judged

OpenCASCADE gave no answer here, which says nothing about SolidDraft.

- 2: OpenCASCADE does not read the file whole: census 00000085, census 00000803
- 1: OpenCASCADE takes over 300 s: census 00000533

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00000449 | 384.97 | 2926 |
| census | 00000677 | 297.7 | 1733 |
| 3d-builds | az9-001 | 282.36 | 417 |
| census | 00000084 | 263.05 | 2721 |
| census | 00000964 | 237.86 | 2060 |
| census | 00000086 | 228.56 | 554 |
| census | 00000313 | 198.46 | 1148 |
| census | 00000482 | 195.33 | 1541 |
| census | 00000011 | 193.6 | 1038 |
| census | 00000207 | 186.26 | 1027 |
| census | 00000792 | 184.57 | 412 |
| census | 00000781 | 174.48 | 760 |
| 3d-builds | tur-001 | 147.19 | 2995 |
| census | 00000533 | 146.22 | 1220 |
| census | 00000788 | 140.61 | 352 |
| census | 00000193 | 131.69 | 680 |
| census | 00000205 | 131.12 | 1036 |
| census | 00000236 | 128.79 | 1785 |
| census | 00000644 | 127.71 | 1130 |
| census | 00000094 | 123.07 | 1049 |
| census | 00000187 | 120.66 | 799 |
| census | 00000497 | 115.89 | 671 |
| 3d-builds | nir-048 | 112.74 | 75 |
| census | 00000192 | 109.84 | 672 |
| census | 00000227 | 104.22 | 670 |
| census | 00000702 | 103.11 | 1017 |
| census | 00000087 | 101.17 | 751 |
| census | 00000017 | 88.64 | 506 |
| census | 00000454 | 88.12 | 1110 |
| 3d-builds | nir-049 | 86.54 | 76 |
| census | 00000723 | 85.1 | 62 |
| census | 00000204 | 81.28 | 679 |
| 3d-builds | gas-001 | 75.46 | 349 |
| 3d-builds | nir-046 | 73.21 | 87 |
| census | 00000899 | 69.14 | 756 |
| 3d-builds | nir-216 | 69.04 | 782 |
| census | 00000776 | 67.77 | 390 |
| census | 00000085 | 67.26 | 1137 |
| census | 00000546 | 66.71 | 491 |
| census | 00000435 | 64.0 | 457 |
| census | 00000891 | 61.15 | 803 |
| census | 00000097 | 57.68 | 481 |
| 3d-builds | fen-016 | 55.93 | 319 |
| census | 00000208 | 53.75 | 538 |
| 3d-builds | nir-050 | 53.18 | 69 |
| 3d-builds | pri-001 | 53.03 | 305 |
| 3d-builds | nir-215 | 52.87 | 619 |
| census | 00000448 | 52.85 | 538 |
| 3d-builds | aut-001 | 52.11 | 785 |
| census | 00000281 | 50.91 | 476 |
| 3d-builds | lou-001 | 48.12 | 353 |
| census | 00000360 | 46.67 | 514 |
| 3d-builds | nir-008 | 46.64 | 792 |
| census | 00000992 | 44.95 | 335 |
| census | 00000023 | 43.33 | 557 |
| census | 00000917 | 43.33 | 730 |
| census | 00000735 | 42.0 | 401 |
| 3d-builds | nir-127 | 41.95 | 135 |
| census | 00000547 | 41.36 | 391 |
| census | 00000033 | 40.44 | 579 |
| census | 00000595 | 39.99 | 739 |
| census | 00000803 | 39.42 | 1309 |
| 3d-builds | nir-111 | 39.3 | 138 |
| census | 00000046 | 37.77 | 1421 |
| census | 00000040 | 37.26 | 608 |
| 3d-builds | gas-003 | 36.65 | 375 |
| census | 00000416 | 36.55 | 538 |
| census | 00000495 | 36.55 | 412 |
| census | 00000433 | 36.12 | 402 |
| census | 00000666 | 35.83 | 267 |
| census | 00000648 | 33.98 | 288 |
| 3d-builds | nir-051 | 33.49 | 69 |
| census | 00000936 | 32.53 | 127 |
| 3d-builds | nir-123 | 31.57 | 134 |
| 3d-builds | nir-054 | 30.99 | 71 |
| 3d-builds | nir-055 | 30.74 | 71 |
| 3d-builds | pri-002 | 29.65 | 305 |
| 3d-builds | nir-137 | 29.11 | 173 |
| census | 00000064 | 28.11 | 167 |
| 3d-builds | nir-151 | 28.03 | 412 |
| census | 00000817 | 27.7 | 84 |
| 3d-builds | gas-002 | 27.56 | 348 |
| 3d-builds | tur-009 | 27.51 | 332 |
| census | 00000156 | 27.15 | 566 |
| census | 00000118 | 26.03 | 216 |
| census | 00000604 | 25.96 | 215 |
| census | 00000916 | 25.7 | 439 |
| 3d-builds | nir-140 | 25.68 | 348 |
| census | 00000765 | 25.48 | 139 |
| census | 00000764 | 24.43 | 139 |
| 3d-builds | nir-131 | 24.16 | 136 |
| 3d-builds | nir-146 | 23.68 | 409 |
| census | 00000814 | 22.98 | 239 |
| census | 00000766 | 22.92 | 225 |
| 3d-builds | nir-018 | 22.77 | 387 |
| 3d-builds | nir-153 | 22.7 | 160 |
| census | 00000670 | 22.28 | 86 |
| census | 00000155 | 22.13 | 584 |
| census | 00000640 | 22.11 | 358 |
| 3d-builds | nir-058 | 22.0 | 68 |
| 3d-builds | nir-162 | 21.84 | 306 |
| 3d-builds | nir-220 | 21.21 | 365 |
| 3d-builds | nir-150 | 21.16 | 432 |
| census | 00000898 | 21.09 | 400 |
| census | 00000099 | 20.74 | 215 |
| census | 00000304 | 20.69 | 232 |
| 3d-builds | nir-010 | 20.55 | 351 |
| 3d-builds | nir-178 | 20.47 | 232 |
| 3d-builds | nir-217 | 20.36 | 313 |
| census | 00000150 | 20.23 | 381 |
| 3d-builds | nir-152 | 19.98 | 161 |
| census | 00000226 | 19.82 | 538 |
| 3d-builds | nir-017 | 19.36 | 351 |
| census | 00000690 | 19.25 | 297 |
| 3d-builds | nir-222 | 19.23 | 213 |
| 3d-builds | tur-005 | 18.99 | 118 |
| 3d-builds | nir-144 | 18.93 | 387 |
| 3d-builds | nir-107 | 18.54 | 142 |
| 3d-builds | nir-148 | 18.37 | 358 |
| 3d-builds | nir-012 | 18.28 | 319 |
| 3d-builds | nir-160 | 18.15 | 321 |
| census | 00000989 | 18.03 | 238 |
| 3d-builds | pok-003 | 17.9 | 257 |
| 3d-builds | nir-122 | 17.8 | 105 |
| 3d-builds | nir-145 | 17.35 | 406 |
| census | 00000398 | 16.91 | 324 |
| census | 00000216 | 16.6 | 231 |
| 3d-builds | nir-034 | 16.22 | 105 |
| 3d-builds | nir-036 | 16.12 | 154 |
| census | 00000756 | 15.9 | 320 |
| 3d-builds | nir-166 | 15.84 | 323 |
| census | 00000045 | 15.77 | 341 |
| 3d-builds | nir-218 | 15.74 | 356 |
| census | 00000095 | 15.73 | 246 |
| 3d-builds | nir-147 | 15.54 | 188 |
| 3d-builds | nir-100 | 15.45 | 293 |
| 3d-builds | nir-059 | 15.42 | 68 |
| census | 00000244 | 15.37 | 206 |
| 3d-builds | nir-156 | 15.35 | 349 |
| 3d-builds | nir-138 | 15.23 | 300 |
| census | 00000483 | 15.11 | 258 |
| 3d-builds | nir-110 | 15.05 | 106 |
| census | 00000460 | 14.91 | 155 |
| 3d-builds | nir-052 | 14.9 | 65 |
| census | 00000229 | 14.84 | 281 |
| census | 00000818 | 14.83 | 148 |
| 3d-builds | nir-139 | 14.69 | 373 |
| 3d-builds | nir-141 | 14.69 | 181 |
| census | 00000465 | 14.67 | 111 |
| 3d-builds | nir-170 | 14.58 | 267 |
| 3d-builds | nir-118 | 14.53 | 105 |
| 3d-builds | nir-191 | 14.42 | 183 |
| 3d-builds | nir-023 | 14.38 | 114 |
| 3d-builds | nir-200 | 14.31 | 192 |
| 3d-builds | nir-114 | 14.22 | 106 |
| census | 00000478 | 14.16 | 206 |
| 3d-builds | nir-016 | 13.96 | 285 |
| 3d-builds | nir-045 | 13.95 | 153 |
| 3d-builds | nir-154 | 13.88 | 280 |
| 3d-builds | nir-031 | 13.74 | 117 |
| 3d-builds | nir-164 | 13.67 | 275 |
| 3d-builds | nir-015 | 13.47 | 342 |
| 3d-builds | nir-167 | 13.45 | 113 |
| 3d-builds | fin-019 | 13.43 | 336 |
| census | 00000775 | 13.35 | 120 |
| census | 00000388 | 13.23 | 116 |
| 3d-builds | nir-030 | 13.21 | 235 |
| 3d-builds | nir-157 | 13.12 | 350 |
| 3d-builds | nir-098 | 13.09 | 289 |
| census | 00000761 | 12.79 | 154 |
| census | 00000232 | 12.76 | 206 |
| 3d-builds | nir-161 | 12.65 | 121 |
| 3d-builds | nir-130 | 12.39 | 97 |
| 3d-builds | nir-196 | 12.37 | 201 |
| census | 00000839 | 12.26 | 264 |
| census | 00000656 | 12.25 | 301 |
| census | 00000771 | 12.07 | 216 |
| 3d-builds | nir-221 | 12.06 | 213 |
| 3d-builds | nir-168 | 12.0 | 298 |
| census | 00000489 | 11.97 | 159 |
| census | 00000577 | 11.95 | 225 |
| 3d-builds | fen-008 | 11.91 | 65 |
| 3d-builds | nir-102 | 11.91 | 285 |
| 3d-builds | nir-177 | 11.82 | 230 |
| 3d-builds | nir-119 | 11.73 | 137 |
| assemblies | MAINBODY_BACK | 11.71 | 78 |
| census | 00000740 | 11.53 | 122 |
| 3d-builds | nir-219 | 11.44 | 363 |
| census | 00000018 | 11.4 | 122 |
| 3d-builds | nir-134 | 11.34 | 98 |
| 3d-builds | nir-225 | 11.22 | 85 |
| 3d-builds | nir-257 | 11.13 | 87 |
| 3d-builds | nir-199 | 11.1 | 193 |
| 3d-builds | nir-258 | 11.08 | 88 |
| 3d-builds | nir-244 | 10.94 | 95 |
| census | 00000129 | 10.9 | 112 |
| 3d-builds | nir-033 | 10.84 | 81 |
| census | 00000471 | 10.81 | 303 |
| 3d-builds | nir-207 | 10.76 | 179 |
| 3d-builds | nir-226 | 10.74 | 85 |
| 3d-builds | aet-005 | 10.55 | 87 |
| 3d-builds | nir-047 | 10.47 | 68 |
| 3d-builds | nir-056 | 10.39 | 97 |
| 3d-builds | nir-032 | 10.34 | 86 |
| census | 00000341 | 10.34 | 404 |
| 3d-builds | nir-165 | 10.33 | 324 |
| 3d-builds | nir-208 | 10.32 | 179 |
| 3d-builds | fen-014 | 10.15 | 68 |
| 3d-builds | nir-149 | 10.08 | 340 |
| census | 00000548 | 10.05 | 308 |
