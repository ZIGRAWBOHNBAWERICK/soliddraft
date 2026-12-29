# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

Recorded on 29 Dec 2026. SolidDraft with the engine pinned at Catallax 3d8a779e6; what these numbers show of the engine is the limit of that version. All of it ran on GitHub machines. Of the census only the 305 files with an address of their own are here, so they are no fair sample of the 3,000. The server of the archive that holds the others gave no file. On the engine before, 016de28c7, 386 of the 422 parts, 223 of the 304 census files and 10 of the 12 assemblies had full marks. Known causes are explained in [step-score.md](../step-score.md#known-causes). Census files 00000482 and 00000899 ran again: on a machine 1.6 times slower than in the run before, the first took over 300 s to reopen and OpenCASCADE took over 300 s on the second. One file has fewer points than on the engine before, 00000421, where OpenCASCADE is wrong about the volume.

Scored with program c35feadf5c2e (744 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 305 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **415 of 422** | **264 of 304** | **10 of 12** |
| opens | 420 of 422 | 289 of 304 | 12 of 12 |
| shape | 419 of 422 | 283 of 300 | 11 of 12 |
| draws | 420 of 422 | 290 of 304 | 12 of 12 |
| tolerance | 420 of 422 | 288 of 304 | 12 of 12 |
| reopens | 420 of 422 | 293 of 304 | 12 of 12 |
| hole | 408 of 415 | 277 of 301 | 11 of 12 |
| Not fully judged, so without full marks: OpenCASCADE gave no answer | 0 | 4 | 0 |
| Opens and draws in 10 s and 2048 MB | 353 of 422 | 218 of 304 | 12 of 12 |
| Bodies, and exact ones | 733, 389 | 1378, 835 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 2 | 4 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 8: opens, opening takes over 4096 MB

census (8): 00000194, 00000217, 00000414, 00000569, 00000623, 00000773, 00000959, 00000977

### 7: shape, volume differs from OpenCASCADE

census (6): 00000011, 00000094, 00000205, 00000207, 00000419, 00000421

assemblies (1): HEAD_BACK

### 6: hole, after the hole the solid is not valid in OpenCASCADE

3d-builds (3): gas-001, gas-002, gas-003

census (3): 00000085, 00000803, 00000866

### 6: tolerance, an edge has no measured gap

census (6): 00000095, 00000192, 00000193, 00000204, 00000227, 00000497

### 4: draws, a drawn face is folded

census (4): 00000454, 00000776, 00000781, 00000788

### 4: opens, a loose surface is left out: This STEP body's faces do not form a consistently closed solid

census (4): 00000533, 00000662, 00000761, 00000810

### 2: reopens, saving and reopening takes over 4096 MB

census (2): 00000084, 00000449

### 1: hole, This hole could not be made, so try another size or place

census (1): 00000064

### 1: hole, a flat face is not known as flat

assemblies (1): dm1-id-214

### 1: hole, after the hole the part has no volume

census (1): 00000445

### 1: hole, after the hole, STEP export: This shape could not be written as STEP, so export STL or try a simpler shape

3d-builds (1): nir-285

### 1: hole, the hole takes over 300 s

census (1): 00000549

### 1: opens, a face of a loose surface is left out

census (1): 00000584

### 1: opens, a loose surface is left out

census (1): 00000225

### 1: opens, drawing takes over 300 s

3d-builds (1): az9-001

### 1: opens, drawing takes over 4096 MB

3d-builds (1): tur-001

### 1: opens, opening takes over 300 s

census (1): 00000402

### 1: shape, STEP export: This shape cannot be written as STEP, so export STL or try a simpler shape

3d-builds (1): aut-001

### 1: shape, The mass properties of this body could not be calculated, so try turning off its last feature

census (1): 00000097

## Not fully judged

OpenCASCADE gave no answer here, which says nothing about SolidDraft.

- 3: OpenCASCADE does not read the file whole: census 00000085, census 00000225, census 00000803
- 1: OpenCASCADE takes over 300 s: census 00000533

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00000449 | 237.47 | 2699 |
| 3d-builds | az9-001 | 218.22 | 223 |
| census | 00000482 | 161.5 | 1844 |
| census | 00000964 | 150.41 | 1959 |
| census | 00000781 | 139.19 | 850 |
| census | 00000286 | 137.49 | 818 |
| census | 00000677 | 131.04 | 1298 |
| census | 00000313 | 110.25 | 1033 |
| census | 00000432 | 104.26 | 1807 |
| census | 00000084 | 97.42 | 2442 |
| 3d-builds | nir-049 | 91.01 | 64 |
| census | 00000891 | 83.98 | 872 |
| census | 00000236 | 82.26 | 1551 |
| census | 00000099 | 79.1 | 371 |
| census | 00000454 | 77.72 | 1094 |
| 3d-builds | tur-001 | 77.01 | 2828 |
| census | 00000644 | 75.91 | 813 |
| 3d-builds | nir-048 | 73.95 | 64 |
| census | 00000085 | 67.8 | 1080 |
| census | 00000192 | 67.29 | 653 |
| 3d-builds | nir-046 | 61.68 | 72 |
| 3d-builds | aut-001 | 59.22 | 736 |
| 3d-builds | gas-003 | 59.09 | 352 |
| census | 00000899 | 55.49 | 681 |
| census | 00000094 | 55.08 | 536 |
| census | 00000497 | 52.89 | 648 |
| census | 00000193 | 51.29 | 658 |
| 3d-builds | nir-050 | 49.62 | 70 |
| census | 00000087 | 49.37 | 310 |
| census | 00000702 | 49.22 | 972 |
| census | 00000547 | 48.72 | 764 |
| census | 00000205 | 48.4 | 537 |
| census | 00000097 | 47.96 | 596 |
| census | 00000011 | 47.54 | 536 |
| census | 00000204 | 46.73 | 659 |
| census | 00000207 | 42.57 | 535 |
| census | 00000723 | 42.13 | 60 |
| census | 00000281 | 39.81 | 454 |
| 3d-builds | nir-051 | 39.79 | 72 |
| census | 00000472 | 39.74 | 148 |
| census | 00000546 | 39.67 | 328 |
| census | 00000792 | 38.69 | 207 |
| 3d-builds | fen-016 | 38.0 | 285 |
| 3d-builds | nir-111 | 36.43 | 123 |
| census | 00000046 | 36.31 | 989 |
| 3d-builds | gas-001 | 36.2 | 316 |
| 3d-builds | pri-001 | 36.16 | 312 |
| census | 00000735 | 35.19 | 409 |
| census | 00000533 | 34.39 | 1044 |
| census | 00000187 | 33.7 | 124 |
| census | 00000208 | 33.13 | 496 |
| 3d-builds | nir-127 | 32.62 | 120 |
| 3d-builds | lou-001 | 31.62 | 344 |
| census | 00000416 | 31.58 | 496 |
| census | 00000227 | 28.94 | 648 |
| 3d-builds | pri-002 | 28.2 | 311 |
| census | 00000936 | 27.0 | 131 |
| census | 00000156 | 26.69 | 436 |
| census | 00000225 | 26.41 | 498 |
| 3d-builds | nir-058 | 26.1 | 71 |
| census | 00000548 | 26.05 | 321 |
| census | 00000017 | 26.03 | 860 |
| census | 00000033 | 25.96 | 541 |
| census | 00000917 | 24.86 | 618 |
| 3d-builds | gas-002 | 24.4 | 318 |
| census | 00000803 | 24.12 | 1092 |
| census | 00000756 | 23.53 | 317 |
| census | 00000595 | 23.0 | 619 |
| 3d-builds | nir-055 | 22.83 | 73 |
| 3d-builds | nir-123 | 22.82 | 121 |
| 3d-builds | nir-231 | 22.57 | 159 |
| census | 00000744 | 21.54 | 157 |
| census | 00000788 | 21.37 | 199 |
| census | 00000226 | 20.97 | 496 |
| census | 00000499 | 20.32 | 196 |
| 3d-builds | nir-054 | 20.08 | 72 |
| census | 00000648 | 20.03 | 234 |
| census | 00000448 | 19.36 | 496 |
| census | 00000150 | 19.04 | 355 |
| census | 00000666 | 18.62 | 231 |
| 3d-builds | nir-241 | 17.72 | 101 |
| 3d-builds | nir-243 | 17.45 | 160 |
| 3d-builds | nir-008 | 16.95 | 726 |
| 3d-builds | nir-151 | 16.89 | 380 |
| 3d-builds | nir-131 | 16.65 | 123 |
| 3d-builds | nir-215 | 16.63 | 496 |
| census | 00000916 | 16.61 | 428 |
| census | 00000640 | 16.55 | 286 |
| 3d-builds | nir-251 | 16.43 | 161 |
| 3d-builds | nir-145 | 16.3 | 374 |
| 3d-builds | nir-114 | 16.22 | 105 |
| census | 00000465 | 16.16 | 108 |
| 3d-builds | nir-059 | 16.09 | 72 |
| 3d-builds | nir-146 | 16.01 | 374 |
| 3d-builds | nir-047 | 16.01 | 64 |
| 3d-builds | nir-257 | 15.89 | 101 |
| 3d-builds | nir-249 | 15.79 | 106 |
| 3d-builds | nir-018 | 15.66 | 363 |
| 3d-builds | nir-252 | 15.58 | 135 |
| 3d-builds | nir-122 | 15.57 | 103 |
| census | 00000155 | 15.55 | 454 |
| 3d-builds | nir-250 | 15.51 | 104 |
| census | 00000388 | 15.01 | 120 |
| census | 00000435 | 14.94 | 384 |
| census | 00000776 | 14.8 | 420 |
| 3d-builds | tur-009 | 14.48 | 218 |
| 3d-builds | nir-010 | 14.45 | 325 |
| 3d-builds | nir-237 | 14.26 | 165 |
| census | 00000565 | 14.21 | 513 |
| 3d-builds | nir-218 | 13.8 | 335 |
| census | 00000040 | 13.66 | 377 |
| 3d-builds | nir-137 | 13.62 | 149 |
| 3d-builds | nir-191 | 13.58 | 172 |
| 3d-builds | pok-003 | 13.58 | 253 |
| 3d-builds | nir-036 | 13.47 | 170 |
| 3d-builds | nir-015 | 13.42 | 330 |
| 3d-builds | nir-178 | 13.0 | 214 |
| census | 00000495 | 12.85 | 343 |
| 3d-builds | nir-143 | 12.59 | 312 |
| 3d-builds | nir-045 | 12.58 | 110 |
| census | 00000086 | 12.3 | 286 |
| 3d-builds | nir-244 | 12.29 | 160 |
| 3d-builds | nir-267 | 12.06 | 160 |
| 3d-builds | nir-265 | 12.01 | 101 |
| 3d-builds | nir-217 | 11.96 | 293 |
| 3d-builds | nir-153 | 11.78 | 131 |
| census | 00000471 | 11.62 | 317 |
| census | 00000656 | 11.56 | 273 |
| census | 00000244 | 11.5 | 201 |
| 3d-builds | nir-232 | 11.23 | 154 |
| 3d-builds | nir-162 | 11.09 | 285 |
| 3d-builds | nir-220 | 11.08 | 326 |
| census | 00000947 | 10.96 | 146 |
| 3d-builds | nir-138 | 10.92 | 292 |
| 3d-builds | nir-258 | 10.92 | 101 |
| 3d-builds | nir-107 | 10.9 | 126 |
| census | 00000690 | 10.89 | 219 |
| 3d-builds | nir-037 | 10.73 | 209 |
| census | 00000460 | 10.63 | 163 |
| census | 00000398 | 10.6 | 260 |
| 3d-builds | nir-268 | 10.56 | 159 |
| 3d-builds | nir-144 | 10.55 | 355 |
| census | 00000765 | 10.49 | 125 |
| 3d-builds | nir-098 | 10.37 | 272 |
| 3d-builds | nir-148 | 10.12 | 345 |
| 3d-builds | nir-139 | 10.1 | 347 |
