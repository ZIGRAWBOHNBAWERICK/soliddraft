# STEP import score

Written by `ci/step_score.py report`; run it again rather than editing this page. [How it is scored and run](../step-score.md).

SolidDraft d4182ae75 with Catallax 77a672a53. Files whose verdict the script here can judge otherwise than the script of the first run were run again on a second machine, and 92 of those runs are used: the ones where neither run hit a time or memory limit.

Scored with program 6f83d11dab21 (3347 files), program efea3482291a (92 files). A program is named by the start of its SHA-256.

| | 3d-builds | census | assemblies |
| --- | ---: | ---: | ---: |
| Files in the list | 422 | 3000 | 17 |
| Run | 422 | 3000 | 17 |
| Not fetched | 0 | 0 | 0 |
| Holds no body, not scored | 0 | 1 | 5 |
| **Full marks** | **415 of 422** | **2444 of 2999** | **7 of 12** |
| opens | 421 of 422 | 2882 of 2999 | 12 of 12 |
| shape | 421 of 422 | 2777 of 2902 | 11 of 12 |
| draws | 421 of 422 | 2893 of 2999 | 12 of 12 |
| tolerance | 415 of 422 | 2641 of 2999 | 8 of 12 |
| reopens | 421 of 422 | 2911 of 2999 | 12 of 12 |
| hole | 414 of 415 | 2725 of 2916 | 11 of 12 |
| Not fully judged, so without full marks: OpenCASCADE gave no answer | 0 | 100 | 0 |
| Opens and draws in 10 s and 2048 MB | 413 of 422 | 2469 of 2999 | 12 of 12 |
| Bodies, and exact ones | 746, 203 | 10435, 3006 | 18, 0 |
| States a wider gap than the file allows itself | 0 | 178 | 3 |

## Files without full marks, by cause

A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in its drawing has no volume to show. The tables beside this page list every item of every file.

### 277: tolerance, an edge has no measured gap

3d-builds (6): aut-001, aut-012, fen-015, fen-016, lou-001, nir-020

census (268): 00000023, 00000085, 00000090, 00000094, 00000113, 00000187, 00000208, 00000223, 00000226, 00000244, 00000302, 00000304, 00000308, 00000313, 00000398, 00000416, 00000433, 00000448, 00000474, 00000478, 00000482, 00000483, 00000489, 00000495, 00000499, 00000533, 00000567, 00000577, 00000595, 00000640, 00000666, 00000702, 00000703, 00000726, 00000735, 00000744, 00000916, 00000917, 00000942, 00000947, 00000964, 00000992, 00001076, 00001082, 00001096, 00001142, 00001166, 00001192, 00001226, 00001316, 00001325, 00001326, 00001359, 00001365, 00001418, 00001426, 00001436, 00001464, 00001480, 00001498, 00001521, 00001570, 00001622, 00001654, 00001669, 00001676, 00001681, 00001683, 00001690, 00001725, 00001732, 00001754, 00001779, 00001802, 00001803, 00001805, 00001839, 00001861, 00001912, 00001937, 00001938, 00002044, 00002047, 00002048, 00002190, 00002192, 00002250, 00002252, 00002254, 00002261, 00002301, 00002382, 00002443, 00002451, 00002463, 00002573, 00002622, 00002639, 00002700, 00002774, 00002779, 00002780, 00002815, 00002819, 00002843, 00002911, 00002918, 00002934, 00003125, 00003154, 00003158, 00003159, 00003190, 00003242, 00003251, 00003297, 00003470, 00003472, 00003473, 00003487, 00003491, 00003578, 00003579, 00003612, 00003620, 00003658, 00003841, 00003886, 00003972, 00003984, 00004010, 00004162, 00004165, 00004166, 00004167, 00004209, 00004232, 00004247, 00004291, 00004302, 00004305, 00004400, 00004426, 00004428, 00004502, 00004536, 00004540, 00004545, 00004575, 00004659, 00004740, 00004908, 00004976, 00004977, 00005045, 00005074, 00005104, 00005106, 00005131, 00005238, 00005253, 00005254, 00005339, 00005364, 00005429, 00005430, 00005446, 00005571, 00005631, 00005682, 00005773, 00005813, 00005819, 00005865, 00005926, 00005936, 00005992, 00006104, 00006107, 00006152, 00006189, 00006228, 00006281, 00006349, 00006352, 00006360, 00006377, 00006613, 00006666, 00006668, 00006722, 00006775, 00006832, 00006901, 00006902, 00006903, 00006906, 00007006, 00007094, 00007105, 00007176, 00007182, 00007276, 00007285, 00007420, 00007524, 00007531, 00007562, 00007651, 00007682, 00007690, 00007693, 00007755, 00007761, 00007775, 00007785, 00007799, 00007803, 00007857, 00007912, 00007915, 00007973, 00008091, 00008116, 00008121, 00008265, 00008304, 00008330, 00008363, 00008481, 00008552, 00008575, 00008578, 00008604, 00008667, 00008710, 00008764, 00008826, 00008832, 00008833, 00008924, 00008946, 00008952, 00008956, 00008988, 00009008, 00009059, 00009123, 00009226, 00009275, 00009313, 00009360, 00009386, 00009393, 00009401, 00009410, 00009475, 00009490, 00009506, 00009651, 00009705, 00009763, 00009765, 00009793, 00009810, 00009850, 00009861, 00009949

assemblies (3): FOOT_BACK_000, FOOT_FRONT_000, HEAD_FRONT

### 42: opens, opening takes over 4096 MB

census (42): 00000194, 00000217, 00000402, 00000569, 00000623, 00000773, 00000959, 00000977, 00001054, 00001125, 00001355, 00002089, 00002490, 00002986, 00003171, 00003322, 00003862, 00004044, 00004180, 00004332, 00004337, 00004611, 00005410, 00005427, 00005476, 00005586, 00005641, 00005642, 00006159, 00006379, 00007662, 00007712, 00009205, 00009213, 00009272, 00009392, 00009395, 00009442, 00009446, 00009848, 00009852, 00009968

### 39: opens, a loose surface is left out

census (39): 00000225, 00001077, 00001576, 00001804, 00001868, 00001878, 00001881, 00001889, 00002449, 00003140, 00003148, 00003752, 00003969, 00003985, 00004385, 00004483, 00004729, 00005485, 00005486, 00005860, 00005986, 00006257, 00006325, 00006402, 00007248, 00007512, 00007623, 00007627, 00008292, 00009202, 00009261, 00009394, 00009509, 00009511, 00009588, 00009590, 00009600, 00009721, 00009991

### 29: draws, a drawn face is folded

census (29): 00000454, 00000776, 00000781, 00000788, 00001197, 00001448, 00002182, 00002765, 00002833, 00002937, 00003057, 00003104, 00003469, 00003575, 00003650, 00003665, 00003672, 00005573, 00005769, 00006169, 00006335, 00006602, 00006621, 00007124, 00008206, 00008660, 00008855, 00008856, 00009451

### 21: opens, opening takes over 300 s

census (21): 00000011, 00000040, 00000084, 00000155, 00000156, 00000205, 00000207, 00000414, 00000432, 00000449, 00001610, 00001761, 00002811, 00004604, 00005594, 00006483, 00007147, 00007694, 00008382, 00009193, 00009206

### 17: hole, This hole could not be made, so try another size or place

census (17): 00001589, 00003888, 00004382, 00004941, 00005395, 00005528, 00005831, 00006297, 00006355, 00006568, 00007083, 00007819, 00008011, 00008072, 00008573, 00008873, 00009679

### 12: shape, The faces of this body do not close and it has no weight, so check the body for a missing face

census (12): 00000192, 00000193, 00000204, 00000227, 00000497, 00004508, 00006569, 00006570, 00006751, 00007196, 00008638, 00008829

### 8: shape, The file does not say for sure on which side of one of its faces the material of this body is, so mark that face and ask for the part to be exported again

census (8): 00000229, 00000546, 00000756, 00002824, 00003278, 00004726, 00007177, 00009203

### 8: shape, area differs from OpenCASCADE

census (8): 00000792, 00001848, 00004463, 00004878, 00004880, 00005861, 00006180, 00006407

### 7: reopens, saving and reopening takes over 4096 MB

census (7): 00003577, 00003663, 00004262, 00005293, 00005665, 00006404, 00008464

### 6: hole, a flat face is not known as flat

census (5): 00000419, 00002912, 00004112, 00005170, 00005911

assemblies (1): dm1-id-214

### 6: opens, a loose surface is left out: This STEP body opened, but its surfaces could not be displayed. Try exporting it again

census (6): 00001762, 00003636, 00005004, 00007084, 00007153, 00009065

### 5: draws, a face is left out of the drawing (the face's boundary crosses itself)

census (5): 00006605, 00007578, 00007583, 00008888, 00009790

### 5: hole, after the hole the part has no volume

census (5): 00000421, 00000803, 00006755, 00007750, 00007751

### 5: opens, a face of a loose surface is left out

census (5): 00001608, 00003341, 00003701, 00005838, 00008543

### 5: shape, the written STEP file has another volume

census (5): 00005169, 00005360, 00005687, 00007324, 00008189

### 5: shape, volume differs from OpenCASCADE

census (4): 00001721, 00003463, 00003590, 00003622

assemblies (1): HEAD_BACK

### 4: reopens, saving and reopening takes over 300 s

census (4): 00002042, 00002176, 00005604, 00008487

### 4: shape, The file does not say for sure on which side of face X the material of this body is, so mark that face and ask for the part to be exported again

census (4): 00002306, 00002902, 00003642, 00003693

### 3: hole, reopening with the hole takes over 300 s

census (3): 00000046, 00005697, 00006353

### 3: opens, a loose surface is left out: This STEP body's surfaces or curves could not be read. Export it again as a STEP solid

census (3): 00002563, 00002619, 00003854

### 2: draws, a face is left out of the drawing (a boundary comes back to its start at another place)

census (2): 00005729, 00005855

### 2: hole, This shape could not be displayed, so try suppressing a feature

census (2): 00009282, 00009771

### 2: hole, after the hole a drawn face is folded

census (2): 00001194, 00006172

### 2: hole, after the hole the drawn mesh is not where the body is

census (2): 00002364, 00002993

### 2: hole, after the hole the solid is not valid in OpenCASCADE

census (2): 00000866, 00004672

### 2: hole, the hole takes over 300 s

census (2): 00003479, 00004544

### 2: shape, The mass properties of this body could not be calculated, so try turning off its last feature

census (2): 00000286, 00007869

### 1: draws, a face is left out of the drawing (source face has no previewable interior)

census (1): 00006499

### 1: draws, a face is left out of the drawing (the surface breaks off between neighbouring points of the face)

census (1): 00009391

### 1: draws, the drawn mesh does not have the size of the body

census (1): 00008582

### 1: hole, The part would touch itself there, with no thickness in between. Move it or change its size

census (1): 00002543

### 1: hole, after the hole a face is left out of the drawing (the face lies on both sides of its boundary)

census (1): 00000445

### 1: hole, no flat face has room for a hole

census (1): 00002285

### 1: hole, reopening with the hole takes over 4096 MB

census (1): 00007010

### 1: hole, the hole also cuts what stands in front of its face

census (1): 00007002

### 1: hole, the hole takes over 4096 MB

census (1): 00008058

### 1: hole, the written STEP file does not have the hole

census (1): 00002423

### 1: opens, This file could not be read as a STEP solid

census (1): 00003087

### 1: opens, drawing takes over 4096 MB

3d-builds (1): tur-001

### 1: shape, STEP export: This shape cannot be written as STEP, so export STL or try a simpler shape

census (1): 00002357

### 1: shape, This body could not be weighed, so export it as STEP and open that file to weigh it

census (1): 00000064

### 1: shape, This body encloses no volume, so it has no weight to give

census (1): 00008602

### 1: shape, This operation reached its calculation limit. Try a simpler shape or suppress a feature

census (1): 00001945

### 1: shape, a body is not where the file has it

census (1): 00008579

### 1: shape, the written STEP file has a body in another place

census (1): 00009119

### 1: shape, the written STEP file is not valid in OpenCASCADE

census (1): 00005286

## Not fully judged

OpenCASCADE gave no answer here, which says nothing about SolidDraft.

- 75: OpenCASCADE does not read the file whole: census 00000085, census 00000225, census 00000803, census 00001032, census 00001077, census 00001467, census 00001576, census 00001608, census 00001731, census 00001804, census 00001868, census 00001878, census 00001881, census 00001889, census 00002141, census 00002382, census 00002449, census 00002484, census 00002563, census 00002619, census 00003140, census 00003148, census 00003341, census 00003608, census 00003701, census 00003752, census 00003854, census 00003875, census 00003969, census 00003985, census 00004163, census 00004165, census 00004166, census 00004167, census 00004479, census 00004483, census 00004729, census 00004941, census 00005485, census 00005486, census 00005583, census 00005606, census 00005838, census 00005860, census 00005986, census 00006257, census 00006295, census 00006325, census 00006377, census 00006402, census 00006434, census 00006499, census 00006543, census 00006613, census 00006755, census 00007248, census 00007512, census 00007623, census 00007624, census 00007627, census 00007803, census 00008292, census 00008487, census 00008543, census 00009202, census 00009261, census 00009394, census 00009401, census 00009509, census 00009511, census 00009588, census 00009590, census 00009600, census 00009721, census 00009991
- 14: OpenCASCADE takes over 300 s: census 00000533, census 00000899, census 00001848, census 00002182, census 00002622, census 00003057, census 00003067, census 00004393, census 00005573, census 00006605, census 00007500, census 00008058, census 00009119, census 00009844
- 11: OpenCASCADE's volume moves with the point it is summed about by more than the two differ: census 00000094, census 00000419, census 00000421, census 00000792, census 00002433, census 00005687, census 00005861, census 00005985, census 00006180, census 00006407, census 00008600

## Over 10 s or 2048 MB to open and draw

| Set | File | Seconds | MB |
| --- | --- | ---: | ---: |
| census | 00000094 | 308.96 | 556 |
| census | 00000225 | 299.73 | 578 |
| census | 00008660 | 299.22 | 1331 |
| census | 00008888 | 294.04 | 3158 |
| census | 00000595 | 281.72 | 617 |
| census | 00008487 | 281.01 | 1069 |
| census | 00000917 | 275.1 | 616 |
| census | 00000435 | 268.56 | 371 |
| census | 00007853 | 253.27 | 1262 |
| census | 00006404 | 252.42 | 3193 |
| census | 00002042 | 251.55 | 1511 |
| census | 00003479 | 248.81 | 1983 |
| census | 00005665 | 244.38 | 2082 |
| census | 00008464 | 241.06 | 3514 |
| census | 00001576 | 233.98 | 1545 |
| census | 00000023 | 222.64 | 467 |
| census | 00006613 | 218.97 | 463 |
| census | 00005004 | 218.24 | 2988 |
| census | 00007803 | 217.8 | 3087 |
| census | 00005697 | 212.3 | 988 |
| census | 00003663 | 209.88 | 2918 |
| census | 00002176 | 207.38 | 1511 |
| census | 00009065 | 207.04 | 2980 |
| census | 00004544 | 206.5 | 382 |
| census | 00005604 | 206.39 | 1774 |
| census | 00005293 | 202.44 | 2246 |
| census | 00006189 | 187.95 | 429 |
| census | 00001076 | 178.26 | 335 |
| census | 00000085 | 174.31 | 996 |
| census | 00000964 | 173.41 | 1950 |
| census | 00003482 | 164.79 | 1859 |
| census | 00005395 | 160.74 | 717 |
| census | 00000482 | 158.91 | 1550 |
| census | 00000690 | 157.04 | 322 |
| census | 00000702 | 153.92 | 934 |
| census | 00003140 | 151.03 | 3588 |
| census | 00000677 | 149.85 | 1336 |
| census | 00000204 | 147.59 | 601 |
| census | 00002511 | 140.79 | 677 |
| census | 00007373 | 134.57 | 1182 |
| census | 00002085 | 134.18 | 1635 |
| census | 00000193 | 128.69 | 601 |
| census | 00007387 | 127.67 | 971 |
| census | 00000236 | 123.8 | 1379 |
| census | 00006705 | 121.33 | 201 |
| census | 00007372 | 120.51 | 1154 |
| census | 00001669 | 118.88 | 461 |
| census | 00006295 | 115.93 | 1202 |
| census | 00008321 | 115.56 | 138 |
| census | 00000735 | 115.32 | 330 |
| census | 00002816 | 114.23 | 315 |
| census | 00005719 | 112.55 | 1416 |
| census | 00004485 | 112.09 | 941 |
| census | 00007371 | 110.45 | 1049 |
| census | 00001804 | 110.19 | 3591 |
| census | 00000497 | 107.41 | 599 |
| census | 00000992 | 107.08 | 332 |
| census | 00000533 | 105.77 | 764 |
| census | 00008005 | 105.56 | 410 |
| census | 00006576 | 105.53 | 301 |
| census | 00000448 | 104.94 | 466 |
| census | 00003577 | 103.01 | 3204 |
| census | 00002446 | 102.43 | 1172 |
| census | 00000781 | 102.18 | 791 |
| census | 00005739 | 101.2 | 1173 |
| census | 00005992 | 100.8 | 252 |
| census | 00009705 | 99.14 | 1279 |
| census | 00001861 | 98.38 | 1364 |
| census | 00004010 | 96.96 | 324 |
| census | 00000398 | 96.75 | 340 |
| census | 00006605 | 96.65 | 349 |
| census | 00004028 | 96.34 | 557 |
| census | 00001226 | 96.33 | 899 |
| census | 00005235 | 95.58 | 297 |
| census | 00000474 | 95.53 | 246 |
| census | 00000281 | 95.37 | 407 |
| census | 00001357 | 94.83 | 1353 |
| census | 00000226 | 92.78 | 470 |
| census | 00000433 | 92.75 | 341 |
| census | 00007404 | 92.74 | 793 |
| census | 00004230 | 92.38 | 401 |
| census | 00006353 | 92.21 | 284 |
| census | 00007393 | 92.14 | 570 |
| census | 00000489 | 91.49 | 200 |
| census | 00001367 | 91.45 | 319 |
| census | 00007912 | 90.51 | 256 |
| census | 00009490 | 89.03 | 388 |
| census | 00008604 | 88.16 | 566 |
| census | 00001678 | 87.49 | 1183 |
| census | 00000227 | 87.3 | 598 |
| census | 00007010 | 85.42 | 1707 |
| census | 00000656 | 85.31 | 348 |
| census | 00000208 | 83.25 | 469 |
| census | 00008952 | 82.61 | 369 |
| census | 00001111 | 82.42 | 329 |
| census | 00000192 | 80.31 | 600 |
| census | 00006727 | 78.54 | 1066 |
| census | 00000771 | 78.31 | 296 |
| census | 00000640 | 77.88 | 358 |
| census | 00003279 | 76.85 | 819 |
| census | 00004508 | 76.63 | 604 |
| census | 00008058 | 75.86 | 1626 |
| census | 00005687 | 75.04 | 1913 |
| census | 00000495 | 74.9 | 372 |
| census | 00006657 | 74.61 | 273 |
| census | 00006729 | 74.27 | 301 |
| census | 00003610 | 73.55 | 1353 |
| census | 00000666 | 71.96 | 244 |
| census | 00001290 | 71.8 | 375 |
| census | 00008121 | 71.08 | 272 |
| census | 00007926 | 70.61 | 881 |
| census | 00001945 | 70.55 | 172 |
| census | 00009240 | 70.25 | 252 |
| census | 00005336 | 70.06 | 199 |
| census | 00008946 | 69.25 | 401 |
| census | 00002336 | 67.56 | 719 |
| census | 00007006 | 65.97 | 224 |
| census | 00006086 | 65.68 | 246 |
| census | 00000286 | 65.46 | 646 |
| census | 00000416 | 64.57 | 468 |
| census | 00001379 | 63.51 | 237 |
| census | 00006543 | 63.48 | 999 |
| census | 00009509 | 62.96 | 527 |
| census | 00001513 | 62.66 | 1328 |
| census | 00009201 | 61.38 | 336 |
| census | 00000899 | 61.3 | 494 |
| census | 00004247 | 61.0 | 233 |
| census | 00001096 | 60.56 | 316 |
| census | 00002619 | 60.01 | 1518 |
| census | 00005926 | 59.65 | 220 |
| census | 00009850 | 59.4 | 1186 |
| census | 00006377 | 58.17 | 1080 |
| census | 00002746 | 57.95 | 464 |
| census | 00005571 | 57.49 | 242 |
| census | 00000187 | 57.08 | 499 |
| census | 00006755 | 56.38 | 902 |
| census | 00005855 | 56.29 | 780 |
| census | 00003137 | 55.47 | 695 |
| census | 00000891 | 55.08 | 902 |
| census | 00006325 | 54.83 | 333 |
| census | 00001725 | 54.5 | 765 |
| census | 00008091 | 53.95 | 197 |
| census | 00009202 | 53.8 | 454 |
| census | 00002175 | 53.6 | 487 |
| census | 00007649 | 53.53 | 294 |
| census | 00009511 | 53.4 | 555 |
| census | 00001608 | 53.3 | 501 |
| census | 00005729 | 53.16 | 779 |
| 3d-builds | tur-001 | 53.08 | 2927 |
| census | 00004941 | 51.07 | 200 |
| census | 00004105 | 50.89 | 903 |
| census | 00008097 | 49.92 | 726 |
| census | 00000099 | 49.67 | 340 |
| census | 00000046 | 48.15 | 1121 |
| census | 00000313 | 48.11 | 915 |
| census | 00006398 | 47.62 | 269 |
| census | 00006327 | 46.84 | 208 |
| census | 00002192 | 46.35 | 204 |
| census | 00007506 | 46.35 | 672 |
| census | 00001136 | 45.39 | 534 |
| census | 00000017 | 45.0 | 575 |
| census | 00000644 | 44.56 | 695 |
| census | 00007296 | 44.26 | 438 |
| census | 00002048 | 43.92 | 912 |
| census | 00005364 | 43.4 | 276 |
| census | 00007799 | 42.92 | 260 |
| census | 00001521 | 42.52 | 307 |
| census | 00007524 | 42.2 | 332 |
| census | 00006666 | 42.1 | 315 |
| census | 00000129 | 41.98 | 174 |
| census | 00003470 | 41.61 | 311 |
| census | 00009125 | 41.49 | 535 |
| census | 00000064 | 41.37 | 183 |
| census | 00007248 | 40.93 | 1582 |
| census | 00007153 | 40.92 | 1502 |
| census | 00002349 | 40.72 | 490 |
| census | 00006402 | 40.5 | 605 |
| census | 00001192 | 40.15 | 225 |
| census | 00001732 | 40.13 | 205 |
| census | 00005773 | 39.71 | 318 |
| census | 00000803 | 39.6 | 1024 |
| census | 00004262 | 39.5 | 3488 |
| census | 00002819 | 39.44 | 306 |
| census | 00001754 | 39.35 | 170 |
| census | 00008802 | 39.15 | 383 |
| census | 00005437 | 38.94 | 534 |
| census | 00001166 | 38.84 | 199 |
| census | 00009119 | 37.28 | 587 |
| census | 00006355 | 37.18 | 315 |
| census | 00002665 | 36.89 | 185 |
| census | 00007398 | 36.86 | 254 |
| census | 00002291 | 36.67 | 199 |
| census | 00001487 | 36.26 | 238 |
| census | 00001676 | 36.14 | 314 |
| census | 00009394 | 36.07 | 876 |
| census | 00007583 | 36.02 | 227 |
| census | 00008486 | 34.87 | 209 |
| census | 00001839 | 34.84 | 1202 |
| census | 00004908 | 34.68 | 326 |
| census | 00003226 | 34.45 | 223 |
| census | 00000483 | 34.01 | 273 |
| census | 00004179 | 33.55 | 543 |
| census | 00007105 | 33.39 | 303 |
| census | 00006602 | 33.19 | 250 |
| census | 00000150 | 33.16 | 338 |
| census | 00002993 | 32.3 | 315 |
| census | 00002630 | 32.28 | 477 |
| census | 00001940 | 32.13 | 679 |
| census | 00007947 | 32.12 | 457 |
| census | 00001418 | 32.1 | 298 |
| census | 00002934 | 31.99 | 131 |
| census | 00000471 | 31.9 | 308 |
| census | 00005256 | 31.8 | 242 |
| census | 00000548 | 31.79 | 309 |
| census | 00000003 | 31.53 | 160 |
| census | 00000454 | 31.49 | 1038 |
| census | 00003684 | 31.36 | 1051 |
| census | 00001743 | 31.29 | 193 |
| census | 00006722 | 31.23 | 213 |
| census | 00008025 | 31.15 | 273 |
| census | 00008239 | 30.99 | 194 |
| census | 00008304 | 30.88 | 196 |
| census | 00000244 | 30.69 | 254 |
| census | 00004077 | 30.69 | 309 |
| census | 00008297 | 30.41 | 222 |
| census | 00007830 | 30.13 | 425 |
| census | 00005991 | 30.05 | 229 |
| census | 00008573 | 29.85 | 413 |
| census | 00003473 | 29.78 | 285 |
| census | 00002382 | 29.69 | 406 |
| census | 00005985 | 29.67 | 323 |
| census | 00005573 | 29.65 | 282 |
| census | 00000818 | 29.61 | 213 |
| census | 00006746 | 29.6 | 421 |
| census | 00005838 | 28.72 | 763 |
| census | 00002080 | 28.39 | 619 |
| census | 00004167 | 28.29 | 423 |
| census | 00002918 | 28.24 | 206 |
| census | 00007693 | 28.17 | 224 |
| census | 00002622 | 28.02 | 244 |
| census | 00005147 | 27.97 | 178 |
| census | 00008118 | 27.93 | 344 |
| census | 00006832 | 27.82 | 132 |
| census | 00007666 | 27.77 | 396 |
| census | 00001216 | 27.74 | 190 |
| census | 00002328 | 27.17 | 186 |
| census | 00009790 | 27.17 | 228 |
| census | 00008481 | 27.0 | 136 |
| census | 00008600 | 26.82 | 578 |
| census | 00005286 | 26.74 | 176 |
| census | 00008375 | 26.47 | 235 |
| census | 00004729 | 26.46 | 336 |
| census | 00008316 | 26.34 | 172 |
| census | 00002774 | 26.2 | 403 |
| census | 00001868 | 26.19 | 337 |
| census | 00005251 | 26.19 | 242 |
| census | 00005993 | 26.19 | 231 |
| census | 00003104 | 26.09 | 285 |
| census | 00001197 | 26.08 | 821 |
| census | 00002937 | 26.01 | 286 |
| census | 00009282 | 25.97 | 354 |
| census | 00008494 | 25.9 | 394 |
| census | 00001035 | 25.75 | 213 |
| census | 00004761 | 25.58 | 233 |
| census | 00001426 | 25.54 | 475 |
| census | 00000465 | 25.53 | 166 |
| census | 00006347 | 25.44 | 194 |
| census | 00007419 | 25.42 | 170 |
| census | 00008246 | 25.35 | 235 |
| census | 00003854 | 25.32 | 1125 |
| census | 00007664 | 25.32 | 318 |
| census | 00003453 | 25.19 | 158 |
| census | 00003492 | 24.82 | 252 |
| census | 00009814 | 24.75 | 306 |
| census | 00007578 | 24.69 | 185 |
| census | 00007627 | 24.69 | 667 |
| census | 00009647 | 24.68 | 248 |
| census | 00007030 | 24.56 | 674 |
| census | 00009506 | 24.55 | 307 |
| census | 00000033 | 24.31 | 507 |
| census | 00000341 | 24.15 | 306 |
| census | 00008188 | 24.15 | 207 |
| census | 00000916 | 23.66 | 407 |
| census | 00008334 | 23.66 | 222 |
| census | 00005488 | 23.45 | 394 |
| census | 00005986 | 23.38 | 372 |
| census | 00001762 | 23.31 | 881 |
| census | 00004162 | 23.3 | 418 |
| census | 00006751 | 22.99 | 243 |
| census | 00009497 | 22.61 | 243 |
| census | 00002538 | 22.58 | 373 |
| census | 00005253 | 22.49 | 197 |
| census | 00000547 | 22.43 | 345 |
| census | 00001802 | 22.22 | 178 |
| census | 00007086 | 22.19 | 178 |
| census | 00000014 | 21.98 | 234 |
| census | 00002151 | 21.93 | 797 |
| census | 00008090 | 21.89 | 180 |
| census | 00005254 | 21.81 | 202 |
| census | 00009362 | 21.67 | 304 |
| census | 00000764 | 21.6 | 206 |
| census | 00004112 | 21.55 | 429 |
| census | 00001956 | 21.55 | 168 |
| census | 00007074 | 21.48 | 165 |
| census | 00007420 | 21.48 | 285 |
| census | 00003100 | 21.47 | 323 |
| census | 00008586 | 21.41 | 158 |
| census | 00006352 | 21.38 | 630 |
| census | 00004570 | 21.2 | 166 |
| census | 00001681 | 20.94 | 217 |
| census | 00003069 | 20.91 | 421 |
| census | 00003665 | 20.84 | 122 |
| census | 00002126 | 20.74 | 213 |
| census | 00007785 | 20.69 | 580 |
| census | 00007414 | 20.68 | 265 |
| census | 00004163 | 20.33 | 208 |
| census | 00007593 | 20.13 | 225 |
| census | 00005092 | 20.05 | 155 |
| census | 00005172 | 20.01 | 132 |
| census | 00007002 | 19.92 | 475 |
| census | 00008575 | 19.79 | 384 |
| census | 00006324 | 19.72 | 249 |
| census | 00003353 | 19.68 | 394 |
| census | 00005280 | 19.67 | 273 |
| census | 00003672 | 19.28 | 342 |
| census | 00009261 | 19.27 | 234 |
| census | 00003249 | 19.11 | 227 |
| census | 00008658 | 19.08 | 276 |
| census | 00009561 | 19.03 | 372 |
| census | 00007117 | 19.0 | 207 |
| census | 00006152 | 18.98 | 228 |
| census | 00000765 | 18.77 | 207 |
| census | 00002912 | 18.73 | 1107 |
| census | 00001912 | 18.67 | 142 |
| census | 00001431 | 18.36 | 242 |
| census | 00001464 | 18.19 | 810 |
| census | 00009721 | 18.17 | 247 |
| census | 00003472 | 18.08 | 267 |
| census | 00009401 | 18.05 | 117 |
| census | 00007503 | 17.9 | 298 |
| census | 00006370 | 17.8 | 530 |
| census | 00000010 | 17.3 | 157 |
| census | 00003424 | 17.28 | 146 |
| census | 00003966 | 17.2 | 176 |
| census | 00005523 | 17.2 | 175 |
| census | 00005800 | 17.02 | 335 |
| census | 00003116 | 16.98 | 379 |
| census | 00004174 | 16.96 | 211 |
| census | 00004710 | 16.87 | 486 |
| census | 00003752 | 16.85 | 307 |
| census | 00004576 | 16.77 | 229 |
| census | 00003450 | 16.7 | 179 |
| census | 00003977 | 16.7 | 453 |
| census | 00002911 | 16.6 | 324 |
| census | 00007623 | 16.56 | 495 |
| census | 00007152 | 16.3 | 145 |
| census | 00008578 | 16.19 | 172 |
| census | 00006621 | 16.08 | 319 |
| census | 00000232 | 16.03 | 190 |
| census | 00005769 | 15.8 | 207 |
| census | 00007477 | 15.72 | 352 |
| census | 00004166 | 15.69 | 363 |
| census | 00001085 | 15.67 | 193 |
| 3d-builds | lou-001 | 15.64 | 560 |
| census | 00009712 | 15.62 | 159 |
| census | 00004651 | 15.57 | 232 |
| census | 00000814 | 15.54 | 239 |
| census | 00001577 | 15.52 | 185 |
| census | 00003057 | 15.41 | 199 |
| census | 00009086 | 15.3 | 198 |
| census | 00003761 | 15.22 | 139 |
| census | 00008243 | 15.09 | 170 |
| census | 00002942 | 15.05 | 167 |
| census | 00004591 | 14.97 | 280 |
| census | 00001448 | 14.93 | 286 |
| census | 00008042 | 14.81 | 250 |
| census | 00008066 | 14.72 | 272 |
| census | 00002504 | 14.59 | 80 |
| census | 00006668 | 14.59 | 135 |
| census | 00007505 | 14.52 | 273 |
| census | 00008826 | 14.5 | 183 |
| census | 00009763 | 14.44 | 232 |
| census | 00007784 | 14.21 | 275 |
| census | 00009983 | 13.91 | 279 |
| census | 00008832 | 13.77 | 194 |
| census | 00004060 | 13.76 | 119 |
| census | 00007771 | 13.69 | 206 |
| census | 00001810 | 13.5 | 275 |
| census | 00004189 | 13.5 | 310 |
| census | 00009275 | 13.49 | 184 |
| census | 00007124 | 13.46 | 358 |
| census | 00003932 | 13.41 | 204 |
| census | 00001059 | 13.4 | 199 |
| census | 00002824 | 13.3 | 822 |
| census | 00009393 | 13.29 | 305 |
| census | 00008045 | 13.27 | 178 |
| census | 00006349 | 13.24 | 194 |
| census | 00000744 | 13.21 | 111 |
| census | 00003986 | 13.17 | 120 |
| census | 00006990 | 13.17 | 177 |
| census | 00007177 | 13.12 | 521 |
| census | 00001753 | 13.09 | 272 |
| census | 00003300 | 13.05 | 205 |
| census | 00003182 | 12.97 | 129 |
| census | 00001856 | 12.93 | 187 |
| census | 00008638 | 12.92 | 131 |
| census | 00007409 | 12.86 | 161 |
| census | 00006169 | 12.85 | 285 |
| census | 00001707 | 12.77 | 172 |
| 3d-builds | gas-002 | 12.74 | 314 |
| census | 00001365 | 12.69 | 254 |
| census | 00006015 | 12.68 | 302 |
| census | 00006206 | 12.49 | 457 |
| census | 00000604 | 12.48 | 187 |
| census | 00001752 | 12.45 | 164 |
| census | 00000766 | 12.44 | 225 |
| census | 00009349 | 12.34 | 121 |
| census | 00000118 | 12.3 | 186 |
| census | 00001593 | 12.19 | 224 |
| census | 00000360 | 12.16 | 870 |
| census | 00001088 | 12.14 | 291 |
| census | 00009614 | 12.05 | 206 |
| census | 00007422 | 11.97 | 532 |
| census | 00005485 | 11.96 | 190 |
| census | 00002247 | 11.94 | 134 |
| census | 00008543 | 11.77 | 265 |
| census | 00006891 | 11.75 | 64 |
| census | 00000756 | 11.73 | 302 |
| census | 00009985 | 11.69 | 480 |
| census | 00006334 | 11.66 | 220 |
| census | 00000776 | 11.62 | 279 |
| census | 00003615 | 11.6 | 347 |
| census | 00004659 | 11.56 | 287 |
| census | 00009531 | 11.56 | 303 |
| census | 00001805 | 11.39 | 186 |
| census | 00009991 | 11.32 | 772 |
| 3d-builds | gas-001 | 11.31 | 330 |
| census | 00006335 | 11.29 | 167 |
| census | 00007630 | 11.28 | 371 |
| census | 00000898 | 11.19 | 242 |
| census | 00002141 | 11.19 | 313 |
| census | 00002563 | 11.18 | 192 |
| census | 00002602 | 11.06 | 105 |
| census | 00001359 | 11.04 | 291 |
| census | 00000740 | 11.02 | 173 |
| census | 00002700 | 10.98 | 314 |
| census | 00003575 | 10.96 | 122 |
| census | 00000229 | 10.89 | 242 |
| census | 00005677 | 10.86 | 169 |
| census | 00003317 | 10.85 | 235 |
| census | 00001089 | 10.84 | 281 |
| census | 00005333 | 10.84 | 192 |
| 3d-builds | nir-017 | 10.78 | 150 |
| census | 00000460 | 10.76 | 139 |
| census | 00002784 | 10.75 | 187 |
| census | 00004575 | 10.74 | 276 |
| census | 00005936 | 10.6 | 346 |
| census | 00003880 | 10.59 | 239 |
| census | 00009565 | 10.57 | 241 |
| census | 00007819 | 10.47 | 223 |
| census | 00002765 | 10.46 | 111 |
| 3d-builds | pri-002 | 10.45 | 438 |
| 3d-builds | pri-001 | 10.4 | 438 |
| census | 00001325 | 10.39 | 170 |
| census | 00002101 | 10.35 | 187 |
| census | 00000839 | 10.31 | 332 |
| census | 00009056 | 10.28 | 241 |
| 3d-builds | gas-003 | 10.19 | 356 |
| census | 00001852 | 10.18 | 189 |
| census | 00009733 | 10.15 | 185 |
| 3d-builds | nir-215 | 10.11 | 306 |
| census | 00008569 | 10.11 | 258 |
| census | 00004426 | 10.09 | 175 |
| census | 00007608 | 10.07 | 220 |
| census | 00007531 | 10.05 | 133 |
