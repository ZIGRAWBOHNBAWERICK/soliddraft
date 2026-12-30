# Interference and clearance

Interference Detection asks whether two placed parts overlap. Clearance Verification asks
whether they stay a given distance apart. Both compare every pair of parts in scope and
change nothing in the assembly. The code is `crates/soliddraft-assembly/src/interference/`;
the commands and the Interference panel are in `crates/soliddraft-app/src/interference/`. The
checks run on a copy of the assembly beside the window, on a thread of their own or the browser's
kernel worker, with progress and Cancel ([below](#beside-the-window)).

## What this version supports

The check combines certified meshes with exact body queries on the pinned part revisions.
The report tier is `exact_and_certified_mesh`. Mesh bounds settle pairs already proved
apart. Exact queries refine the remaining pairs and undecided clearances. The meshes are
searched for a shared point only where the exact solids leave the overlap open, or to show
where and how deep an overlap they found is.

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
part. A mesh whose chord bound the kernel could not certify is refused. A part that is not
exact is compared [as it is](#parts-that-are-not-exact).

A part of several bodies, such as a ball bearing with its rings and balls, is one part here: its
mesh is all its bodies' meshes together and its material is what any of them holds. Its bodies
are never compared with each other, whether they touch, stand apart or share space. A surface
beside a part's solids holds no material and is left out.

Whether two parts are into each other, and how deep, is searched for each pair of their bodies,
because the search holds for closed solids: a face of one body that lies inside another, or
against it, bounds nothing of the part. A drag stops when any two bodies meet, and a motion tells
one clash for as long as any two are into each other. A ball that lies across bodies that touch
or share space can be wider than in either. The depth is then a range: at least what one
pair of bodies holds, at most what the shared volume, or the one body all the pairs have in common,
has room for. A part that starts a drag inside one body of another part stops at the next body.

Each body keeps its own bound and its own inside. One that is [not exact](#parts-that-are-not-exact)
makes the pair "about", and one that does not close leaves the pair undecided only where the
other part is near it: the part's other bodies are settled as they are.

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
- **Interferes.** The parts are [into each other](#into-each-other): a point is inside both
  meshes, and farther from each triangle than that one may be from its face. It is inside both
  parts, and the result carries it as `witness`. This is asked of the usual 0.01 mm meshes
  whatever `chord_mm` says, as a drag and a motion do. An exact overlap volume more than nothing
  says the same of a thinner overlap.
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

Two flush faces have as many triangles near each other as the product of theirs, and one pair of
them says it all. So once two faces are known to be as near as the boxes of their other triangles
allow, those triangles are not measured. A result names the pairs of faces that come within the
margin, the nearest first and those that touch by their order.

A part's faces lie along its own axes, so a pair is compared along those of its first part, and
searched for shared material there too. How long a check takes, and what it can settle, does not
depend on how the assembly is turned.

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
and is not measured further; its distance has a lower bound only.

## Parts that are not exact

An imported part may have faces that meet only to within a tolerance, and a feature may build
one within a stated tolerance. Such a part has no certified mesh. The kernel gives it a mesh
and the greatest distance it was found to stray from the part's faces and edges
(`Kernel::measured_mesh`), and that distance stands where the chord bound does. The
comparison is the same one.

The distance is measured at points, not proven, so every result with such a part in it
carries `about`, the panel says "about", and the exact queries are not asked: they could add
nothing. A clearance is met or not by the meshes' own distance. A part whose mesh could not be
measured is left out by name, since nothing can be said of how near another part comes to it.

A pair whose meshes come within what they may stray, the margin, is `touching` only when a
search shows that neither goes farther into the other than that
(`crates/soliddraft-assembly/src/interference/about.rs`). What the search does not settle stays
`touching_or_undecided`; nothing is said to touch by default. It depends on what is known of the
two insides:

| Parts | What is searched for |
|---|---|
| Two solids | A point of either that is deeper in the other than the margin, however thin its own solid is there (`depth::sunk`). |
| Surfaces and a solid | A point of the surfaces that is deeper in the solid than the margin (`depth::pierced`), by the same search. |
| Surfaces and surfaces | An edge of one that goes through the other from farther than the margin on one side to farther than that on the other, away from its rim. One that goes less far leaves the pair undecided. |

A part that is surfaces encloses nothing, so no point is inside it. The exact queries are about
solids, so a pair with exact surfaces in it that they leave open is settled this way too. A part that should be a solid
and whose mesh does not close has an unknown inside: it interferes where something goes through its
faces, it is clear where nothing comes into its box, and else it is undecided. Drags and motions
take parts that are not exact with the same meshes, and leave both kinds out. A mesh closes when every side
of its triangles is walked both ways. A triangle that shrank to a line has no sides to walk.

The search is made from one part's frame, and from the other's when that leaves it open: a hole
bored askew lies along no axis of its own part, but along one of its pin's.

## Parts that move

Guarded drags and the clashes of a motion are one search
(`crates/soliddraft-assembly/src/interference/sweep.rs`). A drag stops at the first contact. A
motion plays on and is asked when the parts part again.

The mates say where every part is at any time. Between two such places one part is looked at
from the other, so parts that move together do not move. The places at the start, middle and
end of a stretch give each point a parabola, and the point stays in the hull of its control
points, with an allowance for what a parabola leaves out. A stretch that is not shown to be clear
is halved, until the parts move less than 0.0001 mm in it: there they are looked at where they
stand. This is conservative advancement (Mirtich 1996) with a bound along a direction, as in C2A
(Tang, Kim and Manocha 2009).

Nothing bounds how the mates take a part from one place to the next: a drag comes to a limit, a
path turns a corner. So more places are solved instead. Two more in each stretch have to lie on
the parabola, a point on a path or a cam may not pass a piece of the outline without a place on
it, and nothing turns more than 15 degrees in a stretch, counted turns included. A stretch that
fails any of these is halved.

What counts as meeting depends on how the pair begins:

- **Apart.** The parts meet when their meshes no longer show them apart, or no longer more
  than a drag's clearance apart. This holds for drags.
- **Touching**, or nearer than the clearance, as mated parts are. They may slide and turn on
  each other, and meet when they are [into each other](#into-each-other). A motion's clashes are
  all of this kind.
- **Into each other.** A drag may only take them out of each other: neither may come to share
  material with the other that, as one of them sees it, it did not share when the drag began. A block
  sunk into its bed slides along it, and stops at an end stop.

A clash lasts from touch to touch. Each of its times is where the two meshes begin to meet, and
`within` covers the way from there to where the parts are surely into each other, and to where
the two faces were surely apart. Faces that touched all along were never surely apart. Then
`within` is how long it took them to get so deep, which for a slow press is long.

## Into each other

How deep two parts are into each other is one measure, and the interference check, a guarded drag
and a motion use the same one
(`crates/soliddraft-assembly/src/interference/depth.rs`). They ask: is there a point inside both parts that
is farther from every triangle of their meshes than that triangle may be from its face? That is
0.01 mm for a face that is curved or has a curved edge, and 0.0005 mm for one that is flat with
straight edges, plus a millionth of the part's size for coordinates kept in binary32.

- Such a point is inside both parts, so parts that only touch are never into each other.
- The depth meant is the radius of the largest ball that fits in what the parts share. A mesh
  within h of its part changes it by h at most, for any shape and however fine the mesh is. So an
  overlap in which a ball 0.05 mm wide fits is always found (`CLASH_MM`), for parts up to a metre. From
  there on a drag stops and a motion lists a clash. A thinner overlap may pass both.
- Penetration depth, the shortest way out (Cameron 1997; Zhang, Kim, Varadhan and Manocha 2007), was
  weighed against it. For parts that are not convex it takes a Minkowski sum, and it has no
  bound over a motion. Inner spheres (Hubbard 1996; Weller and Zachmann 2009) approximate the same
  ball, but not near a surface, where a shallow overlap is.

The search divides the space the parts could share. A box is done with when it is outside a part or
within reach of one triangle, when along some direction the parts' material in it overlaps by no
more than is left open, when neither reaches farther behind any face of the other than that, or
when the half-spaces these give have nothing in common. A flush face or a shaft in its hole takes
few boxes, since none of these asks how fine the mesh is. What is left open over a stretch of motion
goes on to its halves.

The interference check tells thinner ones too. Where the exact solids' overlap is known and more than
nothing, the pair interferes, however thin that is: a press fit of 0.02 mm, or a shim inside a block.
Every pair that interferes has its `depth_mm`, the width of the largest ball that fits in what
the parts share, at least and at most. It is the same measure, taken on 0.001 mm meshes for a thin
overlap where the parts have few enough triangles. A ball is no wider than the exact overlap's volume
allows, and none narrower than the meshes leave open is looked for, as it would say nothing of the
parts. So a turned shaft in its hole, whose exact overlap is only what rounding the turn leaves, has its
depth from the volume at once. All the looks for one depth take no more boxes than one search. Where the
exact overlap is not known either, a thin one stays undecided. A caller that shows only whether parts
overlap, as a robot export does, asks for the outcome alone (`outcome_only`), and no depth is measured.

## Where two parts touch

Parts that are mated or drawn to touch share a plane, or a cylinder, and no material. SolidWorks
reports coincident faces as a sliver of interference; here they touch.

A placement is kept in binary64 and the mates are solved to 1e-9 mm and 1e-9 radians. So a lid 12.3 mm
up on its box, or a shaft that leans in its hole, is off its seat by the last digits of those numbers.
Neither the sliver nor the gap that leaves is meant. One rule decides for every pair: two solids touch
when whatever they share, or whatever separates them where they meet, is nowhere thicker than the contact
tolerance, 0.000001 mm (`CONTACT_MM` in `crates/soliddraft-kernel-api/src/body_relation.rs`). To it comes
what binary64 rounds of the coordinates at that place, a few units in the last place: 0.00000002 mm ten
kilometres out. It does not grow with how far out a part is drawn otherwise. Parasolid takes 1e-5 mm for
the same purpose, OpenCASCADE 1e-7. The placements go to the exact query as they are: no part is moved,
turned or rounded to be on its seat, since one motion can put only some of its faces there.

The exact query answers `touching`, or `interferes` for material thicker than that anywhere. When it
cannot tell, the pair stays `touching_or_undecided`. That a mate holds two faces together never settles a
pair, since the parts may overlap elsewhere. A pair that touches only by the tolerance has
`by_tolerance` in its result, and the panel says so under it.

The mates name the faces. When a root Coincident mate, or a Distance mate that measures zero, holds two
opposed faces on one plane, and the mate's proof on the accepted placements reads exactly `0`, the
pair's result lists the contact with the mate, both faces and a point they share. The proof holds only
when each placement takes its face's normal exactly onto the same world axis (see [mates.md](mates.md)),
and both placed meshes must lie across that axis. The pair's distance is then exactly zero, so a
clearance check reports it `below` any clearance.

## What it refuses

A whole check is refused, and nothing compared, for:

| Code | Why |
|---|---|
| `invalid` | A negative clearance, a chord bound out of range, or an occurrence the assembly does not have |
| `too_few_parts` | Fewer than two parts in scope |

A part that cannot be proven is left out by name in `skipped`, the rest are compared, and
`complete` is false. A sub-assembly that could not be read is left out the same way, with
`assembly` true: how many parts it holds is not known. The window's one line for a result counts
what was left out, and is green only when every part was compared and nothing was found; the
Motion panel's clashes and Hole alignment follow the same rule
(`crates/soliddraft-app/src/interference/verdict.rs`):

| Code | Why |
|---|---|
| `mesh_reference` | A mesh reference body has no exact solid |
| `unsupported_body` | The kernel will not give the body a mesh, such as a lattice |
| `unsupported_configuration` | The part is in a configuration it lacks or cannot be built in |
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

## Beside the window

`AssemblyDocument::begin_check` takes an `AssemblyCheck` (interference, a clearance or hole alignment) and
runs it on a copy of the assembly where the motion checks run. `check_progress` says which part is read or
which pair is compared, of those whose meshes do not show them apart, and how much of all the work is done, `poll_check` has the answer with the revision it is of, and `cancel_check` stops it,
inside one pair too. The panel, the assistant and MCP clients ask at once: one check runs at a time and
answers all who asked the same of the same revision. An edit ends a check of the assembly before it, and
those who waited are told to ask again. The panel shows whichever check runs, and its Cancel stops it
whoever asked. The parts are shared with the window, so none is held while it is meshed (`crates/soliddraft-app/src/interference/beside.rs`). A script, and a client
without a window, wait for the check where they are.

Every pair has one sentence, `why` (`crates/soliddraft-assembly/src/interference/said.rs`), and the panel
shows that. A size stands in it only where its range leaves no more open than it tells: an overlap known to
be from 0.001 to 4,000 mm³ is an overlap of unknown size. One under 0.000001 is said to be less than that,
never to be nothing. The bounds stay in the report.

## In the app

**Interference** on the Assembly tab's Component group opens the Interference panel in the
property panel's place. It checks interference or a clearance, over the whole assembly or the
parts chosen in the tree, and lists the results. Clicking a result chooses its two parts. A
check made before the assembly changed, or while its parts were behind their files, has the
[banner](assemblies.md#views-that-are-behind) above its results, whose Update checks again.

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

Where a part has several bodies the pairs of bodies are asked, nearest boxes first, and joined
(`interference/material.rs`): the parts share material when any two bodies do, touch when any two
touch, and are as far apart as the nearest two. A pair whose boxes stand farther apart than a
distance already found is not asked. The shared volume is known when one pair makes it up; when
several do it is given as a range, since a part's own bodies may share space. When the shared faces
of some bodies are found and those of others refused, the result has both the faces and the refusal.

Catallax's `queries::body_relation_within` answers the pair, with the contact tolerance. A clash has a proved positive overlap
volume. If the overlap Boolean refuses, Catallax can still prove a clash by finding a
point inside both solids. The volume of a ball inside both gives the lower bound, and
the overlap of their boxes gives the upper bound. The pair shows as interfering even
if the interval misses the requested accuracy. For separation, Catallax proves a positive
gap with a pruned minimum-distance search. It searches only after proving empty overlap,
so containment is never mistaken for a gap. A proved zero gap after an empty overlap is
touching. Before any Boolean, Catallax measures how deep either boundary lies in the other solid at
most and how far apart the two are at least, for any faces in any position. The pair is `touching`
where neither is more than the tolerance, so parts whose rounds no Boolean cuts are settled too. It
has `by_tolerance` when it took the tolerance. The tolerance grows by what rounding leaves of the
coordinates there, and where a fitted or imported face is among those that meet by that face's own
bound, since the part is known no closer than that. A refusal leaves the pair unresolved when no proof settles whether the bodies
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
