#!/usr/bin/env python3
"""Scores how well SolidDraft takes the STEP files of the three public sets.

usage: step_score.py fetch SET FOLDER [--shard I/N] [--sample COUNT]
       step_score.py run SET FOLDER RESULTS --soliddraft BINARY --python OCP_PYTHON
                     [--shard I/N] [--sample COUNT] [--only ID,ID...] [--jobs J] [--seconds S] [--memory MB]
       step_score.py report DOCUMENT RESULTS... [--engine TEXT]
       step_score.py planted --soliddraft BINARY --python OCP_PYTHON

SET is a list in ci/step-sets, several with commas between them, or "all". A list names each file's address and SHA-256; the
files are other people's work, so they are fetched when asked for and never kept here.

A file gets one point for each item of roadmap step 7.20:

  opens      every body the file declares opens, solids as solids and loose surfaces too
  shape      OpenCASCADE finds the same solids in the file and in what SolidDraft writes back:
             as many, all valid, of the same volume and area, in the same place, and the numbers
             SolidDraft shows agree with them. An assembly's must agree as a whole too
  draws      every body draws as a closed mesh, with no face missing or folded
  tolerance  every body is exact or says how far its faces are apart, at every edge
  reopens    saved and opened again by a fresh session, it is the same part
  hole       every part with a flat face takes a hole that OpenCASCADE finds valid and of the
             right size, and that draws and reopens

"soliddraft step-check" opens, draws, saves and drills. OpenCASCADE (OCP_PYTHON is a Python
with the ocp-8.0 set of ci/downloads.json) reads the same files. This script only compares.
An item that does not apply has no point to lose: a hole where no face is flat. What only
OpenCASCADE can tell and did not, or could not, is no point lost either, but such a file is not
judged and never has full marks. "planted" breaks good files on purpose and fails unless the
score sees each fault.
"""
import argparse
import atexit
import collections
import concurrent.futures
import ctypes
import gzip
import hashlib
import json
import math
import os
import pathlib
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
SETS = ('3d-builds', 'census', 'assemblies')
ITEMS = ('opens', 'shape', 'draws', 'tolerance', 'reopens', 'hole')
CLOSE = 1e-3
# How far off either reader's volume of a curved part can be, as a share of it.
NOISE = 2e-4
# How far a body's box may differ, as a share of its size, and beside that in mm: each reader takes
# it from triangles, and SolidDraft adds how far those may be off.
BOX, MARGIN = 5e-3, 0.02
# How far its inertia may, as a share of the whole of it. It grows with the fifth power of a length.
SPREAD = 5e-3
# The share of points round a hole that may be wrong in the written file. Some fall on a face.
STRAY = 0.02
# Some programs state an uncertainty of 1e-14 mm, which no system's numbers can hold.
LEAST = 1e-7
# What the coarse drawn mesh may lose of a curved body. A face drawn as the wrong part of its
# surface is off by more.
DRAWN = 0.05
# The window's finest chord, as a share of a body's diagonal (soliddraft-tessellation, policy.rs),
# and the most that is granted to a thin part for it.
CHORD, THIN = 0.0005, 0.15
# A share of a body's area, turned against its own surface.
FOLD = 1e-5
# What OpenCASCADE's adaptive integrals are asked to reach, relative to their value. A ten-thousandth
# is fast on spline faces, and its own returned error says when it could not reach the score's limit.
VOLUME_EPS, AREA_EPS = 1e-4, 1e-4
# OpenCASCADE reads half of this file's inner dome as the rest of the ball; its source volume and
# area are no witness. The file written back from SolidDraft reads correctly by the same adaptive method.
KNOWN_MISREAD = {
    ('assemblies', 'HEAD_BACK'): 'OpenCASCADE reads half of the inner dome as the rest of the ball',
}
# Step 7.17: the time and memory to open and draw.
SECONDS, MEGABYTES = 10, 2048


# --- the lists and their files -------------------------------------------------------------

def rows(name):
    lines = [line for line in (ROOT / 'step-sets' / f'{name}.tsv').read_text().splitlines()
             if line and not line.startswith('#')]
    head = lines[0].split('\t')
    return [dict(zip(head, line.split('\t'))) | {'set': name} for line in lines[1:]]


def chosen(name, shard, sample, only=()):
    """The files of a set, or of all; those with an id in `only`; an even spread of `sample` of
    them; one shard of those."""
    found = []
    several = SETS if name == 'all' else name.split(',')
    for each in several:
        files = [row for row in rows(each) if not only or row['id'] in only]
        if sample:
            # Of all, a tenth is assemblies and the rest is half and half. Files with an address of
            # their own, so that a sample never needs the whole census archive.
            share = sample if len(several) == 1 else sample * {'assemblies': 2}.get(each, 9) // 20
            files = [row for row in files if row['mirror'] or row['address'] != 'archive']
            files = [files[i * len(files) // share] for i in range(share)] if share < len(files) else files
        found += files
    index, count = (int(part) for part in shard.split('/'))
    return found[index::count]


def place(folder, row):
    return pathlib.Path(folder) / row['set'] / f"{row['id']}.step"


def right(path, row):
    return path.exists() and hashlib.sha256(path.read_bytes()).hexdigest() == row['sha256']


def fetch(files, folder):
    """Fetches what is missing. Returns the files no source gave, with why."""
    import fetch as sources
    absent, archived = {}, []
    for row in files:
        path = place(folder, row)
        path.parent.mkdir(parents=True, exist_ok=True)
        if right(path, row):
            continue
        for address in filter(None, (row['mirror'], row['address'])):
            if address == 'archive':
                absent.pop(row['id'], None)
                archived.append(row)
                break
            data = None
            # A busy host answers a moment later.
            for pause in (0, 5, 30):
                time.sleep(pause)
                try:
                    data = sources.ask(address, None)
                    data = gzip.decompress(data) if address.endswith('.gz') else data
                    break
                except (sources.Failed, OSError) as error:
                    absent[row['id']] = str(error)
            if data is None:
                continue
            if hashlib.sha256(data).hexdigest() == row['sha256']:
                path.write_bytes(data)
                absent.pop(row['id'], None)
                break
            absent[row['id']] = 'the file at its address has changed'
    if archived:
        absent |= unpack(archived, folder)
    return absent


def unpack(files, folder):
    """The members of the census archive: a copy already in the folder, or one fetched and removed."""
    text = (ROOT / 'step-sets' / 'census.tsv').read_text()
    address, digest = re.search(r'^# archive (\S+) sha256 (\w+)', text, re.M).groups()
    archive = pathlib.Path(folder) / 'census.7z'
    ours = archive.exists()
    got = None if ours else subprocess.run(['curl', '--fail', '--silent', '--show-error', '--location', '--retry', '3',
                          # A server that is down can ask to come back in a day.
                          '--retry-max-time', '300', '--max-time', '3000', '-o', archive, address], capture_output=True, text=True)
    # A server that asks to come back later than that can leave curl with no file and no error.
    if got and (got.returncode or not archive.exists()):
        said = got.stderr.strip().splitlines() or ['its server gave no file']
        return {row['id']: 'its archive: ' + said[-1] for row in files}
    with archive.open('rb') as data:
        if hashlib.file_digest(data, 'sha256').hexdigest() != digest:
            return {row['id']: 'its archive has changed' for row in files}
    names = subprocess.run(['bsdtar', '-tf', archive], capture_output=True, text=True, check=True).stdout.splitlines()
    member = {pathlib.PurePath(name).name[:8]: name for name in names if name.endswith('.step')}
    with tempfile.TemporaryDirectory(dir=folder) as scratch:
        wanted = pathlib.Path(scratch) / 'wanted'
        wanted.write_text(''.join(member[row['id']] + '\n' for row in files))
        subprocess.run(['bsdtar', '-xf', archive, '-C', scratch, '-T', wanted], check=True)
        for row in files:
            shutil.move(pathlib.Path(scratch) / member[row['id']], place(folder, row))
    if not ours:
        archive.unlink()
    return {row['id']: 'not the listed bytes' for row in files if not right(place(folder, row), row)}


# --- the second reader ---------------------------------------------------------------------

def led(measures):
    """Where the measures of finer and finer meshes lead. Each mesh is four times as fine as the one
    before and so four times as near, which tells it, one answer for each mesh after the first. It
    ends once three answers agree: two from coarse meshes can agree short of where the next goes."""
    last = told = None
    agreed = 0
    for now in measures:
        if now is None:
            return
        if last is not None:
            volume, area, x, y, z, *turn = (new + (new - old) / 3 for new, old in zip(now, last))
            inertia = [turn[0:3], turn[3:6], turn[6:9]]
            before, told = told, {'volume': volume, 'area': area, 'centre': [x, y, z], 'inertia': inertia}
            yield told
            same = before and near(before['volume'], volume, CLOSE / 4) and near(before['area'], area, CLOSE)
            agreed = agreed + 1 if same else 0
            if agreed == 2:
                return
        last = now


def occ(request, say):
    """What OpenCASCADE reads. `request` names the source and the folder step-check wrote. Each
    answer is said at once, so one that takes too long costs only itself."""
    import numpy
    from OCP.Bnd import Bnd_Box
    from OCP.BRep import BRep_Tool
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
    from OCP.BRepBndLib import BRepBndLib
    from OCP.BRepBuilderAPI import BRepBuilderAPI_Sewing
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.BRepGProp import BRepGProp, BRepGProp_Domain, BRepGProp_Face, BRepGProp_Vinert
    from OCP.BRepMesh import BRepMesh_IncrementalMesh
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeCylinder
    from OCP.GeomAbs import GeomAbs_Plane
    from OCP.GeomLib import GeomLib_IsPlanarSurface
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
    from OCP.GProp import GProp_GProps
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.ShapeFix import ShapeFix_Shape
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_FACE, TopAbs_IN, TopAbs_REVERSED, TopAbs_SHELL, TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopLoc import TopLoc_Location
    from OCP.TopoDS import TopoDS

    def shape(path):
        reader = STEPControl_Reader()
        if reader.ReadFile(str(path)) != IFSelect_RetDone:
            raise ValueError('cannot read the file')
        reader.TransferRoots()
        return reader.OneShape()

    def each(shape, kind, outside=None):
        explorer = TopExp_Explorer(shape, kind, outside) if outside is not None else TopExp_Explorer(shape, kind)
        while explorer.More():
            yield explorer.Current()
            explorer.Next()

    def closed(shape):
        """The closed shells that are in no solid. A reader can hand one over face by face, so the
        faces of those that are open are sewn first."""
        sewing, loose = BRepBuilderAPI_Sewing(), False
        for one in each(shape, TopAbs_SHELL, TopAbs_SOLID):
            if BRep_Tool.IsClosed_s(one):
                yield one
                continue
            for face in each(one, TopAbs_FACE):
                sewing.Add(face)
                loose = True
        if loose:
            sewing.Perform()
            yield from (one for one in each(sewing.SewedShape(), TopAbs_SHELL) if BRep_Tool.IsClosed_s(one))

    def bodies(shape, shells):
        """The solids, and with `shells` then the closed shells that are in none: a file can write
        one as a surface, and it bounds a volume all the same. Each with how it is marked."""
        for one in each(shape, TopAbs_SOLID):
            yield one, {}
        for one in closed(shape) if shells else ():
            yield one, {'shell': True}

    def plain_volume(shape):
        """Its material properties by the ordinary integral, for places and meshes."""
        found = GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, found)
        return found

    def weighed(shape):
        """Its volume by OpenCASCADE's adaptive Gauss-Kronrod method, and that method's own absolute error.
        The adaptive integral is the witness where the plain integral of a spline face drifts."""
        found = GProp_GProps()
        error = BRepGProp.VolumePropertiesGK_s(shape, found, VOLUME_EPS, True, True, False, False, False)
        if error < 0 or not math.isfinite(error) or not math.isfinite(found.Mass()):
            return plain_volume(shape), None
        return found, abs(error * found.Mass())

    def volume(shape):
        return weighed(shape)[0]

    def surfaced(shape):
        """Its area by adaptive integration, and that method's own absolute error."""
        skin = GProp_GProps()
        error = BRepGProp.SurfaceProperties_s(shape, skin, AREA_EPS, False)
        if error < 0 or not math.isfinite(error) or not math.isfinite(skin.Mass()):
            plain = GProp_GProps()
            BRepGProp.SurfaceProperties_s(shape, plain)
            return plain, None
        return skin, abs(error * skin.Mass())

    def meshed(shape):
        """The volume inside finer and finer meshes, its centre and its area, where the integral over
        a face can be off."""
        whole, skin = plain_volume(shape), surfaced(shape)[0]
        # At last fine beside the part's thickness, not only its size.
        size = min(abs(whole.Mass()) ** (1 / 3) * 2e-4, abs(whole.Mass() / (skin.Mass() or 1.0)) * 5e-4) or 1e-3

        def measures():
            for coarse in (256, 64, 16, 4, 1):
                BRepMesh_IncrementalMesh(shape, size * coarse, False, 0.05 * coarse ** 0.5, False)
                yield summed(shape, whole.CentreOfMass())
        yield from led(measures())

    def moved(shape):
        """How far its integral of the volume moves when the point it is summed about moves by the
        shape's own reach. A closed solid has one volume from every point. Where faces do not meet
        it has none that is finer than this."""
        rough = Bnd_Box()
        BRepBndLib.Add_s(shape, rough)
        low, high = rough.CornerMin(), rough.CornerMax()
        reach = low.Distance(high)
        middle = [(low.X() + high.X()) / 2, (low.Y() + high.Y()) / 2, (low.Z() + high.Z()) / 2]

        def about(point):
            total = 0.0
            for face in each(shape, TopAbs_FACE):
                surface, one = BRepGProp_Face(TopoDS.Face(face)), BRepGProp_Vinert()
                one.SetLocation(gp_Pnt(*point))
                if surface.NaturalRestriction():
                    one.Perform(surface)
                else:
                    one.Perform(surface, BRepGProp_Domain(TopoDS.Face(face)))
                total += one.Mass()
            return total
        here = about(middle)
        return max(abs(about([at + reach * (i == axis) for i, at in enumerate(middle)]) - here) for axis in range(3))

    def summed(shape, at):
        total, area, lean, turn = 0.0, 0.0, numpy.zeros(3), numpy.zeros((3, 3))
        middle = numpy.array([at.X(), at.Y(), at.Z()])
        for face in each(shape, TopAbs_FACE):
            place = TopLoc_Location()
            mesh = BRep_Tool.Triangulation_s(TopoDS.Face(face), place)
            if mesh is None:
                return None
            if not mesh.NbTriangles():
                continue
            move = place.Transformation()
            points = numpy.empty((mesh.NbNodes(), 3))
            for i in range(len(points)):
                spot = mesh.Node(i + 1).Transformed(move)
                points[i] = spot.X(), spot.Y(), spot.Z()
            corners = numpy.array([mesh.Triangle(i + 1).Get() for i in range(mesh.NbTriangles())]) - 1
            a, b, c = (points[corners[:, i]] - middle for i in range(3))
            parts = numpy.einsum('ij,ij->i', a, numpy.cross(b, c)) / 6 * (-1 if face.Orientation() == TopAbs_REVERSED else 1)
            area += numpy.linalg.norm(numpy.cross(b - a, c - a), axis=1).sum() / 2
            total += parts.sum()
            lean += (parts[:, None] * (a + b + c)).sum(axis=0) / 4
            for spot in (a, b, c, a + b + c):
                turn += numpy.einsum('i,ij,ik->jk', parts, spot, spot) / 20
        centre = lean / (total or 1.0)
        # About the centre of the mass, as the integral gives it. A shell turned inward counts up.
        about = (turn - total * numpy.outer(centre, centre)) * (-1 if total < 0 else 1)
        inertia = numpy.trace(about) * numpy.eye(3) - about
        return numpy.array([abs(total), area, *(middle + centre), *inertia.ravel()])

    def flat(face):
        # Some programs write a plane as a spline.
        return BRepAdaptor_Surface(face).GetType() == GeomAbs_Plane or GeomLib_IsPlanarSurface(
            BRep_Tool.Surface_s(face), 1e-6).IsPlanar()

    def place(shape):
        """Where a body and its material lie."""
        found = plain_volume(shape)
        at, spread = found.CentreOfMass(), found.MatrixOfInertia()
        sign = -1 if found.Mass() < 0 else 1
        return {'centre': [at.X(), at.Y(), at.Z()],
                'inertia': [[sign * spread.Value(i, j) for j in (1, 2, 3)] for i in (1, 2, 3)], 'box': box(shape)}

    def box(shape):
        # Of triangles: a spline's own box is that of its poles, which can be far off its face.
        rough = Bnd_Box()
        BRepBndLib.Add_s(shape, rough)
        BRepMesh_IncrementalMesh(shape, max(CHORD * rough.CornerMin().Distance(rough.CornerMax()), 1e-6), False, 0.5, False)
        found = Bnd_Box()
        for face in each(shape, TopAbs_FACE):
            at = TopLoc_Location()
            mesh = BRep_Tool.Triangulation_s(TopoDS.Face(face), at)
            if mesh is not None:
                mesh.MinMax(found, at.Transformation(), True)
        if found.IsVoid():
            return None
        return [[p.X(), p.Y(), p.Z()] for p in (found.CornerMin(), found.CornerMax())]

    def solid(shape):
        inside, volume_error = weighed(shape)
        skin, area_error = surfaced(shape)
        valid = BRepCheck_Analyzer(shape).IsValid()
        facts = {'volume': abs(inside.Mass()), 'area': skin.Mass(), 'valid': valid,
                 'faces': sum(1 for _ in each(shape, TopAbs_FACE)),
                 'flat': sum(flat(TopoDS.Face(face)) for face in each(shape, TopAbs_FACE))}
        if volume_error is not None:
            facts['volume_error'] = volume_error
        if area_error is not None:
            facts['area_error'] = area_error
        if not valid:
            fixed = ShapeFix_Shape(shape)
            fixed.Perform()
            facts['mended'] = BRepCheck_Analyzer(fixed.Shape()).IsValid()
        return facts | place(shape)

    def read(path, shells=False):
        if not pathlib.Path(path).exists():
            return None
        try:
            whole = shape(path)
        except ValueError as error:
            return {'refused': str(error)}
        if whole is None or whole.IsNull():
            return {'solids': [], 'loose_faces': 0}
        alike, solids = [], []
        for one, marked in bodies(whole, shells):
            own = one.Located(TopLoc_Location())
            index = next((i for i, other in enumerate(alike) if own.IsPartner(other)), len(alike))
            if index == len(alike):
                alike.append(own)
                # In its part, and where the file puts the first of them.
                facts = solid(own)
                placed = facts if one.Location().IsIdentity() else place(one)
                solids.append(facts | marked | {'centres': [], 'placed': placed})
                say('reading', str(path))
            if one.Location().IsIdentity():
                at = solids[index]['centre']
            else:
                spot = plain_volume(one).CentreOfMass()
                at = [spot.X(), spot.Y(), spot.Z()]
            solids[index]['centres'].append(at)
        loose = sum(1 for _ in each(whole, TopAbs_FACE, TopAbs_SOLID))
        return {'solids': solids, 'loose_faces': loose}

    def points(spot, count, wide, deep):
        """Points spread evenly in a cylinder round the drill, with how far out and down each is
        as a share of the drill's radius and depth."""
        n = spot['into']
        across = [n[1], -n[0], 0.0] if abs(n[2]) < 0.9 else [0.0, n[2], -n[1]]
        across = [x / math.hypot(*across) for x in across]
        other = [n[1] * across[2] - n[2] * across[1], n[2] * across[0] - n[0] * across[2],
                 n[0] * across[1] - n[1] * across[0]]
        rolls = random.Random(1)
        for _ in range(count):
            angle, down = rolls.random() * 2 * math.pi, rolls.random() * deep
            out = wide * math.sqrt(rolls.random())
            aside, along = out * spot['diameter'] / 2, down * spot['depth']
            yield out, down, gp_Pnt(*(p + aside * (math.cos(angle) * a + math.sin(angle) * b) + along * c
                                      for p, a, b, c in zip(spot['points'][0], across, other, n)))

    def material(solids):
        """Asks whether a point is in one of the solids."""
        tests = []
        for one in solids:
            reach = Bnd_Box()
            BRepBndLib.Add_s(one, reach)
            test = BRepClass3d_SolidClassifier()
            test.Load(one)
            tests.append((reach, test))

        def holds(point):
            for reach, test in tests:
                if not reach.IsOut(point):
                    test.Perform(point, 1e-7)
                    if test.State() == TopAbs_IN:
                        return True
            return False
        return holds

    def inside(solid, spot):
        """The share of the drill that is material, by points: the judge where its Boolean and
        ours differ."""
        holds = material([solid])
        return sum(holds(point) for _, _, point in points(spot, 600, 1.0, 1.0)) / 600

    def stray(before, after, spot):
        """The share of points in and round the drill where the written file is not the part less
        the drill, which goes into one body only. It does not depend on the size of the part, as a
        volume does."""
        drilled = spot['solid']
        was, others, now = material([before[drilled]]), material(before[:drilled] + before[drilled + 1:]), material(after)
        wrong, asked = 0, 0
        for out, down, point in points(spot, 400, 1.4, 1.3):
            if abs(out - 1) > 0.03 and abs(down - 1) > 0.03 and down > 0.03:
                asked += 1
                wrong += now(point) != (others(point) or was(point) and not (out < 1 and down < 1))
        return wrong / asked

    def drilled(solids, spot):
        """What OpenCASCADE takes from each solid when it drills the same hole itself, found two
        ways: by what is left, and by what the drill and the solid share."""
        at, into, reach = spot['points'][0], spot['into'], Bnd_Box()
        for one in solids:
            BRepBndLib.Add_s(one, reach)
        far = reach.CornerMin().Distance(reach.CornerMax())

        def drill(back):
            start = gp_Pnt(*(p - back * n for p, n in zip(at, into)))
            return BRepPrimAPI_MakeCylinder(gp_Ax2(start, gp_Dir(*into)), spot['diameter'] / 2, spot['depth'] + back).Shape()
        found = []
        for one in solids:
            size = abs(plain_volume(one).Mass())
            left, shared, front = (BRepAlgoAPI_Cut(one, drill(0)), BRepAlgoAPI_Common(one, drill(0)),
                                   BRepAlgoAPI_Common(one, drill(far)))
            if not all(made.IsDone() for made in (left, shared, front)):
                return None
            found.append({'volume': size, 'cut': size - abs(plain_volume(left.Shape()).Mass()),
                          'shared': abs(plain_volume(shared.Shape()).Mass()),
                          # With all that stands in front of the face, in the way of the drill.
                          'front': abs(plain_volume(front.Shape()).Mass())})
        return found

    out, spots = pathlib.Path(request['out']), {index: spot for index, spot in request['parts'].items() if spot}
    solids = lambda path: list(each(shape(path), TopAbs_SOLID))
    if request['fine']:
        alike = []
        for one, _ in bodies(shape(request['source']), True):
            own = one.Located(TopLoc_Location())
            if not any(own.IsPartner(other) for other in alike):
                alike.append(own)
                say('spread', len(alike) - 1, moved(own))
                answered = False
                for mesh in meshed(own):
                    answered = True
                    say('meshed', len(alike) - 1, mesh)
                if answered:
                    say('settled', len(alike) - 1, True)
        for index, spot in spots.items():
            path = out / f'part-{index}' / 'part.step'
            if path.exists():
                say('inside', index, [inside(one, spot) for one in solids(path)])
        return

    def tell(name, *index, ask):
        """Only a file it refuses is the file's fault. Where it fails itself, it said nothing."""
        try:
            say(name, *index, ask())
        except Exception as error:
            say(name + '_failed', *index, f'{type(error).__name__}: {error}')
    tell('source', ask=lambda: read(request['source'], shells=True))
    tell('whole', ask=lambda: read(out / 'whole.step'))
    for index in request['parts']:
        for name in ('part', 'hole'):
            tell(name, index, ask=lambda: read(out / f'part-{index}' / f'{name}.step'))
    for index, spot in spots.items():
        paths = [out / f'part-{index}' / f'{name}.step' for name in ('part', 'hole')]
        if not all(path.exists() for path in paths):
            continue
        tell('drilled', index, ask=lambda: drilled(solids(paths[0]), spot))
        tell('stray', index, ask=lambda: stray(solids(paths[0]), solids(paths[1]), spot))


def heard(lines):
    """What `occ` said, up to where it stopped."""
    answer = {'parts': collections.defaultdict(dict), 'meshed': {}, 'spread': {}, 'settled': {}}
    for name, *rest in lines:
        if name in ('meshed', 'spread', 'settled'):
            # The last mesh is the finest.
            answer[name][rest[0]] = rest[1]
        elif len(rest) == 2:
            answer['parts'][rest[0]][name] = rest[1]
        elif name != 'reading':
            answer[name] = rest[0]
    return answer | {'parts': dict(answer['parts'])}


# What step-check does after it has said each stage.
DOING = {'read': 'opening', 'proposed': 'opening', 'opened': 'drawing', 'whole': 'opening a part', 'drawn': 'measuring',
         'measured': 'STEP export', 'exported': 'saving and reopening', 'reopened': 'the hole',
         'hole': 'STEP export after the hole', 'hole-exported': 'reopening with the hole',
         'hole-reopened': 'opening a part'}


# --- one file ------------------------------------------------------------------------------

def declared(path):
    """The bodies the file itself says it holds."""
    text = re.sub(rb'\s+', b'', pathlib.Path(path).read_bytes())
    count = lambda *names: sum(len(re.findall(rb'=' + name + rb'\(', text)) for name in names)
    # Each uncertainty names its unit, which is in the entity with that number.
    millimetres, stated = {b'MILLI': 1, b'CENTI': 10, b'MICRO': 1e-3, b'INCH': 25.4, b'FOOT': 304.8}, []
    for value, unit in re.findall(rb'=UNCERTAINTY_MEASURE_WITH_UNIT\(LENGTH_MEASURE\(([0-9.Ee+-]+)\),#(\d+)', text):
        entity = re.search(rb'(?:^|;)#' + unit + rb'=([^;]*);', text)
        scale = next((mm for name, mm in millimetres.items() if entity and name in entity[1].upper()), 1000)
        stated.append(float(value) * scale)
    # A solid with voids and one in a complex record are written in other ways too.
    return {'solids': count(b'MANIFOLD_SOLID_BREP', b'BREP_WITH_VOIDS', b'FACETED_BREP'),
            # A set of curves or points alone is no body.
            'surfaces': count(b'SHELL_BASED_SURFACE_MODEL', b'FACE_BASED_SURFACE_MODEL'),
            'uncertainty': max(stated) if stated else None}


RUNNING = set()


def own_folder():
    """One folder for all this run writes on the way, which goes with it however it ends."""
    tempfile.tempdir = tempfile.mkdtemp(prefix='step-score-')
    remove = lambda: shutil.rmtree(tempfile.tempdir, ignore_errors=True)
    atexit.register(remove)

    def stop(*_):
        for child in list(RUNNING):
            os.killpg(child, signal.SIGKILL)
        remove()
        os._exit(1)
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)


def dies_with_us():
    """Has the system end this process when the script ends (Linux)."""
    if sys.platform == 'linux':
        ctypes.CDLL(None).prctl(1, signal.SIGKILL)


def limited(command, seconds, megabytes, log):
    """Runs `command` and stops it when it says nothing for `seconds`, or holds too much memory.
    Returns why it stopped, or None. A file of many parts says something for each of them."""
    with open(log, 'w') as out, open(f'{log}.err', 'w') as err:
        # A run that is stopped takes its programs with it: nothing would hold them to a limit.
        child = subprocess.Popen(command, stdout=out, stderr=err, start_new_session=True, preexec_fn=dies_with_us)
        RUNNING.add(child.pid)
        end, said, why = time.monotonic() + seconds, 0, None
        while child.poll() is None and why is None:
            time.sleep(0.05)
            if os.fstat(out.fileno()).st_size > said:
                end, said = time.monotonic() + seconds, os.fstat(out.fileno()).st_size
            if time.monotonic() > end:
                why = f'takes over {seconds} s'
            try:
                pages = int(pathlib.Path(f'/proc/{child.pid}/statm').read_text().split()[1])
                if pages * os.sysconf('SC_PAGE_SIZE') > megabytes * 2**20:
                    why = f'takes over {megabytes} MB'
            except (OSError, IndexError):
                pass
        if why:
            os.killpg(child.pid, signal.SIGKILL)
        # Not a moment later: another program may get its number.
        RUNNING.discard(child.pid)
        code = child.wait()
    if why or code == 0:
        return why
    said = pathlib.Path(f'{log}.err').read_text(errors='replace')
    panic = re.search(r'panicked at [^\n]*\n([^\n]*)', said)
    return 'ended by itself: ' + (panic[1] if panic else f'exit {code}')


def look(source, soliddraft, python, seconds, megabytes, truth=None, key=None):
    """Everything both programs say of one file. OpenCASCADE reads `truth` when it is given."""
    truth = truth or source
    with tempfile.TemporaryDirectory(prefix='step-score-') as scratch:
        scratch = pathlib.Path(scratch)
        log, out = scratch / 'app.jsonl', scratch / 'out'
        environment = scratch / 'home'
        environment.mkdir()
        command = ['env', f'XDG_CONFIG_HOME={environment}', f'XDG_DATA_HOME={environment}',
                   f'SOLIDDRAFT_CONFIG_DIR={environment}',
                   str(soliddraft), 'step-check', str(source), '--out', str(out)]
        stopped = limited(command, seconds, megabytes, log)
        stages = [json.loads(line) for line in log.read_text().splitlines() if line.endswith('}')]
        if stopped:
            stopped = f"{DOING.get(stages[-1]['stage'] if stages else 'read', 'the next step')} {stopped}"
        spots, solids = {}, {}
        for s in stages:
            part = str(s.get('part'))
            if s['stage'] == 'measured':
                spots[part], solids[part] = None, [b['body'] for b in s['bodies'] if b['solid']]
            if s['stage'] == 'hole' and s['place'] and (s['answer'] or {}).get('ok'):
                # A written file keeps the bodies' order, and bodies can be alike.
                spots[part] = s['place'] | {'into': s['into'], 'solid': solids[part].index(s['body'])}

        def second(fine):
            request, answer = scratch / 'request', scratch / 'answer'
            answer.write_text('')
            request.write_text(json.dumps({'source': str(truth), 'out': str(out), 'parts': spots, 'fine': fine}))
            halt = limited([str(python), __file__, 'occ', str(request), str(answer)], seconds, megabytes, scratch / 'occ.log')
            # A line without its end was being written when it stopped.
            lines = [json.loads(line) for line in answer.read_text().splitlines(True) if line.endswith('\n')]
            return heard(lines) | {'stopped': halt}
        facts = {'declared': declared(truth), 'stopped': stopped, 'stages': stages, 'occ': second(False)}
        # Its integral over some threads and splines is off by more than the limit. A fine mesh
        # of the same shape says which reader is right. The first reading stays: where the mesh
        # takes too long, the two still disagree.
        try:
            why = judge(facts, key)[1]
            fine = (why.get('shape', '').startswith('volume') or why.get('shape') in (MOVED, WRITTEN_MOVED, WRITTEN_VOLUME)
                    or why.get('hole') == SIZE)
        except Exception:
            fine = False
        if fine:
            more = second(True)
            for index, spread in more['spread'].items():
                facts['occ']['source']['solids'][index]['spread'] = spread
            for index, mesh in more['meshed'].items():
                facts['occ']['source']['solids'][index]['meshed'] = mesh
            for index, settled in more['settled'].items():
                facts['occ']['source']['solids'][index]['settled'] = settled
            facts['occ']['fine_stopped'] = more['stopped']
            for index, part in more['parts'].items():
                facts['occ']['parts'][index]['inside'] = part['inside']
        return facts


MOVED = 'a body is not where the file has it'
WRITTEN_MOVED = 'the written STEP file has a body in another place'
WRITTEN_VOLUME = 'the written STEP file has another volume'
SIZE = 'the hole does not have the size OpenCASCADE drills'
NOT_WHOLE = 'OpenCASCADE does not read the file whole'
NO_MESH = 'OpenCASCADE reads a body otherwise, and its mesh, which could say which is right, ran out of time'
NO_VOLUME = "OpenCASCADE's volume moves with the point it is summed about by more than the two differ"
NO_AREA = "OpenCASCADE's area readings do not agree with each other"
NO_SHELLS = "OpenCASCADE reads another number of closed surface shells than SolidDraft takes for solids"


# --- the judgement -------------------------------------------------------------------------

def near(a, b, share=CLOSE):
    return a is not None and b is not None and abs(a - b) <= share * max(abs(a), abs(b), 1e-12)


def volume_agrees(ours, solid, ours_error=0.0):
    """Whether a volume agrees with OpenCASCADE's, or OpenCASCADE is no witness of it.
    True: agrees within 0.1%, OpenCASCADE's adaptive error or its fine mesh.
    None: the source integral moves with the point it is summed about by more than the difference.
    False: differs beyond all of those, a real fault."""
    if ours is None or solid is None or solid.get('volume') is None:
        return False
    theirs = solid['volume']
    error = (solid.get('volume_error') or 0.0) + (ours_error or 0.0)
    if near(ours, theirs):
        return True
    mesh = solid.get('meshed')
    if mesh and mesh.get('volume') is not None and near(ours, mesh['volume']):
        return True
    # OpenCASCADE's own adaptive error wider than the score's 0.1%: it cannot blame a difference.
    if error > CLOSE * max(abs(ours), abs(theirs), 1e-12):
        return None
    if abs(ours - theirs) <= solid.get('spread', 0.0):
        return None
    return False


def unstable_volume(solid):
    """Whether OpenCASCADE's own reading moves or is uncertain by more than the reading tolerance."""
    if not solid:
        return False
    size = abs(solid.get('volume') or 0)
    allowance = CLOSE * max(size, 1e-12)
    return (solid.get('spread') or 0) > allowance or (solid.get('volume_error') or 0) > allowance


def area_agrees(ours, solid):
    """Whether an area agrees with either of OpenCASCADE's readings, or it has none that is stable.
    True: agrees with the integral (within 0.5% or its own adaptive error) or with the fine mesh.
    None: the integral and mesh disagree, so neither is a witness.
    False: both readings are stable and differ from ours, a real fault."""
    if ours is None or solid is None:
        return False
    readings = []
    if solid.get('area') is not None:
        readings.append((solid['area'], solid.get('area_error') or 0.0))
    mesh = solid.get('meshed')
    if mesh and mesh.get('area') is not None:
        readings.append((mesh['area'], 0.0))
    for value, error in readings:
        if near(ours, value, 5 * CLOSE):
            return True
        if error > 5 * CLOSE * max(abs(ours or 0), abs(value or 0), 1e-12):
            return None
    if len(readings) == 2 and not near(readings[0][0], readings[1][0], 5 * CLOSE):
        return None
    return False


def worded(text):
    """A refusal with its numbers and names taken out, so that one cause reads one way."""
    text = re.sub(r'^(run: )?line \d+ \([^)]*\): ', '', str(text))
    # A refusal of the engine's as it writes them.
    text = re.sub(r'^.*"detail":"([^"]*)".*$', r'\1', text)
    text = re.sub(r'(`[^`]*`|"[^"]*"|#\d+|Imported\d+[^,.;:]*)', 'X', text)
    return re.sub(r'-?\d+(\.\d+)?(e-?\d+)?', 'N', text).strip().rstrip('.')[:160]


def lean(ours, theirs):
    """How far apart two spreads of material are, as a share of the whole of the second."""
    if not ours.get('inertia') or not theirs.get('inertia'):
        return 0.0
    apart = max(abs(a - b) for p, q in zip(ours['inertia'], theirs['inertia']) for a, b in zip(p, q))
    return apart / (sum(theirs['inertia'][i][i] for i in range(3)) or 1.0)


def astray(ours, theirs):
    """Whether a body or its material lies elsewhere than in OpenCASCADE's reading: of the part by
    itself, or where the file puts it. A part of an assembly is by itself here."""
    def off(at):
        if not at.get('box') or 'centre' not in ours:
            return False
        size = math.dist(*at['box'])
        return (math.dist(ours['centre'], at['centre']) > CLOSE * size or lean(ours, at) > SPREAD
                or bool(ours.get('box'))
                and any(math.dist(p, q) > BOX * size + MARGIN for p, q in zip(ours['box'], at['box'])))
    # A fine mesh of it is a witness of where its material is, and the better one: the integral
    # over some faces is off. Where their volumes differ, the integral is none.
    mesh = theirs.get('meshed')
    readings = [theirs] if not mesh or near(theirs['volume'], mesh['volume']) else []
    if mesh:
        readings.append(theirs | {'inertia': None} | mesh)
    return all(off(at) for at in readings) and off(theirs['placed'])


def pairs(bodies, solids):
    """Each of our bodies with the solid nearest to it in place and size; each solid used once. How
    far off a place is counts beside the body's reach, so a body elsewhere is never taken for the
    nearer size. Mirror images share both, and only how their material is spread tells them apart."""
    left = list(solids)

    def off(body, solid):
        size = sum(abs((body.get(what) or 0) - (solid.get(what) or 0))
                   / max(solid.get(what) or 0, 1e-12) for what in ('volume', 'area'))
        if 'centre' not in body or 'centre' not in solid:
            return round(size / CLOSE), 0.0

        def away(at):
            reach = math.dist(*at['box']) if at.get('box') else 1.0
            return sum(math.dist(p, q) for p, q in zip(
                [body['centre'], *(body.get('box') or [])], [at['centre'], *(at.get('box') or [])])) / (reach or 1.0)
        at = min((solid, solid['placed']), key=away)
        return round((away(at) + size) / CLOSE), lean(body, at)
    for body in sorted(bodies, key=lambda b: -(b.get('volume') or 0)):
        best = min(left, key=lambda solid: off(body, solid), default=None)
        if best is not None:
            left.remove(best)
        yield body, best


def same_places(ours, theirs):
    """Whether two readings of an assembly have the same solids at the same places."""
    ours, theirs = ([(s['volume'], centre) for s in solids for centre in s['centres']] for solids in (ours, theirs))
    if len(ours) != len(theirs):
        return False
    reach = max((abs(a - b) for _, p in theirs for _, q in theirs[:1] for a, b in zip(p, q)), default=0.0)
    reach += max((size for size, _ in theirs), default=0.0) ** (1 / 3)
    left = list(ours)
    for size, centre in theirs:
        there = next((o for o in left if near(o[0], size, 2 * CLOSE) and math.dist(o[1], centre) <= CLOSE * reach), None)
        if there is None:
            return False
        left.remove(there)
    return True


def missized(seen, hole, before):
    """What is wrong with what a hole took, or None. OpenCASCADE's own drill says what it takes
    from that body; the volumes shown and the written file must both agree."""
    spot = hole['place']
    shown = [[b.get('volume') for b in bodies if b['solid']] for bodies in (before, hole['bodies'])]
    plain = (seen.get('part') or {}).get('solids')
    wrote = sum(s['volume'] for s in plain) - sum(s['volume'] for s in seen['hole']['solids']) if plain else None
    # A body that is not weighed shows no volume to take from. The written files alone say then.
    if None not in shown[0] + shown[1]:
        whole = sum(shown[0])
        ours = whole - sum(shown[1])
        # Without a file of the part before the hole, only the volumes shown can be compared.
        wrote = ours if wrote is None else wrote
    elif plain:
        whole, ours = sum(s['volume'] for s in plain), wrote
    else:
        return None
    # Either reader's volume of a curved part is off by this much, more than a small hole.
    most = math.pi * (spot['diameter'] / 2) ** 2 * spot['depth']
    slack = 0.02 * most + NOISE * whole
    # The written file keeps the bodies' order, and bodies can be alike.
    index = [b['body'] for b in before if b['solid']].index(hole['body'])
    drills = seen.get('drilled') or []
    drill, inside = (each[index] if each and len(each) == sum(b['solid'] for b in before) else None
                     for each in (drills, seen.get('inside')))
    # Whether the written file has the hole is asked by points, which do not depend on the size of
    # the part. Its volume only says that nothing else is gone, and the other program's scatter more.
    took = lambda size: abs(ours - size) <= slack and abs(wrote - size) <= slack + 2 * CLOSE * whole
    if not drill or abs(drill['cut'] - drill['shared']) > slack:
        # It could not drill, or its two answers differ, so it is no witness: no more than the drill.
        return None if -slack < ours <= most + slack else SIZE
    if took(drill['shared']):
        return None
    if took(drill['front']):
        return 'the hole also cuts what stands in front of its face'
    return None if inside is not None and abs(ours - inside * most) <= 0.1 * most + slack else SIZE


def drawn_wrong(drawn, bodies):
    """What is wrong with a drawing of `bodies`, or None."""
    sizes = {b['body']: b for b in bodies}
    for mesh in drawn:
        body = sizes.get(mesh['body'], {})
        if mesh.get('missing') or not mesh.get('triangles'):
            return 'a body is not drawn'
        # In a closed mesh nothing is missing: a face narrower than its triangles has none.
        if mesh.get('left_out') and (mesh['open_edges'] or not body.get('solid')):
            # The engine's own reason for most of them, so that one cause is one group.
            told = collections.Counter()
            for reason, count in (mesh.get('left_out_why') or {}).items():
                told[reason.split(': ', 2)[-1]] += count
            return 'a face is left out of the drawing' + (f' ({worded(told.most_common(1)[0][0])})' if told else '')
        if body.get('solid') and mesh['open_edges']:
            return 'the drawn mesh is not closed'
        # A sliver turned over is neither seen nor away from its face.
        if mesh['turned'] and mesh['turned_area'] > FOLD * mesh['area']:
            return 'a drawn face is folded'
        if body.get('solid') and 'volume' in body:
            # The picture may be a chord off its faces everywhere, which is much of a thin part.
            chord = CHORD * math.dist(*body['box']) if 'box' in body else 0.0
            thin = min(max(DRAWN, chord / 3 * body['area'] / max(abs(body['volume']), 1e-12)), THIN)
            if not near(mesh['volume'], body['volume'], thin) or not near(mesh['area'], body['area'], DRAWN):
                return 'the drawn mesh does not have the size of the body'
        if 'box' in body and any(
                math.dist(p, q) > 2 * BOX * math.dist(*body['box']) + MARGIN for p, q in zip(mesh['box'], body['box'])):
            return 'the drawn mesh is not where the body is'
    return None


def differs(before, after):
    """How a part differs from itself after a save, or None."""
    if len(before) != len(after):
        return 'another number of bodies'
    for a, b in zip(before, after):
        for what in ('solid', 'faces', 'edges'):
            if a.get(what) != b.get(what):
                return f'another number of {what}' if what != 'solid' else 'a solid came back as surfaces'
        if ('volume' in a) != ('volume' in b) or 'volume' in a and not (
                near(a['volume'], b['volume'], 1e-6) and near(a['area'], b['area'], 1e-6)):
            return 'another size'
        size = math.dist(*a['box']) if a.get('box') else 0.0
        for what in ('box', 'centre', 'inertia'):
            flat = [sum(p, []) if p and isinstance(p[0], list) else p for p in (a.get(what), b.get(what))]
            # An inertia is a volume by a square of a length.
            least = 1e-6 * size * (size * a['volume'] if what == 'inertia' and 'volume' in a else 1)
            if (flat[0] is None) != (flat[1] is None) or flat[0] and math.dist(*flat) > least:
                return 'another place'
        ours, theirs = a['tolerance'], b['tolerance']
        if ours.get('exact') != theirs.get('exact') or not ours.get('exact') and abs(
                (ours.get('widest_mm') or 0) - (theirs.get('widest_mm') or 0)) > 1e-6:
            return 'another stated tolerance'
    return None


def hole_wrong(part, hole, by, index, seen, halted, misread):
    """What is wrong with a part's hole, or None, and whether OpenCASCADE could not or did not
    say. Where it reads another number of solids than the file declares, `misread`, it is no
    witness of them."""
    unseen = misread or 'hole' not in seen or 'part' not in seen
    if not hole['place']:
        return 'a flat face is not known as flat' if not hole['flat'] else 'no flat face has room for a hole', False
    if 'refused' in hole['answer']:
        return worded(hole['answer']['refused']), False
    if hole['failed']:
        return 'the hole did not build', False
    if any('unmeasured' in b for b in hole['bodies'] if b['solid']):
        return 'after the hole the part has no volume', False
    wrote, again = by['hole-exported'].get(index), by['hole-reopened'].get(index)
    if not wrote or not again:
        return halted or 'the part with the hole was not reached', False
    if 'refused' in wrote['answer']:
        return 'after the hole, STEP export: ' + worded(wrote['answer']['refused']), False
    if not unseen:
        back = seen['hole']
        if not back or back.get('refused') or not back['solids']:
            return 'after the hole the written STEP file holds no solid', False
        # A solid it rejected before the hole is not the hole's doing. A written file keeps the
        # bodies' order.
        before = (seen['part'] or {}).get('solids') or []
        was = [s['valid'] for s in before] if len(before) == len(back['solids']) else [True] * len(back['solids'])
        if any(valid and not s['valid'] for valid, s in zip(was, back['solids'])):
            return 'after the hole the solid is not valid in OpenCASCADE', False
        size = missized(seen, hole, part['bodies'])
        if size:
            return size, False
        # Only where the part could be written before the hole is there something to compare with.
        if seen['part'] and seen['part'].get('solids'):
            if seen.get('stray', 0.0) > STRAY:
                return 'the written STEP file does not have the hole', False
            unseen = 'stray' not in seen
    wrong = drawn_wrong(hole['drawn'], hole['bodies'])
    if wrong and not drawn_wrong(by['drawn'][index]['bodies'], part['bodies']):
        return 'after the hole ' + wrong, False
    if 'refused' in again:
        return 'after the hole: ' + worded(again['refused']), False
    if again['failed'] or differs(hole['bodies'], again['bodies']):
        return 'the hole does not survive a save', False
    return None, unseen


def judge(facts, key=None):
    """The points (True, False, or None where an item does not apply) and why each is lost."""
    said, stages, second = facts['declared'], facts['stages'], facts['occ']
    misread_source = key in KNOWN_MISREAD
    points, why = dict.fromkeys(ITEMS), {}

    def lose(item, reason):
        points[item] = False
        why.setdefault(item, reason)

    by = collections.defaultdict(dict)
    for stage in stages:
        by[stage['stage']][stage.get('part')] = stage
    refused = by['refused'].get(None)
    source = second.get('source') or {}
    # A loose face in a set of curves is a surface too, which only the other reader tells.
    loose = said['surfaces'] or int(bool(source.get('loose_faces')))
    if not said['solids'] and not loose:
        return points, {'empty': 'the file holds no body'}
    opened = by['opened'].get(None)
    if not opened:
        reason = worded(refused['why']) if refused else facts['stopped'] or 'said nothing'
        for item in ITEMS:
            lose(item, reason if item == 'opens' else 'it did not open')
        return points, why

    count = opened['parts']
    parts = {index: by['measured'].get(index) for index in range(count)}
    unread = [index for index, part in parts.items() if part is None]
    bodies = [body for part in parts.values() if part for body in part['bodies']]
    solids = [body for body in bodies if body['solid']]

    # Where the process stopped, the items after that place are lost to one cause.
    halted = facts['stopped'] or (worded(refused['why']) if refused else None)

    def unjudged(item, reason):
        """What only OpenCASCADE can tell, and did not. That is no fault of the part's."""
        points[item] = None
        why.setdefault('unjudged', reason)
    silent = f"OpenCASCADE {second['stopped']}" if second['stopped'] else 'OpenCASCADE did not read the file'

    # A part says what it holds as soon as it opens; an assembly's parts say it one by one.
    points['opens'] = True
    counted = 'solids' in opened
    held = (opened['solids'], opened['surfaces']) if counted else (len(solids), len(bodies) - len(solids))
    whole_count = counted or not unread
    # SolidDraft takes a closed shell of a surface model for a solid, on purpose. A promoted shell
    # is still one of the file's bodies; only the total count can say one is missing or extra.
    source_solids = source.get('solids') or []
    known = [s for s in source_solids if 'shell' not in s]
    shells = [s for s in source_solids if 'shell' in s]
    ocp_solids = ('solids' in source and not source.get('refused') and len(known) == said['solids']
                  and all(s.get('volume', 0) > 0 and (s.get('valid') or s.get('mended')) for s in known))
    loose_faces = max(0, (source.get('loose_faces') or 0)
                      - sum(s.get('faces', 0) * max(len(s.get('centres') or []), 1) for s in shells))
    # A part counts its bodies, and names a set of curves it could not read as a body too.
    told = f": {worded(re.split(r'(?:^|(?<=[.]) )Body \d+: ', opened['problems'][0].strip())[-1])}" if opened['problems'] else ''
    if opened['problems'] and not counted:
        lose('opens', worded(opened['problems'][0]))
    if by['part-refused']:
        lose('opens', worded(next(iter(by['part-refused'].values()))['why']))
    if any(part and part['failed'] for part in parts.values()):
        lose('opens', 'a part opened with a step that failed')
    if not whole_count:
        lose('opens', halted or 'a part was not reached')
    elif held[0] < said['solids']:
        lose('opens', 'a body is missing' + told if held[0] + held[1] < said['solids'] else 'a solid opened as surfaces')
    elif held[0] + held[1] > said['solids'] + said['surfaces']:
        lose('opens', 'more bodies than the file declares')
    elif held[0] + held[1] < said['solids'] + said['surfaces']:
        lose('opens', 'a solid opened as surfaces' if held[0] < said['solids'] else 'a loose surface is left out' + told)
    elif ocp_solids and said['surfaces'] == 0 and loose_faces > 0 and held[1] == 0:
        # An OpenCASCADE-only set of curves or loose surface that no declared surface model names.
        lose('opens', 'a loose surface is left out' + told)
    elif ocp_solids and said['surfaces'] > 0 and not unread and sum(
            b.get('faces', 0) for b in bodies if not b['solid']) < loose_faces:
        lose('opens', 'a face of a loose surface is left out')
    if unread and not by['part-refused']:
        for item in ('shape', 'draws', 'tolerance'):
            lose(item, halted or 'a part was not reached')

    def believed(solid):
        """Whether a body that differs from this solid is at fault. Where the mesh that could say it
        is not ran out of time, that is no verdict."""
        if solid is None or not second.get('fine_stopped'):
            return True
        if solid.get('settled') and solid.get('meshed'):
            return True
        if points['shape']:
            unjudged('shape', NO_MESH)
        return False

    # Shape, beside OpenCASCADE's own reading.
    shell_unjudged = False
    if (not said['solids'] and not solids) or points['shape'] is False:
        pass
    elif not second.get('source') or source.get('refused') or not ocp_solids:
        unjudged('shape', silent if not second.get('source') else NOT_WHOLE)
    else:
        points['shape'] = True if points['shape'] is None else points['shape']
        # With no promoted surface shell, pair exactly as before. Where there are promoted bodies,
        # pair the declared solids first, so a promoted body is not taken for one because it is larger.
        if not shells and len(solids) == len(known):
            ordered, extra = list(pairs(solids, known)), []
        else:
            tagged = [body | {'placed': body, '__index': index} for index, body in enumerate(solids)]
            ordered, used = [], set()
            for solid, pick in pairs(known, tagged):
                if pick is not None:
                    used.add(pick['__index'])
                    ordered.append((solids[pick['__index']], solid))
                else:
                    ordered.append((None, solid))
            extra = [body for index, body in enumerate(solids) if index not in used]
        if not misread_source:
            for body, solid in ordered:
                if body is None:
                    continue
                ours = body.get('volume')
                same = volume_agrees(ours, solid)
                if same is None:
                    if points['shape']:
                        unjudged('shape', NO_VOLUME)
                elif not same:
                    if 'unmeasured' in body:
                        lose('shape', worded(body['unmeasured']))
                    elif (ours or 0) < 0:
                        lose('shape', 'a volume is below zero')
                    elif believed(solid):
                        lose('shape', 'volume differs from OpenCASCADE')
                if same is not False:
                    area = area_agrees(body.get('area'), solid)
                    if area is False:
                        lose('shape', 'area differs from OpenCASCADE')
                    elif area is None and points['shape']:
                        unjudged('shape', NO_AREA)
                    elif same is True and astray(body, solid):
                        if unstable_volume(solid):
                            if points['shape']:
                                unjudged('shape', NO_VOLUME)
                        elif believed(solid):
                            lose('shape', MOVED)
        if extra:
            if len(extra) != len(shells):
                shell_unjudged = True
                if points['shape']:
                    unjudged('shape', NO_SHELLS)
            else:
                for body, shell in pairs(extra, shells):
                    same = volume_agrees(body.get('volume'), shell)
                    if same is None:
                        if points['shape']:
                            unjudged('shape', NO_VOLUME)
                    elif same is False and believed(shell):
                        lose('shape', 'volume differs from OpenCASCADE')
                    if same is not False:
                        area = area_agrees(body.get('area'), shell)
                        if area is False:
                            lose('shape', 'area differs from OpenCASCADE')
                        elif area is None and points['shape']:
                            unjudged('shape', NO_AREA)
                        elif same is True and astray(body, shell):
                            if unstable_volume(shell):
                                if points['shape']:
                                    unjudged('shape', NO_VOLUME)
                            elif believed(shell):
                                lose('shape', MOVED)
        if len(solids) < len(known):
            lose('shape', 'a solid is missing')
        for index, part in parts.items():
            wrote = by['exported'].get(index)
            read = second['parts'].get(str(index)) or {}
            back = read.get('part')
            ours = [b for b in part['bodies'] if b['solid']] if part else []
            if not wrote or not ours:
                if ours and halted:
                    lose('shape', halted)
                continue
            if 'refused' in wrote['answer']:
                lose('shape', 'STEP export: ' + worded(wrote['answer']['refused']))
            elif 'part' not in read:
                if points['shape']:
                    unjudged('shape', silent)
            elif not back or back.get('refused') or len(back['solids']) != len(ours):
                lose('shape', 'the written STEP file does not hold the same solids')
            elif not all(s['valid'] for s in back['solids']):
                lose('shape', 'the written STEP file is not valid in OpenCASCADE')
            elif back['loose_faces'] < min(loose_faces, sum(b.get('faces', 0) for b in part['bodies'] if not b['solid'])):
                lose('shape', 'the written STEP file leaves a loose surface out')
            # Its reading of our file beside its reading of the source, so that both are off alike;
            # it also agrees when it matches the body SolidDraft shows, which is what a noisy source
            # reading may differ from.
            else:
                if not shell_unjudged:
                    app_ref = [b | {'placed': b, 'settled': True} for b in ours]
                    app_for = {}
                    for a, b in pairs(back['solids'], app_ref):
                        if b is not None:
                            app_for[id(a)] = b
                    source_ref = known + shells if extra and len(shells) == len(extra) else known
                    bad_volume, unsure_volume, bad_moved = False, False, False
                    for a, source_solid in pairs(back['solids'], source_ref if not misread_source else app_ref):
                        if source_solid is None:
                            bad_volume = True
                            continue
                        app_body = app_for.get(id(a))
                        error = a.get('volume_error') or 0.0
                        if misread_source:
                            source_ok = False
                            app_ok = app_body is not None and volume_agrees(a.get('volume'), app_body, error)
                        else:
                            source_ok = volume_agrees(a.get('volume'), source_solid, error)
                            app_ok = app_body is not None and volume_agrees(a.get('volume'), app_body, error)
                        if source_ok is True or app_ok is True:
                            pass
                        elif source_ok is None:
                            if not misread_source and source_solid.get('volume_error') is not None:
                                # Run with the adaptive method: its own error already says the volume is
                                # not stable enough to hold the written file to.
                                if points['shape']:
                                    unjudged('shape', NO_VOLUME)
                                unsure_volume = True
                            elif not misread_source and second.get('fine_stopped') and not (
                                    source_solid.get('settled') and source_solid.get('meshed')):
                                believed(source_solid)
                                unsure_volume = True
                            else:
                                bad_volume = True
                        elif not misread_source and second.get('fine_stopped') and not (
                                source_solid.get('settled') and source_solid.get('meshed')):
                            believed(source_solid)
                            unsure_volume = True
                        else:
                            bad_volume = True
                        source_moved = False if misread_source else astray(a, source_solid)
                        app_moved = app_body is not None and astray(a, app_body)
                        if source_moved and app_moved:
                            mesh = None if misread_source else source_solid.get('meshed')
                            if not misread_source and source_solid.get('volume_error') is not None and unstable_volume(
                                    source_solid):
                                if points['shape']:
                                    unjudged('shape', NO_VOLUME)
                                unsure_volume = True
                            elif not misread_source and second.get('fine_stopped') and mesh and (
                                    mesh.get('volume') or 0) > 0 and not near(
                                    source_solid.get('volume'), mesh['volume']):
                                if points['shape']:
                                    unjudged('shape', NO_VOLUME)
                                unsure_volume = True
                            elif not misread_source and second.get('fine_stopped') and not (
                                    source_solid.get('settled') and source_solid.get('meshed')):
                                believed(source_solid)
                                unsure_volume = True
                            elif believed(source_solid) if not misread_source else True:
                                bad_moved = True
                    if bad_volume:
                        lose('shape', WRITTEN_VOLUME)
                    elif unsure_volume:
                        if points['shape']:
                            unjudged('shape', NO_VOLUME)
                    elif bad_moved:
                        lose('shape', WRITTEN_MOVED)
        whole = by['whole'].get(None)
        if whole and points['shape']:
            total = whole['mass'].get('mass_properties', {}).get('volume_mm3')
            reference = known + shells if extra and len(shells) == len(extra) else known
            size = sum((body['volume'] if solid else 0) * len(solid['centres'] if solid else [])
                       for body, solid in pairs(solids, reference))
            back = second.get('whole')
            if total is None:
                lose('shape', 'whole assembly: ' + worded(whole['mass'].get('refused', 'no volume')))
            elif not near(total, size, 2 * CLOSE):
                lose('shape', 'the whole assembly has another volume')
            elif 'refused' in whole['exported']:
                lose('shape', 'whole assembly, STEP export: ' + worded(whole['exported']['refused']))
            elif 'whole' not in second:
                unjudged('shape', silent)
            elif not back or back.get('refused') or not same_places(back['solids'], known):
                lose('shape', 'the parts of the whole assembly are not where the file has them')

    # Drawing.
    reached = [i for i in parts if by['drawn'].get(i) and parts[i]]
    if reached:
        points['draws'] = True if points['draws'] is None else points['draws']
        for index in reached:
            wrong = drawn_wrong(by['drawn'][index]['bodies'], parts[index]['bodies'])
            if wrong:
                lose('draws', wrong)
    # The stated tolerance.
    if bodies:
        points['tolerance'] = not unread
        if unread:
            why['tolerance'] = halted or 'a part was not reached'
        for body in bodies:
            stated = body['tolerance']
            if 'refused' in stated:
                lose('tolerance', worded(stated['refused']))
            # A body with no edge, a ball in one face, has no gap to state.
            elif not stated['exact'] and stated['unmeasured']:
                lose('tolerance', 'an edge has no measured gap')

    # Save and reopen, and the hole.
    points['reopens'], points['hole'] = True, None
    for index, part in parts.items():
        again = by['reopened'].get(index)
        if not part or not again:
            lose('reopens', halted or 'a part was not reached')
        elif 'refused' in again:
            lose('reopens', worded(again['refused']))
        elif again['failed']:
            lose('reopens', 'reopened with a step that failed')
        else:
            change = differs(part['bodies'], again['bodies']) or (
                not drawn_wrong(by['drawn'][index]['bodies'], part['bodies'])
                and drawn_wrong(again['drawn'], again['bodies']))
            if change:
                lose('reopens', change)
    whole = by['whole'].get(None)
    if whole and whole['reopened'] != whole['mass']:
        lose('reopens', 'the assembly came back different')
    applies, unsure = False, False
    misread = 'solids' in source and len(known) != said['solids']
    for index, part in parts.items():
        hole, seen = by['hole'].get(index), second['parts'].get(str(index)) or {}
        if part and not any(b['solid'] for b in part['bodies']):
            continue
        if not part or not hole:
            lose('hole', halted or 'a part was not reached')
            continue
        if not hole['flat'] and not any(s['flat'] for s in (seen.get('part') or {}).get('solids', [])):
            unsure |= 'part' not in seen
            continue
        applies = True
        wrong, unseen = hole_wrong(part, hole, by, index, seen, halted, misread)
        unsure |= unseen
        if wrong:
            lose('hole', wrong)
    if points['hole'] is None and unsure:
        unjudged('hole', NOT_WHOLE if misread else silent)
    elif points['hole'] is None and applies:
        points['hole'] = True
    return points, why


def scored(row, facts):
    points, why = judge(facts, (row['set'], row['id']))
    stages = facts['stages']
    # Up to the picture of a part; an assembly's parts are drawn as it is built.
    shown = next((s for s in stages if s['stage'] == ('drawn' if any(
        o['stage'] == 'opened' and o['kind'] == 'part' for o in stages) else 'opened')), None)
    bodies = [b for s in stages if s['stage'] == 'measured' for b in s['bodies']]
    gaps = [b['tolerance'].get('widest_mm') or 0 for b in bodies if not b['tolerance'].get('exact')]
    stated = facts['declared']['uncertainty']
    return {'set': row['set'], 'id': row['id'], 'program': row['program'], 'points': points, 'why': why,
            'seconds': shown and round(shown['seconds'], 2), 'peak_mb': shown and shown['peak_mb'] and round(shown['peak_mb']),
            'parts': next((s['parts'] for s in stages if s['stage'] == 'opened'), 0), 'bodies': len(bodies),
            'exact': sum(bool(b['tolerance'].get('exact')) for b in bodies),
            'widest_mm': max(gaps, default=None), 'uncertainty_mm': stated, 'facts': facts}


# --- the record ----------------------------------------------------------------------------

def full(result):
    """Whether a file has every point that applies, and was judged on each."""
    return cause(result) is None and 'unjudged' not in result['why']


def cause(result):
    """The first item lost names the cause; what is lost after it mostly follows from it. A body
    with a gap in its drawing has no volume to show, so drawing comes before shape here."""
    for item in ('opens', 'draws', 'shape', 'tolerance', 'reopens', 'hole'):
        if result['points'][item] is False:
            return item, result['why'][item]
    return None


def report(document, results, engine):
    """Writes the record: `document` in words, and one table a set beside it."""
    document = pathlib.Path(document)
    folder = document.with_suffix('')
    folder.mkdir(parents=True, exist_ok=True)
    lines = ['# STEP import score', '',
             'Written by `ci/step_score.py report`; run it again rather than editing this page. '
             '[How it is scored and run](../step-score.md).', '', engine, '']
    programs = collections.Counter(r['program'] for r in results)
    lines += ['Scored with ' + ', '.join(f'program {name} ({count} files)' for name, count in programs.most_common())
              + '. A program is named by the start of its SHA-256.', '']
    order = [name for name in SETS if any(r['set'] == name for r in results)]
    lines += ['| | ' + ' | '.join(order) + ' |', '| --- |' + ' ---: |' * len(order)]
    of = {name: [r for r in results if r['set'] == name] for name in order}
    judged = {name: [r for r in of[name] if 'empty' not in r['why'] and 'absent' not in r['why']] for name in order}
    line = lambda label, value: lines.append(f'| {label} | ' + ' | '.join(str(value(n)) for n in order) + ' |')
    line('Files in the list', lambda n: len(rows(n)))
    line('Run', lambda n: sum('absent' not in r['why'] for r in of[n]))
    line('Not fetched', lambda n: sum('absent' in r['why'] for r in of[n]))
    line('Holds no body, not scored', lambda n: sum('empty' in r['why'] for r in of[n]))
    line('**Full marks**', lambda n: f"**{sum(map(full, judged[n]))} of {len(judged[n])}**")
    for item in ITEMS:
        line(item, lambda n: '{} of {}'.format(sum(r['points'][item] is True for r in judged[n]),
                                               sum(r['points'][item] is not None for r in judged[n])))
    line('Not fully judged, so without full marks: OpenCASCADE gave no answer', lambda n: sum('unjudged' in r['why'] for r in judged[n]))
    fast = lambda r: r['seconds'] is not None and r['seconds'] <= SECONDS and (r['peak_mb'] or 0) <= MEGABYTES
    line(f'Opens and draws in {SECONDS} s and {MEGABYTES} MB', lambda n: f'{sum(map(fast, judged[n]))} of {len(judged[n])}')
    line('Bodies, and exact ones', lambda n: f"{sum(r['bodies'] for r in judged[n])}, {sum(r['exact'] for r in judged[n])}")
    line('States a wider gap than the file allows itself', lambda n: sum(
        bool(r['widest_mm'] and (r['uncertainty_mm'] or 0) >= LEAST and r['widest_mm'] > r['uncertainty_mm'])
        for r in judged[n]))
    groups = collections.defaultdict(list)
    for r in results:
        if 'absent' not in r['why'] and cause(r):
            groups[cause(r)].append(r)
    lines += ['', '## Files without full marks, by cause', '',
              'A file is under the first item it loses. Drawing goes before shape here, because a body with a gap in '
              'its drawing has no volume to show. The tables beside this page list every item of every file.', '']
    for (item, reason), found in sorted(groups.items(), key=lambda g: (-len(g[1]), g[0])):
        lines += [f'### {len(found)}: {item}, {reason}', '']
        for name in order:
            ids = [r['id'] for r in found if r['set'] == name]
            if ids:
                lines += [f"{name} ({len(ids)}): {', '.join(sorted(ids))}", '']
    unsure = collections.defaultdict(list)
    for name in order:
        for r in judged[name]:
            if 'unjudged' in r['why']:
                unsure[r['why']['unjudged']].append(f"{name} {r['id']}")
    if unsure:
        lines += ['## Not fully judged', '', 'OpenCASCADE gave no answer here, which says nothing about SolidDraft.', '']
        for reason, ids in sorted(unsure.items(), key=lambda g: (-len(g[1]), g[0])):
            lines += [f"- {len(ids)}: {reason}: {', '.join(sorted(ids))}"]
        lines += ['']
    slow = sorted((r for name in order for r in judged[name] if r['seconds'] is not None and not fast(r)),
                  key=lambda r: -r['seconds'])
    if slow:
        lines += [f'## Over {SECONDS} s or {MEGABYTES} MB to open and draw', '', '| Set | File | Seconds | MB |', '| --- | --- | ---: | ---: |']
        lines += [f"| {r['set']} | {r['id']} | {r['seconds']} | {r['peak_mb']} |" for r in slow] + ['']
    document.write_text('\n'.join(lines).rstrip() + '\n')
    mark = {True: '1', False: '0', None: '-'}
    for name in order:
        table = ['\t'.join(['id', *ITEMS, 'seconds', 'peak_mb', 'parts', 'bodies', 'exact', 'widest_mm', 'uncertainty_mm', 'why'])]
        for r in sorted(of[name], key=lambda r: r['id']):
            table.append('\t'.join(str('' if v is None else v) for v in [
                r['id'], *(mark[r['points'][i]] for i in ITEMS), r['seconds'], r['peak_mb'], r['parts'], r['bodies'],
                r['exact'], r['widest_mm'], r['uncertainty_mm'], '; '.join(f'{k}: {v}' for k, v in r['why'].items())]))
        (folder / f'{name}.tsv').write_text('\n'.join(table) + '\n')


# --- planted faults ------------------------------------------------------------------------

def planted_files(folder):
    """A good file of two bodies, and copies with one fault each."""
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
    from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
    from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace
    from OCP.gp import gp_Pln
    drill = lambda radius, x: BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x, 10, 0), gp_Dir(0, 0, 1)), radius, 20).Shape()
    plate = lambda radius, x=12: BRepAlgoAPI_Cut(BRepPrimAPI_MakeBox(40, 20, 8).Shape(), drill(radius, x)).Shape()
    post = lambda x: BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x, 10, 0), gp_Dir(0, 0, 1)), 6, 15).Shape()
    loose = BRepBuilderAPI_MakeFace(gp_Pln(gp_Pnt(0, 60, 0), gp_Dir(0, 0, 1)), 0, 30, 0, 10).Face()

    def write(name, *shapes):
        writer = STEPControl_Writer()
        for shape in shapes:
            writer.Transfer(shape, STEPControl_AsIs)
        writer.Write(str(pathlib.Path(folder) / f'{name}.step'))
    write('good', plate(5), post(60))
    write('missing-body', plate(5))
    # About 1% of the plate: a wrong volume that nobody sees in a picture.
    write('wrong-volume', plate(5.225), post(60))
    # The same bodies by every size they have.
    write('moved-body', plate(5), post(90))
    write('moved-bore', plate(5, 28), post(60))
    write('with-surface', plate(5), post(60), loose)
    text = (pathlib.Path(folder) / 'good.step').read_text()
    shell = re.search(r"CLOSED_SHELL\s*\(\s*'[^']*'\s*,\s*\(([^)]*)\)", text)
    faces = shell[1].split(',')
    (pathlib.Path(folder) / 'missing-face.step').write_text(
        text[:shell.start(1)] + ','.join(faces[1:]) + text[shell.end(1):])


def planted(soliddraft, python):
    """Breaks a good file and asks whether the score sees it. OpenCASCADE reads the good one."""
    wanted = {'good': None, 'missing-body': 'opens', 'missing-face': 'opens', 'wrong-volume': 'shape',
              'moved-body': 'shape', 'moved-bore': 'shape', 'missing-surface': 'opens'}
    passed = True
    with tempfile.TemporaryDirectory(prefix='step-planted-') as folder:
        subprocess.run([str(python), __file__, 'planted-files', folder], check=True)
        for name, item in wanted.items():
            # The good file is the one that lost a surface, beside the file that has it.
            file, truth = ('good', 'with-surface') if name == 'missing-surface' else (name, 'good')
            facts = look(pathlib.Path(folder) / f'{file}.step', soliddraft, python, 300, 4096,
                         truth=pathlib.Path(folder) / f'{truth}.step')
            points, why = judge(facts)
            seen = [i for i in ITEMS if points[i] is False]
            fine = not seen and points['hole'] is True if item is None else item in seen
            passed &= fine
            print(f"{'ok' if fine else 'NOT SEEN'}: {name}: {json.dumps(why) if why else 'full marks'}", flush=True)
            if not fine:
                print(json.dumps(facts))
    return passed


def main():
    if sys.argv[1:2] == ['occ']:
        with open(sys.argv[3], 'w') as answer:
            def say(*said):
                # Into a file of its own: OpenCASCADE prints too. The dot says that it goes on.
                print(json.dumps(said), file=answer, flush=True)
                print('.', flush=True)
            occ(json.loads(pathlib.Path(sys.argv[2]).read_text()), say)
        # Its own teardown of large shapes is slow, and can crash.
        os._exit(0)
    if sys.argv[1:2] == ['planted-files']:
        return planted_files(sys.argv[2])
    parser = argparse.ArgumentParser(usage=__doc__.split('\n\n')[1], add_help=False)
    parser.add_argument('command', choices=['fetch', 'run', 'report', 'planted'])
    parser.add_argument('words', nargs='*')
    parser.add_argument('--shard', default='0/1')
    parser.add_argument('--sample', type=int, default=0)
    parser.add_argument('--only', default='')
    parser.add_argument('--jobs', type=int, default=4)
    parser.add_argument('--seconds', type=int, default=300)
    parser.add_argument('--memory', type=int, default=4096)
    parser.add_argument('--soliddraft', type=pathlib.Path)
    parser.add_argument('--python')
    parser.add_argument('--engine', default='')
    o = parser.parse_args()
    own_folder()
    if o.command == 'planted':
        sys.exit(not planted(o.soliddraft.resolve(), o.python))
    if o.command == 'report':
        results = [json.loads(line) for name in o.words[1:] for line in pathlib.Path(name).read_text().splitlines()]
        # Judged again from what both programs said, so that a better judge needs no new run.
        results = [r if 'facts' not in r else scored(r, r['facts']) for r in results]
        # A file that was scored again counts once, by its last result.
        results = list({(r['set'], r['id']): r for r in results}.values())
        return report(o.words[0], results, o.engine)
    if o.command == 'run':
        # A program that cannot start here would lose every point of every file.
        subprocess.run([o.soliddraft.resolve(), 'step-check', '--help'], check=True, stdout=subprocess.DEVNULL)
        subprocess.run([o.python, '-c', 'import OCP.STEPControl'], check=True)
    files = chosen(o.words[0], o.shard, o.sample, set(filter(None, o.only.split(','))))
    absent = fetch(files, o.words[1])
    for name, reason in absent.items():
        print(f'not fetched: {name}: {reason}', flush=True)
    if o.command == 'fetch':
        sys.exit(bool(absent))
    # One line a file, so a run that is stopped goes on where it was. Another program starts again.
    path = pathlib.Path(o.words[2])
    program = hashlib.sha256(o.soliddraft.read_bytes()).hexdigest()[:12]
    name = lambda result: (result['program'], result['set'], result['id'])
    done = {name(json.loads(line)) for line in path.read_text().splitlines()} if path.exists() else set()
    files = [row | {'program': program} for row in files]
    blank = {'points': dict.fromkeys(ITEMS), 'seconds': None, 'peak_mb': None, 'parts': 0, 'bodies': 0, 'exact': 0,
             'widest_mm': None, 'uncertainty_mm': None}
    with path.open('a') as out, concurrent.futures.ThreadPoolExecutor(o.jobs) as pool:
        def one(row):
            if row['id'] in absent:
                return {'set': row['set'], 'id': row['id'], 'program': program, **blank, 'why': {'absent': absent[row['id']]}}
            facts = look(place(o.words[1], row), o.soliddraft.resolve(), o.python, o.seconds, o.memory,
                         key=(row['set'], row['id']))
            try:
                return scored(row, facts)
            except Exception as error:
                # One file must not end the run. The report judges it again, and fails there.
                return {'set': row['set'], 'id': row['id'], 'program': program, **blank, 'why': {'script': repr(error)}, 'facts': facts}
        waiting = [pool.submit(one, row) for row in files if name(row) not in done]
        for number, future in enumerate(concurrent.futures.as_completed(waiting), 1):
            result = future.result()
            out.write(json.dumps(result) + '\n')
            out.flush()
            first = cause(result)
            print(f"{number}/{len(waiting)} {result['set']} {result['id']} {result['seconds']} s: "
                  f"{': '.join(first) if first else ': '.join(next(iter(result['why'].items()), ['full marks']))}", flush=True)


if __name__ == '__main__':
    main()
