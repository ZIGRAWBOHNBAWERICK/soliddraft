# Interference and clearance

Interference Detection asks whether two placed parts overlap. Clearance Verification asks
whether they stay a given distance apart. Both compare every pair of parts in scope and
change nothing in the assembly. The code is `crates/soliddraft-assembly/src/interference/`;
the commands and the Interference panel are in `crates/soliddraft-app/src/interference/`.

## What this version supports

The check combines certified meshes with exact body queries on the pinned part revisions.
The report tier is `exact_and_certified_mesh`. Mesh bounds settle pairs already proved
apart. Exact queries refine the remaining pairs and undecided clearances.

| Check | What a pair can be |
|---|---|
| Interference | `clear`, `interferes`, `touching`, or unresolved `touching_or_undecided` |
| Clearance | `met`, `below` (at or under the clearance, overlaps included), or `undecided` |

The scope is the whole assembly or the parts at or under named occurrences: parts,
sub-assemblies and pattern members. Suppressed parts never take part; hidden parts take part
only when asked. Parts must be in the default configuration. There is no limit on how many
take part.

## How a pair is proven

Each part is rebuilt from the bytes of the revision its assembly pins, as mate proofs are,
and the kernel tessellates it with a requested chord bound, 0.01 mm unless the request names
another between 0.001 mm and 1 mm. The display copy and the screen's preview mesh never take
part. A mesh the kernel marks unproved, or one whose chord bound it could not certify, is
refused.

Catallax proves the bound per triangle over the whole patch of face the triangle covers:
each point of the patch and the matching point of the triangle are at most the bound apart.
The adapter keeps its f32 rounding inside the same bound. So a part and its mesh agree on
what is inside everywhere farther than the bound from either surface. Three rules follow:

- **Clear.** Two meshes farther apart than the sum of their bounds, neither inside the
  other, hold two parts that do not meet. A mesh may have several separate pieces, such as
  the copies of a pattern or the inner wall of a cavity. Since the two surfaces do not meet,
  each piece lies wholly inside the other mesh or wholly outside it, so one point of every
  piece of both meshes is tested. The pair's proven distance is the meshes' lower
  bound less that sum, up to the meshes' upper bound plus it.
- **Interferes.** A point inside both meshes, farther than each mesh's bound from it, is
  inside both parts. The result carries that point as `witness`.
- **Touching or undecided.** Anything else: the meshes come within the margin and no such
  point was found. Two parts that touch, overlap by less than the margin or stand apart by
  less than it all land here, and the result says which of those it cannot tell apart.

Whether a pair is clear, by the clearance when one is asked for, is settled first, by asking
only if any triangles come within that limit. Such a pair is counted and not listed, so how
far apart it is goes unmeasured; every pair a report lists is measured in full. Pairs do not
bear on each other, so the desktop settles them on every core.

The meshes' distance is kept as two numbers, a proven lower bound and a proven upper bound.
The search reaches every triangle pair that could be nearest, and each pair's distance is
itself an enclosure: two triangles are nearest at a corner of one over the other's face, at
a corner against an edge, between two edges' inner points, or zero apart where an edge
passes through the other. Which of these holds is a sign, never a rounded guess, and each
candidate is a square of a signed quantity over a positive one, so it stays accurate near
zero. A clearance is met only when the lower bound less the margin is more than the
clearance.

No distance or containment test trusts a rounded number. Each is computed first in binary64
with a running bound on the error of every operation. That decides nearly every sign and
bounds nearly every distance to a few units in the last place. A sign the bound leaves open,
or a distance enclosure wider than a thousandth of the rounding allowance, is computed again
in exact arithmetic: mesh coordinates are binary floats, so they are exact rationals, and
every quantity the tests form from them is a polynomial or a ratio of two. Two cases need
care in binary64 and are handled without that fallback where possible. A long thin
triangle's corners are far apart, so where a point projects onto it is decided by signs, not
by solving for barycentric weights. Two edges a hair off parallel have no well-conditioned
nearest points on their lines, so their lower bound is the distance from the part of one
alongside the other to the other's line. A containment ray's crossings are exact orientation
signs: a ray through an edge, a corner or a triangle's plane is a graze, and the next
direction is tried.

Every margin also carries an allowance of 1e-9 of the largest coordinate placed, reported as
`rounding_mm`, for placing each mesh in the root's frame in binary64. Turning and moving a
point loses a few units in the last place, about 1e-16 of the coordinate, so the allowance
has seven orders of magnitude in hand.

A pair whose meshes' boxes are farther apart than the margin is clear from the boxes alone
and is not measured further; its distance has a lower bound only. The witness search tries
up to 20,000 points per pair, walking in from where the two meshes meet, from a triangle of
every piece of each, and from spread-out triangles. Not finding one proves nothing, so the
pair stays undecided rather than clear.

## Parts that move

Guarded drags and the clashes of a motion are one search
(`crates/soliddraft-assembly/src/interference/sweep.rs`). A drag stops at the first contact. A
motion plays on and is asked where the parts part again.

The mates say where every part is at any time. Between two such places one part is looked at
from the other, so parts that move together do not move. The places at the start, middle and
end of the stretch give each corner a parabola, and the corner stays in the hull of its three
control points, with an allowance for what a parabola leaves out. Two triangles stay apart over the whole stretch
when one direction keeps their hulls apart. A stretch without such a direction is halved,
until the parts move less than 0.000002 mm in it: there they meet. Nothing turns more than 15
degrees in a stretch, counted turns included, so a part that turns several times from one
frame to the next is followed all the way. This is conservative advancement (Mirtich 1996)
with a bound along a direction for each pair of triangles, as in C2A (Tang, Kim and Manocha
2009). Between the places solved, the mates are taken to move the parts smoothly.

What counts as meeting depends on how the pair begins:

- **Apart.** The parts meet when their meshes no longer show them apart, or no longer more
  than a drag's clearance apart. This holds for drags.
- **Touching**, or nearer than the clearance, as mated parts are. They may slide and turn on
  each other. They meet when one is in the other by more than the meshes leave open: 0.01 mm
  for each face that is curved or has a curved edge, and 0.0005 mm for one that is flat with
  straight edges, plus a millionth of the part's size for coordinates kept in binary32. A motion's clashes are all of this kind.
- **Into each other.** A drag may take them out of each other.

Two parts of one section that meet end to end go through each other face by face, and their
surfaces cross nowhere; and where a round part goes into another, the strip of its mesh that goes
first lies nearly along the surface it goes through. So there are also points just behind the
faces that are proven to be in the part, up to four for a flat face and one for every triangle of
a curved one, and one of them in the other part is a meeting too.

A clash is seen a little after the parts touch. Its time is taken halfway between that and the
last time the two faces were still as far apart, or for such a point where its triangle goes
through the surface, and `within` covers what the meshes leave open.

## Exact touching from mates

SolidWorks reports coincident faces as a sliver of interference. Here an exact mate settles
them. When a root Coincident mate, or a Distance mate that measures zero, holds two opposed
faces on one plane, and the mate's proof on the accepted placements reads exactly `0`, those
faces lie on one plane. The proof holds only when each placement takes its face's normal
exactly onto the same world axis (see [mates.md](mates.md)), and both placed meshes must lie
across that axis. If the two faces' meshes overlap in that plane by more than their
bounds, the faces share a point, and the pair's result lists the contact with the mate, both
faces and the shared point. Its distance is then exactly zero, so a clearance check reports
it `below` any clearance.

The mate alone does not prove the parts overlap nowhere else. An exact zero overlap volume
and a proved shared boundary settle the pair as `touching`. If an exact query refuses, the
mesh and mate proofs remain available, with the refused quantity and reason listed.

## What it refuses

A whole check is refused, and nothing compared, for:

| Code | Why |
|---|---|
| `invalid` | A negative clearance, a chord bound out of range, or an occurrence the assembly does not have |
| `too_few_parts` | Fewer than two parts in scope |

A part that cannot be proven is left out by name in `skipped`, the rest are compared, and
`complete` is false:

| Code | Why |
|---|---|
| `mesh_reference` | A mesh reference body has no exact solid |
| `unsupported_body` | The kernel will not give the body a certified mesh, such as a lattice |
| `unsupported_configuration` | The part is in a configuration other than the default |
| `proof_unavailable` | The pinned revision's bytes, a kernel or a body are not available, or a sub-assembly's structure cannot be read |

A sub-assembly whose structure cannot be read at its pinned revision is listed in `skipped`
too, by its path and the reason, and its parts are left out. That covers one with no copy at
all, since nobody knows which parts it holds, and one shown from another revision of its
file, since that revision may place its parts elsewhere than the pin does. It is listed
whether it is in the scope or above an occurrence the request names. Update repins it. A check is `complete` only when
every part in scope is known and compared. A suppressed sub-assembly is out of scope, and so
is a hidden one unless `include_hidden` asks for hidden parts. When a check is not complete,
the Interference panel says only that the pairs of the checked parts are clear.

Each result lists its exact-query refusals in `exact_refused`, with the query, stable code
and a plain explanation. A refused exact query does not discard a successful mesh proof or
an independent exact answer. The legacy report-wide `refused` array is empty.

## Commands

| Command | What it does |
|---|---|
| `assembly_check_interference` | Checks each pair for separation, overlap or exact touching |
| `assembly_check_clearance` | Proves each pair to meet `clearance`, such as `0.5 mm`, to be at or under it, or undecided |

Both take `paths` (occurrence paths such as `"4"` or `"6/2"`; every part when left out),
`include_hidden` and `chord_mm`. The report lists the parts with the revisions they were
proven on, the pair counts, and every pair not proven clear (for a clearance check, every
pair not proven to meet it), interfering pairs first. Each result names its parts, its
outcome, the proven distance bounds, the faces whose meshes come nearest, any exact contact
and a sentence saying what was proven.

## In the app

**Interference** on the Assembly tab's Component group opens the Interference panel in the
property panel's place. It checks interference or a clearance, over the whole assembly or the
parts chosen in the tree, and lists the results. Clicking a result chooses its two parts. A
check made before the assembly changed is marked out of date.

## Hole alignment

The same panel also offers Hole alignment. This check reads internal cylindrical axes at
pinned revisions and uses exact rational comparisons, independently of the mesh tier.
See [mates.md](mates.md#static-assembly-checks) for its scope, command and limits.

## Exact body queries

The adapter combines the two retained construction chains in a private model, preserving
import sources and reusing a matching checkpoint. Each solid is copied through an exact
isometry. The accepted binary64 quaternion components become exact rationals and are
normalised by Catallax's quaternion constructor. Translation components become exact
binary64 rationals. Quarter turns stay exact; the query does not fit a rotation matrix.
These are proofs of the accepted placements, not of a user's ideal angle before storage.

Catallax's `queries::body_relation` answers the pair. A clash has a proved positive overlap
volume. If the overlap Boolean refuses, Catallax can still prove a clash by finding a
point inside both solids. The volume of a ball inside both gives the lower bound, and
the overlap of their boxes gives the upper bound. The pair shows as interfering even
if the interval misses the requested accuracy. For separation, Catallax proves a positive
gap with a pruned minimum-distance search. It searches only after proving empty overlap,
so containment is never mistaken for a gap. A proved zero gap after an empty overlap is
touching. A refusal leaves the pair unresolved when no proof settles whether the bodies
are separate. When separation is already proved, the pair stays clear and a refused
clearance comparison is reported as undecided. Contact faces retain their source names
in two lists because clipped patches do not necessarily pair one to one. Edge and point
contacts have no area patches and need a distance proof to settle touching.

Clearance decisions compare the rational gap with the requested length's shortest
round-trip decimal, matching authored dimensions: a gap equal to the clearance does not
exceed it. When the interval crosses the clearance, an exact squared-distance check
can settle the comparison with a witness at or within the threshold. The adapter uses
face bounding boxes to skip pairs before preparing their geometry. Without that proof,
clearance stays undecided. A calculation limit during the check is reported alongside
the proved gap.
Display bounds round outward, including zero-width rational intervals between two doubles.
A marked enclosure is shown as bounded, never as exact.

A lattice or gyroid part is never related through its solid, which is only the envelope of
the region its beams or sheet fill: every quantity refuses with `app.relation-envelope`.

`overlap_mm3` records the volume enclosure and `contact_faces` records the two lists of
source face labels. The report omits closest-point witnesses and clipped-patch geometry.
Calculation limits and unsupported face combinations retain typed refusals. A refused
quantity stays unavailable. Bodies with bounded numerical geometry are ineligible for
the exact query. The existing certified-mesh eligibility and scope limits still apply.

`exact-body-relations.json` exercises touching without mates, named contact faces, a zero
clearance and an invalid-clearance refusal through the real application commands. The
application-loop and rendered-panel tests also exhaust an exact query's work allowance,
check its plain refusal, and verify that the accepted assembly remains unchanged. The loop
checks a 0.0001 mm gap against clearances above and below it.
